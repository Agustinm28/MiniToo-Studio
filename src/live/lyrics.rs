//! The words of a song with their times, from lrclib.net: free, without an account. It gets the
//! artist and the title, so nothing is asked before the user agrees.

use crate::live::nowplaying::PlayerInfo;
use std::time::Duration;

const URL: &str = "https://lrclib.net/api/search";
/// A version whose length differs more is another recording, seconds.
const OTHER: f64 = 4.0;

/// µs from the start, and the words
pub type Lines = Vec<(i64, String)>;

/// Lines of the LRC format; one can have several times.
pub fn parse(lrc: &str) -> Lines {
    let mut out = Lines::new();
    for line in lrc.lines() {
        let (mut rest, mut times) = (line.trim(), Vec::new());
        while let Some((tag, after)) = rest.strip_prefix('[').and_then(|r| r.split_once(']')) {
            let Some(at) = tag.split_once(':').and_then(|(m, s)| Some(m.parse::<u32>().ok()? as f64 * 60.0 + s.parse::<f64>().ok()?)) else { break };
            times.push((at * 1e6) as i64);
            rest = after.trim_start();
        }
        out.extend(times.into_iter().map(|t| (t, rest.to_string())));
    }
    out.sort_by_key(|l| l.0);
    out
}

/// The line sung at `position` and the one after it.
pub fn at(lines: &Lines, position: i64) -> (&str, &str) {
    let next = lines.partition_point(|l| l.0 <= position);
    let text = |i: usize| lines.get(i).map_or("", |l| l.1.as_str());
    (if next > 0 { text(next - 1) } else { "" }, text(next))
}

/// «Song (Official Video)» → «Song»
fn plain(title: &str) -> &str {
    let cut = title.find(['(', '[']).filter(|i| *i > 0).unwrap_or(title.len());
    title[..cut].trim()
}

/// The words of the version nearest in length.
fn best(found: &serde_json::Value, seconds: f64) -> Option<Lines> {
    let off = |v: &serde_json::Value| if seconds > 0.0 { (v["duration"].as_f64().unwrap_or(0.0) - seconds).abs() } else { 0.0 };
    found
        .as_array()?
        .iter()
        .filter(|v| off(v) <= OTHER)
        .filter_map(|v| Some((off(v), parse(v["syncedLyrics"].as_str()?))))
        .filter(|(_, lines)| !lines.is_empty())
        .min_by(|a, b| a.0.total_cmp(&b.0))
        .map(|(_, lines)| lines)
}

/// `None`: there are none with times.
pub async fn fetch(http: &reqwest::Client, p: &PlayerInfo) -> Result<Option<Lines>, String> {
    let title = plain(&p.title);
    // videos have the artist in the title and the channel as the artist
    for query in [vec![("track_name", title), ("artist_name", p.artist.as_str())], vec![("q", title)]] {
        if query.iter().any(|(_, v)| v.is_empty()) {
            continue;
        }
        let url = reqwest::Url::parse_with_params(URL, &query).map_err(|e| e.to_string())?;
        let reply = http.get(url).timeout(Duration::from_secs(20)).send().await.and_then(|r| r.error_for_status());
        let found = reply.map_err(|e| e.without_url().to_string())?.json().await.map_err(|e| e.without_url().to_string())?;
        if let Some(lines) = best(&found, p.length as f64 / 1e6) {
            return Ok(Some(lines));
        }
    }
    Ok(None)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_the_line() {
        let l = parse("[ar:Somebody]\n[00:10.50]one\n[00:12.00][01:00.00] two\n[00:20.00]\nno time\n");
        assert_eq!(l.iter().map(|l| (l.0 / 1000, l.1.as_str())).collect::<Vec<_>>(), [(10_500, "one"), (12_000, "two"), (20_000, ""), (60_000, "two")]);
        assert_eq!(at(&l, 0), ("", "one"));
        assert_eq!(at(&l, 12_000_000), ("two", ""));
        assert_eq!(at(&l, 99_000_000), ("two", ""));
        assert_eq!((plain("Song (Official Video)"), plain("(Intro)"), plain("Año [HD]")), ("Song", "(Intro)", "Año"));
    }

    #[test]
    fn takes_the_nearest_recording() {
        let v = serde_json::json!([
            {"duration": 300.0, "syncedLyrics": "[00:01.00]live"},
            {"duration": 201.0, "syncedLyrics": null},
            {"duration": 203.0, "syncedLyrics": "[00:01.00]near"},
            {"duration": 200.5, "syncedLyrics": "[00:01.00]best"},
        ]);
        assert_eq!(best(&v, 200.0).unwrap()[0].1, "best");
        assert!(best(&v, 250.0).is_none());
        assert_eq!(best(&v, 0.0).unwrap()[0].1, "live");
    }

    /// Asks the real service: `cargo test asks_lrclib -- --ignored`
    #[test]
    #[ignore]
    fn asks_lrclib() {
        let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        let http = reqwest::Client::builder().user_agent("minitoo-studio").build().unwrap();
        let song = |title: &str, artist: &str, s: i64| PlayerInfo { title: title.into(), artist: artist.into(), length: s * 1_000_000, ..Default::default() };
        for p in [song("Yesterday (Remastered 2009)", "The Beatles", 125), song("The Beatles - Yesterday (Official Video)", "Some channel", 125)] {
            assert!(rt.block_on(fetch(&http, &p)).unwrap().is_some_and(|l| l.len() > 10), "{}", p.title);
        }
    }
}
