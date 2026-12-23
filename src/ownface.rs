//! Faces made here: a picture of the user with the time, the date and the weather over it, which
//! the speaker draws by itself, with this computer off. Black is transparent in the pictures of a
//! clock, so they also go over an animation.

use crate::frame::Frame;
use crate::protocol::{self, ClockFiles};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

/// Places in the speaker's memory, written over: nothing piles up there.
pub const SLOTS: u8 = 5;
const FIRST_ID: i64 = protocol::OWN_CLOCK_ID as i64 + 1;

pub fn id(slot: u8) -> i64 {
    FIRST_ID + slot as i64
}

pub fn slot(id: i64) -> Option<u8> {
    (FIRST_ID..FIRST_ID + SLOTS as i64).contains(&id).then(|| (id - FIRST_ID) as u8)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum What {
    Time,
    Date,
    Weather,
}

/// How a text looks, and where it is.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Style {
    /// its centre
    pub x: i16,
    pub y: i16,
    /// of the font, or the side of the picture of the weather; less when there is no room
    pub size: u16,
    pub color: u32,
    pub mono: bool,
    pub outline: bool,
    /// a font of the system, or empty for the app's own
    pub font: String,
}

pub const TEXT_SIZES: std::ops::RangeInclusive<u16> = 7..=160;
pub const COLORS: [u32; 8] = [0xffffff, 0xffd23c, 0xff7a3c, 0xff3c5a, 0xff3cac, 0x8c78ff, 0x38c8ff, 0x50e678];

impl Style {
    pub fn of(what: What) -> Style {
        let (y, size) = match what {
            What::Time => (62, 46),
            What::Date => (98, 14),
            What::Weather => (20, 36),
        };
        Style { x: 80, y, size, color: COLORS[0], mono: false, outline: true, font: String::new() }
    }
}

/// A part of the face that the speaker keeps up to date.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Live {
    pub what: What,
    pub style: Style,
}

/// What a place in the speaker's memory has.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Slot {
    pub slot: u8,
    /// in the gallery
    pub entry: String,
    /// [`key`] of what the speaker has
    #[serde(default)]
    pub sent: String,
}

/// The place of a face, now the last one used: a new one takes that of the least recently shown.
pub fn take<'a>(slots: &'a mut Vec<Slot>, entry: &str) -> &'a mut Slot {
    let mine = slots.iter().position(|s| s.entry == entry).map(|i| slots.remove(i));
    let mut s = mine.unwrap_or_else(|| {
        let free = (0..SLOTS).find(|n| slots.iter().all(|s| s.slot != *n));
        Slot { slot: free.unwrap_or_else(|| slots.remove(0).slot), entry: String::new(), sent: String::new() }
    });
    s.entry = entry.to_string();
    slots.push(s);
    slots.last_mut().unwrap()
}

/// Changes with everything that is seen: the names of the days are pictures too.
pub fn key(picture: &str, live: &[Live], mac: &str) -> String {
    let look = serde_json::to_string(live).unwrap_or_default();
    format!("{picture} {look} {} {} {mac}", crate::i18n::current().code, crate::i18n::twelve_hours())
}

/// The picture of a face in the gallery, at a quiet hour.
pub fn thumb(live: &[Live], still: Frame) -> Frame {
    let at = chrono::Local::now().date_naive().and_hms_opt(10, 9, 0).unwrap_or_default();
    crate::live::clock::face_frames(live, std::slice::from_ref(&still), &at).pop().unwrap_or(still)
}

/// The face for the speaker's memory, over the frames of `picture`.
pub fn build(slot: u8, picture: &Path, live: &[Live]) -> Result<ClockFiles, String> {
    let a = crate::media::load(picture, protocol::MAX_FRAMES)?;
    let frames: Vec<Frame> = a.frames.iter().map(|f| Frame::from_image(f)).collect();
    let mut clock = crate::live::clock::face_clock(live, &frames, a.average_delay());
    clock.id = id(slot) as u32;
    let mut files = clock.encode(chrono::Local::now().timestamp());
    files.name = crate::watchfaces::saved_name(id(slot));
    Ok(files)
}

/// The faces of the first version, which had places of their own instead of the gallery.
pub mod old {
    use super::*;

    #[derive(Clone, Copy, Debug, PartialEq, Deserialize)]
    enum Layout {
        Center,
        Corner,
        Top,
        TimeOnly,
    }

    #[derive(Debug, Deserialize)]
    struct Design {
        layout: Layout,
        color: u32,
        mono: bool,
        outline: bool,
        #[serde(default)]
        weather: bool,
        #[serde(default)]
        moved: [(i16, i16); 3],
        #[serde(default = "full_size")]
        size: [u16; 3],
        #[serde(default)]
        font: String,
    }

