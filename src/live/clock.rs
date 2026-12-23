//! «Часы и погода» (`clock`, §8.2): three faces («Небо», «Неон», «Пиксели»), Open-Meteo weather and
//! city search, and "a minute ahead" device frames.

use super::{shortest_period, City, ClockView, LiveMode, ModeCommand, ModeCx, ModeMsg, ModeView};
use crate::canvas::{r, Align, Canvas, LineCap, LineJoin, R};
use crate::color::Color;
use crate::fonts::FontSpec;
use crate::frame::{Frame, HEIGHT, WIDTH};
use crate::i18n::tr;
use crate::settings::Settings;
use crate::ownface::{Place, WEATHER as WEATHER_PART};
use crate::protocol::{clock_field as field, ClockPicture, ClockTemperature, SpeakerClock, DEGREES};
use chrono::{DateTime, Duration as ChronoDuration, Local, NaiveDate, NaiveDateTime, Timelike};
use std::time::Duration;
use tiny_skia::PathBuilder;

const TICK: u64 = 1;
const WEATHER: u64 = 2;
/// search debounce timers: `SEARCH_BASE + serial`
const SEARCH_BASE: u64 = 1 << 32;
pub(super) const WEATHER_EVERY: Duration = Duration::from_secs(15 * 60);
const SEARCH_URL: &str = "https://geocoding-api.open-meteo.com/v1/search";
const FORECAST_URL: &str = "https://api.open-meteo.com/v1/forecast";

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Weather {
    pub temp: f64,
    pub code: i64,
    pub is_day: bool,
    pub tmax: f64,
    pub tmin: f64,
}

enum Msg {
    Search { serial: u64, result: Result<Vec<City>, String> },
    Weather { serial: u64, result: Result<Weather, String> },
}

pub struct Clock {
    loaded: bool,
    style: i64,
    /// the speaker runs the clock by itself; it knows no weather
    native: bool,
    city: Option<City>,
    weather: Option<Weather>,
    results: Vec<City>,
    searching: bool,
    search_error: Option<String>,
    search_serial: u64,
    pending_query: String,
    weather_serial: u64,
    device_key: String,
}

impl Default for Clock {
    fn default() -> Self {
        Self::new()
    }
}

impl Clock {
    pub fn new() -> Self {
        Clock {
            loaded: false,
            style: 1,
            native: false,
            city: None,
            weather: None,
            results: Vec::new(),
            searching: false,
            search_error: None,
            search_serial: 0,
            pending_query: String::new(),
            weather_serial: 0,
            device_key: String::new(),
        }
    }

    fn ensure_loaded(&mut self, cx: &ModeCx) {
        if self.loaded {
            return;
        }
        self.loaded = true;
        let s = &*cx.settings;
        self.style = s.int("clock/style", 1).clamp(0, 2);
        self.native = s.bool("clock/native", true);
        self.city = saved_city(s);
    }

    /// Face style (0 «Небо», 1 «Неон», 2 «Пиксели»), for offscreen rendering.
    pub fn set_style(&mut self, style: i64) {
        self.loaded = true;
        self.style = style.clamp(0, 2);
    }

    /// Current weather (for offscreen rendering and tests).
    pub fn set_weather(&mut self, w: Option<Weather>) {
        self.weather = w;
    }

    /// The face at a given local time.
    pub fn frame_at(&self, now: NaiveDateTime) -> Frame {
        match self.style {
            1 => self.render_neon(now),
            2 => self.render_pixel(now),
            _ => self.render_sky(now),
        }
    }

    fn device_key(&self, now: NaiveDateTime) -> String {
        let w = self.weather.unwrap_or(Weather { temp: 0.0, code: 0, is_day: true, tmax: 0.0, tmin: 0.0 });
        format!(
            "{} {} {} {} {} {} {} {}",
            now.format("%Y%m%d%H%M"),
            self.style,
            self.weather.is_some() as u8,
            qround(w.temp),
            qround(w.tmin),
            qround(w.tmax),
            w.code,
            w.is_day as u8
        )
    }

    /// Once the speaker has our clock it runs by itself: only a new look matters, and the time once
    /// a day or when the time zone changes.
    fn native_key(&self, now: &DateTime<Local>) -> String {
        format!("own {} {} {} {}", now.format("%Y%m%d%z"), self.style, crate::i18n::twelve_hours(), crate::i18n::current().code)
    }

    fn schedule_tick(&self, cx: &mut ModeCx) {
        let ms = cx.now().timestamp_subsec_millis().min(999) as u64;
        cx.timer(Duration::from_millis(1000 - ms + 5), TICK);
    }

    fn fetch_weather(&mut self, cx: &mut ModeCx) {
        if self.native {
            cx.set_status("");
            return;
        }
        let Some(city) = self.city.clone() else {
            cx.set_status(tr!("clock.status.no_city"));
            return;
        };
        self.weather_serial += 1;
        let serial = self.weather_serial;
        let http = cx.http().clone();
        cx.spawn(async move {
            let result = fetch_forecast(&http, city.lat, city.lon).await;
            Box::new(Msg::Weather { serial, result }) as ModeMsg
        });
    }

    fn apply_city(&mut self, cx: &mut ModeCx, city: Option<City>, running: bool) {
        match &city {
            Some(c) => {
                cx.settings.set_string("clock/city", &c.name);
                cx.settings.set_string("clock/region", &c.region);
                cx.settings.set_float("clock/lat", c.lat);
                cx.settings.set_float("clock/lon", c.lon);
            }
            None => {
                cx.settings.set_string("clock/city", "");
                cx.settings.set_string("clock/region", "");
                cx.settings.set_float("clock/lat", 0.0);
                cx.settings.set_float("clock/lon", 0.0);
            }
        }
        self.city = city.filter(|c| !c.name.is_empty());
        self.weather = None;
        self.weather_serial += 1; // a forecast of the previous city is stale now
        if running {
            self.fetch_weather(cx);
        } else if self.city.is_none() {
            cx.set_status(tr!("clock.status.no_city"));
        }
        self.render(cx);
    }

    fn search(&mut self, cx: &mut ModeCx, query: &str) {
        let q = query.trim().to_string();
        self.search_serial += 1;
        self.search_error = None;
        if q.chars().count() < 2 {
            self.results.clear();
            self.searching = false;
            self.pending_query.clear();
            return;
        }
        self.searching = true;
        self.pending_query = q;
        cx.timer(Duration::from_millis(300), SEARCH_BASE + self.search_serial);
    }

    fn start_search_request(&mut self, cx: &mut ModeCx) {
        let serial = self.search_serial;
        let q = self.pending_query.clone();
        let http = cx.http().clone();
        cx.spawn(async move {
            let result = search_cities(&http, &q).await;
            Box::new(Msg::Search { serial, result }) as ModeMsg
        });
    }

    /// The face without weather (it would go stale) for the speaker's own memory. The year, and in
    /// «Небо» the night, are fixed: the speaker has no pictures for them. No seconds bar either.
    fn own_clock(&self, now: NaiveDateTime) -> SpeakerClock {
        let twelve = crate::i18n::twelve_hours();
        let hours = if twelve { "%-I:%M" } else { "%H:%M" };
        let mut lines = Vec::new();
        let mut pictures = Vec::new();
        let base: Box<dyn Fn(u32) -> Canvas> = match self.style {
            2 => {
                let mut date = tr("date.short").to_string();
                if twelve {
                    date = tr!("clock.pixel.date_ampm", ampm = "%p", date = date);
                }
                let font = FontSpec::bold(10.0).no_aa();
                lines.push(Line::new(&now, &date, r(0.0, 76.0, 160.0, font.height().ceil()), font, Color::hex(0xe6d2be), true, false));
                Box::new(|second| {
                    let mut c = Canvas::device();
                    pixel_base(&mut c, 22, second, 0);
                    for i in [0, 4, 9, 13] {
                        pixel_digit(&mut c, None, PIXEL_X + i * 8, 22);
                    }
                    c
                })
            }
            style => {
                let neon = style == 1;
                let (rect, px, color) = if neon { (r(12.0, 30.0, 136.0, 50.0), 38.0, Color::hex(0xff3cac)) } else { (r(0.0, 26.0, 160.0, 46.0), 42.0, Color::WHITE) };
                if neon {
                    let date = format!("{} %a", crate::i18n::date_pattern());
                    lines.push(Line::new(&now, &date, r(0.0, 4.0, 160.0, 18.0), FontSpec::bold(12.0), Color::hex(0x38e8ff), false, true));
                } else {
                    lines.push(Line::new(&now, tr("date.long"), r(0.0, 72.0, 160.0, 16.0), FontSpec::sans(11.0), Color::hex(0xcdd7f0), false, false));
                }
                if twelve {
                    // as in `time_text`, with room for the widest time
                    let mark = FontSpec::bold((px * 0.3f32).round().max(9.0));
                    let mark_w = Canvas::text_width("AM", mark).max(Canvas::text_width("PM", mark)).ceil() + 2.0;
                    let digits = Line::new(&now, hours, r(rect.x + 3.0, rect.y, rect.w - 9.0 - mark_w, rect.h), FontSpec::bold(px), color, false, neon);
                    let end = digits.parts.last().map_or(0.0, |(_, x, w)| x + w);
                    let base = rect.y + ((rect.h - digits.font.height()) / 2.0).round() + digits.font.ascent().round();
                    let y = base - mark.ascent().round();
                    lines.push(Line::new(&now, "%p", r(end + 3.0, y, mark_w, mark.height().ceil()), mark, color, false, neon));
                    lines.push(digits);
                } else {
                    lines.push(Line::new(&now, hours, rect, FontSpec::bold(px), color, false, neon));
                }
                Box::new(move |second| {
                    let mut c = Canvas::device();
                    if neon {
                        neon_base(&mut c);
                        heartbeat(&mut c, second);
                    } else {
                        c.vgradient(0.0, 0.0, WIDTH as f32, HEIGHT as f32, Color::hex(0x0a0e24), Color::hex(0x1e224a));
                    }
                    c
                })
            }
        };
        let still = |second: u32| {
            let mut c = base(second);
            for line in &lines {
                line.fixed(&mut c, second);
            }
            c
        };
        if self.style == 2 {
            for (f, i) in [(field::HOUR_TENS, 0), (field::HOUR_UNITS, 4), (field::MINUTE_TENS, 9), (field::MINUTE_UNITS, 13)] {
                let x = PIXEL_X + i * 8;
                let draw = |d: u32| {
                    let mut c = still(0);
                    // 12-hour time has no leading zero
                    pixel_digit(&mut c, Some(d).filter(|d| *d > 0 || !twelve || i > 0), x, 22);
                    c.to_frame()
                };
                pictures.push(ClockPicture { field: f, x: x as usize, y: 22, w: 22, h: 38, values: (0..10).map(draw).collect() });
            }
        }
        for line in &lines {
            pictures.extend(line.pictures(&still));
        }
        let background = shortest_period((0..60).map(|s| still(s).to_frame()).collect());
        SpeakerClock { id: crate::protocol::OWN_CLOCK_ID, background, speed: 1000, pictures, temperature: None }
    }

