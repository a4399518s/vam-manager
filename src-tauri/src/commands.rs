use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::Ordering;

use anyhow::Result;
use rusqlite::{params, params_from_iter, OptionalExtension};
use tauri::{AppHandle, Emitter, Manager, State};
use uuid::Uuid;
use walkdir::WalkDir;

use crate::db;
use crate::models::{
    Bootstrap, DeletePreview, DeleteReport, DirectoryEntry, DirectoryListing, DuplicateGroup,
    DuplicateKeepPair, DuplicateReport, ExportPreview, ExportReport, GameInstall,
    HardlinkMergeReport, LibraryCounts, LibraryRoot, PackageDetail, PackagePage, PackageQuery,
    Totals, TrashEmptyReport, TrashList,
};
use crate::scanner;
use crate::state::{AppDirs, AppState};

fn err(error: impl std::fmt::Display) -> String {
    error.to_string()
}

pub(crate) fn path_to_string(path: &Path) -> String {
    path.to_string_lossy().to_string()
}

fn normalize_path(path: &Path) -> PathBuf {
    let canonical = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    let text = canonical.to_string_lossy();
    if let Some(rest) = text.strip_prefix(r"\\?\UNC\") {
        return PathBuf::from(format!(r"\\{}", rest));
    }
    if let Some(rest) = text.strip_prefix(r"\\?\") {
        return PathBuf::from(rest);
    }
    canonical
}

fn path_key(path: &Path) -> String {
    path.to_string_lossy()
        .replace('/', "\\")
        .trim_end_matches('\\')
        .to_lowercase()
}

fn paths_overlap(a: &str, b: &str) -> bool {
    a == b || a.starts_with(&format!("{b}\\")) || b.starts_with(&format!("{a}\\"))
}

pub(crate) fn package_abs_path(root: &str, rel_path: &str) -> PathBuf {
    Path::new(root).join(rel_path.replace('/', "\\"))
}

pub(crate) fn is_vam_running() -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        if let Ok(output) = Command::new("tasklist")
            .args(["/FI", "IMAGENAME eq VaM.exe", "/NH"])
            .creation_flags(CREATE_NO_WINDOW)
            .output()
        {
            let text = String::from_utf8_lossy(&output.stdout).to_lowercase();
            return text.contains("vam.exe");
        }
    }
    false
}

/// 当前进程是否以管理员（提升）权限运行。
fn is_running_as_admin() -> bool {
    #[cfg(windows)]
    {
        use std::ffi::c_void;

        #[link(name = "advapi32")]
        extern "system" {
            fn OpenProcessToken(
                process: *mut c_void,
                desired_access: u32,
                token: *mut *mut c_void,
            ) -> i32;
            fn GetTokenInformation(
                token: *mut c_void,
                class: u32,
                info: *mut c_void,
                len: u32,
                ret_len: *mut u32,
            ) -> i32;
            fn CloseHandle(handle: *mut c_void) -> i32;
        }

        #[link(name = "kernel32")]
        extern "system" {
            fn GetCurrentProcess() -> *mut c_void;
        }

        const TOKEN_QUERY: u32 = 0x0008;
        // TOKEN_INFORMATION_CLASS::TokenElevation
        const TOKEN_ELEVATION: u32 = 20;

        let mut token: *mut c_void = std::ptr::null_mut();
        unsafe {
            if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) == 0 {
                return false;
            }
            let mut elevation: u32 = 0;
            let mut returned: u32 = 0;
            let ok = GetTokenInformation(
                token,
                TOKEN_ELEVATION,
                &mut elevation as *mut u32 as *mut c_void,
                std::mem::size_of::<u32>() as u32,
                &mut returned,
            );
            CloseHandle(token);
            ok != 0 && elevation != 0
        }
    }
    #[cfg(not(windows))]
    {
        false
    }
}

/// 以管理员身份重新启动本程序。跨盘按需链接只能使用符号链接（mklink），
/// 而创建符号链接需要 Windows 的 SeCreateSymbolicLinkPrivilege（管理员或开发者模式）。
#[tauri::command(async)]
pub fn relaunch_as_admin(app: AppHandle) -> Result<(), String> {
    let exe = std::env::current_exe().map_err(|error| format!("无法获取程序路径: {error}"))?;
    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStrExt;

        #[link(name = "shell32")]
        extern "system" {
            fn ShellExecuteW(
                hwnd: *mut std::ffi::c_void,
                operation: *const u16,
                file: *const u16,
                parameters: *const u16,
                directory: *const u16,
                show: i32,
            ) -> isize;
        }

        fn wide(value: &std::ffi::OsStr) -> Vec<u16> {
            value.encode_wide().chain(std::iter::once(0)).collect()
        }

        let operation = wide(std::ffi::OsStr::new("runas"));
        let file = wide(exe.as_os_str());
        // ShellExecuteW 返回值大于 32 表示成功；用户在 UAC 弹窗点“否”时返回错误码。
        let result = unsafe {
            ShellExecuteW(
                std::ptr::null_mut(),
                operation.as_ptr(),
                file.as_ptr(),
                std::ptr::null(),
                std::ptr::null(),
                1,
            )
        };
        if result <= 32 {
            return Err("管理员授权被取消，已保留当前窗口".to_string());
        }
        // 新实例已启动，稍后退出当前实例，避免同时运行两个管理器。
        let handle = app.clone();
        tauri::async_runtime::spawn(async move {
            tokio::time::sleep(std::time::Duration::from_millis(800)).await;
            handle.exit(0);
        });
        Ok(())
    }
    #[cfg(not(windows))]
    {
        let _ = app;
        Err("仅 Windows 支持以管理员身份重启".to_string())
    }
}

#[tauri::command(async)]
pub fn bootstrap(state: State<'_, AppState>) -> Result<Bootstrap, String> {
    let conn = state.db.lock();
    let games = db::list_games(&conn).map_err(err)?;
    let mut current_game_id = db::get_setting(&conn, "current_game_id").map_err(err)?;
    if current_game_id
        .as_ref()
        .map(|id| !games.iter().any(|game| &game.id == id))
        .unwrap_or(true)
    {
        current_game_id = games.first().map(|game| game.id.clone());
    }
    let libraries = match current_game_id.as_ref() {
        Some(game_id) => db::list_libraries(&conn, game_id).map_err(err)?,
        None => Vec::new(),
    };
    let totals = match current_game_id.as_ref() {
        Some(game_id) => db::get_totals(&conn, game_id).map_err(err)?,
        None => Totals {
            packages: 0,
            missing: 0,
            libraries: 0,
            disk_bytes: 0,
            characters: 0,
            clothing: 0,
        },
    };
    let last_scan = match current_game_id.as_ref() {
        Some(game_id) => db::latest_scan(&conn, game_id).map_err(err)?,
        None => None,
    };
    let settings = db::all_settings(&conn).map_err(err)?;

    Ok(Bootstrap {
        version: env!("CARGO_PKG_VERSION").to_string(),
        games,
        current_game_id,
        libraries,
        totals,
        last_scan,
        config_file: crate::config::config_file()
            .map(|path| path_to_string(&path))
            .unwrap_or_default(),
        data_dir: path_to_string(&state.dirs.data_path()),
        cache_dir: path_to_string(&state.dirs.cache_path()),
        trash_dir: path_to_string(&state.dirs.trash_path()),
        logs_dir: path_to_string(&state.dirs.logs_path()),
        game_running: is_vam_running(),
        is_admin: is_running_as_admin(),
        settings,
    })
}

