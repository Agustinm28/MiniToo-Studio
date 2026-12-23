//! Community: works of other people from the Divoom service, to the speaker or the gallery.

use super::area;
use crate::api::{Command, Fit};
use crate::community::{Art, CATEGORIES, Query, file_end};
use crate::ui::Cx;
use crate::ui::theme::{WHITE, pal};
use crate::ui::widgets::{self as w, Field, Key};
use egui::{Rect, Sense, Ui, pos2, vec2};

#[derive(Default)]
pub struct State {
    text: String,
    started: bool,
}

const FACTOR: f32 = 0.75;

pub fn show(ui: &mut Ui, cx: &mut Cx, st: &mut State) {
    let snap = cx.snap;
    let view = &snap.community;
    if !st.started {
        st.started = true;
        st.text = view.query.text.clone();
        if !view.more && view.items.is_empty() {
            cx.send(Command::CommunityFind(Query::default()));
        }
    }
    let p = pal();
    let full = ui.max_rect();
    area(ui, Rect::from_min_max(full.min + vec2(20.0, 20.0), full.max - vec2(20.0, 14.0)), |ui| {
        ui.spacing_mut().item_spacing = vec2(8.0, 12.0);
        w::page_header(ui, tr!("community.title"), tr!("community.subtitle"), |ui| {
            let fits = [(tr!("image.fit.crop"), None), (tr!("image.fit.fit"), None), (tr!("image.fit.stretch"), None)];
            if let Some(i) = w::tabs(ui, &fits, view.fit as usize) {
                cx.send(Command::CommunityFit(Fit::from_i64(i as i64)));
            }
        });
        w::row(ui, 34.0, 8.0, |ui| {
            let r = w::text_field(ui, &mut st.text, Field { hint: tr!("community.search"), width: 200.0, ..Default::default() });
            let find = w::submitted(ui, &r);
            if Key::new(tr!("community.find")).icon("search").show(ui).clicked() || find {
                cx.send(Command::CommunityFind(Query { text: st.text.trim().to_string(), ..view.query.clone() }));
            }
            if !view.query.text.is_empty() {
                ui.add_space(8.0);
                let sorts = [(tr!("community.latest"), None), (tr!("community.popular"), None)];
                if let Some(i) = w::tabs(ui, &sorts, view.query.popular as usize) {
                    cx.send(Command::CommunityFind(Query { popular: i == 1, ..view.query.clone() }));
                }
            }
            if view.loading {
                w::busy(ui);
            }
        });
        let keys = CATEGORIES.iter().map(|(id, name)| Key::new(tr!(*name)).flat().checked(view.query.text.is_empty() && *id == view.query.category)).collect();
        if let Some(i) = w::flow_keys(ui, None, keys, 4.0) {
            st.text.clear();
            cx.send(Command::CommunityFind(Query { text: String::new(), category: CATEGORIES[i].0, popular: view.query.popular }));
        }
        if let Some(e) = &view.error {
            w::row(ui, 34.0, 8.0, |ui| {
                w::text(ui, e, w::font(13.0), p.danger);
                if view.more && Key::new(tr!("community.retry")).icon("refresh").show(ui).clicked() {
                    cx.send(Command::CommunityMore);
                }
            });
        }
        if view.items.is_empty() && !view.loading && view.error.is_none() && !view.more {
            w::hint(ui, tr!("community.empty"));
        }
        let (_, size) = w::screen_size(FACTOR);
        let list = ui.available_rect_before_wrap();
        let cols = ((list.width() / (size.x + 16.0)).floor() as usize).max(1);
        let cell_w = (list.width() / cols as f32).floor();
        let cell_h = size.y + 48.0;
        egui::ScrollArea::vertical().id_salt(("community", &view.query.text, view.query.category, view.query.popular)).auto_shrink([false, false]).show(ui, |ui| {
            let rows = view.items.len().div_ceil(cols);
            let (all, _) = ui.allocate_exact_size(vec2(list.width(), rows as f32 * cell_h), Sense::hover());
            for (n, a) in view.items.iter().enumerate() {
                let cell = Rect::from_min_size(all.min + vec2((n % cols) as f32 * cell_w, (n / cols) as f32 * cell_h), vec2(cell_w, cell_h));
                if ui.is_rect_visible(cell) {
                    art_cell(ui, cx, a, cell);
                }
            }
            // the next page comes when the end is near
            if view.more && !view.loading && view.error.is_none() && all.bottom() < ui.clip_rect().bottom() + 2.0 * cell_h {
                cx.send(Command::CommunityMore);
            }
        });
    });
}

