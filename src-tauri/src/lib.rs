mod ai_tags;
mod cache;
mod character_export;
mod characters;
mod clothing;
mod commands;
mod config;
mod db;
mod diag;
mod groups;
mod hub;
mod joint_index;
mod llm;
mod models;
mod on_demand;
mod person_detect;
mod scanner;
mod single_instance;
mod state;
mod tags;


use std::sync::{Arc, Mutex};

use tauri::{Emitter, Manager};

use crate::state::{AppDirs, AppState, Db, ScanControl};

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    // 只允许运行一个实例；已有实例时弹出提示并直接退出。
    if !single_instance::ensure_single_instance() {
        return;
    }
    // 仅 debug 构建启用 WebView2 自身日志，release 不挂任何诊断输出。
    #[cfg(debug_assertions)]
    diag::prepare_webview_env();
    tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .setup(|app| {
            // 显式设置窗口图标，否则 Windows 任务栏会显示通用空白图标。
            if let Some(window) = app.get_webview_window("main") {
                if let Some(icon) = app.default_window_icon() {
                    let _ = window.set_icon(icon.clone());
                }
            }
            let exe_dir = std::env::current_exe()
                .map_err(|error| std::io::Error::other(error.to_string()))?
                .parent()
                .map(|dir| dir.to_path_buf())
                .ok_or_else(|| std::io::Error::other("无法确定程序所在目录"))?;
            // 仅用于旧版数据迁移探测；新配置固定为 exe 同目录的 vam-manager.yaml。
            let legacy_default_dir = app.path().app_data_dir()?;
            let data_dir = crate::config::init(&exe_dir, &legacy_default_dir)
                .map_err(std::io::Error::other)?;
            let cache_dir = data_dir.join("cache");
            let trash_dir = data_dir.join("trash");
            let logs_dir = data_dir.join("logs");
            std::fs::create_dir_all(&data_dir)?;
            std::fs::create_dir_all(&cache_dir)?;
            std::fs::create_dir_all(&trash_dir)?;
            std::fs::create_dir_all(&logs_dir)?;
            std::fs::create_dir_all(cache_dir.join("thumbs")).map_err(|error| {
                std::io::Error::other(format!("无法创建缓存目录 {}: {error}", cache_dir.display()))
            })?;
            // 缓存目录对当前用户以外的 Windows 用户也应可读写。
            cache::ensure_shared_permissions(&cache_dir, false);
            app.state::<tauri::scope::Scopes>()
                .allow_directory(&cache_dir, true)
                .map_err(|error| {
                    std::io::Error::other(format!(
                        "无法授权缓存目录 {}: {error}",
                        cache_dir.display()
                    ))
                })?;
            let dirs = AppDirs::new(data_dir.clone(), cache_dir, trash_dir, logs_dir);
            #[cfg(debug_assertions)]
            crate::diag::init_session(&dirs.logs_path());

            let db_path = data_dir.join("data.db");
            let connection =
                db::open(&db_path).map_err(|error| std::io::Error::other(error.to_string()))?;
            if let Err(error) = db::recover_od_links(&connection) {
                eprintln!("od link recovery failed: {error}");
            }
            if let Err(error) = commands::normalize_hardlink_aliases(&connection) {
                eprintln!("hardlink alias normalization failed: {error}");
            }
            let diag = crate::diag::DiagShared::default();
            app.manage(AppState {
                db: Db(Arc::new(Mutex::new(connection))),
                dirs,
                scan: ScanControl::default(),
                hub: crate::state::HubControl::default(),
                ai_tags: crate::state::AiTagControl::default(),
                characters: crate::characters::CharacterControl::default(),
                clothing: crate::clothing::ClothingControl::default(),
                joint: crate::joint_index::JointControl::default(),
                cache_migration: Mutex::new(()),
                diag: diag.clone(),
            });

            // 系统级点击看门狗只在 debug 构建启用，release 不启动任何监控线程。
            #[cfg(all(windows, debug_assertions))]
            if let Some(window) = app.get_webview_window("main") {
                if let Ok(hwnd) = window.hwnd() {
                    let logs_path = app.state::<AppState>().dirs.logs_path();
                    crate::diag::spawn_os_watchdog(
                        app.handle().clone(),
                        hwnd.0 as isize,
                        logs_path,
                        diag.clone(),
                    );
                }
            }

            // 分类规则升级后自动做一次全量重扫，避免旧分类一直留在数据库里。
            let auto_app = app.handle().clone();
            tauri::async_runtime::spawn(async move {
                tokio::time::sleep(std::time::Duration::from_secs(3)).await;
                let state = auto_app.state::<AppState>();
                let (game_id, should_scan) = {
                    let conn = state.db.lock();
                    let Some(game_id) = db::get_setting(&conn, "current_game_id")
                        .ok()
                        .flatten()
                        .filter(|id| !id.trim().is_empty())
                    else {
                        return;
                    };
                    let libraries = db::list_libraries(&conn, &game_id).unwrap_or_default();
                    let has_packages = conn
                        .query_row(
                            "SELECT COUNT(*) FROM packages
                             WHERE game_id = ?1 AND status != 'missing'",
                            rusqlite::params![&game_id],
                            |row| row.get::<_, i64>(0),
                        )
                        .unwrap_or(0)
                        > 0;
                    let should_scan = libraries.iter().any(|library| library.enabled)
                        && has_packages
                        && scanner::needs_reparse(&conn, &game_id);
                    (game_id, should_scan)
                };
                if !should_scan {
                    return;
                }
                if state
                    .scan
                    .running
                    .swap(true, std::sync::atomic::Ordering::SeqCst)
                {
                    return;
                }
                state
                    .scan
                    .cancel
                    .store(false, std::sync::atomic::Ordering::SeqCst);
                let db = state.db.clone();
                let dirs = state.dirs.clone();
                let control = state.scan.clone();
                let app_handle = auto_app.clone();
                tauri::async_runtime::spawn_blocking(move || {
                    let result = scanner::scan_game(&app_handle, &db, &dirs, &game_id, &control);
                    control
                        .running
                        .store(false, std::sync::atomic::Ordering::SeqCst);
                    match result {
                        Ok(summary) => {
                            let _ = app_handle.emit("scan-complete", &summary);
                        }
                        Err(error) => {
                            let _ = app_handle.emit("scan-complete-error", error.to_string());
                        }
                    }
                });
            });
            Ok(())
        })
        .on_window_event(|window, event| {
            // Windows 任务栏图标会在窗口重新激活、任务栏重建后丢失，
            // 每次窗口获得焦点时重新设置，避免任务栏变成空白图标。
            if let tauri::WindowEvent::Focused(true) = event {
                if let Some(icon) = window.app_handle().default_window_icon() {
                    let _ = window.set_icon(icon.clone());
                }
            }
        })
        .invoke_handler(tauri::generate_handler![
            commands::relaunch_as_admin,
            commands::bootstrap,
            commands::add_game,
            commands::update_game,
            commands::delete_game,
            commands::set_current_game,
            commands::list_libraries,
            commands::add_library,
            commands::remove_library,
            commands::set_library_enabled,
            commands::library_counts,
            commands::start_scan,
            commands::cancel_scan,
            commands::list_packages,
            commands::get_package,
            commands::browse_directory,
            commands::ensure_thumbnail,
            commands::open_package_folder,
            commands::launch_game,
            commands::is_game_running,
            commands::open_folder,
            commands::delete_preview,
            commands::delete_packages,
            commands::find_duplicate_packages,
            commands::merge_duplicate_hardlink,
            commands::export_preview,
            commands::export_packages,
            commands::export_missing_dependencies,
            commands::trash_list,
            commands::trash_empty,
            commands::restore_packages,
            commands::clear_packages,
            commands::set_setting,
            cache::migrate_data_root,
            cache::save_data_root,
            commands::reveal_data_dir,
            on_demand::od_status,
            on_demand::od_preview_groups,
            on_demand::od_selection,
            on_demand::od_add_selection,
            on_demand::od_remove_selection,
            on_demand::od_clear_selection,
            on_demand::od_apply,
            on_demand::od_sync_groups,
            on_demand::od_save_groups,
            on_demand::od_restore,
            on_demand::od_add_group_selection,
            groups::group_list,
            groups::group_create,
            groups::group_rename,
            groups::group_delete,
            groups::group_add_packages,
            groups::group_remove_package,
            groups::group_remove_packages,
            groups::group_clear,
            groups::group_move,
            groups::group_packages,
            groups::group_package_ids,
            groups::group_set_packages,
            groups::group_membership_counts,
            groups::group_apply_membership,
            groups::group_export,
            groups::group_import,
            groups::package_groups,
            diag::diag_log,
            hub::hub_meta,
            hub::hub_search,
            hub::hub_detail,
            hub::hub_wishlist_list,
            hub::hub_wishlist_add,
            hub::hub_wishlist_remove,
            hub::hub_wishlist_clear,
            hub::hub_install,
            hub::hub_install_missing_deps,
            hub::hub_image,
            hub::hub_cancel_install,
            hub::hub_test_proxy,
            tags::tag_overview,
            tags::tag_create,
            tags::tag_update,
            tags::tag_delete,
            tags::tag_package_tags,
            tags::tag_set_package,
            tags::tag_bulk_add,
            tags::tag_bulk_remove,
            ai_tags::llm_test,
            ai_tags::llm_default_system_prompt,
            ai_tags::ai_tag_preview,
            ai_tags::ai_tag_start,
            ai_tags::ai_tag_cancel,
            ai_tags::person_detect_start,
            person_detect::person_detect_status,
            person_detect::person_detect_setup,
            person_detect::person_detect_download_models,
            characters::characters_list,
            characters::character_detail,
            characters::characters_set_pinned,
            characters::characters_sync_presets,
            characters::characters_clear_presets,
            characters::characters_sync_index,
            characters::characters_for_package,
            characters::ensure_package_characters,
            characters::ensure_character_thumbnail,
            characters::character_index_start,
            characters::character_index_cancel,
            characters::character_index_status,
            clothing::clothing_list,
            clothing::clothing_detail,
            clothing::clothing_tag_overview,
            clothing::clothing_for_package,
            clothing::ensure_package_clothing,
            clothing::ensure_clothing_thumbnail,
            clothing::clothing_index_start,
            clothing::clothing_index_cancel,
            clothing::clothing_index_status,
            clothing::clothing_sync_index,
            clothing::clothing_set_pinned,
            clothing::clothing_refresh_auto_pins,
            clothing::clothing_sync_pinned,
            clothing::clothing_cleanup_synced,
            clothing::clothing_export,
            joint_index::joint_index_start,
            joint_index::joint_index_cancel,
            joint_index::joint_index_status,
            character_export::character_export_plan,
            character_export::character_export,
        ])
        .run(tauri::generate_context!())
        .expect("error while running VaM Manager");
}

