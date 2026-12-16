use std::collections::{BTreeMap, HashMap};
use std::fs::File;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicI64, Ordering};
use std::time::UNIX_EPOCH;

use anyhow::{Context, Result};
use chrono::Utc;
use rayon::prelude::*;
use rusqlite::Connection;
use serde_json::Value;
use tauri::{AppHandle, Emitter};
use walkdir::WalkDir;
use zip::ZipArchive;

use crate::db;
use crate::models::{ScanProgress, ScanResult};
use crate::state::{AppDirs, Db, ScanControl};

/// 内容分类规则版本。规则变化时递增，使已有索引在下次扫描时强制重算。
const CLASSIFY_RULES_VERSION: &str = "3";

/// 缩略图规格：最长边 270（对齐 VaM 预览尺寸）。
pub const THUMB_MAX_SIDE: u32 = 270;
const THUMB_JPEG_QUALITY: u8 = 85;

fn classify_version_key(game_id: &str) -> String {
    format!("classify_rules_version:{game_id}")
}

/// 分类规则版本与数据库记录不一致时，需要做一次全量重扫。
pub fn needs_reparse(conn: &Connection, game_id: &str) -> bool {
    db::get_setting(conn, &classify_version_key(game_id))
        .ok()
        .flatten()
        .as_deref()
        != Some(CLASSIFY_RULES_VERSION)
}

#[derive(Debug, Clone)]
struct ScanFile {
    abs_path: PathBuf,
    rel_path: String,
    file_name: String,
    size_bytes: i64,
    mtime: i64,
    disabled: bool,
}

#[derive(Debug, Clone)]
struct ParsedDependency {
    raw_ref: String,
    author: String,
    package: String,
    version: String,
}

#[derive(Debug, Clone)]
struct ParsedContent {
    internal_path: String,
    item_type: String,
    display_name: String,
}

#[derive(Debug, Clone)]
struct ParsedPackage {
    rel_path: String,
    file_name: String,
    size_bytes: i64,
    mtime: i64,
    author: String,
    package_name: String,
    version: String,
    title: String,
    description: String,
    license: String,
    promotional_link: String,
    status: String,
    meta_status: String,
    meta_json: String,
    primary_type: String,
    content_types: String,
    content_summary: BTreeMap<String, i64>,
    thumb_source_kind: String,
    thumb_source_path: String,
    dependencies: Vec<ParsedDependency>,
    contents: Vec<ParsedContent>,
}

#[derive(Debug, Clone)]
struct ScanRootResult {
    added: i64,
    updated: i64,
    skipped: i64,
    missing: i64,
    corrupt: i64,
    total: i64,
}

impl ScanRootResult {
    fn empty() -> Self {
        Self {
            added: 0,
            updated: 0,
            skipped: 0,
            missing: 0,
            corrupt: 0,
            total: 0,
        }
    }
}

pub fn scan_game(
    app: &AppHandle,
    db: &Db,
    _dirs: &AppDirs,
    game_id: &str,
    control: &ScanControl,
) -> Result<ScanResult> {
    purge_symlink_packages(db, game_id)?;
    let libraries = {
        let conn = db.lock();
        db::list_libraries(&conn, game_id)?
    };
    let force_reparse = {
        let conn = db.lock();
        db::get_setting(&conn, &classify_version_key(game_id))?.as_deref()
            != Some(CLASSIFY_RULES_VERSION)
    };

    let mut total = ScanResult {
        added: 0,
        updated: 0,
        skipped: 0,
        missing: 0,
        corrupt: 0,
        total: 0,
    };
    let mut had_error = false;

    for library in libraries.into_iter().filter(|library| library.enabled) {
        if control.cancel.load(Ordering::SeqCst) {
            break;
        }
        match scan_root(
            app,
            db,
            game_id,
            &library.id,
            Path::new(&library.path),
            force_reparse,
            control,
        ) {
            Ok(result) => {
                total.added += result.added;
                total.updated += result.updated;
                total.skipped += result.skipped;
                total.missing += result.missing;
                total.corrupt += result.corrupt;
                total.total += result.total;
            }
            Err(error) => {
                had_error = true;
                let _ = app.emit(
                    "scan-progress",
                    ScanProgress {
                        game_id: game_id.to_string(),
                        root_id: library.id.clone(),
                        phase: "error".to_string(),
                        total: 0,
                        scanned: 0,
                        added: 0,
                        updated: 0,
                        skipped: 0,
                        missing: 0,
                        corrupt: 0,
                        current_path: library.path.clone(),
                        done: true,
                        error: Some(error.to_string()),
                    },
                );
            }
        }
    }

    if !had_error && !control.cancel.load(Ordering::SeqCst) {
        let conn = db.lock();
        db::set_setting(
            &conn,
            &classify_version_key(game_id),
            CLASSIFY_RULES_VERSION,
        )?;
    }

    // 全量扫描会写入大量 WAL 页，结束后回写主库并截断，避免 WAL 文件长期占着上百 MB。
    {
        let conn = db.lock();
        let _ = db::checkpoint_truncate(&conn);
    }

    Ok(total)
}

