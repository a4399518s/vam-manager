use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::{Context, Result};
use chrono::Utc;
use rusqlite::types::Value;
use rusqlite::{params, params_from_iter, Connection, OptionalExtension, Row};

use crate::models::{
    AiTagCandidate, ContentItem, DependencyEdge, DuplicateDependentCount, DuplicateGroup,
    GameInstall, LibraryRoot, PackageDetail, PackagePage, PackageQuery, PackageSummary, PackageTag,
    PersonStats, ReverseDependency, ScanRunInfo, Tag, TagInput, TagOverview, Totals, TrashEntry,
};
use crate::person_detect::PersonCounts;

const SUMMARY_COLUMNS: &str = "
    p.id, p.root_id, l.kind, l.path, p.rel_path, p.file_name, p.author,
    p.package_name, p.version, p.title, p.size_bytes, p.mtime, p.status,
    p.meta_status, p.primary_type, p.content_types, p.thumb_cache_path,
    (SELECT COUNT(*) FROM package_dependencies d WHERE d.package_id = p.id) AS dep_count,
    (SELECT COUNT(*) FROM package_dependencies d WHERE d.package_id = p.id AND d.missing = 1) AS missing_dep_count,
    p.first_seen_at
";

const SUMMARY_FROM: &str = "FROM packages p JOIN library_roots l ON p.root_id = l.id";

pub fn now() -> String {
    Utc::now().to_rfc3339()
}

pub fn open(path: &Path) -> Result<Connection> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).ok();
    }
    let conn = Connection::open(path)
        .with_context(|| format!("无法打开数据库: {}", path.to_string_lossy()))?;
    conn.pragma_update(None, "journal_mode", "WAL")?;
    conn.pragma_update(None, "synchronous", "NORMAL")?;
    // WAL 文件在 checkpoint 之后默认不会缩容，一次全量扫描就会让它长期占着上百 MB。
    // 限制保留大小，并在启动时截断一次，剩余空间交还给系统。
    conn.pragma_update(None, "journal_size_limit", 16 * 1024 * 1024)?;
    conn.pragma_update(None, "foreign_keys", "ON")?;
    conn.busy_timeout(Duration::from_secs(10))?;
    migrate(&conn)?;
    let _ = checkpoint_truncate(&conn);
    Ok(conn)
}

/// 把 WAL 内容回写主库并截断 WAL 文件；仍有其它读事务时 SQLite 会自动退化为部分 checkpoint。
pub fn checkpoint_truncate(conn: &Connection) -> Result<()> {
    conn.query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |_| Ok(()))?;
    Ok(())
}

fn migrate(conn: &Connection) -> Result<()> {
    let version: i64 = conn.query_row("PRAGMA user_version", [], |row| row.get(0))?;
    if version < 1 {
        conn.execute_batch(SCHEMA_V1)?;
        conn.pragma_update(None, "user_version", 1)?;
    }
    if version < 2 {
        conn.execute_batch(SCHEMA_V2)?;
        conn.pragma_update(None, "user_version", 2)?;
    }
    if version < 3 {
        conn.execute_batch(SCHEMA_V3)?;
        conn.pragma_update(None, "user_version", 3)?;
    }
    if version < 4 {
        conn.execute_batch(SCHEMA_V4)?;
        conn.pragma_update(None, "user_version", 4)?;
    }
    if version < 5 {
        conn.execute_batch(SCHEMA_V5)?;
        conn.pragma_update(None, "user_version", 5)?;
    }
    if version < 6 {
        conn.execute_batch(SCHEMA_V6)?;
        conn.pragma_update(None, "user_version", 6)?;
    }
    if version < 7 {
        // V7 的永久忽略表已废弃，新库不再创建。
        conn.pragma_update(None, "user_version", 7)?;
    }
    if version < 8 {
        // 清理旧版本遗留的忽略表；相关文件下次扫描会重新入库。
        conn.execute_batch(SCHEMA_V8)?;
        conn.pragma_update(None, "user_version", 8)?;
    }
    if version < 9 {
        conn.execute_batch(SCHEMA_V9)?;
        conn.pragma_update(None, "user_version", 9)?;
    }
    if version < 10 {
        conn.execute_batch(SCHEMA_V10)?;
        migrate_detector_tags(conn)?;
        conn.pragma_update(None, "user_version", 10)?;
    }
    if version < 11 {
        conn.execute_batch(SCHEMA_V11)?;
        conn.pragma_update(None, "user_version", 11)?;
    }
    if version < 12 {
        conn.execute_batch(SCHEMA_V12)?;
        conn.pragma_update(None, "user_version", 12)?;
    }
    if version < 13 {
        conn.execute_batch(SCHEMA_V13)?;
        conn.pragma_update(None, "user_version", 13)?;
    }
    if version < 14 {
        conn.execute_batch(SCHEMA_V14)?;
        conn.pragma_update(None, "user_version", 14)?;
    }
    if version < 15 {
        conn.execute_batch(SCHEMA_V15)?;
        conn.pragma_update(None, "user_version", 15)?;
    }
    if version < 16 {
        conn.execute_batch(SCHEMA_V16)?;
        conn.pragma_update(None, "user_version", 16)?;
    }
    if version < 17 {
        conn.execute_batch(SCHEMA_V17)?;
        conn.pragma_update(None, "user_version", 17)?;
    }
    Ok(())
}

/// V16：服装固定与同步状态。
/// `pinned` 是最终生效状态；`auto_pinned` 由固定人物自动带出；
/// `pin_override=1` 表示用户手动设置过，自动联动不再覆盖。
const SCHEMA_V16: &str = r#"
ALTER TABLE clothing_items ADD COLUMN pinned INTEGER NOT NULL DEFAULT 0;
ALTER TABLE clothing_items ADD COLUMN auto_pinned INTEGER NOT NULL DEFAULT 0;
ALTER TABLE clothing_items ADD COLUMN pin_override INTEGER NOT NULL DEFAULT 0;
ALTER TABLE clothing_items ADD COLUMN synced_file TEXT;

CREATE INDEX IF NOT EXISTS idx_clothing_items_pinned ON clothing_items(pinned);

CREATE TABLE IF NOT EXISTS character_clothing_pins (
    character_id INTEGER NOT NULL REFERENCES characters(id) ON DELETE CASCADE,
    clothing_id INTEGER NOT NULL REFERENCES clothing_items(id) ON DELETE CASCADE,
    created_at TEXT NOT NULL,
    PRIMARY KEY (character_id, clothing_id)
);

CREATE INDEX IF NOT EXISTS idx_character_clothing_pins_clothing
    ON character_clothing_pins(clothing_id);
"#;

