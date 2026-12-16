use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{OnceLock, RwLock};

use serde::{Deserialize, Serialize};

pub const CONFIG_FILE: &str = "vam-manager.yaml";
pub const CONFIG_VERSION: u32 = 1;

/// 应用配置。vam-manager.yaml 固定放在 exe 同目录，记录数据位置与全部设置项；
/// 数据库、缩略图、日志、垃圾箱等运行数据统一放在 data_dir 内。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct VamConfig {
    pub version: u32,
    pub data_dir: String,
    #[serde(default)]
    pub settings: BTreeMap<String, String>,
}

struct Store {
    path: PathBuf,
    config: RwLock<VamConfig>,
}

static STORE: OnceLock<Store> = OnceLock::new();

fn store() -> Option<&'static Store> {
    STORE.get()
}

/// 配置是否已初始化。未初始化时设置项回退到数据库（单元测试用）。
pub fn is_initialized() -> bool {
    store().is_some()
}

pub fn config_path(exe_dir: &Path) -> PathBuf {
    exe_dir.join(CONFIG_FILE)
}

pub fn config_file() -> Option<PathBuf> {
    store().map(|store| store.path.clone())
}

pub fn get(key: &str) -> Option<String> {
    let store = store()?;
    let config = store.config.read().expect("config lock poisoned");
    config.settings.get(key).cloned()
}

pub fn keys_with_prefix(prefix: &str) -> Vec<String> {
    let Some(store) = store() else {
        return Vec::new();
    };
    let config = store.config.read().expect("config lock poisoned");
    config
        .settings
        .keys()
        .filter(|key| key.starts_with(prefix))
        .cloned()
        .collect()
}

pub fn all() -> BTreeMap<String, String> {
    let Some(store) = store() else {
        return BTreeMap::new();
    };
    let config = store.config.read().expect("config lock poisoned");
    config.settings.clone()
}

pub fn set(key: &str, value: &str) -> Result<(), String> {
    let store = store().ok_or_else(|| "配置文件尚未初始化".to_string())?;
    let mut config = store.config.write().expect("config lock poisoned");
    config
        .settings
        .insert(key.to_string(), value.to_string());
    write_file(&store.path, &config)
}

pub fn remove(key: &str) -> Result<(), String> {
    let store = store().ok_or_else(|| "配置文件尚未初始化".to_string())?;
    let mut config = store.config.write().expect("config lock poisoned");
    config.settings.remove(key);
    write_file(&store.path, &config)
}

pub fn set_data_dir(path: &Path) -> Result<(), String> {
    let store = store().ok_or_else(|| "配置文件尚未初始化".to_string())?;
    let mut config = store.config.write().expect("config lock poisoned");
    config.data_dir = path.to_string_lossy().to_string();
    write_file(&store.path, &config)
}

/// 仅读取配置文件中的 data_dir（不初始化全局配置）。供 debug 构建定位 WebView2 日志目录。
#[cfg(debug_assertions)]
pub fn peek_data_dir(exe_dir: &Path) -> Option<PathBuf> {
    let text = std::fs::read_to_string(config_path(exe_dir)).ok()?;
    let config: VamConfig = serde_yaml::from_str(&text).ok()?;
    let data_dir = PathBuf::from(config.data_dir.trim());
    data_dir.is_absolute().then_some(data_dir)
}

/// 启动时加载 vam-manager.yaml；文件不存在则从旧版数据目录迁移生成。
/// 返回解析后的数据目录（尚未创建，由调用方按需创建）。
pub fn init(exe_dir: &Path, legacy_default_dir: &Path) -> Result<PathBuf, String> {
    let path = config_path(exe_dir);
    let config = match std::fs::read_to_string(&path) {
        Ok(text) => serde_yaml::from_str::<VamConfig>(&text)
            .map_err(|error| format!("配置文件 {} 解析失败: {error}", path.display()))?,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            let migrated = migrate_legacy(exe_dir, legacy_default_dir);
            write_file(&path, &migrated)?;
            migrated
        }
        Err(error) => {
            return Err(format!("无法读取配置文件 {}: {error}", path.display()));
        }
    };

    let data_dir_text = config.data_dir.trim().to_string();
    if data_dir_text.is_empty() || !Path::new(&data_dir_text).is_absolute() {
        return Err(format!(
            "配置文件 {} 中的 data_dir 必须是绝对路径",
            path.display()
        ));
    }
    if STORE
        .set(Store {
            path,
            config: RwLock::new(config),
        })
        .is_err()
    {
        return Err("配置文件已初始化，不能重复加载".to_string());
    }
    Ok(PathBuf::from(data_dir_text))
}

