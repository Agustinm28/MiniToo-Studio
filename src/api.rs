//! Contract between the core (controller loop) and front-ends (window, tray, HTTP, CLI).
//!
//! The core publishes an immutable [`Snapshot`] after every change; front-ends read the latest
//! one with [`CoreHandle::snapshot`] and send [`Command`]s. Heavy data (frames, images) is
//! behind `Arc`, so cloning a snapshot is cheap.

use crate::claude::{ClaudeState, Session};
use crate::frame::Frame;
use crate::live::{ModeCommand, ModeView};
use parking_lot::RwLock;
use std::path::PathBuf;
use std::sync::Arc;

/// Normalised rectangle in source coordinates, 0..1.
#[derive(Clone, Copy, Debug, PartialEq, Default)]
pub struct NRect {
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
}

impl NRect {
    pub const FULL: NRect = NRect { x: 0.0, y: 0.0, w: 1.0, h: 1.0 };

    /// The largest centred rectangle with the 5:4 aspect ratio for a `sw × sh` source.
    pub fn center_5x4(sw: f64, sh: f64) -> NRect {
        if sw <= 0.0 || sh <= 0.0 {
            return NRect::FULL;
        }
        let target = 5.0 / 4.0;
        if sw / sh > target {
            let w = sh * target / sw;
            NRect { x: (1.0 - w) / 2.0, y: 0.0, w, h: 1.0 }
        } else {
            let h = sw / target / sh;
            NRect { x: 0.0, y: (1.0 - h) / 2.0, w: 1.0, h }
        }
    }

