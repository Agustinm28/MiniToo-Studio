//! Faces: the user's own and the clocks of Divoom's store, written to the speaker's memory.

use super::area;
use crate::api::{Builtin, Command};
use crate::community::Art;
use crate::ui::Cx;
use crate::ui::theme::{WHITE, hex, pal};
use crate::ui::widgets::{self as w, Field, Key};
use crate::ownface::{self, Layout, Mine, Place, SIZES};
use crate::ui::textures;
use crate::watchfaces::{FAVORITES, Secret};
use egui::{Rect, Sense, Ui, pos2, vec2};

#[derive(Default)]
pub struct State {
    email: String,
    password: String,
    /// asked for the store once
    started: bool,
    /// the class shown on the store's tab
    class: Option<i64>,
    /// the class already asked for
    asked: Option<i64>,
    /// the screens the speaker brings, not the store
    builtin: bool,
    /// the favorite pictures, not the faces
    pictures: bool,
    /// choosing the background of a new face
    picking: bool,
}

const FACTOR: f32 = 0.75;

/// The space of a page under the tabs.
fn page(ui: &mut Ui, add: impl FnOnce(&mut Ui)) {
    let full = ui.max_rect();
    area(ui, Rect::from_min_max(full.min + vec2(20.0, 20.0), full.max - vec2(20.0, 14.0)), |ui| {
        ui.spacing_mut().item_spacing = vec2(8.0, 12.0);
        add(ui);
    });
}

pub fn own(ui: &mut Ui, cx: &mut Cx, st: &mut State) {
    page(ui, |ui| {
        if let Some(e) = &cx.snap.watchfaces.store.error {
            w::text(ui, e, w::font(13.0), pal().danger);
        }
        if cx.snap.own_faces.draft.is_some() {
            st.picking = false;
            editor(ui, cx);
        } else if st.picking {
            picker(ui, cx, st);
        } else {
            my_faces(ui, cx, st);
        }
    });
}

/// The store has one list, for the class or for the favorites: asks once for the one of this tab.
fn ask(cx: &Cx, st: &mut State, class: i64) {
    let now = cx.snap.watchfaces.store.query.category as i64;
    if now == class {
        st.asked = None;
    } else if st.asked != Some(class) {
        st.asked = Some(class);
        cx.send(Command::FacesClass(class));
    }
}

pub fn store(ui: &mut Ui, cx: &mut Cx, st: &mut State) {
    let view = &cx.snap.watchfaces;
    page(ui, |ui| {
        let ready = view.signed_in && view.speaker && !view.classes.is_empty();
        let class = st.class.filter(|id| view.classes.iter().any(|c| c.id == *id)).or(view.classes.first().map(|c| c.id));
        let mut keys = vec![Key::new(tr!("faces.builtin")).icon("device").flat().checked(st.builtin)];
        if ready {
            keys.extend(view.classes.iter().map(|c| Key::new(&c.name).flat().checked(!st.builtin && Some(c.id) == class)));
        } else {
            keys.push(Key::new(tr!("ownface.store")).flat().checked(!st.builtin));
        }
        if view.signed_in {
            keys.push(Key::new(tr!("faces.sign_out")).icon("close").flat());
        }
        let count = keys.len();
        if let Some(i) = w::flow_keys(ui, None, keys, 4.0) {
            if view.signed_in && i == count - 1 {
                return cx.send(Command::FacesSignOut);
            }
            st.builtin = i == 0;
            if ready && i > 0 {
                st.class = Some(view.classes[i - 1].id);
                // again, if it was already the one: the way to read it anew
                cx.send(Command::FacesClass(view.classes[i - 1].id));
                st.asked = st.class;
            }
            return;
        }
        if st.builtin {
            w::row(ui, 34.0, 8.0, |ui| {
                for (name, icon, screen) in [("device_page.builtin.cosmonaut", "sparkle", Builtin::Cosmonaut), ("device_page.builtin.gallery", "image", Builtin::Gallery)] {
                    if Key::new(tr!(name)).icon(icon).show(ui).clicked() {
                        cx.send(Command::Builtin(screen));
                    }
                }
            });
            w::hint(ui, tr!("device_page.builtin.hint"));
            return;
        }
        if !connected(ui, cx, st) {
            return;
        }
        if let Some(id) = class {
            ask(cx, st, id);
        }
        if let Some(note) = view.classes.iter().find(|c| Some(c.id) == class).and_then(|c| c.note.as_deref()) {
            let ours = view.city.as_ref().map(|city| tr!("faces.weather_ours", city = city));
            badge(ui, ours.as_deref().filter(|_| note == tr!("faces.weather_note")).unwrap_or(note));
        }
        if class == Some(view.store.query.category as i64) {
            faces(ui, cx);
        }
    });
}

