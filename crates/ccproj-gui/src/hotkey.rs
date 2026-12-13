//! Global hotkey + single instance, on a plain Win32 thread.
//!
//! The thread owns a thread-level hotkey (WM_HOTKEY lands in its own queue) and waits on a
//! named event too: launching ccproj-gui while one is already running just signals that
//! event, so a second launch (a Start-menu shortcut key, a script) shows the window.

use std::sync::mpsc::Sender;

#[derive(Debug, Clone, Copy)]
pub struct Hotkey {
    pub mods: u32,
    pub vk: u32,
}

impl Hotkey {
    /// "ctrl+alt+space", "win+shift+c", "ctrl+alt+f12", "ctrl+`".
    pub fn parse(s: &str) -> Option<Hotkey> {
        use windows_sys::Win32::UI::Input::KeyboardAndMouse::*;
        let mut mods = 0;
        let mut vk = None;
        for part in s.to_lowercase().split('+').map(str::trim) {
            match part {
                "ctrl" | "control" => mods |= MOD_CONTROL,
                "alt" => mods |= MOD_ALT,
                "shift" => mods |= MOD_SHIFT,
                "win" | "super" | "meta" => mods |= MOD_WIN,
                "space" => vk = Some(VK_SPACE as u32),
                "`" | "backtick" | "grave" => vk = Some(VK_OEM_3 as u32),
                "enter" | "return" => vk = Some(VK_RETURN as u32),
                "tab" => vk = Some(VK_TAB as u32),
                p if p.len() == 1 && p.chars().all(|c| c.is_ascii_alphanumeric()) => {
                    vk = Some(p.to_ascii_uppercase().as_bytes()[0] as u32)
                }
                p if p.starts_with('f') && p[1..].parse::<u32>().is_ok_and(|n| (1..=24).contains(&n)) => {
                    vk = Some(VK_F1 as u32 + p[1..].parse::<u32>().unwrap() - 1)
                }
                _ => return None,
            }
        }
        Some(Hotkey { mods, vk: vk? })
    }
}

const EVENT_NAME: &str = "Local\\ccproj-gui-show";

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(Some(0)).collect()
}

/// If another instance is running, ask it to show itself and return true.
pub fn signal_existing_instance() -> bool {
    use windows_sys::Win32::Foundation::{CloseHandle, GetLastError, ERROR_ALREADY_EXISTS};
    use windows_sys::Win32::System::Threading::{CreateEventW, SetEvent};
    unsafe {
        let name = wide(EVENT_NAME);
        let h = CreateEventW(std::ptr::null(), 0, 0, name.as_ptr());
        if h.is_null() {
            return false;
        }
        if GetLastError() == ERROR_ALREADY_EXISTS {
            SetEvent(h);
            CloseHandle(h);
            return true;
        }
        // Keep our handle open for the life of the process so the name stays ours.
        let _ = h; // never closed: the name must stay ours for the life of the process
        false
    }
}

/// Spawn the listener. Sends `()` on every hotkey press or show request.
/// Returns an error string if the hotkey couldn't be registered (the show-event still works).
pub fn spawn(hotkey: Hotkey, tx: Sender<()>) -> std::sync::mpsc::Receiver<Result<(), String>> {
    let (ready_tx, ready_rx) = std::sync::mpsc::channel();
    std::thread::Builder::new()
        .name("ccproj-hotkey".into())
        .spawn(move || unsafe { listen(hotkey, tx, ready_tx) })
        .expect("spawn hotkey thread");
    ready_rx
}

unsafe fn listen(hotkey: Hotkey, tx: Sender<()>, ready: Sender<Result<(), String>>) {
    use windows_sys::Win32::Foundation::WAIT_OBJECT_0;
    use windows_sys::Win32::System::Threading::{OpenEventW, EVENT_MODIFY_STATE, INFINITE};
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::{RegisterHotKey, MOD_NOREPEAT};
    use windows_sys::Win32::UI::WindowsAndMessaging::*;

    const SYNCHRONIZE: u32 = 0x0010_0000;
    let name = wide(EVENT_NAME);
    let event = OpenEventW(SYNCHRONIZE | EVENT_MODIFY_STATE, 0, name.as_ptr());

    let ok = RegisterHotKey(std::ptr::null_mut(), 1, hotkey.mods | MOD_NOREPEAT, hotkey.vk) != 0;
    let _ = ready.send(if ok { Ok(()) } else { Err("hotkey is already taken by another app".into()) });

    let handles = [event];
    let count = if event.is_null() { 0 } else { 1 };
    loop {
        let r = MsgWaitForMultipleObjects(count, handles.as_ptr(), 0, INFINITE, QS_ALLINPUT);
        if count == 1 && r == WAIT_OBJECT_0 {
            if tx.send(()).is_err() {
                return;
            }
            continue;
        }
        let mut msg: MSG = std::mem::zeroed();
        while PeekMessageW(&mut msg, std::ptr::null_mut(), 0, 0, PM_REMOVE) != 0 {
            if msg.message == WM_HOTKEY && tx.send(()).is_err() {
                return;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::*;

    #[test]
    fn parses() {
        let h = Hotkey::parse("Ctrl+Alt+Space").unwrap();
        assert_eq!((h.mods, h.vk), (MOD_CONTROL | MOD_ALT, VK_SPACE as u32));
        assert_eq!(Hotkey::parse("win+shift+c").unwrap().vk, 'C' as u32);
        assert_eq!(Hotkey::parse("ctrl+f12").unwrap().vk, VK_F12 as u32);
        assert!(Hotkey::parse("ctrl+alt").is_none());
        assert!(Hotkey::parse("hyper+x").is_none());
    }
}