    pub fn clamped(self) -> NRect {
        let w = self.w.clamp(0.001, 1.0);
        let h = self.h.clamp(0.001, 1.0);
        NRect { x: self.x.clamp(0.0, 1.0 - w), y: self.y.clamp(0.0, 1.0 - h), w, h }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Conn {
    #[default]
    Disconnected = 0,
    Connecting = 1,
    Connected = 2,
}

/// `mode` of §4.1.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum DisplayMode {
    #[default]
    Idle,
    Image,
    Screen,
    Live,
    Claude,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Fit {
    #[default]
    Crop = 0,
    Fit = 1,
    Stretch = 2,
}

impl Fit {
    pub fn from_i64(v: i64) -> Fit {
        match v {
            1 => Fit::Fit,
            2 => Fit::Stretch,
            _ => Fit::Crop,
        }
    }
    pub fn parse(s: &str) -> Fit {
        match s {
            "fit" => Fit::Fit,
            "stretch" => Fit::Stretch,
            _ => Fit::Crop,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Theme {
    #[default]
    Beige,
    Dark,
}

/// Frames as the device plays them (mirror, previews).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Anim {
    pub frames: Arc<Vec<Frame>>,
    /// ms per frame
    pub speed: u32,
    /// changes whenever the content changes
    pub revision: u64,
}

impl Anim {
    /// Drops the frames.
    pub fn clear(&mut self) {
        *self = Anim { revision: self.revision + 1, ..Default::default() };
    }
}

// ---------------------------------------------------------------------- image page

#[derive(Clone, Debug, Default, PartialEq)]
pub struct GalleryItemView {
    pub id: String,
    pub name: String,
    pub file: PathBuf,
    pub width: u32,
    pub height: u32,
    pub frames: u32,
    pub sent: u32,
    pub favorite: bool,
    /// it opens with its layers
    pub work: bool,
    /// the speaker draws the time over it
    pub clock: bool,
    pub settings: Option<crate::gallery::ItemSettings>,
    /// 160×128 thumbnail "as on the device"; `None` while it is being rendered
    pub thumb: Option<Frame>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct FolderItemView {
    pub path: PathBuf,
    pub name: String,
    pub thumb: Option<Frame>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum GalleryFilter {
    #[default]
    All,
    Favorites,
    Folder,
}

#[derive(Clone, Debug, Default)]
pub struct ImageState {
    /// where the works with layers are
    pub dir: PathBuf,
    /// the one of the gallery sent last
    pub shown: Option<String>,
    /// those with a clock that have a place in the speaker's memory, and their number there
    pub slots: Vec<(String, i64)>,
    /// works written to the disk since the start, and those that could not be
    pub saves: [u32; 2],
    pub gallery: Arc<Vec<GalleryItemView>>,
    pub folder: Option<PathBuf>,
    pub folder_items: Arc<Vec<FolderItemView>>,
    pub filter: GalleryFilter,
    pub error: Option<String>,
}

// ---------------------------------------------------------------------- screen page

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum CaptureStatus {
    #[default]
    Idle,
    /// waiting for the portal dialog
    Selecting,
    Capturing,
}

#[derive(Clone, Debug, Default)]
pub struct ScreenState {
    pub status: CaptureStatus,
    pub has_token: bool,
    pub source_size: Option<(u32, u32)>,
    /// latest captured frame (downscaled to ≤ 960 px wide) and a counter
    pub live: Option<Arc<image::RgbaImage>>,
    pub live_counter: u64,
    pub region: NRect,
    pub fps: u32,
    pub crisp: bool,
    /// 0 Максимум, 1 Баланс, 2 Скорость
    pub quality: i64,
    pub streaming: bool,
    pub paused: bool,
    pub actual_fps: f32,
    pub frame_kb: f32,
    pub error: Option<String>,
    /// stale portal units (`systemctl --user` names) that should be restarted
    pub stale_portals: Vec<String>,
}

// ---------------------------------------------------------------------- live modes

#[derive(Clone, Debug, Default)]
pub struct ModeInfo {
    pub id: &'static str,
    pub title: &'static str,
    pub subtitle: &'static str,
    pub icon: &'static str,
    pub status: String,
    pub frame: Option<Frame>,
    pub revision: u64,
    pub in_rotation: bool,
    pub on_device: bool,
    pub view: ModeView,
}

#[derive(Clone, Debug, Default)]
pub struct RotationState {
    pub running: bool,
    pub interval: u32,
    pub checked: usize,
    pub paused: bool,
    /// 0..1 towards the next switch
    pub progress: f32,
    pub seconds_left: u32,
    pub next_title: String,
}

#[derive(Clone, Debug, Default)]
pub struct NotifyState {
    pub enabled: bool,
    pub duration: u32,
    pub ignore: Vec<String>,
    pub error: Option<String>,
}

// ---------------------------------------------------------------------- claude

#[derive(Clone, Debug, Default)]
pub struct SceneSet {
    pub state: ClaudeState,
    /// current scene id (built-in variant)
    pub current: String,
    /// variants switched off
    pub off: Vec<String>,
    /// custom GIF path replacing all scenes
    pub custom: Option<PathBuf>,
    /// what this state shows now (custom GIF or current scene), with caption if alerting
    pub anim: Anim,
}

#[derive(Clone, Debug, Default)]
pub struct ClaudeView {
    pub mode_on: bool,
    pub state: ClaudeState,
    pub sessions: Vec<Session>,
    pub interrupt: bool,
    pub idle_alerts: bool,
    pub alert_caption: bool,
    pub agents_view: crate::faces::AgentsView,
    pub sounds: bool,
    /// chosen sound per state (`sound::variants` id or `sound::OFF`)
    pub sound_variants: Vec<(ClaudeState, String)>,
    pub scene_minutes: u32,
    pub scenes: Vec<SceneSet>,
    pub port: u16,
    pub listening: bool,
    pub port_busy: bool,
    pub hooks_installed: bool,
    /// some of our hooks are there, but not all events or another port: reinstall
    pub hooks_outdated: bool,
    pub hooks_path: String,
    pub hooks_message: Option<(bool, String)>,
    pub snippet: String,
}

// ---------------------------------------------------------------------- device

/// The speaker's audio links: connected, and playing the sound of the computer.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SoundLinks {
    pub usb: bool,
    pub bluetooth: bool,
    pub on_usb: bool,
    pub on_bluetooth: bool,
    /// the chosen link is missing, the other one is in use
    pub fallback: bool,
    /// the user's choice: USB, or else Bluetooth; `None` keeps the output there was
    pub choice: Option<bool>,
    /// with the cable in, Bluetooth is for the data only
    pub data_only: bool,
}

/// Keeps the output of the computer when the speaker connects: the system itself moves the sound to an
/// output that has just come.
#[derive(Debug, Default)]
pub struct KeepOutput {
    output: Option<String>,
    /// checks left after a link came in which the speaker may not take over
    pub settle: u8,
}

impl KeepOutput {
    /// `default` is the output in use now; returns the one to put back.
    pub fn check(&mut self, before: &SoundLinks, now: &SoundLinks, default: Option<String>, settle: u8) -> Option<String> {
        if (now.usb && !before.usb) || (now.bluetooth && !before.bluetooth) {
            self.settle = settle;
        }
        if self.settle == 0 || self.output.is_none() {
            self.output = default;
            self.settle = self.settle.saturating_sub(1);
            return None;
        }
        self.settle -= 1;
        self.output.clone().filter(|o| (now.on_usb || now.on_bluetooth) && default.as_ref() != Some(o))
    }
}

impl SoundLinks {
    /// The cable is enough: the Bluetooth audio is not wanted.
    pub fn cable_only(&self) -> bool {
        self.data_only && self.usb && self.choice != Some(false)
    }

    /// Whether the Bluetooth audio is to be connected or taken off; `None` leaves it as it is.
    /// `released`: the app took it off before.
    pub fn bluetooth_wanted(&self, released: bool) -> Option<bool> {
        if self.bluetooth {
            return self.cable_only().then_some(false);
        }
        let missing = if self.usb { self.choice == Some(false) || released && !self.data_only } else { self.choice.is_some() || released };
        missing.then_some(true)
    }

    /// The link to use when `usb` (or else Bluetooth) is chosen: `(over USB, is a fallback)`.
    pub fn pick(&self, usb: bool) -> Option<(bool, bool)> {
        match (self.usb, self.bluetooth) {
            (false, false) => None,
            (true, true) => Some((usb, false)),
            (there, _) => Some((there, there != usb)),
        }
    }
}

#[cfg(test)]
mod sound_links_tests {
    use super::{KeepOutput, SoundLinks};

    #[test]
    fn keeps_the_output() {
        let id = |s: &str| Some(s.to_string());
        let (none, on, off) = (SoundLinks::default(), SoundLinks { bluetooth: true, on_bluetooth: true, ..Default::default() }, SoundLinks { bluetooth: true, ..Default::default() });
        let mut k = KeepOutput::default();
        assert_eq!(k.check(&none, &none, id("headset"), 3), None);
        assert_eq!(k.check(&none, &on, id("speaker"), 3), id("headset"), "the system moved the sound");
        for _ in 0..3 {
            assert_eq!(k.check(&off, &off, id("headset"), 3), None);
        }
        assert_eq!(k.check(&off, &on, id("speaker"), 3), None, "the user moved it later");
        assert_eq!(k.check(&on, &none, id("headset"), 3), None, "the speaker left");
        assert_eq!(k.check(&none, &on, id("speaker"), 3), id("headset"));
    }

    #[test]
    fn bluetooth_only_for_the_data() {
        let l = |usb, bluetooth, choice, data_only| SoundLinks { usb, bluetooth, choice, data_only, ..Default::default() };
        for choice in [None, Some(true)] {
            assert_eq!(l(true, true, choice, true).bluetooth_wanted(false), Some(false), "the cable is in");
            assert_eq!(l(true, false, choice, true).bluetooth_wanted(true), None, "and it stays off");
            assert_eq!(l(false, false, choice, true).bluetooth_wanted(true), Some(true), "the cable is out");
            assert_eq!(l(true, false, choice, false).bluetooth_wanted(true), Some(true), "the option was turned off");
            assert_eq!(l(true, true, choice, false).bluetooth_wanted(false), None);
            assert_eq!(l(false, true, choice, true).bluetooth_wanted(false), None);
        }
        assert_eq!(l(true, false, Some(false), true).bluetooth_wanted(false), Some(true), "Bluetooth was chosen");
        assert_eq!(l(true, true, Some(false), true).bluetooth_wanted(false), None);
        assert_eq!(l(false, false, None, true).bluetooth_wanted(false), None, "the user took it off");
    }

    #[test]
    fn falls_back_to_the_other_link() {
        let l = |usb, bluetooth| SoundLinks { usb, bluetooth, ..Default::default() };
        assert_eq!(l(true, true).pick(true), Some((true, false)));
        assert_eq!(l(true, true).pick(false), Some((false, false)));
        assert_eq!(l(false, true).pick(true), Some((false, true)));
        assert_eq!(l(true, false).pick(false), Some((true, true)));
        assert_eq!(l(false, true).pick(false), Some((false, false)));
        assert_eq!(l(false, false).pick(true), None);
    }
}

#[derive(Clone, Debug, Default)]
pub struct DeviceView {
    pub conn: Conn,
    pub busy: bool,
    pub battery: Option<u8>,
    pub audio_connected: bool,
    pub sound_links: SoundLinks,
    pub screen_on: bool,
    pub brightness: u8,
    /// the speaker's own volume, 0..`VOLUME_MAX`
    pub volume: Option<u8>,
    /// 0..100, that of the computer while it plays on the speaker over USB; over Bluetooth both are one
    /// volume, and other outputs are not the speaker's business
    pub computer_volume: Option<u8>,
    pub playing: Option<bool>,
    /// «Что сообщает колонка»: (label, value)
    pub reported: Vec<(String, String)>,
    pub heartbeat: Option<String>,
    pub away_enabled: bool,
    pub away_brightness: u8,
    pub locked: bool,
    pub discovering: bool,
    pub discovered: Vec<(String, String)>,
    pub info_json: serde_json::Value,
}

#[derive(Clone, Debug, Default)]
pub struct SettingsView {
    pub mac: String,
    pub channel: u8,
    pub auto_connect: bool,
    /// the button of the panel takes the Bluetooth audio with it
    pub button_audio: bool,
    pub keepalive: u32,
    pub chunk_delay: u32,
    pub zstd_level: i32,
    pub close_to_tray: bool,
    pub start_hidden: bool,
    /// starts with the session
    pub autostart: bool,
    /// `ui/language`: a catalog code or `auto`
    pub language: String,
    /// the language in use (`auto` resolved)
    pub language_used: String,
    /// `ui/timeFormat`: `auto`, `24`, `12`
    pub time_format: String,
    /// `ui/dateFormat`: `auto` or a pattern (see `i18n::format_date`)
    pub date_format: String,
}

/// `ui/trayIcon`: the drawing in the tray and the taskbar.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum TrayIcon {
    /// a small retro computer, like the MiniToo
    #[default]
    Retro,
    /// the dark face with two eyes
    Classic,
}

impl TrayIcon {
    pub fn id(self) -> &'static str {
        match self {
            TrayIcon::Retro => "retro",
            TrayIcon::Classic => "classic",
        }
    }

    pub fn from_id(id: &str) -> Self {
        if id == "classic" { TrayIcon::Classic } else { TrayIcon::Retro }
    }
}

#[derive(Clone, Debug, Default)]
pub struct Snapshot {
    pub debug: bool,
    pub theme: Theme,
    /// `ui/crt`: the screen of the drawn MiniToo looks like a CRT
    pub crt: bool,
    pub tray_icon: TrayIcon,
    pub page: usize,
    pub mode: DisplayMode,
    /// the live mode on the device (incl. the lock-screen clock)
    pub live_on_device: Option<&'static str>,
    pub interrupted: bool,
    pub overlay: bool,
    pub away: bool,
    /// what is on the device, without the «На экране: » prefix
    pub on_screen: String,
    /// «Часы и погода: 4.2 КБ, 310 мс»
    pub last_transfer: String,
    pub mirror: Anim,
    pub device: DeviceView,
    pub settings: SettingsView,
    pub image: ImageState,
    pub community: Arc<crate::community::View>,
    pub watchfaces: Arc<crate::watchfaces::View>,
    pub screen: ScreenState,
    pub modes: Vec<ModeInfo>,
    pub rotation: RotationState,
    pub notify: NotifyState,
    pub night: Night,
    pub noise: Noise,
    pub alarms: Vec<Alarm>,
    pub rules: AppRules,
    pub hotkeys: HotkeysView,
    pub claude: ClaudeView,
    pub log: Arc<Vec<String>>,
    pub http_listening: bool,
    /// set when the window should be shown (activate from another instance / tray)
    pub show_window_serial: u64,
    pub quit: bool,
}

/// An alarm kept in the speaker: it rings with the computer off. The speaker does not list its
/// alarms, so the app remembers those it made.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Alarm {
    pub slot: u8,
    pub on: bool,
    /// minutes after midnight
    pub time: u16,
    /// from Monday, as the speaker has them; none: it rings once
    pub days: [bool; 7],
    /// 0..=100; it starts silent and rises to this
    pub volume: u8,
    pub sound: u8,
    /// Unix time of an alarm that rings once
    pub at: i64,
}

impl Alarm {
    pub const SLOTS: u8 = 8;
    /// Ids of our own, apart from those of the phone app.
    const FIRST_ID: i64 = 990_010;

    pub fn id(slot: u8) -> i64 {
        Self::FIRST_ID + slot as i64
    }

    pub fn once(&self) -> bool {
        !self.days.contains(&true)
    }

    pub fn next<Z: chrono::TimeZone>(&self, now: &chrono::DateTime<Z>) -> i64 {
        use chrono::{Datelike, Days};
        (0..=8)
            .filter_map(|d| now.date_naive().checked_add_days(Days::new(d)))
            .filter(|d| self.once() || self.days[d.weekday().num_days_from_monday() as usize])
            .filter_map(|d| now.timezone().from_local_datetime(&d.and_hms_opt(self.time as u32 / 60, self.time as u32 % 60, 0)?).earliest())
            .map(|t| t.timestamp())
            .find(|t| *t > now.timestamp())
            .unwrap_or(0)
    }

    pub fn request(&self) -> serde_json::Value {
        serde_json::json!({
            "Command": "Alarm/Set", "AlarmId": Self::id(self.slot), "AlarmName": "", "AlarmTime": self.at, "EnableFlag": self.on as u8,
            "RepeatArray": self.days.map(u8::from),
            // 0 shows the alarm without a sound
            "SoundSystem": 1, "SoundType": self.sound, "SoundFm": 0, "Volume": self.volume,
            "ImageFileId": "", "LcdImageArray": [], "EarlyFlag": 0, "Color": "#FFFFFF",
        })
    }

    pub fn serialize(&self) -> String {
        let days: String = self.days.iter().map(|d| if *d { '1' } else { '0' }).collect();
        format!("{};{};{};{days};{};{};{}", self.slot, self.on as u8, self.time, self.volume, self.sound, self.at)
    }

    pub fn parse(s: &str) -> Option<Alarm> {
        let f: Vec<&str> = s.split(';').collect();
        let [slot, on, time, days, volume, sound, at] = f[..] else { return None };
        let mut a = Alarm { slot: slot.parse().ok()?, on: on == "1", time: time.parse().ok()?, volume: volume.parse().ok()?, sound: sound.parse().ok()?, at: at.parse().ok()?, ..Default::default() };
        for (d, c) in a.days.iter_mut().zip(days.chars()) {
            *d = c == '1';
        }
        (a.slot < Self::SLOTS && a.time < 1440 && a.volume <= 100).then_some(a)
    }
}

/// The speaker's own white noise: eight sounds that play together.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Noise {
    pub on: bool,
    /// it stops by itself after these; 0 never
    pub minutes: u16,
    /// 0..=100 of each sound
    pub volume: [u8; 8],
}

/// Dims or turns off the speaker's screen every day between two times.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Night {
    pub enabled: bool,
    /// minutes after midnight
    pub from: u16,
    pub to: u16,
    /// 0 turns the screen off
    pub brightness: u8,
}

