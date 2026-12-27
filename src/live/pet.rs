//! «Pet» (`pet`): a cat that lives on the speaker. It sleeps when nobody uses the computer, sweats
//! with the graphics card at full, dances to music and jumps at notifications. Each mood is a loop
//! the speaker repeats.

use super::atmosphere::{Picture, of, star_field, H, N, W};
use super::sysmon::{Sensors, level};
use super::{LiveMode, ModeCx, ModeMsg, ModeView};
use crate::api::Anim;
use crate::color::Color;
use crate::frame::Frame;
use std::f32::consts::TAU;
use std::time::{Duration, Instant};

const EVERY: Duration = Duration::from_secs(2);
/// without keys or mouse, seconds
const SLEEPS_AFTER: u64 = 300;
/// the graphics card works hard from here on, %
const HOT: [f64; 1] = [85.0];
/// after the card of the notification
const SCARED: Duration = Duration::from_secs(5);

#[derive(Clone, Copy, Debug, Default, PartialEq)]
enum Mood {
    #[default]
    Calm,
    Asleep,
    Hot,
    Dancing,
    Scared,
}

impl Mood {
    fn step(self) -> u32 {
        match self {
            Mood::Asleep => 130,
            Mood::Calm => 100,
            Mood::Hot => 75,
            Mood::Dancing | Mood::Scared => 60,
        }
    }

    fn text(self) -> &'static str {
        match self {
            Mood::Calm => tr!("pet.calm"),
            Mood::Asleep => tr!("pet.asleep"),
            Mood::Hot => tr!("pet.hot"),
            Mood::Dancing => tr!("pet.dancing"),
            Mood::Scared => tr!("pet.scared"),
        }
    }
}

/// `#` of a small drawing.
fn stamp(p: &mut Picture, rows: &[&str], x: f32, y: f32, c: Color, part: f32) {
    for (dy, row) in rows.iter().enumerate() {
        for (dx, _) in row.bytes().enumerate().filter(|(_, k)| *k == b'#') {
            p.dot(x + dx as f32, y + dy as f32, c, part);
        }
    }
}

const FUR: u32 = 0xf0a04c;
const STRIPE: u32 = 0xc87830;
const PALE: u32 = 0xffe4c0;
const DARK: u32 = 0x2c1c20;

fn ears(p: &mut Picture, x: f32, y: f32, up: f32) {
    for side in [-1.0, 1.0] {
        for k in 0..7 {
            for w in 0..=(k * 3 / 4) {
                let c = if k > 2 && (1..k * 3 / 4).contains(&w) { 0xf0908c } else { FUR };
                p.dot(x + side * (11.0 - w as f32), y - 7.0 - up + k as f32, Color::hex(c), 1.0);
            }
        }
    }
}

fn head(p: &mut Picture, x: f32, y: f32, mood: Mood, t: usize) {
    ears(p, x, y, if mood == Mood::Scared { 9.0 } else { 7.0 });
    p.oval(x, y, 13.0, 9.5, Color::hex(FUR));
    for dx in [-3.0, 0.0, 3.0] {
        for dy in 0..3 {
            p.dot(x + dx, y - 9.0 + dy as f32, Color::hex(STRIPE), 1.0);
        }
    }
    p.oval(x, y + 4.0, 6.0, 4.2, Color::hex(PALE));
    let dark = Color::hex(DARK);
    for side in [-1.0f32, 1.0] {
        let ex = x + side * 6.0;
        let blink = mood == Mood::Calm && (matches!(t, 14..=15 | 44..=45));
        match mood {
            // shut, pleased
            Mood::Asleep | Mood::Dancing => {
                let bend = if mood == Mood::Dancing { -1.0 } else { 1.0 };
                for (dx, dy) in [(-2.0, 0.0), (-1.0, bend), (0.0, bend), (1.0, bend), (2.0, 0.0)] {
                    p.dot(ex + dx, y - 1.0 + dy, dark, 1.0);
                }
            }
            _ if blink => (-2..=1).for_each(|dx| p.dot(ex + dx as f32, y, dark, 1.0)),
            Mood::Scared => {
                p.oval(ex, y - 1.0, 3.6, 4.0, Color::WHITE);
                p.oval(ex, y - 1.0, 1.2, 1.4, dark);
            }
            Mood::Hot => {
                for (dx, dy) in [(-2.0, -2.0), (-1.0, -1.0), (0.0, 0.0), (-1.0, 1.0), (-2.0, 2.0)] {
                    p.dot(ex - side * dx, y - 1.0 + dy, dark, 1.0);
                }
                p.oval(ex + side * 1.5, y + 4.0, 2.2, 1.4, Color::hex(0xf07060));
            }
            Mood::Calm => {
                let look = if (20..40).contains(&t) { 1.0 } else { 0.0 };
                p.oval(ex + look, y - 1.0, 1.9, 2.6, dark);
                p.dot(ex + look - 1.0, y - 2.0, Color::WHITE, 1.0);
            }
        }
        // whiskers
        for k in 0..4 {
            for dy in [0.0, 2.0] {
                p.dot(x + side * (11.0 + k as f32), y + 3.0 + dy + (dy - 1.0) * k as f32 * 0.25, Color::hex(PALE), 0.8);
            }
        }
    }
    stamp(p, &["###", ".#."], x - 1.0, y + 1.0, Color::hex(0xe0647c), 1.0);
    match mood {
        Mood::Scared => p.oval(x, y + 5.5, 1.6, 2.2, dark),
        Mood::Hot => {
            stamp(p, &["#####"], x - 2.0, y + 4.0, dark, 1.0);
            let long = 3 + (t / 4 % 2);
            (0..long).for_each(|k| stamp(p, &["###"], x - 1.0, y + 5.0 + k as f32, Color::hex(0xf0607c), 1.0));
        }
        _ => stamp(p, &["#..#..#", ".##.##."], x - 3.0, y + 3.0, dark, 1.0),
    }
}