/// 删除历史索引里属于符号链接的包记录：link 文件不再参与索引
fn purge_symlink_packages(db: &Db, game_id: &str) -> Result<()> {
    let entries: Vec<(i64, PathBuf)> = {
        let conn = db.lock();
        let mut stmt = conn.prepare(
            "SELECT p.id, l.path, p.rel_path
             FROM packages p JOIN library_roots l ON p.root_id = l.id
             WHERE l.game_id = ?1",
        )?;
        let rows = stmt.query_map(rusqlite::params![game_id], |row| {
            Ok((
                row.get::<_, i64>(0)?,
                Path::new(&row.get::<_, String>(1)?).join(row.get::<_, String>(2)?),
            ))
        })?;
        let mut entries = Vec::new();
        for row in rows {
            entries.push(row?);
        }
        entries
    };
    let stale: Vec<i64> = entries
        .into_iter()
        .filter(|(_, path)| {
            std::fs::symlink_metadata(path)
                .map(|meta| meta.file_type().is_symlink())
                .unwrap_or(false)
        })
        .map(|(id, _)| id)
        .collect();
    if stale.is_empty() {
        return Ok(());
    }
    let conn = db.lock();
    let tx = conn.unchecked_transaction()?;
    for id in &stale {
        tx.execute("DELETE FROM packages WHERE id = ?1", rusqlite::params![id])?;
    }
    tx.commit()?;
    Ok(())
}