impl Night {
    /// Whether `now` (minutes after midnight) is in the night; it may span midnight.
    pub fn covers(&self, now: u16) -> bool {
        self.enabled && if self.from <= self.to { (self.from..self.to).contains(&now) } else { now >= self.from || now < self.to }
    }
}

/// When an app rule gives the screen back.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Until {
    /// another program comes to the front
    #[default]
    Other,
    /// every window of the program is minimized or gone
    Minimize,
    /// the program ends
    Close,
    /// only a prioritized rule or the user changes it
    Never,
}

impl Until {
    pub const ALL: [(Until, &str); 4] = [(Until::Other, "other"), (Until::Minimize, "minimize"), (Until::Close, "close"), (Until::Never, "never")];

    /// Whether "while it plays" adds anything to it.
    pub fn can_wait(self) -> bool {
        matches!(self, Until::Other | Until::Minimize)
    }
}

/// The top of the volume the speaker shows on its screen.
pub const VOLUME_MAX: u8 = 16;

/// What an app rule sets on the speaker; `None` leaves it alone.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct RuleSettings {
    /// 0..`VOLUME_MAX`
    pub volume: Option<u8>,
    pub brightness: Option<u8>,
    pub screen: Option<bool>,
    /// switch the speaker off; only its own button brings it back
    pub power_off: bool,
}