/// V17：重复副本移除记录。保留包详情据此展示灰色路径，
/// 「文件夹筛选」也同时匹配真实路径与这些已移除副本路径。
const SCHEMA_V17: &str = r#"
CREATE TABLE IF NOT EXISTS duplicate_removals (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    kept_package_id INTEGER NOT NULL REFERENCES packages(id) ON DELETE CASCADE,
    removed_package_id INTEGER,
    removed_path TEXT NOT NULL,
    created_at TEXT NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_duplicate_removals_kept
    ON duplicate_removals(kept_package_id);
"#;

/// V15：服装库。服装条目与标签均来自包内 `.vam` 的 `tags` 字段；
/// 标签按 VaM 游戏内的「局部 / 种类 / 其它」三组结构归类，与包标签体系相互独立。
const SCHEMA_V15: &str = r#"
CREATE TABLE IF NOT EXISTS clothing_items (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    package_id INTEGER NOT NULL REFERENCES packages(id) ON DELETE CASCADE,
    internal_path TEXT NOT NULL,
    uid TEXT NOT NULL DEFAULT '',
    display_name TEXT NOT NULL DEFAULT '',
    creator TEXT NOT NULL DEFAULT '',
    gender TEXT NOT NULL DEFAULT 'unknown',
    item_type TEXT NOT NULL DEFAULT '',
    preview_internal TEXT NOT NULL DEFAULT '',
    tag_count INTEGER NOT NULL DEFAULT 0,
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL,
    UNIQUE(package_id, internal_path)
);

CREATE INDEX IF NOT EXISTS idx_clothing_items_package ON clothing_items(package_id);
CREATE INDEX IF NOT EXISTS idx_clothing_items_gender ON clothing_items(gender);

CREATE TABLE IF NOT EXISTS clothing_item_tags (
    clothing_id INTEGER NOT NULL REFERENCES clothing_items(id) ON DELETE CASCADE,
    tag_key TEXT NOT NULL,
    tag_name TEXT NOT NULL,
    tag_group TEXT NOT NULL,
    PRIMARY KEY (clothing_id, tag_key)
);

CREATE INDEX IF NOT EXISTS idx_clothing_item_tags_key ON clothing_item_tags(tag_key);
CREATE INDEX IF NOT EXISTS idx_clothing_item_tags_group ON clothing_item_tags(tag_group);

CREATE TABLE IF NOT EXISTS clothing_index_state (
    package_id INTEGER PRIMARY KEY REFERENCES packages(id) ON DELETE CASCADE,
    indexed_at TEXT NOT NULL,
    item_count INTEGER NOT NULL DEFAULT 0
);
"#;

/// V14：人物预设固定标记与同步状态。pinned_preset=1 表示固定预设；
/// synced_preset 记录已同步到 VaM Appearance 目录的文件名（含 Preset_ 前缀）。
const SCHEMA_V14: &str = r#"
ALTER TABLE characters ADD COLUMN pinned_preset INTEGER NOT NULL DEFAULT 0;
ALTER TABLE characters ADD COLUMN synced_preset TEXT;
"#;

/// V13：分组支持手动拖拽排序。sort_order 在同一父分组下递增，迁移时按原有名称顺序初始化。
const SCHEMA_V13: &str = r#"
ALTER TABLE package_groups ADD COLUMN sort_order INTEGER NOT NULL DEFAULT 0;

UPDATE package_groups SET sort_order = (
    SELECT COUNT(*) FROM package_groups g2
    WHERE g2.game_id = package_groups.game_id
      AND (lower(g2.name) < lower(package_groups.name)
           OR (lower(g2.name) = lower(package_groups.name)
               AND g2.created_at < package_groups.created_at))
);
"#;

/// V12：人物库。人物记录归属到资源包；分组、删除等操作继续走包级语义。
const SCHEMA_V12: &str = r#"
CREATE TABLE IF NOT EXISTS characters (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    package_id INTEGER NOT NULL REFERENCES packages(id) ON DELETE CASCADE,
    internal_path TEXT NOT NULL,
    source_type TEXT NOT NULL,
    atom_id TEXT NOT NULL DEFAULT '',
    display_name TEXT NOT NULL DEFAULT '',
    gender TEXT NOT NULL DEFAULT 'unknown',
    gender_source TEXT NOT NULL DEFAULT '',
    base_character TEXT NOT NULL DEFAULT '',
    morph_count INTEGER NOT NULL DEFAULT 0,
    morph_nonzero INTEGER NOT NULL DEFAULT 0,
    clothing_json TEXT NOT NULL DEFAULT '[]',
    hair_json TEXT NOT NULL DEFAULT '[]',
    preview_internal TEXT NOT NULL DEFAULT '',
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL,
    UNIQUE(package_id, internal_path, atom_id)
);

CREATE INDEX IF NOT EXISTS idx_characters_package ON characters(package_id);
CREATE INDEX IF NOT EXISTS idx_characters_gender ON characters(gender);

CREATE TABLE IF NOT EXISTS character_refs (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    character_id INTEGER NOT NULL REFERENCES characters(id) ON DELETE CASCADE,
    uid TEXT NOT NULL,
    asset_path TEXT NOT NULL DEFAULT '',
    category TEXT NOT NULL DEFAULT '',
    resolved_package_id INTEGER REFERENCES packages(id) ON DELETE SET NULL,
    missing INTEGER NOT NULL DEFAULT 0
);

CREATE INDEX IF NOT EXISTS idx_character_refs_character ON character_refs(character_id);
CREATE INDEX IF NOT EXISTS idx_character_refs_uid ON character_refs(uid);
CREATE INDEX IF NOT EXISTS idx_character_refs_resolved ON character_refs(resolved_package_id);

CREATE TABLE IF NOT EXISTS character_index_state (
    package_id INTEGER PRIMARY KEY REFERENCES packages(id) ON DELETE CASCADE,
    indexed_at TEXT NOT NULL,
    character_count INTEGER NOT NULL DEFAULT 0
);
"#;

/// V11：记录工具写入的 VaM 收藏标记，取消同步时只清理自己创建的部分。
const SCHEMA_V11: &str = r#"
CREATE TABLE IF NOT EXISTS od_favorites (
    game_id TEXT NOT NULL,
    package_id INTEGER NOT NULL,
    marker_path TEXT NOT NULL,
    created_at TEXT NOT NULL,
    PRIMARY KEY (game_id, marker_path)
);

CREATE INDEX IF NOT EXISTS idx_od_favorites_package ON od_favorites(package_id);
"#;

/// V10：人物检测结果改为独立属性表；把旧版本写入标签的检测结果迁移过来并清理。
const SCHEMA_V10: &str = r#"
CREATE TABLE IF NOT EXISTS package_person_stats (
    package_id INTEGER PRIMARY KEY REFERENCES packages(id) ON DELETE CASCADE,
    person_count INTEGER NOT NULL DEFAULT 0,
    male_count INTEGER NOT NULL DEFAULT 0,
    female_count INTEGER NOT NULL DEFAULT 0,
    unknown_count INTEGER NOT NULL DEFAULT 0,
    updated_at TEXT NOT NULL
);
"#;

/// 旧版人物检测以 `人数 / 男人 / 女人 / 性别未知 / 人物:0` 标签保存。
/// 这里汇总为人物属性行，并删除这些检测来源的标签关联，避免继续混在标签筛选里。
fn migrate_detector_tags(conn: &Connection) -> Result<()> {
    let mut stmt = conn.prepare(
        "SELECT pt.package_id, t.category, t.name
         FROM package_tags pt JOIN tags t ON t.id = pt.tag_id
         WHERE pt.source = 'detector'",
    )?;
    let rows = stmt.query_map([], |row| {
        Ok((
            row.get::<_, i64>(0)?,
            row.get::<_, String>(1)?,
            row.get::<_, String>(2)?,
        ))
    })?;
    let mut stats: HashMap<i64, (i64, i64, i64, i64)> = HashMap::new();
    for row in rows {
        let (package_id, category, name) = row?;
        let value = name.trim().parse::<i64>().unwrap_or(0).max(0);
        let entry = stats.entry(package_id).or_insert((0, 0, 0, 0));
        match category.as_str() {
            "人数" => entry.0 = value,
            "男人" => entry.1 = value,
            "女人" => entry.2 = value,
            "性别未知" => entry.3 = value,
            "人物" => entry.0 = 0,
            _ => {}
        }
    }
    drop(stmt);

    for (package_id, (person, male, female, unknown)) in stats {
        let person = if person > 0 {
            person
        } else {
            male + female + unknown
        };
        conn.execute(
            "INSERT OR REPLACE INTO package_person_stats
                (package_id, person_count, male_count, female_count, unknown_count, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            params![package_id, person, male, female, unknown, now()],
        )?;
    }

    conn.execute("DELETE FROM package_tags WHERE source = 'detector'", [])?;
    conn.execute(
        "DELETE FROM tags WHERE category IN ('人数', '男人', '女人', '性别未知')
         AND NOT EXISTS (SELECT 1 FROM package_tags pt WHERE pt.tag_id = tags.id)",
        [],
    )?;
    conn.execute(
        "DELETE FROM tags WHERE category = '人物' AND name = '0'
         AND NOT EXISTS (SELECT 1 FROM package_tags pt WHERE pt.tag_id = tags.id)",
        [],
    )?;
    Ok(())
}

/// V8：移除旧版本的永久忽略表。
const SCHEMA_V8: &str = "DROP TABLE IF EXISTS ignored_packages;";

/// V9：标签系统。标签按「分类 + 名称」唯一，包与标签多对多，并标记来源（手动 / AI）。
const SCHEMA_V9: &str = r#"
CREATE TABLE IF NOT EXISTS tags (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    category TEXT NOT NULL DEFAULT '',
    name TEXT NOT NULL,
    color TEXT NOT NULL DEFAULT '',
    created_at TEXT NOT NULL,
    UNIQUE(category, name)
);

CREATE TABLE IF NOT EXISTS package_tags (
    package_id INTEGER NOT NULL REFERENCES packages(id) ON DELETE CASCADE,
    tag_id INTEGER NOT NULL REFERENCES tags(id) ON DELETE CASCADE,
    source TEXT NOT NULL DEFAULT 'manual',
    created_at TEXT NOT NULL,
    PRIMARY KEY (package_id, tag_id)
);

CREATE INDEX IF NOT EXISTS idx_package_tags_tag ON package_tags(tag_id);
CREATE INDEX IF NOT EXISTS idx_package_tags_source ON package_tags(source);
CREATE INDEX IF NOT EXISTS idx_tags_category ON tags(category);
"#;

/// VaM 本体的 AddonPackages 只作为按需启动的链接入口，不再算作资源库。
const SCHEMA_V6: &str = r#"
DELETE FROM library_roots WHERE kind = 'default';
DELETE FROM od_selected WHERE package_id NOT IN (SELECT id FROM packages);
DELETE FROM od_links WHERE package_id NOT IN (SELECT id FROM packages);
"#;

const SCHEMA_V5: &str = r#"
CREATE TABLE IF NOT EXISTS package_groups (
    id TEXT PRIMARY KEY,
    game_id TEXT NOT NULL REFERENCES game_installs(id) ON DELETE CASCADE,
    parent_id TEXT REFERENCES package_groups(id) ON DELETE CASCADE,
    name TEXT NOT NULL,
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_groups_game ON package_groups(game_id);
CREATE INDEX IF NOT EXISTS idx_groups_parent ON package_groups(parent_id);

CREATE TABLE IF NOT EXISTS package_group_items (
    group_id TEXT NOT NULL REFERENCES package_groups(id) ON DELETE CASCADE,
    package_id INTEGER NOT NULL REFERENCES packages(id) ON DELETE CASCADE,
    added_at TEXT NOT NULL,
    PRIMARY KEY (group_id, package_id)
);

CREATE INDEX IF NOT EXISTS idx_group_items_package ON package_group_items(package_id);
"#;

const SCHEMA_V4: &str = r#"
ALTER TABLE game_installs ADD COLUMN launch_mode TEXT NOT NULL DEFAULT 'desktop';
"#;

const SCHEMA_V3: &str = r#"
CREATE TABLE IF NOT EXISTS hub_wishlist (
    resource_id TEXT PRIMARY KEY,
    payload TEXT NOT NULL,
    added_at TEXT NOT NULL
);
"#;

const SCHEMA_V2: &str = r#"
CREATE TABLE IF NOT EXISTS od_selected (
    game_id TEXT NOT NULL,
    package_id INTEGER NOT NULL,
    added_at TEXT NOT NULL,
    PRIMARY KEY (game_id, package_id)
);

CREATE TABLE IF NOT EXISTS od_links (
    id TEXT PRIMARY KEY,
    game_id TEXT NOT NULL,
    package_id INTEGER NOT NULL,
    link_path TEXT NOT NULL UNIQUE,
    target_path TEXT NOT NULL,
    link_kind TEXT NOT NULL,
    status TEXT NOT NULL DEFAULT 'pending',
    created_at TEXT NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_od_links_game ON od_links(game_id);
CREATE INDEX IF NOT EXISTS idx_od_links_package ON od_links(package_id);
"#;

pub fn recover_od_links(conn: &Connection) -> Result<()> {
    let mut stmt =
        conn.prepare("SELECT id, link_path, target_path FROM od_links WHERE status = 'pending'")?;
    let rows: Vec<(String, String, String)> = stmt
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))?
        .collect::<rusqlite::Result<_>>()?;
    drop(stmt);
    for (id, link_path, target_path) in rows {
        let path = PathBuf::from(&link_path);
        if let Ok(meta) = path.symlink_metadata() {
            if meta.file_type().is_symlink() {
                let _ = std::fs::remove_file(&path);
            } else if same_file_fingerprint(&path, Path::new(&target_path)) {
                let _ = std::fs::remove_file(&path);
            }
        }
        conn.execute("DELETE FROM od_links WHERE id = ?1", params![id])?;
    }
    Ok(())
}

pub(crate) fn same_file_fingerprint(a: &Path, b: &Path) -> bool {
    let (Ok(meta_a), Ok(meta_b)) = (std::fs::metadata(a), std::fs::metadata(b)) else {
        return false;
    };
    meta_a.len() == meta_b.len() && meta_a.modified().ok() == meta_b.modified().ok()
}

const SCHEMA_V1: &str = r#"
CREATE TABLE IF NOT EXISTS settings (
    key TEXT PRIMARY KEY,
    value TEXT NOT NULL,
    updated_at TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS game_installs (
    id TEXT PRIMARY KEY,
    name TEXT NOT NULL,
    exe_path TEXT NOT NULL,
    root_dir TEXT NOT NULL,
    launch_entry TEXT NOT NULL,
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS library_roots (
    id TEXT PRIMARY KEY,
    game_id TEXT NOT NULL REFERENCES game_installs(id) ON DELETE CASCADE,
    path TEXT NOT NULL,
    kind TEXT NOT NULL DEFAULT 'external',
    enabled INTEGER NOT NULL DEFAULT 1,
    created_at TEXT NOT NULL,
    UNIQUE(game_id, path)
);

CREATE TABLE IF NOT EXISTS packages (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    package_key TEXT NOT NULL UNIQUE,
    root_id TEXT NOT NULL REFERENCES library_roots(id) ON DELETE CASCADE,
    rel_path TEXT NOT NULL,
    file_name TEXT NOT NULL,
    author TEXT NOT NULL DEFAULT '',
    package_name TEXT NOT NULL DEFAULT '',
    version TEXT NOT NULL DEFAULT '',
    title TEXT NOT NULL DEFAULT '',
    description TEXT NOT NULL DEFAULT '',
    license TEXT NOT NULL DEFAULT '',
    promotional_link TEXT NOT NULL DEFAULT '',
    size_bytes INTEGER NOT NULL DEFAULT 0,
    mtime INTEGER NOT NULL DEFAULT 0,
    status TEXT NOT NULL DEFAULT 'ok',
    meta_status TEXT NOT NULL DEFAULT 'ok',
    meta_json TEXT NOT NULL DEFAULT '{}',
    primary_type TEXT NOT NULL DEFAULT 'other',
    content_types TEXT NOT NULL DEFAULT '',
    content_summary TEXT NOT NULL DEFAULT '{}',
    thumb_source_kind TEXT NOT NULL DEFAULT 'none',
    thumb_source_path TEXT NOT NULL DEFAULT '',
    thumb_cache_path TEXT NOT NULL DEFAULT '',
    first_seen_at TEXT NOT NULL,
    scanned_at TEXT NOT NULL,
    installed_at TEXT,
    UNIQUE(root_id, rel_path)
);

CREATE INDEX IF NOT EXISTS idx_packages_root ON packages(root_id);
CREATE INDEX IF NOT EXISTS idx_packages_name ON packages(package_name COLLATE NOCASE);
CREATE INDEX IF NOT EXISTS idx_packages_author ON packages(author COLLATE NOCASE);
CREATE INDEX IF NOT EXISTS idx_packages_status ON packages(status);
CREATE INDEX IF NOT EXISTS idx_packages_type ON packages(primary_type);

CREATE TABLE IF NOT EXISTS package_dependencies (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    package_id INTEGER NOT NULL REFERENCES packages(id) ON DELETE CASCADE,
    raw_ref TEXT NOT NULL,
    dep_author TEXT NOT NULL DEFAULT '',
    dep_package TEXT NOT NULL DEFAULT '',
    dep_version TEXT NOT NULL DEFAULT '',
    resolved_package_id INTEGER REFERENCES packages(id) ON DELETE SET NULL,
    missing INTEGER NOT NULL DEFAULT 0
);

CREATE INDEX IF NOT EXISTS idx_deps_package ON package_dependencies(package_id);
CREATE INDEX IF NOT EXISTS idx_deps_resolved ON package_dependencies(resolved_package_id);
CREATE INDEX IF NOT EXISTS idx_deps_name ON package_dependencies(dep_author COLLATE NOCASE, dep_package COLLATE NOCASE);

CREATE TABLE IF NOT EXISTS content_items (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    package_id INTEGER NOT NULL REFERENCES packages(id) ON DELETE CASCADE,
    internal_path TEXT NOT NULL,
    item_type TEXT NOT NULL,
    display_name TEXT NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_content_package ON content_items(package_id);

CREATE TABLE IF NOT EXISTS package_prefs (
    package_key TEXT PRIMARY KEY,
    fav INTEGER NOT NULL DEFAULT 0,
    hidden INTEGER NOT NULL DEFAULT 0,
    source TEXT NOT NULL DEFAULT 'local',
    updated_at TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS link_records (
    id TEXT PRIMARY KEY,
    plan_id TEXT NOT NULL DEFAULT '',
    link_path TEXT NOT NULL,
    target_path TEXT NOT NULL,
    link_type TEXT NOT NULL,
    status TEXT NOT NULL DEFAULT 'active',
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS operation_journal (
    id TEXT PRIMARY KEY,
    op_type TEXT NOT NULL,
    package_key TEXT NOT NULL DEFAULT '',
    source_path TEXT NOT NULL DEFAULT '',
    target_path TEXT NOT NULL DEFAULT '',
    status TEXT NOT NULL DEFAULT 'pending',
    error TEXT,
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS od_selected (
    game_id TEXT NOT NULL,
    package_id INTEGER NOT NULL,
    added_at TEXT NOT NULL,
    PRIMARY KEY (game_id, package_id)
);

CREATE TABLE IF NOT EXISTS od_links (
    id TEXT PRIMARY KEY,
    game_id TEXT NOT NULL,
    package_id INTEGER NOT NULL,
    link_path TEXT NOT NULL UNIQUE,
    target_path TEXT NOT NULL,
    link_kind TEXT NOT NULL,
    status TEXT NOT NULL DEFAULT 'pending',
    created_at TEXT NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_od_links_game ON od_links(game_id);
CREATE INDEX IF NOT EXISTS idx_od_links_package ON od_links(package_id);

CREATE TABLE IF NOT EXISTS scan_runs (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    game_id TEXT NOT NULL,
    root_id TEXT NOT NULL,
    started_at TEXT NOT NULL,
    finished_at TEXT,
    status TEXT NOT NULL DEFAULT 'running',
    total INTEGER NOT NULL DEFAULT 0,
    added INTEGER NOT NULL DEFAULT 0,
    updated INTEGER NOT NULL DEFAULT 0,
    skipped INTEGER NOT NULL DEFAULT 0,
    missing INTEGER NOT NULL DEFAULT 0,
    corrupt INTEGER NOT NULL DEFAULT 0,
    error TEXT
);
"#;

// ---------- Hub 收藏夹 ----------

pub fn wishlist_rows(conn: &Connection) -> Result<Vec<(String, String)>> {
    let mut stmt =
        conn.prepare("SELECT resource_id, payload FROM hub_wishlist ORDER BY added_at DESC")?;
    let rows = stmt.query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?;
    let mut out = Vec::new();
    for row in rows {
        out.push(row?);
    }
    Ok(out)
}

pub fn wishlist_upsert(conn: &mut Connection, resource_id: &str, payload: &str) -> Result<()> {
    conn.execute(
        "INSERT INTO hub_wishlist (resource_id, payload, added_at) VALUES (?1, ?2, ?3)
         ON CONFLICT(resource_id) DO UPDATE SET payload = excluded.payload, added_at = excluded.added_at",
        params![resource_id, payload, now()],
    )?;
    Ok(())
}

pub fn wishlist_remove(conn: &mut Connection, resource_id: &str) -> Result<()> {
    conn.execute(
        "DELETE FROM hub_wishlist WHERE resource_id = ?1",
        params![resource_id],
    )?;
    Ok(())
}

pub fn wishlist_clear(conn: &mut Connection) -> Result<()> {
    conn.execute("DELETE FROM hub_wishlist", [])?;
    Ok(())
}

// ---------- 本地包存在性查询（Hub 安装用） ----------

/// 精确文件名是否已索引（非 missing）。
pub fn local_file_exists(conn: &Connection, file_name: &str) -> Result<bool> {
    let found = conn
        .query_row(
            "SELECT 1 FROM packages WHERE file_name = ?1 AND status != 'missing' LIMIT 1",
            params![file_name],
            |_| Ok(()),
        )
        .optional()?;
    Ok(found.is_some())
}

/// 任意版本的同名包（作者.包名）是否已索引。
pub fn local_package_any_version(
    conn: &Connection,
    author: &str,
    package_name: &str,
) -> Result<bool> {
    if author.is_empty() || package_name.is_empty() {
        return Ok(false);
    }
    let found = conn
        .query_row(
            "SELECT 1 FROM packages WHERE lower(author) = ?1 AND lower(package_name) = ?2 AND status NOT IN ('missing', 'trashed') LIMIT 1",
            params![author.to_lowercase(), package_name.to_lowercase()],
            |_| Ok(()),
        )
        .optional()?;
    Ok(found.is_some())
}

pub fn get_setting(conn: &Connection, key: &str) -> Result<Option<String>> {
    if crate::config::is_initialized() {
        return Ok(crate::config::get(key));
    }
    // 配置未初始化（单元测试等）时沿用数据库表。
    let value = conn
        .query_row(
            "SELECT value FROM settings WHERE key = ?1",
            params![key],
            |row| row.get::<_, String>(0),
        )
        .optional()?;
    Ok(value)
}

pub fn set_setting(conn: &Connection, key: &str, value: &str) -> Result<()> {
    if crate::config::is_initialized() {
        return crate::config::set(key, value).map_err(|error| anyhow::anyhow!(error));
    }
    conn.execute(
        "INSERT INTO settings(key, value, updated_at) VALUES (?1, ?2, ?3)
         ON CONFLICT(key) DO UPDATE SET value = excluded.value, updated_at = excluded.updated_at",
        params![key, value, now()],
    )?;
    Ok(())
}

pub fn remove_setting(conn: &Connection, key: &str) -> Result<()> {
    if crate::config::is_initialized() {
        return crate::config::remove(key).map_err(|error| anyhow::anyhow!(error));
    }
    conn.execute("DELETE FROM settings WHERE key = ?1", params![key])?;
    Ok(())
}

pub fn keys_with_prefix(conn: &Connection, prefix: &str) -> Result<Vec<String>> {
    if crate::config::is_initialized() {
        return Ok(crate::config::keys_with_prefix(prefix));
    }
    let mut stmt = conn.prepare("SELECT key FROM settings WHERE key LIKE ?1 ORDER BY key")?;
    let rows = stmt.query_map([format!("{prefix}%")], |row| row.get::<_, String>(0))?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

pub fn all_settings(conn: &Connection) -> Result<BTreeMap<String, String>> {
    if crate::config::is_initialized() {
        return Ok(crate::config::all());
    }
    let mut stmt = conn.prepare("SELECT key, value FROM settings ORDER BY key")?;
    let rows = stmt.query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?;
    let mut map = BTreeMap::new();
    for row in rows {
        let (key, value) = row?;
        map.insert(key, value);
    }
    Ok(map)
}

fn row_to_summary(row: &Row<'_>) -> rusqlite::Result<PackageSummary> {
    let kind: String = row.get(2)?;
    let library_path: String = row.get(3)?;
    let library_name = if kind == "default" {
        "默认库".to_string()
    } else {
        Path::new(&library_path)
            .file_name()
            .map(|value| value.to_string_lossy().to_string())
            .filter(|value| !value.is_empty())
            .unwrap_or_else(|| library_path.clone())
    };
    let content_types: String = row.get(15)?;
    let thumb_cache: String = row.get(16)?;
    Ok(PackageSummary {
        id: row.get(0)?,
        root_id: row.get(1)?,
        library_name,
        library_path,
        rel_path: row.get(4)?,
        file_name: row.get(5)?,
        author: row.get(6)?,
        package_name: row.get(7)?,
        version: row.get(8)?,
        title: row.get(9)?,
        size_bytes: row.get(10)?,
        mtime: row.get(11)?,
        status: row.get(12)?,
        meta_status: row.get(13)?,
        primary_type: row.get(14)?,
        content_types: content_types
            .split(',')
            .filter(|value| !value.is_empty())
            .map(|value| value.to_string())
            .collect(),
        dependency_count: row.get(17)?,
        missing_dependency_count: row.get(18)?,
        thumb_cache_path: if thumb_cache.is_empty() {
            None
        } else {
            Some(thumb_cache)
        },
        first_seen_at: row.get(19)?,
        tags: Vec::new(),
        person: None,
    })
}

pub fn list_games(conn: &Connection) -> Result<Vec<GameInstall>> {
    let mut stmt = conn.prepare(
        "SELECT g.id, g.name, g.exe_path, g.root_dir, g.launch_mode, g.created_at, g.updated_at,
            (SELECT COUNT(*) FROM packages p JOIN library_roots l ON p.root_id = l.id
                WHERE l.game_id = g.id AND p.status NOT IN ('missing', 'trashed', 'aliased')) AS package_count,
            (SELECT COUNT(*) FROM library_roots l WHERE l.game_id = g.id) AS library_count
         FROM game_installs g
         ORDER BY g.created_at ASC",
    )?;
    let rows = stmt.query_map([], |row| {
        Ok(GameInstall {
            id: row.get(0)?,
            name: row.get(1)?,
            exe_path: row.get(2)?,
            root_dir: row.get(3)?,
            launch_mode: row.get(4)?,
            created_at: row.get(5)?,
            updated_at: row.get(6)?,
            package_count: row.get(7)?,
            library_count: row.get(8)?,
        })
    })?;
    Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
}

pub fn list_libraries(conn: &Connection, game_id: &str) -> Result<Vec<LibraryRoot>> {
    let mut stmt = conn.prepare(
        "SELECT l.id, l.game_id, l.path,
            CASE l.kind WHEN 'default' THEN 'default' ELSE 'external' END AS kind,
            l.enabled,
            (SELECT COUNT(*) FROM packages p WHERE p.root_id = l.id AND p.status NOT IN ('missing', 'trashed', 'aliased')) AS package_count
         FROM library_roots l
         WHERE l.game_id = ?1
         ORDER BY CASE l.kind WHEN 'default' THEN 0 ELSE 1 END, l.path COLLATE NOCASE",
    )?;
    let rows = stmt.query_map(params![game_id], |row| {
        let enabled: i64 = row.get(4)?;
        Ok(LibraryRoot {
            id: row.get(0)?,
            game_id: row.get(1)?,
            path: row.get(2)?,
            kind: row.get(3)?,
            enabled: enabled != 0,
            package_count: row.get(5)?,
        })
    })?;
    Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
}

pub fn get_game(conn: &Connection, game_id: &str) -> Result<Option<GameInstall>> {
    Ok(list_games(conn)?
        .into_iter()
        .find(|game| game.id == game_id))
}

pub fn get_totals(conn: &Connection, game_id: &str) -> Result<Totals> {
    let packages: i64 = conn.query_row(
        "SELECT COUNT(*) FROM packages p JOIN library_roots l ON p.root_id = l.id
         WHERE l.game_id = ?1 AND p.status NOT IN ('missing', 'trashed', 'aliased')",
        params![game_id],
        |row| row.get(0),
    )?;
    let missing: i64 = conn.query_row(
        "SELECT COUNT(*) FROM packages p JOIN library_roots l ON p.root_id = l.id
         WHERE l.game_id = ?1 AND p.status IN ('missing', 'trashed')",
        params![game_id],
        |row| row.get(0),
    )?;
    let libraries: i64 = conn.query_row(
        "SELECT COUNT(*) FROM library_roots WHERE game_id = ?1",
        params![game_id],
        |row| row.get(0),
    )?;
    let disk_bytes: i64 = conn.query_row(
        "SELECT COALESCE(SUM(p.size_bytes), 0) FROM packages p JOIN library_roots l ON p.root_id = l.id
         WHERE l.game_id = ?1 AND p.status NOT IN ('missing', 'trashed', 'aliased')",
        params![game_id],
        |row| row.get(0),
    )?;
    // 人物与服装数量：与人物库 / 服装库列表的筛选口径一致（只统计状态正常的包）。
    let characters: i64 = conn.query_row(
        "SELECT COUNT(*) FROM characters c JOIN packages p ON p.id = c.package_id
         WHERE p.root_id IN (SELECT id FROM library_roots WHERE game_id = ?1) AND p.status = 'ok'",
        params![game_id],
        |row| row.get(0),
    )?;
    let clothing: i64 = conn.query_row(
        "SELECT COUNT(*) FROM clothing_items c JOIN packages p ON p.id = c.package_id
         WHERE p.root_id IN (SELECT id FROM library_roots WHERE game_id = ?1) AND p.status = 'ok'",
        params![game_id],
        |row| row.get(0),
    )?;
    Ok(Totals {
        packages,
        missing,
        libraries,
        disk_bytes,
        characters,
        clothing,
    })
}

pub fn latest_scan(conn: &Connection, game_id: &str) -> Result<Option<ScanRunInfo>> {
    let result = conn
        .query_row(
            "SELECT id, game_id, root_id, started_at, finished_at, status, total, added, updated,
                    skipped, missing, corrupt, error
             FROM scan_runs WHERE game_id = ?1 ORDER BY id DESC LIMIT 1",
            params![game_id],
            |row| {
                Ok(ScanRunInfo {
                    id: row.get(0)?,
                    game_id: row.get(1)?,
                    root_id: row.get(2)?,
                    started_at: row.get(3)?,
                    finished_at: row.get(4)?,
                    status: row.get(5)?,
                    total: row.get(6)?,
                    added: row.get(7)?,
                    updated: row.get(8)?,
                    skipped: row.get(9)?,
                    missing: row.get(10)?,
                    corrupt: row.get(11)?,
                    error: row.get(12)?,
                })
            },
        )
        .optional()?;
    Ok(result)
}

/// 列出当前游戏下所有已移入垃圾箱（status = 'missing'）的包记录
pub fn list_trash(conn: &Connection, game_id: &str) -> Result<Vec<TrashEntry>> {
    let mut stmt = conn.prepare(
        "SELECT p.id, p.root_id, l.path, p.rel_path, p.file_name, p.author, p.package_name,
                p.version, p.title, p.primary_type, p.size_bytes, p.scanned_at
         FROM packages p JOIN library_roots l ON p.root_id = l.id
         WHERE l.game_id = ?1 AND p.status IN ('missing', 'trashed')
         ORDER BY p.scanned_at DESC, p.id DESC",
    )?;
    let rows = stmt
        .query_map(params![game_id], |row| {
            Ok(TrashEntry {
                package_id: row.get(0)?,
                root_id: row.get(1)?,
                root_path: row.get(2)?,
                rel_path: row.get(3)?,
                file_name: row.get(4)?,
                author: row.get(5)?,
                package_name: row.get(6)?,
                version: row.get(7)?,
                title: row.get(8)?,
                primary_type: row.get(9)?,
                size_bytes: row.get(10)?,
                deleted_at: row.get(11)?,
                file_present: false,
            })
        })?
        .collect::<Vec<_>>();
    Ok(rows.into_iter().collect::<rusqlite::Result<Vec<_>>>()?)
}

/// 从索引中移除垃圾箱记录；excluded_ids 中的记录保留，便于文件删除失败后恢复。
pub fn purge_trash_records(
    conn: &mut Connection,
    game_id: &str,
    excluded_ids: &[i64],
) -> Result<i64> {
    let mut rows: Vec<i64> = {
        let mut stmt = conn.prepare(
            "SELECT p.id FROM packages p JOIN library_roots l ON p.root_id = l.id
             WHERE l.game_id = ?1 AND p.status IN ('missing', 'trashed')",
        )?;
        let iter = stmt.query_map(params![game_id], |row| row.get::<_, i64>(0))?;
        iter.collect::<rusqlite::Result<Vec<_>>>()?
    };
    rows.retain(|id| !excluded_ids.contains(id));
    let tx = conn.transaction()?;
    for id in &rows {
        tx.execute(
            "DELETE FROM package_dependencies WHERE package_id = ?1",
            params![id],
        )?;
        tx.execute(
            "DELETE FROM content_items WHERE package_id = ?1",
            params![id],
        )?;
        tx.execute("DELETE FROM od_selected WHERE package_id = ?1", params![id])
            .ok();
        tx.execute("DELETE FROM od_links WHERE package_id = ?1", params![id])
            .ok();
        tx.execute("DELETE FROM packages WHERE id = ?1", params![id])?;
    }
    tx.commit()?;
    Ok(rows.len() as i64)
}

/// 转义 LIKE 模式中的通配符，避免文件夹名里的 `%`、`_` 被当成通配符。
fn escape_like(value: &str) -> String {
    value
        .replace('\\', "\\\\")
        .replace('%', "\\%")
        .replace('_', "\\_")
}

fn build_filters(query: &PackageQuery, group_ids: &[String]) -> (Vec<String>, Vec<Value>) {
    let mut clauses: Vec<String> = Vec::new();
    let mut values: Vec<Value> = Vec::new();

    if let Some(game_id) = query.game_id.as_ref().filter(|value| !value.is_empty()) {
        clauses.push("l.game_id = ?".to_string());
        values.push(Value::Text(game_id.clone()));
    }
    if let Some(root_id) = query.root_id.as_ref().filter(|value| !value.is_empty()) {
        clauses.push("p.root_id = ?".to_string());
        values.push(Value::Text(root_id.clone()));
    }
    if let Some(search) = query
        .search
        .as_ref()
        .filter(|value| !value.trim().is_empty())
    {
        let needle = format!("%{}%", search.trim());
        clauses.push(
            "(p.package_name LIKE ? OR p.author LIKE ? OR p.title LIKE ? OR p.description LIKE ? OR p.file_name LIKE ?)"
                .to_string(),
        );
        for _ in 0..5 {
            values.push(Value::Text(needle.clone()));
        }
    }
    if let Some(primary_type) = query
        .primary_type
        .as_ref()
        .filter(|value| !value.is_empty())
    {
        clauses.push("p.primary_type = ?".to_string());
        values.push(Value::Text(primary_type.clone()));
    }
    match query.dep_state.as_deref() {
        Some("missing") => clauses.push(
            "EXISTS (SELECT 1 FROM package_dependencies d WHERE d.package_id = p.id AND d.missing = 1)"
                .to_string(),
        ),
        Some("complete") => clauses.push(
            "NOT EXISTS (SELECT 1 FROM package_dependencies d WHERE d.package_id = p.id AND d.missing = 1)"
                .to_string(),
        ),
        Some("reverse") => clauses.push(
            "EXISTS (SELECT 1 FROM package_dependencies d WHERE d.resolved_package_id = p.id)"
                .to_string(),
        ),
        Some("orphan") => clauses.push(
            "NOT EXISTS (SELECT 1 FROM package_dependencies d WHERE d.resolved_package_id = p.id)
             AND p.installed_at IS NULL".to_string(),
        ),
        _ => {}
    }
    match query.status.as_deref() {
        Some(status) if !status.is_empty() && status != "all" => {
            clauses.push("p.status = ?".to_string());
            values.push(Value::Text(status.to_string()));
        }
        // 硬链接合并后的别名副本不在资源库中展示。
        Some("all") => clauses.push("p.status != 'aliased'".to_string()),
        _ => clauses.push("p.status NOT IN ('missing', 'trashed', 'aliased')".to_string()),
    }
    if let Some(prefix) = query.dir_prefix.as_ref().filter(|value| !value.is_empty()) {
        clauses.push("p.rel_path LIKE ?".to_string());
        values.push(Value::Text(format!("{}%", prefix)));
    }
    if let Some(folder) = query
        .folder
        .as_ref()
        .map(|value| value.trim())
        .filter(|value| !value.is_empty())
    {
        // 文件夹筛选同时匹配真实文件目录与已移除重复副本所在目录。
        let pattern = format!("{}%", escape_like(folder));
        clauses.push(
            "(p.rel_path LIKE ? ESCAPE '\\' OR EXISTS (
                SELECT 1 FROM duplicate_removals r
                WHERE r.kept_package_id = p.id AND r.removed_path LIKE ? ESCAPE '\\'))"
                .to_string(),
        );
        values.push(Value::Text(pattern.clone()));
        values.push(Value::Text(pattern));
    }
    if query.untagged == Some(true) {
        clauses.push(
            "NOT EXISTS (SELECT 1 FROM package_tags pt WHERE pt.package_id = p.id)".to_string(),
        );
    }
    match query.person_state.as_deref() {
        Some("has") => clauses.push(
            "EXISTS (SELECT 1 FROM package_person_stats s
              WHERE s.package_id = p.id AND s.person_count > 0)"
                .to_string(),
        ),
        Some("none") => clauses.push(
            "EXISTS (SELECT 1 FROM package_person_stats s
              WHERE s.package_id = p.id AND s.person_count = 0)"
                .to_string(),
        ),
        Some("only_male") => clauses.push(
            "EXISTS (SELECT 1 FROM package_person_stats s
              WHERE s.package_id = p.id AND s.male_count > 0 AND s.female_count = 0)"
                .to_string(),
        ),
        Some("only_female") => clauses.push(
            "EXISTS (SELECT 1 FROM package_person_stats s
              WHERE s.package_id = p.id AND s.female_count > 0 AND s.male_count = 0)"
                .to_string(),
        ),
        Some("female") => clauses.push(
            "EXISTS (SELECT 1 FROM package_person_stats s
              WHERE s.package_id = p.id AND s.female_count > 0)"
                .to_string(),
        ),
        Some("mixed") => clauses.push(
            "EXISTS (SELECT 1 FROM package_person_stats s
              WHERE s.package_id = p.id AND s.male_count > 0 AND s.female_count > 0)"
                .to_string(),
        ),
        Some("multi") => clauses.push(
            "EXISTS (SELECT 1 FROM package_person_stats s
              WHERE s.package_id = p.id AND s.person_count >= 2)"
                .to_string(),
        ),
        Some("untested") => clauses.push(
            "NOT EXISTS (SELECT 1 FROM package_person_stats s WHERE s.package_id = p.id)"
                .to_string(),
        ),
        _ => {}
    }
    if !group_ids.is_empty() {
        let placeholders = std::iter::repeat("?")
            .take(group_ids.len())
            .collect::<Vec<_>>()
            .join(",");
        clauses.push(format!(
            "EXISTS (SELECT 1 FROM package_group_items gi
              WHERE gi.package_id = p.id AND gi.group_id IN ({placeholders}))"
        ));
        for id in group_ids {
            values.push(Value::Text(id.clone()));
        }
    }
    let tag_ids: Vec<i64> = query
        .tag_ids
        .clone()
        .unwrap_or_default()
        .into_iter()
        .filter(|id| *id > 0)
        .collect();
    if !tag_ids.is_empty() {
        let placeholders = std::iter::repeat("?")
            .take(tag_ids.len())
            .collect::<Vec<_>>()
            .join(",");
        if query.tag_mode.as_deref() == Some("all") {
            clauses.push(format!(
                "(SELECT COUNT(DISTINCT pt.tag_id) FROM package_tags pt
                  WHERE pt.package_id = p.id AND pt.tag_id IN ({placeholders})) = {}",
                tag_ids.len()
            ));
        } else {
            clauses.push(format!(
                "EXISTS (SELECT 1 FROM package_tags pt
                  WHERE pt.package_id = p.id AND pt.tag_id IN ({placeholders}))"
            ));
        }
        for id in &tag_ids {
            values.push(Value::Integer(*id));
        }
    }

    (clauses, values)
}

