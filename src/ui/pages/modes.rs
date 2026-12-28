//! «Режимы» (§16.9): rotation, the list of modes with live thumbnails, the selected mode's
//! card and its settings (§8.x), desktop notifications.

use super::{area, city};
use crate::api::{Builtin, GAME_KEYS, SYSTEM_EVENTS, VOLUME_MAX, is_leaving, AppRule, Until, Command, DisplayMode, ModeInfo};
use crate::live::{STUDIO, AtmosphereView, ClaudeStatsView, ClockView, GithubView, LyricsView, ModeCommand, ModeView, NowPlayingView, PomodoroView, RetroView, RunState, ScoreView, TimerView, VisualizerView, WaterView, dice, nowplaying, tools, water};
use crate::ui::Cx;
use crate::ui::device_panel::Debounce;
use crate::ui::pixel::{self, PixStyle};
use crate::ui::textures;
use crate::ui::theme::{WHITE, pal};
use crate::ui::widgets::{self as w, Field, Key, Spin};
use egui::{Align, Layout, Rect, Sense, Ui, UiBuilder, pos2, vec2};

#[derive(Clone, Copy, PartialEq)]
pub enum Kind {
    /// what only informs, with the rotation
    Studio,
    Interactive,
    /// what happens by itself: notifications and rules
    Rules,
}

impl Kind {
    fn has(self, id: &str) -> bool {
        match self {
            Kind::Studio => STUDIO.contains(&id),
            Kind::Interactive => !STUDIO.contains(&id),
            Kind::Rules => false,
        }
    }
}

#[derive(Default)]
pub struct State {
    selected: Option<String>,
    away: Debounce,
    night: Debounce,
    repo_input: String,
    token_input: String,
    ignore_input: Option<String>,
    line_input: String,
    /// game keys held down on the keyboard, by position in `GAME_KEYS`
    held: [bool; 6],
}

const NOTIFY: &str = "notify";
const RULES: &str = "rules";
const SYSTEM: &str = "system";
const LOCK: &str = "lock";
const NIGHT: &str = "night";
/// What the speaker runs by itself, after the modes of the app.
const METER: &str = "meter";
const GAMES: &str = "games";
/// room for the scroll bar beside the rows
const SCROLL_LANE: f32 = 12.0;

pub fn icon_of(id: &str) -> &'static str {
    match id {
        "clock" | "stopwatch" | "countdown" => "clock",
        "weather" => "sun",
        "atmosphere" => "moon",
        "terminal" | crate::live::ALONE => "terminal",
        "shelter" => "shelter",
        "neon" => "city",
        "bonfire" => "flame",
        "codec" => "radio",
        "inventory" => "case",
        "window" => "window",
        "blocks" => "blocks",
        "aquarium" => "fish",
        "pet" => "paw",
        "vinyl" => "disc",
        "lyrics" => "text",
        "water" => "drop",
        "dice" => "dice",
        "sysmon" => "sysmon",
        "nowplaying" => "music",
        "pomodoro" => "timer",
        "scoreboard" => "star",
        "claudestats" => "sparkle",
        "github" => "branch",
        "visualizer" => "wave",
        RULES => "screen",
        SYSTEM => "power",
        LOCK => "eye_off",
        NIGHT => "moon",
        METER => "wave",
        GAMES => "game",
        _ => "bell",
    }
}

fn mmss(sec: u32) -> String {
    format!("{}:{:02}", sec / 60, sec % 60)
}

fn rotation_box(ui: &mut Ui, cx: &mut Cx) {
    let p = pal();
    let rot = &cx.snap.rotation;
    let cycling = rot.running && rot.checked > 1;
    w::panel_ex(ui, [12.0, 12.0, 12.0, 15.0], None, 0.0, |ui| {
        ui.spacing_mut().item_spacing.y = 8.0;
        w::row(ui, 33.0, 6.0, |ui| {
            let c = if rot.running { p.accent_text } else { p.text };
            w::pixel_icon(ui, "refresh", 1, c, None);
            w::pixel_text(ui, tr!("modes.rotation.title"), PixStyle::new(12), c);
            w::right(ui, |ui| {
                let fmt = |v: i64| tr!("modes.rotation.interval_value", v = v);
                let before = ui.cursor().right();
                if let Some(v) = Spin::new("rot-interval", rot.interval as i64, 10, 600).step(5).width(124.0).fmt(&fmt).show(ui) {
                    cx.send(Command::SetRotationInterval(v as u32));
                }
                let r = Rect::from_min_max(pos2(ui.cursor().right(), ui.min_rect().top()), pos2(before, ui.min_rect().bottom()));
                let resp = ui.interact(r, ui.id().with("rot-tip"), Sense::hover());
                w::tip(resp, tr!("modes.rotation.interval_tip"));
            });
        });
        w::row(ui, 33.0, 6.0, |ui| {
            let next_w = if cycling { 40.0 + 6.0 } else { 0.0 };
            let key = Key::new(if rot.running { tr!("modes.rotation.running") } else { tr!("modes.rotation.start") })
                .icon(if rot.running { "check" } else { "play" })
                .accent(!rot.running)
                .checked(rot.running)
                .enabled(rot.running || rot.checked > 0)
                .width(ui.available_width() - next_w)
                .tip(if rot.running { tr!("modes.rotation.stop_tip") } else { tr!("modes.rotation.start_tip") });
            if key.show(ui).clicked() {
                cx.send(if rot.running { Command::StopRotation } else { Command::StartRotation });
            }
            if cycling && Key::icon_only("next").tip(tr!("modes.rotation.next_tip")).show(ui).clicked() {
                cx.send(Command::RotationNext);
            }
        });
        if cycling {
            let w_ = ui.available_width();
            w::progress(ui, rot.progress.clamp(0.0, 1.0), w_, if rot.paused { p.text_dim } else { p.accent });
        }
        let text = if rot.checked == 0 {
            tr!("modes.rotation.hint_none").to_string()
        } else if !rot.running {
            if rot.checked == 1 {
                tr!("modes.rotation.hint_one").into()
            } else {
                trn!("modes.rotation.hint_checked", rot.checked)
            }
        } else if rot.checked == 1 {
            tr!("modes.rotation.hint_one_running").into()
        } else if rot.paused {
            tr!("modes.rotation.hint_paused").into()
        } else {
            tr!("modes.rotation.hint_next", title = rot.next_title, time = mmss(rot.seconds_left))
        };
        w::hint_small(ui, &text, 11.0);
    });
}

struct RowData<'a> {
    id: &'a str,
    title: &'a str,
    status: String,
    mode: Option<&'a ModeInfo>,
    live: bool,
}

