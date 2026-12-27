//! Global keyboard shortcuts: `RegisterHotKey` on Windows, KGlobalAccel on Linux (KDE).

pub use imp::Hotkeys;

const MOD_ALT: u32 = 1;
const MOD_CONTROL: u32 = 2;
const MOD_SHIFT: u32 = 4;
const MOD_WIN: u32 = 8;

#[cfg(target_os = "linux")]
#[path = "linux/hotkeys.rs"]
mod imp;

/// `Ctrl+Alt+Shift+M` → (modifiers, virtual key), numbered as Windows does.
fn parse(text: &str) -> Option<(u32, u32)> {
    let mut mods = 0;
    let mut key = None;
    for part in text.split('+') {
        let part = part.trim().to_ascii_lowercase();
        match part.as_str() {
            "ctrl" | "control" => mods |= MOD_CONTROL,
            "alt" => mods |= MOD_ALT,
            "shift" => mods |= MOD_SHIFT,
            "win" | "meta" | "super" => mods |= MOD_WIN,
            _ if key.is_some() => return None,
            p => {
                key = Some(match p {
                    "space" => 0x20,
                    "pageup" => 0x21,
                    "pagedown" => 0x22,
                    "end" => 0x23,
                    "home" => 0x24,
                    "left" => 0x25,
                    "up" => 0x26,
                    "right" => 0x27,
                    "down" => 0x28,
                    "insert" => 0x2d,
                    "delete" => 0x2e,
                    _ if p.len() == 1 && p.as_bytes()[0].is_ascii_alphanumeric() => p.as_bytes()[0].to_ascii_uppercase() as u32,
                    _ => match p.strip_prefix('f')?.parse::<u32>() {
                        Ok(n @ 1..=24) => 0x6f + n,
                        _ => return None,
                    },
                })
            }
        }
    }
    // a letter alone would be taken away from every program
    let key = key?;
    (mods & !MOD_SHIFT != 0 || key >= 0x70).then_some((mods, key))
}

#[cfg(windows)]
mod imp {
    use super::parse;
    use windows_sys::Win32::System::Threading::GetCurrentThreadId;
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::RegisterHotKey;
    use windows_sys::Win32::UI::WindowsAndMessaging::{GetMessageW, MSG, PostThreadMessageW, WM_HOTKEY, WM_QUIT};

    /// Shortcuts in force until dropped.
    pub struct Hotkeys {
        thread: u32,
        handle: Option<std::thread::JoinHandle<()>>,
    }

    impl Hotkeys {
        /// `pressed` gets the position in `keys`. Also tells which of them do not work: malformed, or
        /// taken by another program. An empty one is just off.
        pub fn start(keys: &[String], pressed: impl Fn(usize) + Send + 'static) -> (Hotkeys, Vec<bool>) {
            let parsed: Vec<_> = keys.iter().map(|k| (k.trim().is_empty(), parse(k))).collect();
            let (tx, rx) = std::sync::mpsc::channel();
            // shortcuts belong to the thread that registers them and end with it
            let handle = std::thread::spawn(move || {
                // SAFETY: no window; the message is a local
                unsafe {
                    let failed = parsed.iter().enumerate().map(|(i, (empty, k))| !empty && !k.is_some_and(|(m, vk)| RegisterHotKey(std::ptr::null_mut(), i as i32, m, vk) != 0)).collect();
                    let _ = tx.send((GetCurrentThreadId(), failed));
                    let mut msg: MSG = std::mem::zeroed();
                    while GetMessageW(&mut msg, std::ptr::null_mut(), 0, 0) > 0 {
                        if msg.message == WM_HOTKEY {
                            pressed(msg.wParam);
                        }
                    }
                }
            });
            let (thread, failed) = rx.recv().unwrap_or_else(|_| (0, vec![true; keys.len()]));
            (Hotkeys { thread, handle: Some(handle) }, failed)
        }
    }

    impl Drop for Hotkeys {
        fn drop(&mut self) {
            // SAFETY: the thread runs until it gets this message
            unsafe { PostThreadMessageW(self.thread, WM_QUIT, 0, 0) };
            if let Some(h) = self.handle.take() {
                let _ = h.join();
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_shortcuts() {
        assert_eq!(parse("Ctrl+Alt+Shift+M"), Some((MOD_CONTROL | MOD_ALT | MOD_SHIFT, 'M' as u32)));
        assert_eq!(parse(" win + up "), Some((MOD_WIN, 0x26)));
        assert_eq!(parse("F13"), Some((0, 0x7c)));
        for bad in ["", "M", "Shift+M", "Ctrl", "Ctrl+A+B", "Ctrl+F25", "Ctrl+ñ", "Ctrl+"] {
            assert_eq!(parse(bad), None, "{bad}");
        }
    }
}
