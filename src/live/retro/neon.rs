//! A city at night in the rain; the time is a neon sign that fails now and then.

use super::{Data, big_time, percent, rect, rains, snows};
use crate::canvas::{Align, Canvas, r};
use crate::color::Color;
use crate::fonts::FontSpec;
use crate::live::atmosphere::{Picture, W, drops, flakes, of, rnd};

pub const N: usize = 40;
/// where the street begins, in points
const STREET: usize = 53;

fn board(c: &mut Canvas, x: i32, name: &str, v: Option<f64>, color: u32) {
    let font = FontSpec { px: 10.0, bold: true, mono: false, aa: false, user: None };
    rect(c, x, 62, 36, 34, color);
    rect(c, x + 1, 63, 34, 32, 0x0c0820);
    c.text(r(x as f32, 64.0, 36.0, 12.0), Align::CENTER, name, font, Color::hex(color));
    c.text(r(x as f32, 75.0, 36.0, 12.0), Align::CENTER, &percent(v), font, Color::WHITE);
    let full = (v.unwrap_or(0.0) / 100.0 * 28.0).round() as i32;
    rect(c, x + 4, 89, 28, 3, 0x2c2048);
    rect(c, x + 4, 89, full.clamp(0, 28), 3, color);
}

pub fn draw(d: &Data, t: usize) -> Canvas {
    let at = t as f32 / N as f32;
    // the rain is made for loops of this many
    let fall = t * crate::live::atmosphere::N / N;
    let mut p = Picture::sky(Color::hex(0x0c0828), Color::hex(0xa02878));
    // two rows of towers
    for (row, (count, color, high)) in [(14, 0x341450, 16.0), (9, 0x140a28, 24.0)].into_iter().enumerate() {
        let wide = W.div_ceil(count);
        for house in 0..count {
            let n = house + row * 40;
            let top = (high + of(n, 200) * 16.0) as usize;
            for y in top..STREET {
                for x in house * wide..((house + 1) * wide - row % 2).min(W) {
                    let window = row == 1 && x % 2 == 1 && (y - top) % 3 == 1 && rnd(x * 131 + y * 17) > 0.72;
                    let c = if window { [0x38c8d8, 0xe85ca8, 0xe8b858][(rnd(x * 7 + y) * 3.0) as usize % 3] } else { color };
                    p.0[y * W + x] = Color::hex(c);
                }
            }
        }
    }
    // cars in the air, there and back
    for (i, (lane, turns, body)) in [(9.0, 1.0, 0x3c3458), (38.0, 1.0, 0x4c3c68), (44.0, 2.0, 0x282040)].into_iter().enumerate() {
        let way = (of(i, 300) + turns * at).fract() * (W as f32 + 16.0) - 8.0;
        let ahead = if i % 2 == 0 { 1.0 } else { -1.0 };
        let x = if i % 2 == 0 { way } else { W as f32 - way };
        for k in -3i32..=3 {
            p.dot(x + k as f32, lane, Color::hex(body), 1.0);
            if k.abs() < 2 {
                p.dot(x + k as f32, lane - 1.0, Color::hex(0x58d0e8), 0.7);
            }
        }
        p.dot(x + 4.0 * ahead, lane, Color::hex(0xfff8d0), 1.0);
        p.dot(x + 5.0 * ahead, lane, Color::hex(0xfff8d0), 0.5);
        p.dot(x - 4.0 * ahead, lane, Color::hex(0xff3048), 1.0);
    }
    // the wet street gives all of it back
    for y in STREET..p.0.len() / W {
        let from = STREET - 1 - (y - STREET) * 2;
        for x in 0..W {
            let wave = (std::f32::consts::TAU * y as f32 / 3.0).sin().round() as i32;
            let c = p.0[from * W + (x as i32 + wave).clamp(0, W as i32 - 1) as usize];
            p.0[y * W + x] = Color::hex(0x100820).mix(c, 0.5);
        }
    }
    let code = d.code();
    if snows(code) {
        flakes(&mut p, fall);
    } else {
        // it always rains in this town
        drops(&mut p, fall, if rains(code) { 62.0 } else { 30.0 });
    }
    if code >= 95 && matches!(t, 26 | 27 | 30) {
        p.0.iter_mut().for_each(|c| *c = c.mix(Color::hex(0xd0c0ff), 0.4));
    }

    let mut c = Canvas::from_frame(&p.frame());
    c.aa = false;
    let time = d.time();
    rect(&mut c, 22, 20, 116, 40, 0x28c8e0);
    rect(&mut c, 23, 21, 114, 38, 0x0c0820);
    for x in [34, 124] {
        rect(&mut c, x, 60, 3, 46, 0x1c1434);
    }
    // one digit fails for a moment
    let bad = time.len() - 1;
    let off = |i: usize| i == bad && matches!(t, 12 | 13 | 16 | 17 | 18 | 21);
    for (dx, dy) in [(-1, 0), (1, 0), (0, -1), (0, 1)] {
        big_time(&mut c, 80 + dx, 26 + dy, 4, &time, |i| if off(i) { 0x240c28 } else { 0xb01878 });
    }
    big_time(&mut c, 80, 26, 4, &time, |i| if off(i) { 0x401838 } else { 0xff78d0 });
    // its light on the street
    for y in (108..127).step_by(3) {
        let wide = 40 + (rnd(y as usize + t / 5 % 6 * 31) * 24.0) as i32;
        rect(&mut c, 80 - wide / 2, y, wide, 1, 0xc03890);
    }
    board(&mut c, 3, "CPU", d.cpu, if d.hot { 0xff4038 } else { 0x40e8d0 });
    board(&mut c, 121, "GPU", d.gpu, 0xf8d040);
    if let Some((_, temp, _)) = d.weather {
        let font = FontSpec { px: 12.0, bold: true, mono: false, aa: false, user: None };
        let text = format!("{temp}°");
        rect(&mut c, 62, 64, 36, 18, 0x0c0820);
        c.text(r(62.0, 64.0, 37.0, 18.0), Align::CENTER, &text, font, Color::hex(0x70f0ff));
    }
    c
}
