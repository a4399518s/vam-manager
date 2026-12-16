//! 人物自包含导出：把人物外观预设及全部引用资源复制到游戏 Custom 目录，
//! 产物不依赖原资源包即可在 VaM 中加载。全程只读 `.var`，只写游戏根目录。

use std::collections::{HashMap, HashSet};
use std::fs::File;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::time::Instant;

use anyhow::{Context, Result};
use rusqlite::{params, Connection, OptionalExtension};
use serde::Serialize;
use serde_json::Value;
use tauri::State;
use zip::ZipArchive;

use crate::characters;
use crate::commands::package_abs_path;
use crate::state::AppState;

/// 旧版导出的资源根，仅用于清理；新导出直接镜像到标准目录。
const EXPORT_ASSET_ROOT: &str = "Custom/_VamBoxExports";
pub(crate) const APPEARANCE_TARGET: &str = "Custom/Atom/Person/Appearance";
const MAX_TEXT_ASSET: u64 = 64 * 1024 * 1024;

/// 需要解析内部引用并原样写出的 JSON 资源（.vam 元数据 / .vaj 物品定义 / .vmi 变形）。
const TEXT_ASSET_EXTS: [&str; 3] = ["vam", "vaj", "vmi"];
/// .vaj/.vam 里可能以相对文件名（而非 UID）引用同目录资源，只收集这些扩展名。
const SIBLING_ASSET_EXTS: [&str; 16] = [
    "jpg", "jpeg", "png", "bmp", "tga", "dds", "gif", "wav", "mp3", "ogg", "assetbundle",
    "unity3d", "vaj", "vab", "vam", "vmi",
];

fn err(error: impl std::fmt::Display) -> String {
    error.to_string()
}

/// VaM 是否正在运行：运行中新增的散装资源不会被索引，导出后需要提示用户重启。
#[cfg(windows)]
fn vam_running() -> bool {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    std::process::Command::new("tasklist")
        .args(["/FI", "IMAGENAME eq VaM.exe", "/NH"])
        .creation_flags(CREATE_NO_WINDOW)
        .output()
        .map(|output| {
            String::from_utf8_lossy(&output.stdout)
                .to_ascii_lowercase()
                .contains("vam.exe")
        })
        .unwrap_or(false)
}

#[cfg(not(windows))]
fn vam_running() -> bool {
    false
}

// ---------------------------------------------------------------------------
// 数据结构

#[derive(Clone)]
pub(crate) struct PackageRef {
    pub id: i64,
    pub version: String,
    pub zip_path: PathBuf,
}

/// 包内资源在导出后的游戏根相对路径：原样镜像包内布局。
/// VaM 只扫描标准目录注册散装条目（头发/服饰按 `Custom/Hair|Clothing/<性别>/`，
/// 变形按 `Custom/Atom/Person/Morphs/...`），放在自定义子目录里的文件不会被注册，
/// 预设里的条目会全部报 "is missing"；相对引用（.vaj 同目录贴图）也依赖原相对位置。
fn mirror_dest(asset_path: &str) -> Option<String> {
    sanitize_asset_path(asset_path)
}

