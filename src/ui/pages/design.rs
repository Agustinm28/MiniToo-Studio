//! Design: pixel drawings and animations, to the gallery and the speaker.

use super::area;
use crate::api::Command;
use crate::design::{DELAYS, Design, SIZES, frames_of};
use crate::media;
use crate::ui::Cx;
use crate::ui::theme::{WHITE, pal};
use crate::ui::widgets::{self as w, Field, Key, Spin};
use egui::{Color32, Rect, Sense, Stroke, StrokeKind, Ui, pos2, vec2};
use image::RgbaImage;
use serde_json::{Value, json};
use std::path::PathBuf;
use std::sync::{Arc, mpsc};
use std::time::{Duration, Instant};

#[derive(Clone, Copy, PartialEq)]
enum Tool {
    Pencil,
    Eraser,
    Fill,
    Pick,
}

const TOOLS: [(Tool, &str, &str); 4] = [
    (Tool::Pencil, "pencil", "design.pencil"),
    (Tool::Eraser, "eraser", "design.eraser"),
    (Tool::Fill, "bucket", "design.fill"),
    (Tool::Pick, "dropper", "design.pick"),
];

const COLORS: [u32; 24] = [
    0x000000, 0x3a3a44, 0x7d7d88, 0xc4c4cc, 0xffffff, 0x5a2a1a, 0x9c5a2c, 0xe0a870, 0xffd9b3, 0x8c1c2c, 0xe8323c, 0xff7a7a, 0xf26a1b, 0xffa62b,
    0xffe04a, 0x1f6b3a, 0x3cb44b, 0xa8e65a, 0x0f5c73, 0x2ec4d6, 0x1d3fa8, 0x4a8cff, 0x7a35c9, 0xff6ec7,
];

/// The files of the drawing in progress: it is there again after closing the window or the app.
fn draft() -> (PathBuf, PathBuf) {
    let dir = crate::settings::data_dir();
    (dir.join("design.png"), dir.join("design.json"))
}

type Opened = Result<(Vec<Arc<RgbaImage>>, u32), String>;

struct Work {
    d: Design,
    tool: Tool,
    color: [u8; 3],
    side: i64,
    /// the last point of the line being drawn
    last: Option<(i32, i32)>,
    /// since when there is something the draft files do not have
    pending: Option<Instant>,
    choosing: bool,
    opening: Option<(String, String, mpsc::Receiver<Opened>)>,
    error: Option<String>,
}

#[derive(Default)]
pub struct State {
    work: Option<Work>,
}

impl Work {
    fn load(cx: &Cx) -> Work {
        let (png, info) = draft();
        let mut o = Work {
            d: Design::new(free_name(cx)),
            tool: Tool::Pencil,
            color: [255, 255, 255],
            side: 1,
            last: None,
            pending: None,
            choosing: false,
            opening: None,
            error: None,
        };
        let v: Value = std::fs::read_to_string(info).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default();
        if let Some(t) = v["tool"].as_u64().and_then(|t| TOOLS.get(t as usize)) {
            o.tool = t.0;
        }
        if let Some(c) = v["color"].as_u64() {
            o.color = [(c >> 16) as u8, (c >> 8) as u8, c as u8];
        }
        o.side = v["side"].as_i64().unwrap_or(1).clamp(1, 8);
        if let Ok(a) = media::load(&png, usize::MAX) {
            let (frames, _) = frames_of(&a);
            let now = &mut o.d.now;
            now.at = (v["at"].as_u64().unwrap_or(0) as usize).min(frames.len().saturating_sub(1));
            now.delay = (v["delay"].as_u64().unwrap_or(100) as u32).clamp(DELAYS.0, DELAYS.1);
            if let Some(n) = v["name"].as_str() {
                now.doc.name = n.to_string();
            }
            now.doc.saved = v["saved"].as_str().map(String::from);
            if !frames.is_empty() {
                now.frames = frames;
            }
            o.d.changed = v["changed"].as_bool().unwrap_or(true);
        }
        o
    }

