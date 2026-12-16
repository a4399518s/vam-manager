//! 人物库：从 `.vap` 外观预设、场景（`Saves/scene`）与旧版存档（`Saves/Person`）
//! 的 Person atom 中抽取人物实体。人物始终归属到资源包，分组等操作复用包级语义。

use std::collections::hash_map::DefaultHasher;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs::File;
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use anyhow::{Context, Result};
use chrono::Utc;
use rayon::prelude::*;
use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Deserializer, Serialize};
use serde_json::Value;
use tauri::{AppHandle, Emitter, State};
use zip::ZipArchive;

use crate::commands::{package_abs_path, path_to_string};
use crate::scanner;
use crate::state::{AppState, Db};

const MAX_JSON_SIZE: u64 = 100 * 1024 * 1024;
const INDEX_THREADS: usize = 3;
const INDEX_CHUNK: usize = 24;
const MORPH_EPSILON: f64 = 1e-4;

/// 人物索引任务控制：同一时间只允许一个任务。
#[derive(Clone, Default)]
pub struct CharacterControl {
    pub active: Arc<Mutex<Option<Arc<AtomicBool>>>>,
    pub progress: Arc<Mutex<CharacterIndexProgress>>,
}

#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CharacterIndexProgress {
    pub running: bool,
    pub processed: i64,
    pub total: i64,
    pub characters: i64,
    pub failed: i64,
    pub current: String,
}

