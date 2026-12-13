//! Showing / hiding the launcher window directly, so it stays alive (and instant) between uses.

pub type Hwnd = isize;

pub fn hwnd_of(window: &gpui::Window) -> Hwnd {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    match HasWindowHandle::window_handle(window).map(|h| h.as_raw()) {
        Ok(RawWindowHandle::Win32(h)) => h.hwnd.get(),
        _ => 0,
    }
}

#[cfg(windows)]
mod imp {
    use super::Hwnd;
    use windows_sys::Win32::Foundation::HWND;
    use windows_sys::Win32::System::Threading::{AttachThreadInput, GetCurrentThreadId};
    use windows_sys::Win32::UI::WindowsAndMessaging::*;

    fn h(hwnd: Hwnd) -> HWND {
        hwnd as HWND
    }

    pub fn is_visible(hwnd: Hwnd) -> bool {
        hwnd != 0 && unsafe { IsWindowVisible(h(hwnd)) != 0 }
    }

    pub fn hide(hwnd: Hwnd) {
        if hwnd != 0 {
            unsafe { ShowWindow(h(hwnd), SW_HIDE) };
        }
    }

    /// Show and take focus. Windows only lets the foreground thread hand focus over, so
    /// briefly join its input queue when a plain SetForegroundWindow is refused.
    pub fn show(hwnd: Hwnd, width: i32, height: i32) {
        if hwnd == 0 {
            return;
        }
        unsafe {
            let w = h(hwnd);
            super::place_on_cursor_monitor(w, width, height);
            ShowWindow(w, SW_SHOW);
            if SetForegroundWindow(w) != 0 && GetForegroundWindow() == w {
                return;
            }
            let fg = GetForegroundWindow();
            let fg_thread = GetWindowThreadProcessId(fg, std::ptr::null_mut());
            let me = GetCurrentThreadId();
            if fg_thread != 0 && fg_thread != me {
                AttachThreadInput(me, fg_thread, 1);
                BringWindowToTop(w);
                SetForegroundWindow(w);
                AttachThreadInput(me, fg_thread, 0);
            }
        }
    }
}

#[cfg(windows)]
unsafe fn place_on_cursor_monitor(w: windows_sys::Win32::Foundation::HWND, width: i32, height: i32) {
    use windows_sys::Win32::Foundation::POINT;
    use windows_sys::Win32::Graphics::Gdi::{GetMonitorInfoW, MonitorFromPoint, MONITORINFO, MONITOR_DEFAULTTONEAREST};
    use windows_sys::Win32::UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI};
    use windows_sys::Win32::UI::WindowsAndMessaging::*;

    let mut pt = POINT { x: 0, y: 0 };
    GetCursorPos(&mut pt);
    let mon = MonitorFromPoint(pt, MONITOR_DEFAULTTONEAREST);
    let mut info: MONITORINFO = std::mem::zeroed();
    info.cbSize = std::mem::size_of::<MONITORINFO>() as u32;
    if GetMonitorInfoW(mon, &mut info) == 0 {
        return;
    }
    let (mut dx, mut dy) = (96u32, 96u32);
    let dpi = if GetDpiForMonitor(mon, MDT_EFFECTIVE_DPI, &mut dx, &mut dy) == 0 { dx } else { 96 };
    let scale = |v: i32| v * dpi as i32 / 96;
    let (pw, ph) = (scale(width), scale(height));
    let r = info.rcWork;
    let x = r.left + ((r.right - r.left) - pw) / 2;
    // A little above centre reads better for a launcher.
    let y = r.top + ((r.bottom - r.top) - ph) * 2 / 5;
    SetWindowPos(w, HWND_TOPMOST, x, y, pw, ph, SWP_NOACTIVATE);
}

#[cfg(not(windows))]
mod imp {
    use super::Hwnd;
    pub fn is_visible(_: Hwnd) -> bool {
        true
    }
    pub fn hide(_: Hwnd) {}
    pub fn show(_: Hwnd, _: i32, _: i32) {}
}

pub use imp::*;
