//! 大模型自动打标签：批量分析场景 / 人物资源包，生成「分类:值」标签。
//!
//! 后台任务通过 `ai-tag-progress` / `ai-tag-complete` 事件推送进度，支持随时取消。
//! 手动打的标签永远不会被 AI 覆盖；开启「覆盖」时只替换该包已有的 AI 标签。

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use reqwest::Client;
use tauri::{AppHandle, Emitter, State};

use crate::models::{
    AiTagCandidate, AiTagPreview, AiTagProgress, AiTagReport, LlmTestResult, TagInput,
};
use crate::person_detect::{self, PersonDetectConfig};
use crate::state::{AppDirs, AppState, Db};
use crate::{db, llm, scanner};

fn err<E: std::fmt::Display>(error: E) -> String {
    error.to_string()
}

/// 首页「快捷操作」里的启用开关；从未写入设置时视为启用。
fn feature_enabled(conn: &rusqlite::Connection, key: &str) -> bool {
    !matches!(db::get_setting(conn, key), Ok(Some(value)) if value == "0")
}

/// 设置页「恢复默认系统提示词」用。
#[tauri::command(async)]
pub fn llm_default_system_prompt() -> String {
    llm::DEFAULT_SYSTEM_PROMPT.to_string()
}

/// 测试大模型接口是否可用（不写任何数据）。
#[tauri::command(async)]
pub async fn llm_test(state: State<'_, AppState>) -> Result<LlmTestResult, String> {
    let (config, client) = {
        let conn = state.db.lock();
        (
            llm::LlmConfig::from_conn(&conn).map_err(err)?,
            llm::client_from_conn(&conn).map_err(err)?,
        )
    };
    let model = config.model.clone();
    if let Err(error) = config.validate() {
        return Ok(LlmTestResult {
            ok: false,
            message: error.to_string(),
            model,
        });
    }
    let result = llm::chat(
        &client,
        &config,
        "你是一个连通性测试助手，直接回复两个字母 OK，不要输出思考过程或其他内容。",
        "请回复 OK",
        None,
    )
    .await;
    Ok(match result {
        Ok(reply) => LlmTestResult {
            ok: true,
            message: format!(
                "连接正常，模型回复：{}",
                reply.trim().chars().take(40).collect::<String>()
            ),
            model,
        },
        Err(error) => LlmTestResult {
            ok: false,
            message: error.to_string(),
            model,
        },
    })
}

/// 预览符合范围条件的包数量。
#[tauri::command(async)]
pub fn ai_tag_preview(
    state: State<'_, AppState>,
    game_id: String,
    scope: String,
    only_untagged: bool,
    skip_detected: Option<bool>,
    package_ids: Option<Vec<i64>>,
) -> Result<AiTagPreview, String> {
    let conn = state.db.lock();
    db::ai_tag_counts(
        &conn,
        &game_id,
        &scope,
        only_untagged,
        skip_detected.unwrap_or(false),
        &package_ids.unwrap_or_default(),
    )
    .map_err(err)
}

/// 启动后台打标签任务，返回本次实际处理的包数。
#[tauri::command(async)]
pub fn ai_tag_start(
    app: AppHandle,
    state: State<'_, AppState>,
    game_id: String,
    scope: String,
    only_untagged: bool,
    overwrite: bool,
    package_ids: Option<Vec<i64>>,
    limit: Option<i64>,
) -> Result<AiTagPreview, String> {
    {
        let conn = state.db.lock();
        if !feature_enabled(&conn, "ai_enabled") {
            return Err("AI 能力已禁用：请在首页「快捷操作」中启用后再运行".to_string());
        }
    }
    start_job(
        &app,
        &state,
        game_id,
        scope,
        only_untagged,
        overwrite,
        package_ids,
        limit,
        false,
    )
}

/// 只运行 YOLO + MiVOLO v2 人物检测，不调用大模型。
#[tauri::command(async)]
pub fn person_detect_start(
    app: AppHandle,
    state: State<'_, AppState>,
    game_id: String,
    scope: String,
    package_ids: Option<Vec<i64>>,
    limit: Option<i64>,
    overwrite: Option<bool>,
) -> Result<AiTagPreview, String> {
    {
        let conn = state.db.lock();
        if !feature_enabled(&conn, "person_detect_enabled") {
            return Err("人物检测已禁用：请在首页「快捷操作」中启用后再运行".to_string());
        }
    }
    start_job(
        &app,
        &state,
        game_id,
        scope,
        false,
        overwrite.unwrap_or(false),
        package_ids,
        limit,
        true,
    )
}