pub fn favorites(ui: &mut Ui, cx: &mut Cx, st: &mut State) {
    let view = &cx.snap.watchfaces;
    page(ui, |ui| {
        let keys = [(tr!("nav.store"), "clock"), (tr!("nav.image"), "image")];
        let keys = keys.iter().enumerate().map(|(i, (name, icon))| Key::new(name).icon(icon).flat().checked(st.pictures == (i == 1))).collect();
        if let Some(i) = w::flow_keys(ui, None, keys, 4.0) {
            st.pictures = i == 1;
        }
        if st.pictures {
            let items: Vec<_> = cx.snap.image.gallery.iter().filter(|g| g.favorite).collect();
            if items.is_empty() {
                w::hint(ui, tr!("image.gallery.empty_favorites"));
            }
            grid(ui, "favorite-pictures", items.len(), |ui, n, r| {
                let i = items[n];
                let resp = screen_cell(ui, cx, &format!("f/{}", i.id), &i.name, i.thumb.as_ref(), false, r).0;
                if resp.clicked() {
                    cx.send(Command::GallerySend(i.id.clone()));
                }
                w::tip(resp, &format!("{}\n{}", i.name, tr!("image.send")));
            });
            return;
        }
        if !connected(ui, cx, st) {
            return;
        }
        ask(cx, st, FAVORITES as i64);
        if view.store.query.category != FAVORITES {
            return;
        }
        if view.store.items.is_empty() && !view.store.loading {
            w::hint(ui, tr!("faces.favorites_empty"));
        }
        faces(ui, cx);
    });
}

/// The account and the speaker's number, that the store needs, and its errors. False when it can not be shown.
fn connected(ui: &mut Ui, cx: &mut Cx, st: &mut State) -> bool {
    let view = &cx.snap.watchfaces;
    if !view.signed_in || !view.speaker {
        st.started = false;
    } else if !st.started {
        st.started = true;
        st.password.clear();
        if view.classes.is_empty() {
            cx.send(Command::FacesLoad);
        }
    }
    if !view.signed_in {
        sign_in(ui, cx, st);
    } else if !view.speaker {
        w::hint(ui, tr!("faces.no_speaker"));
        if Key::new(tr!("community.retry")).icon("refresh").show(ui).clicked() {
            cx.send(Command::FacesLoad);
        }
        return false;
    }
    if let Some(e) = &view.store.error {
        w::row(ui, 34.0, 8.0, |ui| {
            w::text(ui, e, w::font(13.0), pal().danger);
            if view.signed_in && (view.classes.is_empty() || view.store.items.is_empty()) && Key::new(tr!("community.retry")).icon("refresh").show(ui).clicked() {
                cx.send(if view.classes.is_empty() { Command::FacesLoad } else { Command::FacesMore });
            }
        });
    }
    if view.waiting || view.store.loading {
        w::row(ui, 20.0, 8.0, w::busy);
    }
    view.signed_in && !view.classes.is_empty()
}

/// The faces of the store's list.
fn faces(ui: &mut Ui, cx: &mut Cx) {
    let view = &cx.snap.watchfaces;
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
}