#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CharacterIndexReport {
    pub cancelled: bool,
    pub processed: i64,
    pub total: i64,
    pub characters: i64,
    pub failed: i64,
    pub duration_ms: i64,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CharacterSummary {
    pub id: i64,
    pub package_id: i64,
    pub display_name: String,
    pub gender: String,
    pub base_character: String,
    pub source_type: String,
    pub atom_id: String,
    pub internal_path: String,
    pub package_file_name: String,
    pub package_title: String,
    pub package_author: String,
    pub package_version: String,
    /// 归属包的依赖总数。
    pub dependency_count: i64,
    /// 归属包缺失的依赖数，大于 0 表示依赖不完整。
    pub missing_dependency_count: i64,
    /// 是否为固定预设（会参与「同步预设」）。
    pub pinned_preset: bool,
    /// 已同步到 VaM 的预设文件名（不含 .vap 后缀），None 表示未同步。
    pub synced_preset: Option<String>,
    /// 所属资源包的首次入库时间。
    pub added_at: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CharacterPage {
    pub total: i64,
    pub page: i64,
    pub page_size: i64,
    pub items: Vec<CharacterSummary>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CharacterRefInfo {
    pub uid: String,
    pub asset_path: String,
    pub category: String,
    pub missing: bool,
    pub resolved_package_id: Option<i64>,
    pub resolved_package_file: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CharacterDetail {
    pub summary: CharacterSummary,
    pub gender_source: String,
    pub morph_count: i64,
    pub morph_nonzero: i64,
    pub clothing: Value,
    pub hair: Value,
    pub preview_internal: String,
    pub refs: Vec<CharacterRefInfo>,
    pub package_path: String,
}

fn err(error: impl std::fmt::Display) -> String {
    error.to_string()
}

fn now() -> String {
    Utc::now().to_rfc3339()
}

// ---------------------------------------------------------------------------
// 解析

#[derive(Deserialize, Default)]
struct Document {
    #[serde(default)]
    storables: Vec<RawStorable>,
    #[serde(default)]
    atoms: Vec<RawAtom>,
}

#[derive(Deserialize, Default)]
struct RawAtom {
    #[serde(default)]
    id: String,
    #[serde(default, rename = "type")]
    atom_type: String,
    #[serde(default)]
    storables: Vec<RawStorable>,
}

#[derive(Deserialize, Default)]
struct RawStorable {
    #[serde(default)]
    id: String,
    #[serde(default, deserialize_with = "de_flex_string")]
    character: String,
    #[serde(default)]
    clothing: Vec<RawItem>,
    #[serde(default)]
    hair: Vec<RawItem>,
    #[serde(default)]
    morphs: Vec<RawMorph>,
}

#[derive(Deserialize, Default)]
struct RawItem {
    #[serde(default, deserialize_with = "de_flex_string")]
    id: String,
    #[serde(default, rename = "internalId", deserialize_with = "de_flex_string")]
    internal_id: String,
    #[serde(default, deserialize_with = "de_flex_bool")]
    enabled: bool,
}

#[derive(Deserialize, Default)]
struct RawMorph {
    #[serde(default, deserialize_with = "de_flex_num")]
    value: f64,
}

fn de_flex_string<'de, D: Deserializer<'de>>(deserializer: D) -> Result<String, D::Error> {
    let value = Value::deserialize(deserializer)?;
    Ok(match value {
        Value::String(text) => text,
        Value::Number(number) => number.to_string(),
        Value::Bool(flag) => flag.to_string(),
        _ => String::new(),
    })
}

fn de_flex_bool<'de, D: Deserializer<'de>>(deserializer: D) -> Result<bool, D::Error> {
    let value = Value::deserialize(deserializer)?;
    Ok(match value {
        Value::Bool(flag) => flag,
        Value::String(text) => text.eq_ignore_ascii_case("true") || text == "1",
        Value::Number(number) => number.as_f64().map(|v| v != 0.0).unwrap_or(false),
        _ => false,
    })
}

fn de_flex_num<'de, D: Deserializer<'de>>(deserializer: D) -> Result<f64, D::Error> {
    let value = Value::deserialize(deserializer)?;
    Ok(match value {
        Value::Number(number) => number.as_f64().unwrap_or(0.0),
        Value::String(text) => text.trim().parse().unwrap_or(0.0),
        _ => 0.0,
    })
}

struct RichItem {
    display: String,
    uid: Option<String>,
    path: Option<String>,
    enabled: bool,
}

#[derive(Serialize)]
struct StoredItem<'a> {
    display: &'a str,
    uid: &'a Option<String>,
    path: &'a Option<String>,
    enabled: bool,
}

struct ParsedRef {
    uid: String,
    asset_path: String,
    category: &'static str,
}

pub(crate) struct ParsedCharacter {
    source_type: &'static str,
    internal_path: String,
    atom_id: String,
    display_name: String,
    gender: &'static str,
    gender_source: String,
    base_character: String,
    morph_count: i64,
    morph_nonzero: i64,
    clothing_json: String,
    hair_json: String,
    preview_internal: String,
    refs: Vec<ParsedRef>,
}

fn parse_json(bytes: &[u8]) -> Result<Document> {
    let bytes = bytes
        .strip_prefix(&[0xEF, 0xBB, 0xBF][..])
        .unwrap_or(bytes);
    match serde_json::from_slice(bytes) {
        Ok(document) => Ok(document),
        Err(first) => {
            let cleaned: Vec<u8> = bytes
                .iter()
                .copied()
                .filter(|byte| *byte >= 0x20 || matches!(*byte, b'\n' | b'\r' | b'\t'))
                .collect();
            serde_json::from_slice(&cleaned)
                .with_context(|| format!("JSON 解析失败（含清洗后重试）: {first}"))
        }
    }
}

fn read_entry(archive: &mut ZipArchive<File>, name: &str) -> Result<Vec<u8>> {
    let mut entry = archive
        .by_name(name)
        .with_context(|| format!("包内缺少条目: {name}"))?;
    if entry.size() > MAX_JSON_SIZE {
        anyhow::bail!("条目过大，跳过: {name} ({} bytes)", entry.size());
    }
    let mut buffer = Vec::with_capacity(entry.size() as usize);
    use std::io::Read;
    entry.read_to_end(&mut buffer)?;
    Ok(buffer)
}

fn collect_rich_items(items: &[RawItem]) -> Vec<RichItem> {
    items
        .iter()
        .map(|item| {
            let (uid, path) = match item.id.split_once(":/") {
                Some((uid, path)) => (Some(uid.to_string()), Some(path.to_string())),
                None => (None, None),
            };
            let display = if !item.internal_id.is_empty() {
                item.internal_id.clone()
            } else if let (Some(uid), Some(path)) = (&uid, &path) {
                format!("{uid}:/{path}")
            } else {
                item.id.clone()
            };
            RichItem {
                display,
                uid,
                path,
                enabled: item.enabled,
            }
        })
        .collect()
}

fn infer_gender(
    character: &str,
    clothing: &[RichItem],
    hair: &[RichItem],
    male_morphs_on_female: bool,
) -> (&'static str, String) {
    let lower = character.to_ascii_lowercase();
    if lower.contains("futa") {
        return ("futa", format!("character = {character:?}"));
    }
    if lower.starts_with("female") {
        return ("female", format!("character = {character:?}"));
    }
    if lower.starts_with("male") {
        return ("male", format!("character = {character:?}"));
    }
    let mut female = 0;
    let mut male = 0;
    for item in clothing.iter().chain(hair.iter()) {
        let Some(path) = &item.path else { continue };
        let path = path.to_ascii_lowercase();
        if path.contains("/female/") {
            female += 1;
        } else if path.contains("/male/") {
            male += 1;
        }
    }
    let suffix = if male_morphs_on_female {
        "，useMaleMorphsOnFemale = true"
    } else {
        ""
    };
    if female > male {
        (
            "female",
            format!("character = {character:?}，服装/头发路径命中 Female ×{female}{suffix}"),
        )
    } else if male > female {
        (
            "male",
            format!("character = {character:?}，服装/头发路径命中 Male ×{male}{suffix}"),
        )
    } else if character.is_empty() {
        ("unknown", "包内无性别信号".to_string())
    } else {
        (
            "unknown",
            format!("character = {character:?}，服装/头发路径无性别信号{suffix}"),
        )
    }
}

fn file_stem(path: &str) -> String {
    Path::new(path)
        .file_stem()
        .map(|value| value.to_string_lossy().to_string())
        .unwrap_or_else(|| path.to_string())
}

const IMAGE_EXTS: [&str; 4] = ["jpg", "jpeg", "png", "webp"];

fn resolve_preview(paths: &HashMap<String, String>, internal_path: &str) -> Option<String> {
    let (dir, file_name) = match internal_path.rsplit_once('/') {
        Some((dir, name)) => (dir, name),
        None => ("", internal_path),
    };
    let stem = Path::new(file_name)
        .file_stem()
        .map(|value| value.to_string_lossy().to_string())
        .unwrap_or_default();
    for extension in IMAGE_EXTS {
        let key = format!("{dir}/{stem}.{extension}").to_ascii_lowercase();
        if let Some(original) = paths.get(&key) {
            return Some(original.clone());
        }
    }
    let mut candidates: Vec<&String> = paths
        .iter()
        .filter(|(key, _)| {
            let Some((key_dir, file)) = key.rsplit_once('/') else {
                return false;
            };
            key_dir.eq_ignore_ascii_case(dir)
                && IMAGE_EXTS
                    .iter()
                    .any(|ext| file.ends_with(&format!(".{ext}")))
                && ["preview", "thumb", "cover"]
                    .iter()
                    .any(|word| file.contains(word))
        })
        .map(|(_, original)| original)
        .collect();
    candidates.sort();
    candidates.first().map(|value| (*value).clone())
}

fn geometry_of(storables: &[RawStorable]) -> Option<&RawStorable> {
    storables.iter().find(|storable| storable.id == "geometry")
}

fn build_character(
    source_type: &'static str,
    internal_path: &str,
    atom_id: String,
    display_name: String,
    geometry: &RawStorable,
    extra_refs: &[ParsedRef],
    preview: Option<String>,
) -> ParsedCharacter {
    let clothing = collect_rich_items(&geometry.clothing);
    let hair = collect_rich_items(&geometry.hair);
    let male_morphs_on_female = {
        // RawStorable 未保留该字段时按 false 处理，此处仅作为提示信号。
        false
    };
    let (gender, gender_source) =
        infer_gender(&geometry.character, &clothing, &hair, male_morphs_on_female);
    let morph_nonzero = geometry
        .morphs
        .iter()
        .filter(|morph| morph.value.abs() > MORPH_EPSILON)
        .count() as i64;

    let mut refs: BTreeMap<(String, &'static str), String> = BTreeMap::new();
    for (category, items) in [("clothing", &clothing), ("hair", &hair)] {
        for item in items {
            if let Some(uid) = &item.uid {
                refs.entry((uid.clone(), category))
                    .or_insert_with(|| item.path.clone().unwrap_or_default());
            }
        }
    }
    for extra in extra_refs {
        refs.entry((extra.uid.clone(), extra.category))
            .or_insert_with(|| extra.asset_path.clone());
    }

    let clothing_json = serde_json::to_string(
        &clothing
            .iter()
            .map(|item| StoredItem {
                display: &item.display,
                uid: &item.uid,
                path: &item.path,
                enabled: item.enabled,
            })
            .collect::<Vec<_>>(),
    )
    .unwrap_or_else(|_| "[]".to_string());
    let hair_json = serde_json::to_string(
        &hair
            .iter()
            .map(|item| StoredItem {
                display: &item.display,
                uid: &item.uid,
                path: &item.path,
                enabled: item.enabled,
            })
            .collect::<Vec<_>>(),
    )
    .unwrap_or_else(|_| "[]".to_string());

    ParsedCharacter {
        source_type,
        internal_path: internal_path.to_string(),
        atom_id,
        display_name,
        gender,
        gender_source,
        base_character: geometry.character.clone(),
        morph_count: geometry.morphs.len() as i64,
        morph_nonzero,
        clothing_json,
        hair_json,
        preview_internal: preview.unwrap_or_default(),
        refs: refs
            .into_iter()
            .map(|((uid, category), asset_path)| ParsedRef {
                uid,
                asset_path,
                category,
            })
            .collect(),
    }
}

fn is_vap(key: &str) -> bool {
    key.starts_with("custom/atom/person/appearance/") && key.ends_with(".vap")
}

fn is_scene(key: &str) -> bool {
    key.starts_with("saves/scene/") && key.ends_with(".json")
}

fn is_legacy(key: &str) -> bool {
    (key.starts_with("saves/person/appearance/") || key.starts_with("saves/person/full/"))
        && key.ends_with(".json")
}

fn parse_package(zip_path: &Path) -> Result<Vec<ParsedCharacter>> {
    let file = File::open(zip_path)
        .with_context(|| format!("无法打开包: {}", zip_path.display()))?;
    let mut archive = ZipArchive::new(file)?;
    let mut paths: HashMap<String, String> = HashMap::new();
    for index in 0..archive.len() {
        let entry = archive.by_index(index)?;
        paths.insert(entry.name().to_ascii_lowercase(), entry.name().to_string());
    }
    parse_archive(&mut archive, &paths)
}

/// 解析已经打开的包；联合索引复用同一份 zip 句柄与路径映射。
pub(crate) fn parse_archive(
    archive: &mut ZipArchive<File>,
    paths: &HashMap<String, String>,
) -> Result<Vec<ParsedCharacter>> {
    let mut targets: Vec<(String, &'static str)> = paths
        .keys()
        .filter_map(|key| {
            if is_vap(key) {
                Some((key.clone(), "vap"))
            } else if is_scene(key) {
                Some((key.clone(), "scene"))
            } else if is_legacy(key) {
                Some((key.clone(), "legacy"))
            } else {
                None
            }
        })
        .collect();
    targets.sort();

    let meta_refs = read_meta_refs(archive, paths);
    let mut characters = Vec::new();
    for (key, kind) in targets {
        let internal_path = paths[&key].clone();
        let Ok(bytes) = read_entry(archive, &internal_path) else {
            continue;
        };
        let Ok(document) = parse_json(&bytes) else {
            continue;
        };
        let preview = resolve_preview(paths, &internal_path);
        let stem = file_stem(&internal_path);
        match kind {
            "vap" => {
                if let Some(geometry) = geometry_of(&document.storables) {
                    characters.push(build_character(
                        "vap",
                        &internal_path,
                        String::new(),
                        stem,
                        geometry,
                        &meta_refs,
                        preview,
                    ));
                }
            }
            _ => {
                let persons: Vec<&RawAtom> = document
                    .atoms
                    .iter()
                    .filter(|atom| atom.atom_type == "Person")
                    .collect();
                let multiple = persons.len() > 1;
                for (index, atom) in persons.iter().enumerate() {
                    let Some(geometry) = geometry_of(&atom.storables) else {
                        continue;
                    };
                    let atom_id = if atom.id.is_empty() {
                        format!("Person{index}")
                    } else {
                        atom.id.clone()
                    };
                    let display_name = if multiple {
                        format!("{stem} · {atom_id}")
                    } else {
                        stem.clone()
                    };
                    characters.push(build_character(
                        kind,
                        &internal_path,
                        atom_id,
                        display_name,
                        geometry,
                        &[],
                        preview.clone(),
                    ));
                }
            }
        }
    }
    Ok(characters)
}

fn read_meta_refs(
    archive: &mut ZipArchive<File>,
    paths: &HashMap<String, String>,
) -> Vec<ParsedRef> {
    let Some(meta_path) = paths.get("meta.json") else {
        return Vec::new();
    };
    let Ok(bytes) = read_entry(archive, meta_path) else {
        return Vec::new();
    };
    let Ok(value) = serde_json::from_slice::<Value>(&bytes) else {
        return Vec::new();
    };
    value
        .get("dependencies")
        .and_then(Value::as_object)
        .map(|dependencies| {
            dependencies
                .keys()
                .map(|uid| ParsedRef {
                    uid: uid.clone(),
                    asset_path: String::new(),
                    category: "meta",
                })
                .collect()
        })
        .unwrap_or_default()
}

// ---------------------------------------------------------------------------
// 入库

pub(crate) fn load_uid_map(conn: &Connection, game_id: &str) -> Result<HashMap<String, i64>> {
    let mut stmt =
        conn.prepare("SELECT id, author, package_name FROM packages WHERE root_id IN (SELECT id FROM library_roots WHERE game_id = ?1) AND status = 'ok' ORDER BY id")?;
    let rows = stmt.query_map(params![game_id], |row| {
        Ok((
            row.get::<_, i64>(0)?,
            row.get::<_, String>(1)?,
            row.get::<_, String>(2)?,
        ))
    })?;
    let mut map = HashMap::new();
    for row in rows {
        let (id, author, name) = row?;
        if author.is_empty() || name.is_empty() {
            continue;
        }
        map.entry(format!("{author}.{name}").to_ascii_lowercase())
            .or_insert(id);
    }
    Ok(map)
}

fn resolve_uid(uid: &str, map: &HashMap<String, i64>) -> Option<i64> {
    let reference = uid.split(":/").next().unwrap_or(uid);
    for (position, _) in reference.match_indices('.').rev() {
        if let Some(id) = map.get(&reference[..position].to_ascii_lowercase()) {
            return Some(*id);
        }
    }
    None
}

pub(crate) fn write_package(
    conn: &mut Connection,
    package_id: i64,
    parsed: &[ParsedCharacter],
    uid_map: &HashMap<String, i64>,
) -> Result<()> {
    let tx = conn.transaction()?;
    // 重新解析包时保留已有的「固定预设 / 同步状态」，避免 ID 变化导致丢失。
    let previous: HashMap<(String, String), (i64, Option<String>)> = {
        let mut stmt = tx.prepare(
            "SELECT atom_id, internal_path, pinned_preset, synced_preset
             FROM characters WHERE package_id = ?1",
        )?;
        let rows = stmt.query_map(params![package_id], |row| {
            Ok((
                (row.get::<_, String>(0)?, row.get::<_, String>(1)?),
                (row.get::<_, i64>(2)?, row.get::<_, Option<String>>(3)?),
            ))
        })?;
        rows.collect::<rusqlite::Result<HashMap<_, _>>>()?
    };
    tx.execute(
        "DELETE FROM characters WHERE package_id = ?1",
        params![package_id],
    )?;
    let stamp = now();
    for character in parsed {
        let (pinned, synced) = previous
            .get(&(character.atom_id.clone(), character.internal_path.clone()))
            .cloned()
            .unwrap_or((0, None));
        tx.execute(
            "INSERT INTO characters(
                package_id, internal_path, source_type, atom_id, display_name, gender,
                gender_source, base_character, morph_count, morph_nonzero, clothing_json,
                hair_json, preview_internal, created_at, updated_at, pinned_preset, synced_preset
             ) VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15,?16,?17)",
            params![
                package_id,
                character.internal_path,
                character.source_type,
                character.atom_id,
                character.display_name,
                character.gender,
                character.gender_source,
                character.base_character,
                character.morph_count,
                character.morph_nonzero,
                character.clothing_json,
                character.hair_json,
                character.preview_internal,
                stamp,
                stamp,
                pinned,
                synced,
            ],
        )?;
        let character_id = tx.last_insert_rowid();
        for reference in &character.refs {
            // "SELF:/..." 表示引用当前包内部资源，不是外部依赖。
            let resolved = if reference.uid.eq_ignore_ascii_case("SELF") {
                Some(package_id)
            } else {
                resolve_uid(&reference.uid, uid_map)
            };
            tx.execute(
                "INSERT INTO character_refs(character_id, uid, asset_path, category, resolved_package_id, missing)
                 VALUES (?1,?2,?3,?4,?5,?6)",
                params![
                    character_id,
                    reference.uid,
                    reference.asset_path,
                    reference.category,
                    resolved,
                    i64::from(resolved.is_none()),
                ],
            )?;
        }
    }
    tx.execute(
        "INSERT OR REPLACE INTO character_index_state(package_id, indexed_at, character_count)
         VALUES (?1, ?2, ?3)",
        params![package_id, stamp, parsed.len() as i64],
    )?;
    tx.commit()?;
    Ok(())
}

pub(crate) fn mark_failed(conn: &mut Connection, package_id: i64) -> Result<()> {
    let tx = conn.transaction()?;
    tx.execute(
        "DELETE FROM characters WHERE package_id = ?1",
        params![package_id],
    )?;
    tx.execute(
        "INSERT OR REPLACE INTO character_index_state(package_id, indexed_at, character_count)
         VALUES (?1, ?2, -1)",
        params![package_id, now()],
    )?;
    tx.commit()?;
    Ok(())
}

struct PackageLocation {
    zip_path: PathBuf,
    game_id: String,
}

fn package_location(conn: &Connection, package_id: i64) -> Result<PackageLocation> {
    let (root, rel, game_id, status) = conn
        .query_row(
            "SELECT l.path, p.rel_path, l.game_id, p.status
             FROM packages p JOIN library_roots l ON p.root_id = l.id WHERE p.id = ?1",
            params![package_id],
            |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                    row.get::<_, String>(3)?,
                ))
            },
        )
        .optional()?
        .context("包不存在")?;
    if status != "ok" {
        anyhow::bail!("包当前不可用（状态 {status}）");
    }
    Ok(PackageLocation {
        zip_path: package_abs_path(&root, &rel),
        game_id,
    })
}

