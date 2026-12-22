//! Screen lock (§12): `org.freedesktop.ScreenSaver.ActiveChanged(bool)` on the session bus.

use std::sync::Arc;

/// Calls `on(active)` for every ActiveChanged signal (sent to anyone or to us directly), and
/// once with `true` at the start if the screen is already locked (`GetActive`): an app started
/// behind the lock screen would otherwise miss the lock and then ignore the unlock.
/// Never calls `Lock`.
pub fn spawn_watch(rt: &tokio::runtime::Handle, on: Arc<dyn Fn(bool) + Send + Sync>) {
    #[cfg(target_os = "linux")]
    rt.spawn(async move {
        if let Err(e) = linux::watch(on).await {
            log::warn!("ScreenSaver.ActiveChanged: {e}");
        }
    });
    #[cfg(windows)]
    rt.spawn(async move {
        // ponytail: polled once a second; session notifications would need a message window
        let mut locked = false;
        loop {
            if let Some(now) = windows::locked() {
                if now != locked {
                    locked = now;
                    on(now);
                }
            }
            tokio::time::sleep(std::time::Duration::from_secs(1)).await;
        }
    });
    #[cfg(not(any(target_os = "linux", windows)))]
    let _ = (rt, on);
}

#[cfg(windows)]
mod windows {
    use windows_sys::Win32::System::RemoteDesktop::{
        WTS_CURRENT_SESSION, WTS_SESSIONSTATE_LOCK, WTSFreeMemory, WTSINFOEXW, WTSQuerySessionInformationW, WTSSessionInfoEx,
    };

    /// Whether this session is locked; `None` if Windows does not say.
    pub fn locked() -> Option<bool> {
        let mut buf = std::ptr::null_mut();
        let mut len = 0;
        // SAFETY: the buffer is read within `len` and freed once; null server is this machine
        unsafe {
            if WTSQuerySessionInformationW(std::ptr::null_mut(), WTS_CURRENT_SESSION, WTSSessionInfoEx, &mut buf, &mut len) == 0 {
                return None;
            }
            let info = buf as *const WTSINFOEXW;
            let state = (len as usize >= size_of::<WTSINFOEXW>() && (*info).Level == 1)
                .then(|| (*info).Data.WTSInfoExLevel1.SessionFlags);
            WTSFreeMemory(buf.cast());
            state.map(|f| f == WTS_SESSIONSTATE_LOCK as i32)
        }
    }
}

/// Paths the signal is accepted on. KDE exports the service on both, so the same change may
/// arrive twice in a row; `Dedup` drops such an echo.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
const PATHS: [&str; 2] = ["/ScreenSaver", "/org/freedesktop/ScreenSaver"];

#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
#[derive(Default)]
struct Dedup {
    last: Option<(bool, String, std::time::Instant)>,
}

#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
impl Dedup {
    /// `false` if this is the same value just seen on the other path.
    fn accept(&mut self, active: bool, path: &str, now: std::time::Instant) -> bool {
        let echo = matches!(&self.last, Some((a, p, t))
            if *a == active && p != path && now.duration_since(*t) < std::time::Duration::from_secs(2));
        self.last = Some((active, path.to_string(), now));
        !echo
    }
}

#[cfg(target_os = "linux")]
mod linux {
    use super::{Dedup, PATHS};
    use futures_util::StreamExt;
    use std::sync::Arc;
    use zbus::message::Type;
    use zbus::{MatchRule, MessageStream};

    pub async fn watch(on: Arc<dyn Fn(bool) + Send + Sync>) -> zbus::Result<()> {
        let conn = zbus::Connection::session().await?;
        if let Some(name) = conn.unique_name() {
            log::info!("{}", tr!("platform.screensaver.listening", name = name));
        }
        // no path/sender in the rule: signals sent directly to our unique name match it too
        let rule = MatchRule::builder()
            .msg_type(Type::Signal)
            .interface("org.freedesktop.ScreenSaver")?
            .member("ActiveChanged")?
            .build();
        let mut stream = MessageStream::for_match_rule(rule, &conn, Some(16)).await?;
        let mut dedup = Dedup::default();
        // asked after subscribing, so a change in between is not lost
        let active = conn
            .call_method(Some("org.freedesktop.ScreenSaver"), PATHS[0], Some("org.freedesktop.ScreenSaver"), "GetActive", &())
            .await
            .ok()
            .and_then(|r| r.body().deserialize::<bool>().ok());
        if active == Some(true) {
            dedup.accept(true, PATHS[0], std::time::Instant::now());
            on(true);
        }
        while let Some(msg) = stream.next().await {
            let msg = msg?;
            let header = msg.header();
            let Some(path) = header.path().map(|p| p.as_str().to_string()) else { continue };
            if !PATHS.contains(&path.as_str()) {
                continue;
            }
            let Ok(active) = msg.body().deserialize::<bool>() else { continue };
            if dedup.accept(active, &path, std::time::Instant::now()) {
                on(active);
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, Instant};

    #[test]
    fn drops_echo_from_second_path() {
        let mut d = Dedup::default();
        let t = Instant::now();
        assert!(d.accept(true, PATHS[0], t));
        assert!(!d.accept(true, PATHS[1], t + Duration::from_millis(5)));
        assert!(d.accept(false, PATHS[1], t + Duration::from_secs(10)));
        assert!(d.accept(false, PATHS[1], t + Duration::from_secs(11)));
        assert!(d.accept(false, PATHS[0], t + Duration::from_secs(20)));
    }
}
