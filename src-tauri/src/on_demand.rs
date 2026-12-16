use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use rusqlite::{params, params_from_iter};
use tauri::{AppHandle, Emitter, State};

use crate::db;
use crate::models::{
    OdApplyReport, OdGroupAddReport, OdGroupSyncReport, OdLinkInfo, OdPreviewPackage,
    OdRestoreReport, OdSelectionPreview, OdStatus, PackageSummary,
};
use crate::state::AppState;

fn err(error: impl std::fmt::Display) -> String {
    error.to_string()
}

/// 按需启动同步的排障日志：长时间无响应时用来定位卡在哪一步。
fn log_od(dir: &Path, message: &str) {
    use std::io::Write;
    let _ = std::fs::create_dir_all(dir);
    if let Ok(mut file) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(dir.join("od-sync.log"))
    {
        let _ = writeln!(file, "{} {message}", db::now());
    }
}

fn panic_text(payload: &(dyn std::any::Any + Send)) -> String {
    if let Some(text) = payload.downcast_ref::<&str>() {
        text.to_string()
    } else if let Some(text) = payload.downcast_ref::<String>() {
        text.clone()
    } else {
        "未知错误".to_string()
    }
}

/// 同步阶段进度：让前端能看到“正在做什么、做到哪一条”，避免长时间无反馈。
#[derive(Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
struct OdApplyProgress {
    phase: String,
    done: usize,
    total: usize,
    current: String,
}

fn emit_apply_progress(
    app: Option<&AppHandle>,
    phase: &str,
    done: usize,
    total: usize,
    current: &str,
) {
    if let Some(app) = app {
        let _ = app.emit(
            "od-apply-progress",
            OdApplyProgress {
                phase: phase.to_string(),
                done,
                total,
                current: current.to_string(),
            },
        );
    }
}

fn same_path(a: &Path, b: &Path) -> bool {
    let key = |path: &Path| {
        path.to_string_lossy()
            .replace('/', "\\")
            .trim_end_matches('\\')
            .to_lowercase()
    };
    key(a) == key(b)
}

/// 路径是符号链接时返回它是否指向目标；不是符号链接返回 None。
fn symlink_points_to(path: &Path, target: &Path) -> Option<bool> {
    let meta = path.symlink_metadata().ok()?;
    if !meta.file_type().is_symlink() {
        return None;
    }
    Some(
        std::fs::read_link(path)
            .map(|existing| same_path(&existing, target))
            .unwrap_or(false),
    )
}

/// 逐块比较两个文件内容是否完全一致。
fn files_identical(a: &Path, b: &Path) -> std::io::Result<bool> {
    use std::io::Read;
    let mut file_a = std::fs::File::open(a)?;
    let mut file_b = std::fs::File::open(b)?;
    let mut buf_a = vec![0u8; 64 * 1024];
    let mut buf_b = vec![0u8; 64 * 1024];
    loop {
        let read_a = file_a.read(&mut buf_a)?;
        let read_b = file_b.read(&mut buf_b)?;
        if read_a != read_b {
            return Ok(false);
        }
        if read_a == 0 {
            return Ok(true);
        }
        if buf_a[..read_a] != buf_b[..read_b] {
            return Ok(false);
        }
    }
}

fn addon_packages_dir_for(game_root: &str) -> PathBuf {
    Path::new(game_root).join("AddonPackages")
}

/// 取路径所在卷（如 `e:`、`\\server\share`），用于判断链接与目标是否跨盘。
fn volume_key(path: &Path) -> String {
    match path.components().next() {
        Some(std::path::Component::Prefix(prefix)) => prefix
            .as_os_str()
            .to_string_lossy()
            .to_lowercase(),
        _ => String::new(),
    }
}

/// 按需启动链接统一放在 AddonPackages/link 子目录，不直接混入游戏扫描根。
fn links_dir_for(game_root: &str) -> PathBuf {
    addon_packages_dir_for(game_root).join("link")
}

fn probe_symlink(dir: &Path) -> bool {
    let target = dir.join(".vam-manager-probe-target.tmp");
    let link = dir.join(".vam-manager-probe-link.tmp");
    let mut ok = false;
    if std::fs::write(&target, b"probe").is_ok() {
        let _ = std::fs::remove_file(&link);
        ok = std::os::windows::fs::symlink_file(&target, &link).is_ok();
    }
    let _ = std::fs::remove_file(&link);
    let _ = std::fs::remove_file(&target);
    ok
}

fn probe_hardlink(dir: &Path) -> bool {
    let target = dir.join(".vam-manager-probe-target.tmp");
    let link = dir.join(".vam-manager-probe-link.tmp");
    let mut ok = false;
    if std::fs::write(&target, b"probe").is_ok() {
        let _ = std::fs::remove_file(&link);
        ok = std::fs::hard_link(&target, &link).is_ok();
    }
    let _ = std::fs::remove_file(&link);
    let _ = std::fs::remove_file(&target);
    ok
}

/// 判断链接文件是否仍然指向预期目标；文件不存在时返回 false。
fn link_points_to(path: &Path, target: &Path) -> bool {
    let Ok(meta) = path.symlink_metadata() else {
        return false;
    };
    if meta.file_type().is_symlink() {
        return std::fs::read_link(path)
            .map(|existing| same_path(&existing, target))
            .unwrap_or(false);
    }
    db::same_file_fingerprint(path, target)
}

/// 仅删除由工具创建的链接：符号链接按目标校验，硬链接按文件指纹校验。
/// Ok(true) 已删除，Ok(false) 文件本就不存在，Err 表示位置被非工具文件占据。
fn remove_tool_link(path: &Path, target: &Path) -> std::io::Result<bool> {
    let meta = match path.symlink_metadata() {
        Ok(meta) => meta,
        Err(_) => return Ok(false),
    };
    if meta.file_type().is_symlink() {
        let points_to_target = std::fs::read_link(path)
            .map(|existing| same_path(&existing, target))
            .unwrap_or(false);
        if !points_to_target {
            return Err(std::io::Error::other(format!(
                "链接指向与记录不符，已跳过: {}",
                path.display()
            )));
        }
        std::fs::remove_file(path)?;
        return Ok(true);
    }
    if !db::same_file_fingerprint(path, target) {
        return Err(std::io::Error::other(format!(
            "文件与目标包不符，已跳过: {}",
            path.display()
        )));
    }
    std::fs::remove_file(path)?;
    Ok(true)
}

/// 新建链接：同卷优先硬链接，硬链接失败时回退符号链接；跨盘只能使用符号链接。
fn create_preferred_link(
    target: &Path,
    link: &Path,
    cross_volume: bool,
) -> (&'static str, std::io::Result<()>) {
    if cross_volume {
        return ("symlink", std::os::windows::fs::symlink_file(target, link));
    }
    match std::fs::hard_link(target, link) {
        Ok(()) => ("hardlink", Ok(())),
        Err(_) => ("symlink", std::os::windows::fs::symlink_file(target, link)),
    }
}

/// 把同卷的旧符号链接原位替换为硬链接：先创建临时硬链接，成功后再移除符号链接并改名。
/// 硬链接创建失败时保留原符号链接，返回 Ok(false)。
fn replace_symlink_with_hardlink(
    link_path: &Path,
    target: &Path,
    links_dir: &Path,
) -> std::io::Result<bool> {
    let temp_path = links_dir.join(format!(".vam-manager-convert-{}.tmp", uuid::Uuid::new_v4()));
    if std::fs::hard_link(target, &temp_path).is_err() {
        return Ok(false);
    }
    if let Err(error) = std::fs::remove_file(link_path) {
        let _ = std::fs::remove_file(&temp_path);
        return Err(error);
    }
    if let Err(error) = std::fs::rename(&temp_path, link_path) {
        let _ = std::fs::remove_file(&temp_path);
        let _ = std::os::windows::fs::symlink_file(target, link_path);
        return Err(error);
    }
    Ok(true)
}

fn selected_total(conn: &rusqlite::Connection, game_id: &str) -> anyhow::Result<i64> {
    Ok(conn.query_row(
        "SELECT COUNT(*) FROM od_selected WHERE game_id = ?1",
        params![game_id],
        |row| row.get(0),
    )?)
}

