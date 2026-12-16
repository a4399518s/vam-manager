//! VaM Hub 集成：搜索 / 详情 / 依赖解析 / 并行下载安装 / 收藏夹。
//!
//! 所有出站 HTTP（API 与 .var 下载）都经过可配置代理，默认 127.0.0.1:10088。

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use anyhow::{anyhow, bail, Context, Result};
use futures_util::StreamExt;
use reqwest::header::COOKIE;
use reqwest::{Client, Proxy};
use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Emitter, State};
use tokio::io::AsyncWriteExt;

use crate::db;
use crate::scanner;
use crate::state::{AppState, ScanControl};

const HUB_API: &str = "https://hub.virtamate.com/citizenx/api.php";
const CONSENT_COOKIE: &str = "vamhubconsent=yes";

/// 与官方 VaM 客户端保持一致的 UA（Hub 不强制，但更稳妥）。
fn user_agent() -> reqwest::header::HeaderValue {
    reqwest::header::HeaderValue::from_static(
        "UnityPlayer/2018.1.9f1 (UnityWebRequest/1.0, libcurl/7.51.0-DEV)",
    )
}

// ---------------------------------------------------------------------------
// 代理配置
// ---------------------------------------------------------------------------

#[derive(Clone, Debug)]
pub struct ProxyConfig {
    pub enabled: bool,
    pub host: String,
    pub port: u16,
}

pub(crate) fn proxy_config(conn: &rusqlite::Connection) -> Result<ProxyConfig> {
    let enabled = db::get_setting(conn, "proxy_enabled")?
        .map(|v| !v.is_empty() && v != "0")
        .unwrap_or(true);
    let host = db::get_setting(conn, "proxy_host")?
        .filter(|v| !v.is_empty())
        .unwrap_or_else(|| "127.0.0.1".into());
    let port = db::get_setting(conn, "proxy_port")?
        .and_then(|v| v.trim().parse::<u16>().ok())
        .filter(|p| *p > 0)
        .unwrap_or(10088);
    Ok(ProxyConfig {
        enabled,
        host,
        port,
    })
}

pub(crate) fn build_client(proxy: &ProxyConfig) -> Result<Client> {
    let mut builder = Client::builder()
        .user_agent(user_agent())
        .connect_timeout(Duration::from_secs(10))
        // 只限制“两次数据之间的空闲时间”，不限制整个下载时长，避免大文件超时。
        .read_timeout(Duration::from_secs(90));
    if proxy.enabled && !proxy.host.is_empty() {
        let url = format!("http://{}:{}", proxy.host, proxy.port);
        builder = builder.proxy(Proxy::all(url)?);
    }
    Ok(builder.build().context("构建 HTTP 客户端失败")?)
}

fn client_from_state(state: &State<'_, AppState>) -> Result<Client> {
    let conn = state.db.lock();
    build_client(&proxy_config(&conn)?)
}

// ---------------------------------------------------------------------------
// Hub API 类型
// ---------------------------------------------------------------------------

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HubFile {
    pub package_id: String,
    pub filename: String,
    /// Hub 返回的字符串数字。
    pub file_size: String,
    pub license_type: Option<String>,
    pub creator_name: Option<String>,
    pub username: Option<String>,
    pub program_version: Option<String>,
    pub attachment_id: Option<String>,
    pub url_hosted: Option<String>,
}

/// Hub 字段偶尔从字符串变成数字/布尔，统一按文本读取，避免整页解析失败。
fn hub_text(value: Option<&serde_json::Value>) -> String {
    match value {
        Some(serde_json::Value::String(text)) => text.clone(),
        Some(serde_json::Value::Number(number)) => number.to_string(),
        Some(serde_json::Value::Bool(flag)) => flag.to_string(),
        _ => String::new(),
    }
}

fn hub_opt_text(value: Option<&serde_json::Value>) -> Option<String> {
    let text = hub_text(value);
    (!text.is_empty()).then_some(text)
}

fn hub_count(value: Option<&serde_json::Value>) -> Option<u64> {
    match value {
        Some(serde_json::Value::Number(number)) => number
            .as_u64()
            .or_else(|| number.as_f64().map(|n| n.max(0.0) as u64)),
        Some(serde_json::Value::String(text)) => text.trim().parse().ok(),
        _ => None,
    }
}

fn hub_pick<'a>(value: &'a serde_json::Value, keys: &[&str]) -> Option<&'a serde_json::Value> {
    keys.iter()
        .find_map(|key| value.get(*key))
        .filter(|item| !item.is_null())
}

impl<'de> Deserialize<'de> for HubFile {
    fn deserialize<D>(deserializer: D) -> std::result::Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        let value = serde_json::Value::deserialize(deserializer)?;
        Ok(HubFile {
            package_id: hub_text(hub_pick(&value, &["packageId", "package_id"])),
            filename: hub_text(hub_pick(&value, &["filename"])),
            file_size: hub_text(hub_pick(&value, &["fileSize", "file_size"])),
            license_type: hub_opt_text(hub_pick(&value, &["licenseType", "license_type"])),
            creator_name: hub_opt_text(hub_pick(&value, &["creatorName", "creator_name"])),
            username: hub_opt_text(hub_pick(&value, &["username"])),
            program_version: hub_opt_text(hub_pick(&value, &["programVersion", "program_version"])),
            attachment_id: hub_opt_text(hub_pick(&value, &["attachmentId", "attachment_id"])),
            url_hosted: hub_opt_text(hub_pick(&value, &["urlHosted", "url_hosted"])),
        })
    }
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HubResource {
    pub package_id: String,
    pub resource_id: String,
    pub title: String,
    pub tag_line: Option<String>,
    pub username: Option<String>,
    pub r#type: Option<String>,
    pub category: Option<String>,
    /// 逗号分隔字符串。
    pub tags: Option<String>,
    pub image_url: Option<String>,
    pub icon_url: Option<String>,
    pub download_count: String,
    pub rating_avg: Option<String>,
    pub review_count: Option<String>,
    /// unix 秒（字符串）。
    pub last_update: Option<String>,
    pub version_string: Option<String>,
    pub hub_downloadable: Option<String>,
    pub dependency_count: Option<u64>,
    pub promotional_link: Option<String>,
    pub external_url: Option<String>,
    pub hub_files: Vec<HubFile>,
}