fn scan_root(
    app: &AppHandle,
    db: &Db,
    game_id: &str,
    root_id: &str,
    root_path: &Path,
    force_reparse: bool,
    control: &ScanControl,
) -> Result<ScanRootResult> {
    let started_at = Utc::now().to_rfc3339();
    let run_id = {
        let conn = db.lock();
        conn.execute(
            "INSERT INTO scan_runs(game_id, root_id, started_at, status) VALUES (?1, ?2, ?3, 'running')",
            rusqlite::params![game_id, root_id, started_at],
        )?;
        conn.last_insert_rowid()
    };

    let emit = |phase: &str,
                total: i64,
                scanned: i64,
                added: i64,
                updated: i64,
                skipped: i64,
                missing: i64,
                corrupt: i64,
                current_path: &str,
                done: bool,
                error: Option<String>| {
        let _ = app.emit(
            "scan-progress",
            ScanProgress {
                game_id: game_id.to_string(),
                root_id: root_id.to_string(),
                phase: phase.to_string(),
                total,
                scanned,
                added,
                updated,
                skipped,
                missing,
                corrupt,
                current_path: current_path.to_string(),
                done,
                error,
            },
        );
    };

    if !root_path.exists() {
        let error = format!("资源库路径不存在: {}", root_path.to_string_lossy());
        finish_run(db, run_id, "failed", 0, 0, 0, 0, 0, 0, Some(&error));
        emit(
            "error",
            0,
            0,
            0,
            0,
            0,
            0,
            0,
            &root_path.to_string_lossy(),
            true,
            Some(error.clone()),
        );
        anyhow::bail!(error);
    }

    emit(
        "walking",
        0,
        0,
        0,
        0,
        0,
        0,
        0,
        &root_path.to_string_lossy(),
        false,
        None,
    );

    let files: Vec<ScanFile> = {
        let collected = collect_files(root_path, &control.cancel, |count| {
            if count % 500 == 0 {
                emit(
                    "walking",
                    0,
                    count,
                    0,
                    0,
                    0,
                    0,
                    0,
                    &root_path.to_string_lossy(),
                    false,
                    None,
                );
            }
        });
        collected
    };

    if control.cancel.load(Ordering::SeqCst) {
        finish_run(
            db,
            run_id,
            "cancelled",
            files.len() as i64,
            0,
            0,
            0,
            0,
            0,
            None,
        );
        return Ok(ScanRootResult {
            total: files.len() as i64,
            ..ScanRootResult::empty()
        });
    }

    let existing: HashMap<String, (i64, i64, i64, String)> = {
        let conn = db.lock();
        let mut stmt = conn.prepare(
            "SELECT id, rel_path, size_bytes, mtime, status FROM packages WHERE root_id = ?1",
        )?;
        let rows = stmt.query_map(rusqlite::params![root_id], |row| {
            Ok((
                row.get::<_, String>(1)?,
                (
                    row.get::<_, i64>(0)?,
                    row.get::<_, i64>(2)?,
                    row.get::<_, i64>(3)?,
                    row.get::<_, String>(4)?,
                ),
            ))
        })?;
        let mut map = HashMap::new();
        for row in rows {
            let (rel_path, value) = row?;
            map.insert(rel_path, value);
        }
        map
    };

    let total = files.len() as i64;
    let mut changed: Vec<&ScanFile> = Vec::new();
    let mut skipped = 0i64;
    for file in &files {
        if !force_reparse {
            if let Some((_, size, mtime, status)) = existing.get(&file.rel_path) {
                if *size == file.size_bytes && *mtime == file.mtime && status != "missing" {
                    skipped += 1;
                    continue;
                }
            }
        }
        changed.push(file);
    }

    emit(
        "parsing",
        changed.len() as i64,
        0,
        0,
        0,
        skipped,
        0,
        0,
        "",
        false,
        None,
    );

    let scanned = AtomicI64::new(0);
    let changed_len = changed.len();
    let parsed: Vec<ParsedPackage> = changed
        .par_iter()
        .enumerate()
        .map(|(index, file)| {
            if control.cancel.load(Ordering::SeqCst) {
                return None;
            }
            let package = parse_file(file);
            let done = scanned.fetch_add(1, Ordering::Relaxed) + 1;
            if done % 100 == 0 || done as usize == changed_len {
                emit(
                    "parsing",
                    changed_len as i64,
                    done,
                    0,
                    0,
                    skipped,
                    0,
                    0,
                    &file.rel_path,
                    false,
                    None,
                );
            }
            let _ = index;
            Some(package)
        })
        .flatten()
        .collect();

    if control.cancel.load(Ordering::SeqCst) {
        finish_run(
            db,
            run_id,
            "cancelled",
            total,
            parsed.len() as i64,
            0,
            skipped,
            0,
            0,
            None,
        );
        return Ok(ScanRootResult {
            total,
            skipped,
            ..ScanRootResult::empty()
        });
    }

    emit(
        "writing",
        parsed.len() as i64,
        0,
        0,
        0,
        skipped,
        0,
        0,
        "",
        false,
        None,
    );

    let now = Utc::now().to_rfc3339();
    let mut added = 0i64;
    let mut updated = 0i64;
    let missing: i64;
    let mut corrupt = 0i64;

    {
        let mut conn = db.lock();
        let tx = conn.transaction()?;

        tx.execute(
            "CREATE TEMP TABLE IF NOT EXISTS _seen_paths (rel_path TEXT PRIMARY KEY)",
            [],
        )?;
        tx.execute("DELETE FROM _seen_paths", [])?;
        {
            let mut seen_stmt =
                tx.prepare("INSERT OR IGNORE INTO _seen_paths(rel_path) VALUES (?1)")?;
            for file in &files {
                seen_stmt.execute(rusqlite::params![file.rel_path])?;
            }
        }

        {
            let mut upsert = tx.prepare(
                "INSERT INTO packages (
                    package_key, root_id, rel_path, file_name, author, package_name, version,
                    title, description, license, promotional_link, size_bytes, mtime, status,
                    meta_status, meta_json, primary_type, content_types, content_summary,
                    thumb_source_kind, thumb_source_path, thumb_cache_path, first_seen_at, scanned_at
                 ) VALUES (
                    ?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16,
                    ?17, ?18, ?19, ?20, ?21, '', ?22, ?22
                 )
                 ON CONFLICT(root_id, rel_path) DO UPDATE SET
                    file_name = excluded.file_name,
                    author = excluded.author,
                    package_name = excluded.package_name,
                    version = excluded.version,
                    title = excluded.title,
                    description = excluded.description,
                    license = excluded.license,
                    promotional_link = excluded.promotional_link,
                    size_bytes = excluded.size_bytes,
                    mtime = excluded.mtime,
                    status = CASE WHEN packages.status IN ('trashed', 'aliased') THEN packages.status ELSE excluded.status END,
                    meta_status = excluded.meta_status,
                    meta_json = excluded.meta_json,
                    primary_type = excluded.primary_type,
                    content_types = excluded.content_types,
                    content_summary = excluded.content_summary,
                    thumb_source_kind = excluded.thumb_source_kind,
                    thumb_source_path = excluded.thumb_source_path,
                    thumb_cache_path = '',
                    scanned_at = excluded.scanned_at
                 RETURNING id",
            )?;
            let mut clear_deps =
                tx.prepare("DELETE FROM package_dependencies WHERE package_id = ?1")?;
            let mut clear_content =
                tx.prepare("DELETE FROM content_items WHERE package_id = ?1")?;
            // 包内容变化后服装条目与标签可能失效，清空后由服装索引重新解析。
            let mut clear_clothing =
                tx.prepare("DELETE FROM clothing_items WHERE package_id = ?1")?;
            let mut clear_clothing_state =
                tx.prepare("DELETE FROM clothing_index_state WHERE package_id = ?1")?;
            let mut insert_dep = tx.prepare(
                "INSERT INTO package_dependencies(package_id, raw_ref, dep_author, dep_package, dep_version, missing)
                 VALUES (?1, ?2, ?3, ?4, ?5, 1)",
            )?;
            let mut insert_content = tx.prepare(
                "INSERT INTO content_items(package_id, internal_path, item_type, display_name)
                 VALUES (?1, ?2, ?3, ?4)",
            )?;

            for package in &parsed {
                let package_key = format!("{}::{}", root_id, package.rel_path);
                let existed = existing.contains_key(&package.rel_path);
                let id: i64 = upsert.query_row(
                    rusqlite::params![
                        package_key,
                        root_id,
                        package.rel_path,
                        package.file_name,
                        package.author,
                        package.package_name,
                        package.version,
                        package.title,
                        package.description,
                        package.license,
                        package.promotional_link,
                        package.size_bytes,
                        package.mtime,
                        package.status,
                        package.meta_status,
                        package.meta_json,
                        package.primary_type,
                        package.content_types,
                        serde_json::to_string(&package.content_summary)
                            .unwrap_or_else(|_| "{}".to_string()),
                        package.thumb_source_kind,
                        package.thumb_source_path,
                        now,
                    ],
                    |row| row.get(0),
                )?;

                if existed {
                    updated += 1;
                } else {
                    added += 1;
                }
                if package.status == "corrupt" {
                    corrupt += 1;
                }

                clear_deps.execute(rusqlite::params![id])?;
                clear_content.execute(rusqlite::params![id])?;
                if existed {
                    clear_clothing.execute(rusqlite::params![id])?;
                    clear_clothing_state.execute(rusqlite::params![id])?;
                }
                for dependency in &package.dependencies {
                    insert_dep.execute(rusqlite::params![
                        id,
                        dependency.raw_ref,
                        dependency.author,
                        dependency.package,
                        dependency.version,
                    ])?;
                }
                for content in &package.contents {
                    insert_content.execute(rusqlite::params![
                        id,
                        content.internal_path,
                        content.item_type,
                        content.display_name,
                    ])?;
                }
            }
        }

        missing = tx.execute(
            "UPDATE packages SET status = 'missing', scanned_at = ?1
             WHERE root_id = ?2 AND status != 'missing'
               AND rel_path NOT IN (SELECT rel_path FROM _seen_paths)",
            rusqlite::params![now, root_id],
        )? as i64;

        tx.execute("DROP TABLE IF EXISTS _seen_paths", [])?;
        tx.commit()?;

        db::resolve_dependencies(&mut conn, game_id)?;
    }

    finish_run(
        db,
        run_id,
        if control.cancel.load(Ordering::SeqCst) {
            "cancelled"
        } else {
            "completed"
        },
        total,
        added,
        updated,
        skipped,
        missing,
        corrupt,
        None,
    );

    emit(
        "done",
        total,
        total,
        added,
        updated,
        skipped,
        missing,
        corrupt,
        &root_path.to_string_lossy(),
        true,
        None,
    );

    Ok(ScanRootResult {
        added,
        updated,
        skipped,
        missing,
        corrupt,
        total,
    })
}

