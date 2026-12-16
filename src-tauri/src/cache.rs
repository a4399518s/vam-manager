//! 数据目录迁移：先完整复制并校验，再更新索引与运行时路径，最后清理旧目录。

use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;

use rusqlite::Connection;

use crate::state::AppState;

fn normalized(path: &Path) -> PathBuf {
    let path = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    let text = path.to_string_lossy();
    if let Some(rest) = text.strip_prefix(r"\\?\UNC\") {
        return PathBuf::from(format!(r"\\{}", rest));
    }
    if let Some(rest) = text.strip_prefix(r"\\?\") {
        return PathBuf::from(rest);
    }
    path
}

fn migrated_thumbnail_path(path: &str, old: &Path, new: &Path) -> Option<PathBuf> {
    let old_text = old.to_string_lossy();
    let mut path_chars = path.char_indices();
    for expected in old_text.chars() {
        let (_, actual) = path_chars.next()?;
        if !expected.eq_ignore_ascii_case(&actual) {
            return None;
        }
    }
    let suffix_start = path_chars
        .next()
        .map(|(index, _)| index)
        .unwrap_or(path.len());
    let suffix = &path[suffix_start..];
    if !suffix.is_empty() && !suffix.starts_with(['\\', '/']) {
        return None;
    }
    Some(new.join(suffix.trim_start_matches(['\\', '/'])))
}

fn update_thumbnail_paths(conn: &Connection, old: &Path, new: &Path) -> Result<usize, String> {
    let mut statement = conn
        .prepare("SELECT id, thumb_cache_path FROM packages WHERE thumb_cache_path <> ''")
        .map_err(|e| e.to_string())?;
    let rows = statement
        .query_map([], |row| {
            Ok((row.get::<_, i64>(0)?, row.get::<_, String>(1)?))
        })
        .map_err(|e| e.to_string())?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|e| e.to_string())?;
    let mut changed = 0;
    for (id, path) in rows {
        if let Some(replacement) = migrated_thumbnail_path(&path, old, new) {
            conn.execute(
                "UPDATE packages SET thumb_cache_path = ?1 WHERE id = ?2",
                rusqlite::params![replacement.to_string_lossy().to_string(), id],
            )
            .map_err(|e| e.to_string())?;
            changed += 1;
        }
    }
    Ok(changed)
}

/// 虚拟环境、解释器与模型默认都位于缓存目录内；缓存迁移后需要同步这些绝对路径，
/// 否则人物检测仍会指向已被清理的旧缓存。留空的设置项无需处理（运行时自动跟随新缓存）。
/// `require_existing` 为 true 时（复用已有缓存目录），只有新目录中确实存在的路径才切换，
/// 避免把环境指向一个不存在的目录。
fn update_person_detect_paths(
    conn: &Connection,
    old: &Path,
    new: &Path,
    require_existing: bool,
) -> Result<usize, String> {
    let mut changed = 0;
    for key in [
        "person_detect_python",
        "person_detect_yolo",
        "person_detect_mivolo",
        "person_detect_venv_dir",
    ] {
        let value = crate::db::get_setting(conn, key)
            .map_err(|e| e.to_string())?
            .unwrap_or_default();
        if value.is_empty() {
            continue;
        }
        if let Some(replacement) = migrated_thumbnail_path(&value, old, new) {
            if require_existing && !replacement.exists() {
                continue;
            }
            crate::db::set_setting(conn, key, &replacement.to_string_lossy())
                .map_err(|e| e.to_string())?;
            changed += 1;
        }
    }
    Ok(changed)
}

/// 让所有 Windows 用户都能读写该目录：移除继承来的权限限制，
/// 并给 Everyone / SYSTEM / Administrators 授予完全控制。
/// `recursive` 为 true 时同时处理目录中已有文件（缓存切换时使用）。
pub(crate) fn ensure_shared_permissions(path: &Path, recursive: bool) {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        // 目录使用可继承的完全控制；文件本身用 (OI)(CI) 会拿不到访问权限，
        // 所以递归时再单独给每个文件追加完全控制。
        let container = [
            "*S-1-1-0:(OI)(CI)F",
            "*S-1-5-18:(OI)(CI)F",
            "*S-1-5-32-544:(OI)(CI)F",
        ];
        let leaf = ["*S-1-1-0:F", "*S-1-5-18:F", "*S-1-5-32-544:F"];
        let _ = std::process::Command::new("icacls")
            .arg(path)
            .args(["/inheritance:r", "/grant:r"])
            .args(container)
            .args(["/C", "/Q"])
            .creation_flags(CREATE_NO_WINDOW)
            .output();
        if recursive {
            let _ = std::process::Command::new("icacls")
                .arg(path)
                .arg("/grant")
                .args(leaf)
                .args(["/T", "/C", "/Q"])
                .creation_flags(CREATE_NO_WINDOW)
                .output();
        }
    }
    #[cfg(not(windows))]
    {
        let _ = (path, recursive);
    }
}