#[tauri::command(async)]
pub fn add_game(state: State<'_, AppState>, exe_path: String) -> Result<GameInstall, String> {
    let exe = normalize_path(Path::new(&exe_path));
    if !exe.is_file() {
        return Err("所选文件不存在".to_string());
    }
    if !exe
        .file_name()
        .map(|name| name.to_string_lossy().eq_ignore_ascii_case("VaM.exe"))
        .unwrap_or(false)
    {
        return Err("请选择 VaM.exe".to_string());
    }
    let root = exe
        .parent()
        .ok_or_else(|| "无法推导游戏根目录".to_string())?
        .to_path_buf();
    let name = root
        .file_name()
        .map(|value| value.to_string_lossy().to_string())
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| "VaM".to_string());

    let conn = state.db.lock();
    let existing: Option<String> = conn
        .query_row(
            "SELECT id FROM game_installs WHERE lower(root_dir) = lower(?1)",
            params![path_to_string(&root)],
            |row| row.get(0),
        )
        .optional()
        .map_err(err)?;
    if existing.is_some() {
        return Err("该游戏本体已添加".to_string());
    }
    // 只允许绑定一个游戏本体，避免同一应用管理多个游戏导致索引与链接混乱。
    let game_count: i64 = conn
        .query_row("SELECT COUNT(*) FROM game_installs", [], |row| row.get(0))
        .map_err(err)?;
    if game_count >= 1 {
        return Err("只允许绑定一个游戏本体；如需更换，请先移除现有游戏本体".to_string());
    }

    let game_id = Uuid::new_v4().to_string();
    let addon_dir = root.join("AddonPackages");
    std::fs::create_dir_all(&addon_dir)
        .map_err(|error| format!("创建 AddonPackages 失败: {error}"))?;
    let timestamp = db::now();

    let tx = conn.unchecked_transaction().map_err(err)?;
    tx.execute(
        "INSERT INTO game_installs(id, name, exe_path, root_dir, launch_entry, launch_mode, created_at, updated_at)
         VALUES (?1, ?2, ?3, ?4, ?5, 'desktop', ?6, ?6)",
        params![
            game_id,
            name,
            path_to_string(&exe),
            path_to_string(&root),
            path_to_string(&exe),
            timestamp
        ],
    )
    .map_err(err)?;
    let current = db::get_setting(&tx, "current_game_id").map_err(err)?;
    if current.is_none() {
        db::set_setting(&tx, "current_game_id", &game_id).map_err(err)?;
    }
    tx.commit().map_err(err)?;

    db::list_games(&conn)
        .map_err(err)?
        .into_iter()
        .find(|game| game.id == game_id)
        .ok_or_else(|| "添加游戏本体失败".to_string())
}

#[tauri::command(async)]
pub fn update_game(
    state: State<'_, AppState>,
    game_id: String,
    name: String,
    launch_mode: Option<String>,
) -> Result<GameInstall, String> {
    let conn = state.db.lock();
    let trimmed = name.trim();
    if trimmed.is_empty() {
        return Err("名称不能为空".to_string());
    }
    let mode = launch_mode
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty());
    if let Some(mode) = mode {
        if mode != "desktop" && mode != "vr" {
            return Err("不支持的启动方式".to_string());
        }
    }
    conn.execute(
        "UPDATE game_installs SET name = ?1, launch_mode = COALESCE(?2, launch_mode), updated_at = ?3
         WHERE id = ?4",
        params![trimmed, mode, db::now(), game_id],
    )
    .map_err(err)?;
    db::list_games(&conn)
        .map_err(err)?
        .into_iter()
        .find(|game| game.id == game_id)
        .ok_or_else(|| "游戏本体不存在".to_string())
}

#[tauri::command(async)]
pub fn delete_game(state: State<'_, AppState>, game_id: String) -> Result<(), String> {
    let conn = state.db.lock();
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
    conn.execute("DELETE FROM game_installs WHERE id = ?1", params![game_id])
        .map_err(err)?;
    conn.execute(
        "DELETE FROM od_favorites WHERE game_id = ?1",
        params![game_id],
    )
    .map_err(err)?;
    if db::get_setting(&conn, "current_game_id")
        .map_err(err)?
        .as_deref()
        == Some(&game_id)
    {
        let next = db::list_games(&conn)
            .map_err(err)?
            .first()
            .map(|game| game.id.clone());
        match next {
            Some(id) => db::set_setting(&conn, "current_game_id", &id).map_err(err)?,
            None => db::remove_setting(&conn, "current_game_id").map_err(err)?,
        }
    }
    drop(conn);
    for marker in markers {
        let _ = std::fs::remove_file(marker);
    }
    Ok(())
}

#[tauri::command(async)]
pub fn set_current_game(state: State<'_, AppState>, game_id: String) -> Result<(), String> {
    let conn = state.db.lock();
    let exists: Option<String> = conn
        .query_row(
            "SELECT id FROM game_installs WHERE id = ?1",
            params![game_id],
            |row| row.get(0),
        )
        .optional()
        .map_err(err)?;
    if exists.is_none() {
        return Err("游戏本体不存在".to_string());
    }
    db::set_setting(&conn, "current_game_id", &game_id).map_err(err)?;
    Ok(())
}

#[tauri::command(async)]
pub fn list_libraries(
    state: State<'_, AppState>,
    game_id: String,
) -> Result<Vec<LibraryRoot>, String> {
    let conn = state.db.lock();
    db::list_libraries(&conn, &game_id).map_err(err)
}

#[tauri::command(async)]
pub fn add_library(
    state: State<'_, AppState>,
    game_id: String,
    path: String,
) -> Result<LibraryRoot, String> {
    let normalized = normalize_path(Path::new(&path));
    if !normalized.is_dir() {
        return Err("资源库路径不存在或不是文件夹".to_string());
    }
    let key = path_key(&normalized);
    let conn = state.db.lock();
    let game = db::get_game(&conn, &game_id)
        .map_err(err)?
        .ok_or_else(|| "游戏本体不存在".to_string())?;
    if paths_overlap(&key, &path_key(Path::new(&game.root_dir))) {
        return Err("外部资源库不能位于游戏根目录内，也不能包含游戏根目录".to_string());
    }
    let libraries = db::list_libraries(&conn, &game_id).map_err(err)?;
    // 每个游戏只允许一个资源库，避免同一批包在多个位置重复索引。
    if !libraries.is_empty() {
        return Err("每个游戏只允许一个资源库；如需更换位置，请先移除现有资源库".to_string());
    }
    for library in &libraries {
        if paths_overlap(&key, &path_key(Path::new(&library.path))) {
            return Err(format!("与已有资源库路径重叠: {}", library.path));
        }
    }
    let id = Uuid::new_v4().to_string();
    conn.execute(
        "INSERT INTO library_roots(id, game_id, path, kind, enabled, created_at)
         VALUES (?1, ?2, ?3, 'external', 1, ?4)",
        params![id, game_id, path_to_string(&normalized), db::now()],
    )
    .map_err(err)?;
    db::list_libraries(&conn, &game_id)
        .map_err(err)?
        .into_iter()
        .find(|library| library.id == id)
        .ok_or_else(|| "添加资源库失败".to_string())
}

