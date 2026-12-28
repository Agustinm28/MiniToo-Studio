//! Live modes (§8): screens that render themselves. The controller owns a [`ModeHost`] with one
//! [`ModeSlot`] per mode and drives it from its single event loop, so modes are plain
//! synchronous state machines:
//!
//! * timers: [`ModeCx::timer`] → later [`LiveMode::on_timer`] with the same token;
//! * async work (HTTP, D-Bus, files): [`ModeCx::spawn`] → [`LiveMode::on_message`] with the
//!   future's boxed result;
//! * output: [`ModeCx::publish`] a frame, [`ModeCx::set_status`], [`ModeCx::device_frames_changed`].
//!
//! Everything scheduled while running is dropped when the mode stops (the slot's epoch moves
//! on), so a stopped mode never gets stale callbacks.

pub mod aquarium;
pub mod atmosphere;
pub mod blocks;
pub mod claudestats;
pub mod clock;
pub mod dice;
pub mod forecast;
pub mod github;
pub mod lyrics;
pub mod nowplaying;
pub mod pet;
pub mod pomodoro;
pub mod retro;
#[cfg(windows)]
pub mod smtc;
pub mod sysmon;
pub mod tools;
#[cfg(windows)]
mod win_gpu;
pub mod visualizer;
pub mod water;
pub mod window;

use crate::api::Anim;
use crate::claude::Session;
use crate::frame::Frame;
use crate::settings::Settings;
use std::any::Any;
use std::future::Future;
use std::sync::Arc;
use std::time::{Duration, Instant};

/// The face of [`retro`] that the speaker always runs by itself.
pub const ALONE: &str = "terminal_own";

/// The modes that only inform, on the Studio tab. They take turns in the rotation.
pub const STUDIO: [&str; 16] = ["clock", "weather", "terminal", ALONE, "shelter", "neon", "bonfire", "codec", "inventory", "window", "blocks", "aquarium", "atmosphere", "sysmon", "github", "claudestats"];

pub type ModeMsg = Box<dyn Any + Send>;

/// What a mode delivers back to the controller loop.
pub enum ModeEventKind {
    Timer(u64),
    Message(ModeMsg),
}

pub struct ModeEvent {
    pub id: &'static str,
    pub epoch: u64,
    pub kind: ModeEventKind,
}

/// Posts mode events into the controller loop.
pub type ModeSink = Arc<dyn Fn(ModeEvent) + Send + Sync>;

/// Shared services handed to modes.
#[derive(Clone)]
pub struct Services {
    pub rt: tokio::runtime::Handle,
    pub http: reqwest::Client,
    pub sink: ModeSink,
}

/// Output collected while a mode method runs.
#[derive(Default)]
pub struct ModeOutput {
    pub frame: Option<Frame>,
    pub status: Option<String>,
    pub device_changed: bool,
    /// a card shown over everything for `ms` (Pomodoro phase end)
    pub overlay: Option<(Frame, u64)>,
    /// sound the alarm (the countdown is over)
    pub alarm: bool,
    pub logs: Vec<String>,
}

/// Context of one call into a mode.
pub struct ModeCx<'a> {
    pub id: &'static str,
    pub epoch: u64,
    pub settings: &'a mut Settings,
    pub services: &'a Services,
    /// Claude sessions (most recent first), for the statistics screen.
    pub sessions: &'a [Session],
    pub out: &'a mut ModeOutput,
}

