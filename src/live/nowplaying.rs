//! Сейчас играет (`nowplaying`, §8.4): cover and track of any MPRIS player.
//!
//! Polls the session bus once a second (async, never on the controller loop). While a track
//! plays, the device gets a whole minute of progress at once ("minute ahead"); a new batch goes
//! out on a new track, pause, seek, or when that minute runs out.
//!
//! The same player is also behind «Vinyl» (`vinyl`), a turning record the speaker repeats, and
//! «Lyrics» (`lyrics`), half a minute ahead.

use super::{LiveMode, LyricsView, ModeCommand, ModeCx, ModeMsg, ModeView, NowPlayingView, lyrics};
use crate::api::Anim;
use crate::canvas::{r, Align, Canvas};
use crate::color::Color;
use crate::fonts::FontSpec;
use crate::frame::Frame;
use std::sync::Arc;
use std::time::{Duration, Instant};

const TIMER_POLL: u64 = 1;
const TIMER_REPOLL: u64 = 2;
/// How long the device waits for a cover that is loading.
const ART_WAIT: Duration = Duration::from_millis(1500);

/// One player's state as read over MPRIS.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct PlayerInfo {
    /// bus name, `org.mpris.MediaPlayer2.<name>`
    pub service: String,
    pub identity: String,
    pub title: String,
    /// `xesam:artist` joined with ", "
    pub artist: String,
    pub album: String,
    /// µs
    pub length: i64,
    /// µs
    pub position: i64,
    /// `Playing` / `Paused` / `Stopped`
    pub status: String,
    pub art_url: String,
}

impl PlayerInfo {
    pub fn playing(&self) -> bool {
        self.status == "Playing"
    }
}

/// Fallback identity: the 4th part of the bus name (`org.mpris.MediaPlayer2.firefox.instance_1`
/// → `firefox`).
pub fn identity_from_service(service: &str) -> String {
    service.split('.').nth(3).unwrap_or("").to_string()
}

// ---------------------------------------------------------------------- pure logic

/// "Does the position move" with hysteresis: some players (Firefox) never update `Position`,
/// and others skip an update now and then.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Moves {
    pub stuck: u32,
    pub moves: bool,
}

impl Moves {
    pub fn update(&mut self, same_position: bool, playing: bool) {
        self.stuck = if same_position { self.stuck + 1 } else { 0 };
        if !playing || self.stuck >= 3 {
            self.moves = false;
        } else if self.stuck == 0 {
            self.moves = true;
        }
    }
}

/// Whether the device needs a new batch of frames.
///
/// * `key_changed`: track, status, cover, … differ from what was sent;
/// * `moving`: the batch sent plays progress;
/// * positions in µs, `elapsed_ms` since the batch was sent, `sent_seconds` frames in it.
pub fn should_send(key_changed: bool, moving: bool, position: i64, sent_position: i64, elapsed_ms: i64, sent_seconds: i64) -> bool {
    if key_changed {
        return true;
    }
    if moving {
        let expected = sent_position + elapsed_ms * 1000;
        (position - expected).abs() > 2_000_000 || elapsed_ms / 1000 >= sent_seconds - 1
    } else {
        position / 1_000_000 != sent_position / 1_000_000 // paused and moved
    }
}

/// Number of one-second frames for the device.
pub fn device_frame_count(moving: bool, length: i64, position: i64) -> usize {
    if !moving {
        return 1;
    }
    let left = if length > 0 { (length - position) / 1_000_000 } else { 0 };
    left.clamp(1, 60) as usize
}

/// `m:ss` of a µs value.
pub fn mmss(us: i64) -> String {
    let s = us.max(0) / 1_000_000;
    format!("{}:{:02}", s / 60, s % 60)
}

/// Local path of a `file://` URL (percent-decoded).
pub fn file_url_path(url: &str) -> Option<std::path::PathBuf> {
    let rest = url.strip_prefix("file://")?;
    let rest = rest.strip_prefix("localhost").unwrap_or(rest);
    if !rest.starts_with('/') {
        return None;
    }
    let b = rest.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' && i + 2 < b.len() {
            let hex = |c: u8| (c as char).to_digit(16);
            if let (Some(h), Some(l)) = (hex(b[i + 1]), hex(b[i + 2])) {
                out.push((h * 16 + l) as u8);
                i += 3;
                continue;
            }
        }
        out.push(b[i]);
        i += 1;
    }
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStringExt;
        Some(std::path::PathBuf::from(std::ffi::OsString::from_vec(out)))
    }
    #[cfg(not(unix))]
    {
        Some(std::path::PathBuf::from(String::from_utf8_lossy(&out).into_owned()))
    }
}

/// Decodes a cover, drops alpha (over black) and caps its size.
fn prepare_art(img: image::DynamicImage) -> image::RgbaImage {
    let img = if img.width() > 1024 || img.height() > 1024 { img.resize(1024, 1024, image::imageops::FilterType::Triangle) } else { img };
    let mut rgba = img.to_rgba8();
    for p in rgba.pixels_mut() {
        let a = p.0[3] as u32;
        if a < 255 {
            p.0 = [(p.0[0] as u32 * a / 255) as u8, (p.0[1] as u32 * a / 255) as u8, (p.0[2] as u32 * a / 255) as u8, 255];
        }
    }
    rgba
}

/// Blurred cover over the whole screen, darkened, plus the cover itself in a rounded square.
pub fn art_layer(art: &image::RgbaImage) -> Canvas {
    let mut layer = blurred(art);
    layer.draw_canvas_rounded(&Canvas::from_image(&square(art, 62)), r(8.0, 8.0, 62.0, 62.0), 5.0);
    layer
}

fn blurred(art: &image::RgbaImage) -> Canvas {
    use image::imageops::{resize, FilterType};
    let mut layer = Canvas::device();
    let (w, h) = (art.width().max(1), art.height().max(1));
    // cheap blur: downscale 16× and smooth upscale
    let small = resize(art, (w / 16).max(2), (h / 16).max(2), FilterType::Triangle);
    let blurred = resize(&small, 160, 128, FilterType::Triangle);
    layer.draw_canvas(&Canvas::from_image(&blurred), 0.0, 0.0, 1.0);
    layer.fill_rect(0.0, 0.0, 160.0, 128.0, Color::rgba(0, 0, 0, 150));
    layer
}

