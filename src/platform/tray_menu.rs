//! The menu of the tray icon in the look of the app (Windows): a native menu, so keys, submenus
//! and screen readers work as anywhere, with rows drawn here.

use super::tray::TrayState;
use crate::canvas::{Align, Canvas, r};
use crate::color::Color;
use crate::fonts::FontSpec;
use crate::ui::theme::Palette;
use egui::Color32;
use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, WPARAM};
use windows_sys::Win32::Graphics::Gdi::{
    BITMAPINFO, BITMAPINFOHEADER, CreateSolidBrush, DIB_RGB_COLORS, DeleteObject, ExcludeClipRect, HBRUSH, MONITOR_DEFAULTTONEAREST, MonitorFromPoint,
    SetDIBitsToDevice,
};
use windows_sys::Win32::UI::Controls::{DRAWITEMSTRUCT, MEASUREITEMSTRUCT, ODS_SELECTED};
use windows_sys::Win32::UI::HiDpi::GetDpiForMonitor;
use windows_sys::Win32::UI::WindowsAndMessaging::*;

#[derive(Clone, Copy, Default, PartialEq)]
enum Kind {
    #[default]
    Plain,
    On,
    Off,
    Submenu,
    Line,
}

/// One row. Windows keeps a pointer to it, and screen readers read the first three fields
/// (`MSAAMENUINFO`).
#[repr(C)]
struct Row {
    signature: u32,
    len: u32,
    wide: *const u16,
    text16: Vec<u16>,
    text: String,
    id: String,
    icon: &'static str,
    kind: Kind,
    enabled: bool,
    scale: f32,
    palette: Palette,
}

fn color(c: Color32) -> Color {
    let [r, g, b, a] = c.to_srgba_unmultiplied();
    Color::rgba(r, g, b, a)
}

impl Row {
    fn new(id: &str, text: &str, icon: &'static str, kind: Kind, enabled: bool, scale: f32, palette: Palette) -> Box<Row> {
        let text16: Vec<u16> = text.encode_utf16().chain([0]).collect();
        Box::new(Row {
            signature: 0xAA0D_F00D,
            len: text16.len() as u32 - 1,
            wide: text16.as_ptr(),
            text16,
            text: text.into(),
            id: id.into(),
            icon,
            kind,
            enabled,
            scale,
            palette,
        })
    }

    fn font(&self) -> FontSpec {
        let size = 13.0 * self.scale;
        if self.kind == Kind::On { FontSpec::bold(size) } else { FontSpec::sans(size) }
    }

    fn size(&self) -> (u32, u32) {
        if self.kind == Kind::Line {
            return (1, (9.0 * self.scale) as u32);
        }
        // as wide in bold, so that a check does not change the menu
        let text = Canvas::text_width(&self.text, FontSpec::bold(13.0 * self.scale));
        ((text + 74.0 * self.scale).ceil() as u32, (34.0 * self.scale) as u32)
    }

    fn draw(&self, w: u32, h: u32, hovered: bool) -> Canvas {
        let (p, s) = (&self.palette, self.scale);
        let (fw, fh) = (w as f32, h as f32);
        let mut c = Canvas::new(w, h);
        c.fill(color(p.shell));
        if self.kind == Kind::Line {
            c.fill_rect(12.0 * s, (fh / 2.0).floor(), fw - 24.0 * s, s.round().max(1.0), color(p.well_line));
            return c;
        }
        let hovered = hovered && self.enabled;
        if hovered || self.kind == Kind::On {
            let fill = if hovered { p.selection } else { p.hover };
            c.fill_round_rect(4.0 * s, s, fw - 8.0 * s, fh - 2.0 * s, 7.0 * s, color(fill));
        }
        if self.kind == Kind::On {
            c.fill_round_rect(4.0 * s, 8.0 * s, 3.0 * s, fh - 16.0 * s, s, color(p.accent));
        }
        let ink = match (self.enabled, hovered || self.kind == Kind::On) {
            (false, _) => p.text_disabled,
            (true, true) => p.accent_text,
            (true, false) => p.text,
        };
        let zoom = s.round().max(1.0) as i32;
        let top = (h as i32 - 12 * zoom) / 2;
        c.icon(self.icon, (15.0 * s) as i32, top, zoom, color(ink), None);
        c.text(r(37.0 * s, 0.0, fw - 60.0 * s, fh), Align::LEFT, &self.text, self.font(), color(ink));
        let right = fw - 16.0 * s;
        match self.kind {
            Kind::On => {
                c.icon("check", right as i32 - 12 * zoom, top, zoom, color(p.accent), None);
            }
            Kind::Submenu => {
                let (d, y) = (4.0 * s, fh / 2.0);
                c.fill_polygon(&[(right - d, y - d), (right, y), (right - d, y + d)], color(ink));
            }
            _ => {}
        }
        c
    }
}

