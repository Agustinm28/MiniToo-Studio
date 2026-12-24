//! A shelter cut open. Every room tells something: the generator is the processor, the store room
//! the disk, the water tank the memory.

use super::{Data, big_time, percent, rains, rect, snows, sprite};
use crate::canvas::{Align, Canvas, r};
use crate::color::Color;
use crate::fonts::FontSpec;
use crate::live::atmosphere::rnd;
use crate::live::clock::draw_weather_icon;
use chrono::Timelike;
use std::f32::consts::TAU;

pub const N: usize = 48;

/// the ground and the tops of the floors
const GROUND: i32 = 38;
const FLOORS: [i32; 3] = [43, 72, 101];
const TALL: i32 = 25;
const WIDE: i32 = 64;
const RIGHT: i32 = 92;

const PEOPLE: [(u8, u32); 5] = [(b'h', 0x6a4020), (b's', 0xf0c090), (b'b', 0x3c7cd0), (b'y', 0xf0c840), (b'k', 0x24304c)];
const WALK: [[&str; 11]; 2] = [
    [".hhh.", ".hss.", ".sss.", "..b..", ".bbb.", "bbybb", "sbybs", ".bbb.", ".b.b.", "b...b", "k...k"],
    [".hhh.", ".hss.", ".sss.", "..b..", ".bbb.", ".byb.", ".bys.", ".bbb.", ".bbb.", ".b.b.", ".k.k."],
];
const CLIMB: [[&str; 11]; 2] = [
    [".hhh.", ".hhh.", "s.h..", "bbbb.", ".bybs", ".byb.", ".bbb.", ".bbb.", ".b.b.", ".b.k.", ".k..."],
    [".hhh.", ".hhh.", "..h.s", ".bbbb", "sbyb.", ".byb.", ".bbb.", ".bbb.", ".b.b.", ".k.b.", "...k."],
];
const SIT: [&str; 9] = [".hhh.", ".ssh.", ".sss.", "..b..", ".bbb.", "sbybb", ".bbbb", "bbb..", "k.k.."];

fn small(c: &mut Canvas, x: i32, y: i32, w: i32, align: Align, text: &str, color: u32) {
    let font = FontSpec { px: 9.0, bold: true, mono: false, aa: false, user: None };
    c.text(r(x as f32, y as f32, w as f32, 11.0), align, text, font, Color::hex(color));
}

fn room(c: &mut Canvas, x: i32, y: i32, wall: u32) {
    rect(c, x - 2, y - 2, WIDE + 4, TALL + 4, 0x6c7480);
    rect(c, x, y, WIDE, TALL, wall);
    rect(c, x, y + TALL - 2, WIDE, 2, 0x4a4038);
}

