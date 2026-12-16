//! 人物 / 服装联合索引：一次遍历资源包，共享 zip 解包与包内路径映射，
//! 避免分别运行两套索引时重复打开同一个包。

use std::collections::HashMap;
use std::fs::File;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Instant;

use anyhow::Result;
use rayon::prelude::*;
use rusqlite::{params, Connection};
use serde::Serialize;
use tauri::{AppHandle, Emitter, State};
use zip::ZipArchive;

use crate::characters::{self, ParsedCharacter};
use crate::clothing::{self, ParsedItem};
use crate::commands::package_abs_path;
use crate::state::{AppState, Db};

const INDEX_THREADS: usize = 3;
const INDEX_CHUNK: usize = 24;

#[derive(Clone, Default)]
pub struct JointControl {
    pub active: Arc<Mutex<Option<Arc<AtomicBool>>>>,
    pub progress: Arc<Mutex<JointIndexProgress>>,
}

#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct JointIndexProgress {
    pub running: bool,
    pub processed: i64,
    pub total: i64,
    pub characters: i64,
    pub clothing: i64,
    pub failed: i64,
    pub current: String,
}

#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct JointIndexReport {
    pub cancelled: bool,
    pub processed: i64,
    pub total: i64,
    pub characters: i64,
    pub clothing: i64,
    pub failed: i64,
    pub duration_ms: i64,
}

fn err(error: impl std::fmt::Display) -> String {
    error.to_string()
}

struct JointCandidate {
    package_id: i64,
    zip_path: PathBuf,
    want_characters: bool,
    want_clothing: bool,
}

const CHARACTER_CONTENT: &str = "lower(ci.internal_path) LIKE 'custom/atom/person/appearance/%.vap'
             OR lower(ci.internal_path) LIKE 'saves/scene/%.json'
             OR lower(ci.internal_path) LIKE 'saves/person/appearance/%.json'
             OR lower(ci.internal_path) LIKE 'saves/person/full/%.json'";

const CLOTHING_CONTENT: &str = "lower(ci.internal_path) LIKE 'custom/clothing/%.vam'
             OR lower(ci.internal_path) LIKE 'custom/atom/person/clothing/%.vam'";

fn load_candidates(
    conn: &Connection,
    game_id: &str,
    rebuild: bool,
    characters_enabled: bool,
    clothing_enabled: bool,
) -> Result<Vec<JointCandidate>> {
    let sql = format!(
        "SELECT p.id, l.path, p.rel_path,
                MAX(CASE WHEN ({CHARACTER_CONTENT}) THEN 1 ELSE 0 END) AS has_characters,
                MAX(CASE WHEN ({CLOTHING_CONTENT}) THEN 1 ELSE 0 END) AS has_clothing,
                EXISTS(SELECT 1 FROM character_index_state s WHERE s.package_id = p.id),
                EXISTS(SELECT 1 FROM clothing_index_state s WHERE s.package_id = p.id),
                MIN(CASE WHEN lower(ci.internal_path) LIKE 'custom/atom/person/appearance/%.vap'
                         THEN 0 ELSE 1 END) AS priority
         FROM packages p
         JOIN library_roots l ON l.id = p.root_id
         JOIN content_items ci ON ci.package_id = p.id
         WHERE l.game_id = ?1 AND p.status = 'ok'
         GROUP BY p.id
         HAVING MAX(CASE WHEN ({CHARACTER_CONTENT}) THEN 1 ELSE 0 END) = 1
             OR MAX(CASE WHEN ({CLOTHING_CONTENT}) THEN 1 ELSE 0 END) = 1
         ORDER BY priority, p.id"
    );
    let mut stmt = conn.prepare(&sql)?;
    let rows = stmt.query_map(params![game_id], |row| {
        Ok((
            row.get::<_, i64>(0)?,
            row.get::<_, String>(1)?,
            row.get::<_, String>(2)?,
            row.get::<_, i64>(3)? != 0,
            row.get::<_, i64>(4)? != 0,
            row.get::<_, i64>(5)? != 0,
            row.get::<_, i64>(6)? != 0,
        ))
    })?;
    let mut candidates = Vec::new();
    for row in rows {
        let (package_id, root, rel, has_characters, has_clothing, char_state, clothing_state) =
            row?;
        // 同步模式只处理缺少索引记录的一侧；重建模式两侧都重写。
        let want_characters =
            characters_enabled && has_characters && (rebuild || !char_state);
        let want_clothing = clothing_enabled && has_clothing && (rebuild || !clothing_state);
        if !want_characters && !want_clothing {
            continue;
        }
        candidates.push(JointCandidate {
            package_id,
            zip_path: package_abs_path(&root, &rel),
            want_characters,
            want_clothing,
        });
    }
    Ok(candidates)
}

