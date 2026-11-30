//! NetEase Cloud Music public web API: no account needed, large synced catalogue.

use super::http::{array_at, client, f64_at, join_names, send_json, str_at, u32_at};
use super::{AlbumCandidate, FetchedLyrics, ProviderId, TrackCandidate};
use anyhow::Result;
use regex::Regex;
use serde_json::Value;
use std::sync::OnceLock;

const BASE: &str = "https://music.163.com/api";

fn get(path: &str) -> reqwest::RequestBuilder {
    client()
        .get(format!("{BASE}{path}"))
        .header("Referer", "https://music.163.com/")
        .header("Cookie", "appver=2.0.2; os=pc")
}

fn song_to_candidate(song: &Value) -> TrackCandidate {
    TrackCandidate {
        provider: ProviderId::Netease,
        id: str_at(song, "/id").unwrap_or_default(),
        title: str_at(song, "/name").unwrap_or_default(),
        artist: join_names(song, "/artists", "name")
            .or_else(|| join_names(song, "/ar", "name"))
            .unwrap_or_default(),
        album: str_at(song, "/album/name").or_else(|| str_at(song, "/al/name")),
        duration: f64_at(song, "/duration").or_else(|| f64_at(song, "/dt")).map(|ms| ms / 1000.0),
        track_number: u32_at(song, "/no").filter(|n| *n > 0),
        disc_number: str_at(song, "/cd").and_then(|cd| cd.parse().ok()),
        has_synced: None,
        has_plain: None,
        instrumental: false,
    }
}

async fn search(q: &str, kind: &str) -> Result<Value> {
    send_json(
        "NetEase",
        get("/cloudsearch/pc").query(&[("s", q), ("type", kind), ("limit", "15"), ("offset", "0")]),
    )
    .await
}

pub async fn search_tracks(title: &str, artist: &str) -> Result<Vec<TrackCandidate>> {
    let v = search(&format!("{title} {artist}"), "1").await?;
    Ok(array_at(&v, "/result/songs").iter().map(song_to_candidate).collect())
}

pub async fn search_albums(album: &str, artist: &str) -> Result<Vec<AlbumCandidate>> {
    let v = search(&format!("{album} {artist}"), "10").await?;
    Ok(array_at(&v, "/result/albums")
        .iter()
        .map(|a| AlbumCandidate {
            provider: ProviderId::Netease,
            id: str_at(a, "/id").unwrap_or_default(),
            title: str_at(a, "/name").unwrap_or_default(),
            artist: str_at(a, "/artist/name")
                .or_else(|| join_names(a, "/artists", "name"))
                .unwrap_or_default(),
            track_count: u32_at(a, "/size"),
            track_count_partial: false,
            year: f64_at(a, "/publishTime")
                .filter(|t| *t > 0.0)
                .map(|t| (1970.0 + t / 1000.0 / 31_556_952.0).floor().to_string()),
        })
        .collect())
}

pub async fn album_tracks(album_id: &str) -> Result<Vec<TrackCandidate>> {
    let v = send_json("NetEase", get(&format!("/album/{album_id}"))).await?;
    let songs = if !array_at(&v, "/songs").is_empty() {
        array_at(&v, "/songs")
    } else {
        array_at(&v, "/album/songs")
    };
    Ok(songs.iter().map(song_to_candidate).collect())
}

fn credit_line_regex() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r"^\[[\d:.]+\]\s*(作词|作曲|编曲|制作人|混音|录音|母带|和声|吉他|贝斯|鼓|监制|出品|发行|词|曲|Lyrics by|Composed by|Producer|Arranged by)\s*[:：]").unwrap()
    })
}

/// NetEase prepends credits like "[00:00.00] 和声编写 : Name". Only the first lines are
/// checked with this generic "short role : name" shape, so real lyrics with a colon survive.
fn is_header_credit(line: &str) -> bool {
    static RE: OnceLock<Regex> = OnceLock::new();
    let re = RE.get_or_init(|| Regex::new(r"^\[[\d:.]+\]\s*[^:：\[\]]{1,16}\s*[:：]\s*\S").unwrap());
    re.is_match(line.trim())
}

pub async fn fetch_lyrics(id: &str) -> Result<FetchedLyrics> {
    let v = send_json(
        "NetEase",
        get("/song/lyric").query(&[("id", id), ("lv", "1"), ("kv", "1"), ("tv", "-1")]),
    )
    .await?;
    let instrumental = v.get("nolyric").and_then(Value::as_bool).unwrap_or(false);
    if str_at(&v, "/lrc/lyric").is_some_and(|l| l.contains("纯音乐，请欣赏") || l.contains("纯音乐, 请欣赏")) {
        return Ok(FetchedLyrics { instrumental: true, ..Default::default() });
    }
    let raw = str_at(&v, "/lrc/lyric").unwrap_or_default();
    let has_timestamps = raw.lines().any(|l| l.starts_with('[') && l.chars().nth(1).is_some_and(|c| c.is_ascii_digit()));
    let cleaned: Vec<&str> = raw
        .lines()
        .enumerate()
        .filter(|(i, line)| !credit_line_regex().is_match(line.trim()) && !(*i < 12 && is_header_credit(line)))
        .map(|(_, line)| line)
        .collect();
    let text = cleaned.join("\n");

    Ok(if has_timestamps {
        FetchedLyrics {
            synced: Some(text),
            instrumental,
            ..Default::default()
        }
    } else {
        FetchedLyrics {
            plain: Some(text),
            instrumental,
            ..Default::default()
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strips_credit_lines() {
        assert!(credit_line_regex().is_match("[00:00.00] 作词 : Thom Yorke"));
        assert!(credit_line_regex().is_match("[00:01.00]Composed by: Radiohead"));
        assert!(!credit_line_regex().is_match("[00:12.00]Are you such a dreamer?"));
        assert!(is_header_credit("[00:02.00] 和声编写 : Someone"));
        assert!(!is_header_credit("[00:12.00]Are you such a dreamer?"));
    }
}