    // ------------------------------------------------------------------ faces

    fn render_sky(&self, now: NaiveDateTime) -> Frame {
        let hour = now.hour();
        let night = match &self.weather {
            Some(w) => !w.is_day,
            None => !(7..20).contains(&hour),
        };
        let mut c = Canvas::device();
        let (top, bottom) = if night { (0x0a0e24, 0x1e224a) } else { (0x1c4080, 0x4a76ba) };
        c.vgradient(0.0, 0.0, WIDTH as f32, HEIGHT as f32, Color::hex(top), Color::hex(bottom));
        let y = if self.weather.is_some() { 8.0 } else { 26.0 };
        time_text(&mut c, r(0.0, y, 160.0, 46.0), &now, 42.0, Color::WHITE, |c, rect, s, f, col| c.text(rect, Align::CENTER, s, f, col));
        let date = crate::i18n::date_long(&now);
        let date_font = FontSpec::sans(11.0);
        c.text(r(0.0, y + 46.0, 160.0, 16.0), Align::CENTER, &Canvas::elide(&date, date_font, 156.0), date_font, Color::hex(0xcdd7f0));
        if let Some(w) = &self.weather {
            draw_weather_icon(&mut c, 14.0, 84.0, w.code, w.is_day);
            c.text(r(52.0, 82.0, 60.0, 22.0), Align::LEFT, &format!("{}°", qround(w.temp)), FontSpec::bold(20.0), Color::WHITE);
            let font = FontSpec::sans(10.0);
            c.text(r(52.0, 104.0, 70.0, 14.0), Align::LEFT, &Canvas::elide(weather_text(w.code), font, 70.0), font, Color::hex(0xcdd7f0));
            c.text(r(104.0, 84.0, 50.0, 14.0), Align::RIGHT, &format!("↑{}°", qround(w.tmax)), FontSpec::sans(10.0), Color::hex(0xffd2aa));
            c.text(r(104.0, 100.0, 50.0, 14.0), Align::RIGHT, &format!("↓{}°", qround(w.tmin)), FontSpec::sans(10.0), Color::hex(0xb4d2ff));
        }
        c.to_frame()
    }

    fn render_neon(&self, now: NaiveDateTime) -> Frame {
        let pink = Color::hex(0xff3cac);
        let cyan = Color::hex(0x38e8ff);
        let mut c = Canvas::device();
        neon_base(&mut c);

        let date_font = FontSpec::bold(12.0);
        let date = format!("{} {}", crate::i18n::date_numeric(&now), crate::i18n::weekday_short(&now));
        glow_text(&mut c, r(0.0, 4.0, 160.0, 18.0), &Canvas::elide(&date, date_font, 154.0), date_font, cyan);
        // the colon blinks: the digits stay put, only the colon goes
        let colon = now.second() % 2 == 1;
        time_text(&mut c, r(12.0, 30.0, 136.0, 50.0), &now, 38.0, pink, |c, rect, s, f, col| {
            let s = if colon || !s.contains(':') { s.to_string() } else { s.replacen(':', " ", 1) };
            glow_text(c, rect, &s, f, col)
        });

        if let Some(w) = &self.weather {
            let font = FontSpec::bold(12.0);
            let line = format!("{}°  {}", qround(w.temp), weather_text(w.code).to_uppercase());
            glow_text(&mut c, r(10.0, 88.0, 140.0, 18.0), &Canvas::elide(&line, font, 156.0), font, cyan);
            let mm = format!("↑{}°  ↓{}°", qround(w.tmax), qround(w.tmin));
            glow_text(&mut c, r(10.0, 106.0, 140.0, 16.0), &mm, FontSpec::sans(10.0), Color::hex(0xff96d2));
        } else {
            heartbeat(&mut c, now.second());
        }
        c.to_frame()
    }

    fn render_pixel(&self, now: NaiveDateTime) -> Frame {
        let lit = Color::hex(0xff7a42);
        let mut c = Canvas::device();
        let top = if self.weather.is_some() { 10 } else { 22 };
        pixel_base(&mut c, top, now.second(), now.second() / 2);
        let twelve = crate::i18n::twelve_hours();
        let hour = if twelve { (now.hour() + 11) % 12 + 1 } else { now.hour() };
        // 12-hour time has no leading zero: the cells of the first digit stay dark
        pixel_digit(&mut c, Some(hour / 10).filter(|d| *d > 0 || !twelve), PIXEL_X, top);
        pixel_digit(&mut c, Some(hour % 10), PIXEL_X + 4 * 8, top);
        pixel_digit(&mut c, Some(now.minute() / 10), PIXEL_X + 9 * 8, top);
        pixel_digit(&mut c, Some(now.minute() % 10), PIXEL_X + 13 * 8, top);

        let y = top + 46;
        let date = crate::i18n::date_short(&now).to_uppercase();
        let date = match crate::i18n::am_pm(&now) {
            Some(m) => tr!("clock.pixel.date_ampm", ampm = m, date = date),
            None => date,
        };
        pixel_text(&mut c, y + 8, &Canvas::elide(&date, FontSpec::bold(10.0).no_aa(), 156.0), 10.0, Color::hex(0xe6d2be));
        if let Some(w) = &self.weather {
            let line = format!("{}°  {}", qround(w.temp), weather_text(w.code));
            pixel_text(&mut c, y + 26, &Canvas::elide(&line, FontSpec::bold(10.0).no_aa(), 156.0), 10.0, lit);
            let mm = format!("↑{}° ↓{}°", qround(w.tmax), qround(w.tmin));
            pixel_text(&mut c, y + 42, &mm, 9.0, Color::hex(0xa08c7d));
        }
        c.to_frame()
    }
}

