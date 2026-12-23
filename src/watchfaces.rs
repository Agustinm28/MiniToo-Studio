//! Clock faces of Divoom's store. The store is open only to an account and to a speaker known to
//! the service; the speaker tells its own number. A face is a list of pictures and the places
//! where the speaker draws the time by itself: [`crate::worker`] writes it to its memory, as
//! the official app does.

use crate::community::{self, Art, PAGE, Page, download, plain_file};
use crate::protocol::ClockFiles;
use serde_json::{Value, json};

/// The number and the password of the speaker in the service.
pub type Speaker = (u32, u32);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Account {
    pub user: i64,
    pub token: i64,
}

/// A password on its way from the page: never in a log.
#[derive(Clone)]
pub struct Secret(pub String);

impl std::fmt::Debug for Secret {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.write_str("***")
    }
}

#[derive(Clone, Debug, Default)]
pub struct View {
    pub signed_in: bool,
    /// the speaker told its number
    pub speaker: bool,
    /// signing in or asking for the categories
    pub waiting: bool,
    pub classes: Vec<Class>,
    /// the faces of a category; its number is `query.category`, `busy` the one being written
    pub store: community::View,
    pub shown: Option<i64>,
    pub favorites: Vec<i64>,
    /// the city whose weather we give the speaker
    pub city: Option<String>,
}

/// The category of the faces the user marked, kept on this computer.
pub const FAVORITES: u32 = u32::MAX;

pub fn read_favorites(s: &str) -> Vec<Art> {
    serde_json::from_str::<Vec<Value>>(s).unwrap_or_default().iter().filter_map(parse_face).collect()
}

pub fn write_favorites(list: &[Art]) -> String {
    json!(list.iter().map(|a| json!({"ClockId": a.id, "ClockName": a.name, "ImagePixelId": a.file})).collect::<Vec<_>>()).to_string()
}

#[derive(Clone, Debug, PartialEq)]
pub struct Class {
    pub id: i64,
    pub name: String,
    /// what the service adds to the name in brackets
    pub note: Option<String>,
}

impl Class {
    fn new(id: i64, name: &str) -> Class {
        let (name, note) = match name.split_once(['(', '（']) {
            Some((name, note)) => (name, Some(note.trim().trim_end_matches([')', '）']).trim().to_string())),
            None => (name, None),
        };
        // the ones the service has only in English
        let name = match name.trim().to_lowercase().as_str() {
            "nature&weather" => tr!("faces.class.weather").to_string(),
            "social" => tr!("faces.class.social").to_string(),
            "financial" => tr!("faces.class.finance").to_string(),
            _ => {
                let mut c = name.trim().chars();
                c.next().map_or_else(|| format!("#{id}"), |first| first.to_uppercase().chain(c).collect())
            }
        };
        let note = note.map(|n| if n.starts_with("Weather syncs via app") { tr!("faces.weather_note").to_string() } else { n });
        Class { id, name, note: note.filter(|n| !n.is_empty()) }
    }
}

pub enum Event {
    SignedIn(Result<Account, String>),
    Classes(Result<Vec<Class>, String>),
    Store(community::Event),
    Files(i64, Result<ClockFiles, String>),
    /// the service no longer takes the token
    Expired,
}

/// Why a request failed.
pub enum Refusal {
    Expired,
    Other(String),
}

impl From<Refusal> for String {
    fn from(r: Refusal) -> String {
        match r {
            Refusal::Expired => tr!("faces.expired").into(),
            Refusal::Other(e) => e,
        }
    }
}

async fn post(http: &reqwest::Client, command: &str, mut body: Value) -> Result<Value, Refusal> {
    let net = |e: reqwest::Error| Refusal::Other(e.without_url().to_string());
    body["Command"] = json!(command);
    if body.get("Language").is_none() {
        body["Language"] = json!(crate::i18n::current().code);
    }
    body["CountryISOCode"] = json!("US");
    let r = http.post(format!("{}{command}", community::API)).json(&body).send().await.map_err(net)?;
    let v: Value = r.error_for_status().map_err(net)?.json().await.map_err(net)?;
    match v.get("ReturnCode").and_then(Value::as_i64).unwrap_or(-1) {
        0 => Ok(v),
        11 => Err(Refusal::Expired),
        4 | 5 if command == "UserLogin" => Err(Refusal::Other(tr!("faces.wrong_password").into())),
        code => Err(Refusal::Other(format!("{} ({command}: {code})", tr!("community.refused")))),
    }
}

fn signed(a: Account, s: Speaker) -> Value {
    json!({"Token": a.token, "UserId": a.user, "DeviceId": s.0, "DevicePassword": s.1})
}