/// 从旧版数据目录生成配置：数据位置沿用旧根目录，设置项从旧数据库复制。
/// 旧目录原样保留作备份。
fn migrate_legacy(exe_dir: &Path, legacy_default_dir: &Path) -> VamConfig {
    let legacy_root = crate::state::read_data_root(legacy_default_dir)
        .unwrap_or_else(|| legacy_default_dir.to_path_buf());
    let legacy_db = legacy_root.join("data.db");
    let mut settings = read_legacy_settings(&legacy_db).unwrap_or_default();
    // cache_dir 不再作为独立设置项：缓存固定位于数据目录下的 cache。
    settings.remove("cache_dir");
    let data_dir = if legacy_db.is_file() {
        legacy_root
    } else {
        exe_dir.join("data")
    };
    VamConfig {
        version: CONFIG_VERSION,
        data_dir: data_dir.to_string_lossy().to_string(),
        settings,
    }
}

fn read_legacy_settings(path: &Path) -> Option<BTreeMap<String, String>> {
    let conn = rusqlite::Connection::open_with_flags(
        path,
        rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
    )
    .ok()?;
    let mut stmt = conn.prepare("SELECT key, value FROM settings").ok()?;
    let rows = stmt
        .query_map([], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
        })
        .ok()?;
    let mut map = BTreeMap::new();
    for row in rows.flatten() {
        map.insert(row.0, row.1);
    }
    Some(map)
}

/// 临时文件 + 原子替换，避免写入中途退出损坏 vam-manager.yaml。
fn write_file(path: &Path, config: &VamConfig) -> Result<(), String> {
    let text = serde_yaml::to_string(config)
        .map_err(|error| format!("序列化配置失败: {error}"))?;
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|error| format!("无法创建配置目录 {}: {error}", parent.display()))?;
    }
    let tmp = path.with_extension("yaml.tmp");
    std::fs::write(&tmp, &text)
        .map_err(|error| format!("无法写入配置文件 {}: {error}", tmp.display()))?;
    std::fs::rename(&tmp, path).map_err(|error| {
        let _ = std::fs::remove_file(&tmp);
        format!("无法保存配置文件 {}: {error}", path.display())
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("vam-config-{name}-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn migrate_legacy_reads_settings_and_data_dir() {
        let base = temp_dir("migrate");
        let legacy = base.join("legacy");
        let exe_dir = base.join("app");
        std::fs::create_dir_all(&legacy).unwrap();
        std::fs::create_dir_all(&exe_dir).unwrap();
        let conn = rusqlite::Connection::open(legacy.join("data.db")).unwrap();
        conn.execute_batch(
            "CREATE TABLE settings(key TEXT PRIMARY KEY, value TEXT NOT NULL, updated_at TEXT NOT NULL);
             INSERT INTO settings VALUES ('llm_api_key', 'sk-test', ''), ('cache_dir', 'D:\\cache', ''),
                                         ('hardlink_aliases:g1', '{}', '');",
        )
        .unwrap();
        drop(conn);
        // 旧版定位文件指向 legacy。
        let location = serde_json::json!({ "data_root": legacy.to_string_lossy() });
        std::fs::write(base.join(crate::state::LOCATION_FILE), location.to_string()).unwrap();

        let config = migrate_legacy(&exe_dir, &base);
        assert_eq!(Path::new(&config.data_dir), legacy.as_path());
        assert_eq!(config.settings.get("llm_api_key").map(String::as_str), Some("sk-test"));
        assert!(!config.settings.contains_key("cache_dir"));
        assert!(config.settings.contains_key("hardlink_aliases:g1"));
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn migrate_legacy_without_database_uses_exe_data_dir() {
        let base = temp_dir("fresh");
        let empty_default = base.join("appdata");
        std::fs::create_dir_all(&empty_default).unwrap();
        let config = migrate_legacy(&base, &empty_default);
        assert_eq!(Path::new(&config.data_dir), base.join("data").as_path());
        assert!(config.settings.is_empty());
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn yaml_roundtrip_keeps_values() {
        let base = temp_dir("roundtrip");
        let path = base.join(CONFIG_FILE);
        let config = VamConfig {
            version: CONFIG_VERSION,
            data_dir: r"E:\Cache\vam-manager".to_string(),
            settings: BTreeMap::from([("current_game_id".to_string(), "g1".to_string())]),
        };
        write_file(&path, &config).unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        let parsed: VamConfig = serde_yaml::from_str(&text).unwrap();
        assert_eq!(parsed.data_dir, config.data_dir);
        assert_eq!(parsed.settings.get("current_game_id").map(String::as_str), Some("g1"));
        let _ = std::fs::remove_dir_all(&base);
    }
}