/// What a system rule may follow. These rules are `AppRule`s with one of these as the program.
pub const SYSTEM_EVENTS: [&str; 6] = ["start", "lock", "sleep", "wake", "shutdown", "quit"];

/// After these the computer no longer needs the speaker.
pub fn is_leaving(event: &str) -> bool {
    matches!(event, "sleep" | "shutdown" | "quit")
}

/// Shows a mode or sets the speaker once a program comes to the front.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct AppRule {
    pub program: String,
    /// mode id, `image:` and a gallery id, or `KEEP_VIEW`
    pub mode: String,
    pub set: RuleSettings,
    pub until: Until,
    /// takes the screen from a rule that still holds it
    pub priority: bool,
    /// `until` waits while the program plays something
    pub while_playing: bool,
}

impl AppRule {
    pub const KEEP_VIEW: &str = "none";

    /// The gallery id when the rule shows an image.
    pub fn image(&self) -> Option<&str> {
        self.mode.strip_prefix("image:")
    }

    /// `program=mode;until;priority;playing;volume:8;brightness:40;screen:off`, all but the mode
    /// optional.
    pub fn parse(s: &str) -> Option<AppRule> {
        let (program, rest) = s.split_once('=')?;
        let mut parts = rest.split(';');
        let mode = parts.next()?.to_string();
        let mut rule = AppRule { program: program.to_string(), mode, ..Default::default() };
        for p in parts {
            if p == "priority" {
                rule.priority = true;
            } else if p == "playing" {
                rule.while_playing = true;
            } else if let Some((what, v)) = p.split_once(':') {
                match what {
                    "volume" => rule.set.volume = v.parse().ok().map(|v: u8| v.min(VOLUME_MAX)),
                    "brightness" => rule.set.brightness = v.parse().ok().map(|v: u8| v.min(100)),
                    "screen" => rule.set.screen = Some(v == "on"),
                    "power" => rule.set.power_off = v == "off",
                    _ => {}
                }
            } else if let Some((u, _)) = Until::ALL.iter().find(|(_, id)| *id == p) {
                rule.until = *u;
            }
        }
        Some(rule)
    }