/// One row of the list; returns (row clicked, rotation box clicked).
fn mode_row(ui: &mut Ui, cx: &mut Cx, d: &RowData, current: bool) -> (bool, bool) {
    let p = pal();
    let width = ui.available_width();
    let (rect, _) = ui.allocate_exact_size(vec2(width, 66.0), Sense::hover());
    let id = ui.id().with(("mode-row", d.id));
    let resp = ui.interact(rect, id, Sense::click()).on_hover_cursor(egui::CursorIcon::PointingHand);
    let painter = ui.painter().clone();
    if current {
        painter.rect_filled(rect, 8, p.selection);
        painter.rect_filled(Rect::from_min_size(rect.min + vec2(0.0, 10.0), vec2(3.0, rect.height() - 20.0)), 1, p.accent);
    } else if resp.hovered() {
        painter.rect_filled(rect, 8, p.hover);
    }
    let thumb = Rect::from_min_size(pos2(rect.left() + 8.0, rect.center().y - 27.0), vec2(66.0, 54.0));
    if let Some(m) = d.mode {
        let (_, size) = w::screen_size(0.35);
        let glass = w::paint_screen_frame(&painter, thumb.center() - size / 2.0, 0.35, d.live, false);
        if let Some(f) = &m.frame {
            let tex = cx.tex.frame(ui.ctx(), &format!("mode/{}", m.id), f, glass);
            w::paint_texture(&painter, glass, tex, WHITE);
        }
        if d.live {
            let lr = Rect::from_min_size(pos2(thumb.right() - 7.0, thumb.top() - 1.0), vec2(8.0, 8.0));
            w::paint_led(&painter, lr, p.accent, true, 1.0);
            w::tip(ui.interact(lr.expand(2.0), id.with("led"), Sense::hover()), tr!("modes.row.live_tip"));
        }
    } else {
        pixel::paint_icon_centered(&painter, thumb.center(), icon_of(d.id), 3, p.text, None);
    }
    let rotatable = d.mode.is_some() && STUDIO.contains(&d.id);
    let check_rect = Rect::from_min_size(pos2(rect.right() - 4.0 - 28.0, rect.center().y - 14.0), vec2(28.0, 28.0));
    let tx = thumb.right() + 10.0;
    let text_right = if rotatable { check_rect.left() - 6.0 } else { rect.right() - 6.0 };
    let tw = (text_right - tx).max(20.0);
    let st = PixStyle::new(12);
    let th = st.height(d.title);
    let status = w::galley_elided(ui, &d.status, w::font(11.0), p.text_dim, tw);
    let col_h = th + 3.0 + status.size().y;
    let top = rect.center().y - col_h / 2.0;
    let fg = if current { p.accent_text } else { p.text };
    pixel::paint_icon(&painter, pos2(tx, top + th / 2.0 - 6.0), icon_of(d.id), 1, if current { p.accent_text } else { p.text_dim }, None);
    pixel::paint_text(&painter, pos2(tx + 18.0, top), &st.elide(d.title, tw - 18.0), &st, fg);
    painter.galley(pos2(tx, top + th + 3.0), status, p.text_dim);
    let mut toggled = false;
    if let Some(m) = d.mode.filter(|_| rotatable) {
        let cresp = ui.interact(check_rect, id.with("rot"), Sense::click());
        let b = Rect::from_min_size(check_rect.center() - vec2(10.0, 10.0), vec2(20.0, 20.0));
        let line = if m.in_rotation {
            p.accent_edge
        } else if cresp.hovered() {
            p.text_dim
        } else {
            p.well_line
        };
        w::paint_well(&painter, b, 4.0, false, if m.in_rotation { p.accent } else { p.well }, line);
        if m.in_rotation {
            pixel::paint_icon(&painter, b.center() - vec2(6.0, 6.0), "check", 1, WHITE, None);
        }
        let cresp = w::tip(cresp, if m.in_rotation { tr!("modes.row.rotation_remove") } else { tr!("modes.row.rotation_add") });
        toggled = cresp.clicked();
    }
    (resp.clicked() && !toggled, toggled)
}

/// The notifications and the rules: compact rows.
fn overlays_box(ui: &mut Ui, cx: &mut Cx, st: &mut State, selected: &str) {
    let p = pal();
    let snap = cx.snap;
    let n = &snap.notify;
    let notify = if n.enabled { tr!("modes.notify.status_on", sec = n.duration) } else { tr!("modes.notify.status_off").into() };
    let mut rows = vec![(NOTIFY, tr!("modes.notify.title"), notify)];
    if cfg!(desktop) {
        for (id, title, n) in [(RULES, tr!("modes.rules.title"), snap.rules.list.len()), (SYSTEM, tr!("modes.system.title"), snap.rules.system.len())] {
            rows.push((id, title, if n == 0 { tr!("modes.rules.none").into() } else { trn!("modes.rules.count", n) }));
        }
    }
    let off = || tr!("modes.auto.off").to_string();
    let (d, night) = (&snap.device, &snap.night);
    rows.push((NIGHT, tr!("device_page.night.title"), if night.enabled { format!("{}–{}", hhmm(night.from), hhmm(night.to)) } else { off() }));
    rows.push((LOCK, tr!("modes.lock.title"), if d.away_enabled { format!("{}%", d.away_brightness) } else { off() }));
    w::panel_ex(ui, [6.0, 6.0, 6.0, 9.0], None, 0.0, |ui| {
        ui.spacing_mut().item_spacing.y = 2.0;
        for (id, title, status) in rows {
            let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 34.0), Sense::click());
            let resp = resp.on_hover_cursor(egui::CursorIcon::PointingHand);
            let painter = ui.painter().clone();
            let current = selected == id;
            if current {
                painter.rect_filled(rect, 8, p.selection);
                painter.rect_filled(Rect::from_min_size(rect.min + vec2(0.0, 7.0), vec2(3.0, rect.height() - 14.0)), 1, p.accent);
            } else if resp.hovered() {
                painter.rect_filled(rect, 8, p.hover);
            }
            let style = PixStyle::new(12);
            let color = if current { p.accent_text } else { p.text };
            pixel::paint_icon(&painter, pos2(rect.left() + 12.0, rect.center().y - 6.0), icon_of(id), 1, color, None);
            pixel::paint_text(&painter, pos2(rect.left() + 32.0, rect.center().y - style.height(title) / 2.0), title, &style, color);
            let g = w::galley_elided(ui, &status, w::font(11.0), p.text_dim, (rect.width() - 50.0 - style.measure(title).x).clamp(20.0, 110.0));
            painter.galley(pos2(rect.right() - 10.0 - g.size().x, rect.center().y - g.size().y / 2.0), g, p.text_dim);
            if resp.clicked() {
                st.selected = Some(id.to_string());
            }
        }
    });
}

fn mode_list(ui: &mut Ui, cx: &mut Cx, st: &mut State, kind: Kind, selected: &str, rect: Rect) {
    w::paint_panel(ui.painter(), rect);
    let inner = Rect::from_min_max(rect.min + vec2(6.0, 6.0), rect.max - vec2(6.0, 9.0));
    let snap = cx.snap;
    area(ui, inner, |ui| {
        egui::ScrollArea::vertical().id_salt("mode-list").auto_shrink([false, false]).show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 2.0;
            // the scroll bar has its own lane, as on the other pages
            let modes = || snap.modes.iter().filter(|m| kind.has(m.id));
            if ui.available_height() < (modes().count() + 2) as f32 * 68.0 {
                ui.set_max_width(ui.available_width() - SCROLL_LANE);
            }
            for m in modes() {
                let live = snap.mode == DisplayMode::Live && snap.live_on_device == Some(m.id);
                let d = RowData { id: m.id, title: m.title, status: m.status.clone(), mode: Some(m), live };
                let (clicked, toggled) = mode_row(ui, cx, &d, selected == m.id);
                if clicked {
                    st.selected = Some(m.id.to_string());
                }
                if toggled {
                    cx.send(Command::SetRotationMember(m.id.to_string(), !m.in_rotation));
                }
            }
            if kind == Kind::Interactive {
                for (id, title, status) in [(METER, tr!("device_page.builtin.noise_meter"), tr!("modes.meter.status")), (GAMES, tr!("modes.games.title"), tr!("modes.games.status"))] {
                    let d = RowData { id, title, status: status.into(), mode: None, live: false };
                    if mode_row(ui, cx, &d, selected == id).0 {
                        st.selected = Some(id.to_string());
                    }
                }
            }
        });
    });
}

