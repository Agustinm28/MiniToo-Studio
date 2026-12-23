//! «Water» (`water`): a card every so often to drink a glass, over whatever the speaker shows, and
//! the glasses of the day.

use super::{LiveMode, ModeCommand, ModeCx, ModeView, WaterView};
use crate::canvas::{Align, Canvas, r};
use crate::color::Color;
use crate::fonts::FontSpec;
use crate::frame::Frame;
use chrono::{DateTime, Local};
use std::time::Duration;

const TICK: Duration = Duration::from_secs(15);
const CARD_MS: u64 = 15_000;
/// nobody is there to drink, seconds
const AWAY: u64 = 180;
pub const EVERY: (i64, i64) = (10, 240);
pub const GOAL: (i64, i64) = (1, 20);

#[derive(Default)]
pub struct Water {
    loaded: bool,
    v: WaterView,
    /// the day the glasses are of
    day: String,
    next: Option<DateTime<Local>>,
}

/// A glass filled to `part`.
fn glass(c: &mut Canvas, x: f32, y: f32, w: f32, h: f32, part: f32) {
    let side = |k: f32| w * 0.14 * k;
    let shape = |top: f32, pad: f32| [(x + side(top) + pad, y + h * top), (x + w - side(top) - pad, y + h * top), (x + w - side(1.0) - pad, y + h - pad), (x + side(1.0) + pad, y + h - pad)];
    c.fill_polygon(&shape(0.0, 0.0), Color::hex(0xdcf0ff).with_alpha(70));
    let top = 1.0 - 0.9 * part.clamp(0.0, 1.0);
    if part > 0.0 {
        c.fill_polygon(&shape(top, 3.0), Color::hex(0x38a8f0));
        let edge = shape(top, 3.0);
        c.line(edge[0].0, edge[0].1, edge[1].0, edge[1].1, 2.0, Color::hex(0xa8e0ff));
    }
    let s = shape(0.0, 0.0);
    c.polyline(&[s[0], s[3], s[2], s[1]], 2.5, Color::hex(0xe8f6ff));
}

impl Water {
    fn load(&mut self, cx: &ModeCx) {
        let s = &cx.settings;
        if !self.loaded {
            self.loaded = true;
            self.v = WaterView { on: s.bool("water/on", false), every: s.int_in("water/every", 60, EVERY.0, EVERY.1) as u32, goal: s.int_in("water/goal", 8, GOAL.0, GOAL.1) as u32, drunk: s.int_in("water/drunk", 0, 0, 99) as u32 };
            self.day = s.string("water/day", "");
            self.plan(cx);
        }
        let today = cx.now().date_naive().to_string();
        if today != self.day {
            self.day = today;
            self.v.drunk = 0;
        }
    }

    fn plan(&mut self, cx: &ModeCx) {
        self.next = self.v.on.then(|| cx.now() + chrono::Duration::minutes(self.v.every as i64));
    }

    fn count(&self) -> String {
        tr!("water.count", n = self.v.drunk, goal = self.v.goal)
    }

    fn face(&self) -> Frame {
        let mut c = Canvas::device();
        c.vgradient(0.0, 0.0, 160.0, 128.0, Color::hex(0x0c2c50), Color::hex(0x124a70));
        glass(&mut c, 12.0, 20.0, 58.0, 88.0, self.v.drunk as f32 / self.v.goal.max(1) as f32);
        c.text(r(74.0, 26.0, 82.0, 40.0), Align::CENTER, &self.v.drunk.to_string(), FontSpec::bold(38.0), Color::WHITE);
        let pale = Color::hex(0xa8d4f0);
        c.text(r(74.0, 66.0, 82.0, 16.0), Align::CENTER, &tr!("water.of", goal = self.v.goal), FontSpec::sans(12.0), pale);
        let next = self.next.map(|t| crate::i18n::time_hm(&t)).unwrap_or_else(|| tr!("water.off").into());
        c.icon("clock", 78, 95, 1, pale, None);
        c.text(r(93.0, 93.0, 65.0, 16.0), Align::LEFT, &next, FontSpec::sans(12.0), pale);
        c.to_frame()
    }