    pub fn serialize(&self) -> String {
        let until = Until::ALL.iter().find(|(u, _)| *u == self.until).map_or("other", |(_, id)| id);
        let flag = |on, text| if on { text } else { "" };
        let mut s = format!("{}={};{until}{}{}", self.program, self.mode, flag(self.priority, ";priority"), flag(self.while_playing, ";playing"));
        if let Some(v) = self.set.volume {
            s += &format!(";volume:{v}");
        }
        if let Some(v) = self.set.brightness {
            s += &format!(";brightness:{v}");
        }
        if let Some(on) = self.set.screen {
            s += flag(on, ";screen:on");
            s += flag(!on, ";screen:off");
        }
        s + flag(self.set.power_off, ";power:off")
    }

    /// The view and the settings in force: each from the last rule in `held` that has one.
    pub fn in_force<'a>(held: &[String], rules: &'a [AppRule]) -> (Option<&'a AppRule>, RuleSettings) {
        let active = || held.iter().rev().filter_map(|p| rules.iter().find(|r| r.program == *p));
        let set = RuleSettings {
            volume: active().find_map(|r| r.set.volume),
            brightness: active().find_map(|r| r.set.brightness),
            screen: active().find_map(|r| r.set.screen),
            power_off: false,
        };
        (active().find(|r| r.mode != Self::KEEP_VIEW), set)
    }

    /// The rule keeps the screen because its program is one of those playing.
    pub fn waits(&self, playing: &[String]) -> bool {
        self.while_playing && self.until.can_wait() && playing.contains(&self.program)
    }

    /// Updates the programs whose rules hold the screen; the last one is shown and the ones
    /// before wait for it to end.
    pub fn update_held(held: &mut Vec<String>, rules: &[AppRule], front: Option<&str>, ended: impl Fn(&AppRule) -> bool) {
        let find = |p: &str| rules.iter().find(|r| r.program == p).filter(|r| !ended(r));
        held.retain(|p| find(p).is_some());
        if let Some(r) = front.and_then(find)
            && held.last() != Some(&r.program)
            && (held.is_empty() || r.priority)
        {
            held.retain(|p| *p != r.program);
            held.push(r.program.clone());
        }
    }
}

