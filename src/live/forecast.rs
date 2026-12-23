//! «Weather» (`weather`): now and the next five days, for the city chosen in the clock.

use super::clock::{draw_weather_icon, forecast_json, parse_forecast, qround, saved_city, weather_text, Weather, WEATHER_EVERY};
use super::{City, LiveMode, ModeCx, ModeMsg, ModeView};
use crate::canvas::{Align, Canvas, r};
use crate::color::Color;
use crate::fonts::FontSpec;
use crate::frame::Frame;
use chrono::NaiveDate;
use std::time::Duration;

/// Also notices another city chosen in the clock.
const TICK: Duration = Duration::from_secs(2);
const RETRY_TICKS: u32 = 30;
const DAYS: usize = 5;

#[derive(Clone, Debug, PartialEq)]
pub struct Day {
    pub date: NaiveDate,
    pub code: i64,
    pub tmax: f64,
    pub tmin: f64,
}

struct Reply {
    city: City,
    result: Result<(Weather, Vec<Day>), String>,
}

#[derive(Default)]
pub struct Forecast {
    city: Option<City>,
    data: Option<(Weather, Vec<Day>)>,
    /// ticks until the next request
    wait: u32,
}

/// The days after today.
pub fn parse_days(v: &serde_json::Value) -> Vec<Day> {
    let list = |k: &str| v.get("daily").and_then(|d| d.get(k)).and_then(|a| a.as_array()).cloned().unwrap_or_default();
    let (dates, codes, max, min) = (list("time"), list("weather_code"), list("temperature_2m_max"), list("temperature_2m_min"));
    dates
        .iter()
        .zip(codes)
        .zip(max.iter().zip(&min))
        .skip(1)
        .filter_map(|((date, code), (max, min))| {
            Some(Day { date: date.as_str()?.parse().ok()?, code: code.as_f64()? as i64, tmax: max.as_f64()?, tmin: min.as_f64()? })
        })
        .take(DAYS)
        .collect()
}

impl Forecast {
    /// WMO code of the weather now.
    pub(super) fn code(&self) -> Option<i64> {
        self.data.as_ref().map(|d| d.0.code)
    }

    fn fetch(&mut self, cx: &mut ModeCx) {
        self.wait = RETRY_TICKS;
        let Some(city) = self.city.clone() else { return };
        let http = cx.http().clone();
        cx.spawn(async move {
            let result = forecast_json(&http, city.lat, city.lon, "weather_code,temperature_2m_max,temperature_2m_min", DAYS + 1).await.and_then(|v| {
                let now = parse_forecast(&v).ok_or_else(|| tr!("clock.error.reply").to_string())?;
                Ok((now, parse_days(&v)))
            });
            Box::new(Reply { city, result }) as ModeMsg
        });
    }

    fn check_city(&mut self, cx: &mut ModeCx) {
        let city = saved_city(cx.settings);
        if city != self.city || city.is_none() {
            self.city = city;
            self.data = None;
            self.fetch(cx);
            if self.city.is_none() {
                cx.set_status(tr!("clock.status.no_city"));
            }
        }
    }

    pub fn frame(&self) -> Frame {
        let mut c = Canvas::device();
        let Some((now, days)) = &self.data else {
            c.vgradient(0.0, 0.0, 160.0, 128.0, Color::hex(0x1c4080), Color::hex(0x4a76ba));
            draw_weather_icon(&mut c, 66.0, 34.0, 2, true);
            let text = if self.city.is_some() { "…" } else { tr!("weather.no_city") };
            let font = FontSpec::sans(11.0);
            c.text(r(0.0, 72.0, 160.0, 16.0), Align::CENTER, &Canvas::elide(text, font, 156.0), font, Color::WHITE);
            return c.to_frame();
        };
        let (top, bottom) = match (now.is_day, now.code) {
            (false, _) => (0x0a0e24, 0x1e224a),
            (true, 0..=2) => (0x1c5aa8, 0x5a96d8),
            _ => (0x34465e, 0x64788e),
        };
        c.vgradient(0.0, 0.0, 160.0, 128.0, Color::hex(top), Color::hex(bottom));
        let (small, pale) = (FontSpec::sans(10.0), Color::hex(0xdce6fa));
        let (warm, cold) = (Color::hex(0xffd2aa), Color::hex(0xb4d2ff));
        draw_weather_icon(&mut c, 8.0, 9.0, now.code, now.is_day);
        c.text(r(42.0, 6.0, 64.0, 34.0), Align::LEFT, &format!("{}°", qround(now.temp)), FontSpec::bold(30.0), Color::WHITE);
        c.text(r(106.0, 9.0, 48.0, 14.0), Align::RIGHT, &format!("↑{}°", qround(now.tmax)), small, warm);
        c.text(r(106.0, 24.0, 48.0, 14.0), Align::RIGHT, &format!("↓{}°", qround(now.tmin)), small, cold);
        let name = self.city.as_ref().map(|c| c.name.as_str()).unwrap_or("");
        let line = format!("{name} · {}", weather_text(now.code));
        c.text(r(8.0, 42.0, 146.0, 14.0), Align::LEFT, &Canvas::elide(&line, small, 146.0), small, pale);
        c.fill_rect(0.0, 59.0, 160.0, 69.0, Color::BLACK.with_alpha(60));
        for (i, d) in days.iter().enumerate() {
            let x = i as f32 * 32.0;
            let day = d.date.and_hms_opt(0, 0, 0).map(|t| crate::i18n::format_date(&t, "%a")).unwrap_or_default();
            c.text(r(x, 61.0, 32.0, 13.0), Align::CENTER, &Canvas::elide(&day, small, 31.0), small, pale);
            let mut icon = Canvas::new(32, 36);
            draw_weather_icon(&mut icon, 3.0, 3.0, d.code, true);
            let icon = image::imageops::resize(&icon.to_image(), 26, 29, image::imageops::FilterType::Triangle);
            c.draw_canvas(&Canvas::from_image(&icon), x + 3.0, 74.0, 1.0);
            c.text(r(x, 102.0, 32.0, 13.0), Align::CENTER, &format!("{}°", qround(d.tmax)), FontSpec::bold(10.0), warm);
            c.text(r(x, 113.0, 32.0, 13.0), Align::CENTER, &format!("{}°", qround(d.tmin)), small, cold);
        }
        c.to_frame()
    }
}