fn mode_card(ui: &mut Ui, cx: &mut Cx, m: &ModeInfo) {
    let p = pal();
    let snap = cx.snap;
    let on_device = snap.mode == DisplayMode::Live && snap.live_on_device == Some(m.id);
    let rotating = snap.rotation.running;
    w::panel_ex(ui, [18.0, 18.0, 18.0, 21.0], None, 0.0, |ui| {
        ui.spacing_mut().item_spacing.y = 8.0;
        let width = ui.available_width();
        let factor = (((width - 16.0) / 160.0 * 4.0).floor() / 4.0).clamp(1.0, 2.0);
        let two_cols = width >= 600.0;
        let (_, fs) = w::screen_size(factor);
        let draw_screen = |ui: &mut Ui, cx: &mut Cx| {
            let (rect, _) = ui.allocate_exact_size(vec2(if two_cols { fs.x } else { width }, fs.y), Sense::hover());
            let glass = w::paint_screen_frame(ui.painter(), pos2(rect.center().x - fs.x / 2.0, rect.top()), factor, on_device, false);
            let playing = match &m.view {
                ModeView::Atmosphere(AtmosphereView { anim, .. }) | ModeView::NowPlaying(NowPlayingView { anim, .. }) | ModeView::Loop(anim) | ModeView::Retro(RetroView { anim, .. }) => textures::anim_frame(ui.ctx(), anim).map(|(_, f)| f),
                _ => None,
            };
            if let Some(f) = playing.or(m.frame.as_ref()) {
                let tex = cx.tex.frame(ui.ctx(), &format!("mode/{}/big", m.id), f, glass);
                w::paint_texture(ui.painter(), glass, tex, WHITE);
            }
        };
        let info = |ui: &mut Ui, cx: &mut Cx| {
            ui.spacing_mut().item_spacing.y = 8.0;
            w::row(ui, 28.0, 10.0, |ui| {
                w::pixel_icon(ui, icon_of(m.id), 2, p.text, Some(p.accent));
                w::pixel_text(ui, m.title, PixStyle::new(12).zoom(2), p.text);
            });
            w::para(ui, m.subtitle, w::font(13.0), p.text_dim);
            if !m.status.is_empty() {
                w::para(ui, &m.status, w::font(13.0), p.text);
            }
            ui.add_space(6.0);
            let text = if on_device {
                if rotating { tr!("modes.card.on_device_rotating") } else { tr!("modes.card.on_device") }
            } else if rotating {
                tr!("modes.card.show_only")
            } else {
                tr!("modes.card.show")
            };
            let key = Key::new(text).icon(if on_device { "check" } else { "send" }).accent(!on_device).checked(on_device).height(42.0).width(ui.available_width());
            if key.show(ui).clicked() && !on_device {
                cx.send(Command::ShowLive(m.id.to_string()));
            }
            let hint = if rotating && !on_device {
                tr!("modes.card.hint_rotating").to_string()
            } else if on_device {
                (if rotating { tr!("modes.card.hint_on_device_rotation") } else { tr!("modes.card.hint_on_device_mode") }).to_string()
            } else {
                tr!("modes.card.hint_preview").to_string()
            };
            w::hint_small(ui, &hint, 11.0);
        };
        if two_cols {
            ui.horizontal_top(|ui| {
                ui.spacing_mut().item_spacing.x = 22.0;
                draw_screen(ui, cx);
                ui.vertical(|ui| info(ui, cx));
            });
        } else {
            ui.spacing_mut().item_spacing.y = 16.0;
            draw_screen(ui, cx);
            ui.vertical(|ui| info(ui, cx));
        }
    });
}

// ---------------------------------------------------------------------- per-mode settings

fn send_mode(cx: &Cx, id: &str, c: ModeCommand) {
    cx.send(Command::Mode(id.to_string(), c));
}

fn clock_settings(ui: &mut Ui, cx: &mut Cx, v: &ClockView) {
    let p = pal();
    let faces = [(tr!("modes.clock.face_sky"), None), (tr!("modes.clock.face_neon"), None), (tr!("modes.clock.face_pixels"), None)];
    let face_label = tr!("modes.clock.face");
    let lw = w::text_width(ui, face_label, w::font(13.0));
    let picked = if lw + 10.0 + w::tabs_width(ui, &faces) <= ui.available_width() {
        w::row(ui, 33.0, 10.0, |ui| {
            w::text(ui, face_label, w::font(13.0), p.text);
            w::tabs(ui, &faces, v.style.clamp(0, 2) as usize)
        })
    } else {
        w::text(ui, face_label, w::font(13.0), p.text);
        w::tabs(ui, &faces, v.style.clamp(0, 2) as usize)
    };
    if let Some(i) = picked {
        send_mode(cx, "clock", ModeCommand::ClockStyle(i as i64));
    }
    if w::checkbox(ui, v.native, tr!("modes.clock.native"), true).clicked() {
        send_mode(cx, "clock", ModeCommand::ClockNative(!v.native));
    }
    w::hint_small(ui, tr!("modes.clock.native_hint"), 11.0);
    if !v.native {
        city::line(ui, cx, v);
    }
}

fn player_settings(ui: &mut Ui, cx: &mut Cx, id: &str, v: &NowPlayingView) {
    let p = pal();
    if !v.available || v.player.is_empty() {
        w::hint(ui, tr!("modes.player.none"));
    } else {
        let track = match (v.artist.is_empty(), v.title.is_empty()) {
            (false, false) => format!("{} — {}", v.artist, v.title),
            (true, false) => v.title.clone(),
            (false, true) => v.artist.clone(),
            _ => String::new(),
        };
        let line = if track.is_empty() { v.player.clone() } else { format!("{}: {track}", v.player) };
        w::para(ui, &line, w::font(13.0), p.text);
    }
    let on = v.available && !v.player.is_empty();
    w::row(ui, 33.0, 8.0, |ui| {
        if Key::icon_only("prev").enabled(on).show(ui).clicked() {
            send_mode(cx, id, ModeCommand::Previous);
        }
        let k = Key::new(if v.playing { tr!("modes.player.pause") } else { tr!("modes.player.play") }).icon(if v.playing { "pause" } else { "play" }).accent(true).enabled(on);
        if k.show(ui).clicked() {
            send_mode(cx, id, ModeCommand::PlayPause);
        }
        if Key::icon_only("next").enabled(on).show(ui).clicked() {
            send_mode(cx, id, ModeCommand::Next);
        }
    });
    let Some(l) = &v.lyrics else { return };
    if w::checkbox(ui, l.on, tr!("modes.lyrics.on"), true).clicked() {
        send_mode(cx, id, ModeCommand::Lyrics(LyricsView { on: !l.on, ..l.clone() }));
    }
    w::hint_small(ui, tr!("modes.lyrics.hint"), 11.0);
    if l.on {
        w::row(ui, 33.0, 10.0, |ui| {
            w::text(ui, tr!("modes.lyrics.lead"), w::font(13.0), p.text);
            let fmt = |v: i64| tr!("modes.lyrics.lead_value", v = format!("{:.1}", v as f32 / 10.0));
            if let Some(n) = Spin::new("lyrics-lead", l.lead as i64 / 100, 0, nowplaying::MAX_LEAD / 100).fmt(&fmt).show(ui) {
                send_mode(cx, id, ModeCommand::Lyrics(LyricsView { lead: n as u32 * 100, ..l.clone() }));
            }
        });
        w::hint_small(ui, tr!("modes.lyrics.lead_hint"), 11.0);
    }
}

fn water_settings(ui: &mut Ui, cx: &mut Cx, v: &WaterView) {
    let send = |cx: &Cx, v: WaterView| send_mode(cx, "water", ModeCommand::Water(v));
    w::row(ui, 33.0, 8.0, |ui| {
        if Key::new(tr!("modes.water.drank")).icon("plus").accent(true).show(ui).clicked() {
            send(cx, WaterView { drunk: (v.drunk + 1).min(99), ..v.clone() });
        }
        if Key::icon_only("minus").tip(tr!("modes.water.less")).enabled(v.drunk > 0).show(ui).clicked() {
            send(cx, WaterView { drunk: v.drunk.saturating_sub(1), ..v.clone() });
        }
    });
    if w::switch(ui, v.on, tr!("modes.water.on"), true).clicked() {
        send(cx, WaterView { on: !v.on, ..v.clone() });
    }
    let rows = [(tr!("modes.water.every"), "water-every", v.every, water::EVERY, 5), (tr!("modes.water.goal"), "water-goal", v.goal, water::GOAL, 1)];
    let lw = rows.iter().map(|r| w::text_width(ui, r.0, w::font(13.0))).fold(0.0, f32::max) + 12.0;
    for (i, (label, id, value, (min, max), step)) in rows.into_iter().enumerate() {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 0.0;
            label_col(ui, label, lw);
            if let Some(n) = Spin::new(id, value as i64, min, max).step(step).show(ui) {
                let n = n as u32;
                send(cx, if i == 0 { WaterView { every: n, ..v.clone() } } else { WaterView { goal: n, ..v.clone() } });
            }
        });
    }
    if Key::new(tr!("modes.water.test")).icon("send").show(ui).clicked() {
        send_mode(cx, "water", ModeCommand::WaterTest);
    }
    w::hint_small(ui, tr!("modes.water.hint"), 11.0);
}

