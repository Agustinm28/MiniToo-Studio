//! Tools: stopwatch (`stopwatch`), countdown (`countdown`) and scoreboard (`scoreboard`). Drawn
//! here: the speaker's own stopwatch and countdown sound a loud alarm that cannot be turned off.

use super::{LiveMode, ModeCommand, ModeCx, ModeView, ScoreView, TimerView};
use crate::canvas::{Align, Canvas, LineCap, r};
use crate::color::Color;
use crate::fonts::FontSpec;
use crate::frame::Frame;
use crate::notify_card::{self, IconSource};
use std::time::{Duration, Instant};

pub const MAX_COUNTDOWN: u32 = 24 * 3600 - 1;
/// Seconds from `device_frames` to the picture on the speaker (about one, measured by eye).
const DELAY: u32 = 1;
const MAX_LAPS: usize = 99;
const MAX_SCORE: i32 = 999;

/// «mm:ss», or «h:mm:ss» from an hour on.
pub fn hms(sec: u32) -> String {
    let (h, m, s) = (sec / 3600, sec / 60 % 60, sec % 60);
    if h > 0 { format!("{h}:{m:02}:{s:02}") } else { format!("{m:02}:{s:02}") }
}

/// The stopwatch, or with `length` the countdown.
pub struct Timer {
    loaded: bool,
    countdown: bool,
    /// of the countdown, seconds
    length: u32,
    /// time run before the last pause
    base: Duration,
    /// running since
    since: Option<Instant>,
    /// stopwatch: total time at every lap, seconds
    laps: Vec<u32>,
    /// timers carry this generation; pausing or restarting invalidates older ones
    generation: u64,
    device_key: String,
    /// elapsed seconds on the last frame the speaker has
    device_last: u32,
}

impl Timer {
    pub fn stopwatch() -> Self {
        Timer { loaded: false, countdown: false, length: 300, base: Duration::ZERO, since: None, laps: Vec::new(), generation: 0, device_key: String::new(), device_last: 0 }
    }

    pub fn countdown() -> Self {
        Timer { countdown: true, ..Self::stopwatch() }
    }

    fn ensure_loaded(&mut self, cx: &ModeCx) {
        if !self.loaded && self.countdown {
            self.length = cx.settings.int_in("countdown/length", 300, 1, MAX_COUNTDOWN as i64) as u32;
        }
        self.loaded = true;
    }

    fn elapsed(&self, now: Instant) -> Duration {
        self.base + self.since.map_or(Duration::ZERO, |s| now.saturating_duration_since(s))
    }

    fn seconds(&self) -> u32 {
        self.elapsed(Instant::now()).as_secs() as u32
    }

    fn start_pause(&mut self, now: Instant) {
        if self.since.is_some() {
            self.base = self.elapsed(now);
            self.since = None;
        } else {
            if self.over(now) {
                self.base = Duration::ZERO;
            }
            self.since = Some(now);
        }
    }

    fn reset(&mut self) {
        self.base = Duration::ZERO;
        self.since = None;
        self.laps.clear();
    }

    fn over(&self, now: Instant) -> bool {
        self.countdown && self.elapsed(now).as_secs() >= self.length as u64
    }

    fn schedule(&mut self, cx: &mut ModeCx) {
        self.generation += 1;
        if self.since.is_some() {
            // a little after the next full second
            let part = self.elapsed(Instant::now()).subsec_millis() as u64;
            cx.timer(Duration::from_millis(1005 - part), self.generation);
        }
    }

    /// Stops a countdown that reached zero.
    fn finish(&mut self, cx: &mut ModeCx) {
        if self.since.is_none() || !self.over(Instant::now()) {
            return;
        }
        self.since = None;
        self.base = Duration::from_secs(self.length as u64);
        let time = crate::i18n::time_hm(&cx.now());
        let body = tr!("countdown.card.body", time = hms(self.length));
        cx.log(tr!("countdown.log.over", time = hms(self.length)));
        cx.overlay(notify_card::render(self.title(), tr!("countdown.card.title"), &body, IconSource::named("chronometer"), &time), 8000);
        cx.alarm();
    }