#[derive(Default)]
struct ParsedSides {
    characters: Option<Result<Vec<ParsedCharacter>>>,
    clothing: Option<Result<Vec<ParsedItem>>>,
}

/// 打开一次包，两套解析共用同一个 zip 句柄与路径映射。
fn parse_sides(candidate: &JointCandidate) -> ParsedSides {
    let file = match File::open(&candidate.zip_path) {
        Ok(file) => file,
        Err(error) => return fail_sides(candidate, &format!("无法打开包: {error}")),
    };
    let mut archive = match ZipArchive::new(file) {
        Ok(archive) => archive,
        Err(error) => return fail_sides(candidate, &format!("无法读取压缩包: {error}")),
    };
    let mut paths: HashMap<String, String> = HashMap::new();
    for index in 0..archive.len() {
        let Ok(entry) = archive.by_index(index) else {
            continue;
        };
        paths.insert(entry.name().to_ascii_lowercase(), entry.name().to_string());
    }
    ParsedSides {
        characters: candidate
            .want_characters
            .then(|| characters::parse_archive(&mut archive, &paths)),
        clothing: candidate
            .want_clothing
            .then(|| clothing::parse_archive(&mut archive, &paths)),
    }
}

fn fail_sides(candidate: &JointCandidate, message: &str) -> ParsedSides {
    ParsedSides {
        characters: candidate
            .want_characters
            .then(|| Err(anyhow::anyhow!("{message}"))),
        clothing: candidate
            .want_clothing
            .then(|| Err(anyhow::anyhow!("{message}"))),
    }
}

fn set_progress(control: &JointControl, progress: JointIndexProgress) {
    if let Ok(mut guard) = control.progress.lock() {
        *guard = progress;
    }
}

fn snapshot(control: &JointControl) -> JointIndexProgress {
    control
        .progress
        .lock()
        .map(|guard| guard.clone())
        .unwrap_or_default()
}