fn start_job(
    app: &AppHandle,
    state: &AppState,
    game_id: String,
    scope: String,
    only_untagged: bool,
    overwrite: bool,
    package_ids: Option<Vec<i64>>,
    limit: Option<i64>,
    detection_only: bool,
) -> Result<AiTagPreview, String> {
    let (llm_context, detector_config, candidates) = {
        let conn = state.db.lock();
        let llm_context = if detection_only {
            None
        } else {
            let config = llm::LlmConfig::from_conn(&conn).map_err(err)?;
            config.validate().map_err(err)?;
            let client = llm::client_from_conn(&conn).map_err(err)?;
            Some((config, client))
        };
        // 人物检测只由独立入口触发；AI 打标签任务不再顺带运行检测。
        let detector_config = if detection_only {
            Some(PersonDetectConfig::from_conn(&conn, &state.dirs))
        } else {
            None
        };
        let ids = package_ids.unwrap_or_default();
        let cap = limit.unwrap_or(200).clamp(1, 100_000);
        // 人物检测默认跳过已检测的包；勾选「覆盖检测」后重新处理。
        let skip_detected = detection_only && !overwrite;
        let candidates = db::ai_tag_candidates(
            &conn,
            &game_id,
            &scope,
            only_untagged,
            skip_detected,
            &ids,
            cap,
        )
        .map_err(err)?;
        (llm_context, detector_config, candidates)
    };
    if candidates.is_empty() {
        if detection_only {
            // 「同步」时全部包都已有检测记录是正常状态：返回空预览，不启动任务，
            // 避免前端等待一个永远不会到来的完成事件、也避免整条任务链被判为失败。
            return Ok(AiTagPreview {
                total: 0,
                scene: 0,
                person: 0,
                other: 0,
            });
        }
        return Err("没有符合条件的资源包，请调整范围或取消「仅未打标签」".to_string());
    }
    if let Some(config) = detector_config.as_ref() {
        person_detect::ensure_ready(&state.dirs, config)?;
    }

    let cancel = Arc::new(AtomicBool::new(false));
    {
        let mut slot = state.ai_tags.active.lock().map_err(err)?;
        if slot.is_some() {
            return Err("已有 AI 打标签任务正在运行".to_string());
        }
        *slot = Some(cancel.clone());
    }

    let is_scene =
        |c: &AiTagCandidate| c.primary_type == "scene" || c.content_types.contains("scene");
    let is_person =
        |c: &AiTagCandidate| c.primary_type == "person" || c.content_types.contains("person");
    let preview = AiTagPreview {
        total: candidates.len() as i64,
        scene: candidates.iter().filter(|c| is_scene(c)).count() as i64,
        person: candidates.iter().filter(|c| is_person(c)).count() as i64,
        other: candidates
            .iter()
            .filter(|c| !is_scene(c) && !is_person(c))
            .count() as i64,
    };
    let db_handle = state.db.clone();
    let dirs = state.dirs.clone();
    let active_slot = state.ai_tags.active.clone();
    tauri::async_runtime::spawn(run_job(
        app.clone(),
        db_handle,
        dirs,
        llm_context,
        detector_config,
        candidates,
        overwrite,
        detection_only,
        active_slot,
        cancel,
    ));
    Ok(preview)
}

