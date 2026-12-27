//! «Living window» (`window`): a landscape under the real sky of the city chosen in the clock. A
//! loop the speaker repeats; a new one goes out when the weather changes or the sun has moved.

use super::atmosphere::{Picture, drops, flakes, of, rnd, star_field, H, N, STEP, W};
use super::clock::saved_city;
use super::forecast::Forecast;
use super::{City, LiveMode, ModeCx, ModeMsg, ModeView};
use crate::api::Anim;
use crate::color::Color;
use crate::frame::Frame;
use chrono::{DateTime, Datelike, Local, Timelike, Utc};
use std::f32::consts::TAU;

#[derive(Clone, Copy, Debug, PartialEq)]
enum Sky {
    Clear,
    Clouds,
    Overcast,
    Fog,
    Rain,
    Snow,
    Storm,
}

impl Sky {
    /// Of a WMO weather code.
    fn of(code: i64) -> Sky {
        match code {
            1 | 2 => Sky::Clouds,
            3 => Sky::Overcast,
            45 | 48 => Sky::Fog,
            51..=67 | 80..=82 => Sky::Rain,
            71..=77 | 85 | 86 => Sky::Snow,
            c if c >= 95 => Sky::Storm,
            _ => Sky::Clear,
        }
    }
}

/// What is drawn, in steps: a new one is a new transfer.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Look {
    sky: Sky,
    /// height of the sun, degrees
    sun: i32,
    /// where the sun is, or at night the moon, in points
    x: i32,
}

/// Height of the sun and the angle it has gone past noon, in degrees.
// ponytail: without the equation of time, so up to 16 minutes off
fn sun(now: DateTime<Utc>, lat: f32, lon: f32) -> (f32, f32) {
    let tilt = -(23.44f32.to_radians()) * (TAU * (now.ordinal() as f32 + 10.0) / 365.24).cos();
    let hours = now.num_seconds_from_midnight() as f32 / 3600.0 + lon / 15.0;
    let past = ((hours - 12.0) * 15.0 + 180.0).rem_euclid(360.0) - 180.0;
    let lat = lat.to_radians();
    let height = (lat.sin() * tilt.sin() + lat.cos() * tilt.cos() * past.to_radians().cos()).asin();
    (height.to_degrees(), past)
}

fn look(now: DateTime<Local>, city: Option<&City>, code: i64) -> Look {
    // without a city the sun follows the time zone, over the equator
    let (lat, lon) = city.map_or((0.0, now.offset().local_minus_utc() as f32 / 240.0), |c| (c.lat as f32, c.lon as f32));
    let (height, past) = sun(now.to_utc(), lat, lon);
    let sun = ((height / 3.0).round() as i32 * 3).max(-18);
    let past = if sun < 0 { (past + 360.0).rem_euclid(360.0) - 180.0 } else { past };
    Look { sky: Sky::of(code), sun, x: 40 + (past / 110.0 * 6.0).round() as i32 * 6 }
}

fn cloud(p: &mut Picture, x: f32, y: f32, size: f32, c: Color) {
    for (dx, dy, k) in [(-5.0, 1.0, 0.7), (0.0, -1.0, 1.0), (5.5, 1.0, 0.75)] {
        p.oval(x + dx * size, y + dy * size, 5.0 * k * size, 3.4 * k * size, c);
    }
}