/// 解析并按需写入单个包；解析阶段不持有数据库锁。
fn index_package(state: &AppState, package_id: i64) -> Result<Vec<CharacterSummary>, String> {
    let location = {
        let conn = state.db.lock();
        package_location(&conn, package_id).map_err(err)?
    };
    let parsed = match parse_package(&location.zip_path) {
        Ok(parsed) => parsed,
        Err(error) => {
            {
                let mut conn = state.db.lock();
                let _ = mark_failed(&mut conn, package_id);
            }
            return Err(err(error));
        }
    };
    {
        let mut conn = state.db.lock();
        let uid_map = load_uid_map(&conn, &location.game_id).map_err(err)?;
        write_package(&mut conn, package_id, &parsed, &uid_map).map_err(err)?;
    }
    let conn = state.db.lock();
    query_characters_for_package(&conn, package_id).map_err(err)
}

// ---------------------------------------------------------------------------
// 查询

fn summary_from_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<CharacterSummary> {
    Ok(CharacterSummary {
        id: row.get(0)?,
        package_id: row.get(1)?,
        display_name: row.get(2)?,
        gender: row.get(3)?,
        base_character: row.get(4)?,
        source_type: row.get(5)?,
        atom_id: row.get(6)?,
        internal_path: row.get(7)?,
        package_file_name: row.get(8)?,
        package_title: row.get(9)?,
        package_author: row.get(10)?,
        package_version: row.get(11)?,
        dependency_count: row.get(12)?,
        missing_dependency_count: row.get(13)?,
        pinned_preset: row.get::<_, i64>(14)? != 0,
        synced_preset: row.get(15)?,
        added_at: row.get(16)?,
    })
}