fn dice_settings(ui: &mut Ui, cx: &mut Cx) {
    let labels: Vec<String> = std::iter::once(tr!("modes.dice.coin").to_string()).chain((1..=dice::MAX_DICE).map(|n| trn!("modes.dice.roll", n))).collect();
    let keys = labels.iter().enumerate().map(|(i, l)| Key::new(l).icon(if i == 0 { "circle" } else { "dice" }).accent(true)).collect();
    if let Some(i) = w::flow_keys(ui, None, keys, 8.0) {
        send_mode(cx, "dice", if i == 0 { ModeCommand::TossCoin } else { ModeCommand::RollDice(i) });
    }
}

fn label_col(ui: &mut Ui, text: &str, width: f32) {
    let (r, _) = ui.allocate_exact_size(vec2(width, 33.0), Sense::hover());
    let g = w::galley(ui, text, w::font(13.0), pal().text);
    ui.painter().galley(pos2(r.left(), r.center().y - g.size().y / 2.0), g, pal().text);
}

fn pomodoro_settings(ui: &mut Ui, cx: &mut Cx, v: &PomodoroView) {
    w::row(ui, 33.0, 8.0, |ui| {
        let k = Key::new(if v.running { tr!("modes.pomodoro.pause") } else { tr!("modes.pomodoro.start") }).icon(if v.running { "pause" } else { "play" }).accent(true);
        if k.show(ui).clicked() {
            send_mode(cx, "pomodoro", ModeCommand::PomodoroStartPause);
        }
        if Key::new(tr!("modes.pomodoro.skip")).icon("next").show(ui).clicked() {
            send_mode(cx, "pomodoro", ModeCommand::PomodoroSkip);
        }
        if Key::new(tr!("modes.pomodoro.reset")).icon("refresh").show(ui).clicked() {
            send_mode(cx, "pomodoro", ModeCommand::PomodoroReset);
        }
    });
    type Row<'a> = (&'a str, &'a str, u32, i64, fn(u32) -> ModeCommand);
    let rows: [Row; 3] = [
        (tr!("modes.pomodoro.work_min"), "pomo-work", v.work_min, 180, ModeCommand::PomodoroWork),
        (tr!("modes.pomodoro.break_min"), "pomo-break", v.break_min, 60, ModeCommand::PomodoroBreak),
        (tr!("modes.pomodoro.long_min"), "pomo-long", v.long_min, 90, ModeCommand::PomodoroLong),
    ];
    let lw = rows.iter().map(|r| w::text_width(ui, r.0, w::font(13.0))).fold(0.0, f32::max) + 12.0;
    ui.spacing_mut().item_spacing.y = 8.0;
    for (label, id, value, max, cmd) in rows {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 0.0;
            label_col(ui, label, lw);
            if let Some(n) = Spin::new(id, value as i64, 1, max).show(ui) {
                send_mode(cx, "pomodoro", cmd(n as u32));
            }
        });
    }
    w::hint_small(
        ui,
        tr!("modes.pomodoro.hint"),
        11.0,
    );
}

fn timer_settings(ui: &mut Ui, cx: &mut Cx, id: &str, v: &TimerView) {
    w::row(ui, 33.0, 8.0, |ui| {
        let k = Key::new(if v.running { tr!("modes.pomodoro.pause") } else { tr!("modes.pomodoro.start") }).icon(if v.running { "pause" } else { "play" }).accent(true);
        if k.show(ui).clicked() {
            send_mode(cx, id, ModeCommand::TimerStartPause);
        }
        if !v.countdown && Key::new(tr!("modes.stopwatch.lap")).icon("plus").enabled(v.running).show(ui).clicked() {
            send_mode(cx, id, ModeCommand::StopwatchLap);
        }
        if Key::new(tr!("modes.pomodoro.reset")).icon("refresh").show(ui).clicked() {
            send_mode(cx, id, ModeCommand::TimerReset);
        }
    });
    if v.countdown {
        let presets = [1u32, 3, 5, 10, 15, 30, 60];
        let labels: Vec<String> = presets.iter().map(|m| tr!("modes.countdown.preset", n = m)).collect();
        if let Some(i) = w::flow_keys(ui, None, labels.iter().map(|l| Key::new(l)).collect(), 8.0) {
            send_mode(cx, id, ModeCommand::CountdownLength(presets[i] * 60));
        }
        let (h, m, s) = (v.length / 3600, v.length / 60 % 60, v.length % 60);
        let rows = [("cd-h", tr!("modes.countdown.hours"), h, 23, 3600), ("cd-m", tr!("modes.countdown.minutes"), m, 59, 60), ("cd-s", tr!("modes.countdown.seconds"), s, 59, 1)];
        let lw = rows.iter().map(|r| w::text_width(ui, r.1, w::font(13.0))).fold(0.0, f32::max) + 12.0;
        for (key, label, value, max, unit) in rows {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 0.0;
                label_col(ui, label, lw);
                if let Some(n) = Spin::new(key, value as i64, 0, max).show(ui) {
                    send_mode(cx, id, ModeCommand::CountdownLength(v.length - value * unit + n as u32 * unit));
                }
            });
        }
        w::hint_small(ui, tr!("modes.countdown.hint"), 11.0);
    }
    for (i, total) in v.laps.iter().enumerate().rev() {
        let lap = total - if i > 0 { v.laps[i - 1] } else { 0 };
        w::text(ui, &tr!("modes.stopwatch.row", n = i + 1, lap = tools::hms(lap), total = tools::hms(*total)), w::mono(13.0), pal().text);
    }
}

fn score_settings(ui: &mut Ui, cx: &mut Cx, v: &ScoreView) {
    let p = pal();
    let sides = [(tr!("scoreboard.blue"), p.info, v.blue, (1, 0)), (tr!("scoreboard.red"), p.danger, v.red, (0, 1))];
    let lw = sides.iter().map(|s| w::text_width(ui, s.0, w::bold(13.0))).fold(0.0, f32::max) + 12.0;
    for (name, color, score, (blue, red)) in sides {
        w::row(ui, 33.0, 8.0, |ui| {
            let (r, _) = ui.allocate_exact_size(vec2(lw, 33.0), Sense::hover());
            let g = w::galley(ui, name, w::bold(13.0), color);
            ui.painter().galley(pos2(r.left(), r.center().y - g.size().y / 2.0), g, color);
            if Key::new("").icon("minus").tip("−1").enabled(score > 0).show(ui).clicked() {
                send_mode(cx, "scoreboard", ModeCommand::ScoreAdd { blue: -blue, red: -red });
            }
            let (r, _) = ui.allocate_exact_size(vec2(40.0, 33.0), Sense::hover());
            let g = w::galley(ui, &score.to_string(), w::bold(16.0), p.text);
            ui.painter().galley(r.center() - g.size() / 2.0, g, p.text);
            if Key::new("").icon("plus").tip("+1").accent(true).show(ui).clicked() {
                send_mode(cx, "scoreboard", ModeCommand::ScoreAdd { blue, red });
            }
        });
    }
    if Key::new(tr!("modes.scoreboard.reset")).icon("refresh").show(ui).clicked() {
        send_mode(cx, "scoreboard", ModeCommand::ScoreReset);
    }
}

