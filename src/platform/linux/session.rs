//! Tells when the session ends (shutdown, restart, sign-out) or the computer sleeps: logind, and
//! the signal every program gets when the desktop closes.

use futures_util::StreamExt;
use std::sync::Arc;
use tokio::signal::unix::{SignalKind, signal};
use zbus::zvariant::OwnedFd;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SessionEvent {
    End,
    Sleep,
    Wake,
}

type Handler = Arc<dyn Fn(SessionEvent) + Send + Sync>;

const LOGIND: &str = "org.freedesktop.login1";
const PATH: &str = "/org/freedesktop/login1";
const MANAGER: &str = "org.freedesktop.login1.Manager";

/// logind waits for `on` to return: up to 5 s, before sleep and before the shutdown.
pub fn spawn_watch(on: impl Fn(SessionEvent) + Send + Sync + 'static) {
    let on: Handler = Arc::new(on);
    let ends = on.clone();
    tokio::spawn(async move {
        let Ok(mut term) = signal(SignalKind::terminate()) else { return };
        while term.recv().await.is_some() {
            tell(&ends, SessionEvent::End).await;
        }
    });
    tokio::spawn(async move {
        if let Err(e) = watch(on).await {
            log::warn!("logind: {e}");
        }
    });
}

async fn tell(on: &Handler, e: SessionEvent) {
    let on = on.clone();
    let _ = tokio::task::spawn_blocking(move || on(e)).await;
}

fn event(member: &str, starts: bool) -> Option<SessionEvent> {
    match (member, starts) {
        ("PrepareForShutdown", true) => Some(SessionEvent::End),
        ("PrepareForSleep", true) => Some(SessionEvent::Sleep),
        ("PrepareForSleep", false) => Some(SessionEvent::Wake),
        _ => None,
    }
}

/// Holds sleep and shutdown back until it is dropped.
async fn delay(conn: &zbus::Connection) -> Option<OwnedFd> {
    let args = ("sleep:shutdown", "MiniToo Studio", tr!("platform.session.delay"), "delay");
    let reply = conn.call_method(Some(LOGIND), PATH, Some(MANAGER), "Inhibit", &args).await;
    reply.and_then(|r| r.body().deserialize::<OwnedFd>()).inspect_err(|e| log::debug!("Inhibit: {e}")).ok()
}

async fn watch(on: Handler) -> zbus::Result<()> {
    let conn = zbus::Connection::system().await?;
    let rule = zbus::MatchRule::builder().msg_type(zbus::message::Type::Signal).sender(LOGIND)?.path(PATH)?.interface(MANAGER)?.build();
    let mut signals = zbus::MessageStream::for_match_rule(rule, &conn, Some(16)).await?;
    let mut held = delay(&conn).await;
    while let Some(msg) = signals.next().await {
        let msg = msg?;
        let member = msg.header().member().map(|m| m.to_string()).unwrap_or_default();
        let Some(e) = msg.body().deserialize::<bool>().ok().and_then(|starts| event(&member, starts)) else { continue };
        if e == SessionEvent::Wake {
            held = delay(&conn).await;
        }
        tell(&on, e).await;
        if e != SessionEvent::Wake {
            drop(held.take()); // go on
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tells_events_apart() {
        assert_eq!(event("PrepareForShutdown", true), Some(SessionEvent::End));
        assert_eq!(event("PrepareForShutdown", false), None, "cancelled");
        assert_eq!(event("PrepareForSleep", true), Some(SessionEvent::Sleep));
        assert_eq!(event("PrepareForSleep", false), Some(SessionEvent::Wake));
        assert_eq!(event("SessionNew", true), None);
    }
}
