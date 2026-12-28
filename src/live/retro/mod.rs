//! Faces in the style of old games: a terminal, a shelter, a neon city, a campfire, a codec
//! call and an inventory. Each is a loop the speaker repeats; a new one goes out every minute. Over the picture go
//! a phosphor colour and the effects of an old tube, chosen for each face.

mod alone;
mod bonfire;
mod codec;
mod inventory;
mod neon;
mod shelter;
mod terminal;

pub use alone::LINE;

use super::clock::{qround, saved_city};
use super::forecast::Forecast;
use super::sysmon::{Reading, Sensors, level};
use super::{ALONE, LiveMode, ModeCommand, ModeCx, ModeMsg, ModeView, RetroView};
use crate::api::Anim;
use crate::canvas::Canvas;
use crate::color::Color;
use crate::frame::{Frame, HEIGHT, WIDTH};
use crate::protocol::SpeakerClock;
use chrono::{DateTime, Local, Timelike};
use std::time::Duration;

/// text keys; the first is the palette of the face itself
pub const COLORS: [&str; 6] = ["retro.color.own", "retro.color.green", "retro.color.amber", "retro.color.blue", "retro.color.white", "retro.color.orange"];
pub const EFFECTS: [&str; 4] = ["retro.effect.lines", "retro.effect.glow", "retro.effect.flicker", "retro.effect.glitch"];
const TINTS: [u32; 5] = [0x3cff8c, 0xffb030, 0x50d8ff, 0xf0f4ff, 0xff6a1c];

/// Timers; 0 is of the forecast.
const MINUTE: u64 = 1;
const SENSE: u64 = 2;
/// the first load needs two readings
const FIRST_SENSE: Duration = Duration::from_secs(2);
const EVERY: Duration = Duration::from_secs(10);
/// °C
const HOT: f64 = 85.0;

struct Face {
    id: &'static str,
    title: &'static str,
    subtitle: &'static str,
    icon: &'static str,
    /// frames of the loop and ms of each
    count: usize,
    step: u32,
    /// it has colours of its own; the others are always in one
    own: bool,
    weather: bool,
    effects: [bool; EFFECTS.len()],
    draw: fn(&Data, usize) -> Canvas,
}

static FACES: [Face; 7] = [
    Face { id: "terminal", title: "terminal.title", subtitle: "terminal.subtitle", icon: "terminal", count: terminal::N, step: 110, own: false, weather: true, effects: [true, true, true, false], draw: terminal::draw },
    Face { id: ALONE, title: "terminal_own.title", subtitle: "terminal_own.subtitle", icon: "terminal", count: alone::N, step: alone::STEP, own: false, weather: true, effects: [true, true, false, false], draw: alone::draw },
    Face { id: "shelter", title: "shelter.title", subtitle: "shelter.subtitle", icon: "shelter", count: shelter::N, step: 120, own: true, weather: true, effects: [true, false, false, false], draw: shelter::draw },
    Face { id: "neon", title: "neon.title", subtitle: "neon.subtitle", icon: "city", count: neon::N, step: 110, own: true, weather: true, effects: [true, true, false, true], draw: neon::draw },
    Face { id: "bonfire", title: "bonfire.title", subtitle: "bonfire.subtitle", icon: "flame", count: bonfire::N, step: 110, own: true, weather: false, effects: [false, true, false, false], draw: bonfire::draw },
    Face { id: "codec", title: "codec.title", subtitle: "codec.subtitle", icon: "radio", count: codec::N, step: 140, own: false, weather: true, effects: [true, true, false, true], draw: codec::draw },
    Face { id: "inventory", title: "inventory.title", subtitle: "inventory.subtitle", icon: "case", count: inventory::N, step: 150, own: true, weather: true, effects: [true, false, false, false], draw: inventory::draw },
];