#[tauri::command(async)]
pub fn remove_library(state: State<'_, AppState>, library_id: String) -> Result<(), String> {
    let conn = state.db.lock();
    let kind: Option<String> = conn
        .query_row(
            "SELECT kind FROM library_roots WHERE id = ?1",
            params![library_id],
            |row| row.get(0),
        )
        .optional()
        .map_err(err)?;
    match kind.as_deref() {
        Some(_) => {
            conn.execute(
                "DELETE FROM library_roots WHERE id = ?1",
                params![library_id],
            )
            .map_err(err)?;
            Ok(())
        }
        None => Err("资源库不存在".to_string()),
    }
}

#[tauri::command(async)]
pub fn set_library_enabled(
    state: State<'_, AppState>,
    library_id: String,
    enabled: bool,
) -> Result<(), String> {
    let conn = state.db.lock();
    conn.execute(
        "UPDATE library_roots SET enabled = ?1 WHERE id = ?2",
        params![if enabled { 1 } else { 0 }, library_id],
    )
    .map_err(err)?;
    Ok(())
}

#[tauri::command(async)]
pub fn library_counts(
    state: State<'_, AppState>,
    library_id: String,
) -> Result<LibraryCounts, String> {
    let conn = state.db.lock();
    let path: String = conn
        .query_row(
            "SELECT path FROM library_roots WHERE id = ?1",
            params![library_id],
            |row| row.get(0),
        )
        .optional()
        .map_err(err)?
        .ok_or_else(|| "资源库不存在".to_string())?;
    let db_count: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM packages WHERE root_id = ?1 AND status != 'missing'",
            params![library_id],
            |row| row.get(0),
        )
        .map_err(err)?;
    drop(conn);

    let mut disk_count = 0i64;
    if Path::new(&path).is_dir() {
        for entry in WalkDir::new(&path)
            .follow_links(false)
            .into_iter()
            .filter_map(|entry| entry.ok())
        {
            if !entry.file_type().is_file() {
                continue;
            }
            let lower = entry.file_name().to_string_lossy().to_lowercase();
            if lower.ends_with(".var") || lower.ends_with(".var.disabled") {
                disk_count += 1;
            }
        }
    }
    Ok(LibraryCounts {
        root_id: library_id,
        db_count,
        disk_count,
    })
}

#[tauri::command(async)]
pub fn start_scan(
    app: AppHandle,
    state: State<'_, AppState>,
    game_id: String,
) -> Result<(), String> {
    if state.scan.running.swap(true, Ordering::SeqCst) {
        return Err("扫描正在进行中".to_string());
    }
    state.scan.cancel.store(false, Ordering::SeqCst);
    let db = state.db.clone();
    let dirs: AppDirs = state.dirs.clone();
    let control = state.scan.clone();
    let game = game_id.clone();
    let app_handle = app.clone();

    tauri::async_runtime::spawn_blocking(move || {
        let result = scanner::scan_game(&app_handle, &db, &dirs, &game, &control);
        control.running.store(false, Ordering::SeqCst);
        match result {
            Ok(summary) => {
                let _ = app_handle.emit("scan-complete", &summary);
            }
            Err(error) => {
                let _ = app_handle.emit("scan-complete-error", error.to_string());
            }
        }
    });
    Ok(())
}

#[tauri::command(async)]
pub fn cancel_scan(state: State<'_, AppState>) -> Result<(), String> {
    state.scan.cancel.store(true, Ordering::SeqCst);
    Ok(())
}

#[tauri::command(async)]
pub fn list_packages(
    state: State<'_, AppState>,
    query: PackageQuery,
) -> Result<PackagePage, String> {
    let conn = state.db.lock();
    db::query_packages(&conn, &query).map_err(err)
}

#[tauri::command(async)]
pub fn get_package(state: State<'_, AppState>, package_id: i64) -> Result<PackageDetail, String> {
    let conn = state.db.lock();
    db::get_detail(&conn, package_id)
        .map_err(err)?
        .ok_or_else(|| "包不存在".to_string())
}

#[tauri::command(async)]
pub fn browse_directory(
    state: State<'_, AppState>,
    query: PackageQuery,
) -> Result<DirectoryListing, String> {
    let conn = state.db.lock();
    let mut all_query = query.clone();
    all_query.limit = Some(100_000);
    all_query.offset = Some(0);
    let page = db::query_packages(&conn, &all_query).map_err(err)?;
    let prefix = query
        .dir_prefix
        .clone()
        .unwrap_or_default()
        .trim_matches('/')
        .to_string();
    let mut directories: std::collections::BTreeMap<String, i64> =
        std::collections::BTreeMap::new();
    let mut packages = Vec::new();
    for package in page.items {
        let rel = package.rel_path.as_str();
        let remainder = if prefix.is_empty() {
            rel
        } else if let Some(rest) = rel.strip_prefix(&format!("{prefix}/")) {
            rest
        } else {
            continue;
        };
        if let Some((dir, _)) = remainder.split_once('/') {
            *directories.entry(dir.to_string()).or_insert(0) += 1;
        } else {
            packages.push(package);
        }
    }
    packages.sort_by(|a, b| a.file_name.to_lowercase().cmp(&b.file_name.to_lowercase()));
    Ok(DirectoryListing {
        prefix: prefix.clone(),
        directories: directories
            .into_iter()
            .map(|(name, count)| DirectoryEntry {
                path: if prefix.is_empty() {
                    name.clone()
                } else {
                    format!("{prefix}/{name}")
                },
                name,
                count,
            })
            .collect(),
        packages,
    })
}

#[tauri::command(async)]
pub fn ensure_thumbnail(
    state: State<'_, AppState>,
    package_id: i64,
) -> Result<Option<String>, String> {
    ensure_package_thumbnail(state.inner(), package_id)
}