fn order_clause(query: &PackageQuery) -> String {
    let direction = if query.direction.as_deref() == Some("desc") {
        "DESC"
    } else {
        "ASC"
    };
    let column = match query.sort.as_deref() {
        Some("author") => "p.author COLLATE NOCASE",
        Some("version") => "p.version COLLATE NOCASE",
        Some("size") => "p.size_bytes",
        Some("mtime") => "p.mtime",
        Some("added") => "p.first_seen_at",
        Some("title") => "p.title COLLATE NOCASE",
        _ => "p.package_name COLLATE NOCASE",
    };
    format!("{column} {direction}, p.id ASC")
}

pub fn query_packages(conn: &Connection, query: &PackageQuery) -> Result<PackagePage> {
    let group_ids = match (
        query
            .group_id
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty()),
        query
            .game_id
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty()),
    ) {
        (Some(group_id), Some(game_id)) => {
            // 只筛选该分组的直属包，不含子分组。
            if group_belongs_to_game(conn, group_id, game_id)? {
                vec![group_id.to_string()]
            } else {
                Vec::new()
            }
        }
        _ => Vec::new(),
    };
    let (clauses, values) = build_filters(query, &group_ids);
    let where_sql = if clauses.is_empty() {
        "1=1".to_string()
    } else {
        clauses.join(" AND ")
    };
    let limit = query.limit.unwrap_or(120).clamp(1, 100_000);
    let offset = query.offset.unwrap_or(0).max(0);

    let count_sql = format!("SELECT COUNT(*) {SUMMARY_FROM} WHERE {where_sql}");
    let total: i64 = conn.query_row(&count_sql, params_from_iter(values.iter()), |row| {
        row.get(0)
    })?;

    let sql = format!(
        "SELECT {SUMMARY_COLUMNS} {SUMMARY_FROM} WHERE {where_sql} ORDER BY {} LIMIT ? OFFSET ?",
        order_clause(query)
    );
    let mut params_vec = values;
    params_vec.push(Value::Integer(limit));
    params_vec.push(Value::Integer(offset));

    let mut stmt = conn.prepare(&sql)?;
    let rows = stmt.query_map(params_from_iter(params_vec.iter()), row_to_summary)?;
    let mut items = rows.collect::<rusqlite::Result<Vec<_>>>()?;
    attach_tags(conn, &mut items)?;
    attach_person_stats(conn, &mut items)?;
    Ok(PackagePage { items, total })
}

pub fn get_summary(conn: &Connection, id: i64) -> Result<Option<PackageSummary>> {
    let sql = format!("SELECT {SUMMARY_COLUMNS} {SUMMARY_FROM} WHERE p.id = ?1");
    let result = conn
        .query_row(&sql, params![id], row_to_summary)
        .optional()?;
    Ok(result)
}

pub fn get_summaries_by_ids(conn: &Connection, ids: &[i64]) -> Result<Vec<PackageSummary>> {
    if ids.is_empty() {
        return Ok(Vec::new());
    }
    let mut by_id = HashMap::new();
    // SQLite 单条语句的绑定变量有上限（默认 999），批量 id 需按块查询。
    for chunk in ids.chunks(900) {
        let placeholders = std::iter::repeat("?")
            .take(chunk.len())
            .collect::<Vec<_>>()
            .join(",");
        let sql = format!("SELECT {SUMMARY_COLUMNS} {SUMMARY_FROM} WHERE p.id IN ({placeholders})");
        let values = chunk.iter().map(|id| Value::Integer(*id)).collect::<Vec<_>>();
        let mut stmt = conn.prepare(&sql)?;
        let rows = stmt.query_map(params_from_iter(values.iter()), row_to_summary)?;
        for row in rows {
            let summary = row?;
            by_id.insert(summary.id, summary);
        }
    }
    Ok(ids.iter().filter_map(|id| by_id.remove(id)).collect())
}

#[derive(Debug, Clone)]
struct DuplicateCandidate {
    id: i64,
    author: String,
    package_name: String,
    version: String,
    status: String,
    mtime: i64,
    size_bytes: i64,
    file_name: String,
    first_seen_at: String,
}

fn duplicate_status_rank(status: &str) -> u8 {
    match status {
        "ok" => 0,
        "disabled" => 1,
        "corrupt" => 2,
        _ => 3,
    }
}

fn exact_duplicate_key(candidate: &DuplicateCandidate) -> String {
    format!(
        "{}\0{}\0{}",
        candidate.author.trim().to_lowercase(),
        candidate.package_name.trim().to_lowercase(),
        strip_copy_markers(candidate.version.trim())
            .trim()
            .to_lowercase()
    )
}

/// 去掉文件名/版本号里的副本标记，如 (1)、（2）、[3]。
pub(crate) fn strip_copy_markers(value: &str) -> String {
    let chars: Vec<char> = value.chars().collect();
    let mut out = String::with_capacity(value.len());
    let mut index = 0;
    while index < chars.len() {
        let close = match chars[index] {
            '(' => Some(')'),
            '（' => Some('）'),
            '[' => Some(']'),
            '【' => Some('】'),
            _ => None,
        };
        if let Some(close) = close {
            let mut end = index + 1;
            while end < chars.len() && chars[end].is_ascii_digit() {
                end += 1;
            }
            if end > index + 1 && end < chars.len() && chars[end] == close {
                index = end + 1;
                continue;
            }
        }
        out.push(chars[index]);
        index += 1;
    }
    out
}

/// 文件名归一化：忽略大小写、空格、标点、扩展名和 (1)/(2) 之类的副本标记，
/// 只保留字母/数字/汉字。
fn similar_name_key(file_name: &str) -> String {
    let stem = Path::new(file_name)
        .file_stem()
        .and_then(|value| value.to_str())
        .unwrap_or(file_name);
    strip_copy_markers(stem)
        .to_lowercase()
        .chars()
        .filter(|ch| ch.is_alphanumeric())
        .collect()
}

/// 文件名是否带有 (1)/(2) 这类重复下载标记。
/// 宽松名称：在去除副本标记的基础上，再去掉括号内的说明（如 (Realistic)），
/// 只保留字母/数字/汉字，用于识别“同一资源的不同打包命名”。
fn loose_name_key(value: &str) -> String {
    let stripped = strip_copy_markers(value);
    let mut out = String::with_capacity(stripped.len());
    let mut depth = 0_i32;
    for ch in stripped.chars() {
        match ch {
            '(' | '（' | '[' | '【' => depth += 1,
            ')' | '）' | ']' | '】' => depth = (depth - 1).max(0),
            _ if depth == 0 => {
                if ch.is_alphanumeric() {
                    out.extend(ch.to_lowercase());
                }
            }
            _ => {}
        }
    }
    out
}

/// 两个文件大小是否接近：允许绝对差 4KB 或相对差 1% 以内，用于识别重新打包的同一资源。
fn sizes_close(a: i64, b: i64) -> bool {
    let smallest = a.min(b);
    let largest = a.max(b);
    if smallest <= 0 {
        return false;
    }
    let diff = largest - smallest;
    diff <= 4096 || diff * 100 <= largest
}

fn package_has_copy_marker(pkg: &PackageSummary) -> bool {
    let stem = Path::new(&pkg.file_name)
        .file_stem()
        .and_then(|value| value.to_str())
        .unwrap_or(&pkg.file_name);
    strip_copy_markers(stem) != stem
}

/// 把按 key 聚好的候选构建成 DuplicateGroup：每组至少 2 个，按可用状态与修改时间排序。
fn build_duplicate_groups(
    conn: &Connection,
    game_id: &str,
    mut grouped: BTreeMap<String, Vec<DuplicateCandidate>>,
) -> Result<Vec<DuplicateGroup>> {
    let duplicate_keys: Vec<String> = grouped
        .iter()
        .filter(|(_, items)| items.len() > 1)
        .map(|(key, _)| key.clone())
        .collect();
    if duplicate_keys.is_empty() {
        return Ok(Vec::new());
    }

    let ids: Vec<i64> = duplicate_keys
        .iter()
        .flat_map(|key| grouped.get(key).into_iter().flatten().map(|item| item.id))
        .collect();
    let mut summaries = HashMap::new();
    for chunk in ids.chunks(900) {
        for summary in get_summaries_by_ids(conn, chunk)? {
            summaries.insert(summary.id, summary);
        }
    }

    let mut groups = Vec::with_capacity(duplicate_keys.len());
    for key in duplicate_keys {
        let mut candidates = grouped.remove(&key).unwrap_or_default();
        // 默认保留入库最早的副本：状态可用优先，其次按首次入库时间从早到晚。
        candidates.sort_by(|a, b| {
            duplicate_status_rank(&a.status)
                .cmp(&duplicate_status_rank(&b.status))
                .then_with(|| a.first_seen_at.cmp(&b.first_seen_at))
                .then_with(|| a.id.cmp(&b.id))
        });
        let packages: Vec<PackageSummary> = candidates
            .iter()
            .filter_map(|candidate| summaries.remove(&candidate.id))
            .collect();
        if packages.len() < 2 {
            continue;
        }
        let author = packages[0].author.clone();
        let package_name = packages[0].package_name.clone();
        groups.push(DuplicateGroup {
            key,
            author,
            package_name,
            version: packages[0].version.clone(),
            packages,
            dependent_counts: Vec::new(),
            risky: false,
        });
    }
    augment_duplicate_dependents(conn, game_id, &mut groups)?;
    Ok(groups)
}

