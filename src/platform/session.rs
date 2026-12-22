//! Tells when Windows ends the session (shutdown, restart, sign-out) or sleeps.

use std::sync::OnceLock;
use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows_sys::Win32::System::Power::RegisterSuspendResumeNotification;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DEVICE_NOTIFY_WINDOW_HANDLE, DefWindowProcW, DispatchMessageW, ENDSESSION_CLOSEAPP, GetMessageW, MSG, PBT_APMRESUMEAUTOMATIC,
    PBT_APMSUSPEND, RegisterClassW, WM_ENDSESSION, WM_POWERBROADCAST, WNDCLASSW,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SessionEvent {
    End,
    Sleep,
    Wake,
}

type Handler = Box<dyn Fn(SessionEvent) + Send + Sync>;
static HANDLER: OnceLock<Handler> = OnceLock::new();

fn event(msg: u32, w: WPARAM, l: LPARAM) -> Option<SessionEvent> {
    match (msg, w as u32) {
        // an installer that only wants this program closed is no shutdown
        (WM_ENDSESSION, 1..) if l as u32 & ENDSESSION_CLOSEAPP == 0 => Some(SessionEvent::End),
        (WM_POWERBROADCAST, PBT_APMSUSPEND) => Some(SessionEvent::Sleep),
        (WM_POWERBROADCAST, PBT_APMRESUMEAUTOMATIC) => Some(SessionEvent::Wake),
        _ => None,
    }
}

unsafe extern "system" fn window(hwnd: HWND, msg: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    if let (Some(e), Some(on)) = (event(msg, w, l), HANDLER.get()) {
        on(e);
    }
    // SAFETY: the arguments Windows gave
    unsafe { DefWindowProcW(hwnd, msg, w, l) }
}

/// Windows waits for `on` to return: up to 5 s at the end of the session, 2 s before sleep.
pub fn spawn_watch(on: impl Fn(SessionEvent) + Send + Sync + 'static) {
    if HANDLER.set(Box::new(on)).is_err() {
        return;
    }
    std::thread::spawn(|| {
        let class: Vec<u16> = "MiniTooSession\0".encode_utf16().collect();
        // SAFETY: the class name outlives the window; a hidden top-level window, as message-only
        // ones get no broadcasts
        unsafe {
            let wc = WNDCLASSW { lpfnWndProc: Some(window), lpszClassName: class.as_ptr(), ..std::mem::zeroed() };
            RegisterClassW(&wc);
            let null = std::ptr::null_mut();
            let hwnd = CreateWindowExW(0, class.as_ptr(), class.as_ptr(), 0, 0, 0, 0, 0, null, null, null, std::ptr::null());
            if hwnd.is_null() {
                log::warn!("no window for session events");
                return;
            }
            // machines with modern standby tell only those who ask
            RegisterSuspendResumeNotification(hwnd, DEVICE_NOTIFY_WINDOW_HANDLE);
            let mut msg: MSG = std::mem::zeroed();
            while GetMessageW(&mut msg, null, 0, 0) > 0 {
                DispatchMessageW(&msg);
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tells_events_apart() {
        assert_eq!(event(WM_ENDSESSION, 1, 0), Some(SessionEvent::End));
        assert_eq!(event(WM_ENDSESSION, 0, 0), None, "cancelled");
        assert_eq!(event(WM_ENDSESSION, 1, ENDSESSION_CLOSEAPP as LPARAM), None);
        assert_eq!(event(WM_POWERBROADCAST, PBT_APMSUSPEND as WPARAM, 0), Some(SessionEvent::Sleep));
        assert_eq!(event(WM_POWERBROADCAST, PBT_APMRESUMEAUTOMATIC as WPARAM, 0), Some(SessionEvent::Wake));
    }
}
