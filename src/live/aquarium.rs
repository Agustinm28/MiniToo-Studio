//! «Aquarium» (`aquarium`): the fish swim faster the more the processor works, and the water turns
//! red with the temperature. A loop the speaker repeats; it gets another one when a level changes.

use super::atmosphere::{Picture, of, H, N, W};
use super::sysmon::{Sensors, level};
use super::{LiveMode, ModeCx, ModeMsg, ModeView};
use crate::api::Anim;
use crate::color::Color;
use crate::frame::Frame;
use std::f32::consts::TAU;
use std::time::Duration;

const EVERY: Duration = Duration::from_secs(2);
/// ms per frame for every level of work, and where the next level starts, %
const STEPS: [u32; 4] = [170, 115, 80, 55];
const WORK: [f64; 3] = [20.0, 45.0, 75.0];
/// °C
const HEAT: [f64; 3] = [65.0, 75.0, 85.0];
const FISH: [u32; 7] = [0xff9030, 0xffd840, 0xf05878, 0x60e0c0, 0xc890ff, 0xffffff, 0xff7048];

fn draw(heat: usize, t: usize) -> Picture {
    let at = t as f32 / N as f32;
    let (top, bottom) = [(0x3aa0dc, 0x0c3468), (0x7c78c0, 0x2c2458), (0xc05878, 0x481830), (0xe84030, 0x500c10)][heat.min(3)];
    let mut p = Picture::sky(Color::hex(top), Color::hex(bottom));
    let tint = |c: u32| Color::hex(c).mix(Color::hex(bottom), 0.15 + 0.1 * heat as f32);
    // light on the surface
    for x in 0..W {
        let y = 1.5 + (TAU * (x as f32 / 20.0 + at)).sin();
        p.dot(x as f32, y, Color::WHITE, 0.55);
    }
    // plants
    for i in 0..9 {
        let x = 4.0 + i as f32 * 9.0 + of(i, 20) * 5.0;
        let tall = 9.0 + of(i, 21) * 17.0;
        for k in 0..tall as usize {
            let up = k as f32;
            let side = (up / 4.0 + TAU * (at + of(i, 22))).sin() * (0.4 + up * 0.09);
            p.dot(x + side, 58.0 - up, tint(if i % 2 == 0 { 0x2ca050 } else { 0x70b838 }), 1.0);
            p.dot(x + side + 1.0, 58.0 - up, tint(0x1c7440), if k % 3 == 0 { 1.0 } else { 0.5 });
        }
    }
    for i in 0..FISH.len() {
        // back and forth, turning at both ends
        let turn = TAU * (at + of(i, 30));
        let (room, size) = (18.0 + of(i, 31) * 14.0, 0.75 + of(i, 32) * 0.55);
        let x = 40.0 + (of(i, 33) - 0.5) * 16.0 + room * turn.sin();
        let y = 10.0 + i as f32 * 6.0 + 1.5 * (2.0 * turn + i as f32).sin();
        let ahead = if turn.cos() >= 0.0 { 1.0 } else { -1.0 };
        // seen from the front while it turns
        let long = 5.5 * size * (0.35 + 0.65 * (turn.cos().abs() * 3.0).min(1.0));
        let (body, dark) = (tint(FISH[i]), tint(FISH[i]).darker(1.5));
        let wag = (TAU * (6.0 * at + of(i, 34))).sin();
        for k in 0..(4.0 * size) as i32 {
            for dy in -k..=k {
                p.dot(x - ahead * (long + k as f32 * long / 5.5), y + dy as f32 * 0.8 + wag * k as f32 * 0.3, dark, 1.0);
            }
        }
        p.oval(x, y, long, 3.0 * size, body);
        p.oval(x, y + 1.2 * size, long * 0.7, 1.4 * size, body.lighter(1.25));
        p.dot(x - ahead, y - 1.0, dark, 1.0);
        p.dot(x - ahead, y, dark, 1.0);
        p.dot(x + ahead * long * 0.6, y - 0.6, Color::hex(0x101018), 1.0);
    }
    // more bubbles in warm water
    for i in 0..8 + heat * 9 {
        let way = (of(i, 40) + (1.0 + (i % 2) as f32) * at).fract();
        let x = of(i, 41) * W as f32 + 1.5 * (TAU * (way * 2.0 + of(i, 42))).sin();
        let y = 58.0 - way * 56.0;
        p.dot(x, y, Color::WHITE, 0.6);
        if i % 3 == 0 {
            for (dx, dy) in [(1.0, 0.0), (0.0, 1.0), (1.0, 1.0)] {
                p.dot(x + dx, y + dy, Color::WHITE, 0.3);
            }
        }
    }
    p.ground(|x| 58.0 + 1.5 * (x / 9.0).sin(), tint(0xdcb878));
    for i in 0..22 {
        p.dot(of(i, 50) * W as f32, 60.0 + of(i, 51) * (H as f32 - 60.0), tint(0xa88450), 1.0);
    }
    p
}