impl LiveMode for Forecast {
    fn id(&self) -> &'static str {
        "weather"
    }
    fn title(&self) -> &'static str {
        tr!("weather.title")
    }
    fn subtitle(&self) -> &'static str {
        tr!("weather.subtitle")
    }
    fn icon(&self) -> &'static str {
        "sun"
    }

    fn start(&mut self, cx: &mut ModeCx) {
        // the last forecast stays until the new one comes
        self.wait = 0;
        self.check_city(cx);
        if self.wait == 0 {
            self.fetch(cx);
        }
        cx.timer(TICK, 0);
    }

    fn render(&mut self, cx: &mut ModeCx) {
        cx.publish(self.frame());
    }

    fn on_timer(&mut self, cx: &mut ModeCx, _token: u64) {
        cx.timer(TICK, 0);
        self.check_city(cx);
        self.wait = self.wait.saturating_sub(1);
        if self.wait == 0 {
            self.fetch(cx);
        }
        self.render(cx);
    }

    fn on_message(&mut self, cx: &mut ModeCx, msg: ModeMsg) {
        let Ok(reply) = msg.downcast::<Reply>() else { return };
        if self.city.as_ref() != Some(&reply.city) {
            return; // of the city before
        }
        match reply.result {
            Ok((now, days)) => {
                let time = crate::i18n::time_hm(&cx.now());
                cx.set_status(tr!("clock.status.weather", city = reply.city.name, temp = qround(now.temp), sky = weather_text(now.code), time = time));
                self.data = Some((now, days));
                self.wait = (WEATHER_EVERY.as_secs() / TICK.as_secs()) as u32;
                self.render(cx);
            }
            Err(e) => cx.set_status(tr!("clock.status.weather_error", error = e)),
        }
    }

    fn view(&self) -> ModeView {
        ModeView::Weather
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn reply() -> serde_json::Value {
        serde_json::json!({
            "current": {"temperature_2m": 21.4, "weather_code": 1, "is_day": 1},
            "daily": {
                "time": ["2026-12-23", "2026-12-24", "2026-12-25", "2026-12-26", "2026-12-27", "2026-12-28"],
                "weather_code": [1, 0, 3, 63, 95, 73],
                "temperature_2m_max": [25.0, 31.2, 28.0, 19.5, null, -4.0],
                "temperature_2m_min": [14.0, 17.6, 16.0, 12.0, 11.0, -12.0]
            }
        })
    }

    #[test]
    fn days_after_today() {
        let days = parse_days(&reply());
        // the day without a value is left out
        assert_eq!(days.iter().map(|d| (d.date.to_string(), d.code, qround(d.tmax))).collect::<Vec<_>>(), [
            ("2026-12-24".to_string(), 0, 31),
            ("2026-12-25".to_string(), 3, 28),
            ("2026-12-26".to_string(), 63, 20),
            ("2026-12-28".to_string(), 73, -4),
        ]);
        assert!(parse_days(&serde_json::json!({})).is_empty());
    }

    /// `MINITOO_OUT=<folder> cargo test pictures_of -- --ignored`
    #[test]
    #[ignore]
    fn pictures_of_the_weather() {
        let mut v = reply();
        v["daily"]["temperature_2m_max"][4] = 22.into();
        let city = City { name: "Buenos Aires".into(), ..Default::default() };
        let f = Forecast { city: Some(city), data: Some((parse_forecast(&v).unwrap(), parse_days(&v))), wait: 1 };
        f.frame().to_image().save(std::path::Path::new(&std::env::var("MINITOO_OUT").unwrap()).join("weather.png")).unwrap();
    }
}
