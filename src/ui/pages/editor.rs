//! The editor of «My faces»: pictures, drawings and texts in layers, with the time, the date and
//! the weather that the speaker keeps up to date.

use super::{IMAGE_FILTERS, area, pick_files};
use crate::api::{Command, Fit, GalleryItemView};
use crate::frame::Frame;
use crate::layers::{self, DELAYS, DRAFT, Kind, Layer, SIZES, STRETCHED, Shape, Source, Work, placed};
use crate::live::clock;
use crate::ownface::{COLORS as TEXT_COLORS, Live, Style, TEXT_SIZES, What};
use crate::ui::Cx;
use crate::ui::theme::{WHITE, hex, pal};
use crate::ui::widgets::{self as w, Field, Key, Spin};
use egui::{Color32, Rect, Sense, Stroke, StrokeKind, Ui, pos2, vec2};
use image::RgbaImage;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, mpsc};
use std::time::{Duration, Instant};

#[derive(Clone, Copy, PartialEq)]
enum Tool {
    Pencil,
    Eraser,
    Fill,
    Pick,
    Shape(Shape),
}

const TOOLS: [(Tool, &str, &str); 8] = [
    (Tool::Pencil, "pencil", "design.pencil"),
    (Tool::Eraser, "eraser", "design.eraser"),
    (Tool::Fill, "bucket", "design.fill"),
    (Tool::Pick, "dropper", "design.pick"),
    (Tool::Shape(Shape::Line), "line", "design.line"),
    (Tool::Shape(Shape::Rect), "square", "design.rect"),
    (Tool::Shape(Shape::Ellipse), "circle", "design.ellipse"),
    (Tool::Shape(Shape::Triangle), "triangle", "design.triangle"),
];

const COLORS: [u32; 24] = [
    0x000000, 0x3a3a44, 0x7d7d88, 0xc4c4cc, 0xffffff, 0x5a2a1a, 0x9c5a2c, 0xe0a870, 0xffd9b3, 0x8c1c2c, 0xe8323c, 0xff7a7a, 0xf26a1b, 0xffa62b,
    0xffe04a, 0x1f6b3a, 0x3cb44b, 0xa8e65a, 0x0f5c73, 0x2ec4d6, 0x1d3fa8, 0x4a8cff, 0x7a35c9, 0xff6ec7,
];

/// Width of the column of layers.
const SIDE: f32 = 236.0;

/// A layer being moved, or resized by its corner.
struct Grab {
    corner: bool,
    /// where it was, and its size
    rect: [f32; 4],
    size: u16,
}

struct Editor {
    dir: PathBuf,
    w: Work,
    tool: Tool,
    color: [u8; 3],
    side: i64,
    /// the last point of the line being drawn
    last: Option<(i32, i32)>,
    /// where the shape being drawn starts, and the frame without it
    shape: Option<((i32, i32), Arc<RgbaImage>)>,
    filled: bool,
    grab: Option<Grab>,
    /// since when there is something the draft does not have
    pending: Option<Instant>,
    /// changes with everything that is seen
    revision: u64,
    /// the frames as seen, of a revision and a minute
    seen: HashMap<usize, Frame>,
    seen_at: (u64, String),
    adding: Option<mpsc::Receiver<Result<Source, String>>>,
    /// what is being added goes under the rest
    bottom: bool,
    /// being saved: the count of saves before, the revision and whether to leave then
    saving: Option<([u32; 2], u64, bool)>,
    leaving: bool,
    /// a new text waits for the keyboard
    typing: bool,
    error: Option<String>,
}

type Opened = Result<Work, String>;

#[derive(Default)]
pub struct State {
    editor: Option<Editor>,
    opening: Option<mpsc::Receiver<Opened>>,
    /// a picture to put under the open work, or under a new one
    under: Option<GalleryItemView>,
    /// looked for a draft
    started: bool,
    pub error: Option<String>,
}

fn in_thread<T: Send + 'static>(ctx: &egui::Context, job: impl FnOnce(&mpsc::Sender<T>) + Send + 'static) -> mpsc::Receiver<T> {
    let (tx, rx) = mpsc::channel();
    let ctx = ctx.clone();
    std::thread::spawn(move || {
        job(&tx);
        ctx.request_repaint();
    });
    rx
}

fn read(dir: &Path, path: &Path) -> Result<Source, String> {
    let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let bad = |e: String| tr!("app.open_failed", file = name, error = e);
    std::fs::read(path).map_err(|e| e.to_string()).and_then(|b| Source::add(dir, &name, &b)).map_err(bad)
}

fn stem(name: &str) -> String {
    name.rsplit_once('.').map_or(name, |n| n.0).to_string()
}

/// A picture as the only layer, where `item` has it.
fn from_picture(dir: &Path, path: &Path, name: &str, item: Option<&GalleryItemView>) -> Opened {
    let mut kind = Source { name: name.to_string(), ..read(dir, path)? }.layer();
    if let (Kind::Picture { src, rect, pixel_art }, Some(s)) = (&mut kind, item.and_then(|i| i.settings)) {
        let size = src.frames[0].dimensions();
        *pixel_art = s.pixel_art;
        *rect = match s.fit {
            Fit::Fit => placed(size, true),
            Fit::Stretch => STRETCHED,
            Fit::Crop => {
                let (cw, ch) = (160.0 / s.crop.w.max(0.01), 128.0 / s.crop.h.max(0.01));
                [-s.crop.x * cw, -s.crop.y * ch, cw, ch].map(|v| v as f32)
            }
        };
    }
    let mut o = Work::new(stem(name));
    o.now.layers = vec![Layer { id: 1, visible: true, kind }];
    o.saved = item.map(|i| i.id.clone());
    Ok(o)
}

impl State {
    pub fn is_open(&self) -> bool {
        self.editor.is_some() || self.opening.is_some() || self.under.is_some()
    }