impl<'de> Deserialize<'de> for HubResource {
    fn deserialize<D>(deserializer: D) -> std::result::Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        let value = serde_json::Value::deserialize(deserializer)?;
        let hub_files = hub_pick(&value, &["hubFiles", "hub_files"])
            .and_then(|item| item.as_array())
            .map(|list| {
                list.iter()
                    .filter_map(|item| serde_json::from_value::<HubFile>(item.clone()).ok())
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default();
        Ok(HubResource {
            package_id: hub_text(hub_pick(&value, &["packageId", "package_id"])),
            resource_id: hub_text(hub_pick(&value, &["resourceId", "resource_id"])),
            title: hub_text(hub_pick(&value, &["title"])),
            tag_line: hub_opt_text(hub_pick(&value, &["tagLine", "tag_line"])),
            username: hub_opt_text(hub_pick(&value, &["username"])),
            r#type: hub_opt_text(hub_pick(&value, &["type"])),
            category: hub_opt_text(hub_pick(&value, &["category"])),
            tags: hub_opt_text(hub_pick(&value, &["tags"])),
            image_url: hub_opt_text(hub_pick(&value, &["imageUrl", "image_url"])),
            icon_url: hub_opt_text(hub_pick(&value, &["iconUrl", "icon_url"])),
            download_count: hub_text(hub_pick(&value, &["downloadCount", "download_count"])),
            rating_avg: hub_opt_text(hub_pick(&value, &["ratingAvg", "rating_avg"])),
            review_count: hub_opt_text(hub_pick(&value, &["reviewCount", "review_count"])),
            last_update: hub_opt_text(hub_pick(&value, &["lastUpdate", "last_update"])),
            version_string: hub_opt_text(hub_pick(&value, &["versionString", "version_string"])),
            hub_downloadable: hub_opt_text(hub_pick(&value, &["hubDownloadable", "hub_downloadable"])),
            dependency_count: hub_count(hub_pick(&value, &["dependencyCount", "dependency_count"])),
            promotional_link: hub_opt_text(hub_pick(&value, &["promotionalLink", "promotional_link"])),
            external_url: hub_opt_text(hub_pick(&value, &["externalUrl", "external_url"])),
            hub_files,
        })
    }
}

#[derive(Clone, Serialize)]
pub struct HubMeta {
    pub sorts: Vec<String>,
    pub types: Vec<String>,
}

static META_CACHE: std::sync::OnceLock<Mutex<Option<(Instant, HubMeta)>>> =
    std::sync::OnceLock::new();

fn meta_cache() -> &'static Mutex<Option<(Instant, HubMeta)>> {
    META_CACHE.get_or_init(|| Mutex::new(None))
}

#[derive(Deserialize)]
pub struct HubSearchQuery {
    #[serde(default)]
    pub search: Option<String>,
    #[serde(default, rename = "type")]
    pub resource_type: Option<String>,
    #[serde(default)]
    pub username: Option<String>,
    #[serde(default)]
    pub tags: Option<String>,
    #[serde(default)]
    pub sort: Option<String>,
    #[serde(default)]
    pub page: Option<u32>,
    #[serde(default)]
    pub perpage: Option<u32>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HubSearchResult {
    pub total_found: u64,
    pub total_pages: u32,
    pub page: u32,
    pub resources: Vec<HubResource>,
}

/// 依赖条目（已扁平化，含下载信息）。
#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HubDepInfo {
    /// 基础包名，如 "Molmark.Cumpack"。
    pub package_name: String,
    /// 原始依赖引用（filename 字段原样），如 "Molmark.Cumpack.latest"。
    pub dep_ref: String,
    /// 原始版本段：latest / minN / 数字。
    pub version: Option<String>,
    /// Hub 解析出的具体版本号；无法解析时为 None。
    pub latest_version: Option<String>,
    pub resource_id: Option<String>,
    pub file_size: Option<u64>,
    /// 可直接下载的 URL；无法解析时为 None（需要 findPackages 兜底）。
    pub download_url: Option<String>,
    /// 本地是否已安装任意版本（仅详情接口填充）。
    #[serde(default)]
    pub locally_installed: bool,
}

#[derive(Serialize)]
pub struct HubDetail {
    #[serde(flatten)]
    pub resource: HubResource,
    pub dependencies: Vec<HubDepInfo>,
}

