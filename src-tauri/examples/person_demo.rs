//! 人物抽取演示程序（只读）：从一个 .var 包中解析外观预设 (.vap)，
//! 输出人物预览图与 Markdown 属性文件，供方案评审使用。
//!
//! 用法：
//!   cargo run --release --example person_demo -- [var路径] [输出目录] [data.db路径]

use std::collections::HashMap;
use std::fs::{self, File};
use std::io::Read;
use std::path::{Path, PathBuf};

use anyhow::{bail, Context, Result};
use rusqlite::{Connection, OpenFlags};
use serde_json::Value;
use zip::ZipArchive;

const DEFAULT_VAR: &str = r"C:\VaM\AddonPackages\Author.Package.1.var";
const DEFAULT_OUT: &str = r"C:\VaM-Manager\person-demo";
const DEFAULT_DB: &str = r"C:\VaM-Manager\data\data.db";

const MAX_ENTRY_SIZE: u64 = 100 * 1024 * 1024;

fn main() -> Result<()> {
    let args: Vec<String> = std::env::args().collect();
    let var_path = args
        .get(1)
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(DEFAULT_VAR));
    let out_dir = args
        .get(2)
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(DEFAULT_OUT));
    let db_path = args
        .get(3)
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(DEFAULT_DB));
    fs::create_dir_all(&out_dir)?;

    let mut archive = ZipArchive::new(
        File::open(&var_path).with_context(|| format!("无法打开包: {}", var_path.display()))?,
    )?;
    let mut paths = HashMap::new();
    for index in 0..archive.len() {
        let entry = archive.by_index(index)?;
        paths.insert(entry.name().to_ascii_lowercase(), entry.name().to_string());
    }

    let preset_key = paths
        .keys()
        .filter(|key| {
            key.starts_with("custom/atom/person/appearance/") && key.ends_with(".vap")
        })
        .min()
        .cloned()
        .context("包内没有 Custom/Atom/Person/Appearance/*.vap 外观预设")?;
    let preset_path = paths[&preset_key].clone();

    let preset_bytes = read_entry(&mut archive, &preset_path)?;
    let preset: Value = parse_json(&preset_bytes)?;
    let geometry = preset
        .get("storables")
        .and_then(Value::as_array)
        .and_then(|storables| storables.iter().find(|s| s.get("id").and_then(Value::as_str) == Some("geometry")))
        .context(".vap 内缺少 geometry storable")?;

    let character_value = geometry
        .get("character")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    let morphs = geometry
        .get("morphs")
        .and_then(Value::as_array)
        .map(|items| parse_morphs(items))
        .unwrap_or_default();
    let clothing = geometry
        .get("clothing")
        .and_then(Value::as_array)
        .map(|items| parse_items(items))
        .unwrap_or_default();
    let hair = geometry
        .get("hair")
        .and_then(Value::as_array)
        .map(|items| parse_items(items))
        .unwrap_or_default();
    let (gender, gender_signal) = classify_gender(&character_value, &clothing, &hair);

    let meta = paths
        .get("meta.json")
        .map(|name| read_entry(&mut archive, name))
        .transpose()?
        .and_then(|bytes| parse_json(&bytes).ok())
        .unwrap_or(Value::Null);

    let preset_stem = Path::new(&preset_path)
        .file_stem()
        .map(|value| value.to_string_lossy().to_string())
        .unwrap_or_default();
    let preview = resolve_preview(&mut archive, &paths, &preset_path, &preset_stem);

    let installed = load_installed(&db_path).unwrap_or_default();
    let deps = collect_dependencies(&meta, &clothing, &hair);

    let stem = if preset_stem.is_empty() {
        "character".to_string()
    } else {
        preset_stem.clone()
    };
    let (preview_name, preview_dims) = write_preview(&out_dir, &stem, preview.as_ref())?;
    let markdown = render_markdown(
        &var_path,
        &preset_path,
        gender,
        &gender_signal,
        &morphs,
        &clothing,
        &hair,
        &deps,
        &installed,
        &meta,
        &preview_name,
        preview_dims,
    );
    let md_path = out_dir.join("character.md");
    fs::write(&md_path, markdown)?;

    println!("包文件: {}", var_path.display());
    println!("人物预设: {preset_path}");
    println!("性别判定: {gender}（{gender_signal}）");
    println!("Morph: {} 项记录 / {} 项非零", morphs.len(), morphs.iter().filter(|m| m.nonzero).count());
    println!("服装: {} 项启用，头发: {} 项启用", clothing.iter().filter(|i| i.enabled).count(), hair.iter().filter(|i| i.enabled).count());
    println!("预览: {preview_name} {preview_dims:?}");
    println!("输出目录: {}", out_dir.display());
    Ok(())
}

