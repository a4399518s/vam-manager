//! 服装库：从包内 `Custom/Clothing/**/*.vam`（兼容旧目录 `Custom/Atom/Person/Clothing`）
//! 抽取服装条目。标签直接读取 `.vam` 的 `tags` 字段，并按 VaM 游戏内的
//! 「局部标签 / 种类标签 / 其它标签」三组结构归类；与包级标签系统完全独立。

use std::collections::hash_map::DefaultHasher;
use std::collections::{HashMap, HashSet};
use std::fs::File;
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Instant;

use anyhow::{Context, Result};
use chrono::Utc;
use rayon::prelude::*;
use rusqlite::{params, Connection, OptionalExtension};
use serde::Serialize;
use serde_json::Value;
use tauri::{AppHandle, Emitter, State};
use zip::ZipArchive;

use crate::character_export;
use crate::commands::{package_abs_path, path_to_string};
use crate::scanner;
use crate::state::{AppState, Db};

const MAX_ITEM_SIZE: u64 = 10 * 1024 * 1024;
const INDEX_THREADS: usize = 3;
const INDEX_CHUNK: usize = 24;
const IMAGE_EXTS: [&str; 4] = ["jpg", "jpeg", "png", "webp"];

// ---------------------------------------------------------------------------
// VaM 服装标签结构

#[derive(Clone, Copy)]
struct TagDef {
    key: &'static str,
    label: &'static str,
}

/// 局部标签：VaM 服装筛选器中的身体部位。
const BODY_TAGS: [TagDef; 9] = [
    TagDef { key: "arm", label: "手臂" },
    TagDef { key: "foot", label: "脚" },
    TagDef { key: "fullbody", label: "全身" },
    TagDef { key: "hand", label: "手" },
    TagDef { key: "head", label: "头部" },
    TagDef { key: "hip", label: "臀部" },
    TagDef { key: "leg", label: "腿部" },
    TagDef { key: "neck", label: "颈部" },
    TagDef { key: "torso", label: "躯干" },
];

/// 种类标签：VaM 服装筛选器中的服装类型。
const TYPE_TAGS: [TagDef; 21] = [
    TagDef { key: "accessory", label: "饰品" },
    TagDef { key: "bodysuit", label: "紧身连体衣裤" },
    TagDef { key: "bottom", label: "下装" },
    TagDef { key: "bra", label: "胸罩" },
    TagDef { key: "dress", label: "连衣裙" },
    TagDef { key: "glasses", label: "眼镜" },
    TagDef { key: "gloves", label: "手套" },
    TagDef { key: "hat", label: "帽子" },
    TagDef { key: "jewelry", label: "首饰" },
    TagDef { key: "mask", label: "面具" },
    TagDef { key: "panties", label: "内裤" },
    TagDef { key: "pants", label: "裤子" },
    TagDef { key: "shirt", label: "衬衫" },
    TagDef { key: "shoes", label: "鞋子" },
    TagDef { key: "shorts", label: "短裤" },
    TagDef { key: "skirt", label: "女裙" },
    TagDef { key: "socks", label: "短袜" },
    TagDef { key: "stockings", label: "长袜" },
    TagDef { key: "sweater", label: "毛衣" },
    TagDef { key: "top", label: "上衣" },
    TagDef { key: "underwear", label: "内衣" },
];

