//! A call on a military radio: the frequency is the time, and the two who talk tell the day, the
//! weather and how the computer is.

use super::{Data, big_time, rect, sprite};
use crate::canvas::{Align, Canvas, r};
use crate::color::Color;
use crate::fonts::FontSpec;
use crate::live::atmosphere::rnd;
use crate::live::clock::weather_text;

/// frames of a sentence, and three of them
const PAGE: usize = 30;
pub const N: usize = 3 * PAGE;

const BACK: u32 = 0x020806;
const INK: u32 = 0xd0d0d0;
const DIM: u32 = 0x686868;

const SHADES: [(u8, u32); 5] = [(b'1', 0x303030), (b'2', 0x606060), (b'3', 0x989898), (b'4', 0xd8d8d8), (b'0', 0x080808)];

/// An officer with a headset.
const OFFICER: [&str; 21] = [
    ".....222222......",
    "...2222222222....",
    "..222222222222...",
    ".22222222222222..",
    ".22223333332222..",
    ".22333333333222..",
    ".2233333333332244",
    ".2311133311133244",
    ".2330433304333244",
    ".2333333333333244",
    ".23333323333322.4",
    "..333332233332..4",
    "..333333333333..4",
    "..3333mmmm333..4.",
    "...333333333444..",
    "....3333333......",
    ".....23332.......",
    "...1112221111....",
    ".11111121111111..",
    "1111411111411111.",
    "11114111114111111",
];

/// The cat at the other end.
const CAT: [&str; 21] = [
    "..2...........2..",
    "..22.........22..",
    "..232.......232..",
    "..2332222222332..",
    "..2333333333332..",
    ".233333333333332.",
    "42333333333333324",
    "42344433333444324",
    "42340433333404324",
    "42344433333444324",
    "42333333033333324",
    ".233333000333332.",
    "443333330333333.4",
    ".233333mmm33332..",
    "4433333333333344.",
    "..23333333333.4..",
    "....2222222..44..",
    "...111222111.....",
    ".1111111111111...",
    "11114111114111111",
    "11144411144411111",
];

fn portrait(c: &mut Canvas, x: i32, rows: &[&str], talks: bool, t: usize, flip: bool) {
    rect(c, x - 2, 4, 38, 46, if talks { INK } else { DIM });
    rect(c, x - 1, 5, 36, 44, 0x181c1a);
    let open = talks && rnd(t + 900) > 0.45;
    let mut colors = SHADES.to_vec();
    colors.push((b'm', if open { 0x080808 } else { 0x606060 }));
    sprite(c, x, 6, 2, rows, &colors, flip);
    // a bad line
    let y = 6 + (t * 5 % 42) as i32;
    rect(c, x, y, 34, 1, INK);
}

pub fn draw(d: &Data, t: usize) -> Canvas {
    let mut c = Canvas::device();
    c.aa = false;
    c.fill(Color::hex(BACK));
    let page = t / PAGE;
    let now = t % PAGE;
    let text = match (page, d.weather) {
        (0, _) => tr!("codec.date", date = crate::i18n::date_long(&d.now)),
        (1, Some((code, temp, _))) => tr!("codec.weather", temp = temp, sky = weather_text(code)),
        (1, None) => tr!("codec.no_weather").to_string(),
        _ => {
            let cpu = format!("{:.0}", d.cpu.unwrap_or(0.0));
            if d.hot {
                tr!("codec.hot").to_string()
            } else if d.cpu.is_some_and(|v| v >= 60.0) {
                tr!("codec.busy", cpu = cpu)
            } else {
                tr!("codec.calm", cpu = cpu)
            }
        }
    };
    let count = text.chars().count();
    // typed in the first half of its time
    let shown = ((now + 1) * count.div_ceil(PAGE / 2)).min(count);
    let talks = shown < count;
    let left = page != 1;
    portrait(&mut c, 3, &OFFICER, talks && left, t, false);
    portrait(&mut c, 123, &CAT, talks && !left, t, false);

    // the strength of the voice
    for i in 0..7 {
        let loud = if talks { 2 + (rnd(t * 3 + 50) * 6.0) as i32 } else { 1 };
        let on = 6 - i < loud;
        let wide = 10 + (6 - i) * 3;
        rect(&mut c, 80 - wide, 5 + i * 3, wide * 2, 2, if on { INK } else { 0x282c2a });
    }
    big_time(&mut c, 80, 29, 3, &d.time(), |_| 0xffffff);

    rect(&mut c, 2, 56, 156, 70, DIM);
    rect(&mut c, 3, 57, 154, 68, 0x060e0a);
    let who = FontSpec { px: 10.0, bold: true, mono: false, aa: false, user: None };
    let name = if left { tr!("codec.base") } else { tr!("codec.agent") };
    c.text(r(8.0, 59.0, 144.0, 13.0), if left { Align::LEFT } else { Align::RIGHT }, name, who, Color::hex(0xa0a0a0));
    let font = FontSpec { px: 12.0, bold: false, mono: false, aa: false, user: None };
    // broken into lines whole, so words do not jump while they are typed
    let mut rest = shown;
    for (i, line) in Canvas::wrap(&text, font, 146.0, 3).iter().enumerate() {
        let part: String = line.chars().take(rest).collect();
        c.text(r(8.0, 73.0 + i as f32 * 16.0, 150.0, 16.0), Align::LEFT, &part, font, Color::hex(0xf0f0f0));
        rest = rest.saturating_sub(line.chars().count() + 1);
    }
    if !talks && now % 6 < 3 {
        rect(&mut c, 148, 118, 5, 3, INK);
    }
    c
}
