//! A terminal that writes down the day and how the computer is, over and over.

use super::{Data, big_time, percent, rect};
use crate::canvas::{Align, Canvas, r};
use crate::color::Color;
use crate::fonts::FontSpec;
use crate::live::clock::weather_text;

pub const N: usize = 90;

const BACK: u32 = 0x04100a;
const INK: u32 = 0xd8d8d8;
/// letters in a line, and of a bar
const WIDE: usize = 26;
const BAR: usize = 10;

fn load(name: &str, v: Option<f64>) -> String {
    let full = (v.unwrap_or(0.0) / 100.0 * BAR as f64).round() as usize;
    let full = full.min(BAR);
    format!("> {name} {:>4} [{}{}]", percent(v), "#".repeat(full), ".".repeat(BAR - full))
}

pub fn draw(d: &Data, t: usize) -> Canvas {
    let mut c = Canvas::device();
    c.aa = false;
    c.fill(Color::hex(BACK));
    let font = FontSpec { px: 10.0, bold: false, mono: true, aa: false, user: None };
    let head = FontSpec { bold: true, ..font };
    rect(&mut c, 0, 0, 160, 14, INK);
    c.text(r(4.0, 0.0, 100.0, 14.0), Align::LEFT, "MINITOO OS", head, Color::hex(BACK));
    let corner = match (d.weather, crate::i18n::am_pm(&d.now)) {
        (_, Some(half)) => half.to_string(),
        (Some(w), _) => format!("{}°", w.1),
        _ => String::new(),
    };
    c.text(r(100.0, 0.0, 56.0, 14.0), Align::RIGHT, &corner, head, Color::hex(BACK));
    big_time(&mut c, 80, 20, 5, &d.time(), |_| 0xffffff);

    let mut lines = vec![format!("> {}", crate::i18n::date_short(&d.now))];
    if let Some((code, temp, _)) = d.weather {
        lines.push(format!("> {temp}° {}", weather_text(code)));
    }
    lines.extend([load("CPU", d.cpu), load("GPU", d.gpu), load("RAM", d.ram)]);
    if d.weather.is_none() {
        lines.push(load("HDD", d.disk));
    }
    let mut left = t * 2;
    for (i, line) in lines.iter().enumerate() {
        let shown: String = line.chars().take(WIDE.min(left)).collect();
        let whole = line.chars().count().min(WIDE);
        let y = 61 + i as i32 * 13;
        c.text(r(2.0, y as f32, 158.0, 13.0), Align::LEFT, &shown, font, Color::hex(INK));
        if left <= whole || i + 1 == lines.len() && t % 8 < 4 {
            let x = 3 + Canvas::text_width(&shown, font) as i32;
            rect(&mut c, x.min(153), y + 1, 6, 10, INK);
        }
        if left <= whole {
            break;
        }
        left -= whole;
    }
    c
}
