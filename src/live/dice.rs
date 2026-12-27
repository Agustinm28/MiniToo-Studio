//! «Coin and dice» (`dice`): thrown from the app, they land on the speaker.

use super::{LiveMode, ModeCommand, ModeCx, Once};
use crate::canvas::{Align, Canvas, r};
use crate::color::Color;
use crate::fonts::FontSpec;
use crate::frame::Frame;
use std::f32::consts::{PI, TAU};

const STEP: u32 = 60;
/// frames in the air
const FLIGHT: usize = 34;
pub const MAX_DICE: usize = 3;

#[derive(Clone, Debug, PartialEq)]
enum Throw {
    /// true: heads
    Coin(bool),
    Dice(Vec<u8>),
}

impl Throw {
    fn text(&self) -> String {
        match self {
            Throw::Coin(true) => tr!("dice.heads").into(),
            Throw::Coin(false) => tr!("dice.tails").into(),
            Throw::Dice(d) if d.len() == 1 => d[0].to_string(),
            Throw::Dice(d) => format!("{} = {}", d.iter().map(u8::to_string).collect::<Vec<_>>().join(" + "), d.iter().map(|n| *n as u32).sum::<u32>()),
        }
    }
}

fn back(top: u32, bottom: u32) -> Canvas {
    let mut c = Canvas::device();
    c.vgradient(0.0, 0.0, 160.0, 128.0, Color::hex(top), Color::hex(bottom));
    c
}

fn coin(heads: bool, at: f32) -> Canvas {
    let mut c = back(0x1c2440, 0x34406c);
    let up = (PI * at).sin();
    // whole and half turns, to end on the side that came out
    let turn = (1.0 - at) * PI * 9.0 + if heads { 0.0 } else { PI };
    let flat = turn.cos();
    let (x, y, rad) = (80.0, 56.0 - 26.0 * up, 38.0 - 8.0 * up);
    let tall = (rad * flat.abs()).max(3.0);
    c.fill_ellipse(80.0 - 26.0 + 8.0 * up, 97.0, 52.0 - 16.0 * up, 6.0, Color::BLACK.with_alpha(70));
    // the edge below, the side above
    c.fill_ellipse(x - rad, y - tall + 5.0 * (1.0 - flat.abs()) + 2.0, rad * 2.0, tall * 2.0, Color::hex(0x98681c));
    c.fill_ellipse(x - rad, y - tall, rad * 2.0, tall * 2.0, Color::hex(0xf0c040));
    let part = flat.abs();
    c.stroke_ellipse(x - rad * 0.84, y - tall * 0.84, rad * 1.68, tall * 1.68, 2.0, Color::hex(0xc08c24));
    let points: Vec<(f32, f32)> = if flat > 0.0 {
        // a star for heads
        (0..10).map(|k| (TAU * k as f32 / 10.0, if k % 2 == 0 { 0.62 } else { 0.27 })).map(|(a, d)| (x + rad * d * a.sin(), y - rad * d * a.cos() * part)).collect()
    } else {
        // a 1 for tails
        [(-0.05, -0.55), (0.18, -0.55), (0.18, 0.4), (0.38, 0.4), (0.38, 0.58), (-0.32, 0.58), (-0.32, 0.4), (-0.08, 0.4), (-0.08, -0.25), (-0.3, -0.15), (-0.3, -0.35)].map(|(dx, dy)| (x + rad * dx, y + rad * dy * part)).to_vec()
    };
    c.fill_polygon(&points, Color::hex(0xa87018));
    c
}

fn dice(values: &[u8], at: f32, frame: usize) -> Canvas {
    let mut c = back(0x145038, 0x1c7850);
    let n = values.len() as f32;
    let side = (160.0 / n - 14.0).min(56.0);
    for (i, value) in values.iter().enumerate() {
        // every die lands a little after the one before
        let at = (at * (1.0 + 0.12 * (n - 1.0)) - 0.12 * i as f32).clamp(0.0, 1.0);
        let left = (1.0 - at).powi(2);
        let x = 160.0 / n * (i as f32 + 0.5) + left * 150.0;
        let y = 54.0 - (at * PI * 3.0).sin().abs() * 34.0 * (1.0 - at);
        let turn = left * TAU * 1.5;
        let shown = if at < 0.85 { ((*value as usize + frame / 3 * (i + 2)) % 6 + 1) as u8 } else { *value };
        let spot = |dx: f32, dy: f32| (x + side * (dx * turn.cos() - dy * turn.sin()), y + side * (dx * turn.sin() + dy * turn.cos()));
        c.fill_ellipse(x - side * 0.5, 54.0 + side * 0.5, side, 8.0, Color::BLACK.with_alpha(60));
        // a square with its corners cut
        let corner = [(-0.5, -0.38), (-0.38, -0.5), (0.38, -0.5), (0.5, -0.38), (0.5, 0.38), (0.38, 0.5), (-0.38, 0.5), (-0.5, 0.38)].map(|(dx, dy)| spot(dx, dy));
        c.fill_polygon(&corner.map(|(x, y)| (x, y + 3.0)), Color::hex(0xb0a898));
        c.fill_polygon(&corner, Color::hex(0xfcf8f0));
        let q = 0.26;
        let pips: &[(f32, f32)] = match shown {
            1 => &[(0.0, 0.0)],
            2 => &[(-q, -q), (q, q)],
            3 => &[(-q, -q), (0.0, 0.0), (q, q)],
            4 => &[(-q, -q), (q, -q), (-q, q), (q, q)],
            5 => &[(-q, -q), (q, -q), (0.0, 0.0), (-q, q), (q, q)],
            _ => &[(-q, -q), (q, -q), (-q, 0.0), (q, 0.0), (-q, q), (q, q)],
        };
        for (dx, dy) in pips {
            let (px, py) = spot(*dx, *dy);
            c.fill_circle(px, py, side * if shown == 1 { 0.13 } else { 0.09 }, Color::hex(if shown == 1 { 0xd83038 } else { 0x282430 }));
        }
    }
    c
}

