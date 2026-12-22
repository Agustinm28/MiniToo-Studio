//! Desktop notifications on Windows: `UserNotificationListener`. Its change event is only for
//! packaged apps, so the toast list is polled.

use super::notifications::{DesktopNotification, NotifyImage, NotifySink};
use std::collections::HashSet;
use std::time::Duration;
use windows::Foundation::Size;
use windows::Storage::Streams::DataReader;
use windows::UI::Notifications::Management::{UserNotificationListener, UserNotificationListenerAccessStatus as Access};
use windows::UI::Notifications::{KnownNotificationBindings, NotificationKinds, UserNotification};
use windows::core::Result;

/// Runs until the task is aborted; an error ends it.
pub async fn run(on: NotifySink) -> std::result::Result<(), String> {
    // what is already in the action center stays quiet
    let mut seen: Option<HashSet<u32>> = None;
    loop {
        let (now, fresh) = tokio::task::spawn_blocking(move || poll(seen)).await.map_err(|e| e.to_string())??;
        for n in fresh {
            on(Ok(n));
        }
        seen = Some(now);
        tokio::time::sleep(Duration::from_secs(2)).await;
    }
}

type Polled = (HashSet<u32>, Vec<DesktopNotification>);

fn poll(seen: Option<HashSet<u32>>) -> std::result::Result<Polled, String> {
    let text = |e: windows::core::Error| e.message();
    let listener = UserNotificationListener::Current().map_err(text)?;
    if seen.is_none() && listener.RequestAccessAsync().and_then(|a| a.join()).map_err(text)? != Access::Allowed {
        return Err(crate::tr!("notify.denied").to_string());
    }
    let list = listener.GetNotificationsAsync(NotificationKinds::Toast).and_then(|a| a.join()).map_err(text)?;
    let mut now = HashSet::new();
    let mut fresh = Vec::new();
    for n in &list {
        let Ok(id) = n.Id() else { continue };
        now.insert(id);
        if seen.as_ref().is_some_and(|s| !s.contains(&id)) {
            match read(&n) {
                Ok(n) => fresh.push(n),
                Err(e) => log::debug!("notification {id}: {e}"),
            }
        }
    }
    Ok((now, fresh))
}

fn read(n: &UserNotification) -> Result<DesktopNotification> {
    let mut out = DesktopNotification::default();
    let binding = n.Notification()?.Visual()?.GetBinding(&KnownNotificationBindings::ToastGeneric()?)?;
    let mut lines = binding.GetTextElements()?.into_iter().filter_map(|t| t.Text().ok().map(|s| s.to_string()));
    out.summary = lines.next().unwrap_or_default();
    out.body = lines.collect::<Vec<_>>().join("\n");
    // some desktop apps have no app info
    if let Ok(info) = n.AppInfo().and_then(|a| a.DisplayInfo()) {
        out.app = info.DisplayName()?.to_string();
        out.image = logo(&info);
    }
    Ok(out)
}

fn logo(info: &windows::ApplicationModel::AppDisplayInfo) -> Option<NotifyImage> {
    let stream = info.GetLogo(Size { Width: 64.0, Height: 64.0 }).ok()?.OpenReadAsync().ok()?.join().ok()?;
    let len = stream.Size().ok()?.min(4 << 20) as u32;
    let reader = DataReader::CreateDataReader(&stream).ok()?;
    reader.LoadAsync(len).ok()?.join().ok()?;
    let mut bytes = vec![0; len as usize];
    reader.ReadBytes(&mut bytes).ok()?;
    let img = image::load_from_memory(&bytes).ok()?.to_rgba8();
    Some(NotifyImage { width: img.width(), height: img.height(), rgba: img.into_raw() })
}