/// 为重复组补充反向依赖数量，并标出“删除多余副本后会造成依赖缺失”的风险组。
fn augment_duplicate_dependents(
    conn: &Connection,
    game_id: &str,
    groups: &mut [DuplicateGroup],
) -> Result<()> {
    if groups.is_empty() {
        return Ok(());
    }

    // 每个包当前被多少个包依赖（按已解析的 resolved_package_id 统计）。
    let mut dependent_counts: HashMap<i64, i64> = HashMap::new();
    {
        let mut stmt = conn.prepare(
            "SELECT d.resolved_package_id, COUNT(DISTINCT d.package_id)
             FROM package_dependencies d
             JOIN packages p ON p.id = d.package_id
             JOIN library_roots l ON p.root_id = l.id
             WHERE l.game_id = ?1 AND d.resolved_package_id IS NOT NULL
               AND p.status NOT IN ('missing', 'trashed')
             GROUP BY d.resolved_package_id",
        )?;
        let rows = stmt.query_map(params![game_id], |row| {
            Ok((row.get::<_, i64>(0)?, row.get::<_, i64>(1)?))
        })?;
        for row in rows {
            let (id, count) = row?;
            dependent_counts.insert(id, count);
        }
    }

    // 作者+包名 -> 现存可用包 id，用于判断删除后是否还有可替代副本。
    let mut key_to_ids: HashMap<(String, String), Vec<i64>> = HashMap::new();
    {
        let mut stmt = conn.prepare(
            "SELECT p.id, p.author, p.package_name
             FROM packages p JOIN library_roots l ON p.root_id = l.id
             WHERE l.game_id = ?1 AND p.status NOT IN ('missing', 'trashed')",
        )?;
        let rows = stmt.query_map(params![game_id], |row| {
            Ok((
                row.get::<_, i64>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
            ))
        })?;
        for row in rows {
            let (id, author, package_name) = row?;
            key_to_ids
                .entry((
                    author.trim().to_lowercase(),
                    package_name.trim().to_lowercase(),
                ))
                .or_default()
                .push(id);
        }
    }

    for group in groups.iter_mut() {
        // 建议保留项优先选择“被其他包依赖最多”的副本：
        // 依赖实际指向哪份就保留哪份，避免删除后被迫改道或缺失。
        // 同版本精确副本中，优先保留文件名不带 (1)/(2) 副本标记的“干净”文件。
        let mut order: Vec<usize> = (0..group.packages.len()).collect();
        order.sort_by(|&ai, &bi| {
            duplicate_status_rank(&group.packages[ai].status)
                .cmp(&duplicate_status_rank(&group.packages[bi].status))
                .then_with(|| {
                    group.packages[ai]
                        .first_seen_at
                        .cmp(&group.packages[bi].first_seen_at)
                })
                .then_with(|| {
                    let a_marked = package_has_copy_marker(&group.packages[ai]);
                    let b_marked = package_has_copy_marker(&group.packages[bi]);
                    a_marked.cmp(&b_marked)
                })
                .then_with(|| {
                    dependent_counts
                        .get(&group.packages[bi].id)
                        .copied()
                        .unwrap_or(0)
                        .cmp(
                            &dependent_counts
                                .get(&group.packages[ai].id)
                                .copied()
                                .unwrap_or(0),
                        )
                })
                .then_with(|| ai.cmp(&bi))
        });
        group.packages = order.iter().map(|&index| group.packages[index].clone()).collect();

        group.dependent_counts = group
            .packages
            .iter()
            .map(|pkg| DuplicateDependentCount {
                package_id: pkg.id,
                dependent_count: *dependent_counts.get(&pkg.id).unwrap_or(&0),
            })
            .collect();

        let Some(keep) = group.packages.first() else {
            group.risky = false;
            continue;
        };
        let keep_key = (
            keep.author.trim().to_lowercase(),
            keep.package_name.trim().to_lowercase(),
        );
        let removal_ids: HashSet<i64> = group.packages.iter().skip(1).map(|pkg| pkg.id).collect();

        let mut risky = false;
        for pkg in group.packages.iter().skip(1) {
            // 没有包依赖这个副本，移除它不会影响依赖。
            if dependent_counts.get(&pkg.id).copied().unwrap_or(0) == 0 {
                continue;
            }
            let key = (
                pkg.author.trim().to_lowercase(),
                pkg.package_name.trim().to_lowercase(),
            );
            if key == keep_key {
                continue;
            }
            // 依赖解析按“作者+包名”回退，只要还有同键可用副本就能改道。
            let has_alternative = key_to_ids
                .get(&key)
                .map(|ids| ids.iter().any(|id| !removal_ids.contains(id)))
                .unwrap_or(false);
            if !has_alternative {
                risky = true;
                break;
            }
        }
        group.risky = risky;
    }

    Ok(())
}

/// 按作者 + 包名 + 版本检测重复副本；不同版本不算重复，排除已缺失 / 已在垃圾箱的记录。
/// 每组 packages 已按推荐保留优先级排序：可用状态优先 → 修改时间从新到旧。
pub fn find_duplicate_groups(conn: &Connection, game_id: &str) -> Result<Vec<DuplicateGroup>> {
    let mut stmt = conn.prepare(
        "SELECT p.id, p.author, p.package_name, p.version, p.status, p.mtime,
                p.size_bytes, p.file_name, p.first_seen_at
         FROM packages p JOIN library_roots l ON p.root_id = l.id
         WHERE l.game_id = ?1 AND p.status NOT IN ('missing', 'trashed', 'aliased')",
    )?;
    let rows = stmt.query_map(params![game_id], |row| {
        Ok(DuplicateCandidate {
            id: row.get(0)?,
            author: row.get(1)?,
            package_name: row.get(2)?,
            version: row.get(3)?,
            status: row.get(4)?,
            mtime: row.get(5)?,
            size_bytes: row.get(6)?,
            file_name: row.get(7)?,
            first_seen_at: row.get(8)?,
        })
    })?;
    let mut grouped: BTreeMap<String, Vec<DuplicateCandidate>> = BTreeMap::new();
    for row in rows {
        let candidate = row?;
        grouped
            .entry(exact_duplicate_key(&candidate))
            .or_default()
            .push(candidate);
    }
    drop(stmt);

    build_duplicate_groups(conn, game_id, grouped)
}

/// 疑似重复：包含两类。
/// 1) 文件大小完全相同、文件名基本一致（忽略大小写/标点/扩展名/副本标记）；
/// 2) 同作者 + 同版本 + 名称近似（忽略括号说明），且文件大小接近，用于识别重新打包的同一资源。
/// 已按完全相同规则识别出的包不重复计入。
pub fn find_similar_duplicate_groups(
    conn: &Connection,
    game_id: &str,
) -> Result<Vec<DuplicateGroup>> {
    let mut stmt = conn.prepare(
        "SELECT p.id, p.author, p.package_name, p.version, p.status, p.mtime,
                p.size_bytes, p.file_name, p.first_seen_at
         FROM packages p JOIN library_roots l ON p.root_id = l.id
         WHERE l.game_id = ?1 AND p.status NOT IN ('missing', 'trashed', 'aliased')
           AND p.size_bytes > 0",
    )?;
    let rows = stmt.query_map(params![game_id], |row| {
        Ok(DuplicateCandidate {
            id: row.get(0)?,
            author: row.get(1)?,
            package_name: row.get(2)?,
            version: row.get(3)?,
            status: row.get(4)?,
            mtime: row.get(5)?,
            size_bytes: row.get(6)?,
            file_name: row.get(7)?,
            first_seen_at: row.get(8)?,
        })
    })?;
    let candidates: Vec<DuplicateCandidate> = rows.collect::<rusqlite::Result<Vec<_>>>()?;
    drop(stmt);

    let mut exact_counts: HashMap<String, usize> = HashMap::new();
    for candidate in &candidates {
        *exact_counts.entry(exact_duplicate_key(candidate)).or_default() += 1;
    }
    let is_exact = |candidate: &DuplicateCandidate| {
        exact_counts
            .get(&exact_duplicate_key(candidate))
            .copied()
            .unwrap_or(0)
            > 1
    };

    // 1) 同名 + 大小完全相同。
    let mut grouped: BTreeMap<String, Vec<DuplicateCandidate>> = BTreeMap::new();
    let mut grouped_ids: HashSet<i64> = HashSet::new();
    for candidate in &candidates {
        if is_exact(candidate) {
            continue;
        }
        let name_key = similar_name_key(&candidate.file_name);
        if name_key.is_empty() {
            continue;
        }
        grouped
            .entry(format!("\u{1}sim\0{name_key}\0{}", candidate.size_bytes))
            .or_default()
            .push(candidate.clone());
    }
    // 只记录真正成组的包；单件分组随后会被丢弃，不应阻止它们进入近似名称规则。
    for group in grouped.values().filter(|group| group.len() > 1) {
        for candidate in group {
            grouped_ids.insert(candidate.id);
        }
    }

    // 2) 同作者 + 同版本 + 名称近似 + 大小接近。
    let mut near: BTreeMap<String, Vec<DuplicateCandidate>> = BTreeMap::new();
    for candidate in candidates {
        if is_exact(&candidate) || grouped_ids.contains(&candidate.id) {
            continue;
        }
        let name_key = loose_name_key(&candidate.package_name);
        if name_key.is_empty() {
            continue;
        }
        let version = strip_copy_markers(candidate.version.trim())
            .trim()
            .to_lowercase();
        near.entry(format!(
            "{}\0{}\0{}",
            candidate.author.trim().to_lowercase(),
            name_key,
            version
        ))
        .or_default()
        .push(candidate);
    }
    for (key, bucket) in near {
        if bucket.len() < 2 {
            continue;
        }
        let smallest = bucket.iter().map(|c| c.size_bytes).min().unwrap_or(0);
        let largest = bucket.iter().map(|c| c.size_bytes).max().unwrap_or(0);
        if !sizes_close(smallest, largest) {
            continue;
        }
        grouped.insert(format!("\u{1}near\0{key}\0{largest}"), bucket);
    }

    build_duplicate_groups(conn, game_id, grouped)
}

/// 分组基础行：id、父分组、名称、直属包数量。
pub fn list_group_rows(
    conn: &Connection,
    game_id: &str,
) -> Result<Vec<(String, Option<String>, String, i64)>> {
    let mut stmt = conn.prepare(
        "SELECT g.id, g.parent_id, g.name,
                (SELECT COUNT(*) FROM package_group_items i WHERE i.group_id = g.id) AS direct_count
         FROM package_groups g
         WHERE g.game_id = ?1
         ORDER BY g.sort_order, lower(g.name), g.created_at",
    )?;
    let rows = stmt.query_map(params![game_id], |row| {
        Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?))
    })?;
    Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
}

pub fn group_belongs_to_game(conn: &Connection, group_id: &str, game_id: &str) -> Result<bool> {
    let found: Option<String> = conn
        .query_row(
            "SELECT id FROM package_groups WHERE id = ?1 AND game_id = ?2",
            params![group_id, game_id],
            |row| row.get(0),
        )
        .optional()?;
    Ok(found.is_some())
}

pub fn group_game_id(conn: &Connection, group_id: &str) -> Result<Option<String>> {
    let game_id: Option<String> = conn
        .query_row(
            "SELECT game_id FROM package_groups WHERE id = ?1",
            params![group_id],
            |row| row.get(0),
        )
        .optional()?;
    Ok(game_id)
}

pub fn create_group(
    conn: &Connection,
    id: &str,
    game_id: &str,
    parent_id: Option<&str>,
    name: &str,
) -> Result<()> {
    let timestamp = now();
    conn.execute(
        "INSERT INTO package_groups(id, game_id, parent_id, name, sort_order, created_at, updated_at)
         VALUES (?1, ?2, ?3, ?4,
                 (SELECT COALESCE(MAX(sort_order), -1) + 1 FROM package_groups
                  WHERE game_id = ?2 AND parent_id IS ?3),
                 ?5, ?5)",
        params![id, game_id, parent_id, name, timestamp],
    )?;
    Ok(())
}

/// 移动分组：可换父分组，也可在同级中插到 before_id 之前（None 表示排到末尾）。
/// 会拒绝把分组移动到自身或自己的后代之下。
pub fn move_group(
    conn: &Connection,
    group_id: &str,
    parent_id: Option<&str>,
    before_id: Option<&str>,
) -> Result<()> {
    let game_id = group_game_id(conn, group_id)?.ok_or_else(|| anyhow::anyhow!("分组不存在"))?;
    if let Some(parent) = parent_id {
        let parent_game = group_game_id(conn, parent)?
            .ok_or_else(|| anyhow::anyhow!("上级分组不存在"))?;
        if parent_game != game_id {
            anyhow::bail!("上级分组不属于当前游戏");
        }
        // 沿新父分组向上回溯，命中自身说明形成环。
        let mut cursor = Some(parent.to_string());
        while let Some(id) = cursor {
            if id == group_id {
                anyhow::bail!("不能把分组移动到自身或其子分组下");
            }
            cursor = conn
                .query_row(
                    "SELECT parent_id FROM package_groups WHERE id = ?1",
                    params![id],
                    |row| row.get::<_, Option<String>>(0),
                )
                .optional()?
                .flatten();
        }
    }

    let tx = conn.unchecked_transaction()?;
    tx.execute(
        "UPDATE package_groups SET parent_id = ?1, updated_at = ?2 WHERE id = ?3",
        params![parent_id, now(), group_id],
    )?;
    let siblings = {
        let mut stmt = tx.prepare(
            "SELECT id FROM package_groups
             WHERE game_id = ?1 AND parent_id IS ?2 AND id <> ?3
             ORDER BY sort_order, lower(name), created_at",
        )?;
        let rows = stmt.query_map(params![game_id, parent_id, group_id], |row| {
            row.get::<_, String>(0)
        })?;
        rows.collect::<rusqlite::Result<Vec<_>>>()?
    };
    let insert_at = before_id
        .and_then(|target| siblings.iter().position(|id| id == target))
        .unwrap_or(siblings.len());
    let mut order = siblings;
    order.insert(insert_at, group_id.to_string());
    for (index, id) in order.iter().enumerate() {
        tx.execute(
            "UPDATE package_groups SET sort_order = ?1 WHERE id = ?2",
            params![index as i64, id],
        )?;
    }
    tx.commit()?;
    Ok(())
}

pub fn rename_group(conn: &Connection, group_id: &str, name: &str) -> Result<()> {
    conn.execute(
        "UPDATE package_groups SET name = ?1, updated_at = ?2 WHERE id = ?3",
        params![name, now(), group_id],
    )?;
    Ok(())
}

/// 删除分组本身；子分组不随之删除，而是移到被删分组所在的层级。
pub fn delete_group(conn: &Connection, group_id: &str) -> Result<()> {
    let parent_id: Option<String> = conn
        .query_row(
            "SELECT parent_id FROM package_groups WHERE id = ?1",
            params![group_id],
            |row| row.get(0),
        )
        .optional()?
        .flatten();
    conn.execute(
        "UPDATE package_groups SET parent_id = ?1, updated_at = ?2 WHERE parent_id = ?3",
        params![parent_id, now(), group_id],
    )?;
    conn.execute(
        "DELETE FROM package_groups WHERE id = ?1",
        params![group_id],
    )?;
    Ok(())
}

/// 把属于该游戏的包加入分组，返回实际新增的数量。
pub fn add_group_packages(
    conn: &Connection,
    group_id: &str,
    game_id: &str,
    package_ids: &[i64],
) -> Result<i64> {
    let timestamp = now();
    let mut added = 0i64;
    for chunk in package_ids.chunks(900) {
        let placeholders = std::iter::repeat("?")
            .take(chunk.len())
            .collect::<Vec<_>>()
            .join(",");
        let sql = format!(
            "INSERT OR IGNORE INTO package_group_items(group_id, package_id, added_at)
             SELECT ?1, p.id, ?2
             FROM packages p JOIN library_roots l ON l.id = p.root_id
             WHERE l.game_id = ?3 AND p.id IN ({placeholders})"
        );
        let mut values: Vec<Value> = vec![
            Value::Text(group_id.to_string()),
            Value::Text(timestamp.clone()),
            Value::Text(game_id.to_string()),
        ];
        values.extend(chunk.iter().map(|id| Value::Integer(*id)));
        added += conn.execute(&sql, params_from_iter(values.iter()))? as i64;
    }
    Ok(added)
}

pub fn remove_group_package(conn: &Connection, group_id: &str, package_id: i64) -> Result<()> {
    conn.execute(
        "DELETE FROM package_group_items WHERE group_id = ?1 AND package_id = ?2",
        params![group_id, package_id],
    )?;
    Ok(())
}

/// 该包所在的分组 id（只看直属成员）。
pub fn package_group_ids(conn: &Connection, package_id: i64) -> Result<Vec<String>> {
    let mut stmt =
        conn.prepare("SELECT group_id FROM package_group_items WHERE package_id = ?1")?;
    let rows = stmt.query_map(params![package_id], |row| row.get::<_, String>(0))?;
    Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
}

/// 给定包集合在每个分组中已有的直属成员数量，用于分组勾选弹窗显示全选/半选/未选。
pub fn group_membership_counts(
    conn: &Connection,
    game_id: &str,
    package_ids: &[i64],
) -> Result<Vec<(String, i64)>> {
    let mut ids: Vec<i64> = package_ids
        .iter()
        .copied()
        .collect::<HashSet<_>>()
        .into_iter()
        .collect();
    ids.sort_unstable();
    if ids.is_empty() {
        return Ok(Vec::new());
    }
    let mut counts: BTreeMap<String, i64> = BTreeMap::new();
    for chunk in ids.chunks(900) {
        let placeholders = vec!["?"; chunk.len()].join(",");
        let sql = format!(
            "SELECT i.group_id, COUNT(DISTINCT i.package_id)
             FROM package_group_items i
             JOIN package_groups g ON g.id = i.group_id
             JOIN packages p ON p.id = i.package_id
             JOIN library_roots l ON l.id = p.root_id
             WHERE g.game_id = ?1 AND l.game_id = ?1
               AND p.status NOT IN ('missing', 'trashed')
               AND i.package_id IN ({placeholders})
             GROUP BY i.group_id"
        );
        let mut values: Vec<Value> = vec![Value::Text(game_id.to_string())];
        values.extend(chunk.iter().map(|id| Value::Integer(*id)));
        let mut stmt = conn.prepare(&sql)?;
        let rows = stmt.query_map(params_from_iter(values.iter()), |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)?))
        })?;
        for row in rows {
            let (group_id, count) = row?;
            *counts.entry(group_id).or_insert(0) += count;
        }
    }
    Ok(counts.into_iter().collect())
}