/// What the faces show.
#[derive(Clone, Debug)]
struct Data {
    now: DateTime<Local>,
    /// WMO code, °, day
    weather: Option<(i64, i64, bool)>,
    /// %, `None` until known
    cpu: Option<f64>,
    gpu: Option<f64>,
    ram: Option<f64>,
    disk: Option<f64>,
    /// the processor or the graphics card is too hot
    hot: bool,
}

impl Data {
    fn time(&self) -> String {
        crate::i18n::clock_digits(&self.now)
    }

    fn day(&self) -> bool {
        self.weather.map_or((7..20).contains(&self.now.hour()), |w| w.2)
    }

    fn code(&self) -> i64 {
        self.weather.map_or(0, |w| w.0)
    }
}

fn rains(code: i64) -> bool {
    matches!(code, 51..=67 | 80..=82) || code >= 95
}

fn snows(code: i64) -> bool {
    matches!(code, 71..=77 | 85 | 86)
}

fn percent(v: Option<f64>) -> String {
    v.map_or("--%".into(), |v| format!("{v:.0}%"))
}

// -------------------------------------------------------------------- drawing

fn rect(c: &mut Canvas, x: i32, y: i32, w: i32, h: i32, color: u32) {
    c.fill_rect(x as f32, y as f32, w as f32, h as f32, Color::hex(color));
}

/// A drawing of letters, each `s` pixels wide, in the colours of `colors`; the rest is empty.
fn sprite(c: &mut Canvas, x: i32, y: i32, s: i32, rows: &[&str], colors: &[(u8, u32)], flip: bool) {
    for (dy, row) in rows.iter().enumerate() {
        let last = row.len() - 1;
        for (dx, k) in row.bytes().enumerate() {
            if let Some((_, color)) = colors.iter().find(|(l, _)| *l == k) {
                let dx = if flip { last - dx } else { dx };
                rect(c, x + dx as i32 * s, y + dy as i32 * s, s, s, *color);
            }
        }
    }
}

/// Rows of the digits, five bits each.
const DIGITS: [[u8; 7]; 10] = [
    [0b11111, 0b11011, 0b11011, 0b11011, 0b11011, 0b11011, 0b11111],
    [0b01100, 0b11100, 0b01100, 0b01100, 0b01100, 0b01100, 0b11110],
    [0b11111, 0b00011, 0b00011, 0b11111, 0b11000, 0b11000, 0b11111],
    [0b11111, 0b00011, 0b00011, 0b01111, 0b00011, 0b00011, 0b11111],
    [0b11011, 0b11011, 0b11011, 0b11111, 0b00011, 0b00011, 0b00011],
    [0b11111, 0b11000, 0b11000, 0b11111, 0b00011, 0b00011, 0b11111],
    [0b11111, 0b11000, 0b11000, 0b11111, 0b11011, 0b11011, 0b11111],
    [0b11111, 0b00011, 0b00011, 0b00110, 0b00110, 0b01100, 0b01100],
    [0b11111, 0b11011, 0b11011, 0b11111, 0b11011, 0b11011, 0b11111],
    [0b11111, 0b11011, 0b11011, 0b11111, 0b00011, 0b00011, 0b11111],
];

/// Width of a time in dots.
fn time_dots(text: &str) -> i32 {
    text.bytes().map(|b| if b == b':' { 2 } else { 6 }).sum::<i32>() - 1
}

/// The time centred at `x`, of dots of `s` pixels; `color` gets the number of the letter.
fn big_time(c: &mut Canvas, x: i32, y: i32, s: i32, text: &str, color: impl Fn(usize) -> u32) {
    let mut x = x - time_dots(text) * s / 2;
    for (i, b) in text.bytes().enumerate() {
        if b == b':' {
            rect(c, x, y + 2 * s, s, s, color(i));
            rect(c, x, y + 4 * s, s, s, color(i));
            x += 2 * s;
            continue;
        }
        for (dy, row) in DIGITS[(b.wrapping_sub(b'0') % 10) as usize].iter().enumerate() {
            for dx in (0..5).filter(|dx| row >> (4 - dx) & 1 == 1) {
                rect(c, x + dx * s, y + dy as i32 * s, s, s, color(i));
            }
        }
        x += 6 * s;
    }
}