const SUMMARY_SELECT: &str = "SELECT c.id, c.package_id, c.display_name, c.gender, c.base_character,
        c.source_type, c.atom_id, c.internal_path,
        p.file_name, p.title, p.author, p.version,
        (SELECT COUNT(*) FROM package_dependencies d WHERE d.package_id = p.id),
        (SELECT COUNT(*) FROM package_dependencies d WHERE d.package_id = p.id AND d.missing = 1),
        c.pinned_preset, c.synced_preset, p.first_seen_at
     FROM characters c JOIN packages p ON p.id = c.package_id";

fn query_characters_for_package(conn: &Connection, package_id: i64) -> Result<Vec<CharacterSummary>> {
    let mut stmt = conn.prepare(&format!(
        "{SUMMARY_SELECT} WHERE c.package_id = ?1 ORDER BY c.internal_path, c.atom_id"
    ))?;
    let rows = stmt.query_map(params![package_id], summary_from_row)?;
    Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
}

#[tauri::command(async)]
pub fn characters_list(
    state: State<'_, AppState>,
    game_id: String,
    page: Option<i64>,
    page_size: Option<i64>,
    search: Option<String>,
    gender: Option<String>,
    package_id: Option<i64>,
    source_type: Option<String>,
    group_id: Option<String>,
    dep_state: Option<String>,
    pin_state: Option<String>,
    sort: Option<String>,
) -> Result<CharacterPage, String> {
    let conn = state.db.lock();
    let page = page.unwrap_or(1).max(1);
    let page_size = page_size.unwrap_or(60).clamp(1, 200);
    let search = search.unwrap_or_default().trim().to_string();

    let mut where_sql = String::from(
        " WHERE p.root_id IN (SELECT id FROM library_roots WHERE game_id = ?1) AND p.status = 'ok'",
    );
    let mut values: Vec<Box<dyn rusqlite::ToSql>> = vec![Box::new(game_id.clone())];
    if !search.is_empty() {
        where_sql.push_str(
            " AND (c.display_name LIKE ?2 OR p.file_name LIKE ?2 OR p.title LIKE ?2 OR p.author LIKE ?2)",
        );
        values.push(Box::new(format!("%{search}%")));
    }
    if let Some(gender) = gender.filter(|value| !value.is_empty() && value != "all") {
        values.push(Box::new(gender));
        where_sql.push_str(&format!(" AND c.gender = ?{}", values.len()));
    }
    if let Some(package_id) = package_id {
        values.push(Box::new(package_id));
        where_sql.push_str(&format!(" AND c.package_id = ?{}", values.len()));
    }
    if let Some(source_type) =
        source_type.filter(|value| !value.is_empty() && value != "all")
    {
        values.push(Box::new(source_type));
        where_sql.push_str(&format!(" AND c.source_type = ?{}", values.len()));
    }
    // 依赖是否完整：与资源库的 dep_state 语义一致。
    match dep_state.as_deref() {
        Some("missing") => where_sql.push_str(
            " AND EXISTS (SELECT 1 FROM package_dependencies d
                WHERE d.package_id = p.id AND d.missing = 1)",
        ),
        Some("complete") => where_sql.push_str(
            " AND NOT EXISTS (SELECT 1 FROM package_dependencies d
                WHERE d.package_id = p.id AND d.missing = 1)",
        ),
        _ => {}
    }
    // 是否固定预设。
    match pin_state.as_deref() {
        Some("pinned") => where_sql.push_str(" AND c.pinned_preset = 1"),
        Some("unpinned") => where_sql.push_str(" AND c.pinned_preset = 0"),
        _ => {}
    }
    if let Some(group_id) = group_id.filter(|value| !value.is_empty()) {
        // 只筛选该分组的直属包，不含子分组；与资源库 query_packages 的组过滤语义一致。
        let belongs: i64 = conn
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM package_groups WHERE id = ?1 AND game_id = ?2)",
                params![group_id, game_id],
                |row| row.get(0),
            )
            .map_err(err)?;
        if belongs != 0 {
            values.push(Box::new(group_id));
            where_sql.push_str(&format!(
                " AND EXISTS (SELECT 1 FROM package_group_items gi
                   WHERE gi.package_id = p.id AND gi.group_id = ?{})",
                values.len()
            ));
        }
    }

    let params_ref: Vec<&dyn rusqlite::ToSql> =
        values.iter().map(|value| value.as_ref()).collect();
    let total: i64 = conn
        .query_row(
            &format!(
                "SELECT COUNT(*) FROM characters c JOIN packages p ON p.id = c.package_id{where_sql}"
            ),
            params_ref.as_slice(),
            |row| row.get(0),
        )
        .map_err(err)?;

    let limit_index = values.len() + 1;
    let offset_index = values.len() + 2;
    values.push(Box::new(page_size));
    values.push(Box::new((page - 1) * page_size));
    let params_ref: Vec<&dyn rusqlite::ToSql> =
        values.iter().map(|value| value.as_ref()).collect();
    // 入库时间取所属资源包的 first_seen_at：重建索引不会重置，语义与资源库一致。
    let order = match sort.as_deref() {
        Some("added") => "p.first_seen_at DESC, c.id DESC",
        _ => "p.file_name COLLATE NOCASE, c.internal_path, c.atom_id",
    };
    let mut stmt = conn
        .prepare(&format!(
            "{SUMMARY_SELECT}{where_sql}
             ORDER BY {order}
             LIMIT ?{limit_index} OFFSET ?{offset_index}"
        ))
        .map_err(err)?;
    let items = stmt
        .query_map(params_ref.as_slice(), summary_from_row)
        .map_err(err)?
        .collect::<rusqlite::Result<Vec<_>>>()
        .map_err(err)?;
    Ok(CharacterPage {
        total,
        page,
        page_size,
        items,
    })
}

