//! Which program the user is working in, and which ones have a window (KDE). Wayland tells no
//! program about the windows of others, so a small script inside KWin does; it sends the process,
//! the class and whether a window is minimized, never a title. Programs are named by their file in
//! lower case, those of Wine without `.exe`.

use parking_lot::Mutex;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

const PLUGIN: &str = "minitoo-studio-windows";
const PATH: &str = "/windows";
const KWIN: &str = "org.kde.KWin";
const SCRIPT: &str = include_str!("windows.js");

#[derive(Default)]
struct Windows {
    front: Option<String>,
    /// (program, minimized)
    list: Vec<(String, bool)>,
}

static WINDOWS: Mutex<Windows> = Mutex::new(Windows { front: None, list: Vec::new() });
static STARTED: AtomicBool = AtomicBool::new(false);

/// What the script sends: `[pid, class, minimized]` of each window, and of the one in front.
#[derive(serde::Deserialize)]
struct Told {
    front: Option<(i64, String, bool)>,
    list: Vec<(i64, String, bool)>,
}

struct Listener;

#[zbus::interface(name = "io.github.minitoo.Windows")]
impl Listener {
    fn update(&self, json: &str) {
        match serde_json::from_str::<Told>(json) {
            Ok(t) => {
                let named = |(pid, class, minimized): (i64, String, bool)| Some((window_program(pid, &class)?, minimized));
                let new = Windows { front: t.front.and_then(named).map(|(p, _)| p), list: t.list.into_iter().filter_map(named).collect() };
                *WINDOWS.lock() = new;
            }
            Err(e) => log::debug!("windows: {e}"),
        }
    }
}

/// The script is only there once somebody asks: no rules, no script.
fn start() {
    let Ok(rt) = tokio::runtime::Handle::try_current() else { return };
    if !STARTED.swap(true, Ordering::Relaxed) {
        rt.spawn(async {
            if let Err(e) = watch().await {
                log::warn!("{}", tr!("platform.windows.unavailable", error = e));
            }
        });
    }
}

async fn watch() -> zbus::Result<()> {
    use futures_util::StreamExt;
    let conn = zbus::Connection::session().await?;
    conn.object_server().at(PATH, Listener).await?;
    let me = conn.unique_name().map(|n| n.to_string()).unwrap_or_default();
    let dbus = zbus::fdo::DBusProxy::new(&conn).await?;
    let mut owners = dbus.receive_name_owner_changed_with_args(&[(0, KWIN)]).await?;
    load(&conn, &me).await?;
    // KWin forgets the script when it restarts
    while let Some(change) = owners.next().await {
        *WINDOWS.lock() = Windows::default();
        if change.args().is_ok_and(|a| a.new_owner().is_some()) {
            tokio::time::sleep(Duration::from_secs(2)).await;
            if let Err(e) = load(&conn, &me).await {
                log::warn!("{}", tr!("platform.windows.unavailable", error = e));
            }
        }
    }
    Ok(())
}

async fn scripting(conn: &zbus::Connection, method: &str, body: &(impl serde::Serialize + zbus::zvariant::DynamicType)) -> zbus::Result<zbus::Message> {
    conn.call_method(Some(KWIN), "/Scripting", Some("org.kde.kwin.Scripting"), method, body).await
}

async fn load(conn: &zbus::Connection, me: &str) -> zbus::Result<()> {
    let dir = dirs::runtime_dir().unwrap_or_else(std::env::temp_dir);
    let file = dir.join(format!("{PLUGIN}.js"));
    std::fs::write(&file, SCRIPT.replace("@SERVICE@", me)).map_err(|e| zbus::Error::Failure(e.to_string()))?;
    scripting(conn, "unloadScript", &(PLUGIN,)).await?; // of a run that crashed
    scripting(conn, "loadScript", &(&*file.to_string_lossy(), PLUGIN)).await?;
    scripting(conn, "start", &()).await.map(drop)
}

/// Takes the script out of KWin; the app is closing.
pub async fn stop() {
    if !STARTED.load(Ordering::Relaxed) {
        return;
    }
    let unload = async {
        let conn = zbus::Connection::session().await?;
        scripting(&conn, "unloadScript", &(PLUGIN,)).await
    };
    if !matches!(tokio::time::timeout(Duration::from_secs(1), unload).await, Ok(Ok(_))) {
        log::debug!("the window script stays in KWin");
    }
}

/// `None` while nothing is in front, for example during a switch.
pub fn current() -> Option<String> {
    start();
    WINDOWS.lock().front.clone()
}

pub fn with_windows() -> Vec<String> {
    start();
    let mut list: Vec<String> = WINDOWS.lock().list.iter().map(|(p, _)| p.clone()).collect();
    list.sort();
    list.dedup();
    list
}

/// Whether a window of the program is not minimized.
pub fn has_open_window(name: &str) -> bool {
    WINDOWS.lock().list.iter().any(|(p, minimized)| p == name && !minimized)
}

pub fn is_running(name: &str) -> bool {
    // a window whose process we cannot read goes by its class
    if WINDOWS.lock().list.iter().any(|(p, _)| p == name) {
        return true;
    }
    let Ok(all) = std::fs::read_dir("/proc") else { return true }; // cannot tell: change nothing
    all.flatten().filter_map(|e| e.file_name().to_str()?.parse().ok()).any(|pid| program_of(pid).as_deref() == Some(name))
}