impl ModeCx<'_> {
    pub fn now(&self) -> chrono::DateTime<chrono::Local> {
        chrono::Local::now()
    }

    /// Publishes the current frame. Byte-identical frames are ignored by the host.
    pub fn publish(&mut self, frame: Frame) {
        self.out.frame = Some(frame);
    }

    pub fn set_status(&mut self, s: impl Into<String>) {
        self.out.status = Some(s.into());
    }

    /// "My device frames changed": the controller calls [`LiveMode::device_frames`] again if
    /// this mode is on the device. Modes that do not own the signal get it automatically on
    /// every new published frame.
    pub fn device_frames_changed(&mut self) {
        self.out.device_changed = true;
    }

    /// Puts a new loop in `anim`: the speaker gets it and repeats it.
    pub fn show_loop(&mut self, anim: &mut Anim, frames: Vec<Frame>, speed: u32) {
        *anim = Anim { frames: Arc::new(frames), speed, revision: anim.revision + 1 };
        self.device_frames_changed();
    }

    /// A card shown over every mode for `ms` milliseconds.
    pub fn overlay(&mut self, frame: Frame, ms: u64) {
        self.out.overlay = Some((frame, ms));
    }

    pub fn alarm(&mut self) {
        self.out.alarm = true;
    }

    pub fn log(&mut self, s: impl Into<String>) {
        self.out.logs.push(s.into());
    }

    pub fn http(&self) -> &reqwest::Client {
        &self.services.http
    }

    /// One-shot timer; [`LiveMode::on_timer`] gets `token` if the mode is still running.
    pub fn timer(&mut self, after: Duration, token: u64) {
        let sink = self.services.sink.clone();
        let (id, epoch) = (self.id, self.epoch);
        self.services.rt.spawn(async move {
            tokio::time::sleep(after).await;
            sink(ModeEvent { id, epoch, kind: ModeEventKind::Timer(token) });
        });
    }

    /// Runs a future on the runtime; its result goes to [`LiveMode::on_message`].
    pub fn spawn<F>(&mut self, fut: F)
    where
        F: Future<Output = ModeMsg> + Send + 'static,
    {
        let sink = self.services.sink.clone();
        let (id, epoch) = (self.id, self.epoch);
        self.services.rt.spawn(async move {
            let msg = fut.await;
            sink(ModeEvent { id, epoch, kind: ModeEventKind::Message(msg) });
        });
    }

    /// Runs blocking work on the blocking pool; its result goes to [`LiveMode::on_message`].
    pub fn spawn_blocking<F>(&mut self, f: F)
    where
        F: FnOnce() -> ModeMsg + Send + 'static,
    {
        let sink = self.services.sink.clone();
        let (id, epoch) = (self.id, self.epoch);
        self.services.rt.spawn(async move {
            if let Ok(msg) = tokio::task::spawn_blocking(f).await {
                sink(ModeEvent { id, epoch, kind: ModeEventKind::Message(msg) });
            }
        });
    }

    /// A sender usable from any thread to post messages to this mode while it runs.
    pub fn sender(&self) -> ModeSender {
        ModeSender { id: self.id, epoch: self.epoch, sink: self.services.sink.clone() }
    }
}

#[derive(Clone)]
pub struct ModeSender {
    id: &'static str,
    epoch: u64,
    sink: ModeSink,
}

impl ModeSender {
    pub fn send(&self, msg: ModeMsg) {
        (self.sink)(ModeEvent { id: self.id, epoch: self.epoch, kind: ModeEventKind::Message(msg) });
    }
}

/// A live mode. All methods run on the controller loop and must not block for long.
pub trait LiveMode: Send {
    fn id(&self) -> &'static str;
    fn title(&self) -> &'static str;
    fn subtitle(&self) -> &'static str;
    fn icon(&self) -> &'static str;

    /// Streamed mode (visualizer): zstd 3, short tail wait.
    fn streaming(&self) -> bool {
        false
    }

    /// "Minute ahead" modes decide themselves when to call `device_frames_changed`.
    fn owns_device_signal(&self) -> bool {
        false
    }

    /// Must go on while neither shown nor previewed: the end of a countdown is not to be missed.
    fn busy(&self) -> bool {
        false
    }

    /// First acquire: start timers and sources. The host calls `render` right after.
    fn start(&mut self, _cx: &mut ModeCx) {}
    /// Last release.
    fn stop(&mut self, _cx: &mut ModeCx) {}
    /// Stopped and the window is closed: drop the pictures [`LiveMode::render`] can draw again.
    fn rest(&mut self) {}
    /// Draw and `publish` the current frame (also used by "refresh").
    fn render(&mut self, cx: &mut ModeCx);
    fn on_timer(&mut self, _cx: &mut ModeCx, _token: u64) {}
    fn on_message(&mut self, _cx: &mut ModeCx, _msg: ModeMsg) {}
    /// Claude sessions changed (only the statistics mode cares).
    fn on_sessions_changed(&mut self, _cx: &mut ModeCx) {}

