//! Faces made here: a picture of the user with the time and the date over it, which the speaker
//! draws by itself, with this computer off. Black is transparent in the pictures of a clock, so
//! they also go over an animation.

use crate::api::Anim;
use crate::frame::Frame;
use crate::protocol::{self, ClockFiles, ColorDepth};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

/// Places in the speaker's memory, written over: nothing piles up there.
pub const SLOTS: u8 = 5;
const FIRST_ID: i64 = protocol::OWN_CLOCK_ID as i64 + 1;

pub fn id(slot: u8) -> i64 {
    FIRST_ID + slot as i64
}

pub fn slot(id: i64) -> Option<u8> {
    (FIRST_ID..FIRST_ID + SLOTS as i64).contains(&id).then(|| (id - FIRST_ID) as u8)
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Layout {
    #[default]
    Center,
    Corner,
    Top,
    TimeOnly,
}

impl Layout {
    pub const ALL: [Layout; 4] = [Layout::Center, Layout::Corner, Layout::Top, Layout::TimeOnly];

    pub fn title(self) -> &'static str {
        match self {
            Layout::Center => tr!("ownface.layout.center"),
            Layout::Corner => tr!("ownface.layout.corner"),
            Layout::Top => tr!("ownface.layout.top"),
            Layout::TimeOnly => tr!("ownface.layout.time"),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Design {
    pub layout: Layout,
    pub color: u32,
    pub mono: bool,
    pub outline: bool,
    /// a picture of the weather, which the speaker changes by its forecast
    #[serde(default)]
    pub weather: bool,
    /// how far the user dragged the time, what goes with it (the date, or AM/PM) and the weather
    /// from their places in the layout
    #[serde(default)]
    pub moved: [(i16, i16); 3],
    /// how big each of the three is, percent
    #[serde(default = "full_size")]
    pub size: [u16; 3],
    /// a font of the system, or empty for the app's own
    #[serde(default)]
    pub font: String,
}

fn full_size() -> [u16; 3] {
    [100; 3]
}

pub const SIZES: std::ops::RangeInclusive<u16> = 40..=400;

/// A part of the face that can be dragged and resized.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Place {
    /// which of [`Design::moved`]
    pub part: usize,
    /// left, top, width, height
    pub rect: [i32; 4],
    /// percent; less than asked for when there is no room
    pub size: u16,
}

/// The third of [`Design::moved`].
pub const WEATHER: usize = 2;

pub const COLORS: [u32; 8] = [0xffffff, 0xffd23c, 0xff7a3c, 0xff3c5a, 0xff3cac, 0x8c78ff, 0x38c8ff, 0x50e678];

impl Default for Design {
    fn default() -> Self {
        Design { layout: Layout::Center, color: COLORS[0], mono: false, outline: true, weather: false, moved: [(0, 0); 3], size: full_size(), font: String::new() }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Saved {
    pub slot: u8,
    pub name: String,
    pub design: Design,
    /// when it was saved: tells one background from another
    pub time: i64,
    /// [`Saved::key`] of what the speaker has
    #[serde(default)]
    pub sent: String,
}

impl Saved {
    /// Changes with everything that is seen: the names of the days are pictures too.
    pub fn key(&self, mac: &str) -> String {
        let d = &self.design;
        let mut more = if d.weather { "weather, degrees " } else { "" }.to_string();
        if d.moved != [(0, 0); 3] {
            more += &format!("{:?} ", d.moved);
        }
        if d.size != full_size() {
            more += &format!("{:?} ", d.size);
        }
        if !d.font.is_empty() {
            more += &format!("{:?} ", d.font);
        }
        format!("{} {:?} {:x} {} {} {more}{} {} {mac}", self.time, d.layout, d.color, d.mono, d.outline, crate::i18n::current().code, crate::i18n::twelve_hours())
    }
}

#[derive(Clone, Debug)]
pub struct Mine {
    pub slot: u8,
    pub name: String,
    pub thumb: Option<Frame>,
}

/// The face on the editor.
#[derive(Clone, Debug)]
pub struct Draft {
    /// `None` for a new one
    pub slot: Option<u8>,
    pub name: String,
    pub design: Design,
    pub frames: Vec<Frame>,
    pub speed: u32,
    pub preview: Anim,
    pub places: Vec<Place>,
}

#[derive(Clone, Debug, Default)]
pub struct View {
    pub mine: Vec<Mine>,
    pub draft: Option<Draft>,
    /// the draft is being written to the disk
    pub saving: bool,
}

/// The picture of a saved face, at a quiet hour.
pub fn thumb(s: &Saved) -> Option<Frame> {
    let (frames, _) = read_background(s.slot, 1)?;
    let at = chrono::Local::now().date_naive().and_hms_opt(10, 9, 0)?;
    crate::live::clock::face_frames(&s.design, &frames, &at).into_iter().next()
}

pub fn file(slot: u8) -> PathBuf {
    crate::settings::data_dir().join("faces").join(format!("{slot}.bin"))
}

/// The background as it goes to the speaker.
pub fn write_background(slot: u8, frames: &[Frame], speed: u32) -> std::io::Result<()> {
    let path = file(slot);
    std::fs::create_dir_all(path.parent().unwrap_or(&path))?;
    let tmp = path.with_extension("tmp");
    std::fs::write(&tmp, protocol::encode_media(frames, speed, 15, ColorDepth::Rgb565).payload)?;
    std::fs::rename(tmp, path)
}

pub fn read_background(slot: u8, max: usize) -> Option<(Vec<Frame>, u32)> {
    protocol::decode_media(&std::fs::read(file(slot)).ok()?, max)
}

pub fn build(s: &Saved) -> Result<ClockFiles, String> {
    let (frames, speed) = read_background(s.slot, usize::MAX).ok_or_else(|| tr!("ownface.lost").to_string())?;
    let mut clock = crate::live::clock::face_clock(&s.design, &frames, speed);
    clock.id = id(s.slot) as u32;
    let mut files = clock.encode(chrono::Local::now().timestamp());
    files.name = crate::watchfaces::saved_name(id(s.slot));
    Ok(files)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn places_of_the_speaker() {
        assert_eq!((id(0), slot(9002), slot(9006)), (9002, Some(0), Some(4)));
        assert_eq!((slot(9001), slot(9007)), (None, None), "neither the clock's nor the store's");
    }

    #[test]
    fn faces_are_kept() {
        let s = Saved { slot: 2, name: "a \"b\"".into(), design: Design { layout: Layout::Corner, ..Default::default() }, time: 5, sent: String::new() };
        let t = serde_json::to_string(&vec![s.clone()]).unwrap();
        assert_eq!(serde_json::from_str::<Vec<Saved>>(&t).unwrap(), [s.clone()]);
        let other = Saved { design: Design { mono: true, ..s.design.clone() }, ..s.clone() };
        assert_ne!(s.key("m"), other.key("m"));
        let old = r#"[{"slot":2,"name":"a \"b\"","design":{"layout":"Corner","color":16777215,"mono":false,"outline":true},"time":5}]"#;
        assert_eq!(serde_json::from_str::<Vec<Saved>>(old).unwrap(), [s], "saved by the first version");
    }
}