/// 其它标签中文注释。命中后界面显示「英文（中文）」，未命中的专有名词保留原文。
const OTHER_TAGS: &[TagDef] = &[
    TagDef { key: "piercing", label: "穿刺饰品" },
    TagDef { key: "eye", label: "眼部" },
    TagDef { key: "eyes", label: "眼部" },
    TagDef { key: "lingerie", label: "情趣内衣" },
    TagDef { key: "makeup", label: "妆容" },
    TagDef { key: "makeups", label: "妆容" },
    TagDef { key: "fantasy", label: "奇幻" },
    TagDef { key: "cum", label: "精液" },
    TagDef { key: "casual", label: "休闲" },
    TagDef { key: "bdsm", label: "性虐待" },
    TagDef { key: "costume", label: "角色扮演" },
    TagDef { key: "costumes", label: "角色扮演" },
    TagDef { key: "heels", label: "高跟鞋" },
    TagDef { key: "heel", label: "高跟鞋" },
    TagDef { key: "formal", label: "礼服" },
    TagDef { key: "swimwear", label: "泳装" },
    TagDef { key: "swimsuit", label: "泳装" },
    TagDef { key: "swim", label: "泳装" },
    TagDef { key: "variation", label: "变体" },
    TagDef { key: "hair", label: "头发" },
    TagDef { key: "cc", label: "自定义" },
    TagDef { key: "summer", label: "夏日" },
    TagDef { key: "lace", label: "蕾丝" },
    TagDef { key: "cyberpunk", label: "赛博朋克" },
    TagDef { key: "boots", label: "靴子" },
    TagDef { key: "boot", label: "靴子" },
    TagDef { key: "earring", label: "耳环" },
    TagDef { key: "earrings", label: "耳环" },
    TagDef { key: "gold", label: "金色" },
    TagDef { key: "cosplay", label: "角色扮演" },
    TagDef { key: "jacket", label: "夹克" },
    TagDef { key: "fx", label: "特效" },
    TagDef { key: "belt", label: "腰带" },
    TagDef { key: "adjustable", label: "可调节" },
    TagDef { key: "sport", label: "运动" },
    TagDef { key: "sports", label: "运动" },
    TagDef { key: "bikini", label: "比基尼" },
    TagDef { key: "geoshell", label: "几何壳" },
    TagDef { key: "collar", label: "项圈" },
    TagDef { key: "bondage", label: "束缚" },
    TagDef { key: "tie", label: "领带" },
    TagDef { key: "streetwear", label: "街头风" },
    TagDef { key: "slippers", label: "拖鞋" },
    TagDef { key: "wet", label: "湿身" },
    TagDef { key: "pearl", label: "珍珠" },
    TagDef { key: "saliva", label: "唾液" },
    TagDef { key: "lipstick", label: "口红" },
    TagDef { key: "kinky", label: "情趣" },
    TagDef { key: "valentine", label: "情人节" },
    TagDef { key: "ring", label: "戒指" },
    TagDef { key: "office", label: "办公室" },
    TagDef { key: "necklace", label: "项链" },
    TagDef { key: "long", label: "长款" },
    TagDef { key: "jeans", label: "牛仔裤" },
    TagDef { key: "gag", label: "口塞" },
    TagDef { key: "anime", label: "动漫" },
    TagDef { key: "workout", label: "健身" },
    TagDef { key: "work out", label: "健身" },
    TagDef { key: "mouth", label: "口部" },
    TagDef { key: "mark", label: "标记" },
    TagDef { key: "japanese", label: "日式" },
    TagDef { key: "cuff", label: "束缚环" },
    TagDef { key: "tattoo", label: "纹身" },
    TagDef { key: "short", label: "短款" },
    TagDef { key: "schoolgirl", label: "女学生" },
    TagDef { key: "nightwear", label: "睡衣" },
    TagDef { key: "manicure nails", label: "美甲" },
    TagDef { key: "nail", label: "指甲" },
    TagDef { key: "korean", label: "韩式" },
    TagDef { key: "kawaii", label: "可爱" },
    TagDef { key: "kawai", label: "可爱" },
    TagDef { key: "harness", label: "束带" },
    TagDef { key: "goth", label: "哥特" },
    TagDef { key: "corset", label: "束胸" },
    TagDef { key: "clothing", label: "服装" },
    TagDef { key: "cloth", label: "布料" },
    TagDef { key: "bodyglove", label: "紧身衣" },
    TagDef { key: "body glove", label: "紧身衣" },
    TagDef { key: "uniform", label: "制服" },
    TagDef { key: "toy", label: "玩具" },
    TagDef { key: "torn", label: "破损" },
    TagDef { key: "thong", label: "丁字裤" },
    TagDef { key: "thigh", label: "大腿" },
    TagDef { key: "thighhighs", label: "过膝袜" },
    TagDef { key: "tanktop", label: "背心" },
    TagDef { key: "tank top", label: "背心" },
    TagDef { key: "suit", label: "套装" },
    TagDef { key: "sneakers", label: "运动鞋" },
    TagDef { key: "sneaker", label: "运动鞋" },
    TagDef { key: "sleeves", label: "袖子" },
    TagDef { key: "sleeve", label: "袖子" },
    TagDef { key: "skinglove", label: "皮肤手套" },
    TagDef { key: "simple", label: "简约" },
    TagDef { key: "shiny", label: "亮面" },
    TagDef { key: "pantyhose", label: "连裤袜" },
    TagDef { key: "noble", label: "贵族" },
    TagDef { key: "metal", label: "金属" },
    TagDef { key: "lips", label: "嘴唇" },
    TagDef { key: "leggings", label: "打底裤" },
    TagDef { key: "headset", label: "耳机" },
    TagDef { key: "denim", label: "牛仔" },
    TagDef { key: "cloak", label: "斗篷" },
    TagDef { key: "catsuit", label: "紧身衣" },
    TagDef { key: "belly", label: "腹部" },
    TagDef { key: "back", label: "背部" },
    TagDef { key: "apron", label: "围裙" },
    TagDef { key: "ankle", label: "脚踝" },
    TagDef { key: "ankles", label: "脚踝" },
    TagDef { key: "wrist", label: "手腕" },
    TagDef { key: "wrists", label: "手腕" },
    TagDef { key: "worker", label: "工人" },
    TagDef { key: "weapon", label: "武器" },
    TagDef { key: "trousers", label: "长裤" },
    TagDef { key: "tribal", label: "部落风" },
    TagDef { key: "teddy", label: "连体内衣" },
    TagDef { key: "sweatshirt", label: "卫衣" },
    TagDef { key: "sweat shirt", label: "卫衣" },
    TagDef { key: "suspenders", label: "吊带" },
    TagDef { key: "stone", label: "石头" },
    TagDef { key: "sportwear", label: "运动装" },
    TagDef { key: "satin", label: "缎面" },
    TagDef { key: "sandals", label: "凉鞋" },
    TagDef { key: "reflection", label: "反射" },
    TagDef { key: "pumps", label: "高跟鞋" },
    TagDef { key: "watch", label: "手表" },
    TagDef { key: "pm watch", label: "手表" },
    TagDef { key: "pm pants open", label: "裤子敞开" },
    TagDef { key: "pm pants close", label: "裤子闭合" },
    TagDef { key: "pm lowharness", label: "低腰束带" },
    TagDef { key: "pm headset", label: "耳机" },
    TagDef { key: "playsuit", label: "连体短裤" },
    TagDef { key: "pasties", label: "乳贴" },
    TagDef { key: "panty crotchless", label: "开裆内裤" },
    TagDef { key: "crotchless", label: "开裆" },
    TagDef { key: "overall", label: "背带裤" },
    TagDef { key: "outerwear", label: "外套" },
    TagDef { key: "nipples", label: "乳头" },
    TagDef { key: "moles", label: "痣" },
    TagDef { key: "loosesocks", label: "堆堆袜" },
    TagDef { key: "loose socks", label: "堆堆袜" },
    TagDef { key: "leotard", label: "紧身连衣裤" },
    TagDef { key: "kouzhao", label: "口罩" },
    TagDef { key: "knife", label: "刀" },
    TagDef { key: "king", label: "国王" },
    TagDef { key: "horn", label: "角" },
    TagDef { key: "hood", label: "兜帽" },
    TagDef { key: "holster", label: "枪套" },
    TagDef { key: "headband", label: "发带" },
    TagDef { key: "gym", label: "健身" },
    TagDef { key: "furcloth", label: "毛绒布料" },
    TagDef { key: "foam", label: "泡沫" },
    TagDef { key: "female", label: "女性" },
    TagDef { key: "face", label: "面部" },
    TagDef { key: "exposed", label: "暴露" },
    TagDef { key: "evelyn's dress", label: "伊芙琳的裙子" },
    TagDef { key: "enhanced eyes", label: "增强眼睛" },
    TagDef { key: "earpiece", label: "耳饰" },
    TagDef { key: "crown", label: "王冠" },
    TagDef { key: "copper", label: "铜色" },
    TagDef { key: "classy", label: "优雅" },
    TagDef { key: "christmas", label: "圣诞" },
    TagDef { key: "chocker", label: "颈圈" },
    TagDef { key: "choker", label: "颈圈" },
    TagDef { key: "chest", label: "胸部" },
    TagDef { key: "bracelet", label: "手镯" },
    TagDef { key: "bow", label: "蝴蝶结" },
    TagDef { key: "blindfold", label: "眼罩" },
    TagDef { key: "band", label: "绑带" },
    TagDef { key: "armour", label: "盔甲" },
    TagDef { key: "sirts", label: "裙子" },
    TagDef { key: "pussy drip", label: "私处液体" },
    TagDef { key: "cum string 4", label: "精液痕迹" },
    TagDef { key: "suit teddy lingerie bodysuit", label: "连体情趣内衣" },
    TagDef { key: "pink flamingo skirt", label: "粉色火烈鸟裙" },
    TagDef { key: "chain", label: "链子" },
    TagDef { key: "cape", label: "披风" },
    TagDef { key: "bands", label: "带子" },
    TagDef { key: "pussydrip", label: "私处液体" },
    TagDef { key: "sperm", label: "精液" },
    TagDef { key: "tears", label: "泪水" },
    TagDef { key: "garter", label: "吊袜带" },
    TagDef { key: "prison", label: "监狱" },
    TagDef { key: "nose", label: "鼻部" },
    TagDef { key: "bunny", label: "兔女郎" },
    TagDef { key: "accessories", label: "饰品" },
    TagDef { key: "bralett", label: "无肩带内衣" },
    TagDef { key: "bralette", label: "无肩带内衣" },
    TagDef { key: "halter", label: "挂脖" },
    TagDef { key: "slip", label: "衬裙" },
    TagDef { key: "bloose", label: "衬衫" },
    TagDef { key: "blouse", label: "衬衫" },
    TagDef { key: "antique", label: "复古" },
    TagDef { key: "yoga", label: "瑜伽" },
    TagDef { key: "wings", label: "翅膀" },
    TagDef { key: "white", label: "白色" },
    TagDef { key: "orange", label: "橙色" },
    TagDef { key: "babydoll", label: "娃娃装" },
    TagDef { key: "tshirt", label: "T恤" },
    TagDef { key: "t-shirt", label: "T恤" },
    TagDef { key: "swimsuite", label: "泳装" },
    TagDef { key: "robe", label: "长袍" },
    TagDef { key: "ribbon", label: "丝带" },
    TagDef { key: "racing", label: "赛车" },
    TagDef { key: "pajamas", label: "睡衣" },
    TagDef { key: "otk", label: "过膝袜" },
    TagDef { key: "muscle shirt", label: "肌肉背心" },
    TagDef { key: "police", label: "警察" },
    TagDef { key: "latex", label: "乳胶" },
    TagDef { key: "knit", label: "针织" },
    TagDef { key: "gothic", label: "哥特" },
    TagDef { key: "animal", label: "动物" },
    TagDef { key: "bathrobe", label: "浴袍" },
    TagDef { key: "beard", label: "胡须" },
    TagDef { key: "brows", label: "眉毛" },
    TagDef { key: "cat", label: "猫" },
    TagDef { key: "chinese dress", label: "旗袍" },
    TagDef { key: "covers", label: "遮盖" },
    TagDef { key: "stocking2", label: "长袜" },
    TagDef { key: "sukajan", label: "横须贺夹克" },
    TagDef { key: "zhijia", label: "指甲" },
    TagDef { key: "hoodie", label: "连帽衫" },
    TagDef { key: "gagged", label: "口塞" },
    TagDef { key: "boob", label: "胸部" },
    TagDef { key: "breast", label: "胸部" },
    TagDef { key: "nude", label: "裸体" },
];

