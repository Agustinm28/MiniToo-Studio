//! Works of the Divoom community, read without an account: the listings, the file formats and
//! what the Community page shows. The service is not official and may change. Encrypted works
//! (all of 16 and 32 pixels and some older ones of 64) are left out.
//!
//! Formats as documented by <https://github.com/fabkury/servoom>.

use crate::api::Fit;
use crate::frame::Frame;
use crate::media;
use image::RgbaImage;
use serde_json::{Value, json};
use std::collections::HashSet;
use std::path::PathBuf;

pub(crate) const API: &str = "https://app.divoom-gz.com/";
const FILES: &str = "https://f.divoom-gz.com/";
/// 128, 256 pixels and round 256: never encrypted.
const LARGE: u32 = 16 | 32 | 64;
const ALL: u32 = LARGE | 4;
const RECOMMENDED: u32 = 18;
/// The most a listing gives at once.
pub const PAGE: usize = 30;
const MAX_FILE: usize = 16 << 20;

/// (number in the service, text key)
pub const CATEGORIES: [(u32, &str); 12] = [
    (RECOMMENDED, "community.cat.recommended"),
    (0, "community.cat.new"),
    (3, "community.cat.character"),
    (4, "community.cat.emoji"),
    (5, "community.cat.daily"),
    (6, "community.cat.nature"),
    (7, "community.cat.icon"),
    (8, "community.cat.pattern"),
    (9, "community.cat.creative"),
    (12, "community.cat.photo"),
    (15, "community.cat.gadget"),
    (17, "community.cat.season"),
];

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Query {
    /// searches all categories when not empty
    pub text: String,
    pub category: u32,
    /// only of a search: without an account the categories come in one order
    pub popular: bool,
}

impl Default for Query {
    fn default() -> Self {
        Query { text: String::new(), category: CATEGORIES[0].0, popular: false }
    }
}

#[derive(Clone, Debug)]
pub struct Art {
    pub id: i64,
    pub file: String,
    pub name: String,
    pub author: String,
    pub likes: i64,
    /// the first picture and the number of them, once downloaded
    pub thumb: Option<(Frame, usize)>,
}

#[derive(Clone, Debug, Default)]
pub struct View {
    pub query: Query,
    /// how the square works take the 5:4 screen
    pub fit: Fit,
    pub items: Vec<Art>,
    pub loading: bool,
    pub more: bool,
    pub error: Option<String>,
    /// this one is on its way to the gallery
    pub busy: Option<i64>,
    /// numbers asked for so far
    pub asked: usize,
    /// of the last page, not downloaded yet
    pub waiting: Vec<Art>,
    pub seen: HashSet<i64>,
}

impl View {
    pub fn new(query: Query, fit: Fit) -> Self {
        View { query, fit, more: true, ..Default::default() }
    }

    /// The first number of the next page; `None` while one is coming or when there are no more.
    pub fn next(&mut self) -> Option<usize> {
        if self.loading || !self.more {
            return None;
        }
        self.loading = true;
        self.error = None;
        Some(self.asked)
    }

    /// Takes a page and tells which works to download. Pages of a listing may overlap.
    pub fn add(&mut self, page: Result<Page, String>) -> Vec<Art> {
        match page {
            Ok(p) => {
                self.asked += PAGE;
                self.more = p.more;
                self.waiting = p.items.into_iter().filter(|a| self.seen.insert(a.id)).collect();
            }
            Err(e) => self.error = Some(e),
        }
        self.loading = !self.waiting.is_empty();
        self.waiting.clone()
    }

    /// A work is shown once it is downloaded, after the ones before, so that nothing moves; one
    /// that cannot be read never is. The page is over with its last work.
    pub fn downloaded(&mut self, id: i64, thumb: Option<(Frame, usize)>) {
        let Some(i) = self.waiting.iter().position(|a| a.id == id) else { return };
        let art = self.waiting.remove(i);
        if thumb.is_some() {
            self.items.push(Art { thumb, ..art });
        }
        self.loading = !self.waiting.is_empty();
    }
}

pub struct Page {
    pub items: Vec<Art>,
    pub more: bool,
}

pub enum Event {
    Page(Result<Page, String>),
    /// `None`: not downloaded or not a format we read
    Thumb(i64, Option<(Frame, usize)>),
    /// the PNG file in a temporary folder, and whether to send it to the speaker
    File(i64, bool, Result<PathBuf, String>),
}