impl LiveMode for Clock {
    fn id(&self) -> &'static str {
        "clock"
    }
    fn title(&self) -> &'static str {
        tr!("clock.title")
    }
    fn subtitle(&self) -> &'static str {
        tr!("clock.subtitle")
    }
    fn icon(&self) -> &'static str {
        "clock"
    }
    fn owns_device_signal(&self) -> bool {
        true
    }

    fn start(&mut self, cx: &mut ModeCx) {
        self.ensure_loaded(cx);
        // timers and replies of a previous run were dropped
        self.searching = false;
        self.schedule_tick(cx);
        cx.timer(WEATHER_EVERY, WEATHER);
        self.fetch_weather(cx);
    }

    fn render(&mut self, cx: &mut ModeCx) {
        self.ensure_loaded(cx);
        let now = cx.now();
        cx.publish(self.frame_at(now.naive_local()));
        let saved = !cx.settings.string("clock/onSpeaker", "").is_empty();
        let key = if self.native && saved { self.native_key(&now) } else { self.device_key(now.naive_local()) };
        if key != self.device_key {
            self.device_key = key;
            cx.device_frames_changed();
        }
    }

    fn on_timer(&mut self, cx: &mut ModeCx, token: u64) {
        match token {
            TICK => {
                self.render(cx);
                self.schedule_tick(cx);
            }
            WEATHER => {
                self.fetch_weather(cx);
                cx.timer(WEATHER_EVERY, WEATHER);
            }
            t if t >= SEARCH_BASE => {
                if t - SEARCH_BASE == self.search_serial && self.searching {
                    self.start_search_request(cx);
                }
            }
            _ => {}
        }
    }

    fn on_message(&mut self, cx: &mut ModeCx, msg: ModeMsg) {
        let Ok(msg) = msg.downcast::<Msg>() else { return };
        match *msg {
            Msg::Search { serial, result } => {
                if serial != self.search_serial {
                    return; // a newer query is on its way
                }
                self.searching = false;
                match result {
                    Ok(list) => {
                        self.results = list;
                        self.search_error = None;
                    }
                    Err(e) => {
                        self.results.clear();
                        self.search_error = Some(e);
                    }
                }
            }
            Msg::Weather { serial, result } => {
                if serial != self.weather_serial {
                    return;
                }
                match result {
                    Ok(w) => {
                        self.weather = Some(w);
                        let name = self.city.as_ref().map(|c| c.name.clone()).unwrap_or_default();
                        let at = crate::i18n::time_hm(&cx.now());
                        cx.set_status(tr!("clock.status.weather", city = name, temp = qround(w.temp), sky = weather_text(w.code), time = at));
                        self.render(cx);
                    }
                    Err(e) => cx.set_status(tr!("clock.status.weather_error", error = e)),
                }
            }
        }
    }

    fn device_frames(&mut self, cx: &mut ModeCx) -> Option<(Vec<Frame>, u32)> {
        self.ensure_loaded(cx);
        let now = cx.now().naive_local();
        Some((self.minute_frames(now), 1000))
    }

    fn speaker_clock(&self) -> Option<SpeakerClock> {
        Some(self.own_clock(Local::now().naive_local()))
    }

    fn command(&mut self, cx: &mut ModeCx, cmd: ModeCommand) {
        self.ensure_loaded(cx);
        // timers and requests only run while the mode is acquired; the host drops them otherwise
        match cmd {
            ModeCommand::ClockStyle(s) => {
                let s = s.clamp(0, 2);
                if s != self.style {
                    self.style = s;
                    cx.settings.set_int("clock/style", s);
                    self.render(cx);
                }
            }
            ModeCommand::ClockNative(on) => {
                self.native = on;
                cx.settings.set_bool("clock/native", on);
                self.weather = None;
                self.weather_serial += 1; // a forecast on its way is for the other clock
                self.fetch_weather(cx);
                self.render(cx);
                cx.device_frames_changed();
            }
            ModeCommand::ClockSearch(q) => self.search(cx, &q),
            ModeCommand::ClockPickCity(city) => {
                self.results.clear();
                self.searching = false;
                self.search_serial += 1;
                self.apply_city(cx, Some(city), true);
            }
            ModeCommand::ClockClearCity => self.apply_city(cx, None, true),
            _ => {}
        }
    }

    fn view(&self) -> ModeView {
        ModeView::Clock(ClockView {
            style: self.style,
            native: self.native,
            city: self.city.clone(),
            results: self.results.clone(),
            searching: self.searching,
            search_error: self.search_error.clone(),
        })
    }
}

impl Clock {
    /// Frames from the current second to :59, reduced to their shortest period.
    pub fn minute_frames(&self, now: NaiveDateTime) -> Vec<Frame> {
        let second = now.with_nanosecond(0).unwrap_or(now);
        let s0 = second.second() as i64;
        let frames: Vec<Frame> = (s0..60).map(|s| self.frame_at(second + ChronoDuration::seconds(s - s0))).collect();
        shortest_period(frames)
    }
}

// ---------------------------------------------------------------------- network

async fn search_cities(http: &reqwest::Client, q: &str) -> Result<Vec<City>, String> {
    let url = reqwest::Url::parse_with_params(SEARCH_URL, &[("name", q), ("count", "8"), ("language", crate::i18n::current().code.as_str())])
        .map_err(|e| e.to_string())?;
    let resp = http.get(url).send().await.map_err(net_error)?;
    if !resp.status().is_success() {
        return Err(tr!("clock.error.http", status = resp.status().as_u16()));
    }
    let v: serde_json::Value = resp.json().await.map_err(|e| e.to_string())?;
    Ok(parse_cities(&v))
}

/// Cities of a geocoding reply.
pub fn parse_cities(v: &serde_json::Value) -> Vec<City> {
    v.get("results").and_then(|r| r.as_array()).map(|a| a.iter().map(city_from_json).collect()).unwrap_or_default()
}

fn city_from_json(c: &serde_json::Value) -> City {
    let s = |k: &str| c.get(k).and_then(|v| v.as_str()).unwrap_or("").to_string();
    let name = s("name");
    let fields: Vec<String> = ["country", "admin1", "admin2"].iter().map(|k| s(k)).collect();
    City {
        region: format_region(&name, &fields),
        name,
        lat: c.get("latitude").and_then(|v| v.as_f64()).unwrap_or(0.0),
        lon: c.get("longitude").and_then(|v| v.as_f64()).unwrap_or(0.0),
    }
}

/// Up to two of country / admin1 / admin2: non-empty, no repeats, not equal to the name.
pub fn format_region(name: &str, fields: &[String]) -> String {
    let mut out: Vec<&str> = Vec::new();
    for f in fields {
        if !f.is_empty() && !out.contains(&f.as_str()) && f != name {
            out.push(f);
        }
    }
    out.truncate(2);
    out.join(", ")
}

/// The city of the weather, one for all modes.
pub fn saved_city(s: &Settings) -> Option<City> {
    let name = s.opt_string("clock/city").filter(|n| !n.is_empty())?;
    Some(City { name, region: s.string("clock/region", ""), lat: s.float("clock/lat", 0.0), lon: s.float("clock/lon", 0.0) })
}

async fn fetch_forecast(http: &reqwest::Client, lat: f64, lon: f64) -> Result<Weather, String> {
    let v = forecast_json(http, lat, lon, "temperature_2m_max,temperature_2m_min", 1).await?;
    parse_forecast(&v).ok_or_else(|| tr!("clock.error.reply").to_string())
}

pub(super) async fn forecast_json(http: &reqwest::Client, lat: f64, lon: f64, daily: &str, days: usize) -> Result<serde_json::Value, String> {
    let (lat, lon, days) = (lat.to_string(), lon.to_string(), days.to_string());
    let url = reqwest::Url::parse_with_params(
        FORECAST_URL,
        &[
            ("latitude", lat.as_str()),
            ("longitude", lon.as_str()),
            ("current", "temperature_2m,weather_code,is_day"),
            ("daily", daily),
            ("forecast_days", days.as_str()),
            ("timezone", "auto"),
        ],
    )
    .map_err(|e| e.to_string())?;
    let resp = http.get(url).send().await.map_err(net_error)?;
    if !resp.status().is_success() {
        return Err(tr!("clock.error.http", status = resp.status().as_u16()));
    }
    resp.json().await.map_err(|e| e.to_string())
}

fn net_error(e: reqwest::Error) -> String {
    if e.is_timeout() {
        tr!("clock.error.timeout").to_string()
    } else if e.is_connect() {
        tr!("clock.error.connect").to_string()
    } else {
        e.to_string()
    }
}

/// The weather of the next five days as the speaker keeps it for the faces that show it: what it
/// is now (`0x5f`) and every three hours (`0x5d`), which it goes through by its own clock.
pub struct SpeakerWeather {
    pub now: Vec<u8>,
    pub forecast: Vec<u8>,
}

/// Values of the forecast, as the official app sends.
const STEPS: usize = 40;

pub async fn speaker_weather(http: &reqwest::Client, city: &City) -> Result<SpeakerWeather, String> {
    let url = reqwest::Url::parse_with_params(
        FORECAST_URL,
        &[
            ("latitude", city.lat.to_string().as_str()),
            ("longitude", city.lon.to_string().as_str()),
            ("current", "temperature_2m,weather_code,is_day"),
            ("hourly", "temperature_2m,weather_code,is_day"),
            ("forecast_days", "7"),
            ("timezone", "auto"),
        ],
    )
    .map_err(|e| e.to_string())?;
    let v = http.get(url).send().await.and_then(|r| r.error_for_status()).map_err(net_error)?.json().await.map_err(net_error)?;
    encode_speaker_weather(&v).ok_or_else(|| tr!("clock.error.reply").to_string())
}

fn encode_speaker_weather(v: &serde_json::Value) -> Option<SpeakerWeather> {
    use chrono::Datelike;
    let pair = |t: f64, code: f64, day: f64| [t.round().clamp(-128.0, 127.0) as i8 as u8, speaker_sky(code as i64, day != 0.0)];
    let cur = v.get("current")?;
    let now = |k: &str| cur.get(k)?.as_f64();
    let hourly = v.get("hourly")?;
    let at = |k: &str, i: usize| hourly.get(k)?.get(i)?.as_f64();
    let time = |s: &serde_json::Value| NaiveDateTime::parse_from_str(s.as_str()?, "%Y-%m-%dT%H:%M").ok();
    let today = time(cur.get("time")?)?;
    // the hours are those of the city, from its midnight
    let first = hourly.get("time")?.as_array()?.iter().position(|t| time(t).is_some_and(|t| t.date() == today.date() && t.hour() == today.hour() / 3 * 3))?;
    let mut forecast = (today.year() as u16).to_le_bytes().to_vec();
    forecast.extend([today.month() as u8, today.day() as u8, (today.hour() / 3 * 3) as u8, 0, STEPS as u8]);
    for n in 0..STEPS {
        let i = first + n * 3;
        forecast.extend(pair(at("temperature_2m", i)?, at("weather_code", i)?, at("is_day", i)?));
    }
    forecast.extend([0; 3]);
    Some(SpeakerWeather { now: pair(now("temperature_2m")?, now("weather_code")?, now("is_day")?).to_vec(), forecast })
}

