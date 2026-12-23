//! Pixel drawings: frames, tools and undo of the Design page.

use crate::community::Work;
use crate::frame::{Frame, WIDTH};
use crate::media::{self, Animation};
use crate::protocol::MAX_FRAMES;
use image::{Rgba, RgbaImage, imageops};
use std::sync::Arc;

/// The points of a drawing: a whole number of screen pixels each.
pub const SIZES: [(u32, u32); 3] = [(40, 32), (80, 64), (160, 128)];
pub const DELAYS: (u32, u32) = (20, 2000);
const UNDO: usize = 200;

/// Which drawing it is, so that undoing "new" or "open" never mixes up two of them.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Doc {
    pub serial: u32,
    pub name: String,
    /// its place in the gallery
    pub saved: Option<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct State {
    /// never empty, all of the same size
    pub frames: Vec<Arc<RgbaImage>>,
    pub at: usize,
    pub delay: u32,
    pub doc: Doc,
}

pub struct Design {
    pub now: State,
    undo: Vec<State>,
    redo: Vec<State>,
    /// not saved to the gallery
    pub changed: bool,
}

fn blank((w, h): (u32, u32)) -> Arc<RgbaImage> {
    Arc::new(RgbaImage::from_pixel(w, h, Rgba([0, 0, 0, 255])))
}

/// The pictures of an animation as a drawing, and their delay.
pub fn frames_of(a: &Animation) -> (Vec<Arc<RgbaImage>>, u32) {
    let (w, h) = SIZES.into_iter().find(|s| *s == (a.width, a.height)).unwrap_or(SIZES[2]);
    let crop = media::default_crop(a.width, a.height);
    let (frames, delay) = media::device_frames(a, crop, crate::api::Fit::Crop, media::auto_pixel_art(a.width, a.height));
    let k = WIDTH / w as usize;
    let point = |f: &Frame, x: u32, y: u32| {
        let [r, g, b] = f.pixel(x as usize * k, y as usize * k);
        Rgba([r, g, b, 255])
    };
    let frames = frames.iter().map(|f| Arc::new(RgbaImage::from_fn(w, h, |x, y| point(f, x, y)))).collect();
    (frames, delay.clamp(DELAYS.0, DELAYS.1))
}

impl Design {
    pub fn new(name: String) -> Self {
        let doc = Doc { name, ..Default::default() };
        Design { now: State { frames: vec![blank(SIZES[0])], at: 0, delay: 100, doc }, undo: vec![], redo: vec![], changed: false }
    }

    pub fn size(&self) -> (u32, u32) {
        self.now.frames[0].dimensions()
    }

    pub fn frame(&self) -> &Arc<RgbaImage> {
        &self.now.frames[self.now.at]
    }

    /// Call before a change that can be undone.
    pub fn mark(&mut self) {
        self.undo.push(self.now.clone());
        if self.undo.len() > UNDO {
            self.undo.remove(0);
        }
        self.redo.clear();
        self.changed = true;
    }

    pub fn can_undo(&self) -> bool {
        !self.undo.is_empty()
    }

    pub fn can_redo(&self) -> bool {
        !self.redo.is_empty()
    }

    pub fn undo(&mut self) {
        if let Some(s) = self.undo.pop() {
            let old = self.restore(s);
            self.redo.push(old);
        }
    }

    pub fn redo(&mut self) {
        if let Some(s) = self.redo.pop() {
            let old = self.restore(s);
            self.undo.push(old);
        }
    }

    fn restore(&mut self, mut s: State) -> State {
        if s.doc.serial == self.now.doc.serial {
            s.doc = self.now.doc.clone();
        }
        self.changed = true;
        std::mem::replace(&mut self.now, s)
    }

    /// Another drawing in place of this one; can be undone.
    pub fn open(&mut self, frames: Vec<Arc<RgbaImage>>, delay: u32, name: String, saved: Option<String>) {
        if frames.is_empty() {
            return;
        }
        self.mark();
        let last = self.undo.iter().map(|s| s.doc.serial).max().unwrap_or(0);
        self.changed = saved.is_none();
        self.now = State { frames, at: 0, delay, doc: Doc { serial: last + 1, name, saved } };
    }

    pub fn clear(&mut self, name: String) {
        self.open(vec![blank(self.size())], self.now.delay, name, None);
    }

    pub fn resize(&mut self, (w, h): (u32, u32)) {
        self.mark();
        for f in &mut self.now.frames {
            *f = Arc::new(imageops::resize(&**f, w, h, imageops::FilterType::Nearest));
        }
    }

    pub fn full(&self) -> bool {
        self.now.frames.len() >= MAX_FRAMES
    }

    /// A new frame after the current one, empty or a copy of it.
    pub fn add_frame(&mut self, copy: bool) {
        if self.full() {
            return;
        }
        self.mark();
        let f = if copy { self.frame().clone() } else { blank(self.size()) };
        self.now.at += 1;
        self.now.frames.insert(self.now.at, f);
    }

    pub fn remove_frame(&mut self) {
        if self.now.frames.len() > 1 {
            self.mark();
            self.now.frames.remove(self.now.at);
            self.now.at = self.now.at.min(self.now.frames.len() - 1);
        }
    }