/// Whether the name of a file can become a part of an address.
pub(crate) fn plain_file(file: &str) -> bool {
    let plain = |c: char| c.is_ascii_alphanumeric() || matches!(c, '/' | '_' | '-' | '.');
    !file.is_empty() && !file.contains("..") && file.chars().all(plain)
}

fn parse_art(o: &Value) -> Option<Art> {
    if ["IsDel", "HideFlag", "PrivateFlag"].iter().any(|k| o.get(k).and_then(Value::as_i64).unwrap_or(0) != 0) {
        return None;
    }
    let text = |k: &str| o.get(k).and_then(Value::as_str).unwrap_or("").split_whitespace().collect::<Vec<_>>().join(" ");
    let file = o.get("FileId")?.as_str()?.to_string();
    if !plain_file(&file) {
        return None;
    }
    Some(Art { id: o.get("GalleryId")?.as_i64()?, file, name: text("FileName"), author: text("UserName"), likes: o.get("LikeCnt").and_then(Value::as_i64).unwrap_or(0), thumb: None })
}

/// Works `from..from + PAGE` of a listing.
pub async fn list(http: &reqwest::Client, q: &Query, from: usize) -> Result<Page, String> {
    // The works of 64 pixels in a category are encrypted from the second page on, except the
    // recommended ones: the listing goes on with the large ones, from their first.
    let (sizes, from) = match from {
        n if n > 0 && q.text.is_empty() && q.category != RECOMMENDED => (LARGE, n - PAGE),
        n => (ALL, n),
    };
    let mut body = json!({
        "StartNum": from + 1, "EndNum": from + PAGE, "Classify": q.category, "FileSort": q.popular as u8,
        "FileType": 5, "FileSize": sizes, "Version": 12, "RefreshIndex": 0,
    });
    let command = if q.text.is_empty() {
        "GetCategoryFileListV2"
    } else {
        body["Keywords"] = json!(q.text);
        body["KeywordsEn"] = json!(q.text);
        "SearchGalleryV3"
    };
    let r = http.post(format!("{API}{command}")).json(&body).send().await.map_err(|e| e.without_url().to_string())?;
    if r.status() == reqwest::StatusCode::TOO_MANY_REQUESTS {
        return Err(tr!("community.too_many").into());
    }
    let v: Value = r.error_for_status().map_err(|e| e.without_url().to_string())?.json().await.map_err(|e| e.without_url().to_string())?;
    match v.get("ReturnCode").and_then(Value::as_i64) {
        Some(0) => {
            let list = v.get("FileList").and_then(Value::as_array).map(Vec::as_slice).unwrap_or(&[]);
            Ok(Page { items: list.iter().filter_map(parse_art).collect(), more: !list.is_empty() })
        }
        // how a search without results is answered
        Some(8) => Ok(Page { items: Vec::new(), more: false }),
        Some(12) => Err(tr!("community.too_many").into()),
        code => Err(format!("{} ({})", tr!("community.refused"), code.unwrap_or(-1))),
    }
}

pub(crate) async fn download(http: &reqwest::Client, file: &str) -> Result<Vec<u8>, String> {
    let mut r = http.get(format!("{FILES}{file}")).send().await.and_then(|r| r.error_for_status()).map_err(|e| e.without_url().to_string())?;
    let mut out = Vec::new();
    while let Some(part) = r.chunk().await.map_err(|e| e.without_url().to_string())? {
        out.extend_from_slice(&part);
        if out.len() > MAX_FILE {
            return Err(tr!("media.unsupported").into());
        }
    }
    Ok(out)
}

/// Downloads the works for their thumbnails, a few at a time.
pub async fn thumbs(http: reqwest::Client, items: Vec<Art>, send: impl Fn(Event) + Clone + Send + 'static) {
    const LINES: usize = 4;
    let mut set = tokio::task::JoinSet::new();
    for line in 0..LINES {
        let mine: Vec<Art> = items.iter().skip(line).step_by(LINES).cloned().collect();
        let (http, send) = (http.clone(), send.clone());
        set.spawn(async move {
            for a in mine {
                let thumb = match download(&http, &a.file).await {
                    Ok(b) => tokio::task::spawn_blocking(move || Work::preview(&b)).await.ok().flatten(),
                    Err(_) => None,
                };
                send(Event::Thumb(a.id, thumb));
            }
        });
    }
    while set.join_next().await.is_some() {}
}