    /// The first time, what was left without saving.
    pub fn start(&mut self, ctx: &egui::Context, cx: &Cx) {
        if std::mem::replace(&mut self.started, true) {
            return;
        }
        let dir = cx.snap.image.dir.clone();
        if layers::path(&dir, DRAFT).exists() {
            self.opening = Some(in_thread(ctx, move |tx| {
                let _ = tx.send(Work::open(&dir, DRAFT));
            }));
        }
    }

    pub fn create(&mut self, cx: &Cx) {
        let taken = |n: &String| cx.snap.image.gallery.iter().any(|g| stem(&g.name) == *n);
        let name = (1..).map(|n| tr!("editor.name", n = n)).find(|n| !taken(n)).unwrap_or_default();
        self.editor = Some(Editor::new(cx, Work::new(name)));
    }

    pub fn edit(&mut self, ctx: &egui::Context, cx: &Cx, item: &GalleryItemView) {
        let (dir, item) = (cx.snap.image.dir.clone(), item.clone());
        self.opening = Some(in_thread(ctx, move |tx| {
            // without its layers there is still the result
            let layers = if item.work { Work::open(&dir, &item.id) } else { Err(String::new()) };
            let _ = tx.send(layers.or_else(|_| from_picture(&dir, &item.file, &item.name, Some(&item))));
        }));
    }

    pub fn background(&mut self, item: GalleryItemView) {
        self.under = Some(item);
    }

    pub fn edit_file(&mut self, ctx: &egui::Context, cx: &Cx, path: &Path, name: &str) {
        let (dir, path, name) = (cx.snap.image.dir.clone(), path.to_path_buf(), name.to_string());
        self.opening = Some(in_thread(ctx, move |tx| {
            let _ = tx.send(from_picture(&dir, &path, &name, None));
        }));
    }

    /// Files for the open work; false when there is none.
    pub fn add_files(&mut self, ctx: &egui::Context, paths: Vec<PathBuf>) -> bool {
        let Some(e) = &mut self.editor else { return false };
        let dir = e.dir.clone();
        e.adding = Some(in_thread(ctx, move |tx| {
            for p in paths.iter().filter(|p| p.is_file()) {
                let _ = tx.send(read(&dir, p));
            }
        }));
        true
    }
}

impl Editor {
    fn new(cx: &Cx, w: Work) -> Self {
        Editor {
            dir: cx.snap.image.dir.clone(),
            w,
            tool: Tool::Pencil,
            color: [255; 3],
            side: 1,
            last: None,
            shape: None,
            filled: false,
            grab: None,
            pending: None,
            revision: 0,
            seen: HashMap::new(),
            seen_at: Default::default(),
            adding: None,
            bottom: false,
            saving: None,
            leaving: false,
            typing: false,
            error: None,
        }
    }

    fn touch(&mut self) {
        self.revision += 1;
        self.pending = Some(Instant::now());
    }

    fn keep(&mut self) {
        if self.pending.take().is_some()
            && let Err(e) = self.w.save(&self.dir, DRAFT)
        {
            log::error!("draft: {e}");
            self.error = Some(e);
        }
    }

    fn forget(mut self) {
        self.pending = None;
        let _ = std::fs::remove_file(layers::path(&self.dir, DRAFT));
    }

    fn save(&mut self, cx: &Cx, send: bool, leave: bool) {
        // a picture of the gallery becomes a work, with an id of its own
        let known = self.w.saved.clone().filter(|id| layers::path(&self.dir, id).exists());
        let id = known.unwrap_or_else(layers::new_id);
        if self.w.name.trim().is_empty() {
            self.w.name = tr!("ownface.unnamed").to_string();
        }
        self.saving = Some((cx.snap.image.saves, self.revision, leave));
        cx.send(Command::WorkSave { id: id.clone(), work: Box::new(self.w.clone()), send });
        self.w.saved = Some(id);
    }

    /// True when it is time to leave.
    fn saved(&mut self, cx: &Cx) -> bool {
        let Some((before, revision, leave)) = self.saving else { return false };
        let [done, failed] = cx.snap.image.saves;
        if [done, failed] == before {
            return false;
        }
        self.saving = None;
        self.leaving = false;
        if done == before[0] {
            return false; // the page shows the error
        }
        self.w.changed = self.revision != revision;
        self.pending = Some(Instant::now());
        leave
    }

    fn frame(&mut self, i: usize) -> Frame {
        let now = chrono::Local::now().naive_local();
        let at = (self.revision, now.format("%H:%M").to_string());
        if self.seen_at != at {
            self.seen.clear();
            self.seen_at = at;
        }
        let of = |w: &Work| {
            let (still, live) = (w.still(i), w.live());
            if live.is_empty() { still } else { clock::face_frames(&live, &[still.clone()], &now).pop().unwrap_or(still) }
        };
        self.seen.entry(i).or_insert_with(|| of(&self.w)).clone()
    }

    /// Where a layer is on the screen and its size; a drawing is everywhere.
    fn place(&self, l: &Layer) -> Option<([f32; 4], u16)> {
        let ([x, y, w, h], size) = match &l.kind {
            Kind::Picture { rect, .. } => return Some((*rect, 0)),
            Kind::Drawing(_) => return None,
            Kind::Text(t, s) => clock::text_place(t, s),
            Kind::Live(v) => clock::place(v, self.w.has(What::Date)),
        };
        Some(([x, y, w, h].map(|v| v as f32), size))
    }
}

impl Drop for Editor {
    fn drop(&mut self) {
        self.keep();
    }
}