/// 从分组中批量移出包（不影响子分组）。只删除分组关联，不删除包本身。
pub fn remove_group_packages(
    conn: &Connection,
    group_id: &str,
    package_ids: &[i64],
) -> Result<i64> {
    if package_ids.is_empty() {
        return Ok(0);
    }
    let mut removed = 0_i64;
    for chunk in package_ids.chunks(400) {
        let placeholders = vec!["?"; chunk.len()].join(", ");
        let sql = format!(
            "DELETE FROM package_group_items
             WHERE group_id = ?1
               AND package_id IN ({placeholders})"
        );
        let mut values: Vec<Value> = vec![Value::Text(group_id.to_string())];
        values.extend(chunk.iter().map(|id| Value::Integer(*id)));
        removed += conn.execute(&sql, params_from_iter(values.iter()))? as i64;
    }
    Ok(removed)
}

/// 在一个事务里批量加入/移出分组成员（快捷分组勾选使用），返回实际变更数量。
pub fn set_group_packages(
    conn: &Connection,
    group_id: &str,
    game_id: &str,
    add_ids: &[i64],
    remove_ids: &[i64],
) -> Result<i64> {
    let tx = conn.unchecked_transaction()?;
    let added = if add_ids.is_empty() {
        0
    } else {
        add_group_packages(&tx, group_id, game_id, add_ids)?
    };
    let removed = if remove_ids.is_empty() {
        0
    } else {
        remove_group_packages(&tx, group_id, remove_ids)?
    };
    tx.commit()?;
    Ok(added + removed)
}

/// 清空分组中的所有包关联（不影响子分组），不删除包本身。
pub fn clear_group(conn: &Connection, group_id: &str) -> Result<i64> {
    let removed = conn.execute(
        "DELETE FROM package_group_items WHERE group_id = ?1",
        params![group_id],
    )?;
    Ok(removed as i64)
}

/// 收集分组的直属包 id（不含子分组）。
pub fn group_package_ids(conn: &Connection, game_id: &str, group_id: &str) -> Result<Vec<i64>> {
    let mut stmt = conn.prepare(
        "SELECT DISTINCT i.package_id
         FROM package_group_items i
         JOIN package_groups g ON g.id = i.group_id
         JOIN packages p ON p.id = i.package_id
         JOIN library_roots l ON l.id = p.root_id
         WHERE g.id = ?1 AND g.game_id = ?2 AND l.game_id = ?2
           AND p.status NOT IN ('missing', 'trashed')",
    )?;
    let rows = stmt.query_map(params![group_id, game_id], |row| row.get::<_, i64>(0))?;
    Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
}

/// 当前游戏所有尚未满足的依赖（按作者+包名去重）。
pub fn missing_dependency_packages(
    conn: &Connection,
    game_id: &str,
) -> Result<Vec<(String, String)>> {
    let mut stmt = conn.prepare(
        "SELECT DISTINCT d.dep_author, d.dep_package
         FROM package_dependencies d
         JOIN packages p ON p.id = d.package_id
         JOIN library_roots l ON l.id = p.root_id
         WHERE l.game_id = ?1 AND d.missing = 1
           AND p.status NOT IN ('missing', 'trashed')
           AND d.dep_author <> '' AND d.dep_package <> ''
         ORDER BY lower(d.dep_author), lower(d.dep_package)",
    )?;
    let rows = stmt.query_map(params![game_id], |row| Ok((row.get(0)?, row.get(1)?)))?;
    Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
}

/// 缺失依赖清单：引用、引用次数、示例依赖方。
pub fn missing_dependency_report(
    conn: &Connection,
    game_id: &str,
) -> Result<Vec<(String, String, String, i64, String)>> {
    let mut stmt = conn.prepare(
        "SELECT MIN(d.raw_ref), d.dep_author, d.dep_package, COUNT(*) AS ref_count,
                MIN(p.file_name) AS sample
         FROM package_dependencies d
         JOIN packages p ON p.id = d.package_id
         JOIN library_roots l ON l.id = p.root_id
         WHERE l.game_id = ?1 AND d.missing = 1
           AND p.status NOT IN ('missing', 'trashed')
           AND d.dep_author <> '' AND d.dep_package <> ''
         GROUP BY lower(d.dep_author), lower(d.dep_package)
         ORDER BY ref_count DESC, lower(d.dep_author), lower(d.dep_package)",
    )?;
    let rows = stmt.query_map(params![game_id], |row| {
        Ok((
            row.get(0)?,
            row.get(1)?,
            row.get(2)?,
            row.get(3)?,
            row.get(4)?,
        ))
    })?;
    Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
}