fn normalize_tag_key(raw: &str) -> String {
    raw.trim()
        .to_ascii_lowercase()
        .replace(['_', '-'], " ")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

fn builtin_key_alias(key: &str) -> &str {
    match key {
        "arms" => "arm",
        "feet" => "foot",
        "hands" => "hand",
        "legs" => "leg",
        "hips" => "hip",
        "full body" => "fullbody",
        "accessories" => "accessory",
        "body suit" => "bodysuit",
        "glass" => "glasses",
        "glove" => "gloves",
        "hats" => "hat",
        "jewellery" => "jewelry",
        "masks" => "mask",
        "panty" => "panties",
        "shoe" => "shoes",
        "sock" => "socks",
        "stocking" => "stockings",
        "sweaters" => "sweater",
        "tops" => "top",
        "bras" => "bra",
        "dresses" => "dress",
        "skirts" => "skirt",
        "shirts" => "shirt",
        "bottoms" => "bottom",
        other => other,
    }
}

fn lookup_tag(key: &str) -> Option<(&'static str, &'static str, &'static str)> {
    let key = builtin_key_alias(key);
    for def in &BODY_TAGS {
        if def.key == key || def.label == key {
            return Some((def.key, def.label, "body"));
        }
    }
    for def in &TYPE_TAGS {
        if def.key == key || def.label == key {
            return Some((def.key, def.label, "type"));
        }
    }
    for def in OTHER_TAGS {
        if def.key == key || def.label == key {
            return Some((def.key, def.label, "other"));
        }
    }
    None
}

/// 解析单个标签；同一个标签的不同大小写/复数形式归一后视为同一个 key。
fn classify_tag(raw: &str) -> Option<ClothingTagInfo> {
    let raw = raw.trim();
    if raw.is_empty() {
        return None;
    }
    let normalized = normalize_tag_key(raw);
    if normalized.is_empty() {
        return None;
    }
    let (key, label, group) = match lookup_tag(&normalized) {
        Some(found) => found,
        None => (normalized.as_str(), raw, "other"),
    };
    Some(ClothingTagInfo {
        key: key.to_string(),
        name: raw.to_string(),
        label: label.to_string(),
        group: group.to_string(),
    })
}

fn classify_tags(raws: &[String]) -> Vec<ClothingTagInfo> {
    let mut seen = HashMap::new();
    let mut tags = Vec::new();
    for raw in raws {
        if let Some(tag) = classify_tag(raw) {
            if seen.insert(tag.key.clone(), ()).is_none() {
                tags.push(tag);
            }
        }
    }
    tags
}

fn tag_display(group: &str, key: &str, name: &str) -> String {
    match group {
        "body" | "type" | "other" => lookup_tag(key)
            .map(|(_, label, _)| label.to_string())
            .unwrap_or_else(|| name.to_string()),
        _ => name.to_string(),
    }
}

// ---------------------------------------------------------------------------
// 数据模型

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ClothingTagInfo {
    pub key: String,
    pub name: String,
    pub label: String,
    /// body / type / other
    pub group: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ClothingSummary {
    pub id: i64,
    pub package_id: i64,
    pub display_name: String,
    pub gender: String,
    pub creator: String,
    pub item_type: String,
    pub uid: String,
    pub internal_path: String,
    pub tag_count: i64,
    pub package_file_name: String,
    pub package_title: String,
    pub package_author: String,
    pub package_version: String,
    pub dependency_count: i64,
    pub missing_dependency_count: i64,
    pub pinned: bool,
    /// 由固定人物自动带出的固定状态。
    pub auto_pinned: bool,
    /// 已同步到自定义资源的游戏根相对路径。
    pub synced_file: Option<String>,
    /// 所属资源包的首次入库时间。
    pub added_at: String,
    pub tags: Vec<ClothingTagInfo>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ClothingPage {
    pub total: i64,
    pub page: i64,
    pub page_size: i64,
    pub items: Vec<ClothingSummary>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ClothingDetail {
    pub summary: ClothingSummary,
    pub tags: Vec<ClothingTagInfo>,
    pub preview_internal: String,
    pub package_path: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ClothingTag {
    pub key: String,
    pub name: String,
    pub label: String,
    pub group: String,
    pub count: i64,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ClothingTagOverview {
    pub total_items: i64,
    pub tagged_items: i64,
    pub pinned_items: i64,
    pub tags: Vec<ClothingTag>,
}

#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ClothingIndexProgress {
    pub running: bool,
    pub processed: i64,
    pub total: i64,
    pub items: i64,
    pub failed: i64,
    pub current: String,
}

#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ClothingIndexReport {
    pub cancelled: bool,
    pub processed: i64,
    pub total: i64,
    pub items: i64,
    pub failed: i64,
    pub duration_ms: i64,
}

/// 服装索引任务控制：同一时间只允许一个任务。
#[derive(Clone, Default)]
pub struct ClothingControl {
    pub active: Arc<Mutex<Option<Arc<AtomicBool>>>>,
    pub progress: Arc<Mutex<ClothingIndexProgress>>,
}

fn err(error: impl std::fmt::Display) -> String {
    error.to_string()
}

fn now() -> String {
    Utc::now().to_rfc3339()
}

// ---------------------------------------------------------------------------
// 包内解析

pub(crate) struct ParsedItem {
    internal_path: String,
    uid: String,
    display_name: String,
    creator: String,
    gender: &'static str,
    item_type: String,
    preview_internal: String,
    tags: Vec<ClothingTagInfo>,
}

fn json_text(value: &Value, keys: &[&str]) -> Option<String> {
    for key in keys {
        let Some(field) = value.get(*key) else { continue };
        if let Some(text) = field.as_str() {
            if !text.trim().is_empty() {
                return Some(text.to_string());
            }
        }
    }
    None
}

fn tags_from_value(value: Option<&Value>) -> Vec<String> {
    let Some(value) = value else { return Vec::new() };
    let mut tags = Vec::new();
    let mut push = |text: &str| {
        for part in text.split([',', '，', ';', '\n']) {
            let part = part.trim();
            if !part.is_empty() {
                tags.push(part.to_string());
            }
        }
    };
    match value {
        Value::String(text) => push(text),
        Value::Array(items) => {
            for item in items {
                if let Some(text) = item.as_str() {
                    push(text);
                }
            }
        }
        _ => {}
    }
    tags
}

fn infer_gender(internal_path: &str, item_type: &str) -> &'static str {
    let lower = internal_path.to_ascii_lowercase();
    if lower.contains("/female/") {
        return "female";
    }
    if lower.contains("/male/") {
        return "male";
    }
    let item_type = item_type.to_ascii_lowercase();
    if item_type.contains("female") {
        "female"
    } else if item_type.contains("male") {
        "male"
    } else {
        "unknown"
    }
}

fn file_stem(path: &str) -> String {
    Path::new(path)
        .file_stem()
        .map(|value| value.to_string_lossy().to_string())
        .unwrap_or_else(|| path.to_string())
}

fn resolve_preview(paths: &HashMap<String, String>, internal_path: &str) -> Option<String> {
    let (dir, file_name) = match internal_path.rsplit_once('/') {
        Some((dir, name)) => (dir, name),
        None => ("", internal_path),
    };
    let stem = file_stem(file_name);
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

fn read_entry(archive: &mut ZipArchive<File>, name: &str) -> Result<Vec<u8>> {
    let mut entry = archive
        .by_name(name)
        .with_context(|| format!("包内缺少条目: {name}"))?;
    if entry.size() > MAX_ITEM_SIZE {
        anyhow::bail!("条目过大，跳过: {name} ({} bytes)", entry.size());
    }
    let mut buffer = Vec::with_capacity(entry.size() as usize);
    use std::io::Read;
    entry.read_to_end(&mut buffer)?;
    Ok(buffer)
}

fn parse_json(bytes: &[u8]) -> Option<Value> {
    let bytes = bytes
        .strip_prefix(&[0xEF, 0xBB, 0xBF][..])
        .unwrap_or(bytes);
    match serde_json::from_slice(bytes) {
        Ok(value) => Some(value),
        Err(_) => {
            let cleaned: Vec<u8> = bytes
                .iter()
                .copied()
                .filter(|byte| *byte >= 0x20 || matches!(*byte, b'\n' | b'\r' | b'\t'))
                .collect();
            serde_json::from_slice(&cleaned).ok()
        }
    }
}

fn is_clothing_item(key: &str) -> bool {
    (key.starts_with("custom/clothing/") || key.starts_with("custom/atom/person/clothing/"))
        && key.ends_with(".vam")
}

fn parse_package(zip_path: &Path) -> Result<Vec<ParsedItem>> {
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
) -> Result<Vec<ParsedItem>> {
    let mut targets: Vec<String> = paths
        .keys()
        .filter(|key| is_clothing_item(key))
        .cloned()
        .collect();
    targets.sort();

    let mut items = Vec::new();
    for key in targets {
        let internal_path = paths[&key].clone();
        let Ok(bytes) = read_entry(archive, &internal_path) else {
            continue;
        };
        let Some(value) = parse_json(&bytes) else {
            continue;
        };
        let uid = json_text(&value, &["uid"]).unwrap_or_default();
        let item_type = json_text(&value, &["itemType", "item_type"]).unwrap_or_default();
        let display_name = json_text(&value, &["displayName", "name"])
            .unwrap_or_else(|| file_stem(&internal_path));
        let creator = json_text(&value, &["creatorName", "creator"])
            .or_else(|| {
                uid.split_once(':')
                    .map(|(creator, _)| creator.trim().to_string())
                    .filter(|creator| !creator.is_empty())
            })
            .unwrap_or_default();
        let raw_tags = tags_from_value(value.get("tags"));
        let tags = classify_tags(&raw_tags);
        let preview_internal = resolve_preview(paths, &internal_path).unwrap_or_default();
        items.push(ParsedItem {
            internal_path,
            uid,
            display_name,
            creator,
            gender: infer_gender(&key, &item_type),
            item_type,
            preview_internal,
            tags,
        });
    }
    Ok(items)
}

// ---------------------------------------------------------------------------
// 入库

pub(crate) fn write_package(conn: &mut Connection, package_id: i64, parsed: &[ParsedItem]) -> Result<()> {
    let tx = conn.transaction()?;
    // 重扫同一包时保留用户手动固定 / 自动固定 / 同步记录。
    let mut previous: HashMap<String, (i64, i64, i64, Option<String>)> = HashMap::new();
    {
        let mut stmt = tx.prepare(
            "SELECT internal_path, pinned, auto_pinned, pin_override, synced_file
             FROM clothing_items WHERE package_id = ?1",
        )?;
        let rows = stmt.query_map(params![package_id], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, i64>(1)?,
                row.get::<_, i64>(2)?,
                row.get::<_, i64>(3)?,
                row.get::<_, Option<String>>(4)?,
            ))
        })?;
        for row in rows {
            let (path, pinned, auto_pinned, pin_override, synced_file) = row?;
            previous.insert(
                path.to_ascii_lowercase(),
                (pinned, auto_pinned, pin_override, synced_file),
            );
        }
    }
    tx.execute(
        "DELETE FROM clothing_items WHERE package_id = ?1",
        params![package_id],
    )?;
    let stamp = now();
    for item in parsed {
        let (pinned, auto_pinned, pin_override, synced_file) = previous
            .get(&item.internal_path.to_ascii_lowercase())
            .cloned()
            .unwrap_or((0, 0, 0, None));
        tx.execute(
            "INSERT INTO clothing_items(
                package_id, internal_path, uid, display_name, creator, gender,
                item_type, preview_internal, tag_count, created_at, updated_at,
                pinned, auto_pinned, pin_override, synced_file
             ) VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15)",
            params![
                package_id,
                item.internal_path,
                item.uid,
                item.display_name,
                item.creator,
                item.gender,
                item.item_type,
                item.preview_internal,
                item.tags.len() as i64,
                stamp,
                stamp,
                pinned,
                auto_pinned,
                pin_override,
                synced_file,
            ],
        )?;
        let item_id = tx.last_insert_rowid();
        for tag in &item.tags {
            tx.execute(
                "INSERT OR REPLACE INTO clothing_item_tags(clothing_id, tag_key, tag_name, tag_group)
                 VALUES (?1,?2,?3,?4)",
                params![item_id, tag.key, tag.name, tag.group],
            )?;
        }
    }
    tx.execute(
        "INSERT OR REPLACE INTO clothing_index_state(package_id, indexed_at, item_count)
         VALUES (?1, ?2, ?3)",
        params![package_id, stamp, parsed.len() as i64],
    )?;
    tx.commit()?;
    Ok(())
}

