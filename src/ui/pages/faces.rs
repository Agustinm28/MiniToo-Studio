//! Faces: the user's own and the clocks of Divoom's store, written to the speaker's memory.

use super::{IMAGE_FILTERS, area, editor, pick_files, pick_folder};
use crate::api::{Builtin, Command, GalleryFilter, GalleryItemView};
use crate::community::{self, Art};
use crate::ui::{Cx, FACES_PAGE};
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
    /// the class shown on the store's tab
    class: Option<i64>,
    /// the class already asked for
    asked: Option<i64>,
    /// the screens the speaker brings, not the store
    builtin: bool,
    favorites: Origin,
}

/// Where a favorite comes from.
#[derive(Clone, Copy, Default, PartialEq)]
enum Origin {
    #[default]
    All,
    Own,
    Store,
    Community,
}

enum Favorite<'a> {
    Picture(&'a GalleryItemView),
    Face(&'a Art),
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

pub fn own(ui: &mut Ui, cx: &mut Cx, st: &mut editor::State) {
    st.start(ui.ctx(), cx);
    page(ui, |ui| {
        let store = &cx.snap.watchfaces.store.error;
        for e in [store, &st.error].into_iter().flatten() {
            w::text_elided(ui, e, w::font(13.0), pal().danger, None);
        }
        if st.is_open() {
            editor::show(ui, cx, st);
        } else {
            gallery(ui, cx, st);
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

pub fn favorites(ui: &mut Ui, cx: &mut Cx, st: &mut State, ed: &mut editor::State) {
    let snap = cx.snap;
    let view = &snap.watchfaces;
    ed.start(ui.ctx(), cx);
    page(ui, |ui| {
        let origins = [
            (Origin::All, tr!("faces.favorites_all"), "star"),
            (Origin::Own, tr!("ownface.title"), "image"),
            (Origin::Store, tr!("nav.store"), "clock"),
            (Origin::Community, tr!("nav.community"), "sparkle"),
        ];
        let keys = origins.iter().map(|(o, name, icon)| Key::new(name).icon(icon).flat().checked(st.favorites == *o)).collect();
        if let Some(i) = w::flow_keys(ui, None, keys, 4.0) {
            st.favorites = origins[i].0;
        }
        let origin = st.favorites;
        let has = |o| origin == Origin::All || origin == o;
        let ready = match origin {
            Origin::Store => connected(ui, cx, st),
            Origin::All => begin(cx, st),
            _ => false,
        };
        if origin == Origin::Store && !ready {
            return;
        }
        let mut items: Vec<Favorite> = Vec::new();
        for g in snap.image.gallery.iter().filter(|g| g.favorite) {
            if has(if community::is_file(&g.name) { Origin::Community } else { Origin::Own }) {
                items.push(Favorite::Picture(g));
            }
        }
        if ready {
            ask(cx, st, FAVORITES as i64);
        }
        let listed = ready && view.store.query.category == FAVORITES;
        if listed {
            items.extend(view.store.items.iter().map(Favorite::Face));
        }
        // those of the store need the account to be shown
        let missing = has(Origin::Store) && !view.favorites.is_empty() && !listed;
        if missing && view.signed_in && view.store.error.is_none() {
            w::row(ui, 20.0, 8.0, w::busy);
        } else if missing {
            w::hint(ui, tr!("faces.favorites_store"));
        } else if items.is_empty() && !(listed && view.store.loading) {
            w::hint(ui, tr!("faces.favorites_empty"));
        }
        grid(ui, "favorites", items.len(), |ui, n, r| match items[n] {
            Favorite::Picture(i) => own_cell(ui, cx, ed, i, r),
            Favorite::Face(a) => face_cell(ui, cx, a, r),
        });
    });
}

/// Asks for the store the first time; true when it can be shown.
fn begin(cx: &Cx, st: &mut State) -> bool {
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
    view.signed_in && view.speaker && !view.classes.is_empty()
}

/// The account and the speaker's number, that the store needs, and its errors. False when it can not be shown.
fn connected(ui: &mut Ui, cx: &mut Cx, st: &mut State) -> bool {
    let view = &cx.snap.watchfaces;
    begin(cx, st);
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

fn choose_folder(cx: &Cx) {
    let core = cx.core.clone();
    pick_folder(tr!("image.folder_dialog_title"), move |dir| core.send(Command::SetFolder(Some(dir))));
}

/// All that the user made or opened, or a folder.
fn gallery(ui: &mut Ui, cx: &mut Cx, st: &mut editor::State) {
    let img = &cx.snap.image;
    if let Some(e) = &img.error {
        w::text_elided(ui, e, w::font(13.0), pal().danger, None);
    }
    w::row(ui, 34.0, 8.0, |ui| {
        if Key::new(tr!("ownface.new")).icon("plus").accent(true).show(ui).clicked() {
            st.create(cx);
        }
        if Key::new(tr!("ownface.add")).icon("open").tip(tr!("ownface.add_tip")).show(ui).clicked() {
            let core = cx.core.clone();
            pick_files(tr!("image.open_dialog_title"), IMAGE_FILTERS, true, move |files| core.send(Command::AddPaths(files)));
        }
        let in_folder = img.filter == GalleryFilter::Folder;
        w::right(ui, |ui| {
            if in_folder && img.folder.is_some() {
                if Key::icon_only("close").flat().tip(tr!("image.gallery.remove_folder")).show(ui).clicked() {
                    cx.send(Command::SetFolder(None));
                }
                if Key::icon_only("open").flat().tip(tr!("image.gallery.other_folder")).show(ui).clicked() {
                    choose_folder(cx);
                }
                if Key::icon_only("refresh").flat().tip(tr!("image.gallery.rescan")).show(ui).clicked() {
                    cx.send(Command::RescanFolder);
                }
            }
            let name = img.folder.as_deref().map(|p| p.file_name().map_or_else(|| p.display().to_string(), |n| n.to_string_lossy().into_owned()));
            let tip = img.folder.as_ref().map_or_else(|| tr!("image.gallery.folder_tip").to_string(), |f| f.display().to_string());
            let key = Key::new(name.as_deref().unwrap_or(tr!("image.gallery.folder"))).flat().icon("open").checked(in_folder).tip(&tip);
            let key = if key.size(ui).x > 170.0 { key.width(170.0) } else { key };
            if key.show(ui).clicked() {
                if img.folder.is_none() { choose_folder(cx) } else { cx.send(Command::GalleryFilter(GalleryFilter::Folder)) }
            }
            for (filter, label) in [(GalleryFilter::Favorites, tr!("image.gallery.favorites").to_string()), (GalleryFilter::All, tr!("image.gallery.all", count = img.gallery.len()))] {
                if Key::new(&label).flat().checked(img.filter == filter).show(ui).clicked() {
                    cx.send(Command::GalleryFilter(filter));
                }
            }
        });
    });
    if img.filter == GalleryFilter::Folder {
        if img.folder_items.is_empty() {
            w::hint(ui, if img.folder.is_none() { tr!("image.gallery.no_folder") } else { tr!("image.gallery.folder_empty") });
        }
        return grid(ui, "own-folder", img.folder_items.len(), |ui, n, r| {
            let i = &img.folder_items[n];
            let (resp, glass, over) = screen_cell(ui, cx, &format!("f/{}", i.path.display()), &i.name, i.thumb.as_ref(), false, r);
            if over && w::mini_key(ui, at_corner(glass, true, true), "pencil", false, tr!("ownface.edit")).clicked() {
                return st.edit_file(ui.ctx(), cx, &i.path, &i.name);
            }
            if resp.clicked() {
                cx.send(Command::FolderSend(i.path.clone()));
            }
            w::tip(resp, &format!("{}\n{}", i.name, tr!("image.send")));
        });
    }
    let items: Vec<_> = img.gallery.iter().filter(|g| g.favorite || img.filter == GalleryFilter::All).collect();
    if items.is_empty() {
        w::hint(ui, if img.filter == GalleryFilter::All { tr!("ownface.empty") } else { tr!("image.gallery.empty_favorites") });
    }
    grid(ui, "own-gallery", items.len(), |ui, n, r| own_cell(ui, cx, st, items[n], r));
}

/// The place of a small key in a corner of a screen.
fn at_corner(glass: Rect, right: bool, bottom: bool) -> Rect {
    let x = if right { glass.right() - 25.0 } else { glass.left() + 3.0 };
    let y = if bottom { glass.bottom() - 25.0 } else { glass.top() + 3.0 };
    Rect::from_min_size(pos2(x, y), vec2(22.0, 22.0))
}

fn own_cell(ui: &mut Ui, cx: &mut Cx, st: &mut editor::State, i: &GalleryItemView, cell: Rect) {
    let p = pal();
    let (view, img) = (&cx.snap.watchfaces, &cx.snap.image);
    let slot = img.slots.iter().find(|s| s.0 == i.id).map(|s| s.1);
    let shown = img.shown.as_ref() == Some(&i.id) || slot.is_some() && view.shown == slot;
    let (resp, glass, over) = screen_cell(ui, cx, &format!("g/{}", i.id), &i.name, i.thumb.as_ref(), shown, cell);
    if slot.is_some() && view.store.busy == slot {
        w::child(ui, Rect::from_center_size(glass.center(), vec2(24.0, 24.0)), |ui| w::busy(ui));
    }
    // the picture of a clock already tells
    if i.frames > 1 && !i.clock {
        let size = w::plate_size("gif");
        w::paint_plate(ui.painter(), pos2(glass.left() + 3.0, glass.bottom() - 3.0 - size.y), "gif", p.plate, p.plate_text);
    }
    if i.favorite || over {
        let tip = if i.favorite { tr!("image.thumb.unfavorite") } else { tr!("image.thumb.favorite") };
        if w::mini_key(ui, at_corner(glass, false, false), "star", i.favorite, tip).clicked() {
            return cx.send(Command::GalleryFavorite(i.id.clone(), !i.favorite));
        }
    }
    if over {
        if w::mini_key(ui, at_corner(glass, true, false), "trash", false, tr!("image.thumb.remove")).clicked() {
            return cx.send(Command::GalleryRemove(i.id.clone()));
        }
        // from the favorites: another work may be open
        if !st.is_open() && w::mini_key(ui, at_corner(glass, true, true), "pencil", false, tr!("ownface.edit")).clicked() {
            cx.go = Some(FACES_PAGE);
            return st.edit(ui.ctx(), cx, i);
        }
    }
    if resp.clicked() {
        cx.send(Command::GallerySend(i.id.clone()));
    }
    w::tip(resp, &format!("{}\n{}", i.name, if i.clock { tr!("faces.tip") } else { tr!("image.send") }));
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
