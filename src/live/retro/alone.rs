//! The terminal for the speaker to run by itself, with this computer off: it changes the time, the
//! date and the weather, and the rest is a loop.

use super::{Data, Look, big_time, finish, rains, rect, snows};
use crate::canvas::{Align, Canvas, r};
use crate::color::Color;
use crate::fonts::FontSpec;
use crate::frame::Frame;
use crate::live::clock::{Line, field_value};
use crate::protocol::{ALONE_CLOCK_ID, ClockPicture, ClockTemperature, DEGREES_THIN, SpeakerClock, clock_field as field};
use chrono::NaiveDateTime;

pub const N: usize = 60;
pub const STEP: u32 = 110;
/// letters of the line it types that fit
pub const LINE: usize = 19;

const BACK: u32 = 0x04100a;
const INK: u32 = 0xd8d8d8;
/// left and top of the time, of dots of `DOT` pixels
const TIME: (i32, i32) = (18, 20);
const DOT: i32 = 5;
/// digits of the time: field and dots from the left
const DIGITS: [(u8, i32); 4] = [(field::HOUR_TENS, 0), (field::HOUR_UNITS, 6), (field::MINUTE_TENS, 14), (field::MINUTE_UNITS, 20)];
/// tops of the lines
const DATE: i32 = 61;
const WEATHER: i32 = 77;
/// after the «> », where the digits of a line are, and after the degrees
const DEGREES: (usize, usize) = (18, WEATHER as usize + 2);
const SKY_X: f32 = 56.0;

/// its digits are as tall as those of the speaker
const FONT: FontSpec = FontSpec { px: 12.0, bold: false, mono: true, aa: false, user: None };
const HEAD: FontSpec = FontSpec { px: 10.0, bold: true, mono: true, aa: false, user: None };

fn date(now: &NaiveDateTime) -> Line {
    let pattern = format!("> {}", crate::i18n::tr("date.short"));
    Line::left(now, &pattern, r(3.0, DATE as f32, 154.0, 14.0), FONT, Color::hex(INK))
}

/// What the speaker does not change.
fn base(date: &Line, weather: bool, line: &str, t: usize) -> Canvas {
    let ink = Color::hex(INK);
    let mut c = Canvas::device();
    c.aa = false;
    c.fill(Color::hex(BACK));
    rect(&mut c, 0, 0, 160, 14, INK);
    c.text(r(4.0, 0.0, 100.0, 14.0), Align::LEFT, "MINITOO OS", HEAD, Color::hex(BACK));
    for y in [2, 4] {
        rect(&mut c, TIME.0 + 12 * DOT, TIME.1 + y * DOT, DOT, DOT, 0xffffff);
    }
    date.fixed(&mut c, 1);
    if weather {
        c.text(r(3.0, WEATHER as f32, 20.0, 14.0), Align::LEFT, ">", FONT, ink);
    }
    let mut left = t;
    let top = if weather { WEATHER } else { DATE } + 16;
    let own = if line.is_empty() { tr!("terminal_own.line") } else { line };
    for (i, text) in [own, ""].into_iter().enumerate() {
        let line = format!("> {text}");
        let shown: String = line.chars().take(left).collect();
        let y = top + i as i32 * 16;
        c.text(r(3.0, y as f32, 157.0, 14.0), Align::LEFT, &shown, FONT, ink);
        let typing = left < line.chars().count();
        if typing || i == 1 && t % 8 < 4 {
            rect(&mut c, 4 + Canvas::text_width(&shown, FONT) as i32, y + 2, 6, 10, INK);
        }
        if typing {
            break;
        }
        left -= line.chars().count();
    }
    c
}

pub fn draw(d: &Data, t: usize) -> Canvas {
    base(&date(&d.now.naive_local()), d.weather.is_some(), "", t)
}