pub(crate) fn mark_failed(conn: &mut Connection, package_id: i64) -> Result<()> {
    let tx = conn.transaction()?;
    tx.execute(
        "DELETE FROM clothing_items WHERE package_id = ?1",
        params![package_id],
    )?;
    tx.execute(
        "INSERT OR REPLACE INTO clothing_index_state(package_id, indexed_at, item_count)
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

fn index_package(state: &AppState, package_id: i64) -> Result<Vec<ClothingSummary>, String> {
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
        write_package(&mut conn, package_id, &parsed).map_err(err)?;
        refresh_auto_pins(&mut conn, &location.game_id).map_err(err)?;
    }
    let conn = state.db.lock();
    query_clothing_for_package(&conn, package_id).map_err(err)
}

// ---------------------------------------------------------------------------
// 查询

fn summary_from_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<ClothingSummary> {
    Ok(ClothingSummary {
        id: row.get(0)?,
        package_id: row.get(1)?,
        display_name: row.get(2)?,
        gender: row.get(3)?,
        creator: row.get(4)?,
        item_type: row.get(5)?,
        uid: row.get(6)?,
        internal_path: row.get(7)?,
        tag_count: row.get(8)?,
        package_file_name: row.get(9)?,
        package_title: row.get(10)?,
        package_author: row.get(11)?,
        package_version: row.get(12)?,
        dependency_count: row.get(13)?,
        missing_dependency_count: row.get(14)?,
        pinned: row.get::<_, i64>(15)? != 0,
        auto_pinned: row.get::<_, i64>(16)? != 0,
        synced_file: row.get(17)?,
        added_at: row.get(18)?,
        tags: Vec::new(),
    })
}

const SUMMARY_SELECT: &str = "SELECT c.id, c.package_id, c.display_name, c.gender, c.creator,
        c.item_type, c.uid, c.internal_path, c.tag_count,
        p.file_name, p.title, p.author, p.version,
        (SELECT COUNT(*) FROM package_dependencies d WHERE d.package_id = p.id),
        (SELECT COUNT(*) FROM package_dependencies d WHERE d.package_id = p.id AND d.missing = 1),
        COALESCE(c.pinned, 0), COALESCE(c.auto_pinned, 0), c.synced_file, p.first_seen_at
     FROM clothing_items c JOIN packages p ON p.id = c.package_id";

/// 服装详情查询：前 19 列必须与 SUMMARY_SELECT / summary_from_row 完全一致。
const DETAIL_SELECT: &str = "SELECT c.id, c.package_id, c.display_name, c.gender, c.creator,
        c.item_type, c.uid, c.internal_path, c.tag_count,
        p.file_name, p.title, p.author, p.version,
        (SELECT COUNT(*) FROM package_dependencies d WHERE d.package_id = p.id),
        (SELECT COUNT(*) FROM package_dependencies d WHERE d.package_id = p.id AND d.missing = 1),
        COALESCE(c.pinned, 0), COALESCE(c.auto_pinned, 0), c.synced_file, p.first_seen_at,
        c.preview_internal, l.path || '\\' || p.rel_path
     FROM clothing_items c
     JOIN packages p ON p.id = c.package_id
     JOIN library_roots l ON l.id = p.root_id
     WHERE c.id = ?1";

fn attach_tags(conn: &Connection, items: &mut [ClothingSummary]) -> Result<()> {
    if items.is_empty() {
        return Ok(());
    }
    let mut index: HashMap<i64, usize> = HashMap::with_capacity(items.len());
    let mut sql = String::from(
        "SELECT clothing_id, tag_key, tag_name, tag_group FROM clothing_item_tags WHERE clothing_id IN (",
    );
    let mut values: Vec<i64> = Vec::with_capacity(items.len());
    for (position, item) in items.iter().enumerate() {
        if position > 0 {
            sql.push(',');
        }
        sql.push('?');
        index.insert(item.id, position);
        values.push(item.id);
    }
    sql.push_str(
        ") ORDER BY CASE tag_group WHEN 'type' THEN 0 WHEN 'body' THEN 1 ELSE 2 END,
                   tag_name COLLATE NOCASE",
    );
    let mut stmt = conn.prepare(&sql)?;
    let rows = stmt.query_map(rusqlite::params_from_iter(values.iter()), |row| {
        Ok((
            row.get::<_, i64>(0)?,
            row.get::<_, String>(1)?,
            row.get::<_, String>(2)?,
            row.get::<_, String>(3)?,
        ))
    })?;
    for row in rows {
        let (item_id, key, name, group) = row?;
        let Some(position) = index.get(&item_id).copied() else {
            continue;
        };
        let label = tag_display(&group, &key, &name);
        items[position].tags.push(ClothingTagInfo {
            key,
            name,
            label,
            group,
        });
    }
    Ok(())
}

fn query_clothing_for_package(
    conn: &Connection,
    package_id: i64,
) -> Result<Vec<ClothingSummary>> {
    let mut stmt = conn.prepare(&format!(
        "{SUMMARY_SELECT} WHERE c.package_id = ?1 ORDER BY c.display_name COLLATE NOCASE, c.internal_path"
    ))?;
    let mut items = stmt
        .query_map(params![package_id], summary_from_row)?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    attach_tags(conn, &mut items)?;
    Ok(items)
}

fn collect_tag_keys(tag_keys: Option<Vec<String>>) -> Vec<String> {
    let mut keys: Vec<String> = Vec::new();
    for key in tag_keys.unwrap_or_default() {
        let key = key.trim().to_ascii_lowercase();
        if !key.is_empty() && !keys.contains(&key) {
            keys.push(key);
        }
    }
    keys
}

#[tauri::command(async)]
#[allow(clippy::too_many_arguments)]
pub fn clothing_list(
    state: State<'_, AppState>,
    game_id: String,
    page: Option<i64>,
    page_size: Option<i64>,
    search: Option<String>,
    gender: Option<String>,
    package_id: Option<i64>,
    group_id: Option<String>,
    dep_state: Option<String>,
    tag_keys: Option<Vec<String>>,
    tag_mode: Option<String>,
    tag_state: Option<String>,
    pin_state: Option<String>,
    sort: Option<String>,
) -> Result<ClothingPage, String> {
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
            " AND (c.display_name LIKE ?2 OR c.uid LIKE ?2 OR c.internal_path LIKE ?2
                   OR c.creator LIKE ?2 OR p.file_name LIKE ?2 OR p.title LIKE ?2 OR p.author LIKE ?2)",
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
    match tag_state.as_deref() {
        Some("tagged") => where_sql.push_str(" AND c.tag_count > 0"),
        Some("untagged") => where_sql.push_str(" AND c.tag_count = 0"),
        _ => {}
    }
    match pin_state.as_deref() {
        Some("pinned") => where_sql.push_str(" AND c.pinned = 1"),
        Some("unpinned") => where_sql.push_str(" AND c.pinned = 0"),
        _ => {}
    }
    if let Some(group_id) = group_id.filter(|value| !value.is_empty()) {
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

    let keys = collect_tag_keys(tag_keys);
    if !keys.is_empty() {
        let mut clauses = Vec::with_capacity(keys.len());
        for key in keys {
            values.push(Box::new(key));
            clauses.push(format!(
                "EXISTS (SELECT 1 FROM clothing_item_tags ct
                   WHERE ct.clothing_id = c.id AND ct.tag_key = ?{})",
                values.len()
            ));
        }
        if tag_mode.as_deref() == Some("all") {
            for clause in clauses {
                where_sql.push_str(&format!(" AND {clause}"));
            }
        } else {
            where_sql.push_str(&format!(" AND ({})", clauses.join(" OR ")));
        }
    }

    let params_ref: Vec<&dyn rusqlite::ToSql> =
        values.iter().map(|value| value.as_ref()).collect();
    let total: i64 = conn
        .query_row(
            &format!(
                "SELECT COUNT(*) FROM clothing_items c JOIN packages p ON p.id = c.package_id{where_sql}"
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
        _ => "p.file_name COLLATE NOCASE, c.display_name COLLATE NOCASE, c.internal_path",
    };
    let mut stmt = conn
        .prepare(&format!(
            "{SUMMARY_SELECT}{where_sql}
             ORDER BY {order}
             LIMIT ?{limit_index} OFFSET ?{offset_index}"
        ))
        .map_err(err)?;
    let mut items = stmt
        .query_map(params_ref.as_slice(), summary_from_row)
        .map_err(err)?
        .collect::<rusqlite::Result<Vec<_>>>()
        .map_err(err)?;
    attach_tags(&conn, &mut items).map_err(err)?;
    Ok(ClothingPage {
        total,
        page,
        page_size,
        items,
    })
}

#[tauri::command(async)]
pub fn clothing_detail(
    state: State<'_, AppState>,
    clothing_id: i64,
) -> Result<ClothingDetail, String> {
    let conn = state.db.lock();
    let mut stmt = conn.prepare(DETAIL_SELECT).map_err(err)?;
    let detail = stmt
        .query_row(params![clothing_id], |row| {
            let summary = summary_from_row(row)?;
            Ok((
                summary,
                row.get::<_, String>(19)?,
                row.get::<_, String>(20)?,
            ))
        })
        .optional()
        .map_err(err)?
        .ok_or_else(|| "服装不存在".to_string())?;

    let mut tags_stmt = conn
        .prepare(
            "SELECT tag_key, tag_name, tag_group FROM clothing_item_tags
             WHERE clothing_id = ?1
             ORDER BY CASE tag_group WHEN 'type' THEN 0 WHEN 'body' THEN 1 ELSE 2 END,
                      tag_name COLLATE NOCASE",
        )
        .map_err(err)?;
    let tags = tags_stmt
        .query_map(params![clothing_id], |row| {
            let key: String = row.get(0)?;
            let name: String = row.get(1)?;
            let group: String = row.get(2)?;
            let label = tag_display(&group, &key, &name);
            Ok(ClothingTagInfo {
                key,
                name,
                label,
                group,
            })
        })
        .map_err(err)?
        .collect::<rusqlite::Result<Vec<_>>>()
        .map_err(err)?;

    Ok(ClothingDetail {
        summary: detail.0,
        tags,
        preview_internal: detail.1,
        package_path: detail.2,
    })
}

#[tauri::command(async)]
pub fn clothing_set_pinned(
    state: State<'_, AppState>,
    clothing_ids: Vec<i64>,
    pinned: bool,
) -> Result<i64, String> {    let mut conn = state.db.lock();
    let tx = conn.transaction().map_err(err)?;
    let mut updated = 0i64;
    for clothing_id in &clothing_ids {
        updated += tx
            .execute(
                "UPDATE clothing_items SET pinned = ?1, pin_override = 1 WHERE id = ?2",
                params![i64::from(pinned), clothing_id],
            )
            .map_err(err)? as i64;
    }
    tx.commit().map_err(err)?;
    Ok(updated)
}

/// 打开服装页时校正一次自动固定关系，保证升级前已固定的人物也能带出关联服饰。
#[tauri::command(async)]
pub fn clothing_refresh_auto_pins(
    state: State<'_, AppState>,
    game_id: String,
) -> Result<(), String> {
    let mut conn = state.db.lock();
    refresh_auto_pins(&mut conn, &game_id).map_err(err)
}

/// 根据当前固定的人物重建「人物 → 关联服饰」自动固定关系。
/// 只有能精确解析到资源包和包内路径的服饰才会被自动固定；
/// 用户手动固定/取消固定过的服饰由 pin_override 保护，不被覆盖。
pub(crate) fn refresh_auto_pins(conn: &mut Connection, game_id: &str) -> Result<()> {
    let tx = conn.transaction()?;
    let stamp = now();
    tx.execute(
        "DELETE FROM character_clothing_pins
         WHERE character_id IN (
             SELECT c.id FROM characters c
             JOIN packages p ON p.id = c.package_id
             JOIN library_roots l ON l.id = p.root_id
             WHERE l.game_id = ?1
         )",
        params![game_id],
    )?;
    tx.execute(
        "INSERT OR IGNORE INTO character_clothing_pins(character_id, clothing_id, created_at)
         SELECT DISTINCT c.id, ci.id, ?2
         FROM characters c
         JOIN packages cp ON cp.id = c.package_id
         JOIN library_roots cl ON cl.id = cp.root_id
         JOIN character_refs r ON r.character_id = c.id AND r.category = 'clothing'
         JOIN clothing_items ci ON ci.package_id = r.resolved_package_id
                                AND ci.internal_path = r.asset_path COLLATE NOCASE
         JOIN packages p ON p.id = ci.package_id
         JOIN library_roots l ON l.id = p.root_id
         WHERE cl.game_id = ?1 AND l.game_id = ?1
           AND c.pinned_preset = 1
           AND r.resolved_package_id IS NOT NULL",
        params![game_id, stamp],
    )?;
    tx.execute(
        "UPDATE clothing_items
         SET auto_pinned = CASE WHEN EXISTS (
             SELECT 1 FROM character_clothing_pins cp WHERE cp.clothing_id = clothing_items.id
         ) THEN 1 ELSE 0 END
         WHERE package_id IN (
             SELECT p.id FROM packages p
             JOIN library_roots l ON l.id = p.root_id
             WHERE l.game_id = ?1
         )",
        params![game_id],
    )?;
    tx.execute(
        "UPDATE clothing_items SET pinned = auto_pinned
         WHERE pin_override = 0
           AND package_id IN (
               SELECT p.id FROM packages p
               JOIN library_roots l ON l.id = p.root_id
               WHERE l.game_id = ?1
           )",
        params![game_id],
    )?;
    tx.commit()?;
    Ok(())
}

#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ClothingSyncReport {
    pub exported: i64,
    pub failed: i64,
    pub skipped: i64,
    pub copied_files: i64,
    pub copied_bytes: i64,
    pub missing_refs: i64,
    pub warnings: Vec<String>,
    pub duration_ms: i64,
}