fn read_entry(archive: &mut ZipArchive<File>, name: &str) -> Result<Vec<u8>> {
    let mut entry = archive
        .by_name(name)
        .with_context(|| format!("包内缺少条目: {name}"))?;
    if entry.size() > MAX_ENTRY_SIZE {
        bail!("条目过大，跳过: {name} ({} bytes)", entry.size());
    }
    let mut buffer = Vec::with_capacity(entry.size() as usize);
    entry.read_to_end(&mut buffer)?;
    Ok(buffer)
}

/// 两级容错：先按标准 JSON 解析；失败后去掉 BOM 与控制字符再试一次。
fn parse_json(bytes: &[u8]) -> Result<Value> {
    let bytes = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF][..]).unwrap_or(bytes);
    match serde_json::from_slice(bytes) {
        Ok(value) => Ok(value),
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

fn classify_gender(character: &str, clothing: &[Item], hair: &[Item]) -> (&'static str, String) {
    let lower = character.to_ascii_lowercase();
    if lower.contains("futa") {
        return ("扶他", format!("character = {character:?}"));
    }
    if lower.starts_with("female") {
        return ("女", format!("character = {character:?}"));
    }
    if lower.starts_with("male") {
        return ("男", format!("character = {character:?}"));
    }
    // character 可能是自定义基底名（如 Simone），用服装/头发路径中的性别目录交叉判定。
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
    if female > male {
        (
            "女（推断）",
            format!("character = {character:?}，服装/头发路径命中 Female ×{female}"),
        )
    } else if male > female {
        (
            "男（推断）",
            format!("character = {character:?}，服装/头发路径命中 Male ×{male}"),
        )
    } else if character.is_empty() {
        ("未知（未声明）", "包内无性别信号".to_string())
    } else {
        (
            "未知",
            format!("character = {character:?}，服装/头发路径无性别信号"),
        )
    }
}

fn parse_morphs(items: &[Value]) -> Vec<Morph> {
    items
        .iter()
        .map(|item| {
            let name = item
                .get("name")
                .or_else(|| item.get("uid"))
                .and_then(Value::as_str)
                .unwrap_or("?")
                .to_string();
            let value = item
                .get("value")
                .map(value_as_f64)
                .unwrap_or(0.0);
            Morph {
                name,
                value,
                nonzero: value.abs() > 1e-4,
            }
        })
        .collect()
}

struct Morph {
    name: String,
    value: f64,
    nonzero: bool,
}

struct Item {
    display: String,
    uid: Option<String>,
    path: Option<String>,
    enabled: bool,
}

fn parse_items(items: &[Value]) -> Vec<Item> {
    items.iter().map(parse_item).collect()
}

fn parse_item(item: &Value) -> Item {
    let raw_id = item.get("id").and_then(Value::as_str).unwrap_or("");
    let internal = item
        .get("internalId")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    let (uid, path) = match raw_id.split_once(":/") {
        Some((uid, path)) => (Some(uid.to_string()), Some(path.to_string())),
        None => (None, None),
    };
    let display = if !internal.is_empty() {
        internal
    } else if let Some(uid) = &uid {
        format!("{uid}:/{}", path.clone().unwrap_or_default())
    } else {
        raw_id.to_string()
    };
    Item {
        display,
        uid,
        path,
        enabled: value_is_true(item.get("enabled")),
    }
}

fn value_is_true(value: Option<&Value>) -> bool {
    match value {
        Some(Value::Bool(flag)) => *flag,
        Some(Value::String(text)) => text.eq_ignore_ascii_case("true") || text == "1",
        Some(Value::Number(number)) => number.as_f64().map(|v| v != 0.0).unwrap_or(false),
        _ => false,
    }
}

fn value_as_f64(value: &Value) -> f64 {
    match value {
        Value::Number(number) => number.as_f64().unwrap_or(0.0),
        Value::String(text) => text.trim().parse().unwrap_or(0.0),
        _ => 0.0,
    }
}

struct Dependency {
    uid: String,
    sources: Vec<String>,
}

fn collect_dependencies(meta: &Value, clothing: &[Item], hair: &[Item]) -> Vec<Dependency> {
    let mut map: HashMap<String, Vec<String>> = HashMap::new();
    if let Some(deps) = meta.get("dependencies").and_then(Value::as_object) {
        for uid in deps.keys() {
            map.entry(uid.clone()).or_default().push("meta.json".to_string());
        }
    }
    for (label, items) in [("服装", clothing), ("头发", hair)] {
        for item in items {
            if let Some(uid) = &item.uid {
                map.entry(uid.clone())
                    .or_default()
                    .push(format!("{label}: {}", item.display));
            }
        }
    }
    let mut deps: Vec<Dependency> = map
        .into_iter()
        .map(|(uid, sources)| Dependency { uid, sources })
        .collect();
    deps.sort_by(|a, b| a.uid.to_lowercase().cmp(&b.uid.to_lowercase()));
    deps
}

/// 已安装包索引：小写 "作者.包名" -> "作者.包名.版本"。
fn load_installed(db_path: &Path) -> Result<HashMap<String, String>> {
    if !db_path.is_file() {
        return Ok(HashMap::new());
    }
    let conn = Connection::open_with_flags(db_path, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    let mut stmt = conn.prepare("SELECT author, package_name, version FROM packages WHERE status = 'ok'")?;
    let rows = stmt.query_map([], |row| {
        Ok((
            row.get::<_, String>(0)?,
            row.get::<_, String>(1)?,
            row.get::<_, String>(2)?,
        ))
    })?;
    let mut map = HashMap::new();
    for row in rows {
        let (author, name, version) = row?;
        if author.is_empty() || name.is_empty() {
            continue;
        }
        map.insert(
            format!("{author}.{name}").to_ascii_lowercase(),
            format!("{author}.{name}.{version}"),
        );
    }
    Ok(map)
}

fn resolve_installed<'a>(
    uid: &str,
    installed: &'a HashMap<String, String>,
) -> Option<&'a String> {
    let reference = uid.split(":/").next().unwrap_or(uid);
    // UID 形态为 作者.包名.版本；从最长前缀开始匹配已安装的 "作者.包名"。
    for (position, _) in reference.match_indices('.').rev() {
        let key = &reference[..position];
        if let Some(found) = installed.get(&key.to_ascii_lowercase()) {
            return Some(found);
        }
    }
    None
}

