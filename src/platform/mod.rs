//! Desktop integrations. Linux (KDE/freedesktop) is the primary target; every module compiles on
//! other platforms and reports "unavailable" there unless it has a portable implementation.

#[cfg(windows)]
pub mod autostart;
pub mod bluez;
pub mod capture;
pub mod desktop_entry;
#[cfg(windows)]
pub mod foreground;
#[cfg(windows)]
pub mod hotkeys;
pub mod icon_theme;
pub mod notifications;
pub mod pipewire_util;
pub mod screensaver;
#[cfg(windows)]
pub mod session;
pub mod tray;
#[cfg(windows)]
mod tray_menu;
#[cfg(windows)]
pub mod win_audio;
#[cfg(windows)]
pub mod win_notifications;

/// Seconds since the last key or movement of the mouse.
// ponytail: always 0 outside Windows; Linux needs the idle time of its screensaver service
pub fn idle_seconds() -> u64 {
    #[cfg(windows)]
    {
        use windows_sys::Win32::System::SystemInformation::GetTickCount;
        use windows_sys::Win32::UI::Input::KeyboardAndMouse::{GetLastInputInfo, LASTINPUTINFO};
        let mut info = LASTINPUTINFO { cbSize: size_of::<LASTINPUTINFO>() as u32, dwTime: 0 };
        if unsafe { GetLastInputInfo(&mut info) } != 0 {
            return unsafe { GetTickCount() }.wrapping_sub(info.dwTime) as u64 / 1000;
        }
    }
    0
}

/// A console tool to run in the background: without its own window on Windows.
pub fn tool(name: &str) -> std::process::Command {
    #[allow(unused_mut)]
    let mut c = std::process::Command::new(name);
    #[cfg(windows)]
    std::os::windows::process::CommandExt::creation_flags(&mut c, 0x0800_0000); // CREATE_NO_WINDOW
    c
}