/// A file with this name, on its way to the gallery.
pub fn temp_file(name: &str, content: &[u8]) -> Result<PathBuf, String> {
    let dir = std::env::temp_dir().join(format!("minitoo-studio-{}", std::process::id()));
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let path = dir.join(name);
    std::fs::write(&path, content).map_err(|e| e.to_string())?;
    Ok(path)
}

/// The work as a PNG file in a temporary folder.
pub async fn fetch(http: &reqwest::Client, a: &Art) -> Result<PathBuf, String> {
    let b = download(http, &a.file).await?;
    let name = file_name(a);
    tokio::task::spawn_blocking(move || {
        let (w, _) = Work::decode(&b, usize::MAX).ok_or_else(|| tr!("media.unsupported").to_string())?;
        let png = w.png().map_err(|e| e.to_string())?;
        temp_file(&name, &png)
    })
    .await
    .map_err(|e| e.to_string())?
}

// -------------------------------------------------------------------------- formats

#[derive(Debug, PartialEq)]
pub struct Work {
    pub size: (u32, u32),
    pub delay_ms: u16,
    /// RGB, three bytes per pixel
    pub frames: Vec<Vec<u8>>,
}

impl Work {
    /// `max_frames` limits what is decoded; the second value is how many the file announces.
    pub fn decode(b: &[u8], max_frames: usize) -> Option<(Work, usize)> {
        if let &[0x11, rows, columns, ref rest @ ..] = b {
            // a single picture: its length is not enciphered
            let side = columns as usize * 16;
            if rows != columns || !matches!(side, 64 | 128) {
                return None;
            }
            let (len, rest) = rest.split_first_chunk::<4>()?;
            let frame = lzo_frame(decipher(rest).get(..u32::from_be_bytes(*len) as usize)?, side)?;
            return Some((Work { size: (side as u32, side as u32), delay_ms: 100, frames: vec![frame] }, 1));
        }
        let &[format, count, d1, d0, rows, columns, ref rest @ ..] = b else { return None };
        let (w, h) = (columns as usize * 16, rows as usize * 16);
        if !matches!((w, h), (64, 64) | (128, 128) | (256, 256) | (160, 128)) || count == 0 || (w != h && format != 0x23) {
            return None;
        }
        let frames = match format {
            0x1a if w < 256 => palette_frames(rest, w, count as usize, max_frames),
            0x12 => lzo_frames(rest, w, max_frames.min(count as usize)),
            0x1f | 0x29 => jpeg_frames(rest, w, max_frames.min(count as usize)),
            0x23 if w != h => screen_frames(rest, w, h, max_frames.min(count as usize)),
            0x2a => {
                let start = rest.windows(4).take(64).position(|m| m == [0x28, 0xb5, 0x2f, 0xfd])?;
                let want = w * h * 3 * max_frames.min(count as usize);
                let mut raw = Vec::new();
                use std::io::Read;
                zstd::stream::read::Decoder::new(&rest[start..]).ok()?.take(want as u64).read_to_end(&mut raw).ok()?;
                raw.chunks_exact(w * h * 3).map(<[u8]>::to_vec).collect()
            }
            _ => return None,
        };
        (!frames.is_empty()).then_some((Work { size: (w as u32, h as u32), delay_ms: u16::from_be_bytes([d1, d0]).max(20), frames }, count as usize))
    }

    /// A picture of the store: a work, or a common image.
    pub fn preview(b: &[u8]) -> Option<(Frame, usize)> {
        if let Some((w, n)) = Work::decode(b, 1) {
            return Some((w.thumb()?, n));
        }
        // some formats are a common image after a short head
        let starts = |b: &[u8]| [&b"GIF8"[..], b"RIFF", b"\x89PNG", b"\xff\xd8\xff"].iter().any(|m| b.starts_with(m));
        let at = (0..b.len().min(256)).find(|at| starts(&b[*at..]))?;
        let img = image::load_from_memory(&b[at..]).ok()?.to_rgba8();
        let (w, h) = img.dimensions();
        Some((media::render(&img, media::default_crop(w, h), Fit::Fit, media::auto_pixel_art(w, h)), 1))
    }

