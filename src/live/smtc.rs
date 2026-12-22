//! "Now playing" on Windows: the system media transport controls (the players shown in the
//! volume flyout). Blocking calls, run them off the controller loop.

use super::nowplaying::PlayerInfo;
use windows::Media::Control::{
    GlobalSystemMediaTransportControlsSession as Session, GlobalSystemMediaTransportControlsSessionManager as Manager,
    GlobalSystemMediaTransportControlsSessionPlaybackStatus as Status,
};
use windows::Storage::Streams::DataReader;
use windows::core::Result;

/// `art_url` of a cover that has to be read from the session.
pub const ART_SCHEME: &str = "smtc:";

fn manager() -> Result<Manager> {
    Manager::RequestAsync()?.join()
}

/// The playing session, else the one Windows calls current.
fn chosen(m: &Manager) -> Option<Session> {
    let playing = |s: &Session| s.GetPlaybackInfo().and_then(|i| i.PlaybackStatus()).is_ok_and(|v| v == Status::Playing);
    let current = m.GetCurrentSession().ok();
    if current.as_ref().is_some_and(playing) {
        return current;
    }
    m.GetSessions().ok().and_then(|all| all.into_iter().find(playing)).or(current)
}

/// `Spotify.exe` → `Spotify`, `Company.App_hash!App` → `App`.
pub fn identity(app_id: &str) -> String {
    let name = app_id.rsplit(['!', '\\']).next().unwrap_or(app_id);
    name.strip_suffix(".exe").unwrap_or(name).to_string()
}

/// Programs that say they are playing and those that say they are paused, in lower case.
pub fn players() -> (Vec<String>, Vec<String>) {
    let (mut playing, mut paused) = (Vec::new(), Vec::new());
    for s in manager().and_then(|m| m.GetSessions()).into_iter().flatten() {
        let Ok(app) = s.SourceAppUserModelId() else { continue };
        let app = identity(&app.to_string()).to_lowercase();
        match s.GetPlaybackInfo().and_then(|i| i.PlaybackStatus()) {
            Ok(Status::Playing) => playing.push(app),
            Ok(Status::Paused) => paused.push(app),
            _ => {}
        }
    }
    (playing, paused)
}

pub fn poll() -> std::result::Result<Option<PlayerInfo>, String> {
    let m = manager().map_err(|e| e.message())?;
    let Some(s) = chosen(&m) else { return Ok(None) };
    read(&s).map(Some).map_err(|e| e.message())
}

fn read(s: &Session) -> Result<PlayerInfo> {
    let media = s.TryGetMediaPropertiesAsync()?.join()?;
    let timeline = s.GetTimelineProperties()?;
    let status = match s.GetPlaybackInfo()?.PlaybackStatus()? {
        Status::Playing => "Playing",
        Status::Paused => "Paused",
        _ => "Stopped",
    };
    // TimeSpan and DateTime are in 100 ns units
    let length = timeline.EndTime()?.Duration / 10;
    let mut position = timeline.Position()?.Duration / 10;
    let updated = timeline.LastUpdatedTime()?.UniversalTime;
    if status == "Playing" && updated > 0 {
        // the position is as of the player's last update, often seconds ago
        let since_1970_us = (updated - 116_444_736_000_000_000) / 10;
        position += (chrono::Utc::now().timestamp_micros() - since_1970_us).max(0);
    }
    if length > 0 {
        position = position.min(length);
    }
    let app = s.SourceAppUserModelId()?.to_string();
    let title = media.Title()?.to_string();
    let artist = media.Artist()?.to_string();
    let album = media.AlbumTitle()?.to_string();
    let art_url = if media.Thumbnail().is_ok() { format!("{ART_SCHEME}{app}|{artist}|{title}") } else { String::new() };
    Ok(PlayerInfo { identity: identity(&app), service: app, title, artist, album, length, position, status: status.into(), art_url })
}

/// The cover of the chosen session, as the encoded file.
pub fn thumbnail() -> Option<Vec<u8>> {
    let read = || -> Result<Vec<u8>> {
        let Some(s) = chosen(&manager()?) else { return Ok(Vec::new()) };
        let stream = s.TryGetMediaPropertiesAsync()?.join()?.Thumbnail()?.OpenReadAsync()?.join()?;
        let len = stream.Size()?.min(16 << 20) as u32;
        let reader = DataReader::CreateDataReader(&stream)?;
        reader.LoadAsync(len)?.join()?;
        let mut bytes = vec![0; len as usize];
        reader.ReadBytes(&mut bytes)?;
        Ok(bytes)
    };
    read().ok().filter(|b| !b.is_empty())
}

/// `PlayPause` / `Next` / `Previous`, as the MPRIS method names.
pub fn control(method: &str) {
    let run = || -> Result<()> {
        let Some(s) = chosen(&manager()?) else { return Ok(()) };
        match method {
            "PlayPause" => s.TryTogglePlayPauseAsync()?.join()?,
            "Next" => s.TrySkipNextAsync()?.join()?,
            "Previous" => s.TrySkipPreviousAsync()?.join()?,
            _ => false,
        };
        Ok(())
    };
    if let Err(e) = run() {
        log::debug!("media control {method}: {e}");
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn app_names() {
        assert_eq!(super::identity("Spotify.exe"), "Spotify");
        assert_eq!(super::identity("SpotifyAB.SpotifyMusic_zpdnekdrzrea0!Spotify"), "Spotify");
        assert_eq!(super::identity("Chrome"), "Chrome");
    }
}