    fn keep(&mut self) {
        if self.pending.take().is_none() {
            return;
        }
        let (png, info) = draft();
        let _ = std::fs::create_dir_all(crate::settings::data_dir());
        let now = &self.d.now;
        let [r, g, b] = self.color.map(u32::from);
        let v = json!({
            "tool": TOOLS.iter().position(|t| t.0 == self.tool), "color": r << 16 | g << 8 | b, "side": self.side,
            "at": now.at, "delay": now.delay, "name": now.doc.name, "saved": now.doc.saved, "changed": self.d.changed,
        });
        let write = |to: &PathBuf, what: &[u8]| {
            let new = to.with_extension("new");
            std::fs::write(&new, what).and_then(|_| std::fs::rename(&new, to))
        };
        let done = self.d.png().and_then(|p| write(&png, &p).and_then(|_| write(&info, v.to_string().as_bytes())).map_err(|e| e.to_string()));
        if let Err(e) = done {
            log::error!("draft of the drawing: {e}");
            self.error = Some(e);
        }
    }

    fn touch(&mut self) {
        self.pending = Some(Instant::now());
    }
}

impl Drop for Work {
    fn drop(&mut self) {
        self.keep();
    }
}

/// "Drawing N", the first one that is not in the gallery.
fn free_name(cx: &Cx) -> String {
    let taken = |n: &String| cx.snap.image.gallery.iter().any(|g| g.name.strip_suffix(".png") == Some(n));
    (1..).map(|n| tr!("design.name", n = n)).find(|n| !taken(n)).unwrap_or_default()
}

pub fn show(ui: &mut Ui, cx: &mut Cx, st: &mut State) {
    let o = st.work.get_or_insert_with(|| Work::load(cx));
    if let Some((name, id, rx)) = &o.opening
        && let Ok(r) = rx.try_recv()
    {
        match r {
            Ok((frames, delay)) => {
                o.d.open(frames, delay, name.clone(), Some(id.clone()));
                o.touch();
            }
            Err(e) => o.error = Some(e),
        }
        o.opening = None;
    }
    if ui.memory(|m| m.focused().is_none()) {
        use egui::{Key as K, Modifiers as M};
        let (redo, undo) = ui.input_mut(|i| {
            let redo = i.consume_key(M::COMMAND | M::SHIFT, K::Z) || i.consume_key(M::COMMAND, K::Y);
            (redo, i.consume_key(M::COMMAND, K::Z))
        });
        if redo || undo {
            if redo { o.d.redo() } else { o.d.undo() }
            o.touch();
        }
    }
    let full = ui.max_rect();
    area(ui, Rect::from_min_max(full.min + vec2(20.0, 20.0), full.max - vec2(20.0, 14.0)), |ui| {
        ui.spacing_mut().item_spacing = vec2(8.0, 10.0);
        w::page_header(ui, tr!("design.title"), tr!("design.subtitle"), |ui| {
            let names = SIZES.map(|(w, h)| format!("{w}×{h}"));
            let items: Vec<_> = names.iter().map(|n| (n.as_str(), None)).collect();
            let cur = SIZES.iter().position(|s| *s == o.d.size()).unwrap_or(0);
            if let Some(i) = w::tabs(ui, &items, cur)
                && i != cur
            {
                o.d.resize(SIZES[i]);
                o.touch();
            }
        });
        tools(ui, cx, o);
        if o.choosing {
            choose(ui, cx, o);
            return;
        }
        colors(ui, o);
        let below = 33.0 + 74.0 + 34.0 + 3.0 * 10.0;
        let space = ui.available_rect_before_wrap();
        canvas(ui, cx, o, Rect::from_min_max(space.min, pos2(space.right(), space.bottom() - below)));
        ui.advance_cursor_after_rect(Rect::from_min_max(space.min, pos2(space.right(), space.bottom() - below)));
        frame_keys(ui, o);
        strip(ui, cx, o);
        finish(ui, cx, o);
    });
    if let Some(t) = o.pending {
        if t.elapsed() > Duration::from_secs(1) {
            o.keep();
        } else {
            ui.ctx().request_repaint_after(Duration::from_millis(1100));
        }
    }
}

fn icon_key(ui: &mut Ui, icon: &str, tip: &str, enabled: bool, lit: bool) -> bool {
    Key::new("").icon(icon).tip(tip).enabled(enabled).accent(lit).show(ui).clicked()
}

