//! «Atmosphere» (`atmosphere`): calm scenes in closed loops. The speaker repeats them by itself, so
//! nothing is sent again. Drawn as 80×64 points of 2×2 pixels.

use super::{AtmosphereView, LiveMode, ModeCommand, ModeCx, ModeView};
use crate::api::Anim;
use crate::color::Color;
use crate::frame::{Frame, HEIGHT, WIDTH};
use std::f32::consts::TAU;
use std::sync::Arc;

pub(super) const W: usize = WIDTH / 2;
pub(super) const H: usize = HEIGHT / 2;
/// frames of a loop
pub(super) const N: usize = 60;
pub(super) const STEP: u32 = 80;

/// text keys
pub const SCENES: [&str; 6] = ["atmosphere.rain", "atmosphere.fire", "atmosphere.stars", "atmosphere.snow", "atmosphere.aurora", "atmosphere.sea"];

/// A fixed random number from 0 to 1 for every `n`.
pub(super) fn rnd(n: usize) -> f32 {
    let mut x = (n as u32).wrapping_mul(0x9e37_79b9) ^ 0x5bd1_e995;
    x = (x ^ (x >> 16)).wrapping_mul(0x85eb_ca6b);
    x = (x ^ (x >> 13)).wrapping_mul(0xc2b2_ae35);
    ((x ^ (x >> 16)) >> 8) as f32 / (1 << 24) as f32
}

/// `n`th number of thing `i`.
pub(super) fn of(i: usize, n: usize) -> f32 {
    rnd(i * 16 + n)
}

pub(super) struct Picture(pub Vec<Color>);

impl Picture {
    pub fn sky(a: Color, b: Color) -> Self {
        Picture((0..W * H).map(|i| a.mix(b, (i / W) as f32 / (H - 1) as f32)).collect())
    }

    pub fn dot(&mut self, x: f32, y: f32, c: Color, part: f32) {
        let (x, y) = (x.floor(), y.floor());
        if x >= 0.0 && y >= 0.0 && x < W as f32 && y < H as f32 {
            let p = &mut self.0[y as usize * W + x as usize];
            *p = p.mix(c, part.clamp(0.0, 1.0));
        }
    }

    /// Everything below a line of heights.
    pub fn ground(&mut self, top: impl Fn(f32) -> f32, c: Color) {
        for x in 0..W {
            for y in (top(x as f32).max(0.0) as usize)..H {
                self.0[y * W + x] = c;
            }
        }
    }

    fn disc(&mut self, cx: f32, cy: f32, radius: f32, c: impl Fn(f32) -> Color) {
        for i in 0..W * H {
            let (x, y) = ((i % W) as f32, (i / W) as f32);
            if (x - cx).hypot(y - cy) <= radius {
                self.0[i] = c(y);
            }
        }
    }

    pub fn oval(&mut self, cx: f32, cy: f32, rx: f32, ry: f32, c: Color) {
        for i in 0..W * H {
            let (x, y) = ((i % W) as f32, (i / W) as f32);
            if ((x - cx) / rx).hypot((y - cy) / ry) <= 1.0 {
                self.0[i] = c;
            }
        }
    }

    /// With 32 steps a colour: smaller, or the speaker would not get all frames.
    pub fn frame(&self) -> Frame {
        let mut rgb = Vec::with_capacity(WIDTH * HEIGHT * 3);
        for y in 0..HEIGHT {
            for x in 0..WIDTH {
                let c = self.0[y / 2 * W + x / 2];
                rgb.extend([c.r, c.g, c.b].map(|v| v & 0xf8 | v >> 5));
            }
        }
        Frame::from_rgb(rgb)
    }
}

/// Rain down to the line `below`.
pub(super) fn drops(p: &mut Picture, t: usize, below: f32) {
    for i in 100..190 {
        let near = i % 3 == 0;
        let turns = if near { 4.0 } else { 3.0 };
        let head = (of(i, 1) + turns * t as f32 / N as f32).fract() * 76.0 - 4.0;
        for k in 0..if near { 5 } else { 3 } {
            let y = head - k as f32;
            if y < below {
                p.dot((of(i, 0) * 96.0 - y * 0.2).rem_euclid(96.0), y, Color::hex(0x9cc4f0), if near { 0.55 } else { 0.28 });
            }
        }
    }
}

