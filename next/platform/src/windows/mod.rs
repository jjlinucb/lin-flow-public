//! Windows: low-level hooks for the talk key, the clipboard and SendInput for paste, UI
//! Automation for the readback, WASAPI loopback for the call's audio, and the capability access
//! store for the apps holding the microphone.

pub mod audio;
pub mod hotkey;
pub mod paste;
pub mod uia;

use crate::App;
use windows::core::{BOOL, PWSTR};
use windows::Win32::Foundation::{CloseHandle, HWND, LPARAM};
use windows::Win32::System::Threading::{OpenProcess, QueryFullProcessImageNameW, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION};
use windows::Win32::UI::WindowsAndMessaging::{EnumWindows, GetForegroundWindow, GetWindowTextW, GetWindowThreadProcessId, IsWindowVisible};

pub use audio::{keep_awake, mic_users, AwakeGuard, SystemAudio};
pub use hotkey::HotkeyListener;
pub use paste::{clipboard_text, copy, paste};
pub use uia::{Field, FieldReader};

/// Windows asks nothing of a low-level hook or UI Automation, so there is nothing to grant.
pub fn trusted(_prompt: bool) -> bool {
    true
}

/// The executable behind a process, by its full path.
fn image_path(pid: u32) -> Option<String> {
    unsafe {
        let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
        let mut buf = [0u16; 1024];
        let mut len = buf.len() as u32;
        let ok = QueryFullProcessImageNameW(process, PROCESS_NAME_WIN32, PWSTR(buf.as_mut_ptr()), &mut len).is_ok();
        let _ = CloseHandle(process);
        ok.then(|| String::from_utf16_lossy(&buf[..len as usize]))
    }
}

/// Who the call window shows: Mac only so far, so a Windows note names speakers by voice alone.
pub fn call_glance() -> Option<(Option<String>, Vec<linflow_core::meeting::speakers::Tile>)> {
    None
}

/// The titles of every visible top-level window of the running apps whose executable is `exe`
/// ("ms-teams.exe"), front window first, for naming a meeting note after its call
/// (`meeting::title`). Any process may read another's window titles, so there is nothing to grant.
pub fn window_titles(exe: &str) -> Vec<String> {
    struct Found<'a> {
        exe: &'a str,
        titles: Vec<String>,
    }
    unsafe extern "system" fn each(window: HWND, found: LPARAM) -> BOOL {
        let found = &mut *(found.0 as *mut Found);
        let mut pid = 0u32;
        GetWindowThreadProcessId(window, Some(&mut pid));
        if pid != 0 && IsWindowVisible(window).as_bool() && image_path(pid).is_some_and(|p| p.rsplit('\\').next().is_some_and(|f| f.eq_ignore_ascii_case(found.exe))) {
            let mut buf = [0u16; 512];
            let len = GetWindowTextW(window, &mut buf);
            if len > 0 {
                found.titles.push(String::from_utf16_lossy(&buf[..len as usize]));
            }
        }
        BOOL(1)
    }
    let mut found = Found { exe, titles: vec![] };
    // EnumWindows walks top-level windows from the front back.
    let _ = unsafe { EnumWindows(Some(each), LPARAM(&mut found as *mut Found as isize)) };
    found.titles
}

/// The app that owns the window in front, which is the one a paste goes to.
pub fn frontmost_app() -> Option<App> {
    let window = unsafe { GetForegroundWindow() };
    if window.is_invalid() {
        return None;
    }
    let mut pid = 0u32;
    unsafe { GetWindowThreadProcessId(window, Some(&mut pid)) };
    if pid == 0 {
        return None;
    }
    let path = image_path(pid).unwrap_or_default();
    let file = path.rsplit('\\').next().unwrap_or("").to_string();
    let name = file.rsplit_once('.').map(|(stem, _)| stem.to_string()).unwrap_or_else(|| file.clone());
    Some(App { pid, id: file.to_lowercase(), name })
}

/// Whether a modifier is held right now, on either side: "shift", "control", "option" (Alt) or
/// "command" (the Windows key).
pub fn modifier_held(name: &str) -> bool {
    use windows::Win32::UI::Input::KeyboardAndMouse::GetAsyncKeyState;
    let keys: &[i32] = match name {
        "shift" => &[0x10],
        "control" => &[0x11],
        "option" | "alt" => &[0x12],
        "command" => &[0x5B, 0x5C],
        _ => return false,
    };
    keys.iter().any(|&vk| (unsafe { GetAsyncKeyState(vk) } as u16) & 0x8000 != 0)
}