#[derive(Debug, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DataMigrationReport {
    pub path: String,
    pub cache_path: String,
    pub files: u64,
    pub bytes: u64,
}

fn path_within(child: &Path, parent: &Path) -> bool {
    let child = normalized(child)
        .to_string_lossy()
        .trim_end_matches('\\')
        .to_lowercase();
    let parent = normalized(parent)
        .to_string_lossy()
        .trim_end_matches('\\')
        .to_lowercase();
    child == parent || child.starts_with(&format!("{parent}\\"))
}

fn validate_root_target(old_data: &Path, requested: &Path) -> Result<PathBuf, String> {
    if requested.as_os_str().is_empty() {
        return Err("数据目录不能为空".to_string());
    }
    if !requested.is_absolute() {
        return Err("数据目录必须是绝对路径".to_string());
    }
    let target = normalized(requested);
    let old_data = normalized(old_data);
    if path_within(&target, &old_data) || path_within(&old_data, &target) {
        return Err("新数据目录不能与当前数据目录相同或互相包含".to_string());
    }
    Ok(target)
}

fn ensure_target_mergeable(target: &Path) -> Result<(), String> {
    if target.join("data.db").exists() {
        return Err("目标目录已存在 data.db，为避免覆盖数据，请先备份或选择其他目录".to_string());
    }
    for sub in ["logs", "trash"] {
        let path = target.join(sub);
        if !path.exists() {
            continue;
        }
        let non_empty = std::fs::read_dir(&path)
            .map(|mut entries| entries.next().is_some())
            .unwrap_or(true);
        if non_empty {
            return Err(format!(
                "目标目录已包含 {sub} 数据，为避免覆盖，请先备份或选择空目录"
            ));
        }
    }
    // 除可复用的 cache 外，目标应是空目录，避免与旧数据混杂。
    if let Ok(entries) = std::fs::read_dir(target) {
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().to_lowercase();
            if name != "cache" && name != "logs" && name != "trash" {
                return Err(format!(
                    "目标目录已包含其他内容（{}），请选择空目录",
                    entry.path().display()
                ));
            }
        }
    }
    Ok(())
}

/// 复制目录内容；目标已存在的文件保持不变（用于复用已有缓存）。
fn merge_entry(
    source: &Path,
    target: &Path,
    files: &mut u64,
    bytes: &mut u64,
) -> Result<(), String> {
    if source.is_dir() {
        std::fs::create_dir_all(target)
            .map_err(|e| format!("创建目录失败 {}: {e}", target.display()))?;
        let mut entries = std::fs::read_dir(source)
            .map_err(|e| format!("读取目录失败 {}: {e}", source.display()))?
            .collect::<Result<Vec<_>, _>>()
            .map_err(|e| e.to_string())?;
        entries.sort_by_key(|entry| entry.file_name());
        for entry in entries {
            merge_entry(&entry.path(), &target.join(entry.file_name()), files, bytes)?;
        }
        return Ok(());
    }
    if target.exists() {
        return Ok(());
    }
    if let Some(parent) = target.parent() {
        std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    let metadata = std::fs::metadata(source).map_err(|e| e.to_string())?;
    std::fs::copy(source, target).map_err(|e| format!("复制缓存失败 {}: {e}", source.display()))?;
    let copied = std::fs::metadata(target).map_err(|e| e.to_string())?.len();
    if copied != metadata.len() {
        return Err(format!("缓存文件校验失败：{}", source.display()));
    }
    *files += 1;
    *bytes += copied;
    Ok(())
}

/// 复制旧数据目录中的其他内容（数据库与缓存单独处理）。
fn copy_data_entries(
    source: &Path,
    target: &Path,
    files: &mut u64,
    bytes: &mut u64,
) -> Result<(), String> {
    let mut entries = std::fs::read_dir(source)
        .map_err(|e| format!("读取目录失败 {}: {e}", source.display()))?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|e| e.to_string())?;
    entries.sort_by_key(|entry| entry.file_name());
    const SKIP: [&str; 5] = ["data.db", "data.db-wal", "data.db-shm", "cache", "location.json"];
    for entry in entries {
        let name = entry.file_name();
        let lower = name.to_string_lossy().to_lowercase();
        if SKIP.iter().any(|skip| *skip == lower) {
            continue;
        }
        merge_entry(&entry.path(), &target.join(&name), files, bytes)?;
    }
    Ok(())
}

