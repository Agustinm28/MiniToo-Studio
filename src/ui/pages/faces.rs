//! Faces: the clocks of Divoom's store, written to the speaker's memory.

use super::area;
use crate::api::Command;
use crate::community::Art;
use crate::ui::Cx;
use crate::ui::theme::{WHITE, pal};
use crate::ui::widgets::{self as w, Field, Key};
use crate::watchfaces::{FAVORITES, Secret};
use egui::{Rect, Sense, Ui, pos2, vec2};

#[derive(Default)]
pub struct State {
    email: String,
    password: String,
    /// asked for the store once
    started: bool,
}

const FACTOR: f32 = 0.75;

pub fn show(ui: &mut Ui, cx: &mut Cx, st: &mut State) {
    let snap = cx.snap;
    let view = &snap.watchfaces;
    let p = pal();
    if !view.signed_in || !view.speaker {
        st.started = false;
    } else if !st.started {
        st.started = true;
        st.password.clear();
        if view.classes.is_empty() {
            cx.send(Command::FacesLoad);
        }
    }
    let full = ui.max_rect();
    area(ui, Rect::from_min_max(full.min + vec2(20.0, 20.0), full.max - vec2(20.0, 14.0)), |ui| {
        ui.spacing_mut().item_spacing = vec2(8.0, 12.0);
        w::page_header(ui, tr!("faces.title"), tr!("faces.subtitle"), |ui| {
            if view.signed_in && Key::new(tr!("faces.sign_out")).flat().show(ui).clicked() {
                cx.send(Command::FacesSignOut);
            }
        });
        if !view.signed_in {
            sign_in(ui, cx, st);
        } else if !view.speaker {
            w::hint(ui, tr!("faces.no_speaker"));
            if Key::new(tr!("community.retry")).icon("refresh").show(ui).clicked() {
                cx.send(Command::FacesLoad);
            }
            return;
        }
        if let Some(e) = &view.store.error {
            w::row(ui, 34.0, 8.0, |ui| {
                w::text(ui, e, w::font(13.0), p.danger);
                if view.signed_in && (view.classes.is_empty() || view.store.items.is_empty()) && Key::new(tr!("community.retry")).icon("refresh").show(ui).clicked() {
                    cx.send(if view.classes.is_empty() { Command::FacesLoad } else { Command::FacesMore });
                }
            });
        }
        if view.waiting || view.store.loading {
            w::row(ui, 20.0, 8.0, w::busy);
        }
        if !view.signed_in || view.classes.is_empty() {
            return;
        }
        let class = view.store.query.category;
        let mut keys = vec![Key::new(tr!("faces.favorites")).icon("star").flat().checked(class == FAVORITES)];
        keys.extend(view.classes.iter().map(|c| Key::new(&c.name).flat().checked(c.id == class as i64)));
        if let Some(i) = w::flow_keys(ui, None, keys, 4.0) {
            cx.send(Command::FacesClass(i.checked_sub(1).map_or(FAVORITES as i64, |i| view.classes[i].id)));
        }
        if let Some(note) = view.classes.iter().find(|c| c.id == class as i64).and_then(|c| c.note.as_deref()) {
            let ours = view.city.as_ref().map(|city| tr!("faces.weather_ours", city = city));
            badge(ui, ours.as_deref().filter(|_| note == tr!("faces.weather_note")).unwrap_or(note));
        }
        if class == FAVORITES && view.store.items.is_empty() && !view.store.loading {
            w::hint(ui, tr!("faces.favorites_empty"));
        }
        let (_, size) = w::screen_size(FACTOR);
        let list = ui.available_rect_before_wrap();
        let cols = ((list.width() / (size.x + 16.0)).floor() as usize).max(1);
        let cell = vec2((list.width() / cols as f32).floor(), size.y + 34.0);
        egui::ScrollArea::vertical().id_salt(("faces", view.store.query.category)).auto_shrink([false, false]).show(ui, |ui| {
            let rows = view.store.items.len().div_ceil(cols);
            let (all, _) = ui.allocate_exact_size(vec2(list.width(), rows as f32 * cell.y), Sense::hover());
            for (n, a) in view.store.items.iter().enumerate() {
                let r = Rect::from_min_size(all.min + vec2((n % cols) as f32 * cell.x, (n / cols) as f32 * cell.y), cell);
                if ui.is_rect_visible(r) {
                    face_cell(ui, cx, a, r);
                }
            }
            if view.store.more && !view.store.loading && view.store.error.is_none() && all.bottom() < ui.clip_rect().bottom() + 2.0 * cell.y {
                cx.send(Command::FacesMore);
            }
        });
    });
}