pub async fn sign_in(http: &reqwest::Client, email: &str, password: &Secret) -> Result<Account, String> {
    let body = json!({"Email": email, "Password": md5_hex(password.0.as_bytes())});
    let v = post(http, "UserLogin", body).await?;
    let number = |k: &str| v.get(k).and_then(Value::as_i64).filter(|n| *n != 0);
    number("UserId").zip(number("Token")).map(|(user, token)| Account { user, token }).ok_or_else(|| tr!("community.refused").into())
}

pub async fn classes(http: &reqwest::Client, a: Account, s: Speaker) -> Result<Vec<Class>, Refusal> {
    let mut list = class_names(http, a, s, &crate::i18n::current().code).await?;
    if list.iter().any(|c| c.1.is_empty()) {
        // the service has no word for some in every language
        let english = class_names(http, a, s, "en").await.unwrap_or_default();
        for c in list.iter_mut().filter(|c| c.1.is_empty()) {
            c.1 = english.iter().find(|e| e.0 == c.0).map(|e| e.1.clone()).unwrap_or_default();
        }
    }
    Ok(list.iter().map(|(id, name)| Class::new(*id, name)).collect())
}

async fn class_names(http: &reqwest::Client, a: Account, s: Speaker, language: &str) -> Result<Vec<(i64, String)>, Refusal> {
    let mut body = signed(a, s);
    body["Language"] = json!(language);
    (body["StartNum"], body["EndNum"]) = (json!(1), json!(PAGE));
    let v = post(http, "Channel/StoreClockGetClassify", body).await?;
    let list = v.get("ClassifyList").and_then(Value::as_array).map(Vec::as_slice).unwrap_or(&[]);
    Ok(list.iter().filter_map(|c| Some((c.get("ClassifyId")?.as_i64()?, c.get("ClassifyName").and_then(Value::as_str).unwrap_or("").trim().to_string()))).collect())
}

/// Faces `from..from + PAGE` of a category.
pub async fn list(http: &reqwest::Client, a: Account, s: Speaker, class: u32, from: usize) -> Result<Page, Refusal> {
    let mut body = signed(a, s);
    (body["StartNum"], body["EndNum"]) = (json!(from + 1), json!(from + PAGE));
    (body["ClassifyId"], body["Flag"]) = (json!(class), json!(0));
    let v = post(http, "Channel/StoreClockGetList", body).await?;
    let list = v.get("ClockList").and_then(Value::as_array).map(Vec::as_slice).unwrap_or(&[]);
    Ok(Page { items: list.iter().filter_map(parse_face).collect(), more: !list.is_empty() })
}

fn parse_face(o: &Value) -> Option<Art> {
    let text = |k: &str| o.get(k).and_then(Value::as_str).unwrap_or("").trim().to_string();
    Some(Art {
        id: o.get("ClockId")?.as_i64()?,
        file: [text("ImagePixelId"), text("ClockExPlainPicId")].into_iter().find(|f| plain_file(f)).unwrap_or_default(),
        name: text("ClockName"),
        author: String::new(),
        likes: 0,
        thumb: None,
    })
}

/// The files a face names: its background and the pictures of its places.
fn file_names(config: &Value) -> Vec<String> {
    let mut names: Vec<String> = config.get("DeviceImageUrl").and_then(Value::as_str).map(str::to_string).into_iter().collect();
    for list in ["ItemList", "ItemList2"] {
        let items = config.get(list).and_then(Value::as_array).map(Vec::as_slice).unwrap_or(&[]);
        names.extend(items.iter().filter_map(Value::as_str).flat_map(|i| i.split(',')).filter(|f| f.contains('/')).map(str::to_string));
    }
    names.retain(|n| plain_file(n) && n.len() <= u8::MAX as usize);
    names.sort();
    names.dedup();
    names
}

/// What the store sends to the speaker for a face, with all its files.
// ponytail: a face in a font the speaker lacks shows without those texts; answer `bd 55 2d` with
// the font file when one turns up
pub async fn fetch(http: &reqwest::Client, a: Account, s: Speaker, id: i64) -> Result<ClockFiles, Refusal> {
    let mut body = signed(a, s);
    body["ClockId"] = json!(id);
    let mut config = post(http, "Device/GetClockInfo", body).await?;
    config["Command"] = json!("Device/GetClockInfo");
    config["IsAppCommand"] = json!(1);
    let mut files = Vec::new();
    for name in file_names(&config) {
        let data = download(http, &name).await.map_err(Refusal::Other)?;
        files.push((name, data));
    }
    if files.is_empty() {
        return Err(Refusal::Other(tr!("faces.not_taken").into()));
    }
    Ok(ClockFiles { name: saved_name(id), config, files })
}

