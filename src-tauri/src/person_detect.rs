//! 可选的本机人物检测组件：YOLO 人体/人脸检测 + MiVOLO v2 年龄/性别识别。
//!
//! 支持手动 Python 或 uv 虚拟环境、国内 pip / PyTorch 镜像，以及 Hugging Face 镜像模型下载。
//! 安装与下载只会在用户点击按钮后执行，并将结果汇总为确定性标签。

use std::collections::HashMap;
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use rusqlite::Connection;
use serde::{Deserialize, Serialize};
use tauri::State;

use crate::models::PersonDetectStatus;
use crate::state::{AppDirs, AppState};

#[cfg(windows)]
use std::os::windows::process::CommandExt;

const SCRIPT_SOURCE: &str = include_str!("../../scripts/person_detect.py");
const REQUIREMENTS_SOURCE: &str = include_str!("../../scripts/person-detect-requirements.txt");
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

#[derive(Debug, Clone)]
pub struct PersonDetectConfig {
    pub python_path: String,
    pub yolo_weights: PathBuf,
    pub mivolo_model: PathBuf,
    pub device: String,
    pub confidence: f32,
    pub environment_mode: String,
    pub venv_dir: PathBuf,
    pub uv_path: String,
    pub pip_index: String,
    pub torch_index: String,
    pub model_endpoint: String,
}

/// 默认虚拟环境位置：缓存目录下的 python-env。
fn default_venv_dir(dirs: &AppDirs) -> PathBuf {
    dirs.cache_path().join("python-env")
}

/// 用户可自定义虚拟环境位置；留空时跟随缓存目录，迁移缓存时会自动指向新位置。
fn venv_dir_for(conn: &Connection, dirs: &AppDirs) -> PathBuf {
    db_get(conn, "person_detect_venv_dir")
        .filter(|value| !value.trim().is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| default_venv_dir(dirs))
}

fn venv_python_for(venv: &Path) -> PathBuf {
    if cfg!(windows) {
        venv.join("Scripts").join("python.exe")
    } else {
        venv.join("bin").join("python")
    }
}

/// 模型默认放在虚拟环境目录内，使依赖、模型与解释器成为一个可整体迁移的自包含环境。
fn default_model_paths(venv: &Path) -> (PathBuf, PathBuf) {
    let models = venv.join("models");
    (
        models.join("yolov8x_person_face.pt"),
        models.join("mivolo_v2"),
    )
}

/// 旧版本把模型默认放在数据目录 models 下；未自定义或仍是旧默认值时自动跟随
/// 虚拟环境内的新默认路径，用户手填的自定义路径则原样保留。
fn resolve_model_path(stored: &str, default: &Path, legacy: &Path) -> PathBuf {
    if stored.is_empty() || stored.eq_ignore_ascii_case(&legacy.to_string_lossy()) {
        default.to_path_buf()
    } else {
        PathBuf::from(stored)
    }
}

impl PersonDetectConfig {
    pub fn from_conn(conn: &Connection, dirs: &AppDirs) -> Self {
        let get = |key: &str, default: &str| {
            db_get(conn, key)
                .filter(|value| !value.trim().is_empty())
                .unwrap_or_else(|| default.to_string())
        };
        let venv_dir = venv_dir_for(conn, dirs);
        let venv_python = venv_python_for(&venv_dir);
        let (default_yolo, default_mivolo) = default_model_paths(&venv_dir);
        // 旧版本把模型默认放在数据目录 models 下；未自定义或仍是旧默认值时
        // 自动切换到虚拟环境内的 models，避免模型散落在环境之外。
        let data_dir = dirs.data_path();
        let legacy_yolo = data_dir.join("models").join("yolov8x_person_face.pt");
        let legacy_mivolo = data_dir.join("models").join("mivolo_v2");
        let model_path = |key: &str, default: &Path, legacy: &Path| {
            resolve_model_path(&get(key, ""), default, legacy)
        };
        let confidence = get("person_detect_confidence", "0.35")
            .parse::<f32>()
            .unwrap_or(0.35)
            .clamp(0.05, 0.95);
        let environment_mode = get("person_detect_env_mode", "python");
        Self {
            python_path: if environment_mode == "uv" {
                venv_python.to_string_lossy().to_string()
            } else {
                get("person_detect_python", "python")
            },
            yolo_weights: model_path("person_detect_yolo", &default_yolo, &legacy_yolo),
            mivolo_model: model_path("person_detect_mivolo", &default_mivolo, &legacy_mivolo),
            device: get("person_detect_device", "auto"),
            confidence,
            environment_mode,
            venv_dir,
            uv_path: get("person_detect_uv", "uv"),
            pip_index: get(
                "person_detect_pip_index",
                "https://pypi.tuna.tsinghua.edu.cn/simple",
            ),
            torch_index: get("person_detect_torch_index", ""),
            model_endpoint: get("person_detect_model_endpoint", "https://hf-mirror.com"),
        }
    }
}