struct Preview {
    name: String,
    bytes: Vec<u8>,
}

const IMAGE_EXTS: [&str; 4] = ["jpg", "jpeg", "png", "webp"];

fn resolve_preview(
    archive: &mut ZipArchive<File>,
    paths: &HashMap<String, String>,
    preset_path: &str,
    stem: &str,
) -> Option<Preview> {
    let dir = preset_path.rsplit_once('/').map(|(dir, _)| dir).unwrap_or("");
    for ext in IMAGE_EXTS {
        let key = format!("{}/{}.{}", dir, stem, ext).to_ascii_lowercase();
        if let Some(original) = paths.get(&key) {
            if let Ok(bytes) = read_entry(archive, original) {
                return Some(Preview {
                    name: original.clone(),
                    bytes,
                });
            }
        }
    }
    // 同目录兜底：preview / thumb / cover 关键词。
    let mut candidates: Vec<&String> = paths
        .iter()
        .filter(|(key, _)| {
            let Some((key_dir, file)) = key.rsplit_once('/') else {
                return false;
            };
            key_dir.eq_ignore_ascii_case(dir)
                && IMAGE_EXTS.iter().any(|ext| file.ends_with(&format!(".{ext}")))
                && ["preview", "thumb", "cover"].iter().any(|word| file.contains(word))
        })
        .map(|(_, original)| original)
        .collect();
    candidates.sort();
    for original in candidates {
        if let Ok(bytes) = read_entry(archive, original) {
            return Some(Preview {
                name: original.clone(),
                bytes,
            });
        }
    }
    None
}

fn write_preview(
    out_dir: &Path,
    stem: &str,
    preview: Option<&Preview>,
) -> Result<(String, Option<(u32, u32)>)> {
    let Some(preview) = preview else {
        return Ok(("（包内未找到预览图）".to_string(), None));
    };
    let lower = preview.name.to_ascii_lowercase();
    let extension = if lower.ends_with(".png") {
        "png"
    } else if lower.ends_with(".webp") {
        "webp"
    } else {
        "jpg"
    };
    let file_name = format!("{stem}_preview.{extension}");
    let target = out_dir.join(&file_name);
    fs::write(&target, &preview.bytes)?;
    let dimensions = image::ImageReader::open(&target)
        .ok()
        .and_then(|reader| reader.with_guessed_format().ok())
        .and_then(|reader| reader.into_dimensions().ok());
    Ok((file_name, dimensions))
}