fn finish_run(
    db: &Db,
    run_id: i64,
    status: &str,
    total: i64,
    added: i64,
    updated: i64,
    skipped: i64,
    missing: i64,
    corrupt: i64,
    error: Option<&str>,
) {
    let conn = db.lock();
    let _ = conn.execute(
        "UPDATE scan_runs SET finished_at = ?1, status = ?2, total = ?3, added = ?4,
            updated = ?5, skipped = ?6, missing = ?7, corrupt = ?8, error = ?9
         WHERE id = ?10",
        rusqlite::params![
            Utc::now().to_rfc3339(),
            status,
            total,
            added,
            updated,
            skipped,
            missing,
            corrupt,
            error,
            run_id
        ],
    );
}

fn collect_files<F: FnMut(i64)>(
    root: &Path,
    cancel: &AtomicBool,
    mut progress: F,
) -> Vec<ScanFile> {
    let mut files = Vec::new();
    for entry in WalkDir::new(root)
        .follow_links(false)
        .into_iter()
        .filter_map(|entry| entry.ok())
    {
        if cancel.load(Ordering::SeqCst) {
            break;
        }
        let file_type = entry.file_type();
        // link 文件（VaM Box 链接模式产物）一律忽略，避免与真实文件重复入库
        if !file_type.is_file() {
            continue;
        }
        let file_name = entry.file_name().to_string_lossy().to_string();
        let lower = file_name.to_ascii_lowercase();
        let (matched, disabled) = if lower.ends_with(".var.disabled") {
            (true, true)
        } else if lower.ends_with(".var") {
            (true, false)
        } else {
            (false, false)
        };
        if !matched {
            continue;
        }
        let metadata = match entry.metadata() {
            Ok(metadata) => metadata,
            Err(_) => continue,
        };
        let rel_path = entry
            .path()
            .strip_prefix(root)
            .map(|path| path.to_string_lossy().replace('\\', "/"))
            .unwrap_or_else(|_| file_name.clone());
        let mtime = metadata
            .modified()
            .ok()
            .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
            .map(|duration| duration.as_secs() as i64)
            .unwrap_or(0);
        files.push(ScanFile {
            abs_path: entry.path().to_path_buf(),
            rel_path,
            file_name,
            size_bytes: metadata.len() as i64,
            mtime,
            disabled,
        });
        if files.len() % 100 == 0 {
            progress(files.len() as i64);
        }
    }
    progress(files.len() as i64);
    files
}