fn db_get(conn: &Connection, key: &str) -> Option<String> {
    crate::db::get_setting(conn, key).ok().flatten()
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DetectImage {
    pub package_id: i64,
    pub path: String,
}

#[derive(Debug, Clone, Default)]
pub struct PersonCounts {
    pub person_count: i64,
    pub male_count: i64,
    pub female_count: i64,
    pub unknown_count: i64,
}

#[derive(Debug, Clone, Default)]
pub struct DetectionBatch {
    pub counts: HashMap<i64, PersonCounts>,
    pub errors: Vec<String>,
    pub errors_by_package: HashMap<i64, String>,
}

/// 逐包检测事件：Python 每处理完一个包就回调一次，便于立即写库并更新进度。
#[derive(Debug, Clone)]
pub enum DetectProgress {
    Result {
        package_id: i64,
        counts: PersonCounts,
    },
    Error {
        package_id: i64,
        message: String,
    },
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct PythonCheck {
    ok: bool,
    missing: Vec<String>,
    python: String,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct PythonResponse {
    error: String,
    results: Vec<PythonResult>,
    errors: Vec<PythonError>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct PythonResult {
    package_id: i64,
    person_count: i64,
    male_count: i64,
    female_count: i64,
    unknown_count: i64,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct PythonError {
    package_id: i64,
    message: String,
}

fn ensure_script(dirs: &AppDirs) -> Result<PathBuf, String> {
    let cache = dirs.cache_path();
    let path = cache.join("person_detect.py");
    let should_write = match std::fs::read_to_string(&path) {
        Ok(existing) => existing != SCRIPT_SOURCE,
        Err(_) => true,
    };
    if should_write {
        std::fs::create_dir_all(&cache).map_err(|error| error.to_string())?;
        std::fs::write(&path, SCRIPT_SOURCE).map_err(|error| error.to_string())?;
    }
    Ok(path)
}

fn run_setup_command(
    program: &Path,
    args: &[String],
    envs: &[(&str, &str)],
) -> Result<String, String> {
    let mut command = command_without_window(program);
    command
        .args(args)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    for (key, value) in envs {
        command.env(key, value);
    }
    let output = command
        .output()
        .map_err(|error| format!("无法启动 {}: {error}", program.display()))?;
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    if !output.status.success() {
        let detail = if stderr.trim().is_empty() {
            stdout.trim()
        } else {
            stderr.trim()
        };
        return Err(format!(
            "{} 执行失败：{}",
            program.display(),
            detail.chars().take(1500).collect::<String>()
        ));
    }
    Ok(format!("{}{}", stdout.trim(), stderr.trim()))
}

/// 两种环境方式都把依赖装进独立虚拟环境：uv 模式用 `uv pip --python`，
/// 指定 Python 模式用该 venv 自带的 `-m pip`。绝不对系统 / uv 管理的 Python
/// 直接执行 pip install（会触发 PEP 668 externally-managed-environment）。
fn install_commands(mode: &str, uv_path: &str, venv_python: &Path) -> (String, Vec<String>) {
    if mode == "uv" {
        (
            uv_path.to_string(),
            vec![
                "pip".to_string(),
                "install".to_string(),
                "--python".to_string(),
                venv_python.to_string_lossy().to_string(),
            ],
        )
    } else {
        (
            venv_python.to_string_lossy().to_string(),
            vec!["-m".to_string(), "pip".to_string(), "install".to_string()],
        )
    }
}

fn download_args(script: &Path, request: &Path, response: &Path) -> Vec<String> {
    vec![
        script.to_string_lossy().to_string(),
        "--download-models".to_string(),
        "--request".to_string(),
        request.to_string_lossy().to_string(),
        "--response".to_string(),
        response.to_string_lossy().to_string(),
    ]
}

fn copy_dir_all(source: &Path, target: &Path) -> Result<(), String> {
    std::fs::create_dir_all(target).map_err(|e| e.to_string())?;
    for entry in std::fs::read_dir(source).map_err(|e| e.to_string())? {
        let entry = entry.map_err(|e| e.to_string())?;
        let from = entry.path();
        let to = target.join(entry.file_name());
        if from.is_dir() {
            copy_dir_all(&from, &to)?;
        } else {
            std::fs::copy(&from, &to).map_err(|e| e.to_string())?;
        }
    }
    Ok(())
}

/// 模型默认位置迁入虚拟环境后，把旧数据目录里已下载的模型一次性搬运过去，
/// 避免用户重复下载数百 MB 权重；源目录保留，不做任何删除。
fn migrate_legacy_models(
    config: &PersonDetectConfig,
    dirs: &AppDirs,
) -> Result<Vec<String>, String> {
    let mut notes = Vec::new();
    let legacy_models = dirs.data_path().join("models");
    let legacy_yolo = legacy_models.join("yolov8x_person_face.pt");
    if !config.yolo_weights.is_file() && legacy_yolo.is_file() {
        if let Some(parent) = config.yolo_weights.parent() {
            std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
        std::fs::copy(&legacy_yolo, &config.yolo_weights).map_err(|e| e.to_string())?;
        notes.push(format!(
            "已从旧位置复制 YOLO 权重：{}",
            legacy_yolo.display()
        ));
    }
    let legacy_mivolo = legacy_models.join("mivolo_v2");
    if !config.mivolo_model.exists() && legacy_mivolo.is_dir() {
        copy_dir_all(&legacy_mivolo, &config.mivolo_model)?;
        notes.push(format!(
            "已从旧位置复制 MiVOLO v2 模型：{}",
            legacy_mivolo.display()
        ));
    }
    Ok(notes)
}

fn command_without_window(program: &Path) -> Command {
    #[cfg(windows)]
    {
        let mut command = Command::new(program);
        command.creation_flags(CREATE_NO_WINDOW);
        command
    }
    #[cfg(not(windows))]
    {
        Command::new(program)
    }
}

fn parse_check_output(output: &[u8]) -> Option<PythonCheck> {
    let text = String::from_utf8_lossy(output);
    text.lines()
        .rev()
        .find_map(|line| serde_json::from_str::<PythonCheck>(line.trim()).ok())
}

/// 先按所选方式（指定 Python / uv）在虚拟环境位置建立独立 venv，再用 venv 内的
/// pip 安装推理依赖，最后把解释器设置写回该 venv，使检查环境、模型下载与推理
/// 都使用同一个自包含环境。模型默认路径也位于该 venv 的 models 子目录。
///
/// torch 等大包在部分国内 PyPI 镜像上可能缺失（本机清华镜像即返回
/// "from versions: none"），因此安装失败时自动用官方 PyPI 重试一次，
/// 并把两次的完整错误一并返回，避免用户只看到"安装失败"却不知原因。
#[tauri::command(async)]
pub fn person_detect_setup(state: State<'_, AppState>) -> Result<PersonDetectStatus, String> {
    let config = {
        let conn = state.db.lock();
        PersonDetectConfig::from_conn(&conn, &state.dirs)
    };
    let script = ensure_script(&state.dirs)?;
    let requirements = script
        .parent()
        .unwrap()
        .join("person-detect-requirements.txt");
    std::fs::write(&requirements, REQUIREMENTS_SOURCE).map_err(|error| error.to_string())?;
    let pip_index = config.pip_index.trim();
    if pip_index.is_empty() {
        return Err("请填写 Python 包镜像地址".to_string());
    }

    let venv_python = venv_python_for(&config.venv_dir);
    if !venv_python.is_file() {
        let venv_arg = config.venv_dir.to_string_lossy().to_string();
        if config.environment_mode == "uv" {
            run_setup_command(
                Path::new(&config.uv_path),
                &[
                    "venv".to_string(),
                    "--python".to_string(),
                    "3.11".to_string(),
                    venv_arg,
                ],
                &[],
            )
            .map_err(|error| {
                format!("创建 uv 虚拟环境失败（请确认 uv 可用且能下载 Python 3.11）：{error}")
            })?;
        } else {
            run_setup_command(
                Path::new(&config.python_path),
                &["-m".to_string(), "venv".to_string(), venv_arg],
                &[],
            )
            .map_err(|error| {
                format!(
                    "用「{}」创建独立虚拟环境失败（该 Python 可能缺少 venv/ensurepip；也可切换为 uv 模式）：{error}",
                    config.python_path
                )
            })?;
        }
    }
    if !venv_python.is_file() {
        return Err(format!(
            "虚拟环境已创建但仍找不到解释器：{}",
            venv_python.display()
        ));
    }

    let (installer_program, install_prefix) =
        install_commands(&config.environment_mode, &config.uv_path, &venv_python);
    let installer = Path::new(&installer_program);

    if !config.torch_index.trim().is_empty() {
        let mut torch_args = install_prefix.clone();
        torch_args.extend([
            "torch".to_string(),
            "torchvision".to_string(),
            "--index-url".to_string(),
            config.torch_index.trim().to_string(),
        ]);
        run_setup_command(installer, &torch_args, &[]).map_err(|error| {
            format!("PyTorch 镜像安装失败（可留空该字段，改用上方 PyPI 镜像）：{error}")
        })?;
    }

    let build_args = |index: &str| {
        let mut args = install_prefix.clone();
        args.extend([
            "-r".to_string(),
            requirements.to_string_lossy().to_string(),
            "--index-url".to_string(),
            index.to_string(),
        ]);
        args
    };
    let primary = build_args(pip_index);
    let fallback = build_args("https://pypi.org/simple");
    if let Err(first) = run_setup_command(installer, &primary, &[]) {
        run_setup_command(installer, &fallback, &[]).map_err(|second| {
            format!(
                "国内镜像安装失败：{first}\n\n已自动改用官方 PyPI 重试，仍然失败：\n{second}\n\n可更换 Python 包镜像，或填写可用的 PyTorch 镜像后重试。"
            )
        })?;
    }

    // 创建环境后自动切换到该 venv，避免后续命令仍去用受 PEP 668 保护的系统 Python。
    {
        let conn = state.db.lock();
        crate::db::set_setting(
            &conn,
            "person_detect_python",
            &venv_python.to_string_lossy(),
        )
        .map_err(|error| error.to_string())?;
    }
    let mut ready_config = config.clone();
    ready_config.python_path = venv_python.to_string_lossy().to_string();
    status_with_config(&state.dirs, &ready_config)
}

/// 从 Hugging Face 或其国内镜像下载 YOLO 与 MiVOLO v2 到本地模型目录。
#[tauri::command(async)]
pub fn person_detect_download_models(state: State<'_, AppState>) -> Result<String, String> {
    let config = {
        let conn = state.db.lock();
        PersonDetectConfig::from_conn(&conn, &state.dirs)
    };
    let script = ensure_script(&state.dirs)?;
    let legacy_notes = migrate_legacy_models(&config, &state.dirs)?;
    let token = uuid::Uuid::new_v4().to_string();
    let request_path = state
        .dirs
        .cache_path()
        .join(format!("model-download-{token}-request.json"));
    let response_path = state
        .dirs
        .cache_path()
        .join(format!("model-download-{token}-response.json"));
    let request = serde_json::json!({
        "yoloWeights": config.yolo_weights.to_string_lossy(),
        "mivoloModel": config.mivolo_model.to_string_lossy(),
        "endpoint": config.model_endpoint,
    });
    std::fs::write(
        &request_path,
        serde_json::to_vec(&request).map_err(|error| error.to_string())?,
    )
    .map_err(|error| error.to_string())?;
    // 脚本用 --request 读取参数、用 --response 回写结果；不能把路径当成
    // --download-models 的位置参数，否则 argparse 会报 unrecognized arguments。
    let output = command_without_window(Path::new(&config.python_path))
        .args(download_args(&script, &request_path, &response_path))
        .env("HF_ENDPOINT", config.model_endpoint.trim())
        .env("HF_HUB_DISABLE_XET", "1")
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .output()
        .map_err(|error| format!("无法启动模型下载 Python：{error}"))?;
    let _ = std::fs::remove_file(&request_path);
    let response_text = std::fs::read_to_string(&response_path).unwrap_or_default();
    let _ = std::fs::remove_file(&response_path);
    if !output.status.success() {
        let structured = serde_json::from_str::<serde_json::Value>(&response_text)
            .ok()
            .and_then(|value| {
                value
                    .get("error")
                    .and_then(|item| item.as_str())
                    .map(str::to_string)
            })
            .filter(|text| !text.trim().is_empty());
        let plain = format!(
            "{}{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        let detail =
            structured.unwrap_or_else(|| plain.trim().chars().take(2000).collect::<String>());
        return Err(format!("模型下载失败：{detail}"));
    }
    let progress = String::from_utf8_lossy(&output.stdout);
    let mut summary = format!(
        "模型已就绪\nYOLO：{}\nMiVOLO v2：{}",
        config.yolo_weights.display(),
        config.mivolo_model.display()
    );
    if !legacy_notes.is_empty() {
        summary.push_str("\n\n");
        summary.push_str(&legacy_notes.join("\n"));
    }
    if progress.trim().is_empty() {
        Ok(summary)
    } else {
        Ok(format!(
            "{summary}\n\n{}",
            progress.trim().chars().take(2000).collect::<String>()
        ))
    }
}

#[tauri::command(async)]
pub fn person_detect_status(state: State<'_, AppState>) -> Result<PersonDetectStatus, String> {
    let config = {
        let conn = state.db.lock();
        PersonDetectConfig::from_conn(&conn, &state.dirs)
    };
    status_with_config(&state.dirs, &config)
}

pub fn status_with_config(
    dirs: &AppDirs,
    config: &PersonDetectConfig,
) -> Result<PersonDetectStatus, String> {
    let script = ensure_script(dirs)?;
    let mut missing = Vec::new();
    if !config.yolo_weights.is_file() {
        missing.push(format!(
            "YOLO 模型文件不存在：{}",
            config.yolo_weights.display()
        ));
    }
    if !config.mivolo_model.exists() {
        missing.push(format!(
            "MiVOLO v2 模型目录不存在：{}",
            config.mivolo_model.display()
        ));
    }

    let output = command_without_window(Path::new(&config.python_path))
        .arg(&script)
        .arg("--check")
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .output();
    match output {
        Ok(output) => {
            if let Some(check) = parse_check_output(&output.stdout) {
                if !check.ok {
                    missing.push(format!("Python 缺少模块：{}", check.missing.join("、")));
                }
            } else {
                let stderr = String::from_utf8_lossy(&output.stderr);
                missing.push(format!(
                    "Python 环境检查失败：{}",
                    stderr.trim().chars().take(180).collect::<String>()
                ));
            }
        }
        Err(error) => missing.push(format!(
            "无法启动 Python「{}」：{error}",
            config.python_path
        )),
    }

    let ready = missing.is_empty();
    let message = if ready {
        "人物检测环境已就绪".to_string()
    } else {
        missing.join("；")
    };
    Ok(PersonDetectStatus {
        ready,
        message,
        python: config.python_path.clone(),
        yolo_weights: config.yolo_weights.to_string_lossy().to_string(),
        mivolo_model: config.mivolo_model.to_string_lossy().to_string(),
        device: config.device.clone(),
        missing,
    })
}

pub fn ensure_ready(dirs: &AppDirs, config: &PersonDetectConfig) -> Result<(), String> {
    let status = status_with_config(dirs, config)?;
    if status.ready {
        Ok(())
    } else {
        Err(format!("人物检测环境未就绪：{}", status.message))
    }
}

pub fn detect_batch(
    dirs: &AppDirs,
    config: &PersonDetectConfig,
    images: Vec<DetectImage>,
    cancel: Option<Arc<AtomicBool>>,
) -> Result<DetectionBatch, String> {
    if images.is_empty() {
        return Ok(DetectionBatch::default());
    }
    let script = ensure_script(dirs)?;
    let token = uuid::Uuid::new_v4().to_string();
    let request_path = dirs
        .cache_path()
        .join(format!("person-detect-{token}-request.json"));
    let response_path = dirs
        .cache_path()
        .join(format!("person-detect-{token}-response.json"));
    let request = serde_json::json!({
        "images": images,
        "yoloWeights": config.yolo_weights.to_string_lossy(),
        "mivoloModel": config.mivolo_model.to_string_lossy(),
        "device": config.device,
        "confidence": config.confidence,
    });
    std::fs::create_dir_all(dirs.cache_path()).map_err(|error| error.to_string())?;
    std::fs::write(
        &request_path,
        serde_json::to_vec(&request).map_err(|error| error.to_string())?,
    )
    .map_err(|error| error.to_string())?;

    let mut child = command_without_window(Path::new(&config.python_path))
        .arg(&script)
        .arg("--request")
        .arg(&request_path)
        .arg("--response")
        .arg(&response_path)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|error| format!("无法启动人物检测 Python：{error}"))?;

    let started = Instant::now();
    let status = loop {
        if let Some(status) = child.try_wait().map_err(|error| error.to_string())? {
            break status;
        }
        if cancel
            .as_ref()
            .is_some_and(|flag| flag.load(Ordering::SeqCst))
        {
            let _ = child.kill();
            let _ = child.wait();
            let _ = std::fs::remove_file(&request_path);
            let _ = std::fs::remove_file(&response_path);
            return Err("人物检测已取消".to_string());
        }
        if started.elapsed() > Duration::from_secs(30 * 60) {
            let _ = child.kill();
            let _ = child.wait();
            let _ = std::fs::remove_file(&request_path);
            let _ = std::fs::remove_file(&response_path);
            return Err("人物检测超时（30 分钟），请减少单批数量或改用 CPU/GPU 配置".to_string());
        }
        std::thread::sleep(Duration::from_millis(250));
    };

    let response_text = std::fs::read_to_string(&response_path).unwrap_or_default();
    let _ = std::fs::remove_file(&request_path);
    let _ = std::fs::remove_file(&response_path);
    if !status.success() {
        let detail = if response_text.trim().is_empty() {
            format!("退出码 {status}")
        } else {
            response_text.clone()
        };
        return Err(format!("人物检测进程失败：{detail}"));
    }

    let response: PythonResponse = serde_json::from_str(&response_text)
        .map_err(|error| format!("人物检测结果解析失败：{error}"))?;
    if !response.error.trim().is_empty() {
        return Err(response.error);
    }
    let mut batch = DetectionBatch::default();
    for result in response.results {
        batch.counts.insert(
            result.package_id,
            PersonCounts {
                person_count: result.person_count,
                male_count: result.male_count,
                female_count: result.female_count,
                unknown_count: result.unknown_count,
            },
        );
    }
    for error in response.errors {
        batch
            .errors
            .push(format!("包 {}：{}", error.package_id, error.message));
        batch
            .errors_by_package
            .insert(error.package_id, error.message);
    }
    Ok(batch)
}

/// 流式人物检测：Python 每处理完一个包就写入进度文件，这里实时读取并回调，
/// 调用方可立即保存该包结果并更新进度。
pub fn detect_stream(
    dirs: &AppDirs,
    config: &PersonDetectConfig,
    images: Vec<DetectImage>,
    cancel: Option<Arc<AtomicBool>>,
    mut on_event: impl FnMut(DetectProgress),
) -> Result<(), String> {
    if images.is_empty() {
        return Ok(());
    }
    let script = ensure_script(dirs)?;
    let token = uuid::Uuid::new_v4().to_string();
    let request_path = dirs
        .cache_path()
        .join(format!("person-detect-{token}-request.json"));
    let response_path = dirs
        .cache_path()
        .join(format!("person-detect-{token}-response.json"));
    let progress_path = dirs
        .cache_path()
        .join(format!("person-detect-{token}-progress.jsonl"));
    let request = serde_json::json!({
        "images": images,
        "yoloWeights": config.yolo_weights.to_string_lossy(),
        "mivoloModel": config.mivolo_model.to_string_lossy(),
        "device": config.device,
        "confidence": config.confidence,
        "progressPath": progress_path.to_string_lossy(),
    });
    std::fs::create_dir_all(dirs.cache_path()).map_err(|error| error.to_string())?;
    std::fs::write(
        &request_path,
        serde_json::to_vec(&request).map_err(|error| error.to_string())?,
    )
    .map_err(|error| error.to_string())?;
    let _ = std::fs::remove_file(&progress_path);
    File::create(&progress_path).map_err(|error| error.to_string())?;

    let mut child = command_without_window(Path::new(&config.python_path))
        .arg(&script)
        .arg("--request")
        .arg(&request_path)
        .arg("--response")
        .arg(&response_path)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|error| format!("无法启动人物检测 Python：{error}"))?;

    let started = Instant::now();
    let mut offset = 0u64;
    let status = loop {
        for event in read_progress_events(&progress_path, &mut offset) {
            on_event(event);
        }
        if let Some(status) = child.try_wait().map_err(|error| error.to_string())? {
            break status;
        }
        if cancel
            .as_ref()
            .is_some_and(|flag| flag.load(Ordering::SeqCst))
        {
            let _ = child.kill();
            let _ = child.wait();
            let _ = std::fs::remove_file(&request_path);
            let _ = std::fs::remove_file(&response_path);
            let _ = std::fs::remove_file(&progress_path);
            return Err("人物检测已取消".to_string());
        }
        if started.elapsed() > Duration::from_secs(6 * 60 * 60) {
            let _ = child.kill();
            let _ = child.wait();
            let _ = std::fs::remove_file(&request_path);
            let _ = std::fs::remove_file(&response_path);
            let _ = std::fs::remove_file(&progress_path);
            return Err("人物检测超时（6 小时），请减少检测数量后重试".to_string());
        }
        std::thread::sleep(Duration::from_millis(150));
    };

    // 进程退出前可能还有最后几条结果没读到。
    for event in read_progress_events(&progress_path, &mut offset) {
        on_event(event);
    }

    let response_text = std::fs::read_to_string(&response_path).unwrap_or_default();
    let _ = std::fs::remove_file(&request_path);
    let _ = std::fs::remove_file(&response_path);
    let _ = std::fs::remove_file(&progress_path);
    if !status.success() {
        let detail = if response_text.trim().is_empty() {
            format!("退出码 {status}")
        } else {
            response_text
        };
        return Err(format!("人物检测进程失败：{detail}"));
    }
    if let Ok(response) = serde_json::from_str::<PythonResponse>(&response_text) {
        if !response.error.trim().is_empty() {
            return Err(response.error);
        }
    }
    Ok(())
}

/// 从进度文件读取新增的完整行，未写完的半行留到下一次读取。
fn read_progress_events(path: &Path, offset: &mut u64) -> Vec<DetectProgress> {
    let Ok(mut file) = File::open(path) else {
        return Vec::new();
    };
    let Ok(meta) = file.metadata() else {
        return Vec::new();
    };
    let len = meta.len();
    if len <= *offset {
        return Vec::new();
    }
    if file.seek(SeekFrom::Start(*offset)).is_err() {
        return Vec::new();
    }
    let mut buffer = Vec::new();
    if file.take(len - *offset).read_to_end(&mut buffer).is_err() {
        return Vec::new();
    }
    let Some(last_newline) = buffer.iter().rposition(|byte| *byte == b'\n') else {
        return Vec::new();
    };
    let complete = &buffer[..=last_newline];
    *offset += complete.len() as u64;
    String::from_utf8_lossy(complete)
        .lines()
        .filter_map(parse_progress_event)
        .collect()
}

fn parse_progress_event(line: &str) -> Option<DetectProgress> {
    let value: serde_json::Value = serde_json::from_str(line).ok()?;
    match value.get("type").and_then(|item| item.as_str()) {
        Some("result") => {
            let package_id = value.get("packageId").and_then(|item| item.as_i64())?;
            Some(DetectProgress::Result {
                package_id,
                counts: PersonCounts {
                    person_count: value
                        .get("personCount")
                        .and_then(|item| item.as_i64())
                        .unwrap_or(0),
                    male_count: value
                        .get("maleCount")
                        .and_then(|item| item.as_i64())
                        .unwrap_or(0),
                    female_count: value
                        .get("femaleCount")
                        .and_then(|item| item.as_i64())
                        .unwrap_or(0),
                    unknown_count: value
                        .get("unknownCount")
                        .and_then(|item| item.as_i64())
                        .unwrap_or(0),
                },
            })
        }
        Some("error") => Some(DetectProgress::Error {
            package_id: value
                .get("packageId")
                .and_then(|item| item.as_i64())
                .unwrap_or(0),
            message: value
                .get("message")
                .and_then(|item| item.as_str())
                .unwrap_or("人物检测失败")
                .to_string(),
        }),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_camel_case_python_response() {
        let response: PythonResponse = serde_json::from_str(
            r#"{
                "results": [
                    {"packageId": 42, "personCount": 3, "maleCount": 1, "femaleCount": 2, "unknownCount": 0}
                ],
                "errors": [
                    {"packageId": 7, "message": "boom"}
                ]
            }"#,
        )
        .unwrap();
        assert_eq!(response.results[0].package_id, 42);
        assert_eq!(response.results[0].person_count, 3);
        assert_eq!(response.results[0].female_count, 2);
        assert_eq!(response.errors[0].package_id, 7);
    }

    #[test]
    fn download_cli_passes_request_by_name() {
        let args = download_args(
            Path::new("person_detect.py"),
            Path::new("request.json"),
            Path::new("response.json"),
        );
        assert_eq!(
            args,
            vec![
                "person_detect.py".to_string(),
                "--download-models".to_string(),
                "--request".to_string(),
                "request.json".to_string(),
                "--response".to_string(),
                "response.json".to_string(),
            ]
        );
    }

    #[test]
    fn models_default_inside_venv_and_legacy_default_follows() {
        let venv = Path::new(r"D:\cache\python-env");
        let (yolo, mivolo) = default_model_paths(venv);
        assert_eq!(yolo, venv.join("models").join("yolov8x_person_face.pt"));
        assert_eq!(mivolo, venv.join("models").join("mivolo_v2"));

        let legacy = Path::new(r"C:\AppData\models\yolov8x_person_face.pt");
        assert_eq!(resolve_model_path("", &yolo, legacy), yolo);
        assert_eq!(
            resolve_model_path(r"c:\appdata\models\yolov8x_person_face.pt", &yolo, legacy),
            yolo
        );
        let custom = Path::new(r"E:\my-models\custom.pt");
        assert_eq!(
            resolve_model_path(custom.to_str().unwrap(), &yolo, legacy),
            custom
        );
    }

    #[test]
    fn venv_python_matches_platform() {
        let venv = Path::new(r"D:\cache\python-env");
        let python = venv_python_for(venv);
        if cfg!(windows) {
            assert_eq!(python, venv.join("Scripts").join("python.exe"));
        } else {
            assert_eq!(python, venv.join("bin").join("python"));
        }
    }

    #[test]
    fn install_always_targets_venv() {
        let venv_python = Path::new(r"D:\cache\python-env\Scripts\python.exe");
        let (program, args) = install_commands("uv", "uv", venv_python);
        assert_eq!(program, "uv");
        assert_eq!(args[0], "pip");
        assert!(args.contains(&"--python".to_string()));
        assert!(args.iter().any(|arg| arg.contains("python-env")));

        let (program, args) = install_commands("python", "uv", venv_python);
        assert_eq!(program, venv_python.to_string_lossy());
        assert_eq!(
            args,
            vec!["-m".to_string(), "pip".to_string(), "install".to_string()]
        );
    }

    #[test]
    fn legacy_model_copy_includes_nested_files() {
        let root = std::env::temp_dir().join(format!("vam-copy-{}", uuid::Uuid::new_v4()));
        let source = root.join("source");
        let target = root.join("target");
        std::fs::create_dir_all(source.join("nested")).unwrap();
        std::fs::write(source.join("a.bin"), b"a").unwrap();
        std::fs::write(source.join("nested").join("b.bin"), b"b").unwrap();
        copy_dir_all(&source, &target).unwrap();
        assert_eq!(std::fs::read(target.join("a.bin")).unwrap(), b"a");
        assert_eq!(
            std::fs::read(target.join("nested").join("b.bin")).unwrap(),
            b"b"
        );
        let _ = std::fs::remove_dir_all(&root);
    }
}