/// Programs playing something: those with an open sound stream, except the ones that tell
/// they are paused. Blocking calls, on a thread of the runtime.
pub fn playing() -> Vec<String> {
    let (on, paused) = tokio::runtime::Handle::current().block_on(players());
    let sounding = super::audio::sounding().into_iter().filter_map(|(pid, binary)| pid.and_then(program_of).or_else(|| short_name(&binary)));
    let mut list: Vec<String> = sounding.filter(|p| !paused.contains(p)).chain(on).collect();
    list.sort();
    list.dedup();
    list
}

/// Programs that say they are playing and those that say they are paused.
async fn players() -> (Vec<String>, Vec<String>) {
    use crate::live::nowplaying::mpris;
    let (mut playing, mut paused) = (Vec::new(), Vec::new());
    let Ok(conn) = mpris::session().await else { return (playing, paused) };
    let Ok(dbus) = zbus::fdo::DBusProxy::new(&conn).await else { return (playing, paused) };
    for (service, info) in mpris::players(&conn).await.unwrap_or_default() {
        let Some(info) = info else { continue };
        let Ok(name) = zbus::names::BusName::try_from(service.as_str()) else { continue };
        let Some(program) = dbus.get_connection_unix_process_id(name).await.ok().and_then(program_of) else { continue };
        match info.status.as_str() {
            "Playing" => playing.push(program),
            "Paused" => paused.push(program),
            _ => {}
        }
    }
    (playing, paused)
}

/// The program of a window: by its process, or by its class (`org.kde.dolphin` → `dolphin`).
fn window_program(pid: i64, class: &str) -> Option<String> {
    let by_class = || class.rsplit('.').next().and_then(short_name);
    u32::try_from(pid).ok().filter(|p| *p > 0).and_then(program_of).or_else(by_class)
}

fn program_of(pid: u32) -> Option<String> {
    let exe = std::fs::read_link(format!("/proc/{pid}/exe")).ok()?;
    let exe = exe.to_string_lossy();
    let args = || {
        let line = std::fs::read(format!("/proc/{pid}/cmdline")).unwrap_or_default();
        line.split(|b| *b == 0).map(|a| String::from_utf8_lossy(a).into_owned()).collect::<Vec<_>>()
    };
    program_from(exe.strip_suffix(" (deleted)").unwrap_or(&exe), args)
}

/// Wine and interpreters run the program somebody would name: `wine64-preloader Z:\g\Game.exe`
/// is `game`, `python3 /usr/bin/lutris` is `lutris`.
fn program_from(exe: &str, args: impl Fn() -> Vec<String>) -> Option<String> {
    let name = short_name(exe)?;
    if name.starts_with("wine") {
        let windows = |a: &String| a.to_lowercase().ends_with(".exe");
        return args().iter().find(|a| windows(a)).and_then(|a| short_name(a)).or(Some(name));
    }
    let interpreter = ["python", "perl", "ruby", "node", "electron", "java", "gjs", "bash"].iter().any(|i| {
        name.strip_prefix(i).is_some_and(|v| v.chars().all(|c| c.is_ascii_digit() || c == '.'))
    });
    if interpreter {
        // the first path among the arguments; the rest of an electron line are its own switches
        let script = args().into_iter().skip(1).find(|a| !a.starts_with('-') && a.contains('/'));
        if let Some(s) = script {
            let path = Path::new(&s);
            let stem = path.file_stem().map(|s| s.to_string_lossy().to_lowercase()).unwrap_or_default();
            // `/usr/lib/discord/app.asar`, `/opt/tool/__main__.py`
            let folder = || path.parent()?.file_name()?.to_str().filter(|f| *f != "resources").map(str::to_lowercase);
            return if matches!(stem.as_str(), "app" | "main" | "index" | "__main__" | "") { folder().or(Some(name)) } else { Some(stem) };
        }
    }
    Some(name)
}

/// `/usr/lib/firefox/firefox` → `firefox`, `C:\Games\Game.exe` → `game`.
fn short_name(path: &str) -> Option<String> {
    let name = path.rsplit(['/', '\\']).next()?.to_lowercase();
    let name = name.strip_suffix(".exe").unwrap_or(&name);
    (!name.is_empty()).then(|| name.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_programs() {
        let name = |exe: &str, line: &str| program_from(exe, || line.split(' ').map(String::from).collect()).unwrap();
        assert_eq!(name("/usr/lib/firefox/firefox", ""), "firefox");
        assert_eq!(name("/opt/Discord/Discord", ""), "discord");
        assert_eq!(name("/usr/bin/wine64-preloader", r"S:\common\Game\Game.exe -windowed"), "game");
        assert_eq!(name("/usr/bin/wineserver", "wineserver"), "wineserver");
        assert_eq!(name("/usr/bin/python3.14", "/usr/bin/python3 /usr/bin/lutris"), "lutris");
        assert_eq!(name("/usr/bin/python3.14", "python3 -m http.server"), "python3.14");
        assert_eq!(name("/usr/lib/electron39/electron", "electron --no-sandbox /usr/lib/discord/app.asar"), "discord");
        assert_eq!(window_program(0, "org.kde.dolphin").as_deref(), Some("dolphin"));
        assert_eq!(window_program(0, ""), None);
    }

    #[test]
    fn sees_its_own_process() {
        let own = std::env::current_exe().unwrap().file_name().unwrap().to_string_lossy().to_lowercase();
        assert!(is_running(&own));
        assert!(!is_running("no such program 7f3a"));
    }

    #[test]
    fn takes_what_the_script_sends() {
        let t: Told = serde_json::from_str(r#"{"front":[12,"a.b",false],"list":[[12,"a.b",false],[13,"c",true]]}"#).unwrap();
        assert_eq!((t.front.unwrap().0, t.list[1].2), (12, true));
        assert!(serde_json::from_str::<Told>(r#"{"front":null,"list":[]}"#).unwrap().front.is_none());
    }
}