/// 前后端 IPC 命令名契约。命令名不匹配只会在点击按钮时报
/// "Command xxx not found"，编译期无法发现，因此在测试中直接比对源码。
#[cfg(test)]
mod ipc_contract {
    use std::collections::BTreeSet;
    use std::path::Path;

    fn is_command_name(name: &str) -> bool {
        !name.is_empty()
            && name
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_')
    }

    fn frontend_commands(text: &str) -> BTreeSet<String> {
        let bytes = text.as_bytes();
        let mut result = BTreeSet::new();
        let mut index = 0;
        while index + 6 <= bytes.len() {
            if bytes[index..].starts_with(b"invoke") {
                let mut cursor = index + 6;
                if cursor < bytes.len() && bytes[cursor] == b'<' {
                    while cursor < bytes.len() && bytes[cursor] != b'>' {
                        cursor += 1;
                    }
                    cursor += 1;
                }
                while cursor < bytes.len() && bytes[cursor].is_ascii_whitespace() {
                    cursor += 1;
                }
                if cursor < bytes.len() && bytes[cursor] == b'(' {
                    cursor += 1;
                    while cursor < bytes.len() && bytes[cursor].is_ascii_whitespace() {
                        cursor += 1;
                    }
                    if cursor < bytes.len() && (bytes[cursor] == b'"' || bytes[cursor] == b'\'') {
                        let quote = bytes[cursor];
                        cursor += 1;
                        let start = cursor;
                        while cursor < bytes.len() && bytes[cursor] != quote {
                            cursor += 1;
                        }
                        let name = &text[start..cursor];
                        if is_command_name(name) {
                            result.insert(name.to_string());
                        }
                    }
                }
            }
            index += 1;
        }
        result
    }