fn tools(ui: &mut Ui, cx: &Cx, o: &mut Work) {
    w::row(ui, 34.0, 6.0, |ui| {
        for (tool, icon, tip) in TOOLS {
            if icon_key(ui, icon, tr!(tip), !o.choosing, o.tool == tool) {
                o.tool = tool;
                o.touch();
            }
        }
        ui.add_space(6.0);
        let size = |v: i64| tr!("design.side", n = v);
        if let Some(v) = Spin::new("side", o.side, 1, 8).width(120.0).fmt(&size).show(ui) {
            o.side = v;
            o.touch();
        }
        ui.add_space(6.0);
        if icon_key(ui, "undo", tr!("design.undo"), o.d.can_undo() && !o.choosing, false) {
            o.d.undo();
            o.touch();
        }
        if icon_key(ui, "redo", tr!("design.redo"), o.d.can_redo() && !o.choosing, false) {
            o.d.redo();
            o.touch();
        }
        ui.add_space(6.0);
        if Key::new(tr!("design.new")).icon("plus").enabled(!o.choosing).tip(tr!("design.new.tip")).show(ui).clicked() {
            o.d.clear(free_name(cx));
            o.touch();
        }
        let label = if o.choosing { tr!("design.back") } else { tr!("design.open") };
        if Key::new(label).icon(if o.choosing { "prev" } else { "open" }).enabled(o.opening.is_none()).show(ui).clicked() {
            o.choosing = !o.choosing;
        }
    });
}

fn colors(ui: &mut Ui, o: &mut Work) {
    let p = pal();
    w::row(ui, 24.0, 3.0, |ui| {
        ui.spacing_mut().interact_size = vec2(34.0, 24.0);
        let r = w::tip(ui.color_edit_button_srgb(&mut o.color), tr!("design.color"));
        if r.changed() {
            o.touch();
        }
        ui.add_space(5.0);
        let side = ((ui.available_width() / COLORS.len() as f32) - 3.0).floor().clamp(12.0, 24.0);
        for c in COLORS {
            let rgb = [(c >> 16) as u8, (c >> 8) as u8, c as u8];
            let (rect, resp) = ui.allocate_exact_size(vec2(side, 24.0), Sense::click());
            ui.painter().rect_filled(rect, 4, Color32::from_rgb(rgb[0], rgb[1], rgb[2]));
            let line = if o.color == rgb { Stroke::new(3.0, p.accent) } else { Stroke::new(1.0, p.key_edge) };
            ui.painter().rect_stroke(rect, 4, line, StrokeKind::Inside);
            if resp.on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
                o.color = rgb;
                if matches!(o.tool, Tool::Eraser | Tool::Pick) {
                    o.tool = Tool::Pencil;
                }
                o.touch();
            }
        }
    });
}

fn canvas(ui: &mut Ui, cx: &mut Cx, o: &mut Work, space: Rect) {
    let p = pal();
    let painter = ui.painter().with_clip_rect(space);
    painter.rect_filled(space, 12, p.canvas);
    let (gw, gh) = o.d.size();
    // a whole number of physical pixels for every point
    let ppp = ui.ctx().pixels_per_point();
    let room = space.shrink(10.0);
    let cell = ((room.width() / gw as f32).min(room.height() / gh as f32) * ppp).floor().max(1.0) / ppp;
    let size = vec2(gw as f32, gh as f32) * cell;
    let min = room.center() - size / 2.0;
    let rect = Rect::from_min_size(pos2((min.x * ppp).round() / ppp, (min.y * ppp).round() / ppp), size);
    let resp = ui.interact(rect, ui.id().with("canvas"), Sense::drag()).on_hover_cursor(egui::CursorIcon::Crosshair);
    let point = |q: egui::Pos2| (((q.x - rect.left()) / cell).floor() as i32, ((q.y - rect.top()) / cell).floor() as i32);

    match resp.interact_pointer_pos().filter(|_| resp.is_pointer_button_down_on() || resp.drag_started()) {
        Some(q) => {
            let at = point(q);
            let first = o.last.is_none();
            let from = o.last.unwrap_or(at);
            match o.tool {
                Tool::Pencil | Tool::Eraser => {
                    if first {
                        o.d.mark();
                    }
                    if first || from != at {
                        let color = if o.tool == Tool::Eraser { [0; 3] } else { o.color };
                        o.d.line(from, at, o.side as i32, color);
                    }
                }
                Tool::Fill if first && o.d.pick(at).is_some_and(|c| c != o.color) => {
                    o.d.mark();
                    o.d.fill(at, o.color);
                }
                Tool::Pick => o.color = o.d.pick(at).unwrap_or(o.color),
                Tool::Fill => {}
            }
            o.last = Some(at);
            o.touch();
        }
        None => o.last = None,
    }

    let tex = cx.tex.image(ui.ctx(), "design/canvas", o.d.frame(), false);
    w::paint_texture(&painter, rect, tex, WHITE);
    if cell >= 7.0 {
        let line = Stroke::new(1.0 / ppp, Color32::from_white_alpha(26));
        for i in 1..gw {
            painter.vline(rect.left() + i as f32 * cell, rect.y_range(), line);
        }
        for i in 1..gh {
            painter.hline(rect.x_range(), rect.top() + i as f32 * cell, line);
        }
    }
    if let Some(q) = resp.hover_pos() {
        let (x, y) = point(q);
        let side = if matches!(o.tool, Tool::Pencil | Tool::Eraser) { o.side as i32 } else { 1 };
        let off = (side - 1) / 2;
        let r = Rect::from_min_size(rect.min + vec2((x - off) as f32, (y - off) as f32) * cell, vec2(side as f32, side as f32) * cell);
        painter.rect_stroke(r.intersect(rect), 0, Stroke::new(1.0, Color32::BLACK), StrokeKind::Inside);
        painter.rect_stroke(r.intersect(rect), 0, Stroke::new(1.0, WHITE), StrokeKind::Outside);
    }
}