#[tauri::command(async)]
pub fn od_status(state: State<'_, AppState>, game_id: String) -> Result<OdStatus, String> {
    let conn = state.db.lock();
    let game = db::get_game(&conn, &game_id)
        .map_err(err)?
        .ok_or_else(|| "游戏本体不存在".to_string())?;
    let addon_dir = addon_packages_dir_for(&game.root_dir);
    let links_dir = links_dir_for(&game.root_dir);
    let addon_dir_exists = addon_dir.is_dir();
    // link 子目录按需创建；状态探测和“打开链接目录”都依赖它存在。
    let links_dir_exists = addon_dir_exists && std::fs::create_dir_all(&links_dir).is_ok();
    let selected_count = selected_total(&conn, &game_id).map_err(err)?;
    let checked_group_ids = db::get_setting(&conn, &format!("od_group_ids:{game_id}"))
        .ok()
        .flatten()
        .and_then(|raw| serde_json::from_str::<Vec<String>>(&raw).ok())
        .unwrap_or_default();

    let mut stmt = conn
        .prepare(
            "SELECT o.package_id, o.link_path, o.target_path, o.link_kind,
                    COALESCE(p.file_name, '')
             FROM od_links o
             LEFT JOIN packages p ON p.id = o.package_id
             WHERE o.game_id = ?1
             ORDER BY o.link_path COLLATE NOCASE",
        )
        .map_err(err)?;
    let rows = stmt
        .query_map(params![game_id], |row| {
            Ok((
                row.get::<_, i64>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, String>(3)?,
                row.get::<_, String>(4)?,
            ))
        })
        .map_err(err)?;

    let mut links = Vec::new();
    let mut healthy = 0_i64;
    for row in rows {
        let (package_id, link_path, target_path, link_kind, file_name) = row.map_err(err)?;
        let link = Path::new(&link_path);
        let target = Path::new(&target_path);
        let health = if !target.is_file() {
            "target_missing"
        } else if !link
            .symlink_metadata()
            .map(|meta| meta.is_file() || meta.file_type().is_symlink())
            .unwrap_or(false)
        {
            "link_missing"
        } else {
            "ok"
        };
        if health == "ok" {
            healthy += 1;
        }
        let file_name = if file_name.is_empty() {
            link.file_name()
                .map(|name| name.to_string_lossy().to_string())
                .unwrap_or_default()
        } else {
            file_name
        };
        links.push(OdLinkInfo {
            package_id,
            file_name,
            link_path,
            target_path,
            link_kind,
            health: health.to_string(),
        });
    }
    drop(stmt);

    let game_running = crate::commands::is_vam_running();
    let (symlink_available, hardlink_available) = if links_dir_exists {
        (probe_symlink(&links_dir), probe_hardlink(&links_dir))
    } else if addon_dir_exists {
        (probe_symlink(&addon_dir), probe_hardlink(&addon_dir))
    } else {
        (false, false)
    };
    let blocked_reason = if game_running {
        Some("VaM 正在运行，按需启动操作已锁定".to_string())
    } else if !addon_dir_exists {
        Some(format!(
            "游戏目录缺少 AddonPackages: {}",
            addon_dir.display()
        ))
    } else if !links_dir_exists {
        Some(format!("无法创建链接目录: {}", links_dir.display()))
    } else if !symlink_available && !hardlink_available {
        Some("当前无法在游戏目录创建链接（符号链接与硬链接均不可用）".to_string())
    } else {
        None
    };

    Ok(OdStatus {
        game_id,
        links_dir: links_dir.to_string_lossy().to_string(),
        selected_count,
        applied_count: links.len() as i64,
        healthy_count: healthy,
        game_running,
        links_dir_exists,
        symlink_available,
        hardlink_available,
        blocked_reason,
        checked_group_ids,
        links,
    })
}

/// 按勾选分组预览按需启动集合：返回直接选择的包和递归依赖包，
/// 并标记每个包当前是否已经有链接。不会修改选择集、链接或磁盘。
#[tauri::command(async)]
pub fn od_preview_groups(
    state: State<'_, AppState>,
    game_id: String,
    group_ids: Vec<String>,
) -> Result<OdSelectionPreview, String> {
    let mut conn = state.db.lock();
    let game = db::get_game(&conn, &game_id)
        .map_err(err)?
        .ok_or_else(|| "游戏本体不存在".to_string())?;
    db::resolve_dependencies(&mut conn, &game_id).map_err(err)?;
    let addon_dir = addon_packages_dir_for(&game.root_dir);
    let links_dir = links_dir_for(&game.root_dir);
    let addon_dir_exists = addon_dir.is_dir();
    let game_running = crate::commands::is_vam_running();
    // 预览可能在每次勾选分组时调用，不做链接能力探测（探测本身会在目录里创建临时链接）。
    // 链接能力与最终 blockedReason 由 od_status 提供，前端会做兜底。
    let blocked_reason = if game_running {
        Some("VaM 正在运行，按需启动操作已锁定".to_string())
    } else if !addon_dir_exists {
        Some(format!(
            "游戏目录缺少 AddonPackages: {}",
            addon_dir.display()
        ))
    } else {
        None
    };

    let mut roots = HashSet::new();
    for group_id in &group_ids {
        if !db::group_belongs_to_game(&conn, group_id, &game_id).map_err(err)? {
            return Err("分组不存在或不属于当前游戏".to_string());
        }
        roots.extend(db::group_package_ids(&conn, &game_id, group_id).map_err(err)?);
    }
    let root_ids: Vec<i64> = roots.iter().copied().collect();
    let (closure, missing_edges) = if root_ids.is_empty() {
        (Vec::new(), Vec::new())
    } else {
        db::compute_closure(&conn, &root_ids).map_err(err)?
    };
    let mut missing = Vec::new();
    let mut seen = HashSet::new();
    for edge in missing_edges {
        if seen.insert(edge.raw_ref.clone()) {
            missing.push(edge.raw_ref);
        }
    }

    let linked_ids: HashSet<i64> = {
        let mut stmt = conn
            .prepare("SELECT package_id FROM od_links WHERE game_id = ?1")
            .map_err(err)?;
        let rows = stmt
            .query_map(params![game_id], |row| row.get::<_, i64>(0))
            .map_err(err)?;
        rows.collect::<rusqlite::Result<HashSet<_>>>()
            .map_err(err)?
    };
    let summaries = db::get_summaries_by_ids(&conn, &closure).map_err(err)?;
    let root_set: HashSet<i64> = root_ids.iter().copied().collect();
    let mut root_packages = Vec::new();
    let mut dependency_packages = Vec::new();
    let mut linked_count = 0_i64;
    for summary in summaries {
        let linked = linked_ids.contains(&summary.id);
        if linked {
            linked_count += 1;
        }
        let item = OdPreviewPackage { summary, linked };
        if root_set.contains(&item.summary.id) {
            root_packages.push(item);
        } else {
            dependency_packages.push(item);
        }
    }
    let total = (root_packages.len() + dependency_packages.len()) as i64;
    let game_volume = volume_key(Path::new(&game.root_dir));
    let cross_volume_packages = root_packages
        .iter()
        .chain(dependency_packages.iter())
        .filter(|item| volume_key(Path::new(&item.summary.library_path)) != game_volume)
        .count() as i64;
    Ok(OdSelectionPreview {
        total,
        linked_count,
        root_packages,
        dependency_packages,
        missing,
        blocked_reason,
        links_dir: links_dir.to_string_lossy().to_string(),
        game_running,
        cross_volume_packages,
    })
}

#[tauri::command(async)]
pub fn od_selection(
    state: State<'_, AppState>,
    game_id: String,
) -> Result<Vec<PackageSummary>, String> {
    let conn = state.db.lock();
    let mut stmt = conn
        .prepare("SELECT package_id FROM od_selected WHERE game_id = ?1 ORDER BY added_at DESC")
        .map_err(err)?;
    let ids: Vec<i64> = stmt
        .query_map(params![game_id], |row| row.get(0))
        .map_err(err)?
        .collect::<rusqlite::Result<_>>()
        .map_err(err)?;
    drop(stmt);
    db::get_summaries_by_ids(&conn, &ids).map_err(err)
}