struct ExportCharacter {
    id: i64,
    package_id: i64,
    display_name: String,
    source_type: String,
    atom_id: String,
    internal_path: String,
    package_file_name: String,
    package_author: String,
    package_name: String,
    package_version: String,
    zip_path: PathBuf,
    game_id: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ExportMissingRef {
    pub uid: String,
    pub asset_path: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CharacterExportPlanItem {
    pub character_id: i64,
    pub display_name: String,
    pub source_type: String,
    pub package_id: i64,
    pub package_file_name: String,
    pub package_author: String,
    pub package_name: String,
    pub package_version: String,
    pub suggested_file_name: String,
    pub refs_missing: Vec<ExportMissingRef>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CharacterExportPlan {
    pub game_root: String,
    pub target_dir: String,
    pub resource_root: String,
    pub items: Vec<CharacterExportPlanItem>,
    pub warnings: Vec<String>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CharacterExportItemReport {
    pub character_id: i64,
    pub file_name: String,
    pub path: String,
    pub error: Option<String>,
    pub copied_files: i64,
    pub copied_bytes: i64,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CharacterExportReport {
    pub exported: i64,
    pub skipped: i64,
    pub failed: i64,
    pub copied_files: i64,
    pub copied_bytes: i64,
    pub target_dir: String,
    pub items: Vec<CharacterExportItemReport>,
    pub missing_refs: Vec<ExportMissingRef>,
    pub warnings: Vec<String>,
    pub duration_ms: i64,
}

// ---------------------------------------------------------------------------
// 数据库读取

fn load_character(conn: &Connection, character_id: i64) -> Result<Option<ExportCharacter>> {
    let row = conn
        .query_row(
            "SELECT c.id, c.package_id, c.display_name, c.source_type, c.atom_id,
                    c.internal_path, p.file_name, p.author, p.package_name, p.version,
                    l.path, p.rel_path, l.game_id
             FROM characters c
             JOIN packages p ON p.id = c.package_id
             JOIN library_roots l ON l.id = p.root_id
             WHERE c.id = ?1",
            params![character_id],
            |row| {
                Ok((
                    row.get::<_, i64>(0)?,
                    row.get::<_, i64>(1)?,
                    row.get::<_, String>(2)?,
                    row.get::<_, String>(3)?,
                    row.get::<_, String>(4)?,
                    row.get::<_, String>(5)?,
                    row.get::<_, String>(6)?,
                    row.get::<_, String>(7)?,
                    row.get::<_, String>(8)?,
                    row.get::<_, String>(9)?,
                    row.get::<_, String>(10)?,
                    row.get::<_, String>(11)?,
                    row.get::<_, String>(12)?,
                ))
            },
        )
        .optional()?;
    Ok(row.map(|row| ExportCharacter {
        id: row.0,
        package_id: row.1,
        display_name: row.2,
        source_type: row.3,
        atom_id: row.4,
        internal_path: row.5,
        package_file_name: row.6,
        package_author: row.7,
        package_name: row.8,
        package_version: row.9,
        zip_path: package_abs_path(&row.10, &row.11),
        game_id: row.12,
    }))
}

pub(crate) fn game_root(conn: &Connection, game_id: &str) -> Result<String> {
    let root: Option<String> = conn
        .query_row(
            "SELECT root_dir FROM game_installs WHERE id = ?1",
            params![game_id],
            |row| row.get(0),
        )
        .optional()?;
    let root = root.context("游戏本体不存在")?;
    if root.trim().is_empty() {
        anyhow::bail!("游戏根目录未配置");
    }
    Ok(root)
}

fn load_missing_refs(conn: &Connection, character_id: i64) -> Result<Vec<ExportMissingRef>> {
    let mut stmt = conn.prepare(
        "SELECT uid, asset_path FROM character_refs WHERE character_id = ?1 AND missing = 1
         ORDER BY uid COLLATE NOCASE, asset_path COLLATE NOCASE",
    )?;
    let rows = stmt.query_map(params![character_id], |row| {
        Ok(ExportMissingRef {
            uid: row.get(0)?,
            asset_path: row.get(1)?,
        })
    })?;
    Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
}

#[derive(Clone)]
pub(crate) struct UidIndex {
    by_prefix: HashMap<String, Vec<PackageRef>>,
}

impl UidIndex {
    pub(crate) fn load(conn: &Connection, game_id: &str) -> Result<Self> {
        let mut stmt = conn.prepare(
            "SELECT p.id, p.author, p.package_name, p.version, l.path, p.rel_path
             FROM packages p JOIN library_roots l ON l.id = p.root_id
             WHERE l.game_id = ?1 AND p.status = 'ok'",
        )?;
        let rows = stmt.query_map(params![game_id], |row| {
            Ok((
                row.get::<_, i64>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, String>(3)?,
                row.get::<_, String>(4)?,
                row.get::<_, String>(5)?,
            ))
        })?;
        let mut by_prefix: HashMap<String, Vec<PackageRef>> = HashMap::new();
        for row in rows {
            let (id, author, package_name, version, root, rel) = row?;
            if author.is_empty() || package_name.is_empty() {
                continue;
            }
            by_prefix
                .entry(format!("{author}.{package_name}").to_ascii_lowercase())
                .or_default()
                .push(PackageRef {
                    id,
                    version,
                    zip_path: package_abs_path(&root, &rel),
                });
        }
        Ok(Self { by_prefix })
    }

    /// 与资源库一致：按最长 `作者.包` 前缀解析；版本段命中优先，
    /// `latest` 取版本最高者，其余情况取最高版本兜底。
    fn resolve(&self, uid: &str) -> Option<PackageRef> {
        let lower = uid.to_ascii_lowercase();
        for (position, _) in lower.match_indices('.').rev() {
            let Some(candidates) = self.by_prefix.get(&lower[..position]) else {
                continue;
            };
            let suffix = &lower[position + 1..];
            if let Some(exact) = candidates
                .iter()
                .find(|package| package.version.to_ascii_lowercase() == suffix)
            {
                return Some(exact.clone());
            }
            return candidates
                .iter()
                .max_by(|a, b| version_cmp(&a.version, &b.version))
                .cloned();
        }
        None
    }
}

fn version_cmp(a: &str, b: &str) -> std::cmp::Ordering {
    let parts_a: Vec<&str> = a.split(['.', '-']).collect();
    let parts_b: Vec<&str> = b.split(['.', '-']).collect();
    for index in 0..parts_a.len().max(parts_b.len()) {
        let pa = parts_a.get(index).copied().unwrap_or("0");
        let pb = parts_b.get(index).copied().unwrap_or("0");
        let order = match (pa.parse::<u64>(), pb.parse::<u64>()) {
            (Ok(na), Ok(nb)) => na.cmp(&nb),
            _ => pa.to_ascii_lowercase().cmp(&pb.to_ascii_lowercase()),
        };
        if order != std::cmp::Ordering::Equal {
            return order;
        }
    }
    std::cmp::Ordering::Equal
}

// ---------------------------------------------------------------------------
// 命名与路径

fn sanitize_segment(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for ch in raw.chars() {
        if ch.is_control() || matches!(ch, '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*') {
            out.push('_');
        } else {
            out.push(ch);
        }
    }
    let trimmed = out.trim().trim_end_matches('.').trim_end();
    // Windows 保留名（CON、NUL 等）在磁盘上不合法，加下划线规避。
    let upper = trimmed.to_ascii_uppercase();
    let reserved = matches!(
        upper.as_str(),
        "CON" | "PRN" | "AUX" | "NUL" | "COM1" | "COM2" | "COM3" | "COM4" | "COM5" | "COM6"
            | "COM7" | "COM8" | "COM9" | "LPT1" | "LPT2" | "LPT3" | "LPT4" | "LPT5" | "LPT6"
            | "LPT7" | "LPT8" | "LPT9"
    );
    if reserved {
        format!("{trimmed}_")
    } else {
        trimmed.to_string()
    }
}

pub(crate) fn sanitize_file_name(raw: &str) -> String {
    let mut cleaned = String::with_capacity(raw.len());
    for ch in raw.chars() {
        if ch.is_control() || matches!(ch, '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*') {
            cleaned.push(' ');
        } else {
            cleaned.push(ch);
        }
    }
    let collapsed = cleaned.split_whitespace().collect::<Vec<_>>().join(" ");
    let trimmed = collapsed.trim().trim_end_matches('.').trim_end();
    if trimmed.is_empty() {
        "Character".to_string()
    } else {
        sanitize_segment(trimmed)
    }
}

/// 包内资源路径 → 合法相对路径；拒绝空路径与 `..` 穿越。
fn sanitize_asset_path(raw: &str) -> Option<String> {
    let mut segments = Vec::new();
    for segment in raw.split(['/', '\\']) {
        let segment = segment.trim();
        if segment.is_empty() || segment == "." {
            continue;
        }
        if segment == ".." {
            return None;
        }
        segments.push(sanitize_segment(segment));
    }
    if segments.is_empty() {
        None
    } else {
        Some(segments.join("/"))
    }
}

/// 部分历史资源包把贴图放在 `AddonPackages/` 或 VaM 临时导入目录（如
/// `1728735982/`）等非标准路径下。若原样镜像，会在 VaM 根目录生成散装文件夹
/// （VaM 不会注册，属于污染）。图片统一改投到
/// `Custom/Atom/Person/Textures/Imported/`，预设里的引用同步改写。
fn relocate_imported_dest(dest: String) -> String {
    const CUSTOM: &str = "custom/";
    let under_custom = dest.len() >= CUSTOM.len()
        && dest.is_char_boundary(CUSTOM.len())
        && dest[..CUSTOM.len()].eq_ignore_ascii_case(CUSTOM);
    let ext = ext_lower(&dest);
    let image = matches!(
        ext.as_str(),
        "png" | "jpg" | "jpeg" | "tga" | "bmp" | "gif" | "webp"
    );
    if under_custom || !image {
        return dest;
    }
    const ADDON: &str = "addonpackages/";
    let rest = if dest.len() >= ADDON.len()
        && dest.is_char_boundary(ADDON.len())
        && dest[..ADDON.len()].eq_ignore_ascii_case(ADDON)
    {
        &dest[ADDON.len()..]
    } else {
        dest.as_str()
    };
    format!("Custom/Atom/Person/Textures/Imported/{rest}")
}

/// 外观预设按 VaM 约定使用 `Preset_` 前缀命名。PresetLoader 等浏览器
/// 只列出 `Preset_*.vap`（列出时再剥掉前缀），没有前缀的文件会被跳过。
fn with_preset_prefix(name: &str) -> String {
    if let Some(head) = name.get(..7) {
        if head.eq_ignore_ascii_case("Preset_") {
            return name.to_string();
        }
    }
    format!("Preset_{name}")
}

fn assign_file_names(
    entries: &[(String, String)], // (display_name, package_name)
    target: &Path,
    overwrite: bool,
) -> Vec<String> {
    let mut used: HashSet<String> = HashSet::new();
    let mut result = Vec::with_capacity(entries.len());
    for (display, package_name) in entries {
        let mut base = sanitize_file_name(display);
        if used.contains(&base.to_ascii_lowercase()) {
            base = sanitize_file_name(&format!("{base} · {package_name}"));
        }
        let mut candidate = base.clone();
        let mut counter = 2;
        loop {
            let lower = candidate.to_ascii_lowercase();
            let batch_clash = used.contains(&lower);
            let file_clash = !overwrite
                && target
                    .join(format!("{}.vap", with_preset_prefix(&candidate)))
                    .is_file();
            if !batch_clash && !file_clash {
                break;
            }
            candidate = format!("{base} ({counter})");
            counter += 1;
        }
        used.insert(candidate.to_ascii_lowercase());
        result.push(with_preset_prefix(&candidate));
    }
    result
}

/// 用户手工指定的文件名（仅单选导出使用）。
fn resolve_preferred_name(desired: &str, target: &Path, overwrite: bool) -> String {
    let base = with_preset_prefix(&sanitize_file_name(desired));
    let mut candidate = base.clone();
    let mut counter = 2;
    while !overwrite && target.join(format!("{candidate}.vap")).is_file() {
        candidate = format!("{base} ({counter})");
        counter += 1;
    }
    candidate
}

// ---------------------------------------------------------------------------
// 引用识别与改写

/// 本地导出资源在 VaM 里的标准引用形式（`SELF:/<游戏根相对路径>`）。
/// 注意分隔符必须是 `:/`，否则 VaM 会当成相对当前文件目录的普通路径。
fn self_ref(dest: &str) -> String {
    format!("SELF:/{dest}")
}

/// 识别 `UID:/路径` 或 `SELF:/路径` 形式的资源引用。
fn split_reference(text: &str) -> Option<(&str, &str)> {
    if text.contains("://") {
        return None;
    }
    let (uid, path) = text.split_once(":/")?;
    if uid.is_empty() || path.is_empty() {
        return None;
    }
    if uid.contains('/') || uid.contains('\\') || uid.contains('"') {
        return None;
    }
    if uid.eq_ignore_ascii_case("SELF") || uid.contains('.') {
        // 形如 "Jackaroo:Item" 的物品内部 ID 不含 ":/"，到这里的一定是资源引用。
        return Some((uid, path));
    }
    None
}

fn ext_lower(path: &str) -> String {
    Path::new(path)
        .extension()
        .map(|value| value.to_string_lossy().to_ascii_lowercase())
        .unwrap_or_default()
}

fn is_text_asset(ext: &str) -> bool {
    TEXT_ASSET_EXTS.contains(&ext)
}

fn parent_dir(path: &str) -> String {
    path.rsplit_once('/')
        .map(|(dir, _)| dir.to_string())
        .unwrap_or_default()
}

fn file_stem_name(path: &str) -> String {
    let name = path.rsplit('/').next().unwrap_or(path);
    match name.rsplit_once('.') {
        Some((stem, _)) => stem.to_string(),
        None => name.to_string(),
    }
}

fn parse_value(bytes: &[u8]) -> Option<Value> {
    let bytes = bytes
        .strip_prefix(&[0xEF, 0xBB, 0xBF][..])
        .unwrap_or(bytes);
    serde_json::from_slice(bytes).ok().or_else(|| {
        let cleaned: Vec<u8> = bytes
            .iter()
            .copied()
            .filter(|byte| *byte >= 0x20 || matches!(*byte, b'\n' | b'\r' | b'\t'))
            .collect();
        serde_json::from_slice(&cleaned).ok()
    })
}

struct CopyTask {
    package: PackageRef,
    asset_path: String,
    dest_rel: String,
}

struct ExportContext {
    uid_index: UidIndex,
    queue: Vec<CopyTask>,
    queued: HashSet<(i64, String)>,
    missing: Vec<ExportMissingRef>,
    missing_seen: HashSet<(String, String)>,
    copied_files: i64,
    copied_bytes: i64,
    /// 包内找不到文件的引用数量：逐条提示会淹没界面，最后汇总成一条。
    missing_refs: i64,
    warnings: Vec<String>,
}

impl ExportContext {
    fn enqueue(&mut self, package: PackageRef, asset_path: String, dest_rel: String) {
        let key = (package.id, asset_path.to_ascii_lowercase());
        if self.queued.insert(key) {
            self.queue.push(CopyTask {
                package,
                asset_path,
                dest_rel,
            });
        }
    }

    fn record_missing(&mut self, uid: &str, asset_path: &str) {
        // 带空格的“UID”很可能只是普通文本（作者名可含空格），不当作缺失依赖。
        if uid.contains(' ') {
            return;
        }
        let key = (uid.to_ascii_lowercase(), asset_path.to_ascii_lowercase());
        if self.missing_seen.insert(key) {
            self.missing.push(ExportMissingRef {
                uid: uid.to_string(),
                asset_path: asset_path.to_string(),
            });
        }
    }

    /// 递归改写 JSON 树中的资源引用，并把被引用文件排进复制队列。
    fn rewrite_value(&mut self, node: &mut Value, current: &PackageRef) {
        match node {
            Value::Object(map) => {
                for value in map.values_mut() {
                    self.rewrite_value(value, current);
                }
            }
            Value::Array(list) => {
                for value in list.iter_mut() {
                    self.rewrite_value(value, current);
                }
            }
            Value::String(text) => {
                let Some((uid, path)) = split_reference(text) else {
                    return;
                };
                let target = if uid.eq_ignore_ascii_case("SELF") {
                    Some(current.clone())
                } else {
                    self.uid_index.resolve(uid)
                };
                match target {
                    Some(package) => {
                        if let Some(dest) = mirror_dest(path).map(relocate_imported_dest) {
                            self.enqueue(package, path.to_string(), dest.clone());
                            // VaM 按前缀区分引用：带协议头（SELF:/包UID:）的按
                            // 虚拟包根定位，裸路径会被当作相对当前文件目录，
                            // 导致资源全部找不到。本地导出统一写成 SELF: 形式。
                            *text = self_ref(&dest);
                        }
                    }
                    None => self.record_missing(uid, path),
                }
            }
            _ => {}
        }
    }

    /// .vaj/.vam 里贴图常以相对文件名引用（如 "Shirt.png"）；
    /// 命中同包内相对路径的资源一并复制，保证 .vaj 在原目录相对解析成立。
    fn collect_sibling_refs(
        &mut self,
        node: &Value,
        source_dir: &str,
        dest_dir: &str,
        package: &PackageRef,
        names: &HashMap<String, String>,
    ) {
        match node {
            Value::Object(map) => {
                for value in map.values() {
                    self.collect_sibling_refs(value, source_dir, dest_dir, package, names);
                }
            }
            Value::Array(list) => {
                for value in list {
                    self.collect_sibling_refs(value, source_dir, dest_dir, package, names);
                }
            }
            Value::String(text) => {
                if text.len() > 260
                    || text.contains(":/")
                    || text.contains("://")
                    || text.contains('<')
                    || text.contains('>')
                    || text.contains('|')
                    || text.contains('"')
                    || text.contains('*')
                    || text.contains('?')
                    || text.contains(':')
                {
                    return;
                }
                let normalized = text.replace('\\', "/");
                let relative = normalized.trim().trim_start_matches("./");
                if relative.is_empty() || relative.split('/').any(|part| part == "..") {
                    return;
                }
                let ext = ext_lower(relative);
                if !SIBLING_ASSET_EXTS.contains(&ext.as_str()) {
                    return;
                }
                let candidate = if source_dir.is_empty() {
                    relative.to_string()
                } else {
                    format!("{source_dir}/{relative}")
                };
                let Some(original) = names.get(&candidate.to_ascii_lowercase()) else {
                    return;
                };
                let dest = if dest_dir.is_empty() {
                    relative.to_string()
                } else {
                    format!("{dest_dir}/{relative}")
                };
                self.enqueue(package.clone(), original.clone(), dest);
            }
            _ => {}
        }
    }

    fn write_asset(
        &mut self,
        game_root: &Path,
        dest_rel: &str,
        bytes: &[u8],
        overwrite: bool,
    ) -> Result<()> {
        let dest = game_root.join(dest_rel);
        if dest.is_file() && !overwrite {
            return Ok(());
        }
        if let Some(parent) = dest.parent() {
            std::fs::create_dir_all(parent)
                .with_context(|| format!("无法创建目录: {}", parent.display()))?;
        }
        let mut file =
            File::create(&dest).with_context(|| format!("无法写入文件: {}", dest.display()))?;
        file.write_all(bytes)?;
        self.copied_files += 1;
        self.copied_bytes += bytes.len() as i64;
        Ok(())
    }

    /// 处理资源队列：JSON 资源改写后写出，二进制资源原样复制。
    fn copy_pending(&mut self, game_root: &Path) -> Result<()> {
        let mut archives: HashMap<i64, ZipArchive<File>> = HashMap::new();
        let mut names_by_pkg: HashMap<i64, HashMap<String, String>> = HashMap::new();
        while let Some(task) = self.queue.pop() {
            let package = task.package.clone();
            if !archives.contains_key(&package.id) {
                let file = File::open(&package.zip_path)
                    .with_context(|| format!("无法打开资源包: {}", package.zip_path.display()))?;
                let mut archive = ZipArchive::new(file)?;
                let mut map = HashMap::new();
                for index in 0..archive.len() {
                    let entry = archive.by_index(index)?;
                    map.insert(entry.name().to_ascii_lowercase(), entry.name().to_string());
                }
                archives.insert(package.id, archive);
                names_by_pkg.insert(package.id, map);
            }
            let archive = archives.get_mut(&package.id).expect("archive exists");
            let names = names_by_pkg.get(&package.id).expect("name map exists");
            let Some(original) = names.get(&task.asset_path.to_ascii_lowercase()).cloned() else {
                // 包内没有该文件：多为作者机器上的散装资源。若游戏目录已有同路径文件
                // （用户自己放过或历史导出），按目标路径补一份，保证预设引用可解析。
                let source = game_root.join(&task.asset_path);
                let dest_path = game_root.join(&task.dest_rel);
                if source != dest_path && source.is_file() && !dest_path.is_file() {
                    if let Ok(bytes) = std::fs::read(&source) {
                        if let Some(parent) = dest_path.parent() {
                            std::fs::create_dir_all(parent)?;
                        }
                        self.write_asset(game_root, &task.dest_rel, &bytes, false)?;
                        continue;
                    }
                }
                self.missing_refs += 1;
                continue;
            };
            let ext = ext_lower(&original);
            // 变形 .vmi 只是描述文件，真正的形变数据在同目录同名 .vmb（morph deltas）。
            // 缺 .vmb 时 VaM 会打印 "Missing morph deltas file ... Cannot import" 并
            // 跳过整个变形导入；必须在“目标已存在则跳过”之前入队，否则旧导出留下的
            // .vmi 会让补队列永远不执行，重新导出也无法补齐。
            if ext == "vmi" {
                self.queue_morph_deltas(&package, &task, names);
            }
            let entry = archive
                .by_name(&original)
                .with_context(|| format!("无法读取包内条目: {original}"))?;
            let size = entry.size();
            // 目标按包内布局镜像到标准目录，可能已有用户自己的散装文件或
            // 此前导出留下的同路径资源：已存在则跳过，绝不覆盖用户文件。
            let dest_path = game_root.join(&task.dest_rel);
            if dest_path.is_file() {
                continue;
            }
            let text = is_text_asset(&ext) && size <= MAX_TEXT_ASSET;
            if text {
                let mut bytes = Vec::with_capacity(size as usize);
                let mut entry = entry;
                entry.read_to_end(&mut bytes)?;
                drop(entry);
                let value = parse_value(&bytes);
                match value {
                    Some(mut value) => {
                        self.rewrite_value(&mut value, &package);
                        self.collect_sibling_refs(
                            &value,
                            &parent_dir(&task.asset_path),
                            &parent_dir(&task.dest_rel),
                            &package,
                            names,
                        );
                        let out = serde_json::to_vec(&value)?;
                        self.write_asset(game_root, &task.dest_rel, &out, false)?;
                    }
                    None => self.write_asset(game_root, &task.dest_rel, &bytes, false)?,
                }
                if ext == "vam" {
                    self.queue_companions(&package, &task, names);
                }
            } else {
                let dest = game_root.join(&task.dest_rel);
                if let Some(parent) = dest.parent() {
                    std::fs::create_dir_all(parent)?;
                }
                let mut out = File::create(&dest)
                    .with_context(|| format!("无法写入文件: {}", dest.display()))?;
                let mut entry = entry;
                std::io::copy(&mut entry, &mut out)?;
                drop(entry);
                self.copied_files += 1;
                self.copied_bytes += size as i64;
                if ext == "vam" {
                    self.queue_companions(&package, &task, names);
                }
            }
        }
        if self.missing_refs > 0 {
            self.warnings.push(format!(
                "有 {} 个引用在资源包内找不到文件，已保留原引用（游戏目录里已有同名文件时仍可正常加载）",
                self.missing_refs
            ));
        }
        Ok(())
    }

    /// 物品 .vam 依赖同目录同名的 .vaj/.vab 与预览图，一并复制。
    fn queue_companions(
        &mut self,
        package: &PackageRef,
        task: &CopyTask,
        names: &HashMap<String, String>,
    ) {
        let dir = parent_dir(&task.asset_path);
        let dest_dir = parent_dir(&task.dest_rel);
        let stem = file_stem_name(&task.asset_path);
        for suffix in ["vaj", "vab", "jpg", "png"] {
            let file_name = format!("{stem}.{suffix}");
            let candidate = if dir.is_empty() {
                file_name.clone()
            } else {
                format!("{dir}/{file_name}")
            };
            let Some(original) = names.get(&candidate.to_ascii_lowercase()) else {
                continue;
            };
            let dest = if dest_dir.is_empty() {
                file_name
            } else {
                format!("{dest_dir}/{file_name}")
            };
            self.enqueue(package.clone(), original.clone(), dest);
        }
    }

    /// 变形 .vmi 的形变数据文件是同目录同名的 .vmb，必须一起镜像，
    /// 否则 VaM 启动导入时整体跳过该变形（`numDeltas` > 0 时缺一不可）。
    fn queue_morph_deltas(
        &mut self,
        package: &PackageRef,
        task: &CopyTask,
        names: &HashMap<String, String>,
    ) {
        let dir = parent_dir(&task.asset_path);
        let dest_dir = parent_dir(&task.dest_rel);
        let file_name = format!("{}.vmb", file_stem_name(&task.asset_path));
        let candidate = if dir.is_empty() {
            file_name.clone()
        } else {
            format!("{dir}/{file_name}")
        };
        let Some(original) = names.get(&candidate.to_ascii_lowercase()) else {
            return;
        };
        let dest = if dest_dir.is_empty() {
            file_name
        } else {
            format!("{dest_dir}/{file_name}")
        };
        self.enqueue(package.clone(), original.clone(), dest);
    }
}

// ---------------------------------------------------------------------------
// 来源提取

fn extract_storables(value: &Value, source_type: &str, atom_id: &str) -> Result<Vec<Value>> {
    let storables = if source_type == "scene" {
        let atoms = value
            .get("atoms")
            .and_then(Value::as_array)
            .context("场景缺少 atoms 数组")?;
        let atom = atoms
            .iter()
            .find(|atom| {
                atom.get("type").and_then(Value::as_str) == Some("Person")
                    && atom
                        .get("id")
                        .and_then(Value::as_str)
                        .map(|id| id.eq_ignore_ascii_case(atom_id))
                        .unwrap_or(false)
            })
            .or_else(|| {
                atoms
                    .iter()
                    .find(|atom| atom.get("type").and_then(Value::as_str) == Some("Person"))
            })
            .context("场景中没有找到 Person atom")?;
        atom.get("storables")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default()
    } else {
        value
            .get("storables")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default()
    };
    Ok(storables)
}

fn keep_storable(storable: &Value) -> bool {
    let id = storable
        .get("id")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_ascii_lowercase();
    // 场景状态与插件配置不属于外观：加载时会尝试拉取插件包，导出时剔除。
    !(id == "control" || id == "pluginmanager" || id.starts_with("plugin#"))
}

fn read_zip_entry(archive: &mut ZipArchive<File>, name: &str) -> Result<Vec<u8>> {
    let mut entry = archive
        .by_name(name)
        .with_context(|| format!("包内缺少条目: {name}"))?;
    let mut buffer = Vec::with_capacity(entry.size() as usize);
    entry.read_to_end(&mut buffer)?;
    Ok(buffer)
}

fn find_entry(paths: &HashMap<String, String>, name: &str) -> Option<String> {
    paths.get(&name.to_ascii_lowercase()).cloned()
}

// ---------------------------------------------------------------------------
// 命令

#[tauri::command(async)]
pub fn character_export_plan(
    state: State<'_, AppState>,
    character_ids: Vec<i64>,
) -> Result<CharacterExportPlan, String> {
    if character_ids.is_empty() {
        return Err("请选择至少一个人物".to_string());
    }
    let conn = state.db.lock();
    let mut rows: Vec<ExportCharacter> = Vec::new();
    let mut warnings: Vec<String> = Vec::new();
    for character_id in &character_ids {
        match load_character(&conn, *character_id).map_err(err)? {
            Some(row) => rows.push(row),
            None => warnings.push(format!("人物 {character_id} 不存在，已忽略")),
        }
    }
    if rows.is_empty() {
        return Err("所选人物都不存在".to_string());
    }
    let root = game_root(&conn, &rows[0].game_id).map_err(err)?;
    let root_path = PathBuf::from(&root);
    let target = root_path.join(APPEARANCE_TARGET);
    let name_inputs: Vec<(String, String)> = rows
        .iter()
        .map(|row| (row.display_name.clone(), row.package_name.clone()))
        .collect();
    let names = assign_file_names(&name_inputs, &target, false);
    let mut items = Vec::with_capacity(rows.len());
    let mut missing_total = 0usize;
    for (row, name) in rows.iter().zip(names.iter()) {
        let refs_missing = load_missing_refs(&conn, row.id).map_err(err)?;
        missing_total += refs_missing.len();
        items.push(CharacterExportPlanItem {
            character_id: row.id,
            display_name: row.display_name.clone(),
            source_type: row.source_type.clone(),
            package_id: row.package_id,
            package_file_name: row.package_file_name.clone(),
            package_author: row.package_author.clone(),
            package_name: row.package_name.clone(),
            package_version: row.package_version.clone(),
            suggested_file_name: name.clone(),
            refs_missing,
        });
    }
    if missing_total > 0 {
        warnings.push(format!(
            "有 {missing_total} 个引用在资源库中找不到来源包，导出时会保留原 UID 引用，需要在游戏 AddonPackages 中安装对应包才能完整加载。"
        ));
    }
    Ok(CharacterExportPlan {
        game_root: crate::commands::path_to_string(&root_path),
        target_dir: crate::commands::path_to_string(&target),
        // 资源按包内原始相对路径镜像到游戏根（Custom/... 等标准目录）。
        resource_root: crate::commands::path_to_string(&root_path),
        items,
        warnings,
    })
}

#[tauri::command(async)]
pub fn character_export(
    state: State<'_, AppState>,
    character_ids: Vec<i64>,
    overwrite: Option<bool>,
    with_thumbnail: Option<bool>,
    file_name: Option<String>,
) -> Result<CharacterExportReport, String> {
    export_characters(&state, character_ids, overwrite, with_thumbnail, file_name, None)
}

/// 同步预设等内部流程复用导出能力（不含 Tauri 参数包装）。
pub fn export_characters(
    state: &State<'_, AppState>,
    character_ids: Vec<i64>,
    overwrite: Option<bool>,
    with_thumbnail: Option<bool>,
    file_name: Option<String>,
    progress: Option<&dyn Fn(usize, usize, &str)>,
) -> Result<CharacterExportReport, String> {
    let overwrite = overwrite.unwrap_or(false);
    let with_thumbnail = with_thumbnail.unwrap_or(true);
    if character_ids.is_empty() {
        return Err("请选择至少一个人物".to_string());
    }
    let started = Instant::now();
    let mut warnings: Vec<String> = Vec::new();
    let (rows, root, uid_index) = {
        let conn = state.db.lock();
        let mut rows: Vec<ExportCharacter> = Vec::new();
        for character_id in &character_ids {
            match load_character(&conn, *character_id).map_err(err)? {
                Some(row) => rows.push(row),
                None => warnings.push(format!("人物 {character_id} 不存在，已跳过")),
            }
        }
        if rows.is_empty() {
            return Err("所选人物都不存在".to_string());
        }
        let root = game_root(&conn, &rows[0].game_id).map_err(err)?;
        let uid_index = UidIndex::load(&conn, &rows[0].game_id).map_err(err)?;
        (rows, root, uid_index)
    };
    let game_root = PathBuf::from(&root);
    let target_dir = game_root.join(APPEARANCE_TARGET);
    std::fs::create_dir_all(&target_dir)
        .map_err(|error| format!("无法创建导出目录 {}: {error}", target_dir.display()))?;
    let name_inputs: Vec<(String, String)> = rows
        .iter()
        .map(|row| (row.display_name.clone(), row.package_name.clone()))
        .collect();
    let mut names = assign_file_names(&name_inputs, &target_dir, overwrite);
    if rows.len() == 1 {
        if let Some(desired) = file_name.as_deref().map(str::trim).filter(|v| !v.is_empty()) {
            names[0] = resolve_preferred_name(desired, &target_dir, overwrite);
        }
    }

    let mut context = ExportContext {
        uid_index,
        queue: Vec::new(),
        queued: HashSet::new(),
        missing: Vec::new(),
        missing_seen: HashSet::new(),
        copied_files: 0,
        copied_bytes: 0,
        missing_refs: 0,
        warnings: Vec::new(),
    };
    let mut items: Vec<CharacterExportItemReport> = Vec::new();
    let mut exported = 0i64;
    let mut failed = 0i64;

    for (index, (row, name)) in rows.iter().zip(names.iter()).enumerate() {
        if let Some(progress) = progress {
            progress(index, rows.len(), &row.display_name);
        }
        let files_before = context.copied_files;
        let bytes_before = context.copied_bytes;
        let result = export_one(
            state,
            &mut context,
            &target_dir,
            row,
            name,
            with_thumbnail,
        );
        // 每个产物独立：无论成功失败，都要把该人物的资源队列处理完并清空。
        if let Err(error) = &result {
            warnings.push(format!("「{}」导出失败: {error}", row.display_name));
        }
        let pending = context.copy_pending(&game_root);
        if let Err(error) = pending {
            warnings.push(format!("「{}」部分资源复制失败: {error}", row.display_name));
        }
        context.queue.clear();
        context.queued.clear();
        let item_error = result.err();
        if item_error.is_some() {
            failed += 1;
        } else {
            exported += 1;
        }
        items.push(CharacterExportItemReport {
            character_id: row.id,
            file_name: name.clone(),
            path: crate::commands::path_to_string(&target_dir.join(format!("{name}.vap"))),
            error: item_error,
            copied_files: context.copied_files - files_before,
            copied_bytes: context.copied_bytes - bytes_before,
        });
    }

    // 旧版导出把资源放在 Custom/_VamBoxExports，VaM 不会注册那里的条目。
    // 新导出成功后清理掉，避免残留误导（旧预设需重新导出后才能生效）。
    if exported > 0 {
        let legacy_root = game_root.join(EXPORT_ASSET_ROOT);
        if legacy_root.is_dir() {
            match std::fs::remove_dir_all(&legacy_root) {
                Ok(()) => warnings.push(
                    "已清理旧版导出目录 Custom/_VamBoxExports，旧的导出预设需重新导出后使用。"
                        .to_string(),
                ),
                Err(error) => warnings.push(format!(
                    "无法清理旧导出目录 {}: {error}",
                    legacy_root.display()
                )),
            }
        }
    }

    // VaM 只在启动时索引 Custom 下的散装资源；运行中新增的服装/头发/变形文件
    // 不会被识别，加载预设会提示资源缺失、外观与预览不一致，必须重启后生效。
    if exported > 0 && context.copied_files > 0 && vam_running() {
        warnings.push(
            "VaM 正在运行：新导出的服装/头发/变形等文件需要重启 VaM 后才会被识别，\
             否则加载预设会提示资源缺失、外观与预览不一致。"
                .to_string(),
        );
    }

    warnings.extend(context.warnings.iter().cloned());
    warnings.dedup();
    Ok(CharacterExportReport {
        exported,
        skipped: 0,
        failed,
        copied_files: context.copied_files,
        copied_bytes: context.copied_bytes,
        target_dir: crate::commands::path_to_string(&target_dir),
        items,
        missing_refs: context.missing,
        warnings,
        duration_ms: started.elapsed().as_millis() as i64,
    })
}

fn export_one(
    state: &AppState,
    context: &mut ExportContext,
    target_dir: &Path,
    row: &ExportCharacter,
    name: &str,
    with_thumbnail: bool,
) -> Result<(), String> {
    let current = PackageRef {
        id: row.package_id,
        version: row.package_version.clone(),
        zip_path: row.zip_path.clone(),
    };
    let file = File::open(&row.zip_path)
        .map_err(|error| format!("无法打开资源包 {}: {error}", row.zip_path.display()))?;
    let mut archive = ZipArchive::new(file).map_err(err)?;
    let mut paths: HashMap<String, String> = HashMap::new();
    for index in 0..archive.len() {
        let entry = archive.by_index(index).map_err(err)?;
        paths.insert(entry.name().to_ascii_lowercase(), entry.name().to_string());
    }
    let internal = find_entry(&paths, &row.internal_path)
        .ok_or_else(|| format!("包内缺少人物文件: {}", row.internal_path))?;
    let bytes = read_zip_entry(&mut archive, &internal).map_err(err)?;
    let value = parse_value(&bytes).ok_or_else(|| "人物文件不是合法 JSON".to_string())?;
    let storables = extract_storables(&value, &row.source_type, &row.atom_id).map_err(err)?;
    let kept: Vec<Value> = storables.into_iter().filter(keep_storable).collect();
    if kept.is_empty() {
        return Err("人物没有任何可导出的外观数据".to_string());
    }
    let mut document = serde_json::Map::new();
    document.insert("storables".to_string(), Value::Array(kept));
    let mut document = Value::Object(document);
    context.rewrite_value(&mut document, &current);
    let out = serde_json::to_vec(&document).map_err(err)?;
    let vap_path = target_dir.join(format!("{name}.vap"));
    write_if_changed(&vap_path, &out)
        .map_err(|error| format!("无法写入预设 {}: {error}", vap_path.display()))?;

    // 缩略图与人物卡片一致（270 最长边），写为同名 .jpg。
    if with_thumbnail {
        if let Ok(Some(thumb)) = characters::ensure_character_thumbnail_impl(state, row.id) {
            let from = PathBuf::from(&thumb);
            if from.is_file() {
                if let Ok(image) = std::fs::read(&from) {
                    let _ = write_if_changed(&target_dir.join(format!("{name}.jpg")), &image);
                }
            }
        }
    }
    Ok(())
}

/// 内容完全一致时不重写文件，避免每次同步都刷新时间戳、触发 VaM 重新加载。
fn write_if_changed(path: &Path, bytes: &[u8]) -> std::io::Result<bool> {
    if let Ok(existing) = std::fs::read(path) {
        if existing == bytes {
            return Ok(false);
        }
    }
    std::fs::write(path, bytes)?;
    Ok(true)
}

// ---------------------------------------------------------------------------
// 服装自包含导出

#[derive(Debug, Clone)]
pub(crate) struct ClothingAssetSource {
    pub clothing_id: i64,
    pub package_id: i64,
    pub version: String,
    pub zip_path: PathBuf,
    pub internal_path: String,
    pub dest_rel: String,
}

#[derive(Debug, Clone, Default)]
pub(crate) struct ClothingAssetItem {
    pub clothing_id: i64,
    pub dest_rel: String,
    pub error: Option<String>,
    pub copied_files: i64,
    pub copied_bytes: i64,
}

#[derive(Debug, Clone, Default)]
pub(crate) struct ClothingExportBatch {
    pub exported: i64,
    pub failed: i64,
    pub copied_files: i64,
    pub copied_bytes: i64,
    pub missing: Vec<ExportMissingRef>,
    pub warnings: Vec<String>,
    pub items: Vec<ClothingAssetItem>,
}

/// 把服装 `.vam` 及其引用资源导出为自包含散装资源：
/// - 根 `.vam` 写到 `dest_rel`；
/// - 绝对 UID 引用改写为 `SELF:/` 并复制到镜像位置；
/// - 同目录相对引用（.vaj/.vab/贴图）按相对位置一并复制。
pub(crate) fn export_clothing_assets(
    game_root: &str,
    uid_index: UidIndex,
    sources: &[ClothingAssetSource],
) -> ClothingExportBatch {
    let root = PathBuf::from(game_root);
    let mut batch = ClothingExportBatch::default();
    let mut missing_seen: HashSet<(String, String)> = HashSet::new();
    let mut warnings: Vec<String> = Vec::new();

    for source in sources {
        let mut context = ExportContext {
            uid_index: uid_index.clone(),
            queue: Vec::new(),
            queued: HashSet::new(),
            missing: Vec::new(),
            missing_seen: HashSet::new(),
            copied_files: 0,
            copied_bytes: 0,
            missing_refs: 0,
            warnings: Vec::new(),
        };
        let current = PackageRef {
            id: source.package_id,
            version: source.version.clone(),
            zip_path: source.zip_path.clone(),
        };
        let result = export_clothing_one(&root, &mut context, source, &current);
        let pending = context.copy_pending(&root);
        if let Err(error) = pending {
            context
                .warnings
                .push(format!("部分引用资源复制失败: {error}"));
        }
        for missing in context.missing.drain(..) {
            let key = (missing.uid.to_ascii_lowercase(), missing.asset_path.to_ascii_lowercase());
            if missing_seen.insert(key) {
                batch.missing.push(missing);
            }
        }
        warnings.extend(context.warnings.drain(..));
        let item = ClothingAssetItem {
            clothing_id: source.clothing_id,
            dest_rel: source.dest_rel.clone(),
            error: result.err(),
            copied_files: context.copied_files,
            copied_bytes: context.copied_bytes,
        };
        if item.error.is_some() {
            batch.failed += 1;
        } else {
            batch.exported += 1;
        }
        batch.copied_files += item.copied_files;
        batch.copied_bytes += item.copied_bytes;
        batch.items.push(item);
    }

    if batch.copied_files > 0 && vam_running() {
        warnings.push(
            "VaM 正在运行：新同步到 Custom 的服装需要重启 VaM 后才会被识别。".to_string(),
        );
    }
    batch.warnings = warnings;
    batch
}

fn export_clothing_one(
    game_root: &Path,
    context: &mut ExportContext,
    source: &ClothingAssetSource,
    current: &PackageRef,
) -> Result<(), String> {
    let file = File::open(&current.zip_path)
        .map_err(|error| format!("无法打开资源包 {}: {error}", current.zip_path.display()))?;
    let mut archive = ZipArchive::new(file).map_err(err)?;
    let mut names: HashMap<String, String> = HashMap::new();
    for index in 0..archive.len() {
        let entry = archive.by_index(index).map_err(err)?;
        names.insert(entry.name().to_ascii_lowercase(), entry.name().to_string());
    }
    let internal = find_entry(&names, &source.internal_path)
        .ok_or_else(|| format!("包内缺少服装文件: {}", source.internal_path))?;
    let bytes = read_zip_entry(&mut archive, &internal).map_err(err)?;
    let mut value = parse_value(&bytes).ok_or_else(|| "服装文件不是合法 JSON".to_string())?;
    context.rewrite_value(&mut value, current);
    context.collect_sibling_refs(
        &value,
        &parent_dir(&source.internal_path),
        &parent_dir(&source.dest_rel),
        current,
        &names,
    );
    let out = serde_json::to_vec(&value).map_err(err)?;
    let dest = game_root.join(&source.dest_rel);
    if let Some(parent) = dest.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|error| format!("无法创建目录 {}: {error}", parent.display()))?;
    }
    write_if_changed(&dest, &out)
        .map_err(|error| format!("无法写入服装文件 {}: {error}", dest.display()))?;
    let task = CopyTask {
        package: current.clone(),
        asset_path: source.internal_path.clone(),
        dest_rel: source.dest_rel.clone(),
    };
    context.queue_companions(current, &task, &names);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn relocate_imported_dest_moves_addonpackage_images() {
        assert_eq!(
            relocate_imported_dest("AddonPackages/纹理/faceD.png".to_string()),
            "Custom/Atom/Person/Textures/Imported/纹理/faceD.png"
        );
        assert_eq!(
            relocate_imported_dest("Custom/Atom/Person/Textures/a.png".to_string()),
            "Custom/Atom/Person/Textures/a.png"
        );
        assert_eq!(
            relocate_imported_dest("AddonPackages/a/b.vam".to_string()),
            "AddonPackages/a/b.vam"
        );
        assert_eq!(
            relocate_imported_dest("1728735982/faceD.png".to_string()),
            "Custom/Atom/Person/Textures/Imported/1728735982/faceD.png"
        );
    }

    #[test]
    fn write_if_changed_skips_identical_content() {
        let dir = std::env::temp_dir().join(format!(
            "vam-write-if-changed-{}",
            std::process::id()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("Preset_x.vap");
        assert!(write_if_changed(&path, b"one").unwrap());
        assert!(!write_if_changed(&path, b"one").unwrap());
        assert!(write_if_changed(&path, b"two").unwrap());
        assert_eq!(std::fs::read(&path).unwrap(), b"two");
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn self_ref_uses_scheme_separator() {
        let text = self_ref("Custom/Hair/Female/a.b/h/h.vam");
        assert_eq!(text, "SELF:/Custom/Hair/Female/a.b/h/h.vam");
        assert_eq!(
            split_reference(&text),
            Some(("SELF", "Custom/Hair/Female/a.b/h/h.vam"))
        );
    }

    #[test]
    fn asset_dest_mirrors_package_layout() {
        // VaM 只扫描标准目录注册散装条目，导出必须按包内原始相对路径镜像。
        assert_eq!(
            mirror_dest("Custom/Hair/Female/callimohu/pkp/pkp.vam").as_deref(),
            Some("Custom/Hair/Female/callimohu/pkp/pkp.vam")
        );
        assert_eq!(
            mirror_dest("Custom/Atom/Person/Morphs/female/a/a.vmi").as_deref(),
            Some("Custom/Atom/Person/Morphs/female/a/a.vmi")
        );
        assert_eq!(mirror_dest("../evil"), None);
    }

    #[test]
    fn morph_deltas_companion_keeps_dir_and_stem() {
        // .vmi 的形变数据在同目录同名 .vmb；缺它 VaM 会整体跳过该变形导入。
        let mut context = ExportContext {
            uid_index: UidIndex {
                by_prefix: HashMap::new(),
            },
            queue: Vec::new(),
            queued: HashSet::new(),
            missing: Vec::new(),
            missing_seen: HashSet::new(),
            copied_files: 0,
            copied_bytes: 0,
            missing_refs: 0,
            warnings: Vec::new(),
        };
        let package = PackageRef {
            id: 1,
            version: "1".to_string(),
            zip_path: PathBuf::new(),
        };
        let task = CopyTask {
            package: package.clone(),
            asset_path: "Custom/Atom/Person/Morphs/female/Hip_Reloaded/Hip Diameter.vmi".to_string(),
            dest_rel: "Custom/Atom/Person/Morphs/female/Hip_Reloaded/Hip Diameter.vmi".to_string(),
        };
        let mut names = HashMap::new();
        names.insert(
            "custom/atom/person/morphs/female/hip_reloaded/hip diameter.vmb".to_string(),
            "Custom/Atom/Person/Morphs/female/Hip_Reloaded/Hip Diameter.vmb".to_string(),
        );
        context.queue_morph_deltas(&package, &task, &names);
        assert_eq!(context.queue.len(), 1);
        assert_eq!(
            context.queue[0].dest_rel,
            "Custom/Atom/Person/Morphs/female/Hip_Reloaded/Hip Diameter.vmb"
        );
    }

    #[test]
    fn exports_clothing_vam_and_referenced_assets_self_contained() {
        use std::io::Write;
        use zip::write::SimpleFileOptions;
        use zip::ZipWriter;

        let unique = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = std::env::temp_dir().join(format!("vam-clothing-export-{unique}"));
        let game_root = root.join("game");
        std::fs::create_dir_all(&game_root).unwrap();
        let zip_path = root.join("A.1.var");
        {
            let file = File::create(&zip_path).unwrap();
            let mut zip = ZipWriter::new(file);
            let options = SimpleFileOptions::default();
            zip.start_file(
                "Custom/Clothing/Female/Author/Pack/item.vam",
                options,
            )
            .unwrap();
            zip.write_all(
                br#"{"itemType":"ClothingFemale","uid":"a:item","displayName":"Item","tags":"Eye,Head","texture":"Author.Pack.1:/Custom/Clothing/Female/Author/Pack/tex.png"}"#,
            )
            .unwrap();
            zip.start_file(
                "Custom/Clothing/Female/Author/Pack/item.vaj",
                options,
            )
            .unwrap();
            zip.write_all(
                br#"{"texture":"Author.Pack.1:/Custom/Clothing/Female/Author/Pack/tex2.png"}"#,
            )
            .unwrap();
            zip.start_file("Custom/Clothing/Female/Author/Pack/tex.png", options)
                .unwrap();
            zip.write_all(b"png-1").unwrap();
            zip.start_file("Custom/Clothing/Female/Author/Pack/tex2.png", options)
                .unwrap();
            zip.write_all(b"png-2").unwrap();
            zip.finish().unwrap();
        }

        let mut by_prefix = HashMap::new();
        by_prefix.insert(
            "author.pack".to_string(),
            vec![PackageRef {
                id: 1,
                version: "1".to_string(),
                zip_path: zip_path.clone(),
            }],
        );
        let uid_index = UidIndex { by_prefix };
        let dest_rel = "Custom/Clothing/Female/VaMManager/Author/Pack/item.vam";
        let source = ClothingAssetSource {
            clothing_id: 1,
            package_id: 1,
            version: "1".to_string(),
            zip_path,
            internal_path: "Custom/Clothing/Female/Author/Pack/item.vam".to_string(),
            dest_rel: dest_rel.to_string(),
        };
        let batch = export_clothing_assets(
            &game_root.to_string_lossy(),
            uid_index,
            &[source],
        );
        assert_eq!(batch.exported, 1);
        assert_eq!(batch.failed, 0);
        assert!(batch.copied_files > 0);

        let written = std::fs::read_to_string(game_root.join(dest_rel)).unwrap();
        assert!(written.contains("SELF:/Custom/Clothing/Female/Author/Pack/tex.png"));
        assert!(game_root
            .join("Custom/Clothing/Female/VaMManager/Author/Pack/item.vaj")
            .is_file());
        let vaj = std::fs::read_to_string(
            game_root.join("Custom/Clothing/Female/VaMManager/Author/Pack/item.vaj"),
        )
        .unwrap();
        assert!(vaj.contains("SELF:/Custom/Clothing/Female/Author/Pack/tex2.png"));
        assert!(game_root
            .join("Custom/Clothing/Female/Author/Pack/tex.png")
            .is_file());
        assert!(game_root
            .join("Custom/Clothing/Female/Author/Pack/tex2.png")
            .is_file());

        std::fs::remove_dir_all(&root).ok();
    }
}
