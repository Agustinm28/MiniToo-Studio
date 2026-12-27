//! «Block clock» (`blocks`): pieces of four blocks fall and build the time. The digits that change
//! are built anew every minute.

use super::{LiveMode, ModeCx, Once};
use crate::canvas::{Align, Canvas, r};
use crate::color::Color;
use crate::fonts::FontSpec;
use crate::frame::Frame;
use chrono::{DateTime, Local, Timelike};
use rand::seq::SliceRandom;
use std::time::Duration;

const TICK: u64 = 1;
const STEP: u32 = 90;
/// a digit, in blocks
const W: i32 = 6;
const H: i32 = 10;
/// side of a block, pixels
const SIDE: i32 = 5;
/// left edge of every digit and the top of all
const LEFT: [i32; 4] = [6, 40, 90, 124];
const TOP: i32 = 44;
/// frames in which the old digits blink, and between two pieces
const CLEAR: i32 = 5;
const EVERY: i32 = 3;
/// blocks fallen in a frame
const FALL: i32 = 2;

const COLORS: [u32; 7] = [0x3cc8e0, 0xf0cc3c, 0xb060e0, 0x58cc58, 0xe85050, 0x5078f0, 0xf09038];

#[derive(Clone, Debug, PartialEq)]
struct Piece {
    kind: usize,
    cells: [(i32, i32); 4],
}

fn filled(digit: u8, x: i32, y: i32) -> bool {
    // segments: top, upper left, upper right, middle, lower left, lower right, bottom
    let on = [0b1110111, 0b0100100, 0b1011101, 0b1101101, 0b0101110, 0b1101011, 0b1111011, 0b0100101, 0b1111111, 0b1101111][digit as usize % 10];
    let has = |bit: u8| on >> bit & 1 == 1;
    let (left, right) = (x < 2, x >= W - 2);
    has(0) && y < 2 || has(3) && (4..6).contains(&y) || has(6) && y >= 8 || y < 6 && (has(1) && left || has(2) && right) || y >= 4 && (has(4) && left || has(5) && right)
}

/// All pieces in all turns, with their first cell (lowest row, then leftmost) at 0, 0.
fn turns() -> Vec<Piece> {
    let kinds = [[(0, 0), (1, 0), (2, 0), (3, 0)], [(0, 0), (1, 0), (0, 1), (1, 1)], [(0, 0), (1, 0), (2, 0), (1, 1)], [(0, 0), (1, 0), (1, 1), (2, 1)], [(1, 0), (2, 0), (0, 1), (1, 1)], [(0, 0), (0, 1), (1, 1), (2, 1)], [(2, 0), (0, 1), (1, 1), (2, 1)]];
    let mut all: Vec<Piece> = Vec::new();
    for (kind, mut cells) in kinds.into_iter().enumerate() {
        for _ in 0..4 {
            cells = cells.map(|(x, y)| (-y, x));
            cells.sort_by_key(|(x, y)| (-y, *x));
            let (x0, y0) = cells[0];
            let piece = Piece { kind, cells: cells.map(|(x, y)| (x - x0, y - y0)) };
            if !all.contains(&piece) {
                all.push(piece);
            }
        }
    }
    all
}

fn fill(open: &mut Vec<(i32, i32)>, turns: &mut [Piece], out: &mut Vec<Piece>) -> bool {
    // `open` is in the order of the first cells
    let Some(&(x0, y0)) = open.first() else { return true };
    turns.shuffle(&mut rand::rng());
    for t in turns.to_vec() {
        let cells = t.cells.map(|(x, y)| (x + x0, y + y0));
        if cells.iter().all(|c| open.contains(c)) {
            let before = open.clone();
            open.retain(|c| !cells.contains(c));
            out.push(Piece { kind: t.kind, cells });
            if fill(open, turns, out) {
                return true;
            }
            out.pop();
            *open = before;
        }
    }
    false
}

