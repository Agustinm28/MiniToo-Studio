//! Works made of layers: pictures, drawings and texts, with the time, the date and the weather that
//! the speaker keeps up to date over them. Kept as `works/<id>.json` next to the gallery, which
//! holds the result; the pictures they use are in `works/files`, by the hash of their content.

use crate::community;
use crate::frame::{Frame, HEIGHT, WIDTH};
use crate::live::clock;
use crate::media;
use crate::ownface::{Live, Style, What};
use crate::protocol::MAX_FRAMES;
use image::{Rgba, RgbaImage, imageops};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

/// The points of a drawing: a whole number of screen pixels each.
pub const SIZES: [(u32, u32); 3] = [(40, 32), (80, 64), (160, 128)];
pub const DELAYS: (u32, u32) = (20, 2000);
const UNDO: usize = 200;
/// The longest side of the pictures as they are kept in memory.
const LARGEST: u32 = 1024;
const SCREEN: (f32, f32) = (WIDTH as f32, HEIGHT as f32);

/// A picture or an animation of the user.
#[derive(Debug)]
pub struct Source {
    /// in `works/files`
    pub file: String,
    pub name: String,
    /// never empty, at most [`MAX_FRAMES`]
    pub frames: Vec<Arc<RgbaImage>>,
    pub delay: u32,
}