/// The cover, cropped to a square.
fn square(art: &image::RgbaImage, size: u32) -> image::RgbaImage {
    let (w, h) = (art.width().max(1), art.height().max(1));
    let side = w.min(h);
    let square = image::imageops::crop_imm(art, (w - side) / 2, (h - side) / 2, side, side).to_image();
    image::imageops::resize(&square, size, size, image::imageops::FilterType::CatmullRom)
}

/// One turn of a record with the cover as its label, or it standing with the arm away.
fn record(title: &str, artist: &str, art: Option<&image::RgbaImage>, playing: bool) -> Vec<Frame> {
    use std::f32::consts::TAU;
    const LABEL: f32 = 23.0;
    const EDGE: f32 = 50.0;
    let (cx, cy) = (60.0f32, 54.0f32);
    let cover = art.map(|a| square(a, LABEL as u32 * 2));
    let mut back = Canvas::device();
    back.vgradient(0.0, 0.0, 160.0, 128.0, Color::hex(0x6c4428), Color::hex(0x442818));
    for y in [17.0, 46.0, 75.0, 99.0] {
        back.fill_rect(0.0, y, 160.0, 1.0, Color::hex(0x3c2414).with_alpha(120));
    }
    back.fill_circle(cx + 2.0, cy + 3.0, EDGE + 1.0, Color::BLACK.with_alpha(110));
    let font = FontSpec::bold(11.0);
    let line = if artist.is_empty() { title.to_string() } else { format!("{title} · {artist}") };
    back.fill_rect(0.0, 109.0, 160.0, 19.0, Color::BLACK.with_alpha(110));
    back.text(r(5.0, 110.0, 150.0, 17.0), Align::CENTER, &Canvas::elide(&line, font, 150.0), font, Color::WHITE);
    (0..if playing { TURN } else { 1 })
        .map(|k| {
            let turned = TAU * k as f32 / TURN as f32;
            let mut c = Canvas::device();
            c.draw_canvas(&back, 0.0, 0.0, 1.0);
            for y in 0..108 {
                for x in 0..112 {
                    let (dx, dy) = (x as f32 - cx, y as f32 - cy);
                    let (far, angle) = (dx.hypot(dy), dy.atan2(dx));
                    if far > EDGE {
                        continue;
                    }
                    let own = angle - turned;
                    let color = if far < 1.8 {
                        Color::hex(0xc8c8c8)
                    } else if far < LABEL {
                        let at = |v: f32| (v + LABEL).clamp(0.0, LABEL * 2.0 - 1.0) as u32;
                        match &cover {
                            Some(i) => {
                                let p = i.get_pixel(at(far * own.cos()), at(far * own.sin()));
                                Color::rgb(p[0] & 0xf8, p[1] & 0xf8, p[2] & 0xf8)
                            }
                            None if (own.sin() * far).abs() < 3.0 => Color::hex(0xffe0b0),
                            None => Color::ACCENT,
                        }
                    } else {
                        // grooves, with light from the lamp that stays where it is
                        let groove = if far as i32 % 3 == 0 || far > EDGE - 2.0 { 30.0 } else { 18.0 };
                        let shine = (2.0 * (angle - 0.9)).cos().max(0.0).powi(6) * 60.0 + (own.cos() * 3.0).round() * 2.0;
                        let v = (groove + shine).clamp(8.0, 120.0) as u8 & 0xfc;
                        Color::rgb(v, v, v + 4)
                    };
                    c.set_pixel(x, y, color);
                }
            }
            // the arm: on the record, or on its rest
            let (bend, tip) = if playing { ((132.0, 62.0), (97.0, 78.0)) } else { ((138.0, 62.0), (134.0, 96.0)) };
            c.fill_circle(136.0, 18.0, 12.0, Color::hex(0x241810));
            c.polyline(&[(137.0, 8.0), (136.0, 18.0), bend, tip], 3.0, Color::hex(0xd8d8e0));
            c.fill_circle(136.0, 18.0, 6.0, Color::hex(0x9898a8));
            c.fill_round_rect(133.0, 2.0, 8.0, 8.0, 2.0, Color::hex(0x606070));
            c.line(tip.0 + (bend.0 - tip.0) * 0.2, tip.1 + (bend.1 - tip.1) * 0.2, tip.0, tip.1, 6.0, Color::hex(0x303038));
            c.to_frame()
        })
        .collect()
}

// ---------------------------------------------------------------------- the mode

#[derive(Clone, Copy, Debug, Default, PartialEq)]
enum Look {
    #[default]
    Card,
    Vinyl,
    Lyrics,
}

/// A turn of the record: 33⅓ a minute.
const TURN: usize = 30;
const TURN_STEP: u32 = 60;
/// Lyrics go out this many seconds ahead, in steps of half a second.
const WORDS_AHEAD: usize = 30;
/// ms the words are ahead of the player, for the way to the speaker
const LEAD: i64 = 1000;
pub const MAX_LEAD: i64 = 5000;

#[derive(Default)]
struct Words {
    v: LyricsView,
    /// the track they are of
    track: String,
    lines: lyrics::Lines,
    /// why there are none
    note: String,
}

enum NpMsg {
    Words {
        track: String,
        result: Result<Option<lyrics::Lines>, String>,
    },
    #[cfg_attr(not(any(target_os = "linux", windows)), allow(dead_code))]
    Polled {
        #[cfg(target_os = "linux")]
        conn: Option<zbus::Connection>,
        result: Result<Option<PlayerInfo>, String>,
    },
    Art {
        url: String,
        image: Option<image::RgbaImage>,
    },
}