fn draw(l: Look, t: usize) -> Picture {
    let at = t as f32 / N as f32;
    let h = l.sun as f32;
    // height of the sun, colour above and at the horizon
    let stops = [(-18.0, 0x04061a, 0x141a3c), (-6.0, 0x1a2250, 0x6a4a78), (0.0, 0x3a4a88, 0xff9858), (9.0, 0x4a86cc, 0xffd8a0), (21.0, 0x2c78c8, 0x98ccf0)];
    let k = stops.windows(2).position(|w| h < w[1].0).unwrap_or(stops.len() - 2);
    let (a, b) = (stops[k], stops[k + 1]);
    let part = ((h - a.0) / (b.0 - a.0)).clamp(0.0, 1.0);
    let light = ((h + 10.0) / 22.0).clamp(0.12, 1.0);
    let dim = |c: u32| Color::BLACK.mix(Color::hex(c), light);
    let dull = match l.sky {
        Sky::Clear => 0.0,
        Sky::Clouds => 0.15,
        Sky::Storm => 0.9,
        _ => 0.75,
    };
    let grey = dim(if l.sky == Sky::Storm { 0x3c4456 } else { 0x8894a4 });
    let at_sky = |x: u32, y: u32| Color::hex(x).mix(Color::hex(y), part).mix(grey, dull);
    let mut p = Picture::sky(at_sky(a.1, b.1), at_sky(a.2, b.2));
    if h < -5.0 && dull < 0.5 {
        star_field(&mut p, 45, 40.0, t);
    }
    if dull < 0.5 {
        let x = l.x as f32;
        if h >= 0.0 {
            let y = (42.0 - h * 0.5).max(11.0);
            p.oval(x, y, 7.5, 7.5, Color::hex(0xffe9a0).mix(at_sky(a.2, b.2), 0.55));
            p.oval(x, y, 5.5, 5.5, Color::hex(0xff8a3c).mix(Color::hex(0xfff0a0), (h / 20.0).min(1.0)));
        } else {
            p.oval(x, 14.0, 5.0, 5.0, Color::hex(0xf0ecd0));
            for (dx, dy) in [(-2.0, -1.0), (1.0, 2.0), (2.0, -2.0)] {
                p.dot(x + dx, 14.0 + dy, Color::hex(0xc8c4a8), 1.0);
            }
        }
    }
    let clouds = match l.sky {
        Sky::Clear | Sky::Fog => 0,
        Sky::Clouds => 3,
        _ => 8,
    };
    let puff = dim(match l.sky {
        Sky::Clouds => 0xf4f8ff,
        Sky::Storm => 0x4a5264,
        _ => 0xb0bac8,
    });
    for i in 0..clouds {
        let x = (of(i, 700) + i as f32) / clouds as f32 * W as f32 + 2.0 * (TAU * (at + of(i, 701))).sin();
        cloud(&mut p, x, 9.0 + of(i, 702) * 12.0, 0.9 + of(i, 703) * 0.7, puff.mix(grey, 0.3 * of(i, 704)));
    }
    let snowy = l.sky == Sky::Snow;
    p.ground(|x| 40.0 - 6.0 * (x / 15.0).sin() - 3.0 * (x / 7.0 + 1.0).sin(), dim(if snowy { 0x9aacc8 } else { 0x4c7a72 }));
    p.ground(|x| 49.0 + 3.0 * (x / 12.0 + 2.0).sin(), dim(if snowy { 0xdce6f4 } else { 0x4a8a48 }));
    // a house, lit from dusk on
    for (y, row) in ["...###...", "..#####..", ".#######.", "#########", ".wwwwwww.", ".wLLwLLw.", ".wLLwLLw.", ".wwwwwww."].iter().enumerate() {
        for (x, k) in row.bytes().enumerate().filter(|(_, k)| *k != b'.') {
            let c = match k {
                b'#' => dim(if snowy { 0xf0f4fc } else { 0x9c4434 }),
                b'L' if h < 3.0 => Color::hex(0xffd060),
                b'L' => dim(0x6a8ca8),
                _ => dim(0xd8c8a8),
            };
            p.dot(55.0 + x as f32, 43.0 + y as f32, c, 1.0);
        }
    }
    match l.sky {
        Sky::Rain | Sky::Storm => drops(&mut p, t, 60.0),
        Sky::Snow => flakes(&mut p, t),
        Sky::Fog => {
            for y in 14..H {
                let band = 0.55 + 0.2 * (TAU * (y as f32 / 17.0 + at)).sin();
                for x in 0..W {
                    p.dot(x as f32, y as f32, grey, (band * 12.0).round() / 12.0);
                }
            }
        }
        _ => {}
    }
    if l.sky == Sky::Storm && matches!(t, 20 | 21 | 24) {
        p.0.iter_mut().for_each(|c| *c = c.mix(Color::WHITE, 0.45));
        let mut x = 26.0;
        for y in 12..42 {
            x += if rnd(y) > 0.5 { 1.0 } else { -0.7 };
            p.dot(x, y as f32, Color::WHITE, 1.0);
            p.dot(x + 1.0, y as f32, Color::hex(0xfff4b0), 1.0);
        }
    }
    // the window itself: two panes, the sill and a plant
    let wood = |c: u32| Color::hex(c).mix(Color::BLACK, 0.35 * (1.0 - light));
    for y in 0..H {
        for x in 0..W {
            let edge = x.min(W - 1 - x).min(y);
            if edge < 3 || y >= H - 5 || x.abs_diff(39) < 1 || x == 40 {
                let c = if edge == 2 || y == H - 5 || x == 40 { 0xb07c4c } else { 0x7c5030 };
                p.0[y * W + x] = wood(c);
            }
        }
    }
    let sway = (TAU * at).sin();
    for i in 0..7 {
        let lean = i as f32 - 3.0;
        for k in 0..8 {
            let up = k as f32;
            p.dot(14.5 + lean * up * 0.22 + sway * up * 0.08, 53.0 - up * (1.0 - lean.abs() * 0.1), wood(if i % 2 == 0 { 0x3c9450 } else { 0x58b464 }), 1.0);
        }
    }
    for y in 54..60 {
        let half = if y < 56 { 4 } else { 3 };
        for x in 14 - half..=15 + half {
            p.dot(x as f32, y as f32, wood(if y < 56 { 0xd87848 } else { 0xb85c34 }), 1.0);
        }
    }
    p
}

