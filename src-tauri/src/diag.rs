#[cfg(debug_assertions)]
use std::sync::atomic::AtomicU64;
#[cfg(debug_assertions)]
use std::sync::Arc;

use tauri::State;

use crate::state::AppState;

/// 前端诊断日志与系统级点击看门狗共享的活信号。release 构建不包含这些字段。
#[derive(Clone, Default)]
pub struct DiagShared {
    #[cfg(debug_assertions)]
    pub last_ui_input_ms: Arc<AtomicU64>,
    #[cfg(debug_assertions)]
    pub heartbeat_ms: Arc<AtomicU64>,
    #[cfg(debug_assertions)]
    pub input_events: Arc<AtomicU64>,
}

/// 前端批量上报诊断日志。仅 debug 构建写盘并更新看门狗信号，release 直接忽略。
#[tauri::command(async)]
pub fn diag_log(
    state: State<'_, AppState>,
    lines: Vec<String>,
    heartbeat_ms: u64,
    last_input_ms: u64,
    input_events: u64,
) -> Result<(), String> {
    #[cfg(debug_assertions)]
    {
        debug::diag_log(state, lines, heartbeat_ms, last_input_ms, input_events)
    }
    #[cfg(not(debug_assertions))]
    {
        let _ = (state, lines, heartbeat_ms, last_input_ms, input_events);
        Ok(())
    }
}

#[cfg(debug_assertions)]
pub use debug::{init_session, prepare_webview_env, spawn_os_watchdog};

#[cfg(debug_assertions)]
mod debug {
    use std::collections::VecDeque;
    use std::fs::OpenOptions;
    use std::io::Write;
    use std::path::{Path, PathBuf};
    use std::sync::atomic::Ordering;
    use std::sync::Mutex;
    use std::time::{Duration, SystemTime, UNIX_EPOCH};

    use tauri::State;

    use super::DiagShared;
    use crate::state::AppState;

    static LOG_LOCK: Mutex<()> = Mutex::new(());

    fn now_ms() -> u64 {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|duration| duration.as_millis() as u64)
            .unwrap_or(0)
    }

    fn local_stamp() -> String {
        chrono::Local::now()
            .format("%Y-%m-%d %H:%M:%S%.3f")
            .to_string()
    }

    fn append_line(path: &Path, line: &str) {
        let _guard = LOG_LOCK.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        if let Ok(mut file) = OpenOptions::new().create(true).append(true).open(path) {
            let _ = writeln!(file, "{line}");
        }
    }

    /// 日志超过上限时轮转为 *.old.log，只保留一份旧文件。
    fn rotate_log(path: &Path, max_bytes: u64) {
        let Ok(meta) = std::fs::metadata(path) else {
            return;
        };
        if meta.len() <= max_bytes {
            return;
        }
        let old = path.with_extension("old.log");
        let _ = std::fs::remove_file(&old);
        let _ = std::fs::rename(path, old);
    }

    /// 前端批量上报诊断日志，同时刷新心跳与最近输入时间。
    pub fn diag_log(
        state: State<'_, AppState>,
        lines: Vec<String>,
        heartbeat_ms: u64,
        last_input_ms: u64,
        input_events: u64,
    ) -> Result<(), String> {
        let diag = &state.diag;
        diag.heartbeat_ms.store(heartbeat_ms, Ordering::Relaxed);
        if last_input_ms > 0 {
            diag.last_ui_input_ms.fetch_max(last_input_ms, Ordering::Relaxed);
        }
        diag.input_events.store(input_events, Ordering::Relaxed);
        if lines.is_empty() {
            return Ok(());
        }
        let path = state.dirs.logs_path().join("ui-diag.log");
        let mut text = String::new();
        for line in lines.iter().take(400) {
            text.push_str(line);
            text.push('\n');
        }
        let _guard = LOG_LOCK.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        let mut file = OpenOptions::new()
            .create(true)
            .append(true)
            .open(&path)
            .map_err(|error| format!("无法写入诊断日志 {}: {error}", path.display()))?;
        file.write_all(text.as_bytes())
            .map_err(|error| format!("写入诊断日志失败: {error}"))
    }

    /// 在创建 WebView2 环境之前调用：把 Chromium 自身日志写到数据目录的 logs/wv2.log。
    /// 以追加方式设置环境变量，保留外部已传入的同名参数（例如调试端口）。
    pub fn prepare_webview_env() {
        let Some(exe_dir) = std::env::current_exe()
            .ok()
            .and_then(|exe| exe.parent().map(Path::to_path_buf))
        else {
            return;
        };
        let Some(data_dir) = crate::config::peek_data_dir(&exe_dir) else {
            return;
        };
        let logs_dir = data_dir.join("logs");
        let _ = std::fs::create_dir_all(&logs_dir);
        let log_path = logs_dir.join("wv2.log");
        rotate_log(&log_path, 8 * 1024 * 1024);
        let args = format!(
            "--enable-logging --log-file=\"{}\" --log-level=0",
            log_path.display()
        );
        let merged = match std::env::var("WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS") {
            Ok(existing) if !existing.trim().is_empty() => format!("{existing} {args}"),
            _ => args,
        };
        std::env::set_var("WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS", merged);
    }

    /// 启动时整理诊断日志并写入会话分隔行。
    pub fn init_session(logs_dir: &Path) {
        let _ = std::fs::create_dir_all(logs_dir);
        let ui_log = logs_dir.join("ui-diag.log");
        let os_log = logs_dir.join("os-input.log");
        rotate_log(&ui_log, 8 * 1024 * 1024);
        rotate_log(&os_log, 4 * 1024 * 1024);
        let header = format!(
            "===== SESSION {} pid={} =====",
            local_stamp(),
            std::process::id()
        );
        append_line(&ui_log, &header);
        append_line(&os_log, &header);
    }