fn cleanup_old_root(old: &Path) -> Result<(), String> {
    if !old.exists() {
        return Ok(());
    }
    for entry in std::fs::read_dir(old)
        .map_err(|e| format!("读取旧目录失败 {}: {e}", old.display()))?
    {
        let entry = entry.map_err(|e| e.to_string())?;
        let path = entry.path();
        let result = if path.is_dir() {
            std::fs::remove_dir_all(&path)
        } else {
            std::fs::remove_file(&path)
        };
        result.map_err(|e| format!("迁移完成，但清理旧文件失败 {}: {e}", path.display()))?;
    }
    Ok(())
}

#[tauri::command(async)]
pub fn migrate_data_root(
    state: tauri::State<'_, AppState>,
    scopes: tauri::State<'_, tauri::scope::Scopes>,
    path: String,
) -> Result<DataMigrationReport, String> {
    let report = migrate_root(&state, path)?;
    scopes
        .allow_directory(&report.cache_path, true)
        .map_err(|error| format!("数据已迁移，但图片访问授权失败：{error}"))?;
    Ok(report)
}

fn ensure_idle(state: &AppState, action: &str) -> Result<(), String> {
    if state.scan.running.load(Ordering::SeqCst)
        || state
            .hub
            .active
            .lock()
            .map_err(|e| e.to_string())?
            .is_some()
        || state
            .ai_tags
            .active
            .lock()
            .map_err(|e| e.to_string())?
            .is_some()
    {
        return Err(format!(
            "请先等待扫描、下载或打标签任务完成，再{action}"
        ));
    }
    Ok(())
}

/// 目标目录已有数据库时，确认它确实是本应用的数据库，避免把程序指向无关文件。
fn validate_existing_database(path: &Path) -> Result<(), String> {
    let conn = Connection::open_with_flags(path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)
        .map_err(|e| format!("目标目录的 data.db 无法打开: {e}"))?;
    let has_packages: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM sqlite_master WHERE type = 'table' AND name = 'packages'",
            [],
            |row| row.get(0),
        )
        .map_err(|e| format!("目标数据库无效: {e}"))?;
    if has_packages == 0 {
        return Err("目标目录的 data.db 不是有效的 VaM Manager 数据库".to_string());
    }
    Ok(())
}

fn schedule_restart(app: tauri::AppHandle) {
    std::thread::spawn(move || {
        std::thread::sleep(std::time::Duration::from_millis(400));
        app.restart();
    });
}

/// 保存数据目录：目标已有数据库则直接采用，否则把当前数据迁移过去；
/// 写入 vam-manager.yaml 后立即重启，下次启动即从新目录加载数据。
#[tauri::command(async)]
pub fn save_data_root(
    app: tauri::AppHandle,
    state: tauri::State<'_, AppState>,
    scopes: tauri::State<'_, tauri::scope::Scopes>,
    path: String,
) -> Result<(), String> {
    let trimmed = path.trim();
    if trimmed.is_empty() {
        return Err("数据目录不能为空".to_string());
    }
    let requested = Path::new(trimmed);
    if !requested.is_absolute() {
        return Err("数据目录必须是绝对路径".to_string());
    }
    let target = normalized(requested);
    let current = normalized(&state.dirs.data_path());

    if target == current {
        // 已是当前目录，无需改动配置。
        return Ok(());
    }
    if target.join("data.db").is_file() {
        // 目标已有数据：直接采用，不做任何复制或删除。
        let _guard = state.cache_migration.lock().map_err(|e| e.to_string())?;
        ensure_idle(&state, "保存数据目录")?;
        validate_existing_database(&target.join("data.db"))?;
        // 复用已有数据库时，其中可能仍记录着旧目录的绝对路径（缩略图、人物检测环境等），
        // 需要同步改写为新目录，否则人物检测会继续指向已被弃用的旧缓存。
        let old_data = state.dirs.data_path();
        let old_cache = state.dirs.cache_path();
        let new_cache = target.join("cache");
        {
            let conn = crate::db::open(&target.join("data.db"))
                .map_err(|e| format!("打开目标数据库失败: {e}"))?;
            update_thumbnail_paths(&conn, &old_cache, &new_cache)?;
            update_thumbnail_paths(&conn, &old_data, &target)?;
            // 分支不复制文件，仅当新位置确实存在对应文件时才切换检测环境路径，
            // 避免把环境指向一个不存在的目录。
            update_person_detect_paths(&conn, &old_cache, &new_cache, true)?;
            update_person_detect_paths(&conn, &old_data, &target, true)?;
        }
        crate::config::set_data_dir(&target)?;
        ensure_shared_permissions(&target, true);
        scopes
            .allow_directory(&new_cache, true)
            .map_err(|error| format!("数据目录已保存，但图片访问授权失败：{error}"))?;
    } else {
        // 目标没有数据库：沿用整体迁移逻辑，复制校验后清理旧目录。
        migrate_root(&state, trimmed.to_string())?;
    }

    schedule_restart(app);
    Ok(())
}