    fn card(&self) -> Frame {
        let mut c = Canvas::device();
        c.vgradient(0.0, 0.0, 160.0, 128.0, Color::hex(0x1470b8), Color::hex(0x30b0e8));
        glass(&mut c, 58.0, 12.0, 44.0, 62.0, 0.85);
        c.text_wrapped(r(4.0, 80.0, 152.0, 24.0), Align::CENTER, tr!("water.card"), FontSpec::bold(16.0), Color::WHITE, 1, 0.0);
        c.text(r(4.0, 104.0, 152.0, 16.0), Align::CENTER, &self.count(), FontSpec::sans(11.0), Color::WHITE);
        c.to_frame()
    }
}

impl LiveMode for Water {
    fn id(&self) -> &'static str {
        "water"
    }
    fn title(&self) -> &'static str {
        tr!("water.title")
    }
    fn subtitle(&self) -> &'static str {
        tr!("water.subtitle")
    }
    fn icon(&self) -> &'static str {
        "drop"
    }
    /// The reminder comes whatever is shown.
    fn busy(&self) -> bool {
        self.v.on
    }

    fn start(&mut self, cx: &mut ModeCx) {
        cx.timer(TICK, 0);
    }

    fn render(&mut self, cx: &mut ModeCx) {
        self.load(cx);
        cx.publish(self.face());
        cx.set_status(match self.next {
            Some(t) => format!("{}  ·  {}", self.count(), tr!("water.next", time = crate::i18n::time_hm(&t))),
            None => self.count(),
        });
    }

    fn on_timer(&mut self, cx: &mut ModeCx, _token: u64) {
        cx.timer(TICK, 0);
        // it waits for whoever is away
        if self.next.is_some_and(|t| cx.now() >= t) && crate::platform::idle_seconds() < AWAY {
            self.plan(cx);
            cx.overlay(self.card(), CARD_MS);
            cx.log(tr!("water.card"));
        }
        self.render(cx);
    }

    fn command(&mut self, cx: &mut ModeCx, cmd: ModeCommand) {
        self.load(cx);
        match cmd {
            ModeCommand::Water(new) => {
                // a glass or another interval: count from now
                let again = new.drunk > self.v.drunk || (new.on, new.every) != (self.v.on, self.v.every);
                self.v = new;
                if again {
                    self.plan(cx);
                }
                cx.settings.set_bool("water/on", self.v.on);
                for (key, n) in [("water/every", self.v.every), ("water/goal", self.v.goal), ("water/drunk", self.v.drunk)] {
                    cx.settings.set_int(key, n as i64);
                }
                cx.settings.set_string("water/day", &self.day);
            }
            ModeCommand::WaterTest => cx.overlay(self.card(), 5000),
            _ => {}
        }
        self.render(cx);
    }

    fn view(&self) -> ModeView {
        ModeView::Water(self.v.clone())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::live::{ModeEvent, ModeEventKind, ModeHost, Services};
    use crate::settings::Settings;

    #[test]
    fn reminds_and_counts() {
        let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        let services = Services { rt: rt.handle().clone(), http: reqwest::Client::new(), sink: std::sync::Arc::new(|_| {}) };
        let mut host = ModeHost::new(services);
        let mut s = Settings::memory();
        let v = WaterView { on: true, every: 30, goal: 8, drunk: 1 };
        host.command("water", ModeCommand::Water(v.clone()), &mut s, &[]);
        assert!(host.get("water").unwrap().mode.busy());
        assert_eq!((s.bool("water/on", false), s.int("water/drunk", 0)), (true, 1));
        host.acquire("water", &mut s, &[]);
        let tick = || ModeEvent { id: "water", epoch: 1, kind: ModeEventKind::Timer(0) };
        assert!(host.dispatch(tick(), &mut s, &[]).overlay.is_none(), "not yet");
        // the glasses of yesterday do not count
        s.set_string("water/day", "2020-01-01");
        let mut w = Water::default();
        let mut out = Default::default();
        let cx = ModeCx { id: "water", epoch: 1, settings: &mut s, services: &host.services, sessions: &[], out: &mut out };
        w.load(&cx);
        assert_eq!((w.v.drunk, w.v.every, w.next.is_some()), (0, 30, true));
    }

    /// `MINITOO_OUT=<folder> cargo test pictures_of -- --ignored`
    #[test]
    #[ignore]
    fn pictures_of_the_water() {
        let dir = std::path::PathBuf::from(std::env::var("MINITOO_OUT").unwrap());
        let w = Water { v: WaterView { on: true, every: 60, goal: 8, drunk: 3 }, next: Some(Local::now()), ..Default::default() };
        w.face().to_image().save(dir.join("water.png")).unwrap();
        w.card().to_image().save(dir.join("water_card.png")).unwrap();
    }
}