fn draw(mood: Mood, t: usize) -> Picture {
    let at = t as f32 / N as f32;
    let (top, bottom, floor) = match mood {
        Mood::Calm => (0x8cc8dc, 0xc8e4e0, 0xb08058),
        Mood::Asleep => (0x10142c, 0x20284c, 0x2c2438),
        Mood::Hot => (0x7c2418, 0xf08838, 0x783c24),
        Mood::Dancing => (0x2c1450, 0x7c2c88, 0x3c1c60),
        Mood::Scared => (0x6c6c84, 0xb0b0c0, 0x605868),
    };
    let mut p = Picture::sky(Color::hex(top), Color::hex(bottom));
    if mood == Mood::Dancing {
        // lights
        for (i, c) in [0xff50a0, 0x50d8ff, 0xffe050].into_iter().enumerate() {
            let to = 40.0 + 34.0 * (TAU * (at + i as f32 / 3.0)).sin();
            for y in 0..52 {
                let mid = 14.0 + i as f32 * 26.0 + (to - 14.0 - i as f32 * 26.0) * y as f32 / 52.0;
                for x in 0..W {
                    if (x as f32 - mid).abs() < 1.0 + y as f32 * 0.13 {
                        p.dot(x as f32, y as f32, Color::hex(c), 0.28);
                    }
                }
            }
        }
    }
    if mood == Mood::Asleep {
        star_field(&mut p, 24, 34.0, t);
        p.oval(66.0, 12.0, 6.0, 6.0, Color::hex(0xf4ecc4));
        p.oval(69.0, 10.0, 5.4, 5.4, Color::hex(0x141830));
    }
    p.ground(|_| 54.0, Color::hex(floor));
    let fur = Color::hex(FUR);
    if mood == Mood::Asleep {
        // rolled up on a cushion
        p.oval(40.0, 56.0, 27.0, 5.0, Color::hex(0x5c4c94));
        let breath = (TAU * 2.0 * at).sin();
        p.oval(45.0, 45.0, 19.0, 9.5 + 0.8 * breath, fur);
        for dx in [0.0, 5.0, 10.0] {
            (0..4).for_each(|k| p.dot(44.0 + dx, 37.0 + k as f32 - 0.5 * breath, Color::hex(STRIPE), 1.0));
        }
        head(&mut p, 26.0, 46.0, mood, t);
        for k in 0..26 {
            let x = 62.0 - k as f32;
            p.oval(x, 53.0, 1.6, 1.8, Color::hex(if k / 4 % 2 == 0 { FUR } else { STRIPE }));
        }
        for i in 0..3 {
            let way = (at + i as f32 / 3.0).fract();
            let rows: &[&str] = if i == 1 { &["#####", "...#.", "..#..", ".#...", "#####"] } else { &["####", "..#.", ".#..", "####"] };
            stamp(&mut p, rows, 34.0 + way * 14.0 + 2.0 * (TAU * way).sin(), 32.0 - way * 28.0, Color::WHITE, (way * 6.0).min((1.0 - way) * 2.0).min(1.0));
        }
        return p;
    }
    let beat = (TAU * 6.0 * at).sin();
    let (dx, up) = match mood {
        Mood::Dancing => (5.0 * (TAU * 3.0 * at).sin(), 4.0 * beat.abs()),
        Mood::Scared => (((t % 4) as f32 - 1.5) * 0.7, 9.0 * (1.0 - ((t % 30) as f32 / 7.0 - 1.0).powi(2)).max(0.0)),
        Mood::Hot => (0.0, 0.6 * (TAU * 10.0 * at).sin()),
        _ => (0.0, 0.7 * (TAU * 2.0 * at).sin()),
    };
    let (x, y) = (40.0 + dx, 54.0 - if mood == Mood::Hot { 0.0 } else { up });
    p.oval(40.0, 56.0, 15.0, 2.2, Color::hex(floor).darker(1.5));
    // the tail
    for k in 0..22 {
        let f = k as f32;
        let sway = match mood {
            Mood::Scared => 0.0,
            Mood::Dancing => 5.0 * beat * f / 22.0,
            _ => 3.0 * (TAU * (at + f / 40.0)).sin() * f / 22.0,
        };
        let wide = if mood == Mood::Scared { 3.0 } else { 1.7 };
        p.oval(x + 11.0 + (f * 0.45).min(7.0) + sway, y - 3.0 - f * 0.95, wide, wide, Color::hex(if k / 4 % 2 == 0 { FUR } else { STRIPE }));
    }
    p.oval(x, y - 9.0, 12.0, 10.0, fur);
    p.oval(x, y - 6.0, 6.5, 7.0, Color::hex(PALE));
    for side in [-1.0, 1.0] {
        let lift = if mood == Mood::Dancing { (3.0 * side * beat).max(0.0) } else { 0.0 };
        p.oval(x + side * 6.0, y - lift, 4.2, 2.4, Color::hex(PALE));
        if mood == Mood::Dancing {
            (0..7).for_each(|k| p.oval(x + side * (10.0 + k as f32), y - 13.0 - k as f32 * (0.5 + side * beat * 0.6), 1.8, 1.8, fur));
        }
        for k in 0..3 {
            p.dot(x + side * 11.0 - side * k as f32, y - 10.0, Color::hex(STRIPE), 1.0);
            p.dot(x + side * 11.0 - side * k as f32, y - 6.0, Color::hex(STRIPE), 1.0);
        }
    }
    let tilt = if mood == Mood::Dancing { 2.0 * (TAU * 3.0 * at).cos() } else { 0.0 };
    head(&mut p, x + tilt, 54.0 - up - 24.0, mood, t);
    match mood {
        Mood::Hot => {
            for i in 0..6 {
                let way = (of(i, 60) + 3.0 * at).fract();
                let side = if i % 2 == 0 { -1.0 } else { 1.0 };
                stamp(&mut p, &[".#.", "###", "###", ".#."], 39.0 + side * (13.0 + of(i, 61) * 5.0 + way * 7.0), 18.0 + way * way * 32.0, Color::hex(0x9ce4ff), 1.0);
            }
            // hot air
            for i in 0..10 {
                let way = (of(i, 62) + at).fract();
                let x = of(i, 63) * W as f32 + 2.0 * (TAU * (way * 2.0)).sin();
                (0..4).for_each(|k| p.dot(x, H as f32 - 8.0 - way * 56.0 + k as f32, Color::hex(0xffd070), 0.5 * (1.0 - way)));
            }
        }
        Mood::Dancing => {
            for i in 0..5 {
                let way = (of(i, 64) + at).fract();
                let x = [6.0, 15.0, 60.0, 69.0, 74.0][i] + 2.0 * (TAU * way * 2.0).sin();
                let c = Color::hex([0xffe050, 0x70f0c0, 0xff80b0][i % 3]);
                stamp(&mut p, &["..###", "..#.#", "..#..", "###..", "###.."], x - 2.0, 48.0 - way * 46.0, c, (way * 5.0).min((1.0 - way) * 4.0).min(1.0));
            }
        }
        Mood::Scared if t % 30 < 22 => {
            for x in [8.0, 66.0] {
                stamp(&mut p, &["####", "####", "####", "####", ".##.", ".##.", "....", ".##.", ".##."], x, 9.0, Color::hex(0xffe040), 1.0);
            }
        }
        _ => {}
    }
    p
}