/// Shows the editor when there is one.
pub fn show(ui: &mut Ui, cx: &mut Cx, st: &mut State) {
    if let Some(r) = st.opening.as_ref().and_then(|rx| rx.try_recv().ok()) {
        st.opening = None;
        match r {
            Ok(work) => (st.editor, st.error) = (Some(Editor::new(cx, work)), None),
            Err(e) => st.error = Some(e),
        }
    }
    // after the draft is open: nothing of it is lost
    if st.opening.is_none()
        && st.editor.as_ref().is_none_or(|e| e.adding.is_none())
        && let Some(item) = st.under.take()
    {
        let dir = cx.snap.image.dir.clone();
        if let Some(e) = &mut st.editor {
            e.bottom = true;
            e.adding = Some(in_thread(ui.ctx(), move |tx| {
                let _ = tx.send(read(&dir, &item.file).map(|s| Source { name: item.name.clone(), ..s }));
            }));
        } else {
            st.opening = Some(in_thread(ui.ctx(), move |tx| {
                // a work apart: the picture stays in the gallery
                let _ = tx.send(from_picture(&dir, &item.file, &item.name, Some(&item)).map(|mut w| {
                    w.saved = None;
                    w
                }));
            }));
        }
    }
    if st.opening.is_some() {
        w::busy(ui);
        return;
    }
    let Some(o) = &mut st.editor else { return };
    if let Some(rx) = o.adding.take() {
        loop {
            match rx.try_recv() {
                Ok(Ok(src)) => {
                    if o.bottom { o.w.background(src.layer()) } else { o.w.add(src.layer()) }
                    o.error = None;
                    o.touch();
                }
                Ok(Err(e)) => o.error = Some(e),
                Err(mpsc::TryRecvError::Empty) => {
                    o.adding = Some(rx);
                    break;
                }
                Err(mpsc::TryRecvError::Disconnected) => {
                    o.bottom = false;
                    break;
                }
            }
        }
    }
    if ui.memory(|m| m.focused().is_none()) {
        use egui::{Key as K, Modifiers as M};
        let (redo, undo) = ui.input_mut(|i| {
            let redo = i.consume_key(M::COMMAND | M::SHIFT, K::Z) || i.consume_key(M::COMMAND, K::Y);
            (redo, i.consume_key(M::COMMAND, K::Z))
        });
        if redo || undo {
            if redo { o.w.redo() } else { o.w.undo() }
            o.touch();
        }
    }
    let mut leave = o.saved(cx);
    leave |= top(ui, cx, o);
    let error = o.error.as_ref().or(cx.snap.image.error.as_ref());
    if let Some(e) = error {
        w::text_elided(ui, e, w::font(13.0), pal().danger, None);
    }
    add_keys(ui, o);
    let all = ui.available_rect_before_wrap();
    let left = Rect::from_min_max(all.min, pos2(all.right() - SIDE - 14.0, all.bottom()));
    area(ui, Rect::from_min_max(pos2(all.right() - SIDE, all.top()), all.max), |ui| {
        ui.spacing_mut().item_spacing = vec2(6.0, 8.0);
        egui::ScrollArea::vertical().id_salt("layers").auto_shrink([false, false]).show(ui, |ui| {
            list(ui, o);
            ui.add_space(4.0);
            properties(ui, cx, o);
        });
    });
    area(ui, left, |ui| {
        ui.spacing_mut().item_spacing = vec2(8.0, 10.0);
        let drawing = o.w.drawing().is_some();
        let below = if drawing { 33.0 + 74.0 + 20.0 } else { 40.0 };
        let height = (left.width() * 0.8).min(left.height() - below);
        let space = Rect::from_min_size(left.min, vec2(left.width(), height));
        canvas(ui, cx, o, space);
        ui.advance_cursor_after_rect(space);
        if drawing {
            frame_keys(ui, o);
            strip(ui, cx, o);
        } else {
            w::hint(ui, tr!("editor.drag"));
        }
    });
    if let Some(t) = o.pending {
        if t.elapsed() > Duration::from_secs(1) {
            o.keep();
        } else {
            ui.ctx().request_repaint_after(Duration::from_millis(1100));
        }
    }
    if leave && let Some(o) = st.editor.take() {
        o.forget();
    }
}

fn icon_key(ui: &mut Ui, icon: &str, tip: &str, enabled: bool, lit: bool) -> bool {
    Key::new("").icon(icon).tip(tip).enabled(enabled).accent(lit).show(ui).clicked()
}

/// Name, undo and the ways out; true to leave.
fn top(ui: &mut Ui, cx: &Cx, o: &mut Editor) -> bool {
    let free = o.saving.is_none();
    w::row(ui, 34.0, 6.0, |ui| {
        if o.leaving {
            w::text(ui, tr!("editor.unsaved"), w::font(13.0), pal().text);
            ui.add_space(6.0);
            if Key::new(tr!("design.save")).icon("star").accent(true).enabled(free).show(ui).clicked() {
                o.save(cx, false, true);
            }
            let discard = Key::new(tr!("editor.discard")).icon("trash").enabled(free).show(ui).clicked();
            if Key::new(tr!("editor.go_on")).flat().enabled(free).show(ui).clicked() {
                o.leaving = false;
            }
            return discard;
        }
        if Key::new(tr!("ownface.cancel")).icon("prev").enabled(free).show(ui).clicked() {
            if !o.w.changed {
                return true;
            }
            o.leaving = true;
        }
        let mut name = o.w.name.clone();
        // the rest of the keys come first in a narrow window
        let width = (ui.available_width() - 415.0).clamp(90.0, 170.0);
        if w::text_field(ui, &mut name, Field { hint: tr!("ownface.name"), width, ..Default::default() }).changed() {
            (o.w.name, o.w.changed) = (name, true);
            o.touch();
        }
        if icon_key(ui, "undo", tr!("design.undo"), o.w.can_undo(), false) {
            o.w.undo();
            o.touch();
        }
        if icon_key(ui, "redo", tr!("design.redo"), o.w.can_redo(), false) {
            o.w.redo();
            o.touch();
        }
        let kept = o.w.saved.clone().filter(|_| !o.w.changed);
        w::right(ui, |ui| {
            let some = !o.w.now.layers.is_empty() && free;
            if Key::new(tr!("image.send")).icon("send").accent(true).enabled(some).show(ui).clicked() {
                match &kept {
                    Some(id) => cx.send(Command::GallerySend(id.clone())),
                    None => o.save(cx, true, false),
                }
            }
            let label = if kept.is_some() { tr!("design.saved") } else { tr!("design.save") };
            if Key::new(label).icon(if kept.is_some() { "check" } else { "star" }).enabled(some && kept.is_none()).show(ui).clicked() {
                o.save(cx, false, true);
            }
        });
        false
    })
}