unsafe extern "system" fn owner(hwnd: HWND, msg: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    // SAFETY: Windows gives these structures with these messages; `itemData` is a `Row` that
    // `show` keeps until the menu is gone
    unsafe {
        match msg {
            WM_MEASUREITEM => {
                let m = &mut *(l as *mut MEASUREITEMSTRUCT);
                (m.itemWidth, m.itemHeight) = (*(m.itemData as *const Row)).size();
                return 1;
            }
            WM_DRAWITEM => {
                let d = &*(l as *const DRAWITEMSTRUCT);
                let row = &*(d.itemData as *const Row);
                let rc = d.rcItem;
                let (w, h) = ((rc.right - rc.left).max(1) as u32, (rc.bottom - rc.top).max(1) as u32);
                let mut px = row.draw(w, h, d.itemState & ODS_SELECTED != 0).to_rgba();
                px.as_chunks_mut::<4>().0.iter_mut().for_each(|p| p.swap(0, 2));
                let info = BITMAPINFO {
                    bmiHeader: BITMAPINFOHEADER {
                        biSize: size_of::<BITMAPINFOHEADER>() as u32,
                        biWidth: w as i32,
                        biHeight: -(h as i32),
                        biPlanes: 1,
                        biBitCount: 32,
                        ..std::mem::zeroed()
                    },
                    ..std::mem::zeroed()
                };
                SetDIBitsToDevice(d.hDC, rc.left, rc.top, w, h, 0, 0, 0, h, px.as_ptr().cast(), &info, DIB_RGB_COLORS);
                // or Windows adds its own arrow
                ExcludeClipRect(d.hDC, rc.left, rc.top, rc.right, rc.bottom);
                return 1;
            }
            _ => {}
        }
        DefWindowProcW(hwnd, msg, w, l)
    }
}

/// The hidden window menus belong to.
pub fn window() -> HWND {
    let class: Vec<u16> = "MiniTooMenu\0".encode_utf16().collect();
    // SAFETY: the class name outlives both calls
    unsafe {
        let wc = WNDCLASSW { lpfnWndProc: Some(owner), lpszClassName: class.as_ptr(), ..std::mem::zeroed() };
        RegisterClassW(&wc);
        let null = std::ptr::null_mut();
        CreateWindowExW(WS_EX_TOOLWINDOW, class.as_ptr(), class.as_ptr(), WS_POPUP, 0, 0, 0, 0, null, null, null, std::ptr::null())
    }
}

struct Builder {
    rows: Vec<Box<Row>>,
    scale: f32,
    palette: Palette,
    brush: HBRUSH,
}

impl Builder {
    fn menu(&self) -> HMENU {
        // SAFETY: plain calls
        unsafe {
            let m = CreatePopupMenu();
            let info = MENUINFO { cbSize: size_of::<MENUINFO>() as u32, fMask: MIM_BACKGROUND | MIM_STYLE, dwStyle: MNS_NOCHECK, hbrBack: self.brush, ..std::mem::zeroed() };
            SetMenuInfo(m, &info);
            m
        }
    }

    /// The command of a row is its place in `rows`, from 1.
    fn add(&mut self, menu: HMENU, id: &str, text: &str, icon: &'static str, kind: Kind, enabled: bool, sub: HMENU) {
        let row = Row::new(id, text, icon, kind, enabled, self.scale, self.palette);
        let mut flags = MF_OWNERDRAW;
        if !enabled {
            flags |= MF_GRAYED;
        }
        if kind == Kind::Line {
            flags |= MF_SEPARATOR;
        }
        if kind == Kind::On {
            flags |= MF_CHECKED; // for screen readers
        }
        let mut command = self.rows.len() + 1;
        if !sub.is_null() {
            flags |= MF_POPUP;
            command = sub as usize;
        }
        // SAFETY: the row is boxed and outlives the menu
        unsafe { AppendMenuW(menu, flags, command, (&*row as *const Row).cast()) };
        self.rows.push(row);
    }
}