#[tauri::command(async)]
pub fn od_add_selection(
    state: State<'_, AppState>,
    game_id: String,
    package_ids: Vec<i64>,
) -> Result<i64, String> {
    let mut conn = state.db.lock();
    if db::get_game(&conn, &game_id).map_err(err)?.is_none() {
        return Err("游戏本体不存在".to_string());
    }
    let tx = conn.transaction().map_err(err)?;
    let timestamp = db::now();
    for chunk in package_ids.chunks(900) {
        let placeholders = std::iter::repeat("?")
            .take(chunk.len())
            .collect::<Vec<_>>()
            .join(",");
        let sql = format!(
            "SELECT p.id FROM packages p JOIN library_roots l ON l.id = p.root_id
             WHERE l.game_id = ?1 AND p.id IN ({placeholders})"
        );
        let mut values: Vec<rusqlite::types::Value> =
            vec![rusqlite::types::Value::Text(game_id.clone())];
        values.extend(chunk.iter().map(|id| rusqlite::types::Value::Integer(*id)));
        let mut stmt = tx.prepare(&sql).map_err(err)?;
        let ids: Vec<i64> = stmt
            .query_map(params_from_iter(values.iter()), |row| row.get(0))
            .map_err(err)?
            .collect::<rusqlite::Result<_>>()
            .map_err(err)?;
        drop(stmt);
        for id in ids {
            tx.execute(
                "INSERT OR IGNORE INTO od_selected(game_id, package_id, added_at) VALUES (?1, ?2, ?3)",
                params![game_id, id, timestamp],
            )
            .map_err(err)?;
        }
    }
    tx.commit().map_err(err)?;
    selected_total(&conn, &game_id).map_err(err)
}

#[tauri::command(async)]
pub fn od_remove_selection(
    state: State<'_, AppState>,
    game_id: String,
    package_ids: Vec<i64>,
) -> Result<i64, String> {
    let mut conn = state.db.lock();
    let tx = conn.transaction().map_err(err)?;
    for chunk in package_ids.chunks(900) {
        let placeholders = std::iter::repeat("?")
            .take(chunk.len())
            .collect::<Vec<_>>()
            .join(",");
        let sql = format!(
            "DELETE FROM od_selected WHERE game_id = ?1 AND package_id IN ({placeholders})"
        );
        let mut values: Vec<rusqlite::types::Value> =
            vec![rusqlite::types::Value::Text(game_id.clone())];
        values.extend(chunk.iter().map(|id| rusqlite::types::Value::Integer(*id)));
        tx.execute(&sql, params_from_iter(values.iter()))
            .map_err(err)?;
    }
    tx.commit().map_err(err)?;
    selected_total(&conn, &game_id).map_err(err)
}

#[tauri::command(async)]
pub fn od_clear_selection(state: State<'_, AppState>, game_id: String) -> Result<(), String> {
    let conn = state.db.lock();
    conn.execute(
        "DELETE FROM od_selected WHERE game_id = ?1",
        params![game_id],
    )
    .map_err(err)?;
    Ok(())
}

/// 把分组的直属包（不含子分组）及本地依赖合并进按需启动选择。
#[tauri::command(async)]
pub fn od_add_group_selection(
    state: State<'_, AppState>,
    game_id: String,
    group_id: String,
) -> Result<OdGroupAddReport, String> {
    let mut conn = state.db.lock();
    if !db::group_belongs_to_game(&conn, &group_id, &game_id).map_err(err)? {
        return Err("分组不存在".to_string());
    }
    let ids = db::group_package_ids(&conn, &game_id, &group_id).map_err(err)?;
    if ids.is_empty() {
        return Err("该分组还没有任何包，请先在资源库中多选并加入分组".to_string());
    }
    let (closure, missing_edges) = db::compute_closure(&conn, &ids).map_err(err)?;
    let timestamp = db::now();
    let tx = conn.transaction().map_err(err)?;
    for chunk in closure.chunks(900) {
        let placeholders = std::iter::repeat("?")
            .take(chunk.len())
            .collect::<Vec<_>>()
            .join(",");
        let sql = format!(
            "INSERT OR IGNORE INTO od_selected(game_id, package_id, added_at)
             SELECT ?1, p.id, ?2
             FROM packages p JOIN library_roots l ON l.id = p.root_id
             WHERE l.game_id = ?1 AND p.id IN ({placeholders})"
        );
        let mut values: Vec<rusqlite::types::Value> = vec![
            rusqlite::types::Value::Text(game_id.clone()),
            rusqlite::types::Value::Text(timestamp.clone()),
        ];
        values.extend(chunk.iter().map(|id| rusqlite::types::Value::Integer(*id)));
        tx.execute(&sql, params_from_iter(values.iter()))
            .map_err(err)?;
    }
    tx.commit().map_err(err)?;

    let mut missing: Vec<String> = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();
    for edge in missing_edges {
        if seen.insert(edge.raw_ref.clone()) {
            missing.push(edge.raw_ref);
        }
    }
    Ok(OdGroupAddReport {
        total: selected_total(&conn, &game_id).map_err(err)?,
        missing,
    })
}

/// 勾选分组后立即全量同步：选择集恰好等于所选分组的直属包（不含子分组）及递归依赖，
/// 已应用链接也重建为同一集合，取消勾选的分组所产生的旧链接会被清理。
#[tauri::command(async)]
pub fn od_sync_groups(
    app: AppHandle,
    state: State<'_, AppState>,
    game_id: String,
    group_ids: Vec<String>,
) -> Result<OdGroupSyncReport, String> {
    if crate::commands::is_vam_running() {
        return Err("VaM 正在运行，无法同步按需启动链接".to_string());
    }
    let log_dir = state.dirs.logs_path();
    log_od(&log_dir, &format!("同步开始，分组 {} 个", group_ids.len()));
    let mut conn = state.db.lock();
    db::resolve_dependencies(&mut conn, &game_id).map_err(err)?;
    let mut roots = HashSet::new();
    for group_id in &group_ids {
        if !db::group_belongs_to_game(&conn, group_id, &game_id).map_err(err)? {
            return Err("分组不存在或不属于当前游戏".to_string());
        }
        roots.extend(db::group_package_ids(&conn, &game_id, group_id).map_err(err)?);
    }
    let root_ids: Vec<i64> = roots.iter().copied().collect();
    let (closure, missing_edges) = if root_ids.is_empty() {
        (Vec::new(), Vec::new())
    } else {
        db::compute_closure(&conn, &root_ids).map_err(err)?
    };
    let mut missing = Vec::new();
    let mut seen = HashSet::new();
    for edge in missing_edges {
        if seen.insert(edge.raw_ref.clone()) {
            missing.push(edge.raw_ref);
        }
    }

    log_od(
        &log_dir,
        &format!(
            "依赖闭包 {} 个，缺失引用 {} 个",
            closure.len(),
            missing.len()
        ),
    );

    let tx = conn.transaction().map_err(err)?;
    tx.execute(
        "DELETE FROM od_selected WHERE game_id = ?1",
        params![game_id],
    )
    .map_err(err)?;
    let timestamp = db::now();
    for chunk in closure.chunks(900) {
        let placeholders = std::iter::repeat("?")
            .take(chunk.len())
            .collect::<Vec<_>>()
            .join(",");
        let sql = format!(
            "INSERT OR IGNORE INTO od_selected(game_id, package_id, added_at)
             SELECT ?1, p.id, ?2 FROM packages p JOIN library_roots l ON l.id = p.root_id
             WHERE l.game_id = ?1 AND p.id IN ({placeholders})"
        );
        let mut values: Vec<rusqlite::types::Value> = vec![
            rusqlite::types::Value::Text(game_id.clone()),
            rusqlite::types::Value::Text(timestamp.clone()),
        ];
        values.extend(chunk.iter().map(|id| rusqlite::types::Value::Integer(*id)));
        tx.execute(&sql, params_from_iter(values.iter()))
            .map_err(err)?;
    }
    log_od(&log_dir, "选择集写入完成，开始应用链接");
    // 用 catch_unwind 兜底：内部 panic 必须回滚事务并把错误交还前端，
    // 否则命令线程静默死掉，界面会永远停在「正在同步」。
    let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        apply_current_selection(&tx, &game_id, &roots, Some(&app))
    }));
    match outcome {
        Ok(Ok(mut applied)) => {
            log_od(
                &log_dir,
                &format!(
                    "链接应用完成：新建 {} 复用 {} 清理 {}",
                    applied.created, applied.kept, applied.removed
                ),
            );
            applied.warnings.extend(
                missing
                    .iter()
                    .map(|reference| format!("本地缺少依赖：{reference}")),
            );
            log_od(&log_dir, "提交事务");
            tx.commit().map_err(err)?;
            log_od(&log_dir, "提交完成");
            Ok(OdGroupSyncReport {
                total: selected_total(&conn, &game_id).map_err(err)?,
                missing,
                applied,
            })
        }
        Ok(Err(error)) => {
            log_od(&log_dir, &format!("链接应用失败：{error}"));
            let _ = tx.rollback();
            Err(error)
        }
        Err(payload) => {
            let message = panic_text(payload.as_ref());
            log_od(&log_dir, &format!("内部 panic：{message}"));
            let _ = tx.rollback();
            log_od(&log_dir, "已回滚");
            Err(format!("同步过程内部错误：{message}"))
        }
    }
}