pub fn get_detail(conn: &Connection, id: i64) -> Result<Option<PackageDetail>> {
    let Some(mut summary) = get_summary(conn, id)? else {
        return Ok(None);
    };
    summary.person = package_person_stats(conn, id)?;
    let (root_path, rel_path): (String, String) = conn.query_row(
        "SELECT l.path, p.rel_path FROM packages p JOIN library_roots l ON l.id = p.root_id WHERE p.id = ?1",
        params![id],
        |row| Ok((row.get(0)?, row.get(1)?)),
    )?;
    let file_path = PathBuf::from(&root_path)
        .join(&rel_path)
        .to_string_lossy()
        .into_owned();
    let removed_paths: Vec<String> = {
        let mut stmt = conn.prepare(
            "SELECT removed_path FROM duplicate_removals WHERE kept_package_id = ?1 ORDER BY id DESC",
        )?;
        let rows = stmt
            .query_map(params![id], |row| row.get::<_, String>(0))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        rows
    };
    let (description, license, promotional_link, meta_json, content_summary): (
        String,
        String,
        String,
        String,
        String,
    ) = conn.query_row(
        "SELECT description, license, promotional_link, meta_json, content_summary FROM packages WHERE id = ?1",
        params![id],
        |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?, row.get(4)?)),
    )?;

    let mut dep_stmt = conn.prepare(
        "SELECT d.id, d.raw_ref, d.dep_author, d.dep_package, d.dep_version, d.missing,
                d.resolved_package_id, p.file_name, p.title
         FROM package_dependencies d
         LEFT JOIN packages p ON p.id = d.resolved_package_id
         WHERE d.package_id = ?1
         ORDER BY d.missing DESC, d.dep_author COLLATE NOCASE, d.dep_package COLLATE NOCASE",
    )?;
    let deps = dep_stmt
        .query_map(params![id], |row| {
            let missing: i64 = row.get(5)?;
            Ok(DependencyEdge {
                id: row.get(0)?,
                raw_ref: row.get(1)?,
                dep_author: row.get(2)?,
                dep_package: row.get(3)?,
                dep_version: row.get(4)?,
                missing: missing != 0,
                resolved_package_id: row.get(6)?,
                resolved_file_name: row.get(7)?,
                resolved_title: row.get(8)?,
            })
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;

    let mut reverse_stmt = conn.prepare(
        "SELECT p.id, p.file_name, p.author, p.package_name, p.version, p.title, d.raw_ref
         FROM package_dependencies d
         JOIN packages p ON p.id = d.package_id
         WHERE d.resolved_package_id = ?1 AND p.status NOT IN ('missing', 'trashed')
         ORDER BY p.package_name COLLATE NOCASE",
    )?;
    let reverse = reverse_stmt
        .query_map(params![id], |row| {
            Ok(ReverseDependency {
                package_id: row.get(0)?,
                file_name: row.get(1)?,
                author: row.get(2)?,
                package_name: row.get(3)?,
                version: row.get(4)?,
                title: row.get(5)?,
                raw_ref: row.get(6)?,
            })
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;

    let mut content_stmt = conn.prepare(
        "SELECT id, internal_path, item_type, display_name FROM content_items
         WHERE package_id = ?1 ORDER BY item_type, internal_path LIMIT 600",
    )?;
    let contents = content_stmt
        .query_map(params![id], |row| {
            Ok(ContentItem {
                id: row.get(0)?,
                internal_path: row.get(1)?,
                item_type: row.get(2)?,
                display_name: row.get(3)?,
            })
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;

    let summary_map: BTreeMap<String, i64> =
        serde_json::from_str(&content_summary).unwrap_or_default();
    let tags = package_tags(conn, id)?;

    Ok(Some(PackageDetail {
        summary,
        file_path,
        removed_paths,
        description,
        license,
        promotional_link,
        meta_json,
        dependencies: deps,
        reverse_dependencies: reverse,
        contents,
        content_summary: summary_map,
        tags,
    }))
}

/// 记录一条重复副本移除历史，供保留包详情展示与文件夹筛选使用。
pub fn record_duplicate_removal(conn: &Connection, kept_id: i64, removed_id: i64) -> Result<()> {
    let rel: Option<String> = conn
        .query_row(
            "SELECT rel_path FROM packages WHERE id = ?1",
            params![removed_id],
            |row| row.get(0),
        )
        .optional()?;
    let Some(rel) = rel else {
        return Ok(());
    };
    conn.execute(
        "INSERT INTO duplicate_removals (kept_package_id, removed_package_id, removed_path, created_at)
         VALUES (?1, ?2, ?3, ?4)",
        params![kept_id, removed_id, rel, now()],
    )?;
    Ok(())
}

pub fn package_file_path(
    conn: &Connection,
    id: i64,
) -> Result<Option<(PathBuf, String, String, String)>> {    let result = conn
        .query_row(
            "SELECT l.path, p.rel_path, p.file_name, p.status
             FROM packages p JOIN library_roots l ON p.root_id = l.id WHERE p.id = ?1",
            params![id],
            |row| {
                Ok((
                    PathBuf::from(row.get::<_, String>(0)?),
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                    row.get::<_, String>(3)?,
                ))
            },
        )
        .optional()?;
    Ok(result)
}

type DependencyCandidates = HashMap<(String, String), Vec<(String, i64, Option<i32>)>>;

fn vam_package_version(version: &str) -> Option<i32> {
    version
        .trim()
        .parse::<i32>()
        .ok()
        .filter(|value| *value >= 0)
}

fn dependency_candidates(conn: &Connection, game_id: &str) -> Result<DependencyCandidates> {
    let mut candidates = DependencyCandidates::new();
    let mut stmt = conn.prepare(
        "SELECT p.id, p.author, p.package_name, p.version
         FROM packages p JOIN library_roots l ON p.root_id = l.id
         WHERE l.game_id = ?1 AND p.status NOT IN ('missing', 'trashed')",
    )?;
    let rows = stmt.query_map(params![game_id], |row| {
        Ok((
            row.get::<_, i64>(0)?,
            row.get::<_, String>(1)?,
            row.get::<_, String>(2)?,
            row.get::<_, String>(3)?,
        ))
    })?;
    for row in rows {
        let (id, author, name, version) = row?;
        let loadable_version = vam_package_version(&version);
        candidates
            .entry((author.trim().to_lowercase(), name.trim().to_lowercase()))
            .or_default()
            .push((version, id, loadable_version));
    }
    Ok(candidates)
}

fn dependency_target(
    candidates: &DependencyCandidates,
    author: &str,
    package: &str,
    version: &str,
) -> Option<i64> {
    if author.trim().is_empty() || package.trim().is_empty() {
        return None;
    }
    let list = candidates.get(&(author.trim().to_lowercase(), package.trim().to_lowercase()))?;
    if !version.is_empty() && version != "latest" {
        // 版本号先去掉 (1)/(2) 之类的副本标记再比较。
        let target = strip_copy_markers(version.trim()).trim().to_lowercase();
        if vam_package_version(&target).is_none() {
            return None;
        }
        let matched: Vec<&(String, i64, Option<i32>)> = list
            .iter()
            .filter(|(candidate, _, loadable)| {
                loadable.is_some()
                    && strip_copy_markers(candidate.trim()).trim().to_lowercase() == target
            })
            .collect();
        if let Some((_, id, _)) = matched
            .iter()
            .find(|(candidate, _, _)| strip_copy_markers(candidate) == *candidate)
            .or_else(|| matched.first())
        {
            return Some(*id);
        }
    }
    // VaM 只接受版本段为纯整数的包文件名（1_1 之类会被扫描忽略），
    // 因此 latest / 无版本只从 VaM 可加载的候选中取版本号最大的。
    list.iter()
        .filter(|(_, _, loadable)| loadable.is_some())
        .max_by(|a, b| {
            let order = a.2.unwrap().cmp(&b.2.unwrap());
            if order != std::cmp::Ordering::Equal {
                return order;
            }
            let a_marked = strip_copy_markers(&a.0) != a.0;
            let b_marked = strip_copy_markers(&b.0) != b.0;
            match (a_marked, b_marked) {
                (false, true) => std::cmp::Ordering::Greater,
                (true, false) => std::cmp::Ordering::Less,
                _ => std::cmp::Ordering::Equal,
            }
        })
        .map(|(_, id, _)| *id)
}

pub fn resolve_dependencies(conn: &mut Connection, game_id: &str) -> Result<()> {
    let candidates = dependency_candidates(conn, game_id)?;
    let mut updates: Vec<(i64, Option<i64>, i64)> = Vec::new();
    {
        let mut stmt = conn.prepare(
            "SELECT d.id, d.dep_author, d.dep_package, d.dep_version
             FROM package_dependencies d
             JOIN packages p ON p.id = d.package_id
             JOIN library_roots l ON p.root_id = l.id
             WHERE l.game_id = ?1",
        )?;
        let rows = stmt.query_map(params![game_id], |row| {
            Ok((
                row.get::<_, i64>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, String>(3)?,
            ))
        })?;
        for row in rows {
            let (dep_id, author, package, version) = row?;
            let resolved = dependency_target(&candidates, &author, &package, &version);
            updates.push((dep_id, resolved, if resolved.is_some() { 0 } else { 1 }));
        }
    }

    let tx = conn.transaction()?;
    {
        let mut update_stmt = tx.prepare(
            "UPDATE package_dependencies SET resolved_package_id = ?2, missing = ?3 WHERE id = ?1",
        )?;
        for (dep_id, resolved, missing) in updates {
            update_stmt.execute(params![dep_id, resolved, missing])?;
        }
    }
    tx.commit()?;
    Ok(())
}

/// 删除副本后只重解析指向这些副本的依赖行。
/// 其余依赖行的解析结果不受删除影响，没必要整库重写（几千个副本时整库重写会长时间占住数据库锁）。
pub fn resolve_dependencies_for_removed(
    conn: &mut Connection,
    game_id: &str,
    removed_ids: &[i64],
) -> Result<()> {
    if removed_ids.is_empty() {
        return Ok(());
    }
    let candidates = dependency_candidates(conn, game_id)?;
    let mut updates: Vec<(i64, Option<i64>, i64)> = Vec::new();
    for chunk in removed_ids.chunks(400) {
        let placeholders = std::iter::repeat("?")
            .take(chunk.len())
            .collect::<Vec<_>>()
            .join(",");
        let sql = format!(
            "SELECT d.id, d.dep_author, d.dep_package, d.dep_version
             FROM package_dependencies d
             JOIN packages p ON p.id = d.package_id
             JOIN library_roots l ON p.root_id = l.id
             WHERE l.game_id = ?1 AND d.resolved_package_id IN ({placeholders})"
        );
        let mut values: Vec<Value> = vec![Value::Text(game_id.to_string())];
        values.extend(chunk.iter().map(|id| Value::Integer(*id)));
        let mut stmt = conn.prepare(&sql)?;
        let rows = stmt.query_map(params_from_iter(values.iter()), |row| {
            Ok((
                row.get::<_, i64>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, String>(3)?,
            ))
        })?;
        for row in rows {
            let (dep_id, author, package, version) = row?;
            let resolved = dependency_target(&candidates, &author, &package, &version);
            updates.push((dep_id, resolved, if resolved.is_some() { 0 } else { 1 }));
        }
    }
    if updates.is_empty() {
        return Ok(());
    }
    let tx = conn.transaction()?;
    {
        let mut update_stmt = tx.prepare(
            "UPDATE package_dependencies SET resolved_package_id = ?2, missing = ?3 WHERE id = ?1",
        )?;
        for (dep_id, resolved, missing) in updates {
            update_stmt.execute(params![dep_id, resolved, missing])?;
        }
    }
    tx.commit()?;
    Ok(())
}

pub fn compute_closure(conn: &Connection, ids: &[i64]) -> Result<(Vec<i64>, Vec<DependencyEdge>)> {
    let mut selected: Vec<i64> = Vec::new();
    let mut seen: std::collections::HashSet<i64> = std::collections::HashSet::new();
    let mut queue: Vec<i64> = ids.to_vec();
    let mut missing_edges: Vec<DependencyEdge> = Vec::new();
    while let Some(id) = queue.pop() {
        if !seen.insert(id) {
            continue;
        }
        selected.push(id);
        let mut stmt = conn.prepare(
            "SELECT id, raw_ref, dep_author, dep_package, dep_version, missing,
                    resolved_package_id, NULL, NULL
             FROM package_dependencies WHERE package_id = ?1",
        )?;
        let rows = stmt.query_map(params![id], |row| {
            let missing: i64 = row.get(5)?;
            Ok(DependencyEdge {
                id: row.get(0)?,
                raw_ref: row.get(1)?,
                dep_author: row.get(2)?,
                dep_package: row.get(3)?,
                dep_version: row.get(4)?,
                missing: missing != 0,
                resolved_package_id: row.get(6)?,
                resolved_file_name: None,
                resolved_title: None,
            })
        })?;
        for row in rows {
            let edge = row?;
            if edge.missing {
                missing_edges.push(edge);
            } else if let Some(resolved_id) = edge.resolved_package_id {
                if !seen.contains(&resolved_id) {
                    queue.push(resolved_id);
                }
            }
        }
    }
    Ok((selected, missing_edges))
}

pub fn package_game_ids(conn: &Connection, ids: &[i64]) -> Result<Vec<String>> {
    if ids.is_empty() {
        return Ok(Vec::new());
    }
    let mut game_ids: Vec<String> = Vec::new();
    for chunk in ids.chunks(900) {
        let placeholders = std::iter::repeat("?")
            .take(chunk.len())
            .collect::<Vec<_>>()
            .join(",");
        let sql = format!(
            "SELECT DISTINCT l.game_id FROM packages p JOIN library_roots l ON p.root_id = l.id
             WHERE p.id IN ({placeholders})"
        );
        let values: Vec<Value> = chunk.iter().copied().map(Value::Integer).collect();
        let mut stmt = conn.prepare(&sql)?;
        let rows = stmt.query_map(params_from_iter(values.iter()), |row| row.get(0))?;
        for row in rows {
            let game_id: String = row?;
            if !game_ids.contains(&game_id) {
                game_ids.push(game_id);
            }
        }
    }
    Ok(game_ids)
}

/// 预览删除后会真正缺少依赖的包：先排除待删除副本，再按正式重解析规则检查替代目标。
pub fn reverse_dependents_after_removal(
    conn: &Connection,
    ids: &[i64],
) -> Result<Vec<PackageSummary>> {
    if ids.is_empty() {
        return Ok(Vec::new());
    }
    let removed: std::collections::HashSet<i64> = ids.iter().copied().collect();
    let mut candidates_by_game = HashMap::new();
    for game_id in package_game_ids(conn, ids)? {
        let mut candidates = dependency_candidates(conn, &game_id)?;
        for list in candidates.values_mut() {
            list.retain(|(_, id, _)| !removed.contains(id));
        }
        candidates.retain(|_, list| !list.is_empty());
        candidates_by_game.insert(game_id, candidates);
    }

    let template =
        "SELECT l.game_id, p.id, d.dep_author, d.dep_package, d.dep_version
         FROM package_dependencies d
         JOIN packages p ON p.id = d.package_id
         JOIN library_roots l ON p.root_id = l.id
         WHERE d.resolved_package_id IN ({placeholders})
           AND p.id NOT IN ({placeholders})
           AND p.status NOT IN ('missing', 'trashed')";
    let mut unresolved = std::collections::HashSet::new();
    // 同一条语句里用了两份 id 列表，按 400 分块保证绑定变量数不超过 SQLite 上限。
    for chunk in ids.chunks(400) {
        let placeholders = std::iter::repeat("?")
            .take(chunk.len())
            .collect::<Vec<_>>()
            .join(",");
        let sql = template.replace("{placeholders}", &placeholders);
        let mut values: Vec<Value> = Vec::new();
        for id in chunk {
            values.push(Value::Integer(*id));
        }
        for id in chunk {
            values.push(Value::Integer(*id));
        }
        let mut stmt = conn.prepare(&sql)?;
        let rows = stmt.query_map(params_from_iter(values.iter()), |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, i64>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, String>(3)?,
                row.get::<_, String>(4)?,
            ))
        })?;
        for row in rows {
            let (game_id, package_id, author, package, version) = row?;
            let resolved = candidates_by_game
                .get(&game_id)
                .and_then(|candidates| dependency_target(candidates, &author, &package, &version));
            if resolved.is_none() {
                unresolved.insert(package_id);
            }
        }
    }
    let unresolved_ids: Vec<i64> = unresolved.into_iter().collect();
    Ok(get_summaries_by_ids(conn, &unresolved_ids)?)
}

#[cfg(test)]
mod duplicate_tests {
    use super::*;
    use std::collections::HashSet;

    fn setup() -> Connection {
        let conn = Connection::open_in_memory().unwrap();
        for schema in [
            SCHEMA_V1, SCHEMA_V2, SCHEMA_V3, SCHEMA_V4, SCHEMA_V5, SCHEMA_V6, SCHEMA_V8,
        ] {
            conn.execute_batch(schema).unwrap();
        }
        conn.execute(
            "INSERT INTO game_installs
             (id, name, exe_path, root_dir, launch_entry, created_at, updated_at)
             VALUES ('game', 'test', 'VaM.exe', 'E:/Game', 'VaM.exe', 'now', 'now')",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO library_roots (id, game_id, path, kind, enabled, created_at)
             VALUES ('root', 'game', 'E:/Game/AddonPackages', 'external', 1, 'now')",
            [],
        )
        .unwrap();
        conn
    }

    fn insert_package(
        conn: &Connection,
        file_name: &str,
        author: &str,
        package_name: &str,
        version: &str,
        status: &str,
        mtime: i64,
        size: i64,
    ) {
        conn.execute(
            "INSERT INTO packages
             (package_key, root_id, rel_path, file_name, author, package_name, version,
              size_bytes, mtime, status, first_seen_at, scanned_at)
             VALUES (?1, 'root', ?2, ?2, ?3, ?4, ?5, ?6, ?7, ?8, 'now', 'now')",
            params![
                format!("root::{file_name}"),
                file_name,
                author,
                package_name,
                version,
                size,
                mtime,
                status
            ],
        )
        .unwrap();
    }

    #[test]
    fn different_versions_are_not_duplicates() {
        let conn = setup();
        insert_package(
            &conn,
            "Author.Pkg.2.var",
            "Author",
            "Pkg",
            "2",
            "ok",
            200,
            20,
        );
        insert_package(
            &conn,
            "Author.Pkg.10.var",
            "Author",
            "Pkg",
            "10",
            "ok",
            100,
            100,
        );
        insert_package(
            &conn,
            "AUTHOR.PKG.3.var",
            "AUTHOR",
            "PKG",
            "3",
            "disabled",
            150,
            30,
        );
        insert_package(
            &conn,
            "Other.Single.1.var",
            "Other",
            "Single",
            "1",
            "ok",
            1,
            1,
        );

        assert!(find_duplicate_groups(&conn, "game").unwrap().is_empty());
    }

    #[test]
    fn same_version_copies_group_and_keep_best_available() {
        let conn = setup();
        insert_package(
            &conn,
            "Author.Pkg.old.var",
            "Author",
            "Pkg",
            "1",
            "corrupt",
            100,
            50,
        );
        insert_package(
            &conn,
            "Author.Pkg.new.var",
            "Author",
            "Pkg",
            "1",
            "ok",
            200,
            40,
        );
        insert_package(
            &conn,
            "Author.Pkg.copy.var",
            "author",
            "pkg",
            "1",
            "disabled",
            300,
            30,
        );
        insert_package(
            &conn,
            "Author.Pkg.other-version.var",
            "Author",
            "Pkg",
            "2",
            "ok",
            400,
            60,
        );

        let groups = find_duplicate_groups(&conn, "game").unwrap();
        assert_eq!(groups.len(), 1);
        assert_eq!(groups[0].version, "1");
        assert_eq!(groups[0].packages.len(), 3);
        assert_eq!(groups[0].packages[0].file_name, "Author.Pkg.new.var");
        assert_eq!(groups[0].packages[1].file_name, "Author.Pkg.copy.var");
        assert_eq!(groups[0].packages[2].status, "corrupt");
    }

    #[test]
    fn trashed_and_missing_copies_are_excluded() {
        let conn = setup();
        insert_package(
            &conn,
            "Author.Pkg.1.var",
            "Author",
            "Pkg",
            "1",
            "ok",
            100,
            50,
        );
        insert_package(
            &conn,
            "Author.Pkg.trash.var",
            "Author",
            "Pkg",
            "1",
            "trashed",
            200,
            40,
        );
        insert_package(
            &conn,
            "Author.Pkg.missing.var",
            "Author",
            "Pkg",
            "1",
            "missing",
            300,
            30,
        );

        assert!(find_duplicate_groups(&conn, "game").unwrap().is_empty());
    }

    #[test]
    fn empty_library_has_no_duplicates() {
        let conn = setup();
        assert!(find_duplicate_groups(&conn, "game").unwrap().is_empty());
        assert!(find_similar_duplicate_groups(&conn, "game").unwrap().is_empty());
    }

    #[test]
    fn similar_names_with_same_size_are_grouped_separately() {
        let conn = setup();
        // 作者名只差空格/下划线，属于不同依赖键，但大小一致 → 疑似重复。
        insert_package(
            &conn,
            "abc_tits.TooMia.1.var",
            "abc_tits",
            "TooMia",
            "1",
            "ok",
            200,
            106,
        );
        insert_package(
            &conn,
            "abc tits.TooMia.1.var",
            "abc tits",
            "TooMia",
            "1",
            "ok",
            100,
            106,
        );
        // 名字相似但大小不同，不应归为疑似重复。
        insert_package(&conn, "x_y.Pack.1.var", "x_y", "Pack", "1", "ok", 50, 10);
        insert_package(&conn, "x y.Pack.1.var", "x y", "Pack", "1", "ok", 60, 20);

        assert!(find_duplicate_groups(&conn, "game").unwrap().is_empty());
        let groups = find_similar_duplicate_groups(&conn, "game").unwrap();
        assert_eq!(groups.len(), 1);
        assert_eq!(groups[0].packages.len(), 2);
        // 修改时间更新的副本排前面，作为建议保留项。
        assert_eq!(groups[0].packages[0].file_name, "abc_tits.TooMia.1.var");
    }

    #[test]
    fn copy_marker_version_merges_into_exact_duplicates() {
        let mut conn = setup();
        insert_package(
            &conn,
            "Egilvar.Champion_of_Azura.1.var",
            "Egilvar",
            "Champion_of_Azura",
            "1",
            "ok",
            100,
            148,
        );
        insert_package(
            &conn,
            "Egilvar.Champion_of_Azura.1 (1).var",
            "Egilvar",
            "Champion_of_Azura",
            "1 (1)",
            "ok",
            200,
            148,
        );
        insert_package(&conn, "Dep.Scene.1.var", "Dep", "Scene", "1", "ok", 10, 5);
        let clean = package_id(&conn, "Egilvar.Champion_of_Azura.1.var");
        let marked = package_id(&conn, "Egilvar.Champion_of_Azura.1 (1).var");
        let dependent = package_id(&conn, "Dep.Scene.1.var");
        conn.execute(
            "INSERT INTO package_dependencies
             (package_id, raw_ref, dep_author, dep_package, dep_version, resolved_package_id, missing)
             VALUES (?1, 'Egilvar.Champion_of_Azura.latest', 'Egilvar',
                     'Champion_of_Azura', 'latest', ?2, 0)",
            params![dependent, marked],
        )
        .unwrap();

        // 副本标记不应被视为更高的版本：latest 应解析到干净的 1.var。
        resolve_dependencies(&mut conn, "game").unwrap();
        let resolved: Option<i64> = conn
            .query_row(
                "SELECT resolved_package_id FROM package_dependencies WHERE package_id = ?1",
                params![dependent],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(resolved, Some(clean));

        let groups = find_duplicate_groups(&conn, "game").unwrap();
        assert_eq!(groups.len(), 1);
        assert_eq!(groups[0].packages.len(), 2);
        // 精确副本中优先保留不带 (1) 标记的干净文件。
        assert_eq!(groups[0].packages[0].file_name, "Egilvar.Champion_of_Azura.1.var");
        assert!(find_similar_duplicate_groups(&conn, "game").unwrap().is_empty());
    }

    #[test]
    fn latest_dependency_skips_non_integer_version_packages() {
        let mut conn = setup();
        insert_package(
            &conn,
            "paledriver.Eyes_reflection_and_shadow.1.var",
            "paledriver",
            "Eyes_reflection_and_shadow",
            "1",
            "ok",
            100,
            100,
        );
        insert_package(
            &conn,
            "paledriver.Eyes_reflection_and_shadow.1_1.var",
            "paledriver",
            "Eyes_reflection_and_shadow",
            "1_1",
            "ok",
            200,
            200,
        );
        insert_package(&conn, "Dep.Scene.1.var", "Dep", "Scene", "1", "ok", 10, 5);
        let valid = package_id(&conn, "paledriver.Eyes_reflection_and_shadow.1.var");
        let dependent = package_id(&conn, "Dep.Scene.1.var");
        conn.execute(
            "INSERT INTO package_dependencies
             (package_id, raw_ref, dep_author, dep_package, dep_version, resolved_package_id, missing)
             VALUES (?1, 'paledriver.Eyes_reflection_and_shadow.latest', 'paledriver',
                     'Eyes_reflection_and_shadow', 'latest', NULL, 1)",
            params![dependent],
        )
        .unwrap();

        // 1_1 不是 VaM 认可的整数版本号，latest 应解析到合法的 1.var。
        resolve_dependencies(&mut conn, "game").unwrap();
        let (resolved, missing): (Option<i64>, i64) = conn
            .query_row(
                "SELECT resolved_package_id, missing FROM package_dependencies WHERE package_id = ?1",
                params![dependent],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .unwrap();
        assert_eq!(resolved, Some(valid));
        assert_eq!(missing, 0);

        // 只有非整数版本时不能解析，否则会链接到 VaM 不会加载的文件。
        conn.execute(
            "UPDATE packages SET status = 'trashed' WHERE id = ?1",
            params![valid],
        )
        .unwrap();
        resolve_dependencies(&mut conn, "game").unwrap();
        let (resolved, missing): (Option<i64>, i64) = conn
            .query_row(
                "SELECT resolved_package_id, missing FROM package_dependencies WHERE package_id = ?1",
                params![dependent],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .unwrap();
        assert_eq!(resolved, None);
        assert_eq!(missing, 1);
    }

    #[test]
    fn exact_duplicates_are_not_repeated_in_similar_groups() {
        let conn = setup();
        insert_package(&conn, "Author.Pkg.1.var", "Author", "Pkg", "1", "ok", 100, 100);
        insert_package(
            &conn,
            "Author.Pkg.copy.var",
            "Author",
            "Pkg",
            "1",
            "ok",
            90,
            100,
        );

        assert_eq!(find_duplicate_groups(&conn, "game").unwrap().len(), 1);
        assert!(find_similar_duplicate_groups(&conn, "game").unwrap().is_empty());
    }

    #[test]
    fn reuploaded_pack_with_suffix_and_close_size_is_similar() {
        let conn = setup();
        insert_package(
            &conn,
            "Taylhappi.Busty_Look_Pack_for_TittyMagic.2.var",
            "Taylhappi",
            "Busty_Look_Pack_for_TittyMagic",
            "2",
            "ok",
            100,
            1_222_473,
        );
        insert_package(
            &conn,
            "Taylhappi.Busty_look_pack_for_Tittymagic_(Realistic).2.var",
            "Taylhappi",
            "Busty_look_pack_for_Tittymagic_(Realistic)",
            "2",
            "ok",
            90,
            1_224_593,
        );

        assert!(find_duplicate_groups(&conn, "game").unwrap().is_empty());
        let groups = find_similar_duplicate_groups(&conn, "game").unwrap();
        assert_eq!(groups.len(), 1);
        assert_eq!(groups[0].packages.len(), 2);
    }

    #[test]
    fn similar_name_with_size_far_apart_is_not_grouped() {
        let conn = setup();
        insert_package(
            &conn,
            "Author.Pkg.1.var",
            "Author",
            "Pkg",
            "1",
            "ok",
            100,
            100_000,
        );
        insert_package(
            &conn,
            "Author.Pkg_(HD).1.var",
            "Author",
            "Pkg_(HD)",
            "1",
            "ok",
            90,
            130_000,
        );
        assert!(find_similar_duplicate_groups(&conn, "game").unwrap().is_empty());
    }

    #[test]
    fn recommended_keep_prefers_depended_copy() {
        let conn = setup();
        // 两个副本仅作者名空格/下划线不同，属于不同依赖键；依赖指向空格版。
        insert_package(
            &conn,
            "abc_tits.TooMia.1.var",
            "abc_tits",
            "TooMia",
            "1",
            "ok",
            200,
            100,
        );
        insert_package(
            &conn,
            "abc tits.TooMia.1.var",
            "abc tits",
            "TooMia",
            "1",
            "ok",
            100,
            100,
        );
        insert_package(&conn, "Dep.Scene.1.var", "Dep", "Scene", "1", "ok", 10, 5);
        let depended = package_id(&conn, "abc tits.TooMia.1.var");
        let dependent = package_id(&conn, "Dep.Scene.1.var");
        insert_dependency(&conn, dependent, depended);

        let groups = find_similar_duplicate_groups(&conn, "game").unwrap();
        assert_eq!(groups.len(), 1);
        // 建议保留项应切到被依赖的副本，移除另一份不会造成缺失依赖。
        assert_eq!(groups[0].packages[0].file_name, "abc tits.TooMia.1.var");
        assert!(!groups[0].risky);
        let depended_count = groups[0]
            .dependent_counts
            .iter()
            .find(|item| item.package_id == depended)
            .unwrap();
        assert_eq!(depended_count.dependent_count, 1);
    }

    #[test]
    fn group_is_risky_when_depended_copy_cannot_be_kept() {
        let conn = setup();
        // 被依赖的副本已损坏，优先保留可用副本时就会造成依赖缺失。
        insert_package(
            &conn,
            "abc_tits.TooMia.1.var",
            "abc_tits",
            "TooMia",
            "1",
            "ok",
            200,
            100,
        );
        insert_package(
            &conn,
            "abc tits.TooMia.1.var",
            "abc tits",
            "TooMia",
            "1",
            "corrupt",
            100,
            100,
        );
        insert_package(&conn, "Dep.Scene.1.var", "Dep", "Scene", "1", "ok", 10, 5);
        let depended = package_id(&conn, "abc tits.TooMia.1.var");
        let dependent = package_id(&conn, "Dep.Scene.1.var");
        insert_dependency(&conn, dependent, depended);

        let groups = find_similar_duplicate_groups(&conn, "game").unwrap();
        assert_eq!(groups.len(), 1);
        assert_eq!(groups[0].packages[0].file_name, "abc_tits.TooMia.1.var");
        assert!(groups[0].risky);
    }

    #[test]
    fn group_selection_uses_direct_members_and_recursive_local_dependencies() {
        let conn = setup();
        insert_package(
            &conn,
            "Author.Scene.1.var",
            "Author",
            "Scene",
            "1",
            "ok",
            100,
            10,
        );
        insert_package(
            &conn,
            "Author.Child.1.var",
            "Author",
            "Child",
            "1",
            "ok",
            100,
            10,
        );
        insert_package(
            &conn,
            "Dep.Plugin.1.var",
            "Dep",
            "Plugin",
            "1",
            "ok",
            100,
            10,
        );
        insert_package(&conn, "Dep.Asset.1.var", "Dep", "Asset", "1", "ok", 100, 10);
        let scene = package_id(&conn, "Author.Scene.1.var");
        let child = package_id(&conn, "Author.Child.1.var");
        let plugin = package_id(&conn, "Dep.Plugin.1.var");
        let asset = package_id(&conn, "Dep.Asset.1.var");
        conn.execute(
            "INSERT INTO package_groups(id, game_id, parent_id, name, created_at, updated_at)
             VALUES ('parent', 'game', NULL, 'Parent', 'now', 'now'),
                    ('child', 'game', 'parent', 'Child', 'now', 'now')",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO package_group_items(group_id, package_id, added_at)
             VALUES ('parent', ?1, 'now'), ('child', ?2, 'now')",
            params![scene, child],
        )
        .unwrap();
        insert_dependency(&conn, scene, plugin);
        insert_dependency(&conn, plugin, asset);
        conn.execute(
            "INSERT INTO package_dependencies
             (package_id, raw_ref, dep_author, dep_package, dep_version, resolved_package_id, missing)
             VALUES (?1, 'Missing.Asset.latest', 'Missing', 'Asset', 'latest', NULL, 1)",
            [scene],
        ).unwrap();

        // 只取直属包：子分组的包不参与父分组的选择与链接。
        let group_ids = group_package_ids(&conn, "game", "parent").unwrap();
        assert_eq!(group_ids, vec![scene]);
        let child_ids = group_package_ids(&conn, "game", "child").unwrap();
        assert_eq!(child_ids, vec![child]);
        let (closure, missing) = compute_closure(&conn, &group_ids).unwrap();
        let closure_set: HashSet<i64> = closure.into_iter().collect();
        assert_eq!(closure_set, HashSet::from([scene, plugin, asset]));
        assert_eq!(missing.len(), 1);
        assert_eq!(missing[0].raw_ref, "Missing.Asset.latest");

        assert_eq!(package_group_ids(&conn, scene).unwrap(), vec!["parent".to_string()]);
        assert_eq!(package_group_ids(&conn, child).unwrap(), vec!["child".to_string()]);
        assert!(package_group_ids(&conn, plugin).unwrap().is_empty());
    }

    fn package_id(conn: &Connection, file_name: &str) -> i64 {
        conn.query_row(
            "SELECT id FROM packages WHERE file_name = ?1",
            [file_name],
            |row| row.get(0),
        )
        .unwrap()
    }

    fn insert_dependency(conn: &Connection, dependent: i64, target: i64) {
        conn.execute(
            "INSERT INTO package_dependencies
             (package_id, raw_ref, dep_author, dep_package, dep_version, resolved_package_id, missing)
             VALUES (?1, 'Author.Pkg', 'Author', 'Pkg', '1', ?2, 0)",
            params![dependent, target],
        )
        .unwrap();
    }

    #[test]
    fn removal_preview_allows_same_version_copy_to_take_over() {
        let mut conn = setup();
        insert_package(
            &conn,
            "Author.Pkg.keep.var",
            "Author",
            "Pkg",
            "1",
            "ok",
            200,
            40,
        );
        insert_package(
            &conn,
            "Author.Pkg.remove.var",
            "Author",
            "Pkg",
            "1",
            "ok",
            100,
            50,
        );
        insert_package(
            &conn,
            "Consumer.1.var",
            "Consumer",
            "App",
            "1",
            "ok",
            100,
            60,
        );
        let keep = package_id(&conn, "Author.Pkg.keep.var");
        let remove = package_id(&conn, "Author.Pkg.remove.var");
        let consumer = package_id(&conn, "Consumer.1.var");
        insert_dependency(&conn, consumer, remove);

        assert!(reverse_dependents_after_removal(&conn, &[remove])
            .unwrap()
            .is_empty());

        conn.execute(
            "UPDATE packages SET status = 'trashed' WHERE id = ?1",
            [remove],
        )
        .unwrap();
        resolve_dependencies(&mut conn, "game").unwrap();
        let (resolved, missing): (Option<i64>, i64) = conn.query_row(
            "SELECT resolved_package_id, missing FROM package_dependencies WHERE package_id = ?1",
            [consumer],
            |row| Ok((row.get(0)?, row.get(1)?)),
        ).unwrap();
        assert_eq!(resolved, Some(keep));
        assert_eq!(missing, 0);
    }

    #[test]
    fn removal_reroutes_only_dependencies_pointing_at_removed_copy() {
        let mut conn = setup();
        insert_package(&conn, "Author.Pkg.keep.var", "Author", "Pkg", "1", "ok", 200, 40);
        insert_package(&conn, "Author.Pkg.remove.var", "Author", "Pkg", "1", "ok", 100, 50);
        insert_package(&conn, "Consumer.1.var", "Consumer", "App", "1", "ok", 100, 60);
        let keep = package_id(&conn, "Author.Pkg.keep.var");
        let remove = package_id(&conn, "Author.Pkg.remove.var");
        let consumer = package_id(&conn, "Consumer.1.var");
        insert_dependency(&conn, consumer, remove);

        conn.execute(
            "UPDATE packages SET status = 'trashed' WHERE id = ?1",
            [remove],
        )
        .unwrap();
        resolve_dependencies_for_removed(&mut conn, "game", &[remove]).unwrap();

        let (resolved, missing): (Option<i64>, i64) = conn
            .query_row(
                "SELECT resolved_package_id, missing FROM package_dependencies WHERE package_id = ?1",
                [consumer],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .unwrap();
        assert_eq!(resolved, Some(keep));
        assert_eq!(missing, 0);
    }

    #[test]
    fn removal_preview_handles_more_ids_than_sql_variable_limit() {
        let conn = setup();
        insert_package(
            &conn,
            "Author.Pkg.a.var",
            "Author",
            "Pkg",
            "1",
            "ok",
            100,
            10,
        );
        insert_package(
            &conn,
            "Consumer.1.var",
            "Consumer",
            "App",
            "1",
            "ok",
            100,
            10,
        );
        let target = package_id(&conn, "Author.Pkg.a.var");
        let consumer = package_id(&conn, "Consumer.1.var");
        insert_dependency(&conn, consumer, target);

        // 700 个待删除 id ⇒ 双 IN 列表共 1400 个绑定变量，不应触发 too many SQL variables。
        let mut ids: Vec<i64> = (10_000..10_700).collect();
        ids.push(target);
        let reverse = reverse_dependents_after_removal(&conn, &ids).unwrap();
        assert_eq!(reverse.len(), 1);
        assert_eq!(reverse[0].id, consumer);
    }

    #[test]
    fn removal_preview_and_resolve_report_missing_without_replacement() {
        let mut conn = setup();
        insert_package(
            &conn,
            "Author.Pkg.remove.var",
            "Author",
            "Pkg",
            "1",
            "ok",
            100,
            50,
        );
        insert_package(
            &conn,
            "Consumer.1.var",
            "Consumer",
            "App",
            "1",
            "ok",
            100,
            60,
        );
        let remove = package_id(&conn, "Author.Pkg.remove.var");
        let consumer = package_id(&conn, "Consumer.1.var");
        insert_dependency(&conn, consumer, remove);

        assert_eq!(
            reverse_dependents_after_removal(&conn, &[remove])
                .unwrap()
                .len(),
            1
        );
        conn.execute(
            "UPDATE packages SET status = 'trashed' WHERE id = ?1",
            [remove],
        )
        .unwrap();
        resolve_dependencies(&mut conn, "game").unwrap();
        let (resolved, missing): (Option<i64>, i64) = conn.query_row(
            "SELECT resolved_package_id, missing FROM package_dependencies WHERE package_id = ?1",
            [consumer],
            |row| Ok((row.get(0)?, row.get(1)?)),
        ).unwrap();
        assert_eq!(resolved, None);
        assert_eq!(missing, 1);
    }
}

#[cfg(test)]
mod tag_tests {
    use super::*;
    use crate::models::PackageQuery;

    fn temp_db() -> Connection {
        let path = std::env::temp_dir().join(format!("vam-tag-test-{}.db", uuid::Uuid::new_v4()));
        open(&path).unwrap()
    }

    fn seed(conn: &Connection) {
        conn.execute_batch(
            "INSERT INTO game_installs(id,name,exe_path,root_dir,launch_entry,created_at,updated_at)
             VALUES ('game','VaM','C:/vam.exe','C:/vam','','2026-01-01','2026-01-01');
             INSERT INTO library_roots(id,game_id,path,kind,enabled,created_at)
             VALUES ('root','game','E:/vam/AddonPackages','external',1,'2026-01-01');",
        )
        .unwrap();
    }

    fn insert_pkg(conn: &Connection, key: &str, primary: &str, types: &str) -> i64 {
        conn.execute(
            "INSERT INTO packages(package_key,root_id,rel_path,file_name,author,package_name,
                version,title,status,primary_type,content_types,first_seen_at,scanned_at)
             VALUES (?1,'root',?1,?1,'Author','Pkg','1','Title','ok',?2,?3,'2026-01-01','2026-01-01')",
            params![key, primary, types],
        )
        .unwrap();
        conn.last_insert_rowid()
    }

    fn tag(name: &str) -> TagInput {
        TagInput {
            category: None,
            name: name.to_string(),
            color: None,
        }
    }

    #[test]
    fn parses_category_value_shorthand() {
        assert_eq!(parse_tag_text("身材:纤细"), ("身材".into(), "纤细".into()));
        assert_eq!(parse_tag_text("身材：丰润"), ("身材".into(), "丰润".into()));
        assert_eq!(parse_tag_text("美女"), (String::new(), "美女".into()));
    }

    #[test]
    fn apply_tags_tracks_source_and_replace_ai_keeps_manual() {
        let conn = temp_db();
        seed(&conn);
        let id = insert_pkg(&conn, "A.1.var", "scene", "scene");
        assert_eq!(
            apply_tags(
                &conn,
                &[id],
                &[tag("人物:美女"), tag("身材:纤细")],
                "ai",
                "append"
            )
            .unwrap(),
            2
        );
        let tags = package_tags(&conn, id).unwrap();
        assert_eq!(tags.len(), 2);
        assert!(tags.iter().all(|item| item.source == "ai"));

        apply_tags(&conn, &[id], &[tag("手动")], "manual", "append").unwrap();
        apply_tags(&conn, &[id], &[tag("新AI")], "ai", "replace_ai").unwrap();
        let tags = package_tags(&conn, id).unwrap();
        assert_eq!(tags.len(), 2);
        assert!(tags.iter().any(|item| item.name == "手动"));
        assert!(tags.iter().any(|item| item.name == "新AI"));

        let overview = tag_overview(&conn, "game").unwrap();
        assert_eq!(overview.tagged_packages, 1);
        assert_eq!(overview.ai_tagged_packages, 1);
        // 标签定义会保留（可复用），替换 AI 关联不会删除标签本身。
        assert_eq!(overview.tags.len(), 4);
    }

    #[test]
    fn replace_detector_keeps_manual_and_ai_tags() {
        let conn = temp_db();
        seed(&conn);
        let id = insert_pkg(&conn, "A.1.var", "scene", "scene");
        apply_tags(&conn, &[id], &[tag("手动:保留")], "manual", "append").unwrap();
        apply_tags(&conn, &[id], &[tag("人数:4")], "detector", "append").unwrap();
        apply_tags(&conn, &[id], &[tag("氛围:温馨")], "ai", "append").unwrap();
        apply_tags(
            &conn,
            &[id],
            &[tag("人数:2"), tag("女人:2")],
            "detector",
            "replace_detector",
        )
        .unwrap();
        let tags = package_tags(&conn, id).unwrap();
        assert_eq!(tags.len(), 4);
        assert!(tags
            .iter()
            .any(|item| item.name == "保留" && item.source == "manual"));
        assert!(tags
            .iter()
            .any(|item| item.name == "温馨" && item.source == "ai"));
        assert!(tags
            .iter()
            .any(|item| item.name == "2" && item.category == "人数"));
        assert!(!tags
            .iter()
            .any(|item| item.name == "4" && item.category == "人数"));
    }

    #[test]
    fn person_scope_also_matches_packages_with_person_content() {
        let conn = temp_db();
        seed(&conn);
        insert_pkg(&conn, "A.scene.var", "scene", "scene");
        insert_pkg(&conn, "A.look.var", "clothing", "clothing,person");
        insert_pkg(&conn, "A.tex.var", "texture", "texture");

        let person = ai_tag_counts(&conn, "game", "person", false, false, &[]).unwrap();
        assert_eq!(person.total, 1);
        let both = ai_tag_counts(&conn, "game", "both", false, false, &[]).unwrap();
        assert_eq!(both.total, 2);
        // both 范围已排除既非场景也非人物的包，因此 other 为 0。
        assert_eq!(both.other, 0);
        let all = ai_tag_counts(&conn, "game", "all", false, false, &[]).unwrap();
        assert_eq!(all.total, 3);
        assert_eq!(all.other, 1);
        let candidates =
            ai_tag_candidates(&conn, "game", "person", false, false, &[], 100).unwrap();
        assert_eq!(candidates.len(), 1);
        assert_eq!(candidates[0].primary_type, "clothing");
        assert!(candidates[0].content_types.contains("person"));
    }

    #[test]
    fn appearance_scope_includes_appearance_packages() {
        let conn = temp_db();
        seed(&conn);
        insert_pkg(&conn, "A.scene.var", "scene", "scene");
        insert_pkg(&conn, "A.dress.var", "clothing", "clothing,other");
        insert_pkg(&conn, "A.hair.var", "hair", "hair,other");
        insert_pkg(&conn, "A.skin.var", "skin", "other,skin,texture");
        insert_pkg(&conn, "A.plugin.var", "plugin", "other,plugin");
        insert_pkg(&conn, "A.tex.var", "texture", "other,texture");

        let candidates =
            ai_tag_candidates(&conn, "game", "appearance", false, false, &[], 100).unwrap();
        let names: Vec<&str> = candidates.iter().map(|c| c.file_name.as_str()).collect();
        // 场景、服装、头发、皮肤都应纳入检测范围；插件、贴图不纳入。
        assert_eq!(candidates.len(), 4);
        assert!(names.contains(&"A.scene.var"));
        assert!(names.contains(&"A.dress.var"));
        assert!(names.contains(&"A.hair.var"));
        assert!(names.contains(&"A.skin.var"));
        assert!(!names.contains(&"A.plugin.var"));
        assert!(!names.contains(&"A.tex.var"));

        // both 范围保持不变，仍只覆盖场景/人物，避免影响 AI 打标签。
        let both = ai_tag_candidates(&conn, "game", "both", false, false, &[], 100).unwrap();
        assert_eq!(both.len(), 1);
        assert_eq!(both[0].file_name, "A.scene.var");
    }

    #[test]
    fn query_packages_filters_by_tag_and_untagged() {
        let conn = temp_db();
        seed(&conn);
        let tagged = insert_pkg(&conn, "A.1.var", "scene", "scene");
        insert_pkg(&conn, "B.1.var", "scene", "scene");
        let tag_id = create_tag(&conn, &tag("身材:纤细")).unwrap();
        apply_tags(&conn, &[tagged], &[tag("身材:纤细")], "manual", "append").unwrap();

        let by_tag = query_packages(
            &conn,
            &PackageQuery {
                game_id: Some("game".into()),
                tag_ids: Some(vec![tag_id]),
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(by_tag.total, 1);
        assert_eq!(by_tag.items[0].tags.len(), 1);
        assert_eq!(by_tag.items[0].tags[0].category, "身材");

        let untagged = query_packages(
            &conn,
            &PackageQuery {
                game_id: Some("game".into()),
                untagged: Some(true),
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(untagged.total, 1);
    }

    #[test]
    fn detection_scope_all_matches_untested_filter() {
        let conn = temp_db();
        seed(&conn);
        let plugin = insert_pkg(&conn, "A.plugin.var", "plugin", "other,plugin");
        let scene = insert_pkg(&conn, "A.scene.var", "scene", "scene");
        insert_pkg(&conn, "A.dress.var", "clothing", "clothing,other");
        // 已检测过的包不应再进入「同步」候选。
        apply_person_stats(&conn, scene, &crate::person_detect::PersonCounts::default()).unwrap();

        let untested = query_packages(
            &conn,
            &PackageQuery {
                game_id: Some("game".into()),
                status: Some("all".into()),
                person_state: Some("untested".into()),
                ..Default::default()
            },
        )
        .unwrap();
        let candidates =
            ai_tag_candidates(&conn, "game", "all", false, true, &[], 100).unwrap();
        let ids: Vec<i64> = candidates.iter().map(|c| c.id).collect();
        assert_eq!(untested.total, 2);
        assert_eq!(ids.len(), untested.total as usize);
        assert!(ids.contains(&plugin));
        assert!(!ids.contains(&scene));

        // 无预览图的包写入「0 人」后离开「未检测」，不会每次同步被重复挑出。
        apply_person_stats(&conn, plugin, &crate::person_detect::PersonCounts::default()).unwrap();
        let after = query_packages(
            &conn,
            &PackageQuery {
                game_id: Some("game".into()),
                status: Some("all".into()),
                person_state: Some("untested".into()),
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(after.total, 1);
        assert!(ai_tag_candidates(&conn, "game", "all", false, true, &[], 100)
            .unwrap()
            .iter()
            .all(|c| c.id != plugin));
    }
}

// ---------------------------------------------------------------------------
// 标签系统
// ---------------------------------------------------------------------------

/// 把「分类:值」/「分类：值」简写解析为 (分类, 名称)；无分隔符时分类为空。
pub fn parse_tag_text(raw: &str) -> (String, String) {
    let text = raw.trim();
    for sep in [':', '：'] {
        if let Some((category, name)) = text.split_once(sep) {
            let category = category.trim().trim_start_matches('#').trim().to_string();
            let name = name.trim().to_string();
            if !name.is_empty() {
                return (category, name);
            }
        }
    }
    (String::new(), text.to_string())
}

/// 规范化标签输入：支持「分类:值」简写，过滤空值；长度上限只作安全兜底，
/// 不截断 AI 按系统提示词生成的详细描述。
pub fn normalize_tag_input(input: &TagInput) -> Option<(String, String, String)> {
    let (parsed_category, parsed_name) = parse_tag_text(&input.name);
    let explicit = input.category.as_deref().unwrap_or("").trim();
    let category = if explicit.is_empty() {
        parsed_category
    } else {
        explicit.to_string()
    };
    let name = parsed_name
        .trim()
        .trim_start_matches('#')
        .trim()
        .to_string();
    if name.is_empty() {
        return None;
    }
    let category = category.chars().take(64).collect::<String>();
    let name = name.chars().take(200).collect::<String>();
    let color = input
        .color
        .as_deref()
        .unwrap_or("")
        .chars()
        .take(24)
        .collect::<String>();
    Some((category, name, color))
}

/// 确保标签存在并返回 id；同名同分类复用已有记录。
pub fn ensure_tag(conn: &Connection, category: &str, name: &str, color: &str) -> Result<i64> {
    conn.execute(
        "INSERT OR IGNORE INTO tags(category, name, color, created_at) VALUES (?1, ?2, ?3, ?4)",
        params![category, name, color, now()],
    )?;
    Ok(conn.query_row(
        "SELECT id FROM tags WHERE category = ?1 AND name = ?2",
        params![category, name],
        |row| row.get(0),
    )?)
}

/// 批量给包设置标签。
/// mode: `append`（追加）、`replace`（清空后重设）、`replace_ai`（只清 AI 标签后追加）。
pub fn apply_tags(
    conn: &Connection,
    package_ids: &[i64],
    inputs: &[TagInput],
    source: &str,
    mode: &str,
) -> Result<usize> {
    let mut normalized: Vec<(String, String, String)> = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for input in inputs {
        if let Some(triple) = normalize_tag_input(input) {
            if seen.insert((triple.0.clone(), triple.1.clone())) {
                normalized.push(triple);
            }
        }
    }
    let mut added = 0usize;
    for package_id in package_ids {
        match mode {
            "replace" => {
                conn.execute(
                    "DELETE FROM package_tags WHERE package_id = ?1",
                    params![package_id],
                )?;
            }
            "replace_ai" => {
                conn.execute(
                    "DELETE FROM package_tags WHERE package_id = ?1 AND source = 'ai'",
                    params![package_id],
                )?;
            }
            "replace_detector" => {
                conn.execute(
                    "DELETE FROM package_tags WHERE package_id = ?1 AND source = 'detector'",
                    params![package_id],
                )?;
            }
            _ => {}
        }
        for (category, name, color) in &normalized {
            let tag_id = ensure_tag(conn, category, name, color)?;
            added += conn.execute(
                "INSERT OR IGNORE INTO package_tags(package_id, tag_id, source, created_at)
                 VALUES (?1, ?2, ?3, ?4)",
                params![package_id, tag_id, source, now()],
            )?;
        }
    }
    Ok(added)
}

pub fn remove_tags(conn: &Connection, package_ids: &[i64], inputs: &[TagInput]) -> Result<usize> {
    let mut removed = 0usize;
    for input in inputs {
        let Some((category, name, _)) = normalize_tag_input(input) else {
            continue;
        };
        for package_id in package_ids {
            removed += conn.execute(
                "DELETE FROM package_tags WHERE package_id = ?1 AND tag_id IN
                 (SELECT id FROM tags WHERE category = ?2 AND name = ?3)",
                params![package_id, category, name],
            )?;
        }
    }
    Ok(removed)
}

pub fn package_tags(conn: &Connection, package_id: i64) -> Result<Vec<PackageTag>> {
    let mut stmt = conn.prepare(
        "SELECT t.id, t.category, t.name, t.color, pt.source
         FROM package_tags pt JOIN tags t ON t.id = pt.tag_id
         WHERE pt.package_id = ?1
         ORDER BY t.category, t.name",
    )?;
    let rows = stmt.query_map(params![package_id], |row| {
        Ok(PackageTag {
            id: row.get(0)?,
            category: row.get(1)?,
            name: row.get(2)?,
            color: row.get(3)?,
            source: row.get(4)?,
        })
    })?;
    Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
}

/// 一次性为列表结果填充标签，避免逐行 N+1 查询。
pub fn attach_tags(conn: &Connection, items: &mut [PackageSummary]) -> Result<()> {
    if items.is_empty() {
        return Ok(());
    }
    let ids: Vec<i64> = items.iter().map(|item| item.id).collect();
    let mut by_package: HashMap<i64, Vec<PackageTag>> = HashMap::new();
    for chunk in ids.chunks(400) {
        let placeholders = std::iter::repeat("?")
            .take(chunk.len())
            .collect::<Vec<_>>()
            .join(",");
        let sql = format!(
            "SELECT pt.package_id, t.id, t.category, t.name, t.color, pt.source
             FROM package_tags pt JOIN tags t ON t.id = pt.tag_id
             WHERE pt.package_id IN ({placeholders})
             ORDER BY t.category, t.name"
        );
        let values: Vec<Value> = chunk.iter().map(|id| Value::Integer(*id)).collect();
        let mut stmt = conn.prepare(&sql)?;
        let rows = stmt.query_map(params_from_iter(values.iter()), |row| {
            Ok((
                row.get::<_, i64>(0)?,
                PackageTag {
                    id: row.get(1)?,
                    category: row.get(2)?,
                    name: row.get(3)?,
                    color: row.get(4)?,
                    source: row.get(5)?,
                },
            ))
        })?;
        for row in rows {
            let (package_id, tag) = row?;
            by_package.entry(package_id).or_default().push(tag);
        }
    }
    for item in items.iter_mut() {
        item.tags = by_package.remove(&item.id).unwrap_or_default();
    }
    Ok(())
}

/// 一次性为列表结果填充人物检测属性，避免逐行 N+1 查询。
pub fn attach_person_stats(conn: &Connection, items: &mut [PackageSummary]) -> Result<()> {
    if items.is_empty() {
        return Ok(());
    }
    let ids: Vec<i64> = items.iter().map(|item| item.id).collect();
    let mut by_package: HashMap<i64, PersonStats> = HashMap::new();
    for chunk in ids.chunks(400) {
        let placeholders = std::iter::repeat("?")
            .take(chunk.len())
            .collect::<Vec<_>>()
            .join(",");
        let sql = format!(
            "SELECT package_id, person_count, male_count, female_count, unknown_count, updated_at
             FROM package_person_stats WHERE package_id IN ({placeholders})"
        );
        let values: Vec<Value> = chunk.iter().map(|id| Value::Integer(*id)).collect();
        let mut stmt = conn.prepare(&sql)?;
        let rows = stmt.query_map(params_from_iter(values.iter()), |row| {
            Ok((
                row.get::<_, i64>(0)?,
                PersonStats {
                    person_count: row.get(1)?,
                    male_count: row.get(2)?,
                    female_count: row.get(3)?,
                    unknown_count: row.get(4)?,
                    updated_at: row.get(5)?,
                },
            ))
        })?;
        for row in rows {
            let (package_id, stats) = row?;
            by_package.insert(package_id, stats);
        }
    }
    for item in items.iter_mut() {
        item.person = by_package.remove(&item.id);
    }
    Ok(())
}

pub fn package_person_stats(conn: &Connection, package_id: i64) -> Result<Option<PersonStats>> {
    Ok(conn
        .query_row(
            "SELECT person_count, male_count, female_count, unknown_count, updated_at
             FROM package_person_stats WHERE package_id = ?1",
            params![package_id],
            |row| {
                Ok(PersonStats {
                    person_count: row.get(0)?,
                    male_count: row.get(1)?,
                    female_count: row.get(2)?,
                    unknown_count: row.get(3)?,
                    updated_at: row.get(4)?,
                })
            },
        )
        .optional()?)
}

/// 写入某次人物检测的结果（每次检测覆盖该包上一次的属性）。
pub fn apply_person_stats(
    conn: &Connection,
    package_id: i64,
    counts: &PersonCounts,
) -> Result<()> {
    conn.execute(
        "INSERT INTO package_person_stats
            (package_id, person_count, male_count, female_count, unknown_count, updated_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6)
         ON CONFLICT(package_id) DO UPDATE SET
            person_count = excluded.person_count,
            male_count = excluded.male_count,
            female_count = excluded.female_count,
            unknown_count = excluded.unknown_count,
            updated_at = excluded.updated_at",
        params![
            package_id,
            counts.person_count,
            counts.male_count,
            counts.female_count,
            counts.unknown_count,
            now()
        ],
    )?;
    Ok(())
}

pub fn tag_overview(conn: &Connection, game_id: &str) -> Result<TagOverview> {
    let total_packages: i64 = conn.query_row(
        "SELECT COUNT(*) FROM packages p JOIN library_roots l ON p.root_id = l.id
         WHERE l.game_id = ?1 AND p.status NOT IN ('missing', 'trashed')",
        params![game_id],
        |row| row.get(0),
    )?;
    let tagged_packages: i64 = conn.query_row(
        "SELECT COUNT(DISTINCT pt.package_id) FROM package_tags pt
         JOIN packages p ON p.id = pt.package_id
         JOIN library_roots l ON l.id = p.root_id
         WHERE l.game_id = ?1 AND p.status NOT IN ('missing', 'trashed')",
        params![game_id],
        |row| row.get(0),
    )?;
    let ai_tagged_packages: i64 = conn.query_row(
        "SELECT COUNT(DISTINCT pt.package_id) FROM package_tags pt
         JOIN packages p ON p.id = pt.package_id
         JOIN library_roots l ON l.id = p.root_id
         WHERE l.game_id = ?1 AND pt.source = 'ai' AND p.status NOT IN ('missing', 'trashed')",
        params![game_id],
        |row| row.get(0),
    )?;
    let mut stmt = conn.prepare(
        "SELECT t.id, t.category, t.name, t.color, t.created_at,
            (SELECT COUNT(*) FROM package_tags pt WHERE pt.tag_id = t.id),
            (SELECT COUNT(*) FROM package_tags pt WHERE pt.tag_id = t.id AND pt.source = 'ai')
         FROM tags t ORDER BY t.category, t.name",
    )?;
    let tags = stmt
        .query_map([], |row| {
            Ok(Tag {
                id: row.get(0)?,
                category: row.get(1)?,
                name: row.get(2)?,
                color: row.get(3)?,
                created_at: row.get(4)?,
                package_count: row.get(5)?,
                ai_count: row.get(6)?,
            })
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(TagOverview {
        tags,
        total_packages,
        tagged_packages,
        untagged_packages: (total_packages - tagged_packages).max(0),
        ai_tagged_packages,
    })
}

pub fn create_tag(conn: &Connection, input: &TagInput) -> Result<i64> {
    let (category, name, color) = normalize_tag_input(input).context("标签名称不能为空")?;
    Ok(ensure_tag(conn, &category, &name, &color)?)
}

pub fn update_tag(
    conn: &Connection,
    tag_id: i64,
    category: &str,
    name: &str,
    color: &str,
) -> Result<()> {
    let category = category.trim().chars().take(24).collect::<String>();
    let name = name
        .trim()
        .trim_start_matches('#')
        .chars()
        .take(40)
        .collect::<String>();
    if name.is_empty() {
        anyhow::bail!("标签名称不能为空");
    }
    let conflict: Option<i64> = conn
        .query_row(
            "SELECT id FROM tags WHERE category = ?1 AND name = ?2 AND id <> ?3",
            params![category, name, tag_id],
            |row| row.get(0),
        )
        .optional()?;
    if conflict.is_some() {
        anyhow::bail!("已存在同名同分类的标签");
    }
    conn.execute(
        "UPDATE tags SET category = ?1, name = ?2, color = ?3 WHERE id = ?4",
        params![category, name, color, tag_id],
    )?;
    Ok(())
}

pub fn delete_tag(conn: &Connection, tag_id: i64) -> Result<()> {
    conn.execute("DELETE FROM tags WHERE id = ?1", params![tag_id])?;
    Ok(())
}

/// 按范围挑出待 AI 打标签的包；返回完整上下文快照，避免跨 await 持锁。
pub fn ai_tag_candidates(
    conn: &Connection,
    game_id: &str,
    scope: &str,
    only_untagged: bool,
    skip_detected: bool,
    package_ids: &[i64],
    limit: i64,
) -> Result<Vec<AiTagCandidate>> {
    let mut clauses: Vec<String> = vec![
        "l.game_id = ?1".to_string(),
        // 与资源库「未检测」筛选口径一致：别名副本不展示，失效 / 回收站包不检测。
        "p.status NOT IN ('missing', 'trashed', 'aliased')".to_string(),
    ];
    let mut values: Vec<Value> = vec![Value::Text(game_id.to_string())];
    // 人物外观包的主类型常是 clothing / hair / skin，因此范围同时看包内内容类型。
    match scope {
        "scene" => {
            clauses.push("(p.primary_type = 'scene' OR p.content_types LIKE '%scene%')".to_string())
        }
        "person" => clauses
            .push("(p.primary_type = 'person' OR p.content_types LIKE '%person%')".to_string()),
        "both" => clauses.push(
            "(p.primary_type IN ('scene', 'person') OR p.content_types LIKE '%scene%'
              OR p.content_types LIKE '%person%')"
                .to_string(),
        ),
        // 人物检测范围：在场景/人物之外，额外覆盖服装、头发、皮肤等外观类包，
        // 这些包的预览图通常含人物形象，检测后「未检测」统计才有意义。
        "appearance" => clauses.push(
            "(p.primary_type IN ('scene', 'person', 'clothing', 'hair', 'skin')
              OR p.content_types LIKE '%scene%' OR p.content_types LIKE '%person%'
              OR p.content_types LIKE '%clothing%' OR p.content_types LIKE '%hair%'
              OR p.content_types LIKE '%skin%')"
                .to_string(),
        ),
        _ => {}
    }
    if only_untagged {
        clauses.push(
            "NOT EXISTS (SELECT 1 FROM package_tags pt WHERE pt.package_id = p.id)".to_string(),
        );
    }
    if skip_detected {
        clauses.push(
            "NOT EXISTS (SELECT 1 FROM package_person_stats s WHERE s.package_id = p.id)"
                .to_string(),
        );
    }
    if !package_ids.is_empty() {
        let placeholders = std::iter::repeat("?")
            .take(package_ids.len())
            .collect::<Vec<_>>()
            .join(",");
        clauses.push(format!("p.id IN ({placeholders})"));
        for id in package_ids {
            values.push(Value::Integer(*id));
        }
    }
    values.push(Value::Integer(limit.clamp(1, 100_000)));
    let sql = format!(
        "SELECT p.id, p.title, p.author, p.package_name, p.version, p.description,
                p.primary_type, p.content_types, p.content_summary, p.file_name,
                p.thumb_cache_path, p.thumb_source_kind, p.thumb_source_path,
                p.rel_path, l.path
         FROM packages p JOIN library_roots l ON p.root_id = l.id
         WHERE {} ORDER BY p.id LIMIT ?",
        clauses.join(" AND ")
    );
    let mut stmt = conn.prepare(&sql)?;
    let base: Vec<AiTagCandidate> = stmt
        .query_map(params_from_iter(values.iter()), |row| {
            let rel_path: String = row.get(13)?;
            let root_path: String = row.get(14)?;
            let package_path = PathBuf::from(&root_path)
                .join(&rel_path)
                .to_string_lossy()
                .to_string();
            Ok(AiTagCandidate {
                id: row.get(0)?,
                title: row.get(1)?,
                author: row.get(2)?,
                package_name: row.get(3)?,
                version: row.get(4)?,
                description: row.get(5)?,
                primary_type: row.get(6)?,
                content_types: row.get(7)?,
                content_summary: row.get(8)?,
                file_name: row.get(9)?,
                thumb_path: row.get(10)?,
                thumb_source_kind: row.get(11)?,
                thumb_source_path: row.get(12)?,
                package_path,
                ..Default::default()
            })
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    drop(stmt);

    let mut candidates = Vec::with_capacity(base.len());
    for mut item in base {
        let mut content_stmt = conn.prepare(
            "SELECT item_type, display_name FROM content_items
             WHERE package_id = ?1 ORDER BY item_type, internal_path LIMIT 60",
        )?;
        item.contents = content_stmt
            .query_map(params![item.id], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        let mut tag_stmt = conn.prepare(
            "SELECT t.category, t.name FROM package_tags pt JOIN tags t ON t.id = pt.tag_id
             WHERE pt.package_id = ?1",
        )?;
        item.existing_tags = tag_stmt
            .query_map(params![item.id], |row| {
                let category: String = row.get(0)?;
                let name: String = row.get(1)?;
                Ok(if category.is_empty() {
                    name
                } else {
                    format!("{category}:{name}")
                })
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        candidates.push(item);
    }
    Ok(candidates)
}

/// 轻量统计待处理包数量（不读取内容明细），供 AI 打标签预览使用。
pub fn ai_tag_counts(
    conn: &Connection,
    game_id: &str,
    scope: &str,
    only_untagged: bool,
    skip_detected: bool,
    package_ids: &[i64],
) -> Result<crate::models::AiTagPreview> {
    let mut clauses: Vec<String> = vec![
        "l.game_id = ?1".to_string(),
        "p.status NOT IN ('missing', 'trashed', 'aliased')".to_string(),
    ];
    let mut values: Vec<Value> = vec![Value::Text(game_id.to_string())];
    // 人物外观包的主类型常是 clothing / hair / skin，因此范围同时看包内内容类型。
    match scope {
        "scene" => {
            clauses.push("(p.primary_type = 'scene' OR p.content_types LIKE '%scene%')".to_string())
        }
        "person" => clauses
            .push("(p.primary_type = 'person' OR p.content_types LIKE '%person%')".to_string()),
        "both" => clauses.push(
            "(p.primary_type IN ('scene', 'person') OR p.content_types LIKE '%scene%'
              OR p.content_types LIKE '%person%')"
                .to_string(),
        ),
        // 人物检测范围：在场景/人物之外，额外覆盖服装、头发、皮肤等外观类包，
        // 这些包的预览图通常含人物形象，检测后「未检测」统计才有意义。
        "appearance" => clauses.push(
            "(p.primary_type IN ('scene', 'person', 'clothing', 'hair', 'skin')
              OR p.content_types LIKE '%scene%' OR p.content_types LIKE '%person%'
              OR p.content_types LIKE '%clothing%' OR p.content_types LIKE '%hair%'
              OR p.content_types LIKE '%skin%')"
                .to_string(),
        ),
        _ => {}
    }
    if only_untagged {
        clauses.push(
            "NOT EXISTS (SELECT 1 FROM package_tags pt WHERE pt.package_id = p.id)".to_string(),
        );
    }
    if skip_detected {
        clauses.push(
            "NOT EXISTS (SELECT 1 FROM package_person_stats s WHERE s.package_id = p.id)"
                .to_string(),
        );
    }
    if !package_ids.is_empty() {
        let placeholders = std::iter::repeat("?")
            .take(package_ids.len())
            .collect::<Vec<_>>()
            .join(",");
        clauses.push(format!("p.id IN ({placeholders})"));
        for id in package_ids {
            values.push(Value::Integer(*id));
        }
    }
    let scene_cond = "p.primary_type = 'scene' OR p.content_types LIKE '%scene%'";
    let person_cond = "p.primary_type = 'person' OR p.content_types LIKE '%person%'";
    let sql = format!(
        "SELECT COUNT(*),
            COALESCE(SUM(CASE WHEN {scene_cond} THEN 1 ELSE 0 END), 0),
            COALESCE(SUM(CASE WHEN {person_cond} THEN 1 ELSE 0 END), 0),
            COALESCE(SUM(CASE WHEN NOT ({scene_cond}) AND NOT ({person_cond}) THEN 1 ELSE 0 END), 0)
         FROM packages p JOIN library_roots l ON p.root_id = l.id
         WHERE {}",
        clauses.join(" AND ")
    );
    let (total, scene, person, other): (i64, i64, i64, i64) =
        conn.query_row(&sql, params_from_iter(values.iter()), |row| {
            Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?))
        })?;
    Ok(crate::models::AiTagPreview {
        total,
        scene,
        person,
        other,
    })
}

#[cfg(test)]
mod detail_query_tests {
    use super::*;

    fn temp_db() -> Connection {
        let path = std::env::temp_dir().join(format!("vam-detail-test-{}.db", uuid::Uuid::new_v4()));
        open(&path).unwrap()
    }

    fn insert_pkg(conn: &Connection, key: &str, rel_path: &str, file_name: &str) -> i64 {
        conn.execute(
            "INSERT INTO packages(package_key,root_id,rel_path,file_name,author,package_name,
                version,title,status,first_seen_at,scanned_at)
             VALUES (?1,'root',?2,?3,'Author','Pkg','1','Title','ok','2026-01-01','2026-01-01')",
            params![key, rel_path, file_name],
        )
        .unwrap();
        conn.last_insert_rowid()
    }

    /// 详情路径依赖 packages 与 library_roots 的正确关联，
    /// 这里用真实迁移后的表结构跑一遍，防止列名写错。
    #[test]
    fn detail_path_joins_library_roots() {
        let conn = temp_db();
        conn.execute_batch(
            "INSERT INTO game_installs(id,name,exe_path,root_dir,launch_entry,created_at,updated_at)
             VALUES ('game','VaM','C:/vam.exe','C:/vam','','2026-01-01','2026-01-01');
             INSERT INTO library_roots(id,game_id,path,kind,enabled,created_at)
             VALUES ('root','game','E:/vam/AddonPackages','external',1,'2026-01-01');",
        )
        .unwrap();
        let kept_id = insert_pkg(&conn, "root::Sub/A.1.var", "Sub/A.1.var", "A.1.var");
        let removed_id = insert_pkg(&conn, "root::Other/B.1.var", "Other/B.1.var", "B.1.var");
        record_duplicate_removal(&conn, kept_id, removed_id).unwrap();

        let detail = get_detail(&conn, kept_id).unwrap().expect("detail");
        assert!(
            detail.file_path.replace('\\', "/").ends_with("AddonPackages/Sub/A.1.var"),
            "file_path = {}",
            detail.file_path
        );
        assert_eq!(detail.removed_paths, vec!["Other/B.1.var".to_string()]);
    }
}