fn rain(t: usize) -> Picture {
    let mut p = Picture::sky(Color::hex(0x070c1a), Color::hex(0x1c2c44));
    // houses with some windows lit
    for house in 0..10 {
        let top = 26 + (of(house, 0) * 18.0) as usize;
        for y in top..56 {
            for x in house * 8..house * 8 + 8 {
                let window = x % 8 % 3 == 1 && y > top + 1 && (y - top) % 4 == 2;
                let lit = window && rnd(x * 97 + y * 31) > 0.62;
                p.0[y * W + x] = Color::hex(if lit { 0xc89446 } else { 0x0c1220 });
            }
        }
    }
    p.ground(|_| 56.0, Color::hex(0x101a2c));
    for i in 0..18 {
        let age = (t + (of(i, 1) * 60.0) as usize) % 15;
        let (x, y) = (of(i, 0) * W as f32, 57.0 + of(i, 2) * 7.0);
        if age < 6 {
            for side in [-1.0, 1.0] {
                p.dot(x + side * age as f32 * 0.7, y, Color::hex(0x9cc4f0), 0.6 - age as f32 * 0.1);
            }
        }
    }
    drops(&mut p, t, 60.0);
    p
}

/// Smooth noise from 0 to 1 that repeats every 8 units of `y`.
pub(super) fn noise(x: f32, y: f32, seed: usize) -> f32 {
    let (cx, cy) = (x.floor(), y.floor());
    let ease = |f: f32| f * f * (3.0 - 2.0 * f);
    let (fx, fy) = (ease(x - cx), ease(y - cy));
    let at = |dx: usize, dy: usize| rnd(seed + (cx as usize + dx) * 8 + (cy as usize + dy) % 8);
    let row = |dy| at(0, dy) * (1.0 - fx) + at(1, dy) * fx;
    row(0) * (1.0 - fy) + row(1) * fy
}

fn fire(t: usize) -> Picture {
    let at = t as f32 / N as f32;
    let ramp = [0x07050a, 0x3a0a08, 0x9c1c08, 0xe8560c, 0xffa81e, 0xffe678, 0xfffbe0].map(Color::hex);
    let mut p = Picture::sky(Color::hex(0), Color::hex(0));
    for (i, c) in p.0.iter_mut().enumerate() {
        let (x, y) = ((i % W) as f32, (i / W) as f32);
        let up = 1.0 - y / (H - 1) as f32;
        let sway = 3.0 * up * (TAU * (at + up)).sin() + 4.0;
        let n = 0.6 * noise((x + sway) / 9.0, y / 9.0 + 24.0 * at, 1000) + 0.4 * noise((x + sway) / 4.0, y / 5.0 + 40.0 * at, 5000);
        let edge = (x / (W - 1) as f32 * 2.0 - 1.0).abs();
        let heat = (1.05 - up * 1.45 + (n - 0.5) * (0.6 + 1.6 * up) - edge.powi(3) * 0.45).clamp(0.0, 1.0) * (ramp.len() - 1) as f32;
        let heat = (heat * 3.0).round() / 3.0; // few colours, or it is too big
        let k = (heat as usize).min(ramp.len() - 2);
        *c = ramp[k].mix(ramp[k + 1], heat - k as f32);
    }
    // sparks
    for i in 0..14 {
        let way = (of(i, 1) + 2.0 * at).fract();
        let x = 12.0 + of(i, 0) * 56.0 + 4.0 * (TAU * (way + of(i, 2))).sin();
        p.dot(x, 44.0 - way * 44.0, Color::hex(0xffb040), 1.0 - way);
    }
    p
}

pub(super) fn star_field(p: &mut Picture, count: usize, below: f32, t: usize) {
    for i in 0..count {
        let turns = 1.0 + (of(i, 2) * 3.0).floor();
        let light = 0.55 + 0.45 * (TAU * (turns * t as f32 / N as f32 + of(i, 3))).sin();
        let (x, y) = ((of(i, 0) * W as f32).floor(), (of(i, 1) * below).floor());
        let c = Color::hex([0xffffff, 0xcfe0ff, 0xffe9c8][i % 3]);
        p.dot(x, y, c, light);
        if i % 9 == 0 {
            for (dx, dy) in [(1.0, 0.0), (-1.0, 0.0), (0.0, 1.0), (0.0, -1.0)] {
                p.dot(x + dx, y + dy, c, light * 0.4);
            }
        }
    }
}

fn stars(t: usize) -> Picture {
    let mut p = Picture::sky(Color::hex(0x04061a), Color::hex(0x221e4e));
    star_field(&mut p, 80, 56.0, t);
    let sky = Color::hex(0x080a22);
    p.disc(63.0, 14.0, 7.0, |_| Color::hex(0xf4ecc4));
    p.disc(66.5, 11.5, 6.2, |_| sky);
    // a shooting star once a loop
    if (20..32).contains(&t) {
        for k in 0..9 {
            let at = (t - 20) as f32 * 4.0 - k as f32;
            p.dot(8.0 + at, 6.0 + at * 0.45, Color::WHITE, 0.9 - k as f32 * 0.1);
        }
    }
    p.ground(|x| 54.0 + 4.0 * (x / 9.0).sin() + 2.0 * (x / 4.3 + 1.0).sin(), Color::hex(0x060812));
    p
}