/// 仅保存分组勾选结果，不触碰磁盘链接；勾选/取消分组时自动调用。
#[tauri::command(async)]
pub fn od_save_groups(
    state: State<'_, AppState>,
    game_id: String,
    group_ids: Vec<String>,
) -> Result<(), String> {
    let conn = state.db.lock();
    if db::get_game(&conn, &game_id).map_err(err)?.is_none() {
        return Err("游戏本体不存在".to_string());
    }
    let mut valid = Vec::with_capacity(group_ids.len());
    for group_id in group_ids {
        if db::group_belongs_to_game(&conn, &group_id, &game_id).map_err(err)? {
            valid.push(group_id);
        }
    }
    db::set_setting(
        &conn,
        &format!("od_group_ids:{game_id}"),
        &serde_json::to_string(&valid).map_err(err)?,
    )
    .map_err(err)?;
    Ok(())
}

struct ExistingLink {
    id: String,
    link_path: String,
    target_path: String,
}

/// VaM 把 VAR 内部文件的收藏记录为
/// `<游戏>/AddonPackagesFilePrefs/<包名>/<包内路径>.fav`。
fn favorites_prefs_root(game_root: &str) -> PathBuf {
    Path::new(game_root).join("AddonPackagesFilePrefs")
}

/// 包文件名（含 .var / .var.disabled 后缀）对应的收藏偏好目录名。
/// 后缀判断必须按字节比较：文件名含中文时，`len - 后缀长度` 可能落在汉字的字节中间，
/// 直接切片会 panic（start byte index N is not a char boundary）。
fn package_folder_name(file_name: &str) -> &str {
    let mut stem = file_name;
    for suffix in [".disabled", ".var"] {
        let suffix_bytes = suffix.as_bytes();
        let len = stem.len();
        if len >= suffix_bytes.len()
            && stem.as_bytes()[len - suffix_bytes.len()..].eq_ignore_ascii_case(suffix_bytes)
        {
            stem = &stem[..len - suffix_bytes.len()];
        }
    }
    stem
}

/// 优先复用 VaM 已创建的偏好目录（大小写不敏感），避免同一包出现两个目录。
/// `cached_dirs` 是 prefs_root 下目录的一次性快照，避免每个场景都重新扫一遍磁盘。
fn resolve_pref_folder(
    prefs_root: &Path,
    cached_dirs: &HashMap<String, String>,
    folder: &str,
) -> String {
    if prefs_root.join(folder).is_dir() {
        return folder.to_string();
    }
    if let Some(existing) = cached_dirs.get(&folder.to_lowercase()) {
        return existing.clone();
    }
    folder.to_string()
}

/// 读取偏好根目录下的目录名快照（小写 -> 实际名称）。
fn snapshot_pref_dirs(prefs_root: &Path) -> HashMap<String, String> {
    let mut map = HashMap::new();
    if let Ok(entries) = std::fs::read_dir(prefs_root) {
        for entry in entries.flatten() {
            if !entry.file_type().map(|kind| kind.is_dir()).unwrap_or(false) {
                continue;
            }
            let name = entry.file_name().to_string_lossy().to_string();
            map.insert(name.to_lowercase(), name);
        }
    }
    map
}

/// 同步 VaM 收藏标记：只收藏直接勾选分组的场景包，依赖包不收藏；
/// 只清理工具自己创建的标记，用户在 VaM 里手动收藏的不受影响。
fn sync_favorites(
    conn: &rusqlite::Connection,
    game_id: &str,
    game_root: &str,
    root_ids: &HashSet<i64>,
    report: &mut OdApplyReport,
    app: Option<&AppHandle>,
) -> Result<(), String> {
    let prefs_root = favorites_prefs_root(game_root);
    let pref_dirs = snapshot_pref_dirs(&prefs_root);
    let mut desired: HashMap<String, i64> = HashMap::new();
    let mut roots: Vec<i64> = root_ids.iter().copied().collect();
    roots.sort_unstable();
    for chunk in roots.chunks(900) {
        let placeholders = std::iter::repeat("?")
            .take(chunk.len())
            .collect::<Vec<_>>()
            .join(",");
        let sql = format!(
            "SELECT p.id, p.file_name, ci.internal_path
             FROM packages p JOIN content_items ci ON ci.package_id = p.id
             WHERE p.id IN ({placeholders})
               AND ci.item_type = 'scene'
               AND ci.internal_path LIKE 'Saves/scene/%'
               AND lower(ci.internal_path) LIKE '%.json'"
        );
        let mut stmt = conn.prepare(&sql).map_err(err)?;
        let mut values: Vec<rusqlite::types::Value> = Vec::with_capacity(chunk.len());
        values.extend(chunk.iter().map(|id| rusqlite::types::Value::Integer(*id)));
        let rows = stmt
            .query_map(params_from_iter(values.iter()), |row| {
                Ok((
                    row.get::<_, i64>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                ))
            })
            .map_err(err)?
            .collect::<rusqlite::Result<Vec<_>>>()
            .map_err(err)?;
        drop(stmt);
        for (package_id, file_name, internal_path) in rows {
            let folder = resolve_pref_folder(&prefs_root, &pref_dirs, package_folder_name(&file_name));
            let marker = prefs_root
                .join(&folder)
                .join(format!("{}.fav", internal_path.replace('/', "\\")));
            desired.insert(marker.to_string_lossy().to_string(), package_id);
        }
    }

    emit_apply_progress(app, "收藏清单", desired.len(), desired.len(), "");
    let existing: Vec<String> = {
        let mut stmt = conn
            .prepare("SELECT marker_path FROM od_favorites WHERE game_id = ?1")
            .map_err(err)?;
        let rows = stmt
            .query_map(params![game_id], |row| row.get::<_, String>(0))
            .map_err(err)?
            .collect::<rusqlite::Result<Vec<_>>>()
            .map_err(err)?;
        rows
    };
    for marker in existing {
        if desired.contains_key(&marker) {
            continue;
        }
        if std::fs::remove_file(&marker).is_ok() {
            report.favorites_removed += 1;
        }
        conn.execute(
            "DELETE FROM od_favorites WHERE game_id = ?1 AND marker_path = ?2",
            params![game_id, &marker],
        )
        .map_err(err)?;
    }

    let timestamp = db::now();
    let total = desired.len();
    let mut written = 0usize;
    for (marker, package_id) in &desired {
        written += 1;
        if written % 100 == 0 || written == total {
            emit_apply_progress(app, "写入收藏", written, total, marker);
        }
        let path = Path::new(marker);
        if path.is_file() {
            continue;
        }
        if let Some(parent) = path.parent() {
            if let Err(error) = std::fs::create_dir_all(parent) {
                report
                    .warnings
                    .push(format!("创建收藏目录失败 {}: {error}", parent.display()));
                continue;
            }
        }
        if let Err(error) = std::fs::File::create(path) {
            report
                .warnings
                .push(format!("写入收藏标记失败 {}: {error}", path.display()));
            continue;
        }
        report.favorites_added += 1;
        conn.execute(
            "INSERT OR IGNORE INTO od_favorites(game_id, package_id, marker_path, created_at)
             VALUES (?1, ?2, ?3, ?4)",
            params![game_id, package_id, marker, timestamp],
        )
        .map_err(err)?;
    }
    Ok(())
}