/// 人物详情查询：前 17 列必须与 SUMMARY_SELECT / summary_from_row 完全一致。
const DETAIL_SELECT: &str = "SELECT c.id, c.package_id, c.display_name, c.gender, c.base_character,
        c.source_type, c.atom_id, c.internal_path,
        p.file_name, p.title, p.author, p.version,
        (SELECT COUNT(*) FROM package_dependencies d WHERE d.package_id = p.id),
        (SELECT COUNT(*) FROM package_dependencies d WHERE d.package_id = p.id AND d.missing = 1),
        c.pinned_preset, c.synced_preset, p.first_seen_at,
        c.gender_source, c.morph_count, c.morph_nonzero, c.clothing_json,
        c.hair_json, c.preview_internal, l.path || '\\' || p.rel_path
     FROM characters c
     JOIN packages p ON p.id = c.package_id
     JOIN library_roots l ON l.id = p.root_id
     WHERE c.id = ?1";

#[tauri::command(async)]
pub fn character_detail(
    state: State<'_, AppState>,
    character_id: i64,
) -> Result<CharacterDetail, String> {
    let conn = state.db.lock();
    let mut stmt = conn.prepare(DETAIL_SELECT).map_err(err)?;
    let detail = stmt
        .query_row(params![character_id], |row| {
            let summary = summary_from_row(row)?;
            Ok((
                summary,
                row.get::<_, String>(17)?,
                row.get::<_, i64>(18)?,
                row.get::<_, i64>(19)?,
                row.get::<_, String>(20)?,
                row.get::<_, String>(21)?,
                row.get::<_, String>(22)?,
                row.get::<_, String>(23)?,
            ))
        })
        .optional()
        .map_err(err)?
        .ok_or_else(|| "人物不存在".to_string())?;

    let mut refs_stmt = conn
        .prepare(
            "SELECT r.uid, r.asset_path, r.category, r.missing, r.resolved_package_id,
                    COALESCE(p.file_name, '')
             FROM character_refs r LEFT JOIN packages p ON p.id = r.resolved_package_id
             WHERE r.character_id = ?1
             ORDER BY r.category, r.uid COLLATE NOCASE",
        )
        .map_err(err)?;
    let refs = refs_stmt
        .query_map(params![character_id], |row| {
            Ok(CharacterRefInfo {
                uid: row.get(0)?,
                asset_path: row.get(1)?,
                category: row.get(2)?,
                missing: row.get::<_, i64>(3)? != 0,
                resolved_package_id: row.get(4)?,
                resolved_package_file: row.get(5)?,
            })
        })
        .map_err(err)?
        .collect::<rusqlite::Result<Vec<_>>>()
        .map_err(err)?;

    Ok(CharacterDetail {
        summary: detail.0,
        gender_source: detail.1,
        morph_count: detail.2,
        morph_nonzero: detail.3,
        clothing: serde_json::from_str(&detail.4).unwrap_or(Value::Array(Vec::new())),
        hair: serde_json::from_str(&detail.5).unwrap_or(Value::Array(Vec::new())),
        preview_internal: detail.6,
        refs,
        package_path: detail.7,
    })
}

#[tauri::command(async)]
pub fn characters_for_package(
    state: State<'_, AppState>,
    package_id: i64,
    refresh: Option<bool>,
) -> Result<Vec<CharacterSummary>, String> {
    characters_for_package_impl(state.inner(), package_id, refresh.unwrap_or(false))
}

fn characters_for_package_impl(
    state: &AppState,
    package_id: i64,
    refresh: bool,
) -> Result<Vec<CharacterSummary>, String> {
    if !refresh {
        let conn = state.db.lock();
        let state_row: Option<i64> = conn
            .query_row(
                "SELECT character_count FROM character_index_state WHERE package_id = ?1",
                params![package_id],
                |row| row.get(0),
            )
            .optional()
            .map_err(err)?;
        if state_row.map(|count| count >= 0).unwrap_or(false) {
            return query_characters_for_package(&conn, package_id).map_err(err);
        }
    }
    index_package(state, package_id)
}

#[tauri::command(async)]
pub fn ensure_package_characters(
    state: State<'_, AppState>,
    package_id: i64,
) -> Result<Vec<CharacterSummary>, String> {
    characters_for_package_impl(state.inner(), package_id, false)
}

#[tauri::command(async)]
pub fn ensure_character_thumbnail(
    state: State<'_, AppState>,
    character_id: i64,
) -> Result<Option<String>, String> {
    ensure_character_thumbnail_impl(state.inner(), character_id)
}

/// 人物缩略图按需生成；导出命令复用同一链路。
pub(crate) fn ensure_character_thumbnail_impl(
    state: &AppState,
    character_id: i64,
) -> Result<Option<String>, String> {
    let (package_id, preview_internal, mtime) = {
        let conn = state.db.lock();
        conn.query_row(
            "SELECT c.package_id, c.preview_internal, p.mtime
             FROM characters c JOIN packages p ON p.id = c.package_id WHERE c.id = ?1",
            params![character_id],
            |row| {
                Ok((
                    row.get::<_, i64>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, i64>(2)?,
                ))
            },
        )
        .optional()
        .map_err(err)?
        .ok_or_else(|| "人物不存在".to_string())?
    };
    if preview_internal.is_empty() {
        return crate::commands::ensure_package_thumbnail(state, package_id);
    }
    let mut hasher = DefaultHasher::new();
    (package_id, &preview_internal, mtime).hash(&mut hasher);
    let file_name = format!("{package_id}-{:016x}.jpg", hasher.finish());
    let dir = state.dirs.cache_path().join("characters");
    std::fs::create_dir_all(&dir).map_err(err)?;
    let dest = dir.join(file_name);
    if dest.is_file() && scanner::is_normalized_thumbnail(&dest) {
        return Ok(Some(path_to_string(&dest)));
    }
    let (zip_path, _game_id) = {
        let conn = state.db.lock();
        let location = package_location(&conn, package_id).map_err(err)?;
        (location.zip_path, location.game_id)
    };
    scanner::extract_thumbnail(&zip_path, &dest, "zip", &preview_internal).map_err(err)?;
    Ok(Some(path_to_string(&dest)))
}

// ---------------------------------------------------------------------------
// 索引任务

struct IndexCandidate {
    package_id: i64,
    zip_path: PathBuf,
}

