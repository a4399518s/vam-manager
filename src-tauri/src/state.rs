use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex, MutexGuard, RwLock};

use rusqlite::Connection;
use serde::{Deserialize, Serialize};

#[derive(Clone)]
pub struct Db(pub Arc<Mutex<Connection>>);

impl Db {
    /// 获取数据库连接。任何任务在持锁期间 panic 都会毒化互斥锁；
    /// 这里取回内部连接继续使用，避免一次 panic 让整个应用的数据访问永久失效。
    pub fn lock(&self) -> MutexGuard<'_, Connection> {
        self.0.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
    }
}

/// 应用数据目录。根目录可在运行时迁移，所有读写都通过访问器获取当前值。
#[derive(Clone)]
pub struct AppDirs {
    data: Arc<RwLock<PathBuf>>,
    pub cache: Arc<RwLock<PathBuf>>,
    trash: Arc<RwLock<PathBuf>>,
    logs: Arc<RwLock<PathBuf>>,
}

impl AppDirs {
    pub fn new(data: PathBuf, cache: PathBuf, trash: PathBuf, logs: PathBuf) -> Self {
        Self {
            data: Arc::new(RwLock::new(data)),
            cache: Arc::new(RwLock::new(cache)),
            trash: Arc::new(RwLock::new(trash)),
            logs: Arc::new(RwLock::new(logs)),
        }
    }

    pub fn data_path(&self) -> PathBuf {
        self.data.read().expect("data lock poisoned").clone()
    }

    pub fn trash_path(&self) -> PathBuf {
        self.trash.read().expect("trash lock poisoned").clone()
    }

    pub fn logs_path(&self) -> PathBuf {
        self.logs.read().expect("logs lock poisoned").clone()
    }

    pub fn cache_path(&self) -> PathBuf {
        self.cache.read().expect("cache lock poisoned").clone()
    }

    pub fn thumbs_path(&self) -> PathBuf {
        self.cache_path().join("thumbs")
    }

    /// 切换数据根目录；日志、垃圾箱、缓存默认位于根目录下的同名子目录。
    pub fn set_root(&self, root: PathBuf, cache: PathBuf) {
        *self.data.write().expect("data lock poisoned") = root.clone();
        *self.trash.write().expect("trash lock poisoned") = root.join("trash");
        *self.logs.write().expect("logs lock poisoned") = root.join("logs");
        *self.cache.write().expect("cache lock poisoned") = cache;
    }
}

/// 旧版数据根目录定位文件（仅用于 vam-manager.yaml 首次生成时的旧数据探测）。
pub const LOCATION_FILE: &str = "location.json";

#[derive(Debug, Serialize, Deserialize)]
struct LocationConfig {
    data_root: String,
}

/// 读取旧版定位文件中的数据根目录；文件不存在或内容无效时返回 None。
pub fn read_data_root(default_dir: &Path) -> Option<PathBuf> {
    let text = std::fs::read_to_string(default_dir.join(LOCATION_FILE)).ok()?;
    let config: LocationConfig = serde_json::from_str(&text).ok()?;
    let root = PathBuf::from(config.data_root.trim());
    if root.is_absolute() {
        Some(root)
    } else {
        None
    }
}

#[derive(Clone, Default)]
pub struct ScanControl {
    pub running: Arc<AtomicBool>,
    pub cancel: Arc<AtomicBool>,
}

/// Hub 安装任务控制：最多一个活动任务，值为取消标志。
#[derive(Clone, Default)]
pub struct HubControl {
    pub active: Arc<Mutex<Option<Arc<AtomicBool>>>>,
}

/// AI 自动打标签任务控制：最多一个活动任务，值为取消标志。
#[derive(Clone, Default)]
pub struct AiTagControl {
    pub active: Arc<Mutex<Option<Arc<AtomicBool>>>>,
}

pub struct AppState {
    pub db: Db,
    pub dirs: AppDirs,
    pub scan: ScanControl,
    pub hub: HubControl,
    pub ai_tags: AiTagControl,
    /// 人物索引任务控制（手动触发，同一时间只允许一个）。
    pub characters: crate::characters::CharacterControl,
    /// 服装索引任务控制（手动触发，同一时间只允许一个）。
    pub clothing: crate::clothing::ClothingControl,
    /// 人物 + 服装联合索引任务控制（手动触发，同一时间只允许一个）。
    pub joint: crate::joint_index::JointControl,
    /// 串行化目录迁移，避免迁移与扫描/下载/打标签同时改写文件。
    pub cache_migration: Mutex<()>,
    /// 界面诊断日志与系统级输入看门狗共享的活动信号。
    #[allow(dead_code)]
    pub diag: crate::diag::DiagShared,
}