    /// A notification came; its card is shown for `card`.
    fn on_notification(&mut self, _cx: &mut ModeCx, _card: Duration) {}

    /// What to send to the device: frames played `step` ms apart, looped. `None` = the
    /// current frame alone.
    fn device_frames(&mut self, _cx: &mut ModeCx) -> Option<(Vec<Frame>, u32)> {
        None
    }

    /// The same screen for the speaker to run by itself.
    fn speaker_clock(&self) -> Option<crate::protocol::SpeakerClock> {
        None
    }

    /// Settings / buttons from the UI.
    fn command(&mut self, _cx: &mut ModeCx, _cmd: ModeCommand) {}
    /// State for the settings panel in the UI.
    fn view(&self) -> ModeView {
        ModeView::None
    }
}

// ---------------------------------------------------------------------- UI contract

#[derive(Clone, Debug, PartialEq, Default)]
pub struct City {
    pub name: String,
    pub region: String,
    pub lat: f64,
    pub lon: f64,
}

#[derive(Clone, Debug, PartialEq, Default)]
pub struct ClockView {
    /// 0 «Небо», 1 «Неон», 2 «Пиксели»
    pub style: i64,
    /// the speaker draws it by itself, without weather
    pub native: bool,
    pub city: Option<City>,
    pub results: Vec<City>,
    pub searching: bool,
    pub search_error: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Default)]
pub struct NowPlayingView {
    /// false: no MPRIS player at all
    pub available: bool,
    pub player: String,
    pub artist: String,
    pub title: String,
    pub playing: bool,
    /// the turning record
    pub anim: Anim,
    pub lyrics: Option<LyricsView>,
}

#[derive(Clone, Debug, PartialEq, Default)]
pub struct LyricsView {
    /// the user agreed to ask lrclib.net
    pub on: bool,
    /// ms ahead of the player
    pub lead: u32,
}

#[derive(Clone, Debug, PartialEq, Default)]
pub struct WaterView {
    pub on: bool,
    /// minutes
    pub every: u32,
    /// glasses a day
    pub goal: u32,
    pub drunk: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum PomodoroPhase {
    #[default]
    Work,
    Break,
    Long,
}

#[derive(Clone, Debug, PartialEq, Default)]
pub struct PomodoroView {
    pub phase: PomodoroPhase,
    pub running: bool,
    pub remaining: u32,
    pub cycle: u32,
    pub work_min: u32,
    pub break_min: u32,
    pub long_min: u32,
}

#[derive(Clone, Debug, PartialEq, Default)]
pub struct TimerView {
    /// false: the stopwatch
    pub countdown: bool,
    pub running: bool,
    /// of the countdown, seconds
    pub length: u32,
    /// total time at every lap, seconds
    pub laps: Vec<u32>,
}

#[derive(Clone, Debug, PartialEq, Default)]
pub struct ScoreView {
    pub blue: i32,
    pub red: i32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum RunState {
    #[default]
    Loading,
    Passed,
    Failed,
    Running,
    /// no runs / cancelled / skipped
    Neutral,
    Error,
}

#[derive(Clone, Debug, PartialEq, Default)]
pub struct RepoView {
    /// `owner/repo`
    pub name: String,
    pub state: RunState,
    /// «успешно · CI #123 (main)», an error text, …
    pub detail: String,
    pub url: String,
}

#[derive(Clone, Debug, PartialEq, Default)]
pub struct GithubView {
    pub repos: Vec<RepoView>,
    pub has_token: bool,
    /// error of the last «add» attempt
    pub add_error: Option<String>,
    /// polling interval, seconds
    pub interval: u64,
}

#[derive(Clone, Debug, PartialEq, Default)]
pub struct VisualizerView {
    /// 0 «С пиками», 1 «Зеркальные»
    pub style: i64,
    pub error: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Default)]
pub struct ClaudeStatsView {
    /// index into [`claudestats::STYLES`]
    pub style: i64,
    /// why the plan limits are missing
    pub limits_error: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Default)]
