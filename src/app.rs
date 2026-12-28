//! The application controller (§4 and everything around it). One event loop owns all state —
//! like the Qt main thread did: UI commands, HTTP requests, worker events, mode timers, D-Bus
//! signals and capture events all arrive as [`Msg`]s and are handled one at a time. After each
//! batch a fresh [`Snapshot`] is published for the front-ends.

use crate::api::*;
use crate::community;
use crate::ownface;
use crate::watchfaces;
use crate::claude::{self, ClaudeMonitor, ClaudeState};
use crate::faces;
use crate::frame::{Content, Frame};
use crate::gallery::{Gallery, ItemSettings};
use crate::api::{AppRule, HOTKEYS, RuleSettings, Until, VOLUME_MAX};
use crate::api::Alarm;
use crate::http::{self, Response};
use crate::live::{ModeEvent, ModeHost, ModeSlot, Services, HostEffects};
use crate::media::{self, Animation};
use crate::notify_card;
use crate::platform::{bluez, capture, notifications, screensaver, tray};
use crate::protocol::{self, ColorDepth, Incoming};
use crate::rotation::{Rotation, RotationEffect};
use crate::settings::Settings;
use crate::sound;
use crate::worker::{DeviceWorker, LinkState, MediaJob, WorkerConfig, WorkerEvent};
use chrono::Local;
use rand::seq::SliceRandom;
use serde_json::{Value, json};
use std::collections::{BTreeMap, HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::sync::{mpsc, oneshot};

pub const DEFAULT_MAC: &str = "B1:21:81:05:E2:65";
pub const DEFAULT_PORT: u16 = 47800;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum TimerKind {
    Overlay,
    ClaudeApply,
    StateTest,
    Scene,
    RotationTick,
    ScreenTick,
    ScreenPreview,
    GallerySave,
    ClaudeExpire,
    Battery,
    #[cfg(desktop)]
    SoundLinks,
    Night,
    /// the speaker put a screen of its own over ours
    Redraw,
    /// the speaker is new on the link, see `Controller::settle`
    Settle,
    SourceAsk,
    /// whether the USB audio came after it was asked for
    #[cfg(desktop)]
    UsbCheck,
    ListenEnd,
    Volume,
    /// the forecast the speaker keeps
    Weather,
    #[cfg(desktop)]
    Foreground,
}

/// Looks at a speaker new on the link, one every two seconds. One that was just turned on
/// takes our volume and picture and then, still starting, goes back to its own.
const SETTLE: u8 = 8;
/// How often its volume is put right meanwhile; more would fight a hand on its buttons.
const SETTLE_FIXES: u8 = 3;

/// Work mode (`0x13`) of the speaker while it plays white noise.
const WORK_NOISE: i64 = 14;
/// Work mode with the sound of the USB cable; the USB sound card exists only in it.
#[cfg(desktop)]
const WORK_USB: u8 = 7;

/// The program in front, see `check_foreground`.
#[derive(Default)]
struct Front {
    program: String,
    /// seen once, not in force yet
    next: String,
    /// the user chose something else to show while this program is in front
    skip: bool,
    programs: Vec<String>,
    /// programs playing something in the last two checks: a gap between songs is no stop
    playing: [Vec<String>; 2],
    asking: bool,
}

/// Which way the sound of the computer goes to the speaker.
#[derive(Default)]
#[cfg_attr(not(desktop), allow(dead_code))]
struct SoundRoute {
    /// the user's choice, kept in the settings: USB, or else Bluetooth; `None` moves nothing
    usb: Option<bool>,
    keep: crate::api::KeepOutput,
    /// checks left that enforce the choice. The system picks an output of its own when one comes or
    /// goes; after that a change in its settings is respected until the next connection.
    settle: u8,
    /// checks with the Bluetooth audio not as wanted; a few, so as not to fight the speaker
    asks: u8,
    fallback: bool,
    /// the fallback is still to be announced on the speaker
    announce: bool,
}

impl SoundRoute {
    const SETTLE: u8 = 3;
    const ASKS: u8 = 6;
}

pub enum Msg {
    Cmd(Command),
    Http(http::Request, oneshot::Sender<Response>),
    Worker(WorkerEvent),
    Mode(ModeEvent),
    Timer(TimerKind, u64),
    Capture(capture::CaptureEvent),
    Notification(Result<notifications::DesktopNotification, String>),
    ScreenLock(bool),
    #[cfg(desktop)]
    Session(crate::platform::session::SessionEvent, std::sync::mpsc::Sender<()>),
    Battery(bluez::BatteryInfo),
    #[cfg(desktop)]
    SoundLinks(crate::api::SoundLinks, Option<String>),
    #[cfg(desktop)]
    Hotkey(usize),
    #[cfg(desktop)]
    Playing(Vec<String>),
    #[cfg(desktop)]
    ComputerVolume(Option<f32>),
    AudioConnect(bool, Result<(), String>),
    SoundPlayed(Result<(), String>),
    Discovered(Result<Vec<(String, String)>, String>),
    /// the speaker did not answer at the first address and is paired with the second
    #[cfg(target_os = "linux")]
    Moved(String, String),
    GalleryThumb(String, Option<Frame>),
    RuleImage(String, Result<(Vec<Frame>, u32), String>),
    FolderThumb(PathBuf, Option<Frame>),
    /// the number of the listing it belongs to
    Community(u64, community::Event),
    Watchfaces(u64, watchfaces::Event),
    /// a work is on the disk: what it was made from and whether it goes to the speaker
    WorkSaved(Option<String>, bool, Result<crate::gallery::NewWork, String>),
    SpeakerWeather(Result<crate::live::clock::SpeakerWeather, String>),
    ImageLoaded { req: u64, path: PathBuf, result: Result<Arc<Animation>, String>, fit: Option<Fit> },
    Rendered { req: u64, id: String, settings: ItemSettings, frames: Vec<Frame>, speed: u32 },
    PortalRestart(Result<(), String>),
    PortalCheck(Vec<String>),
    Tray(tray::TrayAction),
    HttpBound(u16, Result<(), String>),
}

#[derive(Clone, Debug, Default)]
pub struct StartOptions {
    pub connect: bool,
    pub image: Option<PathBuf>,
    pub debug: bool,
    pub with_tray: bool,
    pub screenshot: bool,
}

struct Faces {
    cache: HashMap<(ClaudeState, String), Arc<faces::Scene>>,
    custom: HashMap<ClaudeState, (Arc<Vec<Frame>>, u32)>,
    current: HashMap<ClaudeState, String>,
    bag: HashMap<ClaudeState, Vec<String>>,
    revision: u64,
}

struct Screen {
    capture: Option<capture::Capture>,
    status: CaptureStatus,
    source_size: Option<(u32, u32)>,
    region: NRect,
    fps: u32,
    crisp: bool,
    quality: i64,
    streaming: bool,
    paused: bool,
    busy: bool,
    last_sent: Option<Frame>,
    since_sent: Instant,
    fps_count: u32,
    fps_clock: Instant,
    actual_fps: f32,
    last_bytes: usize,
    error: Option<String>,
    stale: Vec<String>,
    preview: Option<Arc<image::RgbaImage>>,
    preview_counter: u64,
    seen_counter: u64,
    restore_token: Option<String>,
}

pub struct Controller {
    tx: mpsc::UnboundedSender<Msg>,
    rt: tokio::runtime::Handle,
    core: CoreHandle,
    opts: StartOptions,
    settings: Settings,
    worker: DeviceWorker,
    timers: HashMap<TimerKind, u64>,
    log: VecDeque<String>,
    log_arc: Arc<Vec<String>>,

    // device
    conn: Conn,
    device_info: BTreeMap<String, Value>,
    frames_log: VecDeque<String>,
    inflight: usize,
    mac: String,
    brightness: u8,
    battery: Option<u8>,
    audio_connected: bool,
    bluez_found: bool,
    discovering: bool,
    discovered: Vec<(String, String)>,

    // what is on the device (§4.1)
    mode: DisplayMode,
    active_live: Option<&'static str>,
    overlay_active: bool,
    /// that is the volume card
    volume_card: bool,
    interrupted: bool,
    away: bool,
    device_content: Option<Content>,
    idle_content: Option<Content>,
    last_manual: Option<Content>,
    live_job: u64,
    live_pending: bool,
    stream_job: u64,
    live_frames_sent: u64,
    last_transfer: String,
    mirror: Anim,
    last_sent_frame: Option<Frame>,

    // live modes
    modes: ModeHost,
    previewing: bool,
    rotation: Rotation,

    // claude
    claude: ClaudeMonitor,
    claude_interrupt: bool,
    alert_caption: bool,
    /// how running subagents show on the scenes (§11.8)
    agents_view: faces::AgentsView,
    sounds: bool,
    /// chosen sound per state (`sound::variants` id or `sound::OFF`)
    sound_variants: HashMap<ClaudeState, String>,
    sound: sound::Player,
    sound_links: crate::api::SoundLinks,
    /// 0..1, the output the computer plays on
    computer_volume: Option<f32>,
    /// the last volume set over the data link
    volume_asked: u8,
    sound_route: SoundRoute,
    autostart: bool,
    /// what the last status sound was for: the aggregate state and, while alerting, which
    /// sessions ask what (another question sounds again)
    sound_key: (ClaudeState, Vec<(String, String)>),
    sound_error: Option<String>,
    scene_minutes: u32,
    faces: Faces,
    shown_face: Option<ClaudeState>,
    shown_caption: Option<(String, String)>,
    /// the agents drawn on the shown scene: (view, agents, sessions with agents)
    shown_agents: (faces::AgentsView, usize, usize),
    variant_state: Option<ClaudeState>,
    port: u16,
    listening: bool,
    port_busy: bool,
    hooks_message: Option<(bool, String)>,
    hooks: claude::HooksState,

    // image + gallery
    /// the one of the gallery on the speaker
    image: Option<String>,
    image_req: u64,
    image_error: Option<String>,
    http: reqwest::Client,
    community: Arc<community::View>,
    community_serial: u64,
    watchfaces: Arc<watchfaces::View>,
    watchfaces_serial: u64,
    account: Option<watchfaces::Account>,
    speaker_id: Option<watchfaces::Speaker>,
    /// the face of the store shown in place of our content, and its picture
    watchface: Option<(i64, String, Option<Frame>)>,
    /// the speaker already got the files of this face
    watchface_tried: bool,
    /// where the faces of the user are in the speaker's memory
    slots: Vec<ownface::Slot>,
    /// [`ownface::key`] of what is being written to the speaker
    own_face_key: String,
    saves: [u32; 2],
    /// downloads of the current listing
    community_task: Option<tokio::task::JoinHandle<()>>,
    gallery: Gallery,
    gallery_view: Arc<Vec<GalleryItemView>>,
    folder_view: Arc<Vec<FolderItemView>>,
    gallery_changed: bool,
    thumbs_running: bool,
    folder_thumbs_running: bool,

    screen: Screen,

    // notifications, lock
    notify_enabled: bool,
    notify_duration: u32,
    notify_ignore: Vec<String>,
    notify_error: Option<String>,
    notify_guard: Option<notifications::MonitorGuard>,
    away_enabled: bool,
    away_brightness: u8,
    night: crate::api::Night,
    noise: crate::api::Noise,
    alarms: Vec<crate::api::Alarm>,
    /// what the speaker played before the noise (its work mode); it does not go back by itself
    noise_from: u8,
    noise_since: Instant,
    /// audio source (work mode) the speaker was asked for; it drops the link while it changes
    /// and shows a screen of its own
    source_want: Option<u8>,
    /// the user connected with the button: the audio follows once the speaker answers
    audio_want: bool,
    /// look at the work mode after this connection, see `UsbCheck`
    #[cfg(desktop)]
    usb_check: bool,
    #[cfg(desktop)]
    usb_asked: Option<Instant>,
    /// it is night and the user did not touch the screen since it fell
    night_on: bool,
    night_skip: bool,
    /// we turned the screen off (kept in the settings: the speaker stays off if we quit)
    night_off: bool,
    app_rules: Vec<AppRule>,
    system_rules: Vec<AppRule>,
    /// what the "start" or "wake" rule asks for once the speaker is connected; until when
    arrival: Option<(RuleSettings, Option<Instant>)>,
    /// looks and corrections left, see `SETTLE`
    settle: u8,
    settle_fixes: u8,
    /// what was on the speaker when the app quit (as in `live/lastShown`), until it is connected
    start_show: Option<String>,
    locked: bool,
    asleep: bool,
    /// the system waits for this to be dropped before it ends the session
    session_end: Option<std::sync::mpsc::Sender<()>>,
    /// modes kept running because they are busy, see `LiveMode::busy`
    held: Vec<&'static str>,
    /// a built-in game is on: live modes and cards do not draw over it
    game: bool,
    /// by mode, name of the clock we last tried to put in the speaker's memory
    own_clock_tried: HashMap<&'static str, String>,
    /// the speaker shows the clock of this mode, which it runs by itself
    own_clock_shown: Option<&'static str>,
    /// programs whose rules hold the screen, see `AppRule::update_held`
    rules_held: Vec<String>,
    /// the mode a rule shows over the chosen one, like the lock-screen clock
    rule_live: Option<&'static str>,
    /// what the rules in force ask for
    rule_want: RuleSettings,
    /// the same, less what the user has changed by hand since
    rule_set: RuleSettings,
    /// the screen as the user left it, and as last sent
    screen_user: bool,
    screen_sent: bool,
    /// gallery id of the image a rule shows, and the image once it is loaded
    rule_image: Option<(String, Option<Content>)>,
    #[cfg_attr(not(desktop), allow(dead_code))]
    front: Front,
    hotkeys_failed: Vec<bool>,
    #[cfg(desktop)]
    hotkeys: Option<crate::platform::hotkeys::Hotkeys>,

    tray: Option<tray::Tray>,
    tray_state: Option<tray::TrayState>,
    /// the catalog in use (`ui/language` may say `auto`)
    language_used: String,
    show_serial: u64,
    quit: bool,
    page: usize,
    theme: Theme,
    crt: bool,
}

fn avg_delay(delays: &[u32]) -> u32 {
    if delays.is_empty() {
        return 1000;
    }
    ((delays.iter().map(|&d| d as u64).sum::<u64>() / delays.len() as u64) as u32).max(20)
}

fn kb(bytes: usize) -> String {
    format!("{:.1}", bytes as f64 / 1024.0)
}

fn half_size(img: &image::RgbaImage) -> image::RgbaImage {
    // quick box downscale for the capture preview
    let (w, h) = (img.width() / 2, img.height() / 2);
    let mut out = image::RgbaImage::new(w.max(1), h.max(1));
    let src = img.as_raw();
    let sw = img.width() as usize;
    for y in 0..h as usize {
        for x in 0..w as usize {
            let mut acc = [0u32; 4];
            for (dx, dy) in [(0, 0), (1, 0), (0, 1), (1, 1)] {
                let i = ((2 * y + dy) * sw + 2 * x + dx) * 4;
                for c in 0..4 {
                    acc[c] += src[i + c] as u32;
                }
            }
            out.put_pixel(x as u32, y as u32, image::Rgba([(acc[0] / 4) as u8, (acc[1] / 4) as u8, (acc[2] / 4) as u8, (acc[3] / 4) as u8]));
        }
    }
    out
}

impl Controller {
    /// Builds the controller and the shared handle. Call [`Controller::run`] on the runtime.
    pub fn new(rt: tokio::runtime::Handle, settings: Settings, opts: StartOptions) -> (Controller, CoreHandle, mpsc::UnboundedReceiver<Msg>) {
        let (tx, rx) = mpsc::unbounded_channel::<Msg>();
        let (cmd_tx, mut cmd_rx) = mpsc::unbounded_channel::<Command>();
        let core = CoreHandle(Arc::new(CoreShared {
            snapshot: parking_lot::RwLock::new(Arc::new(Snapshot::default())),
            tx: cmd_tx,
            repaint: parking_lot::RwLock::new(None),
        }));
        {
            let tx = tx.clone();
            rt.spawn(async move {
                while let Some(c) = cmd_rx.recv().await {
                    if tx.send(Msg::Cmd(c)).is_err() {
                        break;
                    }
                }
            });
        }
        let wtx = tx.clone();
        let mac = crate::transport::normalize_mac(&settings.string("device/mac", DEFAULT_MAC));
        let worker = DeviceWorker::new(
            WorkerConfig {
                address: mac.clone(),
                channel: settings.int_in("device/channel", 1, 1, 30) as u8,
                chunk_delay_ms: settings.int_in("device/chunkDelay", 2, 0, 60) as u64,
                keepalive: settings.int_in("device/keepalive", 60, 0, 600) as u64,
            },
            Arc::new(move |e| {
                let _ = wtx.send(Msg::Worker(e));
            }),
        );
        let mtx = tx.clone();
        let services = Services {
            rt: rt.clone(),
            http: reqwest::Client::builder()
                .user_agent("minitoo-studio")
                .timeout(Duration::from_secs(20))
                .build()
                .unwrap_or_default(),
            sink: Arc::new(move |e| {
                let _ = mtx.send(Msg::Mode(e));
            }),
        };
        let http = services.http.clone();
        let modes = ModeHost::new(services);
        let mut rotation = Rotation::new(modes.ids().iter().filter(|id| crate::live::STUDIO.contains(id)).map(|s| s.to_string()).collect());
        rotation.set_members(&settings.list("live/rotation"));
        rotation.set_interval(settings.int_in("live/rotationInterval", 30, 10, 600) as u32);
        let gallery = Gallery::open(Gallery::default_dir());
        let screen = Screen {
            capture: None,
            status: CaptureStatus::Idle,
            source_size: None,
            region: NRect::FULL,
            fps: settings.int_in("screen/fps", 5, 1, 20) as u32,
            crisp: settings.bool("screen/crisp", false),
            quality: settings.int_in("screen/quality", 1, 0, 2),
            streaming: false,
            paused: false,
            busy: false,
            last_sent: None,
            since_sent: Instant::now(),
            fps_count: 0,
            fps_clock: Instant::now(),
            actual_fps: 0.0,
            last_bytes: 0,
            error: None,
            stale: Vec::new(),
            preview: None,
            preview_counter: 0,
            seen_counter: 0,
            restore_token: settings.opt_string("screen/restoreToken"),
        };
        let port = settings.int_in("claude/port", DEFAULT_PORT as i64, 1024, 65535) as u16;
        let c = Controller {
            tx,
            rt,
            core: core.clone(),
            worker,
            timers: HashMap::new(),
            log: VecDeque::new(),
            log_arc: Arc::new(Vec::new()),
            conn: Conn::Disconnected,
            device_info: BTreeMap::new(),
            frames_log: VecDeque::new(),
            inflight: 0,
            mac,
            brightness: settings.int_in("device/brightness", 80, 0, 100) as u8,
            battery: None,
            audio_connected: false,
            bluez_found: false,
            discovering: false,
            discovered: Vec::new(),
            mode: DisplayMode::Idle,
            active_live: None,
            overlay_active: false,
            volume_card: false,
            interrupted: false,
            away: false,
            device_content: None,
            idle_content: None,
            last_manual: None,
            live_job: 0,
            live_pending: false,
            stream_job: 0,
            live_frames_sent: 0,
            last_transfer: String::new(),
            mirror: Anim::default(),
            last_sent_frame: None,
            modes,
            previewing: false,
            rotation,
            claude: ClaudeMonitor::new(settings.bool("claude/idleAlerts", false)),
            claude_interrupt: settings.bool("claude/interrupt", true),
            alert_caption: settings.bool("claude/alertCaption", true),
            agents_view: faces::AgentsView::parse(&settings.string("claude/agentsView", "")).unwrap_or_default(),
            sounds: settings.bool("claude/sounds", true),
            sound_variants: ClaudeState::ALL
                .iter()
                .map(|&s| (s, sound::resolve(s, &settings.string(&format!("claude/sound/{}", s.id()), "")).to_string()))
                .collect(),
            sound: sound::Player::default(),
            sound_links: Default::default(),
            computer_volume: None,
            volume_asked: VOLUME_MAX,
            #[cfg(desktop)]
            autostart: crate::platform::autostart::enabled(),
            #[cfg(not(desktop))]
            autostart: false,
            sound_route: SoundRoute {
                usb: match settings.string("device/soundOutput", "").as_str() {
                    "usb" => Some(true),
                    "bluetooth" => Some(false),
                    _ => None,
                },
                ..Default::default()
            },
            sound_key: (ClaudeState::Chilling, Vec::new()),
            sound_error: None,
            scene_minutes: settings.int_in("claude/sceneMinutes", 5, 0, 120) as u32,
            faces: Faces { cache: HashMap::new(), custom: HashMap::new(), current: HashMap::new(), bag: HashMap::new(), revision: 1 },
            shown_face: None,
            shown_caption: None,
            shown_agents: (faces::AgentsView::Off, 0, 0),
            variant_state: None,
            port,
            listening: false,
            port_busy: false,
            hooks_message: None,
            hooks: claude::HooksState::Missing,
            image: None,
            image_req: 0,
            image_error: None,
            http,
            community: Arc::new(community::View { fit: Fit::from_i64(settings.int_in("community/fit", 0, 0, 2)), ..Default::default() }),
            community_serial: 0,
            watchfaces: Arc::default(),
            watchfaces_serial: 0,
            account: {
                let (user, token) = (settings.int("faces/userId", 0), settings.int("faces/token", 0));
                (user != 0 && token != 0).then_some(watchfaces::Account { user, token })
            },
            speaker_id: None,
            watchface: None,
            watchface_tried: false,
            slots: serde_json::from_str(&settings.string("faces/slots", "")).unwrap_or_default(),
            own_face_key: String::new(),
            saves: [0; 2],
            community_task: None,
            gallery,
            gallery_view: Arc::new(Vec::new()),
            folder_view: Arc::new(Vec::new()),
            gallery_changed: true,
            thumbs_running: false,
            folder_thumbs_running: false,
            screen,
            notify_enabled: settings.bool("notify/enabled", false),
            notify_duration: settings.int_in("notify/duration", 6, 2, 60) as u32,
            notify_ignore: settings.list("notify/ignore"),
            notify_error: None,
            notify_guard: None,
            away_enabled: settings.bool("away/enabled", true),
            away_brightness: settings.int_in("away/brightness", 15, 0, 100) as u8,
            alarms: settings.list("alarms").iter().filter_map(|a| Alarm::parse(a)).collect(),
            noise_from: settings.int_in("noise/from", 0, 0, 255) as u8,
            noise_since: Instant::now(),
            source_want: None,
            audio_want: false,
            #[cfg(desktop)]
            usb_check: false,
            #[cfg(desktop)]
            usb_asked: None,
            noise: crate::api::Noise {
                on: false, // the speaker tells
                minutes: settings.int_in("noise/minutes", 0, 0, 720) as u16,
                volume: std::array::from_fn(|i| settings.int_in(&format!("noise/volume{i}"), 0, 0, 100) as u8),
            },
            night: crate::api::Night {
                enabled: settings.bool("night/enabled", false),
                from: settings.int_in("night/from", 23 * 60, 0, 1439) as u16,
                to: settings.int_in("night/to", 7 * 60, 0, 1439) as u16,
                brightness: settings.int_in("night/brightness", 5, 0, 100) as u8,
            },
            night_on: false,
            night_skip: false,
            night_off: settings.bool("night/screenOff", false),
            system_rules: settings.list("live/systemRules").iter().filter_map(|r| AppRule::parse(r)).collect(),
            arrival: None,
            settle: 0,
            settle_fixes: 0,
            start_show: None,
            locked: false,
            asleep: false,
            session_end: None,
            held: Vec::new(),
            game: false,
            own_clock_tried: HashMap::new(),
            own_clock_shown: None,
            app_rules: settings.list("live/appRules").iter().filter_map(|r| AppRule::parse(r)).collect(),
            // a rule that never gives the screen back also outlives the app
            rules_held: settings.opt_string("live/ruleHeld").into_iter().collect(),
            rule_live: None,
            rule_want: RuleSettings::default(),
            rule_set: RuleSettings::default(),
            screen_user: true,
            screen_sent: !settings.bool("night/screenOff", false),
            rule_image: None,
            front: Front::default(),
            hotkeys_failed: vec![false; HOTKEYS.len()],
            #[cfg(desktop)]
            hotkeys: None,
            tray: None,
            tray_state: None,
            language_used: crate::i18n::current().code.clone(),
            show_serial: 0,
            quit: false,
            page: crate::ui::FACES_PAGE,
            theme: if settings.string("ui/theme", "beige") == "dark" { Theme::Dark } else { Theme::Beige },
            crt: settings.bool("ui/crt", true),
            settings,
            opts,
        };
        (c, core, rx)
    }

    /// The event loop. Returns when the app quits.
    pub async fn run(mut self, mut rx: mpsc::UnboundedReceiver<Msg>) {
        self.startup().await;
        self.publish();
        while let Some(msg) = rx.recv().await {
            self.handle(msg);
            // drain what is already queued, then publish once
            while let Ok(m) = rx.try_recv() {
                self.handle(m);
            }
            self.publish();
            if self.quit {
                break;
            }
        }
        self.shutdown();
        #[cfg(target_os = "linux")]
        {
            crate::platform::foreground::stop().await;
            crate::platform::audio::stop();
        }
    }

    fn shutdown(&mut self) {
        if self.gallery.is_dirty() {
            self.gallery.flush();
        }
        if let Some(c) = self.screen.capture.take() {
            c.stop();
        }
        self.notify_guard = None;
        self.leave(if self.session_end.is_some() { "shutdown" } else { "quit" });
        self.worker.shutdown();
        #[cfg(desktop)]
        {
            self.hotkeys = None;
        }
    }

    // ------------------------------------------------------------------ timers

    fn start_timer(&mut self, kind: TimerKind, ms: u64) {
        let g = self.timers.entry(kind).or_insert(0);
        *g += 1;
        let generation = *g;
        let tx = self.tx.clone();
        self.rt.spawn(async move {
            tokio::time::sleep(Duration::from_millis(ms)).await;
            let _ = tx.send(Msg::Timer(kind, generation));
        });
    }

    fn stop_timer(&mut self, kind: TimerKind) {
        *self.timers.entry(kind).or_insert(0) += 1;
    }

    fn timer_active(&self, kind: TimerKind, generation: u64) -> bool {
        self.timers.get(&kind) == Some(&generation)
    }

    // ------------------------------------------------------------------ startup (§14.3)

    async fn startup(&mut self) {
        crate::layers::clean(self.gallery.dir());
        self.import_old_works();
        // device link
        self.worker.start();
        // HTTP
        self.start_http(self.port).await;
        if self.opts.connect && self.settings.bool("device/autoConnect", true) {
            self.add_log(tr!("log.connecting", mac = self.mac));
            self.worker.set_want_connected(true);
        }
        // platform services
        let tx = self.tx.clone();
        screensaver::spawn_watch(&self.rt, Arc::new(move |active| {
            let _ = tx.send(Msg::ScreenLock(active));
        }));
        #[cfg(desktop)]
        if self.opts.connect {
            use crate::platform::session::{SessionEvent, spawn_watch};
            let tx = self.tx.clone();
            spawn_watch(move |e| {
                let (done, wait) = std::sync::mpsc::channel();
                if tx.send(Msg::Session(e, done)).is_ok() && e != SessionEvent::Wake {
                    let _ = wait.recv_timeout(Duration::from_secs(4));
                }
                if e == SessionEvent::Sleep {
                    // ponytail: time for the worker to send it; Windows gives 2 s, logind 5
                    std::thread::sleep(Duration::from_millis(700));
                }
            });
        }
        self.arrival = self.system_rule("start").map(|r| (r.set, None));
        if self.notify_enabled {
            self.start_notifications();
        }
        if self.opts.with_tray {
            self.spawn_tray();
        }
        self.start_timer(TimerKind::Battery, 1000);
        #[cfg(desktop)]
        self.start_timer(TimerKind::SoundLinks, 100);
        #[cfg(desktop)]
        self.start_timer(TimerKind::Foreground, 1000);
        self.check_night();
        self.start_timer(TimerKind::Night, 10_000);
        self.start_hotkeys();
        self.start_timer(TimerKind::ClaudeExpire, 10_000);
        self.hooks = claude::hooks_state(self.port);
        self.load_faces();
        self.request_missing_thumbs();
        self.screen.stale = capture::stale_portal_units();
        // a reminder that is on goes on by itself
        let sessions = self.claude.sessions();
        let fx = self.modes.acquire("water", &mut self.settings, &sessions);
        self.handle_fx("water", fx);
        self.modes.release("water", &mut self.settings, &sessions);
        // the picture asked for, Claude mode, live mode / rotation
        if let Some(p) = self.opts.image.clone() {
            self.command(Command::AddPaths(vec![p]));
        }
        if self.settings.bool("claude/modeOnStart", false) {
            self.set_claude_mode(true);
        }
        let live = self.settings.opt_string("live/onStart").unwrap_or_default();
        let view = self.system_rule("start").filter(|r| r.mode != AppRule::KEEP_VIEW);
        if let Some(rule) = view {
            match rule.image() {
                Some(_) => self.start_show = Some(rule.mode),
                None => self.show_live(&rule.mode),
            }
        } else if self.settings.bool("live/rotationOnStart", false) && self.rotation.count() > 0 {
            let fx = self.rotation.start(&live);
            self.apply_rotation(fx);
        } else if !live.is_empty() {
            self.show_live(&live);
        } else {
            self.start_show = self.settings.opt_string("live/lastShown");
        }
    }

    async fn start_http(&mut self, port: u16) {
        let (htx, mut hrx) = mpsc::unbounded_channel::<http::Incoming>();
        match http::serve(port, htx).await {
            Ok(_) => {
                self.listening = true;
                self.port_busy = false;
                let tx = self.tx.clone();
                self.rt.spawn(async move {
                    while let Some((req, reply)) = hrx.recv().await {
                        if tx.send(Msg::Http(req, reply)).is_err() {
                            break;
                        }
                    }
                });
            }
            Err(e) => {
                self.listening = false;
                self.port_busy = true;
                self.add_log(tr!("log.http_port_busy", port = port, error = e));
            }
        }
    }

    fn restart_http(&mut self, port: u16) {
        // the old listener keeps running until the process ends only if it was bound; binding
        // a new port is enough for the hooks, which always use the current one
        let tx = self.tx.clone();
        self.rt.spawn(async move {
            let (htx, mut hrx) = mpsc::unbounded_channel::<http::Incoming>();
            match http::serve(port, htx).await {
                Ok(_) => {
                    let _ = tx.send(Msg::HttpBound(port, Ok(())));
                    while let Some((req, reply)) = hrx.recv().await {
                        if tx.send(Msg::Http(req, reply)).is_err() {
                            break;
                        }
                    }
                }
                Err(e) => {
                    let _ = tx.send(Msg::HttpBound(port, Err(e.to_string())));
                }
            }
        });
    }

    fn spawn_tray(&mut self) {
        let tx = self.tx.clone();
        let state = self.tray_state_now();
        self.tray = tray::Tray::spawn(&self.rt, state.clone(), Arc::new(move |a| {
            let _ = tx.send(Msg::Tray(a));
        }));
        self.tray_state = Some(state);
    }

    // ------------------------------------------------------------------ dispatch

    fn handle(&mut self, msg: Msg) {
        match msg {
            Msg::Cmd(c) => self.command(c),
            Msg::Http(req, reply) => {
                let resp = self.route(req);
                let _ = reply.send(resp);
            }
            Msg::Worker(e) => self.worker_event(e),
            Msg::Mode(ev) => {
                let id = ev.id;
                let sessions = self.claude.sessions();
                let fx = self.modes.dispatch(ev, &mut self.settings, &sessions);
                self.handle_fx(id, fx);
            }
            Msg::Timer(kind, generation) => {
                if self.timer_active(kind, generation) {
                    self.timer(kind);
                }
            }
            Msg::Capture(e) => self.capture_event(e),
            Msg::Notification(n) => match n {
                Ok(n) => self.on_notification(&n),
                Err(e) => {
                    self.add_log(tr!("log.notifications_error", error = e));
                    self.notify_error = Some(e);
                }
            },
            Msg::ScreenLock(active) => {
                self.locked = active;
                self.set_away(active);
                self.show_held_rule();
            }
            #[cfg(desktop)]
            Msg::Session(e, done) => self.on_session(e, done),
            Msg::Battery(info) => self.on_battery(info),
            #[cfg(desktop)]
            Msg::SoundLinks(l, default) => self.on_sound_links(l, default),
            #[cfg(desktop)]
            Msg::Hotkey(i) => self.on_hotkey(i),
            Msg::AudioConnect(on, r) => {
                match r {
                    Ok(()) => self.add_log(if on { tr!("log.audio_connected") } else { tr!("log.audio_disconnected") }),
                    Err(e) => self.add_log(tr!("log.audio_error", error = e)),
                }
                self.start_timer(TimerKind::Battery, 3000);
            }
            Msg::SoundPlayed(r) => match r {
                Ok(()) => self.sound_error = None,
                // the same failure again (speaker not connected as audio) is logged once
                Err(e) if self.sound_error.as_ref() != Some(&e) => {
                    self.add_log(tr!("log.sound_error", error = e));
                    self.sound_error = Some(e);
                }
                Err(_) => {}
            },
            #[cfg(target_os = "linux")]
            Msg::Moved(old, new) => {
                if old == self.mac && self.conn != Conn::Connected {
                    self.add_log(tr!("log.new_address"));
                    self.command(Command::SetMac(new));
                }
            }
            Msg::Discovered(r) => {
                self.discovering = false;
                match r {
                    Ok(list) => self.discovered = list,
                    Err(e) => self.add_log(tr!("log.discovery_error", error = e)),
                }
            }
            Msg::GalleryThumb(id, frame) => {
                if let Some(f) = frame {
                    self.gallery.store_thumb(&id, f);
                    self.gallery_changed = true;
                }
            }
            #[cfg(desktop)]
            Msg::ComputerVolume(v) => self.computer_volume = v,
            #[cfg(desktop)]
            Msg::Playing(list) => {
                self.front.asking = false;
                self.front.playing.swap(0, 1);
                self.front.playing[0] = list;
            }
            Msg::RuleImage(id, result) => match (result, &mut self.rule_image) {
                (Ok((frames, speed)), Some((want, content))) if *want == id => {
                    *content = Some(Content::new(frames, speed));
                    if !self.away {
                        self.restore_content();
                    }
                }
                (Err(e), _) => {
                    let name = self.gallery.entry(&id).map(|e| e.name.clone()).unwrap_or(id);
                    self.add_log(tr!("app.open_failed", file = name, error = e));
                }
                _ => {}
            },
            Msg::FolderThumb(path, frame) => {
                if let Some(f) = frame {
                    self.gallery.store_folder_thumb(&path, f);
                    self.gallery_changed = true;
                }
            }
            Msg::Community(serial, ev) => self.community_event(serial, ev),
            Msg::WorkSaved(from, send, r) => self.work_saved(from, send, r),
            Msg::Watchfaces(serial, ev) => self.watchfaces_event(serial, ev),
            Msg::SpeakerWeather(r) => {
                let again = match r {
                    Ok(w) => {
                        if self.conn == Conn::Connected {
                            self.command_bytes(0x5f, w.now);
                            self.command_bytes(0x5d, w.forecast);
                        }
                        60
                    }
                    Err(_) => 5,
                };
                self.start_timer(TimerKind::Weather, again * 60_000);
            }
            Msg::ImageLoaded { req, path, result, fit } => self.image_loaded(req, path, result, fit),
            Msg::Rendered { req, id, settings, frames, speed } => self.rendered(req, id, settings, frames, speed),
            Msg::PortalRestart(r) => {
                match r {
                    Ok(()) => self.screen.error = None,
                    Err(e) => self.screen.error = Some(tr!("app.portal_restart_failed", error = e)),
                }
                let tx = self.tx.clone();
                self.rt.spawn(async move {
                    tokio::time::sleep(Duration::from_millis(1500)).await;
                    let stale = tokio::task::spawn_blocking(capture::stale_portal_units).await.unwrap_or_default();
                    let _ = tx.send(Msg::PortalCheck(stale));
                });
            }
            Msg::PortalCheck(stale) => self.screen.stale = stale,
            Msg::Tray(a) => match a {
                tray::TrayAction::ShowWindow => self.show_serial += 1,
                tray::TrayAction::ToggleClaude => {
                    let on = self.mode != DisplayMode::Claude;
                    self.set_claude_mode(on);
                }
                tray::TrayAction::StopStream => self.set_streaming(false),
                tray::TrayAction::ToggleScreen => self.command(Command::ScreenOnOff(!self.screen_sent)),
                tray::TrayAction::ShowMode(id) => self.command(Command::ShowLive(id.to_string())),
                tray::TrayAction::Sound(usb) => self.switch_sound(usb),
                tray::TrayAction::Quit => self.quit = true,
            },
            Msg::HttpBound(port, r) => match r {
                Ok(()) => {
                    self.listening = true;
                    self.port_busy = false;
                    self.add_log(tr!("log.http_listening", port = port));
                }
                Err(e) => {
                    self.listening = false;
                    self.port_busy = true;
                    self.add_log(tr!("log.http_port_busy", port = port, error = e));
                }
            },
        }
    }

    fn timer(&mut self, kind: TimerKind) {
        match kind {
            TimerKind::Overlay => {
                self.overlay_active = false;
                self.restore_content();
            }
            TimerKind::ClaudeApply => self.apply_claude_state(),
            TimerKind::StateTest => {
                if self.claude.end_forced_state() {
                    self.sessions_changed();
                }
            }
            TimerKind::Scene => self.next_scene(),
            TimerKind::RotationTick => {
                let fx = self.rotation.tick();
                let switched = matches!(fx, RotationEffect::Switch(_));
                self.apply_rotation(fx);
                if !switched && self.rotation.ticking() {
                    self.start_timer(TimerKind::RotationTick, 1000);
                }
            }
            TimerKind::ScreenTick => {
                self.screen_tick();
                if self.screen.streaming {
                    self.start_timer(TimerKind::ScreenTick, 1000 / self.screen.fps.max(1) as u64);
                }
            }
            TimerKind::ScreenPreview => {
                self.screen_preview();
                if self.screen.capture.is_some() {
                    self.start_timer(TimerKind::ScreenPreview, 100);
                }
            }
            TimerKind::GallerySave => {
                self.gallery.flush();
                self.gallery_changed = true;
            }
            TimerKind::ClaudeExpire => {
                if self.claude.expire(Local::now()) {
                    self.sessions_changed();
                }
                self.start_timer(TimerKind::ClaudeExpire, 10_000);
            }
            TimerKind::Volume => {
                // not between the parts of a picture on its way
                if self.conn == Conn::Connected && self.inflight == 0 {
                    self.command_bytes(0x09, vec![]);
                }
                self.start_timer(TimerKind::Volume, 1000);
            }
            TimerKind::Redraw => self.restore_content(),
            TimerKind::Settle => self.settle_look(),
            TimerKind::Weather => self.send_weather(),
            TimerKind::SourceAsk => {
                #[cfg(desktop)]
                {
                    self.usb_asked = Some(Instant::now()); // the link drops: do not ask twice
                }
                if let Some(m) = self.source_want {
                    self.command_bytes(0x05, vec![m]);
                }
            }
            #[cfg(desktop)]
            TimerKind::UsbCheck => {
                if !self.sound_links.usb {
                    // no cable: back to Bluetooth, and do not ask again until USB is seen
                    self.settings.set_bool("device/usbSeen", false);
                    self.source_want = None;
                    if self.device_info.get("workMode").and_then(Value::as_i64) == Some(WORK_USB as i64) {
                        self.switch_source(0, 0);
                    }
                }
            }
            TimerKind::ListenEnd => self.send_json(json!({"Command": "Alarm/Listen", "SoundType": 0, "StartFlag": 0, "Volume": 0})),
            TimerKind::Night => {
                self.check_night();
                self.start_timer(TimerKind::Night, 10_000);
            }
            #[cfg(desktop)]
            TimerKind::Foreground => {
                self.check_foreground();
                let tx = self.tx.clone();
                self.rt.spawn_blocking(move || tx.send(Msg::ComputerVolume(crate::platform::audio::volume())));
                self.start_timer(TimerKind::Foreground, 1000);
            }
            #[cfg(desktop)]
            TimerKind::SoundLinks => {
                self.check_sound_links();
                self.start_timer(TimerKind::SoundLinks, 2000);
            }
            TimerKind::Battery => {
                let mac = self.mac.clone();
                let tx = self.tx.clone();
                self.rt.spawn(async move {
                    let info = bluez::poll(mac).await;
                    let _ = tx.send(Msg::Battery(info));
                });
                self.start_timer(TimerKind::Battery, 30_000);
            }
        }
    }

    fn apply_formats(&mut self) {
        crate::i18n::set_formats(&self.settings.string("ui/timeFormat", "auto"), &self.settings.string("ui/dateFormat", "auto"));
        self.relocalize();
    }

    /// The language or a date/time format changed: live modes and the Claude scene are drawn
    /// again (the window and the tray read texts on every repaint).
    fn relocalize(&mut self) {
        let sessions = self.claude.sessions();
        for id in self.modes.ids() {
            if self.modes.running(id) {
                let fx = self.modes.refresh(id, &mut self.settings, &sessions);
                self.handle_fx(id, fx);
            }
        }
        if self.mode == DisplayMode::Claude {
            self.apply_claude_state();
        }
    }

    fn handle_fx(&mut self, id: &'static str, fx: HostEffects) {
        for l in fx.logs {
            self.add_log(l);
        }
        if let Some((frame, ms)) = fx.overlay {
            self.show_overlay(frame, ms);
        }
        if fx.alarm {
            self.play_samples(sound::timer_alarm());
        }
        if fx.device_changed && self.device_live() == Some(id) {
            self.submit_live();
        }
        let busy = self.modes.get(id).is_some_and(|s| s.mode.busy());
        if busy != self.held.contains(&id) {
            let sessions = self.claude.sessions();
            if busy {
                self.held.push(id);
                let fx = self.modes.acquire(id, &mut self.settings, &sessions);
                self.handle_fx(id, fx);
            } else {
                self.held.retain(|h| *h != id);
                self.modes.release(id, &mut self.settings, &sessions);
            }
        }
    }

    // ------------------------------------------------------------------ log

    fn add_log(&mut self, line: impl Into<String>) {
        let line = line.into();
        eprintln!("[minitoo] {line}");
        self.log.push_front(format!("{}  {line}", crate::i18n::time_hms(&Local::now())));
        self.log.truncate(200);
        self.log_arc = Arc::new(self.log.iter().cloned().collect());
    }

    // ------------------------------------------------------------------ device

    fn worker_config(&self) -> WorkerConfig {
        WorkerConfig {
            address: self.mac.clone(),
            channel: self.settings.int_in("device/channel", 1, 1, 30) as u8,
            chunk_delay_ms: self.settings.int_in("device/chunkDelay", 2, 0, 60) as u64,
            keepalive: self.settings.int_in("device/keepalive", 60, 0, 600) as u64,
        }
    }

    /// The links as they are, with what the user chose.
    fn sound_view(&self) -> crate::api::SoundLinks {
        crate::api::SoundLinks {
            fallback: self.sound_route.fallback,
            choice: self.sound_route.usb,
            data_only: self.settings.bool("device/dataOnly", false),
            ..self.sound_links
        }
    }

    /// Connects the speaker as audio, or takes it off.
    fn connect_audio(&mut self, on: bool) {
        if !self.bluez_found {
            self.add_log(tr!("log.bluez_not_found"));
            return;
        }
        if on {
            self.add_log(tr!("log.connecting_audio"));
        }
        let (mac, tx) = (self.mac.clone(), self.tx.clone());
        self.rt.spawn(async move {
            let r = bluez::connect_audio(mac, on).await;
            let _ = tx.send(Msg::AudioConnect(on, r));
        });
    }

    fn apply_device_config(&mut self) {
        self.worker.configure(self.worker_config());
    }

    fn worker_event(&mut self, e: WorkerEvent) {
        match e {
            WorkerEvent::State(s) => {
                #[cfg(target_os = "linux")]
                if s == LinkState::Disconnected && self.conn == Conn::Connecting && !crate::transport::is_device_path(&self.mac) {
                    let (tx, mac) = (self.tx.clone(), self.mac.clone());
                    self.rt.spawn(async move {
                        if let Some(new) = bluez::moved_to(&mac).await {
                            let _ = tx.send(Msg::Moved(mac, new));
                        }
                    });
                }
                self.conn = match s {
                    LinkState::Disconnected => Conn::Disconnected,
                    LinkState::Connecting => Conn::Connecting,
                    LinkState::Connected => Conn::Connected,
                };
                if s == LinkState::Connected {
                    if std::mem::take(&mut self.audio_want) && !self.sound_view().cable_only() {
                        self.connect_audio(true);
                    }
                    self.game = false;
                    self.sound_route.settle = SoundRoute::SETTLE;
                    self.device_info.remove("volume");
                    self.arrive();
                    self.settle();
                    // the speaker starts on Bluetooth even with the cable in
                    #[cfg(desktop)]
                    {
                        let lately = self.usb_asked.is_some_and(|t| t.elapsed() < Duration::from_secs(30));
                        self.usb_check = !lately && self.sound_route.usb != Some(false) && self.settings.bool("device/usbSeen", false);
                    }
                    self.query_device_info();
                    self.start_timer(TimerKind::Weather, 3000);
                    self.sync_alarms();
                    // the speaker keeps whatever brightness it had (say, the lock-screen 15% of an
                    // app that quit while locked): set ours
                    self.apply_brightness();
                    if self.native_clock() {
                        self.start_timer(TimerKind::Redraw, 300);
                    }
                }
            }
            WorkerEvent::Log(l) => self.add_log(l),
            WorkerEvent::MediaSent { id, bytes, frames, ms, ok } => self.on_media_sent(id, bytes, frames, ms, ok),
            WorkerEvent::ClockSaved { name, ok } if name.starts_with("face ") => self.watchface_saved(&name, ok),
            WorkerEvent::ClockSaved { name, ok } => {
                let saved = format!("{name} {}", self.mac);
                if ok && let Some(id) = self.own_clock_tried.iter().find(|t| *t.1 == saved).map(|t| *t.0) {
                    self.settings.set_string(&format!("{id}/onSpeaker"), &saved);
                }
                // saving may have changed the screen
                self.submit_live();
            }
            WorkerEvent::Frame(f) => self.on_frame(f),
        }
    }

    fn command_bytes(&self, cmd: u8, args: Vec<u8>) {
        self.worker.submit_command(cmd, args);
    }

    fn send_json(&self, v: Value) {
        self.command_bytes(0x01, serde_json::to_vec(&v).unwrap_or_default());
    }

    fn switch_source(&mut self, mode: u8, delay_ms: u64) {
        self.source_want = Some(mode);
        self.start_timer(TimerKind::SourceAsk, delay_ms);
    }

    /// After the noise the speaker stays on Bluetooth with its music screen, whatever it played before.
    fn noise_ended(&mut self) {
        self.noise.on = false;
        self.start_timer(TimerKind::Redraw, 300);
        if self.noise_from != 0 {
            self.switch_source(self.noise_from, 1200); // at once it would be ignored
        }
    }

    fn alarms_changed(&mut self) {
        let list: Vec<String> = self.alarms.iter().map(Alarm::serialize).collect();
        self.settings.set_list("alarms", &list);
    }

    /// Gives the speaker the alarms of the app, which may have changed without a connection.
    fn sync_alarms(&mut self) {
        let now = Local::now();
        for a in &mut self.alarms {
            if !a.once() {
                a.at = a.next(&now);
            } else if a.at <= now.timestamp() {
                a.on = false; // rang while the app was closed
            }
        }
        self.alarms_changed();
        for slot in 0..Alarm::SLOTS {
            match self.alarms.iter().find(|a| a.slot == slot) {
                Some(a) => self.send_json(a.request()),
                None => self.send_json(json!({"Command": "Alarm/Del", "AlarmId": Alarm::id(slot)})),
            }
        }
    }

    fn query_device_info(&self) {
        for op in [0x09u8, 0x0b, 0x13, 0x76, 0x06, 0x15] {
            self.command_bytes(op, vec![]);
        }
        // never without the zero: the speaker then forgets its number in Divoom's service
        self.command_bytes(0xbd, vec![0x2b, 0x00]);
        self.send_json(json!({"Command": "WhiteNoise/Get"}));
        self.command_bytes(0xbd, vec![0x18]);
    }

    /// The brightness for now: the user's, less while locked or at night; 0 in a night with the
    /// screen off.
    fn brightness_now(&self) -> u8 {
        let lock_rule = self.lock_rule().brightness.is_some();
        let v = if self.away && !lock_rule { self.away_brightness } else { self.rule_set.brightness.unwrap_or(self.brightness) };
        // a rule may keep the screen on in a night that would turn it off
        let dim = self.night_on && (self.night.brightness > 0 || self.rule_set.screen != Some(true));
        if dim { v.min(self.night.brightness) } else { v }
    }

    fn apply_brightness(&mut self) {
        if self.conn != Conn::Connected {
            return; // done on connection
        }
        let rule = self.rule_set.screen;
        let off = rule.map_or(self.night_on && self.night.brightness == 0, |on| !on);
        let on = !off && rule.unwrap_or(self.screen_user);
        if off || rule.is_some() || on != self.screen_sent {
            self.send_screen(on);
        }
        if off != self.night_off {
            self.night_off = off;
            self.settings.set_bool("night/screenOff", off);
        }
        if !off {
            self.send_brightness(self.brightness_now());
        }
    }

    fn send_screen(&mut self, on: bool) {
        self.screen_sent = on;
        self.send_json(json!({"Command": "Channel/OnOffScreen", "OnOff": if on { 1 } else { 0 }}));
        self.set_info("screenOn", json!(on));
    }

    /// The speaker over Bluetooth is the output of the computer: the volumes of both are
    /// one, kept the same by the Bluetooth audio link.
    fn one_volume(&self) -> bool {
        self.sound_links.on_bluetooth && self.computer_volume.is_some()
    }

    fn speaker_volume(&self) -> Option<u8> {
        if self.one_volume() {
            return self.computer_volume.map(|v| (v * VOLUME_MAX as f32).round() as u8);
        }
        let told = self.device_info.get("volume")?.as_i64()?.clamp(0, 15) as u8;
        // asked over the data link, it says 15 for the top two steps
        Some(match told {
            15 if self.volume_asked == 15 => 15,
            15 => VOLUME_MAX,
            v => v,
        })
    }

    /// The volume the speaker should have: that of the rule in force, or the last one it had.
    fn volume_wanted(&self) -> Option<u8> {
        let last = self.settings.int_in("device/volume", -1, -1, VOLUME_MAX as i64);
        self.rule_want.volume.or(u8::try_from(last).ok())
    }

    /// Keeps the volume for the next connection, unless a rule set it.
    fn keep_volume(&mut self, v: u8) {
        // a speaker muted for a moment should not come back silent
        if v > 0 && self.rule_want.volume.is_none() && self.settings.int("device/volume", -1) != v as i64 {
            self.settings.set_int("device/volume", v as i64);
        }
    }

    /// Gives a speaker new on the link its volume and picture, and sees that they stay.
    fn settle(&mut self) {
        self.settle = SETTLE;
        self.settle_fixes = SETTLE_FIXES;
        if let Some(v) = self.volume_wanted() {
            self.set_volume(v);
        }
        self.start_timer(TimerKind::Settle, 3000);
    }

    fn settle_look(&mut self) {
        if self.settle == 0 || self.conn != Conn::Connected {
            return;
        }
        if self.settle == SETTLE && !self.game && !self.noise.on {
            match self.start_show.take() {
                Some(what) => self.show_again(&what),
                None => self.restore_content(),
            }
        }
        self.settle -= 1;
        match (self.volume_wanted(), self.speaker_volume()) {
            (Some(want), Some(now)) if want != now && self.settle_fixes > 0 => {
                self.settle_fixes -= 1;
                self.set_volume(want);
            }
            _ => self.command_bytes(0x09, vec![]),
        }
        if self.settle > 0 {
            self.start_timer(TimerKind::Settle, 2000);
        }
    }

    /// `image:` and a gallery id, or `face:` and the number and name of a face of the store.
    fn show_again(&mut self, what: &str) {
        if let Some(id) = what.strip_prefix("image:") {
            self.gallery_send(id);
        } else if let Some((id, name)) = what.strip_prefix("face:").and_then(|f| f.split_once(' '))
            && let Ok(id) = id.parse()
        {
            self.watchface = Some((id, name.to_string(), None));
            self.watchface_tried = false;
            self.restore_content();
        }
    }

    fn set_volume(&mut self, v: u8) {
        let v = v.min(VOLUME_MAX);
        self.volume_asked = v;
        let level = v as f32 / VOLUME_MAX as f32;
        let v = v.min(15); // the command takes no more
        self.command_bytes(0x08, vec![v]);
        self.command_bytes(0x09, vec![]);
        self.set_info("volume", json!(v));
        #[cfg(desktop)]
        if self.one_volume() {
            self.set_computer_volume(level);
            #[cfg(target_os = "linux")]
            return; // it goes over AVRCP by itself, in all its steps
        }
        #[cfg(not(desktop))]
        let _ = level;
        // and over AVRCP, or the next sync of the audio link sets the old volume back
        let mac = self.mac.clone();
        self.rt.spawn(async move {
            if let Err(e) = bluez::set_volume(mac, v).await {
                log::debug!("AVRCP volume: {e}");
            }
        });
    }

    #[cfg(desktop)]
    fn set_computer_volume(&mut self, level: f32) {
        self.computer_volume = Some(level);
        self.rt.spawn_blocking(move || {
            if let Err(e) = crate::platform::audio::set_volume(level) {
                log::debug!("computer volume: {e}");
            }
        });
    }

    /// Follows what the rules in force ask for; what they changed goes back when they end,
    /// unless the user has changed it since.
    fn follow_rule_settings(&mut self, want: RuleSettings) {
        let known = self.device_info.contains_key("volume");
        let volume = self.speaker_volume().filter(|_| known).map(i64::from);
        let (true, Some(volume)) = (self.conn == Conn::Connected, volume) else { return };
        if want == self.rule_want {
            return;
        }
        let old = std::mem::replace(&mut self.rule_want, want);
        if want.volume != old.volume {
            match (want.volume, old.volume) {
                (Some(v), _) => self.set_volume(v),
                // changed by hand meanwhile
                (None, Some(ours)) if i64::from(ours) != volume && self.settle == 0 => self.keep_volume(volume as u8),
                (None, _) => {
                    if let Some(v) = self.volume_wanted() {
                        self.set_volume(v);
                    }
                }
            }
        }
        if want.brightness != old.brightness {
            self.rule_set.brightness = want.brightness;
        }
        if want.screen != old.screen {
            self.rule_set.screen = want.screen;
        }
        if want.brightness != old.brightness || want.screen != old.screen {
            self.apply_brightness();
        }
    }

    fn check_night(&mut self) {
        use chrono::Timelike;
        let now = Local::now();
        let night = self.night.covers((now.hour() * 60 + now.minute()) as u16);
        self.night_skip &= night;
        let on = night && !self.night_skip;
        if on != self.night_on {
            self.night_on = on;
            self.apply_brightness();
        }
    }

    /// The user set the screen by hand at night: leave it so until the next one.
    fn skip_night(&mut self) {
        if self.night_on {
            self.night_skip = true;
            self.night_on = false;
        }
    }

    fn send_brightness(&self, v: u8) {
        self.command_bytes(0x74, vec![v]);
        self.send_json(json!({"Brightness": v, "Command": "Channel/SetBrightness"}));
    }

    fn set_info(&mut self, key: &str, v: Value) {
        self.device_info.insert(key.to_string(), v);
    }

    fn on_frame(&mut self, f: Incoming) {
        if f.cmd == 0x8b {
            return; // media flow control
        }
        let byte = |i: usize| f.data.get(i).map(|&b| b as i64).unwrap_or(-1);
        let mut interesting = true;
        match f.cmd {
            0xf7 => {
                self.set_info("heartbeat", json!(protocol::hex(&f.data)));
                interesting = false;
            }
            0x09 => {
                let told = json!(byte(0));
                interesting = self.device_info.get("volume") != Some(&told);
                if interesting && byte(0) < 15 {
                    self.volume_asked = VOLUME_MAX; // moved on the speaker: its next 15 is the top
                }
                self.set_info("volume", told);
                if self.settle == 0 && !self.asleep
                    && let Some(v) = self.speaker_volume()
                {
                    self.keep_volume(v);
                }
            }
            0x0b => self.set_info("playing", json!(byte(0) == 1)),
            0x13 => {
                self.set_info("workMode", json!(byte(0)));
                // it says 0 both on the way into the noise and at its end
                if byte(0) == 0 && self.noise.on && self.noise_since.elapsed() > Duration::from_secs(5) {
                    self.noise_ended(); // by its timer or on the speaker
                }
                if self.source_want.is_some_and(|m| m as i64 == byte(0)) {
                    self.source_want = None;
                    self.start_timer(TimerKind::Redraw, 300);
                }
                #[cfg(desktop)]
                if std::mem::take(&mut self.usb_check) && byte(0) == 0 && !self.noise.on {
                    self.switch_source(WORK_USB, 100);
                    self.start_timer(TimerKind::UsbCheck, 15_000);
                }
            }
            0x15 => self.set_info("sdCard", json!(byte(0))),
            0x06 => self.set_info("level06", json!(byte(0))),
            0x76 => {
                let len = byte(0).max(0) as usize;
                let name = f.data.get(1..(1 + len).min(f.data.len())).map(|s| String::from_utf8_lossy(s).into_owned()).unwrap_or_default();
                self.set_info("name", json!(name));
            }
            0x32 => self.set_info("brightnessAck", json!(byte(0))),
            0x01 => {
                if let Ok(o) = serde_json::from_slice::<Value>(&f.data) {
                    let command = o.get("Command").and_then(|c| c.as_str()).unwrap_or("").to_string();
                    if command.starts_with("Tomato/") {
                        interesting = false;
                    }
                    if command == "Alarm/DevUpdate" && o.get("EnableFlag").and_then(Value::as_i64) == Some(0) {
                        let id = o.get("AlarmId").and_then(Value::as_i64);
                        if let Some(a) = self.alarms.iter_mut().find(|a| a.once() && Some(Alarm::id(a.slot)) == id) {
                            a.on = false; // it rang
                            self.alarms_changed();
                        }
                    }
                    if command == "WhiteNoise/Get" {
                        self.noise.on = o.get("OnOff").and_then(Value::as_i64) == Some(1);
                    }
                    if !command.is_empty() {
                        self.set_info(&format!("json:{command}"), o);
                    }
                }
            }
            // its number and password in Divoom's service: not for the log nor for `/device`
            0xbd if byte(0) == 0x2b => {
                interesting = false;
                if let Some(b) = f.data.get(1..9) {
                    let number = |i: usize| u32::from_le_bytes([b[i], b[i + 1], b[i + 2], b[i + 3]]);
                    self.speaker_id = Some((number(0), number(4))).filter(|s| s.0 != 0);
                    Arc::make_mut(&mut self.watchfaces).speaker = self.speaker_id.is_some();
                }
            }
            // "I do not have this clock"
            0xbd if byte(0) == 0x2a => {
                let asked = f.data.get(1..5).map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]) as i64);
                self.watchface_install(asked);
            }
            0xbd => {
                if byte(0) == 0x13 {
                    interesting = false; // after every media transfer
                }
                let rest = f.data.get(1..).map(protocol::hex).unwrap_or_default();
                self.set_info(&format!("ext_{:02x}", byte(0).max(0)), json!(rest));
            }
            other => self.set_info(&format!("op_{other:02x}"), json!(protocol::hex(&f.data))),
        }
        if interesting {
            let mut raw = vec![0x01];
            raw.extend_from_slice(&f.raw);
            self.frames_log.push_front(format!("{} {}", crate::i18n::time_hms(&Local::now()), protocol::hex(&f.raw)));
            self.frames_log.truncate(100);
        }
    }

    // ------------------------------------------------------------------ submit (§4.2)

    fn submit(&mut self, frames: Vec<Frame>, speed: u32, level: i32, depth: ColorDepth, streaming: bool) -> u64 {
        if frames.is_empty() {
            return 0;
        }
        self.inflight += 1;
        self.own_clock_shown = None;
        self.device_content = Some(Content::new(frames.clone(), speed));
        self.last_sent_frame = frames.first().cloned();
        self.mirror = Anim { frames: Arc::new(frames.clone()), speed, revision: self.mirror.revision + 1 };
        self.worker.submit_media(MediaJob { id: 0, frames, speed, level, depth, streaming })
    }

    fn zstd_level(&self) -> i32 {
        self.settings.int_in("device/zstdLevel", 19, 1, 22) as i32
    }

    fn on_media_sent(&mut self, id: u64, bytes: usize, frames: usize, ms: u64, ok: bool) {
        self.inflight = self.inflight.saturating_sub(1);
        if id == self.live_job {
            self.live_job = 0;
            if ok {
                self.live_frames_sent += 1;
                let title = self.device_live().and_then(|m| self.modes.get(m)).map(|s| s.mode.title()).unwrap_or("");
                self.last_transfer = tr!("app.transfer.live", title = title, kb = kb(bytes), ms = ms);
                self.save_own_clock();
            }
            if self.live_pending && self.device_live().is_some() && !self.overlay_active && !self.interrupted {
                self.submit_live();
            }
        } else if id == self.stream_job {
            self.mark_delivered(bytes, ok);
            if ok {
                self.last_transfer = tr!("app.transfer.stream", kb = kb(bytes), ms = ms);
            }
        } else if ok {
            self.last_transfer = trn!("app.transfer.media", frames, kb = kb(bytes), ms = ms);
            self.add_log(tr!("log.sent", transfer = self.last_transfer));
        }
        if self.live_pending && self.inflight == 0 && self.native_clock() {
            self.submit_live();
        }
    }

    fn device_live(&self) -> Option<&'static str> {
        if self.away {
            return self.modes.static_id("clock");
        }
        if self.covered() {
            return self.rule_live;
        }
        if self.mode == DisplayMode::Live { self.active_live } else { None }
    }

    /// Something is shown over the chosen mode: the lock-screen clock or what an app rule shows.
    fn covered(&self) -> bool {
        self.away || self.rule_live.is_some() || self.rule_image.is_some()
    }

    fn set_rule_shown(&mut self, id: Option<&'static str>, image: Option<String>) {
        if id == self.rule_live && image.as_ref() == self.rule_image.as_ref().map(|(i, _)| i) {
            return;
        }
        self.save_idle_content();
        let sessions = self.claude.sessions();
        let old = std::mem::replace(&mut self.rule_live, id);
        if let Some(id) = id {
            let fx = self.modes.acquire(id, &mut self.settings, &sessions);
            self.handle_fx(id, HostEffects { device_changed: false, ..fx });
            self.screen.paused = true;
        }
        self.live_pending = false;
        self.rule_image = image.map(|id| (id, None));
        if self.rule_image.is_some() {
            self.screen.paused = true;
            self.load_rule_image();
        }
        if !self.away {
            self.restore_content();
        }
        if let Some(old) = old {
            self.modes.release(old, &mut self.settings, &sessions);
        }
        self.apply_claude_state();
    }

    /// Loads the image as the editor left it; until then the screen stays as it is.
    fn load_rule_image(&self) {
        let Some((id, _)) = self.rule_image.clone() else { return };
        let Some(path) = self.gallery.file_path(&id) else { return };
        let settings = self.gallery.entry(&id).and_then(|e| e.settings);
        let tx = self.tx.clone();
        self.rt.spawn_blocking(move || {
            let result = media::load(&path, media::MAX_LOAD_FRAMES).map(|a| match settings {
                Some(s) => media::device_frames(&a, s.crop, s.fit, s.pixel_art),
                None => media::device_frames(&a, media::default_crop(a.width, a.height), Fit::Crop, media::auto_pixel_art(a.width, a.height)),
            });
            let _ = tx.send(Msg::RuleImage(id, result));
        });
    }

    /// The user chose what to show: the rule of the program in front waits for the next switch.
    fn skip_rule(&mut self) {
        self.front.skip = true;
        self.rules_held.clear();
        self.show_held_rule();
    }

    fn app_rules_changed(&mut self) {
        let list: Vec<String> = self.app_rules.iter().map(AppRule::serialize).collect();
        self.settings.set_list("live/appRules", &list);
        #[cfg(desktop)]
        self.apply_app_rules();
    }

    fn system_rule(&self, event: &str) -> Option<AppRule> {
        self.system_rules.iter().find(|r| r.program == event).cloned()
    }

    /// What the "lock" rule asks for, while the computer is locked.
    fn lock_rule(&self) -> RuleSettings {
        self.system_rule("lock").filter(|_| self.locked).map(|r| r.set).unwrap_or_default()
    }

    fn system_rules_changed(&mut self) {
        let list: Vec<String> = self.system_rules.iter().map(AppRule::serialize).collect();
        self.settings.set_list("live/systemRules", &list);
    }

    /// The "start" or "wake" rule: its values become the user's.
    fn arrive(&mut self) {
        let Some((set, until)) = self.arrival.take() else { return };
        if until.is_some_and(|t| Instant::now() > t) {
            return;
        }
        if let Some(v) = set.brightness {
            self.brightness = v;
            self.settings.set_int("device/brightness", v as i64);
        }
        if let Some(on) = set.screen {
            self.screen_user = on;
            self.screen_sent = !on; // the speaker may differ from what we last sent
        }
        if let Some(v) = set.volume {
            self.settings.set_int("device/volume", v as i64); // `settle` sets it
        }
    }

    /// The rule for sleep, shutdown or quitting. The user's own values stay as they are.
    fn leave(&mut self, event: &str) {
        // what we sent is a film of one minute: hand over to the clock the speaker runs itself
        if self.conn == Conn::Connected && self.device_live() == Some("clock") && self.settings.string("clock/onSpeaker", "").ends_with(&self.mac) {
            self.show_own_clock("clock", protocol::OWN_CLOCK_ID);
        }
        let Some(set) = self.system_rule(event).map(|r| r.set).filter(|_| self.conn == Conn::Connected) else { return };
        if let Some(v) = set.volume {
            self.command_bytes(0x08, vec![v.min(15)]);
        }
        if let Some(v) = set.brightness {
            self.send_brightness(v);
        }
        if let Some(on) = set.screen {
            self.send_screen(on);
            // the next start turns it on again
            self.settings.set_bool("night/screenOff", !on);
        }
        if set.power_off {
            self.command_bytes(protocol::POWER_OFF, vec![]);
        }
    }

    #[cfg(desktop)]
    fn on_session(&mut self, e: crate::platform::session::SessionEvent, done: std::sync::mpsc::Sender<()>) {
        use crate::platform::session::SessionEvent;
        match e {
            SessionEvent::End => {
                self.session_end = Some(done);
                self.quit = true;
            }
            SessionEvent::Sleep if !self.asleep => {
                self.asleep = true;
                self.leave("sleep");
            }
            SessionEvent::Wake if self.asleep => {
                self.asleep = false;
                // now, if the link survived, and again once it is back
                let arrival = self.system_rule("wake").map(|r| (r.set, Some(Instant::now() + Duration::from_secs(120))));
                self.arrival = arrival;
                if self.conn == Conn::Connected {
                    self.arrive();
                    self.settle();
                    self.apply_brightness();
                    self.arrival = arrival;
                }
            }
            _ => {}
        }
    }

    fn show_held_rule(&mut self) {
        let (rule, mut set) = AppRule::in_force(&self.rules_held, &self.app_rules);
        let lock = self.lock_rule();
        set.volume = lock.volume.or(set.volume);
        set.brightness = lock.brightness.or(set.brightness);
        set.screen = lock.screen.or(set.screen);
        let id = rule.and_then(|r| self.modes.static_id(&r.mode));
        let image = rule.and_then(|r| r.image()).filter(|i| self.gallery.entry(i).is_some()).map(String::from);
        self.set_rule_shown(id, image);
        self.follow_rule_settings(set);
        let lasting = |p: &&String| self.app_rules.iter().any(|r| r.program == **p && r.until == Until::Never);
        let lasting = self.rules_held.iter().rev().find(lasting).cloned().unwrap_or_default();
        if self.settings.string("live/ruleHeld", "") != lasting {
            self.settings.set_string("live/ruleHeld", &lasting);
        }
    }

    #[cfg(desktop)]
    fn apply_app_rules(&mut self) {
        use crate::platform::foreground;
        let front = self.front.program.as_str();
        let playing = &self.front.playing;
        AppRule::update_held(&mut self.rules_held, &self.app_rules, Some(front).filter(|_| !self.front.skip), |r| match r.until {
            _ if playing.iter().any(|p| r.waits(p)) => false,
            Until::Other => r.program != front,
            Until::Minimize => !foreground::has_open_window(&r.program),
            Until::Close => !foreground::is_running(&r.program),
            Until::Never => false,
        });
        self.show_held_rule();
    }

    /// Follows the program in front. A new one counts when seen twice, so passing by does not
    /// flicker; our own window changes nothing.
    #[cfg(desktop)]
    fn check_foreground(&mut self) {
        use crate::platform::foreground;
        self.front.programs = if self.page == crate::ui::RULES_PAGE { foreground::with_windows() } else { Vec::new() };
        self.front.programs.retain(|p| p != "minitoo-studio");
        if self.app_rules.is_empty() {
            self.front.program.clear();
            self.show_held_rule(); // the lock rule
            return;
        }
        if !self.front.asking && self.app_rules.iter().any(|r| r.while_playing) {
            self.front.asking = true;
            let tx = self.tx.clone();
            self.rt.spawn_blocking(move || tx.send(Msg::Playing(foreground::playing())));
        }
        if let Some(p) = foreground::current().filter(|p| p != "minitoo-studio") {
            if p != self.front.program && p == self.front.next {
                self.front.program = p.clone();
                self.front.skip = false;
            }
            self.front.next = p;
        }
        self.apply_app_rules();
    }

    // ------------------------------------------------------------------ global shortcuts

    fn hotkey_texts(&self) -> Vec<String> {
        HOTKEYS.iter().map(|(id, default)| self.settings.string(&format!("hotkeys/{id}"), default)).collect()
    }

    fn start_hotkeys(&mut self) {
        self.hotkeys_failed = vec![false; HOTKEYS.len()];
        #[cfg(desktop)]
        {
            self.hotkeys = None; // frees the old ones first
            if self.settings.bool("hotkeys/enabled", false) {
                let tx = self.tx.clone();
                let (h, failed) = crate::platform::hotkeys::Hotkeys::start(&self.hotkey_texts(), move |i| {
                    let _ = tx.send(Msg::Hotkey(i));
                });
                self.hotkeys = Some(h);
                self.hotkeys_failed = failed;
            }
        }
    }

    /// Moves the sound now; a remembered choice follows, "don't change" stays.
    fn switch_sound(&mut self, _usb: bool) {
        #[cfg(desktop)]
        match self.sound_route.usb {
            Some(_) => self.set_sound_output(Some(_usb)),
            None => {
                self.sound_route.keep.settle = 0;
                self.play_over(_usb);
            }
        }
    }

    #[cfg(desktop)]
    fn on_hotkey(&mut self, i: usize) {
        match HOTKEYS[i].0 {
            "nextMode" if self.rotation.running() && self.rotation.count() > 1 => self.command(Command::RotationNext),
            "nextMode" => {
                let ids = self.modes.ids();
                let next = self.device_live().and_then(|cur| ids.iter().position(|id| *id == cur)).map_or(0, |i| (i + 1) % ids.len());
                self.command(Command::ShowLive(ids[next].to_string()));
            }
            "brighter" => self.command(Command::SetBrightness((self.brightness_now() + 10).min(100))),
            "dimmer" => self.command(Command::SetBrightness(self.brightness_now().saturating_sub(10).max(5))),
            _ => {
                let to_usb = !self.sound_links.on_usb;
                let there = if to_usb { self.sound_links.usb } else { self.sound_links.bluetooth || self.sound_route.usb.is_some() };
                if there {
                    self.switch_sound(to_usb);
                }
                let (title, text) = match (to_usb, there) {
                    (true, true) => (tr!("sound.fallback.usb_title"), ""),
                    (false, true) => (tr!("sound.fallback.bluetooth_title"), ""),
                    (true, false) => (tr!("sound.fallback.bluetooth_title"), tr!("sound.fallback.bluetooth")),
                    (false, false) => (tr!("sound.fallback.usb_title"), tr!("sound.fallback.usb")),
                };
                let card = notify_card::render("MiniToo Studio", title, text, notify_card::IconSource::default(), &crate::i18n::time_hm(&Local::now()));
                self.show_overlay(card, 3000);
            }
        }
    }

    /// The clock the speaker runs by itself is the one to show.
    fn native_clock(&self) -> bool {
        self.device_live().is_some_and(|id| id == crate::live::ALONE || id == "clock" && self.settings.bool("clock/native", true))
    }

    fn show_own_clock(&mut self, mode: &'static str, id: u32) {
        self.command_bytes(0x18, protocol::time_args(&Local::now().naive_local()));
        // it picks the hour digits by its own setting
        self.send_json(json!({"Command": "Sys/SetConf", "Time24Flag": !crate::i18n::twelve_hours() as u8}));
        self.send_json(protocol::SpeakerClock::select(id));
        if !self.screen_sent {
            self.send_screen(false); // a new screen may light it
        }
        self.own_clock_shown = Some(mode);
        self.device_content = self.modes.get(mode).and_then(|s| s.frame.clone()).map(|f| Content::new(vec![f], 1000));
    }

    /// The clock of the mode on the speaker, and what `<mode>/onSpeaker` says once it is saved.
    fn own_clock(&self) -> Option<(&'static str, u32, protocol::ClockFiles, String)> {
        let mode = self.device_live()?;
        let clock = self.modes.get(mode)?.mode.speaker_clock()?;
        let own = clock.encode(Local::now().timestamp());
        let saved = format!("{} {}", own.name, self.mac);
        Some((mode, clock.id, own, saved))
    }

    /// Keeps the clock in the speaker's memory the same as ours; [`Self::show_own_clock`] shows it.
    fn save_own_clock(&mut self) {
        let Some((mode, _, own, name)) = self.own_clock() else { return };
        let key = format!("{mode}/onSpeaker");
        // one try per look and run: the memory wears, and a speaker that refused will refuse again
        if self.own_clock_tried.get(mode) != Some(&name) && self.settings.string(&key, "") != name {
            self.own_clock_tried.insert(mode, name);
            // until it is there we do not know what is
            self.settings.set_string(&key, "");
            self.worker.save_clock(own);
        }
    }

    fn submit_live(&mut self) {
        let Some(id) = self.device_live() else { return };
        if self.game {
            return;
        }
        if self.overlay_active || self.interrupted || self.live_job != 0 {
            self.live_pending = true; // taken when the link is free: latest wins
            return;
        }
        if self.native_clock() {
            if self.conn != Conn::Connected {
                return; // shown once connected
            }
            if self.inflight > 0 {
                self.live_pending = true; // a picture on its way would cover it
                return;
            }
            if let Some((mode, id, ..)) = self.own_clock().filter(|(mode, .., name)| self.settings.string(&format!("{mode}/onSpeaker"), "") == *name) {
                self.live_pending = false;
                self.show_own_clock(mode, id);
                return;
            }
        }
        self.live_pending = false;
        let sessions = self.claude.sessions();
        let Some((frames, step)) = self.modes.device_frames(id, &mut self.settings, &sessions) else { return };
        let streaming = self.modes.streaming(id);
        self.live_job = self.submit(frames, step, if streaming { 3 } else { 9 }, ColorDepth::Full, streaming);
    }

    // ------------------------------------------------------------------ overlays

    fn show_overlay(&mut self, frame: Frame, ms: u64) {
        if self.game {
            return;
        }
        self.begin_overlay(ms);
        self.submit(vec![frame], 1000, 9, ColorDepth::Full, false);
    }

    /// The speaker shows its volume only for its own buttons. A notification, an alert of Claude
    /// or a screen that is off matter more.
    fn show_volume(&mut self) {
        if self.interrupted || !self.screen_sent || (self.overlay_active && !self.volume_card) {
            return;
        }
        if let Some(v) = self.speaker_volume() {
            self.show_overlay(notify_card::volume(v, VOLUME_MAX), 1500);
            self.volume_card = true;
        }
    }

    fn begin_overlay(&mut self, ms: u64) {
        self.save_idle_content();
        self.overlay_active = true;
        self.volume_card = false;
        self.screen.paused = true;
        self.update_rotation_pause();
        self.start_timer(TimerKind::Overlay, ms);
    }

    /// Idle sends nothing of its own: remember what the device showed before it is covered.
    fn save_idle_content(&mut self) {
        if !self.overlay_active && !self.interrupted && !self.covered() {
            self.idle_content = self.device_content.clone();
        }
    }

    fn restore_content(&mut self) {
        self.update_rotation_pause();
        if self.overlay_active {
            return;
        }
        if self.interrupted {
            self.shown_face = None;
            self.show_face(ClaudeState::Alerting);
            self.shown_face = None;
            return;
        }
        if self.covered() {
            self.live_pending = false;
            self.submit_live();
            if let Some((_, Some(c))) = self.rule_image.clone().filter(|_| !self.away) {
                self.submit(c.frames, c.speed, self.zstd_level(), ColorDepth::Full, false);
            }
            return;
        }
        let level = self.zstd_level();
        match self.mode {
            DisplayMode::Screen => self.set_screen_paused(false),
            DisplayMode::Idle if self.watchface.is_some() => self.select_watchface(),
            DisplayMode::Idle => {
                if let Some(c) = self.idle_content.clone() {
                    self.submit(c.frames, c.speed, level, ColorDepth::Full, false);
                }
            }
            DisplayMode::Image => {
                if let Some(c) = self.last_manual.clone() {
                    self.submit(c.frames, c.speed, level, ColorDepth::Full, false);
                }
            }
            DisplayMode::Claude => {
                self.shown_face = None;
                let s = self.claude.state();
                self.show_face(s);
            }
            DisplayMode::Live => {
                if self.active_live.is_some() {
                    self.live_pending = false;
                    self.submit_live();
                }
            }
        }
    }

    fn update_rotation_pause(&mut self) {
        let paused = self.interrupted || self.overlay_active || self.covered();
        if self.rotation.set_paused(paused) && self.rotation.ticking() {
            self.start_timer(TimerKind::RotationTick, 1000);
        }
    }

    // ------------------------------------------------------------------ modes

    fn set_mode(&mut self, m: DisplayMode) {
        self.watchface = None;
        self.start_show = None;
        self.keep_shown("");
        if m != DisplayMode::Live {
            if self.rotation.stop() {
                self.settings.set_bool("live/rotationOnStart", false);
            }
            self.stop_timer(TimerKind::RotationTick);
            if let Some(id) = self.active_live.take() {
                let sessions = self.claude.sessions();
                self.modes.release(id, &mut self.settings, &sessions);
                self.live_pending = false;
            }
        }
        let on_start = if m == DisplayMode::Live { self.active_live.unwrap_or("") } else { "" };
        if self.settings.string("live/onStart", "") != on_start {
            self.settings.set_string("live/onStart", on_start);
        }
        if m == self.mode {
            return;
        }
        self.mode = m;
        let claude_on = m == DisplayMode::Claude;
        if self.settings.bool("claude/modeOnStart", false) != claude_on {
            self.settings.set_bool("claude/modeOnStart", claude_on);
        }
        if m != DisplayMode::Claude {
            self.shown_face = None;
            self.variant_state = None;
            self.stop_timer(TimerKind::Scene);
        }
    }

    /// What [`Self::show_again`] shows when the app starts next.
    fn keep_shown(&mut self, what: &str) {
        if self.settings.string("live/lastShown", "") != what {
            self.settings.set_string("live/lastShown", what);
        }
    }

    fn show_live(&mut self, id: &str) {
        let Some(id) = self.modes.static_id(id) else { return };
        if self.rotation.stop() {
            self.settings.set_bool("live/rotationOnStart", false);
        }
        self.stop_timer(TimerKind::RotationTick);
        self.activate_live(id);
        let title = self.modes.get(id).map(|s| s.mode.title()).unwrap_or("");
        self.add_log(tr!("log.mode", title = title));
    }

    fn activate_live(&mut self, id: &'static str) {
        self.set_streaming(false);
        self.interrupted = false;
        if self.active_live != Some(id) {
            let sessions = self.claude.sessions();
            if let Some(old) = self.active_live.take() {
                self.modes.release(old, &mut self.settings, &sessions);
            }
            self.active_live = Some(id);
            let fx = self.modes.acquire(id, &mut self.settings, &sessions);
            self.handle_fx(id, HostEffects { device_changed: false, ..fx });
        }
        self.live_pending = false;
        self.set_mode(DisplayMode::Live);
        self.update_rotation_pause();
        self.submit_live();
    }

    fn stop_live(&mut self) {
        if self.mode == DisplayMode::Live {
            self.set_mode(DisplayMode::Idle);
        }
    }

    fn start_rotation(&mut self) {
        if self.rotation.count() == 0 {
            return;
        }
        if self.rotation.count() > 1 {
            self.add_log(trn!("log.rotation", self.rotation.count(), secs = self.rotation.interval()));
        } else {
            let first = self.rotation.members()[0].clone();
            let title = self.modes.get(&first).map(|s| s.mode.title()).unwrap_or("");
            self.add_log(tr!("log.mode", title = title));
        }
        let cur = if self.mode == DisplayMode::Live { self.active_live.unwrap_or("") } else { "" }.to_string();
        let fx = self.rotation.start(&cur);
        self.settings.set_bool("live/rotationOnStart", true);
        self.apply_rotation(fx);
    }

    fn apply_rotation(&mut self, fx: RotationEffect) {
        match fx {
            RotationEffect::None => {}
            RotationEffect::Switch(id) => {
                if let Some(id) = self.modes.static_id(&id) {
                    self.activate_live(id);
                }
                if self.rotation.running() && !self.settings.bool("live/rotationOnStart", false) {
                    self.settings.set_bool("live/rotationOnStart", true);
                }
                self.stop_timer(TimerKind::RotationTick);
                if self.rotation.ticking() {
                    self.start_timer(TimerKind::RotationTick, 1000);
                }
            }
            RotationEffect::Restart => {
                self.stop_timer(TimerKind::RotationTick);
                if self.rotation.ticking() {
                    self.start_timer(TimerKind::RotationTick, 1000);
                }
            }
            RotationEffect::Stopped => {
                self.stop_timer(TimerKind::RotationTick);
                self.settings.set_bool("live/rotationOnStart", false);
            }
        }
    }

    fn set_previewing(&mut self, on: bool) {
        if on == self.previewing {
            return;
        }
        self.previewing = on;
        let sessions = self.claude.sessions();
        for id in self.modes.ids() {
            if on {
                let fx = self.modes.acquire(id, &mut self.settings, &sessions);
                self.handle_fx(id, fx);
            } else {
                self.modes.release(id, &mut self.settings, &sessions);
            }
        }
    }

    // ------------------------------------------------------------------ claude (§4.3, §11)

    fn sessions_changed(&mut self) {
        self.start_timer(TimerKind::ClaudeApply, 250);
        let sessions = self.claude.sessions();
        for (id, fx) in self.modes.tell(&mut self.settings, &sessions, |m, cx| m.on_sessions_changed(cx)) {
            self.handle_fx(id, fx);
        }
    }

    fn enabled_variants(&self, state: ClaudeState) -> Vec<String> {
        let off = self.settings.list(&format!("claude/scenesOff/{}", state.id()));
        let all = faces::variants(state);
        let on: Vec<String> = all.iter().filter(|v| !off.iter().any(|o| o == *v)).map(|s| s.to_string()).collect();
        if on.is_empty() { vec![all[0].to_string()] } else { on }
    }

    fn scene(&mut self, state: ClaudeState, variant: &str) -> Arc<faces::Scene> {
        self.faces
            .cache
            .entry((state, variant.to_string()))
            .or_insert_with(|| Arc::new(faces::generate(state, variant)))
            .clone()
    }

    /// Custom GIF (5:4 centre crop, pixel art if small, ≤ 92 frames, delays scaled) or the
    /// current scene.
    fn face(&mut self, state: ClaudeState) -> (Arc<Vec<Frame>>, u32) {
        if let Some((frames, speed)) = self.faces.custom.get(&state) {
            return (frames.clone(), *speed);
        }
        let v = self.faces.current.get(&state).cloned().unwrap_or_else(|| "classic".into());
        let s = self.scene(state, &v);
        (Arc::new(s.frames.clone()), avg_delay(&s.delays))
    }

    fn custom_face_path(&self, state: ClaudeState) -> Option<String> {
        self.settings.opt_string(&format!("claude/face/{}", state.id()))
    }

    fn load_faces(&mut self) {
        for state in ClaudeState::ALL {
            self.faces.custom.remove(&state);
            if let Some(path) = self.custom_face_path(state) {
                match media::load(Path::new(&path), media::MAX_LOAD_FRAMES) {
                    Ok(src) => {
                        let pixel = media::auto_pixel_art(src.width, src.height);
                        let crop = media::default_crop(src.width, src.height);
                        let count = src.frames.len();
                        let keep = count.min(protocol::MAX_FRAMES);
                        let mut frames = Vec::with_capacity(keep);
                        let mut delays = Vec::with_capacity(keep);
                        for i in 0..keep {
                            let k = i * count / keep;
                            frames.push(media::render(&src.frames[k], crop, Fit::Crop, pixel));
                            delays.push(src.delays[k] * count as u32 / keep as u32);
                        }
                        self.faces.custom.insert(state, (Arc::new(frames), avg_delay(&delays)));
                    }
                    Err(e) => self.add_log(tr!("app.open_failed", file = path, error = e)),
                }
            }
            let enabled = self.enabled_variants(state);
            let cur = self.faces.current.get(&state).cloned().unwrap_or_default();
            if !enabled.contains(&cur) {
                self.faces.current.insert(state, enabled[0].clone());
            }
        }
        self.faces.revision += 1;
    }

    fn set_current_variant(&mut self, state: ClaudeState, variant: &str) {
        self.faces.current.insert(state, variant.to_string());
        self.faces.revision += 1;
    }

    /// Shuffle bag: every enabled scene once before repeats, never the same twice in a row.
    fn pick_variant(&mut self, state: ClaudeState) {
        let on = self.enabled_variants(state);
        let current = self.faces.current.get(&state).cloned().unwrap_or_default();
        let bag = self.faces.bag.entry(state).or_default();
        bag.retain(|v| on.contains(v));
        if bag.is_empty() {
            *bag = on.clone();
            if bag.len() > 1 {
                bag.retain(|v| *v != current);
            }
            bag.shuffle(&mut rand::rng());
        }
        let v = bag.remove(0);
        self.set_current_variant(state, &v);
        if self.scene_minutes > 0 {
            self.start_timer(TimerKind::Scene, self.scene_minutes as u64 * 60_000);
        }
    }

    fn next_scene(&mut self) {
        let state = self.claude.state();
        let keep = self.mode != DisplayMode::Claude
            || self.overlay_active
            || Some(state) != self.variant_state
            || state == ClaudeState::Alerting
            || self.enabled_variants(state).len() < 2
            || self.custom_face_path(state).is_some();
        if keep {
            if self.scene_minutes > 0 && self.mode == DisplayMode::Claude {
                self.start_timer(TimerKind::Scene, self.scene_minutes as u64 * 60_000);
            }
            return;
        }
        self.pick_variant(state);
        self.shown_face = None;
        self.show_face(state);
    }

    fn caption_lines(&self) -> Option<(String, String)> {
        if !self.alert_caption {
            return None;
        }
        self.claude.alert_caption()
    }

    /// What the agents overlay of a scene depends on: (view, agents, sessions with agents).
    fn agents_key(&self) -> (faces::AgentsView, usize, usize) {
        let sessions = self.claude.sessions();
        let busy = sessions.iter().filter(|s| !s.agents.is_empty()).count();
        (self.agents_view, self.claude.agent_count(), busy)
    }

    fn show_face(&mut self, state: ClaudeState) {
        let caption = if state == ClaudeState::Alerting { self.caption_lines() } else { None };
        let agents = self.agents_key();
        if Some(state) == self.shown_face && caption == self.shown_caption && agents == self.shown_agents {
            return;
        }
        if Some(state) != self.variant_state {
            self.variant_state = Some(state);
            if self.custom_face_path(state).is_none() {
                self.pick_variant(state);
            }
        }
        self.shown_face = Some(state);
        self.shown_caption = caption.clone();
        self.shown_agents = agents;
        let (frames, speed) = self.face(state);
        match &caption {
            Some((a, b)) => self.add_log(format!("Claude: {} — {a}: {b}", state.id())),
            None => self.add_log(format!("Claude: {}", state.id())),
        }
        let (view, n, busy) = agents;
        let frames = faces::draw_agents(&frames, view, state, n, busy, caption.is_some(), speed);
        let frames = match &caption {
            Some((a, b)) => faces::draw_caption(&frames, a, b),
            None => frames,
        };
        let level = self.zstd_level();
        self.submit(frames, speed, level, ColorDepth::Full, false);
    }

    /// The scene of this state as an overlay for 10 s.
    fn test_face(&mut self, state: ClaudeState) {
        self.begin_overlay(10_000);
        self.variant_state = Some(state);
        self.shown_face = None;
        self.show_face(state);
        self.shown_face = None;
    }

    fn test_state(&mut self, state: ClaudeState) {
        const TEST_MS: u64 = 10_000;
        self.claude.force_state(state, Local::now());
        self.sessions_changed();
        self.start_timer(TimerKind::StateTest, TEST_MS);
        if self.mode == DisplayMode::Claude && !self.covered() {
            return; // apply_claude_state shows it
        }
        self.begin_overlay(TEST_MS + 400);
        self.shown_face = None;
        self.variant_state = None;
        self.show_face(state);
        self.shown_face = None;
        self.variant_state = None;
    }

    /// A short cue on the speaker when the aggregate state changes, and again when another
    /// question comes in while alerting (§11.7).
    fn play_state_sound(&mut self, state: ClaudeState) {
        let asking = if state == ClaudeState::Alerting {
            self.claude.sessions().into_iter().filter(|s| s.state == state).map(|s| (s.id, s.message)).collect()
        } else {
            Vec::new()
        };
        let new_question = asking.iter().any(|q| !self.sound_key.1.contains(q));
        let changed = state != self.sound_key.0 || new_question;
        self.sound_key = (state, asking);
        if !changed || !self.sounds {
            return;
        }
        let variant = self.sound_variant(state);
        self.play_sound(state, &variant);
    }

    fn sound_variant(&self, state: ClaudeState) -> String {
        self.sound_variants.get(&state).cloned().unwrap_or_else(|| sound::variants(state)[0].to_string())
    }

    fn play_sound(&mut self, state: ClaudeState, variant: &str) {
        self.play_samples(sound::padded(state, variant));
    }

    fn play_samples(&mut self, samples: Vec<f32>) {
        if samples.is_empty() {
            return; // «no sound» for this state
        }
        let tx = self.tx.clone();
        self.sound.play(&self.mac, samples, Box::new(move |r| {
            let _ = tx.send(Msg::SoundPlayed(r));
        }));
    }

    fn apply_claude_state(&mut self) {
        let state = self.claude.state();
        self.play_state_sound(state);
        let claude_mode = self.mode == DisplayMode::Claude;
        if claude_mode && !self.covered() {
            if !self.overlay_active {
                self.show_face(state);
            }
            return;
        }
        // other modes, and Claude mode behind the lock-screen clock: only an alert interrupts
        if !self.claude_interrupt && !claude_mode {
            return;
        }
        let alerting = state == ClaudeState::Alerting;
        if alerting && !self.interrupted && (self.mode != DisplayMode::Idle || self.covered()) {
            self.save_idle_content();
            self.interrupted = true;
            self.game = false;
            self.screen.paused = true;
            self.update_rotation_pause();
            if !self.overlay_active {
                self.shown_face = None;
                self.show_face(state);
                self.shown_face = None;
            }
        } else if alerting
            && self.interrupted
            && !self.overlay_active
            && (self.caption_lines() != self.shown_caption || self.agents_key() != self.shown_agents)
        {
            self.show_face(state); // another session asks, or asks something else
            self.shown_face = None;
        } else if !alerting && self.interrupted {
            self.interrupted = false;
            self.variant_state = None; // the next alert gets a new scene
            self.restore_content();
        }
    }

    fn set_claude_mode(&mut self, on: bool) {
        if on {
            self.set_streaming(false);
            self.interrupted = false;
            self.set_mode(DisplayMode::Claude);
            self.shown_face = None;
            self.apply_claude_state();
        } else if self.mode == DisplayMode::Claude {
            self.set_mode(DisplayMode::Idle);
        }
    }

    // ------------------------------------------------------------------ screen lock (§12)

    fn set_away(&mut self, away: bool) {
        if away && !self.away_enabled {
            return;
        }
        if away == self.away {
            return;
        }
        let sessions = self.claude.sessions();
        if away {
            self.save_idle_content();
            self.add_log(tr!("log.screen_locked", percent = self.away_brightness));
            self.away = true;
            let fx = self.modes.acquire("clock", &mut self.settings, &sessions);
            self.handle_fx("clock", HostEffects { device_changed: false, ..fx });
            self.screen.paused = true;
            self.apply_brightness();
            self.update_rotation_pause();
            if !self.overlay_active && !self.interrupted {
                self.live_pending = false;
                self.submit_live();
            }
            self.apply_claude_state();
        } else {
            self.add_log(tr!("log.screen_unlocked"));
            self.away = false;
            self.apply_brightness();
            if self.mode == DisplayMode::Claude {
                self.interrupted = false;
            }
            self.live_pending = false;
            self.restore_content();
            self.modes.release("clock", &mut self.settings, &sessions);
            self.apply_claude_state();
        }
    }

    // ------------------------------------------------------------------ notifications (§10)

    fn start_notifications(&mut self) {
        let tx = self.tx.clone();
        self.notify_guard = Some(notifications::spawn_monitor(&self.rt, Arc::new(move |n| {
            let _ = tx.send(Msg::Notification(n));
        })));
    }

    fn on_notification(&mut self, n: &notifications::DesktopNotification) {
        let (app, summary, body) = (n.app.as_str(), n.summary.as_str(), n.body.as_str());
        if !self.notify_enabled || app == "MiniToo Studio" {
            return;
        }
        let app_l = app.to_lowercase();
        if self.notify_ignore.iter().any(|i| !i.trim().is_empty() && app_l.contains(&i.trim().to_lowercase())) {
            return;
        }
        self.add_log(tr!("log.notification", app = app, text = summary));
        let card = notify_card::render(app, summary, body, notify_card::IconSource::of(n), &crate::i18n::time_hm(&Local::now()));
        let shown = Duration::from_secs(self.notify_duration as u64);
        self.show_overlay(card, shown.as_millis() as u64);
        let sessions = self.claude.sessions();
        for (id, fx) in self.modes.tell(&mut self.settings, &sessions, |m, cx| m.on_notification(cx, shown)) {
            self.handle_fx(id, fx);
        }
    }

    // ------------------------------------------------------------------ battery

    /// Reads which link the computer plays on; it also changes outside the app (cable, settings).
    #[cfg(desktop)]
    fn check_sound_links(&self) {
        let (mac, tx) = (self.mac.clone(), self.tx.clone());
        self.rt.spawn_blocking(move || {
            let name = bluez::audio_name(&mac);
            let _ = tx.send(Msg::SoundLinks(crate::platform::audio::links(name.as_deref()), crate::platform::audio::default_id()));
        });
    }

    /// The user chose the link for all sound of the computer, now and on every connection.
    fn set_sound_output(&mut self, usb: Option<bool>) {
        self.settings.set_string("device/soundOutput", usb.map_or("keep", |usb| if usb { "usb" } else { "bluetooth" }));
        self.sound_route = SoundRoute { usb, settle: 1, ..Default::default() };
        #[cfg(desktop)]
        self.check_sound_links();
    }

    /// Keeps the sound on the chosen link when the speaker connects or its links change, or on
    /// the other link while the chosen one is missing.
    #[cfg(desktop)]
    fn play_over(&mut self, usb: bool) {
        use crate::platform::audio;
        let name = if usb { Some(audio::USB_NAME.to_string()) } else { bluez::audio_name(&self.mac) };
        if let Some(id) = name.and_then(|n| audio::output_id(&n)) {
            self.play_on(&id);
        }
    }

    #[cfg(desktop)]
    fn play_on(&mut self, id: &str) {
        match crate::platform::audio::set_default(id) {
            Ok(()) => self.check_sound_links(), // show it at once
            Err(e) => self.add_log(tr!("log.audio_error", error = e)),
        }
    }

    #[cfg(desktop)]
    fn on_sound_links(&mut self, l: crate::api::SoundLinks, default: Option<String>) {
        let changed = (l.usb, l.bluetooth) != (self.sound_links.usb, self.sound_links.bluetooth);
        let before = std::mem::replace(&mut self.sound_links, l);
        if l.usb && !before.usb {
            self.settings.set_bool("device/usbSeen", true);
        }
        let released = self.settings.bool("device/audioReleased", false);
        let wanted = self.sound_view().bluetooth_wanted(released);
        if l.usb != before.usb || changed && wanted == Some(true) {
            self.sound_route.asks = 0;
        }
        if released && l.bluetooth && wanted.is_none() {
            self.settings.set_bool("device/audioReleased", false);
        }
        if let Some(on) = wanted.filter(|_| self.conn == Conn::Connected && self.sound_route.asks < SoundRoute::ASKS) {
            self.sound_route.asks += 1;
            // not at once: plugging the cable in or out leaves a moment without links
            if self.sound_route.asks.is_multiple_of(2) {
                if !on {
                    self.settings.set_bool("device/audioReleased", true);
                    if l.on_bluetooth {
                        self.sound_route.keep.settle = 0;
                        self.play_over(true); // the sound stays on the speaker
                    }
                    let (mac, tx) = (self.mac.clone(), self.tx.clone());
                    self.rt.spawn_blocking(move || tx.send(Msg::AudioConnect(false, bluez::allow_audio(&mac, false).map(drop))));
                } else {
                    self.connect_audio(true);
                }
            }
        }
        let Some(usb) = self.sound_route.usb else {
            let back = self.sound_route.keep.check(&before, &l, default, SoundRoute::SETTLE);
            if let Some(id) = back.filter(|id| crate::platform::audio::is_connected(id)) {
                self.play_on(&id);
            }
            return;
        };
        if changed {
            self.sound_route.settle = SoundRoute::SETTLE;
        }
        let Some((over_usb, fallback)) = l.pick(usb) else {
            self.sound_route.fallback = false;
            self.sound_route.announce = false;
            return;
        };
        if fallback != self.sound_route.fallback {
            self.sound_route.fallback = fallback;
            self.sound_route.announce = fallback;
        }
        if self.sound_route.settle > 0 {
            self.sound_route.settle -= 1;
            if !(if over_usb { l.on_usb } else { l.on_bluetooth }) {
                self.play_over(over_usb);
            }
        }
        // the Bluetooth audio may still come
        let trying = wanted == Some(true) && self.sound_route.asks < SoundRoute::ASKS;
        if self.sound_route.announce && !trying && self.conn == Conn::Connected {
            self.sound_route.announce = false;
            let (title, text) = if over_usb {
                (tr!("sound.fallback.usb_title"), tr!("sound.fallback.usb"))
            } else {
                (tr!("sound.fallback.bluetooth_title"), tr!("sound.fallback.bluetooth"))
            };
            self.add_log(text);
            let card = notify_card::render("MiniToo Studio", title, text, notify_card::IconSource::default(), &crate::i18n::time_hm(&Local::now()));
            self.show_overlay(card, 6000);
        }
    }

    fn on_battery(&mut self, info: bluez::BatteryInfo) {
        self.bluez_found = info.found;
        if info.percent != self.battery || info.audio_connected != self.audio_connected {
            if let Some(p) = info.percent {
                if Some(p) != self.battery {
                    self.add_log(tr!("log.battery", percent = p));
                }
            }
            self.battery = info.percent;
            self.audio_connected = info.audio_connected;
        }
    }

    // ------------------------------------------------------------------ image (§6)

    /// Shows a picture; `fit` in place of what the gallery knows of it.
    fn send_file(&mut self, path: PathBuf, fit: Option<Fit>) {
        self.image_req += 1;
        let req = self.image_req;
        let tx = self.tx.clone();
        self.rt.spawn_blocking(move || {
            let result = media::load(&path, media::MAX_LOAD_FRAMES).map(Arc::new);
            let _ = tx.send(Msg::ImageLoaded { req, path, result, fit });
        });
    }

    fn image_loaded(&mut self, req: u64, path: PathBuf, result: Result<Arc<Animation>, String>, fit: Option<Fit>) {
        if req != self.image_req {
            return;
        }
        let anim = match result {
            Ok(a) => a,
            Err(e) => {
                let name = path.file_name().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
                self.add_log(tr!("app.open_failed", file = name, error = e));
                self.image_error = Some(tr!("app.open_failed", file = name, error = e));
                return;
            }
        };
        self.image_error = None;
        // every picture shown goes to the gallery; a known one comes back with its settings
        let id = self.gallery.add(&path, Some((anim.width, anim.height, anim.frames.len() as u32))).unwrap_or_default();
        let mut settings = self.gallery.entry(&id).and_then(|e| e.settings).unwrap_or(ItemSettings::of(anim.width, anim.height));
        settings.fit = fit.unwrap_or(settings.fit);
        let tx = self.tx.clone();
        self.rt.spawn_blocking(move || {
            let (frames, speed) = media::device_frames(&anim, settings.crop, settings.fit, settings.pixel_art);
            let _ = tx.send(Msg::Rendered { req, id, settings, frames, speed });
        });
    }

    fn rendered(&mut self, req: u64, id: String, settings: ItemSettings, frames: Vec<Frame>, speed: u32) {
        if req != self.image_req {
            return;
        }
        self.gallery.update(&id, settings, frames.first().cloned());
        self.set_streaming(false);
        self.interrupted = false;
        self.last_manual = Some(Content::new(frames.clone(), speed));
        self.set_mode(DisplayMode::Image);
        self.keep_shown(&format!("image:{id}"));
        let name = self.gallery.entry(&id).map(|e| e.name.clone()).unwrap_or_default();
        self.add_log(trn!("log.sending", frames.len(), name = name));
        // what covers it gives it the screen when it ends
        if !self.covered() {
            let level = self.zstd_level();
            self.submit(frames, speed, level, ColorDepth::Full, false);
        }
        self.gallery.mark_sent(&id);
        self.image = Some(id);
        self.gallery_changed = true;
        self.schedule_gallery_save();
    }

    fn gallery_send(&mut self, id: &str) {
        match (self.gallery.entry(id), self.gallery.file_path(id)) {
            (Some(e), _) if !e.live.is_empty() => self.own_face_show(id),
            (_, Some(p)) => self.send_file(p, None),
            _ => {}
        }
    }

    fn work_save(&mut self, work: crate::layers::Work, id: String, send: bool) {
        let (tx, dir) = (self.tx.clone(), self.gallery.dir().to_path_buf());
        self.rt.spawn_blocking(move || {
            let r = work.pack(&dir, id);
            let _ = tx.send(Msg::WorkSaved(work.saved, send, r));
        });
    }

    fn work_saved(&mut self, from: Option<String>, send: bool, r: Result<crate::gallery::NewWork, String>) {
        let id = r.as_ref().map(|w| w.id.clone()).unwrap_or_default();
        if let Err(e) = r.and_then(|w| self.gallery.put_work(w, from.as_deref())) {
            self.add_log(e.clone());
            self.image_error = Some(e);
            self.saves[1] += 1;
            return;
        }
        self.saves[0] += 1;
        self.image_error = None;
        if let Some(old) = from.filter(|old| *old != id) {
            // what showed the picture goes on with the work
            let (before, now) = (format!("image:{old}"), format!("image:{id}"));
            let mut rules = self.app_rules.iter_mut().filter(|r| r.mode == before).peekable();
            if rules.peek().is_some() {
                rules.for_each(|r| r.mode = now.clone());
                self.app_rules_changed();
            }
        }
        self.gallery_changed = true;
        self.schedule_gallery_save();
        if send {
            self.gallery_send(&id);
        }
    }

    /// Once: the faces and the drawing that the first versions kept elsewhere, to the gallery.
    fn import_old_works(&mut self) {
        use crate::layers::{Kind, Layer, Source, Work, new_id, png};
        if self.settings.opt_string("faces/slots").is_some() {
            return;
        }
        let dir = self.gallery.dir().to_path_buf();
        let old: Vec<ownface::old::Saved> = serde_json::from_str(&self.settings.string("faces/own", "")).unwrap_or_default();
        for s in old {
            let Some((frames, speed)) = s.background() else { continue };
            let packed = png(&frames, speed).and_then(|p| Source::add(&dir, &format!("{}.png", community::clean(&s.name)), &p)).and_then(|src| {
                let mut w = Work::new(s.name.clone());
                let kinds = std::iter::once(src.layer()).chain(s.live().into_iter().map(Kind::Live));
                w.now.layers = kinds.zip(1..).map(|(kind, id)| Layer { id, visible: true, kind }).collect();
                w.pack(&dir, new_id())
            });
            if let Err(e) = packed.and_then(|w| self.gallery.put_work(w, None)) {
                self.add_log(e); // the old file stays
            }
        }
        let (drawing, info) = (crate::settings::data_dir().join("design.png"), crate::settings::data_dir().join("design.json"));
        let info: Value = std::fs::read_to_string(info).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default();
        if info["changed"] == true {
            let name = info["name"].as_str().unwrap_or("MiniToo");
            let read = std::fs::read(&drawing).map_err(|e| e.to_string()).and_then(|b| Source::add(&dir, "design.png", &b));
            let packed = read.and_then(|src| {
                let mut w = Work::new(name.to_string());
                w.now.layers = vec![Layer { id: 1, visible: true, kind: src.layer() }];
                w.pack(&dir, new_id())
            });
            if let Err(e) = packed.and_then(|w| self.gallery.put_work(w, None)) {
                self.add_log(e);
            }
        }
        self.gallery_changed = true;
        self.schedule_gallery_save();
        self.slots_changed();
    }

    fn schedule_gallery_save(&mut self) {
        if self.gallery.is_dirty() {
            self.start_timer(TimerKind::GallerySave, 700);
        }
    }

    fn community_sink(&self) -> impl Fn(community::Event) + Clone + Send + 'static {
        let (tx, serial) = (self.tx.clone(), self.community_serial);
        move |e| {
            let _ = tx.send(Msg::Community(serial, e));
        }
    }

    fn community_more(&mut self) {
        let Some(from) = Arc::make_mut(&mut self.community).next() else { return };
        let (http, query, send) = (self.http.clone(), self.community.query.clone(), self.community_sink());
        self.community_task = Some(self.rt.spawn(async move {
            send(community::Event::Page(community::list(&http, &query, from).await));
        }));
    }

    fn community_get(&mut self, id: i64, send: bool) {
        // a work saved before does not travel again
        let end = community::file_end(id);
        if let Some(e) = self.gallery.items().iter().find(|e| e.name.ends_with(&end)) {
            if send {
                self.community_show(e.id.clone(), true);
            }
            return;
        }
        let Some(art) = self.community.items.iter().find(|a| a.id == id).cloned() else { return };
        if self.community.busy.is_some() {
            return;
        }
        let view = Arc::make_mut(&mut self.community);
        view.busy = Some(id);
        view.error = None;
        let (http, sink) = (self.http.clone(), self.community_sink());
        self.rt.spawn(async move {
            sink(community::Event::File(id, send, community::fetch(&http, &art).await));
        });
    }

    /// Gives a work of the gallery the chosen fit, unless its crop was moved by hand.
    fn community_show(&mut self, id: String, send: bool) {
        let (Some(e), Some(path)) = (self.gallery.entry(&id), self.gallery.file_path(&id)) else { return };
        let crop = media::default_crop(e.width, e.height);
        let by_hand = e.settings.is_some_and(|s| (s.crop.x - crop.x).abs() + (s.crop.y - crop.y).abs() + (s.crop.w - crop.w).abs() > 0.001);
        if !by_hand {
            let s = ItemSettings { fit: self.community.fit, pixel_art: media::auto_pixel_art(e.width, e.height), crop };
            self.gallery.update(&id, s, None);
            let (tx, path) = (self.tx.clone(), path.clone());
            self.rt.spawn_blocking(move || {
                let _ = tx.send(Msg::GalleryThumb(id, crate::gallery::render_file(&path, Some(s), &[])));
            });
        }
        self.gallery_changed = true;
        self.schedule_gallery_save();
        if send {
            self.send_file(path, None);
        }
    }

    // ------------------------------------------------------------------ faces of the store

    fn watchfaces_sink(&self) -> impl Fn(watchfaces::Event) + Clone + Send + 'static {
        let (tx, serial) = (self.tx.clone(), self.watchfaces_serial);
        move |e| {
            let _ = tx.send(Msg::Watchfaces(serial, e));
        }
    }

    fn favorite_faces(&self) -> Vec<community::Art> {
        watchfaces::read_favorites(&self.settings.string("faces/favorites", ""))
    }

    /// The faces with weather take it from the speaker, which keeps five days of it.
    fn send_weather(&mut self) {
        if self.conn != Conn::Connected {
            return; // done on connection
        }
        let Some(city) = crate::live::clock::saved_city(&self.settings) else { return };
        let (http, tx) = (self.http.clone(), self.tx.clone());
        self.rt.spawn(async move {
            let _ = tx.send(Msg::SpeakerWeather(crate::live::clock::speaker_weather(&http, &city).await));
        });
    }

    fn watchfaces_view(&self) -> Arc<watchfaces::View> {
        let shown = self.watchface.as_ref().map(|w| w.0);
        let favorites: Vec<i64> = self.favorite_faces().iter().map(|f| f.id).collect();
        let city = crate::live::clock::saved_city(&self.settings).map(|c| c.name);
        let v = &self.watchfaces;
        if v.signed_in == self.account.is_some() && v.shown == shown && v.favorites == favorites && v.city == city {
            return self.watchfaces.clone();
        }
        Arc::new(watchfaces::View { signed_in: self.account.is_some(), shown, favorites, city, ..(*self.watchfaces).clone() })
    }

    /// Answers to earlier requests no longer count.
    fn faces_reset(&mut self) {
        self.watchfaces_serial += 1;
        self.watchfaces = Arc::new(watchfaces::View { speaker: self.speaker_id.is_some(), ..Default::default() });
    }

    fn faces_sign_out(&mut self) {
        self.account = None;
        self.settings.remove("faces/userId");
        self.settings.remove("faces/token");
        self.faces_reset();
    }

    fn faces_load(&mut self) {
        if self.speaker_id.is_none() {
            self.command_bytes(0xbd, vec![0x2b, 0x00]); // the phone may have given it one by now
        }
        let (Some(a), Some(s)) = (self.account, self.speaker_id) else { return };
        if self.watchfaces.waiting {
            return;
        }
        self.faces_reset();
        Arc::make_mut(&mut self.watchfaces).waiting = true;
        let (http, send) = (self.http.clone(), self.watchfaces_sink());
        self.rt.spawn(async move {
            send(match watchfaces::classes(&http, a, s).await {
                Err(watchfaces::Refusal::Expired) => watchfaces::Event::Expired,
                r => watchfaces::Event::Classes(r.map_err(String::from)),
            });
        });
    }

    fn faces_class(&mut self, id: i64) {
        self.watchfaces_serial += 1;
        let view = Arc::make_mut(&mut self.watchfaces);
        let busy = view.store.busy;
        view.store = community::View::new(community::Query { category: id as u32, ..Default::default() }, Fit::Crop);
        view.store.busy = busy;
        self.faces_more();
    }

    fn faces_more(&mut self) {
        let (Some(a), Some(s)) = (self.account, self.speaker_id) else { return };
        let view = Arc::make_mut(&mut self.watchfaces);
        let class = view.store.query.category;
        let Some(from) = view.store.next() else { return };
        let send = self.watchfaces_sink();
        if class == watchfaces::FAVORITES {
            let items = if from == 0 { self.favorite_faces() } else { Vec::new() };
            return send(watchfaces::Event::Store(community::Event::Page(Ok(community::Page { items, more: false }))));
        }
        let http = self.http.clone();
        self.rt.spawn(async move {
            send(match watchfaces::list(&http, a, s, class, from).await {
                Err(watchfaces::Refusal::Expired) => watchfaces::Event::Expired,
                r => watchfaces::Event::Store(community::Event::Page(r.map_err(String::from))),
            });
        });
    }

    fn faces_error(&mut self, e: String) {
        self.add_log(e.clone());
        let store = &mut Arc::make_mut(&mut self.watchfaces).store;
        store.busy = None;
        store.error = Some(e);
    }

    /// The speaker shows a face it has at once and asks for one it does not.
    fn watchface_show(&mut self, id: i64) {
        if self.conn != Conn::Connected {
            return self.faces_error(tr!("faces.no_link").into());
        }
        let Some(face) = self.watchfaces.store.items.iter().find(|f| f.id == id) else { return };
        let face = (id, face.name.clone(), face.thumb.as_ref().map(|t| t.0.clone()));
        if self.watchfaces.store.busy.is_some() {
            return;
        }
        Arc::make_mut(&mut self.watchfaces).store.error = None;
        self.set_streaming(false);
        self.interrupted = false;
        self.set_mode(DisplayMode::Idle);
        self.keep_shown(&format!("face:{id} {}", face.1));
        self.watchface = Some(face);
        self.watchface_tried = false;
        self.restore_content();
    }

    fn select_watchface(&mut self) {
        let Some((id, _, picture)) = self.watchface.clone() else { return };
        self.send_json(json!({"Command": "Channel/SetClockSelectId", "ClockId": id}));
        if !self.screen_sent {
            self.send_screen(false);
        }
        self.own_clock_shown = None;
        if let Some(f) = picture {
            self.mirror = Anim { frames: Arc::new(vec![f]), speed: 1000, revision: self.mirror.revision + 1 };
        }
    }

    fn slots_changed(&mut self) {
        match serde_json::to_string(&self.slots) {
            Ok(t) => self.settings.set_string("faces/slots", &t),
            Err(e) => self.add_log(e.to_string()),
        }
    }

    /// [`ownface::key`] of one of the gallery, as it is now.
    fn own_key(&self, id: &str) -> Option<String> {
        let picture = crate::gallery::hash_file(&self.gallery.file_path(id)?)?;
        Some(ownface::key(&picture, &self.gallery.entry(id)?.live, &self.mac))
    }

    fn own_face_show(&mut self, entry: &str) {
        if self.conn != Conn::Connected {
            return self.faces_error(tr!("faces.no_link").into());
        }
        if self.watchfaces.store.busy.is_some() {
            return;
        }
        let Some(key) = self.own_key(entry) else { return };
        let s = ownface::take(&mut self.slots, entry);
        let (slot, there) = (s.slot, s.sent == key);
        self.slots_changed();
        let name = self.gallery.entry(entry).map(|e| e.name.clone()).unwrap_or_default();
        Arc::make_mut(&mut self.watchfaces).store.error = None;
        self.set_streaming(false);
        self.interrupted = false;
        self.set_mode(DisplayMode::Idle);
        self.keep_shown(&format!("image:{entry}"));
        self.watchface = Some((ownface::id(slot), name, self.gallery.thumb(entry)));
        self.watchface_tried = false;
        self.gallery.mark_sent(entry);
        self.gallery_changed = true;
        self.schedule_gallery_save();
        if there {
            self.restore_content();
        } else {
            self.own_face_write(slot);
        }
    }

    /// Writes the face to the speaker's memory; [`Self::watchface_saved`] shows it.
    fn own_face_write(&mut self, slot: u8) {
        let Some(s) = self.slots.iter_mut().find(|s| s.slot == slot) else { return };
        s.sent.clear(); // until it is there we do not know what is
        let entry = s.entry.clone();
        let (Some(key), Some(path), Some(e)) = (self.own_key(&entry), self.gallery.file_path(&entry), self.gallery.entry(&entry)) else { return };
        let (id, live) = (ownface::id(slot), e.live.clone());
        self.watchface_tried = true;
        self.own_face_key = key;
        self.slots_changed();
        Arc::make_mut(&mut self.watchfaces).store.busy = Some(id);
        let send = self.watchfaces_sink();
        self.rt.spawn_blocking(move || send(watchfaces::Event::Files(id, ownface::build(slot, &path, &live))));
    }

    fn watchface_install(&mut self, asked: Option<i64>) {
        let Some(id) = self.watchface.as_ref().map(|w| w.0).filter(|id| asked == Some(*id)) else { return };
        if self.watchfaces.store.busy.is_some() {
            return; // it asks twice
        }
        if self.watchface_tried {
            return self.faces_error(tr!("faces.not_taken").into());
        }
        if let Some(slot) = ownface::slot(id) {
            return self.own_face_write(slot);
        }
        let (Some(a), Some(s)) = (self.account, self.speaker_id) else { return };
        self.watchface_tried = true;
        Arc::make_mut(&mut self.watchfaces).store.busy = Some(id);
        let (http, send) = (self.http.clone(), self.watchfaces_sink());
        self.rt.spawn(async move {
            send(match watchfaces::fetch(&http, a, s, id).await {
                Err(watchfaces::Refusal::Expired) => watchfaces::Event::Expired,
                r => watchfaces::Event::Files(id, r.map_err(String::from)),
            });
        });
    }

    fn watchface_saved(&mut self, name: &str, ok: bool) {
        Arc::make_mut(&mut self.watchfaces).store.busy = None;
        if !ok {
            return self.faces_error(tr!("faces.not_taken").into());
        }
        if let Some(s) = self.slots.iter_mut().find(|s| watchfaces::saved_name(ownface::id(s.slot)) == name) {
            s.sent = std::mem::take(&mut self.own_face_key);
            self.slots_changed();
        }
        if self.watchface.as_ref().is_some_and(|w| watchfaces::saved_name(w.0) == name) {
            self.restore_content();
        }
    }

    fn watchfaces_event(&mut self, serial: u64, ev: watchfaces::Event) {
        let current = serial == self.watchfaces_serial;
        match ev {
            watchfaces::Event::Files(id, Ok(files)) if self.account.is_some() || ownface::slot(id).is_some() => self.worker.save_clock(files),
            watchfaces::Event::Files(_, Err(e)) => self.faces_error(e),
            watchfaces::Event::Expired if self.account.is_some() => {
                self.faces_sign_out();
                self.faces_error(tr!("faces.expired").into());
            }
            watchfaces::Event::SignedIn(r) if current => {
                Arc::make_mut(&mut self.watchfaces).waiting = false;
                match r {
                    Ok(a) => {
                        self.settings.set_int("faces/userId", a.user);
                        self.settings.set_int("faces/token", a.token);
                        self.account = Some(a);
                        self.faces_load();
                    }
                    Err(e) => self.faces_error(e),
                }
            }
            watchfaces::Event::Classes(r) if current => {
                Arc::make_mut(&mut self.watchfaces).waiting = false;
                match r {
                    Ok(list) => {
                        let first = list.first().map(|c| c.id);
                        Arc::make_mut(&mut self.watchfaces).classes = list;
                        if let Some(id) = first {
                            self.faces_class(id);
                        }
                    }
                    Err(e) => self.faces_error(e),
                }
            }
            watchfaces::Event::Store(community::Event::Page(p)) if current => {
                let new = Arc::make_mut(&mut self.watchfaces).store.add(p);
                let (http, send) = (self.http.clone(), self.watchfaces_sink());
                self.rt.spawn(community::thumbs(http, new, move |e| send(watchfaces::Event::Store(e))));
            }
            // a face whose picture we cannot read still has its name
            watchfaces::Event::Store(community::Event::Thumb(id, thumb)) if current => {
                if thumb.is_none() {
                    self.add_log(tr!("faces.no_picture", id = id));
                }
                Arc::make_mut(&mut self.watchfaces).store.downloaded(id, Some(thumb.unwrap_or_else(|| (Frame::black(), 1))));
            }
            _ => {}
        }
    }

    fn community_event(&mut self, serial: u64, ev: community::Event) {
        let current = serial == self.community_serial;
        match ev {
            community::Event::Page(p) if current => {
                let new = Arc::make_mut(&mut self.community).add(p);
                let (http, send) = (self.http.clone(), self.community_sink());
                self.community_task = Some(self.rt.spawn(community::thumbs(http, new, send)));
            }
            community::Event::Thumb(id, thumb) if current => {
                Arc::make_mut(&mut self.community).downloaded(id, thumb);
            }
            community::Event::File(id, send, result) => {
                let view = Arc::make_mut(&mut self.community);
                if view.busy == Some(id) {
                    view.busy = None;
                }
                let path = match result {
                    Ok(p) => p,
                    Err(e) => {
                        view.error = Some(e.clone());
                        self.add_log(e);
                        return;
                    }
                };
                let added = self.gallery.add(&path, None);
                let _ = std::fs::remove_file(&path);
                let _ = path.parent().map(std::fs::remove_dir);
                let Some(id) = added else { return };
                self.community_show(id, send);
            }
            _ => {}
        }
    }

    fn request_missing_thumbs(&mut self) {
        if self.thumbs_running {
            return;
        }
        let missing = self.gallery.missing_thumbs();
        if missing.is_empty() {
            return;
        }
        self.thumbs_running = true;
        let tx = self.tx.clone();
        self.rt.spawn(async move {
            let _ = tokio::task::spawn_blocking(move || {
                for (id, path, settings, live) in missing {
                    let f = crate::gallery::render_file(&path, settings, &live);
                    if tx.send(Msg::GalleryThumb(id, f)).is_err() {
                        break;
                    }
                }
            })
            .await;
        });
        // allow another pass later (new items)
        let tx2 = self.tx.clone();
        self.rt.spawn(async move {
            tokio::time::sleep(Duration::from_secs(2)).await;
            let _ = tx2.send(Msg::Cmd(Command::RescanFolder));
        });
    }

    fn request_folder_thumbs(&mut self) {
        if self.folder_thumbs_running {
            return;
        }
        let missing = self.gallery.missing_folder_thumbs();
        if missing.is_empty() {
            return;
        }
        self.folder_thumbs_running = true;
        let tx = self.tx.clone();
        self.rt.spawn(async move {
            let _ = tokio::task::spawn_blocking(move || {
                for p in missing {
                    let f = crate::gallery::render_file(&p, None, &[]);
                    if tx.send(Msg::FolderThumb(p, f)).is_err() {
                        break;
                    }
                }
            })
            .await;
        });
    }

    // ------------------------------------------------------------------ screen (§7)

    fn start_capture(&mut self, new_source: bool) {
        self.screen.error = None;
        self.screen.stale = capture::stale_portal_units();
        if let Some(c) = self.screen.capture.take() {
            c.stop();
        }
        let token = if new_source { None } else { self.screen.restore_token.clone() };
        let tx = self.tx.clone();
        self.screen.status = CaptureStatus::Selecting;
        self.screen.capture = Some(capture::Capture::start(&self.rt, token, Arc::new(move |e| {
            let _ = tx.send(Msg::Capture(e));
        })));
        self.start_timer(TimerKind::ScreenPreview, 100);
    }

    fn stop_capture(&mut self) {
        self.set_streaming(false);
        if let Some(c) = self.screen.capture.take() {
            c.stop();
        }
        self.screen.status = CaptureStatus::Idle;
        self.screen.preview = None;
        self.stop_timer(TimerKind::ScreenPreview);
    }

    fn capture_event(&mut self, e: capture::CaptureEvent) {
        match e {
            capture::CaptureEvent::Started { width, height, restore_token } => {
                self.screen.status = CaptureStatus::Capturing;
                if let Some(t) = restore_token {
                    self.settings.set_string("screen/restoreToken", &t);
                    self.screen.restore_token = Some(t);
                }
                self.set_source_size(width, height);
            }
            capture::CaptureEvent::Resized { width, height } => self.set_source_size(width, height),
            capture::CaptureEvent::Stopped(err) => {
                if let Some(e) = err {
                    self.screen.error = Some(e);
                    self.screen.stale = capture::stale_portal_units();
                }
                self.screen.capture = None;
                self.screen.status = CaptureStatus::Idle;
                self.screen.preview = None;
                self.set_streaming(false);
            }
        }
    }

    fn set_source_size(&mut self, w: u32, h: u32) {
        if self.screen.source_size == Some((w, h)) {
            return;
        }
        self.screen.source_size = Some((w, h));
        // the region chosen last time, if it was for a source of the same size
        let saved = self.settings.raw("screen/region").and_then(|s| {
            let v: Vec<f64> = s.trim_matches('"').split_whitespace().filter_map(|x| x.parse().ok()).collect();
            (v.len() == 4).then(|| NRect { x: v[0], y: v[1], w: v[2], h: v[3] })
        });
        let src = self.settings.raw("screen/regionSource").map(|s| s.to_string());
        let same = src.as_deref().is_some_and(|s| {
            let nums: Vec<u32> = s.trim_start_matches("@Size(").trim_end_matches(')').split_whitespace().filter_map(|x| x.parse().ok()).collect();
            nums == vec![w, h]
        });
        self.screen.region = match (saved, same) {
            (Some(r), true) if r.w > 0.0 && r.h > 0.0 => r,
            _ => NRect::center_5x4(w as f64, h as f64),
        };
    }

    fn set_region(&mut self, r: NRect) {
        let r = r.clamped();
        self.screen.region = r;
        self.settings.set_string("screen/region", &format!("{} {} {} {}", r.x, r.y, r.w, r.h));
        if let Some((w, h)) = self.screen.source_size {
            self.settings.set_string("screen/regionSource", &format!("@Size({w} {h})"));
        }
    }

    fn set_streaming(&mut self, on: bool) {
        let on = on && self.screen.capture.is_some() && self.screen.status == CaptureStatus::Capturing;
        if self.screen.streaming == on {
            return;
        }
        self.screen.streaming = on;
        self.screen.busy = false;
        self.screen.last_sent = None;
        if on {
            self.start_timer(TimerKind::ScreenTick, 1000 / self.screen.fps.max(1) as u64);
        } else {
            self.stop_timer(TimerKind::ScreenTick);
            if self.mode == DisplayMode::Screen {
                self.set_mode(DisplayMode::Idle);
            }
        }
    }

    fn set_screen_paused(&mut self, on: bool) {
        if self.screen.paused == on {
            return;
        }
        self.screen.paused = on;
        self.screen.last_sent = None; // resend right away on resume
    }

    fn start_stream(&mut self) {
        if self.screen.capture.is_none() || self.screen.status != CaptureStatus::Capturing {
            return;
        }
        self.interrupted = false;
        self.set_screen_paused(false);
        self.set_mode(DisplayMode::Screen);
        self.set_streaming(true);
    }

    fn screen_preview(&mut self) {
        let Some(c) = &self.screen.capture else { return };
        let Some((counter, img)) = c.latest() else { return };
        if counter == self.screen.seen_counter {
            return;
        }
        self.screen.seen_counter = counter;
        let mut small = img.as_ref().clone();
        while small.width() > 960 {
            small = half_size(&small);
        }
        self.screen.preview = Some(Arc::new(small));
        self.screen.preview_counter += 1;
        let (w, h) = (img.width(), img.height());
        self.set_source_size(w, h);
    }

    fn screen_tick(&mut self) {
        if !self.screen.streaming || self.screen.paused || self.screen.busy {
            return;
        }
        let Some(c) = &self.screen.capture else { return };
        let Some((_, full)) = c.latest() else { return };
        let frame = media::render(&full, self.screen.region, Fit::Crop, self.screen.crisp);
        // static screen: skip identical frames, but refresh every few seconds anyway
        if self.screen.last_sent.as_ref() == Some(&frame) && self.screen.since_sent.elapsed() < Duration::from_secs(5) {
            return;
        }
        self.screen.last_sent = Some(frame.clone());
        self.screen.since_sent = Instant::now();
        self.screen.busy = true;
        let level = self.zstd_level().min(6);
        let depth = ColorDepth::from_quality(self.screen.quality);
        self.stream_job = self.submit(vec![frame], 1000, level, depth, true);
    }

    fn mark_delivered(&mut self, bytes: usize, ok: bool) {
        self.screen.busy = false;
        if !ok {
            return;
        }
        self.screen.last_bytes = bytes;
        self.screen.fps_count += 1;
        let ms = self.screen.fps_clock.elapsed().as_millis();
        if ms >= 2000 {
            self.screen.actual_fps = self.screen.fps_count as f32 * 1000.0 / ms as f32;
            self.screen.fps_count = 0;
            self.screen.fps_clock = Instant::now();
        }
    }

    // ------------------------------------------------------------------ commands

    fn command(&mut self, c: Command) {
        if matches!(
            c,
            Command::ShowLive(_)
                | Command::StopLive
                | Command::StartRotation
                | Command::RotationNext
                | Command::SetClaudeMode(_)
                | Command::StartStream
                | Command::GallerySend(_)
                | Command::FolderSend(_)
                | Command::CommunityGet(_, true)
                | Command::FaceShow(_)
                | Command::WorkSave { send: true, .. }
                | Command::Builtin(_)
        ) {
            self.skip_rule();
            self.game = matches!(c, Command::Builtin(Builtin::Tetris | Builtin::Game2 | Builtin::Game3));
        }
        match c {
            Command::SetAlarm(mut a) => {
                a.at = a.next(&Local::now());
                self.send_json(a.request());
                match self.alarms.iter_mut().find(|x| x.slot == a.slot) {
                    Some(x) => *x = a,
                    None => self.alarms.push(a),
                }
                self.alarms_changed();
            }
            Command::RemoveAlarm(slot) => {
                self.alarms.retain(|a| a.slot != slot);
                self.send_json(json!({"Command": "Alarm/Del", "AlarmId": Alarm::id(slot)}));
                self.alarms_changed();
            }
            Command::ListenAlarm { sound, volume } => {
                self.send_json(json!({"Command": "Alarm/Listen", "SoundType": sound, "StartFlag": 1, "Volume": volume}));
                self.start_timer(TimerKind::ListenEnd, 5000);
            }
            Command::SetNoise(n) => {
                let source = self.device_info.get("workMode").and_then(Value::as_i64);
                if let Some(m) = source.filter(|m| n.on && !self.noise.on && *m != WORK_NOISE) {
                    self.noise_from = m as u8;
                    self.settings.set_int("noise/from", m);
                }
                if n.on && !self.noise.on {
                    self.noise_since = Instant::now();
                }
                let ended = self.noise.on && !n.on;
                self.noise = n;
                self.settings.set_int("noise/minutes", n.minutes as i64);
                for (i, v) in n.volume.iter().enumerate() {
                    self.settings.set_int(&format!("noise/volume{i}"), *v as i64);
                }
                self.send_json(json!({"Command": "WhiteNoise/Set", "OnOff": n.on as u8, "Time": n.minutes, "EndStatus": 0, "Volume": n.volume}));
                if ended {
                    self.noise_ended();
                }
            }
            Command::SetNight(n) => {
                self.night = n;
                self.settings.set_bool("night/enabled", n.enabled);
                self.settings.set_int("night/from", n.from as i64);
                self.settings.set_int("night/to", n.to as i64);
                self.settings.set_int("night/brightness", n.brightness as i64);
                self.night_skip = false;
                self.check_night();
                if self.night_on {
                    self.apply_brightness();
                }
            }
            Command::SetAppRule(rule) => {
                match self.app_rules.iter_mut().find(|r| r.program == rule.program) {
                    Some(r) => *r = rule,
                    None => self.app_rules.push(rule),
                }
                self.app_rules_changed();
            }
            Command::RemoveAppRule(program) => {
                self.app_rules.retain(|r| r.program != program);
                self.app_rules_changed();
            }
            Command::SetSystemRule(rule) => {
                match self.system_rules.iter_mut().find(|r| r.program == rule.program) {
                    Some(r) => *r = rule,
                    None => self.system_rules.push(rule),
                }
                self.system_rules_changed();
            }
            Command::RemoveSystemRule(event) => {
                self.system_rules.retain(|r| r.program != event);
                self.system_rules_changed();
            }
            Command::SetHotkeysEnabled(on) => {
                self.settings.set_bool("hotkeys/enabled", on);
                self.start_hotkeys();
            }
            Command::SetHotkey(i, text) => {
                if let Some((id, _)) = HOTKEYS.get(i) {
                    self.settings.set_string(&format!("hotkeys/{id}"), text.trim());
                    self.start_hotkeys();
                }
            }
            Command::SetPage(p) => self.page = p.min(crate::ui::PAGE_COUNT - 1),
            Command::SetTheme(t) => {
                self.theme = t;
                self.settings.set_string("ui/theme", if t == Theme::Dark { "dark" } else { "beige" });
            }
            Command::SetTrayIcon(i) => self.settings.set_string("ui/trayIcon", i.id()),
            Command::SetCrt(on) => {
                self.crt = on;
                self.settings.set_bool("ui/crt", on);
            }
            Command::ShowWindow => self.show_serial += 1,
            Command::Quit => self.quit = true,
            Command::PreviewModes(on) => self.set_previewing(on),
            Command::PreviewClaude(_) => {}

            Command::Connect(on) => {
                let audio = self.settings.bool("device/buttonAudio", true);
                self.audio_want = on && audio;
                self.sound_route.asks = 0;
                if on {
                    self.add_log(tr!("log.connecting", mac = self.mac));
                    self.worker.set_want_connected(true);
                } else {
                    self.set_streaming(false);
                    self.worker.set_want_connected(false);
                    if audio {
                        self.connect_audio(false);
                    }
                }
            }
            Command::SetBrightness(v) => {
                let v = v.min(100);
                if v != self.brightness || v != self.brightness_now() || self.rule_set.brightness.is_some() {
                    self.brightness = v;
                    self.rule_set.brightness = None;
                    self.settings.set_int("device/brightness", v as i64);
                    if !self.away {
                        self.skip_night();
                        self.apply_brightness();
                    }
                }
            }
            Command::SetVolume(v) => {
                self.settle = 0; // the user's hand from here on
                self.keep_volume(v);
                self.set_volume(v);
                self.show_volume();
            }
            Command::WatchVolume(on) => {
                self.modes.set_watched(on);
                if on {
                    self.start_timer(TimerKind::Volume, 0);
                } else {
                    self.stop_timer(TimerKind::Volume);
                }
            }
            Command::SetComputerVolume(_v) => {
                #[cfg(desktop)]
                {
                    self.settle = 0;
                    self.set_computer_volume(_v.min(100) as f32 / 100.0);
                }
            }
            Command::PlayPause => {
                let playing = self.device_info.get("playing").and_then(|v| v.as_bool()).unwrap_or(false);
                self.command_bytes(0x0a, vec![if playing { 0 } else { 1 }]);
                self.command_bytes(0x0b, vec![]);
            }
            Command::PrevTrack => self.command_bytes(0x12, vec![0]),
            Command::NextTrack => self.command_bytes(0x12, vec![1]),
            Command::ScreenOnOff(on) => {
                self.screen_user = on;
                self.rule_set.screen = None;
                self.send_screen(on);
            }
            Command::SyncTime => {
                self.command_bytes(0x18, protocol::time_args(&Local::now().naive_local()));
                self.add_log(tr!("log.time_synced"));
            }
            Command::Builtin(b) => match b {
                Builtin::Cosmonaut => self.send_json(json!({"Command": "Lyric/Enter"})),
                Builtin::Gallery => self.send_json(json!({"Command": "Photo/Enter"})),
                Builtin::NoiseMeter => self.command_bytes(0x72, vec![0x02, 0x01, 0, 0, 0, 0]),
                Builtin::Tetris => self.command_bytes(0xa0, vec![0x01, 0x00]),
                Builtin::Game2 => self.command_bytes(0xa0, vec![0x01, 0x01]),
                Builtin::Game3 => self.command_bytes(0xa0, vec![0x01, 0x05]),
                Builtin::ExitGame => {
                    self.command_bytes(0xa0, vec![0x00, 0x00]);
                    self.submit_live();
                }
            },
            // a command of its own: the START screen ignores the keys
            Command::GameKey(0, down) => {
                if down {
                    self.command_bytes(0x88, vec![]);
                }
            }
            Command::GameKey(key, down) => self.command_bytes(if down { 0x17 } else { 0x21 }, vec![key]),
            Command::DeviceNotifyCard { app, text } => {
                self.add_log(tr!("log.notification", app = app, text = text));
                let card = notify_card::render(&app, "", &text, notify_card::IconSource::default(), &crate::i18n::time_hm(&Local::now()));
                self.show_overlay(card, self.notify_duration as u64 * 1000);
            }
            Command::DeviceNotifyIcon { app } => {
                let icon = protocol::NOTIFY_APPS.iter().find(|(n, _)| *n == app).map(|(_, c)| *c).unwrap_or(13);
                let text: Vec<u8> = app.as_bytes().iter().copied().take(128).collect();
                let mut args = vec![icon, text.len() as u8];
                args.extend(text);
                self.command_bytes(0x50, args);
            }
            Command::RawHex(text) => match protocol::parse_hex(&text) {
                Some((cmd, args)) => {
                    let mut all = vec![cmd];
                    all.extend(&args);
                    self.add_log(format!("→ {}", protocol::hex(&all)));
                    self.command_bytes(cmd, args);
                }
                None => self.add_log(tr!("log.bad_hex", text = text)),
            },
            Command::ConnectAudio => self.connect_audio(true),
            Command::Discover => {
                if self.discovering {
                    return;
                }
                self.discovering = true;
                self.discovered.clear();
                let tx = self.tx.clone();
                self.rt.spawn(async move {
                    let r = bluez::discover(15).await;
                    let _ = tx.send(Msg::Discovered(r));
                });
            }
            Command::SetAwayEnabled(v) => {
                if v != self.away_enabled {
                    self.away_enabled = v;
                    self.settings.set_bool("away/enabled", v);
                    if !v {
                        self.set_away(false);
                    }
                }
            }
            Command::SetAwayBrightness(v) => {
                let v = v.min(100);
                if v != self.away_brightness {
                    self.away_brightness = v;
                    self.settings.set_int("away/brightness", v as i64);
                    if self.away {
                        self.apply_brightness();
                    }
                }
            }

            Command::SetMac(m) => {
                let mac = crate::transport::normalize_mac(&m);
                if mac != self.mac {
                    self.mac = mac.clone();
                    self.settings.set_string("device/mac", &mac);
                    self.apply_device_config();
                }
            }
            Command::SetChannel(c) => {
                self.settings.set_int("device/channel", c.clamp(1, 30) as i64);
                self.apply_device_config();
            }
            Command::SetAutoConnect(v) => self.settings.set_bool("device/autoConnect", v),
            Command::SetButtonAudio(v) => self.settings.set_bool("device/buttonAudio", v),
            Command::SetKeepalive(v) => {
                self.settings.set_int("device/keepalive", v.min(600) as i64);
                self.apply_device_config();
            }
            Command::SetChunkDelay(v) => {
                self.settings.set_int("device/chunkDelay", v.min(60) as i64);
                self.apply_device_config();
            }
            Command::SetZstdLevel(v) => self.settings.set_int("device/zstdLevel", v.clamp(1, 22) as i64),
            Command::SetCloseToTray(v) => self.settings.set_bool("ui/closeToTray", v),
            Command::SetStartHidden(v) => self.settings.set_bool("ui/startHidden", v),
            Command::SetAutostart(v) => {
                #[cfg(desktop)]
                match crate::platform::autostart::set(v) {
                    Ok(()) => self.autostart = v,
                    Err(e) => self.add_log(format!("{}: {e}", tr!("settings.autostart"))),
                }
                #[cfg(not(desktop))]
                let _ = v;
            }
            Command::SetLanguage(code) => {
                let code = if code.trim().is_empty() { "auto".to_string() } else { code.trim().to_string() };
                self.settings.set_string("ui/language", &code);
                self.language_used = crate::i18n::set_language(&code);
                self.relocalize();
            }
            Command::SetTimeFormat(v) => {
                self.settings.set_string("ui/timeFormat", &v);
                self.apply_formats();
            }
            Command::SetDateFormat(v) => {
                let v = if v.trim().is_empty() { "auto".to_string() } else { v };
                self.settings.set_string("ui/dateFormat", &v);
                self.apply_formats();
            }

            Command::AddPaths(paths) => {
                let added = self.gallery.add_paths(&paths);
                self.add_log(tr!("log.gallery_added", count = added.len()));
                let failed = paths.iter().find(|p| added.is_empty() && !p.is_dir()).map(|p| p.display().to_string());
                self.image_error = failed.map(|p| tr!("app.open_failed", file = p, error = tr!("media.unsupported")));
                self.gallery_changed = true;
                self.schedule_gallery_save();
                self.request_missing_thumbs();
            }
            Command::WorkSave { id, work, send } => self.work_save(*work, id, send),
            Command::GallerySend(id) => self.gallery_send(&id),
            Command::GalleryFavorite(id, on) => {
                self.gallery.set_favorite(&id, on);
                self.gallery_changed = true;
                self.schedule_gallery_save();
            }
            Command::GalleryRemove(id) => {
                self.gallery.remove(&id);
                // being written: its place is not free yet
                if self.slots.iter().any(|s| s.entry == id && self.watchfaces.store.busy != Some(ownface::id(s.slot))) {
                    self.slots.retain(|s| s.entry != id);
                    self.slots_changed();
                }
                self.gallery_changed = true;
                self.schedule_gallery_save();
            }
            Command::GalleryFilter(f) => {
                self.gallery.filter = f;
                if f == GalleryFilter::Folder {
                    self.gallery.rescan_folder();
                    self.request_folder_thumbs();
                }
                self.gallery_changed = true;
            }
            Command::SetFolder(p) => {
                self.gallery.set_folder(p);
                self.gallery.filter = if self.gallery.folder().is_some() { GalleryFilter::Folder } else { GalleryFilter::All };
                self.gallery_changed = true;
                self.schedule_gallery_save();
                self.request_folder_thumbs();
            }
            Command::RescanFolder => {
                self.thumbs_running = false;
                self.folder_thumbs_running = false;
                if self.gallery.filter == GalleryFilter::Folder {
                    self.gallery.rescan_folder();
                    self.request_folder_thumbs();
                }
                self.request_missing_thumbs_quiet();
                self.gallery_changed = true;
            }
            Command::CommunityFind(q) => {
                if let Some(t) = self.community_task.take() {
                    t.abort();
                }
                self.community_serial += 1;
                self.community = Arc::new(community::View::new(q, self.community.fit));
                self.community_more();
            }
            Command::CommunityMore => self.community_more(),
            Command::FacesSignIn { email, password } => {
                let view = Arc::make_mut(&mut self.watchfaces);
                if !view.waiting {
                    view.waiting = true;
                    view.store.error = None;
                    let (http, send) = (self.http.clone(), self.watchfaces_sink());
                    self.rt.spawn(async move { send(watchfaces::Event::SignedIn(watchfaces::sign_in(&http, email.trim(), &password).await)) });
                }
            }
            Command::FacesSignOut => self.faces_sign_out(),
            Command::FacesLoad => self.faces_load(),
            Command::FacesClass(id) => self.faces_class(id),
            Command::FacesMore => self.faces_more(),
            Command::FaceShow(id) => self.watchface_show(id),
            Command::FaceFavorite(id, on) => {
                let mut list = self.favorite_faces();
                list.retain(|f| f.id != id);
                if let Some(f) = self.watchfaces.store.items.iter().find(|f| on && f.id == id) {
                    list.insert(0, f.clone());
                }
                self.settings.set_string("faces/favorites", &watchfaces::write_favorites(&list));
            }
            Command::CommunityFit(f) => {
                Arc::make_mut(&mut self.community).fit = f;
                self.settings.set_int("community/fit", f as i64);
            }
            Command::CommunityGet(id, send) => self.community_get(id, send),
            Command::FolderSend(p) => self.send_file(p, None),

            Command::SelectSource => self.start_capture(true),
            Command::StartCapture => self.start_capture(false),
            Command::StopCapture => self.stop_capture(),
            Command::SetRegion(r) => self.set_region(r),
            Command::StartStream => self.start_stream(),
            Command::StopStream => self.set_streaming(false),
            Command::SetFps(f) => {
                let f = f.clamp(1, 20);
                self.screen.fps = f;
                self.settings.set_int("screen/fps", f as i64);
            }
            Command::SetCrisp(v) => {
                self.screen.crisp = v;
                self.settings.set_bool("screen/crisp", v);
            }
            Command::SetQuality(q) => {
                let q = q.clamp(0, 2);
                self.screen.quality = q;
                self.settings.set_int("screen/quality", q);
            }
            Command::RestartPortals => {
                let units = self.screen.stale.clone();
                if units.is_empty() {
                    return;
                }
                self.stop_capture();
                let tx = self.tx.clone();
                self.rt.spawn(async move {
                    let r = capture::restart_units(units).await;
                    let _ = tx.send(Msg::PortalRestart(r));
                });
            }

            Command::ShowLive(id) => self.show_live(&id),
            Command::StopLive => self.stop_live(),
            Command::Mode(id, cmd) => {
                if let Some(id) = self.modes.static_id(&id) {
                    if matches!(cmd, crate::live::ModeCommand::ClockPickCity(_)) {
                        self.start_timer(TimerKind::Weather, 1000);
                    }
                    let sessions = self.claude.sessions();
                    let fx = self.modes.command(id, cmd, &mut self.settings, &sessions);
                    self.handle_fx(id, fx);
                }
            }
            Command::SetRotationMember(id, on) => {
                let fx = self.rotation.set_member(&id, on);
                self.settings.set_list("live/rotation", self.rotation.members());
                self.apply_rotation(fx);
            }
            Command::StartRotation => self.start_rotation(),
            Command::StopRotation => {
                if self.rotation.stop() {
                    self.settings.set_bool("live/rotationOnStart", false);
                }
                self.stop_timer(TimerKind::RotationTick);
            }
            Command::ClearLog => {
                self.log.clear();
                self.log_arc = Arc::new(Vec::new());
            }
            Command::RotationNext => {
                let fx = self.rotation.next();
                self.apply_rotation(fx);
            }
            Command::SetRotationInterval(s) => {
                let fx = self.rotation.set_interval(s);
                self.settings.set_int("live/rotationInterval", self.rotation.interval() as i64);
                self.apply_rotation(fx);
            }
            Command::SetNotifyEnabled(on) => {
                if on != self.notify_enabled {
                    self.notify_enabled = on;
                    self.settings.set_bool("notify/enabled", on);
                    self.notify_error = None;
                    if on {
                        self.start_notifications();
                    } else {
                        self.notify_guard = None;
                    }
                }
            }
            Command::SetNotifyDuration(s) => {
                self.notify_duration = s.clamp(2, 60);
                self.settings.set_int("notify/duration", self.notify_duration as i64);
            }
            Command::SetNotifyIgnore(list) => {
                self.notify_ignore = list.iter().map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).collect();
                self.settings.set_list("notify/ignore", &self.notify_ignore);
            }
            Command::TestNotification => {
                let was = self.notify_enabled;
                self.notify_enabled = true;
                self.on_notification(&notifications::DesktopNotification {
                    app: "Telegram".into(),
                    summary: tr!("app.test_notification.summary").into(),
                    body: tr!("app.test_notification.body").into(),
                    ..Default::default()
                });
                self.notify_enabled = was;
            }

            Command::SetClaudeMode(on) => self.set_claude_mode(on),
            Command::SetInterrupt(v) => {
                self.claude_interrupt = v;
                self.settings.set_bool("claude/interrupt", v);
            }
            Command::SetIdleAlerts(v) => {
                self.claude.idle_alerts = v;
                self.settings.set_bool("claude/idleAlerts", v);
            }
            Command::SetAlertCaption(v) => {
                self.alert_caption = v;
                self.settings.set_bool("claude/alertCaption", v);
                self.start_timer(TimerKind::ClaudeApply, 250);
            }
            Command::SetAgentsView(v) => {
                self.agents_view = v;
                self.settings.set_string("claude/agentsView", v.id());
                self.start_timer(TimerKind::ClaudeApply, 250);
            }
            Command::SetDataOnly(v) => {
                self.settings.set_bool("device/dataOnly", v);
                self.sound_route.asks = 0;
            }
            Command::SetSoundOutput(v) => {
                self.set_sound_output(v);
            }
            Command::SetSounds(v) => {
                self.sounds = v;
                self.settings.set_bool("claude/sounds", v);
            }
            Command::PickSound(s, v) => {
                let v = sound::resolve(s, &v).to_string();
                self.settings.set_string(&format!("claude/sound/{}", s.id()), &v);
                self.play_sound(s, &v);
                self.sound_variants.insert(s, v);
            }
            Command::PreviewSound(s, v) => self.play_sound(s, sound::resolve(s, &v)),
            Command::TestState(s) => self.test_state(s),
            Command::ShowStateOnDevice(s) => self.test_face(s),
            Command::PickScene(s, v) => {
                self.set_current_variant(s, &v);
                self.variant_state = Some(s);
                self.test_face(s);
            }
            Command::SetSceneEnabled(s, v, on) => {
                let key = format!("claude/scenesOff/{}", s.id());
                let mut off = self.settings.list(&key);
                if on {
                    off.retain(|x| *x != v);
                } else if !off.contains(&v) {
                    off.push(v.clone());
                }
                if off.len() >= faces::variants(s).len() {
                    return; // keep at least one
                }
                self.settings.set_list(&key, &off);
                if !on && self.faces.current.get(&s) == Some(&v) {
                    self.pick_variant(s);
                    if self.shown_face == Some(s) {
                        self.shown_face = None;
                        self.apply_claude_state();
                    }
                }
                self.faces.revision += 1;
            }
            Command::SetCustomFace(s, path) => {
                let key = format!("claude/face/{}", s.id());
                match path {
                    Some(p) => {
                        if media::load(&p, 1).is_err() {
                            self.add_log(tr!("app.open_failed_file", file = p.display()));
                            return;
                        }
                        self.settings.set_string(&key, &p.to_string_lossy());
                    }
                    None => self.settings.remove(&key),
                }
                self.load_faces();
                if self.shown_face == Some(s) {
                    self.shown_face = None;
                    self.apply_claude_state();
                }
            }
            Command::SetSceneMinutes(m) => {
                let m = m.min(120);
                self.scene_minutes = m;
                self.settings.set_int("claude/sceneMinutes", m as i64);
                if m == 0 {
                    self.stop_timer(TimerKind::Scene);
                } else if self.mode == DisplayMode::Claude {
                    self.start_timer(TimerKind::Scene, m as u64 * 60_000);
                }
            }
            Command::ClearSessions => {
                if self.claude.clear() {
                    self.sessions_changed();
                }
            }
            Command::SetPort(p) => {
                if p >= 1024 && p != self.port {
                    self.port = p;
                    self.settings.set_int("claude/port", p as i64);
                    self.listening = false;
                    self.restart_http(p);
                    self.hooks = claude::hooks_state(p);
                }
            }
            Command::InstallHooks => {
                let r = claude::install_hooks(self.port);
                match &r {
                    Ok(_) => self.add_log(tr!("log.hooks_installed")),
                    Err(e) => self.add_log(e.clone()),
                }
                self.hooks_message = Some(match r {
                    Ok(m) => (true, m),
                    Err(e) => (false, e),
                });
                self.hooks = claude::hooks_state(self.port);
            }
            Command::UninstallHooks => {
                let r = claude::uninstall_hooks();
                if r.is_ok() {
                    self.add_log(tr!("log.hooks_removed"));
                }
                self.hooks_message = Some(match r {
                    Ok(m) => (true, m),
                    Err(e) => (false, e),
                });
                self.hooks = claude::hooks_state(self.port);
            }
        }
    }

    fn request_missing_thumbs_quiet(&mut self) {
        let missing = self.gallery.missing_thumbs();
        if !missing.is_empty() {
            self.request_missing_thumbs();
        }
    }

    // ------------------------------------------------------------------ HTTP (§14.1)

    fn device_status_json(&self) -> Value {
        json!({
            "connected": self.conn == Conn::Connected,
            "info": Value::Object(self.device_info.clone().into_iter().collect()),
            "frames": self.frames_log.iter().cloned().collect::<Vec<_>>(),
            "mode": mode_id(self.mode),
            "live": self.active_live.unwrap_or(""),
            "liveFramesSent": self.live_frames_sent,
            "lastTransfer": self.last_transfer,
        })
    }

    fn route(&mut self, req: http::Request) -> Response {
        let (m, p) = (req.method.as_str(), req.path.as_str());
        let body_json = || serde_json::from_slice::<Value>(&req.body).unwrap_or(Value::Null);
        if m == "GET" && p.starts_with("/frame/") {
            let id = &p[7..];
            let frame = if id == "device" { self.last_sent_frame.clone() } else { self.modes.get(id).and_then(|s| s.frame.clone()) };
            return match frame {
                Some(f) => Response::png(f.png()),
                None => Response::error(404, "no frame"),
            };
        }
        if m == "POST" && (p == "/show" || p.starts_with("/live/") || p.starts_with("/mode/")) {
            self.skip_rule();
        }
        match (m, p) {
            ("POST", "/hook") => {
                let v = body_json();
                if !v.is_object() {
                    return Response::error(400, "expected hook JSON");
                }
                if self.claude.handle_hook(&v, Local::now()) {
                    self.sessions_changed();
                }
                Response::ok()
            }
            ("POST", _) if p.starts_with("/sound/") => {
                // /sound/<state> plays the chosen sound, /sound/<state>/<variant> that variant
                let mut parts = p[7..].splitn(2, '/');
                match ClaudeState::parse(parts.next().unwrap_or("")) {
                    Some(s) => {
                        let variant = parts.next().map(|v| sound::resolve(s, v).to_string()).unwrap_or_else(|| self.sound_variant(s));
                        self.play_sound(s, &variant);
                        Response::ok()
                    }
                    None => Response::error(400, "unknown state"),
                }
            }
            ("POST", _) if p.starts_with("/state/") => match ClaudeState::parse(&p[7..]) {
                Some(s) => {
                    self.claude.force_state(s, Local::now());
                    self.sessions_changed();
                    Response::ok()
                }
                None => Response::error(400, "unknown state"),
            },
            ("POST", "/show") => {
                let v = body_json();
                let Some(path) = v.get("path").and_then(|x| x.as_str()).filter(|s| !s.is_empty()) else {
                    return Response::error(400, "path required");
                };
                let fit = Fit::parse(v.get("fit").and_then(|x| x.as_str()).unwrap_or("crop"));
                self.send_file(PathBuf::from(path), Some(fit));
                Response::ok()
            }
            ("POST", "/raw") => {
                let text = String::from_utf8_lossy(&req.body).to_string();
                match protocol::parse_hex(&text) {
                    Some(_) => {
                        self.command(Command::RawHex(text));
                        Response::ok()
                    }
                    None => Response::error(400, "hex body expected"),
                }
            }
            ("GET", "/device") => Response::pretty(&self.device_status_json()),
            ("POST", _) if p.starts_with("/live/") => {
                self.show_live(&p[6..]);
                Response::ok()
            }
            ("POST", "/notify") => {
                let v = body_json();
                let s = |k: &str, d: &str| v.get(k).and_then(|x| x.as_str()).unwrap_or(d).to_string();
                let (app, summary, body, icon) = (s("app", "minitoo"), s("summary", ""), s("body", ""), s("icon", ""));
                self.add_log(tr!("log.notification", app = app, text = summary));
                let card = notify_card::render(&app, &summary, &body, notify_card::IconSource::named(&icon), &crate::i18n::time_hm(&Local::now()));
                self.show_overlay(card, self.notify_duration as u64 * 1000);
                Response::ok()
            }
            ("POST", _) if p.starts_with("/mode/") => {
                match &p[6..] {
                    "claude" => self.set_claude_mode(true),
                    "idle" => {
                        self.set_streaming(false);
                        self.set_mode(DisplayMode::Idle);
                    }
                    _ => {}
                }
                Response::ok()
            }
            ("POST", "/activate") => {
                self.show_serial += 1;
                Response::ok()
            }
            ("GET", "/status") => Response::json(&self.claude.status_json()),
            _ => Response::error(404, "not found"),
        }
    }

    // ------------------------------------------------------------------ snapshot

    fn tray_icon(&self) -> TrayIcon {
        TrayIcon::from_id(&self.settings.opt_string("ui/trayIcon").unwrap_or_default())
    }

    fn tray_state_now(&self) -> tray::TrayState {
        let dev = match self.conn {
            Conn::Connected => tr!("app.tray.connected"),
            Conn::Connecting => tr!("app.tray.connecting"),
            Conn::Disconnected => tr!("app.tray.disconnected"),
        };
        let mode_name = match self.mode {
            DisplayMode::Idle => tr!("app.mode.idle"),
            DisplayMode::Image => tr!("app.mode.image"),
            DisplayMode::Screen => tr!("app.mode.screen"),
            DisplayMode::Claude => tr!("app.mode.claude"),
            DisplayMode::Live => tr!("app.mode.live"),
        };
        let state = self.claude.state();
        let mut screen = crate::color::Color::hex(0xd97757);
        if self.mode == DisplayMode::Claude {
            screen = match state {
                ClaudeState::Alerting => crate::color::Color::hex(0xe04030),
                ClaudeState::Working => crate::color::Color::hex(0xd97757),
                ClaudeState::Chilling => crate::color::Color::hex(0x5070b0),
            };
        }
        if self.conn != Conn::Connected {
            screen = crate::color::Color::hex(0x808088);
        }
        tray::TrayState {
            icon: self.tray_icon(),
            screen,
            tooltip: tr!("app.tray.tooltip", device = dev, mode = mode_name, state = state.id()),
            claude_mode: self.mode == DisplayMode::Claude,
            streaming: self.screen.streaming,
            menu: tray::TrayMenu {
                theme: self.theme,
                connected: self.conn == Conn::Connected,
                screen_on: self.screen_sent,
                modes: self.modes.ids().into_iter().map(|id| (id, self.modes.get(id).map_or(id, |s| s.mode.title()))).collect(),
                mode: self.device_live().filter(|_| self.mode == DisplayMode::Live),
                sound: self.sound_links,
            },
        }
    }

    fn reported(&self) -> Vec<(String, String)> {
        let info = &self.device_info;
        let conf = info.get("json:Sys/DevUpdateConf").cloned().unwrap_or(Value::Null);
        let dash = || "—".to_string();
        let volume = self.speaker_volume().map(|v| format!("{v} / {VOLUME_MAX}")).unwrap_or_else(dash);
        let brightness = info
            .get("json:Channel/SetBrightness")
            .and_then(|o| o.get("Brightness"))
            .and_then(|v| v.as_i64())
            .map(|v| format!("{v}%"))
            .unwrap_or_else(dash);
        let source = match info.get("workMode").and_then(|v| v.as_i64()) {
            Some(0) => "Bluetooth".into(),
            Some(1) => "FM".into(),
            Some(2) => "Line-in".into(),
            Some(3) => "SD".into(),
            Some(7) => "USB".into(),
            Some(WORK_NOISE) => tr!("device_page.noise.title").into(),
            Some(n) => tr!("app.reported.source_mode", n = n),
            None => dash(),
        };
        let sd = match info.get("sdCard").and_then(|v| v.as_i64()) {
            Some(0) => tr!("app.reported.sd_none").into(),
            Some(_) => tr!("app.reported.sd_present").into(),
            None => dash(),
        };
        let num = |k: &str| conf.get(k).and_then(|v| v.as_i64().or_else(|| v.as_bool().map(|b| b as i64)));
        let off = match num("AutoPowerOff") {
            Some(0) => tr!("app.reported.off").into(),
            Some(n) => tr!("app.reported.minutes", n = n),
            None => dash(),
        };
        let t24 = match num("Time24Flag") {
            Some(0) => tr!("app.reported.hours12").into(),
            Some(_) => tr!("app.reported.hours24").into(),
            None => dash(),
        };
        let auto = match num("BluetoothAutoConnect") {
            Some(0) => tr!("app.reported.no").into(),
            Some(_) => tr!("app.reported.yes").into(),
            None => dash(),
        };
        let sound = num("NotificationSound").map(|n| tr!("app.reported.sound_number", n = n)).unwrap_or_else(dash);
        vec![
            (tr!("app.reported.volume").into(), volume),
            (tr!("app.reported.brightness").into(), brightness),
            (tr!("app.reported.source").into(), source),
            (tr!("app.reported.sd_card").into(), sd),
            (tr!("app.reported.auto_off").into(), off),
            (tr!("app.reported.time_format").into(), t24),
            (tr!("app.reported.auto_connect").into(), auto),
            (tr!("app.reported.notify_sound").into(), sound),
        ]
    }

    fn publish(&mut self) {
        if self.gallery_changed {
            self.gallery_changed = false;
            self.gallery_view = Arc::new(self.gallery.view_items());
            self.folder_view = Arc::new(if self.gallery.filter == GalleryFilter::Folder { self.gallery.view_folder() } else { Vec::new() });
        }
        let on_device = self.device_live();
        let modes: Vec<ModeInfo> = self
            .modes
            .slots
            .iter()
            .map(|s| ModeInfo {
                id: s.mode.id(),
                title: s.mode.title(),
                subtitle: s.mode.subtitle(),
                icon: s.mode.icon(),
                status: s.status.clone(),
                frame: s.frame.clone(),
                revision: s.revision,
                in_rotation: self.rotation.contains(s.mode.id()),
                on_device: on_device == Some(s.mode.id()) && self.mode == DisplayMode::Live,
                view: s.mode.view(),
            })
            .collect();
        let next_title = self.modes.get(&self.rotation.next_id()).map(|s| s.mode.title().to_string()).unwrap_or_default();
        let rule_title = self.rule_live.and_then(|id| self.modes.get(id)).map(|s| s.mode.title());
        let rule_title = rule_title.or(self.rule_image.as_ref().and_then(|(id, _)| self.gallery.entry(id)).map(|e| e.name.as_str()));
        let mode_text = match self.mode {
            _ if rule_title.is_some() => rule_title.unwrap_or_default(),
            DisplayMode::Live => self.active_live.and_then(|id| self.modes.get(id)).map(|s| s.mode.title()).unwrap_or(tr!("app.mode.live")),
            DisplayMode::Idle => self.watchface.as_ref().map_or(tr!("app.on_screen.idle"), |(_, name, _)| name),
            DisplayMode::Image => tr!("app.mode.image"),
            DisplayMode::Screen => tr!("app.mode.screen"),
            DisplayMode::Claude => tr!("app.mode.claude"),
        };
        // the UI prefixes «На экране: » and appends the Claude alert itself
        let on_screen = mode_text.to_string();
        let scenes: Vec<SceneSet> = ClaudeState::ALL
            .iter()
            .map(|&st| {
                let (frames, speed) = self.face(st);
                SceneSet {
                    state: st,
                    current: self.faces.current.get(&st).cloned().unwrap_or_else(|| "classic".into()),
                    off: self.settings.list(&format!("claude/scenesOff/{}", st.id())),
                    custom: self.custom_face_path(st).map(PathBuf::from),
                    anim: Anim { frames, speed, revision: self.faces.revision },
                }
            })
            .collect();
        let snap = Snapshot {
            debug: self.opts.debug,
            theme: self.theme,
            crt: self.crt,
            tray_icon: self.tray_icon(),
            page: self.page,
            mode: self.mode,
            live_on_device: on_device,
            interrupted: self.interrupted,
            overlay: self.overlay_active,
            away: self.away,
            night: self.night,
            noise: self.noise,
            alarms: self.alarms.clone(),
            rules: crate::api::AppRules { system: self.system_rules.clone(), list: self.app_rules.clone(), programs: self.front.programs.clone() },
            hotkeys: crate::api::HotkeysView { enabled: self.settings.bool("hotkeys/enabled", false), keys: self.hotkey_texts(), failed: self.hotkeys_failed.clone() },
            on_screen,
            last_transfer: self.last_transfer.clone(),
            mirror: match self.own_clock_shown.and_then(|id| self.modes.get(id)) {
                Some(ModeSlot { frame: Some(f), revision, .. }) => Anim { frames: Arc::new(vec![f.clone()]), speed: 1000, revision: u64::MAX - revision },
                _ => self.mirror.clone(),
            },
            device: DeviceView {
                conn: self.conn,
                busy: self.inflight > 0,
                battery: self.battery,
                audio_connected: self.audio_connected,
                sound_links: self.sound_view(),
                screen_on: self.device_info.get("screenOn").and_then(|v| v.as_bool()).unwrap_or(true),
                brightness: self.brightness_now(),
                volume: self.speaker_volume(),
                computer_volume: self.computer_volume.filter(|_| self.sound_links.on_usb).map(|v| (v * 100.0).round() as u8),
                playing: self.device_info.get("playing").and_then(|v| v.as_bool()),
                reported: self.reported(),
                heartbeat: self.device_info.get("heartbeat").and_then(|v| v.as_str()).map(String::from),
                away_enabled: self.away_enabled,
                away_brightness: self.away_brightness,
                locked: self.away,
                discovering: self.discovering,
                discovered: self.discovered.clone(),
                info_json: self.device_status_json(),
            },
            settings: SettingsView {
                mac: self.mac.clone(),
                channel: self.settings.int_in("device/channel", 1, 1, 30) as u8,
                auto_connect: self.settings.bool("device/autoConnect", true),
                button_audio: self.settings.bool("device/buttonAudio", true),
                keepalive: self.settings.int_in("device/keepalive", 60, 0, 600) as u32,
                chunk_delay: self.settings.int_in("device/chunkDelay", 2, 0, 60) as u32,
                zstd_level: self.zstd_level(),
                close_to_tray: self.settings.bool("ui/closeToTray", true),
                start_hidden: self.settings.bool("ui/startHidden", false),
                autostart: self.autostart,
                language: self.settings.string("ui/language", "auto"),
                language_used: self.language_used.clone(),
                time_format: self.settings.string("ui/timeFormat", "auto"),
                date_format: self.settings.string("ui/dateFormat", "auto"),
            },
            image: ImageState {
                dir: self.gallery.dir().to_path_buf(),
                shown: self.image.clone().filter(|_| self.mode == DisplayMode::Image),
                slots: self.slots.iter().map(|s| (s.entry.clone(), ownface::id(s.slot))).collect(),
                saves: self.saves,
                gallery: self.gallery_view.clone(),
                folder: self.gallery.folder().map(Path::to_path_buf),
                folder_items: self.folder_view.clone(),
                filter: self.gallery.filter,
                error: self.image_error.clone(),
            },
            community: self.community.clone(),
            watchfaces: self.watchfaces_view(),
            screen: ScreenState {
                status: self.screen.status,
                has_token: self.screen.restore_token.is_some(),
                source_size: self.screen.source_size,
                live: self.screen.preview.clone(),
                live_counter: self.screen.preview_counter,
                region: self.screen.region,
                fps: self.screen.fps,
                crisp: self.screen.crisp,
                quality: self.screen.quality,
                streaming: self.screen.streaming,
                paused: self.screen.streaming && self.screen.paused,
                actual_fps: self.screen.actual_fps,
                frame_kb: self.screen.last_bytes as f32 / 1024.0,
                error: self.screen.error.clone(),
                stale_portals: self.screen.stale.clone(),
            },
            modes,
            rotation: RotationState {
                running: self.rotation.running(),
                interval: self.rotation.interval(),
                checked: self.rotation.count(),
                paused: self.rotation.paused(),
                progress: self.rotation.progress(),
                seconds_left: self.rotation.remaining(),
                next_title,
            },
            notify: NotifyState {
                enabled: self.notify_enabled,
                duration: self.notify_duration,
                ignore: self.notify_ignore.clone(),
                error: self.notify_error.clone(),
            },
            claude: ClaudeView {
                mode_on: self.mode == DisplayMode::Claude,
                state: self.claude.state(),
                sessions: self.claude.sessions(),
                interrupt: self.claude_interrupt,
                idle_alerts: self.claude.idle_alerts,
                alert_caption: self.alert_caption,
                agents_view: self.agents_view,
                sounds: self.sounds,
                sound_variants: ClaudeState::ALL.iter().map(|&s| (s, self.sound_variant(s))).collect(),
                scene_minutes: self.scene_minutes,
                scenes,
                port: self.port,
                listening: self.listening,
                port_busy: self.port_busy,
                hooks_installed: self.hooks == claude::HooksState::Installed,
                hooks_outdated: self.hooks == claude::HooksState::Outdated,
                hooks_path: claude::claude_settings_path().to_string_lossy().into_owned(),
                hooks_message: self.hooks_message.clone(),
                snippet: claude::hooks_snippet(self.port),
            },
            log: self.log_arc.clone(),
            http_listening: self.listening,
            show_window_serial: self.show_serial,
            quit: self.quit,
        };
        *self.core.0.snapshot.write() = Arc::new(snap);
        self.core.request_repaint();
        let ts = self.tray_state_now();
        if self.tray_state.as_ref() != Some(&ts) {
            if let Some(t) = &self.tray {
                t.update(ts.clone());
            }
            self.tray_state = Some(ts);
        }
    }
}