#[tauri::command(async)]
pub fn clothing_sync_pinned(
    state: State<'_, AppState>,
    game_id: String,
) -> Result<ClothingSyncReport, String> {
    sync_clothing_items(state.inner(), &game_id, None)
}

#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ClothingCleanupReport {
    pub removed: i64,
    pub failed: i64,
    pub warnings: Vec<String>,
}

/// 清理「已同步到 VaM 但已取消固定」的服装文件，并清除同步记录。
#[tauri::command(async)]
pub fn clothing_cleanup_synced(
    state: State<'_, AppState>,
    game_id: String,
) -> Result<ClothingCleanupReport, String> {
    let (game_root, rows) = {
        let conn = state.db.lock();
        let game_root = character_export::game_root(&conn, &game_id).map_err(err)?;
        let mut stmt = conn
            .prepare(
                "SELECT c.id, c.synced_file FROM clothing_items c
                 JOIN packages p ON p.id = c.package_id
                 JOIN library_roots l ON l.id = p.root_id
                 WHERE l.game_id = ?1 AND c.synced_file IS NOT NULL AND c.pinned = 0",
            )
            .map_err(err)?;
        let rows = stmt
            .query_map(params![game_id], |row| {
                Ok((row.get::<_, i64>(0)?, row.get::<_, String>(1)?))
            })
            .map_err(err)?
            .collect::<rusqlite::Result<Vec<_>>>()
            .map_err(err)?;
        (game_root, rows)
    };

    let mut report = ClothingCleanupReport::default();
    let mut cleared: Vec<i64> = Vec::with_capacity(rows.len());
    for (clothing_id, rel) in rows {
        if managed_sync_path(&rel) {
            let absolute = Path::new(&game_root).join(rel.replace('\\', "/"));
            match std::fs::remove_file(&absolute) {
                Ok(()) => report.removed += 1,
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                Err(error) => {
                    report.failed += 1;
                    report.warnings.push(format!("删除 {rel} 失败: {error}"));
                    continue;
                }
            }
        }
        cleared.push(clothing_id);
    }

    if !cleared.is_empty() {
        let mut conn = state.db.lock();
        let tx = conn.transaction().map_err(err)?;
        for clothing_id in cleared {
            tx.execute(
                "UPDATE clothing_items SET synced_file = NULL WHERE id = ?1",
                params![clothing_id],
            )
            .map_err(err)?;
        }
        tx.commit().map_err(err)?;
    }
    Ok(report)
}