/// WMO weather code → the speaker's: 1 clear, 2 to 4 clouds, 5 storm, 6 rain, 8 snow, 9 fog; nine
/// more at night.
fn speaker_sky(code: i64, day: bool) -> u8 {
    let sky = match code {
        0 => 1,
        1 => 2,
        2 => 3,
        3 => 4,
        45 | 48 => 9,
        51..=67 | 80..=82 => 6,
        71..=77 | 85 | 86 => 8,
        c if c >= 95 => 5,
        _ => 3,
    };
    if day { sky } else { sky + 9 }
}

/// Weather of a forecast reply.
pub fn parse_forecast(v: &serde_json::Value) -> Option<Weather> {
    let cur = v.get("current")?;
    let daily = v.get("daily");
    let first = |k: &str| daily.and_then(|d| d.get(k)).and_then(|a| a.get(0)).and_then(|x| x.as_f64()).unwrap_or(0.0);
    Some(Weather {
        temp: cur.get("temperature_2m")?.as_f64()?,
        code: cur.get("weather_code").and_then(|x| x.as_f64()).unwrap_or(0.0) as i64,
        is_day: cur.get("is_day").and_then(|x| x.as_f64()).unwrap_or(1.0) as i64 == 1,
        tmax: first("temperature_2m_max"),
        tmin: first("temperature_2m_min"),
    })
}

// ---------------------------------------------------------------------- text helpers

/// WMO weather code → a short description.
pub fn weather_text(code: i64) -> &'static str {
    match code {
        0 => tr!("clock.weather.clear"),
        1..=2 => tr!("clock.weather.partly_cloudy"),
        3 => tr!("clock.weather.overcast"),
        45 | 48 => tr!("clock.weather.fog"),
        51..=57 => tr!("clock.weather.drizzle"),
        61..=67 => tr!("clock.weather.rain"),
        71..=77 => tr!("clock.weather.snow"),
        80..=82 => tr!("clock.weather.showers"),
        85 | 86 => tr!("clock.weather.snowfall"),
        c if c >= 95 => tr!("clock.weather.thunderstorm"),
        _ => "",
    }
}

/// `qRound`: half away from zero.
pub(super) fn qround(v: f64) -> i64 {
    v.round() as i64
}

/// Big clock digits centred in `rect`, with a small AM/PM after them when time is shown in 12
/// hours; the digits shrink if both do not fit. `draw` paints one text in a rect, centred.
fn time_text(c: &mut Canvas, rect: R, now: &NaiveDateTime, px: f32, color: Color, mut draw: impl FnMut(&mut Canvas, R, &str, FontSpec, Color)) {
    let digits = crate::i18n::clock_digits(now);
    let Some(marker) = crate::i18n::am_pm(now) else {
        draw(c, rect, &digits, FontSpec::bold(px), color);
        return;
    };
    let mark_font = FontSpec::bold((px * 0.3).round().max(9.0));
    let mark_w = Canvas::text_width(marker, mark_font).ceil();
    let gap = 3.0;
    let mut font = FontSpec::bold(px);
    while font.px > 12.0 && Canvas::text_width(&digits, font) + gap + mark_w > rect.w - 6.0 {
        font = FontSpec::bold(font.px - 1.0);
    }
    let dw = Canvas::text_width(&digits, font).ceil();
    let x = rect.x + ((rect.w - dw - gap - mark_w) / 2.0).round();
    draw(c, r(x, rect.y, dw, rect.h), &digits, font, color);
    // the marker sits on the baseline of the digits
    let base = rect.y + ((rect.h - font.height()) / 2.0).round() + font.ascent().round();
    let my = base - mark_font.ascent().round();
    draw(c, r(x + dw + gap, my, mark_w, mark_font.height().ceil()), marker, mark_font, color);
}

// ---------------------------------------------------------------------- drawing helpers

/// 3×5 digits for the LED-matrix face.
const DIGITS: [[&str; 5]; 10] = [
    ["###", "#.#", "#.#", "#.#", "###"],
    [".#.", "##.", ".#.", ".#.", "###"],
    ["###", "..#", "###", "#..", "###"],
    ["###", "..#", "###", "..#", "###"],
    ["#.#", "#.#", "###", "..#", "..#"],
    ["###", "#..", "###", "..#", "###"],
    ["###", "#..", "###", "#.#", "###"],
    ["###", "..#", ".#.", ".#.", ".#."],
    ["###", "#.#", "###", "#.#", "###"],
    ["###", "#.#", "###", "..#", "###"],
];

/// Left edge of the first digit of the LED-matrix face; cells are 8 px apart.
const PIXEL_X: i32 = 17;

/// A digit of the LED-matrix face, or its dark cells.
fn pixel_digit(c: &mut Canvas, d: Option<u32>, x0: i32, top: i32) {
    for row in 0..5 {
        for col in 0..3 {
            let on = d.is_some_and(|d| DIGITS[d as usize][row as usize].as_bytes()[col as usize] == b'#');
            let color = Color::hex(if on { 0xff7a42 } else { 0x1a110e });
            c.fill_rect((x0 + col * 8) as f32, (top + row * 8) as f32, 6.0, 6.0, color);
        }
    }
}

/// The LED-matrix face without digits and text; `dashes` of 30 are lit.
fn pixel_base(c: &mut Canvas, top: i32, second: u32, dashes: u32) {
    let lit = Color::hex(0xff7a42);
    let dim = Color::hex(0x1a110e);
    c.aa = false;
    c.fill(Color::hex(0x0a0706));
    let colon = if second % 2 == 0 { lit } else { dim };
    for row in [1, 3] {
        c.fill_rect((PIXEL_X + 8 * 8) as f32, (top + row * 8) as f32, 6.0, 6.0, colon);
    }
    // seconds as a row of dashes
    for i in 0..30 {
        let color = if i < dashes { lit.darker(1.2) } else { dim };
        c.fill_rect((5 + i * 5) as f32, (top + 46) as f32, 3.0, 2.0, color);
    }
}

/// The neon face without text.
fn neon_base(c: &mut Canvas) {
    let pink = Color::hex(0xff3cac);
    let cyan = Color::hex(0x38e8ff);
    let grid = Color::hex(0x280e34);
    c.fill(Color::hex(0x06040e));
    // faint perspective grid at the bottom, like a synthwave floor
    let mut y = 96;
    while y < HEIGHT as i32 {
        c.line(0.0, y as f32, WIDTH as f32, y as f32, 1.0, grid);
        y += 8;
    }
    let mut x = -80;
    while x <= 240 {
        c.line(80.0 + (x as f32 - 80.0) * 0.35, 96.0, x as f32, HEIGHT as f32, 1.0, grid);
        x += 20;
    }
    // dotted cyan line (Qt DotLine, 1 px pen on y = 25 → two half-lit rows)
    c.blend_pixel(13, 24, cyan.with_alpha(64));
    c.blend_pixel(13, 25, cyan.with_alpha(64));
    let mut x = 16;
    while x <= 145 {
        c.blend_pixel(x, 24, cyan.with_alpha(128));
        c.blend_pixel(x, 25, cyan.with_alpha(128));
        x += 3;
    }

    if let Some(frame) = Canvas::round_rect_path(12.0, 30.0, 136.0, 50.0, 7.0) {
        glow_path(c, &frame, pink, 2.0);
    }
}

fn heartbeat(c: &mut Canvas, second: u32) {
    let base = 104.0;
    let shift = (second % 4 * 6) as i32;
    let mut pb = PathBuilder::new();
    pb.move_to(10.0, base);
    let mut x = 10.0f32;
    while x < 150.0 {
        let k = (x as i32 + shift) % 48;
        let y = match k {
            20 => base - 14.0,
            24 => base + 9.0,
            28 => base - 4.0,
            _ => base,
        };
        pb.line_to(x, y);
        x += 4.0;
    }
    if let Some(path) = pb.finish() {
        glow_path(c, &path, Color::hex(0x38e8ff), 1.5);
    }
}

/// A line of text the speaker fills in: fixed texts and places for its fields.
struct Line {
    /// field (0 = fixed text) with the text of every value, left edge, width
    parts: Vec<((u8, Vec<String>), f32, f32)>,
    rect: R,
    font: FontSpec,
    color: Color,
    glow: bool,
    /// a dark edge of one pixel, for any background
    outline: bool,
    /// top and height of what the pictures hold
    ink: (f32, f32),
    /// how far letters stick out of their places, left and right
    over: (f32, f32),
    /// percent of the size in the template
    size: u16,
}