fn migrate_root(state: &AppState, requested: String) -> Result<DataMigrationReport, String> {
    let _guard = state.cache_migration.lock().map_err(|e| e.to_string())?;
    ensure_idle(state, "迁移数据目录")?;

    let old_data = state.dirs.data_path();
    let old_cache = state.dirs.cache_path();
    let target = validate_root_target(&old_data, Path::new(&requested))?;
    ensure_target_mergeable(&target)?;

    std::fs::create_dir_all(&target).map_err(|e| format!("无法创建数据目录: {e}"))?;
    let new_cache = target.join("cache");
    std::fs::create_dir_all(&new_cache).map_err(|e| format!("无法创建缓存目录: {e}"))?;

    let mut files = 0_u64;
    let mut bytes = 0_u64;

    // 迁移期间持有数据库锁：先 checkpoint，确保 data.db 包含全部已提交数据。
    let mut conn = state.db.lock();
    conn.execute_batch("PRAGMA wal_checkpoint(TRUNCATE);")
        .map_err(|e| format!("保存数据库失败: {e}"))?;

    if old_cache.is_dir() {
        merge_entry(&old_cache, &new_cache, &mut files, &mut bytes)?;
    }
    if old_data.is_dir() {
        copy_data_entries(&old_data, &target, &mut files, &mut bytes)?;
    }

    let old_db = old_data.join("data.db");
    if !old_db.is_file() {
        return Err("当前数据库文件不存在，已取消迁移".to_string());
    }
    let new_db = target.join("data.db");
    let expected = std::fs::metadata(&old_db)
        .map_err(|e| e.to_string())?
        .len();
    std::fs::copy(&old_db, &new_db).map_err(|e| format!("复制数据库失败: {e}"))?;
    let copied = std::fs::metadata(&new_db)
        .map_err(|e| e.to_string())?
        .len();
    if copied != expected {
        return Err("数据库复制校验失败，已取消迁移（原数据未改动）".to_string());
    }
    files += 1;
    bytes += copied;

    let new_conn = crate::db::open(&new_db).map_err(|e| format!("打开新数据库失败: {e}"))?;
    update_thumbnail_paths(&new_conn, &old_cache, &new_cache)?;
    update_thumbnail_paths(&new_conn, &old_data, &target)?;
    update_person_detect_paths(&new_conn, &old_cache, &new_cache, false)?;
    update_person_detect_paths(&new_conn, &old_data, &target, false)?;

    // 先更新 vam-manager.yaml 中的数据位置，下次启动才能找到新目录；失败则保持原状。
    crate::config::set_data_dir(&target)?;

    *conn = new_conn;
    drop(conn);

    state.dirs.set_root(target.clone(), new_cache.clone());
    // 整个根目录（含数据库、日志、垃圾箱、缓存）都放开给所有 Windows 用户。
    ensure_shared_permissions(&target, true);

    if let Err(error) = cleanup_old_root(&old_data) {
        eprintln!("数据目录已迁移，但清理旧目录失败: {error}");
    }

    Ok(DataMigrationReport {
        path: target.to_string_lossy().to_string(),
        cache_path: new_cache.to_string_lossy().to_string(),
        files,
        bytes,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn root_target_allows_unrelated_directory() {
        let old_data = Path::new(r"D:\AppData\com.vammanager.app");
        let target = validate_root_target(old_data, Path::new(r"E:\Cache\vam-manager")).unwrap();
        assert_eq!(target, normalized(Path::new(r"E:\Cache\vam-manager")));
    }

    #[test]
    fn root_target_rejects_overlapping_data_directory() {
        let old_data = Path::new(r"D:\AppData\com.vammanager.app");
        assert!(validate_root_target(old_data, Path::new(r"D:\AppData")).is_err());
        assert!(
            validate_root_target(old_data, Path::new(r"D:\AppData\com.vammanager.app\sub"))
                .is_err()
        );
    }

    #[test]
    fn rejects_target_containing_database() {
        let root = std::env::temp_dir().join(format!(
            "vam-root-conflict-{}",
            uuid::Uuid::new_v4()
        ));
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(root.join("data.db"), b"db").unwrap();
        assert!(ensure_target_mergeable(&root).is_err());
        std::fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn rewrites_only_paths_inside_old_cache() {
        let old = Path::new(r"C:\Old\cache");
        let new = Path::new(r"D:\New\cache");
        assert_eq!(
            migrated_thumbnail_path(r"c:\old\cache\thumbs\1.jpg", old, new),
            Some(new.join("thumbs").join("1.jpg"))
        );
        assert_eq!(
            migrated_thumbnail_path(r"C:\Old\cache2\1.jpg", old, new),
            None
        );
    }

    #[test]
    fn rewrites_unicode_paths_without_byte_slicing() {
        let old = Path::new(r"C:\İ\cache");
        let new = Path::new(r"D:\新缓存");
        assert_eq!(
            migrated_thumbnail_path(r"c:\İ\cache\thumbs\1.jpg", old, new),
            Some(new.join("thumbs").join("1.jpg"))
        );
    }

    #[test]
    fn migration_rewrites_venv_and_model_paths() {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute(
            "CREATE TABLE settings(key TEXT PRIMARY KEY, value TEXT NOT NULL, updated_at TEXT NOT NULL)",
            [],
        )
        .unwrap();
        let old = Path::new(r"C:\Old\cache");
        let new = Path::new(r"D:\New\cache");
        for (key, value) in [
            ("person_detect_venv_dir", r"C:\Old\cache\python-env"),
            (
                "person_detect_python",
                r"C:\Old\cache\python-env\Scripts\python.exe",
            ),
            (
                "person_detect_yolo",
                r"C:\Old\cache\python-env\models\yolov8x_person_face.pt",
            ),
            ("person_detect_mivolo", r"E:\custom\mivolo_v2"),
        ] {
            crate::db::set_setting(&conn, key, value).unwrap();
        }
        let changed = update_person_detect_paths(&conn, old, new, false).unwrap();
        assert_eq!(changed, 3);
        assert_eq!(
            crate::db::get_setting(&conn, "person_detect_venv_dir")
                .unwrap()
                .as_deref(),
            Some(r"D:\New\cache\python-env")
        );
        assert_eq!(
            crate::db::get_setting(&conn, "person_detect_yolo")
                .unwrap()
                .as_deref(),
            Some(r"D:\New\cache\python-env\models\yolov8x_person_face.pt")
        );
        assert_eq!(
            crate::db::get_setting(&conn, "person_detect_mivolo")
                .unwrap()
                .as_deref(),
            Some(r"E:\custom\mivolo_v2")
        );
    }

    #[test]
    fn reuse_existing_cache_only_switches_paths_that_exist() {
        let root = std::env::temp_dir().join(format!("vam-reuse-cache-{}", uuid::Uuid::new_v4()));
        let old_cache = root.join("old").join("cache");
        let new_cache = root.join("new").join("cache");
        // 新缓存里只准备 yolo 模型，mivolo 模型不存在。
        let new_yolo = new_cache.join("python-env").join("models").join("yolo.pt");
        std::fs::create_dir_all(new_yolo.parent().unwrap()).unwrap();
        std::fs::write(&new_yolo, b"weights").unwrap();

        let conn = Connection::open_in_memory().unwrap();
        conn.execute(
            "CREATE TABLE settings(key TEXT PRIMARY KEY, value TEXT NOT NULL, updated_at TEXT NOT NULL)",
            [],
        )
        .unwrap();
        let old_yolo = old_cache.join("python-env").join("models").join("yolo.pt");
        let old_mivolo = old_cache.join("python-env").join("models").join("mivolo_v2");
        crate::db::set_setting(&conn, "person_detect_yolo", &old_yolo.to_string_lossy()).unwrap();
        crate::db::set_setting(&conn, "person_detect_mivolo", &old_mivolo.to_string_lossy())
            .unwrap();

        let changed = update_person_detect_paths(&conn, &old_cache, &new_cache, true).unwrap();
        // 只有新位置确实存在的 yolo 被切换，不存在的 mivolo 保持原路径。
        assert_eq!(changed, 1);
        let expected_yolo = new_yolo.to_string_lossy().to_string();
        let expected_mivolo = old_mivolo.to_string_lossy().to_string();
        assert_eq!(
            crate::db::get_setting(&conn, "person_detect_yolo")
                .unwrap()
                .as_deref(),
            Some(expected_yolo.as_str())
        );
        assert_eq!(
            crate::db::get_setting(&conn, "person_detect_mivolo")
                .unwrap()
                .as_deref(),
            Some(expected_mivolo.as_str())
        );
        std::fs::remove_dir_all(&root).ok();
    }
}