#[tauri::command(async)]
pub fn clothing_export(
    state: State<'_, AppState>,
    game_id: String,
    clothing_ids: Vec<i64>,
) -> Result<ClothingSyncReport, String> {
    if clothing_ids.is_empty() {
        return Err("请选择要同步的服装".to_string());
    }
    sync_clothing_items(state.inner(), &game_id, Some(clothing_ids))
}

struct ExportClothingRow {
    clothing_id: i64,
    package_id: i64,
    package_name: String,
    version: String,
    zip_path: PathBuf,
    internal_path: String,
    creator: String,
    gender: String,
}

fn managed_sync_path(rel: &str) -> bool {
    let lower = rel.replace('\\', "/").to_ascii_lowercase();
    lower.starts_with("custom/clothing/") && lower.contains("/vammanager/")
}

fn clothing_dest_rel(
    gender: &str,
    creator: &str,
    package_name: &str,
    display_name: &str,
    used: &mut HashSet<String>,
) -> String {
    let gender_dir = if gender.eq_ignore_ascii_case("male") {
        "Male"
    } else {
        "Female"
    };
    let creator = if creator.trim().is_empty() {
        "Unknown".to_string()
    } else {
        character_export::sanitize_file_name(creator)
    };
    let package = if package_name.trim().is_empty() {
        "Package".to_string()
    } else {
        character_export::sanitize_file_name(package_name)
    };
    let base = if display_name.trim().is_empty() {
        "Clothing".to_string()
    } else {
        character_export::sanitize_file_name(display_name)
    };
    let mut name = base.clone();
    let mut counter = 2;
    loop {
        let rel = format!(
            "Custom/Clothing/{gender_dir}/VaMManager/{creator}/{package}/{name}.vam"
        );
        if used.insert(rel.to_ascii_lowercase()) {
            return rel;
        }
        name = format!("{base} ({counter})");
        counter += 1;
    }
}

fn sync_clothing_items(
    state: &AppState,
    game_id: &str,
    only_ids: Option<Vec<i64>>,
) -> Result<ClothingSyncReport, String> {
    let started = Instant::now();
    let (game_root, uid_index, sources, stale) = {
        let conn = state.db.lock();
        let game_root = character_export::game_root(&conn, game_id).map_err(err)?;
        let uid_index = character_export::UidIndex::load(&conn, game_id).map_err(err)?;

        let mut sql = String::from(
            "SELECT c.id, c.package_id, p.package_name, p.version, l.path, p.rel_path,
                    c.internal_path, c.creator, c.gender
             FROM clothing_items c
             JOIN packages p ON p.id = c.package_id
             JOIN library_roots l ON l.id = p.root_id
             WHERE l.game_id = ?1 AND p.status = 'ok'",
        );
        let mut values: Vec<Box<dyn rusqlite::ToSql>> = vec![Box::new(game_id.to_string())];
        if let Some(ids) = only_ids.as_ref() {
            sql.push_str(" AND c.id IN (");
            for (position, id) in ids.iter().enumerate() {
                if position > 0 {
                    sql.push(',');
                }
                values.push(Box::new(*id));
                sql.push_str(&format!("?{}", values.len()));
            }
            sql.push(')');
        } else {
            sql.push_str(" AND c.pinned = 1");
        }
        sql.push_str(" ORDER BY p.file_name COLLATE NOCASE, c.display_name COLLATE NOCASE, c.id");
        let mut stmt = conn.prepare(&sql).map_err(err)?;
        let params_ref: Vec<&dyn rusqlite::ToSql> =
            values.iter().map(|value| value.as_ref()).collect();
        let rows = stmt
            .query_map(params_ref.as_slice(), |row| {
                Ok(ExportClothingRow {
                    clothing_id: row.get(0)?,
                    package_id: row.get(1)?,
                    package_name: row.get(2)?,
                    version: row.get(3)?,
                    zip_path: package_abs_path(
                        &row.get::<_, String>(4)?,
                        &row.get::<_, String>(5)?,
                    ),
                    internal_path: row.get(6)?,
                    creator: row.get(7)?,
                    gender: row.get(8)?,
                })
            })
            .map_err(err)?
            .collect::<rusqlite::Result<Vec<_>>>()
            .map_err(err)?;

        let mut used: HashSet<String> = HashSet::new();
        let sources: Vec<character_export::ClothingAssetSource> = rows
            .into_iter()
            .map(|row| character_export::ClothingAssetSource {
                clothing_id: row.clothing_id,
                package_id: row.package_id,
                version: row.version,
                zip_path: row.zip_path,
                dest_rel: clothing_dest_rel(
                    &row.gender,
                    &row.creator,
                    &row.package_name,
                    &file_stem(&row.internal_path),
                    &mut used,
                ),
                internal_path: row.internal_path,
            })
            .collect();

        // 同步固定服装时，顺带清理已经取消固定的旧同步文件。
        let stale: Vec<(i64, String)> = if only_ids.is_none() {
            let mut stmt = conn
                .prepare(
                    "SELECT c.id, c.synced_file FROM clothing_items c
                     JOIN packages p ON p.id = c.package_id
                     JOIN library_roots l ON l.id = p.root_id
                     WHERE l.game_id = ?1 AND c.synced_file IS NOT NULL AND c.pinned = 0",
                )
                .map_err(err)?;
            let rows = stmt
                .query_map(params![game_id], |row| {
                    Ok((row.get::<_, i64>(0)?, row.get::<_, String>(1)?))
                })
                .map_err(err)?
                .collect::<rusqlite::Result<Vec<_>>>()
                .map_err(err)?;
            rows
        } else {
            Vec::new()
        };

        (game_root, uid_index, sources, stale)
    };

    if sources.is_empty() {
        return Ok(ClothingSyncReport {
            warnings: vec!["没有需要同步的服装。请先固定服装，或确认资源包仍然可用。".to_string()],
            duration_ms: started.elapsed().as_millis() as i64,
            ..Default::default()
        });
    }

    let batch = character_export::export_clothing_assets(&game_root, uid_index, &sources);

    {
        let mut conn = state.db.lock();
        let tx = conn.transaction().map_err(err)?;
        for item in &batch.items {
            if item.error.is_none() {
                tx.execute(
                    "UPDATE clothing_items SET synced_file = ?1 WHERE id = ?2",
                    params![item.dest_rel, item.clothing_id],
                )
                .map_err(err)?;
            }
        }
        for (clothing_id, rel) in &stale {
            if managed_sync_path(rel) {
                let absolute = Path::new(&game_root).join(rel.replace('\\', "/"));
                let _ = std::fs::remove_file(absolute);
            }
            tx.execute(
                "UPDATE clothing_items SET synced_file = NULL WHERE id = ?1",
                params![clothing_id],
            )
            .map_err(err)?;
        }
        tx.commit().map_err(err)?;
    }

    let mut warnings = batch.warnings;
    for item in &batch.items {
        if let Some(error) = &item.error {
            warnings.push(format!("服装 #{} 同步失败：{error}", item.clothing_id));
        }
    }

    Ok(ClothingSyncReport {
        exported: batch.exported,
        failed: batch.failed,
        skipped: 0,
        copied_files: batch.copied_files,
        copied_bytes: batch.copied_bytes,
        missing_refs: batch.missing.len() as i64,
        warnings,
        duration_ms: started.elapsed().as_millis() as i64,
    })
}

#[tauri::command(async)]
pub fn clothing_tag_overview(
    state: State<'_, AppState>,
    game_id: String,
) -> Result<ClothingTagOverview, String> {
    let conn = state.db.lock();
    let (total_items, tagged_items, pinned_items) = conn
        .query_row(
            "SELECT COUNT(*),
                    COALESCE(SUM(CASE WHEN c.tag_count > 0 THEN 1 ELSE 0 END), 0),
                    COALESCE(SUM(CASE WHEN c.pinned = 1 THEN 1 ELSE 0 END), 0)
             FROM clothing_items c
             JOIN packages p ON p.id = c.package_id
             JOIN library_roots l ON l.id = p.root_id
             WHERE l.game_id = ?1 AND p.status = 'ok'",
            params![game_id],
            |row| {
                Ok((
                    row.get::<_, i64>(0)?,
                    row.get::<_, i64>(1)?,
                    row.get::<_, i64>(2)?,
                ))
            },
        )
        .map_err(err)?;

    let mut stmt = conn
        .prepare(
            "SELECT t.tag_key, MIN(t.tag_name), t.tag_group, COUNT(DISTINCT t.clothing_id)
             FROM clothing_item_tags t
             JOIN clothing_items c ON c.id = t.clothing_id
             JOIN packages p ON p.id = c.package_id
             JOIN library_roots l ON l.id = p.root_id
             WHERE l.game_id = ?1 AND p.status = 'ok'
             GROUP BY t.tag_key, t.tag_group",
        )
        .map_err(err)?;
    let rows = stmt
        .query_map(params![game_id], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, i64>(3)?,
            ))
        })
        .map_err(err)?
        .collect::<rusqlite::Result<Vec<_>>>()
        .map_err(err)?;

    let mut counts: HashMap<(String, String), (String, i64)> = HashMap::new();
    for (key, name, group, count) in rows {
        counts.insert((key, group), (name, count));
    }

    let mut tags = Vec::new();
    for def in &BODY_TAGS {
        let count = counts
            .get(&(def.key.to_string(), "body".to_string()))
            .map(|(_, count)| *count)
            .unwrap_or(0);
        tags.push(ClothingTag {
            key: def.key.to_string(),
            name: def.key.to_string(),
            label: def.label.to_string(),
            group: "body".to_string(),
            count,
        });
    }
    for def in &TYPE_TAGS {
        let count = counts
            .get(&(def.key.to_string(), "type".to_string()))
            .map(|(_, count)| *count)
            .unwrap_or(0);
        tags.push(ClothingTag {
            key: def.key.to_string(),
            name: def.key.to_string(),
            label: def.label.to_string(),
            group: "type".to_string(),
            count,
        });
    }

    let mut others: Vec<ClothingTag> = counts
        .into_iter()
        .filter(|((_, group), _)| group == "other")
        .map(|((key, group), (name, count))| ClothingTag {
            label: tag_display(&group, &key, &name),
            key,
            name,
            group,
            count,
        })
        .collect();
    others.sort_by(|a, b| {
        b.count
            .cmp(&a.count)
            .then_with(|| a.label.cmp(&b.label))
    });
    tags.extend(others);

    Ok(ClothingTagOverview {
        total_items,
        tagged_items,
        pinned_items,
        tags,
    })
}