pub struct AtmosphereView {
    /// index into [`atmosphere::SCENES`]
    pub scene: usize,
    pub anim: Anim,
}

#[derive(Clone, Debug, PartialEq, Default)]
pub struct RetroView {
    pub anim: Anim,
    /// index into [`retro::COLORS`]
    pub color: usize,
    /// the face has colours of its own, the first of them
    pub own: bool,
    /// which of [`retro::EFFECTS`] are on
    pub effects: [bool; retro::EFFECTS.len()],
    /// it shows the weather of the city of the clock
    pub weather: bool,
    /// the speaker runs it, and cannot do the effects that move everything
    pub alone: bool,
    /// what it types then, empty for its own
    pub line: String,
}

#[derive(Clone, Debug, PartialEq, Default)]
pub enum ModeView {
    #[default]
    None,
    Clock(ClockView),
    /// its city is the one of the clock
    Weather,
    Atmosphere(AtmosphereView),
    Retro(RetroView),
    /// a loop and nothing to choose
    Loop(Anim),
    Water(WaterView),
    NowPlaying(NowPlayingView),
    Pomodoro(PomodoroView),
    Timer(TimerView),
    Score(ScoreView),
    Github(GithubView),
    Visualizer(VisualizerView),
    ClaudeStats(ClaudeStatsView),
    /// the parts not shown, see [`sysmon::PARTS`]
    Sysmon(Vec<String>),
}

#[derive(Clone, Debug, PartialEq)]
pub enum ModeCommand {
    ClockStyle(i64),
    ClockNative(bool),
    ClockSearch(String),
    ClockPickCity(City),
    ClockClearCity,
    Water(WaterView),
    /// shows the card of the reminder
    WaterTest,
    TossCoin,
    /// how many
    RollDice(usize),
    Lyrics(LyricsView),
    PlayPause,
    Next,
    Previous,
    PomodoroStartPause,
    PomodoroSkip,
    PomodoroReset,
    PomodoroWork(u32),
    PomodoroBreak(u32),
    PomodoroLong(u32),
    /// stopwatch and countdown
    TimerStartPause,
    TimerReset,
    StopwatchLap,
    /// seconds
    CountdownLength(u32),
    ScoreAdd { blue: i32, red: i32 },
    ScoreReset,
    GithubAdd(String),
    GithubRemove(String),
    GithubToken(String),
    GithubClearToken,
    VisualizerStyle(i64),
    AtmosphereScene(usize),
    RetroColor(usize),
    /// which, on
    RetroEffect(usize, bool),
    /// what the terminal the speaker runs types; empty for its own
    RetroLine(String),
    ClaudeStatsStyle(i64),
    /// part, shown
    SysmonShow(String, bool),
}

// ---------------------------------------------------------------------- host

/// A mode plus the bookkeeping of the shared contract (§8.1).
pub struct ModeSlot {
    pub mode: Box<dyn LiveMode>,
    pub refs: u32,
    pub epoch: u64,
    pub frame: Option<Frame>,
    pub revision: u64,
    pub status: String,
}

/// What the host reports after a call into a mode.
#[derive(Default)]
pub struct HostEffects {
    /// the mode's device frames changed (only meaningful if it is on the device)
    pub device_changed: bool,
    pub frame_changed: bool,
    pub overlay: Option<(Frame, u64)>,
    pub alarm: bool,
    pub logs: Vec<String>,
}

pub struct ModeHost {
    pub slots: Vec<ModeSlot>,
    pub services: Services,
    /// the window is open: stopped modes keep their pictures, their pages come and go
    watched: bool,
}