/// The lines of a face made by the user, crisp: only black pixels let the background through.
fn face_lines(d: &crate::ownface::Design, now: &NaiveDateTime) -> Vec<Line> {
    use crate::ownface::Layout;
    let twelve = crate::i18n::twelve_hours();
    let hours = if twelve { "%-I:%M" } else { "%H:%M" };
    let mut date = tr("date.short").to_string();
    if twelve {
        date = tr!("clock.pixel.date_ampm", ampm = "%p", date = date);
    }
    // black itself would be a hole
    let color = Color::hex(if d.color == 0 { 0x080808 } else { d.color });
    let user = Some(d.font.as_str()).filter(|f| !f.is_empty()).and_then(crate::fonts::user);
    let sized = |pattern: &str, px: f32, y: f32, left: bool, size: u16| {
        // small and narrow, an «m» is a blot
        let font = FontSpec { px, bold: true, mono: d.mono && px > 20.0, aa: false, user };
        let (x, w) = if size > 100 { (0.0, 160.0) } else { (8.0, 144.0) };
        let mut l = Line::new(now, pattern, r(x, y, w, (font.height().ceil() + 2.0).min(64.0)), font, color, false, false);
        l.outline = d.outline;
        l.fit_ink();
        let extra = if d.outline { 2.0 } else { 0.0 } + l.over.0 + l.over.1;
        let shift = if left { l.parts[0].1 - 6.0 } else { (extra * l.parts.len() as f32 / 2.0).round() };
        for (i, (_, x, w)) in l.parts.iter_mut().enumerate() {
            *x += extra * i as f32 - shift;
            *w += extra;
        }
        l
    };
    let part = std::cell::Cell::new(0);
    let line = |pattern: &str, px: f32, y: f32, left: bool| {
        let size = d.size[part.replace(1)];
        let mut now_px = (px * size as f32 / 100.0).round().max(7.0);
        loop {
            let mut l = sized(pattern, now_px, y, left, size);
            let [_, _, w, h] = l.place();
            if l.font.px <= 6.0 || w <= WIDTH as i32 && h <= 64 && l.parts.iter().all(|p| p.2 <= 64.0) {
                l.size = (l.font.px / px * 100.0).round() as u16;
                return l;
            }
            now_px = l.font.px - 1.0;
        }
    };
    // the weather goes above
    let down = if d.weather { 9.0 } else { 0.0 };
    let mut lines = match d.layout {
        Layout::Center => vec![line(hours, 46.0, 24.0 + down, false), line(&date, 14.0, 82.0 + down, false)],
        Layout::Corner => vec![line(hours, 30.0, 72.0, true), line(&date, 12.0, 106.0, true)],
        Layout::Top => vec![line(hours, 34.0, 2.0, false), line(&date, 12.0, 42.0, false)],
        Layout::TimeOnly if twelve => vec![line(hours, 50.0, 28.0 + down, false), line("%p", 14.0, 92.0 + down, false)],
        Layout::TimeOnly => vec![line(hours, 50.0, 34.0 + down, false)],
    };
    for (l, by) in lines.iter_mut().zip(d.moved) {
        let (dx, dy) = kept_inside(l.place(), by);
        l.rect.y += dy as f32;
        l.ink.0 += dy as f32;
        l.parts.iter_mut().for_each(|p| p.1 += dx as f32);
    }
    lines
}

/// `by`, or less if the place (left, top, width, height) would leave the screen.
fn kept_inside([x, y, w, h]: [i32; 4], by: (i16, i16)) -> (i32, i32) {
    let keep = |at: i32, size: i32, by: i16, all: i32| (at + by as i32).min(all - size).max(0) - at;
    (keep(x, w, by.0, WIDTH as i32), keep(y, h, by.1, HEIGHT as i32))
}

/// The letters a font needs for a face.
pub fn face_letters() -> String {
    let day = |m: u32, d: u32| NaiveDate::from_ymd_opt(2023, m, d).and_then(|d| d.and_hms_opt(0, 0, 0)).unwrap_or_default();
    let mut all = String::from("0123456789:");
    for l in face_lines(&Default::default(), &day(1, 1)) {
        all.extend(l.parts.iter().flat_map(|((_, t), ..)| t).flat_map(|t| t.chars()).filter(|c| !c.is_whitespace()));
    }
    all
}

/// What the user can drag, where it is now.
pub fn face_places(d: &crate::ownface::Design) -> Vec<Place> {
    let lines = face_lines(d, &Local::now().naive_local());
    let mut places: Vec<_> = lines.iter().enumerate().map(|(part, l)| Place { part, rect: l.place(), size: l.size }).collect();
    places.extend(face_weather(d).map(|(p, t)| {
        let (x, y) = (p.x.min(t.x), p.y.min(t.y));
        let (right, bottom) = ((p.x + p.w).max(t.x + t.font.w), (p.y + p.h).max(t.y + t.font.h));
        Place { part: WEATHER_PART, rect: [x, y, right - x, bottom - y].map(|v| v as i32), size: (p.w as f32 / ICON * 100.0).round() as u16 }
    }));
    places
}

/// Side of the picture of the weather at its full size.
const ICON: f32 = 36.0;

/// The places of the weather on a face of the user: a picture and the degrees next to it.
fn face_weather(d: &crate::ownface::Design) -> Option<(ClockPicture, ClockTemperature)> {
    use crate::ownface::Layout;
    if !d.weather {
        return None;
    }
    let side = (ICON * d.size[WEATHER_PART] as f32 / 100.0).round().clamp(16.0, 64.0) as i32;
    let s = side as f32 / ICON;
    // the nearest font to the size of the picture
    let font = &DEGREES[if s < 0.5 { 0 } else if s < 0.8 { 1 } else { 2 }];
    let (dw, dh) = (font.w as i32, font.h as i32);
    let (w, h) = (side + 2 + dw, side.max(dh));
    let (icon_first, x, y) = match d.layout {
        Layout::Center | Layout::TimeOnly => (true, 81 - w / 2, 2),
        Layout::Corner => (false, 154 - w, 6),
        Layout::Top => (false, 154 - w, 86),
    };
    let (dx, dy) = kept_inside([x, y, w, h], d.moved[WEATHER_PART]);
    let (left, top) = (x + dx, y + dy);
    let (x, tx) = if icon_first { (left, left + side + 2) } else { (left + dw + 2, left) };
    let (y, ty) = (top + (h - side) / 2, top + (h - dh) / 2);
    let icon = |code: i64, day: bool| {
        let mut c = Canvas::device();
        c.fill(Color::BLACK);
        weather_icon(&mut c, x as f32 + 4.0 * s, y as f32 + 3.0 * s, s, code, day);
        let drawn = c.to_frame();
        // half-dark edges would be dirt over a light background
        let lit = |x: i32, y: i32| (0..WIDTH as i32).contains(&x) && (0..HEIGHT as i32).contains(&y) && drawn.pixel(x as usize, y as usize).iter().any(|v| *v > 90);
        for (py, px) in (y..y + side).flat_map(|py| (x..x + side).map(move |px| (py, px))) {
            if !lit(px, py) {
                let edge = d.outline && (-1..=1).any(|dy| (-1..=1).any(|dx| lit(px + dx, py + dy)));
                c.set_pixel(px, py, if edge { Color::hex(0x101010) } else { Color::BLACK });
            }
        }
        c.to_frame()
    };
    let values = [true, false].into_iter().flat_map(|day| [0, 2, 63, 73, 45].map(|code| (code, day))).map(|(code, day)| icon(code, day)).collect();
    let color = if d.color == 0 { 0x080808 } else { d.color };
    Some((ClockPicture { field: field::WEATHER, x: x as usize, y: y as usize, w: side as usize, h: side as usize, values }, ClockTemperature { x: tx as usize, y: ty as usize, color, font, right: !icon_first, plate: d.outline && !font.edge }))
}

/// The background with what is under the degrees.
fn with_plate(f: &Frame, t: Option<&ClockTemperature>) -> Canvas {
    let mut c = Canvas::from_frame(f);
    if let Some(t) = t.filter(|t| t.plate) {
        c.fill_round_rect(t.x as f32, t.y as f32 - 1.0, t.font.w as f32, t.font.h as f32 + 2.0, 3.0, Color::hex(ClockTemperature::SHADE).with_alpha(190));
    }
    c
}

/// A face of the user for the speaker's memory; its place there is for the caller to set.
pub fn face_clock(d: &crate::ownface::Design, frames: &[Frame], speed: u32) -> SpeakerClock {
    let lines = face_lines(d, &Local::now().naive_local());
    let (sky, temperature) = face_weather(d).unzip();
    let background = frames
        .iter()
        .map(|f| {
            let mut c = with_plate(f, temperature.as_ref());
            lines.iter().for_each(|l| l.fixed(&mut c, 1));
            c.to_frame()
        })
        .collect();
    let empty = |_| {
        let mut c = Canvas::device();
        c.fill(Color::BLACK);
        c
    };
    SpeakerClock { id: 0, background, speed, pictures: lines.iter().flat_map(|l| l.pictures(&empty)).chain(sky).collect(), temperature }
}

/// What the speaker will show at `now`.
pub fn face_frames(d: &crate::ownface::Design, frames: &[Frame], now: &NaiveDateTime) -> Vec<Frame> {
    let lines = face_lines(d, now);
    let mut top = Canvas::device();
    top.fill(Color::BLACK);
    let clear = top.to_frame();
    lines.iter().for_each(|l| l.fixed(&mut top, 1));
    let (sky, temperature) = face_weather(d).unzip();
    if let Some(t) = &temperature {
        // an example, in the likeness of the speaker's font
        let place = r(t.x as f32, t.y as f32, t.font.w as f32, t.font.h as f32);
        let mut l = Line::new(now, "23°C", place, FontSpec { px: t.font.px as f32 * 0.87, bold: true, mono: true, aa: false, user: None }, Color::hex(t.color), false, false);
        l.outline = t.font.edge;
        let part = &mut l.parts[0];
        part.1 = if t.plate { part.1 } else if t.right { place.x + place.w - part.2 - 2.0 } else { place.x };
        l.fixed(&mut top, 1);
    }
    for p in lines.iter().flat_map(|l| l.pictures(&|_| Canvas::from_frame(&clear))).chain(sky) {
        let v = &p.values[field_value(p.field, now)];
        for (y, x) in (p.y..p.y + p.h).flat_map(|y| (p.x..p.x + p.w).map(move |x| (y, x))) {
            let [r, g, b] = v.pixel(x, y);
            if [r, g, b] != [0; 3] {
                top.set_pixel(x as i32, y as i32, Color::rgb(r, g, b));
            }
        }
    }
    let top = top.to_frame();
    frames
        .iter()
        .map(|f| with_plate(f, temperature.as_ref()).to_frame())
        .map(|f| Frame::from_rgb(f.rgb().chunks_exact(3).zip(top.rgb().chunks_exact(3)).flat_map(|(f, t)| if t == [0; 3] { [f[0], f[1], f[2]] } else { [t[0], t[1], t[2]] }).collect()))
        .collect()
}