/// What the cat notices besides the sensors.
struct Around {
    /// seconds without keys or mouse
    idle: u64,
    music: bool,
}

#[derive(Default)]
pub struct Pet {
    sensors: Sensors,
    /// smoothed load of the graphics card, %
    gpu: f64,
    hot: usize,
    around: Option<Around>,
    asking: bool,
    scared_until: Option<Instant>,
    mood: Mood,
    anim: Anim,
}

impl Pet {
    fn mood_now(&self) -> Mood {
        let (idle, music) = self.around.as_ref().map_or((0, false), |a| (a.idle, a.music));
        if self.scared_until.is_some_and(|t| Instant::now() < t) {
            Mood::Scared
        } else if self.hot > 0 {
            Mood::Hot
        } else if music {
            Mood::Dancing
        } else if idle >= SLEEPS_AFTER {
            Mood::Asleep
        } else {
            Mood::Calm
        }
    }

    fn update(&mut self, cx: &mut ModeCx) {
        let mood = self.mood_now();
        if mood != self.mood || self.anim.frames.is_empty() {
            self.mood = mood;
            cx.show_loop(&mut self.anim, (0..N).map(|t| draw(mood, t).frame()).collect(), mood.step());
        }
        cx.set_status(mood.text());
    }

    fn look_around(&mut self, cx: &mut ModeCx) {
        if std::mem::replace(&mut self.asking, true) {
            return;
        }
        #[cfg(target_os = "linux")]
        cx.spawn(async {
            let music = super::nowplaying::mpris::poll(None).await.1.ok().flatten().is_some_and(|p| p.playing());
            Box::new(Around { idle: crate::platform::idle_seconds(), music }) as ModeMsg
        });
        #[cfg(not(target_os = "linux"))]
        cx.spawn_blocking(|| {
            #[cfg(windows)]
            let music = !super::smtc::players().0.is_empty();
            #[cfg(not(windows))]
            let music = false;
            Box::new(Around { idle: crate::platform::idle_seconds(), music }) as ModeMsg
        });
    }
}