/// 包缩略图按需生成；人物缩略图回退与命令共用。
pub(crate) fn ensure_package_thumbnail(
    state: &AppState,
    package_id: i64,
) -> Result<Option<String>, String> {
    let row = {
        let conn = state.db.lock();
        conn.query_row(
            "SELECT p.thumb_source_kind, p.thumb_source_path, p.thumb_cache_path, p.rel_path, l.path
             FROM packages p JOIN library_roots l ON p.root_id = l.id WHERE p.id = ?1",
            params![package_id],
            |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                    row.get::<_, String>(3)?,
                    row.get::<_, String>(4)?,
                ))
            },
        )
        .optional()
        .map_err(err)?
        .ok_or_else(|| "包不存在".to_string())?
    };
    let (kind, source, cache, rel_path, root_path) = row;
    let dest = state.dirs.thumbs_path().join(format!("{package_id}.jpg"));
    if !cache.is_empty() && Path::new(&cache).is_file() {
        if Path::new(&cache) == dest.as_path() && scanner::is_normalized_thumbnail(&dest) {
            return Ok(Some(cache));
        }
    }
    if kind == "none" || source.is_empty() {
        return Ok(None);
    }
    let package_path = package_abs_path(&root_path, &rel_path);
    match scanner::extract_thumbnail(&package_path, &dest, &kind, &source) {
        Ok(()) => {
            if !cache.is_empty() && Path::new(&cache) != dest.as_path() {
                let _ = std::fs::remove_file(&cache);
            }
            let path = path_to_string(&dest);
            let conn = state.db.lock();
            conn.execute(
                "UPDATE packages SET thumb_cache_path = ?1 WHERE id = ?2",
                params![path, package_id],
            )
            .map_err(err)?;
            Ok(Some(path))
        }
        Err(_) => Ok(None),
    }
}

#[tauri::command(async)]
pub fn open_package_folder(state: State<'_, AppState>, package_id: i64) -> Result<(), String> {
    let conn = state.db.lock();
    let (root, rel, _, _) = db::package_file_path(&conn, package_id)
        .map_err(err)?
        .ok_or_else(|| "包不存在".to_string())?;
    drop(conn);
    let file_path = package_abs_path(&path_to_string(&root), &rel);
    if file_path.exists() {
        // Explorer 的 /select 需要 /select,"路径" 的形式；用 raw_arg 原样传入，
        // 避免标准参数转义把整个参数包成带引号的字符串，导致定位到错误目录。
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            Command::new("explorer.exe")
                .raw_arg(format!("/select,\"{}\"", file_path.display()))
                .spawn()
                .map_err(|error| format!("打开文件位置失败: {error}"))?;
        }
        #[cfg(not(windows))]
        {
            Command::new("explorer")
                .arg(format!("/select,{}", file_path.display()))
                .spawn()
                .map_err(|error| format!("打开文件位置失败: {error}"))?;
        }
    } else if file_path
        .parent()
        .map(|parent| parent.exists())
        .unwrap_or(false)
    {
        Command::new("explorer")
            .arg(file_path.parent().unwrap())
            .spawn()
            .map_err(|error| format!("打开文件夹失败: {error}"))?;
    } else {
        return Err("文件与所在目录都不存在".to_string());
    }
    Ok(())
}

#[tauri::command(async)]
pub fn launch_game(state: State<'_, AppState>, game_id: String) -> Result<(), String> {
    let conn = state.db.lock();
    let game = db::get_game(&conn, &game_id)
        .map_err(err)?
        .ok_or_else(|| "游戏本体不存在".to_string())?;
    drop(conn);

    let root = Path::new(&game.root_dir);
    let entry_path = match game.launch_mode.as_str() {
        "vr" => find_launch_script(root, "openvr").ok_or_else(|| {
            "未找到 VR 启动入口 VaM (OpenVR).bat，请确认游戏根目录完整".to_string()
        })?,
        _ => find_launch_script(root, "desktop")
            .unwrap_or_else(|| Path::new(&game.exe_path).to_path_buf()),
    };
    if !entry_path.exists() {
        return Err(format!("启动入口不存在: {}", entry_path.display()));
    }
    let lower = entry_path.to_string_lossy().to_lowercase();
    let result = if lower.ends_with(".bat") || lower.ends_with(".cmd") {
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            Command::new("cmd")
                .args(["/C", entry_path.to_string_lossy().as_ref()])
                .current_dir(root)
                .creation_flags(CREATE_NO_WINDOW)
                .spawn()
        }
        #[cfg(not(windows))]
        {
            Command::new("cmd")
                .args(["/C", entry_path.to_string_lossy().as_ref()])
                .current_dir(root)
                .spawn()
        }
    } else {
        Command::new(&entry_path).current_dir(root).spawn()
    };
    result.map_err(|error| format!("启动失败: {error}"))?;
    Ok(())
}

fn find_launch_script(root: &Path, keyword: &str) -> Option<PathBuf> {
    let mut candidates: Vec<PathBuf> = std::fs::read_dir(root)
        .ok()?
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| path.is_file())
        .filter(|path| {
            let is_script = path
                .extension()
                .map(|value| {
                    let ext = value.to_string_lossy().to_lowercase();
                    ext == "bat" || ext == "cmd"
                })
                .unwrap_or(false);
            let matches = path
                .file_name()
                .map(|name| name.to_string_lossy().to_lowercase().contains(keyword))
                .unwrap_or(false);
            is_script && matches
        })
        .collect();
    candidates.sort();
    candidates.into_iter().next()
}

#[tauri::command(async)]
pub fn is_game_running() -> Result<bool, String> {
    Ok(is_vam_running())
}

#[tauri::command(async)]
pub fn open_folder(path: String) -> Result<(), String> {
    let target = Path::new(&path);
    if !target.exists() {
        return Err("路径不存在".to_string());
    }
    Command::new("explorer")
        .arg(target)
        .spawn()
        .map_err(|error| format!("打开文件夹失败: {error}"))?;
    Ok(())
}

const HARDLINK_ALIAS_KEY_PREFIX: &str = "hardlink_aliases:";

fn hardlink_alias_key(game_id: &str) -> String {
    format!("{HARDLINK_ALIAS_KEY_PREFIX}{game_id}")
}

/// 读取已合并的别名映射：被合并副本 id -> 保留副本 id。
/// 保留项已缺失 / 在垃圾箱时映射自动失效，避免把仍然存活的副本误当作别名过滤掉。
pub(crate) fn load_hardlink_aliases(
    conn: &rusqlite::Connection,
    game_id: &str,
) -> Result<std::collections::HashMap<i64, i64>> {
    let Some(raw) = db::get_setting(conn, &hardlink_alias_key(game_id))? else {
        return Ok(std::collections::HashMap::new());
    };
    let parsed =
        serde_json::from_str::<std::collections::HashMap<i64, i64>>(&raw).unwrap_or_default();
    if parsed.is_empty() {
        return Ok(parsed);
    }
    let mut stmt = conn.prepare("SELECT status FROM packages WHERE id = ?1")?;
    let mut valid = std::collections::HashMap::new();
    for (alias_id, keep_id) in parsed {
        let alias_exists = stmt
            .query_row([alias_id], |row| row.get::<_, String>(0))
            .optional()?
            .is_some();
        let keep_available = stmt
            .query_row([keep_id], |row| row.get::<_, String>(0))
            .optional()?
            .map(|status| status != "missing" && status != "trashed")
            .unwrap_or(false);
        if alias_exists && keep_available {
            valid.insert(alias_id, keep_id);
        }
    }
    Ok(valid)
}