/// 从已保存的分组勾选设置还原“直接选择”的包集合（直属包，不含子分组），用于收藏同步。
fn checked_group_root_ids(
    conn: &rusqlite::Connection,
    game_id: &str,
) -> Result<HashSet<i64>, String> {
    let raw = db::get_setting(conn, &format!("od_group_ids:{game_id}")).map_err(err)?;
    let group_ids: Vec<String> = raw
        .as_deref()
        .and_then(|text| serde_json::from_str(text).ok())
        .unwrap_or_default();
    let mut roots = HashSet::new();
    for group_id in group_ids {
        if db::group_belongs_to_game(conn, &group_id, game_id).map_err(err)? {
            roots.extend(db::group_package_ids(conn, game_id, &group_id).map_err(err)?);
        }
    }
    Ok(roots)
}

/// 移除本工具写入的全部收藏标记，返回实际删除的文件数。
fn clear_favorites(conn: &rusqlite::Connection, game_id: &str) -> Result<i64, String> {
    let markers: Vec<String> = {
        let mut stmt = conn
            .prepare("SELECT marker_path FROM od_favorites WHERE game_id = ?1")
            .map_err(err)?;
        let rows = stmt
            .query_map(params![game_id], |row| row.get::<_, String>(0))
            .map_err(err)?
            .collect::<rusqlite::Result<Vec<_>>>()
            .map_err(err)?;
        rows
    };
    let mut removed = 0;
    for marker in markers {
        if std::fs::remove_file(&marker).is_ok() {
            removed += 1;
        }
    }
    conn.execute(
        "DELETE FROM od_favorites WHERE game_id = ?1",
        params![game_id],
    )
    .map_err(err)?;
    Ok(removed)
}

struct PlanItem {
    package_id: i64,
    file_name: String,
    target: PathBuf,
    link_path: PathBuf,
}

#[tauri::command(async)]
pub fn od_apply(
    app: AppHandle,
    state: State<'_, AppState>,
    game_id: String,
) -> Result<OdApplyReport, String> {
    if crate::commands::is_vam_running() {
        return Err("VaM 正在运行，无法应用按需启动计划".to_string());
    }
    let conn = state.db.lock();
    let roots = checked_group_root_ids(&conn, &game_id)?;
    let log_dir = state.dirs.logs_path();
    log_od(&log_dir, "应用当前选择开始");
    let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        apply_current_selection(&conn, &game_id, &roots, Some(&app))
    }));
    match outcome {
        Ok(result) => {
            log_od(&log_dir, "应用当前选择结束");
            result
        }
        Err(payload) => {
            let message = panic_text(payload.as_ref());
            log_od(&log_dir, &format!("应用当前选择内部 panic：{message}"));
            Err(format!("同步过程内部错误：{message}"))
        }
    }
}