/// A grid of screens; `draw` gets the place of each.
fn grid(ui: &mut Ui, id: &str, count: usize, mut draw: impl FnMut(&mut Ui, usize, Rect)) {
    let (_, size) = w::screen_size(FACTOR);
    let list = ui.available_rect_before_wrap();
    let cols = ((list.width() / (size.x + 16.0)).floor() as usize).max(1);
    let cell = vec2((list.width() / cols as f32).floor(), size.y + 34.0);
    egui::ScrollArea::vertical().id_salt(id).auto_shrink([false, false]).show(ui, |ui| {
        let (all, _) = ui.allocate_exact_size(vec2(list.width(), count.div_ceil(cols) as f32 * cell.y), Sense::hover());
        for n in 0..count {
            let r = Rect::from_min_size(all.min + vec2((n % cols) as f32 * cell.x, (n / cols) as f32 * cell.y), cell);
            if ui.is_rect_visible(r) {
                draw(ui, n, r);
            }
        }
    });
}

/// A screen with a name under it: the response, the glass and whether the pointer is over.
fn screen_cell(ui: &mut Ui, cx: &mut Cx, id: &str, name: &str, thumb: Option<&crate::frame::Frame>, lit: bool, cell: Rect) -> (egui::Response, Rect, bool) {
    let p = pal();
    let (_, size) = w::screen_size(FACTOR);
    let min = pos2((cell.center().x - size.x / 2.0).round(), cell.top() + 4.0);
    let hit = Rect::from_min_size(min, vec2(size.x, size.y + 22.0));
    let resp = ui.interact(hit, ui.id().with(id), Sense::click()).on_hover_cursor(egui::CursorIcon::PointingHand);
    let painter = ui.painter().clone();
    let glass = w::paint_screen_frame(&painter, min, FACTOR, lit, false);
    if let Some(f) = thumb {
        let tex = cx.tex.frame(ui.ctx(), id, f, glass);
        w::paint_texture(&painter, glass, tex, WHITE);
    }
    let g = w::galley_elided(ui, name, w::font(11.0), p.text, size.x);
    painter.galley(pos2(cell.center().x - g.size().x / 2.0, min.y + size.y + 5.0), g, p.text);
    (resp, glass, ui.rect_contains_pointer(hit))
}

fn my_faces(ui: &mut Ui, cx: &mut Cx, st: &mut State) {
    let mine = &cx.snap.own_faces.mine;
    let full = mine.len() >= ownface::SLOTS as usize;
    w::row(ui, 34.0, 10.0, |ui| {
        if Key::new(tr!("ownface.new")).icon("plus").accent(true).enabled(!full).show(ui).clicked() {
            st.picking = true;
            cx.send(Command::GalleryFilter(crate::api::GalleryFilter::All));
        }
        w::hint(ui, &if full { tr!("ownface.full", n = ownface::SLOTS) } else { tr!("ownface.hint").to_string() });
    });
    grid(ui, "own-faces", mine.len(), |ui, n, r| own_cell(ui, cx, &mine[n], r));
}

fn own_cell(ui: &mut Ui, cx: &mut Cx, m: &Mine, cell: Rect) {
    let view = &cx.snap.watchfaces;
    let id = Some(ownface::id(m.slot));
    let (resp, glass, over) = screen_cell(ui, cx, &format!("own{}", m.slot), &m.name, m.thumb.as_ref(), view.shown == id, cell);
    if view.store.busy == id {
        w::child(ui, Rect::from_center_size(glass.center(), vec2(24.0, 24.0)), |ui| w::busy(ui));
    } else if over {
        let r = Rect::from_min_size(glass.min + vec2(3.0, 3.0), vec2(22.0, 22.0));
        if w::mini_key(ui, r, "pencil", false, tr!("ownface.edit")).clicked() {
            return cx.send(Command::OwnFaceEdit(m.slot));
        }
        let r = Rect::from_min_size(pos2(glass.right() - 25.0, glass.top() + 3.0), vec2(22.0, 22.0));
        if w::mini_key(ui, r, "trash", false, tr!("ownface.remove")).clicked() {
            return cx.send(Command::OwnFaceRemove(m.slot));
        }
    }
    if resp.clicked() {
        cx.send(Command::OwnFaceShow(m.slot));
    }
    w::tip(resp, &format!("{}\n{}", m.name, tr!("faces.tip")));
}