fn load_candidates(
    conn: &Connection,
    game_id: &str,
    package_ids: Option<&[i64]>,
) -> Result<Vec<IndexCandidate>> {
    let mut sql = String::from(
        "SELECT p.id, l.path, p.rel_path,
                MIN(CASE WHEN lower(ci.internal_path) LIKE 'custom/atom/person/appearance/%.vap'
                         THEN 0 ELSE 1 END) AS priority
         FROM packages p
         JOIN library_roots l ON l.id = p.root_id
         JOIN content_items ci ON ci.package_id = p.id
         WHERE l.game_id = ?1 AND p.status = 'ok'
           AND (lower(ci.internal_path) LIKE 'custom/atom/person/appearance/%.vap'
             OR lower(ci.internal_path) LIKE 'saves/scene/%.json'
             OR lower(ci.internal_path) LIKE 'saves/person/appearance/%.json'
             OR lower(ci.internal_path) LIKE 'saves/person/full/%.json')",
    );
    if package_ids.is_some() {
        sql.push_str(" AND p.id IN (SELECT value FROM json_each(?2))");
    }
    sql.push_str(" GROUP BY p.id ORDER BY priority, p.id");
    let mut stmt = conn.prepare(&sql)?;
    let rows = if let Some(ids) = package_ids {
        let payload = serde_json::to_string(ids)?;
        stmt.query_map(params![game_id, payload], |row| {
            Ok((
                row.get::<_, i64>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
            ))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?
    } else {
        stmt.query_map(params![game_id], |row| {
            Ok((
                row.get::<_, i64>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
            ))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?
    };
    Ok(rows
        .into_iter()
        .map(|(package_id, root, rel)| IndexCandidate {
            package_id,
            zip_path: package_abs_path(&root, &rel),
        })
        .collect())
}

fn set_progress(control: &CharacterControl, progress: CharacterIndexProgress) {
    if let Ok(mut guard) = control.progress.lock() {
        *guard = progress;
    }
}

fn snapshot(control: &CharacterControl) -> CharacterIndexProgress {
    control.progress.lock().map(|guard| guard.clone()).unwrap_or_default()
}

fn run_index(
    app: AppHandle,
    db: Db,
    control: CharacterControl,
    game_id: String,
    package_ids: Option<Vec<i64>>,
    cancel: Arc<AtomicBool>,
) {
    let started = std::time::Instant::now();
    let full_run = package_ids.is_none();
    let candidates = {
        let conn = db.lock();
        match load_candidates(&conn, &game_id, package_ids.as_deref()) {
            Ok(list) => list,
            Err(error) => {
                eprintln!("character index: load candidates failed: {error}");
                Vec::new()
            }
        }
    };
    let total = candidates.len() as i64;
    let mut progress = CharacterIndexProgress {
        running: true,
        processed: 0,
        total,
        characters: 0,
        failed: 0,
        current: String::new(),
    };
    set_progress(&control, progress.clone());
    let _ = app.emit("character-index-progress", progress.clone());

    let uid_map = {
        let conn = db.lock();
        load_uid_map(&conn, &game_id).unwrap_or_default()
    };
    let mut indexed_ids: Vec<i64> = Vec::with_capacity(candidates.len());
    let pool = rayon::ThreadPoolBuilder::new()
        .num_threads(INDEX_THREADS)
        .build();

    'outer: for chunk in candidates.chunks(INDEX_CHUNK) {
        let parsed: Vec<(i64, Result<Vec<ParsedCharacter>>)> = match &pool {
            Ok(pool) => pool.install(|| {
                chunk
                    .par_iter()
                    .map(|candidate| {
                        (candidate.package_id, parse_package(&candidate.zip_path))
                    })
                    .collect()
            }),
            Err(_) => chunk
                .iter()
                .map(|candidate| {
                    (candidate.package_id, parse_package(&candidate.zip_path))
                })
                .collect(),
        };

        {
            let mut conn = db.lock();
            for (package_id, result) in parsed {
                if cancel.load(Ordering::SeqCst) {
                    break 'outer;
                }
                match result {
                    Ok(characters) => {
                        let count = characters.len() as i64;
                        if let Err(error) = write_package(&mut conn, package_id, &characters, &uid_map)
                        {
                            progress.failed += 1;
                            eprintln!("character index: write package {package_id} failed: {error}");
                        } else {
                            progress.characters += count;
                        }
                        indexed_ids.push(package_id);
                    }
                    Err(_) => {
                        progress.failed += 1;
                        if let Err(error) = mark_failed(&mut conn, package_id) {
                            eprintln!("character index: mark failed {package_id}: {error}");
                        }
                        indexed_ids.push(package_id);
                    }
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
        let _ = app.emit("character-index-progress", progress.clone());
        if cancel.load(Ordering::SeqCst) {
            break;
        }
    }

    if full_run && !cancel.load(Ordering::SeqCst) {
        let mut conn = db.lock();
        if let Err(error) = cleanup_stale(&mut conn, &game_id, &indexed_ids) {
            eprintln!("character index: cleanup failed: {error}");
        }
    }
    finish(
        &app,
        &control,
        cancel.load(Ordering::SeqCst),
        progress.processed,
        total,
        progress.characters,
        progress.failed,
        started,
    );
}

pub(crate) fn cleanup_stale(
    conn: &mut Connection,
    game_id: &str,
    indexed_ids: &[i64],
) -> Result<()> {
    let tx = conn.transaction()?;
    tx.execute_batch(
        "CREATE TEMP TABLE IF NOT EXISTS _char_indexed(package_id INTEGER PRIMARY KEY);
         DELETE FROM _char_indexed;",
    )?;
    {
        let mut insert = tx.prepare("INSERT OR IGNORE INTO _char_indexed(package_id) VALUES (?1)")?;
        for chunk in indexed_ids.chunks(500) {
            for id in chunk {
                insert.execute(params![id])?;
            }
        }
    }
    tx.execute(
        "DELETE FROM character_index_state
         WHERE package_id IN (SELECT p.id FROM packages p JOIN library_roots l ON l.id = p.root_id WHERE l.game_id = ?1)
           AND package_id NOT IN (SELECT package_id FROM _char_indexed)",
        params![game_id],
    )?;
    tx.execute(
        "DELETE FROM characters
         WHERE package_id IN (SELECT p.id FROM packages p JOIN library_roots l ON l.id = p.root_id WHERE l.game_id = ?1 AND p.status = 'ok')
           AND package_id NOT IN (SELECT package_id FROM _char_indexed)",
        params![game_id],
    )?;
    tx.commit()?;
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn finish(
    app: &AppHandle,
    control: &CharacterControl,
    cancelled: bool,
    processed: i64,
    total: i64,
    characters: i64,
    failed: i64,
    started: std::time::Instant,
) {
    let mut progress = snapshot(control);
    progress.running = false;
    progress.processed = processed;
    progress.total = total;
    progress.characters = characters;
    progress.failed = failed;
    progress.current = String::new();
    set_progress(control, progress);
    if let Ok(mut active) = control.active.lock() {
        *active = None;
    }
    let _ = app.emit(
        "character-index-complete",
        CharacterIndexReport {
            cancelled,
            processed,
            total,
            characters,
            failed,
            duration_ms: started.elapsed().as_millis() as i64,
        },
    );
}

#[tauri::command(async)]
pub fn character_index_start(
    app: AppHandle,
    state: State<'_, AppState>,
    game_id: String,
    package_ids: Option<Vec<i64>>,
) -> Result<(), String> {
    let cancel = Arc::new(AtomicBool::new(false));
    {
        let mut active = state.characters.active.lock().map_err(err)?;
        if active.is_some() {
            return Err("人物索引任务已在运行".to_string());
        }
        *active = Some(cancel.clone());
    }
    set_progress(
        &state.characters,
        CharacterIndexProgress {
            running: true,
            ..Default::default()
        },
    );
    let app_handle = app.clone();
    let db = state.db.0.clone();
    let control = state.characters.clone();
    tauri::async_runtime::spawn_blocking(move || {
        run_index(app_handle, Db(db), control, game_id, package_ids, cancel);
    });
    Ok(())
}

/// 只识别「新增资源包」（无人物索引记录且有可解析内容）中的人物。
#[tauri::command(async)]
pub fn characters_sync_index(
    app: AppHandle,
    state: State<'_, AppState>,
    game_id: String,
) -> Result<i64, String> {
    let missing: Vec<i64> = {
        let conn = state.db.lock();
        let mut stmt = conn
            .prepare(
                "SELECT DISTINCT p.id FROM packages p
                 JOIN library_roots l ON l.id = p.root_id
                 JOIN content_items ci ON ci.package_id = p.id
                 WHERE l.game_id = ?1 AND p.status = 'ok'
                   AND (lower(ci.internal_path) LIKE 'custom/atom/person/appearance/%.vap'
                     OR lower(ci.internal_path) LIKE 'saves/scene/%.json'
                     OR lower(ci.internal_path) LIKE 'saves/person/appearance/%.json'
                     OR lower(ci.internal_path) LIKE 'saves/person/full/%.json')
                   AND NOT EXISTS (
                     SELECT 1 FROM character_index_state s WHERE s.package_id = p.id
                   )
                 ORDER BY p.id",
            )
            .map_err(err)?;
        let rows = stmt
            .query_map(params![game_id], |row| row.get::<_, i64>(0))
            .map_err(err)?;
        rows.collect::<rusqlite::Result<Vec<_>>>().map_err(err)?
    };
    if missing.is_empty() {
        return Ok(0);
    }
    let queued = missing.len() as i64;
    character_index_start(app, state, game_id, Some(missing))?;
    Ok(queued)
}

#[tauri::command(async)]
pub fn character_index_cancel(state: State<'_, AppState>) -> Result<(), String> {    let active = state.characters.active.lock().map_err(err)?;
    if let Some(flag) = active.as_ref() {
        flag.store(true, Ordering::SeqCst);
    }
    Ok(())
}

#[tauri::command(async)]
pub fn character_index_status(state: State<'_, AppState>) -> Result<CharacterIndexProgress, String> {
    Ok(snapshot(&state.characters))
}

// ---------------------------------------------------------------------------
// 固定预设 / 同步预设

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CharacterPresetSyncReport {
    pub synced: i64,
    pub failed: i64,
    pub warnings: Vec<String>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CharacterPresetClearReport {
    pub removed: i64,
    pub failed: i64,
    pub warnings: Vec<String>,
}

#[tauri::command(async)]
pub fn characters_set_pinned(
    state: State<'_, AppState>,
    ids: Vec<i64>,
    pinned: bool,
) -> Result<i64, String> {
    if ids.is_empty() {
        return Err("请选择至少一个人物".to_string());
    }
    let mut conn = state.db.lock();
    let mut changed = 0;
    let mut game_ids: HashSet<String> = HashSet::new();
    {
        let mut stmt = conn
            .prepare("UPDATE characters SET pinned_preset = ?1 WHERE id = ?2")
            .map_err(err)?;
        for id in ids {
            if let Ok(game_id) = conn.query_row(
                "SELECT l.game_id FROM characters c
                 JOIN packages p ON p.id = c.package_id
                 JOIN library_roots l ON l.id = p.root_id
                 WHERE c.id = ?1",
                params![id],
                |row| row.get::<_, String>(0),
            ) {
                game_ids.insert(game_id);
            }
            changed += stmt
                .execute(params![i64::from(pinned), id])
                .map_err(err)? as i64;
        }
    }
    // 固定人物时自动固定其引用的服饰；取消固定时同步解除自动固定。
    for game_id in game_ids {
        crate::clothing::refresh_auto_pins(&mut conn, &game_id).map_err(err)?;
    }
    Ok(changed)
}

/// 把所有固定预设导出（覆盖）到 VaM 的 Appearance 目录，并记录同步状态。
#[tauri::command(async)]
pub fn characters_sync_presets(
    app: AppHandle,
    state: State<'_, AppState>,
) -> Result<CharacterPresetSyncReport, String> {
    let ids: Vec<i64> = {
        let conn = state.db.lock();
        let mut stmt = conn
            .prepare(
                "SELECT c.id FROM characters c
                 JOIN packages p ON p.id = c.package_id
                 WHERE c.pinned_preset = 1 AND p.status = 'ok'
                 ORDER BY c.id",
            )
            .map_err(err)?;
        let rows = stmt.query_map([], |row| row.get::<_, i64>(0)).map_err(err)?;
        rows.collect::<rusqlite::Result<Vec<_>>>().map_err(err)?
    };
    if ids.is_empty() {
        return Err("还没有固定预设：请先在人物卡片上标记固定预设".to_string());
    }
    let total = ids.len();
    let emit_progress = |done: usize, total: usize, current: &str, running: bool| {
        let _ = app.emit(
            "character-preset-sync-progress",
            serde_json::json!({
                "running": running,
                "done": done,
                "total": total,
                "current": current,
            }),
        );
    };
    emit_progress(0, total, "", true);
    let report = {
        let progress = |done: usize, total: usize, current: &str| {
            emit_progress(done, total, current, true);
        };
        crate::character_export::export_characters(
            &state,
            ids,
            Some(true),
            Some(true),
            None,
            Some(&progress),
        )?
    };
    emit_progress(total, total, "", false);
    let conn = state.db.lock();
    let mut synced = 0i64;
    for item in &report.items {
        if item.error.is_none() {
            conn.execute(
                "UPDATE characters SET synced_preset = ?1 WHERE id = ?2",
                params![item.file_name, item.character_id],
            )
            .map_err(err)?;
            synced += 1;
        }
    }
    Ok(CharacterPresetSyncReport {
        synced,
        failed: report.failed,
        warnings: report.warnings,
    })
}

/// 从 VaM 清除没有固定标记的已同步预设，只删除本工具导出的 `Preset_` 文件。
#[tauri::command(async)]
pub fn characters_clear_presets(
    state: State<'_, AppState>,
) -> Result<CharacterPresetClearReport, String> {
    let rows: Vec<(i64, String, bool, Option<String>, String)> = {
        let conn = state.db.lock();
        let mut stmt = conn
            .prepare(
                "SELECT c.id, c.display_name, c.pinned_preset, c.synced_preset, g.root_dir
                 FROM characters c
                 JOIN packages p ON p.id = c.package_id
                 JOIN library_roots l ON l.id = p.root_id
                 JOIN game_installs g ON g.id = l.game_id
                 WHERE p.status = 'ok'",
            )
            .map_err(err)?;
        let rows = stmt
            .query_map([], |row| {
                Ok((
                    row.get::<_, i64>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, i64>(2)? != 0,
                    row.get::<_, Option<String>>(3)?,
                    row.get::<_, String>(4)?,
                ))
            })
            .map_err(err)?;
        rows.collect::<rusqlite::Result<Vec<_>>>().map_err(err)?
    };
    let mut removed = 0i64;
    let mut failed = 0i64;
    let mut warnings: Vec<String> = Vec::new();

    // 按游戏根目录分组，逐个 Appearance 目录清理。
    let mut by_root: HashMap<String, Vec<(i64, String, bool, Option<String>)>> = HashMap::new();
    for (id, display_name, pinned, synced, root_dir) in rows {
        by_root
            .entry(root_dir)
            .or_default()
            .push((id, display_name, pinned, synced));
    }

    let conn = state.db.lock();
    for (root_dir, characters) in by_root {
        let dir = std::path::Path::new(&root_dir)
            .join(crate::character_export::APPEARANCE_TARGET);
        if !dir.is_dir() {
            continue;
        }
        // 固定预设的文件名主干（小写），清理时一律保留。
        let keep: Vec<String> = characters
            .iter()
            .filter(|(_, _, pinned, _)| *pinned)
            .map(|(_, display_name, _, synced)| {
                preset_stem(synced.as_deref(), display_name).to_lowercase()
            })
            .collect();
        let files: Vec<std::path::PathBuf> = std::fs::read_dir(&dir)
            .map(|entries| {
                entries
                    .filter_map(|entry| entry.ok())
                    .map(|entry| entry.path())
                    .filter(|path| {
                        path.extension()
                            .and_then(|ext| ext.to_str())
                            .is_some_and(|ext| ext.eq_ignore_ascii_case("vap"))
                            && path
                                .file_stem()
                                .and_then(|stem| stem.to_str())
                                .is_some_and(|stem| stem.starts_with("Preset_"))
                    })
                    .collect()
            })
            .unwrap_or_default();
        if files.is_empty() {
            continue;
        }

        for (id, display_name, pinned, synced) in characters {
            if pinned {
                continue;
            }
            // 按「显示名」和旧导出记录做前缀匹配，覆盖带 (2)、· 包名 后缀的历史导出。
            let sanitized = crate::character_export::sanitize_file_name(&display_name);
            if sanitized.is_empty() {
                continue;
            }
            let base = format!("Preset_{sanitized}").to_lowercase();
            let tracked = synced
                .as_deref()
                .map(|name| format!("{name}.vap").to_lowercase());
            for file in &files {
                let Some(name) = file.file_name().and_then(|name| name.to_str()) else {
                    continue;
                };
                let lower = name.to_lowercase();
                if keep
                    .iter()
                    .any(|stem| lower.starts_with(stem.as_str()))
                {
                    continue;
                }
                let matches_name = !base.is_empty() && lower.starts_with(base.as_str());
                let matches_tracked = tracked.as_deref().is_some_and(|tracked| tracked == lower);
                if !matches_name && !matches_tracked {
                    continue;
                }
                match std::fs::remove_file(file) {
                    Ok(()) => removed += 1,
                    Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                    Err(error) => {
                        failed += 1;
                        warnings.push(format!("删除 {name} 失败: {error}"));
                    }
                }
            }
            if synced.is_some() {
                conn.execute(
                    "UPDATE characters SET synced_preset = NULL WHERE id = ?1",
                    params![id],
                )
                .map_err(err)?;
            }
        }
    }
    Ok(CharacterPresetClearReport {
        removed,
        failed,
        warnings,
    })
}

/// 固定预设对应的文件名主干：优先使用同步记录，否则按显示名推导。
fn preset_stem(synced: Option<&str>, display_name: &str) -> String {
    match synced {
        Some(name) => name.to_string(),
        None => format!(
            "Preset_{}",
            crate::character_export::sanitize_file_name(display_name)
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detail_select_matches_summary_column_order() {
        let unique = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = std::env::temp_dir().join(format!("vam-character-detail-{unique}"));
        let conn = crate::db::open(&root.join("data.db")).expect("open db");
        conn.execute(
            "INSERT INTO game_installs (id, name, exe_path, root_dir, launch_entry, created_at, updated_at)
             VALUES ('g', 'g', 'VaM.exe', 'E:/Game', 'VaM.exe', 'now', 'now')",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO library_roots(id, game_id, path, kind, enabled, created_at)
             VALUES ('r', 'g', 'E:/Lib', 'external', 1, 'now')",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO packages
             (package_key, root_id, rel_path, file_name, author, package_name, version,
              title, size_bytes, first_seen_at, scanned_at)
             VALUES ('k', 'r', 'A.1.var', 'A.1.var', 'A', 'A', '1', '标题', 1, 'now', 'now')",
            [],
        )
        .unwrap();
        let package_id = conn.last_insert_rowid();
        conn.execute(
            "INSERT INTO characters
             (package_id, internal_path, source_type, atom_id, display_name, gender,
              gender_source, base_character, morph_count, morph_nonzero, clothing_json,
              hair_json, preview_internal, created_at, updated_at)
             VALUES (?1, 'Saves/x.vap', 'vap', 'Person', '人物', 'female',
                     'name', 'Base', 10, 3, '[]', '[]', '', 'now', 'now')",
            params![package_id],
        )
        .unwrap();
        let character_id = conn.last_insert_rowid();

        let mut stmt = conn.prepare(DETAIL_SELECT).unwrap();
        let (summary, gender_source, morph_count) = stmt
            .query_row(params![character_id], |row| {
                Ok((
                    summary_from_row(row)?,
                    row.get::<_, String>(17)?,
                    row.get::<_, i64>(18)?,
                ))
            })
            .unwrap();
        assert_eq!(summary.display_name, "人物");
        assert_eq!(summary.dependency_count, 0);
        assert_eq!(summary.missing_dependency_count, 0);
        assert_eq!(gender_source, "name");
        assert_eq!(morph_count, 10);

        drop(stmt);
        drop(conn);
        std::fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn parses_flexible_types_in_vap() {
        let json = br#"{
            "storables": [{
                "id": "geometry",
                "character": "Female Custom",
                "clothing": [
                    {"id": "Suit:/Custom/Clothing/Female/a.vam", "internalId": "Suit", "enabled": "true"},
                    {"id": "Barefoot", "enabled": false}
                ],
                "hair": [{"id": "Hair:/Custom/Hair/Female/b.vam", "enabled": 1}],
                "morphs": [{"value": "0.5"}, {"value": 0}, {"value": "bad"}, {"value": -1}]
            }]
        }"#;
        let document = parse_json(json).expect("parse");
        let geometry = geometry_of(&document.storables).expect("geometry");
        assert_eq!(geometry.character, "Female Custom");
        assert_eq!(geometry.morphs.len(), 4);
        let items = collect_rich_items(&geometry.clothing);
        assert!(items[0].enabled);
        assert_eq!(items[0].uid.as_deref(), Some("Suit"));
        assert_eq!(items[0].path.as_deref(), Some("Custom/Clothing/Female/a.vam"));
        assert!(!items[1].enabled);
        assert!(collect_rich_items(&geometry.hair)[0].enabled);
        let nonzero = geometry
            .morphs
            .iter()
            .filter(|morph| morph.value.abs() > MORPH_EPSILON)
            .count();
        assert_eq!(nonzero, 2);
    }

    #[test]
    fn infers_gender_from_character_prefix_and_paths() {
        let item = |path: &str| RichItem {
            display: String::new(),
            uid: None,
            path: Some(path.to_string()),
            enabled: true,
        };
        assert_eq!(infer_gender("Male 9", &[], &[], false).0, "male");
        assert_eq!(infer_gender("female custom", &[], &[], false).0, "female");
        assert_eq!(infer_gender("Futa base", &[], &[], false).0, "futa");
        let female_paths = vec![
            item("Custom/Clothing/Female/a.vam"),
            item("Custom/Hair/Female/b.vam"),
        ];
        assert_eq!(infer_gender("Simone", &female_paths, &[], false).0, "female");
        assert_eq!(infer_gender("", &[], &[], false).0, "unknown");
    }

    #[test]
    fn resolves_uid_by_longest_package_prefix() {
        let mut map = HashMap::new();
        map.insert("jackaroo.smartsuitjar".to_string(), 7);
        map.insert("jackaroo.smartsuitjar.extra".to_string(), 8);
        assert_eq!(resolve_uid("Jackaroo.SmartSuitJaR.latest", &map), Some(7));
        // UID 可能带子路径："作者.包.版本:/内部路径"，仍按 作者.包 匹配。
        assert_eq!(
            resolve_uid("Jackaroo.SmartSuitJaR.extra:/Custom/a.vam", &map),
            Some(7)
        );
        assert_eq!(resolve_uid("Unknown.Pack.1", &map), None);
    }

    #[test]
    fn resolves_preview_same_stem_then_keyword() {
        let mut paths = HashMap::new();
        paths.insert(
            "custom/atom/person/appearance/hero.vap".to_string(),
            "Custom/Atom/Person/Appearance/Hero.vap".to_string(),
        );
        paths.insert(
            "custom/atom/person/appearance/hero.jpg".to_string(),
            "Custom/Atom/Person/Appearance/Hero.jpg".to_string(),
        );
        paths.insert(
            "custom/atom/person/appearance/preview.png".to_string(),
            "Custom/Atom/Person/Appearance/preview.png".to_string(),
        );
        assert_eq!(
            resolve_preview(&paths, "Custom/Atom/Person/Appearance/Hero.vap").as_deref(),
            Some("Custom/Atom/Person/Appearance/Hero.jpg")
        );
        assert_eq!(
            resolve_preview(&paths, "Custom/Atom/Person/Appearance/Other.vap").as_deref(),
            Some("Custom/Atom/Person/Appearance/preview.png")
        );
    }
}