    /// The face `elapsed` seconds after the start.
    pub fn frame_at(&self, elapsed: u32) -> Frame {
        let accent = if self.countdown { Color::hex(0xffb03a) } else { Color::hex(0x38c8e8) };
        let mut c = Canvas::device();
        c.fill(if self.countdown { Color::hex(0x18110a) } else { Color::hex(0x08141a) });
        let (cx, cy, rad) = (80.0, 56.0, 46.0);
        c.stroke_circle(cx, cy, rad, 7.0, accent.darker(3.2));
        let shown = if self.countdown { self.length.saturating_sub(elapsed) } else { elapsed };
        let part = if self.countdown { shown as f32 / self.length.max(1) as f32 } else { (shown % 60) as f32 / 60.0 };
        if part > 0.0 {
            c.arc(cx, cy, rad, 90.0, -360.0 * part, 7.0, accent, LineCap::Round);
        }
        let time = hms(shown);
        let px = if time.len() > 5 { 18.0 } else { 24.0 };
        c.text(r(0.0, 42.0, 160.0, 28.0), Align::CENTER, &time, FontSpec::bold(px), Color::WHITE);
        let below = if self.since.is_none() && elapsed > 0 {
            if self.over(Instant::now()) { tr!("countdown.over").to_string() } else { tr!("tools.paused").to_string() }
        } else if let Some(total) = self.laps.last() {
            tr!("stopwatch.lap", n = self.laps.len(), time = hms(*total))
        } else {
            String::new()
        };
        c.text(r(0.0, 107.0, 160.0, 16.0), Align::CENTER, &below, FontSpec::sans(11.0), accent.lighter(1.4));
        c.to_frame()
    }
}

impl LiveMode for Timer {
    fn id(&self) -> &'static str {
        if self.countdown { "countdown" } else { "stopwatch" }
    }
    fn title(&self) -> &'static str {
        if self.countdown { tr!("countdown.title") } else { tr!("stopwatch.title") }
    }
    fn subtitle(&self) -> &'static str {
        if self.countdown { tr!("countdown.subtitle") } else { tr!("stopwatch.subtitle") }
    }
    fn icon(&self) -> &'static str {
        "clock"
    }
    fn owns_device_signal(&self) -> bool {
        true
    }
    fn busy(&self) -> bool {
        self.countdown && self.since.is_some()
    }

    fn start(&mut self, cx: &mut ModeCx) {
        self.ensure_loaded(cx);
        self.finish(cx);
        self.schedule(cx);
    }

    fn render(&mut self, cx: &mut ModeCx) {
        self.ensure_loaded(cx);
        let elapsed = self.seconds();
        cx.publish(self.frame_at(elapsed));
        let time = hms(if self.countdown { self.length.saturating_sub(elapsed) } else { elapsed });
        let running = self.since.is_some();
        cx.set_status(if running || elapsed == 0 { time } else { tr!("tools.status_paused", time = time) });
        // a minute goes to the speaker at once, the next one on its last frame
        let key = format!("{running} {} {:?} {}", self.length, self.laps, if running { 0 } else { elapsed });
        if key != self.device_key || (running && elapsed >= self.device_last) {
            self.device_key = key;
            cx.device_frames_changed();
        }
    }

    fn on_timer(&mut self, cx: &mut ModeCx, token: u64) {
        if token == self.generation {
            self.finish(cx);
            self.schedule(cx);
            self.render(cx);
        }
    }

    fn device_frames(&mut self, cx: &mut ModeCx) -> Option<(Vec<Frame>, u32)> {
        self.ensure_loaded(cx);
        let mut from = self.seconds();
        let mut last = from;
        if self.since.is_some() {
            let end = if self.countdown { self.length } else { u32::MAX };
            from = (from + DELAY).min(end);
            last = (from + 59).min(end);
        }
        self.device_last = last;
        Some(((from..=last).map(|s| self.frame_at(s)).collect(), 1000))
    }

    fn command(&mut self, cx: &mut ModeCx, cmd: ModeCommand) {
        self.ensure_loaded(cx);
        match cmd {
            ModeCommand::TimerStartPause => self.start_pause(Instant::now()),
            ModeCommand::TimerReset => self.reset(),
            ModeCommand::StopwatchLap if self.since.is_some() && self.laps.len() < MAX_LAPS => self.laps.push(self.seconds()),
            ModeCommand::CountdownLength(s) if self.countdown => {
                self.length = s.clamp(1, MAX_COUNTDOWN);
                cx.settings.set_int("countdown/length", self.length as i64);
                self.reset();
            }
            _ => return,
        }
        self.schedule(cx);
        self.render(cx);
    }

    fn view(&self) -> ModeView {
        ModeView::Timer(TimerView { countdown: self.countdown, running: self.since.is_some(), length: self.length, laps: self.laps.clone() })
    }
}

#[derive(Default)]
pub struct Scoreboard {
    loaded: bool,
    score: ScoreView,
}

impl Scoreboard {
    fn ensure_loaded(&mut self, cx: &ModeCx) {
        if !self.loaded {
            self.loaded = true;
            let get = |k| cx.settings.int_in(k, 0, 0, MAX_SCORE as i64) as i32;
            self.score = ScoreView { blue: get("scoreboard/blue"), red: get("scoreboard/red") };
        }
    }
}