fn art_cell(ui: &mut Ui, cx: &mut Cx, a: &Art, cell: Rect) {
    let p = pal();
    let (bezel, size) = w::screen_size(FACTOR);
    let min = pos2((cell.center().x - size.x / 2.0).round(), cell.top() + 4.0);
    let frame = Rect::from_min_size(min, size);
    let hit = Rect::from_min_size(min, vec2(size.x, size.y + 38.0));
    let id = ui.id().with(("art", a.id));
    let resp = ui.interact(hit, id, Sense::click()).on_hover_cursor(egui::CursorIcon::PointingHand);
    let hovered = ui.rect_contains_pointer(hit);
    let painter = ui.painter().clone();
    let end = file_end(a.id);
    let saved = cx.snap.image.gallery.iter().any(|g| g.name.ends_with(&end));
    let glass = w::paint_screen_frame(&painter, min, FACTOR, false, false);
    if let Some((f, frames)) = &a.thumb {
        let tex = cx.tex.frame(ui.ctx(), &format!("art{}", a.id), f, glass);
        // the square work is 128 pixels in the middle of 160×128
        let part = match cx.snap.community.fit {
            Fit::Crop => vec2(0.8, 0.8),
            Fit::Fit => vec2(1.0, 1.0),
            Fit::Stretch => vec2(0.8, 1.0),
        };
        painter.image(tex, glass, Rect::from_center_size(pos2(0.5, 0.5), part), WHITE);
        if *frames > 1 {
            let ps = w::plate_size("gif");
            w::paint_plate(&painter, pos2(glass.left() + 3.0, glass.bottom() - 3.0 - ps.y), "gif", p.plate, p.plate_text);
        }
    }
    if cx.snap.community.busy == Some(a.id) {
        w::child(ui, Rect::from_center_size(glass.center(), vec2(24.0, 24.0)), |ui| w::busy(ui));
    }
    let author = tr!("community.by", author = a.author);
    for (n, (text, color)) in [(a.name.as_str(), p.text), (author.as_str(), p.text_dim)].into_iter().enumerate() {
        let g = w::galley_elided(ui, text, w::font(11.0), color, size.x);
        painter.galley(pos2(frame.center().x - g.size().x / 2.0, frame.bottom() + 5.0 + n as f32 * 15.0), g, color);
    }
    let mut on_key = false;
    if hovered || saved {
        let r = Rect::from_min_size(min + vec2(bezel + 3.0, bezel + 3.0), vec2(22.0, 22.0));
        let (icon, tip) = if saved { ("check", tr!("community.saved")) } else { ("down", tr!("community.save")) };
        if w::mini_key(ui, r, icon, saved, tip).clicked() {
            cx.send(Command::CommunityGet(a.id, false));
            on_key = true;
        }
    }
    if hovered {
        let r = Rect::from_min_size(frame.max - vec2(bezel + 25.0, bezel + 25.0), vec2(22.0, 22.0));
        if w::mini_key(ui, r, "send", true, tr!("image.send")).clicked() {
            cx.send(Command::CommunityGet(a.id, true));
            on_key = true;
        }
    }
    if resp.clicked() && !on_key {
        cx.send(Command::CommunityGet(a.id, true));
    }
    let name = if a.name.is_empty() { String::new() } else { format!("{}\n", a.name) };
    w::tip(resp, &format!("{name}{author}  ·  ♥ {}\n{}", a.likes, tr!("community.tip")));
}