#[cfg(windows)]
mod win {
    use std::ffi::c_void;

    #[repr(C)]
    #[derive(Clone, Copy)]
    pub struct Point {
        pub x: i32,
        pub y: i32,
    }

    #[repr(C)]
    pub struct Rect {
        pub left: i32,
        pub top: i32,
        pub right: i32,
        pub bottom: i32,
    }

    #[link(name = "user32")]
    extern "system" {
        pub fn GetForegroundWindow() -> *mut c_void;
        pub fn GetWindowThreadProcessId(hwnd: *mut c_void, pid: *mut u32) -> u32;
        pub fn GetCursorPos(point: *mut Point) -> i32;
        pub fn GetAsyncKeyState(vkey: i32) -> i16;
        pub fn GetClientRect(hwnd: *mut c_void, rect: *mut Rect) -> i32;
        pub fn ClientToScreen(hwnd: *mut c_void, point: *mut Point) -> i32;
        pub fn MessageBoxW(
            hwnd: *mut c_void,
            text: *const u16,
            caption: *const u16,
            flags: u32,
        ) -> i32;
    }
}

#[cfg(windows)]
fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(std::iter::once(0)).collect()
}

/// 启动系统级点击看门狗。它不依赖页面脚本：直接轮询前台窗口、光标位置与鼠标按键，
/// 记录每一次落在本窗口内容区的系统级点击，并与前端上报的 DOM 输入事件比对。
#[cfg(windows)]
pub fn spawn_os_watchdog(
    app: tauri::AppHandle,
    main_hwnd: isize,
    logs_dir: PathBuf,
    shared: DiagShared,
) {
    let os_log = logs_dir.join("os-input.log");
    let _ = std::thread::Builder::new()
        .name("vam-os-input-watchdog".to_string())
        .spawn(move || {
            append_line(
                &os_log,
                &format!(
                    "{} [OS] watchdog start hwnd={:#x} pid={}",
                    local_stamp(),
                    main_hwnd,
                    std::process::id()
                ),
            );
            watchdog_loop(app, main_hwnd, os_log, shared);
        });
}

#[cfg(not(windows))]
pub fn spawn_os_watchdog(
    _app: tauri::AppHandle,
    _main_hwnd: isize,
    _logs_dir: PathBuf,
    _shared: DiagShared,
) {
}