/// Shows the menu at the pointer and waits; the id of what was chosen.
pub fn show(hwnd: HWND, s: &TrayState) -> Option<String> {
    let palette = Palette::of(s.menu.theme);
    let null = std::ptr::null_mut();
    let mut at = POINT { x: 0, y: 0 };
    let (mut dpi, mut dpi_y) = (96, 96);
    let back = |c: Color32| c.r() as u32 | (c.g() as u32) << 8 | (c.b() as u32) << 16;
    // SAFETY: locals only
    let brush = unsafe {
        GetCursorPos(&mut at);
        GetDpiForMonitor(MonitorFromPoint(at, MONITOR_DEFAULTTONEAREST), 0, &mut dpi, &mut dpi_y);
        CreateSolidBrush(back(palette.shell))
    };
    let mut b = Builder { rows: Vec::new(), scale: dpi as f32 / 96.0, palette, brush };
    let check = |on| if on { Kind::On } else { Kind::Off };
    let m = &s.menu;

    let modes = b.menu();
    for (id, title) in &m.modes {
        b.add(modes, &format!("mode:{id}"), title, crate::ui::pages::modes::icon_of(id), check(m.mode == Some(*id)), true, null);
    }
    let sound = b.menu();
    b.add(sound, "usb", "USB", "device", check(m.sound.on_usb), m.sound.usb, null);
    b.add(sound, "bluetooth", "Bluetooth", "bluetooth", check(m.sound.on_bluetooth), m.sound.bluetooth, null);

    let menu = b.menu();
    b.add(menu, "show", tr!("tray.show"), "open", Kind::Plain, true, null);
    b.add(menu, "", "", "", Kind::Line, false, null);
    b.add(menu, "", tr!("tray.modes"), "modes", Kind::Submenu, true, modes);
    b.add(menu, "", tr!("tray.sound"), "volume", Kind::Submenu, m.sound.usb || m.sound.bluetooth, sound);
    b.add(menu, "screen", tr!("tray.screen"), "screen", check(m.screen_on), m.connected, null);
    b.add(menu, "claude", tr!("tray.claude_mode"), "claude", check(s.claude_mode), true, null);
    b.add(menu, "stop", tr!("tray.stop_stream"), "stop", Kind::Plain, s.streaming, null);
    b.add(menu, "", "", "", Kind::Line, false, null);
    b.add(menu, "quit", tr!("tray.quit"), "power", Kind::Plain, true, null);

    // SAFETY: the rows live until the menu is destroyed
    let chosen = unsafe {
        // or the menu stays when the user clicks elsewhere
        SetForegroundWindow(hwnd);
        let n = TrackPopupMenuEx(menu, TPM_RETURNCMD | TPM_RIGHTBUTTON | TPM_BOTTOMALIGN, at.x, at.y, hwnd, std::ptr::null());
        PostMessageW(hwnd, WM_NULL, 0, 0);
        DestroyMenu(menu); // with its submenus
        DeleteObject(brush);
        n
    };
    b.rows.get((chosen as usize).checked_sub(1)?).map(|r| r.id.clone())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rows_follow_the_theme() {
        for p in [Palette::BEIGE, Palette::DARK] {
            let row = |kind, enabled| Row::new("x", "Estadísticas", "clock", kind, enabled, 1.0, p);
            let (w, h) = row(Kind::On, true).size();
            assert_eq!((w, h), row(Kind::Off, true).size());
            let at = |k, hover| row(k, true).draw(w, h, hover).get_pixel(w as i32 / 2, 3);
            assert_eq!(at(Kind::Off, false), color(p.shell));
            assert_ne!(at(Kind::Off, true), color(p.shell), "hovered");
            assert_eq!(row(Kind::Off, false).draw(w, h, true).get_pixel(w as i32 / 2, 3), color(p.shell), "disabled");
        }
    }
}