fn frame_keys(ui: &mut Ui, o: &mut Work) {
    w::row(ui, 33.0, 6.0, |ui| {
        let (at, n, room) = (o.d.now.at, o.d.now.frames.len(), !o.d.full());
        let mut done = true;
        if icon_key(ui, "plus", tr!("design.frame.add"), room, false) {
            o.d.add_frame(false);
        } else if icon_key(ui, "copy", tr!("design.frame.copy"), room, false) {
            o.d.add_frame(true);
        } else if icon_key(ui, "trash", tr!("design.frame.remove"), n > 1, false) {
            o.d.remove_frame();
        } else if icon_key(ui, "prev", tr!("design.frame.back"), at > 0, false) {
            o.d.move_frame(false);
        } else if icon_key(ui, "next", tr!("design.frame.forward"), at + 1 < n, false) {
            o.d.move_frame(true);
        } else {
            done = false;
        }
        if done {
            o.touch();
        }
        ui.add_space(6.0);
        w::text(ui, &tr!("design.frame.of", at = at + 1, n = n), w::font(13.0), pal().text);
        if n > 1 {
            ui.add_space(6.0);
            let ms = |v: i64| format!("{v} ms");
            let spin = Spin::new("delay", o.d.now.delay as i64, DELAYS.0 as i64, DELAYS.1 as i64).step(10).width(130.0).fmt(&ms);
            if let Some(v) = spin.show(ui) {
                o.d.now.delay = v as u32;
                o.d.changed = true;
                o.touch();
            }
        }
    });
}

/// The animation as it will be seen, and its frames.
fn strip(ui: &mut Ui, cx: &mut Cx, o: &mut Work) {
    let p = pal();
    let size = vec2(80.0, 64.0);
    w::row(ui, 74.0, 6.0, |ui| {
        let frames = o.d.now.frames.clone();
        if frames.len() > 1 {
            let (rect, resp) = ui.allocate_exact_size(size, Sense::hover());
            let t = ui.input(|i| i.time) * 1000.0 / o.d.now.delay as f64;
            let tex = cx.tex.image(ui.ctx(), "design/anim", &frames[t as usize % frames.len()], false);
            w::paint_texture(ui.painter(), rect, tex, WHITE);
            ui.painter().rect_stroke(rect, 3, Stroke::new(2.0, p.ok), StrokeKind::Outside);
            w::tip(resp, tr!("design.preview"));
            ui.ctx().request_repaint_after(Duration::from_millis(o.d.now.delay as u64));
            ui.add_space(8.0);
        }
        let rest = ui.available_rect_before_wrap();
        let list = egui::ScrollArea::horizontal().id_salt("frames").auto_shrink([false, false]);
        // a Ui of its own: this row would centre the list
        area(ui, rest, |ui| list.show(ui, |ui| {
            ui.horizontal_top(|ui| {
                ui.spacing_mut().item_spacing = vec2(6.0, 0.0);
                ui.add_space(2.0);
                for (i, f) in frames.iter().enumerate() {
                    let (rect, resp) = ui.allocate_exact_size(size + vec2(0.0, 4.0), Sense::click());
                    let rect = Rect::from_min_size(rect.min + vec2(0.0, 2.0), size);
                    let current = i == o.d.now.at;
                    if current && ui.data(|d| d.get_temp::<usize>(egui::Id::new("design/at"))) != Some(i) {
                        ui.data_mut(|d| d.insert_temp(egui::Id::new("design/at"), i));
                        resp.scroll_to_me(None);
                    }
                    if ui.is_rect_visible(rect) {
                        let tex = cx.tex.image(ui.ctx(), &format!("design/{i}"), f, false);
                        w::paint_texture(ui.painter(), rect, tex, WHITE);
                        let line = if current { Stroke::new(2.0, p.accent) } else { Stroke::new(1.0, p.key_edge) };
                        ui.painter().rect_stroke(rect, 3, line, StrokeKind::Outside);
                    }
                    if resp.on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
                        o.d.now.at = i;
                        o.touch();
                    }
                }
            });
        }));
    });
}