/// The pieces of a digit in the order they can fall.
fn pieces(digit: u8) -> Vec<Piece> {
    let mut turns = turns();
    loop {
        let mut open: Vec<_> = (0..H).rev().flat_map(|y| (0..W).map(move |x| (x, y))).filter(|(x, y)| filled(digit, *x, *y)).collect();
        let mut rest = Vec::new();
        fill(&mut open, &mut turns, &mut rest);
        let mut order = Vec::new();
        // next is one with no other left below it
        while let Some(i) = rest.iter().position(|p| !rest.iter().any(|q| q != p && q.cells.iter().any(|(qx, qy)| p.cells.iter().any(|(x, y)| x == qx && qy > y)))) {
            order.push(rest.remove(i));
        }
        if rest.is_empty() {
            return order;
        }
        // two that hold each other: another way
    }
}

fn block(c: &mut Canvas, x: i32, y: i32, color: Color) {
    let (x, y, s) = (x as f32, y as f32, SIDE as f32);
    c.fill_rect(x, y, s, s, color.darker(1.5));
    c.fill_rect(x, y, s - 1.0, s - 1.0, color);
    c.fill_rect(x, y, s - 1.0, 1.0, color.lighter(1.35));
}

type Digits = [Option<(u8, Vec<Piece>)>; 4];

/// `at`: frame of the building, `new`: the digits being built.
fn draw(digits: &Digits, old: &Digits, new: [bool; 4], at: i32, below: &str) -> Frame {
    let mut c = Canvas::device();
    c.aa = false;
    c.fill(Color::hex(0x0c0e1a));
    for x in (0..160).step_by(10) {
        c.fill_rect(x as f32, 0.0, 1.0, 98.0, Color::hex(0x141828));
    }
    c.fill_rect(0.0, 98.0, 160.0, 2.0, Color::hex(0x3a4468));
    for (i, left) in LEFT.into_iter().enumerate() {
        if new[i] && at < CLEAR {
            // the old digit blinks and is gone
            for p in old[i].iter().flat_map(|d| &d.1) {
                for (x, y) in p.cells {
                    block(&mut c, left + x * SIDE, TOP + y * SIDE, if at % 2 == 0 { Color::hex(COLORS[p.kind]) } else { Color::WHITE });
                }
            }
            continue;
        }
        for (n, p) in digits[i].iter().flat_map(|d| d.1.iter().enumerate()) {
            let down = if new[i] { ((at - CLEAR - n as i32 * EVERY) * FALL - TOP / SIDE - H).min(0) } else { 0 };
            for (x, y) in p.cells {
                let y = TOP + (y + down) * SIDE;
                if y > -SIDE {
                    block(&mut c, left + x * SIDE, y, Color::hex(COLORS[p.kind]));
                }
            }
        }
    }
    for y in [58, 74] {
        c.fill_rect(76.0, y as f32, 8.0, 8.0, Color::hex(0xdce4f8));
    }
    c.aa = true;
    c.text(r(0.0, 104.0, 160.0, 18.0), Align::CENTER, below, FontSpec::sans(11.0), Color::hex(0x98a4c8));
    c.to_frame()
}

#[derive(Default)]
pub struct Blocks {
    digits: Digits,
    once: Once,
}

impl Blocks {
    /// Builds the digits that are not there yet; `None` when all are.
    fn build(&mut self, now: DateTime<Local>) -> Option<Vec<Frame>> {
        let text = crate::i18n::clock_digits(&now);
        let shown: Vec<Option<u8>> = format!("{text:>5}").bytes().filter(|b| *b != b':').map(|b| b.is_ascii_digit().then(|| b - b'0')).collect();
        let old = self.digits.clone();
        let mut new = [false; 4];
        for (i, want) in shown.into_iter().take(4).enumerate() {
            if self.digits[i].as_ref().map(|d| d.0) != want {
                self.digits[i] = want.map(|d| (d, pieces(d)));
                new[i] = true;
            }
        }
        if new == [false; 4] {
            return None;
        }
        let below = crate::i18n::date_short(&now);
        let most = (0..4).filter(|i| new[*i]).filter_map(|i| self.digits[i].as_ref()).map(|d| d.1.len() as i32).max().unwrap_or(0);
        let count = CLEAR + most * EVERY + (TOP / SIDE + H) / FALL;
        Some((0..=count).map(|at| draw(&self.digits, &old, new, at, &below)).collect())
    }

