//! The case of a survivor: every item in it is a number of the computer or of the day. A cursor
//! goes over them and tells what each one is.

use super::{Data, big_time, percent, rect, sprite};
use crate::canvas::{Align, Canvas, r};
use crate::color::Color;
use crate::fonts::FontSpec;
use crate::live::clock::{draw_weather_icon, weather_text};

const SLOTS: usize = 6;
/// frames the cursor stays on one
const STAY: usize = 12;
pub const N: usize = SLOTS * STAY;

/// size of a slot
const W: i32 = 50;
const H: i32 = 32;

const SHADES: [(u8, u32); 11] = [
    (b'k', 0x1c1814), (b'r', 0xb03828), (b'R', 0xe06048), (b'y', 0xe8c050), (b'w', 0xe8e4d8), (b'g', 0x3c8c3c),
    (b'G', 0x70c858), (b'b', 0x8c5c38), (b's', 0x788088), (b'B', 0x3c5c9c), (b'n', 0x58401c),
];

/// Rounds for a pistol.
const AMMO: [&str; 12] = [
    "............", ".y..y..y..y.", ".y..y..y..y.", ".n..n..n..n.", "rrrrrrrrrrrr", "rRRRRRRRRRRr", "rRwwwwwwwwRr", "rRwkkwkkkwRr", "rRwwwwwwwwRr", "rRRRRRRRRRRr", "rrrrrrrrrrrr", "............",
];
const BATTERY: [&str; 12] = [
    "............", "..ss....ss..", "..ss....ss..", "ssssssssssss", "skkkkkkkkkks", "skkykkkkkkks", "skyyykkwwwks", "skkykkkkkkks", "sBBBBBBBBBBs", "sBBBBBBBBBBs", "ssssssssssss", "............",
];
/// A green plant in its pot.
const HERB: [&str; 12] = [
    ".....GG.....", ".GG..gG..GG.", ".GgG.gG.GgG.", "..GgGgGGgG..", "...GgggGG...", ".GGG.gG.GGG.", ".gggGgGGggg.", ".....g......", "..bbbbbbbb..", "..nbbbbbbn..", "...bbbbbb...", "...nnnnnn...",
];
const FLOPPY: [&str; 12] = [
    "............", ".BBsssssBBB.", ".BBsssksBBB.", ".BBsssksBBB.", ".BBsssssBBB.", ".BBBBBBBBBB.", ".BwwwwwwwwB.", ".BwkkkkkkwB.", ".BwwwwwwwwB.", ".BwkkkkwwwB.", ".BBBBBBBBBB.", "............",
];
const DIARY: [&str; 12] = [
    "............", "..rrrrrrrr..", ".rrrrrrrrrw.", ".rryyyyyrrw.", ".rryyyyyrrw.", ".rrrrrrrrrw.", ".rrrrrrrrrw.", ".rrrrrrrryy.", ".rrrrrrrrrw.", ".rrrrrrrrrw.", "..wwwwwwww..", "............",
];

/// The trace of a heart, 0 to 1 of a beat, up to 9 pixels up.
fn beat(at: f32) -> f32 {
    match (at * 20.0) as i32 {
        3 | 4 => 2.0,
        7 => -2.0,
        8 => 9.0,
        9 => -4.0,
        12 | 13 => 3.0,
        _ => 0.0,
    }
}