impl ModeHost {
    pub fn new(services: Services) -> Self {
        let mut modes: Vec<Box<dyn LiveMode>> = vec![
            Box::new(clock::Clock::new()),
            Box::<forecast::Forecast>::default(),
            Box::new(sysmon::SystemMonitor::new()),
            Box::new(nowplaying::NowPlaying::new()),
            Box::new(nowplaying::NowPlaying::vinyl()),
            Box::new(nowplaying::NowPlaying::lyrics()),
            Box::<pet::Pet>::default(),
            Box::<water::Water>::default(),
            Box::<dice::Dice>::default(),
            Box::<window::Window>::default(),
            Box::<blocks::Blocks>::default(),
            Box::<aquarium::Aquarium>::default(),
            Box::<atmosphere::Atmosphere>::default(),
            Box::new(pomodoro::Pomodoro::new()),
            Box::new(tools::Timer::stopwatch()),
            Box::new(tools::Timer::countdown()),
            Box::<tools::Scoreboard>::default(),
            Box::new(claudestats::ClaudeStats::new()),
            Box::new(github::Github::new()),
            Box::new(visualizer::Visualizer::new()),
        ];
        // after the clock and the weather
        modes.splice(2..2, retro::Retro::all());
        let slots = modes
            .into_iter()
            .map(|mode| ModeSlot { mode, refs: 0, epoch: 1, frame: None, revision: 0, status: String::new() })
            .collect();
        ModeHost { slots, services, watched: false }
    }

    pub fn index(&self, id: &str) -> Option<usize> {
        self.slots.iter().position(|s| s.mode.id() == id)
    }

    pub fn get(&self, id: &str) -> Option<&ModeSlot> {
        self.slots.iter().find(|s| s.mode.id() == id)
    }

    pub fn ids(&self) -> Vec<&'static str> {
        self.slots.iter().map(|s| s.mode.id()).collect()
    }

    pub fn static_id(&self, id: &str) -> Option<&'static str> {
        self.slots.iter().map(|s| s.mode.id()).find(|m| *m == id)
    }

    fn call<R>(
        &mut self,
        i: usize,
        settings: &mut Settings,
        sessions: &[Session],
        f: impl FnOnce(&mut dyn LiveMode, &mut ModeCx) -> R,
    ) -> (R, HostEffects) {
        let slot = &mut self.slots[i];
        let mut out = ModeOutput::default();
        let r = {
            let mut cx = ModeCx {
                id: slot.mode.id(),
                epoch: slot.epoch,
                settings,
                services: &self.services,
                sessions,
                out: &mut out,
            };
            f(slot.mode.as_mut(), &mut cx)
        };
        let mut fx = HostEffects { overlay: out.overlay, alarm: out.alarm, logs: out.logs, ..Default::default() };
        if let Some(s) = out.status {
            slot.status = s;
        }
        if let Some(frame) = out.frame {
            if slot.frame.as_ref() != Some(&frame) {
                slot.frame = Some(frame);
                slot.revision += 1;
                fx.frame_changed = true;
                if !slot.mode.owns_device_signal() {
                    fx.device_changed = true;
                }
            }
        }
        if out.device_changed {
            fx.device_changed = true;
        }
        (r, fx)
    }

    /// Reference counting: the first acquire starts the mode and renders a frame at once.
    pub fn acquire(&mut self, id: &str, settings: &mut Settings, sessions: &[Session]) -> HostEffects {
        let Some(i) = self.index(id) else { return HostEffects::default() };
        self.slots[i].refs += 1;
        if self.slots[i].refs > 1 {
            return HostEffects::default();
        }
        let ((), fx) = self.call(i, settings, sessions, |m, cx| {
            m.start(cx);
            m.render(cx);
        });
        fx
    }

    pub fn release(&mut self, id: &str, settings: &mut Settings, sessions: &[Session]) {
        let Some(i) = self.index(id) else { return };
        let slot = &mut self.slots[i];
        if slot.refs == 0 {
            return;
        }
        slot.refs -= 1;
        if slot.refs == 0 {
            let _ = self.call(i, settings, sessions, |m, cx| m.stop(cx));
            self.slots[i].epoch += 1;
            if !self.watched {
                self.slots[i].mode.rest();
            }
        }
    }

    /// The window opens or closes.
    pub fn set_watched(&mut self, on: bool) {
        self.watched = on;
        if !on {
            self.slots.iter_mut().filter(|s| s.refs == 0).for_each(|s| s.mode.rest());
        }
    }

    pub fn running(&self, id: &str) -> bool {
        self.get(id).is_some_and(|s| s.refs > 0)
    }

    /// Delivers a timer or message; stale events (older epoch / stopped mode) are dropped.
    pub fn dispatch(&mut self, ev: ModeEvent, settings: &mut Settings, sessions: &[Session]) -> HostEffects {
        let Some(i) = self.index(ev.id) else { return HostEffects::default() };
        if self.slots[i].epoch != ev.epoch || self.slots[i].refs == 0 {
            return HostEffects::default();
        }
        let ((), fx) = match ev.kind {
            ModeEventKind::Timer(t) => self.call(i, settings, sessions, |m, cx| m.on_timer(cx, t)),
            ModeEventKind::Message(msg) => self.call(i, settings, sessions, |m, cx| m.on_message(cx, msg)),
        };
        fx
    }

    pub fn command(&mut self, id: &str, cmd: ModeCommand, settings: &mut Settings, sessions: &[Session]) -> HostEffects {
        let Some(i) = self.index(id) else { return HostEffects::default() };
        let ((), fx) = self.call(i, settings, sessions, |m, cx| m.command(cx, cmd));
        fx
    }

    pub fn refresh(&mut self, id: &str, settings: &mut Settings, sessions: &[Session]) -> HostEffects {
        let Some(i) = self.index(id) else { return HostEffects::default() };
        if self.slots[i].refs == 0 {
            return HostEffects::default();
        }
        let ((), fx) = self.call(i, settings, sessions, |m, cx| m.render(cx));
        fx
    }

    /// Tells the running modes something; returns ids with effects.
    pub fn tell(&mut self, settings: &mut Settings, sessions: &[Session], what: impl Fn(&mut dyn LiveMode, &mut ModeCx)) -> Vec<(&'static str, HostEffects)> {
        let mut all = Vec::new();
        for i in 0..self.slots.len() {
            if self.slots[i].refs == 0 {
                continue;
            }
            let ((), fx) = self.call(i, settings, sessions, &what);
            all.push((self.slots[i].mode.id(), fx));
        }
        all
    }

    /// Frames for the device: the mode's own stretch, or its current frame.
    pub fn device_frames(&mut self, id: &str, settings: &mut Settings, sessions: &[Session]) -> Option<(Vec<Frame>, u32)> {
        let i = self.index(id)?;
        let (own, _fx) = self.call(i, settings, sessions, |m, cx| m.device_frames(cx));
        match own {
            Some((frames, step)) if !frames.is_empty() => Some((frames, step)),
            _ => self.slots[i].frame.clone().map(|f| (vec![f], 1000)),
        }
    }

    pub fn streaming(&self, id: &str) -> bool {
        self.get(id).is_some_and(|s| s.mode.streaming())
    }
}

