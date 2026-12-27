//! Desktop integrations. Linux (KDE/freedesktop) is the primary target; every module compiles on
//! other platforms and reports "unavailable" there unless it has a portable implementation.

#[cfg(target_os = "linux")]
#[path = "linux/audio.rs"]
pub mod audio;
#[cfg(desktop)]
#[cfg_attr(target_os = "linux", path = "linux/autostart.rs")]
pub mod autostart;
pub mod bluez;
pub mod capture;
pub mod desktop_entry;
#[cfg(desktop)]
#[cfg_attr(target_os = "linux", path = "linux/foreground.rs")]
pub mod foreground;
#[cfg(desktop)]
pub mod hotkeys;
pub mod icon_theme;
pub mod notifications;
pub mod pipewire_util;
pub mod screensaver;
#[cfg(target_os = "linux")]
#[path = "linux/idle.rs"]
mod idle;
#[cfg(desktop)]
#[cfg_attr(target_os = "linux", path = "linux/session.rs")]
pub mod session;
pub mod tray;
#[cfg(windows)]
mod tray_menu;
#[cfg(windows)]
pub mod win_audio;
#[cfg(windows)]
pub use win_audio as audio;
#[cfg(windows)]
pub mod win_notifications;

/// Seconds since the last key or movement of the mouse; 0 if the system does not tell.
pub fn idle_seconds() -> u64 {
    #[cfg(windows)]
    {
        use windows_sys::Win32::System::SystemInformation::GetTickCount;
        use windows_sys::Win32::UI::Input::KeyboardAndMouse::{GetLastInputInfo, LASTINPUTINFO};
        let mut info = LASTINPUTINFO { cbSize: size_of::<LASTINPUTINFO>() as u32, dwTime: 0 };
        if unsafe { GetLastInputInfo(&mut info) } != 0 {
            return unsafe { GetTickCount() }.wrapping_sub(info.dwTime) as u64 / 1000;
        }
        0
    }
    #[cfg(target_os = "linux")]
    {
        idle::seconds()
    }
    #[cfg(not(desktop))]
    0
}

/// Part of the disk of the system in use, 0 to 1.
pub fn disk_used() -> Option<f64> {
    #[cfg(windows)]
    {
        use windows_sys::Win32::Storage::FileSystem::GetDiskFreeSpaceExW;
        let drive = std::env::var("SystemDrive").unwrap_or("C:".into()) + "\\";
        let drive: Vec<u16> = drive.encode_utf16().chain([0]).collect();
        let (mut total, mut free) = (0u64, 0u64);
        let ok = unsafe { GetDiskFreeSpaceExW(drive.as_ptr(), std::ptr::null_mut(), &mut total, &mut free) } != 0;
        (ok && total > 0).then(|| 1.0 - free as f64 / total as f64)
    }
    #[cfg(target_os = "linux")]
    {
        let mut s: libc::statvfs = unsafe { std::mem::zeroed() };
        let ok = unsafe { libc::statvfs(c"/".as_ptr(), &mut s) } == 0;
        (ok && s.f_blocks > 0).then(|| 1.0 - s.f_bavail as f64 / s.f_blocks as f64)
    }
    #[cfg(not(any(windows, target_os = "linux")))]
    None
}

/// A console tool to run in the background: without its own window on Windows.
pub fn tool(name: &str) -> std::process::Command {
    #[allow(unused_mut)]
    let mut c = std::process::Command::new(name);
    #[cfg(windows)]
    std::os::windows::process::CommandExt::creation_flags(&mut c, 0x0800_0000); // CREATE_NO_WINDOW
    c
}