/// 旧版本硬链接合并只记录了别名映射，没有从资源库隐藏副本。
/// 启动时按映射校正状态：保留项可用则隐藏别名；保留项已移走则恢复别名显示。
pub(crate) fn normalize_hardlink_aliases(conn: &rusqlite::Connection) -> Result<()> {
    let keys = db::keys_with_prefix(conn, HARDLINK_ALIAS_KEY_PREFIX)?;
    let mut status_stmt = conn.prepare("SELECT status FROM packages WHERE id = ?1")?;
    for key in keys {
        let Some(raw) = db::get_setting(conn, &key)? else {
            continue;
        };
        let Ok(map) = serde_json::from_str::<std::collections::HashMap<i64, i64>>(&raw) else {
            continue;
        };
        for (alias_id, keep_id) in map {
            let keep_available = status_stmt
                .query_row([keep_id], |row| row.get::<_, String>(0))
                .optional()?
                .map(|status| status != "missing" && status != "trashed")
                .unwrap_or(false);
            if keep_available {
                conn.execute(
                    "UPDATE packages SET status = 'aliased' WHERE id = ?1 AND status = 'ok'",
                    params![alias_id],
                )?;
            } else {
                // 保留项已不在原位置时，别名成为最后的可用副本，需要重新显示出来。
                conn.execute(
                    "UPDATE packages SET status = 'ok' WHERE id = ?1 AND status = 'aliased'",
                    params![alias_id],
                )?;
            }
        }
    }
    Ok(())
}

/// 过滤掉已合并的别名副本；组内剩余副本少于 2 个时整组丢弃。
fn strip_alias_packages(
    mut groups: Vec<DuplicateGroup>,
    aliases: &std::collections::HashMap<i64, i64>,
) -> Vec<DuplicateGroup> {
    if aliases.is_empty() {
        return groups;
    }
    for group in &mut groups {
        group.packages.retain(|package| !aliases.contains_key(&package.id));
        let ids: std::collections::HashSet<i64> =
            group.packages.iter().map(|package| package.id).collect();
        group
            .dependent_counts
            .retain(|entry| ids.contains(&entry.package_id));
    }
    groups.retain(|group| group.packages.len() >= 2);
    groups
}

