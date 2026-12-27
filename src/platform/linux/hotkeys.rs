//! KGlobalAccel, the global shortcuts of KDE. They are registered while the app runs and taken
//! out when it quits: the text in our settings is what counts.

use super::{MOD_ALT, MOD_CONTROL, MOD_SHIFT, MOD_WIN, parse};
use crate::api::HOTKEYS;
use futures_util::StreamExt;
use std::time::Duration;
use tokio::sync::oneshot;

const SERVICE: &str = "org.kde.kglobalaccel";
const PATH: &str = "/kglobalaccel";
const IFACE: &str = "org.kde.KGlobalAccel";
const COMPONENT: &str = "minitoo-studio";
/// SetPresent | NoAutoloading: in force now, with these keys and not the ones KDE saved
const FLAGS: u32 = 2 | 4;

/// The key as Qt numbers it.
fn qt_key((mods, key): (u32, u32)) -> i32 {
    let mut k = match key {
        0x21 => 0x0100_0016, // PageUp
        0x22 => 0x0100_0017,
        0x23 => 0x0100_0011, // End
        0x24 => 0x0100_0010, // Home
        0x25..=0x28 => 0x0100_0012 + (key - 0x25), // left, up, right, down
        0x2d => 0x0100_0006, // Insert
        0x2e => 0x0100_0007, // Delete
        0x70..=0x87 => 0x0100_0030 + (key - 0x70), // F1…
        k => k, // letters, numbers, space
    };
    for (m, qt) in [(MOD_SHIFT, 0x0200_0000), (MOD_CONTROL, 0x0400_0000), (MOD_ALT, 0x0800_0000), (MOD_WIN, 0x1000_0000)] {
        if mods & m != 0 {
            k |= qt;
        }
    }
    k as i32
}

/// Shortcuts in force until dropped.
pub struct Hotkeys {
    quit: Option<oneshot::Sender<()>>,
    handle: Option<std::thread::JoinHandle<()>>,
}

impl Hotkeys {
    /// `pressed` gets the position in `keys`, which are in the order of `HOTKEYS`. Also tells
    /// which of them do not work: malformed, or taken by another program. An empty one is just off.
    pub fn start(keys: &[String], pressed: impl Fn(usize) + Send + 'static) -> (Hotkeys, Vec<bool>) {
        let empty: Vec<bool> = keys.iter().map(|k| k.trim().is_empty()).collect();
        let keys: Vec<Option<i32>> = keys.iter().map(|k| parse(k).map(qt_key)).collect();
        let (tx, rx) = std::sync::mpsc::channel();
        let (quit, mut stop) = oneshot::channel();
        let rt = tokio::runtime::Handle::current();
        let all = keys.clone();
        let handle = std::thread::spawn(move || {
            rt.block_on(async {
                if let Err(e) = run(&all, &tx, pressed, &mut stop).await {
                    log::warn!("KGlobalAccel: {e}");
                }
            });
        });
        // without KDE nothing works, and the settings say so
        let works = rx.recv_timeout(Duration::from_secs(3)).unwrap_or_else(|_| vec![false; keys.len()]);
        let failed = empty.iter().zip(works).map(|(empty, works)| !empty && !works).collect();
        (Hotkeys { quit: Some(quit), handle: Some(handle) }, failed)
    }
}

impl Drop for Hotkeys {
    fn drop(&mut self) {
        self.quit.take(); // the thread takes the shortcuts out and ends
        if let Some(h) = self.handle.take() {
            let _ = h.join();
        }
    }
}

/// `[component, action, component for people, action for people]`
fn action(i: usize) -> Vec<String> {
    let titles = [tr!("settings.hotkeys.next_mode"), tr!("settings.hotkeys.brighter"), tr!("settings.hotkeys.dimmer"), tr!("settings.hotkeys.sound_output")];
    [COMPONENT, HOTKEYS[i].0, "MiniToo Studio", titles[i]].map(String::from).to_vec()
}

async fn call<B, R>(conn: &zbus::Connection, method: &str, body: &B) -> zbus::Result<R>
where
    B: serde::Serialize + zbus::zvariant::DynamicType,
    R: serde::de::DeserializeOwned + zbus::zvariant::Type,
{
    conn.call_method(Some(SERVICE), PATH, Some(IFACE), method, body).await?.body().deserialize()
}

async fn register(conn: &zbus::Connection, keys: &[Option<i32>]) -> zbus::Result<Vec<bool>> {
    let mut works = vec![false; keys.len()];
    for (i, key) in keys.iter().enumerate() {
        let id = action(i);
        let Some(key) = key else {
            let _ = call::<_, bool>(conn, "unregister", &(COMPONENT, HOTKEYS[i].0)).await; // of a run that crashed
            continue;
        };
        call::<_, ()>(conn, "doRegister", &(&id,)).await?;
        // KDE would let two programs have the same keys and tell only one of them
        if !call::<_, bool>(conn, "isGlobalShortcutAvailable", &(*key, COMPONENT)).await? {
            let _ = call::<_, bool>(conn, "unregister", &(COMPONENT, HOTKEYS[i].0)).await;
            continue;
        }
        let set: Vec<i32> = call(conn, "setShortcut", &(&id, vec![*key], FLAGS)).await?;
        works[i] = set.contains(key);
    }
    Ok(works)
}

async fn run(keys: &[Option<i32>], started: &std::sync::mpsc::Sender<Vec<bool>>, pressed: impl Fn(usize), stop: &mut oneshot::Receiver<()>) -> zbus::Result<()> {
    let conn = zbus::Connection::session().await?;
    let rule = zbus::MatchRule::builder()
        .msg_type(zbus::message::Type::Signal)
        .interface("org.kde.kglobalaccel.Component")?
        .member("globalShortcutPressed")?
        .arg(0, COMPONENT)?
        .build();
    let mut signals = zbus::MessageStream::for_match_rule(rule, &conn, Some(16)).await?;
    let dbus = zbus::fdo::DBusProxy::new(&conn).await?;
    let mut owners = dbus.receive_name_owner_changed_with_args(&[(0, SERVICE)]).await?;
    let _ = started.send(register(&conn, keys).await?);
    loop {
        tokio::select! {
            _ = &mut *stop => break,
            Some(msg) = signals.next() => {
                let Ok(msg) = msg else { continue };
                let Ok((_, name, _)) = msg.body().deserialize::<(String, String, i64)>() else { continue };
                if let Some(i) = HOTKEYS.iter().position(|(id, _)| *id == name) {
                    pressed(i);
                }
            }
            // KWin came back after a crash
            Some(change) = owners.next() => {
                if change.args().is_ok_and(|a| a.new_owner().is_some()) {
                    let _ = register(&conn, keys).await;
                }
            }
            else => break,
        }
    }
    for i in 0..keys.len() {
        let _ = call::<_, bool>(&conn, "unregister", &(COMPONENT, HOTKEYS[i].0)).await;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers_keys_as_qt() {
        let key = |s| qt_key(parse(s).unwrap());
        assert_eq!(key("Ctrl+Alt+Shift+M"), 0x0e00_004d);
        assert_eq!(key("Win+Up"), 0x1100_0013);
        assert_eq!(key("F13"), 0x0100_003c);
        assert_eq!(key("Ctrl+Down"), 0x0500_0015);
    }
}