fn github_settings(ui: &mut Ui, cx: &mut Cx, st: &mut State, v: &GithubView) {
    let p = pal();
    for repo in &v.repos {
        w::row(ui, 34.0, 10.0, |ui| {
            let (color, lit, blink) = match repo.state {
                RunState::Passed => (p.ok, true, false),
                RunState::Failed | RunState::Error => (p.danger, true, false),
                RunState::Running => (p.warn, true, true),
                RunState::Neutral | RunState::Loading => (p.text_dim, false, false),
            };
            w::led(ui, color, lit, blink);
            let avail = ui.available_width() - 30.0 - 10.0;
            w::col(ui, avail, 30.0, |ui| {
                w::pixel_text_elided(ui, &repo.name, PixStyle::new(12), p.text, avail);
                w::text_elided(ui, &repo.detail, w::font(11.0), p.text_dim, Some(avail));
            });
            if Key::icon_only("close").flat().tip(tr!("modes.github.remove")).show(ui).clicked() {
                send_mode(cx, "github", ModeCommand::GithubRemove(repo.name.clone()));
            }
        });
    }
    if v.repos.len() < 4 {
        let mut add = false;
        w::row(ui, 33.0, 8.0, |ui| {
            let key = Key::new(tr!("modes.github.add")).icon("plus");
            let kw = key.size(ui).x;
            let r = w::text_field(ui, &mut st.repo_input, Field { hint: tr!("modes.github.repo_hint"), width: ui.available_width() - kw - 8.0, ..Default::default() });
            if w::submitted(ui, &r) {
                add = true;
            }
            if key.show(ui).clicked() {
                add = true;
            }
        });
        if add && !st.repo_input.trim().is_empty() {
            send_mode(cx, "github", ModeCommand::GithubAdd(st.repo_input.trim().to_string()));
            st.repo_input.clear();
        }
    }
    if let Some(e) = &v.add_error {
        w::para(ui, e, w::font(13.0), p.danger);
    }
    if v.repos.len() < 4 {
        let examples = ["cli/cli", "neovim/neovim", "rust-lang/rust", "microsoft/vscode"];
        let keys = examples.iter().map(|e| Key::new(e).flat()).collect();
        if let Some(i) = w::flow_keys(ui, Some(tr!("modes.github.examples")), keys, 6.0) {
            send_mode(cx, "github", ModeCommand::GithubAdd(examples[i].to_string()));
        }
    }
    w::separator(ui, 0.0);
    w::row(ui, 33.0, 8.0, |ui| {
        let save = Key::new(tr!("modes.github.token_save")).enabled(!st.token_input.is_empty());
        let del = Key::new(tr!("modes.github.token_delete"));
        let kw = save.size(ui).x + if v.has_token { del.size(ui).x + 8.0 } else { 0.0 };
        let hint = if v.has_token { tr!("modes.github.token_saved_hint") } else { tr!("modes.github.token_hint") };
        w::text_field(ui, &mut st.token_input, Field { hint, width: ui.available_width() - kw - 8.0, password: true, ..Default::default() });
        if save.show(ui).clicked() {
            send_mode(cx, "github", ModeCommand::GithubToken(std::mem::take(&mut st.token_input)));
        }
        if v.has_token && del.show(ui).clicked() {
            send_mode(cx, "github", ModeCommand::GithubClearToken);
        }
    });
    let mins = ((v.interval as f64) / 60.0).round().max(1.0) as u64;
    w::hint_small(
        ui,
        &tr!("modes.github.hint", mins = mins),
        11.0,
    );
}

fn visualizer_settings(ui: &mut Ui, cx: &mut Cx, v: &VisualizerView) {
    if let Some(i) = w::tabs(ui, &[(tr!("modes.visualizer.style_peaks"), None), (tr!("modes.visualizer.style_mirrored"), None)], v.style.clamp(0, 1) as usize) {
        send_mode(cx, "visualizer", ModeCommand::VisualizerStyle(i as i64));
    }
    if let Some(e) = &v.error {
        w::para(ui, e, w::font(13.0), pal().danger);
    }
    w::hint_small(
        ui,
        tr!("modes.visualizer.hint"),
        11.0,
    );
}

/// Colour and effects of the faces like old games.
fn retro_settings(ui: &mut Ui, cx: &mut Cx, st: &mut State, id: &str, v: &RetroView) {
    use crate::live::retro::{COLORS, EFFECTS, LINE};
    if v.alone {
        w::text(ui, tr!("terminal_own.message"), w::font(13.0), pal().text);
        let width = ui.available_width().min(260.0);
        let r = w::text_field(ui, &mut st.line_input, Field { hint: tr!("terminal_own.line"), width, mono: true, ..Default::default() });
        if let Some((end, _)) = st.line_input.char_indices().nth(LINE) {
            st.line_input.truncate(end);
        }
        // not at every letter: the speaker writes it to its memory
        if r.lost_focus() && st.line_input.trim() != v.line {
            send_mode(cx, id, ModeCommand::RetroLine(st.line_input.clone()));
        }
        if !r.has_focus() && !r.lost_focus() && st.line_input != v.line {
            st.line_input = v.line.clone();
        }
        w::hint_small(ui, &tr!("terminal_own.message_hint", n = LINE), 11.0);
    }
    w::text(ui, tr!("modes.retro.color"), w::font(13.0), pal().text);
    let first = !v.own as usize;
    let keys = COLORS.iter().enumerate().skip(first).map(|(i, s)| Key::new(tr!(*s)).accent(i == v.color).checked(i == v.color)).collect();
    if let Some(i) = w::flow_keys(ui, None, keys, 6.0) {
        send_mode(cx, id, ModeCommand::RetroColor(i + first));
    }
    w::text(ui, tr!("modes.retro.effects"), w::font(13.0), pal().text);
    for (i, s) in EFFECTS.iter().enumerate().take(if v.alone { 2 } else { EFFECTS.len() }) {
        if w::checkbox(ui, v.effects[i], tr!(*s), true).clicked() {
            send_mode(cx, id, ModeCommand::RetroEffect(i, !v.effects[i]));
        }
    }
    if v.weather && let Some(c) = city::view(cx) {
        city::line(ui, cx, &c);
    }
    w::hint_small(ui, if v.alone { tr!("terminal_own.hint") } else { tr!("modes.retro.hint") }, 11.0);
}

fn claudestats_settings(ui: &mut Ui, cx: &mut Cx, v: &ClaudeStatsView, status: &str) {
    let p = pal();
    let names: Vec<&str> = crate::live::claudestats::STYLES.iter().map(|k| crate::i18n::tr(k)).collect();
    let current = v.style.clamp(0, names.len() as i64 - 1) as usize;
    let label = tr!("modes.claudestats.style");
    let tabs: Vec<(&str, Option<&str>)> = names.iter().map(|n| (*n, None)).collect();
    let picked = w::row(ui, 33.0, 10.0, |ui| {
        w::text(ui, label, w::font(13.0), p.text);
        // six names rarely fit as tabs; a drop-down then
        if w::tabs_width(ui, &tabs) <= ui.available_width() {
            w::tabs(ui, &tabs, current)
        } else {
            w::combo(ui, "claudestats-style", &names, current, ui.available_width().min(220.0))
        }
    });
    if let Some(i) = picked {
        send_mode(cx, "claudestats", ModeCommand::ClaudeStatsStyle(i as i64));
    }
    if let Some(e) = v.limits_error.as_ref().filter(|_| current != names.len() - 1) {
        w::para(ui, e, w::font(13.0), p.danger);
    }
    let hint = tr!("modes.claudestats.hint");
    let t = if status.is_empty() { hint.to_string() } else { format!("{status}\n\n{hint}") };
    w::hint(ui, &t);
}