// ---------------------------------------------------------------------------
// 安装任务类型
// ---------------------------------------------------------------------------

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HubInstallPlan {
    pub resource_id: String,
    pub title: String,
    /// 需要下载的文件数（不含本地已有）。
    pub total_files: usize,
    pub skipped_existing: usize,
    /// 无法解析下载来源的依赖引用。
    pub unresolved: Vec<String>,
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HubInstallProgress {
    pub resource_id: String,
    pub title: String,
    pub total_files: usize,
    pub done_files: usize,
    pub failed_files: usize,
    pub current_file: String,
    pub bytes_done: u64,
    pub bytes_total: u64,
}

#[derive(Clone, Serialize)]
pub struct HubFailedFile {
    pub file: String,
    pub error: String,
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HubInstallReport {
    pub resource_id: String,
    pub downloaded: usize,
    pub skipped_existing: usize,
    pub unresolved: Vec<String>,
    pub failed: Vec<HubFailedFile>,
    pub bytes_downloaded: u64,
    pub cancelled: bool,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HubProxyTestResult {
    pub ok: bool,
    pub latency_ms: u64,
    pub message: String,
}

// ---------------------------------------------------------------------------
// API 调用
// ---------------------------------------------------------------------------

async fn hub_post(
    client: &Client,
    action: &str,
    extra: serde_json::Value,
) -> Result<serde_json::Value> {
    let mut payload = serde_json::json!({ "source": "VaM", "action": action });
    if let Some(obj) = extra.as_object() {
        for (key, value) in obj {
            payload[key] = value.clone();
        }
    }
    let response: serde_json::Value = client
        .post(HUB_API)
        .timeout(Duration::from_secs(30))
        .json(&payload)
        .send()
        .await?
        .error_for_status()?
        .json()
        .await?;
    if response.get("status").and_then(|s| s.as_str()) == Some("error") {
        bail!(
            "Hub 接口错误：{}",
            response
                .get("error")
                .and_then(|e| e.as_str())
                .unwrap_or("未知错误")
        );
    }
    Ok(response)
}

fn v_opt_str(value: &serde_json::Value) -> Option<String> {
    match value {
        serde_json::Value::String(s) if !s.is_empty() && s.as_str() != "null" => Some(s.clone()),
        serde_json::Value::Number(n) => Some(n.to_string()),
        _ => None,
    }
}

fn v_opt_u64(value: &serde_json::Value) -> Option<u64> {
    value
        .as_u64()
        .or_else(|| value.as_str().and_then(|s| s.parse().ok()))
}

/// 从详情响应中解析依赖列表。
fn parse_dependencies(response: &serde_json::Value) -> Vec<HubDepInfo> {
    let mut dependencies: Vec<HubDepInfo> = Vec::new();
    if let Some(map) = response.get("dependencies").and_then(|v| v.as_object()) {
        for entries in map.values() {
            if let Some(list) = entries.as_array() {
                for entry in list {
                    let package_name = match entry
                        .get("packageName")
                        .and_then(|v| v.as_str())
                        .filter(|s| !s.is_empty())
                    {
                        Some(s) => s.to_string(),
                        None => continue,
                    };
                    dependencies.push(HubDepInfo {
                        dep_ref: entry
                            .get("filename")
                            .and_then(|v| v.as_str())
                            .filter(|s| !s.is_empty() && *s != "null")
                            .unwrap_or(&package_name)
                            .to_string(),
                        package_name,
                        version: v_opt_str(
                            entry.get("version").unwrap_or(&serde_json::Value::Null),
                        ),
                        latest_version: v_opt_str(
                            entry
                                .get("latest_version")
                                .unwrap_or(&serde_json::Value::Null),
                        ),
                        resource_id: v_opt_str(
                            entry.get("resource_id").unwrap_or(&serde_json::Value::Null),
                        ),
                        file_size: v_opt_u64(
                            entry.get("file_size").unwrap_or(&serde_json::Value::Null),
                        ),
                        download_url: v_opt_str(
                            entry.get("downloadUrl").unwrap_or(&serde_json::Value::Null),
                        )
                        .or_else(|| {
                            v_opt_str(entry.get("latestUrl").unwrap_or(&serde_json::Value::Null))
                        }),
                        locally_installed: false,
                    });
                }
            }
        }
    }
    dependencies
}

/// 批量把依赖引用解析为 Hub 文件元数据（findPackages，每批 ≤50）。
async fn find_packages_batched(
    client: &Client,
    keys: &[String],
) -> HashMap<String, serde_json::Value> {
    let mut out = HashMap::new();
    for chunk in keys.chunks(50) {
        if chunk.is_empty() {
            continue;
        }
        let list = chunk.join(",");
        match hub_post(
            client,
            "findPackages",
            serde_json::json!({ "packages": list }),
        )
        .await
        {
            Ok(response) => {
                if let Some(pkgs) = response.get("packages").and_then(|v| v.as_object()) {
                    for (key, value) in pkgs {
                        out.insert(key.clone(), value.clone());
                    }
                }
            }
            Err(error) => eprintln!("findPackages batch failed: {error}"),
        }
    }
    out
}

// ---------------------------------------------------------------------------
// Tauri 命令：元数据 / 搜索 / 详情
// ---------------------------------------------------------------------------

#[tauri::command(async)]
pub async fn hub_meta(state: State<'_, AppState>, force: Option<bool>) -> Result<HubMeta, String> {
    if !force.unwrap_or(false) {
        if let Some((at, ref meta)) = meta_cache().lock().unwrap().clone() {
            if at.elapsed() < Duration::from_secs(3600) {
                return Ok(meta.clone());
            }
        }
    }

    let client = client_from_state(&state).map_err(|e| e.to_string())?;
    let response = hub_post(&client, "getInfo", serde_json::json!({}))
        .await
        .map_err(|e| e.to_string())?;
    let sorts: Vec<String> = response
        .get("sort")
        .and_then(|v| v.as_array())
        .map(|list| {
            list.iter()
                .filter_map(|i| i.as_str().map(String::from))
                .collect()
        })
        .unwrap_or_default();
    let types: Vec<String> = response
        .get("type")
        .and_then(|v| v.as_array())
        .map(|list| {
            list.iter()
                .filter_map(|i| i.as_str().map(String::from))
                .collect()
        })
        .unwrap_or_default();

    let meta = HubMeta { sorts, types };
    *meta_cache().lock().unwrap() = Some((Instant::now(), meta.clone()));
    Ok(meta)
}

#[tauri::command(async)]
pub async fn hub_search(
    state: State<'_, AppState>,
    query: HubSearchQuery,
) -> Result<HubSearchResult, String> {
    let client = client_from_state(&state).map_err(|e| e.to_string())?;

    let mut extra = serde_json::json!({
        "latest_image": "Y",
        "perpage": query.perpage.unwrap_or(60),
        "page": query.page.unwrap_or(1),
        // 同时匹配作者 / 标签，体验更接近资源管理器。
        "searchall": "true",
    });
    if let Some(search) = query.search.filter(|s| !s.trim().is_empty()) {
        extra["search"] = serde_json::json!(search);
    }
    if let Some(resource_type) = query.resource_type.filter(|s| !s.is_empty()) {
        extra["type"] = serde_json::json!(resource_type);
    }
    if let Some(username) = query.username.filter(|s| !s.is_empty()) {
        extra["username"] = serde_json::json!(username);
    }
    if let Some(tags) = query.tags.filter(|s| !s.is_empty()) {
        extra["tags"] = serde_json::json!(tags);
    }
    if let Some(sort) = query.sort.filter(|s| !s.is_empty()) {
        extra["sort"] = serde_json::json!(sort);
    }

    let response = hub_post(&client, "getResources", extra)
        .await
        .map_err(|e| e.to_string())?;
    let pagination = response.get("pagination").cloned().unwrap_or_default();
    let total_found: u64 = pagination
        .get("total_found")
        .and_then(v_opt_u64)
        .unwrap_or(0);
    let total_pages: u32 = pagination
        .get("total_pages")
        .and_then(|v| v_opt_u64(v).map(|n| n as u32))
        .unwrap_or(0);

    let resources: Vec<HubResource> = response
        .get("resources")
        .and_then(|value| value.as_array())
        .map(|list| {
            list.iter()
                .filter_map(|item| serde_json::from_value::<HubResource>(item.clone()).ok())
                .collect()
        })
        .unwrap_or_default();

    Ok(HubSearchResult {
        total_found,
        total_pages,
        page: query.page.unwrap_or(1),
        resources,
    })
}

#[tauri::command(async)]
pub async fn hub_detail(
    state: State<'_, AppState>,
    resource_id: Option<String>,
    package_name: Option<String>,
) -> Result<HubDetail, String> {
    let client = client_from_state(&state).map_err(|e| e.to_string())?;

    let mut extra = serde_json::json!({ "latest_image": "Y" });
    if let Some(id) = resource_id.filter(|s| !s.is_empty()) {
        extra["resource_id"] = serde_json::json!(id);
    } else if let Some(name) = package_name.filter(|s| !s.is_empty()) {
        extra["package_name"] = serde_json::json!(name);
    } else {
        return Err("缺少 resource_id 或 package_name".into());
    }
    let id_label = extra
        .get("resource_id")
        .and_then(|v| v.as_str())
        .unwrap_or("?")
        .to_string();

    let response = hub_post(&client, "getResourceDetail", extra)
        .await
        .map_err(|e| e.to_string())?;

    // 顶层即资源字段（与 getResources.resources[*] 同构，另加 dependencies）。
    let resource: HubResource = serde_json::from_value(response.clone())
        .map_err(|e| format!("解析资源详情失败：{e}（resource_id={id_label}）"))?;

    let mut dependencies = parse_dependencies(&response);
    // 标记本地安装状态（任意版本）。
    {
        let conn = state.db.lock();
        for dep in &mut dependencies {
            if let Some((author, name)) = dep.package_name.split_once('.') {
                dep.locally_installed =
                    db::local_package_any_version(&conn, author, name).unwrap_or(false);
            }
        }
    }

    Ok(HubDetail {
        resource,
        dependencies,
    })
}

// ---------------------------------------------------------------------------
// Tauri 命令：收藏夹
// ---------------------------------------------------------------------------

#[tauri::command(async)]
pub async fn hub_wishlist_list(state: State<'_, AppState>) -> Result<Vec<HubResource>, String> {
    let conn = state.db.lock();
    let rows = db::wishlist_rows(&conn).map_err(|e| e.to_string())?;
    Ok(rows
        .into_iter()
        .filter_map(|(_, payload)| serde_json::from_str::<HubResource>(&payload).ok())
        .collect())
}

#[tauri::command(async)]
pub async fn hub_wishlist_add(
    state: State<'_, AppState>,
    resource: HubResource,
) -> Result<(), String> {
    if resource.resource_id.is_empty() || resource.title.is_empty() {
        return Err("无效的资源数据".into());
    }
    let payload = serde_json::to_string(&resource).map_err(|e| e.to_string())?;
    let mut conn = state.db.lock();
    db::wishlist_upsert(&mut conn, &resource.resource_id, &payload).map_err(|e| e.to_string())
}

#[tauri::command(async)]
pub async fn hub_wishlist_remove(
    state: State<'_, AppState>,
    resource_id: String,
) -> Result<(), String> {
    let mut conn = state.db.lock();
    db::wishlist_remove(&mut conn, &resource_id).map_err(|e| e.to_string())
}

#[tauri::command(async)]
pub async fn hub_wishlist_clear(state: State<'_, AppState>) -> Result<(), String> {
    let mut conn = state.db.lock();
    db::wishlist_clear(&mut conn).map_err(|e| e.to_string())
}

// ---------------------------------------------------------------------------
// Tauri 命令：代理测试
// ---------------------------------------------------------------------------

#[tauri::command(async)]
pub async fn hub_test_proxy(state: State<'_, AppState>) -> Result<HubProxyTestResult, String> {
    let client = client_from_state(&state).map_err(|e| e.to_string())?;
    let started = Instant::now();
    match hub_post(&client, "getInfo", serde_json::json!({})).await {
        Ok(_) => {
            let ms = started.elapsed().as_millis() as u64;
            Ok(HubProxyTestResult {
                ok: true,
                latency_ms: ms,
                message: format!("Hub 连接正常，耗时 {}ms", ms),
            })
        }
        Err(error) => Ok(HubProxyTestResult {
            ok: false,
            latency_ms: started.elapsed().as_millis() as u64,
            message: error.to_string(),
        }),
    }
}

// ---------------------------------------------------------------------------
// 安装：依赖解析 + 并行下载
// ---------------------------------------------------------------------------

struct DownloadItem {
    url: String,
    file_name: String,
    size_hint: u64,
}

fn usable_url(url: Option<&str>) -> Option<String> {
    url.map(str::trim)
        .filter(|u| !u.is_empty() && *u != "null" && !u.ends_with("?file="))
        .map(String::from)
}

struct JobShared {
    resource_id: String,
    title: String,
    total_files: usize,
    done_files: usize,
    failed: Vec<HubFailedFile>,
    unresolved: Vec<String>,
    current_file: String,
    bytes_done: AtomicU64,
    bytes_total: u64,
    last_emit: Instant,
}

fn emit_progress(app: &AppHandle, shared: &JobShared) {
    let _ = app.emit(
        "hub-install-progress",
        HubInstallProgress {
            resource_id: shared.resource_id.clone(),
            title: shared.title.clone(),
            total_files: shared.total_files,
            done_files: shared.done_files + shared.failed.len(),
            failed_files: shared.failed.len(),
            current_file: shared.current_file.clone(),
            bytes_done: shared.bytes_done.load(Ordering::Relaxed),
            bytes_total: shared.bytes_total,
        },
    );
}

async fn download_one(
    app: &AppHandle,
    client: &Client,
    item: &DownloadItem,
    dest_dir: &Path,
    cancel: Arc<AtomicBool>,
    shared: Arc<Mutex<JobShared>>,
) -> Result<()> {
    let part_path = dest_dir.join(format!(".{}.part", item.file_name));
    let final_path = dest_dir.join(&item.file_name);

    let response = client
        .get(&item.url)
        .header(COOKIE, CONSENT_COOKIE)
        .send()
        .await?;
    let status = response.status();
    if !status.is_success() {
        bail!("HTTP {}", status.as_u16());
    }

    let mut file = tokio::fs::File::create(&part_path).await?;
    let mut stream = response.bytes_stream();
    while let Some(chunk) = stream.next().await {
        if cancel.load(Ordering::SeqCst) {
            let _ = tokio::fs::remove_file(&part_path).await;
            return Err(anyhow!("cancelled"));
        }
        let chunk = chunk.context("下载中断（连接被重置）")?;
        file.write_all(&chunk).await?;

        // 节流推送字节进度，避免事件风暴。
        {
            let mut guard = shared.lock().unwrap();
            guard
                .bytes_done
                .fetch_add(chunk.len() as u64, Ordering::Relaxed);
            if guard.last_emit.elapsed() > Duration::from_millis(300) {
                guard.last_emit = Instant::now();
                emit_progress(app, &guard);
            }
        }
    }
    file.flush().await?;

    if final_path.exists() {
        // 并发竞态下已有同名文件（例如用户手动放入），视为已存在。
        let _ = tokio::fs::remove_file(&part_path).await;
        return Ok(());
    }
    tokio::fs::rename(&part_path, &final_path).await?;
    Ok(())
}

fn default_destination(state: &AppState, game_id: &str) -> Result<PathBuf, String> {
    let conn = state.db.lock();
    if db::get_game(&conn, game_id)
        .map_err(|e| e.to_string())?
        .is_none()
    {
        return Err("请先添加游戏本体".into());
    }
    let libraries = db::list_libraries(&conn, game_id).map_err(|e| e.to_string())?;
    // Hub 下载只写入用户自己的资源库，绝不放进 VaM 本体的 AddonPackages。
    let target = libraries
        .iter()
        .find(|l| l.kind != "default" && l.enabled)
        .ok_or("还没有可用的资源库。请先在设置中添加你自己的包目录（不要选择 VaM 本体目录），Hub 下载会保存到那里")?;
    Ok(PathBuf::from(target.path.clone()))
}

#[tauri::command(async)]
pub async fn hub_install(
    app: AppHandle,
    state: State<'_, AppState>,
    game_id: String,
    resource_id: Option<String>,
) -> Result<HubInstallPlan, String> {
    let resource_id = resource_id.filter(|s| !s.is_empty()).ok_or("缺少资源 ID")?;

    // 1) 目标目录：默认资源库（AddonPackages），否则第一个启用的库。
    let dest_dir = default_destination(&state, &game_id)?;

    // 2) 同一时间只允许一个安装任务。
    {
        let active = state.hub.active.lock().unwrap();
        if active.is_some() {
            return Err("已有安装任务正在进行".into());
        }
    }

    let client = client_from_state(&state).map_err(|e| e.to_string())?;

    // 3) 拉取详情（权威数据源）。
    let response = hub_post(
        &client,
        "getResourceDetail",
        serde_json::json!({ "latest_image": "Y", "resource_id": resource_id }),
    )
    .await
    .map_err(|e| format!("获取资源详情失败：{e}"))?;
    let detail: HubDetail = {
        let resource: HubResource = serde_json::from_value(response.clone())
            .map_err(|_| "Hub 返回了无法解析的资源详情".to_string())?;
        HubDetail {
            resource,
            dependencies: parse_dependencies(&response),
        }
    };

    // 4) 组装下载清单（主文件 + 缺失依赖），跳过本地已有。
    let mut items: Vec<DownloadItem> = Vec::new();
    let mut seen_files: HashSet<String> = HashSet::new();
    let mut skipped_existing = 0usize;
    let mut unresolved: Vec<String> = Vec::new();

    for file in &detail.resource.hub_files {
        if file.filename.is_empty() {
            continue;
        }
        let Some(url) = usable_url(file.url_hosted.as_deref()) else {
            continue;
        };
        let exists =
            db::local_file_exists(&state.db.lock(), &file.filename).unwrap_or(false);
        if exists || !seen_files.insert(file.filename.clone()) {
            skipped_existing += 1;
            continue;
        }
        items.push(DownloadItem {
            url,
            file_name: file.filename.clone(),
            size_hint: file.file_size.parse().unwrap_or(0),
        });
    }

    // 依赖：本地已有任意版本 → 跳过；否则需要下载来源。
    let mut needs_fallback: Vec<String> = Vec::new();
    for dep in &detail.dependencies {
        let (author, name) = match dep.package_name.split_once('.') {
            Some(pair) => pair,
            None => continue,
        };
        if db::local_package_any_version(&state.db.lock(), author, name).unwrap_or(false)
        {
            skipped_existing += 1;
            continue;
        }
        let direct_ok =
            usable_url(dep.download_url.as_deref()).is_some() && dep.latest_version.is_some();
        if !direct_ok {
            needs_fallback.push(dep.dep_ref.clone());
        }
    }

    // 批量兜底解析（findPackages）。
    let fallbacks = find_packages_batched(&client, &needs_fallback).await;

    for dep in &detail.dependencies {
        let (author, name) = match dep.package_name.split_once('.') {
            Some(pair) => pair,
            None => continue,
        };
        if db::local_package_any_version(&state.db.lock(), author, name).unwrap_or(false)
        {
            continue; // 上面已计数
        }

        let item: Option<DownloadItem> = if let (Some(url), Some(version)) = (
            usable_url(dep.download_url.as_deref()),
            dep.latest_version.clone(),
        ) {
            Some(DownloadItem {
                url,
                file_name: format!("{}.{}.var", dep.package_name, version),
                size_hint: dep.file_size.unwrap_or(0),
            })
        } else if let Some(entry) = fallbacks.get(&dep.dep_ref) {
            match (
                v_opt_str(entry.get("filename").unwrap_or(&serde_json::Value::Null)),
                usable_url(
                    v_opt_str(entry.get("downloadUrl").unwrap_or(&serde_json::Value::Null))
                        .as_deref(),
                ),
            ) {
                (Some(filename), Some(url)) if filename.ends_with(".var") => Some(DownloadItem {
                    url,
                    file_name: filename,
                    size_hint: v_opt_u64(
                        entry.get("file_size").unwrap_or(&serde_json::Value::Null),
                    )
                    .unwrap_or(0),
                }),
                _ => None,
            }
        } else {
            None
        };

        match item {
            Some(item) => {
                if seen_files.insert(item.file_name.clone()) {
                    items.push(item);
                } else {
                    skipped_existing += 1;
                }
            }
            // 无法解析的依赖不阻塞安装：记入 unresolved，其余照常下载。
            None => unresolved.push(dep.dep_ref.clone()),
        }
    }

    if items.is_empty() {
        return Err("没有需要下载的包：本地已包含该资源及其全部依赖".into());
    }

    // 5) 启动后台任务（命令立即返回，进度通过事件推送）。
    let total_to_download = items.len();
    let cancel = Arc::new(AtomicBool::new(false));
    *state.hub.active.lock().unwrap() = Some(cancel.clone());
    let active_slot = state.hub.active.clone();

    let bytes_total: u64 = items.iter().map(|i| i.size_hint).sum();
    let shared = Arc::new(Mutex::new(JobShared {
        resource_id: detail.resource.resource_id.clone(),
        title: detail.resource.title.clone(),
        total_files: items.len(),
        done_files: 0,
        failed: Vec::new(),
        current_file: "准备下载…".into(),
        bytes_done: AtomicU64::new(0),
        bytes_total,
        last_emit: Instant::now(),
        unresolved: unresolved.clone(),
    }));

    let db = state.db.clone();
    let dirs = state.dirs.clone();
    tokio::spawn(async move {
        run_install_job(
            app,
            client,
            db,
            dirs,
            game_id,
            dest_dir,
            items,
            shared,
            cancel,
            active_slot,
        )
        .await;
    });

    Ok(HubInstallPlan {
        resource_id: detail.resource.resource_id.clone(),
        title: detail.resource.title.clone(),
        total_files: total_to_download,
        skipped_existing,
        unresolved,
    })
}

#[tauri::command(async)]
pub async fn hub_cancel_install(state: State<'_, AppState>) -> Result<(), String> {
    let active = state.hub.active.lock().unwrap();
    if let Some(cancel) = active.as_ref() {
        cancel.store(true, Ordering::SeqCst);
        Ok(())
    } else {
        Err("当前没有进行中的安装任务".into())
    }
}

/// 汇总当前游戏全部缺失依赖，从 Hub 批量解析并下载。
/// 文件统一落到资源库根目录下的 `hub` 子目录，避免和用户的包目录混在一起。
#[tauri::command(async)]
pub async fn hub_install_missing_deps(
    app: AppHandle,
    state: State<'_, AppState>,
    game_id: String,
) -> Result<HubInstallPlan, String> {
    let dest_dir = default_destination(&state, &game_id)?.join("hub");

    {
        let active = state.hub.active.lock().unwrap();
        if active.is_some() {
            return Err("已有安装任务正在进行".into());
        }
    }

    let refs = {
        let conn = state.db.lock();
        db::missing_dependency_packages(&conn, &game_id).map_err(|e| e.to_string())?
    };
    if refs.is_empty() {
        return Err("当前资源库没有缺失依赖".into());
    }

    let client = client_from_state(&state).map_err(|e| e.to_string())?;
    let keys: Vec<String> = refs
        .iter()
        .map(|(author, package)| format!("{author}.{package}"))
        .collect();
    let fallbacks = find_packages_batched(&client, &keys).await;

    let mut items: Vec<DownloadItem> = Vec::new();
    let mut seen_files: HashSet<String> = HashSet::new();
    let mut skipped_existing = 0usize;
    let mut unresolved: Vec<String> = Vec::new();

    for key in &keys {
        let prefix = format!("{}.", key.to_lowercase());
        let entry = fallbacks
            .get(key)
            .or_else(|| fallbacks.get(&format!("{key}.latest")))
            .or_else(|| {
                fallbacks
                    .iter()
                    .find(|(name, _)| name.to_lowercase().starts_with(&prefix))
                    .map(|(_, value)| value)
            });
        let Some(entry) = entry else {
            unresolved.push(key.clone());
            continue;
        };
        let filename = v_opt_str(entry.get("filename").unwrap_or(&serde_json::Value::Null))
            .filter(|name| name.to_lowercase().ends_with(".var"));
        let url = usable_url(
            v_opt_str(entry.get("downloadUrl").unwrap_or(&serde_json::Value::Null)).as_deref(),
        );
        let (Some(filename), Some(url)) = (filename, url) else {
            unresolved.push(key.clone());
            continue;
        };
        let exists = db::local_file_exists(&state.db.lock(), &filename).unwrap_or(false);
        if exists || !seen_files.insert(filename.clone()) {
            skipped_existing += 1;
            continue;
        }
        items.push(DownloadItem {
            url,
            file_name: filename,
            size_hint: v_opt_u64(entry.get("file_size").unwrap_or(&serde_json::Value::Null))
                .unwrap_or(0),
        });
    }

    if items.is_empty() {
        if !unresolved.is_empty() {
            return Err(format!(
                "{} 个缺失依赖无法在 Hub 解析下载",
                unresolved.len()
            ));
        }
        return Err("缺失依赖对应的包已在本地，请重新扫描资源库".into());
    }

    let total_to_download = items.len();
    let title = format!("缺失依赖（{} 个包）", total_to_download);
    let cancel = Arc::new(AtomicBool::new(false));
    *state.hub.active.lock().unwrap() = Some(cancel.clone());
    let active_slot = state.hub.active.clone();

    let bytes_total: u64 = items.iter().map(|i| i.size_hint).sum();
    let shared = Arc::new(Mutex::new(JobShared {
        resource_id: "missing-deps".into(),
        title: title.clone(),
        total_files: items.len(),
        done_files: 0,
        failed: Vec::new(),
        current_file: "准备下载…".into(),
        bytes_done: AtomicU64::new(0),
        bytes_total,
        last_emit: Instant::now(),
        unresolved: unresolved.clone(),
    }));

    let db = state.db.clone();
    let dirs = state.dirs.clone();
    tokio::spawn(async move {
        run_install_job(
            app,
            client,
            db,
            dirs,
            game_id,
            dest_dir,
            items,
            shared,
            cancel,
            active_slot,
        )
        .await;
    });

    Ok(HubInstallPlan {
        resource_id: "missing-deps".into(),
        title,
        total_files: total_to_download,
        skipped_existing,
        unresolved,
    })
}

fn image_extension(url: &str) -> &'static str {
    let lower = url.split('?').next().unwrap_or(url).to_lowercase();
    if lower.ends_with(".png") {
        "png"
    } else if lower.ends_with(".webp") {
        "webp"
    } else if lower.ends_with(".gif") {
        "gif"
    } else {
        "jpg"
    }
}

/// 把 Hub 图片缓存到本地，避免每次浏览都重新下载。
#[tauri::command(async)]
pub async fn hub_image(state: State<'_, AppState>, url: String) -> Result<String, String> {
    let url = url.trim().to_string();
    if url.is_empty() {
        return Err("缺少图片地址".into());
    }
    let cache_dir = state.dirs.cache_path().join("hub_images");
    tokio::fs::create_dir_all(&cache_dir)
        .await
        .map_err(|e| e.to_string())?;
    let key = {
        use std::hash::{Hash, Hasher};
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        url.hash(&mut hasher);
        format!("{:016x}.{}", hasher.finish(), image_extension(&url))
    };
    let path = cache_dir.join(&key);
    if let Ok(meta) = tokio::fs::metadata(&path).await {
        if meta.len() > 0 {
            return Ok(path.to_string_lossy().to_string());
        }
    }

    let client = client_from_state(&state).map_err(|e| e.to_string())?;
    let response = client
        .get(&url)
        .header(COOKIE, CONSENT_COOKIE)
        .send()
        .await
        .map_err(|e| format!("图片下载失败：{e}"))?;
    if !response.status().is_success() {
        return Err(format!("图片下载失败：HTTP {}", response.status().as_u16()));
    }
    let bytes = response.bytes().await.map_err(|e| e.to_string())?;
    if bytes.is_empty() {
        return Err("图片内容为空".into());
    }
    let tmp = cache_dir.join(format!("{key}.part"));
    tokio::fs::write(&tmp, &bytes)
        .await
        .map_err(|e| e.to_string())?;
    let _ = tokio::fs::rename(&tmp, &path).await;
    Ok(path.to_string_lossy().to_string())
}

async fn run_install_job(
    app: AppHandle,
    client: Client,
    db: crate::state::Db,
    dirs: crate::state::AppDirs,
    game_id: String,
    dest_dir: PathBuf,
    items: Vec<DownloadItem>,
    shared: Arc<Mutex<JobShared>>,
    cancel: Arc<AtomicBool>,
    active_slot: Arc<Mutex<Option<Arc<AtomicBool>>>>,
) {
    // 下载与 API 使用同一个（带代理的）客户端。

    if let Err(error) = tokio::fs::create_dir_all(&dest_dir).await {
        let _ = app.emit("hub-install-error", format!("无法创建目录：{error}"));
        *active_slot.lock().unwrap() = None;
        return;
    }

    emit_progress(&app, &shared.lock().unwrap());

    // 并发下载（4 路），每个任务独立处理取消与失败。
    let semaphore = Arc::new(tokio::sync::Semaphore::new(4));
    let mut handles = Vec::with_capacity(items.len());
    for item in items {
        let client = client.clone();
        let dest_dir = dest_dir.clone();
        let cancel = cancel.clone();
        let shared = shared.clone();
        let app = app.clone();
        let permit = semaphore.clone().acquire_owned().await.unwrap();
        handles.push(tokio::spawn(async move {
            let _permit = permit;
            if cancel.load(Ordering::SeqCst) {
                return;
            }
            let result = download_one(
                &app,
                &client,
                &item,
                &dest_dir,
                cancel.clone(),
                shared.clone(),
            )
            .await;
            if cancel.load(Ordering::SeqCst) && !matches!(result, Ok(())) {
                // 取消导致的失败不计入 failed。
                return;
            }
            // 先清理残留 .part（不能持锁跨 await）。
            if result.is_err() {
                let _ = tokio::fs::remove_file(dest_dir.join(format!(".{}.part", item.file_name)))
                    .await;
            }
            let mut guard = shared.lock().unwrap();
            match result {
                Ok(()) => guard.done_files += 1,
                Err(error) => {
                    eprintln!("hub download failed: {} — {}", item.file_name, error);
                    guard.failed.push(HubFailedFile {
                        file: item.file_name.clone(),
                        error: error.to_string(),
                    });
                }
            }
            guard.current_file = "…".into();
            emit_progress(&app, &guard);
        }));
    }

    for handle in handles {
        let _ = handle.await;
    }

    // 清理残留的 .part。
    if let Ok(entries) = tokio::fs::read_dir(&dest_dir).await {
        let mut entries = entries;
        while let Ok(Some(entry)) = entries.next_entry().await {
            if entry.file_name().to_string_lossy().ends_with(".part") {
                let _ = tokio::fs::remove_file(entry.path()).await;
            }
        }
    }

    // 增量扫描，把新文件纳入索引并重解析依赖。
    // 这里没有走 start_scan 命令，必须自行发出 scan-complete / scan-complete-error：
    // 否则前端只收到 scan-progress（含 phase=done），scanning 状态永远不会归零，
    // 右下角进度条会一直停在“完成”，列表也不会刷新。
    if !cancel.load(Ordering::SeqCst) || shared.lock().unwrap().done_files > 0 {
        let app_scan = app.clone();
        let db_scan = db.clone();
        let dirs_scan = dirs.clone();
        let game_scan = game_id.clone();
        let control = ScanControl::default();
        let scan_result = tauri::async_runtime::spawn_blocking(move || {
            scanner::scan_game(&app_scan, &db_scan, &dirs_scan, &game_scan, &control)
        })
        .await;
        match scan_result {
            Ok(Ok(summary)) => {
                let _ = app.emit("scan-complete", &summary);
            }
            Ok(Err(error)) => {
                let _ = app.emit("scan-complete-error", error.to_string());
            }
            Err(error) => {
                let _ = app.emit("scan-complete-error", format!("增量扫描任务异常：{error}"));
            }
        }
    }

    // 汇总报告。
    let (resource_id, downloaded, failed, bytes_downloaded, unresolved) = {
        let guard = shared.lock().unwrap();
        (
            guard.resource_id.clone(),
            guard.done_files,
            guard.failed.clone(),
            guard.bytes_done.load(Ordering::Relaxed),
            guard.unresolved.clone(),
        )
    };
    *active_slot.lock().unwrap() = None;

    let cancelled = cancel.load(Ordering::SeqCst);
    let _ = app.emit(
        "hub-install-complete",
        HubInstallReport {
            resource_id,
            downloaded,
            skipped_existing: 0,
            unresolved,
            failed,
            bytes_downloaded,
            cancelled,
        },
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tolerates_numeric_and_broken_fields_in_resources() {
        let value = serde_json::json!({
            "packageId": 82187,
            "resourceId": 71240,
            "title": "Example",
            "downloadCount": 2883,
            "ratingAvg": 4,
            "dependencyCount": "42",
            "hubFiles": [
                "broken-entry",
                {"packageId": 82187, "filename": 123, "fileSize": 407322665}
            ]
        });
        let resource: HubResource = serde_json::from_value(value).unwrap();
        assert_eq!(resource.package_id, "82187");
        assert_eq!(resource.resource_id, "71240");
        assert_eq!(resource.download_count, "2883");
        assert_eq!(resource.rating_avg.as_deref(), Some("4"));
        assert_eq!(resource.dependency_count, Some(42));
        assert_eq!(resource.hub_files.len(), 2);
        assert_eq!(resource.hub_files[1].filename, "123");
        assert_eq!(resource.hub_files[1].file_size, "407322665");
    }

    #[test]
    fn parses_snake_case_resource_fields_from_live_hub_api() {
        let value = serde_json::json!({
            "package_id": "82187",
            "resource_id": "71240",
            "title": "Example scene",
            "tag_line": "Example tagline",
            "image_url": "https://example.com/preview.jpg",
            "icon_url": "https://example.com/avatar.jpg",
            "download_count": "2883",
            "rating_avg": "3",
            "review_count": "1",
            "last_update": "1796262851",
            "version_string": "4",
            "hub_downloadable": "true",
            "dependency_count": 42,
            "promotional_link": "",
            "external_url": "",
            "hub_files": [{
                "package_id": "82187",
                "filename": "Author.Example.4.var",
                "file_size": "407322665",
                "license_type": "CC BY-NC-SA",
                "creator_name": "Author",
                "program_version": "1.22.0.3",
                "attachment_id": "646459",
                "url_hosted": "https://example.com/download"
            }]
        });
        let resource: HubResource = serde_json::from_value(value).unwrap();
        assert_eq!(resource.package_id, "82187");
        assert_eq!(resource.resource_id, "71240");
        assert_eq!(
            resource.image_url.as_deref(),
            Some("https://example.com/preview.jpg")
        );
        assert_eq!(resource.download_count, "2883");
        assert_eq!(resource.dependency_count, Some(42));
        assert_eq!(resource.hub_files.len(), 1);
        assert_eq!(resource.hub_files[0].file_size, "407322665");
        assert_eq!(
            resource.hub_files[0].license_type.as_deref(),
            Some("CC BY-NC-SA")
        );
        assert_eq!(
            resource.hub_files[0].program_version.as_deref(),
            Some("1.22.0.3")
        );
        assert_eq!(
            resource.hub_files[0].attachment_id.as_deref(),
            Some("646459")
        );
        assert_eq!(
            resource.hub_files[0].url_hosted.as_deref(),
            Some("https://example.com/download")
        );
    }

    #[test]
    fn still_accepts_camel_case_fields_from_cached_wishlists() {
        let value = serde_json::json!({
            "packageId": "1",
            "resourceId": "2",
            "imageUrl": "https://example.com/camel.jpg",
            "downloadCount": "7",
            "hubFiles": [{
                "fileSize": "99",
                "licenseType": "CC BY",
                "creatorName": "Author",
                "programVersion": "1.22.0.3",
                "attachmentId": "3",
                "urlHosted": "https://example.com/camel-download"
            }]
        });
        let resource: HubResource = serde_json::from_value(value).unwrap();
        assert_eq!(resource.package_id, "1");
        assert_eq!(resource.resource_id, "2");
        assert_eq!(
            resource.image_url.as_deref(),
            Some("https://example.com/camel.jpg")
        );
        assert_eq!(resource.hub_files[0].file_size, "99");
        assert_eq!(resource.hub_files[0].attachment_id.as_deref(), Some("3"));
    }

    #[test]
    fn detail_accepts_null_hub_files() {
        let resource: HubResource = serde_json::from_value(serde_json::json!({
            "resource_id": "71240",
            "image_url": "https://example.com/preview.jpg",
            "hub_files": null
        }))
        .unwrap();
        assert_eq!(resource.resource_id, "71240");
        assert!(resource.hub_files.is_empty());
    }

    #[test]
    fn serializes_resource_and_file_fields_for_the_frontend() {
        let resource: HubResource = serde_json::from_value(serde_json::json!({
            "resource_id": "71240",
            "image_url": "https://example.com/preview.jpg"
        }))
        .unwrap();
        let value = serde_json::to_value(resource).unwrap();
        assert_eq!(value["resourceId"], "71240");
        assert_eq!(value["imageUrl"], "https://example.com/preview.jpg");
    }
}