fn frames(throw: &Throw) -> Vec<Frame> {
    (0..=FLIGHT)
        .map(|k| {
            let at = k as f32 / FLIGHT as f32;
            let mut c = match throw {
                Throw::Coin(heads) => coin(*heads, at),
                Throw::Dice(d) => dice(d, at, k),
            };
            if k == FLIGHT {
                c.text(r(0.0, 104.0, 160.0, 22.0), Align::CENTER, &throw.text(), FontSpec::bold(17.0), Color::WHITE);
            }
            c.to_frame()
        })
        .collect()
}

pub struct Dice {
    last: Throw,
    once: Once,
}

impl Default for Dice {
    fn default() -> Self {
        Dice { last: Throw::Dice(vec![5, 2]), once: Once::default() }
    }
}

impl LiveMode for Dice {
    fn id(&self) -> &'static str {
        "dice"
    }
    fn title(&self) -> &'static str {
        tr!("dice.title")
    }
    fn subtitle(&self) -> &'static str {
        tr!("dice.subtitle")
    }
    fn icon(&self) -> &'static str {
        "dice"
    }
    fn owns_device_signal(&self) -> bool {
        true
    }

    fn start(&mut self, cx: &mut ModeCx) {
        self.once.play(cx, frames(&self.last), STEP);
    }

    fn rest(&mut self) {
        self.once.clear();
    }

    fn render(&mut self, cx: &mut ModeCx) {
        self.once.publish(cx);
        cx.set_status(self.last.text());
    }

    fn on_timer(&mut self, cx: &mut ModeCx, token: u64) {
        self.once.on_timer(cx, token);
    }

    fn device_frames(&mut self, _cx: &mut ModeCx) -> Option<(Vec<Frame>, u32)> {
        self.once.device_frames()
    }

    fn command(&mut self, cx: &mut ModeCx, cmd: ModeCommand) {
        self.last = match cmd {
            ModeCommand::TossCoin => Throw::Coin(rand::random()),
            ModeCommand::RollDice(n) => Throw::Dice((0..n.clamp(1, MAX_DICE)).map(|_| rand::random_range(1..=6)).collect()),
            _ => return,
        };
        self.start(cx);
        self.render(cx);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lands_on_what_came_out() {
        let gold = [0xa8, 0x70, 0x18];
        let last = |t| frames(&t).pop().unwrap();
        // the star covers the middle; the 1 leaves the left of it free
        assert_eq!(last(Throw::Coin(true)).pixel(80, 56), gold);
        assert_eq!(last(Throw::Coin(false)).pixel(85, 56), gold);
        assert_ne!(last(Throw::Coin(false)).pixel(74, 56), gold);
        assert_eq!(last(Throw::Dice(vec![1])).pixel(80, 54), [0xd8, 0x30, 0x38]);
        assert_ne!(last(Throw::Dice(vec![6])).pixel(80, 54), [0xd8, 0x30, 0x38]);
        assert_eq!(Throw::Dice(vec![3, 4]).text(), "3 + 4 = 7");
        assert!(FLIGHT + 1 + (super::super::HOLD / STEP) as usize <= crate::protocol::MAX_FRAMES);
    }

    /// `MINITOO_OUT=<folder> cargo test pictures_of -- --ignored`
    #[test]
    #[ignore]
    fn pictures_of_the_throws() {
        let dir = std::path::PathBuf::from(std::env::var("MINITOO_OUT").unwrap());
        for (name, t) in [("heads", Throw::Coin(true)), ("tails", Throw::Coin(false)), ("two", Throw::Dice(vec![5, 2])), ("three", Throw::Dice(vec![1, 6, 3]))] {
            let f = frames(&t);
            for k in [15, FLIGHT] {
                f[k].to_image().save(dir.join(format!("dice_{name}_{k}.png"))).unwrap();
            }
        }
    }
}