fn parse_file(file: &ScanFile) -> ParsedPackage {
    let stem = strip_var_suffix(&file.file_name);
    let (file_author, file_package, file_version) = parse_reference(&stem);
    let mut package = ParsedPackage {
        rel_path: file.rel_path.clone(),
        file_name: file.file_name.clone(),
        size_bytes: file.size_bytes,
        mtime: file.mtime,
        author: file_author,
        package_name: if file_package.is_empty() {
            stem.clone()
        } else {
            file_package
        },
        version: file_version,
        title: String::new(),
        description: String::new(),
        license: String::new(),
        promotional_link: String::new(),
        status: if file.disabled {
            "disabled".to_string()
        } else {
            "ok".to_string()
        },
        meta_status: "missing".to_string(),
        meta_json: "{}".to_string(),
        primary_type: "other".to_string(),
        content_types: String::new(),
        content_summary: BTreeMap::new(),
        thumb_source_kind: "none".to_string(),
        thumb_source_path: String::new(),
        dependencies: Vec::new(),
        contents: Vec::new(),
    };

    let sidecar = find_sidecar(&file.abs_path);
    if let Some(path) = sidecar {
        package.thumb_source_kind = "file".to_string();
        package.thumb_source_path = path.to_string_lossy().to_string();
    }

    let archive = File::open(&file.abs_path).and_then(|file| {
        ZipArchive::new(file)
            .map_err(|error| std::io::Error::new(std::io::ErrorKind::InvalidData, error))
    });

    let mut archive = match archive {
        Ok(archive) => archive,
        Err(_) => {
            package.status = "corrupt".to_string();
            package.meta_status = "invalid".to_string();
            package.title = package.package_name.clone();
            return package;
        }
    };

    let mut meta_text: Option<String> = None;
    let mut names: Vec<String> = Vec::new();
    for index in 0..archive.len() {
        let mut entry = match archive.by_index(index) {
            Ok(entry) => entry,
            Err(_) => continue,
        };
        if entry.is_dir() {
            continue;
        }
        let name = entry.name().to_string();
        let normalized = name.trim_start_matches("./").replace('\\', "/");
        if normalized.eq_ignore_ascii_case("meta.json") && meta_text.is_none() {
            if entry.size() <= 2 * 1024 * 1024 {
                let mut text = String::new();
                if entry.read_to_string(&mut text).is_ok() {
                    meta_text = Some(text);
                }
            }
        }
        names.push(normalized);
    }

    if let Some(text) = meta_text {
        if let Ok(value) = serde_json::from_str::<Value>(&text) {
            apply_meta(&mut package, &value, &text);
        } else {
            package.meta_status = "invalid".to_string();
        }
    }

    if package.title.is_empty() {
        package.title = package.package_name.clone();
    }
    if package.meta_status == "fallback" && package.package_name.is_empty() {
        package.package_name = stem.clone();
        package.title = stem;
    }

    let hint = format!(
        "{} {} {}",
        package.title, package.package_name, package.description
    );
    let (summary, primary_type, content_types, contents, thumb) =
        analyze_names(&names, &hint);
    package.content_summary = summary;
    package.primary_type = primary_type;
    package.content_types = content_types;
    package.contents = contents;
    if package.thumb_source_kind == "none" {
        if let Some(entry) = thumb {
            package.thumb_source_kind = "zip".to_string();
            package.thumb_source_path = entry;
        }
    }

    package
}

fn apply_meta(package: &mut ParsedPackage, value: &Value, text: &str) {
    package.meta_status = "ok".to_string();
    package.meta_json = if text.len() <= 256 * 1024 {
        text.to_string()
    } else {
        "{}".to_string()
    };
    // 包身份以文件名 Author.Package.Version 为准，meta 只补缺失字段
    if package.author.is_empty() {
        if let Some(author) = json_string(value, &["creatorName", "creator", "author"]) {
            if !author.trim().is_empty() {
                package.author = author;
            }
        }
    }
    if package.package_name.is_empty() {
        if let Some(name) = json_string(value, &["packageName", "package", "name"]) {
            if !name.trim().is_empty() {
                package.package_name = name;
            }
        }
    }
    if package.version.is_empty() {
        if let Some(version) = json_string(value, &["version", "packageVersion"]) {
            package.version = version;
        }
    }
    if let Some(title) = json_string(value, &["title", "displayName"]) {
        package.title = title;
    }
    if let Some(description) = json_string(value, &["description", "desc"]) {
        package.description = description;
    }
    if let Some(license) = json_string(value, &["license", "licence"]) {
        package.license = license;
    }
    if let Some(link) = json_string(value, &["promotionalLink", "promotional_link", "url"]) {
        package.promotional_link = link;
    }

    let mut raw_dependencies: Vec<String> = Vec::new();
    if let Some(dependencies) = value.get("dependencies") {
        if let Some(array) = dependencies.as_array() {
            for item in array {
                if let Some(reference) = item.as_str() {
                    raw_dependencies.push(reference.to_string());
                } else if let Some(reference) =
                    json_string(item, &["reference", "package", "name", "dependency"])
                {
                    raw_dependencies.push(reference);
                }
            }
        } else if let Some(map) = dependencies.as_object() {
            for reference in map.keys() {
                raw_dependencies.push(reference.to_string());
            }
        } else if let Some(reference) = dependencies.as_str() {
            raw_dependencies.push(reference.to_string());
        }
    }
    package.dependencies = raw_dependencies
        .into_iter()
        .filter(|reference| !reference.trim().is_empty())
        .map(|reference| {
            let (author, package_name, version) = parse_reference(reference.trim());
            ParsedDependency {
                raw_ref: reference,
                author,
                package: package_name,
                version,
            }
        })
        .collect();
}

