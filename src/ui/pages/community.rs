//! Community: works of other people from the Divoom service, to the speaker or the gallery.

use super::{area, editor};
use crate::api::{Command, Fit, GalleryItemView};
use crate::community::{Art, CATEGORIES, Query, file_end};
use crate::ui::{Cx, FACES_PAGE};
use crate::ui::theme::{WHITE, pal};
use crate::ui::widgets::{self as w, Field, Key};
use egui::{Rect, Sense, Ui, pos2, vec2};

#[derive(Default)]
pub struct State {
    text: String,
    started: bool,
    /// what to do with a work once it is in the gallery
    want: Option<(i64, Want)>,
}

#[derive(Clone, Copy, PartialEq)]
enum Want {
    Favorite,
    Background,
}

fn saved(cx: &Cx, id: i64) -> Option<GalleryItemView> {
    let end = file_end(id);
    cx.snap.image.gallery.iter().find(|g| g.name.ends_with(&end)).cloned()
}

impl State {
    /// Goes on with the work that was asked for, on any page.
    pub fn arrived(&mut self, cx: &mut Cx, editor: &mut editor::State, here: bool) {
        let Some((id, want)) = self.want else { return };
        if want == Want::Background && !here {
            self.want = None; // the user went elsewhere
        } else if let Some(item) = saved(cx, id) {
            self.want = None;
            if want == Want::Favorite {
                cx.send(Command::GalleryFavorite(item.id, true));
            } else {
                editor.background(item);
                cx.go = Some(FACES_PAGE);
            }
        }
    }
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
            let fits = [tr!("image.fit.crop"), tr!("image.fit.fit"), tr!("image.fit.stretch")];
            if let Some(i) = w::combo(ui, "community-fit", &fits, view.fit as usize, 120.0) {
                cx.send(Command::CommunityFit(Fit::from_i64(i as i64)));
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
                    art_cell(ui, cx, st, a, cell);
                }
            }
            // the next page comes when the end is near
            if view.more && !view.loading && view.error.is_none() && all.bottom() < ui.clip_rect().bottom() + 2.0 * cell_h {
                cx.send(Command::CommunityMore);
            }
        });
    });
}

fn art_cell(ui: &mut Ui, cx: &mut Cx, st: &mut State, a: &Art, cell: Rect) {
    let p = pal();
    let (bezel, size) = w::screen_size(FACTOR);
    let min = pos2((cell.center().x - size.x / 2.0).round(), cell.top() + 4.0);
    let frame = Rect::from_min_size(min, size);
    let hit = Rect::from_min_size(min, vec2(size.x, size.y + 38.0));
    let id = ui.id().with(("art", a.id));
    let resp = ui.interact(hit, id, Sense::click()).on_hover_cursor(egui::CursorIcon::PointingHand);
    let hovered = ui.rect_contains_pointer(hit);
    let painter = ui.painter().clone();
    let item = saved(cx, a.id);
    let saved = item.is_some();
    let favorite = item.as_ref().is_some_and(|g| g.favorite);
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
    let key = |n: f32| Rect::from_min_size(min + vec2(bezel + 3.0 + n * 25.0, bezel + 3.0), vec2(22.0, 22.0));
    // what to get it for: only keep it, send it, or something more
    let mut get = None;
    if hovered || saved {
        let (icon, tip) = if saved { ("check", tr!("community.saved")) } else { ("down", tr!("community.save")) };
        if w::mini_key(ui, key(0.0), icon, saved, tip).clicked() {
            get = Some((false, None));
        }
    }
    if hovered || favorite {
        let tip = if favorite { tr!("image.thumb.unfavorite") } else { tr!("image.thumb.favorite") };
        if w::mini_key(ui, key(1.0), "star", favorite, tip).clicked() {
            match &item {
                Some(g) => return cx.send(Command::GalleryFavorite(g.id.clone(), !favorite)),
                None => get = Some((false, Some(Want::Favorite))),
            }
        }
    }
    if hovered {
        let right = glass.right() - 25.0;
        if w::mini_key(ui, Rect::from_min_size(pos2(right, glass.top() + 3.0), vec2(22.0, 22.0)), "image", false, tr!("community.background")).clicked() {
            get = Some((false, Some(Want::Background)));
        }
        if w::mini_key(ui, Rect::from_min_size(pos2(right, glass.bottom() - 25.0), vec2(22.0, 22.0)), "send", true, tr!("image.send")).clicked() {
            get = Some((true, None));
        }
    }
    if resp.clicked() && get.is_none() {
        get = Some((true, None));
    }
    // one at a time
    if let Some((send, want)) = get
        && (saved || cx.snap.community.busy.is_none())
    {
        st.want = want.map(|w| (a.id, w));
        cx.send(Command::CommunityGet(a.id, send));
    }
    let name = if a.name.is_empty() { String::new() } else { format!("{}\n", a.name) };
    w::tip(resp, &format!("{name}{author}  ·  ♥ {}\n{}", a.likes, tr!("community.tip")));
}