fn add_keys(ui: &mut Ui, o: &mut Editor) {
    let live = [(What::Time, "clock", "editor.time"), (What::Date, "calendar", "editor.date"), (What::Weather, "sun", "editor.weather")];
    let mut keys = vec![
        Key::new(tr!("editor.picture")).icon("image").enabled(o.adding.is_none()),
        Key::new(tr!("editor.drawing")).icon("pencil"),
        Key::new(tr!("editor.text")).icon("text"),
    ];
    // the speaker has one of each
    keys.extend(live.map(|(what, icon, name)| Key::new(tr!(name)).icon(icon).enabled(!o.w.has(what))));
    match w::flow_keys(ui, None, keys, 6.0) {
        Some(0) => {
            let (dir, ctx, tx) = (o.dir.clone(), ui.ctx().clone(), {
                let (tx, rx) = mpsc::channel();
                o.adding = Some(rx);
                tx
            });
            pick_files(tr!("image.open_dialog_title"), IMAGE_FILTERS, true, move |files| {
                for f in &files {
                    let _ = tx.send(read(&dir, f));
                    ctx.request_repaint();
                }
            });
            return;
        }
        Some(1) => o.w.add(Kind::Drawing(vec![layers::blank(o.w.size())])),
        Some(2) => {
            o.w.add(Kind::Text(String::new(), Style { y: 64, size: 24, ..Style::of(What::Date) }));
            o.typing = true;
        }
        Some(n) => o.w.add(Kind::Live(Live { what: live[n - 3].0, style: Style::of(live[n - 3].0) })),
        None => return,
    }
    o.touch();
}

fn title(l: &Layer) -> (&'static str, String) {
    match &l.kind {
        Kind::Picture { src, .. } => ("image", src.name.clone()),
        Kind::Drawing(_) => ("pencil", tr!("editor.drawing").into()),
        Kind::Text(t, _) => ("text", if t.trim().is_empty() { tr!("editor.text").into() } else { t.clone() }),
        Kind::Live(Live { what: What::Time, .. }) => ("clock", tr!("editor.time").into()),
        Kind::Live(Live { what: What::Date, .. }) => ("calendar", tr!("editor.date").into()),
        Kind::Live(_) => ("sun", tr!("editor.weather").into()),
    }
}

/// The layers, the one on top first.
fn list(ui: &mut Ui, o: &mut Editor) {
    let p = pal();
    w::row(ui, 28.0, 4.0, |ui| {
        w::text(ui, tr!("editor.layers"), w::font(13.0), p.text);
        w::right(ui, |ui| {
            let some = o.w.layer().is_some();
            let done = if Key::icon_only("trash").flat().enabled(some).tip(tr!("editor.remove")).show(ui).clicked() {
                o.w.remove();
                true
            } else if Key::icon_only("down").flat().enabled(o.w.can_move(false)).tip(tr!("editor.lower")).show(ui).clicked() {
                o.w.move_layer(o.w.now.at - 1);
                true
            } else if Key::icon_only("up").flat().enabled(o.w.can_move(true)).tip(tr!("editor.raise")).show(ui).clicked() {
                o.w.move_layer(o.w.now.at + 1);
                true
            } else {
                false
            };
            if done {
                o.touch();
            }
        });
    });
    if o.w.now.layers.is_empty() {
        w::hint(ui, tr!("editor.empty"));
    }
    const ROW: f32 = 28.0;
    const GAP: f32 = 3.0;
    let n = o.w.now.layers.len();
    ui.spacing_mut().item_spacing.y = GAP;
    let top = ui.cursor().top();
    let mut drop = None;
    for i in (0..n).rev() {
        let l = &o.w.now.layers[i];
        let (icon, name) = title(l);
        let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), ROW), Sense::hover());
        let resp = ui.interact(rect, ui.id().with(("layer", l.id)), Sense::click_and_drag());
        let line = if i == o.w.now.at { Stroke::new(2.0, p.accent) } else { Stroke::new(1.0, p.key_edge) };
        ui.painter().rect(rect, 6, if i == o.w.now.at { p.accent.gamma_multiply(0.15) } else { p.key }, line, StrokeKind::Inside);
        let (color, second) = if l.visible { (p.text, p.accent) } else { (p.text_disabled, p.text_disabled) };
        let y = rect.center().y;
        crate::ui::pixel::paint_icon(ui.painter(), pos2(rect.left() + 34.0, y - 6.0), icon, 1, color, Some(second));
        let g = w::galley_elided(ui, &name, w::font(12.0), color, rect.width() - 80.0);
        ui.painter().galley(pos2(rect.left() + 52.0, y - g.size().y / 2.0), g, color);
        // where to grab it
        for dy in [-3.0, 0.0, 3.0] {
            ui.painter().hline(rect.right() - 20.0..=rect.right() - 10.0, y + dy, Stroke::new(1.0, p.text_dim));
        }
        let eye = Rect::from_center_size(pos2(rect.left() + 17.0, y), vec2(24.0, 24.0));
        let visible = l.visible;
        let look = ui.interact(eye, resp.id.with("eye"), Sense::click()).on_hover_cursor(egui::CursorIcon::PointingHand);
        if look.hovered() {
            ui.painter().rect_filled(eye, 4, p.text.gamma_multiply(0.12));
        }
        crate::ui::pixel::paint_icon(ui.painter(), eye.center() - vec2(6.0, 6.0), if visible { "eye" } else { "eye_off" }, 1, color, None);
        if w::tip(look, if visible { tr!("editor.hide") } else { tr!("editor.show") }).clicked() {
            o.w.mark();
            o.w.now.layers[i].visible = !visible;
            o.touch();
            continue;
        }
        if resp.clicked() || resp.drag_started() {
            (o.w.now.at, o.w.now.frame) = (i, 0);
            o.touch();
        }
        if let Some(q) = resp.interact_pointer_pos().filter(|_| resp.dragged() || resp.drag_stopped()) {
            let row = ((q.y - top) / (ROW + GAP)).floor().clamp(0.0, n as f32 - 1.0) as usize;
            drop = Some((i, o.w.landing(i, n - 1 - row), resp.drag_stopped()));
        }
        w::tip(resp.on_hover_cursor(egui::CursorIcon::Grab), tr!("editor.order"));
    }
    if let Some((from, to, released)) = drop {
        ui.ctx().set_cursor_icon(egui::CursorIcon::Grabbing);
        if released {
            o.w.now.at = from;
            o.w.move_layer(to);
            o.touch();
        } else if from != to {
            // under the layer of that row when going down, over it when going up
            let row = (n - 1 - to) as f32 + if to < from { 1.0 } else { 0.0 };
            let y = top + row * (ROW + GAP) - GAP / 2.0;
            ui.painter().hline(ui.max_rect().x_range(), y, Stroke::new(3.0, p.accent));
        }
    }
    ui.spacing_mut().item_spacing.y = 8.0;
}