    /// The first picture whole on the speaker's screen; the Community page enlarges it to the chosen fit.
    pub fn thumb(&self) -> Option<Frame> {
        let (w, h) = self.size;
        let rgba = self.frames.first()?.chunks_exact(3).flat_map(|p| [p[0], p[1], p[2], 255]).collect();
        Some(media::render(&RgbaImage::from_raw(w, h, rgba)?, media::default_crop(w, h), Fit::Fit, media::auto_pixel_art(w, h)))
    }

    /// PNG, animated when there are several pictures.
    pub fn png(&self) -> Result<Vec<u8>, png::EncodingError> {
        let mut out = Vec::new();
        let mut e = png::Encoder::new(&mut out, self.size.0, self.size.1);
        e.set_color(png::ColorType::Rgb);
        e.set_depth(png::BitDepth::Eight);
        if self.frames.len() > 1 {
            e.set_animated(self.frames.len() as u32, 0)?;
            e.set_frame_delay(self.delay_ms, 1000)?;
        }
        let mut w = e.write_header()?;
        for f in &self.frames {
            w.write_image_data(f)?;
        }
        w.finish()?;
        Ok(out)
    }
}

/// Each picture is a JPEG file after its length.
fn jpeg_frames(mut b: &[u8], side: usize, max: usize) -> Vec<Vec<u8>> {
    let mut frames = Vec::new();
    while frames.len() < max {
        let Some((len, rest)) = b.split_first_chunk::<4>() else { break };
        let len = u32::from_be_bytes(*len) as usize;
        let Some(file) = rest.get(..len) else { break };
        let mut r = image::ImageReader::with_format(std::io::Cursor::new(file), image::ImageFormat::Jpeg);
        let mut limits = image::Limits::default();
        (limits.max_image_width, limits.max_image_height) = (Some(side as u32), Some(side as u32));
        r.limits(limits);
        match r.decode() {
            Ok(i) if (i.width(), i.height()) == (side as u32, side as u32) => frames.push(i.into_rgb8().into_raw()),
            _ => break,
        }
        b = &rest[len..];
    }
    frames
}

/// Pictures of format 0x1a: 4 bytes, then `AA`, length LE16 from it, 2 bytes, kind, colours LE16,
/// the colours and the points. A damaged one stands as the picture before it.
fn palette_frames(mut b: &[u8], side: usize, count: usize, max: usize) -> Vec<Vec<u8>> {
    let mut frames: Vec<Vec<u8>> = Vec::new();
    let mut palette: Vec<[u8; 3]> = Vec::new();
    while frames.len() < count.min(max) {
        let Some(f) = b.get(4..).filter(|f| f.len() >= 8 && f[0] == 0xaa) else { break };
        let len = u16::from_le_bytes([f[1], f[2]]) as usize;
        // a raw picture of 128 pixels is longer than the field can tell
        let len = if f[5] & 0x7f == 0x11 { 8 + side * side * 3 } else { len };
        let Some(f) = f.get(..len).filter(|f| f.len() >= 8) else { break };
        b = &b[4 + len..];
        match palette_frame(f, side, &mut palette).or_else(|| frames.last().cloned()) {
            Some(p) => frames.push(p),
            None => break,
        }
    }
    frames
}

fn palette_frame(f: &[u8], side: usize, palette: &mut Vec<[u8; 3]>) -> Option<Vec<u8>> {
    let kind = f[5] & 0x7f;
    let mut colours = u16::from_le_bytes([f[6], f[7]]) as usize;
    if kind == 0x11 {
        palette.clear();
        return f.get(8..8 + side * side * 3).map(<[u8]>::to_vec);
    }
    if kind == 0x0c && colours == 0 {
        colours = 256;
    }
    let points = f.get(8 + colours * 3..)?;
    if kind != 0x13 {
        palette.clear(); // 0x13 adds to the colours of the picture before
    }
    palette.extend(f[8..8 + colours * 3].chunks_exact(3).map(|c| [c[0], c[1], c[2]]));
    if palette.is_empty() || palette.len() > u16::MAX as usize {
        return None;
    }
    let all: Vec<u16> = (0..palette.len() as u16).collect();
    let mut p = Points { b: points, at: 0, side, palette, out: vec![0; side * side * 3] };
    match kind {
        0x0c => {
            let bits = bits_for(all.len());
            // in blocks of 16 pixels, each of them line by line
            for (n, (x, y)) in quarters(side / 16).enumerate() {
                for (i, (col, row)) in quarters(16).enumerate() {
                    let v = p.bits((n * 256 + i) * bits, bits);
                    p.dot(x * 16 + col, y * 16 + row, &all, v);
                }
            }
        }
        0x14 => {
            let bits = bits_for(all.len());
            for (i, (x, y)) in quarters(side).enumerate() {
                let v = p.bits(i * bits, bits);
                p.dot(x, y, &all, v);
            }
        }
        0x13 | 0x15 => {
            for (x, y) in quarters(side / 64) {
                p.block(64, x * 64, y * 64, &all)?;
            }
        }
        _ => return None,
    }
    Some(p.out)
}