pub struct NowPlaying {
    look: Look,
    /// of the vinyl
    anim: Anim,
    anim_key: String,
    words: Words,
    p: PlayerInfo,
    art: Option<Arc<image::RgbaImage>>,
    /// changes with every loaded picture (0 = none), like `QImage::cacheKey`
    art_key: u64,
    next_art_key: u64,
    art_cache: Option<(u64, Canvas)>,
    /// a cover is loading: the device waits for it (a moment) instead of getting two batches
    art_pending: Option<Instant>,
    moves: Moves,
    // what the device got
    device_key: String,
    device_position: i64,
    device_clock: Option<Instant>,
    device_seconds: i64,
    // polling
    polling: bool,
    poll_again: bool,
    error: Option<String>,
    #[cfg(target_os = "linux")]
    conn: Option<zbus::Connection>,
}

impl Default for NowPlaying {
    fn default() -> Self {
        Self::new()
    }
}

impl NowPlaying {
    pub fn new() -> Self {
        NowPlaying {
            look: Look::Card,
            anim: Anim::default(),
            anim_key: String::new(),
            words: Words::default(),
            p: PlayerInfo::default(),
            art: None,
            art_key: 0,
            next_art_key: 0,
            art_cache: None,
            art_pending: None,
            moves: Moves::default(),
            device_key: String::new(),
            device_position: 0,
            device_clock: None,
            device_seconds: 0,
            polling: false,
            poll_again: false,
            error: None,
            #[cfg(target_os = "linux")]
            conn: None,
        }
    }

    pub fn vinyl() -> Self {
        NowPlaying { look: Look::Vinyl, ..Self::new() }
    }

    pub fn lyrics() -> Self {
        NowPlaying { look: Look::Lyrics, ..Self::new() }
    }

    fn playing(&self) -> bool {
        self.p.playing()
    }

    fn moving(&self) -> bool {
        self.playing() && self.moves.moves
    }

    /// «исполнитель — трек»
    fn track(&self) -> String {
        if self.p.artist.is_empty() { self.p.title.clone() } else { format!("{} — {}", self.p.artist, self.p.title) }
    }

    fn status_text(&self) -> String {
        if let Some(e) = &self.error {
            return e.clone();
        }
        if self.p.service.is_empty() { tr!("nowplaying.no_player").into() } else { format!("{}: {}", self.p.identity, self.track()) }
    }

    fn poll(&mut self, cx: &mut ModeCx) {
        #[cfg(target_os = "linux")]
        {
            if self.polling {
                self.poll_again = true;
                return;
            }
            self.polling = true;
            let conn = self.conn.clone();
            cx.spawn(async move {
                let (conn, result) = mpris::poll(conn).await;
                Box::new(NpMsg::Polled { conn, result }) as ModeMsg
            });
        }
        #[cfg(windows)]
        {
            if self.polling {
                self.poll_again = true;
                return;
            }
            self.polling = true;
            cx.spawn_blocking(|| Box::new(NpMsg::Polled { result: super::smtc::poll() }) as ModeMsg);
        }
        #[cfg(not(any(target_os = "linux", windows)))]
        {
            let _ = (cx, &mut self.polling, &mut self.poll_again);
        }
    }

    /// Applies a poll (`NowPlayingMode::poll` of the reference).
    fn apply(&mut self, cx: &mut ModeCx, chosen: Option<PlayerInfo>) {
        match chosen {
            None => {
                let (length, position) = (self.p.length, self.p.position);
                self.p = PlayerInfo { length, position, ..Default::default() };
                self.art = None;
                self.art_key = 0;
                self.art_pending = None;
            }
            Some(n) => {
                let previous = self.p.position;
                let art_url = std::mem::take(&mut self.p.art_url);
                self.p = PlayerInfo { art_url, ..n.clone() };
                self.moves.update(self.p.position == previous, self.playing());
                if self.p.identity.is_empty() {
                    self.p.identity = identity_from_service(&self.p.service);
                }
                if n.art_url != self.p.art_url {
                    self.load_art(cx, n.art_url);
                }
            }
        }
        self.load_words(cx);
        cx.set_status(self.status_text());
        self.render(cx);
    }

    /// Asks for the words of a new track, if the user agreed.
    fn load_words(&mut self, cx: &mut ModeCx) {
        let track = format!("{}|{}|{}", self.p.artist, self.p.title, self.p.length);
        if self.look != Look::Lyrics || !self.words.v.on || self.p.title.is_empty() || track == self.words.track {
            return;
        }
        self.words.track = track.clone();
        self.words.lines.clear();
        self.words.note = tr!("lyrics.searching").into();
        let (http, p) = (cx.http().clone(), self.p.clone());
        cx.spawn(async move {
            let result = lyrics::fetch(&http, &p).await;
            Box::new(NpMsg::Words { track, result }) as ModeMsg
        });
    }

    fn load_art(&mut self, cx: &mut ModeCx, url: String) {
        self.p.art_url = url.clone();
        self.art = None;
        self.art_key = 0;
        self.art_pending = None;
        if url.is_empty() {
            return;
        }
        #[cfg(windows)]
        if url.starts_with(super::smtc::ART_SCHEME) {
            self.art_pending = Some(Instant::now());
            cx.spawn_blocking(move || {
                let image = super::smtc::thumbnail().and_then(|b| image::load_from_memory(&b).ok()).map(prepare_art);
                Box::new(NpMsg::Art { url, image }) as ModeMsg
            });
            return;
        }
        if let Some(path) = file_url_path(&url) {
            self.art_pending = Some(Instant::now());
            cx.spawn_blocking(move || {
                let image = image::open(&path).ok().map(prepare_art);
                Box::new(NpMsg::Art { url, image }) as ModeMsg
            });
        } else if url.starts_with("http://") || url.starts_with("https://") {
            self.art_pending = Some(Instant::now());
            let http = cx.http().clone();
            cx.spawn(async move {
                let bytes = async {
                    let resp = http.get(&url).timeout(Duration::from_secs(15)).send().await.ok()?;
                    resp.error_for_status().ok()?.bytes().await.ok()
                }
                .await;
                let image = match bytes {
                    Some(b) => tokio::task::spawn_blocking(move || image::load_from_memory(&b).ok().map(prepare_art))
                        .await
                        .ok()
                        .flatten(),
                    None => None,
                };
                Box::new(NpMsg::Art { url, image }) as ModeMsg
            });
        }
    }