/// What can be changed of the selected layer.
fn properties(ui: &mut Ui, cx: &Cx, o: &mut Editor) {
    let Some(was) = o.w.layer().cloned() else { return };
    if matches!(was.kind, Kind::Drawing(_)) {
        return tools(ui, o);
    }
    let mut l = was.clone();
    match &mut l.kind {
        Kind::Picture { src, rect, pixel_art } => {
            let size = src.frames[0].dimensions();
            let choices = [placed(size, false), placed(size, true), STRETCHED];
            let keys = [tr!("image.fit.crop"), tr!("image.fit.fit"), tr!("image.fit.stretch")];
            // they are all the same for a picture of 5:4
            let current = choices.iter().position(|c| c == rect);
            let keys = keys.iter().enumerate().map(|(i, k)| Key::new(k).flat().checked(current == Some(i))).collect();
            if let Some(i) = w::flow_keys(ui, None, keys, 2.0) {
                *rect = choices[i];
            }
            if w::tip(w::checkbox(ui, *pixel_art, tr!("image.pixel_art"), true), tr!("image.pixel_art_tip")).clicked() {
                *pixel_art = !*pixel_art;
            }
        }
        Kind::Drawing(_) => {}
        Kind::Text(t, s) => {
            let r = w::text_field(ui, t, Field { hint: tr!("editor.text_hint"), width: SIDE - 12.0, ..Default::default() });
            if std::mem::take(&mut o.typing) {
                r.request_focus();
            }
            style(ui, s, true);
        }
        Kind::Live(v) => {
            style(ui, &mut v.style, v.what != What::Weather);
            if v.what == What::Weather {
                let city = cx.snap.watchfaces.city.as_ref();
                w::hint_small(ui, &city.map_or(tr!("faces.weather_note").to_string(), |city| tr!("faces.weather_ours", city = city)), 11.0);
            } else {
                w::hint_small(ui, tr!("editor.live"), 11.0);
            }
        }
    }
    if l != was {
        o.w.edit(|to| *to = l);
        o.touch();
    }
}

fn swatch(ui: &mut Ui, color: u32, current: bool, size: egui::Vec2) -> bool {
    let p = pal();
    let (rect, resp) = ui.allocate_exact_size(size, Sense::click());
    ui.painter().rect_filled(rect, 4, hex(color));
    let line = if current { Stroke::new(3.0, p.accent) } else { Stroke::new(1.0, p.key_edge) };
    ui.painter().rect_stroke(rect, 4, line, StrokeKind::Inside);
    resp.on_hover_cursor(egui::CursorIcon::PointingHand).clicked()
}

fn packed([r, g, b]: [u8; 3]) -> u32 {
    u32::from_be_bytes([0, r, g, b])
}

/// Colour, edge and, for letters, the font.
fn style(ui: &mut Ui, s: &mut Style, letters: bool) {
    w::row(ui, 24.0, 3.0, |ui| {
        for c in TEXT_COLORS {
            if swatch(ui, c, s.color == c, vec2(20.0, 22.0)) {
                s.color = c;
            }
        }
        let [_, r, g, b] = s.color.to_be_bytes();
        let mut rgb = [r, g, b];
        ui.spacing_mut().interact_size = vec2(26.0, 22.0);
        if w::tip(ui.color_edit_button_srgb(&mut rgb), tr!("ownface.color")).changed() {
            s.color = packed(rgb);
        }
    });
    if letters {
        let system = crate::fonts::families(clock::face_letters);
        if system.is_none() {
            ui.ctx().request_repaint_after(Duration::from_millis(100));
        }
        let mut fonts = vec![tr!("ownface.font.wide"), tr!("ownface.font.narrow")];
        fonts.extend(system.unwrap_or_default().iter().map(String::as_str));
        let known = fonts.iter().skip(2).position(|f| *f == s.font).map(|i| i + 2);
        if let Some(i) = w::combo(ui, "own-font", &fonts, known.unwrap_or(s.mono as usize), SIDE - 12.0) {
            s.mono = i == 1;
            s.font = if i < 2 { String::new() } else { fonts[i].to_string() };
        }
    }
    if w::tip(w::checkbox(ui, s.outline, tr!("editor.outline"), true), tr!("ownface.outline")).clicked() {
        s.outline = !s.outline;
    }
}

