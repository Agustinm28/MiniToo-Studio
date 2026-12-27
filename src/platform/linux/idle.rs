//! The time since the last key or movement of the mouse, from the compositor
//! (`ext-idle-notify-v1`): it tells when the user has been away for `TIMEOUT` and when they are
//! back. Nothing is asked in between.

use parking_lot::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};
use wayland_client::globals::{GlobalListContents, registry_queue_init};
use wayland_client::protocol::{wl_registry::WlRegistry, wl_seat::WlSeat};
use wayland_client::{Connection, Dispatch, QueueHandle, delegate_noop};
use wayland_protocols::ext::idle_notify::v1::client::{
    ext_idle_notification_v1::{Event, ExtIdleNotificationV1},
    ext_idle_notifier_v1::ExtIdleNotifierV1,
};

const TIMEOUT: Duration = Duration::from_secs(5);

/// The last input, once the user is away.
static SINCE: Mutex<Option<Instant>> = Mutex::new(None);
static STARTED: AtomicBool = AtomicBool::new(false);

pub fn seconds() -> u64 {
    if !STARTED.swap(true, Ordering::Relaxed) {
        std::thread::spawn(|| {
            if let Err(e) = watch() {
                log::debug!("idle time: {e}");
            }
            *SINCE.lock() = None;
        });
    }
    SINCE.lock().map_or(0, |t| t.elapsed().as_secs())
}

struct Watch;

fn watch() -> Result<(), Box<dyn std::error::Error>> {
    let conn = Connection::connect_to_env()?;
    let (globals, mut queue) = registry_queue_init::<Watch>(&conn)?;
    let qh = queue.handle();
    let seat: WlSeat = globals.bind(&qh, 1..=1, ())?;
    let notifier: ExtIdleNotifierV1 = globals.bind(&qh, 1..=2, ())?;
    let ms = TIMEOUT.as_millis() as u32;
    // the second kind also counts while a video keeps the screen on
    let _notification = if notifier_version(&notifier) >= 2 { notifier.get_input_idle_notification(ms, &seat, &qh, ()) } else { notifier.get_idle_notification(ms, &seat, &qh, ()) };
    loop {
        queue.blocking_dispatch(&mut Watch)?;
    }
}

fn notifier_version(n: &ExtIdleNotifierV1) -> u32 {
    use wayland_client::Proxy;
    n.version()
}

impl Dispatch<ExtIdleNotificationV1, ()> for Watch {
    fn event(_: &mut Self, _: &ExtIdleNotificationV1, e: Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {
        match e {
            Event::Idled => *SINCE.lock() = Instant::now().checked_sub(TIMEOUT),
            Event::Resumed => *SINCE.lock() = None,
            _ => {}
        }
    }
}

impl Dispatch<WlRegistry, GlobalListContents> for Watch {
    fn event(_: &mut Self, _: &WlRegistry, _: wayland_client::protocol::wl_registry::Event, _: &GlobalListContents, _: &Connection, _: &QueueHandle<Self>) {}
}

delegate_noop!(Watch: ignore WlSeat);
delegate_noop!(Watch: ExtIdleNotifierV1);

#[cfg(test)]
mod tests {
    /// Needs a Wayland session nobody touches meanwhile.
    #[test]
    #[ignore]
    fn counts_while_nobody_is_there() {
        assert_eq!(super::seconds(), 0);
        std::thread::sleep(std::time::Duration::from_secs(8));
        assert!((6..=9).contains(&super::seconds()), "{}", super::seconds());
    }
}