fn finish(ui: &mut Ui, cx: &Cx, o: &mut Work) {
    let p = pal();
    w::row(ui, 34.0, 8.0, |ui| {
        let mut name = o.d.now.doc.name.clone();
        if w::text_field(ui, &mut name, Field { hint: tr!("design.name.hint"), width: 200.0, ..Default::default() }).changed() {
            o.d.now.doc.name = name;
            o.d.changed = true;
            o.touch();
        }
        let kept = o.d.now.doc.saved.clone().filter(|id| !o.d.changed && cx.snap.image.gallery.iter().any(|g| g.id == *id));
        let save = Key::new(if kept.is_some() { tr!("design.saved") } else { tr!("design.save") }).icon(if kept.is_some() { "check" } else { "star" });
        let save = save.enabled(kept.is_none()).tip(tr!("design.save.tip")).show(ui).clicked();
        let send = Key::new(tr!("design.send")).icon("send").accent(true).show(ui).clicked();
        match kept {
            Some(id) if send => cx.send(Command::GallerySend(id)),
            None if save || send => match o.d.png() {
                Ok(png) => {
                    o.error = None;
                    let doc = &mut o.d.now.doc;
                    let replaces = doc.saved.replace(crate::gallery::hash(&png));
                    cx.send(Command::DesignSave { png: png.into(), name: doc.name.trim().to_string(), replaces, send });
                    o.d.changed = false;
                    o.touch();
                }
                Err(e) => o.error = Some(e),
            },
            _ => {}
        }
        if let Some(e) = &o.error {
            w::text_elided(ui, e, w::font(13.0), p.danger, None);
        }
    });
}

/// The gallery, to open one of its pictures as a drawing.
fn choose(ui: &mut Ui, cx: &mut Cx, o: &mut Work) {
    let p = pal();
    let items = &cx.snap.image.gallery;
    if items.is_empty() {
        w::text(ui, tr!("design.empty"), w::font(13.0), p.text_dim);
        return;
    }
    let size = vec2(120.0, 96.0);
    let cell = size + vec2(12.0, 28.0);
    let columns = ((ui.available_width() - 12.0) / cell.x).floor().max(1.0) as usize;
    egui::ScrollArea::vertical().id_salt("choose").auto_shrink([false, false]).show_rows(ui, cell.y, items.len().div_ceil(columns), |ui, rows| {
        for row in rows {
            w::row(ui, cell.y, 12.0, |ui| {
                for g in items.iter().skip(row * columns).take(columns) {
                    let (rect, resp) = ui.allocate_exact_size(vec2(size.x, cell.y), Sense::click());
                    let pic = Rect::from_min_size(rect.min + vec2(0.0, 2.0), size);
                    ui.painter().rect_filled(pic, 0, Color32::BLACK);
                    if let Some(f) = &g.thumb {
                        let tex = cx.tex.frame(ui.ctx(), &format!("g/{}", g.id), f, pic);
                        w::paint_texture(ui.painter(), pic, tex, WHITE);
                    }
                    if resp.hovered() {
                        ui.painter().rect_stroke(pic, 0, Stroke::new(2.0, p.accent), StrokeKind::Outside);
                    }
                    let name = g.name.rsplit_once('.').map_or(g.name.as_str(), |n| n.0);
                    let t = w::galley_elided(ui, name, w::font(12.0), p.text, size.x);
                    ui.painter().galley(pos2(pic.center().x - t.size().x / 2.0, pic.bottom() + 4.0), t, p.text);
                    if resp.on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
                        let (tx, rx) = mpsc::channel();
                        let (file, ctx) = (g.file.clone(), ui.ctx().clone());
                        std::thread::spawn(move || {
                            let _ = tx.send(media::load(&file, media::MAX_LOAD_FRAMES).map(|a| frames_of(&a)));
                            ctx.request_repaint();
                        });
                        o.opening = Some((name.to_string(), g.id.clone(), rx));
                        o.choosing = false;
                        o.error = None;
                    }
                }
            });
        }
    });
}