impl PartialEq for Source {
    fn eq(&self, other: &Self) -> bool {
        self.file == other.file
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Kind {
    /// `rect`: left, top, width and height on the screen, which cuts what sticks out
    Picture { src: Arc<Source>, rect: [f32; 4], pixel_art: bool },
    /// never empty, all of one of [`SIZES`]; every point is opaque or absent
    Drawing(Vec<Arc<RgbaImage>>),
    Text(String, Style),
    /// drawn by the speaker, over all the others
    Live(Live),
}

#[derive(Clone, Debug, PartialEq)]
pub struct Layer {
    /// tells it from the others while the work is open
    pub id: u32,
    pub visible: bool,
    pub kind: Kind,
}

impl Layer {
    pub fn is_live(&self) -> bool {
        matches!(self.kind, Kind::Live(_))
    }

    pub fn style(&mut self) -> Option<&mut Style> {
        match &mut self.kind {
            Kind::Text(_, s) | Kind::Live(Live { style: s, .. }) => Some(s),
            _ => None,
        }
    }

    fn untouched(&self) -> bool {
        matches!(&self.kind, Kind::Drawing(f) if f.iter().all(|f| f.pixels().all(|p| p[3] == 0)))
    }
}

/// Where a picture goes to fill the screen, or to be seen whole.
pub fn placed((w, h): (u32, u32), whole: bool) -> [f32; 4] {
    let (w, h) = (w.max(1) as f32, h.max(1) as f32);
    let (a, b) = (SCREEN.0 / w, SCREEN.1 / h);
    let k = if whole { a.min(b) } else { a.max(b) };
    [(SCREEN.0 - w * k) / 2.0, (SCREEN.1 - h * k) / 2.0, w * k, h * k]
}

pub const STRETCHED: [f32; 4] = [0.0, 0.0, SCREEN.0, SCREEN.1];

/// The part of the picture on the screen, on nothing.
fn picture(src: &RgbaImage, [x, y, w, h]: [f32; 4], pixel_art: bool) -> RgbaImage {
    let mut out = RgbaImage::new(WIDTH as u32, HEIGHT as u32);
    let (x0, y0) = (x.round().max(0.0), y.round().max(0.0));
    let (x1, y1) = ((x + w).round().min(SCREEN.0), (y + h).round().min(SCREEN.1));
    if x1 <= x0 || y1 <= y0 {
        return out;
    }
    let part = |from: f32, to: f32, at: f32, size: f32, all: u32| {
        let a = ((from - at) / size * all as f32 + 0.001).floor().clamp(0.0, all as f32 - 1.0) as u32;
        let b = ((to - at) / size * all as f32 - 0.001).ceil().clamp(a as f32 + 1.0, all as f32) as u32;
        (a, b - a)
    };
    let ((sx, sw), (sy, sh)) = (part(x0, x1, x, w, src.width()), part(y0, y1, y, h, src.height()));
    let filter = if pixel_art { imageops::FilterType::Nearest } else { imageops::FilterType::Triangle };
    let view = imageops::crop_imm(src, sx, sy, sw, sh).to_image();
    imageops::overlay(&mut out, &imageops::resize(&view, (x1 - x0) as u32, (y1 - y0) as u32, filter), x0 as i64, y0 as i64);
    out
}

pub fn blank((w, h): (u32, u32)) -> Arc<RgbaImage> {
    Arc::new(RgbaImage::new(w, h))
}

#[derive(Clone, Debug, PartialEq)]
pub struct State {
    /// from the bottom up, the live ones last
    pub layers: Vec<Layer>,
    /// the selected one
    pub at: usize,
    /// the frame being drawn
    pub frame: usize,
    /// ms per frame, when no picture brings its own
    pub delay: u32,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Shape {
    Line,
    Rect,
    Ellipse,
    Triangle,
}

/// A square of `side` points around one; what falls outside is left out.
fn stamp(img: &mut RgbaImage, at: (i32, i32), side: i32, new: Rgba<u8>) {
    let (w, h) = img.dimensions();
    let (x0, y0) = (at.0 - (side - 1) / 2, at.1 - (side - 1) / 2);
    for y in y0.max(0)..(y0 + side).min(h as i32) {
        for x in x0.max(0)..(x0 + side).min(w as i32) {
            img.put_pixel(x as u32, y as u32, new);
        }
    }
}

#[derive(Clone, Debug)]
pub struct Work {
    pub now: State,
    pub name: String,
    /// its place in the gallery
    pub saved: Option<String>,
    /// the gallery does not have it like this
    pub changed: bool,
    undo: Vec<State>,
    redo: Vec<State>,
    last: Option<(u32, Instant)>,
}

impl Work {
    pub fn new(name: String) -> Self {
        let layers = vec![Layer { id: 1, visible: true, kind: Kind::Drawing(vec![blank(SIZES[1])]) }];
        Work { now: State { layers, at: 0, frame: 0, delay: 100 }, name, saved: None, changed: false, undo: vec![], redo: vec![], last: None }
    }

    pub fn layer(&self) -> Option<&Layer> {
        self.now.layers.get(self.now.at)
    }

    // ---------------------------------------------------------------- undo

    /// Call before a change that can be undone.
    pub fn mark(&mut self) {
        self.undo.push(self.now.clone());
        if self.undo.len() > UNDO {
            self.undo.remove(0);
        }
        self.redo.clear();
        self.changed = true;
        self.last = None;
    }

    /// Changes the selected layer; many small changes in a row are undone at once.
    pub fn edit(&mut self, change: impl FnOnce(&mut Layer)) {
        let Some(id) = self.layer().map(|l| l.id) else { return };
        if self.last.is_none_or(|(was, t)| was != id || t.elapsed() > Duration::from_secs(1)) {
            self.mark();
        }
        self.last = Some((id, Instant::now()));
        self.changed = true;
        change(&mut self.now.layers[self.now.at]);
    }

    pub fn can_undo(&self) -> bool {
        !self.undo.is_empty()
    }

    pub fn can_redo(&self) -> bool {
        !self.redo.is_empty()
    }

    pub fn undo(&mut self) {
        if let Some(s) = self.undo.pop() {
            self.redo.push(std::mem::replace(&mut self.now, s));
            (self.changed, self.last) = (true, None);
        }
    }

    pub fn redo(&mut self) {
        if let Some(s) = self.redo.pop() {
            self.undo.push(std::mem::replace(&mut self.now, s));
            (self.changed, self.last) = (true, None);
        }
    }

    // ---------------------------------------------------------------- layers

    /// A new layer over the selected one, but never over the live ones. A picture goes under a
    /// drawing nobody touched.
    pub fn add(&mut self, kind: Kind) {
        self.mark();
        let layer = Layer { id: self.now.layers.iter().map(|l| l.id).max().unwrap_or(0) + 1, visible: true, kind };
        let still = self.now.layers.iter().filter(|l| !l.is_live()).count();
        let at = match layer.kind {
            Kind::Live(_) => self.now.layers.len(),
            Kind::Picture { .. } if self.now.layers.iter().all(|l| l.untouched() || l.is_live()) => 0,
            _ => (self.now.at + 1).min(still),
        };
        self.now.layers.insert(at, layer);
        self.now.at = at;
        self.now.frame = 0;
    }

    /// Under everything, in the place of the picture that was there.
    pub fn background(&mut self, kind: Kind) {
        if matches!(self.now.layers.first(), Some(Layer { kind: Kind::Picture { .. }, .. })) {
            self.mark();
            (self.now.layers[0].kind, self.now.layers[0].visible) = (kind, true);
            (self.now.at, self.now.frame) = (0, 0);
        } else {
            self.add(kind);
            self.move_layer(0);
        }
    }

    pub fn remove(&mut self) {
        if self.now.at < self.now.layers.len() {
            self.mark();
            self.now.layers.remove(self.now.at);
            self.now.at = self.now.at.min(self.now.layers.len().saturating_sub(1));
            self.now.frame = 0;
        }
    }

    pub fn can_move(&self, up: bool) -> bool {
        let to = if up { self.now.at + 1 } else { self.now.at.wrapping_sub(1) };
        self.now.layers.get(to).zip(self.layer()).is_some_and(|(a, b)| a.is_live() == b.is_live())
    }

    /// The nearest place to `to` that a layer can go to: those the speaker draws stay on top.
    pub fn landing(&self, from: usize, to: usize) -> usize {
        let still = self.now.layers.iter().filter(|l| !l.is_live()).count();
        let live = self.now.layers.get(from).is_some_and(|l| l.is_live());
        let (first, end) = if live { (still, self.now.layers.len()) } else { (0, still) };
        to.clamp(first, end.saturating_sub(1).max(first))
    }

    /// Moves the selected layer.
    pub fn move_layer(&mut self, to: usize) {
        let (from, to) = (self.now.at, self.landing(self.now.at, to));
        if from != to && from < self.now.layers.len() {
            self.mark();
            let l = self.now.layers.remove(from);
            self.now.layers.insert(to, l);
            self.now.at = to;
        }
    }

    pub fn has(&self, what: What) -> bool {
        self.now.layers.iter().any(|l| matches!(&l.kind, Kind::Live(v) if v.what == what))
    }

    /// What the speaker draws by itself.
    pub fn live(&self) -> Vec<Live> {
        self.now.layers.iter().filter(|l| l.visible).filter_map(|l| if let Kind::Live(v) = &l.kind { Some(v.clone()) } else { None }).collect()
    }

    // ---------------------------------------------------------------- drawing

    /// The frames of the selected layer, when it is a drawing.
    pub fn drawing(&self) -> Option<&Vec<Arc<RgbaImage>>> {
        self.layer().and_then(|l| if let Kind::Drawing(f) = &l.kind { Some(f) } else { None })
    }

    fn frames(&mut self) -> Option<(&mut Vec<Arc<RgbaImage>>, &mut usize)> {
        match self.now.layers.get_mut(self.now.at).map(|l| &mut l.kind) {
            Some(Kind::Drawing(f)) => {
                self.now.frame = self.now.frame.min(f.len() - 1);
                Some((f, &mut self.now.frame))
            }
            _ => None,
        }
    }

    pub fn size(&self) -> (u32, u32) {
        self.drawing().map_or(SIZES[1], |f| f[0].dimensions())
    }

    pub fn resize(&mut self, (w, h): (u32, u32)) {
        self.mark();
        if let Some((frames, _)) = self.frames() {
            frames.iter_mut().for_each(|f| *f = Arc::new(imageops::resize(&**f, w, h, imageops::FilterType::Nearest)));
        }
    }

    pub fn full(&self) -> bool {
        self.drawing().is_none_or(|f| f.len() >= MAX_FRAMES)
    }

    /// A new frame after the current one, empty or a copy of it.
    pub fn add_frame(&mut self, copy: bool) {
        if self.full() {
            return;
        }
        self.mark();
        if let Some((frames, at)) = self.frames() {
            let f = if copy { frames[*at].clone() } else { blank(frames[0].dimensions()) };
            *at += 1;
            frames.insert(*at, f);
        }
    }

    pub fn remove_frame(&mut self) {
        if self.drawing().is_some_and(|f| f.len() > 1) {
            self.mark();
            if let Some((frames, at)) = self.frames() {
                frames.remove(*at);
                *at = (*at).min(frames.len() - 1);
            }
        }
    }

    /// Moves the current frame one place.
    pub fn move_frame(&mut self, forward: bool) {
        let to = if forward { self.now.frame + 1 } else { self.now.frame.wrapping_sub(1) };
        if self.drawing().is_some_and(|f| to < f.len()) {
            self.mark();
            if let Some((frames, at)) = self.frames() {
                frames.swap(*at, to);
                *at = to;
            }
        }
    }

    /// The point of the drawing; nothing drawn there is `[0; 4]`.
    pub fn point(&self, (x, y): (i32, i32)) -> Option<[u8; 4]> {
        let f = self.drawing()?;
        f.get(self.now.frame)?.get_pixel_checked(u32::try_from(x).ok()?, u32::try_from(y).ok()?).map(|p| p.0)
    }

    /// A line of squares of `side` points, or their removal; what falls outside is left out.
    pub fn line(&mut self, from: (i32, i32), to: (i32, i32), side: i32, color: Option<[u8; 3]>) {
        let Some((frames, at)) = self.frames() else { return };
        let img = Arc::make_mut(&mut frames[*at]);
        let new = color.map_or(Rgba([0; 4]), |[r, g, b]| Rgba([r, g, b, 255]));
        let (dx, dy) = (to.0 - from.0, to.1 - from.1);
        let n = dx.abs().max(dy.abs());
        for i in 0..=n {
            let step = |d: i32| (d as f32 * i as f32 / n.max(1) as f32).round() as i32;
            stamp(img, (from.0 + step(dx), from.1 + step(dy)), side, new);
        }
    }

    /// A shape from one corner to the other over `under`, the frame as it was before.
    pub fn shape(&mut self, under: &Arc<RgbaImage>, shape: Shape, from: (i32, i32), to: (i32, i32), side: i32, filled: bool, color: [u8; 3]) {
        let Some((frames, at)) = self.frames() else { return };
        frames[*at] = under.clone();
        if shape == Shape::Line {
            return self.line(from, to, side, Some(color));
        }
        let img = Arc::make_mut(&mut frames[*at]);
        let new = Rgba([color[0], color[1], color[2], 255]);
        let ((x0, x1), (y0, y1)) = ((from.0.min(to.0), from.0.max(to.0)), (from.1.min(to.1), from.1.max(to.1)));
        let (rx, ry) = ((x1 - x0 + 1) as f32 / 2.0, (y1 - y0 + 1) as f32 / 2.0);
        let inside = |x: i32, y: i32| {
            // from the centre
            let (dx, dy) = (x as f32 + 0.5 - x0 as f32 - rx, y as f32 + 0.5 - y0 as f32 - ry);
            (x0..=x1).contains(&x)
                && (y0..=y1).contains(&y)
                && match shape {
                    Shape::Ellipse => (dx / rx).powi(2) + (dy / ry).powi(2) <= 1.0,
                    // the tip is where it was started
                    Shape::Triangle => dx.abs() <= (y - from.1).abs() as f32 / (y1 - y0).max(1) as f32 * (rx - 0.5) + 0.5,
                    _ => true,
                }
        };
        for y in y0..=y1 {
            for x in x0..=x1 {
                if inside(x, y) {
                    let edge = [(x - 1, y), (x + 1, y), (x, y - 1), (x, y + 1)].iter().any(|(x, y)| !inside(*x, *y));
                    if edge || filled {
                        stamp(img, (x, y), if edge { side } else { 1 }, new);
                    }
                }
            }
        }
    }

    /// Fills the area of one colour, or of nothing, around a point.
    pub fn fill(&mut self, at: (i32, i32), [r, g, b]: [u8; 3]) {
        let (Some(old), new) = (self.point(at).map(Rgba), Rgba([r, g, b, 255])) else { return };
        if old == new {
            return;
        }
        let Some((frames, frame)) = self.frames() else { return };
        let img = Arc::make_mut(&mut frames[*frame]);
        let mut todo = vec![(at.0 as u32, at.1 as u32)];
        while let Some((x, y)) = todo.pop() {
            if img.get_pixel_checked(x, y) == Some(&old) {
                img.put_pixel(x, y, new);
                todo.extend([(x + 1, y), (x.wrapping_sub(1), y), (x, y + 1), (x, y.wrapping_sub(1))]);
            }
        }
    }

    // ---------------------------------------------------------------- the result

    /// How many frames it has and their delay: those of the longest animated picture.
    // ponytail: shorter ones start again when it does, wherever they are; a common multiple would not fit
    pub fn timing(&self) -> (usize, u32) {
        let drawn = self.seen().filter_map(|k| if let Kind::Drawing(f) = k { Some(f.len()) } else { None }).max().unwrap_or(1);
        self.longest().map_or((drawn, self.now.delay), |s| (s.frames.len().max(drawn), s.delay))
    }

    /// An animated picture sets the pace, instead of the user.
    pub fn paced(&self) -> bool {
        self.longest().is_some()
    }

    fn seen(&self) -> impl Iterator<Item = &Kind> {
        self.now.layers.iter().filter(|l| l.visible).map(|l| &l.kind)
    }

    fn longest(&self) -> Option<&Source> {
        self.seen().filter_map(|k| if let Kind::Picture { src, .. } = k { Some(&**src) } else { None }).filter(|s| s.frames.len() > 1).max_by_key(|s| s.frames.len() as u32 * s.delay)
    }

    /// A frame without what the speaker draws.
    pub fn still(&self, i: usize) -> Frame {
        let delay = self.timing().1;
        let mut out = RgbaImage::from_pixel(WIDTH as u32, HEIGHT as u32, Rgba([0, 0, 0, 255]));
        for l in self.now.layers.iter().filter(|l| l.visible) {
            match &l.kind {
                Kind::Picture { src, rect, pixel_art } => {
                    let n = (i as u64 * delay as u64 / src.delay.max(1) as u64) as usize % src.frames.len();
                    imageops::overlay(&mut out, &picture(&src.frames[n], *rect, *pixel_art), 0, 0);
                }
                Kind::Drawing(frames) => {
                    let f = &frames[i % frames.len()];
                    let k = WIDTH as u32 / f.width();
                    for (x, y, p) in out.enumerate_pixels_mut() {
                        let q = f.get_pixel(x / k, y / k);
                        if q[3] != 0 {
                            *p = *q;
                        }
                    }
                }
                Kind::Text(t, s) => imageops::overlay(&mut out, &clock::text_image(t, s), 0, 0),
                Kind::Live(_) => {}
            }
        }
        Frame::from_image(&out)
    }

    pub fn render(&self) -> (Vec<Frame>, u32) {
        let (n, delay) = self.timing();
        ((0..n).map(|i| self.still(i)).collect(), delay)
    }
}

/// The frames as a PNG file, animated when there are several.
pub fn png(frames: &[Frame], delay: u32) -> Result<Vec<u8>, String> {
    let w = community::Work { size: (WIDTH as u32, HEIGHT as u32), delay_ms: delay as u16, frames: frames.iter().map(|f| f.rgb().to_vec()).collect() };
    w.png().map_err(|e| e.to_string())
}

// -------------------------------------------------------------------------- files

/// The id of a new work.
pub fn new_id() -> String {
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default();
    crate::gallery::hash(format!("{} {}", now.as_nanos(), std::process::id()).as_bytes())
}

pub fn dir(gallery: &Path) -> PathBuf {
    gallery.join("works")
}

/// Name of the work on the editor, there again after closing the window or the app.
pub const DRAFT: &str = "draft";

pub fn path(gallery: &Path, id: &str) -> PathBuf {
    dir(gallery).join(format!("{id}.json"))
}

fn write(to: &Path, what: &[u8]) -> Result<(), String> {
    let new = to.with_extension("new");
    std::fs::create_dir_all(to.parent().unwrap_or(to)).and_then(|_| std::fs::write(&new, what)).and_then(|_| std::fs::rename(&new, to)).map_err(|e| e.to_string())
}

impl Source {
    /// Keeps a copy of the file.
    pub fn add(gallery: &Path, name: &str, bytes: &[u8]) -> Result<Source, String> {
        let s = Self::decode(name, bytes)?;
        let to = dir(gallery).join("files").join(&s.file);
        if !to.exists() {
            write(&to, bytes)?;
        }
        Ok(s)
    }

    fn decode(name: &str, bytes: &[u8]) -> Result<Source, String> {
        let a = media::load_bytes(bytes, Path::new(name), media::MAX_LOAD_FRAMES)?;
        let (all, keep) = (a.frames.len(), a.frames.len().min(MAX_FRAMES));
        let end = Path::new(name).extension().map(|e| e.to_string_lossy().to_lowercase()).filter(|e| e.len() <= 5 && e.chars().all(|c| c.is_ascii_alphanumeric()));
        Ok(Source {
            file: format!("{}.{}", crate::gallery::hash(bytes), end.as_deref().unwrap_or("img")),
            name: name.to_string(),
            delay: ((a.average_delay() as u64 * all as u64) / keep as u64).clamp(1, 0xffff) as u32,
            frames: (0..keep).map(|i| media::display_copy(&a.frames[i * all / keep], LARGEST)).collect(),
        })
    }

    /// The picture as a layer: small ones whole and sharp, the others fill the screen.
    pub fn layer(self) -> Kind {
        let size = self.frames[0].dimensions();
        Kind::Picture { rect: placed(size, false), pixel_art: media::auto_pixel_art(size.0, size.1), src: Arc::new(self) }
    }
}

#[derive(Serialize, Deserialize)]
struct Written {
    name: String,
    saved: Option<String>,
    changed: bool,
    at: usize,
    frame: usize,
    delay: u32,
    layers: Vec<WrittenLayer>,
}

#[derive(Serialize, Deserialize)]
struct WrittenLayer {
    visible: bool,
    kind: WrittenKind,
}

#[derive(Serialize, Deserialize)]
enum WrittenKind {
    Picture { file: String, name: String, rect: [f32; 4], pixel_art: bool },
    /// the frames one under the other, as a PNG file in hexadecimal
    Drawing { height: u32, png: String },
    Text(String, Style),
    Live(Live),
}

fn column(frames: &[Arc<RgbaImage>]) -> Result<String, String> {
    let (w, h) = frames[0].dimensions();
    let all = RgbaImage::from_raw(w, h * frames.len() as u32, frames.iter().flat_map(|f| f.as_raw().iter().copied()).collect()).ok_or("size")?;
    let mut png = std::io::Cursor::new(Vec::new());
    all.write_to(&mut png, image::ImageFormat::Png).map_err(|e| e.to_string())?;
    Ok(png.into_inner().iter().map(|b| format!("{b:02x}")).collect())
}

fn from_column(height: u32, png: &str) -> Option<Vec<Arc<RgbaImage>>> {
    let bytes: Option<Vec<u8>> = (0..png.len()).step_by(2).map(|i| png.get(i..i + 2).and_then(|b| u8::from_str_radix(b, 16).ok())).collect();
    let all = image::load_from_memory(&bytes?).ok()?.into_rgba8();
    let n = all.height().checked_div(height)?;
    let known = SIZES.contains(&(all.width(), height)) && (1..=MAX_FRAMES as u32).contains(&n);
    known.then(|| (0..n).map(|i| Arc::new(imageops::crop_imm(&all, 0, i * height, all.width(), height).to_image())).collect())
}

impl Work {
    /// Writes it with its layers and gives the result for the gallery.
    pub fn pack(&self, gallery: &Path, id: String) -> Result<crate::gallery::NewWork, String> {
        let ((frames, delay), live) = (self.render(), self.live());
        let kept = Work { saved: Some(id.clone()), changed: false, ..self.clone() };
        kept.save(gallery, &id)?;
        let still = frames[0].clone();
        Ok(crate::gallery::NewWork {
            png: png(&frames, delay)?,
            frames: frames.len() as u32,
            thumb: if live.is_empty() { still } else { crate::ownface::thumb(&live, still) },
            name: Some(community::clean(&self.name)).filter(|n| !n.is_empty()).unwrap_or_else(|| tr!("ownface.unnamed").into()),
            live,
            id,
        })
    }

    pub fn save(&self, gallery: &Path, id: &str) -> Result<(), String> {
        let layers = self.now.layers.iter().map(|l| {
            let kind = match &l.kind {
                Kind::Picture { src, rect, pixel_art } => WrittenKind::Picture { file: src.file.clone(), name: src.name.clone(), rect: *rect, pixel_art: *pixel_art },
                Kind::Drawing(f) => WrittenKind::Drawing { height: f[0].height(), png: column(f)? },
                Kind::Text(t, s) => WrittenKind::Text(t.clone(), s.clone()),
                Kind::Live(v) => WrittenKind::Live(v.clone()),
            };
            Ok(WrittenLayer { visible: l.visible, kind })
        });
        let w = Written {
            name: self.name.clone(),
            saved: self.saved.clone(),
            changed: self.changed,
            at: self.now.at,
            frame: self.now.frame,
            delay: self.now.delay,
            layers: layers.collect::<Result<_, String>>()?,
        };
        write(&path(gallery, id), &serde_json::to_vec(&w).map_err(|e| e.to_string())?)
    }

    pub fn open(gallery: &Path, id: &str) -> Result<Work, String> {
        let w: Written = serde_json::from_slice(&std::fs::read(path(gallery, id)).map_err(|e| e.to_string())?).map_err(|e| e.to_string())?;
        let mut layers = Vec::new();
        for (l, id) in w.layers.into_iter().zip(1..) {
            let kind = match l.kind {
                WrittenKind::Picture { file, name, rect, pixel_art } => {
                    let plain = Path::new(&file).file_name().ok_or("name")?;
                    let bytes = std::fs::read(dir(gallery).join("files").join(plain)).map_err(|e| e.to_string())?;
                    // the end of the name tells the format
                    let src = Source { name, ..Source::decode(&file, &bytes)? };
                    Kind::Picture { src: Arc::new(src), rect, pixel_art }
                }
                WrittenKind::Drawing { height, png } => Kind::Drawing(from_column(height, &png).ok_or("drawing")?),
                WrittenKind::Text(t, s) => Kind::Text(t, s),
                WrittenKind::Live(v) => Kind::Live(v),
            };
            layers.push(Layer { id, visible: l.visible, kind });
        }
        let mut o = Work::new(w.name);
        (o.saved, o.changed) = (w.saved, w.changed);
        o.now = State { at: w.at.min(layers.len().saturating_sub(1)), frame: 0, delay: w.delay.clamp(DELAYS.0, DELAYS.1), layers };
        o.now.frame = o.drawing().map_or(0, |f| w.frame.min(f.len() - 1));
        Ok(o)
    }
}

/// Deletes the pictures that no work uses. Call before any is open: undoing may need them.
pub fn clean(gallery: &Path) {
    let Ok(list) = std::fs::read_dir(dir(gallery)) else { return };
    let mut used = String::new();
    for f in list.flatten().map(|f| f.path()).filter(|p| p.extension().is_some_and(|e| e == "json")) {
        // one that can not be read may still need its pictures
        let Ok(t) = std::fs::read_to_string(f) else { return };
        used += &t;
    }
    for f in std::fs::read_dir(dir(gallery).join("files")).into_iter().flatten().flatten() {
        if !used.contains(&*f.file_name().to_string_lossy()) {
            let _ = std::fs::remove_file(f.path());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const RED: [u8; 3] = [255, 0, 0];
    const BLUE: [u8; 3] = [0, 0, 255];

    fn blue([r, g, b]: [u8; 3]) -> [u8; 4] {
        [r, g, b, 255]
    }

    fn animated(colors: &[u8], delay: u32) -> Vec<u8> {
        png(&colors.iter().map(|c| Frame::solid(*c, 0, 0)).collect::<Vec<_>>(), delay).unwrap()
    }

    fn folder(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("minitoo-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        d
    }

    #[test]
    fn tools_and_undo() {
        let mut d = Work::new("a".into());
        d.resize(SIZES[0]);
        d.mark();
        d.line((5, -3), (5, 40), 1, Some(RED)); // a wall from top to bottom
        d.mark();
        d.fill((0, 0), BLUE);
        assert_eq!((d.point((4, 31)), d.point((5, 9)), d.point((6, 0))), (Some(blue(BLUE)), Some(blue(RED)), Some([0; 4])));
        assert_eq!((d.point((-1, 0)), d.point((40, 0))), (None, None));
        d.undo();
        assert_eq!(d.point((0, 0)), Some([0; 4]));
        d.redo();
        assert_eq!(d.point((0, 0)), Some(blue(BLUE)));
        d.add_frame(true);
        d.line((0, 0), (0, 0), 1, None);
        d.move_frame(false);
        assert_eq!((d.now.frame, d.timing(), d.point((0, 0))), (0, (2, 100), Some([0; 4])));
        d.remove_frame();
        assert_eq!((d.timing().0, d.point((0, 0))), (1, Some(blue(BLUE))));
    }

    #[test]
    fn shapes() {
        let seen = |shape, from, to, side, filled| {
            let mut d = Work::new("a".into());
            d.add(Kind::Drawing(vec![blank(SIZES[0])]));
            let under = d.drawing().unwrap()[0].clone();
            d.shape(&under, shape, (0, 20), (30, 25), 3, true, RED); // while dragging: it leaves no trace
            d.shape(&under, shape, from, to, side, filled, BLUE);
            let row = |y| (0..8).map(|x| if d.point((x, y)) == Some(blue(BLUE)) { '#' } else { '.' }).collect::<String>();
            assert_eq!(d.point((10, 22)), Some([0; 4]));
            (0..7).map(row).collect::<Vec<_>>()
        };
        let none = "........";
        assert_eq!(seen(Shape::Rect, (4, 3), (1, 0), 1, false), [".####...", ".#..#...", ".#..#...", ".####...", none, none, none]);
        assert_eq!(seen(Shape::Ellipse, (0, 0), (6, 6), 1, false), ["..###...", ".#...#..", "#.....#.", "#.....#.", "#.....#.", ".#...#..", "..###..."]);
        assert_eq!(seen(Shape::Ellipse, (0, 0), (6, 6), 1, true)[3], "#######.");
        assert_eq!(seen(Shape::Triangle, (0, 0), (6, 3), 1, true), ["...#....", "..###...", ".#####..", "#######.", none, none, none]);
        assert_eq!(seen(Shape::Triangle, (0, 3), (6, 0), 1, false)[0], "#######.", "upside down");
        assert_eq!(seen(Shape::Line, (0, 0), (3, 3), 2, false)[1], "###.....");
        seen(Shape::Ellipse, (-9, -9), (99, 9), 8, false); // outside
    }

    #[test]
    fn layers_go_one_over_the_other() {
        let dir = folder("layers");
        let mut d = Work::new("a".into());
        d.add(Source::add(&dir, "a.png", &animated(&[10, 20, 30], 200)).unwrap().layer());
        assert_eq!((d.now.at, d.now.layers.len()), (0, 2), "under the empty drawing");
        d.add(Source::add(&dir, "b.png", &animated(&[90, 91], 100)).unwrap().layer());
        let Kind::Picture { rect, .. } = &mut d.now.layers[1].kind else { panic!() };
        *rect = [100.0, 100.0, 80.0, 64.0];
        d.now.at = 2;
        d.line((0, 0), (0, 0), 1, Some(BLUE));
        d.add(Kind::Live(Live { what: What::Time, style: Style::of(What::Time) }));
        d.now.at = 0;
        assert!(!d.can_move(false) && d.can_move(true));
        d.now.at = 2;
        assert!(!d.can_move(true), "the speaker draws the time over everything");
        let mut b = d.clone();
        b.background(Source::add(&dir, "c.png", &animated(&[7], 100)).unwrap().layer());
        assert_eq!((b.now.layers.len(), b.now.at, b.still(0).pixel(50, 50)), (4, 0, [7, 0, 0]), "instead of the first picture");
        let order = |d: &Work| d.now.layers.iter().map(|l| l.id).collect::<Vec<_>>();
        let ids = order(&d);
        d.now.at = 0;
        d.move_layer(3);
        assert_eq!((order(&d), d.now.at), (vec![ids[1], ids[2], ids[0], ids[3]], 2), "up to the time, not over it");
        d.move_layer(0);
        assert_eq!((order(&d), d.landing(3, 0)), (ids, 3));
        let (frames, delay) = d.render();
        assert_eq!((frames.len(), delay), (3, 200));
        let seen = |i: usize| (frames[i].pixel(1, 1), frames[i].pixel(50, 50), frames[i].pixel(120, 120));
        assert_eq!(seen(0), (BLUE, [10, 0, 0], [90, 0, 0]));
        assert_eq!(seen(1), (BLUE, [20, 0, 0], [90, 0, 0]), "the other is twice as fast");
        assert_eq!((d.live().len(), d.has(What::Time), d.has(What::Date)), (1, true, false));
        d.now.layers[0].visible = false;
        assert_eq!((d.timing(), d.still(1).pixel(50, 50)), ((2, 100), [0; 3]));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn pictures_fill_or_fit() {
        assert_eq!((placed((320, 128), false), placed((320, 128), true)), ([-80.0, 0.0, 320.0, 128.0], [0.0, 32.0, 160.0, 64.0]));
        let halves = RgbaImage::from_fn(320, 128, |x, _| if x < 160 { Rgba([255, 0, 0, 255]) } else { Rgba([0, 0, 255, 255]) });
        let p = |rect, x, y| picture(&halves, rect, true).get_pixel(x, y).0;
        assert_eq!((p([-80.0, 0.0, 320.0, 128.0], 79, 0), p([-80.0, 0.0, 320.0, 128.0], 80, 127)), (blue(RED), blue(BLUE)));
        assert_eq!((p([0.0, 32.0, 160.0, 64.0], 0, 31), p([0.0, 32.0, 160.0, 64.0], 159, 95)), ([0; 4], blue(BLUE)));
        assert_eq!(p([500.0, 0.0, 10.0, 10.0], 159, 0), [0; 4]);
    }

    #[test]
    fn works_are_kept() {
        let dir = folder("works");
        let mut d = Work::new("mi \"face\"".into());
        d.line((1, 2), (30, 20), 2, Some([250, 128, 7]));
        d.add_frame(false);
        d.line((3, 3), (9, 9), 1, Some([0; 3]));
        d.add(Source::add(&dir, "GIF 1.PNG", &animated(&[1, 2], 70)).unwrap().layer());
        d.add(Kind::Text("100 % 🎵".into(), Style::of(What::Date)));
        d.add(Kind::Live(Live { what: What::Weather, style: Style { size: 50, ..Style::of(What::Weather) } }));
        d.saved = Some("x".into());
        d.save(&dir, "one").unwrap();
        let o = Work::open(&dir, "one").unwrap();
        assert_eq!((&o.name, &o.saved, o.changed), (&d.name, &d.saved, true));
        assert_eq!((o.now.at, o.now.layers.iter().map(|l| &l.kind).collect::<Vec<_>>()), (d.now.at, d.now.layers.iter().map(|l| &l.kind).collect()));
        assert!(o.render() == d.render());

        let extra = Source::add(&dir, "b.png", &animated(&[5], 70)).unwrap().file;
        clean(&dir);
        assert!(!super::dir(&dir).join("files").join(extra).exists() && Work::open(&dir, "one").is_ok());
        assert!(Work::open(&dir, "two").is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn small_changes_are_undone_at_once() {
        let mut d = Work::new("a".into());
        d.add(Kind::Text("a".into(), Style::of(What::Date)));
        for x in 0..5 {
            d.edit(|l| l.style().unwrap().x = x);
        }
        d.undo();
        assert_eq!(d.now.layers[1].style().unwrap().x, 80);
        d.undo();
        assert_eq!(d.now.layers.len(), 1);
    }
}