pub fn draw(d: &Data, t: usize) -> Canvas {
    let at = t as f32 / N as f32;
    let mut c = Canvas::device();
    c.aa = false;
    let (code, day) = (d.code(), d.day());
    let wet = rains(code) || snows(code);
    let (top, low) = match (day, wet || code == 3) {
        (true, false) => (0x3c80c8, 0xe0a870),
        (true, true) => (0x54606c, 0x8c9298),
        _ => (0x080c20, 0x283050),
    };
    c.vgradient(0.0, 0.0, 160.0, GROUND as f32, Color::hex(top), Color::hex(low));
    // what is left above
    for (x, w, h) in [(2, 12, 16), (16, 8, 9), (140, 9, 12), (150, 10, 20)] {
        rect(&mut c, x, GROUND - h, w, h, if day { 0x5a4c44 } else { 0x141828 });
        rect(&mut c, x + w - 3, GROUND - h - 2, 2, 2, if day { 0x5a4c44 } else { 0x141828 });
        rect(&mut c, x + 2, GROUND - h + 3, 2, 2, if day { 0x2c2824 } else { 0x303850 });
    }
    if wet {
        let white = snows(code);
        for i in 0..36 {
            let turns = if white { 1.0 } else { 3.0 };
            let y = (rnd(i * 2 + 1) + turns * at).fract() * GROUND as f32;
            let len = if white { 2 } else { 4 };
            rect(&mut c, (rnd(i * 2) * 160.0) as i32, y as i32 - len, if white { 2 } else { 1 }, len, if white { 0xf0f4ff } else { 0x9cc4f0 });
        }
    }
    let time = d.time();
    for (dx, dy) in [(-1, 0), (1, 0), (0, -1), (0, 1), (1, 1)] {
        big_time(&mut c, 80 + dx, 5 + dy, 4, &time, |_| 0x101420);
    }
    big_time(&mut c, 80, 5, 4, &time, |_| 0xfff4d0);

    // the earth
    rect(&mut c, 0, GROUND, 160, 128 - GROUND, 0x3c2c20);
    rect(&mut c, 0, GROUND, 160, 2, if snows(code) { 0xe8eef8 } else { 0x7c6440 });
    for i in 0..60 {
        rect(&mut c, (rnd(i + 300) * 158.0) as i32, 42 + (rnd(i + 400) * 84.0) as i32, 2, 1, if i % 3 == 0 { 0x54402c } else { 0x2c2018 });
    }
    // the shaft, its hatch and the ladder
    rect(&mut c, 70, GROUND - 2, 20, 3, 0x9ca4b0);
    rect(&mut c, 72, GROUND + 1, 16, 127 - GROUND, 0x20242c);
    for x in [75, 84] {
        rect(&mut c, x, GROUND + 1, 1, 127 - GROUND, 0x808894);
    }
    for y in (GROUND + 4..126).step_by(5) {
        rect(&mut c, 75, y, 10, 1, 0x808894);
    }

    let night = !(7..23).contains(&d.now.hour());
    let light = |on: u32, off: u32| if night { off } else { on };
    for (row, (a, b)) in [(0x3c3c44, 0x2c4450), (0x504030, 0x2c3c34), (0x484438, 0x2c3850)].into_iter().enumerate() {
        room(&mut c, 6, FLOORS[row], a);
        room(&mut c, RIGHT, FLOORS[row], b);
        for x in [70, 88] {
            rect(&mut c, x, FLOORS[row] + 9, 2, TALL - 9, 0x20242c); // doors
        }
    }

    // the generator turns with the processor
    let y = FLOORS[0];
    let cpu = d.cpu.unwrap_or(0.0);
    let turns = 1.0 + (cpu / 25.0).floor().min(3.0) as f32;
    rect(&mut c, 9, y + 19, 26, 4, 0x585c64);
    c.fill_circle(22.0, y as f32 + 12.0, 9.5, Color::hex(0x788088));
    c.fill_circle(22.0, y as f32 + 12.0, 7.5, Color::hex(0x24282c));
    for k in 0..4 {
        let a = TAU * (turns * at + k as f32) / 4.0;
        c.line(22.0, y as f32 + 12.0, 22.0 + 6.5 * a.cos(), y as f32 + 12.0 + 6.5 * a.sin(), 2.0, Color::hex(0xf0a030));
    }
    let alarm = d.hot && t / 6 % 2 == 0;
    small(&mut c, 34, y + 3, 34, Align::CENTER, "CPU", 0xc8ccd4);
    small(&mut c, 34, y + 13, 34, Align::CENTER, &percent(d.cpu), if d.hot { 0xff5040 } else { 0xf0c040 });
    if alarm {
        rect(&mut c, 62, y + 1, 5, 4, 0xff3020);
    }

    // the periscope: the weather above
    rect(&mut c, RIGHT + 3, y + 2, 34, 20, 0x101820);
    if d.weather.is_some() {
        let mut icon = Canvas::new(32, 36);
        draw_weather_icon(&mut icon, 1.0, 1.0, code, day);
        let icon = image::imageops::resize(&icon.to_image(), 18, 20, image::imageops::FilterType::Triangle);
        c.draw_canvas(&Canvas::from_image(&icon), RIGHT as f32 + 11.0, y as f32 + 3.0, 1.0);
    } else {
        rect(&mut c, RIGHT + 3, y + 2 + (at * 19.0) as i32, 34, 1, 0x40806c);
    }
    let temp = d.weather.map_or("--".into(), |w| format!("{}°", w.1));
    small(&mut c, RIGHT + 38, y + 7, 26, Align::CENTER, &temp, 0xa8e0ff);

    // the bedroom
    let y = FLOORS[1];
    rect(&mut c, 9, y + 17, 24, 3, 0x7c5030);
    rect(&mut c, 9, y + 13, 2, 10, 0x7c5030);
    rect(&mut c, 32, y + 18, 2, 5, 0x7c5030);
    rect(&mut c, 11, y + 15, 21, 2, 0xd8dce4);
    if night {
        sprite(&mut c, 11, y + 12, 1, &["hsss.", "hsss.", ".sss."], &PEOPLE, false);
        rect(&mut c, 16, y + 13, 16, 4, 0xa04848);
        let up = t / 6 % 4;
        for k in 0..up as i32 {
            small(&mut c, 17 + k * 5, y + 4 - k * 2, 8, Align::LEFT, "z", 0xc8d0e8);
        }
    } else {
        rect(&mut c, 11, y + 13, 5, 2, 0xf0f0f0);
    }
    rect(&mut c, 50, y + 14, 14, 2, 0x8c6038);
    rect(&mut c, 51, y + 16, 2, 7, 0x8c6038);
    rect(&mut c, 61, y + 16, 2, 7, 0x8c6038);
    rect(&mut c, 56, y + 8, 2, 6, 0x707880);
    rect(&mut c, 53, y + 6, 8, 3, light(0xffe080, 0x505860));
    small(&mut c, 34, y + 1, 18, Align::CENTER, &crate::i18n::format_date(&d.now, "%-d"), 0xe8d8b0);

    // the control room; whoever is awake sits in it
    let screens = [0x50f0a0, 0x50c0f0, 0xf0b040];
    for (i, color) in screens.into_iter().enumerate() {
        let x = RIGHT + 4 + i as i32 * 13;
        rect(&mut c, x, y + 3, 11, 9, 0x101820);
        for k in 0..3 {
            let long = 2 + (rnd(i * 50 + k as usize * 7 + t / 6 % 8) * 7.0) as i32;
            rect(&mut c, x + 1, y + 4 + k * 3, long, 1, color);
        }
    }
    rect(&mut c, RIGHT + 3, y + 14, 40, 3, 0x5c6470);
    for i in 0..8 {
        rect(&mut c, RIGHT + 5 + i * 5, y + 15, 2, 1, if rnd(i as usize + t / 8 % 6 * 9) > 0.5 { 0xff6050 } else { 0x602820 });
    }
    rect(&mut c, RIGHT + 51, y + 15, 2, 8, 0x303844);
    if !night {
        sprite(&mut c, RIGHT + 46, y + 14 - (t / 12 % 2) as i32, 1, &SIT, &PEOPLE, false);
    }

    // the store room is as full as the disk
    let y = FLOORS[2];
    let boxes = (d.disk.unwrap_or(0.0) / 100.0 * 15.0).round() as i32;
    for shelf in 0..3 {
        rect(&mut c, 8, y + 7 + shelf * 7, 34, 1, 0x8c94a0);
        for i in (0..5).filter(|i| (2 - shelf) * 5 + i < boxes) {
            let color = [0xc08850, 0x70a058, 0xb05048, 0xc0a040][(shelf * 5 + i) as usize * 7 % 4];
            rect(&mut c, 9 + i * 7, y + 2 + shelf * 7, 5, 5, color);
            rect(&mut c, 11 + i * 7, y + 2 + shelf * 7, 1, 5, 0x302820);
        }
    }
    small(&mut c, 43, y + 3, 26, Align::CENTER, "HDD", 0xc8ccd4);
    small(&mut c, 43, y + 13, 26, Align::CENTER, &percent(d.disk), 0xf0c040);

    // the water tank is the memory
    let deep = (d.ram.unwrap_or(0.0) / 100.0 * 19.0).round() as i32;
    rect(&mut c, RIGHT + 4, y + 2, 26, 21, 0x808894);
    rect(&mut c, RIGHT + 5, y + 3, 24, 19, 0x141c28);
    rect(&mut c, RIGHT + 5, y + 22 - deep, 24, deep, 0x2c78d0);
    for x in 0..24 {
        if (TAU * (x as f32 / 12.0 + 2.0 * at)).sin() > 0.0 && deep > 0 {
            rect(&mut c, RIGHT + 5 + x, y + 22 - deep, 1, 1, 0x90c8ff);
        }
    }
    for i in 0..4 {
        let up = ((rnd(i + 70) + at).fract() * deep as f32) as i32;
        rect(&mut c, RIGHT + 8 + i as i32 * 5, y + 21 - up, 1, 1, 0x90c8ff);
    }
    small(&mut c, RIGHT + 32, y + 3, 32, Align::CENTER, "RAM", 0xc8ccd4);
    small(&mut c, RIGHT + 32, y + 13, 32, Align::CENTER, &percent(d.ram), 0xa8e0ff);

    // one goes down the ladder and up again, one walks between the beds and the shaft
    let way = 1.0 - (2.0 * at - 1.0).abs();
    let y = 44 + (way * 70.0) as i32;
    sprite(&mut c, 78, y, 1, &CLIMB[t / 3 % 2], &PEOPLE, false);
    if !night {
        let back = at >= 0.5;
        sprite(&mut c, 36 + (way * 10.0) as i32, FLOORS[1] + 12, 1, &WALK[t / 3 % 2], &[(b'h', 0xd8a040), (b's', 0xf0c090), (b'b', 0xb04858), (b'y', 0xf0c840), (b'k', 0x24304c)], back);
    }
    c
}
