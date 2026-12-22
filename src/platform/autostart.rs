//! Start with Windows: the per-user `Run` key, hidden to the tray.

use windows_sys::Win32::Foundation::{ERROR_FILE_NOT_FOUND, ERROR_SUCCESS};
use windows_sys::Win32::System::Registry::{HKEY_CURRENT_USER, REG_SZ, RRF_RT_REG_SZ, RegDeleteKeyValueW, RegGetValueW, RegSetKeyValueW};

const KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
const NAME: &str = "MiniToo Studio";

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain([0]).collect()
}

/// Whether the entry exists.
// ponytail: an entry switched off in Task Manager still counts as on (it is kept in the
// undocumented StartupApproved key)
pub fn enabled() -> bool {
    let (key, name) = (wide(KEY), wide(NAME));
    // SAFETY: null-terminated strings; no data is asked for
    unsafe { RegGetValueW(HKEY_CURRENT_USER, key.as_ptr(), name.as_ptr(), RRF_RT_REG_SZ, std::ptr::null_mut(), std::ptr::null_mut(), std::ptr::null_mut()) == ERROR_SUCCESS }
}

pub fn set(on: bool) -> std::io::Result<()> {
    let (key, name) = (wide(KEY), wide(NAME));
    let code = if on {
        let value = wide(&format!("\"{}\" --hidden", std::env::current_exe()?.display()));
        // SAFETY: null-terminated strings; the size is in bytes and includes the terminator
        unsafe { RegSetKeyValueW(HKEY_CURRENT_USER, key.as_ptr(), name.as_ptr(), REG_SZ, value.as_ptr().cast(), (value.len() * 2) as u32) }
    } else {
        // SAFETY: null-terminated strings
        match unsafe { RegDeleteKeyValueW(HKEY_CURRENT_USER, key.as_ptr(), name.as_ptr()) } {
            ERROR_FILE_NOT_FOUND => ERROR_SUCCESS,
            c => c,
        }
    };
    if code == ERROR_SUCCESS { Ok(()) } else { Err(std::io::Error::from_raw_os_error(code as i32)) }
}