/// How long the last frame of [`Once`] stands before the speaker would start over, ms.
const HOLD: u32 = 2000;
/// From this token on, timers are of [`Once`].
const ONCE: u64 = 1 << 40;

/// An animation that runs once. The speaker repeats whatever it gets, so the last frame stands for
/// a while at the end, and meanwhile goes out alone.
#[derive(Default)]
pub struct Once {
    frames: Vec<Frame>,
    step: u32,
    /// playing since
    since: Option<Instant>,
    run: u64,
}

impl Once {
    pub fn play(&mut self, cx: &mut ModeCx, frames: Vec<Frame>, step: u32) {
        *self = Once { frames, step, since: Some(Instant::now()), run: self.run + 1 };
        cx.device_frames_changed();
        cx.timer(Duration::from_millis(step as u64), ONCE + self.run);
    }

    /// Drops the frames.
    pub fn clear(&mut self) {
        *self = Once { run: self.run + 1, ..Default::default() };
    }

    /// The frame of this moment, for the app.
    pub fn publish(&self, cx: &mut ModeCx) {
        let at = self.since.map_or(usize::MAX, |s| s.elapsed().as_millis() as usize / self.step.max(1) as usize);
        if let Some(f) = self.frames.get(at).or(self.frames.last()) {
            cx.publish(f.clone());
        }
    }

    /// False if the timer is not one of these.
    pub fn on_timer(&mut self, cx: &mut ModeCx, token: u64) -> bool {
        if token == ONCE + self.run {
            self.publish(cx);
            if self.since.is_some_and(|s| s.elapsed().as_millis() as u32 >= self.frames.len() as u32 * self.step + HOLD / 2) {
                self.since = None;
                cx.device_frames_changed();
            } else {
                cx.timer(Duration::from_millis(self.step as u64), token);
            }
        }
        token >= ONCE
    }