pub(super) fn flakes(p: &mut Picture, t: usize) {
    for i in 100..190 {
        let near = i % 4 == 0;
        let at = t as f32 / N as f32;
        let y = (of(i, 1) + if near { 2.0 } else { 1.0 } * at).fract() * 68.0 - 2.0;
        let x = of(i, 0) * W as f32 + 2.5 * (TAU * (at + of(i, 2))).sin();
        p.dot(x, y, Color::WHITE, if near { 1.0 } else { 0.6 });
        if near {
            p.dot(x + 1.0, y, Color::WHITE, 0.6);
        }
    }
}

fn snow(t: usize) -> Picture {
    let mut p = Picture::sky(Color::hex(0x182444), Color::hex(0x6c7ea6));
    p.ground(|x| 48.0 + 3.0 * (x / 13.0).sin(), Color::hex(0xa8b8d6));
    for tree in 0..7 {
        let (x, base) = (5.0 + tree as f32 * 11.5 + of(tree, 0) * 4.0, 50.0 + of(tree, 1) * 5.0);
        let tall = 13 + (of(tree, 2) * 9.0) as i32;
        for k in 0..tall {
            let half = (k as f32 * 0.32 - (k % 4) as f32 * 0.3 + 0.5).floor();
            for dx in -(half as i32)..=half as i32 {
                let white = k % 4 == 3 && dx.rem_euclid(2) == 0;
                p.dot(x + dx as f32, base - (tall - k) as f32, Color::hex(if white { 0xe6eefa } else { 0x16302e }), 1.0);
            }
        }
        p.dot(x, base, Color::hex(0x2a1c14), 1.0);
    }
    p.ground(|x| 56.0 + 2.0 * (x / 10.0 + 2.0).sin(), Color::hex(0xe6eefa));
    flakes(&mut p, t);
    p
}

fn aurora(t: usize) -> Picture {
    let at = t as f32 / N as f32;
    let mut p = Picture::sky(Color::hex(0x030818), Color::hex(0x0c2434));
    star_field(&mut p, 45, 48.0, t);
    for (band, (low, high, base)) in [(0x38f0a0, 0x7c4ce0, 34.0), (0x30d8c8, 0xc050c8, 24.0)].into_iter().enumerate() {
        let b = band as f32;
        for x in 0..W {
            let f = x as f32 / W as f32;
            let foot = base + 6.0 * (TAU * (f * 1.3 + at + b * 0.4)).sin() + 3.0 * (TAU * (f * 2.9 - at + b * 0.2)).sin();
            let light = 0.55 + 0.3 * (TAU * (f * 5.0 + 2.0 * at + b * 0.3)).sin() + 0.15 * (TAU * (f * 11.0 - at)).sin();
            for y in 0..H {
                let up = foot - y as f32;
                let part = if up < 0.0 { (1.0 + up / 3.0).max(0.0) } else { (1.0 - up / 24.0).max(0.0) };
                p.dot(x as f32, y as f32, Color::hex(low).mix(Color::hex(high), ((up / 4.0).round() / 5.0).clamp(0.0, 1.0)), (part * light * 9.0).round() / 12.0);
            }
        }
    }
    p.ground(|x| 50.0 - 7.0 * (x / 11.0).sin().abs() - 3.0 * (x / 5.0 + 1.0).sin().abs() + x * 0.05, Color::hex(0x040a12));
    p
}

fn sea(t: usize) -> Picture {
    const LINE: usize = 34;
    let at = t as f32 / N as f32;
    let mut p = Picture::sky(Color::hex(0x3a2460), Color::hex(0xffa860));
    // the sky ends at the horizon
    for y in 0..LINE {
        let c = Color::hex(0x3a2460).mix(Color::hex(0xff9c5c), y as f32 / LINE as f32);
        p.0[y * W..(y + 1) * W].fill(c);
    }
    p.disc(40.0, 28.0, 9.0, |y| Color::hex(0xfff0a8).mix(Color::hex(0xff7a4c), ((y - 19.0) / 16.0).clamp(0.0, 1.0)));
    for y in LINE..H {
        let depth = (y - LINE) as f32 / (H - LINE) as f32;
        let water = Color::hex(0xa84c60).mix(Color::hex(0x1c1c4c), depth.sqrt());
        for x in 0..W {
            let far = 1.0 - depth * 0.75;
            let turn = if y % 2 == 0 { at } else { -at };
            let wave = (TAU * (x as f32 / 14.0 * far + rnd(y) + turn)).sin() + 0.6 * (TAU * (x as f32 / 6.0 * far + rnd(y + 99) + 2.0 * at)).sin();
            let mut c = water.mix(Color::hex(0xe08078), (wave * 0.12).max(0.0));
            let off = (x as f32 - 40.0).abs() / (6.0 + depth * 13.0);
            if off < 1.0 && wave > off * 1.2 - 0.1 {
                c = c.mix(Color::hex(0xffdc90), 0.85 - depth * 0.35);
            }
            p.0[y * W + x] = c;
        }
    }
    p
}