/// The older pictures are enciphered with a key that every device has.
fn decipher(b: &[u8]) -> Vec<u8> {
    use aws_lc_rs::cipher::{AES_128, DecryptingKey, DecryptionContext, UnboundCipherKey};
    use aws_lc_rs::iv::FixedLength;
    let mut plain = b[..b.len() / 16 * 16].to_vec();
    let context = DecryptionContext::Iv128(FixedLength::from(b"1234567890123456"));
    let key = UnboundCipherKey::new(&AES_128, b"78hrey23y28ogs89").and_then(DecryptingKey::cbc);
    match key.and_then(|k| k.decrypt(&mut plain, context).map(|_| ())) {
        Ok(()) => plain,
        Err(_) => Vec::new(),
    }
}

/// Pictures of format 0x12: each is its length BE32 and LZO data.
fn lzo_frames(b: &[u8], side: usize, max: usize) -> Vec<Vec<u8>> {
    let plain = decipher(b);
    let (mut b, mut frames) = (&plain[..], Vec::new());
    while let (true, Some((len, rest))) = (frames.len() < max, b.split_first_chunk::<4>()) {
        let len = u32::from_be_bytes(*len) as usize;
        let Some(frame) = rest.get(..len).and_then(|f| lzo_frame(f, side)) else { break };
        frames.push(frame);
        b = &rest[len..];
    }
    frames
}

/// Pictures of format 0x23, as large as the speaker's screen: 0 for LZO data or 1 for a JPEG, its
/// length BE32 and itself.
fn screen_frames(mut b: &[u8], w: usize, h: usize, max: usize) -> Vec<Vec<u8>> {
    let mut frames = Vec::new();
    while let (true, Some((&[jpeg, l3, l2, l1, l0], rest))) = (frames.len() < max, b.split_first_chunk::<5>()) {
        let len = u32::from_be_bytes([l3, l2, l1, l0]) as usize;
        let Some(data) = rest.get(..len) else { break };
        let frame = match jpeg {
            0 => lzo(data, w * h * 3),
            _ => image::load_from_memory_with_format(data, image::ImageFormat::Jpeg)
                .ok()
                .filter(|i| (i.width(), i.height()) == (w as u32, h as u32))
                .map(|i| i.into_rgb8().into_raw()),
        };
        let Some(frame) = frame else { break };
        frames.push(frame);
        b = &rest[len..];
    }
    frames
}

/// Points in blocks of 16, each of them line by line.
fn lzo_frame(b: &[u8], side: usize) -> Option<Vec<u8>> {
    let points = lzo(b, side * side * 3)?;
    let mut out = vec![0; points.len()];
    let place = quarters(side / 16).flat_map(|(x, y)| quarters(16).map(move |(col, row)| (y * 16 + row) * side + x * 16 + col));
    for (p, to) in points.chunks_exact(3).zip(place) {
        out[to * 3..to * 3 + 3].copy_from_slice(p);
    }
    Some(out)
}