#[derive(Clone, Debug, Default)]
pub struct AppRules {
    /// what to do at `SYSTEM_EVENTS`
    pub system: Vec<AppRule>,
    pub list: Vec<AppRule>,
    /// programs with a window now, to choose from
    pub programs: Vec<String>,
}

#[cfg(test)]
mod app_rule_tests {
    use super::*;

    #[test]
    fn round_trip() {
        assert_eq!(AppRule::parse("spotify=nowplaying"), Some(AppRule { program: "spotify".into(), mode: "nowplaying".into(), ..Default::default() }));
        for (until, _) in Until::ALL {
            for (priority, while_playing) in [(false, false), (true, false), (false, true), (true, true)] {
                let r = AppRule { program: "a b".into(), mode: "image:0a1b".into(), until, priority, while_playing, set: RuleSettings { volume: Some(7), brightness: None, screen: Some(priority), power_off: priority } };
                assert_eq!(r.image(), Some("0a1b"));
                assert_eq!(AppRule::parse(&r.serialize()), Some(r));
            }
        }
    }

    #[test]
    fn settings_in_force() {
        let rules: Vec<AppRule> = ["game=sysmon;close;volume:9;brightness:30", "call=none;other;priority;volume:3;screen:off"].iter().filter_map(|s| AppRule::parse(s)).collect();
        let held = ["game".to_string(), "call".to_string()];
        let (view, set) = AppRule::in_force(&held, &rules);
        assert_eq!(view.map(|r| r.mode.as_str()), Some("sysmon"), "the call leaves the view of the game");
        assert_eq!(set, RuleSettings { volume: Some(3), brightness: Some(30), screen: Some(false), ..Default::default() });
        assert_eq!(AppRule::in_force(&held[..1], &rules).1, RuleSettings { volume: Some(9), brightness: Some(30), ..Default::default() });
        assert_eq!(AppRule::in_force(&[], &rules), (None, RuleSettings::default()));
    }

    #[test]
    fn waits_while_playing() {
        let rule = |s| AppRule::parse(s).unwrap();
        let playing = ["music".to_string()];
        assert!(rule("music=nowplaying;other;playing").waits(&playing));
        assert!(rule("music=nowplaying;minimize;playing").waits(&playing));
        assert!(!rule("music=nowplaying;close;playing").waits(&playing));
        assert!(!rule("music=nowplaying;other").waits(&playing));
        assert!(!rule("music=nowplaying;other;playing").waits(&[]));
    }

    #[test]
    fn who_holds_the_screen() {
        let rules: Vec<AppRule> = ["game=sysmon;close", "music=nowplaying;other", "call=clock;other;priority"].iter().filter_map(|s| AppRule::parse(s)).collect();
        let mut held = Vec::new();
        let mut step = |front: &str, game_runs: bool| {
            AppRule::update_held(&mut held, &rules, Some(front), |r| match r.until {
                Until::Close => !game_runs,
                _ => r.program != front,
            });
            held.join(" ")
        };
        assert_eq!(step("music", false), "music");
        assert_eq!(step("game", true), "game");
        assert_eq!(step("music", true), "game", "no priority: the game keeps the screen");
        assert_eq!(step("call", true), "game call", "priority takes it");
        assert_eq!(step("editor", true), "game", "and gives it back");
        assert_eq!(step("music", false), "music", "the game ended with the music in front");
        assert_eq!(step("editor", false), "");
    }
}