fn notify_settings(ui: &mut Ui, cx: &mut Cx, st: &mut State) {
    let p = pal();
    let n = &cx.snap.notify;
    if w::switch(ui, n.enabled, tr!("modes.notify.enable"), true).clicked() {
        cx.send(Command::SetNotifyEnabled(!n.enabled));
    }
    if let Some(e) = &n.error {
        w::para(ui, e, w::font(13.0), p.danger);
    }
    let lw = w::text_width(ui, tr!("modes.notify.duration"), w::font(13.0)).max(w::text_width(ui, tr!("modes.notify.ignore"), w::font(13.0))) + 12.0;
    let en = n.enabled;
    ui.spacing_mut().item_spacing.y = 8.0;
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 0.0;
        label_col(ui, tr!("modes.notify.duration"), lw);
        if let Some(v) = Spin::new("notify-duration", n.duration as i64, 2, 60).enabled(en).show(ui) {
            cx.send(Command::SetNotifyDuration(v as u32));
        }
    });
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 0.0;
        label_col(ui, tr!("modes.notify.ignore"), lw);
        let joined = n.ignore.join(", ");
        let buf = st.ignore_input.get_or_insert_with(|| joined.clone());
        let width = ui.available_width().max(80.0);
        let r = w::text_field(ui, buf, Field { hint: tr!("modes.notify.ignore_hint"), width, enabled: en, ..Default::default() });
        if r.lost_focus() {
            let list: Vec<String> = buf.split(',').map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).collect();
            if list != n.ignore {
                cx.send(Command::SetNotifyIgnore(list));
            }
        }
        if !r.has_focus() && !r.lost_focus() && *buf != joined {
            *buf = joined;
        }
    });
    if Key::new(tr!("modes.notify.test")).icon("bell").show(ui).clicked() {
        cx.send(Command::TestNotification);
    }
    w::hint_small(ui, tr!("modes.notify.hint"), 11.0);
}

/// Volume, brightness and screen of a rule: three lists side by side, "same" first. With
/// `power` the last one can also switch the speaker off.
fn rule_values(ui: &mut Ui, rule: &AppRule, new: &mut AppRule, power: bool) {
    let p = pal();
    let same = tr!("modes.rules.same").to_string();
    let volumes: Vec<String> = std::iter::once(same.clone()).chain((0..=VOLUME_MAX).map(|v| v.to_string())).collect();
    let levels: Vec<String> = std::iter::once(same.clone()).chain((1..=20).map(|v| format!("{}%", v * 5))).collect();
    let mut screens = vec![same, tr!("modes.rules.screen_on").to_string(), tr!("modes.rules.screen_off").to_string()];
    if power {
        screens.push(tr!("modes.system.power_off").to_string());
    }
    let width = ((ui.available_width() - 20.0) / 3.0).clamp(90.0, 140.0);
    let set = rule.set;
    let lists = [
        ("volume", tr!("modes.rules.volume"), volumes, set.volume.map_or(0, |v| v as usize + 1)),
        ("brightness", tr!("modes.rules.brightness"), levels, set.brightness.map_or(0, |v| (v as usize / 5).clamp(1, 20))),
        ("screen", tr!("modes.rules.screen"), screens, if power && set.power_off { 3 } else { set.screen.map_or(0, |on| if on { 1 } else { 2 }) }),
    ];
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 10.0;
        for (id, title, items, current) in lists {
            ui.vertical(|ui| {
                ui.spacing_mut().item_spacing.y = 4.0;
                w::text(ui, title, w::font(11.0), p.text_dim);
                let items: Vec<&str> = items.iter().map(String::as_str).collect();
                let Some(i) = w::combo(ui, &format!("rule-{id}-{}", rule.program), &items, current, if !power { width } else if id == "screen" { width + 44.0 } else { width - 22.0 }) else { return };
                match id {
                    "volume" => new.set.volume = i.checked_sub(1).map(|v| v as u8),
                    "brightness" => new.set.brightness = (i > 0).then_some(i as u8 * 5),
                    _ => {
                        new.set.screen = matches!(i, 1 | 2).then_some(i == 1);
                        new.set.power_off = i == 3;
                    }
                }
            });
        }
    });
}

/// What a rule shows: a mode or a picture of the gallery.
fn rule_view(ui: &mut Ui, cx: &mut Cx, rule: &AppRule, new: &mut AppRule) {
    let modes = &cx.snap.modes;
    // the time of a clock stands still in a picture
    let gallery: Vec<_> = cx.snap.image.gallery.iter().filter(|g| !g.clock).collect();
    let mut titles: Vec<&str> = std::iter::once(tr!("modes.rules.keep_view")).chain(modes.iter().map(|m| m.title).chain(gallery.iter().map(|g| g.name.as_str()))).collect();
    let gone = titles.len();
    titles.push(tr!("modes.rules.image_gone"));
    let cur = match rule.image() {
        Some(id) => gallery.iter().position(|g| g.id == id).map_or(gone, |i| 1 + modes.len() + i),
        None => modes.iter().position(|m| m.id == rule.mode).map_or(0, |i| i + 1),
    };
    // the last entry only tells that the image was removed
    let titles = if cur == gone { &titles[..] } else { &titles[..gone] };
    let width = (ui.available_width() - 60.0).clamp(120.0, 240.0);
    let picked = w::combo_ex(ui, &format!("rule-{}", rule.program), titles, cur, width, |ui, i, rect| {
        let Some(i) = i.checked_sub(1) else { return false };
        let frame = match modes.get(i) {
            Some(m) => m.frame.as_ref().map(|f| (m.id, f)),
            None => gallery.get(i - modes.len()).and_then(|g| g.thumb.as_ref().map(|f| (g.id.as_str(), f))),
        };
        let Some((id, f)) = frame else { return false };
        let tex = cx.tex.frame(ui.ctx(), &format!("rule-pick/{id}"), f, rect);
        w::paint_texture(ui.painter(), rect, tex, WHITE);
        true
    });
    if let Some(i) = picked.filter(|i| *i != gone) {
        new.mode = match i.checked_sub(1) {
            None => AppRule::KEEP_VIEW.to_string(),
            Some(i) => modes.get(i).map_or_else(|| format!("image:{}", gallery[i - modes.len()].id), |m| m.id.to_string()),
        };
    }
}

fn hhmm(min: u16) -> String {
    format!("{}:{:02}", min / 60, min % 60)
}

fn lock_group(ui: &mut Ui, cx: &mut Cx, st: &mut State) {
    let p = pal();
    let d = &cx.snap.device;
    w::group(ui, tr!("device_page.lock.title"), |ui| {
        ui.spacing_mut().item_spacing.y = 10.0;
        if w::switch(ui, d.away_enabled, tr!("device_page.lock.show_clock"), true).clicked() {
            cx.send(Command::SetAwayEnabled(!d.away_enabled));
        }
        let en = d.away_enabled;
        w::row(ui, 30.0, 10.0, |ui| {
            w::text(ui, tr!("device_page.lock.brightness"), w::font(13.0), if en { p.text } else { p.text_disabled });
            let shown = st.away.value(d.away_brightness as f32);
            let sw = (ui.available_width() - 60.0).min(320.0);
            let (_, v) = w::slider(ui, shown, 0.0, 100.0, 5.0, sw, en, "");
            if (v - shown).abs() > 0.01 {
                st.away.moved(v);
            }
            w::pixel_text(ui, &format!("{}%", v.round() as i32), PixStyle::new(12), p.text);
        });
        if let Some(v) = st.away.poll(ui, 250) {
            cx.send(Command::SetAwayBrightness(v.round() as u8));
        }
        let t = if cx.snap.away { tr!("device_page.lock.hint_locked") } else { tr!("device_page.lock.hint") };
        w::hint_small(ui, t, 12.0);
    });
}