    /// Moves the current frame one place.
    pub fn move_frame(&mut self, forward: bool) {
        let to = if forward { self.now.at + 1 } else { self.now.at.wrapping_sub(1) };
        if to < self.now.frames.len() {
            self.mark();
            self.now.frames.swap(self.now.at, to);
            self.now.at = to;
        }
    }

    pub fn pick(&self, (x, y): (i32, i32)) -> Option<[u8; 3]> {
        let p = self.frame().get_pixel_checked(u32::try_from(x).ok()?, u32::try_from(y).ok()?)?;
        Some([p[0], p[1], p[2]])
    }

    /// A line of squares of `side` points; what falls outside is left out.
    pub fn line(&mut self, from: (i32, i32), to: (i32, i32), side: i32, [r, g, b]: [u8; 3]) {
        let (w, h) = self.size();
        let img = Arc::make_mut(&mut self.now.frames[self.now.at]);
        let (dx, dy) = (to.0 - from.0, to.1 - from.1);
        let n = dx.abs().max(dy.abs());
        for i in 0..=n {
            let step = |d: i32| (d as f32 * i as f32 / n.max(1) as f32).round() as i32;
            let (x0, y0) = (from.0 + step(dx) - (side - 1) / 2, from.1 + step(dy) - (side - 1) / 2);
            for y in y0.max(0)..(y0 + side).min(h as i32) {
                for x in x0.max(0)..(x0 + side).min(w as i32) {
                    img.put_pixel(x as u32, y as u32, Rgba([r, g, b, 255]));
                }
            }
        }
    }

    /// Fills the area of one colour around a point.
    pub fn fill(&mut self, at: (i32, i32), [r, g, b]: [u8; 3]) {
        let Some([or, og, ob]) = self.pick(at) else { return };
        let (old, new) = (Rgba([or, og, ob, 255]), Rgba([r, g, b, 255]));
        if old == new {
            return;
        }
        let img = Arc::make_mut(&mut self.now.frames[self.now.at]);
        let mut todo = vec![(at.0 as u32, at.1 as u32)];
        while let Some((x, y)) = todo.pop() {
            if img.get_pixel_checked(x, y) == Some(&old) {
                img.put_pixel(x, y, new);
                todo.extend([(x + 1, y), (x.wrapping_sub(1), y), (x, y + 1), (x, y.wrapping_sub(1))]);
            }
        }
    }

    /// The drawing as a PNG file, animated when there are several frames.
    pub fn png(&self) -> Result<Vec<u8>, String> {
        let rgb = |f: &Arc<RgbaImage>| f.pixels().flat_map(|p| [p[0], p[1], p[2]]).collect();
        let w = Work { size: self.size(), delay_ms: self.now.delay as u16, frames: self.now.frames.iter().map(rgb).collect() };
        w.png().map_err(|e| e.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    #[test]
    fn tools_and_undo() {
        let mut d = Design::new("a".into());
        d.mark();
        d.line((5, -3), (5, 40), 1, [255, 0, 0]); // a wall from top to bottom
        d.mark();
        d.fill((0, 0), [0, 0, 255]);
        assert_eq!((d.pick((4, 31)), d.pick((5, 9)), d.pick((6, 0))), (Some([0, 0, 255]), Some([255, 0, 0]), Some([0, 0, 0])));
        assert_eq!((d.pick((-1, 0)), d.pick((40, 0))), (None, None));
        d.undo();
        assert_eq!(d.pick((0, 0)), Some([0, 0, 0]));
        d.redo();
        assert_eq!(d.pick((0, 0)), Some([0, 0, 255]));
        d.add_frame(true);
        d.line((0, 0), (0, 0), 1, [9, 9, 9]);
        d.move_frame(false);
        assert_eq!((d.now.at, d.now.frames.len(), d.pick((0, 0))), (0, 2, Some([9, 9, 9])));
        d.remove_frame();
        assert_eq!((d.now.frames.len(), d.pick((0, 0))), (1, Some([0, 0, 255])));
    }

    #[test]
    fn undo_keeps_drawings_apart() {
        let mut d = Design::new("a".into());
        d.mark();
        d.now.doc.name = "renamed".into();
        d.now.doc.saved = Some("1".into());
        d.undo();
        assert_eq!(d.now.doc.saved.as_deref(), Some("1"));
        d.clear("b".into());
        assert_eq!((d.now.doc.name.as_str(), &d.now.doc.saved), ("b", &None));
        d.undo();
        assert_eq!((d.now.doc.name.as_str(), d.now.doc.saved.as_deref()), ("renamed", Some("1")));
    }

    #[test]
    fn a_saved_drawing_opens_the_same() {
        for size in SIZES {
            let mut d = Design::new("a".into());
            d.resize(size);
            d.line((1, 2), (30, 20), 2, [250, 128, 7]);
            d.now.delay = 130;
            for frames in 1..=3 {
                let a = media::load_bytes(&d.png().unwrap(), Path::new("a.png"), usize::MAX).unwrap();
                let (f, delay) = frames_of(&a);
                assert!(f == d.now.frames, "{size:?} {frames}");
                assert!(frames == 1 || delay == 130, "{delay}");
                d.add_frame(true);
                d.line((3, 3), (frames, 9), 1, [1, 2, 3]);
            }
        }
    }
}
