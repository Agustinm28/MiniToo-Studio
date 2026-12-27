//! Tray icon (§16.13). Linux: StatusNotifierItem via `ksni` (KDE Plasma and other SNI hosts).
//! Windows: the `tray-icon` crate on a thread of its own. Elsewhere: none.

use crate::api::TrayIcon;
use crate::canvas::Canvas;
use crate::color::Color;
use std::sync::Arc;

#[derive(Clone, Debug, PartialEq)]
pub struct TrayState {
    pub icon: TrayIcon,
    /// colour of the little screen in the icon
    pub screen: Color,
    /// «MiniToo Studio\nКолонка: …\nРежим: …\nClaude: …»
    pub tooltip: String,
    pub claude_mode: bool,
    pub streaming: bool,
    pub menu: TrayMenu,
}

/// The quick controls in the menu.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct TrayMenu {
    pub theme: crate::api::Theme,
    pub connected: bool,
    pub screen_on: bool,
    /// ids and titles
    pub modes: Vec<(&'static str, &'static str)>,
    /// the one on the device
    pub mode: Option<&'static str>,
    pub sound: crate::api::SoundLinks,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TrayAction {
    ShowWindow,
    ToggleClaude,
    StopStream,
    ToggleScreen,
    ShowMode(&'static str),
    /// the sound of the computer over USB, or else Bluetooth
    Sound(bool),
    Quit,
}

/// Sizes rendered for the tray; the host picks the closest one.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
const ICON_SIZES: [u32; 5] = [16, 22, 32, 48, 64];

/// The MiniToo: a beige monitor on its keyboard. `#` is the screen, `o` the outline.
const RETRO: [&[u8; 16]; 16] = [
    b"................",
    b"..oooooooooooo..",
    b".obbbbbbbbbbbbo.",
    b".obkkkkkkkkkkbo.",
    b".obk########kbo.",
    b".obk#k######kbo.",
    b".obk##k#####kbo.",
    b".obk#k#kkk##kbo.",
    b".obk########kbo.",
    b".obkkkkkkkkkkbo.",
    b".osssssssssssso.",
    b"oooooooooooooooo",
    b"obsbsbsbsbsbrrbo",
    b"obbsbsbsbsbbrrbo",
    b"osssssssssssssso",
    b".oooooooooooooo.",
];

/// The icon the user chose, with its screen in `screen` colour.
pub fn icon_rgba(icon: TrayIcon, screen: Color, size: u32) -> image::RgbaImage {
    match icon {
        TrayIcon::Retro => retro_rgba(screen, size),
        TrayIcon::Classic => classic_rgba(screen, size),
    }
}

/// Whole pixels only, centred in what is left.
fn retro_rgba(screen: Color, size: u32) -> image::RgbaImage {
    let zoom = (size / 16).max(1);
    let margin = size.saturating_sub(16 * zoom) / 2;
    image::RgbaImage::from_fn(size.max(1), size.max(1), |x, y| {
        let at = |v: u32| v.checked_sub(margin).map(|v| (v / zoom) as usize);
        let cell = at(y).and_then(|y| RETRO.get(y)).zip(at(x)).and_then(|(row, x)| row.get(x));
        let c = match cell {
            Some(b'o') => Color::hex(0x4a4038),
            Some(b'b') => Color::hex(0xefe6d6),
            Some(b's') => Color::hex(0xbfb19a),
            Some(b'k') => Color::hex(0x26242a),
            Some(b'r') => Color::hex(0xe04a35),
            Some(b'#') => screen,
            _ => return image::Rgba([0; 4]),
        };
        image::Rgba([c.r, c.g, c.b, 255])
    })
}

/// The classic icon: dark rounded body `#2b2b33`, a "screen" in `screen` colour, two pixel eyes.
/// Straight RGBA on a transparent background.
fn classic_rgba(screen: Color, size: u32) -> image::RgbaImage {
    let size = size.max(1);
    let s = size as f32;
    let mut c = Canvas::new(size, size);
    let m = s * 0.06;
    let (bx, by, bw, bh) = (m, s * 0.14, s - 2.0 * m, s * 0.72);
    c.fill_round_rect(bx, by, bw, bh, s * 0.14, Color::hex(0x2b2b33));
    let inset = s * 0.1;
    let (sx, sy, sw, sh) = (bx + inset, by + inset, bw - 2.0 * inset, bh - 2.0 * inset);
    c.fill_round_rect(sx, sy, sw, sh, s * 0.05, screen.with_alpha(255));
    // eyes snapped to whole pixels so they stay crisp at 16–22 px
    let e = (s * 0.09).max(1.0);
    let (cx, cy) = (sx + sw / 2.0, sy + sh / 2.0);
    let (ew, eh) = (e.round().max(1.0), (e * 1.6).round().max(1.0));
    let ey = (cy - e).round();
    c.aa = false;
    for ex in [cx - s * 0.17, cx + s * 0.08] {
        c.fill_rect(ex.round(), ey, ew, eh, Color::hex(0x1a1412));
    }
    c.to_image()
}

/// First line → title, the rest → description.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
fn split_tooltip(tooltip: &str) -> (String, String) {
    match tooltip.split_once('\n') {
        Some((title, rest)) => (title.to_string(), rest.to_string()),
        None => (tooltip.to_string(), String::new()),
    }
}

/// RGBA → ARGB32 in network byte order, as StatusNotifierItem wants it.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
fn argb32(img: &image::RgbaImage) -> Vec<u8> {
    img.as_raw().as_chunks::<4>().0.iter().flat_map(|&[r, g, b, a]| [a, r, g, b]).collect()
}

#[cfg(target_os = "linux")]
mod imp {
    use super::*;
    use ksni::menu::{CheckmarkItem, MenuItem, StandardItem, SubMenu};
    use ksni::TrayMethods;
    use tokio::sync::watch;

    struct Sni {
        state: TrayState,
        icons: Vec<ksni::Icon>,
        on: Arc<dyn Fn(TrayAction) + Send + Sync>,
    }

    fn icons(icon: TrayIcon, screen: Color) -> Vec<ksni::Icon> {
        ICON_SIZES
            .iter()
            .map(|&s| ksni::Icon { width: s as i32, height: s as i32, data: argb32(&icon_rgba(icon, screen, s)) })
            .collect()
    }

    impl Sni {
        fn set(&mut self, state: TrayState) {
            if (state.icon, state.screen) != (self.state.icon, self.state.screen) {
                self.icons = icons(state.icon, state.screen);
            }
            self.state = state;
        }
    }

    impl ksni::Tray for Sni {
        fn id(&self) -> String {
            "minitoo-studio".into()
        }

        fn title(&self) -> String {
            "MiniToo Studio".into()
        }

        fn category(&self) -> ksni::Category {
            ksni::Category::Hardware
        }

        fn icon_pixmap(&self) -> Vec<ksni::Icon> {
            self.icons.clone()
        }

        fn tool_tip(&self) -> ksni::ToolTip {
            let (title, description) = split_tooltip(&self.state.tooltip);
            ksni::ToolTip { title, description, ..Default::default() }
        }

        fn activate(&mut self, _x: i32, _y: i32) {
            (self.on)(TrayAction::ShowWindow);
        }

        fn menu(&self) -> Vec<MenuItem<Self>> {
            let item = |label: &str, icon: &str, enabled: bool, action: TrayAction| -> MenuItem<Self> {
                StandardItem {
                    label: label.into(),
                    icon_name: icon.into(),
                    enabled,
                    activate: Box::new(move |t: &mut Self| (t.on)(action)),
                    ..Default::default()
                }
                .into()
            };
            let check = |label: &str, checked: bool, enabled: bool, action: TrayAction| -> MenuItem<Self> {
                CheckmarkItem { label: label.into(), checked, enabled, activate: Box::new(move |t: &mut Self| (t.on)(action)), ..Default::default() }.into()
            };
            let m = &self.state.menu;
            let modes = m.modes.iter().map(|(id, title)| check(title, m.mode == Some(*id), true, TrayAction::ShowMode(id))).collect();
            let sound = vec![
                check("USB", m.sound.on_usb, m.sound.usb, TrayAction::Sound(true)),
                check("Bluetooth", m.sound.on_bluetooth, m.sound.bluetooth, TrayAction::Sound(false)),
            ];
            vec![
                item(tr!("tray.show"), "window", true, TrayAction::ShowWindow),
                MenuItem::Separator,
                SubMenu { label: tr!("tray.modes").into(), icon_name: "view-grid".into(), submenu: modes, ..Default::default() }.into(),
                SubMenu { label: tr!("tray.sound").into(), icon_name: "audio-volume-high".into(), enabled: m.sound.usb || m.sound.bluetooth, submenu: sound, ..Default::default() }.into(),
                check(tr!("tray.screen"), m.screen_on, m.connected, TrayAction::ToggleScreen),
                CheckmarkItem {
                    label: tr!("tray.claude_mode").into(),
                    checked: self.state.claude_mode,
                    icon_data: include_bytes!("../../assets/claude.png").to_vec(),
                    activate: Box::new(|t: &mut Self| (t.on)(TrayAction::ToggleClaude)),
                    ..Default::default()
                }
                .into(),
                item(tr!("tray.stop_stream"), "media-playback-stop", self.state.streaming, TrayAction::StopStream),
                MenuItem::Separator,
                item(tr!("tray.quit"), "application-exit", true, TrayAction::Quit),
            ]
        }
    }

    pub struct Tray {
        tx: watch::Sender<TrayState>,
    }

    impl Tray {
        pub fn spawn(rt: &tokio::runtime::Handle, initial: TrayState, on: Arc<dyn Fn(TrayAction) + Send + Sync>) -> Option<Tray> {
            let (tx, mut rx) = watch::channel(initial.clone());
            let tray = Sni { icons: icons(initial.icon, initial.screen), state: initial, on };
            // Registration finishes in the background. Waiting for it here would block the runtime
            // worker the controller runs on, so the spawned task could not start before the wait
            // timed out; the dropped sender then shut the freshly registered item down.
            rt.spawn(async move {
                let handle = match tray.spawn().await {
                    Ok(h) => h,
                    Err(e) => {
                        log::info!("{}", tr!("tray.unavailable", error = e));
                        return;
                    }
                };
                while rx.changed().await.is_ok() {
                    let state = rx.borrow_and_update().clone();
                    if handle.update(|t| t.set(state)).await.is_none() {
                        return;
                    }
                }
                handle.shutdown().await;
            });
            Some(Tray { tx })
        }

        pub fn update(&self, state: TrayState) {
            self.tx.send_if_modified(|cur| {
                let changed = *cur != state;
                *cur = state;
                changed
            });
        }
    }
}

/// The icon belongs to the thread that made it, and only a message loop there brings its clicks
/// and shows its menu.
#[cfg(windows)]
mod imp {
    use super::*;
    use std::sync::mpsc;
    use tray_icon::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
    use crate::platform::tray_menu;
    use windows_sys::Win32::System::Threading::GetCurrentThreadId;
    use windows_sys::Win32::UI::HiDpi::{DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, SetThreadDpiAwarenessContext};
    use windows_sys::Win32::UI::WindowsAndMessaging::{DispatchMessageW, GetMessageW, MSG, PostThreadMessageW, TranslateMessage, WM_APP, WM_NULL, WM_QUIT};

    fn icon(state: &TrayState) -> Option<tray_icon::Icon> {
        let img = icon_rgba(state.icon, state.screen, 32);
        tray_icon::Icon::from_rgba(img.into_raw(), 32, 32).ok()
    }

    pub(super) fn action(id: &str, modes: &[(&'static str, &'static str)]) -> Option<TrayAction> {
        Some(match id {
            "show" => TrayAction::ShowWindow,
            "screen" => TrayAction::ToggleScreen,
            "claude" => TrayAction::ToggleClaude,
            "stop" => TrayAction::StopStream,
            "usb" => TrayAction::Sound(true),
            "bluetooth" => TrayAction::Sound(false),
            "quit" => TrayAction::Quit,
            _ => TrayAction::ShowMode(modes.iter().find(|m| id.strip_prefix("mode:") == Some(m.0))?.0),
        })
    }

    pub struct Tray {
        tx: mpsc::Sender<TrayState>,
        thread: u32,
        handle: Option<std::thread::JoinHandle<()>>,
    }

    /// The icon was right-clicked.
    const OPEN_MENU: u32 = WM_APP;

    fn run(mut state: TrayState, on: Arc<dyn Fn(TrayAction) + Send + Sync>, rx: mpsc::Receiver<TrayState>) {
        let mut builder = TrayIconBuilder::new().with_tooltip(&state.tooltip);
        if let Some(i) = icon(&state) {
            builder = builder.with_icon(i);
        }
        let tray = match builder.build() {
            Ok(t) => t,
            Err(e) => {
                log::info!("{}", tr!("tray.unavailable", error = e));
                return;
            }
        };
        let on_click = on.clone();
        TrayIconEvent::set_event_handler(Some(move |e: TrayIconEvent| match e {
            TrayIconEvent::Click { button: MouseButton::Left, button_state: MouseButtonState::Up, .. } => on_click(TrayAction::ShowWindow),
            TrayIconEvent::Click { button: MouseButton::Right, button_state: MouseButtonState::Up, .. } => {
                // SAFETY: the event comes on the thread of the icon
                unsafe { PostThreadMessageW(GetCurrentThreadId(), OPEN_MENU, 0, 0) };
            }
            _ => {}
        }));
        let owner = tray_menu::window();
        // SAFETY: the message is a local
        unsafe {
            let mut msg: MSG = std::mem::zeroed();
            while GetMessageW(&mut msg, std::ptr::null_mut(), 0, 0) > 0 {
                if msg.hwnd.is_null() && msg.message == OPEN_MENU {
                    if let Some(a) = tray_menu::show(owner, &state).and_then(|id| action(&id, &state.menu.modes)) {
                        on(a);
                    }
                }
                TranslateMessage(&msg);
                DispatchMessageW(&msg);
                let Some(new) = rx.try_iter().last() else { continue };
                if (new.icon, new.screen) != (state.icon, state.screen) {
                    let _ = tray.set_icon(icon(&new));
                }
                if new.tooltip != state.tooltip {
                    let _ = tray.set_tooltip(Some(&new.tooltip));
                }
                state = new;
            }
        }
    }

    impl Tray {
        pub fn spawn(_rt: &tokio::runtime::Handle, initial: TrayState, on: Arc<dyn Fn(TrayAction) + Send + Sync>) -> Option<Tray> {
            let (tx, rx) = mpsc::channel();
            let (id_tx, id_rx) = mpsc::channel();
            let handle = std::thread::spawn(move || {
                // SAFETY: no arguments
                let _ = id_tx.send(unsafe {
                    SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
                    GetCurrentThreadId()
                });
                run(initial, on, rx);
            });
            Some(Tray { tx, thread: id_rx.recv().ok()?, handle: Some(handle) })
        }

        pub fn update(&self, state: TrayState) {
            if self.tx.send(state).is_ok() {
                // SAFETY: only wakes the thread
                unsafe { PostThreadMessageW(self.thread, WM_NULL, 0, 0) };
            }
        }
    }

    impl Drop for Tray {
        fn drop(&mut self) {
            // SAFETY: ends the loop; the icon goes with its thread
            unsafe { PostThreadMessageW(self.thread, WM_QUIT, 0, 0) };
            if let Some(h) = self.handle.take() {
                let _ = h.join();
            }
        }
    }
}

#[cfg(not(any(target_os = "linux", windows)))]
mod imp {
    use super::*;

    pub struct Tray {}

    impl Tray {
        pub fn spawn(_rt: &tokio::runtime::Handle, _initial: TrayState, _on: Arc<dyn Fn(TrayAction) + Send + Sync>) -> Option<Tray> {
            None // ponytail: macOS wants the icon on the main thread, which the window owns
        }

        pub fn update(&self, _state: TrayState) {}
    }
}

pub use imp::Tray;

#[cfg(test)]
mod tests {
    use super::*;

    fn px(img: &image::RgbaImage, x: u32, y: u32) -> [u8; 4] {
        img.get_pixel(x, y).0
    }

    /// Draws the icon of the Windows executable again, after a change of the retro one.
    #[test]
    #[ignore]
    fn writes_the_icon_of_the_exe() {
        use image::codecs::ico::{IcoEncoder, IcoFrame};
        let frames: Vec<_> = [16, 32, 48, 64, 256]
            .iter()
            .map(|&s| IcoFrame::as_png(&icon_rgba(TrayIcon::Retro, Color::hex(0xd97757), s), s, s, image::ExtendedColorType::Rgba8).unwrap())
            .collect();
        IcoEncoder::new(std::fs::File::create("assets/minitoo-studio.ico").unwrap()).encode_images(&frames).unwrap();
    }

    #[test]
    fn icon_layout() {
        let screen = Color::hex(0xd97757);
        for size in [16, 22, 32, 48, 64, 128] {
            let img = classic_rgba(screen, size);
            assert_eq!(img.dimensions(), (size, size));
            // transparent corners and top band
            assert_eq!(px(&img, 0, 0)[3], 0, "size {size}");
            assert_eq!(px(&img, size / 2, 0)[3], 0, "size {size}");
            // body between the outer edge and the screen (16 px has no fully covered band)
            let body_pixels = img.pixels().filter(|p| p.0 == [0x2b, 0x2b, 0x33, 255]).count();
            assert!(body_pixels >= size as usize, "size {size}");
            if size >= 32 {
                assert_eq!(px(&img, size / 2, (size as f32 * 0.19) as u32), [0x2b, 0x2b, 0x33, 255], "size {size}");
            }
            // screen colour near the screen's bottom-left
            let s = px(&img, (size as f32 * 0.25) as u32, (size as f32 * 0.70) as u32);
            assert_eq!(s, [0xd9, 0x77, 0x57, 255], "size {size}");
            // two dark eyes on the screen's middle row
            let dark = (0..size).filter(|&x| px(&img, x, size / 2) == [0x1a, 0x14, 0x12, 255]).count();
            assert!(dark >= 2, "size {size}");
        }
    }

    #[cfg(windows)]
    #[test]
    fn menu_ids_find_their_action() {
        let modes = [("clock", "Clock")];
        assert_eq!(imp::action("quit", &modes), Some(TrayAction::Quit));
        assert_eq!(imp::action("mode:clock", &modes), Some(TrayAction::ShowMode("clock")));
        assert_eq!(imp::action("mode:gone", &modes), None);
    }

    #[test]
    fn icon_follows_colour() {
        for icon in [TrayIcon::Retro, TrayIcon::Classic] {
            let a = icon_rgba(icon, Color::hex(0xe04030), 32);
            let b = icon_rgba(icon, Color::hex(0x5070b0), 32);
            assert_ne!(a, b);
            assert_eq!(px(&a, 9, 17), [0xe0, 0x40, 0x30, 255], "{icon:?}");
        }
    }

    #[test]
    fn retro_icon_keeps_its_pixels() {
        for size in [0, 8, 16, 22, 32, 48, 64] {
            let img = icon_rgba(TrayIcon::Retro, Color::hex(0xd97757), size);
            assert_eq!(img.width(), size.max(1));
            assert_eq!(px(&img, 0, 0)[3], 0, "size {size}");
            if size >= 16 {
                let red = img.pixels().filter(|p| p.0 == [0xe0, 0x4a, 0x35, 255]).count() as u32;
                assert_eq!(red, 4 * (size / 16).pow(2), "size {size}");
            }
        }
    }

    #[test]
    fn argb_and_tooltip() {
        let img = image::RgbaImage::from_pixel(1, 1, image::Rgba([1, 2, 3, 4]));
        assert_eq!(argb32(&img), vec![4, 1, 2, 3]);
        assert_eq!(
            split_tooltip("MiniToo Studio\nКолонка: подключена\nРежим: часы"),
            ("MiniToo Studio".to_string(), "Колонка: подключена\nРежим: часы".to_string())
        );
        assert_eq!(split_tooltip("x"), ("x".to_string(), String::new()));
    }
}