fn night_group(ui: &mut Ui, cx: &mut Cx, st: &mut State) {
    let p = pal();
    let mut n = cx.snap.night;
    w::group(ui, tr!("device_page.night.title"), |ui| {
        ui.spacing_mut().item_spacing.y = 10.0;
        if w::switch(ui, n.enabled, tr!("device_page.night.enable"), true).clicked() {
            n.enabled = !n.enabled;
        }
        let color = if n.enabled { p.text } else { p.text_disabled };
        let fmt = |v: i64| hhmm(v as u16);
        w::row(ui, 33.0, 10.0, |ui| {
            for (label, id, value) in [(tr!("device_page.night.from"), "night-from", &mut n.from), (tr!("device_page.night.to"), "night-to", &mut n.to)] {
                w::text(ui, label, w::font(13.0), color);
                if let Some(v) = Spin::new(id, *value as i64, 0, 1425).step(15).width(124.0).fmt(&fmt).enabled(n.enabled).show(ui) {
                    *value = v as u16;
                }
            }
        });
        w::row(ui, 30.0, 10.0, |ui| {
            w::text(ui, tr!("device_page.lock.brightness"), w::font(13.0), color);
            let shown = st.night.value(n.brightness as f32);
            let sw = (ui.available_width() - 150.0).min(320.0);
            let (_, v) = w::slider(ui, shown, 0.0, 100.0, 5.0, sw, n.enabled, "");
            if (v - shown).abs() > 0.01 {
                st.night.moved(v);
            }
            let v = v.round() as i32;
            let label = if v == 0 { tr!("device_page.night.off").to_string() } else { format!("{v}%") };
            w::pixel_text(ui, &label, PixStyle::new(12), color);
        });
        if let Some(v) = st.night.poll(ui, 250) {
            n.brightness = v.round() as u8;
        }
        w::hint_small(ui, tr!("device_page.night.hint"), 12.0);
    });
    if n != cx.snap.night {
        cx.send(Command::SetNight(n));
    }
}

fn rules_settings(ui: &mut Ui, cx: &mut Cx) {
    let p = pal();
    let rules = &cx.snap.rules;
    let untils: Vec<&str> = Until::ALL.iter().map(|(_, id)| crate::i18n::tr(&format!("modes.rules.until.{id}"))).collect();
    let lw = 96.0;
    for rule in &rules.list {
        let mut new = rule.clone();
        w::row(ui, 33.0, 10.0, |ui| {
            let (r, _) = ui.allocate_exact_size(vec2(lw, 33.0), Sense::hover());
            let g = w::galley_elided(ui, &rule.program, w::bold(13.0), p.text, r.width());
            ui.painter().galley(pos2(r.left(), r.center().y - g.size().y / 2.0), g, p.text);
            rule_view(ui, cx, rule, &mut new);
            if Key::new("").icon("close").tip(tr!("modes.rules.remove")).show(ui).clicked() {
                cx.send(Command::RemoveAppRule(rule.program.clone()));
            }
        });
        w::row(ui, 33.0, 10.0, |ui| {
            let (r, _) = ui.allocate_exact_size(vec2(lw, 33.0), Sense::hover());
            let g = w::galley_elided(ui, tr!("modes.rules.until"), w::font(13.0), p.text_dim, r.width());
            ui.painter().galley(pos2(r.left(), r.center().y - g.size().y / 2.0), g, p.text_dim);
            let cur = Until::ALL.iter().position(|(u, _)| *u == rule.until).unwrap_or(0);
            let width = (ui.available_width() - 60.0).clamp(120.0, 240.0);
            if let Some(i) = w::combo(ui, &format!("rule-until-{}", rule.program), &untils, cur, width) {
                new.until = Until::ALL[i].0;
                new.while_playing &= new.until.can_wait();
            }
        });
        rule_values(ui, rule, &mut new, false);
        let can_wait = rule.until.can_wait();
        let playing = w::checkbox(ui, rule.while_playing && can_wait, tr!("modes.rules.playing"), can_wait);
        if w::tip(playing, tr!("modes.rules.playing_tip")).clicked() && can_wait {
            new.while_playing = !new.while_playing;
        }
        let priority = w::checkbox(ui, rule.priority, tr!("modes.rules.priority"), true);
        if w::tip(priority, tr!("modes.rules.priority_tip")).clicked() {
            new.priority = !new.priority;
        }
        if new != *rule {
            cx.send(Command::SetAppRule(new));
        }
        w::separator(ui, 4.0);
    }
    let free: Vec<&str> = rules.programs.iter().filter(|p| !rules.list.iter().any(|r| r.program == **p)).map(|p| p.as_str()).collect();
    let mut items = vec![tr!("modes.rules.add")];
    items.extend(&free);
    if let Some(i) = w::combo(ui, "rule-add", &items, 0, 280.0)
        && i > 0
    {
        cx.send(Command::SetAppRule(AppRule { program: free[i - 1].to_string(), mode: "sysmon".into(), ..Default::default() }));
    }
    w::hint_small(ui, tr!("modes.rules.hint"), 11.0);
}

fn system_settings(ui: &mut Ui, cx: &mut Cx) {
    let p = pal();
    let rules = &cx.snap.rules.system;
    let title = |event: &str| crate::i18n::tr(&format!("modes.system.on.{event}"));
    for event in SYSTEM_EVENTS {
        let Some(rule) = rules.iter().find(|r| r.program == event) else { continue };
        let mut new = rule.clone();
        w::row(ui, 33.0, 10.0, |ui| {
            let (r, _) = ui.allocate_exact_size(vec2((ui.available_width() - 60.0).clamp(120.0, 346.0), 33.0), Sense::hover());
            let g = w::galley_elided(ui, title(event), w::bold(13.0), p.text, r.width());
            ui.painter().galley(pos2(r.left(), r.center().y - g.size().y / 2.0), g, p.text);
            if Key::new("").icon("close").tip(tr!("modes.rules.remove")).show(ui).clicked() {
                cx.send(Command::RemoveSystemRule(event.to_string()));
            }
        });
        if event == "start" {
            w::row(ui, 33.0, 10.0, |ui| rule_view(ui, cx, rule, &mut new));
        }
        rule_values(ui, rule, &mut new, is_leaving(event));
        if new.set.power_off {
            w::hint_small(ui, tr!("modes.system.power_hint"), 11.0);
        }
        if new != *rule {
            cx.send(Command::SetSystemRule(new));
        }
        w::separator(ui, 4.0);
    }
    let free: Vec<&str> = SYSTEM_EVENTS.into_iter().filter(|e| !rules.iter().any(|r| r.program == *e)).collect();
    if !free.is_empty() {
        let items: Vec<&str> = std::iter::once(tr!("modes.system.add")).chain(free.iter().map(|e| title(e))).collect();
        if let Some(i) = w::combo(ui, "system-add", &items, 0, 280.0)
            && i > 0
        {
            let mut rule = AppRule { program: free[i - 1].to_string(), mode: AppRule::KEEP_VIEW.into(), ..Default::default() };
            rule.set.screen = Some(matches!(free[i - 1], "start" | "wake"));
            cx.send(Command::SetSystemRule(rule));
        }
    }
    w::hint_small(ui, tr!("modes.system.hint"), 11.0);
}

/// While it has the focus, the arrows, the space bar and Enter play the speaker's game.
fn game_pad(ui: &mut Ui, cx: &mut Cx, st: &mut State, focus: bool) {
    use egui::Key as K;
    let p = pal();
    let text = tr!("device_page.game.pad");
    let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 44.0), Sense::click());
    if focus || resp.clicked() {
        resp.request_focus();
    }
    let on = resp.has_focus();
    if on {
        let all = egui::EventFilter { horizontal_arrows: true, vertical_arrows: true, ..Default::default() };
        ui.memory_mut(|m| m.set_focus_lock_filter(resp.id, all));
    }
    w::paint_well(ui.painter(), rect, 6.0, on, p.well, if on { p.accent } else { p.well_line });
    let g = w::galley_elided(ui, if on { text } else { tr!("device_page.game.click") }, w::font(13.0), if on { p.text } else { p.text_dim }, rect.width() - 24.0);
    ui.painter().galley(rect.center() - g.size() / 2.0, g, p.text);
    for (i, key) in [K::ArrowLeft, K::ArrowRight, K::ArrowUp, K::ArrowDown, K::Space, K::Enter].into_iter().enumerate() {
        let down = on && ui.input(|i| i.key_down(key));
        if down != st.held[i] {
            st.held[i] = down;
            cx.send(Command::GameKey(GAME_KEYS[i], down));
        }
    }
}