    fn backend_commands(text: &str) -> BTreeSet<String> {
        let start = text.find("generate_handler!").unwrap_or(0);
        let end = text[start..]
            .find(".run(tauri::generate_context!")
            .map(|offset| start + offset)
            .unwrap_or(text.len());
        let block = &text[start..end];
        let mut result = BTreeSet::new();
        for segment in block.split(|byte: char| matches!(byte, ',' | '[' | ']')) {
            let segment = segment.trim();
            let name = if let Some((_, alias)) = segment.split_once(" as ") {
                alias.trim()
            } else {
                segment.rsplit("::").next().unwrap_or(segment).trim()
            };
            if is_command_name(name) {
                result.insert(name.to_string());
            }
        }
        result
    }

    #[test]
    fn every_frontend_command_is_registered() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .expect("project root");
        let api = std::fs::read_to_string(root.join("src/api.ts")).expect("read src/api.ts");
        let lib = std::fs::read_to_string(root.join("src-tauri/src/lib.rs"))
            .expect("read src-tauri/src/lib.rs");
        let frontend = frontend_commands(&api);
        let backend = backend_commands(&lib);
        assert!(
            frontend.len() > 50,
            "前端命令解析结果异常: {}",
            frontend.len()
        );
        let missing: Vec<_> = frontend.difference(&backend).collect();
        assert!(
            missing.is_empty(),
            "前端调用了后端未注册的命令: {missing:?}"
        );
    }
}