/// 取路径所在的盘符/根，用于判断两个文件是否位于同一卷（硬链接必须同卷）。
fn volume_key(path: &Path) -> String {
    match path.components().next() {
        Some(std::path::Component::Prefix(prefix)) => {
            prefix.as_os_str().to_string_lossy().to_lowercase()
        }
        Some(std::path::Component::RootDir) => "/".to_string(),
        _ => String::new(),
    }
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

/// 将同一组重复副本中除保留项外的文件替换为指向保留项的硬链接。
/// 两个文件名都会保留、文件内容不做任何修改，仅共享同一份磁盘数据。
#[tauri::command(async)]
pub fn merge_duplicate_hardlink(
    state: State<'_, AppState>,
    game_id: String,
    keep_id: i64,
    remove_ids: Vec<i64>,
) -> Result<HardlinkMergeReport, String> {
    if is_vam_running() {
        return Err("请先关闭 VaM 再执行硬链接合并".to_string());
    }
    let conn = state.db.lock();

    let Some((keep_root, keep_rel, _, keep_status)) =
        db::package_file_path(&conn, keep_id).map_err(err)?
    else {
        return Err("保留的包不存在".to_string());
    };
    if keep_status == "missing" {
        return Err("保留的包文件已缺失".to_string());
    }
    let keep_path = package_abs_path(&keep_root.to_string_lossy(), &keep_rel);
    let keep_size = std::fs::metadata(&keep_path)
        .map_err(|error| format!("读取保留包失败: {error}"))?
        .len();
    let keep_volume = volume_key(&keep_path);

    let mut aliases = load_hardlink_aliases(&conn, &game_id).map_err(err)?;
    let mut report = HardlinkMergeReport::default();
    let mut touched = false;

    for remove_id in remove_ids {
        if remove_id == keep_id {
            continue;
        }
        let outcome: Result<u64, String> = (|| {
            let Some((root, rel, _, status)) =
                db::package_file_path(&conn, remove_id).map_err(err)?
            else {
                return Err("包记录不存在".to_string());
            };
            if status == "missing" {
                return Err("文件已缺失".to_string());
            }
            let remove_path = package_abs_path(&root.to_string_lossy(), &rel);
            let meta = std::fs::metadata(&remove_path).map_err(|error| error.to_string())?;
            if !meta.is_file() {
                return Err("不是普通文件".to_string());
            }
            if volume_key(&remove_path) != keep_volume {
                return Err("与保留项不在同一磁盘分区，无法建立硬链接".to_string());
            }
            if meta.len() != keep_size {
                return Err("文件大小与保留项不一致".to_string());
            }
            if !files_identical(&keep_path, &remove_path).map_err(|error| error.to_string())? {
                return Err("文件内容与保留项不一致".to_string());
            }

            // 先把原文件改名备份，再创建硬链接；失败则还原，避免中途失败丢失副本。
            let backup =
                remove_path.with_file_name(format!(".vam-hardlink-{}.bak", Uuid::new_v4()));
            std::fs::rename(&remove_path, &backup)
                .map_err(|error| format!("备份原文件失败: {error}"))?;
            match std::fs::hard_link(&keep_path, &remove_path) {
                Ok(()) => {
                    let _ = std::fs::remove_file(&backup);
                    Ok(meta.len())
                }
                Err(error) => {
                    let _ = std::fs::rename(&backup, &remove_path);
                    Err(format!("创建硬链接失败: {error}"))
                }
            }
        })();

        match outcome {
            Ok(bytes) => {
                // 合并后的副本不再出现在资源库，仅在启动 / 应用按需链接时以原文件名链接到游戏目录。
                let _ = conn.execute(
                    "UPDATE packages SET status = 'aliased' WHERE id = ?1",
                    params![remove_id],
                );
                report.merged += 1;
                report.bytes += bytes as i64;
                aliases.insert(remove_id, keep_id);
                touched = true;
            }
            Err(message) => report.errors.push(format!("包 #{remove_id}: {message}")),
        }
    }

    if touched {
        let serialized = serde_json::to_string(&aliases).map_err(err)?;
        db::set_setting(&conn, &hardlink_alias_key(&game_id), &serialized).map_err(err)?;
    }

    Ok(report)
}

#[tauri::command(async)]
pub fn find_duplicate_packages(
    state: State<'_, AppState>,
    game_id: String,
) -> Result<DuplicateReport, String> {
    let mut conn = state.db.lock();
    // 先按当前规则重算依赖指向，确保“被依赖数量”和建议保留项是最新的。
    db::resolve_dependencies(&mut conn, &game_id).map_err(err)?;
    let groups = db::find_duplicate_groups(&conn, &game_id).map_err(err)?;
    let similar_groups = db::find_similar_duplicate_groups(&conn, &game_id).map_err(err)?;
    // 已通过硬链接合并的副本仍保留文件名，检测时从组里排除，避免反复提示。
    let aliases = load_hardlink_aliases(&conn, &game_id).map_err(err)?;
    let groups = strip_alias_packages(groups, &aliases);
    let similar_groups = strip_alias_packages(similar_groups, &aliases);
    let group_count = groups.len() as i64;
    let duplicate_count = groups
        .iter()
        .map(|group| group.packages.len() as i64 - 1)
        .sum();
    let reclaimable_bytes = groups
        .iter()
        .flat_map(|group| group.packages.iter().skip(1))
        .map(|package| package.size_bytes)
        .sum();
    Ok(DuplicateReport {
        groups,
        similar_groups,
        group_count,
        duplicate_count,
        reclaimable_bytes,
    })
}

fn compute_delete_preview(
    conn: &rusqlite::Connection,
    package_ids: &[i64],
) -> Result<DeletePreview> {
    let selected = db::get_summaries_by_ids(conn, package_ids)?;
    let reverse = db::reverse_dependents_after_removal(conn, package_ids)?;
    let (closure, _) = db::compute_closure(conn, package_ids)?;
    let selected_set: std::collections::HashSet<i64> = package_ids.iter().copied().collect();
    let closure_set: std::collections::HashSet<i64> = closure.iter().copied().collect();
    let mut candidates: Vec<i64> = closure
        .iter()
        .copied()
        .filter(|id| !selected_set.contains(id))
        .collect();
    let mut installed_ids: std::collections::HashSet<i64> = std::collections::HashSet::new();
    for chunk in candidates.chunks(900) {
        let placeholders = std::iter::repeat("?")
            .take(chunk.len())
            .collect::<Vec<_>>()
            .join(",");
        let sql = format!(
            "SELECT id FROM packages WHERE installed_at IS NOT NULL AND id IN ({placeholders})"
        );
        let mut stmt = conn.prepare(&sql)?;
        let rows: Vec<i64> = stmt
            .query_map(params_from_iter(chunk.iter()), |row| row.get(0))?
            .collect::<rusqlite::Result<_>>()?;
        installed_ids.extend(rows);
    }
    candidates.retain(|id| !installed_ids.contains(id));
    // 一次批量查出候选包的外部依赖者，避免逐包查询
    let mut externally_used: std::collections::HashSet<i64> = std::collections::HashSet::new();
    for chunk in candidates.chunks(900) {
        let placeholders = std::iter::repeat("?")
            .take(chunk.len())
            .collect::<Vec<_>>()
            .join(",");
        let sql = format!(
            "SELECT DISTINCT d.resolved_package_id, d.package_id
             FROM package_dependencies d JOIN packages p ON p.id = d.package_id
             WHERE d.resolved_package_id IN ({placeholders}) AND p.status != 'missing'"
        );
        let mut stmt = conn.prepare(&sql)?;
        let rows = stmt.query_map(params_from_iter(chunk.iter()), |row| {
            Ok((row.get::<_, i64>(0)?, row.get::<_, i64>(1)?))
        })?;
        for row in rows {
            let (candidate, dependent) = row?;
            if !closure_set.contains(&dependent) {
                externally_used.insert(candidate);
            }
        }
    }
    let orphan_ids: Vec<i64> = candidates
        .into_iter()
        .filter(|id| !externally_used.contains(id))
        .collect();
    let orphans = db::get_summaries_by_ids(conn, &orphan_ids)?;
    let total_bytes = selected
        .iter()
        .chain(orphans.iter())
        .map(|package| package.size_bytes)
        .sum();
    Ok(DeletePreview {
        selected,
        reverse_dependencies: reverse,
        orphan_candidates: orphans,
        total_bytes,
        game_running: is_vam_running(),
    })
}

#[tauri::command(async)]
pub fn delete_preview(
    state: State<'_, AppState>,
    package_ids: Vec<i64>,
) -> Result<DeletePreview, String> {
    let conn = state.db.lock();
    compute_delete_preview(&conn, &package_ids).map_err(err)
}

#[tauri::command(async)]
pub fn delete_packages(
    state: State<'_, AppState>,
    package_ids: Vec<i64>,
    include_orphans: bool,
    duplicate_keep: Option<Vec<DuplicateKeepPair>>,
) -> Result<DeleteReport, String> {
    if is_vam_running() {
        return Err("VaM 正在运行，已阻止删除操作".to_string());
    }
    // 只有需要一并清理孤立依赖时才重新计算预览；普通删除直接用入参 id，避免重复跑一遍依赖分析。
    let mut ids: Vec<i64> = if include_orphans {
        let conn = state.db.lock();
        let preview = compute_delete_preview(&conn, &package_ids).map_err(err)?;
        let mut ids: Vec<i64> = preview.selected.iter().map(|package| package.id).collect();
        ids.extend(preview.orphan_candidates.iter().map(|package| package.id));
        ids
    } else {
        package_ids.clone()
    };
    ids.sort_unstable();
    ids.dedup();
    let id_set: std::collections::HashSet<i64> = ids.iter().copied().collect();
    // 记录被移除重复副本的路径：保留包详情的灰色路径与「文件夹筛选」都依赖它。
    if let Some(pairs) = duplicate_keep {
        let conn = state.db.lock();
        for pair in pairs {
            if !id_set.contains(&pair.removed_id) || !id_set.contains(&pair.kept_id) {
                continue;
            }
            if let Err(error) = db::record_duplicate_removal(&conn, pair.kept_id, pair.removed_id) {
                eprintln!("记录重复副本路径失败: {error}");
            }
        }
    }
    let game_ids = {
        let conn = state.db.lock();
        db::package_game_ids(&conn, &ids).map_err(err)?
    };

    let mut report = DeleteReport {
        moved: 0,
        bytes: 0,
        errors: Vec::new(),
        trash_dir: path_to_string(&state.dirs.trash_path()),
    };
    let mut conn = state.db.lock();

    // 几千个副本逐个提交会非常慢，整批放进一个事务里。
    {
        let tx = conn.unchecked_transaction().map_err(err)?;
        for id in &ids {
            match mark_package_trashed(&tx, *id) {
                Ok(bytes) => {
                    report.moved += 1;
                    report.bytes += bytes;
                }
                Err(error) => report.errors.push(error.to_string()),
            }
        }
        tx.commit().map_err(err)?;
    }
    // 删除具体副本后只重解析指向这些副本的依赖，让依赖自动改道到保留的同版本副本。
    for game_id in game_ids {
        if let Err(error) = db::resolve_dependencies_for_removed(&mut conn, &game_id, &ids) {
            report.errors.push(format!("依赖重新解析失败: {error}"));
        }
    }
    Ok(report)
}

/// 只把包标记为垃圾箱，不移动、不删除磁盘上的 .var 文件。
fn mark_package_trashed(conn: &rusqlite::Connection, id: i64) -> Result<i64> {
    let (root, rel, _, status) =
        db::package_file_path(conn, id)?.ok_or_else(|| anyhow::anyhow!("包不存在: {id}"))?;
    if status == "missing" || status == "trashed" {
        anyhow::bail!("包已在垃圾箱或已缺失: {rel}");
    }
    crate::on_demand::remove_links_for_package(conn, id)?;
    conn.execute("DELETE FROM od_selected WHERE package_id = ?1", params![id])
        .ok();
    let source = package_abs_path(&path_to_string(&root), &rel);
    let bytes = std::fs::metadata(&source)
        .map(|meta| meta.len() as i64)
        .unwrap_or(0);
    conn.execute(
        "UPDATE packages SET status = 'trashed', scanned_at = ?1 WHERE id = ?2",
        params![db::now(), id],
    )?;
    Ok(bytes)
}

fn unique_path(path: PathBuf) -> PathBuf {
    if !path.exists() {
        return path;
    }
    let parent = path
        .parent()
        .map(|value| value.to_path_buf())
        .unwrap_or_default();
    let stem = path
        .file_stem()
        .map(|value| value.to_string_lossy().to_string())
        .unwrap_or_else(|| "file".to_string());
    let extension = path
        .extension()
        .map(|value| value.to_string_lossy().to_string())
        .unwrap_or_default();
    let mut index = 1;
    loop {
        let name = if extension.is_empty() {
            format!("{stem} ({index})")
        } else {
            format!("{stem} ({index}).{extension}")
        };
        let candidate = parent.join(name);
        if !candidate.exists() {
            return candidate;
        }
        index += 1;
    }
}

#[tauri::command(async)]
pub fn export_preview(
    state: State<'_, AppState>,
    package_ids: Vec<i64>,
    include_dependencies: bool,
) -> Result<ExportPreview, String> {
    let conn = state.db.lock();
    let (ids, missing) = if include_dependencies {
        db::compute_closure(&conn, &package_ids).map_err(err)?
    } else {
        (package_ids.clone(), Vec::new())
    };
    let packages = db::get_summaries_by_ids(&conn, &ids).map_err(err)?;
    let total_bytes = packages.iter().map(|package| package.size_bytes).sum();
    Ok(ExportPreview {
        packages,
        missing_dependencies: missing,
        total_bytes,
    })
}

#[tauri::command(async)]
pub fn export_packages(
    state: State<'_, AppState>,
    package_ids: Vec<i64>,
    include_dependencies: bool,
    target_dir: String,
    mode: String,
    conflict: String,
) -> Result<ExportReport, String> {
    if is_vam_running() {
        return Err("VaM 正在运行，已阻止文件操作".to_string());
    }
    let target_root = normalize_path(Path::new(&target_dir));
    std::fs::create_dir_all(&target_root).map_err(|error| format!("无法创建目标目录: {error}"))?;
    let conn = state.db.lock();
    let (ids, _) = if include_dependencies {
        db::compute_closure(&conn, &package_ids).map_err(err)?
    } else {
        (package_ids.clone(), Vec::new())
    };
    let packages = db::get_summaries_by_ids(&conn, &ids).map_err(err)?;
    let mut report = ExportReport {
        copied: 0,
        moved: 0,
        skipped: 0,
        failed: 0,
        bytes: 0,
        errors: Vec::new(),
    };

    for package in packages {
        let Some((root, rel, file_name, status)) =
            db::package_file_path(&conn, package.id).map_err(err)?
        else {
            report.failed += 1;
            report
                .errors
                .push(format!("包不存在: {}", package.file_name));
            continue;
        };
        if status == "missing" {
            report.failed += 1;
            report
                .errors
                .push(format!("包已丢失: {}", package.file_name));
            continue;
        }
        let source = package_abs_path(&path_to_string(&root), &rel);
        if !source.is_file() {
            report.failed += 1;
            report
                .errors
                .push(format!("文件不存在: {}", source.display()));
            continue;
        }
        let mut destination = target_root.join(&file_name);
        if destination.exists() {
            match conflict.as_str() {
                "overwrite" => {
                    if let Err(error) = std::fs::remove_file(&destination) {
                        report.failed += 1;
                        report
                            .errors
                            .push(format!("覆盖失败 {}: {error}", destination.display()));
                        continue;
                    }
                }
                "rename" => {
                    destination = unique_path(destination);
                }
                _ => {
                    report.skipped += 1;
                    continue;
                }
            }
        }
        if let Some(parent) = destination.parent() {
            if let Err(error) = std::fs::create_dir_all(parent) {
                report.failed += 1;
                report.errors.push(format!("创建目录失败: {error}"));
                continue;
            }
        }
        match std::fs::copy(&source, &destination) {
            Ok(bytes) => {
                report.bytes += bytes as i64;
                if mode == "move" {
                    match std::fs::remove_file(&source) {
                        Ok(()) => {
                            report.moved += 1;
                            let _ = conn.execute(
                                "UPDATE packages SET status = 'missing', scanned_at = ?1 WHERE id = ?2",
                                params![db::now(), package.id],
                            );
                        }
                        Err(error) => {
                            report.failed += 1;
                            report
                                .errors
                                .push(format!("源文件删除失败 {}: {error}", source.display()));
                        }
                    }
                } else {
                    report.copied += 1;
                }
            }
            Err(error) => {
                report.failed += 1;
                report
                    .errors
                    .push(format!("复制失败 {}: {error}", source.display()));
            }
        }
    }
    Ok(report)
}

#[tauri::command(async)]
pub fn trash_list(state: State<'_, AppState>, game_id: String) -> Result<TrashList, String> {
    let conn = state.db.lock();
    let mut entries = db::list_trash(&conn, &game_id).map_err(err)?;
    drop(conn);

    let mut total_files = 0i64;
    let mut total_bytes = 0i64;
    for entry in entries.iter_mut() {
        let path = package_abs_path(&entry.root_path, &entry.rel_path);
        if path.is_file() {
            entry.file_present = true;
            total_files += 1;
            total_bytes += std::fs::metadata(&path)
                .map(|meta| meta.len() as i64)
                .unwrap_or(0);
        }
    }

    Ok(TrashList {
        entries,
        total_files,
        total_bytes,
        trash_dir: path_to_string(&state.dirs.trash_path()),
    })
}

#[cfg(test)]
mod trash_file_tests {
    use super::*;

    #[test]
    fn deletes_only_package_files_inside_library() {
        let root = std::env::temp_dir().join(format!("vam-trash-test-{}", Uuid::new_v4()));
        std::fs::create_dir_all(&root).unwrap();
        let package = root.join("Author.Package.1.var");
        std::fs::write(&package, b"package-data").unwrap();
        let other = root.join("notes.txt");
        std::fs::write(&other, b"keep").unwrap();

        let bytes = delete_trash_file(&root.to_string_lossy(), "Author.Package.1.var").unwrap();
        assert_eq!(bytes, 12);
        assert!(!package.exists());
        assert!(delete_trash_file(&root.to_string_lossy(), "notes.txt").is_err());
        assert!(other.exists());
        assert!(delete_trash_file(&root.to_string_lossy(), "../outside.var").is_err());
        assert_eq!(
            delete_trash_file(&root.to_string_lossy(), "absent.var").unwrap(),
            0
        );

        std::fs::remove_dir_all(root).unwrap();
    }
}

fn delete_trash_file(root: &str, rel_path: &str) -> anyhow::Result<i64> {
    if rel_path
        .split(['/', '\\'])
        .any(|part| part.is_empty() || part == "." || part == "..")
    {
        anyhow::bail!("资源包相对路径不合法: {rel_path}");
    }
    let root = normalize_path(Path::new(root));
    let path = normalize_path(&package_abs_path(&root.to_string_lossy(), rel_path));
    if !path.starts_with(&root) {
        anyhow::bail!("文件路径不在资源库目录内: {}", path.display());
    }
    let extension = path
        .extension()
        .and_then(|value| value.to_str())
        .unwrap_or("")
        .to_lowercase();
    if extension != "var"
        && !path
            .to_string_lossy()
            .to_lowercase()
            .ends_with(".var.disabled")
    {
        anyhow::bail!("拒绝删除非资源包文件: {}", path.display());
    }
    match std::fs::metadata(&path) {
        Ok(meta) if meta.is_file() => {
            let bytes = meta.len() as i64;
            std::fs::remove_file(&path)?;
            Ok(bytes)
        }
        Ok(_) => anyhow::bail!("路径不是文件: {}", path.display()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(0),
        Err(error) => Err(error.into()),
    }
}

#[tauri::command(async)]
pub fn trash_empty(
    state: State<'_, AppState>,
    game_id: String,
    delete_files: bool,
) -> Result<TrashEmptyReport, String> {
    if crate::commands::is_vam_running() {
        return Err("VaM 正在运行，已阻止清空垃圾箱".to_string());
    }

    let mut report = TrashEmptyReport {
        files_removed: 0,
        records_removed: 0,
        bytes: 0,
        errors: Vec::new(),
        trash_dir: path_to_string(&state.dirs.trash_path()),
    };

    let entries = {
        let conn = state.db.lock();
        db::list_trash(&conn, &game_id).map_err(err)?
    };
    let mut failed_ids = Vec::new();
    if delete_files {
        for entry in &entries {
            match delete_trash_file(&entry.root_path, &entry.rel_path) {
                Ok(bytes) => {
                    if bytes > 0 {
                        report.files_removed += 1;
                        report.bytes += bytes;
                    }
                }
                Err(error) => {
                    failed_ids.push(entry.package_id);
                    report
                        .errors
                        .push(format!("删除文件失败 {}: {error}", entry.file_name));
                }
            }
        }
    }

    // 未勾选删除文件时仅清除索引；勾选后删除失败的记录保留，避免文件丢失后无法恢复。
    let mut conn = state.db.lock();
    match db::purge_trash_records(&mut conn, &game_id, &failed_ids) {
        Ok(count) => report.records_removed = count,
        Err(error) => report.errors.push(format!("清理数据库记录失败: {error}")),
    }

    Ok(report)
}

#[tauri::command(async)]
pub fn clear_packages(state: State<'_, AppState>) -> Result<(), String> {
    let conn = state.db.lock();
    let markers: Vec<String> = {
        let mut stmt = conn
            .prepare("SELECT marker_path FROM od_favorites")
            .map_err(err)?;
        let rows = stmt
            .query_map([], |row| row.get::<_, String>(0))
            .map_err(err)?
            .collect::<rusqlite::Result<Vec<_>>>()
            .map_err(err)?;
        rows
    };
    conn.execute("DELETE FROM packages", []).map_err(err)?;
    conn.execute("DELETE FROM od_favorites", []).map_err(err)?;
    conn.execute("DELETE FROM scan_runs", []).map_err(err)?;
    drop(conn);
    for marker in markers {
        let _ = std::fs::remove_file(marker);
    }
    if let Ok(entries) = std::fs::read_dir(state.dirs.thumbs_path()) {
        for entry in entries.flatten() {
            let _ = std::fs::remove_file(entry.path());
        }
    }
    Ok(())
}

fn csv_escape(value: &str) -> String {
    if value.contains(',') || value.contains('"') || value.contains('\n') || value.contains('\r') {
        format!("\"{}\"", value.replace('"', "\"\""))
    } else {
        value.to_string()
    }
}

/// 导出当前游戏全部缺失依赖为 CSV，返回条数。
#[tauri::command(async)]
pub fn export_missing_dependencies(
    state: State<'_, AppState>,
    game_id: String,
    target_path: String,
) -> Result<usize, String> {
    let rows = {
        let conn = state.db.lock();
        db::missing_dependency_report(&conn, &game_id).map_err(err)?
    };
    if rows.is_empty() {
        return Err("当前游戏没有缺失依赖".to_string());
    }
    if target_path.trim().is_empty() {
        return Err("请选择导出位置".to_string());
    }
    let mut text = String::from("\u{feff}依赖引用,作者,包名,被引用次数,示例依赖方\r\n");
    for (raw_ref, author, package, count, sample) in &rows {
        text.push_str(&format!(
            "{},{},{},{},{}\r\n",
            csv_escape(raw_ref),
            csv_escape(author),
            csv_escape(package),
            count,
            csv_escape(sample)
        ));
    }
    let target = PathBuf::from(&target_path);
    if let Some(parent) = target.parent() {
        std::fs::create_dir_all(parent).map_err(|error| format!("创建目录失败: {error}"))?;
    }
    std::fs::write(&target, text).map_err(|error| format!("写入清单失败: {error}"))?;
    Ok(rows.len())
}

/// 把垃圾箱里的包恢复为正常状态（文件已在原位置时）。
#[tauri::command(async)]
pub fn restore_packages(state: State<'_, AppState>, package_ids: Vec<i64>) -> Result<i64, String> {
    let conn = state.db.lock();
    let mut restored = 0i64;
    for id in package_ids {
        let Some((root, rel, _, status)) = db::package_file_path(&conn, id).map_err(err)? else {
            continue;
        };
        if status != "trashed" && status != "missing" {
            continue;
        }
        let path = package_abs_path(&path_to_string(&root), &rel);
        if !path.is_file() {
            continue;
        }
        restored += conn
            .execute(
                "UPDATE packages SET status = 'ok', scanned_at = ?1
                 WHERE id = ?2 AND status IN ('trashed', 'missing')",
                params![db::now(), id],
            )
            .map_err(err)? as i64;
    }
    Ok(restored)
}

#[tauri::command(async)]
pub fn set_setting(state: State<'_, AppState>, key: String, value: String) -> Result<(), String> {
    // 设置项会随功能持续扩展，不再维护白名单（历史上遗漏 proxy_* / llm_* 导致保存静默失败）。
    // 仅校验键名格式，避免写入无意义的键。
    let valid = !key.is_empty()
        && key.len() <= 64
        && key
            .chars()
            .all(|ch| ch.is_ascii_lowercase() || ch.is_ascii_digit() || ch == '_');
    if !valid {
        return Err(format!("非法的设置项名称: {key}"));
    }
    let conn = state.db.lock();
    db::set_setting(&conn, &key, &value).map_err(err)?;
    Ok(())
}

#[tauri::command(async)]
pub fn reveal_data_dir(app: AppHandle) -> Result<(), String> {
    let dirs = app.state::<AppState>().dirs.data_path();
    Command::new("explorer")
        .arg(dirs)
        .spawn()
        .map_err(|error| format!("打开目录失败: {error}"))?;
    Ok(())
}