    /// The words at a position (µs).
    fn words_at(&mut self, position: i64) -> Frame {
        if self.p.title.is_empty() {
            return self.render_at(position);
        }
        let mut c = Canvas::device();
        c.vgradient(0.0, 0.0, 160.0, 128.0, Color::hex(0x2a1848), Color::hex(0x0c1830));
        if let Some(art) = &self.art {
            if self.art_cache.as_ref().is_none_or(|(k, _)| *k != self.art_key) {
                self.art_cache = Some((self.art_key, blurred(art)));
            }
            if let Some((_, back)) = &self.art_cache {
                c.draw_canvas(back, 0.0, 0.0, 1.0);
            }
            c.fill_rect(0.0, 0.0, 160.0, 128.0, Color::rgba(0, 0, 0, 60));
        }
        let (small, pale) = (FontSpec::sans(10.0), Color::rgb(190, 190, 210));
        c.text(r(5.0, 4.0, 150.0, 14.0), Align::CENTER, &Canvas::elide(&self.track(), small, 150.0), small, pale);
        let (now, next) = lyrics::at(&self.words.lines, position);
        let note = if !self.words.v.on { tr!("lyrics.off") } else { self.words.note.as_str() };
        let now = if self.words.lines.is_empty() { note } else if now.is_empty() { "♪" } else { now };
        // as large as fits
        let sizes = if self.words.lines.is_empty() { [12.0, 11.0, 10.0] } else { [18.0, 15.0, 12.0] };
        let fits = |px: &f32| Canvas::wrap(now, FontSpec::bold(*px), 150.0, 9).len() as f32 * FontSpec::bold(*px).height() <= 72.0;
        let px = sizes.into_iter().find(fits).unwrap_or(sizes[2]);
        c.text_wrapped(r(5.0, 20.0, 150.0, 74.0), Align::CENTER, now, FontSpec::bold(px), Color::WHITE, (72.0 / FontSpec::bold(px).height()) as usize, 0.0);
        c.text(r(5.0, 98.0, 150.0, 14.0), Align::CENTER, &Canvas::elide(next, small, 150.0), small, pale);
        if self.p.length > 0 {
            c.bar(8.0, 118.0, 144.0, 3.0, (position as f64 / self.p.length as f64).min(1.0) as f32, Color::ACCENT, Some(Color::rgb(70, 70, 90)));
        }
        c.to_frame()
    }

    /// Draws the record again if it is another one.
    fn turn(&mut self) {
        let key = format!("{}|{}|{}|{}", self.p.title, self.p.artist, self.art_key, self.playing());
        if key == self.anim_key && !self.anim.frames.is_empty() {
            return;
        }
        self.anim_key = key;
        let frames = if self.p.title.is_empty() { vec![self.render_at(0)] } else { record(&self.p.title, &self.p.artist, self.art.as_deref(), self.playing()) };
        self.anim = Anim { frames: Arc::new(frames), speed: TURN_STEP, revision: self.anim.revision + 1 };
    }

    /// The frame for a track position (µs).
    pub fn render_at(&mut self, position: i64) -> Frame {
        let mut c = Canvas::device();
        c.fill(Color::rgb(14, 12, 22));
        let p = &self.p;

        if p.service.is_empty() || p.title.is_empty() {
            let grey = Color::rgb(60, 60, 80);
            c.fill_ellipse(70.0 - 9.0, 58.0 - 7.0, 18.0, 14.0, grey);
            c.fill_rect(77.0, 30.0, 3.0, 28.0, grey);
            c.text(r(0.0, 76.0, 160.0, 20.0), Align::CENTER, tr!("nowplaying.nothing_playing"), FontSpec::bold(12.0), Color::rgb(170, 170, 190));
            return c.to_frame();
        }

        if let Some(art) = &self.art {
            if self.art_cache.as_ref().is_none_or(|(k, _)| *k != self.art_key) {
                self.art_cache = Some((self.art_key, art_layer(art)));
            }
            if let Some((_, layer)) = &self.art_cache {
                c.draw_canvas(layer, 0.0, 0.0, 1.0);
            }
        } else {
            c.fill_round_rect(8.0, 8.0, 62.0, 62.0, 5.0, Color::rgb(50, 40, 80));
            c.fill_ellipse(36.0 - 8.0, 48.0 - 6.0, 16.0, 12.0, Color::ACCENT);
            c.fill_rect(42.0, 20.0, 3.0, 28.0, Color::ACCENT);
        }

        // title may wrap to two lines
        let tf = FontSpec::bold(12.0);
        let title = Canvas::elide(&p.title, tf, 150.0);
        c.text_wrapped(r(76.0, 8.0, 80.0, 34.0), Align::TOP_LEFT, &title, tf, Color::WHITE, 2, 0.0);
        let af = FontSpec::sans(10.0);
        c.text(r(76.0, 42.0, 80.0, 14.0), Align::LEFT, &Canvas::elide(&p.artist, af, 80.0), af, Color::rgb(205, 205, 220));
        let pf = FontSpec::sans(9.0);
        c.text(r(76.0, 56.0, 80.0, 12.0), Align::LEFT, &Canvas::elide(&p.identity, pf, 80.0), pf, Color::rgb(140, 220, 150));

        let pos = if p.length > 0 { position.min(p.length) } else { position };
        let frac = if p.length > 0 { pos as f64 / p.length as f64 } else { 0.0 };
        c.bar(8.0, 84.0, 144.0, 4.0, frac as f32, Color::ACCENT, Some(Color::rgb(70, 70, 90)));
        let tc = Color::rgb(200, 200, 210);
        c.text(r(8.0, 90.0, 50.0, 12.0), Align::LEFT, &mmss(pos), pf, tc);
        if p.length > 0 {
            c.text(r(102.0, 90.0, 50.0, 12.0), Align::RIGHT, &mmss(p.length), pf, tc);
        }

        // transport icons: triangles with their tip at (x, y)
        let tri = |c: &mut Canvas, x: f32, y: f32, right: bool| {
            let d = if right { -8.0 } else { 8.0 };
            c.fill_polygon(&[(x, y), (x + d, y - 5.0), (x + d, y + 5.0)], Color::WHITE);
        };
        tri(&mut c, 42.0, 112.0, false);
        tri(&mut c, 50.0, 112.0, false);
        if p.playing() {
            c.fill_rect(74.0, 106.0, 4.0, 12.0, Color::WHITE);
            c.fill_rect(82.0, 106.0, 4.0, 12.0, Color::WHITE);
        } else {
            c.fill_polygon(&[(75.0, 105.0), (87.0, 112.0), (75.0, 119.0)], Color::WHITE);
        }
        tri(&mut c, 110.0, 112.0, true);
        tri(&mut c, 118.0, 112.0, true);
        c.to_frame()
    }