// -------------------------------------------------------------------- the tube

#[derive(Clone, Copy, Debug, PartialEq)]
struct Look {
    /// index into [`COLORS`]
    color: usize,
    effects: [bool; EFFECTS.len()],
}

/// Everything in shades of one colour, the brightest nearly white.
fn tint(px: &mut [[u8; 3]], to: Color) {
    let ramp: Vec<[u8; 3]> = (0..=255)
        .map(|v| {
            let v = v as f32 / 255.0;
            let c = Color::BLACK.mix(to, v / 0.85).mix(Color::WHITE, (v - 0.85) / 0.15 * 0.45);
            [c.r, c.g, c.b]
        })
        .collect();
    for p in px {
        let [r, g, b] = p.map(u32::from);
        // a pure colour would come out too dark by its weight alone
        let weight = (r * 30 + g * 59 + b * 11) / 100;
        *p = ramp[((weight + r.max(g).max(b)) / 2) as usize];
    }
}

/// Some bands of the picture jump aside for a moment, twice a loop.
fn glitch(px: &mut [[u8; 3]], t: usize, count: usize) {
    let at = [count * 3 / 10, count * 7 / 10].into_iter().find_map(|from| t.checked_sub(from).filter(|k| *k < 3));
    let Some(k) = at else { return };
    for band in 0..3 {
        let n = t * 8 + band;
        let top = (super::atmosphere::rnd(n) * 112.0) as usize;
        let by = (super::atmosphere::rnd(n + 4000) * 9.0) as usize + 3 - k;
        for y in top..(top + 5 + band * 4).min(HEIGHT) {
            let row = &mut px[y * WIDTH..(y + 1) * WIDTH];
            if band % 2 == 0 { row.rotate_left(by) } else { row.rotate_right(by) }
        }
    }
}

/// Light around what is bright.
fn glow(px: &mut [[u8; 3]]) {
    const R: usize = 2;
    let blur = |src: &[[u8; 3]], stride: usize, lines: usize, line: usize, len: usize| {
        let mut out = vec![[0u8; 3]; src.len()];
        for l in 0..lines {
            for i in 0..len {
                let (from, to) = (i.saturating_sub(R), (i + R).min(len - 1));
                let mut sum = [0u32; 3];
                for k in from..=to {
                    let p = src[l * line + k * stride];
                    (0..3).for_each(|c| sum[c] += p[c] as u32);
                }
                out[l * line + i * stride] = sum.map(|v| (v / (2 * R as u32 + 1)) as u8);
            }
        }
        out
    };
    let soft = blur(&blur(px, 1, HEIGHT, WIDTH, WIDTH), WIDTH, WIDTH, 1, HEIGHT);
    for (p, s) in px.iter_mut().zip(soft) {
        *p = std::array::from_fn(|c| p[c].saturating_add((s[c] as u32 * 45 / 100) as u8));
    }
}

fn finish(canvas: &Canvas, look: Look, t: usize, count: usize) -> Frame {
    let mut px: Vec<[u8; 3]> = canvas.to_frame().rgb().as_chunks::<3>().0.to_vec();
    if let Some(to) = look.color.checked_sub(1) {
        tint(&mut px, Color::hex(TINTS[to]));
    }
    let [lines, glows, flickers, glitches] = look.effects;
    if glitches {
        glitch(&mut px, t, count);
    }
    if glows {
        glow(&mut px);
    }
    // of two strengths only, or no frame would be like another and all of them too big
    let dim = if flickers && matches!(t * 7 % 23, 0 | 1 | 9) { 88 } else { 100 };
    for (i, p) in px.iter_mut().enumerate() {
        let part = if lines && i / WIDTH % 3 == 2 { dim * 62 / 100 } else { dim };
        *p = p.map(|v| {
            let v = (v as u32 * part / 100) as u8;
            v & 0xf8 | v >> 5
        });
    }
    Frame::from_rgb(px.into_iter().flatten().collect())
}