#[cfg(windows)]
fn watchdog_loop(app: tauri::AppHandle, main_hwnd: isize, os_log: PathBuf, shared: DiagShared) {
    use win::*;

    const VK_LBUTTON: i32 = 0x01;
    const VK_RBUTTON: i32 = 0x02;
    /// 排除右侧/底部边缘的滚动条区域，避免把滚动条点击误判为页面未收到输入。
    const EDGE_MARGIN: i32 = 22;
    /// 点击松开后等待多久再核对页面是否收到输入事件（毫秒）。
    const CHECK_DELAY_MS: u64 = 1500;
    /// 页面心跳超过该时长视为页面未运行（或标签被挂起），不做判定。
    const HEARTBEAT_STALE_MS: u64 = 2500;
    /// 窗口内连续出现两次“系统收到、页面没收到”的点击数即可确认输入卡死。
    const SUSPECT_THRESHOLD: usize = 2;
    const SUSPECT_WINDOW_MS: u64 = 20_000;
    const PROMPT_COOLDOWN_MS: u64 = 60_000;

    let my_pid = std::process::id();
    let hwnd = main_hwnd as *mut std::ffi::c_void;
    let ui_log = os_log.with_file_name("ui-diag.log");

    let mut prev_left = false;
    let mut prev_right = false;
    let mut prev_ours = false;
    let mut down_at: Option<u64> = None;
    let mut candidates: VecDeque<(u64, u64)> = VecDeque::new();
    let mut unexplained: VecDeque<u64> = VecDeque::new();
    let mut last_prompt_ms = 0u64;

    loop {
        std::thread::sleep(Duration::from_millis(25));
        let now = now_ms();

        let fg = unsafe { GetForegroundWindow() };
        let mut fg_pid = 0u32;
        unsafe { GetWindowThreadProcessId(fg, &mut fg_pid) };
        let ours = fg_pid == my_pid;
        if ours != prev_ours {
            append_line(
                &os_log,
                &format!("{} [OS] foreground {} pid={}", local_stamp(), if ours { "ours" } else { "other" }, fg_pid),
            );
            prev_ours = ours;
        }

        let mut pt = Point { x: 0, y: 0 };
        unsafe { GetCursorPos(&mut pt) };

        let inside = if ours {
            let mut rect = Rect {
                left: 0,
                top: 0,
                right: 0,
                bottom: 0,
            };
            let mut origin = Point { x: 0, y: 0 };
            let ok = unsafe { GetClientRect(hwnd, &mut rect) } != 0
                && unsafe { ClientToScreen(hwnd, &mut origin) } != 0;
            if ok && rect.right > EDGE_MARGIN && rect.bottom > EDGE_MARGIN {
                let left = origin.x;
                let top = origin.y;
                let right = origin.x + rect.right - EDGE_MARGIN;
                let bottom = origin.y + rect.bottom - EDGE_MARGIN;
                pt.x >= left && pt.x < right && pt.y >= top && pt.y < bottom
            } else {
                false
            }
        } else {
            false
        };

        let left = (unsafe { GetAsyncKeyState(VK_LBUTTON) } as u16 & 0x8000) != 0;
        let right = (unsafe { GetAsyncKeyState(VK_RBUTTON) } as u16 & 0x8000) != 0;

        if ours {
            if left && !prev_left {
                append_line(
                    &os_log,
                    &format!(
                        "{} [OS] L-DOWN x={} y={} content={}",
                        local_stamp(),
                        pt.x,
                        pt.y,
                        inside as u8
                    ),
                );
                down_at = if inside { Some(now) } else { None };
            }
            if !left && prev_left {
                append_line(
                    &os_log,
                    &format!(
                        "{} [OS] L-UP x={} y={} content={}",
                        local_stamp(),
                        pt.x,
                        pt.y,
                        inside as u8
                    ),
                );
                if let Some(t_down) = down_at.take() {
                    candidates.push_back((t_down, now));
                }
            }
            if right && !prev_right {
                append_line(
                    &os_log,
                    &format!(
                        "{} [OS] R-DOWN x={} y={} content={}",
                        local_stamp(),
                        pt.x,
                        pt.y,
                        inside as u8
                    ),
                );
            }
        } else {
            down_at = None;
        }
        prev_left = left;
        prev_right = right;

        while let Some((t_down, t_up)) = candidates.front().copied() {
            if now < t_up + CHECK_DELAY_MS {
                break;
            }
            candidates.pop_front();
            let heartbeat = shared.heartbeat_ms.load(Ordering::Relaxed);
            let last_input = shared.last_ui_input_ms.load(Ordering::Relaxed);
            let events = shared.input_events.load(Ordering::Relaxed);
            if heartbeat == 0 || now.saturating_sub(heartbeat) > HEARTBEAT_STALE_MS {
                append_line(
                    &os_log,
                    &format!(
                        "{} [CHECK] click@{} page=no-heartbeat hb_age={}ms",
                        local_stamp(),
                        t_down,
                        if heartbeat == 0 { 0 } else { now.saturating_sub(heartbeat) }
                    ),
                );
                continue;
            }
            if last_input == 0 {
                append_line(
                    &os_log,
                    &format!(
                        "{} [CHECK] click@{} page=no-input-yet hb_age={}ms",
                        local_stamp(),
                        t_down,
                        now.saturating_sub(heartbeat)
                    ),
                );
                continue;
            }
            // 正常情况下 DOM 的 pointerdown/mousedown 与系统按下几乎同时到达；
            // 只要最近输入时间不早于点击前 400ms 就视为页面已收到这次点击。
            if last_input + 400 >= t_down {
                continue;
            }
            let gap = t_down.saturating_sub(last_input);
            append_line(
                &os_log,
                &format!(
                    "{} [CHECK] click@{} page=NO-INPUT last_input_age={}ms events={} hb_age={}ms -> suspected",
                    local_stamp(),
                    t_down,
                    gap,
                    events,
                    now.saturating_sub(heartbeat)
                ),
            );
            unexplained.push_back(t_down);
            while let Some(front) = unexplained.front().copied() {
                if now.saturating_sub(front) > SUSPECT_WINDOW_MS {
                    unexplained.pop_front();
                } else {
                    break;
                }
            }
            if unexplained.len() >= SUSPECT_THRESHOLD
                && now.saturating_sub(last_prompt_ms) > PROMPT_COOLDOWN_MS
            {
                unexplained.clear();
                last_prompt_ms = now;
                let summary = format!(
                    "clicks={} last_input_age={}ms hb_age={}ms events={}",
                    SUSPECT_THRESHOLD,
                    gap,
                    now.saturating_sub(heartbeat),
                    events
                );
                append_line(
                    &os_log,
                    &format!("{} [WEDGE] input pipeline confirmed stalled: {summary}", local_stamp()),
                );
                append_line(
                    &ui_log,
                    &format!(
                        "{} [WEDGE] OS watchdog: window receives clicks but page receives no DOM input ({summary})",
                        local_stamp()
                    ),
                );
                let text = wide(
                    "检测到界面点击无响应：\n系统收到了您的点击，但页面没有收到任何输入事件（WebView2 输入通道卡死）。\n\n是否立即重启应用？\n（诊断日志已保存在数据目录的 logs 文件夹）",
                );
                let caption = wide("VaM Manager");
                let flags = 0x0000_0004 // MB_YESNO
                    | 0x0000_0030 // MB_ICONWARNING
                    | 0x0000_1000 // MB_SYSTEMMODAL
                    | 0x0001_0000 // MB_SETFOREGROUND
                    | 0x0004_0000; // MB_TOPMOST
                let answer = unsafe {
                    MessageBoxW(hwnd, text.as_ptr(), caption.as_ptr(), flags)
                };
                if answer == 6 {
                    append_line(
                        &os_log,
                        &format!("{} [WEDGE] user confirmed restart", local_stamp()),
                    );
                    append_line(
                        &ui_log,
                        &format!("{} [WEDGE] user confirmed restart", local_stamp()),
                    );
                    // 先释放单实例互斥体，再启动新实例，最后退出当前进程。
                    crate::single_instance::release();
                    let outcome = std::env::current_exe().map_err(|error| error.to_string()).and_then(|exe| {
                        std::process::Command::new(&exe)
                            .spawn()
                            .map(|_| ())
                            .map_err(|error| error.to_string())
                    });
                    match outcome {
                        Ok(()) => {
                            append_line(
                                &os_log,
                                &format!("{} [WEDGE] new instance spawned, exiting current process", local_stamp()),
                            );
                            std::thread::sleep(Duration::from_millis(150));
                            app.exit(0);
                            return;
                        }
                        Err(error) => {
                            append_line(
                                &os_log,
                                &format!("{} [WEDGE] restart failed: {error}", local_stamp()),
                            );
                        }
                    }
                } else {
                    append_line(
                        &os_log,
                        &format!("{} [WEDGE] user declined restart", local_stamp()),
                    );
                    append_line(
                        &ui_log,
                        &format!("{} [WEDGE] user declined restart", local_stamp()),
                    );
                }
            }
        }
    }
}
}