fn json_string(value: &Value, keys: &[&str]) -> Option<String> {
    for key in keys {
        if let Some(field) = value.get(*key) {
            if let Some(text) = field.as_str() {
                return Some(text.to_string());
            }
            if let Some(number) = field.as_i64() {
                return Some(number.to_string());
            }
            if let Some(number) = field.as_f64() {
                return Some(number.to_string());
            }
        }
    }
    None
}

fn strip_var_suffix(file_name: &str) -> String {
    let lower = file_name.to_ascii_lowercase();
    if lower.ends_with(".var.disabled") {
        file_name[..file_name.len() - ".var.disabled".len()].to_string()
    } else if lower.ends_with(".var") {
        file_name[..file_name.len() - ".var".len()].to_string()
    } else {
        file_name.to_string()
    }
}

pub fn parse_reference(reference: &str) -> (String, String, String) {
    let cleaned = reference.trim();
    let parts: Vec<&str> = cleaned.split('.').collect();
    if parts.len() >= 3 {
        let last = parts[parts.len() - 1];
        let looks_like_version = last.eq_ignore_ascii_case("latest")
            || last
                .chars()
                .next()
                .map(|value| value.is_ascii_digit())
                .unwrap_or(false);
        if looks_like_version {
            // 重复下载会在版本号后附加 (1)/(2)，解析时去掉，避免被当成更高版本。
            let version = crate::db::strip_copy_markers(last).trim().to_string();
            return (
                parts[0].to_string(),
                parts[1..parts.len() - 1].join("."),
                if version.is_empty() {
                    last.to_string()
                } else {
                    version
                },
            );
        }
    }
    if parts.len() >= 2 {
        return (parts[0].to_string(), parts[1..].join("."), String::new());
    }
    (String::new(), cleaned.to_string(), String::new())
}

fn find_sidecar(path: &Path) -> Option<PathBuf> {
    let with_jpg = path.with_extension("jpg");
    if with_jpg.is_file() {
        return Some(with_jpg);
    }
    let appended = PathBuf::from(format!("{}.jpg", path.to_string_lossy()));
    if appended.is_file() {
        return Some(appended);
    }
    let with_png = path.with_extension("png");
    if with_png.is_file() {
        return Some(with_png);
    }
    None
}

fn analyze_names(
    names: &[String],
    hint: &str,
) -> (
    BTreeMap<String, i64>,
    String,
    String,
    Vec<ParsedContent>,
    Option<String>,
) {
    let mut counts: BTreeMap<String, i64> = BTreeMap::new();
    let mut contents: Vec<ParsedContent> = Vec::new();
    let mut best_thumb: Option<(i32, String)> = None;

    for name in names {
        let item_type = classify(name);
        *counts.entry(item_type.to_string()).or_insert(0) += 1;
        if let Some(score) = thumbnail_score(name) {
            let replace = best_thumb
                .as_ref()
                .map(|(best, _)| score > *best)
                .unwrap_or(true);
            if replace {
                best_thumb = Some((score, name.clone()));
            }
        }
        if contents.len() < 5000 && item_type != "texture" {
            let display_name = Path::new(name)
                .file_name()
                .map(|value| value.to_string_lossy().to_string())
                .unwrap_or_else(|| name.clone());
            contents.push(ParsedContent {
                internal_path: name.clone(),
                item_type: item_type.to_string(),
                display_name,
            });
        }
    }

    contents.sort_by(|a, b| {
        type_priority(&b.item_type)
            .cmp(&type_priority(&a.item_type))
            .then_with(|| a.internal_path.cmp(&b.internal_path))
    });
    contents.truncate(600);

    let mut primary_type = counts
        .iter()
        .max_by(|a, b| {
            type_priority(a.0)
                .cmp(&type_priority(b.0))
                .then_with(|| a.1.cmp(b.1))
        })
        .map(|(key, _)| key.clone())
        .unwrap_or_else(|| "other".to_string());

    // 有些贴图/皮肤包会附带外观预设，按路径会被判成 person。
    // 如果标题或描述明确是贴图 / 皮肤 / 眼睛 / 纹身等资源，且确实包含贴图，优先归到对应类型。
    if primary_type == "person" && counts.get("texture").copied().unwrap_or(0) > 0 {
        let hint = hint.to_ascii_lowercase();
        let skin_like = hint.contains("skin texture") || hint.contains("realskin");
        let texture_like = [
            "decal",
            "texture",
            "eye",
            "eyes",
            "shader",
            "makeup",
            "tattoo",
            "overlay",
            "writing",
        ]
        .iter()
        .any(|marker| hint.contains(marker));
        if skin_like {
            primary_type = "skin".to_string();
        } else if texture_like {
            primary_type = "texture".to_string();
        }
    }

    let content_types = counts.keys().cloned().collect::<Vec<_>>().join(",");
    (
        counts,
        primary_type,
        content_types,
        contents,
        best_thumb.map(|(_, name)| name),
    )
}