/// LZO1X data that unpacks to exactly `size` bytes.
fn lzo(b: &[u8], size: usize) -> Option<Vec<u8>> {
    let mut out: Vec<u8> = Vec::with_capacity(size);
    let mut at = 0;
    let mut byte = || {
        at += 1;
        b.get(at - 1).map(|v| *v as usize)
    };
    // a length that does not fit in its bits goes on in the next bytes
    fn long(byte: &mut impl FnMut() -> Option<usize>, short: usize, base: usize) -> Option<usize> {
        if short > 0 {
            return Some(short);
        }
        let mut n = base;
        loop {
            match byte()? {
                0 => n += 255,
                v => return Some(n + v),
            }
        }
    }
    // how many bytes were copied as they are before this step: 0..=3, or 4 for a long run
    let mut before = 0;
    let mut op = byte()?;
    if op > 17 {
        let n = op - 17;
        for _ in 0..n {
            out.push(byte()? as u8);
        }
        before = n.min(4);
        op = byte()?;
    }
    loop {
        let (back, n, tail) = match op {
            0..16 if before == 0 => {
                for _ in 0..long(&mut byte, op, 15)? + 3 {
                    out.push(byte()? as u8);
                }
                if out.len() > size {
                    return None;
                }
                before = 4;
                op = byte()?;
                continue;
            }
            0..16 if before == 4 => (2049 + (op >> 2) + (byte()? << 2), 3, op),
            0..16 => (1 + (op >> 2) + (byte()? << 2), 2, op),
            16..32 => {
                let n = long(&mut byte, op & 7, 7)? + 2;
                let (low, high) = (byte()?, byte()?);
                let back = ((op & 8) << 11) + (high << 6) + (low >> 2);
                if back == 0 {
                    return (out.len() == size).then_some(out); // the mark of the end
                }
                (back + 16384, n, low)
            }
            32..64 => {
                let n = long(&mut byte, op & 31, 31)? + 2;
                let (low, high) = (byte()?, byte()?);
                (1 + (high << 6) + (low >> 2), n, low)
            }
            64..128 => (1 + ((op >> 2) & 7) + (byte()? << 3), 3 + ((op >> 5) & 1), op),
            _ => (1 + ((op >> 2) & 7) + (byte()? << 3), 5 + ((op >> 5) & 3), op),
        };
        let from = out.len().checked_sub(back)?;
        if out.len() + n > size {
            return None;
        }
        for i in from..from + n {
            out.push(out[i]);
        }
        before = tail & 3;
        for _ in 0..before {
            out.push(byte()? as u8);
        }
        op = byte()?;
    }
}

fn quarters(n: usize) -> impl Iterator<Item = (usize, usize)> {
    (0..n * n).map(move |i| (i % n, i / n))
}

fn bits_for(colours: usize) -> usize {
    colours.max(1).next_power_of_two().trailing_zeros() as usize
}

/// The points of a picture: a tree of blocks from 64 down to 8 pixels, each of which may narrow
/// the colours of the one around it.
struct Points<'a> {
    b: &'a [u8],
    at: usize,
    side: usize,
    palette: &'a [[u8; 3]],
    out: Vec<u8>,
}

impl Points<'_> {
    fn byte(&mut self) -> Option<u8> {
        self.at += 1;
        self.b.get(self.at - 1).copied()
    }

    /// `n` bits from bit `from` after the current place, the lowest first.
    fn bits(&self, from: usize, n: usize) -> usize {
        (0..n).fold(0, |v, i| {
            let bit = from + i;
            v | (self.b.get(self.at + bit / 8).map_or(0, |b| (b >> (bit % 8) & 1) as usize) << i)
        })
    }

    fn dot(&mut self, x: usize, y: usize, colours: &[u16], v: usize) {
        let c = colours.get(v).and_then(|c| self.palette.get(*c as usize)).unwrap_or(&self.palette[0]);
        let i = (y * self.side + x) * 3;
        self.out[i..i + 3].copy_from_slice(c);
    }

    /// The colours chosen by a mask of `n` bits.
    fn choose(&mut self, n: usize, from: &[u16]) -> Option<Vec<u16>> {
        let mask = self.b.get(self.at..self.at + n.div_ceil(8))?;
        let mut chosen: Vec<u16> = (0..n.min(from.len())).filter(|i| mask[i / 8] >> (i % 8) & 1 == 1).map(|i| from[i]).collect();
        self.at += mask.len();
        if chosen.is_empty() {
            chosen.push(0);
        }
        Some(chosen)
    }

    fn block(&mut self, size: usize, x: usize, y: usize, colours: &[u16]) -> Option<()> {
        let control = self.byte()?;
        let mut narrowed = None;
        let mut split = false;
        if size == 8 {
            if control & 0x80 != 0 {
                narrowed = Some(self.choose((control & 0x7f) as usize, colours)?);
            }
        } else if control != 0 {
            let n = match self.byte()? {
                0 => 256,
                n => n as usize,
            };
            narrowed = Some(self.choose(n, colours)?);
            split = control != 2;
        }
        let colours = narrowed.as_deref().unwrap_or(colours);
        if split {
            for (i, j) in quarters(2) {
                self.block(size / 2, x + i * size / 2, y + j * size / 2, colours)?;
            }
            return Some(());
        }
        // in tiles of 8 pixels
        let bits = bits_for(colours.len());
        let mut n = 0;
        for (i, j) in quarters(size / 8) {
            for (col, row) in quarters(8) {
                let v = self.bits(n * bits, bits);
                self.dot(x + i * 8 + col, y + j * 8 + row, colours, v);
                n += 1;
            }
        }
        self.at += (n * bits).div_ceil(8);
        Some(())
    }
}