    fn update(&mut self, cx: &mut ModeCx) {
        let now = cx.now();
        if let Some(frames) = self.build(now) {
            self.once.play(cx, frames, STEP);
        }
        cx.set_status(crate::i18n::time_hm(&now));
    }
}

impl LiveMode for Blocks {
    fn id(&self) -> &'static str {
        "blocks"
    }
    fn title(&self) -> &'static str {
        tr!("blocks.title")
    }
    fn subtitle(&self) -> &'static str {
        tr!("blocks.subtitle")
    }
    fn icon(&self) -> &'static str {
        "blocks"
    }
    fn owns_device_signal(&self) -> bool {
        true
    }

    fn start(&mut self, cx: &mut ModeCx) {
        // from nothing every time it is shown
        self.digits = Digits::default();
        cx.timer(Duration::ZERO, TICK);
    }

    fn rest(&mut self) {
        self.once.clear();
    }

    fn render(&mut self, cx: &mut ModeCx) {
        self.update(cx);
        self.once.publish(cx);
    }

    fn on_timer(&mut self, cx: &mut ModeCx, token: u64) {
        if !self.once.on_timer(cx, token) {
            self.update(cx);
            let into = cx.now().second() as u64 * 1000 + cx.now().timestamp_subsec_millis() as u64;
            cx.timer(Duration::from_millis(60_005 - into.min(60_000)), TICK);
        }
    }

    fn device_frames(&mut self, _cx: &mut ModeCx) -> Option<(Vec<Frame>, u32)> {
        self.once.device_frames()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn digits_are_built_from_below() {
        assert_eq!(turns().len(), 19);
        for digit in 0..10 {
            for _ in 0..20 {
                let list = pieces(digit);
                let mut there: Vec<(i32, i32)> = Vec::new();
                for p in &list {
                    for (x, y) in p.cells {
                        assert!(filled(digit, x, y) && !there.iter().any(|(tx, ty)| *tx == x && *ty <= y), "{digit}: {p:?}");
                    }
                    there.extend(p.cells);
                }
                assert_eq!(there.len(), (0..H).flat_map(|y| (0..W).map(move |x| (x, y))).filter(|(x, y)| filled(digit, *x, *y)).count());
            }
        }
    }

    #[test]
    fn builds_only_what_changes() {
        use chrono::TimeZone;
        let mut b = Blocks::default();
        let at = |h, m| Local.with_ymd_and_hms(2026, 6, 1, h, m, 0).unwrap();
        let all = b.build(at(20, 8)).unwrap();
        // the pause at the end is added to them
        assert!(all.len() as u32 + super::super::HOLD / STEP <= crate::protocol::MAX_FRAMES as u32, "{}", all.len());
        assert!(b.build(at(20, 8)).is_none());
        let before = b.digits.clone();
        let next = b.build(at(20, 9)).unwrap();
        assert_eq!(before[..3], b.digits[..3]);
        assert_eq!(next[0].pixel(8, 46), all.last().unwrap().pixel(8, 46), "the others stay");
        assert_eq!(crate::protocol::encode_media(&all, STEP, 9, crate::protocol::ColorDepth::Full).frames, all.len());
    }

    /// `MINITOO_OUT=<folder> cargo test pictures_of -- --ignored`
    #[test]
    #[ignore]
    fn pictures_of_the_blocks() {
        use chrono::TimeZone;
        let dir = std::path::PathBuf::from(std::env::var("MINITOO_OUT").unwrap());
        let f = Blocks::default().build(Local.with_ymd_and_hms(2026, 6, 1, 23, 58, 0).unwrap()).unwrap();
        for at in [20, 34, f.len() - 1] {
            f[at].to_image().save(dir.join(format!("blocks_{at}.png"))).unwrap();
        }
    }
}
