//! The city of the weather, kept by the clock for all modes and faces.

use super::area;
use crate::api::Command;
use crate::live::{City, ClockView, ModeCommand, ModeView};
use crate::ui::pixel::PixStyle;
use crate::ui::theme::pal;
use crate::ui::widgets::{self as w, Field, Key};
use crate::ui::{Cx, SETTINGS_PAGE};
use egui::{Id, Sense, Ui, Rect, vec2};
use std::time::{Duration, Instant};

#[derive(Default)]
pub struct State {
    query: String,
    typed: Option<Instant>,
    sent: String,
    focus: Option<usize>,
}

fn send(cx: &Cx, c: ModeCommand) {
    cx.send(Command::Mode("clock".into(), c));
}

/// The city with a key at its right; true when it is pressed.
fn current(ui: &mut Ui, v: &ClockView, key: Option<Key>) -> bool {
    let p = pal();
    w::row(ui, 34.0, 8.0, |ui| {
        w::pixel_icon(ui, "location", 2, p.text, Some(p.accent));
        let region = v.city.as_ref().map(|c| c.region.as_str()).filter(|r| !r.is_empty());
        let cw = ui.available_width() - key.as_ref().map_or(0.0, |k| k.size(ui).x + 8.0);
        w::col(ui, cw.max(60.0), if region.is_some() { 29.0 } else { 15.0 }, |ui| {
            match &v.city {
                Some(c) => w::pixel_text(ui, &c.name, PixStyle::new(12), p.text),
                None => w::pixel_text(ui, tr!("modes.clock.no_city"), PixStyle::new(12), p.text_dim),
            };
            if let Some(r) = region {
                w::text(ui, r, w::font(11.0), p.text_dim);
            }
        });
        key.is_some_and(|k| w::right(ui, |ui| k.show(ui).clicked()))
    })
}

/// In the modes with weather: which city, and the way to change it.
pub fn line(ui: &mut Ui, cx: &mut Cx, v: &ClockView) {
    if current(ui, v, Some(Key::new(tr!("modes.clock.choose_city")).icon("settings").flat())) {
        cx.go = Some(SETTINGS_PAGE);
    }
}

pub fn view(cx: &Cx) -> Option<ClockView> {
    cx.snap.modes.iter().find_map(|m| if let ModeView::Clock(v) = &m.view { Some(v.clone()) } else { None })
}

pub fn show(ui: &mut Ui, cx: &mut Cx, st: &mut State) {
    let Some(v) = &view(cx) else { return };
    let p = pal();
    if current(ui, v, v.city.is_some().then(|| Key::new(tr!("modes.clock.remove_weather")).icon("close").flat())) {
        send(cx, ModeCommand::ClockClearCity);
    }

    // search with live results
    let field_id = Id::new("city-search");
    let busy = v.searching;
    let mut field_resp = None;
    w::row(ui, 32.0, 8.0, |ui| {
        let width = ui.available_width() - if busy { 38.0 } else { 0.0 };
        let hint = if v.city.is_some() { tr!("modes.clock.search_other") } else { tr!("modes.clock.search_hint") };
        let r = w::text_field(ui, &mut st.query, Field { hint, width, id: Some(field_id), ..Default::default() });
        if busy {
            w::busy(ui);
        }
        field_resp = Some(r);
    });
    let r = field_resp.unwrap();
    if r.changed() {
        st.typed = Some(Instant::now());
        st.focus = None;
    }
    if let Some(t) = st.typed {
        if t.elapsed() >= Duration::from_millis(300) {
            st.typed = None;
            if st.query != st.sent {
                st.sent = st.query.clone();
                send(cx, ModeCommand::ClockSearch(st.query.trim().to_string()));
            }
        } else {
            ui.ctx().request_repaint_after(Duration::from_millis(300) - t.elapsed());
        }
    }
    let pick = |cx: &Cx, st: &mut State, c: &City| {
        send(cx, ModeCommand::ClockPickCity(c.clone()));
        st.query.clear();
        st.sent.clear();
        st.focus = None;
    };
    if w::submitted(ui, &r) && !v.results.is_empty() {
        pick(cx, st, &v.results[0]);
    }
    if r.has_focus() && ui.input(|i| i.key_pressed(egui::Key::ArrowDown)) && !v.results.is_empty() {
        st.focus = Some(0);
        r.surrender_focus();
    }
    if let Some(i) = st.focus {
        let n = v.results.len();
        if n == 0 {
            st.focus = None;
        } else {
            let (down, up, enter, esc) = ui.input(|inp| {
                (inp.key_pressed(egui::Key::ArrowDown), inp.key_pressed(egui::Key::ArrowUp), inp.key_pressed(egui::Key::Enter), inp.key_pressed(egui::Key::Escape))
            });
            if down {
                st.focus = Some((i + 1).min(n - 1));
            } else if up {
                if i == 0 {
                    st.focus = None;
                    ui.memory_mut(|m| m.request_focus(field_id));
                } else {
                    st.focus = Some(i - 1);
                }
            } else if enter {
                let c = v.results[i.min(n - 1)].clone();
                pick(cx, st, &c);
            } else if esc {
                st.focus = None;
            }
        }
    }
    let typed_pending = st.typed.is_some();
    let show_results = !v.results.is_empty() || (st.query.chars().count() >= 2 && !busy && !typed_pending);
    if show_results && !st.query.is_empty() || !v.results.is_empty() {
        let width = ui.available_width();
        let nothing = tr!("modes.clock.nothing_found");
        let nothing_h = w::galley_wrapped(ui, nothing, w::font(13.0), p.text_dim, width - 24.0).size().y;
        let h = if v.results.is_empty() { nothing_h + 16.0 } else { v.results.len() as f32 * 32.0 } + 8.0;
        let (rect, _) = ui.allocate_exact_size(vec2(width, h), Sense::hover());
        w::well(ui.painter(), rect, 6.0, false);
        let inner = rect.shrink(4.0);
        let mut picked = None;
        area(ui, inner, |ui| {
            ui.spacing_mut().item_spacing.y = 0.0;
            if v.results.is_empty() {
                let r = Rect::from_min_size(inner.min + vec2(8.0, 8.0), vec2(inner.width() - 16.0, nothing_h));
                area(ui, r, |ui| w::para(ui, nothing, w::font(13.0), p.text_dim));
            }
            for (i, c) in v.results.iter().enumerate() {
                let label = if c.region.is_empty() { c.name.clone() } else { format!("{}  ·  {}", c.name, c.region) };
                if w::item_row(ui, &label, st.focus == Some(i), inner.width()).clicked() {
                    picked = Some(c.clone());
                }
            }
        });
        if let Some(c) = picked {
            pick(cx, st, &c);
        }
    }
    if let Some(e) = &v.search_error {
        w::para(ui, e, w::font(13.0), p.danger);
    }
    w::hint_small(ui, tr!("modes.clock.weather_hint"), 11.0);
}