impl LiveMode for Pet {
    fn id(&self) -> &'static str {
        "pet"
    }
    fn title(&self) -> &'static str {
        tr!("pet.title")
    }
    fn subtitle(&self) -> &'static str {
        tr!("pet.subtitle")
    }
    fn icon(&self) -> &'static str {
        "paw"
    }
    fn owns_device_signal(&self) -> bool {
        true
    }

    fn start(&mut self, cx: &mut ModeCx) {
        self.asking = false;
        self.sensors.start(cx);
        self.look_around(cx);
        cx.timer(EVERY, 0);
    }

    fn rest(&mut self) {
        self.anim.clear();
    }

    fn render(&mut self, cx: &mut ModeCx) {
        self.update(cx);
        cx.publish(self.anim.frames[0].clone());
    }

    fn on_timer(&mut self, cx: &mut ModeCx, _token: u64) {
        self.sensors.sample(cx);
        self.look_around(cx);
        self.render(cx);
        cx.timer(EVERY, 0);
    }

    fn on_message(&mut self, cx: &mut ModeCx, msg: ModeMsg) {
        match msg.downcast::<Around>() {
            Ok(a) => {
                self.asking = false;
                self.around = Some(*a);
            }
            Err(msg) => {
                let Some(now) = self.sensors.take(msg) else { return };
                self.gpu = self.gpu * 0.7 + now.gpu.unwrap_or(0.0) * 0.3;
                self.hot = level(self.hot, self.gpu, &HOT, 15.0);
            }
        }
        self.render(cx);
    }

    fn on_notification(&mut self, cx: &mut ModeCx, card: Duration) {
        self.scared_until = Some(Instant::now() + card + SCARED);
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

    const ALL: [Mood; 5] = [Mood::Calm, Mood::Asleep, Mood::Hot, Mood::Dancing, Mood::Scared];

    #[test]
    fn moods() {
        let mut p = Pet { around: Some(Around { idle: 999, music: false }), ..Default::default() };
        assert_eq!(p.mood_now(), Mood::Asleep);
        p.around = Some(Around { idle: 999, music: true });
        assert_eq!(p.mood_now(), Mood::Dancing);
        p.hot = 1;
        assert_eq!(p.mood_now(), Mood::Hot);
        p.scared_until = Some(Instant::now() + SCARED);
        assert_eq!(p.mood_now(), Mood::Scared);
        for m in ALL {
            let f: Vec<_> = (0..N).map(|t| draw(m, t).frame()).collect();
            assert_eq!(crate::protocol::encode_media(&f, m.step(), 9, crate::protocol::ColorDepth::Full).frames, N, "{m:?}");
        }
    }

    /// `MINITOO_OUT=<folder> cargo test pictures_of -- --ignored`
    #[test]
    #[ignore]
    fn pictures_of_the_pet() {
        let dir = std::path::PathBuf::from(std::env::var("MINITOO_OUT").unwrap());
        for m in ALL {
            draw(m, 7).frame().to_image().save(dir.join(format!("pet_{m:?}.png"))).unwrap();
        }
    }
}