/// What the global shortcuts do, in the order of `HotkeysView::keys`.
pub const HOTKEYS: [(&str, &str); 4] =
    [("nextMode", "Ctrl+Alt+Shift+M"), ("brighter", "Ctrl+Alt+Shift+Up"), ("dimmer", "Ctrl+Alt+Shift+Down"), ("soundOutput", "Ctrl+Alt+Shift+A")];

#[derive(Clone, Debug, Default)]
pub struct HotkeysView {
    pub enabled: bool,
    pub keys: Vec<String>,
    /// malformed or taken by another program
    pub failed: Vec<bool>,
}

#[cfg(test)]
mod alarm_tests {
    use super::Alarm;
    use chrono::{TimeZone, Utc};

    #[test]
    fn rings_next_and_survives_the_settings() {
        let now = Utc.with_ymd_and_hms(2026, 12, 23, 8, 0, 0).unwrap(); // a Wednesday
        let at = |d, h| Utc.with_ymd_and_hms(2026, 12, d, h, 30, 0).unwrap().timestamp();
        let mut a = Alarm { slot: 2, on: true, time: 9 * 60 + 30, volume: 50, sound: 3, ..Default::default() };
        assert_eq!(a.next(&now), at(23, 9));
        a.time = 7 * 60 + 30; // gone for today
        assert_eq!(a.next(&now), at(24, 7));
        a.days[2] = true; // Wednesdays
        assert_eq!(a.next(&now), at(30, 7));
        a.at = a.next(&now);
        assert_eq!(Alarm::parse(&a.serialize()), Some(a));
        assert_eq!(Alarm::parse("9;1;480;0000000;50;0;0"), None);
    }
}

#[cfg(test)]
mod night_tests {
    #[test]
    fn spans_midnight() {
        let n = |from, to| super::Night { enabled: true, from, to, brightness: 0 };
        assert!(n(1380, 420).covers(1380) && n(1380, 420).covers(0) && n(1380, 420).covers(419));
        assert!(!n(1380, 420).covers(420) && !n(1380, 420).covers(1379));
        assert!(n(60, 120).covers(60) && !n(60, 120).covers(120));
        assert!(!n(60, 60).covers(60));
        assert!(!super::Night { enabled: false, ..n(0, 1439) }.covers(5));
    }
}

/// Keys of the built-in games: left, right, up, down, action; 0 starts the game.
pub const GAME_KEYS: [u8; 6] = [1, 2, 3, 4, 5, 0];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Builtin {
    Cosmonaut,
    Gallery,
    NoiseMeter,
    Tetris,
    Game2,
    Game3,
    ExitGame,
}

#[derive(Clone, Debug)]
pub enum Command {
    // ---- window / app
    SetPage(usize),
    SetTheme(Theme),
    SetCrt(bool),
    SetTrayIcon(TrayIcon),
    ShowWindow,
    Quit,
    /// the Modes page is visible: keep every mode running for the live thumbnails
    PreviewModes(bool),
    /// the window is visible: keep asking the speaker for its volume, it does not tell by itself
    WatchVolume(bool),
    /// the Claude page is visible
    PreviewClaude(bool),

    // ---- device
    Connect(bool),
    SetBrightness(u8),
    SetVolume(u8),
    SetComputerVolume(u8),
    PlayPause,
    PrevTrack,
    NextTrack,
    ScreenOnOff(bool),
    SyncTime,
    Builtin(Builtin),
    /// key of a built-in game (see `GAME_KEYS`), pressed or released
    GameKey(u8, bool),
    /// text card from one of the 12 apps
    DeviceNotifyCard { app: String, text: String },
    /// firmware popup `0x50` (icon only)
    DeviceNotifyIcon { app: String },
    RawHex(String),
    ConnectAudio,
    Discover,
    SetAwayEnabled(bool),
    SetAwayBrightness(u8),
    SetNight(Night),
    SetNoise(Noise),
    /// adds an alarm or replaces that of the same slot
    SetAlarm(Alarm),
    RemoveAlarm(u8),
    /// plays the sound of an alarm for a few seconds
    ListenAlarm { sound: u8, volume: u8 },
    /// adds a rule or replaces that of the same program
    SetAppRule(AppRule),
    RemoveAppRule(String),
    SetSystemRule(AppRule),
    RemoveSystemRule(String),
    SetHotkeysEnabled(bool),
    /// position in `HOTKEYS`, shortcut
    SetHotkey(usize, String),

    // ---- settings
    SetMac(String),
    SetChannel(u8),
    SetAutoConnect(bool),
    SetButtonAudio(bool),
    SetKeepalive(u32),
    SetChunkDelay(u32),
    SetZstdLevel(i32),
    SetCloseToTray(bool),
    SetStartHidden(bool),
    SetAutostart(bool),
    /// a catalog code or `auto`
    SetLanguage(String),
    /// `auto`, `24`, `12`
    SetTimeFormat(String),
    /// `auto` or a date pattern
    SetDateFormat(String),