pub fn mode_id(m: DisplayMode) -> &'static str {
    match m {
        DisplayMode::Idle => "idle",
        DisplayMode::Image => "image",
        DisplayMode::Screen => "screen",
        DisplayMode::Live => "live",
        DisplayMode::Claude => "claude",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn connected(settings: Settings, rt: &tokio::runtime::Runtime) -> Controller {
        let opts = StartOptions { connect: false, image: None, debug: false, with_tray: false, screenshot: false };
        let (mut c, _, _) = Controller::new(rt.handle().clone(), settings, opts);
        c.arrival = c.system_rule("start").map(|r| (r.set, None));
        c.worker_event(WorkerEvent::State(LinkState::Connected));
        c
    }

    fn tells(c: &mut Controller, volume: u8) {
        c.on_frame(Incoming { cmd: 0x09, data: vec![volume], raw: vec![] });
    }

    fn told(c: &Controller) -> i64 {
        c.device_info["volume"].as_i64().unwrap()
    }

    #[test]
    fn a_starting_speaker_gets_its_volume_back() {
        let rt = tokio::runtime::Runtime::new().unwrap();
        let _in = rt.enter();
        let mut s = Settings::default();
        s.set_int("device/volume", 5);
        s.set_list("live/systemRules", &["start=none;other;volume:12".to_string()]);
        let mut c = connected(s, &rt);
        assert_eq!(told(&c), 12);
        tells(&mut c, 8); // its own, while it starts
        c.settle_look();
        assert_eq!(told(&c), 12);
        // turned off and on again: the start rule is over, the volume stays
        c.worker_event(WorkerEvent::State(LinkState::Disconnected));
        c.worker_event(WorkerEvent::State(LinkState::Connected));
        assert_eq!(told(&c), 12);
        for _ in 0..SETTLE {
            c.settle_look();
        }
        // its buttons count from here on, a mute does not
        tells(&mut c, 3);
        tells(&mut c, 0);
        assert_eq!(c.volume_wanted(), Some(3));
        // a rule borrows it
        c.follow_rule_settings(RuleSettings { volume: Some(10), ..Default::default() });
        tells(&mut c, 10);
        c.follow_rule_settings(RuleSettings::default());
        assert_eq!(told(&c), 3);
    }

    #[test]
    fn the_last_face_comes_back() {
        let rt = tokio::runtime::Runtime::new().unwrap();
        let _in = rt.enter();
        let mut c = connected(Settings::default(), &rt);
        c.start_show = Some("face:1169 Night walk".into());
        c.settle_look();
        assert_eq!(c.watchface.as_ref().map(|w| (w.0, w.1.as_str())), Some((1169, "Night walk")));
        // something chosen before the speaker came wins
        c.start_show = Some("face:1 Old".into());
        c.keep_shown("face:1 Old");
        c.set_mode(DisplayMode::Idle);
        assert!(c.start_show.is_none() && c.settings.opt_string("live/lastShown").is_none());
    }
}