/// How the worker names a face; the names of our own clock are hexadecimal.
pub fn saved_name(id: i64) -> String {
    format!("face {id}")
}

/// The service wants this and nothing stronger; the connection is encrypted.
fn md5_hex(data: &[u8]) -> String {
    const TURNS: [[u32; 4]; 4] = [[7, 12, 17, 22], [5, 9, 14, 20], [4, 11, 16, 23], [6, 10, 15, 21]];
    let mut m = data.to_vec();
    m.push(0x80);
    m.resize((data.len() + 9).next_multiple_of(64) - 8, 0);
    m.extend_from_slice(&(data.len() as u64 * 8).to_le_bytes());
    let mut state = [0x67452301u32, 0xefcdab89, 0x98badcfe, 0x10325476];
    for block in m.chunks_exact(64) {
        let word = |i: usize| u32::from_le_bytes([block[i * 4], block[i * 4 + 1], block[i * 4 + 2], block[i * 4 + 3]]);
        let [mut a, mut b, mut c, mut d] = state;
        for i in 0..64 {
            let (f, g) = match i / 16 {
                0 => ((b & c) | (!b & d), i),
                1 => ((d & b) | (!d & c), (5 * i + 1) % 16),
                2 => (b ^ c ^ d, (3 * i + 5) % 16),
                _ => (c ^ (b | !d), (7 * i) % 16),
            };
            let k = (((i + 1) as f64).sin().abs() * 4294967296.0) as u32;
            let sum = a.wrapping_add(f).wrapping_add(k).wrapping_add(word(g));
            (a, d, c) = (d, c, b);
            b = b.wrapping_add(sum.rotate_left(TURNS[i / 16][i % 4]));
        }
        for (s, v) in state.iter_mut().zip([a, b, c, d]) {
            *s = s.wrapping_add(v);
        }
    }
    state.iter().flat_map(|v| v.to_le_bytes()).map(|b| format!("{b:02x}")).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn md5() {
        assert_eq!(md5_hex(b""), "d41d8cd98f00b204e9800998ecf8427e");
        assert_eq!(md5_hex(b"abc"), "900150983cd24fb0d6963f7d28e17f72");
        assert_eq!(md5_hex(b"12345678901234567890123456789012345678901234567890123456789012345678901234567890"), "57edf4a22be3c955ac49da2e2107b67a");
        // around the ends of a block
        assert_eq!(md5_hex(&[b'a'; 55]), "ef1772b6dff9a122358552954ad0df65");
        assert_eq!(md5_hex(&[b'a'; 56]), "3b0c8ac703f828b04c6c197006d17218");
        assert_eq!(md5_hex(&[b'a'; 64]), "014842d480b571495a4a0363793f7367");
    }

    #[test]
    fn names_of_categories() {
        let c = Class::new(7, "Nature&Weather（Weather syncs via app; connect weekly.）");
        assert_eq!((c.name.as_str(), c.note.as_deref()), (tr!("faces.class.weather"), Some(tr!("faces.weather_note"))));
        assert_eq!(Class::new(3, "herramienta"), Class { id: 3, name: "Herramienta".into(), note: None });
        assert_eq!(Class::new(4, "Plan (new)").note.as_deref(), Some("new"));
        assert_eq!(Class::new(5, "").name, "#5");
    }

    #[test]
    fn favorites_are_kept() {
        let a = Art { id: 7, file: "group1/M00/x".into(), name: "A \"b\", c".into(), author: String::new(), likes: 0, thumb: None };
        let b = read_favorites(&write_favorites(&[a]));
        assert_eq!((b.len(), b[0].id, b[0].name.as_str(), b[0].file.as_str()), (1, 7, "A \"b\", c", "group1/M00/x"));
        assert!(read_favorites("").is_empty());
    }

    #[test]
    fn files_of_a_face() {
        let config = json!({"DeviceImageUrl": "group1/M00/a-1", "ItemList2": [], "ItemList": [
            "2,36,36,47,59,4,1,2,FFFFFF,FF0000,4266536,group1/M00/b_2",
            "55,25,25,7,27,3,1,652,f6f96e,FF0000,0,",
            "2,36,36,47,59,4,1,2,FFFFFF,FF0000,4266536,group1/M00/b_2",
            "2,36,36,47,59,4,1,2,FFFFFF,FF0000,4266536,group1/../x",
        ]});
        assert_eq!(file_names(&config), ["group1/M00/a-1", "group1/M00/b_2"]);
        assert_eq!(format!("{:?}", Secret("x".into())), "***");
    }
}