impl LiveMode for Scoreboard {
    fn id(&self) -> &'static str {
        "scoreboard"
    }
    fn title(&self) -> &'static str {
        tr!("scoreboard.title")
    }
    fn subtitle(&self) -> &'static str {
        tr!("scoreboard.subtitle")
    }
    fn icon(&self) -> &'static str {
        "star"
    }

    fn render(&mut self, cx: &mut ModeCx) {
        self.ensure_loaded(cx);
        let mut c = Canvas::device();
        for (x, score, back, name) in [(0.0, self.score.blue, 0x1c4fc4, tr!("scoreboard.blue")), (80.0, self.score.red, 0xc42a30, tr!("scoreboard.red"))] {
            c.fill_rect(x, 0.0, 80.0, 128.0, Color::hex(back));
            c.text(r(x, 10.0, 80.0, 18.0), Align::CENTER, name, FontSpec::bold(12.0), Color::WHITE.with_alpha(200));
            let px = if score > 99 { 34.0 } else { 52.0 };
            c.text(r(x, 32.0, 80.0, 74.0), Align::CENTER, &score.to_string(), FontSpec::bold(px), Color::WHITE);
        }
        c.fill_rect(79.0, 0.0, 2.0, 128.0, Color::hex(0x101018));
        cx.publish(c.to_frame());
        cx.set_status(format!("{} : {}", self.score.blue, self.score.red));
    }

    fn command(&mut self, cx: &mut ModeCx, cmd: ModeCommand) {
        self.ensure_loaded(cx);
        match cmd {
            ModeCommand::ScoreAdd { blue, red } => {
                self.score.blue = (self.score.blue + blue).clamp(0, MAX_SCORE);
                self.score.red = (self.score.red + red).clamp(0, MAX_SCORE);
            }
            ModeCommand::ScoreReset => self.score = ScoreView::default(),
            _ => return,
        }
        cx.settings.set_int("scoreboard/blue", self.score.blue as i64);
        cx.settings.set_int("scoreboard/red", self.score.red as i64);
        self.render(cx);
    }

    fn view(&self) -> ModeView {
        ModeView::Score(self.score.clone())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::live::{ModeHost, Services};
    use crate::settings::Settings;

    #[test]
    fn pauses_and_runs_out() {
        let t0 = Instant::now();
        let at = |s: u64| t0 + Duration::from_secs(s);
        let mut t = Timer::countdown();
        t.length = 60;
        t.start_pause(t0);
        t.start_pause(at(10)); // paused for 100 s
        t.start_pause(at(110));
        assert_eq!(t.elapsed(at(120)).as_secs(), 20);
        assert!(!t.over(at(159)) && t.over(at(160)));
        assert!(!Timer { countdown: false, ..t }.over(at(999)), "a stopwatch never ends");
        assert_eq!((hms(59), hms(3599), hms(3600)), ("00:59".into(), "59:59".into(), "1:00:00".into()));
    }

    #[test]
    fn host_flow() {
        let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        let services = Services { rt: rt.handle().clone(), http: reqwest::Client::new(), sink: std::sync::Arc::new(|_| {}) };
        let mut host = ModeHost::new(services);
        let mut s = Settings::memory();
        host.acquire("countdown", &mut s, &[]);
        host.command("countdown", ModeCommand::CountdownLength(30), &mut s, &[]);
        assert_eq!(host.device_frames("countdown", &mut s, &[]).unwrap().0.len(), 1);
        host.command("countdown", ModeCommand::TimerStartPause, &mut s, &[]);
        assert!(host.get("countdown").unwrap().mode.busy());
        // from 00:29, ahead of the transfer, down to 00:00 and no further
        assert_eq!(host.device_frames("countdown", &mut s, &[]).unwrap().0.len(), 30);
        host.acquire("stopwatch", &mut s, &[]);
        host.command("stopwatch", ModeCommand::StopwatchLap, &mut s, &[]);
        host.command("stopwatch", ModeCommand::TimerStartPause, &mut s, &[]);
        host.command("stopwatch", ModeCommand::StopwatchLap, &mut s, &[]);
        assert!(matches!(host.get("stopwatch").unwrap().mode.view(), ModeView::Timer(v) if v.running && v.laps == [0]));
        assert_eq!(host.device_frames("stopwatch", &mut s, &[]).unwrap().0.len(), 60);
        host.command("scoreboard", ModeCommand::ScoreAdd { blue: 2, red: -1 }, &mut s, &[]);
        assert_eq!((s.int("scoreboard/blue", 9), s.int("scoreboard/red", 9)), (2, 0));
    }
}