// -------------------------------------------------------------------- the mode

pub struct Retro {
    face: &'static Face,
    weather: Forecast,
    sensors: Sensors,
    reading: Reading,
    /// smoothed, %
    cpu: Option<f64>,
    gpu: Option<f64>,
    hot: usize,
    look: Look,
    /// there is a city for the weather
    city: bool,
    /// what the face of the speaker types, or empty for its own
    line: String,
    /// what the speaker has to know of the face it runs by itself
    told: String,
    /// what the loop below was drawn for
    drawn: String,
    anim: Anim,
}

impl Retro {
    pub fn all() -> impl Iterator<Item = Box<dyn LiveMode>> {
        FACES.iter().map(|f| Box::new(Retro::new(f)) as Box<dyn LiveMode>)
    }

    fn new(face: &'static Face) -> Retro {
        Retro {
            face,
            weather: Forecast::default(),
            sensors: Sensors::default(),
            reading: Reading::default(),
            cpu: None,
            gpu: None,
            hot: 0,
            look: Look { color: !face.own as usize, effects: face.effects },
            city: false,
            line: String::new(),
            told: String::new(),
            drawn: String::new(),
            anim: Anim::default(),
        }
    }

    fn alone(&self) -> bool {
        self.face.id == ALONE
    }

    /// The speaker keeps the time by itself: only a new look matters, and the time once a day or
    /// when the time zone changes. Until it has the face it gets a film of every minute.
    fn tell(&mut self, cx: &mut ModeCx) {
        let saved = !cx.settings.string(&format!("{ALONE}/onSpeaker"), "").is_empty();
        let told = format!(
            "{} {:?} {} {} {} {} {}",
            cx.now().format(if saved { "%Y%m%d%z" } else { "%Y%m%d%H%M%z" }),
            self.look,
            self.city,
            self.line,
            crate::i18n::current().code,
            crate::i18n::twelve_hours(),
            crate::i18n::date_pattern(),
        );
        if self.told != told {
            self.told = told;
            cx.device_frames_changed();
        }
    }

    fn data(&self, now: DateTime<Local>) -> Data {
        let r = &self.reading;
        Data {
            now,
            weather: self.weather.now().map(|w| (w.code, qround(w.temp), w.is_day)),
            cpu: self.cpu,
            gpu: self.gpu,
            ram: (r.mem_total > 0.0).then(|| r.mem_used / r.mem_total * 100.0),
            disk: crate::platform::disk_used().map(|v| v * 100.0),
            hot: self.hot > 0,
        }
    }

    fn update(&mut self, cx: &mut ModeCx) {
        let now = cx.now();
        self.city = saved_city(cx.settings).is_some();
        // the loads alone wait for the next minute
        let key = format!(
            "{:?} {:?} {:?} {} {} {} {} {} {} {}",
            (now.date_naive(), now.hour(), now.minute()),
            self.weather.now().map(|w| (w.code, qround(w.temp), w.is_day)),
            self.look,
            self.cpu.is_some(),
            self.hot,
            self.city,
            self.line,
            crate::i18n::current().code,
            crate::i18n::twelve_hours(),
            crate::i18n::date_pattern(),
        );
        if self.drawn != key {
            self.drawn = key;
            let data = self.data(now);
            if self.alone() {
                let frames = alone::frames(&data, self.city, &self.line, self.look);
                self.anim = Anim { frames: frames.into(), speed: self.face.step, revision: self.anim.revision + 1 };
                return;
            }
            let frames = (0..self.face.count).map(|t| finish(&(self.face.draw)(&data, t), self.look, t, self.face.count)).collect();
            cx.show_loop(&mut self.anim, frames, self.face.step);
        }
    }
}