/// 按当前 od_selected 全量重建链接；选择集已包含递归依赖。
/// `root_ids` 是直接勾选分组的包，用于同步 VaM 收藏（依赖包不收藏）。
fn apply_current_selection(
    conn: &rusqlite::Connection,
    game_id: &str,
    root_ids: &HashSet<i64>,
    app: Option<&AppHandle>,
) -> Result<OdApplyReport, String> {
    let game = db::get_game(conn, game_id)
        .map_err(err)?
        .ok_or_else(|| "游戏本体不存在".to_string())?;
    let addon_dir = addon_packages_dir_for(&game.root_dir);
    if !addon_dir.is_dir() {
        return Err(format!(
            "游戏 AddonPackages 目录不存在: {}",
            addon_dir.display()
        ));
    }
    let links_dir = links_dir_for(&game.root_dir);
    std::fs::create_dir_all(&links_dir)
        .map_err(|error| format!("创建链接目录失败 {}: {error}", links_dir.display()))?;

    let rows: Vec<(i64, String, String, String, String)> = {
        let mut stmt = conn
            .prepare(
                "SELECT p.id, p.file_name, l.path, p.rel_path, p.status
                 FROM od_selected s
                 JOIN packages p ON p.id = s.package_id
                 JOIN library_roots l ON l.id = p.root_id
                 WHERE s.game_id = ?1",
            )
            .map_err(err)?;
        let rows = stmt
            .query_map(params![game_id], |row| {
                Ok((
                    row.get::<_, i64>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                    row.get::<_, String>(3)?,
                    row.get::<_, String>(4)?,
                ))
            })
            .map_err(err)?
            .collect::<rusqlite::Result<Vec<_>>>()
            .map_err(err)?;
        rows
    };
    // 允许空选择：供“取消全部分组后同步”使用，作用是清理全部已管理链接。

    let mut problems: Vec<String> = Vec::new();
    let mut plan: Vec<PlanItem> = Vec::new();
    let mut by_name: HashMap<String, String> = HashMap::new();
    for (package_id, file_name, root, rel_path, status) in rows {
        if status == "missing" {
            problems.push(format!("{file_name} 已不在磁盘上"));
            continue;
        }
        let target = Path::new(&root).join(rel_path.replace('/', "\\"));
        if !target.is_file() {
            problems.push(format!("目标文件不存在: {}", target.display()));
            continue;
        }
        let name_key = file_name.to_lowercase();
        if let Some(previous) = by_name.insert(name_key, file_name.clone()) {
            problems.push(format!(
                "所选包文件名重复：{previous} 与 {file_name}，请移除其中一个"
            ));
            continue;
        }
        plan.push(PlanItem {
            package_id,
            file_name: file_name.clone(),
            target,
            link_path: links_dir.join(&file_name),
        });
    }

    // 硬链接合并后的别名副本不在资源库展示；保留项被链接时，把别名以原文件名一并链接进游戏目录，
    // 保证依赖仍能按原文件名解析。
    let aliases = crate::commands::load_hardlink_aliases(conn, game_id).unwrap_or_default();
    if !aliases.is_empty() {
        let planned: HashSet<i64> = plan.iter().map(|item| item.package_id).collect();
        for (alias_id, keep_id) in &aliases {
            if alias_id == keep_id || planned.contains(alias_id) || !planned.contains(keep_id) {
                continue;
            }
            let Some((root, rel_path, file_name, status)) =
                db::package_file_path(conn, *alias_id).map_err(err)?
            else {
                continue;
            };
            if status == "missing" {
                continue;
            }
            let target = root.join(rel_path.replace('/', "\\"));
            if !target.is_file() {
                continue;
            }
            let name_key = file_name.to_lowercase();
            if let Some(previous) = by_name.insert(name_key, file_name.clone()) {
                problems.push(format!(
                    "别名包文件名重复：{previous} 与 {file_name}，已跳过"
                ));
                continue;
            }
            plan.push(PlanItem {
                package_id: *alias_id,
                link_path: links_dir.join(&file_name),
                file_name,
                target,
            });
        }
    }

    // 跨盘链接无法使用硬链接，只能创建符号链接（mklink），需要管理员或开发者模式。
    // 提前探测，避免创建到一半失败再回滚。
    let links_volume = volume_key(&links_dir);
    let cross_volume_count = plan
        .iter()
        .filter(|item| volume_key(&item.target) != links_volume)
        .count();
    if cross_volume_count > 0 && !probe_symlink(&links_dir) {
        return Err(format!(
            "本次同步有 {cross_volume_count} 个包与游戏不在同一盘符，跨盘链接只能使用符号链接（mklink），\
             当前没有创建符号链接的权限。请以管理员身份重启本程序后重试"
        ));
    }

    let existing: Vec<(String, i64, String, String, String)> = {
        let mut stmt = conn
            .prepare(
                "SELECT id, package_id, link_path, target_path, link_kind
                 FROM od_links WHERE game_id = ?1",
            )
            .map_err(err)?;
        let rows = stmt
            .query_map(params![game_id], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, i64>(1)?,
                    row.get::<_, String>(2)?,
                    row.get::<_, String>(3)?,
                    row.get::<_, String>(4)?,
                ))
            })
            .map_err(err)?
            .collect::<rusqlite::Result<Vec<_>>>()
            .map_err(err)?;
        rows
    };

    let plan_by_package: HashMap<i64, &PlanItem> =
        plan.iter().map(|item| (item.package_id, item)).collect();
    let mut existing_by_package: HashMap<i64, ExistingLink> = HashMap::new();
    let mut existing_by_path: HashMap<String, (String, i64)> = HashMap::new();
    for (id, package_id, link_path, target_path, _kind) in &existing {
        existing_by_package.insert(
            *package_id,
            ExistingLink {
                id: id.clone(),
                link_path: link_path.clone(),
                target_path: target_path.clone(),
            },
        );
        existing_by_path.insert(link_path.to_lowercase(), (id.clone(), *package_id));
    }

    // 除数据库记录的链接外，也清理残留的符号链接；普通 .var 副本无法证明是链接，必须保留并报错。
    let desired_names: HashSet<String> = plan
        .iter()
        .map(|item| item.file_name.to_lowercase())
        .collect();
    let mut unmanaged_symlinks: Vec<PathBuf> = Vec::new();
    let entries = std::fs::read_dir(&links_dir)
        .map_err(|error| format!("读取链接目录失败: {error}"))?;
    for entry in entries {
        let entry = entry.map_err(|error| error.to_string())?;
        let path = entry.path();
        let Some(name) = path.file_name().and_then(|value| value.to_str()) else {
            continue;
        };
        let lower = name.to_lowercase();
        if !(lower.ends_with(".var") || lower.ends_with(".var.disabled"))
            || desired_names.contains(&lower)
        {
            continue;
        }
        if existing_by_path.contains_key(&path.to_string_lossy().to_lowercase()) {
            continue;
        }
        if path
            .symlink_metadata()
            .map(|meta| meta.file_type().is_symlink())
            .unwrap_or(false)
        {
            unmanaged_symlinks.push(path);
        } else {
            problems.push(format!(
                "链接目录存在无关实体文件，无法确认是链接，已保留：{}",
                path.display()
            ));
        }
    }

    let mut kept_rows: HashSet<String> = HashSet::new();
    let mut convert_rows: HashSet<String> = HashSet::new();
    let mut stale_rows: Vec<ExistingLink> = Vec::new();
    for (id, package_id, link_path, target_path, _kind) in &existing {
        let row = ExistingLink {
            id: id.clone(),
            link_path: link_path.clone(),
            target_path: target_path.clone(),
        };
        let Some(item) = plan_by_package.get(package_id) else {
            stale_rows.push(row);
            continue;
        };
        if !same_path(Path::new(link_path), &item.link_path)
            || !same_path(Path::new(target_path), &item.target)
        {
            stale_rows.push(row);
            continue;
        }
        let link = Path::new(link_path);
        let Ok(meta) = link.symlink_metadata() else {
            stale_rows.push(row);
            continue;
        };
        if link_points_to(link, &item.target) {
            let cross_volume = volume_key(&item.target) != links_volume;
            if meta.file_type().is_symlink() && !cross_volume {
                // 同卷旧符号链接在本次同步中替换为硬链接。
                convert_rows.insert(id.clone());
            } else {
                kept_rows.insert(id.clone());
            }
        } else {
            problems.push(format!("链接位置存在与记录不符的文件: {}", link.display()));
        }
    }

    let stale_ids: HashSet<&str> = stale_rows.iter().map(|row| row.id.as_str()).collect();
    for item in &plan {
        if let Some(row) = existing_by_package.get(&item.package_id) {
            if kept_rows.contains(&row.id) || convert_rows.contains(&row.id) {
                continue;
            }
        }
        let key = item.link_path.to_string_lossy().to_lowercase();
        match existing_by_path.get(&key) {
            Some((row_id, _owner)) => {
                if !stale_ids.contains(row_id.as_str()) {
                    problems.push(format!("链接位置已被占用: {}", item.link_path.display()));
                }
            }
            None => {
                if item.link_path.symlink_metadata().is_ok() {
                    // 符号链接可以安全替换；实体文件只有内容与目标完全一致时才允许复用。
                    let acceptable = match symlink_points_to(&item.link_path, &item.target) {
                        Some(_) => true,
                        None => files_identical(&item.link_path, &item.target).unwrap_or(false),
                    };
                    if !acceptable {
                        problems.push(format!(
                            "链接目录已存在同名文件: {}",
                            item.link_path.display()
                        ));
                    }
                }
            }
        }
    }
    if !problems.is_empty() {
        return Err(problems.join("；"));
    }

    let mut report = OdApplyReport::default();

    emit_apply_progress(
        app,
        "清理旧链接",
        0,
        stale_rows.len() + unmanaged_symlinks.len(),
        "",
    );
    for path in &unmanaged_symlinks {
        std::fs::remove_file(path)
            .map_err(|error| format!("清理残留符号链接失败 {}: {error}", path.display()))?;
        report.removed += 1;
    }

    // 1) 清理不再需要的旧链接（还原语义，安全可重试）
    for row in &stale_rows {
        let link = Path::new(&row.link_path);
        let target = Path::new(&row.target_path);
        match remove_tool_link(link, target) {
            Ok(true) => {
                report.removed += 1;
                conn.execute("DELETE FROM od_links WHERE id = ?1", params![row.id])
                    .map_err(err)?;
            }
            Ok(false) => {
                conn.execute("DELETE FROM od_links WHERE id = ?1", params![row.id])
                    .map_err(err)?;
            }
            Err(error) => {
                return Err(format!(
                    "清理旧链接失败，已中止应用（未创建任何新链接）: {error}"
                ));
            }
        }
    }

    // 2) 逐个创建链接：同卷优先硬链接，跨盘只能符号链接；全部失败则回滚本次创建
    let mut created: Vec<(PathBuf, String)> = Vec::new();
    let total = plan.len();
    // 创建链接是最耗时的一步，按时间节流汇报进度，让用户看到当前在处理哪个文件。
    let mut last_progress = std::time::Instant::now();
    for (index, item) in plan.iter().enumerate() {
        if last_progress.elapsed() > std::time::Duration::from_millis(150) {
            emit_apply_progress(app, "创建链接", index, total, &item.file_name);
            last_progress = std::time::Instant::now();
        }
        let cross_volume = volume_key(&item.target) != links_volume;
        if let Some(row) = existing_by_package.get(&item.package_id) {
            if kept_rows.contains(&row.id) {
                report.kept += 1;
                continue;
            }
            if convert_rows.contains(&row.id) {
                match replace_symlink_with_hardlink(&item.link_path, &item.target, &links_dir) {
                    Ok(true) => {
                        conn.execute(
                            "UPDATE od_links SET link_kind = 'hardlink', status = 'active' WHERE id = ?1",
                            params![row.id],
                        )
                        .map_err(err)?;
                        report.created += 1;
                        report.hardlinks += 1;
                    }
                    Ok(false) => {
                        // 同卷硬链接创建失败时保留原符号链接。
                        report.kept += 1;
                    }
                    Err(error) => {
                        return Err(format!(
                            "替换符号链接为硬链接失败 {}: {error}",
                            item.link_path.display()
                        ));
                    }
                }
                continue;
            }
            conn.execute("DELETE FROM od_links WHERE id = ?1", params![row.id])
                .map_err(err)?;
        }
        if let Some(points) = symlink_points_to(&item.link_path, &item.target) {
            if points {
                // 上次同步中断会留下“磁盘有链接、索引没有记录”的情况，这里补登记，
                // 否则状态页统计不到、还原也清理不到这些链接。
                let (kind, converted) = if cross_volume {
                    ("symlink", false)
                } else {
                    match replace_symlink_with_hardlink(&item.link_path, &item.target, &links_dir) {
                        Ok(true) => ("hardlink", true),
                        Ok(false) => ("symlink", false),
                        Err(error) => {
                            return Err(format!(
                                "替换符号链接为硬链接失败 {}: {error}",
                                item.link_path.display()
                            ));
                        }
                    }
                };
                conn.execute(
                    "INSERT OR IGNORE INTO od_links(id, game_id, package_id, link_path, target_path, link_kind, status, created_at)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, 'active', ?7)",
                    params![
                        uuid::Uuid::new_v4().to_string(),
                        game_id,
                        item.package_id,
                        item.link_path.to_string_lossy().to_string(),
                        item.target.to_string_lossy().to_string(),
                        kind,
                        db::now()
                    ],
                )
                .map_err(err)?;
                if converted {
                    report.created += 1;
                    report.hardlinks += 1;
                } else {
                    report.kept += 1;
                }
                continue;
            }
            // 不指向目标的旧符号链接直接替换，不会丢失实际数据。
            std::fs::remove_file(&item.link_path)
                .map_err(|error| format!("清理旧链接失败 {}: {error}", item.link_path.display()))?;
        } else if item.link_path.exists() {
            // 已存在内容完全一致的同名实体文件：直接复用，不重复创建链接。
            report.kept += 1;
            continue;
        }
        let link_id = uuid::Uuid::new_v4().to_string();
        conn.execute(
            "INSERT INTO od_links(id, game_id, package_id, link_path, target_path, link_kind, status, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5, 'symlink', 'pending', ?6)",
            params![
                link_id,
                game_id,
                item.package_id,
                item.link_path.to_string_lossy().to_string(),
                item.target.to_string_lossy().to_string(),
                db::now()
            ],
        )
        .map_err(err)?;
        let (kind, create_result) =
            create_preferred_link(&item.target, &item.link_path, cross_volume);
        match create_result {
            Ok(()) => {
                conn.execute(
                    "UPDATE od_links SET link_kind = ?1, status = 'active' WHERE id = ?2",
                    params![kind, link_id],
                )
                .map_err(err)?;
                report.created += 1;
                if kind == "symlink" {
                    report.symlinks += 1;
                } else {
                    report.hardlinks += 1;
                }
                created.push((item.link_path.clone(), link_id));
            }
            Err(error) => {
                for (path, id) in &created {
                    let _ = std::fs::remove_file(path);
                    let _ = conn.execute("DELETE FROM od_links WHERE id = ?1", params![id]);
                }
                let _ = conn.execute("DELETE FROM od_links WHERE id = ?1", params![link_id]);
                let _ = std::fs::remove_file(&item.link_path);
                let kind_hint = if cross_volume {
                    "跨盘链接只能使用符号链接（mklink），当前权限不足，请以管理员身份重启本程序后重试"
                } else if report.symlinks + report.hardlinks > 0 {
                    "该文件可能由其他 Windows 账户创建、当前账户没有写权限，请以管理员身份重启本程序后重试"
                } else {
                    "同盘创建硬链接失败，回退创建符号链接也失败；请确认目标与链接目录在同一 NTFS 分区且有写权限，必要时以管理员身份重启本程序后重试"
                };
                return Err(format!(
                    "创建链接失败，已回滚本次应用: {}（{}；系统错误: {}；文件位置: {}）",
                    item.file_name,
                    kind_hint,
                    error,
                    item.target.display()
                ));
            }
        }
    }

    // 3) 同步收藏：只收藏真正链接成功且直接勾选分组的场景包，依赖包不收藏。
    emit_apply_progress(app, "同步收藏", total, total, "");
    let planned_ids: HashSet<i64> = plan.iter().map(|item| item.package_id).collect();
    let planned_roots: HashSet<i64> = root_ids.intersection(&planned_ids).copied().collect();
    sync_favorites(conn, game_id, &game.root_dir, &planned_roots, &mut report, app)?;
    emit_apply_progress(app, "完成", total, total, "");

    Ok(report)
}

