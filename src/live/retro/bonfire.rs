//! A knight rests at a fire among ruins. The fire is as big as the work of the processor.

use super::{Data, big_time};
use crate::canvas::Canvas;
use crate::color::Color;
use crate::live::atmosphere::{Picture, W, noise, of, star_field};
use std::f32::consts::TAU;

pub const N: usize = 40;
/// the foot of the fire, in points
const FIRE: (f32, f32) = (50.0, 56.0);

const KNIGHT: [&str; 20] = [
    ".......hhhh.......",
    "......hHHHhh......",
    "......hHHHHh......",
    "......hhkkkk......",
    "......hHHHHh......",
    ".......hhhh.......",
    "....cccchhHHh.....",
    "...cccccHHHHHh....",
    "...ccccHHhHHHh....",
    "...cccchHHhHHh....",
    "...ccccchHHhHHHg..",
    "...ccccchHHHhhhg..",
    "...ccccchhHHh.....",
    "..cccccchHHHHHHh..",
    "..cccccHHHHHHHHHh.",
    "..cccccHHhhhhhHHh.",
    "..ccccccHhcccchHh.",
    ".cccccccHHhcc.hHh.",
    ".ccccccchHHh..hHHh",
    ".cccccccchhhh.hhhh",
];

fn block(p: &mut Picture, x: i32, y: i32, w: i32, h: i32, c: u32) {
    for dy in 0..h {
        for dx in 0..w {
            // stones: a darker joint now and then
            let joint = (y + dy) % 4 == 0 || (dx + (y + dy) / 4 * 3) % 6 == 0;
            p.dot((x + dx) as f32, (y + dy) as f32, Color::hex(c).mix(Color::BLACK, if joint { 0.3 } else { 0.0 }), 1.0);
        }
    }
}

pub fn draw(d: &Data, t: usize) -> Canvas {
    let at = t as f32 / N as f32;
    let mut p = Picture::sky(Color::hex(0x080c18), Color::hex(0x2c3040));
    star_field(&mut p, 30, 30.0, t * crate::live::atmosphere::N / N);
    // what is left of a hall
    let stone = 0x3a3c48;
    block(&mut p, 2, 22, 5, 32, stone);
    block(&mut p, 19, 26, 5, 28, stone);
    for x in 0..13 {
        let up = (6.0 * (1.0 - ((x as f32 - 6.0) / 7.0).powi(2)).sqrt()) as i32;
        block(&mut p, 6 + x, 26 - up, 1, 4, stone);
    }
    block(&mut p, 66, 32, 6, 22, stone);
    block(&mut p, 67, 28, 3, 4, stone);
    block(&mut p, 75, 41, 5, 13, stone);
    p.ground(|x| 52.0 + 1.5 * (x / 9.0).sin(), Color::hex(0x24222a));
    for i in 0..26 {
        p.dot(of(i, 500) * W as f32, 55.0 + of(i, 501) * 8.0, Color::hex(0x3c3a40), 1.0);
    }

    let cpu = d.cpu.unwrap_or(0.0);
    let tall = [11.0, 15.0, 20.0, 26.0][(cpu / 25.0).clamp(0.0, 3.0) as usize];
    // the knight, lit from the side of the fire
    let steel = [(b'h', 0x383c48), (b'H', 0x70747f), (b'k', 0x08080c), (b'c', 0x5c2028), (b'g', 0xc0a070)];
    let breath = (at * 2.0).fract() > 0.5;
    for (y, row) in KNIGHT.iter().enumerate() {
        for (x, k) in row.bytes().enumerate() {
            if let Some((_, c)) = steel.iter().find(|(l, _)| *l == k) {
                let down = if breath && y < 13 { 1.0 } else { 0.0 };
                p.dot(17.0 + x as f32, 38.0 + y as f32 + down, Color::hex(*c), 1.0);
            }
        }
    }
    // the sword rests on the ground
    for x in 0..17 {
        p.dot(20.0 + x as f32, 60.0, Color::hex(if x < 4 { 0x70502c } else { 0xa8acb8 }), 1.0);
    }
    for y in 59..62 {
        p.dot(24.0, y as f32, Color::hex(0xb08c3c), 1.0);
    }
    // the light, in few steps or it is too big to send
    let reach = 20.0 + tall * 1.3 + 1.5 * (TAU * 3.0 * at).sin().round();
    for (i, c) in p.0.iter_mut().enumerate() {
        let far = ((i % W) as f32 - FIRE.0).hypot(((i / W) as f32 - FIRE.1 + 5.0) * 1.3) / reach;
        let part = ((1.0 - far).max(0.0) * 7.0).round() / 7.0;
        *c = c.mix(Color::hex(0xff9040), part * 0.36);
    }
    // logs and the flames
    for (dx, c) in [(-7.0, 0x5c3418), (0.0, 0x7c4820), (6.0, 0x4c2c14)] {
        for k in 0..8 {
            p.dot(FIRE.0 + dx - 4.0 + k as f32, FIRE.1 + 1.0 + (k as f32 - 4.0) * dx.signum() * 0.3, Color::hex(c), 1.0);
            p.dot(FIRE.0 + dx - 4.0 + k as f32, FIRE.1 + 2.0 + (k as f32 - 4.0) * dx.signum() * 0.3, Color::hex(0x301808), 1.0);
        }
    }
    let ramp = [0xa02008, 0xe8560c, 0xffa81e, 0xffe678, 0xfffbe0].map(Color::hex);
    for y in 0..tall as i32 {
        let up = y as f32 / tall;
        for x in -11..=11 {
            let sway = 2.5 * up * (TAU * (2.0 * at + up)).sin();
            let n = noise((x as f32 + sway + 20.0) / 4.0, y as f32 / 5.0 * -1.0 + 40.0 + 40.0 * at, 3000);
            let half = 9.0 * (1.0 - up).powf(0.7) * (up * 6.0 + 0.45).min(1.0);
            let heat = 1.0 - ((x as f32 + sway).abs() / half.max(0.1)) - up * 0.35 + (n - 0.5) * 1.1;
            if heat > 0.0 {
                p.dot(FIRE.0 + x as f32, FIRE.1 - y as f32, ramp[((heat * 5.5) as usize).min(4)], 1.0);
            }
        }
    }
    for i in 0..10 {
        let way = (of(i, 510) + at).fract();
        let x = FIRE.0 + (of(i, 511) - 0.5) * 14.0 + 4.0 * (TAU * (way + of(i, 512))).sin();
        p.dot(x, FIRE.1 - tall * 0.6 - way * 30.0, Color::hex(0xffb040), 1.0 - way);
    }

    let mut c = Canvas::from_frame(&p.frame());
    c.aa = false;
    let time = d.time();
    big_time(&mut c, 81, 9, 4, &time, |_| 0x0c0c14);
    big_time(&mut c, 80, 8, 4, &time, |_| 0x988c74);
    c
}