impl LiveMode for Retro {
    fn id(&self) -> &'static str {
        self.face.id
    }
    fn title(&self) -> &'static str {
        tr!(self.face.title)
    }
    fn subtitle(&self) -> &'static str {
        tr!(self.face.subtitle)
    }
    fn icon(&self) -> &'static str {
        self.face.icon
    }
    fn owns_device_signal(&self) -> bool {
        true
    }

    fn start(&mut self, cx: &mut ModeCx) {
        let color = cx.settings.int_in(&format!("{}/color", self.face.id), !self.face.own as i64, !self.face.own as i64, COLORS.len() as i64 - 1);
        self.look.color = color as usize;
        for (i, on) in self.look.effects.iter_mut().enumerate() {
            *on = cx.settings.bool(&format!("{}/effect{i}", self.face.id), self.face.effects[i]);
        }
        if self.face.weather {
            self.weather.start(cx);
        }
        if self.alone() {
            self.line = cx.settings.string(&format!("{ALONE}/line"), "");
        } else {
            self.sensors.start(cx);
            cx.timer(FIRST_SENSE, SENSE);
        }
        cx.timer(Duration::ZERO, MINUTE);
    }

    fn rest(&mut self) {
        self.drawn.clear();
        self.anim.clear();
    }

    fn render(&mut self, cx: &mut ModeCx) {
        self.update(cx);
        if self.alone() {
            self.tell(cx);
        }
        // the first ones may still be empty
        cx.publish(self.anim.frames[self.anim.frames.len() * 3 / 5].clone());
        if !self.face.weather {
            cx.set_status(crate::i18n::time_hm(&cx.now()));
        }
    }

    fn on_timer(&mut self, cx: &mut ModeCx, token: u64) {
        match token {
            MINUTE => {
                let into = cx.now().second() as u64 * 1000 + cx.now().timestamp_subsec_millis() as u64;
                cx.timer(Duration::from_millis(60_005 - into.min(60_000)), MINUTE);
            }
            SENSE => {
                self.sensors.sample(cx);
                cx.timer(EVERY, SENSE);
                return;
            }
            _ => self.weather.on_timer(cx, token),
        }
        self.render(cx);
    }

    fn on_message(&mut self, cx: &mut ModeCx, msg: ModeMsg) {
        if !Sensors::owns(&msg) {
            self.weather.on_message(cx, msg);
        } else if let Some(now) = self.sensors.take(msg) {
            let smooth = |old: Option<f64>, new: Option<f64>| new.map(|n| old.map_or(n, |o| o * 0.6 + n * 0.4)).or(old);
            self.cpu = smooth(self.cpu, now.cpu);
            self.gpu = smooth(self.gpu, now.gpu);
            let hottest = now.cpu_temp.into_iter().chain(now.gpu_temp).fold(0.0, f64::max);
            self.hot = level(self.hot, hottest, &[HOT], 5.0);
            self.reading = now;
        }
        self.render(cx);
    }

    fn device_frames(&mut self, cx: &mut ModeCx) -> Option<(Vec<Frame>, u32)> {
        self.update(cx);
        Some((self.anim.frames.to_vec(), self.anim.speed))
    }

    fn speaker_clock(&self) -> Option<SpeakerClock> {
        self.alone().then(|| alone::clock(&Local::now().naive_local(), self.city, &self.line, self.look))
    }

    fn command(&mut self, cx: &mut ModeCx, cmd: ModeCommand) {
        match cmd {
            ModeCommand::RetroColor(i) => {
                self.look.color = i.clamp(!self.face.own as usize, COLORS.len() - 1);
                cx.settings.set_int(&format!("{}/color", self.face.id), self.look.color as i64);
            }
            ModeCommand::RetroEffect(i, on) if i < EFFECTS.len() => {
                self.look.effects[i] = on;
                cx.settings.set_bool(&format!("{}/effect{i}", self.face.id), on);
            }
            ModeCommand::RetroLine(line) if self.alone() => {
                let line: String = line.trim().chars().take(alone::LINE).collect();
                self.line = line.trim_end().to_string();
                cx.settings.set_string(&format!("{ALONE}/line"), &self.line);
            }
            _ => return,
        }
        self.render(cx);
    }

    fn view(&self) -> ModeView {
        ModeView::Retro(RetroView { anim: self.anim.clone(), color: self.look.color, own: self.face.own, effects: self.look.effects, weather: self.face.weather, alone: self.alone(), line: self.line.clone() })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;

    fn data(hour: u32, code: i64, load: f64) -> Data {
        let now = Local.with_ymd_and_hms(2026, 11, 5, hour, 34, 0).unwrap();
        Data { now, weather: Some((code, 25, (7..20).contains(&hour))), cpu: Some(load), gpu: Some(load / 2.0), ram: Some(61.0), disk: Some(74.0), hot: load > 90.0 }
    }

    /// All colours and effects on, which is the most there can be.
    #[test]
    fn fit_the_speaker() {
        let look = Look { color: 0, effects: [true; 4] };
        std::thread::scope(|s| {
            for f in &FACES {
                s.spawn(move || {
                    for d in [data(23, 63, 97.0), data(12, 73, 30.0)] {
                        let frames: Vec<_> = (0..f.count).map(|t| finish(&(f.draw)(&d, t), look, t, f.count)).collect();
                        let sent = crate::protocol::encode_media(&frames, f.step, 9, crate::protocol::ColorDepth::Full);
                        println!("{} {} KB", f.id, sent.payload.len() / 1024);
                        assert_eq!(sent.frames, f.count, "{}", f.id);
                    }
                });
            }
        });
    }

    #[test]
    fn nothing_known_yet() {
        let mut d = data(1, 0, 0.0);
        (d.weather, d.cpu, d.gpu, d.ram, d.disk) = (None, None, None, None, None);
        for f in &FACES {
            (0..f.count).step_by(7).for_each(|t| drop((f.draw)(&d, t)));
        }
    }

    #[test]
    fn one_colour() {
        let mut px = vec![[0, 0, 0], [255, 0, 0], [255, 255, 255]];
        tint(&mut px, Color::hex(TINTS[0]));
        assert_eq!(px[0], [0, 0, 0]);
        assert!(px[1][1] > px[1][0] && px[2][1] > px[1][1], "{px:?}");
    }

    /// `MINITOO_OUT=<folder> cargo test pictures_of -- --ignored`
    #[test]
    #[ignore]
    fn pictures_of_the_retro_faces() {
        let dir = std::path::PathBuf::from(std::env::var("MINITOO_OUT").unwrap());
        crate::i18n::set_language(&std::env::var("MINITOO_LANG").unwrap_or("en".into()));
        // each row a face: three moments, another hour and weather, and in orange
        let mut sheet = image::RgbImage::new(5 * 164, FACES.len() as u32 * 132);
        for (row, f) in FACES.iter().enumerate() {
            let own = Look { color: !f.own as usize, effects: f.effects };
            let (a, b) = (data(12, 2, 40.0), data(23, 63, 97.0));
            let n = f.count;
            for (col, (d, look, t)) in [(&a, own, n / 5), (&a, own, n / 2), (&a, own, n * 9 / 10), (&b, own, n / 2 + 3), (&b, Look { color: 5, ..own }, n * 7 / 10 + 1)].into_iter().enumerate() {
                let img = finish(&(f.draw)(d, t), look, t, n).to_image();
                image::imageops::replace(&mut sheet, &img, col as i64 * 164, row as i64 * 132);
            }
        }
        for (col, (d, color)) in [(data(12, 2, 40.0), 1), (data(23, 63, 97.0), 2), (data(9, 73, 0.0), 5)].into_iter().enumerate() {
            let all = alone::frames(&d, true, ["", "¡mañana café! :)", "0123456789012345678"][col], Look { color, effects: [true, true, false, false] });
            image::imageops::replace(&mut sheet, &all[[20, 50, 40][col]].to_image(), col as i64 * 164, 132);
        }
        sheet.save(dir.join("retro.png")).unwrap();
    }
}