    fn device_key_now(&self) -> String {
        let p = &self.p;
        format!(
            "{}|{}|{}|{}|{}|{}|{}|{}|{}|{}",
            self.words.v.lead,
            if self.words.lines.is_empty() { &self.words.note } else { "+" },
            p.service,
            p.title,
            p.artist,
            p.identity,
            p.status,
            self.art_key,
            p.length,
            self.look != Look::Vinyl && self.moving()
        )
    }

    /// Sets the state directly (snapshots, tests, examples).
    pub fn set_state(&mut self, info: PlayerInfo, art: Option<image::RgbaImage>, moves: bool) {
        self.p = info;
        self.moves = Moves { stuck: 0, moves };
        self.art = art.map(|a| Arc::new(prepare_art(image::DynamicImage::ImageRgba8(a))));
        self.next_art_key += 1;
        self.art_key = if self.art.is_some() { self.next_art_key } else { 0 };
    }

    /// Frames the device would get (`device_frames` without a running mode).
    pub fn frames_ahead(&mut self) -> Vec<Frame> {
        if self.look == Look::Vinyl {
            self.turn();
            return self.anim.frames.to_vec();
        }
        let mut count = device_frame_count(self.moving(), self.p.length, self.p.position);
        if self.look == Look::Lyrics {
            count = count.min(WORDS_AHEAD);
        }
        self.device_position = self.p.position;
        self.device_clock = Some(Instant::now());
        self.device_seconds = count as i64;
        let pos = self.p.position;
        if self.look == Look::Lyrics && self.moving() {
            let first = pos + self.words.v.lead as i64 * 1000;
            return (0..count as i64 * 2).map(|i| self.words_at(first + i * 500_000)).collect();
        }
        if self.look == Look::Lyrics {
            return vec![self.words_at(pos)];
        }
        (0..count).map(|i| self.render_at(pos + i as i64 * 1_000_000)).collect()
    }
}

impl LiveMode for NowPlaying {
    fn id(&self) -> &'static str {
        match self.look {
            Look::Card => "nowplaying",
            Look::Vinyl => "vinyl",
            Look::Lyrics => "lyrics",
        }
    }
    fn title(&self) -> &'static str {
        match self.look {
            Look::Card => tr!("nowplaying.title"),
            Look::Vinyl => tr!("vinyl.title"),
            Look::Lyrics => tr!("lyrics.title"),
        }
    }
    fn subtitle(&self) -> &'static str {
        match self.look {
            Look::Card => tr!("nowplaying.subtitle"),
            Look::Vinyl => tr!("vinyl.subtitle"),
            Look::Lyrics => tr!("lyrics.subtitle"),
        }
    }
    fn icon(&self) -> &'static str {
        match self.look {
            Look::Card => "music",
            Look::Vinyl => "disc",
            Look::Lyrics => "text",
        }
    }
    fn owns_device_signal(&self) -> bool {
        true
    }

    fn start(&mut self, cx: &mut ModeCx) {
        self.polling = false;
        self.poll_again = false;
        self.device_key.clear();
        self.words.v = LyricsView { on: cx.settings.bool("lyrics/on", false), lead: cx.settings.int_in("lyrics/lead", LEAD, 0, MAX_LEAD) as u32 };
        if self.words.lines.is_empty() {
            self.words.track.clear(); // a search cut short, or one more try
        }
        if self.art.is_none() {
            // a load cut short by the last stop: load it again with the next poll
            self.p.art_url.clear();
            self.art_pending = None;
        }
        #[cfg(any(target_os = "linux", windows))]
        {
            self.poll(cx);
            cx.timer(Duration::from_secs(1), TIMER_POLL);
        }
        #[cfg(not(any(target_os = "linux", windows)))]
        {
            self.error = Some(tr!("nowplaying.err.unsupported").into());
            cx.set_status(self.status_text());
        }
    }

    fn stop(&mut self, _cx: &mut ModeCx) {
        self.polling = false;
        self.poll_again = false;
    }

    fn rest(&mut self) {
        self.anim.clear();
    }

    fn render(&mut self, cx: &mut ModeCx) {
        let frame = match self.look {
            Look::Card => self.render_at(self.p.position),
            Look::Lyrics => self.words_at(self.p.position),
            Look::Vinyl => {
                self.turn();
                self.anim.frames[0].clone()
            }
        };
        cx.publish(frame);
        if self.art_pending.is_some_and(|t| t.elapsed() < ART_WAIT) {
            return; // the cover comes in a moment: one batch instead of two
        }
        let key = self.device_key_now();
        let elapsed_ms = self.device_clock.map(|t| t.elapsed().as_millis() as i64).unwrap_or(0);
        if self.look == Look::Vinyl && key == self.device_key {
            return; // the speaker turns it by itself
        }
        if should_send(
            key != self.device_key,
            self.moving(),
            self.p.position,
            self.device_position,
            elapsed_ms,
            self.device_seconds,
        ) {
            self.device_key = key;
            // also guards against a burst of resends before device_frames() runs
            self.device_position = self.p.position;
            self.device_clock = Some(Instant::now());
            cx.device_frames_changed();
        }
    }

    fn on_timer(&mut self, cx: &mut ModeCx, token: u64) {
        match token {
            TIMER_POLL => {
                self.poll(cx);
                cx.timer(Duration::from_secs(1), TIMER_POLL);
            }
            TIMER_REPOLL => self.poll(cx),
            _ => {}
        }
    }

    fn on_message(&mut self, cx: &mut ModeCx, msg: ModeMsg) {
        let Ok(msg) = msg.downcast::<NpMsg>() else { return };
        match *msg {
            NpMsg::Words { track, result } => {
                if track != self.words.track {
                    return; // of the track before
                }
                (self.words.lines, self.words.note) = match result {
                    Ok(Some(lines)) => (lines, String::new()),
                    Ok(None) => (Vec::new(), tr!("lyrics.none").into()),
                    Err(e) => (Vec::new(), tr!("lyrics.failed", error = e)),
                };
                self.render(cx);
            }
            #[allow(unused_variables)]
            NpMsg::Polled {
                #[cfg(target_os = "linux")]
                conn,
                result,
            } => {
                #[cfg(target_os = "linux")]
                if conn.is_some() {
                    self.conn = conn;
                }
                self.polling = false;
                match result {
                    Ok(chosen) => {
                        self.error = None;
                        self.apply(cx, chosen);
                    }
                    Err(e) => {
                        if self.error.as_ref() != Some(&e) {
                            cx.log(format!("nowplaying: {e}"));
                        }
                        self.error = Some(e);
                        self.apply(cx, None);
                    }
                }
                if std::mem::take(&mut self.poll_again) {
                    self.poll(cx);
                }
            }
            NpMsg::Art { url, image } => {
                if url == self.p.art_url {
                    self.art_pending = None;
                    if let Some(img) = image {
                        self.art = Some(Arc::new(img));
                        self.next_art_key += 1;
                        self.art_key = self.next_art_key;
                    }
                    self.render(cx);
                }
            }
        }
    }

    fn device_frames(&mut self, _cx: &mut ModeCx) -> Option<(Vec<Frame>, u32)> {
        let frames = self.frames_ahead();
        let step = match self.look {
            Look::Vinyl => TURN_STEP,
            Look::Lyrics if self.moving() => 500,
            _ => 1000,
        };
        Some((frames, step))
    }

    fn command(&mut self, cx: &mut ModeCx, cmd: ModeCommand) {
        let method = match cmd {
            ModeCommand::PlayPause => "PlayPause",
            ModeCommand::Next => "Next",
            ModeCommand::Previous => "Previous",
            ModeCommand::Lyrics(v) => {
                cx.settings.set_bool("lyrics/on", v.on);
                cx.settings.set_int("lyrics/lead", v.lead as i64);
                if v.on != self.words.v.on {
                    self.words = Words::default();
                }
                self.words.v = v;
                self.load_words(cx);
                return self.render(cx);
            }
            _ => return,
        };
        if self.p.service.is_empty() {
            return;
        }
        #[cfg(target_os = "linux")]
        if let Some(conn) = self.conn.clone() {
            let service = self.p.service.clone();
            cx.spawn(async move {
                mpris::control(&conn, &service, method).await;
                Box::new(()) as ModeMsg
            });
            cx.timer(Duration::from_millis(300), TIMER_REPOLL);
        }
        #[cfg(windows)]
        {
            cx.spawn_blocking(move || {
                super::smtc::control(method);
                Box::new(()) as ModeMsg
            });
            cx.timer(Duration::from_millis(300), TIMER_REPOLL);
        }
        #[cfg(not(any(target_os = "linux", windows)))]
        let _ = (cx, method);
    }

    fn view(&self) -> ModeView {
        ModeView::NowPlaying(NowPlayingView {
            available: !self.p.service.is_empty(),
            player: self.p.identity.clone(),
            artist: self.p.artist.clone(),
            title: self.p.title.clone(),
            playing: self.playing(),
            anim: self.anim.clone(),
            lyrics: (self.look == Look::Lyrics).then(|| self.words.v.clone()),
        })
    }
}