    fn full_size() -> [u16; 3] {
        [100; 3]
    }

    #[derive(Debug, Deserialize)]
    pub struct Saved {
        slot: u8,
        pub name: String,
        design: Design,
    }

    pub fn file(slot: u8) -> PathBuf {
        crate::settings::data_dir().join("faces").join(format!("{slot}.bin"))
    }

    impl Saved {
        pub fn background(&self) -> Option<(Vec<Frame>, u32)> {
            protocol::decode_media(&std::fs::read(file(self.slot)).ok()?, usize::MAX)
        }

        pub fn live(&self) -> Vec<Live> {
            let d = &self.design;
            // size, top and whether it starts at the left of the time and the date
            let down = if d.weather { 9.0 } else { 0.0 };
            let texts: &[(f32, f32, bool)] = match d.layout {
                Layout::Center => &[(46.0, 24.0 + down, false), (14.0, 82.0 + down, false)],
                Layout::Corner => &[(30.0, 72.0, true), (12.0, 106.0, true)],
                Layout::Top => &[(34.0, 2.0, false), (12.0, 42.0, false)],
                Layout::TimeOnly => &[(50.0, 34.0 + down, false)],
            };
            let style = |part: usize, size: f32, x: f32, y: f32| {
                let by = d.moved[part];
                let size = (size * d.size[part] as f32 / 100.0).round() as u16;
                Style { x: (x as i16).saturating_add(by.0), y: (y as i16).saturating_add(by.1), size, color: d.color, mono: d.mono, outline: d.outline, font: d.font.clone() }
            };
            let mut live: Vec<Live> = Vec::new();
            for (part, ((size, top, left), what)) in texts.iter().zip([What::Time, What::Date]).enumerate() {
                let middle = top + (size * d.size[part] as f32 / 100.0 * 1.2 + 2.0) / 2.0;
                live.push(Live { what, style: style(part, *size, 80.0, middle) });
                if *left {
                    let w = crate::live::clock::place(&live[part], false).0[2];
                    live[part].style = style(part, *size, 6.0 + w as f32 / 2.0, middle);
                }
            }
            if d.weather {
                let (x, y) = match d.layout {
                    Layout::Center | Layout::TimeOnly => (81.0, 20.0),
                    Layout::Corner => (120.0, 24.0),
                    Layout::Top => (120.0, 104.0),
                };
                live.push(Live { what: What::Weather, style: style(2, 36.0, x, y) });
            }
            live
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn places_of_the_speaker() {
        assert_eq!((id(0), slot(9002), slot(9006)), (9002, Some(0), Some(4)));
        assert_eq!((slot(9001), slot(9007)), (None, None), "neither the clock's nor the store's");
        let mut slots = Vec::new();
        for (n, e) in ["a", "b", "c", "d", "e"].iter().enumerate() {
            let s = take(&mut slots, e);
            assert_eq!((s.slot, s.sent.as_str()), (n as u8, ""));
            s.sent = "there".into();
        }
        assert_eq!((take(&mut slots, "a").slot, take(&mut slots, "a").sent.as_str()), (0, "there"));
        let s = take(&mut slots, "f");
        assert_eq!((s.slot, s.sent.as_str()), (1, ""), "that of the one not seen for longer");
        assert_eq!(slots.len(), SLOTS as usize);
    }

    #[test]
    fn a_face_changes_with_its_look() {
        let a = vec![Live { what: What::Time, style: Style::of(What::Time) }];
        let b = vec![Live { what: What::Time, style: Style { mono: true, ..Style::of(What::Time) } }];
        assert!(key("p", &a, "m") != key("p", &b, "m") && key("p", &a, "m") != key("q", &a, "m"));
    }

    #[test]
    fn faces_of_the_first_version() {
        let old = r#"[{"slot":2,"name":"a \"b\"","design":{"layout":"Corner","color":255,"mono":false,"outline":true},"time":5},
            {"slot":0,"name":"b","design":{"layout":"Center","color":1,"mono":true,"outline":false,"weather":true,"moved":[[3,-4],[0,0],[0,0]],"size":[50,100,100],"font":"X"},"time":5,"sent":"k"}]"#;
        let list: Vec<old::Saved> = serde_json::from_str(old).unwrap();
        let [corner, center] = [list[0].live(), list[1].live()];
        assert_eq!(corner.iter().map(|l| l.what).collect::<Vec<_>>(), [What::Time, What::Date]);
        assert!((5..=7).contains(&crate::live::clock::place(&corner[0], false).0[0]));
        assert_eq!((center.len(), &center[0].style), (3, &Style { x: 83, y: 43, size: 23, color: 1, mono: true, outline: false, font: "X".into() }));
    }
}