#[allow(clippy::too_many_arguments)]
fn render_markdown(
    var_path: &Path,
    preset_path: &str,
    gender: &str,
    gender_signal: &str,
    morphs: &[Morph],
    clothing: &[Item],
    hair: &[Item],
    deps: &[Dependency],
    installed: &HashMap<String, String>,
    meta: &Value,
    preview_name: &str,
    preview_dims: Option<(u32, u32)>,
) -> String {
    let mut md = String::new();
    let preset_stem = Path::new(preset_path)
        .file_stem()
        .map(|value| value.to_string_lossy().to_string())
        .unwrap_or_default();
    let file_name = var_path
        .file_name()
        .map(|value| value.to_string_lossy().to_string())
        .unwrap_or_default();
    let creator = meta
        .get("creatorName")
        .and_then(Value::as_str)
        .unwrap_or("");
    let package_name = meta
        .get("packageName")
        .and_then(Value::as_str)
        .unwrap_or("");
    let license = meta
        .get("licenseType")
        .and_then(Value::as_str)
        .unwrap_or("");
    let program = meta
        .get("programVersion")
        .and_then(Value::as_str)
        .unwrap_or("");
    let nonzero = morphs.iter().filter(|m| m.nonzero).count();

    md.push_str(&format!("# 人物：{preset_stem}\n\n"));
    md.push_str(&format!(
        "> 来源：外观预设 (.vap) · 归属资源包 `{file_name}`\n\n"
    ));

    md.push_str("## 归属资源包\n\n| 项 | 值 |\n| --- | --- |\n");
    md.push_str(&format!("| 包文件名 | `{file_name}` |\n"));
    md.push_str(&format!("| 作者 / 包名 | {creator} / {package_name} |\n"));
    md.push_str(&format!("| 文件位置 | `{}` |\n", var_path.display()));
    md.push_str(&format!("| 包内路径 | `{preset_path}` |\n"));
    md.push_str(&format!(
        "| 元数据 | 许可 {license}，制作于 VaM {program} |\n\n"
    ));

    md.push_str("## 人物属性\n\n");
    md.push_str(&format!("- 性别判定：**{gender}**（{gender_signal}）\n"));
    md.push_str(&format!(
        "- Morph：记录 {} 项，其中非默认（非零）{} 项\n",
        morphs.len(),
        nonzero
    ));
    md.push_str(&format!(
        "- 服装：{} 项启用 / {} 项引用\n",
        clothing.iter().filter(|i| i.enabled).count(),
        clothing.len()
    ));
    md.push_str(&format!(
        "- 头发：{} 项启用 / {} 项引用\n\n",
        hair.iter().filter(|i| i.enabled).count(),
        hair.len()
    ));

    let mut top: Vec<&Morph> = morphs.iter().filter(|m| m.nonzero).collect();
    top.sort_by(|a, b| b.value.abs().partial_cmp(&a.value.abs()).unwrap_or(std::cmp::Ordering::Equal));
    if !top.is_empty() {
        md.push_str("### 非零 Morph 变化最大的 10 项\n\n| Morph | 值 |\n| --- | --- |\n");
        for morph in top.iter().take(10) {
            md.push_str(&format!("| {} | {:.3} |\n", morph.name, morph.value));
        }
        md.push('\n');
    }

    md.push_str("### 服装 / 头发引用\n\n");
    for (label, items) in [("服装", clothing), ("头发", hair)] {
        md.push_str(&format!("**{label}**\n\n"));
        for item in items.iter().filter(|item| item.enabled) {
            match (&item.uid, &item.path) {
                (Some(uid), Some(path)) => {
                    md.push_str(&format!("- `{uid}` : `{path}`\n"));
                }
                _ => md.push_str(&format!("- {}（非打包资源）\n", item.display)),
            }
        }
        md.push('\n');
    }

    if !deps.is_empty() {
        md.push_str("## 依赖校验（对照当前已安装资源库）\n\n");
        md.push_str("| 依赖包 UID | 引用来源 | 状态 |\n| --- | --- | --- |\n");
        for dep in deps {
            let status = match resolve_installed(&dep.uid, installed) {
                Some(found) => format!("已安装：`{found}`"),
                None => "**缺失**".to_string(),
            };
            md.push_str(&format!(
                "| `{}` | {} | {} |\n",
                dep.uid,
                dep.sources.first().cloned().unwrap_or_default(),
                status
            ));
        }
        md.push('\n');
    }

    md.push_str("## 预览图\n\n");
    if preview_name.starts_with('（') {
        md.push_str("- 包内未找到同名/关键词预览图（真实开发时会回退到包封面）。\n");
    } else {
        let size = preview_dims
            .map(|(w, h)| format!("{w}×{h}"))
            .unwrap_or_else(|| "尺寸未知".to_string());
        md.push_str(&format!("- 文件：`{preview_name}`（{size}，包内同名图片）\n\n"));
        md.push_str(&format!("![人物预览]({preview_name})\n"));
    }
    md.push_str("\n---\n\n_由 person_demo 演示程序生成：只读解析 .var，未修改任何包文件。_\n");
    md
}