// ---------------------------------------------------------------------- MPRIS over D-Bus

#[cfg(target_os = "linux")]
pub mod mpris {
    //! The few MPRIS calls the mode needs, on the session bus.

    use super::PlayerInfo;
    use std::collections::HashMap;
    use std::time::Duration;
    use zbus::zvariant::{OwnedValue, Value};

    pub const PATH: &str = "/org/mpris/MediaPlayer2";
    pub const PREFIX: &str = "org.mpris.MediaPlayer2.";
    const ROOT_IFACE: &str = "org.mpris.MediaPlayer2";
    const PLAYER_IFACE: &str = "org.mpris.MediaPlayer2.Player";

    fn v_str(v: &Value) -> String {
        match v {
            Value::Str(s) => s.to_string(),
            Value::ObjectPath(p) => p.to_string(),
            Value::Value(b) => v_str(b),
            _ => String::new(),
        }
    }

    fn v_i64(v: &Value) -> i64 {
        match v {
            Value::I64(x) => *x,
            Value::U64(x) => *x as i64,
            Value::I32(x) => *x as i64,
            Value::U32(x) => *x as i64,
            Value::I16(x) => *x as i64,
            Value::U16(x) => *x as i64,
            Value::U8(x) => *x as i64,
            Value::F64(x) => *x as i64,
            Value::Value(b) => v_i64(b),
            _ => 0,
        }
    }

    fn v_strs(v: &Value) -> Vec<String> {
        match v {
            Value::Array(a) => a.inner().iter().map(v_str).filter(|s| !s.is_empty()).collect(),
            Value::Str(s) => vec![s.to_string()],
            Value::Value(b) => v_strs(b),
            _ => Vec::new(),
        }
    }