fn picker(ui: &mut Ui, cx: &mut Cx, st: &mut State) {
    let items = &cx.snap.image.gallery;
    w::row(ui, 34.0, 10.0, |ui| {
        if Key::new(tr!("ownface.cancel")).icon("prev").show(ui).clicked() {
            st.picking = false;
        }
        if Key::new(tr!("ownface.other")).icon("image").show(ui).clicked() {
            st.picking = false;
            cx.send(Command::SetPage(crate::ui::IMAGE_PAGE));
        }
        w::hint(ui, tr!("ownface.pick"));
    });
    grid(ui, "own-pick", items.len(), |ui, n, r| {
        let i = &items[n];
        if screen_cell(ui, cx, &format!("g/{}", i.id), &i.name, i.thumb.as_ref(), false, r).0.clicked() {
            cx.send(Command::OwnFaceNew(Some(i.id.clone())));
        }
    });
}

fn editor(ui: &mut Ui, cx: &mut Cx) {
    let p = pal();
    let own = &cx.snap.own_faces;
    let Some(d) = &own.draft else { return };
    let (mut name, mut design) = (d.name.clone(), d.design.clone());
    let all = ui.available_rect_before_wrap();
    let factor = if all.width() < 720.0 { 1.25 } else { 2.0 };
    let (_, size) = w::screen_size(factor);
    let glass = w::paint_screen_frame(ui.painter(), all.min, factor, false, false);
    if let Some((i, f)) = textures::anim_frame(ui.ctx(), &d.preview) {
        let tex = cx.tex.frame(ui.ctx(), &format!("own-preview/{i}"), f, glass);
        w::paint_texture(ui.painter(), glass, tex, WHITE);
    }
    drag_places(ui, glass, &d.places, &mut design);
    area(ui, Rect::from_min_max(pos2(all.left() + size.x + 24.0, all.top()), all.max), |ui| {
        ui.spacing_mut().item_spacing = vec2(8.0, 12.0);
        w::text_field(ui, &mut name, Field { hint: tr!("ownface.name"), width: 240.0, ..Default::default() });
        let keys = Layout::ALL.map(|l| Key::new(l.title()).flat().checked(l == design.layout));
        if let Some(i) = w::flow_keys(ui, None, keys.into(), 4.0) {
            design.layout = Layout::ALL[i];
            let new = ownface::Design::default();
            (design.moved, design.size) = (new.moved, new.size);
        }
        w::hint(ui, tr!("ownface.drag"));
        w::row(ui, 28.0, 6.0, |ui| {
            for c in ownface::COLORS {
                let (r, resp) = ui.allocate_exact_size(vec2(24.0, 24.0), Sense::click());
                ui.painter().rect_filled(r, 5.0, hex(c));
                if c == design.color {
                    ui.painter().rect_stroke(r.expand(2.0), 6.0, egui::Stroke::new(2.0, p.accent), egui::StrokeKind::Outside);
                }
                if resp.clicked() {
                    design.color = c;
                }
            }
            let [_, r, g, b] = design.color.to_be_bytes();
            let mut rgb = [r, g, b];
            if w::tip(ui.color_edit_button_srgb(&mut rgb), tr!("ownface.color")).changed() {
                design.color = u32::from_be_bytes([0, rgb[0], rgb[1], rgb[2]]);
            }
        });
        let system = crate::fonts::families(crate::live::clock::face_letters);
        if system.is_none() {
            ui.ctx().request_repaint_after(std::time::Duration::from_millis(100));
        }
        let mut fonts = vec![tr!("ownface.font.wide"), tr!("ownface.font.narrow")];
        fonts.extend(system.unwrap_or_default().iter().map(String::as_str));
        let known = fonts.iter().skip(2).position(|f| *f == design.font).map(|i| i + 2);
        if let Some(i) = w::combo(ui, "own-font", &fonts, known.unwrap_or(design.mono as usize), 240.0) {
            design.mono = i == 1;
            design.font = if i < 2 { String::new() } else { fonts[i].to_string() };
        }
        if w::checkbox(ui, design.outline, tr!("ownface.outline"), true).clicked() {
            design.outline = !design.outline;
        }
        if w::checkbox(ui, design.weather, tr!("ownface.weather"), true).clicked() {
            design.weather = !design.weather;
        }
        if design.weather {
            let city = cx.snap.watchfaces.city.as_ref();
            w::hint(ui, &city.map_or(tr!("faces.weather_note").to_string(), |city| tr!("faces.weather_ours", city = city)));
        }
        ui.add_space(6.0);
        w::row(ui, 40.0, 8.0, |ui| {
            if Key::new(tr!("image.send")).icon("send").accent(true).enabled(!own.saving).show(ui).clicked() {
                cx.send(Command::OwnFaceSave { send: true });
            }
            if Key::new(tr!("ownface.save")).enabled(!own.saving).show(ui).clicked() {
                cx.send(Command::OwnFaceSave { send: false });
            }
            if Key::new(tr!("ownface.cancel")).flat().enabled(!own.saving).show(ui).clicked() {
                cx.send(Command::OwnFaceCancel);
            }
        });
        w::hint(ui, tr!("ownface.memory"));
    });
    if name != d.name || design != d.design {
        cx.send(Command::OwnFaceChange(name, design));
    }
}

