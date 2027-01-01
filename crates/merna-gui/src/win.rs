static SQUARE_WINDOWS: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

pub(crate) fn request_square_windows() {
    SQUARE_WINDOWS.store(true, std::sync::atomic::Ordering::Relaxed);
}

pub(crate) fn flush_square_windows() {
    if SQUARE_WINDOWS.swap(false, std::sync::atomic::Ordering::Relaxed) {
        make_windows_square();
    }
}

pub(crate) fn make_windows_square() {
    #[cfg(target_os = "windows")]
    square_windows::apply();
}

#[cfg(target_os = "windows")]
mod square_windows {
    use std::ffi::c_void;

    const WINDOW_CORNER_PREFERENCE: u32 = 33;
    const DO_NOT_ROUND: i32 = 1;

    #[link(name = "dwmapi")]
    extern "system" {
        fn DwmSetWindowAttribute(
            hwnd: *mut c_void,
            attr: u32,
            value: *const c_void,
            size: u32,
        ) -> i32;
    }

    #[link(name = "user32")]
    extern "system" {
        fn EnumWindows(cb: extern "system" fn(*mut c_void, isize) -> i32, lparam: isize) -> i32;
        fn GetWindowThreadProcessId(hwnd: *mut c_void, pid: *mut u32) -> u32;
        fn GetCurrentProcessId() -> u32;
    }

    extern "system" fn visit(hwnd: *mut c_void, lparam: isize) -> i32 {
        let mut pid = 0u32;
        // SAFETY: `hwnd` comes from `EnumWindows`; `pid` is a valid out-pointer.
        unsafe { GetWindowThreadProcessId(hwnd, &mut pid) };
        if pid == lparam as u32 {
            let pref = DO_NOT_ROUND;
            // SAFETY: `hwnd` is a live window and the attribute reads one `i32` of the given size.
            unsafe {
                DwmSetWindowAttribute(
                    hwnd,
                    WINDOW_CORNER_PREFERENCE,
                    &pref as *const i32 as *const c_void,
                    std::mem::size_of::<i32>() as u32,
                );
            }
        }
        1 // keep enumerating
    }

    pub(super) fn apply() {
        // SAFETY: `EnumWindows` walks top-level windows and calls `visit` with valid handles.
        unsafe {
            let pid = GetCurrentProcessId();
            EnumWindows(visit, pid as isize);
        }
    }
}