/// Which picture of a field the speaker takes.
fn field_value(f: u8, t: &NaiveDateTime) -> usize {
    use chrono::Datelike;
    let hour = if crate::i18n::twelve_hours() { t.hour12().1 } else { t.hour() };
    (match f {
        field::HOUR_TENS => hour / 10,
        field::HOUR_UNITS => hour % 10,
        field::MINUTE_TENS => t.minute() / 10,
        field::MINUTE_UNITS => t.minute() % 10,
        field::DAY_TENS => t.day() / 10,
        field::DAY_UNITS => t.day() % 10,
        field::AM_PM => t.hour() / 12,
        field::MONTH => t.month0(),
        field::WEEKDAY => t.weekday().num_days_from_sunday(),
        // an example, the sun and a cloud
        field::WEATHER => 1,
        _ => 0,
    }) as usize
}

impl Line {
    /// `pattern` as in [`crate::i18n::format_date`]. The font shrinks until every value fits.
    fn new(now: &NaiveDateTime, pattern: &str, rect: R, mut font: FontSpec, color: Color, upper: bool, glow: bool) -> Self {
        let day = |m: u32, d: u32| NaiveDate::from_ymd_opt(2023, m, d).and_then(|d| d.and_hms_opt(0, 0, 0)).unwrap_or(*now);
        let digits = |blank_zero: bool| (0..10).map(|d| if d == 0 && blank_zero { String::new() } else { d.to_string() }).collect::<Vec<_>>();
        let mut texts: Vec<(u8, Vec<String>)> = Vec::new();
        let mut it = pattern.chars().peekable();
        while let Some(ch) = it.next() {
            if ch != '%' {
                match texts.last_mut() {
                    Some((0, t)) => t[0].push(ch),
                    _ => texts.push((0, vec![ch.to_string()])),
                }
                continue;
            }
            let bare = it.next_if_eq(&'-').is_some();
            let Some(kind) = it.next() else { break };
            let code = format!("%{}{kind}", if bare { "-" } else { "" });
            match kind {
                'H' | 'I' => texts.extend([(field::HOUR_TENS, digits(bare)), (field::HOUR_UNITS, digits(false))]),
                'M' => texts.extend([(field::MINUTE_TENS, digits(false)), (field::MINUTE_UNITS, digits(false))]),
                'd' | 'e' => texts.extend([(field::DAY_TENS, digits(bare || kind == 'e')), (field::DAY_UNITS, digits(false))]),
                'm' | 'b' | 'B' => texts.push((field::MONTH, (1..=12).map(|m| crate::i18n::format_date(&day(m, 1), &code)).collect())),
                // 1 January 2023 is a Sunday
                'a' | 'A' => texts.push((field::WEEKDAY, (1..=7).map(|d| crate::i18n::format_date(&day(1, d), &code)).collect())),
                'p' => texts.push((field::AM_PM, vec![tr("time.am").to_string(), tr("time.pm").to_string()])),
                _ => texts.push((0, vec![crate::i18n::format_date(now, &code)])),
            }
        }
        if upper {
            texts.iter_mut().flat_map(|(_, t)| t).for_each(|t| *t = t.to_uppercase());
        }
        let widths = |font: FontSpec| -> Vec<f32> {
            texts.iter().map(|(_, t)| t.iter().map(|t| Canvas::text_width(t, font)).fold(0.0, f32::max).ceil()).collect()
        };
        let mut w = widths(font);
        while font.px > 6.0 && (w.iter().sum::<f32>() > rect.w - 2.0 || w.iter().any(|w| *w > 64.0)) {
            font.px -= 1.0;
            w = widths(font);
        }
        let mut x = (rect.x + (rect.w - w.iter().sum::<f32>()) / 2.0).round();
        let mut parts = Vec::new();
        for (t, w) in texts.into_iter().zip(w) {
            parts.push((t, x, w));
            x += w;
        }
        Line { parts, rect, font, color, glow, outline: false, ink: (rect.y, rect.h), over: (0.0, 0.0), size: 100 }
    }

    /// Leaves no empty rows over and under the letters, and room for those that lean out.
    fn fit_ink(&mut self) {
        let base = (self.rect.y + (self.rect.h - self.font.height()) / 2.0 + self.font.ascent()).round();
        let (mut top, mut bottom) = (0.0f32, 0.0f32);
        for ch in self.parts.iter().flat_map(|((_, t), ..)| t).flat_map(|t| t.chars()) {
            let g = crate::fonts::mono_glyph(&self.font, ch);
            let Some(b) = g.path.as_ref().map(|p| p.bounds()) else { continue };
            (top, bottom) = (top.min(b.top()), bottom.max(b.bottom()));
            if self.font.user.is_some() {
                self.over = (self.over.0.max((-b.left()).ceil()).min(4.0), self.over.1.max((b.right() - g.advance).ceil()).min(4.0));
            }
        }
        let edge = if self.outline { 1.0 } else { 0.0 };
        self.ink = (base + top.floor() - edge, bottom.ceil() - top.floor() + 2.0 * edge);
        // the top of the screen may be over it
        self.rect.y -= self.ink.0.min(0.0);
        self.ink.0 = self.ink.0.max(0.0);
    }

    /// left, top, width, height
    fn place(&self) -> [i32; 4] {
        let left = self.parts.first().map_or(0.0, |p| p.1);
        let right = self.parts.last().map_or(0.0, |p| p.1 + p.2);
        [left as i32, self.ink.0 as i32, (right - left).ceil() as i32, self.ink.1 as i32]
    }

    fn draw(&self, c: &mut Canvas, text: &str, x: f32) {
        let rect = r(x, self.rect.y, Canvas::text_width(text, self.font).ceil(), self.rect.h);
        if self.outline {
            let rect = r(rect.x + 1.0, rect.y, rect.w, rect.h);
            for (dx, dy) in [(-1.0, -1.0), (0.0, -1.0), (1.0, -1.0), (-1.0, 0.0), (1.0, 0.0), (-1.0, 1.0), (0.0, 1.0), (1.0, 1.0)] {
                c.text(r(rect.x + dx, rect.y + dy, rect.w, rect.h), Align::CENTER, text, self.font, Color::hex(0x101010));
            }
            c.text(rect, Align::CENTER, text, self.font, self.color);
        } else if self.glow {
            glow_text(c, rect, text, self.font, self.color);
        } else {
            c.text(rect, Align::CENTER, text, self.font, self.color);
        }
    }

    /// The texts that do not change; the colon blinks in the neon face.
    fn fixed(&self, c: &mut Canvas, second: u32) {
        for ((f, t), x, _) in &self.parts {
            if *f == 0 && !(self.glow && t[0] == ":" && second % 2 == 0) {
                self.draw(c, &t[0], *x + self.over.0);
            }
        }
    }

    fn pictures(&self, still: &dyn Fn(u32) -> Canvas) -> Vec<ClockPicture> {
        let last = self.parts.len() - 1;
        let places = self.parts.iter().enumerate().filter(|(_, ((f, _), ..))| *f != 0);
        places
            .map(|(i, ((f, texts), x, w))| ClockPicture {
                field: *f,
                x: *x as usize,
                y: self.ink.0 as usize,
                w: *w as usize,
                h: self.ink.1 as usize,
                values: texts
                    .iter()
                    .map(|t| {
                        let mut c = still(0);
                        // short names stay next to the rest of the line
                        let room = w - Canvas::text_width(t, self.font).ceil() - self.over.1 - if self.outline { 2.0 } else { 0.0 };
                        let free = if i == last && i > 0 { self.over.0 } else { room.max(self.over.0) };
                        self.draw(&mut c, t, x + free);
                        c.to_frame()
                    })
                    .collect(),
            })
            .collect()
    }
}

/// Text with a soft halo: 6 shifted copies at alpha 55, then the text itself.
fn glow_text(c: &mut Canvas, rect: R, s: &str, font: FontSpec, color: Color) {
    let halo = color.with_alpha(55);
    for (dx, dy) in [(-1.0, 0.0), (1.0, 0.0), (0.0, -1.0), (0.0, 1.0), (-2.0, 0.0), (2.0, 0.0)] {
        c.text(r(rect.x + dx, rect.y + dy, rect.w, rect.h), Align::CENTER, s, font, halo);
    }
    c.text(rect, Align::CENTER, s, font, color);
}

/// A stroked path with a wider translucent halo under it.
fn glow_path(c: &mut Canvas, path: &tiny_skia::Path, color: Color, width: f32) {
    c.stroke_path_with(path, width + 4.0, color.with_alpha(60), LineCap::Round, LineJoin::Round);
    c.stroke_path_with(path, width, color, LineCap::Round, LineJoin::Round);
}