pub fn scene(i: usize) -> Vec<Frame> {
    let draw = match i {
        1 => fire,
        2 => stars,
        3 => snow,
        4 => aurora,
        5 => sea,
        _ => rain,
    };
    (0..N).map(|t| draw(t).frame()).collect()
}

#[derive(Default)]
pub struct Atmosphere {
    scene: usize,
    anim: Anim,
}

impl Atmosphere {
    fn load(&mut self, scene: usize) {
        self.scene = scene;
        self.anim = Anim { frames: Arc::new(self::scene(scene)), speed: STEP, revision: self.anim.revision + 1 };
    }

    fn ensure_loaded(&mut self, cx: &ModeCx) {
        if self.anim.frames.is_empty() {
            self.load(cx.settings.int_in("atmosphere/scene", 0, 0, SCENES.len() as i64 - 1) as usize);
        }
    }
}

impl LiveMode for Atmosphere {
    fn id(&self) -> &'static str {
        "atmosphere"
    }
    fn title(&self) -> &'static str {
        tr!("atmosphere.title")
    }
    fn subtitle(&self) -> &'static str {
        tr!("atmosphere.subtitle")
    }
    fn icon(&self) -> &'static str {
        "moon"
    }

    fn rest(&mut self) {
        self.anim.clear();
    }

    fn render(&mut self, cx: &mut ModeCx) {
        self.ensure_loaded(cx);
        cx.publish(self.anim.frames[0].clone());
        cx.set_status(tr!(SCENES[self.scene]));
    }

    fn device_frames(&mut self, cx: &mut ModeCx) -> Option<(Vec<Frame>, u32)> {
        self.ensure_loaded(cx);
        Some((self.anim.frames.to_vec(), STEP))
    }

    fn command(&mut self, cx: &mut ModeCx, cmd: ModeCommand) {
        if let ModeCommand::AtmosphereScene(i) = cmd {
            let i = i.min(SCENES.len() - 1);
            cx.settings.set_int("atmosphere/scene", i as i64);
            self.load(i);
            self.render(cx);
        }
    }

    fn view(&self) -> ModeView {
        ModeView::Atmosphere(AtmosphereView { scene: self.scene, anim: self.anim.clone() })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn loops_are_closed() {
        let change = |a: &Frame, b: &Frame| a.rgb().iter().zip(b.rgb()).map(|(a, b)| a.abs_diff(*b) as u64).sum::<u64>();
        for i in 0..SCENES.len() {
            let f = scene(i);
            let sent = crate::protocol::encode_media(&f, STEP, 9, crate::protocol::ColorDepth::Full);
            assert_eq!(sent.frames, N, "{} is too big", SCENES[i]);
            let most = f.windows(2).map(|w| change(&w[0], &w[1])).max().unwrap();
            let seam = change(&f[N - 1], &f[0]);
            assert!(most > 0 && seam <= most + most / 10, "{}: {seam} against {most}", SCENES[i]);
        }
    }

    /// `MINITOO_OUT=<folder> cargo test pictures_of -- --ignored`
    #[test]
    #[ignore]
    fn pictures_of_the_scenes() {
        let dir = std::path::PathBuf::from(std::env::var("MINITOO_OUT").unwrap());
        for i in 0..SCENES.len() {
            let t = std::time::Instant::now();
            let f = scene(i);
            println!("{} {:?}", SCENES[i], t.elapsed());
            for depth in [crate::protocol::ColorDepth::Full, crate::protocol::ColorDepth::Rgb565] {
                let e = crate::protocol::encode_media(&f, STEP, 15, depth);
                println!("  {depth:?}: {} KB, {} frames, {:?}", e.payload.len() / 1024, e.frames, t.elapsed());
            }
            for k in [0, 15, 25, 26, 45] {
                f[k].to_image().save(dir.join(format!("{i}_{k}.png"))).unwrap();
            }
        }
    }
}