fn badge(ui: &mut Ui, text: &str) {
    let p = pal();
    let g = w::galley_elided(ui, text, w::font(12.0), p.text, ui.available_width() - 20.0);
    let (r, _) = ui.allocate_exact_size(g.size() + vec2(20.0, 10.0), Sense::hover());
    ui.painter().rect(r, 6.0, p.accent.gamma_multiply(0.15), egui::Stroke::new(1.0, p.accent), egui::StrokeKind::Inside);
    ui.painter().galley(r.min + vec2(10.0, 5.0), g, p.text);
}

fn sign_in(ui: &mut Ui, cx: &mut Cx, st: &mut State) {
    w::hint(ui, tr!("faces.sign_in_hint"));
    let mut go = false;
    w::row(ui, 34.0, 8.0, |ui| {
        let r = w::text_field(ui, &mut st.email, Field { hint: tr!("faces.email"), width: 220.0, ..Default::default() });
        go |= w::submitted(ui, &r);
        let r = w::text_field(ui, &mut st.password, Field { hint: tr!("faces.password"), width: 180.0, password: true, ..Default::default() });
        go |= w::submitted(ui, &r);
        let ready = !st.email.trim().is_empty() && !st.password.is_empty() && !cx.snap.watchfaces.waiting;
        go |= Key::new(tr!("faces.sign_in")).enabled(ready).show(ui).clicked();
        go &= ready;
    });
    if go {
        cx.send(Command::FacesSignIn { email: st.email.clone(), password: Secret(std::mem::take(&mut st.password)) });
    }
    w::hint_small(ui, tr!("faces.privacy"), 11.0);
}

fn face_cell(ui: &mut Ui, cx: &mut Cx, a: &Art, cell: Rect) {
    let p = pal();
    let view = &cx.snap.watchfaces;
    let (_, size) = w::screen_size(FACTOR);
    let min = pos2((cell.center().x - size.x / 2.0).round(), cell.top() + 4.0);
    let hit = Rect::from_min_size(min, vec2(size.x, size.y + 22.0));
    let resp = ui.interact(hit, ui.id().with(("face", a.id)), Sense::click()).on_hover_cursor(egui::CursorIcon::PointingHand);
    let painter = ui.painter().clone();
    let shown = view.shown == Some(a.id);
    let glass = w::paint_screen_frame(&painter, min, FACTOR, shown, false);
    if let Some((f, _)) = &a.thumb {
        let tex = cx.tex.frame(ui.ctx(), &format!("face{}", a.id), f, glass);
        painter.image(tex, glass, Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)), WHITE);
    }
    if view.store.busy == Some(a.id) {
        w::child(ui, Rect::from_center_size(glass.center(), vec2(24.0, 24.0)), |ui| w::busy(ui));
    }
    let g = w::galley_elided(ui, &a.name, w::font(11.0), p.text, size.x);
    painter.galley(pos2(cell.center().x - g.size().x / 2.0, min.y + size.y + 5.0), g, p.text);
    let favorite = view.favorites.contains(&a.id);
    let over = ui.rect_contains_pointer(hit);
    let mut starred = false;
    if favorite || over {
        let r = Rect::from_min_size(glass.min + vec2(3.0, 3.0), vec2(22.0, 22.0));
        let tip = if favorite { tr!("image.thumb.unfavorite") } else { tr!("image.thumb.favorite") };
        starred = w::mini_key(ui, r, "star", favorite, tip).clicked();
        if starred {
            cx.send(Command::FaceFavorite(a.id, !favorite));
        }
    }
    if resp.clicked() && !starred {
        cx.send(Command::FaceShow(a.id));
    }
    w::tip(resp, &format!("{}\n{}", a.name, tr!("faces.tip")));
}
