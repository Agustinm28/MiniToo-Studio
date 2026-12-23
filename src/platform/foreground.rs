//! Which program the user is working in, and which ones have a window (Windows). Programs are
//! named by their file in lower case, without `.exe`.

use windows_sys::Win32::Foundation::{CloseHandle, HWND, INVALID_HANDLE_VALUE, LPARAM};
use windows_sys::Win32::System::Diagnostics::ToolHelp::{CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW, TH32CS_SNAPPROCESS};
use windows_sys::Win32::System::Threading::{OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW};
use windows_sys::Win32::UI::WindowsAndMessaging::{EnumWindows, GetForegroundWindow, GetWindowThreadProcessId, InternalGetWindowText, IsIconic, IsWindowVisible};
use windows_sys::core::BOOL;

/// `None` while nothing is in front, for example during a switch.
// ponytail: Store apps in a system frame all count as `applicationframehost`; look at the child
// window's process if someone needs a rule for one
pub fn current() -> Option<String> {
    // SAFETY: no arguments
    program(unsafe { GetForegroundWindow() })
}

/// (program, minimized) of every window with a title.
fn windows() -> Vec<(String, bool)> {
    unsafe extern "system" fn add(w: HWND, list: LPARAM) -> BOOL {
        let mut title = [0u16; 2];
        // SAFETY: `list` is the vector below, alive during the call
        unsafe {
            if IsWindowVisible(w) != 0
                // GetWindowTextLengthW would wait for our own window's thread
                && InternalGetWindowText(w, title.as_mut_ptr(), title.len() as i32) > 0
                && let Some(p) = program(w)
            {
                (*(list as *mut Vec<(String, bool)>)).push((p, IsIconic(w) != 0));
            }
        }
        1
    }
    let mut list: Vec<(String, bool)> = Vec::new();
    // SAFETY: the callback matches and runs before this returns
    unsafe { EnumWindows(Some(add), (&raw mut list) as LPARAM) };
    list
}

pub fn with_windows() -> Vec<String> {
    let mut list: Vec<String> = windows().into_iter().map(|(p, _)| p).collect();
    list.sort();
    list.dedup();
    list
}

/// Whether a window of the program is not minimized.
pub fn has_open_window(name: &str) -> bool {
    windows().iter().any(|(p, minimized)| p == name && !minimized)
}

pub fn is_running(name: &str) -> bool {
    // SAFETY: the snapshot is closed once; the entry has its size set
    unsafe {
        let snapshot = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
        if snapshot == INVALID_HANDLE_VALUE {
            return true; // cannot tell: change nothing
        }
        let mut e: PROCESSENTRY32W = std::mem::zeroed();
        e.dwSize = size_of::<PROCESSENTRY32W>() as u32;
        let mut more = Process32FirstW(snapshot, &mut e);
        let mut found = false;
        while more != 0 && !found {
            let len = e.szExeFile.iter().position(|c| *c == 0).unwrap_or(e.szExeFile.len());
            found = short_name(&String::from_utf16_lossy(&e.szExeFile[..len])).as_deref() == Some(name);
            more = Process32NextW(snapshot, &mut e);
        }
        CloseHandle(snapshot);
        found
    }
}

/// Programs playing something: those with an open sound stream, except the ones that tell
/// Windows they are paused. Blocking calls.
pub fn playing() -> Vec<String> {
    let (on, paused) = crate::live::smtc::players();
    let mut list: Vec<String> = super::win_audio::sounding().into_iter().filter_map(program_of).filter(|p| !paused.contains(p)).chain(on).collect();
    list.sort();
    list.dedup();
    list
}

/// `C:\Games\Game.exe` → `game`.
fn short_name(path: &str) -> Option<String> {
    let name = path.rsplit('\\').next()?.to_lowercase();
    let name = name.strip_suffix(".exe").unwrap_or(&name);
    (!name.is_empty()).then(|| name.to_string())
}

fn program(w: HWND) -> Option<String> {
    let mut pid = 0;
    // SAFETY: a handle that is gone leaves the id at 0
    unsafe { GetWindowThreadProcessId(w, &mut pid) };
    program_of(pid)
}

fn program_of(pid: u32) -> Option<String> {
    let mut path = [0u16; 1024];
    let mut len = path.len() as u32;
    // SAFETY: the handle is closed once; the buffer and its length match
    let ok = unsafe {
        let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if process.is_null() {
            return None;
        }
        let ok = QueryFullProcessImageNameW(process, 0, path.as_mut_ptr(), &mut len);
        CloseHandle(process);
        ok != 0
    };
    short_name(&String::from_utf16_lossy(&path[..if ok { len as usize } else { 0 }]))
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows_sys::Win32::UI::WindowsAndMessaging::{CreateWindowExW, DestroyWindow, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_POPUP, WS_VISIBLE};

    /// Closing the app hung for ever: the listing waited for our own window, whose thread was
    /// already waiting for the listing.
    #[test]
    fn a_busy_window_of_our_own_does_not_block_the_listing() {
        let (class, title) = (windows_sys::core::w!("STATIC"), windows_sys::core::w!("busy"));
        // SAFETY: a system class; the window is destroyed below by this same thread
        let w = unsafe {
            CreateWindowExW(WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW, class, title, WS_POPUP | WS_VISIBLE, -5000, -5000, 10, 10, std::ptr::null_mut(), std::ptr::null_mut(), std::ptr::null_mut(), std::ptr::null())
        };
        assert!(!w.is_null());
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || tx.send(with_windows()));
        let list = rx.recv_timeout(std::time::Duration::from_secs(5)); // no messages handled meanwhile
        // SAFETY: created above
        unsafe { DestroyWindow(w) };
        let own = program_of_this_test();
        assert!(list.expect("the listing is stuck").contains(&own));
    }

    fn program_of_this_test() -> String {
        std::env::current_exe().unwrap().file_stem().unwrap().to_string_lossy().to_lowercase()
    }
}