fn type_priority(item_type: &str) -> i32 {
    match item_type {
        "scene" => 100,
        "clothing" => 90,
        "hair" => 85,
        "pose" => 80,
        "morph" => 70,
        "skin" => 65,
        "plugin" => 60,
        "asset" => 50,
        "preset" => 45,
        "audio" => 30,
        "person" => 25,
        "texture" => 20,
        "custom" => 10,
        "atom" => 9,
        _ => 0,
    }
}

fn classify(name: &str) -> &'static str {
    let lower = name.to_ascii_lowercase();
    let path = lower.as_str();
    if path.starts_with("saves/scene/") {
        return "scene";
    }
    if path.starts_with("custom/atom/person/clothing/") {
        return "clothing";
    }
    if path.starts_with("custom/atom/person/hair/") {
        return "hair";
    }
    if path.starts_with("custom/atom/person/pose/") {
        return "pose";
    }
    if path.starts_with("custom/atom/person/morphs/") {
        return "morph";
    }
    if path.starts_with("custom/atom/person/skin/") {
        return "skin";
    }
    if path.starts_with("custom/atom/person/textures/") {
        return "texture";
    }
    if path.starts_with("custom/atom/person/plugins/") {
        return "plugin";
    }
    if path.starts_with("custom/atom/person/breastphysics/")
        || path.starts_with("custom/atom/person/glutephysics/")
    {
        return "morph";
    }
    if path.starts_with("custom/atom/person/") {
        return "person";
    }
    if path.starts_with("custom/clothing/") {
        // 眼睛/眼球着色器常被放进 Clothing 目录，实际是贴图资源。
        if path.contains("eye") {
            return "texture";
        }
        return "clothing";
    }
    if path.starts_with("custom/hair/") {
        return "hair";
    }
    if path.starts_with("custom/assets/") {
        return "asset";
    }
    if path.starts_with("custom/scripts/") || path.ends_with(".cs") || path.ends_with(".dll") {
        return "plugin";
    }
    if path.starts_with("sounds/") || is_audio(&lower) {
        return "audio";
    }
    if path.starts_with("saves/") {
        return "preset";
    }
    if is_image(&lower) {
        if path.starts_with("custom/") {
            return "texture";
        }
        return "texture";
    }
    if path.starts_with("custom/atom/") {
        return "atom";
    }
    if path.starts_with("custom/") {
        return "custom";
    }
    "other"
}

fn is_image(lower: &str) -> bool {
    lower.ends_with(".jpg")
        || lower.ends_with(".jpeg")
        || lower.ends_with(".png")
        || lower.ends_with(".webp")
        || lower.ends_with(".bmp")
        || lower.ends_with(".gif")
}

fn is_audio(lower: &str) -> bool {
    lower.ends_with(".wav")
        || lower.ends_with(".mp3")
        || lower.ends_with(".ogg")
        || lower.ends_with(".m4a")
        || lower.ends_with(".flac")
}

fn thumbnail_score(name: &str) -> Option<i32> {
    let lower = name.to_ascii_lowercase();
    if !is_image(&lower) {
        return None;
    }
    if [
        "bump",
        "normal",
        "specular",
        "gloss",
        "roughness",
        "emission",
        "mask",
        "alpha",
    ]
    .iter()
    .any(|marker| lower.contains(marker))
    {
        return None;
    }
    let mut score = if lower.starts_with("saves/scene/") {
        100
    } else if lower.starts_with("saves/") {
        90
    } else if lower.starts_with("custom/atom/person/") {
        80
    } else {
        50
    };
    if lower.ends_with(".jpg") || lower.ends_with(".jpeg") {
        score += 2;
    }
    Some(score)
}