fn run_index(
    app: AppHandle,
    db: Db,
    control: JointControl,
    game_id: String,
    rebuild: bool,
    characters_enabled: bool,
    clothing_enabled: bool,
    cancel: Arc<AtomicBool>,
) {
    let started = Instant::now();
    let candidates = {
        let conn = db.lock();
        match load_candidates(&conn, &game_id, rebuild, characters_enabled, clothing_enabled) {
            Ok(list) => list,
            Err(error) => {
                eprintln!("joint index: load candidates failed: {error}");
                Vec::new()
            }
        }
    };
    let total = candidates.len() as i64;
    let mut progress = JointIndexProgress {
        running: true,
        total,
        ..Default::default()
    };
    set_progress(&control, progress.clone());
    let _ = app.emit("joint-index-progress", progress.clone());

    let uid_map = {
        let conn = db.lock();
        characters::load_uid_map(&conn, &game_id).unwrap_or_default()
    };
    let mut character_packages: Vec<i64> = Vec::with_capacity(candidates.len());
    let mut clothing_packages: Vec<i64> = Vec::with_capacity(candidates.len());
    let pool = rayon::ThreadPoolBuilder::new()
        .num_threads(INDEX_THREADS)
        .build();

    'outer: for chunk in candidates.chunks(INDEX_CHUNK) {
        let parsed: Vec<(i64, ParsedSides)> = match &pool {
            Ok(pool) => pool.install(|| {
                chunk
                    .par_iter()
                    .map(|candidate| (candidate.package_id, parse_sides(candidate)))
                    .collect()
            }),
            Err(_) => chunk
                .iter()
                .map(|candidate| (candidate.package_id, parse_sides(candidate)))
                .collect(),
        };

        {
            let mut conn = db.lock();
            for (package_id, sides) in parsed {
                if cancel.load(Ordering::SeqCst) {
                    break 'outer;
                }
                if let Some(result) = sides.characters {
                    match result {
                        Ok(list) => {
                            if let Err(error) =
                                characters::write_package(&mut conn, package_id, &list, &uid_map)
                            {
                                progress.failed += 1;
                                eprintln!(
                                    "joint index: write characters {package_id} failed: {error}"
                                );
                            } else {
                                progress.characters += list.len() as i64;
                            }
                        }
                        Err(_) => {
                            progress.failed += 1;
                            if let Err(error) = characters::mark_failed(&mut conn, package_id) {
                                eprintln!("joint index: mark characters {package_id}: {error}");
                            }
                        }
                    }
                    character_packages.push(package_id);
                }
                if let Some(result) = sides.clothing {
                    match result {
                        Ok(list) => {
                            if let Err(error) = clothing::write_package(&mut conn, package_id, &list)
                            {
                                progress.failed += 1;
                                eprintln!(
                                    "joint index: write clothing {package_id} failed: {error}"
                                );
                            } else {
                                progress.clothing += list.len() as i64;
                            }
                        }
                        Err(_) => {
                            progress.failed += 1;
                            if let Err(error) = clothing::mark_failed(&mut conn, package_id) {
                                eprintln!("joint index: mark clothing {package_id}: {error}");
                            }
                        }
                    }
                    clothing_packages.push(package_id);
                }
                progress.processed += 1;
            }
        }

        progress.current = chunk
            .last()
            .map(|candidate| {
                candidate
                    .zip_path
                    .file_name()
                    .map(|value| value.to_string_lossy().to_string())
                    .unwrap_or_default()
            })
            .unwrap_or_default();
        set_progress(&control, progress.clone());
        let _ = app.emit("joint-index-progress", progress.clone());
        if cancel.load(Ordering::SeqCst) {
            break;
        }
    }

    let cancelled = cancel.load(Ordering::SeqCst);
    if !cancelled {
        let mut conn = db.lock();
        if rebuild {
            if characters_enabled {
                if let Err(error) =
                    characters::cleanup_stale(&mut conn, &game_id, &character_packages)
                {
                    eprintln!("joint index: character cleanup failed: {error}");
                }
            }
            if clothing_enabled {
                if let Err(error) = clothing::cleanup_stale(&mut conn, &game_id, &clothing_packages)
                {
                    eprintln!("joint index: clothing cleanup failed: {error}");
                }
            }
        }
        if let Err(error) = clothing::refresh_auto_pins(&mut conn, &game_id) {
            eprintln!("joint index: refresh auto pins failed: {error}");
        }
    }

    let mut final_progress = snapshot(&control);
    final_progress.running = false;
    final_progress.processed = progress.processed;
    final_progress.total = total;
    final_progress.characters = progress.characters;
    final_progress.clothing = progress.clothing;
    final_progress.failed = progress.failed;
    final_progress.current = String::new();
    set_progress(&control, final_progress);
    if let Ok(mut active) = control.active.lock() {
        *active = None;
    }
    let _ = app.emit(
        "joint-index-complete",
        JointIndexReport {
            cancelled,
            processed: progress.processed,
            total,
            characters: progress.characters,
            clothing: progress.clothing,
            failed: progress.failed,
            duration_ms: started.elapsed().as_millis() as i64,
        },
    );
}

#[tauri::command(async)]
pub fn joint_index_start(
    app: AppHandle,
    state: State<'_, AppState>,
    game_id: String,
    rebuild: bool,
    characters: bool,
    clothing: bool,
) -> Result<(), String> {
    if !characters && !clothing {
        return Err("请至少选择一个人物或服装索引".to_string());
    }
    let cancel = Arc::new(AtomicBool::new(false));
    {
        let mut active = state.joint.active.lock().map_err(err)?;
        if active.is_some() {
            return Err("后台索引任务已在运行".to_string());
        }
        if state.characters.active.lock().map_err(err)?.is_some() {
            return Err("人物索引任务已在运行".to_string());
        }
        if state.clothing.active.lock().map_err(err)?.is_some() {
            return Err("服装索引任务已在运行".to_string());
        }
        *active = Some(cancel.clone());
    }
    set_progress(
        &state.joint,
        JointIndexProgress {
            running: true,
            ..Default::default()
        },
    );
    let app_handle = app.clone();
    let db = state.db.0.clone();
    let control = state.joint.clone();
    tauri::async_runtime::spawn_blocking(move || {
        run_index(
            app_handle,
            Db(db),
            control,
            game_id,
            rebuild,
            characters,
            clothing,
            cancel,
        );
    });
    Ok(())
}

#[tauri::command(async)]
pub fn joint_index_cancel(state: State<'_, AppState>) -> Result<(), String> {
    let active = state.joint.active.lock().map_err(err)?;
    if let Some(flag) = active.as_ref() {
        flag.store(true, Ordering::SeqCst);
    }
    Ok(())
}

#[tauri::command(async)]
pub fn joint_index_status(state: State<'_, AppState>) -> Result<JointIndexProgress, String> {
    Ok(snapshot(&state.joint))
}