    // ---- image + gallery
    /// all of them (folders: top-level files) to the gallery
    AddPaths(Vec<PathBuf>),
    /// a work to the gallery with this id, in place of what it was opened from; and to the speaker
    WorkSave { id: String, work: Box<crate::layers::Work>, send: bool },
    GallerySend(String),
    GalleryFavorite(String, bool),
    GalleryRemove(String),
    GalleryFilter(GalleryFilter),
    SetFolder(Option<PathBuf>),
    RescanFolder,
    FolderSend(PathBuf),

    // ---- community
    /// starts a listing
    CommunityFind(crate::community::Query),
    /// the next page
    CommunityMore,
    CommunityFit(Fit),
    /// a work to the gallery and, with `true`, to the speaker
    CommunityGet(i64, bool),
    // ---- faces of Divoom's store
    FacesSignIn { email: String, password: crate::watchfaces::Secret },
    FacesSignOut,
    /// the categories, and the faces of the first one
    FacesLoad,
    FacesClass(i64),
    FacesMore,
    FaceShow(i64),
    FaceFavorite(i64, bool),

    // ---- screen
    /// open the portal dialog (forget the remembered source)
    SelectSource,
    /// start with the remembered source
    StartCapture,
    StopCapture,
    SetRegion(NRect),
    StartStream,
    StopStream,
    SetFps(u32),
    SetCrisp(bool),
    SetQuality(i64),
    RestartPortals,

    // ---- live modes
    ShowLive(String),
    /// stop updating the device; the picture stays
    StopLive,
    Mode(String, ModeCommand),
    SetRotationMember(String, bool),
    StartRotation,
    RotationNext,
    SetRotationInterval(u32),
    SetNotifyEnabled(bool),
    SetNotifyDuration(u32),
    SetNotifyIgnore(Vec<String>),
    TestNotification,

    // ---- claude
    SetClaudeMode(bool),
    SetInterrupt(bool),
    SetIdleAlerts(bool),
    SetAlertCaption(bool),
    SetAgentsView(crate::faces::AgentsView),
    SetSounds(bool),
    /// all sound of the computer to the speaker: over USB (`true`) or Bluetooth
    /// where the sound goes when the speaker connects, see `SoundLinks::choice`
    SetSoundOutput(Option<bool>),
    /// see `SoundLinks::data_only`
    SetDataOnly(bool),
    /// choose this state's sound (and play it)
    PickSound(ClaudeState, String),
    /// play a sound without choosing it
    PreviewSound(ClaudeState, String),
    /// 10 s fake session + overlay on the device
    TestState(ClaudeState),
    /// overlay 10 s with the current scene of this state
    ShowStateOnDevice(ClaudeState),
    /// make the scene current and show it (overlay 10 s)
    PickScene(ClaudeState, String),
    SetSceneEnabled(ClaudeState, String, bool),
    SetCustomFace(ClaudeState, Option<PathBuf>),
    SetSceneMinutes(u32),
    ClearSessions,
    SetPort(u16),
    InstallHooks,
    UninstallHooks,

    // ---- added by the UI
    /// stop the rotation; the current mode stays on the device
    StopRotation,
    /// clear the log shown in the right panel (`--debug`)
    ClearLog,
}

/// Shared between the core and front-ends.
pub struct CoreShared {
    pub snapshot: RwLock<Arc<Snapshot>>,
    pub tx: tokio::sync::mpsc::UnboundedSender<Command>,
    pub repaint: RwLock<Option<Box<dyn Fn() + Send + Sync>>>,
}

#[derive(Clone)]
pub struct CoreHandle(pub Arc<CoreShared>);

impl CoreHandle {
    pub fn snapshot(&self) -> Arc<Snapshot> {
        self.0.snapshot.read().clone()
    }

    pub fn send(&self, cmd: Command) {
        let _ = self.0.tx.send(cmd);
    }

    /// Called by the core after publishing a new snapshot.
    pub fn set_repaint(&self, f: Box<dyn Fn() + Send + Sync>) {
        *self.0.repaint.write() = Some(f);
    }

    pub fn request_repaint(&self) {
        if let Some(f) = self.0.repaint.read().as_ref() {
            f();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn center_5x4() {
        let r = NRect::center_5x4(1920.0, 1080.0);
        assert!((r.h - 1.0).abs() < 1e-9);
        assert!((r.w * 1920.0 / (r.h * 1080.0) - 1.25).abs() < 1e-9);
        let r = NRect::center_5x4(100.0, 200.0);
        assert!((r.w - 1.0).abs() < 1e-9 && (r.y - (1.0 - r.h) / 2.0).abs() < 1e-9);
    }
}