/// Bold, non-antialiased text centred horizontally with its top at `y` (pixelText of the Qt
/// version: an image as wide as the advance, drawn at `(160 - w) / 2`).
fn pixel_text(c: &mut Canvas, y: i32, s: &str, px: f32, color: Color) {
    let font = FontSpec::bold(px).no_aa();
    let w = Canvas::text_width(s, font).round().max(1.0) as i32;
    let x = (WIDTH as i32 - w) / 2;
    c.text_at(x as f32, y as f32 + font.ascent().round(), s, font, color);
}

fn draw_cloud(c: &mut Canvas, ox: f32, oy: f32, s: f32, color: Color) {
    let mut pb = PathBuilder::new();
    let oval = |pb: &mut PathBuilder, x: f32, y: f32, w: f32, h: f32| {
        if let Some(rect) = tiny_skia::Rect::from_xywh(x, y, w, h) {
            pb.push_oval(rect);
        }
    };
    oval(&mut pb, ox, oy + 6.0 * s, 14.0 * s, 10.0 * s);
    oval(&mut pb, ox + 6.0 * s, oy, 14.0 * s, 14.0 * s);
    oval(&mut pb, ox + 14.0 * s, oy + 5.0 * s, 12.0 * s, 11.0 * s);
    if let Some(rect) = tiny_skia::Rect::from_xywh(ox + 6.0 * s, oy + 9.0 * s, 14.0 * s, 7.0 * s) {
        pb.push_rect(rect);
    }
    if let Some(path) = pb.finish() {
        // one path filled with the winding rule = the union of the shapes
        c.fill_path(&path, color);
    }
}

/// Vector weather icon (about 28×28) at (ox, oy).
pub fn draw_weather_icon(c: &mut Canvas, ox: f32, oy: f32, code: i64, day: bool) {
    weather_icon(c, ox, oy, 1.0, code, day);
}