pub fn draw(d: &Data, t: usize) -> Canvas {
    let mut c = Canvas::device();
    c.aa = false;
    c.fill(Color::hex(0x141816));
    // the case
    for x in (0..160).step_by(4) {
        rect(&mut c, x, 0, 1, 128, 0x1a201c);
    }
    big_time(&mut c, 42, 6, 3, &d.time(), |_| 0xe8e4d8);

    let small = FontSpec { px: 9.0, bold: true, mono: false, aa: false, user: None };
    // how the owner feels
    let (state, color, beats) = match d.cpu.unwrap_or(0.0) {
        _ if d.hot => (tr!("inventory.danger"), 0xf04030, 12),
        v if v >= 60.0 => (tr!("inventory.caution"), 0xf0b030, 9),
        _ => (tr!("inventory.fine"), 0x48d060, 6),
    };
    rect(&mut c, 83, 2, 75, 27, 0x5c6058);
    rect(&mut c, 84, 3, 73, 25, 0x081008);
    let head = (t * beats * 73 / N) as i32 % 73;
    let mut last = 0;
    for x in 0..73 {
        // it fades behind the light that draws it
        let old = (head - x).rem_euclid(73);
        let y = beat((x as f32 / 36.5).fract()).round() as i32;
        let part = 1.0 - (old / 12) as f32 * 0.16;
        let ink = Color::hex(0x081008).mix(Color::hex(color), part);
        let (from, to) = (y.min(last), y.max(last));
        c.fill_rect(84.0 + x as f32, (14 - to) as f32, 1.0, (to - from + 1) as f32, ink);
        last = y;
    }
    c.text(r(84.0, 17.0, 71.0, 11.0), Align::RIGHT, state, small, Color::hex(color));

    let number = |v: Option<f64>| v.map_or("--".into(), |v| format!("{v:.0}"));
    let items: [(Option<&[&str]>, String, String); SLOTS] = [
        (Some(&AMMO), number(d.cpu), tr!("inventory.cpu", v = percent(d.cpu))),
        (Some(&BATTERY), number(d.gpu), tr!("inventory.gpu", v = percent(d.gpu))),
        (Some(&HERB), number(d.ram), tr!("inventory.ram", v = percent(d.ram))),
        (Some(&FLOPPY), number(d.disk), tr!("inventory.disk", v = percent(d.disk))),
        match d.weather {
            Some((code, temp, _)) => (None, format!("{temp}°"), tr!("inventory.weather", temp = temp, sky = weather_text(code))),
            None => (None, String::new(), tr!("inventory.empty").to_string()),
        },
        (Some(&DIARY), crate::i18n::format_date(&d.now, "%-d"), tr!("inventory.date", date = crate::i18n::date_long(&d.now))),
    ];
    let chosen = t / STAY;
    for (i, (icon, value, _)) in items.iter().enumerate() {
        let (x, y) = (3 + (i as i32 % 3) * (W + 2), 32 + (i as i32 / 3) * (H + 2));
        let on = i == chosen;
        let frame = match (on, t % 6 < 4) {
            (true, true) => 0xf0e8b0,
            (true, false) => 0xa89850,
            _ => 0x4c544c,
        };
        rect(&mut c, x, y, W, H, frame);
        rect(&mut c, x + 1, y + 1, W - 2, H - 2, if on { 0x343c34 } else { 0x222824 });
        if let Some(icon) = icon {
            sprite(&mut c, x + 3, y + 4, 2, icon, &SHADES, false);
        } else if let Some((code, _, day)) = d.weather {
            let mut icon = Canvas::new(32, 36);
            draw_weather_icon(&mut icon, 1.0, 1.0, code, day);
            let icon = image::imageops::resize(&icon.to_image(), 25, 28, image::imageops::FilterType::Triangle);
            c.draw_canvas(&Canvas::from_image(&icon), x as f32 + 2.0, y as f32 + 4.0, 1.0);
        }
        c.text(r((x + 26) as f32, (y + H - 13) as f32, 21.0, 12.0), Align::RIGHT, value, small, Color::hex(0xd8e8c8));
    }

    rect(&mut c, 3, 101, 154, 25, 0x5c6058);
    rect(&mut c, 4, 102, 152, 23, 0x0c100c);
    let font = FontSpec { px: 10.0, bold: false, mono: false, aa: false, user: None };
    c.text_wrapped(r(7.0, 102.0, 147.0, 23.0), Align::TOP_LEFT, &items[chosen].2, font, Color::hex(0xe8e4d8), 2, 11.0);
    c
}