#[tauri::command(async)]
pub fn od_restore(state: State<'_, AppState>, game_id: String) -> Result<OdRestoreReport, String> {
    if crate::commands::is_vam_running() {
        return Err("VaM 正在运行，无法还原按需启动链接".to_string());
    }
    let conn = state.db.lock();
    let mut stmt = conn
        .prepare("SELECT id, link_path, target_path FROM od_links WHERE game_id = ?1")
        .map_err(err)?;
    let rows: Vec<(String, String, String)> = stmt
        .query_map(params![game_id], |row| {
            Ok((row.get(0)?, row.get(1)?, row.get(2)?))
        })
        .map_err(err)?
        .collect::<rusqlite::Result<_>>()
        .map_err(err)?;
    drop(stmt);

    let mut report = OdRestoreReport::default();
    for (id, link_path, target_path) in rows {
        match remove_tool_link(Path::new(&link_path), Path::new(&target_path)) {
            Ok(true) => {
                report.removed += 1;
                conn.execute("DELETE FROM od_links WHERE id = ?1", params![id])
                    .map_err(err)?;
            }
            Ok(false) => {
                report.already_missing += 1;
                conn.execute("DELETE FROM od_links WHERE id = ?1", params![id])
                    .map_err(err)?;
            }
            Err(error) => report.warnings.push(error.to_string()),
        }
    }
    // 还原语义：连同工具写入的收藏标记一起移除。
    report.favorites_removed = clear_favorites(&conn, &game_id)?;
    Ok(report)
}

pub(crate) fn remove_links_for_package(
    conn: &rusqlite::Connection,
    package_id: i64,
) -> anyhow::Result<()> {
    let mut stmt =
        conn.prepare("SELECT id, link_path, target_path FROM od_links WHERE package_id = ?1")?;
    let rows: Vec<(String, String, String)> = stmt
        .query_map(params![package_id], |row| {
            Ok((row.get(0)?, row.get(1)?, row.get(2)?))
        })?
        .collect::<rusqlite::Result<_>>()?;
    drop(stmt);
    for (id, link_path, target_path) in rows {
        match remove_tool_link(Path::new(&link_path), Path::new(&target_path)) {
            Ok(_) => {
                conn.execute("DELETE FROM od_links WHERE id = ?1", params![id])?;
            }
            Err(error) => {
                anyhow::bail!("无法移除按需启动链接: {error}");
            }
        }
    }
    conn.execute(
        "DELETE FROM od_selected WHERE package_id = ?1",
        params![package_id],
    )?;
    // 一并清理该包由工具写入的收藏标记。
    let markers: Vec<String> = {
        let mut stmt = conn.prepare("SELECT marker_path FROM od_favorites WHERE package_id = ?1")?;
        let rows = stmt.query_map(params![package_id], |row| row.get::<_, String>(0))?;
        rows.collect::<rusqlite::Result<Vec<_>>>()?
    };
    for marker in &markers {
        let _ = std::fs::remove_file(marker);
    }
    conn.execute(
        "DELETE FROM od_favorites WHERE package_id = ?1",
        params![package_id],
    )?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn package_folder_strips_var_suffix() {
        assert_eq!(package_folder_name("Author.Pack.1.var"), "Author.Pack.1");
        assert_eq!(package_folder_name("Author.Pack.1.VAR"), "Author.Pack.1");
        assert_eq!(
            package_folder_name("Author.Pack.1.var.disabled"),
            "Author.Pack.1"
        );
        assert_eq!(package_folder_name("Author.Pack.1"), "Author.Pack.1");
    }

    #[test]
    fn package_folder_handles_chinese_names() {
        // 中文包名会让按字节切片落在字符中间，这里确保不 panic 且后缀正常剥离。
        assert_eq!(
            package_folder_name("卡卡雷亚.红色.var"),
            "卡卡雷亚.红色"
        );
        assert_eq!(
            package_folder_name("卡卡雷亚.红色.var.disabled"),
            "卡卡雷亚.红色"
        );
        assert_eq!(package_folder_name("卡卡雷亚.红色"), "卡卡雷亚.红色");
    }

    #[test]
    fn favorite_marker_follows_vam_layout() {
        let prefs = favorites_prefs_root(r"C:\Games\VaM");
        let marker = prefs
            .join("Author.Pack.1")
            .join(format!("{}.fav", "Saves/scene/Releases/Just A Hand.json".replace('/', "\\")));
        assert_eq!(
            marker,
            Path::new(
                r"C:\Games\VaM\AddonPackagesFilePrefs\Author.Pack.1\Saves\scene\Releases\Just A Hand.json.fav"
            )
        );
    }
}