fn tools(ui: &mut Ui, o: &mut Editor) {
    for line in TOOLS.chunks(4) {
        w::row(ui, 34.0, 6.0, |ui| {
            for (tool, icon, tip) in line {
                if icon_key(ui, icon, tr!(*tip), true, o.tool == *tool) {
                    o.tool = *tool;
                }
            }
        });
    }
    let size = |v: i64| tr!("design.side", n = v);
    w::row(ui, 34.0, 8.0, |ui| {
        if let Some(v) = Spin::new("side", o.side, 1, 8).width(130.0).fmt(&size).show(ui) {
            o.side = v;
        }
        if matches!(o.tool, Tool::Shape(s) if s != Shape::Line) && w::checkbox(ui, o.filled, tr!("design.filled"), true).clicked() {
            o.filled = !o.filled;
        }
    });
    ui.scope(|ui| {
        ui.spacing_mut().item_spacing = vec2(4.0, 4.0);
        for line in COLORS.chunks(8) {
            w::row(ui, 22.0, 4.0, |ui| {
                for c in line {
                    if swatch(ui, *c, packed(o.color) == *c, vec2(23.0, 22.0)) {
                        let [_, r, g, b] = c.to_be_bytes();
                        o.color = [r, g, b];
                        if matches!(o.tool, Tool::Eraser | Tool::Pick) {
                            o.tool = Tool::Pencil;
                        }
                    }
                }
            });
        }
    });
    w::row(ui, 24.0, 8.0, |ui| {
        ui.spacing_mut().interact_size = vec2(50.0, 22.0);
        ui.color_edit_button_srgb(&mut o.color);
        w::text(ui, tr!("design.color"), w::font(12.0), pal().text_dim);
    });
    w::text(ui, tr!("editor.points"), w::font(12.0), pal().text_dim);
    let names = SIZES.map(|(w, h)| format!("{w}×{h}"));
    let keys = names.iter().zip(SIZES).map(|(n, s)| Key::new(n).flat().checked(s == o.w.size())).collect();
    if let Some(i) = w::flow_keys(ui, None, keys, 2.0)
        && SIZES[i] != o.w.size()
    {
        o.w.resize(SIZES[i]);
        o.touch();
    }
}

fn canvas(ui: &mut Ui, cx: &mut Cx, o: &mut Editor, space: Rect) {
    let p = pal();
    let painter = ui.painter().with_clip_rect(space);
    painter.rect_filled(space, 12, p.canvas);
    let ppp = ui.ctx().pixels_per_point();
    let room = space.shrink(8.0);
    let unit = (room.width() / 160.0).min(room.height() / 128.0);
    let min = room.center() - vec2(160.0, 128.0) * unit / 2.0;
    let rect = Rect::from_min_size(pos2((min.x * ppp).round() / ppp, (min.y * ppp).round() / ppp), vec2(160.0, 128.0) * unit);
    let resp = ui.interact(rect, ui.id().with("canvas"), Sense::click_and_drag());

    let drawing = o.w.drawing().is_some();
    if drawing {
        draw(ui, o, &resp, rect);
    } else {
        arrange(ui, o, &resp, rect);
    }
    let (n, delay) = o.w.timing();
    let i = if drawing {
        o.w.now.frame
    } else if n > 1 {
        ui.ctx().request_repaint_after(Duration::from_millis(delay as u64));
        (ui.input(|i| i.time) * 1000.0 / delay as f64) as usize % n
    } else {
        0
    };
    let f = o.frame(i);
    let tex = cx.tex.frame(ui.ctx(), "editor", &f, rect);
    w::paint_texture(&painter, rect, tex, WHITE);
    if cx.drag_hover {
        painter.rect_stroke(space, 12, Stroke::new(3.0, p.accent), StrokeKind::Inside);
    }

    if drawing {
        let (gw, gh) = o.w.size();
        let cell = rect.width() / gw as f32;
        if cell >= 5.0 {
            let line = Stroke::new(1.0 / ppp, Color32::from_white_alpha(26));
            (1..gw).for_each(|i| _ = painter.vline(rect.left() + i as f32 * cell, rect.y_range(), line));
            (1..gh).for_each(|i| _ = painter.hline(rect.x_range(), rect.top() + i as f32 * cell, line));
        }
        if let Some(q) = resp.hover_pos() {
            let (x, y) = (((q.x - rect.left()) / cell).floor(), ((q.y - rect.top()) / cell).floor());
            let side = if matches!(o.tool, Tool::Fill | Tool::Pick) { 1 } else { o.side };
            let off = ((side - 1) / 2) as f32;
            let r = Rect::from_min_size(rect.min + vec2(x - off, y - off) * cell, vec2(side as f32, side as f32) * cell);
            painter.rect_stroke(r.intersect(rect), 0, Stroke::new(1.0, Color32::BLACK), StrokeKind::Inside);
            painter.rect_stroke(r.intersect(rect), 0, Stroke::new(1.0, WHITE), StrokeKind::Outside);
        }
    } else if let Some((r, _)) = o.w.layer().filter(|l| l.visible).and_then(|l| o.place(l)).filter(|(r, _)| r[2] > 1.0) {
        let r = on_canvas(r, rect);
        painter.rect_stroke(r, 2, Stroke::new(1.5, p.accent), StrokeKind::Inside);
        painter.rect_filled(corner(r), 2, p.accent);
    }
}

/// What is seen of a place of the screen.
fn on_canvas([x, y, w, h]: [f32; 4], canvas: Rect) -> Rect {
    let unit = canvas.width() / 160.0;
    Rect::from_min_size(canvas.min + vec2(x, y) * unit, vec2(w, h) * unit).intersect(canvas)
}

fn corner(r: Rect) -> Rect {
    Rect::from_min_max(r.max - vec2(10.0, 10.0), r.max)
}