#[tauri::command(async)]
pub fn clothing_for_package(
    state: State<'_, AppState>,
    package_id: i64,
    refresh: Option<bool>,
) -> Result<Vec<ClothingSummary>, String> {
    clothing_for_package_impl(state.inner(), package_id, refresh.unwrap_or(false))
}

fn clothing_for_package_impl(
    state: &AppState,
    package_id: i64,
    refresh: bool,
) -> Result<Vec<ClothingSummary>, String> {
    if !refresh {
        let conn = state.db.lock();
        let state_row: Option<i64> = conn
            .query_row(
                "SELECT item_count FROM clothing_index_state WHERE package_id = ?1",
                params![package_id],
                |row| row.get(0),
            )
            .optional()
            .map_err(err)?;
        if state_row.map(|count| count >= 0).unwrap_or(false) {
            return query_clothing_for_package(&conn, package_id).map_err(err);
        }
    }
    index_package(state, package_id)
}

#[tauri::command(async)]
pub fn ensure_package_clothing(
    state: State<'_, AppState>,
    package_id: i64,
) -> Result<Vec<ClothingSummary>, String> {
    clothing_for_package_impl(state.inner(), package_id, false)
}

#[tauri::command(async)]
pub fn ensure_clothing_thumbnail(
    state: State<'_, AppState>,
    clothing_id: i64,
) -> Result<Option<String>, String> {
    ensure_clothing_thumbnail_impl(state.inner(), clothing_id)
}