#[cfg(test)]
mod favorites_sync_tests {
    use super::*;

    fn insert_package(conn: &rusqlite::Connection, key: &str, file: &str, now: &str) -> i64 {
        conn.execute(
            "INSERT INTO packages(package_key, root_id, rel_path, file_name, first_seen_at, scanned_at)
             VALUES (?1, 'l1', ?2, ?2, ?3, ?3)",
            params![key, file, now],
        )
        .unwrap();
        conn.last_insert_rowid()
    }

    #[test]
    fn sync_favorites_follows_root_scenes_and_preserves_user_favorites() {
        let base = std::env::temp_dir().join(format!("vam-od-fav-{}", uuid::Uuid::new_v4()));
        let conn = crate::db::open(&base.join("data.db")).expect("open temp db");
        let game_root = base.join("game");
        let library = base.join("lib");
        std::fs::create_dir_all(game_root.join("AddonPackages")).unwrap();
        std::fs::create_dir_all(&library).unwrap();
        std::fs::write(library.join("Author.Test.1.var"), b"root").unwrap();
        std::fs::write(library.join("Dep.Pack.2.var"), b"dep").unwrap();

        let now = crate::db::now();
        conn.execute(
            "INSERT INTO game_installs(id, name, exe_path, root_dir, launch_entry, created_at, updated_at)
             VALUES ('g1', 'g', ?1, ?2, ?1, ?3, ?3)",
            params![
                game_root.join("VaM.exe").to_string_lossy().to_string(),
                game_root.to_string_lossy().to_string(),
                now
            ],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO library_roots(id, game_id, path, kind, enabled, created_at)
             VALUES ('l1', 'g1', ?1, 'external', 1, ?2)",
            params![library.to_string_lossy().to_string(), now],
        )
        .unwrap();
        let root_pkg = insert_package(&conn, "k1", "Author.Test.1.var", &now);
        let dep_pkg = insert_package(&conn, "k2", "Dep.Pack.2.var", &now);
        for (pkg, path) in [
            (root_pkg, "Saves/scene/Releases/Test Scene.json"),
            (root_pkg, "Saves/scene/Releases/cover.jpg"),
            (dep_pkg, "Saves/scene/Dep Scene.json"),
        ] {
            conn.execute(
                "INSERT INTO content_items(package_id, internal_path, item_type, display_name)
                 VALUES (?1, ?2, 'scene', ?2)",
                params![pkg, path],
            )
            .unwrap();
        }
        for pkg in [root_pkg, dep_pkg] {
            conn.execute(
                "INSERT INTO od_selected(game_id, package_id, added_at) VALUES ('g1', ?1, ?2)",
                params![pkg, now],
            )
            .unwrap();
        }

        // 用户在 VaM 里手动收藏过的依赖场景，同步不得删除。
        let user_marker = game_root
            .join("AddonPackagesFilePrefs")
            .join("Dep.Pack.2")
            .join(r"Saves\scene\Dep Scene.json.fav");
        std::fs::create_dir_all(user_marker.parent().unwrap()).unwrap();
        std::fs::write(&user_marker, b"").unwrap();

        let roots: HashSet<i64> = [root_pkg].into_iter().collect();
        let report = apply_current_selection(&conn, "g1", &roots, None).unwrap();
        assert_eq!(report.created, 2, "根包与依赖包都应建链接");
        assert_eq!(report.favorites_added, 1, "只收藏根包的场景");
        let marker = game_root
            .join("AddonPackagesFilePrefs")
            .join("Author.Test.1")
            .join(r"Saves\scene\Releases\Test Scene.json.fav");
        assert!(marker.is_file(), "根包场景应写入收藏标记");
        assert!(user_marker.is_file(), "用户手动收藏应保留");
        let journal: i64 = conn
            .query_row("SELECT COUNT(*) FROM od_favorites", [], |row| row.get(0))
            .unwrap();
        assert_eq!(journal, 1);

        // 取消全部分组再同步：链接与工具写入的收藏一并清空。
        conn.execute("DELETE FROM od_selected", []).unwrap();
        let report = apply_current_selection(&conn, "g1", &HashSet::new(), None).unwrap();
        assert_eq!(report.removed, 2);
        assert_eq!(report.favorites_removed, 1);
        assert!(!marker.exists(), "同步清空后收藏标记应被移除");
        assert!(user_marker.is_file(), "用户手动收藏不受影响");
        let journal: i64 = conn
            .query_row("SELECT COUNT(*) FROM od_favorites", [], |row| row.get(0))
            .unwrap();
        assert_eq!(journal, 0);
        drop(conn);
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn sync_prefers_hardlink_and_converts_same_volume_symlink() {
        let base = std::env::temp_dir().join(format!("vam-od-link-{}", uuid::Uuid::new_v4()));
        let conn = crate::db::open(&base.join("data.db")).expect("open temp db");
        let game_root = base.join("game");
        let library = base.join("lib");
        let links_dir = game_root.join("AddonPackages").join("link");
        std::fs::create_dir_all(&links_dir).unwrap();
        std::fs::create_dir_all(&library).unwrap();
        let target = library.join("Author.Test.1.var");
        std::fs::write(&target, b"package-content").unwrap();

        let now = crate::db::now();
        conn.execute(
            "INSERT INTO game_installs(id, name, exe_path, root_dir, launch_entry, created_at, updated_at)
             VALUES ('g1', 'g', ?1, ?2, ?1, ?3, ?3)",
            params![
                game_root.join("VaM.exe").to_string_lossy().to_string(),
                game_root.to_string_lossy().to_string(),
                now
            ],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO library_roots(id, game_id, path, kind, enabled, created_at)
             VALUES ('l1', 'g1', ?1, 'external', 1, ?2)",
            params![library.to_string_lossy().to_string(), now],
        )
        .unwrap();
        let pkg = insert_package(&conn, "k1", "Author.Test.1.var", &now);
        conn.execute(
            "INSERT INTO od_selected(game_id, package_id, added_at) VALUES ('g1', ?1, ?2)",
            params![pkg, now],
        )
        .unwrap();

        let roots: HashSet<i64> = HashSet::new();
        let report = apply_current_selection(&conn, "g1", &roots, None).unwrap();
        assert_eq!(report.created, 1);
        assert_eq!(report.hardlinks, 1);
        assert_eq!(report.symlinks, 0);
        let link_path = links_dir.join("Author.Test.1.var");
        assert!(
            !link_path.symlink_metadata().unwrap().file_type().is_symlink(),
            "同卷应优先创建硬链接"
        );
        let kind: String = conn
            .query_row(
                "SELECT link_kind FROM od_links WHERE package_id = ?1",
                params![pkg],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(kind, "hardlink");

        // 模拟旧版本留下的同卷符号链接：再次同步应原位替换成硬链接。
        std::fs::remove_file(&link_path).unwrap();
        if std::os::windows::fs::symlink_file(&target, &link_path).is_ok() {
            conn.execute(
                "UPDATE od_links SET link_kind = 'symlink' WHERE package_id = ?1",
                params![pkg],
            )
            .unwrap();
            let report = apply_current_selection(&conn, "g1", &roots, None).unwrap();
            assert_eq!(report.hardlinks, 1, "旧符号链接应转换为硬链接");
            assert!(
                !link_path.symlink_metadata().unwrap().file_type().is_symlink(),
                "替换后应是硬链接"
            );
            let kind: String = conn
                .query_row(
                    "SELECT link_kind FROM od_links WHERE package_id = ?1",
                    params![pkg],
                    |row| row.get(0),
                )
                .unwrap();
            assert_eq!(kind, "hardlink");
        }
        drop(conn);
        let _ = std::fs::remove_dir_all(&base);
    }
}