#[derive(Default)]
pub struct Window {
    /// brings the weather
    weather: Forecast,
    look: Option<Look>,
    anim: Anim,
}

impl Window {
    fn update(&mut self, cx: &mut ModeCx) {
        let city = saved_city(cx.settings);
        let new = look(cx.now(), city.as_ref(), self.weather.now().map_or(0, |w| w.code));
        if self.look != Some(new) {
            self.look = Some(new);
            let frames = (0..N).map(|t| draw(new, t).frame()).collect();
            cx.show_loop(&mut self.anim, frames, STEP);
        }
    }
}

impl LiveMode for Window {
    fn id(&self) -> &'static str {
        "window"
    }
    fn title(&self) -> &'static str {
        tr!("window.title")
    }
    fn subtitle(&self) -> &'static str {
        tr!("window.subtitle")
    }
    fn icon(&self) -> &'static str {
        "window"
    }
    fn owns_device_signal(&self) -> bool {
        true
    }

    fn start(&mut self, cx: &mut ModeCx) {
        self.weather.start(cx);
    }

    fn rest(&mut self) {
        self.look = None;
        self.anim.clear();
    }

    fn render(&mut self, cx: &mut ModeCx) {
        self.update(cx);
        cx.publish(self.anim.frames[0].clone());
    }

    fn on_timer(&mut self, cx: &mut ModeCx, token: u64) {
        self.weather.on_timer(cx, token);
        self.render(cx);
    }

    fn on_message(&mut self, cx: &mut ModeCx, msg: ModeMsg) {
        self.weather.on_message(cx, msg);
        self.render(cx);
    }

    fn device_frames(&mut self, cx: &mut ModeCx) -> Option<(Vec<Frame>, u32)> {
        self.update(cx);
        Some((self.anim.frames.to_vec(), STEP))
    }

    fn view(&self) -> ModeView {
        ModeView::Loop(self.anim.clone())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;

    #[test]
    fn the_sun_of_two_places() {
        let at = |m, d, h| Utc.with_ymd_and_hms(2026, m, d, h, 0, 0).unwrap();
        // Quito at noon in March: overhead
        let (up, past) = sun(at(3, 21, 17), 0.0, -78.5);
        assert!(up > 85.0 && past.abs() < 5.0, "{up} {past}");
        // Oslo in December: low at noon, dark at five
        assert!((3.0..10.0).contains(&sun(at(12, 21, 11), 59.9, 10.7).0));
        assert!(sun(at(12, 21, 16), 59.9, 10.7).0 < -6.0);
    }

    #[test]
    fn fits_the_speaker() {
        for code in [0, 2, 3, 45, 63, 73, 95] {
            for sun in [-18, 0, 45] {
                let l = Look { sky: Sky::of(code), sun, x: 28 };
                let f: Vec<_> = (0..N).map(|t| draw(l, t).frame()).collect();
                assert_eq!(crate::protocol::encode_media(&f, STEP, 9, crate::protocol::ColorDepth::Full).frames, N, "{l:?}");
            }
        }
    }

    /// `MINITOO_OUT=<folder> cargo test pictures_of -- --ignored`
    #[test]
    #[ignore]
    fn pictures_of_the_window() {
        let dir = std::path::PathBuf::from(std::env::var("MINITOO_OUT").unwrap());
        for (code, sun, x) in [(0, 45, 40), (2, 9, 64), (0, 0, 70), (0, -18, 28), (63, 30, 40), (73, 12, 40), (95, -18, 40), (45, 21, 40)] {
            draw(Look { sky: Sky::of(code), sun, x }, 20).frame().to_image().save(dir.join(format!("window_{code}_{sun}.png"))).unwrap();
        }
    }
}