fn builtin_settings(ui: &mut Ui, cx: &mut Cx, st: &mut State, games: bool) {
    let items: &[_] = if games {
        &[
            ("device_page.builtin.tetris", "game", Builtin::Tetris),
            ("device_page.builtin.game2", "game", Builtin::Game2),
            ("device_page.builtin.game3", "game", Builtin::Game3),
            ("device_page.builtin.exit_game", "close", Builtin::ExitGame),
        ]
    } else {
        &[("modes.card.show", "send", Builtin::NoiseMeter)]
    };
    let keys = items.iter().map(|(t, icon, _)| Key::new(tr!(*t)).icon(icon).accent(!games)).collect();
    let chosen = w::flow_keys(ui, None, keys, 8.0).map(|i| items[i].2);
    if let Some(b) = chosen {
        cx.send(Command::Builtin(b));
    }
    if games {
        game_pad(ui, cx, st, chosen.is_some_and(|b| b != Builtin::ExitGame));
    }
    w::hint_small(ui, tr!("device_page.builtin.hint"), 11.0);
}

fn settings_group(ui: &mut Ui, cx: &mut Cx, st: &mut State, selected: &str) {
    if selected == NOTIFY {
        w::group(ui, tr!("modes.notify.group"), |ui| {
            ui.spacing_mut().item_spacing.y = 10.0;
            notify_settings(ui, cx, st);
        });
        return;
    }
    if selected == LOCK {
        return lock_group(ui, cx, st);
    }
    if selected == NIGHT {
        return night_group(ui, cx, st);
    }
    if selected == GAMES || selected == METER {
        let games = selected == GAMES;
        w::group(ui, if games { tr!("modes.games.title") } else { tr!("device_page.builtin.noise_meter") }, |ui| {
            ui.spacing_mut().item_spacing.y = 10.0;
            builtin_settings(ui, cx, st, games);
        });
        return;
    }
    if selected == SYSTEM {
        w::group(ui, tr!("modes.system.title"), |ui| {
            ui.spacing_mut().item_spacing.y = 10.0;
            system_settings(ui, cx);
        });
        return;
    }
    if selected == RULES {
        w::group(ui, tr!("modes.rules.title"), |ui| {
            ui.spacing_mut().item_spacing.y = 10.0;
            rules_settings(ui, cx);
        });
        return;
    }
    let Some(m) = cx.snap.modes.iter().find(|m| m.id == selected) else { return };
    let view = m.view.clone();
    let status = m.status.clone();
    w::group(ui, tr!("modes.settings.group"), |ui| {
        ui.spacing_mut().item_spacing.y = 10.0;
        match (&view, selected) {
            (ModeView::Clock(v), _) => clock_settings(ui, cx, v),
            (ModeView::Weather, _) | (_, "window") => {
                if let Some(v) = city::view(cx) {
                    city::line(ui, cx, &v);
                }
            }
            (ModeView::Atmosphere(v), _) => {
                let keys = crate::live::atmosphere::SCENES.iter().enumerate().map(|(i, s)| Key::new(tr!(*s)).accent(i == v.scene).checked(i == v.scene)).collect();
                if let Some(i) = w::flow_keys(ui, None, keys, 6.0) {
                    send_mode(cx, "atmosphere", ModeCommand::AtmosphereScene(i));
                }
                w::hint_small(ui, tr!("modes.atmosphere.hint"), 11.0);
            }
            (ModeView::Retro(v), id) => retro_settings(ui, cx, st, id, v),
            (ModeView::NowPlaying(v), id) => player_settings(ui, cx, id, v),
            (ModeView::Water(v), _) => water_settings(ui, cx, v),
            (_, "dice") => dice_settings(ui, cx),
            (ModeView::Loop(_), "aquarium") => {
                w::hint(ui, tr!("modes.aquarium.hint"));
            }
            (ModeView::Loop(_), _) => {
                w::hint(ui, tr!("modes.pet.hint"));
            }
            (_, "blocks") => {
                w::hint(ui, tr!("modes.blocks.hint"));
            }
            (ModeView::Pomodoro(v), _) => pomodoro_settings(ui, cx, v),
            (ModeView::Timer(v), id) => timer_settings(ui, cx, id, v),
            (ModeView::Score(v), _) => score_settings(ui, cx, v),
            (ModeView::Github(v), _) => github_settings(ui, cx, st, v),
            (ModeView::Visualizer(v), _) => visualizer_settings(ui, cx, v),
            (ModeView::ClaudeStats(v), _) => claudestats_settings(ui, cx, v, &status),
            (ModeView::Sysmon(hidden), _) => {
                w::text(ui, tr!("modes.sysmon.show"), w::font(13.0), pal().text);
                for part in crate::live::sysmon::PARTS {
                    let on = !hidden.iter().any(|h| h == part);
                    let label = match part {
                        "temps" => tr!("modes.sysmon.temps").to_string(),
                        "graph" => tr!("modes.sysmon.graph").to_string(),
                        p => p.to_uppercase(),
                    };
                    if w::checkbox(ui, on, &label, true).clicked() {
                        send_mode(cx, "sysmon", ModeCommand::SysmonShow(part.to_string(), !on));
                    }
                }
                w::hint(ui, tr!("modes.sysmon.hint"));
            }
            _ => {}
        }
    });
}

pub fn show(ui: &mut Ui, cx: &mut Cx, st: &mut State, kind: Kind) {
    let full = ui.max_rect().shrink(20.0);
    let snap = cx.snap;
    let selected = st
        .selected
        .clone()
        .or_else(|| snap.live_on_device.filter(|id| kind.has(id)).map(str::to_string))
        .or_else(|| snap.modes.iter().find(|m| kind.has(m.id)).map(|m| m.id.to_string()))
        .unwrap_or_else(|| NOTIFY.to_string());
    let header_h = area(ui, full, |ui| {
        let (title, sub) = match kind {
            Kind::Studio => (tr!("nav.studio"), tr!("modes.page.subtitle")),
            Kind::Interactive => (tr!("nav.interactive"), tr!("modes.page.interactive_sub")),
            Kind::Rules => (tr!("nav.rules"), tr!("modes.page.rules_sub")),
        };
        w::page_header(ui, title, sub, |ui| {
            if snap.mode == DisplayMode::Live && snap.live_on_device.is_some_and(|id| kind.has(id)) {
                let k = Key::new(tr!("modes.page.stop")).icon("stop").tip(tr!("modes.page.stop_tip"));
                if k.show(ui).clicked() {
                    cx.send(Command::StopLive);
                }
            }
        });
        ui.min_rect().height()
    });
    let body = Rect::from_min_max(pos2(full.left(), full.top() + header_h + 16.0), full.max);
    let left_w = if ui.max_rect().width() < 700.0 { 266.0 } else { 310.0 };
    let left = Rect::from_min_max(body.min, pos2(body.left() + left_w, body.bottom()));
    let rot_h = area(ui, left, |ui| {
        ui.spacing_mut().item_spacing.y = 12.0;
        match kind {
            Kind::Studio => rotation_box(ui, cx),
            Kind::Interactive => return 0.0,
            Kind::Rules => overlays_box(ui, cx, st, &selected),
        }
        ui.min_rect().height() + 12.0
    });
    if kind != Kind::Rules {
        let list = Rect::from_min_max(pos2(left.left(), left.top() + rot_h), left.max);
        mode_list(ui, cx, st, kind, &selected, list);
    }

    let right = Rect::from_min_max(pos2(left.right() + 16.0, body.top()), body.max);
    // the scroll bar runs in the page margin, not over the cards
    let lane = Rect::from_min_max(right.min, right.max + vec2(20.0, 0.0));
    let mut child = ui.new_child(UiBuilder::new().max_rect(lane).layout(Layout::top_down(Align::Min)));
    egui::ScrollArea::vertical().id_salt("mode-detail").auto_shrink([false, false]).show(&mut child, |ui| {
        ui.set_max_width(right.width());
        ui.spacing_mut().item_spacing.y = 14.0;
        if selected != NOTIFY
            && let Some(m) = snap.modes.iter().find(|m| m.id == selected)
        {
            mode_card(ui, cx, m);
        }
        settings_group(ui, cx, st, &selected);
        ui.add_space(4.0);
    });
}