/// `line`: what it types, or empty for its own.
pub fn clock(now: &NaiveDateTime, weather: bool, line: &str, look: Look) -> SpeakerClock {
    let date = date(now);
    let still = |_: u32| base(&date, weather, line, 0);
    let place = |field: u8, [x, y, w, h]: [i32; 4], count: usize, draw: &dyn Fn(&mut Canvas, usize)| {
        let one = |v: usize| {
            let mut c = still(0);
            draw(&mut c, v);
            c.to_frame()
        };
        ClockPicture { field, x: x as usize, y: y as usize, w: w as usize, h: h as usize, values: (0..count).map(one).collect() }
    };
    let mut pictures = date.pictures(&still);
    for (f, dots) in DIGITS {
        let x = TIME.0 + dots * DOT;
        // the light around the digit too
        let at = [x - 2, TIME.1 - 2, 5 * DOT + 4, 7 * DOT + 4];
        pictures.push(place(f, at, 10, &|c, v| {
            // 12-hour time has no leading zero
            if v > 0 || f != field::HOUR_TENS || !crate::i18n::twelve_hours() {
                big_time(c, x + 5 * DOT / 2, TIME.1, DOT, &v.to_string(), |_| 0xffffff);
            }
        }));
    }
    if crate::i18n::twelve_hours() {
        pictures.push(place(field::AM_PM, [116, 0, 40, 14], 2, &|c, v| {
            c.text(r(116.0, 0.0, 40.0, 14.0), Align::RIGHT, crate::i18n::tr(["time.am", "time.pm"][v]), HEAD, Color::hex(BACK));
        }));
    }
    if weather {
        // the same words at night
        let skies = [tr!("terminal_own.clear"), tr!("terminal_own.clouds"), tr!("terminal_own.rain"), tr!("terminal_own.snow"), tr!("terminal_own.fog")];
        pictures.push(place(field::WEATHER, [SKY_X as i32, WEATHER, 64, 14], 10, &|c, v| {
            c.text(r(SKY_X, WEATHER as f32, 64.0, 14.0), Align::LEFT, skies[v % 5], FONT, Color::hex(INK));
        }));
    }
    for v in pictures.iter_mut().flat_map(|p| &mut p.values) {
        *v = finish(&Canvas::from_frame(v), look, 0, N);
    }
    // the speaker writes the degrees itself, in one colour
    let mut plain = Canvas::device();
    plain.fill(Color::hex(INK));
    let [r, g, b] = finish(&plain, Look { effects: [false; 4], ..look }, 0, N).pixel(0, 0).map(u32::from);
    let temperature = weather.then_some(ClockTemperature { x: DEGREES.0, y: DEGREES.1, color: r << 16 | g << 8 | b, font: &DEGREES_THIN, right: false, plate: false });
    let background = (0..N).map(|t| finish(&base(&date, weather, line, t), look, t, N)).collect();
    SpeakerClock { id: ALONE_CLOCK_ID, background, speed: STEP, pictures, temperature }
}

/// What the speaker will show; the forecast may still be on its way.
pub fn frames(d: &Data, weather: bool, line: &str, look: Look) -> Vec<Frame> {
    let now = d.now.naive_local();
    let own = clock(&now, weather, line, look);
    let sky = d.weather.map(|(code, _, day)| {
        let sky = match code {
            0 => 0,
            45 | 48 => 4,
            c if rains(c) => 2,
            c if snows(c) => 3,
            _ => 1,
        };
        sky + if day { 0 } else { 5 }
    });
    let one = |f: &Frame| {
        let mut c = Canvas::from_frame(f);
        for p in &own.pictures {
            let Some(v) = (if p.field == field::WEATHER { sky } else { Some(field_value(p.field, &now)) }) else { continue };
            for (y, x) in (p.y..p.y + p.h).flat_map(|y| (p.x..p.x + p.w).map(move |x| (y, x))) {
                let [r, g, b] = p.values[v].pixel(x, y);
                c.set_pixel(x as i32, y as i32, Color::rgb(r, g, b));
            }
        }
        if let (Some(t), Some((_, temp, _))) = (&own.temperature, d.weather) {
            // in the likeness of the speaker's font
            c.text(r(t.x as f32, WEATHER as f32, 40.0, 14.0), Align::LEFT, &format!("{temp}°C"), FONT, Color::hex(t.color));
        }
        c.to_frame()
    };
    own.background.iter().map(one).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::canvas::R;

    #[test]
    fn everything_has_its_place() {
        let now = NaiveDateTime::default();
        let own = clock(&now, true, "", Look { color: 1, effects: [true, true, false, false] });
        let t = own.temperature.unwrap();
        let mut places: Vec<R> = own.pictures.iter().map(|p| r(p.x as f32, p.y as f32, p.w as f32, p.h as f32)).collect();
        assert!(places.iter().all(|p| p.w <= 64.0 && p.h <= 64.0 && p.x + p.w <= 160.0 && p.y + p.h <= 128.0), "{places:?}");
        places.push(r(t.x as f32, t.y as f32, t.font.w as f32, t.font.h as f32));
        for (i, a) in places.iter().enumerate() {
            for b in &places[i + 1..] {
                assert!(a.x + a.w <= b.x || b.x + b.w <= a.x || a.y + a.h <= b.y || b.y + b.h <= a.y, "{a:?} {b:?}");
            }
        }
        let fields: Vec<u8> = own.pictures.iter().map(|p| p.field).collect();
        assert!([field::HOUR_TENS, field::MINUTE_UNITS, field::DAY_UNITS, field::MONTH, field::WEEKDAY, field::WEATHER].iter().all(|f| fields.contains(f)));
        let files = own.encode(0);
        assert_eq!(files.config["ClockId"], ALONE_CLOCK_ID);
        let background = crate::protocol::encode_media(&own.background, STEP, 15, crate::protocol::ColorDepth::Rgb565);
        println!("{} KB", files.files.iter().map(|f| f.1.len()).sum::<usize>() / 1024);
        assert_eq!(background.frames, N);
        let dry = clock(&now, false, "", Look { color: 1, effects: [false; 4] });
        assert!(dry.temperature.is_none() && dry.pictures.iter().all(|p| p.field != field::WEATHER));
    }
}