/// The same, `s` times bigger.
fn weather_icon(c: &mut Canvas, ox: f32, oy: f32, s: f32, code: i64, day: bool) {
    let sun = Color::rgb(255, 196, 64);
    let moon = Color::rgb(240, 232, 190);
    let cloud = Color::rgb(232, 236, 246);
    let dark = Color::rgb(150, 158, 178);
    if code <= 2 {
        if day {
            for i in 0..8 {
                let a = i as f32 * std::f32::consts::PI / 4.0;
                c.line_cap(
                    ox + (12.0 + 10.0 * a.cos()) * s,
                    oy + (12.0 + 10.0 * a.sin()) * s,
                    ox + (12.0 + 13.0 * a.cos()) * s,
                    oy + (12.0 + 13.0 * a.sin()) * s,
                    2.0 * s,
                    sun,
                    LineCap::Square,
                );
            }
            c.fill_circle(ox + 12.0 * s, oy + 12.0 * s, 7.5 * s, sun);
        } else {
            // crescent: a disc minus a shifted disc, drawn on a layer and composed
            let mut layer = Canvas::new(c.width(), c.height());
            layer.fill_circle(ox + 12.0 * s, oy + 12.0 * s, 9.0 * s, moon);
            if let Some(cut) = PathBuilder::from_circle(ox + 17.0 * s, oy + 8.0 * s, 8.0 * s) {
                let paint = tiny_skia::Paint { anti_alias: true, blend_mode: tiny_skia::BlendMode::Clear, ..Default::default() };
                layer.pixmap_mut().fill_path(&cut, &paint, tiny_skia::FillRule::Winding, tiny_skia::Transform::identity(), None);
            }
            c.draw_canvas(&layer, 0.0, 0.0, 1.0);
        }
    }
    if code >= 1 {
        let small = code <= 2;
        let (cx, cy) = (ox + if small { 6.0 * s } else { 0.0 }, oy + if small { 10.0 } else { 4.0 } * s);
        let color = if code >= 61 || code == 3 { dark.lighter(1.3) } else { cloud };
        draw_cloud(c, cx, cy, if small { 0.85 } else { 1.1 } * s, color);
        let rain = Color::rgb(110, 170, 255);
        if (51..=67).contains(&code) || (80..=82).contains(&code) {
            for i in 0..3 {
                let i = i as f32;
                c.line_cap(cx + (7.0 + i * 6.0) * s, cy + 21.0 * s, cx + (4.0 + i * 6.0) * s, cy + 27.0 * s, 2.0 * s, rain, LineCap::Round);
            }
        }
        if (71..=77).contains(&code) || code == 85 || code == 86 {
            for i in 0..3 {
                c.fill_circle(cx + (6.0 + i as f32 * 7.0) * s, cy + (24.0 + (i % 2) as f32 * 3.0) * s, 1.8 * s, Color::WHITE);
            }
        }
        if code >= 95 {
            let (bx, by) = (cx + 12.0 * s, cy + 18.0 * s);
            let pts = [(0.0, 0.0), (-5.0, 8.0), (-1.0, 8.0), (-4.0, 15.0), (4.0, 5.0), (0.0, 5.0)];
            let poly: Vec<(f32, f32)> = pts.iter().map(|(x, y)| (bx + x * s, by + y * s)).collect();
            c.fill_polygon(&poly, Color::rgb(255, 210, 60));
        }
        if code == 45 || code == 48 {
            for i in 0..2 {
                let y = cy + (21.0 + i as f32 * 5.0) * s;
                c.line_cap(cx + 2.0 * s, y, cx + 26.0 * s, y, 2.0 * s, cloud, LineCap::Round);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::NaiveDate;

    fn at(h: u32, m: u32, s: u32) -> NaiveDateTime {
        NaiveDate::from_ymd_opt(2026, 10, 9).unwrap().and_hms_opt(h, m, s).unwrap()
    }

    #[test]
    fn faces_of_the_user() {
        use crate::ownface::{Design, Layout};
        let bg: Vec<Frame> = [Frame::solid(200, 40, 40), Frame::solid(40, 80, 200)].into();
        for layout in Layout::ALL {
            for (mono, outline, weather) in [(false, true, false), (true, false, false), (false, true, true), (true, false, true)] {
                let d = Design { layout, mono, outline, weather, ..Default::default() };
                let own = face_clock(&d, &bg, 100);
                assert_eq!((own.background.len(), own.speed), (2, 100));
                assert_eq!(own.pictures.iter().any(|p| p.field == field::WEATHER && p.values.len() == 10), weather);
                let items = own.encode(0).config["ItemList"].to_string();
                assert_eq!(items.contains(",52,24,32,4,1,448,FFFFFF,101010,0,") || items.contains(",52,24,32,5,1,448,FFFFFF,101010,0,"), weather);
                if let Some(t) = own.temperature {
                    let over = |p: &&ClockPicture| t.x < p.x + p.w && p.x < t.x + t.font.w && t.y < p.y + p.h && p.y < t.y + t.font.h;
                    assert_eq!(own.pictures.iter().find(over), None, "{layout:?}");
                }
                for p in &own.pictures {
                    assert!(p.w <= 64 && p.h <= 64 && p.x + p.w <= WIDTH as usize && p.y + p.h <= HEIGHT as usize, "{layout:?}: {} {},{} {}x{}", p.field, p.x, p.y, p.w, p.h);
                    assert_eq!(p.values[p.values.len() - 1].pixel(p.x, p.y), [0; 3], "the background shows in the corner");
                }
                let f = &face_frames(&d, &bg, &at(23, 48, 0))[1];
                assert_eq!(f.pixel(0, 127), [40, 80, 200]);
                assert!((0..128).any(|y| (0..160).any(|x| f.pixel(x, y) == [255; 3])));
                if let Ok(dir) = std::env::var("CLOCK_PNG") {
                    std::fs::write(format!("{dir}/face{layout:?}{mono}{weather}.png"), f.png()).unwrap();
                    if let Some(p) = own.pictures.iter().find(|p| p.field == field::WEATHER) {
                        for (i, v) in p.values.iter().enumerate() {
                            std::fs::write(format!("{dir}/sky{layout:?}{mono}{i}.png"), v.png()).unwrap();
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn parts_of_a_face_are_dragged() {
        use crate::ownface::{Design, Layout};
        for layout in Layout::ALL {
            let d = Design { layout, weather: true, ..Default::default() };
            let before = face_places(&d);
            let moved = face_places(&Design { moved: [(0, 0), (0, 0), (-3, 4)], ..d.clone() });
            for (a, b) in before.iter().zip(&moved) {
                let by = if a.part == WEATHER_PART { [-3, 4] } else { [0, 0] };
                let (a, b) = (a.rect, b.rect);
                assert_eq!([b[0] - a[0], b[1] - a[1], b[2], b[3]], [by[0], by[1], a[2], a[3]], "{layout:?}");
            }
            for far in [(-999, -999), (999, 999), (i16::MIN, i16::MAX)] {
                let mut last = [0; 3];
                for size in [40, 70, 100, 160, 400] {
                    let d = Design { moved: [far; 3], size: [size; 3], ..d.clone() };
                    let (sky, degrees) = face_weather(&d).unwrap();
                    assert!(sky.x + sky.w <= degrees.x || degrees.x + degrees.font.w <= sky.x, "{layout:?} {size}");
                    assert!(degrees.font.edge || degrees.plate, "readable on any background");
                    assert_eq!(degrees.font, &DEGREES[match size { 40 => 0, 70 => 1, _ => 2 }]);
                    for p in &face_clock(&d, &[Frame::black()], 100).pictures {
                        assert!(p.w <= 64 && p.h <= 64 && p.x + p.w <= WIDTH as usize && p.y + p.h <= HEIGHT as usize, "{layout:?} {far:?} {size}: field {}", p.field);
                    }
                    for Place { part, rect: [x, y, w, h], size: real } in face_places(&d) {
                        assert!(x >= 0 && y >= 0 && x + w <= WIDTH as i32 && y + h <= HEIGHT as i32, "{layout:?} {far:?} {size}");
                        assert!(x == 0 || x + w == WIDTH as i32, "it reaches the edge");
                        assert!(w * h >= last[part] && real <= size.max(55) + 5, "{layout:?} {size}: {real}");
                        last[part] = w * h;
                    }
                }
            }
        }
    }

    /// Fonts of this computer: `CLOCK_PNG=<folder> cargo test fonts_of_the_system -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn fonts_of_the_system() {
        let t = std::time::Instant::now();
        let list = loop {
            match crate::fonts::families(face_letters) {
                Some(l) => break l,
                None => std::thread::sleep(Duration::from_millis(5)),
            }
        };
        println!("{} fonts in {:?}", list.len(), t.elapsed());
        for name in list {
            for size in [60, 100, 400] {
                let d = crate::ownface::Design { font: name.clone(), size: [size; 3], ..Default::default() };
                for p in &face_clock(&d, &[Frame::black()], 100).pictures {
                    assert!(p.w <= 64 && p.h <= 64 && p.x + p.w <= WIDTH as usize && p.y + p.h <= HEIGHT as usize, "{name} {size}: field {}", p.field);
                }
                if let Ok(dir) = std::env::var("CLOCK_PNG") {
                    std::fs::write(format!("{dir}/font {name} {size}.png"), face_frames(&d, &[Frame::solid(40, 80, 200)], &at(23, 48, 0))[0].png()).unwrap();
                }
            }
        }
        println!("{:?}", t.elapsed());
    }

    #[test]
    fn weather_for_the_speaker() {
        let hours: Vec<String> = (0..168).map(|h| format!("2026-12-{:02}T{:02}:00", 22 + h / 24, h % 24)).collect();
        let day: Vec<i32> = (0..168).map(|h| (6..20).contains(&(h % 24)) as i32).collect();
        let temp: Vec<f64> = (0..168).map(|h| h as f64 - 5.4).collect();
        let v = serde_json::json!({
            "current": {"time": "2026-12-22T05:45", "temperature_2m": -3.6, "weather_code": 3, "is_day": 0},
            "hourly": {"time": hours, "temperature_2m": temp, "weather_code": vec![61; 168], "is_day": day},
        });
        let w = encode_speaker_weather(&v).unwrap();
        assert_eq!(w.now, [0xfc, 13]);
        assert_eq!(w.forecast[..13], [0xea, 0x07, 12, 22, 3, 0, 40, 0xfe, 15, 1, 6, 4, 6]);
        assert_eq!(w.forecast.len(), 90, "as in the official app");
        assert!(encode_speaker_weather(&serde_json::json!({"current": {}})).is_none());
    }

    #[test]
    fn weather_codes() {
        assert_eq!(weather_text(0), "ясно");
        assert_eq!(weather_text(2), "малооблачно");
        assert_eq!(weather_text(3), "пасмурно");
        assert_eq!(weather_text(48), "туман");
        assert_eq!(weather_text(55), "морось");
        assert_eq!(weather_text(63), "дождь");
        assert_eq!(weather_text(75), "снег");
        assert_eq!(weather_text(81), "ливень");
        assert_eq!(weather_text(86), "снегопад");
        assert_eq!(weather_text(99), "гроза");
        assert_eq!(weather_text(10), "");
    }

    #[test]
    fn region_rule() {
        let f = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert_eq!(format_region("Москва", &f(&["Россия", "Москва", "Москва"])), "Россия");
        assert_eq!(format_region("Химки", &f(&["Россия", "Московская область", "городской округ Химки"])), "Россия, Московская область");
        assert_eq!(format_region("X", &f(&["", "A", "A"])), "A");
        let v: serde_json::Value = serde_json::from_str(
            r#"{"results":[{"name":"Астана","latitude":51.18,"longitude":71.45,"country":"Казахстан","admin1":"Астана"}]}"#,
        )
        .unwrap();
        let c = parse_cities(&v);
        assert_eq!(c[0].name, "Астана");
        assert_eq!(c[0].region, "Казахстан");
        assert_eq!(c[0].lat, 51.18);
        assert!(parse_cities(&serde_json::json!({})).is_empty());
    }

    #[test]
    fn forecast_parsing() {
        let v: serde_json::Value = serde_json::from_str(
            r#"{"current":{"temperature_2m":9.5,"weather_code":2,"is_day":0},"daily":{"temperature_2m_max":[14.1],"temperature_2m_min":[5.1]}}"#,
        )
        .unwrap();
        let w = parse_forecast(&v).unwrap();
        assert_eq!((qround(w.temp), w.code, w.is_day, qround(w.tmax), qround(w.tmin)), (10, 2, false, 14, 5));
        assert_eq!(qround(-2.5), -3);
    }

    #[test]
    fn russian_dates() {
        assert_eq!(crate::i18n::date_long(&at(0, 47, 0)), "пятница, 9 октября");
        assert_eq!(crate::i18n::date_short(&at(0, 47, 0)).to_uppercase(), "ПТ, 9 ОКТЯБРЯ");
    }

    #[test]
    fn device_frame_periods() {
        let mut c = Clock::new();
        c.set_style(1);
        // without weather the heartbeat line repeats every 4 s
        assert_eq!(c.minute_frames(at(12, 30, 10)).len(), 4);
        assert_eq!(c.minute_frames(at(12, 30, 59)).len(), 1);
        // «Пиксели» changes every 2 s with the seconds bar: no period
        c.set_style(2);
        assert_eq!(c.minute_frames(at(12, 30, 10)).len(), 50);
        // «Небо» is static within a minute
        c.set_style(0);
        assert_eq!(c.minute_frames(at(12, 30, 10)).len(), 1);
        // «Неон» with weather only blinks the colon: two frames
        c.set_style(1);
        c.set_weather(Some(Weather { temp: 9.5, code: 2, is_day: false, tmax: 14.1, tmin: 5.1 }));
        assert_eq!(c.minute_frames(at(12, 30, 10)).len(), 2);
    }

    use chrono::Datelike;

    /// What the speaker shows at `t`, put together from the pictures like it does.
    fn assembled(own: &SpeakerClock, t: NaiveDateTime) -> Frame {
        let mut rgb = own.background[t.second() as usize % own.background.len()].rgb().to_vec();
        for p in &own.pictures {
            let v = match p.field {
                field::HOUR_TENS => t.hour() / 10,
                field::HOUR_UNITS => t.hour() % 10,
                field::MINUTE_TENS => t.minute() / 10,
                field::MINUTE_UNITS => t.minute() % 10,
                field::DAY_TENS => t.day() / 10,
                field::DAY_UNITS => t.day() % 10,
                field::MONTH => t.month0(),
                field::WEEKDAY => t.weekday().num_days_from_sunday(),
                f => panic!("field {f}"),
            };
            for (y, x) in (p.y..p.y + p.h).flat_map(|y| (p.x..p.x + p.w).map(move |x| (y, x))) {
                let at = (y * WIDTH as usize + x) * 3;
                rgb[at..at + 3].copy_from_slice(&p.values[v as usize].pixel(x, y));
            }
        }
        Frame::from_rgb(rgb)
    }

    #[test]
    fn speaker_clock_looks_like_the_face() {
        for style in 0..3 {
            let mut c = Clock::new();
            c.set_style(style);
            let t = at(23, 48, 0);
            let own = c.own_clock(t);
            for p in &own.pictures {
                assert!(p.w <= 64 && p.h <= 64 && p.x + p.w <= WIDTH as usize, "{style}: field {}", p.field);
            }
            let (ours, face) = (assembled(&own, t), c.frame_at(t));
            if let Ok(dir) = std::env::var("CLOCK_PNG") {
                std::fs::write(format!("{dir}/own{style}.png"), ours.png()).unwrap();
                std::fs::write(format!("{dir}/face{style}.png"), face.png()).unwrap();
            }
            // the date may sit a few pixels aside, the digits of the LED face may not
            if style == 2 {
                for (y, x) in (0..70).flat_map(|y| (0..WIDTH as usize).map(move |x| (y, x))) {
                    assert_eq!(ours.pixel(x, y), face.pixel(x, y), "{x},{y}");
                }
            }
        }
    }

    #[test]
    fn device_key_changes_per_minute() {
        let c = Clock::new();
        assert_eq!(c.device_key(at(1, 2, 3)), c.device_key(at(1, 2, 59)));
        assert_ne!(c.device_key(at(1, 2, 3)), c.device_key(at(1, 3, 0)));
    }

    #[test]
    fn native_clock_runs_by_itself() {
        let mut c = Clock::new();
        let t = |h| at(h, 5, 0).and_local_timezone(Local).unwrap();
        let key = c.native_key(&t(10));
        assert_eq!(key, c.native_key(&t(22)));
        assert_ne!(key, c.native_key(&(t(10) + ChronoDuration::days(1))));
        c.set_style(2);
        assert_ne!(key, c.native_key(&t(10)));
    }
}