#[derive(Default)]
pub struct Aquarium {
    sensors: Sensors,
    /// smoothed load, %
    cpu: Option<f64>,
    work: usize,
    heat: usize,
    /// heat of the loop below
    drawn: Option<usize>,
    anim: Anim,
}

impl Aquarium {
    fn update(&mut self, cx: &mut ModeCx) {
        let step = STEPS[self.work];
        if self.drawn == Some(self.heat) && self.anim.speed == step {
            return;
        }
        let frames = if self.drawn == Some(self.heat) { self.anim.frames.to_vec() } else { (0..N).map(|t| draw(self.heat, t).frame()).collect() };
        self.drawn = Some(self.heat);
        cx.show_loop(&mut self.anim, frames, step);
    }
}

impl LiveMode for Aquarium {
    fn id(&self) -> &'static str {
        "aquarium"
    }
    fn title(&self) -> &'static str {
        tr!("aquarium.title")
    }
    fn subtitle(&self) -> &'static str {
        tr!("aquarium.subtitle")
    }
    fn icon(&self) -> &'static str {
        "fish"
    }
    fn owns_device_signal(&self) -> bool {
        true
    }

    fn start(&mut self, cx: &mut ModeCx) {
        self.sensors.start(cx);
        cx.timer(EVERY, 0);
    }

    fn rest(&mut self) {
        self.drawn = None;
        self.anim.clear();
    }

    fn render(&mut self, cx: &mut ModeCx) {
        self.update(cx);
        cx.publish(self.anim.frames[0].clone());
    }

    fn on_timer(&mut self, cx: &mut ModeCx, _token: u64) {
        self.sensors.sample(cx);
        cx.timer(EVERY, 0);
    }

    fn on_message(&mut self, cx: &mut ModeCx, msg: ModeMsg) {
        let Some(now) = self.sensors.take(msg) else { return };
        if let Some(cpu) = now.cpu {
            let smooth = self.cpu.map_or(cpu, |c| c * 0.7 + cpu * 0.3);
            self.cpu = Some(smooth);
            self.work = level(self.work, smooth, &WORK, 5.0);
        }
        let hottest = now.cpu_temp.into_iter().chain(now.gpu_temp).fold(0.0, f64::max);
        self.heat = level(self.heat, hottest, &HEAT, 3.0);
        let temp = if hottest > 0.0 { format!("  ·  {hottest:.0}°") } else { String::new() };
        cx.set_status(format!("CPU {:.0}%{temp}", self.cpu.unwrap_or(0.0)));
        self.render(cx);
    }

    fn device_frames(&mut self, cx: &mut ModeCx) -> Option<(Vec<Frame>, u32)> {
        self.update(cx);
        Some((self.anim.frames.to_vec(), self.anim.speed))
    }

    fn view(&self) -> ModeView {
        ModeView::Loop(self.anim.clone())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fits_the_speaker() {
        for heat in 0..4 {
            let f: Vec<_> = (0..N).map(|t| draw(heat, t).frame()).collect();
            assert_eq!(crate::protocol::encode_media(&f, 80, 9, crate::protocol::ColorDepth::Full).frames, N, "{heat}");
        }
    }

    /// `MINITOO_OUT=<folder> cargo test pictures_of -- --ignored`
    #[test]
    #[ignore]
    fn pictures_of_the_aquarium() {
        let dir = std::path::PathBuf::from(std::env::var("MINITOO_OUT").unwrap());
        for heat in 0..4 {
            draw(heat, 10 + heat * 12).frame().to_image().save(dir.join(format!("aquarium_{heat}.png"))).unwrap();
        }
    }
}