    fn v_dict<'a>(v: &'a Value<'a>) -> Vec<(String, &'a Value<'a>)> {
        match v {
            Value::Dict(d) => d.iter().map(|(k, v)| (v_str(k), v)).collect(),
            Value::Value(b) => v_dict(b),
            _ => Vec::new(),
        }
    }

    /// `Properties.GetAll(iface)` with a 500 ms timeout; empty on any failure.
    pub async fn get_all(conn: &zbus::Connection, service: &str, iface: &str) -> HashMap<String, OwnedValue> {
        let body = (iface,);
        let call = conn.call_method(Some(service), PATH, Some("org.freedesktop.DBus.Properties"), "GetAll", &body);
        match tokio::time::timeout(Duration::from_millis(500), call).await {
            Ok(Ok(reply)) => reply.body().deserialize::<HashMap<String, OwnedValue>>().unwrap_or_default(),
            _ => HashMap::new(),
        }
    }

    /// Player state from the `org.mpris.MediaPlayer2.Player` properties (no identity yet).
    pub fn parse_player(service: &str, props: &HashMap<String, OwnedValue>) -> PlayerInfo {
        let mut p = PlayerInfo { service: service.to_string(), ..Default::default() };
        if let Some(meta) = props.get("Metadata") {
            for (k, v) in v_dict(meta) {
                match k.as_str() {
                    "xesam:title" => p.title = v_str(v),
                    "xesam:artist" => p.artist = v_strs(v).join(", "),
                    "xesam:album" => p.album = v_str(v),
                    "mpris:length" => p.length = v_i64(v),
                    "mpris:artUrl" => p.art_url = v_str(v),
                    _ => {}
                }
            }
        }
        if let Some(s) = props.get("PlaybackStatus") {
            p.status = v_str(s);
        }
        if let Some(pos) = props.get("Position") {
            p.position = v_i64(pos);
        }
        p
    }

    pub async fn session() -> Result<zbus::Connection, String> {
        zbus::Connection::session().await.map_err(|e| tr!("nowplaying.err.no_session_bus", error = e))
    }

    /// Every MPRIS player on the bus with its state (`None`: it did not answer), in bus order.
    pub async fn players(conn: &zbus::Connection) -> Result<Vec<(String, Option<PlayerInfo>)>, String> {
        let call = conn.call_method(Some("org.freedesktop.DBus"), "/org/freedesktop/DBus", Some("org.freedesktop.DBus"), "ListNames", &());
        let reply = tokio::time::timeout(Duration::from_secs(2), call)
            .await
            .map_err(|_| tr!("nowplaying.err.dbus_timeout").to_string())?
            .map_err(|e| format!("D-Bus: {e}"))?;
        let names: Vec<String> = reply.body().deserialize().map_err(|e| format!("D-Bus: {e}"))?;
        let names: Vec<String> = names.into_iter().filter(|n| n.starts_with(PREFIX)).collect();
        let all = futures_util::future::join_all(names.iter().map(|n| get_all(conn, n, PLAYER_IFACE))).await;
        Ok(names
            .into_iter()
            .zip(all)
            .map(|(n, props)| {
                let info = if props.is_empty() { None } else { Some(parse_player(&n, &props)) };
                (n, info)
            })
            .collect())
    }

    /// `Identity` of the player (fallback: the 4th part of the bus name).
    pub async fn identity(conn: &zbus::Connection, service: &str) -> String {
        let props = get_all(conn, service, ROOT_IFACE).await;
        let id = props.get("Identity").map(|v| v_str(v)).unwrap_or_default();
        if id.is_empty() { super::identity_from_service(service) } else { id }
    }

    /// The player to show: the first one playing, otherwise the first with data.
    pub fn choose(players: Vec<(String, Option<PlayerInfo>)>) -> Option<PlayerInfo> {
        let with_data: Vec<PlayerInfo> = players.into_iter().filter_map(|(_, p)| p).collect();
        let playing = with_data.iter().position(|p| p.playing());
        with_data.into_iter().nth(playing.unwrap_or(0))
    }

    /// One poll; hands the connection back so it is reused.
    pub async fn poll(conn: Option<zbus::Connection>) -> (Option<zbus::Connection>, Result<Option<PlayerInfo>, String>) {
        let conn = match conn {
            Some(c) => c,
            None => match session().await {
                Ok(c) => c,
                Err(e) => return (None, Err(e)),
            },
        };
        let result = match players(&conn).await {
            Err(e) => Err(e),
            Ok(list) => match choose(list) {
                None => Ok(None),
                Some(mut p) => {
                    p.identity = identity(&conn, &p.service).await;
                    Ok(Some(p))
                }
            },
        };
        (Some(conn), result)
    }

    /// `PlayPause` / `Next` / `Previous` without waiting for an answer.
    pub async fn control(conn: &zbus::Connection, service: &str, method: &str) {
        let msg = zbus::Message::method_call(PATH, method)
            .and_then(|b| b.destination(service))
            .and_then(|b| b.interface(PLAYER_IFACE))
            .and_then(|b| b.with_flags(zbus::message::Flags::NoReplyExpected))
            .and_then(|b| b.build(&()));
        if let Ok(msg) = msg {
            let _ = conn.send(&msg).await;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn moves_hysteresis() {
        let mut m = Moves::default();
        m.update(false, true);
        assert!(m.moves);
        // a skipped update or two keeps it moving
        m.update(true, true);
        m.update(true, true);
        assert!(m.moves);
        // the third unchanged poll in a row: stuck
        m.update(true, true);
        assert!(!m.moves);
        m.update(true, true);
        assert!(!m.moves);
        // moving again at once
        m.update(false, true);
        assert!(m.moves);
        // not playing: never moves
        m.update(false, false);
        assert!(!m.moves);
        // after a pause, one unchanged poll does not switch it back on
        m.update(true, true);
        assert!(!m.moves);
        m.update(false, true);
        assert!(m.moves);
    }

    #[test]
    fn send_decision() {
        let s = 1_000_000;
        // key change always sends
        assert!(should_send(true, false, 0, 0, 0, 1));
        // moving: on schedule, nothing to send
        assert!(!should_send(false, true, 10 * s + 5 * s, 10 * s, 5000, 60));
        // moving: seek by more than 2 s
        assert!(should_send(false, true, 10 * s + 8 * s, 10 * s, 5000, 60));
        assert!(should_send(false, true, 10 * s, 10 * s, 5000, 60)); // backwards / stuck by 5 s
        assert!(!should_send(false, true, 10 * s + 3 * s, 10 * s, 5000, 60)); // 2 s off: tolerated
        // moving: the last second of the sent minute
        assert!(!should_send(false, true, 10 * s + 58 * s, 10 * s, 58_000, 60));
        assert!(should_send(false, true, 10 * s + 59 * s, 10 * s, 59_000, 60));
        // a short batch (track end): its last second
        assert!(should_send(false, true, 10 * s + 4 * s, 10 * s, 4000, 5));
        // standing: when the second of the position changes
        assert!(!should_send(false, false, 10 * s + 900_000, 10 * s, 30_000, 1));
        assert!(should_send(false, false, 11 * s, 10 * s, 30_000, 1));
    }

    #[test]
    fn frame_counts() {
        let s = 1_000_000;
        assert_eq!(device_frame_count(false, 200 * s, 10 * s), 1);
        assert_eq!(device_frame_count(true, 200 * s, 10 * s), 60);
        assert_eq!(device_frame_count(true, 200 * s, 190 * s), 10);
        assert_eq!(device_frame_count(true, 200 * s, 200 * s), 1);
        assert_eq!(device_frame_count(true, 0, 10 * s), 1); // unknown length
        assert_eq!(device_frame_count(true, 200 * s, 199 * s + 500_000), 1);

        let mut np = NowPlaying::new();
        let info = PlayerInfo {
            service: "org.mpris.MediaPlayer2.test".into(),
            identity: "Test".into(),
            title: "Song".into(),
            artist: "Artist".into(),
            length: 200 * s,
            position: 185 * s,
            status: "Playing".into(),
            ..Default::default()
        };
        np.set_state(info.clone(), None, true);
        let frames = np.frames_ahead();
        assert_eq!(frames.len(), 15);
        assert_ne!(frames[0], frames[1]); // the clock moves
        np.set_state(PlayerInfo { status: "Paused".into(), ..info }, None, true);
        assert_eq!(np.frames_ahead().len(), 1);
    }

    #[test]
    fn helpers() {
        assert_eq!(mmss(0), "0:00");
        assert_eq!(mmss(61_500_000), "1:01");
        assert_eq!(mmss(-5), "0:00");
        assert_eq!(identity_from_service("org.mpris.MediaPlayer2.firefox.instance_1_23"), "firefox");
        assert_eq!(identity_from_service("org.mpris.MediaPlayer2.vlc"), "vlc");
        assert_eq!(
            file_url_path("file:///home/u/Music/A%20B/cover%2Ejpg"),
            Some(std::path::PathBuf::from("/home/u/Music/A B/cover.jpg"))
        );
        assert_eq!(file_url_path("file:///x/100%"), Some(std::path::PathBuf::from("/x/100%")));
        assert_eq!(file_url_path("https://x/y.jpg"), None);
    }

    fn song() -> PlayerInfo {
        PlayerInfo { service: "x".into(), title: "A song of the sea".into(), artist: "Somebody".into(), length: 200_000_000, position: 50_000_000, status: "Playing".into(), ..Default::default() }
    }

    fn cover() -> image::RgbaImage {
        image::RgbaImage::from_fn(200, 200, |x, y| image::Rgba([(x * 7 % 256) as u8, (y * 5 % 256) as u8, ((x * y) % 256) as u8, 255]))
    }

    #[test]
    fn a_record_and_its_words() {
        let mut v = NowPlaying::vinyl();
        v.set_state(song(), Some(cover()), true);
        let f = v.frames_ahead();
        assert_eq!(crate::protocol::encode_media(&f, TURN_STEP, 9, crate::protocol::ColorDepth::Full).frames, TURN);
        v.set_state(PlayerInfo { status: "Paused".into(), ..song() }, None, true);
        assert_eq!(v.frames_ahead().len(), 1);

        let mut l = NowPlaying::lyrics();
        l.set_state(song(), None, true);
        l.words = Words { v: LyricsView { on: true, lead: 1000 }, lines: lyrics::parse("[00:52.00]first\n[00:55.00]second"), ..Default::default() };
        let f = l.frames_ahead();
        assert_eq!(f.len(), WORDS_AHEAD * 2);
        // from 51 s on, half a second each; the bar at the bottom moves, the words do not
        let words = |i: usize| f[i].rgb()[20 * 480..112 * 480].to_vec();
        assert!(words(0) == words(1) && words(1) != words(2) && words(2) == words(7) && words(7) != words(8));
    }

    /// `MINITOO_OUT=<folder> cargo test pictures_of -- --ignored`
    #[test]
    #[ignore]
    fn pictures_of_the_music() {
        let dir = std::path::PathBuf::from(std::env::var("MINITOO_OUT").unwrap());
        let mut v = NowPlaying::vinyl();
        for (name, art, status) in [("cover", Some(cover()), "Playing"), ("plain", None, "Playing"), ("paused", None, "Paused")] {
            v.set_state(PlayerInfo { status: status.into(), ..song() }, art, true);
            let f = v.frames_ahead();
            f[f.len() / 7].to_image().save(dir.join(format!("vinyl_{name}.png"))).unwrap();
        }
        let mut l = NowPlaying::lyrics();
        l.set_state(song(), Some(cover()), true);
        l.words_at(0).to_image().save(dir.join("lyrics_off.png")).unwrap();
        l.words = Words { v: LyricsView { on: true, lead: 1000 }, lines: lyrics::parse("[00:01.00]The waves come in and the lights go out\n[00:55.00]And nobody knows the way"), ..Default::default() };
        l.words_at(2_000_000).to_image().save(dir.join("lyrics.png")).unwrap();
    }

    #[test]
    fn draws_frames() {
        let mut np = NowPlaying::new();
        let empty = np.render_at(0);
        assert_eq!(empty.pixel(0, 0), [14, 12, 22]);
        let art = image::RgbaImage::from_fn(300, 200, |x, _| image::Rgba([(x % 256) as u8, 40, 200, 255]));
        np.set_state(
            PlayerInfo {
                service: "org.mpris.MediaPlayer2.test".into(),
                identity: "Test".into(),
                title: "A rather long song title that wraps".into(),
                artist: "Artist".into(),
                length: 200_000_000,
                position: 50_000_000,
                status: "Playing".into(),
                ..Default::default()
            },
            Some(art),
            true,
        );
        let f = np.render_at(50_000_000);
        assert_ne!(f, empty);
        // pause bars are white, the progress bar starts with the accent
        assert_eq!(f.pixel(75, 110), [255, 255, 255]);
        assert_eq!(f.pixel(10, 85), [0xd9, 0x77, 0x57]);
    }
}