/// With Shift: as wide as high, and lines straight or at 45°.
fn regular(shape: Shape, from: (i32, i32), to: (i32, i32)) -> (i32, i32) {
    let (dx, dy) = (to.0 - from.0, to.1 - from.1);
    let n = dx.abs().max(dy.abs());
    let side = |d: i32| if shape == Shape::Line && d.abs() * 2 < n { 0 } else if d < 0 { -n } else { n };
    (from.0 + side(dx), from.1 + side(dy))
}

fn draw(ui: &Ui, o: &mut Editor, resp: &egui::Response, rect: Rect) {
    if resp.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::Crosshair);
    }
    let cell = rect.width() / o.w.size().0 as f32;
    let Some(q) = resp.interact_pointer_pos().filter(|_| resp.is_pointer_button_down_on()) else {
        (o.last, o.shape) = (None, None);
        return;
    };
    let at = (((q.x - rect.left()) / cell).floor() as i32, ((q.y - rect.top()) / cell).floor() as i32);
    if let Tool::Shape(shape) = o.tool {
        if o.shape.is_none() {
            let Some(under) = o.w.drawing().and_then(|f| f.get(o.w.now.frame)).cloned() else { return };
            o.w.mark();
            o.shape = Some((at, under));
        }
        let Some((from, under)) = &o.shape else { return };
        let to = if ui.input(|i| i.modifiers.shift) { regular(shape, *from, at) } else { at };
        if o.last.replace(to) != Some(to) {
            o.w.shape(under, shape, *from, to, o.side as i32, o.filled, o.color);
            o.touch();
        }
        return;
    }
    let first = o.last.is_none();
    let from = o.last.replace(at).unwrap_or(at);
    match o.tool {
        Tool::Pencil | Tool::Eraser => {
            if first {
                o.w.mark();
            }
            if first || from != at {
                o.w.line(from, at, o.side as i32, (o.tool == Tool::Pencil).then_some(o.color));
                o.touch();
            }
        }
        Tool::Fill if first => {
            o.w.mark();
            o.w.fill(at, o.color);
            o.touch();
        }
        Tool::Pick => {
            // what is seen there, of any layer
            let d = (q - rect.min) * 160.0 / rect.width();
            if (0.0..160.0).contains(&d.x) && (0.0..128.0).contains(&d.y) {
                o.color = o.w.still(o.w.now.frame).pixel(d.x as usize, d.y as usize);
            }
        }
        Tool::Fill | Tool::Shape(_) => {}
    }
}

/// The layers follow the mouse; a corner resizes the selected one, and the wheel a picture.
fn arrange(ui: &Ui, o: &mut Editor, resp: &egui::Response, rect: Rect) {
    let unit = rect.width() / 160.0;
    let hot = |r: Rect| corner(r).expand(5.0);
    let mine = o.w.layer().filter(|l| l.visible).and_then(|l| o.place(l));
    if let (Some(q), Some((r, _))) = (resp.hover_pos(), mine) {
        let r = on_canvas(r, rect);
        if hot(r).contains(q) {
            ui.ctx().set_cursor_icon(egui::CursorIcon::ResizeNwSe);
        } else if r.contains(q) {
            ui.ctx().set_cursor_icon(egui::CursorIcon::Grab);
        }
        let wheel = w::wheel_delta(ui).y;
        if wheel != 0.0 && matches!(o.w.layer().map(|l| &l.kind), Some(Kind::Picture { .. })) {
            o.w.edit(|l| {
                if let Kind::Picture { rect: [x, y, w, h], .. } = &mut l.kind {
                    let k = (1.0 + wheel.clamp(-100.0, 100.0) / 500.0).clamp(8.0 / w.min(*h), 4000.0 / w.max(*h));
                    let (dx, dy) = ((q.x - rect.left()) / unit, (q.y - rect.top()) / unit);
                    // the point under the mouse stays
                    (*x, *y, *w, *h) = (dx - (dx - *x) * k, dy - (dy - *y) * k, *w * k, *h * k);
                }
            });
            o.touch();
        }
    }
    let Some(q) = resp.interact_pointer_pos().filter(|_| resp.is_pointer_button_down_on()) else {
        o.grab = None;
        return;
    };
    let from = ui.input(|i| i.pointer.press_origin()).unwrap_or(q);
    if o.grab.is_none() {
        if let Some((r, size)) = mine.filter(|(r, _)| hot(on_canvas(*r, rect)).contains(from)) {
            o.grab = Some(Grab { corner: true, rect: r, size });
        } else {
            // the smallest one there: a background never hides a text
            let under = o.w.now.layers.iter().enumerate().filter(|(_, l)| l.visible).filter_map(|(i, l)| Some((i, o.place(l)?)));
            let under = under.filter(|(_, (r, _))| on_canvas(*r, rect).contains(from)).min_by(|a, b| (a.1.0[2] * a.1.0[3]).total_cmp(&(b.1.0[2] * b.1.0[3])));
            let Some((i, (r, size))) = under else { return };
            o.w.now.at = i;
            o.grab = Some(Grab { corner: false, rect: r, size });
        }
        o.w.mark();
    }
    let Some(Grab { corner, rect: [x, y, w, h], size }) = o.grab else { return };
    let d = (q - from) / unit;
    if d == egui::Vec2::ZERO {
        return;
    }
    let dated = o.w.has(What::Date);
    let times = (((w + d.x) * w + (h + d.y) * h) / (w * w + h * h)).max(0.01);
    let before = o.w.now.layers[o.w.now.at].kind.clone();
    let kind = &mut o.w.now.layers[o.w.now.at].kind;
    match kind {
        Kind::Picture { rect, .. } if corner => {
            let k = times.clamp(8.0 / w.min(h), 4000.0 / w.max(h));
            *rect = [x, y, w * k, h * k];
        }
        Kind::Picture { rect, .. } => {
            // the edges stick to those of the screen, and something is always seen
            let stick = |v: f32, size: f32, all: f32| {
                let v = if v.abs() < 3.0 { 0.0 } else if (v + size - all).abs() < 3.0 { all - size } else { v };
                v.clamp(8.0 - size, all - 8.0)
            };
            (rect[0], rect[1]) = (stick(x + d.x, w, 160.0), stick(y + d.y, h, 128.0));
        }
        Kind::Drawing(_) => {}
        Kind::Text(_, s) | Kind::Live(Live { style: s, .. }) if !corner => {
            let keep = |v: f32, size: f32, all: f32| (v.clamp(0.0, (all - size).max(0.0)).round() + (size / 2.0).floor()) as i16;
            (s.x, s.y) = (keep(x + d.x, w, 160.0), keep(y + d.y, h, 128.0));
        }
        Kind::Text(..) | Kind::Live(_) => {
            let size = ((size as f32 * times).round() as u16).clamp(*TEXT_SIZES.start(), *TEXT_SIZES.end());
            let resized = |s: &mut Style, place: &dyn Fn(&Style) -> [i32; 4]| {
                s.size = size;
                // the opposite corner stays
                let [_, _, w, h] = place(s);
                (s.x, s.y) = (x as i16 + (w / 2) as i16, y as i16 + (h / 2) as i16);
            };
            match kind {
                Kind::Text(t, s) => resized(s, &|s| clock::text_place(t, s).0),
                Kind::Live(v) => {
                    let what = v.what;
                    resized(&mut v.style, &|s| clock::place(&Live { what, style: s.clone() }, dated).0);
                }
                _ => {}
            }
        }
    }
    if *kind != before {
        o.touch();
    }
}