/// How the gallery names of a work end.
pub fn file_end(id: i64) -> String {
    format!(" ({id}).png")
}

/// Whether a name of the gallery is one of those.
pub fn is_file(name: &str) -> bool {
    let id = name.strip_suffix(").png").and_then(|n| n.rsplit_once(" (")).map_or("", |n| n.1);
    !id.is_empty() && id.bytes().all(|c| c.is_ascii_digit())
}

/// What can be in a file name.
pub fn clean(s: &str) -> String {
    s.chars().filter(|c| !c.is_control() && !"<>:\"/\\|?*".contains(*c)).take(40).collect::<String>().trim().to_string()
}

/// A name for the gallery that tells the author, as a file name.
pub fn file_name(a: &Art) -> String {
    let (name, author) = (clean(&a.name), clean(&a.author));
    format!("{} - {author}{}", if name.is_empty() { "Divoom" } else { &name }, file_end(a.id))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn files_of_the_community_are_known() {
        let a = Art { id: 42, file: String::new(), name: "x".into(), author: "me (7)".into(), likes: 0, thumb: None };
        assert!(is_file(&file_name(&a)) && file_name(&a).ends_with(&file_end(42)));
        assert!(["a.png", "a ().png", "a (x1).png", "a (1).gif", "a (1)"].iter().all(|n| !is_file(n)));
    }

    #[test]
    fn reads_a_tree_of_blocks() {
        // four colours; the left upper 32 pixels are split down to 8, the rest are plain
        let mut points = vec![1, 4, 0b1111]; // 64: split, all four colours
        points.extend([1, 4, 0b0110]); // 32: split, colours 1 and 2
        points.extend([1, 2, 0b11]); // 16: split
        points.push(0x82); // 8: narrowed to its second colour, no points needed
        points.push(0b10);
        for _ in 0..3 {
            points.push(0); // 8: one bit per point
            points.extend([0xff; 8]);
        }
        for _ in 0..3 {
            points.extend([2, 2, 0b01]); // 16: only the first
        }
        for _ in 0..3 {
            points.extend([2, 4, 0b1000]); // 32: only colour 3
        }
        let mut f = vec![0xaa, 0, 0, 0xf4, 1, 0x15, 4, 0];
        f.extend([10, 10, 10, 20, 20, 20, 30, 30, 30, 40, 40, 40]);
        f.extend(&points);
        let len = (f.len() as u16).to_le_bytes();
        f[1..3].copy_from_slice(&len);
        let mut file = vec![0x1a, 2, 0, 100, 4, 4];
        for _ in 0..2 {
            file.extend([0; 4]);
            file.extend(&f);
        }
        let (w, count) = Work::decode(&file, 99).unwrap();
        assert_eq!((w.size, w.delay_ms, w.frames.len(), count), ((64, 64), 100, 2, 2));
        let at = |x: usize, y: usize| w.frames[1][(y * 64 + x) * 3];
        assert_eq!([at(0, 0), at(15, 0), at(0, 15), at(16, 0), at(31, 31), at(32, 0), at(63, 63)], [30, 30, 30, 20, 20, 40, 40]);
        // damaged files end early or give nothing, without a panic
        for n in 0..file.len() {
            let _ = Work::decode(&file[..n], 99);
        }
        let png = w.png().unwrap();
        let a = media::load_bytes(&png, std::path::Path::new("a.png"), 99).unwrap();
        assert_eq!((a.frames.len(), a.average_delay()), (2, 100));
        assert_eq!(a.frames[1].get_pixel(63, 63).0, [40, 40, 40, 255]);
    }

    #[test]
    fn lzo_data() {
        // "abc", then 9 bytes from 3 back, the end
        let b = [20, b'a', b'b', b'c', 0x20 | 7, 2 << 2, 0, 0x11, 0, 0];
        assert_eq!(lzo(&b, 12).unwrap(), b"abcabcabcabc");
        assert!(lzo(&b, 11).is_none() && lzo(&b, 13).is_none());
        for n in 0..b.len() {
            assert!(lzo(&b[..n], 12).is_none());
        }
        assert!(lzo(&[18, b'a', 0x27, 0xff, 0xff, 0x11, 0, 0], 10).is_none(), "from before the start");
    }

    /// `THUMBS=<folder>`: files of the service, written as PNG next to them.
    #[test]
    #[ignore]
    fn real_files() {
        for f in std::fs::read_dir(std::env::var("THUMBS").unwrap()).unwrap().map(|f| f.unwrap().path()) {
            if f.extension().is_some_and(|e| e == "bin") {
                let b = std::fs::read(&f).unwrap();
                let w = Work::decode(&b, 99);
                println!("{f:?} {:?}", w.as_ref().map(|(w, n)| (w.size, w.frames.len(), *n)));
                if let Some((w, _)) = w {
                    std::fs::write(f.with_extension("png"), w.png().unwrap()).unwrap();
                }
                for n in (0..b.len()).step_by(b.len() / 50 + 1) {
                    let _ = Work::decode(&b[..n], 2);
                }
            }
        }
    }

    #[test]
    fn flat_pictures_come_in_blocks_of_16() {
        let mut f = vec![0xaa, 14 + (512 % 256) as u8, 2, 0xf4, 1, 0x0c, 2, 0, 1, 1, 1, 2, 2, 2];
        let mut points = [0u8; 512];
        points[32] = 1; // the first point of the second block
        points[2] = 1; // the second line of the first
        f.extend(points);
        let mut file = vec![0x1a, 1, 0, 100, 4, 4, 0, 0, 2, 14];
        file.extend(f);
        let (w, _) = Work::decode(&file, 9).unwrap();
        let set: Vec<usize> = (0..4096).filter(|i| w.frames[0][i * 3] == 2).collect();
        assert_eq!(set, [16, 64]);
    }

    #[test]
    fn pages_do_not_repeat_works() {
        let art = |id| Art { id, file: "x".into(), name: String::new(), author: String::new(), likes: 0, thumb: None };
        let mut v = View::new(Query::default(), Fit::Crop);
        assert_eq!((v.next(), v.next()), (Some(0), None));
        assert_eq!(v.add(Ok(Page { items: vec![art(1), art(2)], more: true })).len(), 2);
        assert_eq!((v.next(), v.items.len()), (None, 0), "the page is not over");
        v.downloaded(2, Some((Frame::black(), 1)));
        assert_eq!((v.next(), v.items.len()), (None, 1));
        v.downloaded(1, None); // cannot be read
        assert_eq!((v.next(), v.items.len()), (Some(PAGE), 1));
        assert!(v.add(Err("x".into())).is_empty());
        assert_eq!(v.next(), Some(PAGE)); // asked again after an error
        assert_eq!(v.add(Ok(Page { items: vec![art(1), art(2), art(3)], more: true })).len(), 1);
        v.downloaded(3, Some((Frame::black(), 1)));
        assert_eq!(v.next(), Some(2 * PAGE));
        assert!(v.add(Ok(Page { items: vec![], more: false })).is_empty());
        assert_eq!((v.loading, v.next()), (false, None));
    }

    #[test]
    fn addresses_are_checked() {
        let art = |f: &str| parse_art(&json!({"GalleryId": 1, "FileId": f, "FileName": " a\n b ", "UserName": "c"}));
        assert_eq!(art("group1/M00/x_-1.bin").map(|a| file_name(&a)), Some("a b - c (1).png".into()));
        assert!(art("../x").is_none() && art("a?b").is_none() && art("").is_none());
    }

    /// Real files: `MINITOO_WORKS=<folder> cargo test real_works -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn real_works() {
        let dir = std::path::PathBuf::from(std::env::var("MINITOO_WORKS").unwrap());
        for e in std::fs::read_dir(&dir).unwrap().flatten().filter(|e| e.path().extension().is_some_and(|x| x == "bin")) {
            let b = std::fs::read(e.path()).unwrap();
            let t = std::time::Instant::now();
            let r = Work::decode(&b, 999);
            println!("{:?} {:02x} {:?} {:?}", e.file_name(), b[0], r.as_ref().map(|(w, n)| (w.size, w.frames.len(), *n, w.delay_ms)), t.elapsed());
            if let Some((w, _)) = r {
                w.thumb().unwrap().to_image().save(e.path().with_extension("png")).unwrap();
            }
        }
    }
}