/// The time, the date and the weather follow the mouse over the preview; a corner resizes them.
fn drag_places(ui: &mut Ui, glass: Rect, places: &[Place], design: &mut ownface::Design) {
    let unit = glass.width() / 160.0;
    let accent = pal().accent;
    for place in places {
        let (i, [x, y, w, h]) = (place.part, place.rect);
        let rect = Rect::from_min_size(glass.min + vec2(x as f32, y as f32) * unit, vec2(w as f32, h as f32) * unit);
        let id = ui.id().with(("own-place", i));
        let body = ui.interact(rect, id, Sense::drag()).on_hover_and_drag_cursor(egui::CursorIcon::Grab);
        let corner = Rect::from_center_size(rect.max - vec2(4.0, 4.0), vec2(16.0, 16.0));
        let corner = ui.interact(corner, id.with("corner"), Sense::drag()).on_hover_and_drag_cursor(egui::CursorIcon::ResizeNwSe);
        if [&body, &corner].iter().any(|r| r.hovered() || r.dragged()) {
            ui.painter().rect_stroke(rect, 3.0, egui::Stroke::new(1.0, accent), egui::StrokeKind::Inside);
            ui.painter().rect_filled(Rect::from_center_size(rect.max - vec2(4.0, 4.0), vec2(8.0, 8.0)), 2.0, accent);
        }
        if body.drag_started() || corner.drag_started() {
            ui.data_mut(|m| m.insert_temp(id, (design.moved[i], *place)));
        }
        let Some((was, start)) = ui.data(|m| m.get_temp::<((i16, i16), Place)>(id)) else { continue };
        let [x, y, w, h] = start.rect;
        let from = ui.input(|i| i.pointer.press_origin());
        let by = |r: &egui::Response| from.zip(r.interact_pointer_pos()).filter(|_| r.dragged()).map(|(a, b)| (b - a) / unit);
        if let Some(d) = by(&body) {
            // not further than the edge, or it would lag on the way back
            let by = |d: f32, at: i32, size: i32, all: i32| (d.round() as i32).clamp(-at, (all - size - at).max(-at)) as i16;
            design.moved[i] = (was.0 + by(d.x, x, w, 160), was.1 + by(d.y, y, h, 128));
        }
        if let Some(d) = by(&corner) {
            let (w, h) = (w as f32, h as f32);
            let times = ((w + d.x) * w + (h + d.y) * h) / (w * w + h * h);
            design.size[i] = ((start.size as f32 * times).round() as i32).clamp(*SIZES.start() as i32, *SIZES.end() as i32) as u16;
            // the opposite corner stays
            design.moved[i] = (0, 0);
            if let Some(p) = crate::live::clock::face_places(design).iter().find(|p| p.part == i) {
                design.moved[i] = ((x - p.rect[0]) as i16, (y - p.rect[1]) as i16);
            }
        }
    }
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