fn frame_keys(ui: &mut Ui, o: &mut Editor) {
    w::row(ui, 33.0, 6.0, |ui| {
        let (at, n, room) = (o.w.now.frame, o.w.drawing().map_or(1, |f| f.len()), !o.w.full());
        let mut done = true;
        if icon_key(ui, "plus", tr!("design.frame.add"), room, false) {
            o.w.add_frame(false);
        } else if icon_key(ui, "copy", tr!("design.frame.copy"), room, false) {
            o.w.add_frame(true);
        } else if icon_key(ui, "trash", tr!("design.frame.remove"), n > 1, false) {
            o.w.remove_frame();
        } else if icon_key(ui, "prev", tr!("design.frame.back"), at > 0, false) {
            o.w.move_frame(false);
        } else if icon_key(ui, "next", tr!("design.frame.forward"), at + 1 < n, false) {
            o.w.move_frame(true);
        } else {
            done = false;
        }
        if done {
            o.touch();
        }
        ui.add_space(6.0);
        w::text(ui, &tr!("design.frame.of", at = at + 1, n = n), w::font(13.0), pal().text);
        if n > 1 && !o.w.paced() {
            ui.add_space(6.0);
            let ms = |v: i64| format!("{v} ms");
            let spin = Spin::new("delay", o.w.now.delay as i64, DELAYS.0 as i64, DELAYS.1 as i64).step(10).width(120.0).fmt(&ms);
            if let Some(v) = spin.show(ui) {
                o.w.now.delay = v as u32;
                o.w.changed = true;
                o.touch();
            }
        }
    });
}

/// The animation as it will be seen, and the frames of the drawing.
fn strip(ui: &mut Ui, cx: &mut Cx, o: &mut Editor) {
    let p = pal();
    let size = vec2(80.0, 64.0);
    w::row(ui, 74.0, 6.0, |ui| {
        let (n, delay) = o.w.timing();
        if n > 1 {
            let (rect, resp) = ui.allocate_exact_size(size, Sense::hover());
            let f = o.frame((ui.input(|i| i.time) * 1000.0 / delay as f64) as usize % n);
            let tex = cx.tex.frame(ui.ctx(), "editor/anim", &f, rect);
            w::paint_texture(ui.painter(), rect, tex, WHITE);
            ui.painter().rect_stroke(rect, 3, Stroke::new(2.0, p.ok), StrokeKind::Outside);
            w::tip(resp, tr!("design.preview"));
            ui.ctx().request_repaint_after(Duration::from_millis(delay as u64));
            ui.add_space(8.0);
        }
        let frames = o.w.drawing().cloned().unwrap_or_default();
        let rest = ui.available_rect_before_wrap();
        let list = egui::ScrollArea::horizontal().id_salt("frames").auto_shrink([false, false]);
        // a Ui of its own: this row would centre the list
        area(ui, rest, |ui| {
            list.show(ui, |ui| {
                ui.horizontal_top(|ui| {
                    ui.spacing_mut().item_spacing = vec2(6.0, 0.0);
                    ui.add_space(2.0);
                    for (i, f) in frames.iter().enumerate() {
                        let (rect, resp) = ui.allocate_exact_size(size + vec2(0.0, 4.0), Sense::click());
                        let rect = Rect::from_min_size(rect.min + vec2(0.0, 2.0), size);
                        let current = i == o.w.now.frame;
                        if current && ui.data(|d| d.get_temp::<usize>(egui::Id::new("editor/at"))) != Some(i) {
                            ui.data_mut(|d| d.insert_temp(egui::Id::new("editor/at"), i));
                            resp.scroll_to_me(None);
                        }
                        if ui.is_rect_visible(rect) {
                            ui.painter().rect_filled(rect, 0, p.canvas);
                            let tex = cx.tex.image(ui.ctx(), &format!("editor/{i}"), f, false);
                            w::paint_texture(ui.painter(), rect, tex, WHITE);
                            let line = if current { Stroke::new(2.0, p.accent) } else { Stroke::new(1.0, p.key_edge) };
                            ui.painter().rect_stroke(rect, 3, line, StrokeKind::Outside);
                        }
                        if resp.on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
                            o.w.now.frame = i;
                            o.touch();
                        }
                    }
                });
            })
        });
    });
}