#[tauri::command(async)]
pub fn ai_tag_cancel(state: State<'_, AppState>) -> Result<(), String> {
    let slot = state.ai_tags.active.lock().map_err(err)?;
    if let Some(cancel) = slot.as_ref() {
        cancel.store(true, Ordering::SeqCst);
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
async fn run_job(
    app: AppHandle,
    database: Db,
    dirs: AppDirs,
    llm_context: Option<(llm::LlmConfig, Client)>,
    detector_config: Option<PersonDetectConfig>,
    candidates: Vec<AiTagCandidate>,
    overwrite: bool,
    detection_only: bool,
    active_slot: Arc<Mutex<Option<Arc<AtomicBool>>>>,
    cancel: Arc<AtomicBool>,
) {
    if detection_only {
        run_detection_job(app, database, dirs, detector_config, candidates, active_slot, cancel)
            .await;
        return;
    }
    let total = candidates.len() as i64;
    let mode = if detection_only { "detect" } else { "ai" }.to_string();
    let progress = Arc::new(Mutex::new(AiTagProgress {
        total,
        mode: mode.clone(),
        ..Default::default()
    }));
    let report = Arc::new(Mutex::new(AiTagReport {
        total,
        mode,
        ..Default::default()
    }));
    let _ = app.emit("ai-tag-progress", progress.lock().unwrap().clone());

    let mut detection_errors_by_package = HashMap::new();
    let detection_counts: HashMap<i64, person_detect::PersonCounts> =
        if let Some(config) = detector_config {
            {
                let mut guard = progress.lock().unwrap();
                guard.current_title = "正在识别人物与性别…".to_string();
            }
            let _ = app.emit("ai-tag-progress", progress.lock().unwrap().clone());
            let images: Vec<person_detect::DetectImage> = candidates
                .iter()
                .filter_map(|candidate| {
                    resolve_thumb_path(&dirs, candidate).map(|path| person_detect::DetectImage {
                        package_id: candidate.id,
                        path: path.to_string_lossy().to_string(),
                    })
                })
                .collect();
            let detect_dirs = dirs.clone();
            let detection_cancel = cancel.clone();
            match tokio::task::spawn_blocking(move || {
                person_detect::detect_batch(&detect_dirs, &config, images, Some(detection_cancel))
            })
            .await
            {
                Ok(Ok(batch)) => {
                    detection_errors_by_package = batch.errors_by_package;
                    batch.counts
                }
                Ok(Err(error)) => {
                    let cancelled = cancel.load(Ordering::SeqCst);
                    let mut guard = report.lock().unwrap();
                    guard.cancelled = cancelled;
                    guard.failed = if cancelled { 0 } else { total };
                    if !cancelled {
                        guard.errors.push(error);
                    }
                    *active_slot.lock().unwrap() = None;
                    let _ = app.emit("ai-tag-complete", guard.clone());
                    return;
                }
                Err(error) => {
                    let mut guard = report.lock().unwrap();
                    guard.failed = total;
                    guard.errors.push(format!("人物检测任务失败：{error}"));
                    *active_slot.lock().unwrap() = None;
                    let _ = app.emit("ai-tag-complete", guard.clone());
                    return;
                }
            }
        } else {
            HashMap::new()
        };

    let semaphore = Arc::new(tokio::sync::Semaphore::new(3));
    let mut handles = Vec::with_capacity(candidates.len());
    for candidate in candidates {
        let permit = semaphore.clone().acquire_owned().await.unwrap();
        let app = app.clone();
        let database = database.clone();
        let dirs = dirs.clone();
        let llm = llm_context.clone();
        let detection_counts = detection_counts.get(&candidate.id).cloned();
        let detection_error = detection_errors_by_package.get(&candidate.id).cloned();
        let cancel = cancel.clone();
        let progress = progress.clone();
        let report = report.clone();
        handles.push(tokio::spawn(async move {
            let _permit = permit;
            let title = if candidate.title.trim().is_empty() {
                candidate.file_name.clone()
            } else {
                candidate.title.clone()
            };
            let outcome: Result<usize, String> = if cancel.load(Ordering::SeqCst) {
                Ok(0)
            } else if detection_only {
                match detection_error {
                    Some(error) => Err(error),
                    None => match detection_counts {
                        Some(counts) => apply_person_result(&database, candidate.id, &counts),
                        None => Ok(0),
                    },
                }
            } else {
                match llm.as_ref() {
                    Some((config, client)) => {
                        process_one(&candidate, &dirs, &database, config, client, overwrite).await
                    }
                    None => Err("大模型配置缺失".to_string()),
                }
            };
            let mut snapshot = {
                let mut guard = progress.lock().unwrap();
                guard.done += 1;
                guard.current_title = title.clone();
                match &outcome {
                    Ok(added) if *added > 0 => {
                        guard.tagged += 1;
                        guard.tags_added += *added as i64;
                    }
                    Ok(_) => guard.skipped += 1,
                    Err(_) => guard.failed += 1,
                }
                guard.clone()
            };
            {
                let mut guard = report.lock().unwrap();
                match &outcome {
                    Ok(added) if *added > 0 => {
                        guard.tagged += 1;
                        guard.tags_added += *added as i64;
                    }
                    Ok(_) => guard.skipped += 1,
                    Err(error) => {
                        guard.failed += 1;
                        if guard.errors.len() < 20 {
                            guard.errors.push(format!("{title}：{error}"));
                        }
                    }
                }
            }
            snapshot.current_title = title;
            let _ = app.emit("ai-tag-progress", snapshot);
        }));
    }
    for handle in handles {
        let _ = handle.await;
    }

    let cancelled = cancel.load(Ordering::SeqCst);
    let final_report = {
        let mut guard = report.lock().unwrap();
        guard.cancelled = cancelled;
        guard.clone()
    };
    *active_slot.lock().unwrap() = None;
    let _ = app.emit("ai-tag-complete", final_report);
}

/// 人物检测专用后台任务：逐包检测、逐包保存、逐包推送进度。
async fn run_detection_job(
    app: AppHandle,
    database: Db,
    dirs: AppDirs,
    detector_config: Option<PersonDetectConfig>,
    candidates: Vec<AiTagCandidate>,
    active_slot: Arc<Mutex<Option<Arc<AtomicBool>>>>,
    cancel: Arc<AtomicBool>,
) {
    let total = candidates.len() as i64;
    let mode = "detect".to_string();
    let progress = Arc::new(Mutex::new(AiTagProgress {
        total,
        mode: mode.clone(),
        ..Default::default()
    }));
    let report = Arc::new(Mutex::new(AiTagReport {
        total,
        mode,
        ..Default::default()
    }));
    let _ = app.emit("ai-tag-progress", progress.lock().unwrap().clone());

    let Some(config) = detector_config else {
        let mut guard = report.lock().unwrap();
        guard.failed = total;
        guard.errors.push("人物检测配置缺失".to_string());
        *active_slot.lock().unwrap() = None;
        let _ = app.emit("ai-tag-complete", guard.clone());
        return;
    };

    let mut titles: HashMap<i64, String> = HashMap::new();
    let mut images: Vec<person_detect::DetectImage> = Vec::new();
    let mut skipped = 0i64;
    for candidate in &candidates {
        if cancel.load(Ordering::SeqCst) {
            break;
        }
        let title = if candidate.title.trim().is_empty() {
            candidate.file_name.clone()
        } else {
            candidate.title.clone()
        };
        titles.insert(candidate.id, title.clone());
        match resolve_thumb_path(&dirs, candidate) {
            Some(path) => images.push(person_detect::DetectImage {
                package_id: candidate.id,
                path: path.to_string_lossy().to_string(),
            }),
            None => {
                // 没有预览图（或缩略图提取失败）的包无法识别。写入「0 人」结果，
                // 让它离开资源库「未检测」，否则每次「同步」都会重复挑出同一批包，
                // 表现为有上千个未检测却始终 0 个包已检测。
                let outcome = {
                    let conn = database.lock();
                    db::apply_person_stats(&conn, candidate.id, &person_detect::PersonCounts::default())
                        .map_err(|error| error.to_string())
                };
                if let Err(error) = outcome {
                    record_detect_failure(&app, &progress, &report, &titles, candidate.id, &error);
                    continue;
                }
                skipped += 1;
                let snapshot = {
                    let mut guard = progress.lock().unwrap();
                    guard.done += 1;
                    guard.skipped += 1;
                    guard.current_title = title;
                    guard.clone()
                };
                let _ = app.emit("ai-tag-progress", snapshot);
            }
        }
    }
    if skipped > 0 {
        let mut guard = report.lock().unwrap();
        guard.skipped += skipped;
    }

    {
        let mut guard = progress.lock().unwrap();
        guard.current_title = "正在加载检测模型…".to_string();
        let snapshot = guard.clone();
        drop(guard);
        let _ = app.emit("ai-tag-progress", snapshot);
    }

    let job_error = if images.is_empty() {
        None
    } else {
        let database_for_worker = database.clone();
        let dirs_for_worker = dirs.clone();
        let progress_for_worker = progress.clone();
        let report_for_worker = report.clone();
        let app_for_worker = app.clone();
        let titles_for_worker = titles;
        let cancel_for_worker = cancel.clone();
        let joined = tokio::task::spawn_blocking(move || {
            person_detect::detect_stream(
                &dirs_for_worker,
                &config,
                images,
                Some(cancel_for_worker),
                |event| {
                    handle_detect_event(
                        &app_for_worker,
                        &database_for_worker,
                        &progress_for_worker,
                        &report_for_worker,
                        &titles_for_worker,
                        event,
                    );
                },
            )
        })
        .await;
        match joined {
            Ok(Ok(())) => None,
            Ok(Err(error)) => Some(error),
            Err(error) => Some(format!("人物检测任务失败：{error}")),
        }
    };

    let cancelled = cancel.load(Ordering::SeqCst);
    let done = progress.lock().unwrap().done;
    let final_report = {
        let mut guard = report.lock().unwrap();
        guard.cancelled = cancelled;
        if let Some(error) = job_error {
            if guard.errors.len() < 20 {
                guard.errors.push(error);
            }
        }
        if !cancelled {
            let remaining = (total - done).max(0);
            guard.failed += remaining;
        }
        guard.clone()
    };
    *active_slot.lock().unwrap() = None;
    let _ = app.emit("ai-tag-complete", final_report);
}

fn handle_detect_event(
    app: &AppHandle,
    database: &Db,
    progress: &Arc<Mutex<AiTagProgress>>,
    report: &Arc<Mutex<AiTagReport>>,
    titles: &HashMap<i64, String>,
    event: person_detect::DetectProgress,
) {
    match event {
        person_detect::DetectProgress::Result { package_id, counts } => {
            let conn = database.lock();
            let outcome = db::apply_person_stats(&conn, package_id, &counts)
                .map_err(|error| error.to_string());
            match outcome {
                Ok(()) => {
                    let snapshot = {
                        let mut guard = progress.lock().unwrap();
                        guard.done += 1;
                        guard.tagged += 1;
                        guard.tags_added += 1;
                        guard.current_title =
                            titles.get(&package_id).cloned().unwrap_or_default();
                        guard.clone()
                    };
                    {
                        let mut guard = report.lock().unwrap();
                        guard.tagged += 1;
                        guard.tags_added += 1;
                    }
                    let _ = app.emit("ai-tag-progress", snapshot);
                }
                Err(error) => {
                    record_detect_failure(app, progress, report, titles, package_id, &error);
                }
            }
        }
        person_detect::DetectProgress::Error {
            package_id,
            message,
        } => {
            record_detect_failure(app, progress, report, titles, package_id, &message);
        }
    }
}

fn record_detect_failure(
    app: &AppHandle,
    progress: &Arc<Mutex<AiTagProgress>>,
    report: &Arc<Mutex<AiTagReport>>,
    titles: &HashMap<i64, String>,
    package_id: i64,
    error: &str,
) {
    let title = titles
        .get(&package_id)
        .cloned()
        .unwrap_or_else(|| format!("包 {package_id}"));
    let snapshot = {
        let mut guard = progress.lock().unwrap();
        guard.done += 1;
        guard.failed += 1;
        guard.current_title = title.clone();
        guard.clone()
    };
    {
        let mut guard = report.lock().unwrap();
        guard.failed += 1;
        if guard.errors.len() < 20 {
            guard.errors.push(format!("{title}：{error}"));
        }
    }
    let _ = app.emit("ai-tag-progress", snapshot);
}

/// 把一次人物检测结果写入独立的属性表（不进入标签系统）。
fn apply_person_result(
    database: &Db,
    package_id: i64,
    counts: &person_detect::PersonCounts,
) -> Result<usize, String> {
    let conn = database.lock();
    db::apply_person_stats(&conn, package_id, counts).map_err(|error| error.to_string())?;
    Ok(1)
}

async fn process_one(
    candidate: &AiTagCandidate,
    dirs: &AppDirs,
    database: &Db,
    config: &llm::LlmConfig,
    client: &Client,
    overwrite: bool,
) -> Result<usize, String> {
    let candidate = candidate.clone();
    let package_id = candidate.id;
    let dirs = dirs.clone();
    // 只要开启「发送预览图」就读取并发送图片；视觉模型名称留空时用主模型。
    let vision = config.vision;
    let prepared = tokio::task::spawn_blocking(move || prepare_prompt(&dirs, &candidate, vision))
        .await
        .map_err(|error| format!("准备上下文失败：{error}"))?;
    let (user_text, image) = prepared;
    let image_ref = image
        .as_ref()
        .map(|(mime, bytes)| (mime.as_str(), bytes.as_slice()));
    let reply = llm::chat(
        client,
        config,
        &llm::system_prompt(config),
        &user_text,
        image_ref,
    )
    .await
    .map_err(|error| error.to_string())?;
    // 人数/性别由本地检测器独立生成，大模型不再输出这类标签。
    let ai_inputs: Vec<TagInput> = llm::parse_tags(&reply)
        .into_iter()
        .filter(|(category, _)| {
            !matches!(category.as_str(), "人数" | "男人" | "女人" | "性别未知")
        })
        .map(|(category, name)| TagInput {
            category: Some(category),
            name,
            color: None,
        })
        .collect();
    if ai_inputs.is_empty() {
        return Ok(0);
    }
    let mode = if overwrite { "replace_ai" } else { "append" };
    let conn = database.lock();
    db::apply_tags(&conn, &[package_id], &ai_inputs, "ai", mode)
        .map_err(|error| error.to_string())
}

/// 在阻塞线程里读取 / 生成缩略图并拼装提示词，避免阻塞异步运行时。
fn prepare_prompt(
    dirs: &AppDirs,
    candidate: &AiTagCandidate,
    vision: bool,
) -> (String, Option<(String, Vec<u8>)>) {
    let image = if vision {
        resolve_thumb(dirs, candidate)
    } else {
        None
    };
    (llm::package_prompt(candidate, image.is_some()), image)
}

fn resolve_thumb(dirs: &AppDirs, candidate: &AiTagCandidate) -> Option<(String, Vec<u8>)> {
    let path = resolve_thumb_path(dirs, candidate)?;
    let bytes = std::fs::read(&path).ok()?;
    if bytes.is_empty() || bytes.len() > 5 * 1024 * 1024 {
        return None;
    }
    let lower = path.to_string_lossy().to_ascii_lowercase();
    let mime = if lower.ends_with(".png") {
        "image/png"
    } else if lower.ends_with(".webp") {
        "image/webp"
    } else if lower.ends_with(".gif") {
        "image/gif"
    } else if lower.ends_with(".bmp") {
        "image/bmp"
    } else {
        "image/jpeg"
    };
    Some((mime.to_string(), bytes))
}

fn resolve_thumb_path(dirs: &AppDirs, candidate: &AiTagCandidate) -> Option<PathBuf> {
    let mut path = PathBuf::from(&candidate.thumb_path);
    if candidate.thumb_path.is_empty() || !path.is_file() {
        if candidate.thumb_source_kind == "none" || candidate.thumb_source_path.is_empty() {
            return None;
        }
        let dest = dirs.thumbs_path().join(format!("{}.jpg", candidate.id));
        if !dest.is_file()
            && scanner::extract_thumbnail(
                Path::new(&candidate.package_path),
                &dest,
                &candidate.thumb_source_kind,
                &candidate.thumb_source_path,
            )
            .is_err()
        {
            return None;
        }
        path = dest;
    }
    Some(path)
}

#[cfg(test)]
mod tests {
    use super::feature_enabled;
    use crate::db;

    fn memory_conn() -> rusqlite::Connection {
        let conn = rusqlite::Connection::open_in_memory().unwrap();
        conn.execute(
            "CREATE TABLE settings(key TEXT PRIMARY KEY, value TEXT NOT NULL, updated_at TEXT NOT NULL)",
            [],
        )
        .unwrap();
        conn
    }

    #[test]
    fn feature_defaults_to_enabled() {
        let conn = memory_conn();
        assert!(feature_enabled(&conn, "ai_enabled"));
        assert!(feature_enabled(&conn, "person_detect_enabled"));
    }

    #[test]
    fn disabled_setting_blocks_feature() {
        let conn = memory_conn();
        db::set_setting(&conn, "ai_enabled", "0").unwrap();
        db::set_setting(&conn, "person_detect_enabled", "0").unwrap();
        assert!(!feature_enabled(&conn, "ai_enabled"));
        assert!(!feature_enabled(&conn, "person_detect_enabled"));
    }

    #[test]
    fn explicit_enable_keeps_feature() {
        let conn = memory_conn();
        db::set_setting(&conn, "ai_enabled", "1").unwrap();
        assert!(feature_enabled(&conn, "ai_enabled"));
    }
}