pub(crate) fn ensure_clothing_thumbnail_impl(
    state: &AppState,
    clothing_id: i64,
) -> Result<Option<String>, String> {
    let (package_id, preview_internal, mtime) = {
        let conn = state.db.lock();
        conn.query_row(
            "SELECT c.package_id, c.preview_internal, p.mtime
             FROM clothing_items c JOIN packages p ON p.id = c.package_id WHERE c.id = ?1",
            params![clothing_id],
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
        .ok_or_else(|| "服装不存在".to_string())?
    };
    if preview_internal.is_empty() {
        return crate::commands::ensure_package_thumbnail(state, package_id);
    }
    let mut hasher = DefaultHasher::new();
    (package_id, &preview_internal, mtime).hash(&mut hasher);
    let file_name = format!("{package_id}-{:016x}.jpg", hasher.finish());
    let dir = state.dirs.cache_path().join("clothing");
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
        "SELECT DISTINCT p.id, l.path, p.rel_path
         FROM packages p
         JOIN library_roots l ON l.id = p.root_id
         JOIN content_items ci ON ci.package_id = p.id
         WHERE l.game_id = ?1 AND p.status = 'ok'
           AND (lower(ci.internal_path) LIKE 'custom/clothing/%.vam'
             OR lower(ci.internal_path) LIKE 'custom/atom/person/clothing/%.vam')",
    );
    if package_ids.is_some() {
        sql.push_str(" AND p.id IN (SELECT value FROM json_each(?2))");
    }
    sql.push_str(" ORDER BY p.id");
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

fn set_progress(control: &ClothingControl, progress: ClothingIndexProgress) {
    if let Ok(mut guard) = control.progress.lock() {
        *guard = progress;
    }
}

fn snapshot(control: &ClothingControl) -> ClothingIndexProgress {
    control
        .progress
        .lock()
        .map(|guard| guard.clone())
        .unwrap_or_default()
}

fn run_index(
    app: AppHandle,
    db: Db,
    control: ClothingControl,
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
                eprintln!("clothing index: load candidates failed: {error}");
                Vec::new()
            }
        }
    };
    let total = candidates.len() as i64;
    let mut progress = ClothingIndexProgress {
        running: true,
        processed: 0,
        total,
        items: 0,
        failed: 0,
        current: String::new(),
    };
    set_progress(&control, progress.clone());
    let _ = app.emit("clothing-index-progress", progress.clone());

    let mut indexed_ids: Vec<i64> = Vec::with_capacity(candidates.len());
    let pool = rayon::ThreadPoolBuilder::new()
        .num_threads(INDEX_THREADS)
        .build();

    'outer: for chunk in candidates.chunks(INDEX_CHUNK) {
        let parsed: Vec<(i64, Result<Vec<ParsedItem>>)> = match &pool {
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
                    Ok(items) => {
                        let count = items.len() as i64;
                        if let Err(error) = write_package(&mut conn, package_id, &items) {
                            progress.failed += 1;
                            eprintln!("clothing index: write package {package_id} failed: {error}");
                        } else {
                            progress.items += count;
                        }
                        indexed_ids.push(package_id);
                    }
                    Err(_) => {
                        progress.failed += 1;
                        if let Err(error) = mark_failed(&mut conn, package_id) {
                            eprintln!("clothing index: mark failed {package_id}: {error}");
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
        let _ = app.emit("clothing-index-progress", progress.clone());
        if cancel.load(Ordering::SeqCst) {
            break;
        }
    }

    if !cancel.load(Ordering::SeqCst) {
        let mut conn = db.lock();
        if full_run {
            if let Err(error) = cleanup_stale(&mut conn, &game_id, &indexed_ids) {
                eprintln!("clothing index: cleanup failed: {error}");
            }
        }
        if let Err(error) = refresh_auto_pins(&mut conn, &game_id) {
            eprintln!("clothing index: refresh auto pins failed: {error}");
        }
    }
    finish(
        &app,
        &control,
        cancel.load(Ordering::SeqCst),
        progress.processed,
        total,
        progress.items,
        progress.failed,
        started,
    );
}

pub(crate) fn cleanup_stale(conn: &mut Connection, game_id: &str, indexed_ids: &[i64]) -> Result<()> {
    let tx = conn.transaction()?;
    tx.execute_batch(
        "CREATE TEMP TABLE IF NOT EXISTS _clothing_indexed(package_id INTEGER PRIMARY KEY);
         DELETE FROM _clothing_indexed;",
    )?;
    {
        let mut insert =
            tx.prepare("INSERT OR IGNORE INTO _clothing_indexed(package_id) VALUES (?1)")?;
        for chunk in indexed_ids.chunks(500) {
            for id in chunk {
                insert.execute(params![id])?;
            }
        }
    }
    tx.execute(
        "DELETE FROM clothing_index_state
         WHERE package_id IN (SELECT p.id FROM packages p JOIN library_roots l ON l.id = p.root_id WHERE l.game_id = ?1)
           AND package_id NOT IN (SELECT package_id FROM _clothing_indexed)",
        params![game_id],
    )?;
    tx.execute(
        "DELETE FROM clothing_items
         WHERE package_id IN (SELECT p.id FROM packages p JOIN library_roots l ON l.id = p.root_id WHERE l.game_id = ?1 AND p.status = 'ok')
           AND package_id NOT IN (SELECT package_id FROM _clothing_indexed)",
        params![game_id],
    )?;
    tx.commit()?;
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn finish(
    app: &AppHandle,
    control: &ClothingControl,
    cancelled: bool,
    processed: i64,
    total: i64,
    items: i64,
    failed: i64,
    started: std::time::Instant,
) {
    let mut progress = snapshot(control);
    progress.running = false;
    progress.processed = processed;
    progress.total = total;
    progress.items = items;
    progress.failed = failed;
    progress.current = String::new();
    set_progress(control, progress);
    if let Ok(mut active) = control.active.lock() {
        *active = None;
    }
    let _ = app.emit(
        "clothing-index-complete",
        ClothingIndexReport {
            cancelled,
            processed,
            total,
            items,
            failed,
            duration_ms: started.elapsed().as_millis() as i64,
        },
    );
}

#[tauri::command(async)]
pub fn clothing_index_start(
    app: AppHandle,
    state: State<'_, AppState>,
    game_id: String,
    package_ids: Option<Vec<i64>>,
) -> Result<(), String> {
    let cancel = Arc::new(AtomicBool::new(false));
    {
        let mut active = state.clothing.active.lock().map_err(err)?;
        if active.is_some() {
            return Err("服装索引任务已在运行".to_string());
        }
        *active = Some(cancel.clone());
    }
    set_progress(
        &state.clothing,
        ClothingIndexProgress {
            running: true,
            ..Default::default()
        },
    );
    let app_handle = app.clone();
    let db = state.db.0.clone();
    let control = state.clothing.clone();
    tauri::async_runtime::spawn_blocking(move || {
        run_index(app_handle, Db(db), control, game_id, package_ids, cancel);
    });
    Ok(())
}

/// 只识别「新增资源包」中尚未建立服装索引的包。
#[tauri::command(async)]
pub fn clothing_sync_index(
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
                   AND (lower(ci.internal_path) LIKE 'custom/clothing/%.vam'
                     OR lower(ci.internal_path) LIKE 'custom/atom/person/clothing/%.vam')
                   AND NOT EXISTS (
                     SELECT 1 FROM clothing_index_state s WHERE s.package_id = p.id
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
    clothing_index_start(app, state, game_id, Some(missing))?;
    Ok(queued)
}

#[tauri::command(async)]
pub fn clothing_index_cancel(state: State<'_, AppState>) -> Result<(), String> {
    let active = state.clothing.active.lock().map_err(err)?;
    if let Some(flag) = active.as_ref() {
        flag.store(true, Ordering::SeqCst);
    }
    Ok(())
}

#[tauri::command(async)]
pub fn clothing_index_status(state: State<'_, AppState>) -> Result<ClothingIndexProgress, String> {
    Ok(snapshot(&state.clothing))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classifies_vam_tag_groups_and_labels() {
        let arm = classify_tag("Arms").unwrap();
        assert_eq!(arm.key, "arm");
        assert_eq!(arm.group, "body");
        assert_eq!(arm.label, "手臂");

        let glasses = classify_tag("glass").unwrap();
        assert_eq!(glasses.key, "glasses");
        assert_eq!(glasses.group, "type");
        assert_eq!(glasses.label, "眼镜");

        let bikini = classify_tag("Bikini").unwrap();
        assert_eq!(bikini.group, "other");
        assert_eq!(bikini.label, "比基尼");

        let custom = classify_tag("  My Custom Tag ").unwrap();
        assert_eq!(custom.group, "other");
        assert_eq!(custom.key, "my custom tag");
        assert_eq!(custom.label, "My Custom Tag");

        assert_eq!(classify_tag("Head").unwrap().label, "头部");
        assert_eq!(classify_tag("全身").unwrap().key, "fullbody");
    }

    #[test]
    fn dedupes_tags_case_insensitively() {
        let tags = classify_tags(&[
            "Accessory".to_string(),
            "accessory".to_string(),
            "Head".to_string(),
            "head".to_string(),
        ]);
        assert_eq!(tags.len(), 2);
        assert_eq!(tags[0].key, "accessory");
        assert_eq!(tags[1].key, "head");
    }

    #[test]
    fn parses_string_and_array_tags() {
        let string_tags = tags_from_value(Some(&Value::String("Head, Glasses,Accessory".into())));
        assert_eq!(string_tags, vec!["Head", "Glasses", "Accessory"]);
        let array_tags = tags_from_value(Some(&serde_json::json!(["Head", "Bikini"])));
        assert_eq!(array_tags, vec!["Head", "Bikini"]);
        assert!(tags_from_value(None).is_empty());
    }

    #[test]
    fn detail_select_matches_summary_column_order() {
        let unique = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = std::env::temp_dir().join(format!("vam-clothing-detail-{unique}"));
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
            "INSERT INTO clothing_items
             (package_id, internal_path, uid, display_name, creator, gender, item_type,
              preview_internal, tag_count, created_at, updated_at)
             VALUES (?1, 'Custom/Clothing/Female/a.vam', 'A:a', '上衣', 'A', 'female',
                     'ClothingFemale', '', 1, 'now', 'now')",
            params![package_id],
        )
        .unwrap();
        let clothing_id = conn.last_insert_rowid();
        conn.execute(
            "INSERT INTO clothing_item_tags(clothing_id, tag_key, tag_name, tag_group)
             VALUES (?1, 'top', 'Top', 'type')",
            params![clothing_id],
        )
        .unwrap();

        let mut stmt = conn.prepare(DETAIL_SELECT).unwrap();
        let (summary, preview, _path) = stmt
            .query_row(params![clothing_id], |row| {
                Ok((
                    summary_from_row(row)?,
                    row.get::<_, String>(19)?,
                    row.get::<_, String>(20)?,
                ))
            })
            .unwrap();
        assert_eq!(summary.display_name, "上衣");
        assert_eq!(summary.gender, "female");
        assert_eq!(summary.tag_count, 1);
        assert_eq!(summary.missing_dependency_count, 0);
        assert_eq!(preview, "");

        drop(stmt);
        drop(conn);
        std::fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn clothing_destination_is_predictable_and_unique() {
        let mut used = HashSet::new();
        let first = clothing_dest_rel(
            "female",
            "Author",
            "Pack",
            "红裙子",
            &mut used,
        );
        assert_eq!(
            first,
            "Custom/Clothing/Female/VaMManager/Author/Pack/红裙子.vam"
        );
        let second = clothing_dest_rel(
            "female",
            "Author",
            "Pack",
            "红裙子",
            &mut used,
        );
        assert_eq!(
            second,
            "Custom/Clothing/Female/VaMManager/Author/Pack/红裙子 (2).vam"
        );
        assert!(managed_sync_path(&first));
        assert!(!managed_sync_path("Custom/Clothing/Female/Author/a.vam"));
    }

    #[test]
    fn character_pin_auto_pins_and_releases_related_clothing() {
        let unique = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = std::env::temp_dir().join(format!("vam-clothing-autopin-{unique}"));
        let mut conn = crate::db::open(&root.join("data.db")).expect("open db");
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
            "INSERT INTO clothing_items
             (package_id, internal_path, uid, display_name, creator, gender, item_type,
              preview_internal, tag_count, created_at, updated_at)
             VALUES (?1, 'Custom/Clothing/Female/a.vam', 'A:a', '上衣', 'A', 'female',
                     'ClothingFemale', '', 0, 'now', 'now')",
            params![package_id],
        )
        .unwrap();
        let clothing_id = conn.last_insert_rowid();
        conn.execute(
            "INSERT INTO characters
             (package_id, internal_path, source_type, atom_id, display_name, gender,
              created_at, updated_at)
             VALUES (?1, 'Custom/Atom/Person/Appearance/a.vap', 'appearance', 'Person',
                     '人物', 'female', 'now', 'now')",
            params![package_id],
        )
        .unwrap();
        let character_id = conn.last_insert_rowid();
        conn.execute(
            "INSERT INTO character_refs(character_id, uid, asset_path, category, resolved_package_id, missing)
             VALUES (?1, 'SELF', 'Custom/Clothing/Female/a.vam', 'clothing', ?2, 0)",
            params![character_id, package_id],
        )
        .unwrap();

        conn.execute(
            "UPDATE characters SET pinned_preset = 1 WHERE id = ?1",
            params![character_id],
        )
        .unwrap();
        refresh_auto_pins(&mut conn, "g").unwrap();
        let (pinned, auto_pinned): (i64, i64) = conn
            .query_row(
                "SELECT pinned, auto_pinned FROM clothing_items WHERE id = ?1",
                params![clothing_id],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .unwrap();
        assert_eq!((pinned, auto_pinned), (1, 1));

        conn.execute(
            "UPDATE characters SET pinned_preset = 0 WHERE id = ?1",
            params![character_id],
        )
        .unwrap();
        refresh_auto_pins(&mut conn, "g").unwrap();
        let (pinned, auto_pinned): (i64, i64) = conn
            .query_row(
                "SELECT pinned, auto_pinned FROM clothing_items WHERE id = ?1",
                params![clothing_id],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .unwrap();
        assert_eq!((pinned, auto_pinned), (0, 0));

        // 手动取消固定后，人物固定联动不覆盖用户选择。
        conn.execute(
            "UPDATE characters SET pinned_preset = 1 WHERE id = ?1",
            params![character_id],
        )
        .unwrap();
        conn.execute(
            "UPDATE clothing_items SET pinned = 0, pin_override = 1 WHERE id = ?1",
            params![clothing_id],
        )
        .unwrap();
        refresh_auto_pins(&mut conn, "g").unwrap();
        let pinned: i64 = conn
            .query_row(
                "SELECT pinned FROM clothing_items WHERE id = ?1",
                params![clothing_id],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(pinned, 0);

        drop(conn);
        std::fs::remove_dir_all(&root).ok();
    }
}
