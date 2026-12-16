//! 单实例保护：通过 Windows 命名互斥体确保同一时间只有一个 VaM Manager 进程。
//! 第二个实例启动时弹出提示框并直接退出，避免多个进程同时改写同一个数据库。

#[cfg(windows)]
mod imp {
    use std::ffi::c_void;
    use std::sync::atomic::{AtomicIsize, Ordering};

    const ERROR_ALREADY_EXISTS: u32 = 183;
    const MB_OK: u32 = 0x0000_0000;
    const MB_ICONINFORMATION: u32 = 0x0000_0040;

    #[link(name = "kernel32")]
    extern "system" {
        fn CreateMutexW(
            attributes: *const c_void,
            initial_owner: i32,
            name: *const u16,
        ) -> *mut c_void;
        fn GetLastError() -> u32;
        fn CloseHandle(handle: *mut c_void) -> i32;
    }

    #[link(name = "user32")]
    extern "system" {
        fn MessageBoxW(hwnd: *mut c_void, text: *const u16, caption: *const u16, flags: u32) -> i32;
    }

    static MUTEX_HANDLE: AtomicIsize = AtomicIsize::new(0);

    fn wide(text: &str) -> Vec<u16> {
        text.encode_utf16().chain(std::iter::once(0)).collect()
    }

    /// 尝试获取单实例锁。返回 true 表示当前进程是唯一实例。
    /// 互斥体句柄默认活到进程退出，由系统自动回收；重启前可用 `release` 提前释放。
    pub fn acquire() -> bool {
        let name = wide("Local\\VaM-Manager-Single-Instance");
        let handle = unsafe { CreateMutexW(std::ptr::null(), 0, name.as_ptr()) };
        if handle.is_null() {
            // 创建失败时放行，避免因系统异常导致程序完全无法启动。
            return true;
        }
        // 必须紧接 CreateMutexW 读取错误码，中间不能插入其他 Win32 调用。
        let first = unsafe { GetLastError() != ERROR_ALREADY_EXISTS };
        if first {
            MUTEX_HANDLE.store(handle as isize, Ordering::SeqCst);
        } else {
            unsafe { CloseHandle(handle) };
        }
        first
    }

    /// 释放单实例锁，供 debug 看门狗原地重启前调用，避免新实例被判定为重复启动。
    #[cfg(debug_assertions)]
    pub fn release() {
        let handle = MUTEX_HANDLE.swap(0, Ordering::SeqCst);
        if handle != 0 {
            unsafe { CloseHandle(handle as *mut c_void) };
        }
    }

    pub fn show_already_running() {
        let text =
            wide("VaM Manager 已经在运行中。\n\n请切换到已打开的窗口，不要重复启动，以免多个进程同时改写数据库。");
        let caption = wide("VaM Manager");
        unsafe {
            MessageBoxW(
                std::ptr::null_mut(),
                text.as_ptr(),
                caption.as_ptr(),
                MB_OK | MB_ICONINFORMATION,
            );
        }
    }
}

#[cfg(not(windows))]
mod imp {
    pub fn acquire() -> bool {
        true
    }

    #[cfg(debug_assertions)]
    pub fn release() {}

    pub fn show_already_running() {}
}

/// 释放单实例锁（仅 debug 重启流程使用）。
#[cfg(debug_assertions)]
pub fn release() {
    imp::release();
}

/// 若已有实例在运行，弹出提示并返回 false，调用方应立即退出。
pub fn ensure_single_instance() -> bool {
    if imp::acquire() {
        true
    } else {
        imp::show_already_running();
        false
    }
}