pub fn extract_thumbnail(
    db_path: &Path,
    cache_path: &Path,
    kind: &str,
    source_path: &str,
) -> Result<()> {
    let source = if kind == "file" {
        PathBuf::from(source_path)
    } else {
        db_path.to_path_buf()
    };
    let bytes = match kind {
        "file" => std::fs::read(&source)
            .with_context(|| format!("读取缩略图失败: {}", source.display()))?,
        "zip" => {
            let file =
                File::open(&source).with_context(|| format!("无法打开包: {}", source.display()))?;
            let mut archive = ZipArchive::new(file)?;
            let mut entry = archive
                .by_name(source_path)
                .with_context(|| format!("包内缺少缩略图: {}", source_path))?;
            let mut buffer = Vec::new();
            entry.read_to_end(&mut buffer)?;
            buffer
        }
        _ => anyhow::bail!("没有可用缩略图"),
    };
    let normalized = normalize_thumbnail_bytes(&bytes)?;
    std::fs::write(cache_path, normalized)?;
    Ok(())
}

/// 缩略图统一按最长边缩放到 270，保持比例、不裁剪，编码为 JPEG。
pub fn normalize_thumbnail_bytes(bytes: &[u8]) -> Result<Vec<u8>> {
    use image::imageops::FilterType;

    let image = image::load_from_memory(bytes).context("无法解码缩略图")?;
    let (width, height) = (image.width(), image.height());
    if width == 0 || height == 0 {
        anyhow::bail!("缩略图尺寸为 0");
    }
    let (target_w, target_h) = if width >= height {
        (
            THUMB_MAX_SIDE,
            ((height as f64 * THUMB_MAX_SIDE as f64 / width as f64).round() as u32).max(1),
        )
    } else {
        (
            ((width as f64 * THUMB_MAX_SIDE as f64 / height as f64).round() as u32).max(1),
            THUMB_MAX_SIDE,
        )
    };
    let resized = if (width, height) == (target_w, target_h) {
        image
    } else {
        image.resize_exact(target_w, target_h, FilterType::Lanczos3)
    };
    let mut output = Vec::new();
    let mut encoder =
        image::codecs::jpeg::JpegEncoder::new_with_quality(&mut output, THUMB_JPEG_QUALITY);
    encoder.encode_image(&resized.to_rgb8())?;
    Ok(output)
}

/// 缓存文件是否已经是规范化缩略图（最长边 270）。
pub fn is_normalized_thumbnail(path: &Path) -> bool {
    image::ImageReader::open(path)
        .ok()
        .and_then(|reader| reader.with_guessed_format().ok())
        .and_then(|reader| reader.into_dimensions().ok())
        .map(|(width, height)| width.max(height) == THUMB_MAX_SIDE)
        .unwrap_or(false)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classifies_top_level_clothing_and_hair() {
        assert_eq!(
            classify("Custom/Clothing/Female/Author/Outfit/Outfit.vam"),
            "clothing"
        );
        assert_eq!(
            classify("Custom/Hair/Female/Author/Style/Style.vam"),
            "hair"
        );
        assert_eq!(
            classify("Custom/Clothing/Female/Author/Eye Shader/Eye.vam"),
            "texture"
        );
    }

    fn png_bytes(width: u32, height: u32) -> Vec<u8> {
        let image = image::RgbImage::from_pixel(width, height, image::Rgb([20, 40, 60]));
        let mut bytes = Vec::new();
        image::DynamicImage::ImageRgb8(image)
            .write_to(
                &mut std::io::Cursor::new(&mut bytes),
                image::ImageFormat::Png,
            )
            .unwrap();
        bytes
    }

    #[test]
    fn normalizes_thumbnail_to_longest_side_270() {
        let output = normalize_thumbnail_bytes(&png_bytes(640, 480)).unwrap();
        let decoded = image::load_from_memory(&output).unwrap();
        assert_eq!((decoded.width(), decoded.height()), (270, 203));

        let output = normalize_thumbnail_bytes(&png_bytes(200, 400)).unwrap();
        let decoded = image::load_from_memory(&output).unwrap();
        assert_eq!((decoded.width(), decoded.height()), (135, 270));
    }

    #[test]
    fn texture_pack_with_person_preset_is_not_person() {
        let names = vec![
            "Custom/Atom/Person/Appearance/Preset_A.vap".to_string(),
            "Custom/Atom/Person/Appearance/Preset_A.jpg".to_string(),
            "Custom/Atom/Person/Textures/A.png".to_string(),
            "Custom/Atom/Person/Textures/B.png".to_string(),
            "Custom/Atom/Person/Textures/C.png".to_string(),
        ];
        let (_, primary, _, _, _) = analyze_names(&names, "Body writing decals");
        assert_eq!(primary, "texture");
    }

    #[test]
    fn character_preset_stays_person() {
        let names = vec![
            "Custom/Atom/Person/Appearance/Preset_A.vap".to_string(),
            "Custom/Atom/Person/Appearance/Preset_A.jpg".to_string(),
            "Custom/Atom/Person/Textures/Skin.png".to_string(),
        ];
        let (_, primary, _, _, _) = analyze_names(&names, "Appearance preset for Mia");
        assert_eq!(primary, "person");
    }
}