    pub fn device_frames(&self) -> Option<(Vec<Frame>, u32)> {
        let last = self.frames.last()?;
        if self.since.is_none() {
            return Some((vec![last.clone()], 1000));
        }
        let mut all = self.frames.clone();
        all.resize(all.len() + (HOLD / self.step) as usize, last.clone());
        Some((all, self.step))
    }
}

/// Finds the smallest period `p` so that `frames[i] == frames[i - p]` for all i (§8.2), and
/// returns the first `p` frames.
pub fn shortest_period(frames: Vec<Frame>) -> Vec<Frame> {
    let n = frames.len();
    for p in 1..n {
        if (p..n).all(|i| frames[i] == frames[i - p]) {
            return frames[..p].to_vec();
        }
    }
    frames
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Once the speaker has the face it runs by itself, only a new look is worth telling.
    #[test]
    fn alone_is_left_alone() {
        let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        let mut settings = Settings::memory();
        settings.set_string("terminal_own/onSpeaker", "there");
        let mut host = ModeHost::new(Services { rt: rt.handle().clone(), http: reqwest::Client::new(), sink: Arc::new(|_| {}) });
        assert!(host.acquire(ALONE, &mut settings, &[]).device_changed);
        let look = |host: &ModeHost| host.get(ALONE).unwrap().mode.speaker_clock().unwrap().encode(0).name;
        let before = look(&host);
        let same = host.command(ALONE, ModeCommand::RetroColor(1), &mut settings, &[]);
        assert!(!same.device_changed && look(&host) == before);
        let other = host.command(ALONE, ModeCommand::RetroColor(2), &mut settings, &[]);
        assert!(other.device_changed && look(&host) != before);
        let before = look(&host);
        let line = host.command(ALONE, ModeCommand::RetroLine(" a line that is too long to fit ".into()), &mut settings, &[]);
        assert!(line.device_changed && look(&host) != before);
        assert_eq!(settings.string("terminal_own/line", ""), "a line that is too");
    }

    /// Stopped modes hold no pictures once the window is closed, and draw them again.
    #[test]
    fn modes_rest() {
        let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        let mut settings = Settings::memory();
        let mut host = ModeHost::new(Services { rt: rt.handle().clone(), http: reqwest::Client::new(), sink: Arc::new(|_| {}) });
        let count = |host: &ModeHost, id: &str| match host.get(id).unwrap().mode.view() {
            ModeView::Loop(a) | ModeView::Atmosphere(AtmosphereView { anim: a, .. }) | ModeView::Retro(RetroView { anim: a, .. }) => Some(a.frames.len()),
            _ => None,
        };
        let loops: Vec<_> = host.ids().into_iter().filter(|id| count(&host, id).is_some()).collect();
        assert_eq!(loops.len(), 11);
        for id in loops {
            host.set_watched(true);
            host.acquire(id, &mut settings, &[]);
            let all = count(&host, id);
            host.release(id, &mut settings, &[]);
            assert!(all > Some(1) && count(&host, id) == all, "{id}"); // another page of the window
            host.set_watched(false);
            assert_eq!(count(&host, id), Some(0), "{id}");
            host.acquire(id, &mut settings, &[]);
            host.set_watched(false);
            assert_eq!(count(&host, id), all, "{id}"); // on the speaker
            host.release(id, &mut settings, &[]);
            assert_eq!(count(&host, id), Some(0), "{id}");
        }
    }

    #[test]
    fn period() {
        let a = Frame::solid(1, 0, 0);
        let b = Frame::solid(2, 0, 0);
        assert_eq!(shortest_period(vec![a.clone(), b.clone(), a.clone(), b.clone(), a.clone()]).len(), 2);
        assert_eq!(shortest_period(vec![a.clone(), a.clone(), a.clone()]).len(), 1);
        assert_eq!(shortest_period(vec![a.clone(), b.clone(), b.clone()]).len(), 3);
    }
}
