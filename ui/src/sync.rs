//! Song-time editing and automatic lyric timing.

use lyricom::convert::{fmt_stamp, normalize_lrc, parse_stamp, strip_stamp};
use lyricom::timeline::MAX_STAMP_S;
use serde::Deserialize;
use std::io::Read;
use std::time::Duration;

// Auto sync (offline Whisper) UI; lives next to the other sync code.
#[path = "autosync_ui.rs"]
mod autosync_ui;

pub(super) fn source_lines(src: &str) -> Vec<String> {
    normalize_lrc(src).split('\n').map(str::to_owned).collect()
}

pub(super) fn stamp(line: &str) -> Option<f64> {
    parse_stamp(line).map(|(s, _)| s).filter(|s| *s <= MAX_STAMP_S)
}

pub(super) fn set_stamp(line: &mut String, time: f64) {
    *line = fmt_stamp(time) + strip_stamp(line);
}

pub(super) fn near_beat(beats: &[f64], time: f64, radius: f64) -> Option<f64> {
    let i = beats.partition_point(|&b| b < time);
    beats[i.saturating_sub(1)..(i + 1).min(beats.len())]
        .iter()
        .copied()
        .filter(|&b| (b - time).abs() <= radius)
        .min_by(|a, b| (a - time).abs().total_cmp(&(b - time).abs()))
}

/// Fill gaps between existing timestamps, using nearby beats where available.
pub(super) fn estimate(lines: &mut [String], cues: &[usize], beats: &[f64], start: f64, end: f64) -> usize {
    let mut count = 0;
    let mut prev = None;
    let mut i = 0;
    while i < cues.len() {
        if let Some(s) = stamp(&lines[cues[i]]) {
            prev = Some(s);
            i += 1;
            continue;
        }
        let tail = &cues[i..];
        let n = tail.iter().take_while(|&&line| stamp(&lines[line]).is_none()).count();
        let next = tail.get(n).and_then(|&line| stamp(&lines[line]));
        let from = prev.unwrap_or(start).max(start);
        let to = next.unwrap_or(end).min(end);
        let interval = (to - from) / (n + usize::from(prev.is_some())) as f64;
        if interval >= 0.02 {
            for (j, &line) in tail[..n].iter().enumerate() {
                let phase = if prev.is_some() { 1.0 } else { 0.0 };
                let t = from + (j as f64 + phase) * interval;
                let beat = near_beat(beats, t, (interval * 0.35).min(0.65)).filter(|&b| (from..to).contains(&b));
                set_stamp(&mut lines[line], beat.unwrap_or(t));
                count += 1;
            }
        }
        i += n;
    }
    count
}

#[derive(Clone, PartialEq)]
pub(super) struct LyricsQuery {
    pub title: String,
    pub artist: String,
    pub duration: Option<f64>,
    pub link: Option<TrackLink>,
}

#[derive(Deserialize, Debug)]
#[serde(rename_all = "camelCase")]
pub(super) struct LyricsMatch {
    id: u64,
    pub track_name: String,
    pub artist_name: String,
    pub duration: f64,
    pub synced_lyrics: Option<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub(super) struct TrackLink {
    endpoint: &'static str,
    url: String,
}

#[derive(Deserialize)]
struct LinkMetadata {
    title: String,
    #[serde(default)]
    author_name: String,
}

impl TrackLink {
    pub fn parse(text: &str) -> Result<Self, String> {
        fn spotify_id(id: &str) -> bool {
            id.len() == 22 && id.bytes().all(|c| c.is_ascii_alphanumeric())
        }
        fn youtube_id(id: &str) -> bool {
            id.len() == 11 && id.bytes().all(|c| c.is_ascii_alphanumeric() || b"-_".contains(&c))
        }
        let invalid = || "Paste a Spotify track or public YouTube video link.".to_string();
        let url = url::Url::parse(text.trim()).map_err(|_| invalid())?;
        if url.scheme() != "https" || !url.username().is_empty() || url.password().is_some() || url.port().is_some() {
            return Err(invalid());
        }
        let parts: Vec<_> = url.path_segments().into_iter().flatten().filter(|s| !s.is_empty()).collect();
        let (endpoint, url) = match url.host_str() {
            Some("open.spotify.com") => {
                let parts = if parts.first().is_some_and(|p| p.starts_with("intl-")) { &parts[1..] } else { &parts[..] };
                let ["track", id] = parts else { return Err(invalid()) };
                if !spotify_id(id) {
                    return Err(invalid());
                }
                ("https://open.spotify.com/oembed", format!("https://open.spotify.com/track/{id}"))
            }
            Some("spotify.link") => {
                let [id] = parts.as_slice() else { return Err(invalid()) };
                if id.is_empty() || !id.bytes().all(|c| c.is_ascii_alphanumeric()) {
                    return Err(invalid());
                }
                ("https://open.spotify.com/oembed", format!("https://spotify.link/{id}"))
            }
            Some("youtube.com" | "www.youtube.com" | "m.youtube.com" | "music.youtube.com" | "youtu.be") => {
                let id = match (url.host_str(), parts.as_slice()) {
                    (Some("youtu.be"), [id]) => Some((*id).into()),
                    (_, ["watch"]) => url.query_pairs().find(|(k, _)| k == "v").map(|(_, v)| v.into_owned()),
                    (_, ["shorts" | "embed" | "live", id]) => Some((*id).into()),
                    _ => None,
                };
                let id = id.filter(|id| youtube_id(id)).ok_or_else(invalid)?;
                ("https://www.youtube.com/oembed", format!("https://www.youtube.com/watch?v={id}"))
            }
            _ => return Err(invalid()),
        };
        Ok(Self { endpoint, url })
    }

    fn metadata(&self) -> Result<(String, String), String> {
        let is_youtube = self.endpoint.starts_with("https://www.youtube.com");
        let mut params = vec![("url", self.url.as_str())];
        if is_youtube {
            params.push(("format", "json"));
        }
        let payload: LinkMetadata = request_json("Track provider", self.endpoint, &params)?;
        let author = payload.author_name.trim().trim_end_matches(" - Topic").trim_end_matches("VEVO").trim();
        let title = payload.title.trim();
        if is_youtube && let Some((artist, song)) = title.split_once(" - ").or_else(|| title.split_once(" – ")) {
            return Ok((clean_title(song).into(), artist.trim().into()));
        }
        if is_youtube && let Some((song, artist)) = title.split_once(" · ") {
            return Ok((clean_title(song).into(), artist.trim().into()));
        }
        Ok((clean_title(title).into(), author.into()))
    }
}

fn clean_title(mut title: &str) -> &str {
    title = title.trim();
    while let Some((from, suffix)) = title.rsplit_once(['(', '[']) {
        let label = suffix.trim_end_matches([')', ']']).trim().to_ascii_lowercase();
        if !matches!(
            label.as_str(),
            "official video"
                | "official music video"
                | "official audio"
                | "official lyric video"
                | "lyrics"
                | "lyric video"
                | "music video"
                | "audio"
                | "official visualizer"
                | "hq"
                | "hd"
                | "4k"
        ) {
            break;
        }
        title = from.trim_end();
    }
    title
}

fn key(text: &str) -> String {
    let text: String = text.chars().flat_map(char::to_lowercase).map(|c| if c.is_alphanumeric() { c } else { ' ' }).collect();
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn starts_with_words(text: &str, prefix: &str) -> bool {
    text.strip_prefix(prefix).is_some_and(|rest| rest.starts_with(' '))
}

fn request_json<T: serde::de::DeserializeOwned>(service: &str, endpoint: &str, params: &[(&str, &str)]) -> Result<T, String> {
    let mut request = ureq::AgentBuilder::new()
        .redirects(0)
        .build()
        .get(endpoint)
        .set("User-Agent", concat!("Lyricom/", env!("CARGO_PKG_VERSION")))
        .timeout(Duration::from_secs(10));
    for &(name, value) in params {
        request = request.query(name, value);
    }
    let response = request.call().map_err(|e| match e {
        ureq::Error::Status(429, r) => {
            format!("{service} is rate-limiting requests. Retry in {} seconds.", r.header("Retry-After").unwrap_or("60"))
        }
        ureq::Error::Status(404, _) => format!("{service} could not find that track or video."),
        ureq::Error::Status(code, _) => format!("{service} returned HTTP {code}."),
        ureq::Error::Transport(_) => format!("Could not reach {service}. Check your internet connection."),
    })?;
    let mut body = String::new();
    response
        .into_reader()
        .take(4 * 1024 * 1024)
        .read_to_string(&mut body)
        .map_err(|_| format!("Could not read the {service} response."))?;
    serde_json::from_str(&body).map_err(|_| format!("{service} returned an invalid response."))
}

fn rank(record: &LyricsMatch, title: &str, artist: &str, duration: Option<f64>) -> Option<(u8, u8, u64)> {
    if !record.duration.is_finite()
        || record.duration <= 0.0
        || !record
            .synced_lyrics
            .as_ref()
            .is_some_and(|l| l.lines().any(|line| stamp(line).is_some() && !strip_stamp(line).trim().is_empty()))
    {
        return None;
    }
    let name = key(clean_title(&record.track_name));
    let title_rank = if name == title {
        0
    } else if starts_with_words(&name, title) || starts_with_words(title, &name) {
        1
    } else {
        return None;
    };
    let credited = key(&record.artist_name);
    let artist_rank = if artist.is_empty() || credited == artist {
        0
    } else if starts_with_words(&credited, artist) || starts_with_words(artist, &credited) {
        1
    } else {
        2
    };
    let difference = duration.map_or(0, |d| ((record.duration - d).abs() * 100.0).round() as u64);
    Some((title_rank, artist_rank, difference))
}

impl LyricsQuery {
    pub fn fetch(&self) -> Result<Vec<LyricsMatch>, String> {
        let (title, artist) = match &self.link {
            Some(link) => link.metadata()?,
            None => (clean_title(&self.title).into(), self.artist.clone()),
        };
        let title_key = key(&title);
        let artist_key = key(&artist);
        if title_key.is_empty() {
            return Err("Enter the track title to search.".into());
        }
        let endpoint = "https://lrclib.net/api/search";
        let mut params = vec![("track_name", title.as_str())];
        if !artist.is_empty() {
            params.push(("artist_name", artist.as_str()));
        }
        let mut records: Vec<LyricsMatch> = request_json("LRCLIB", endpoint, &params)?;
        let score = |r: &LyricsMatch| rank(r, &title_key, &artist_key, self.duration);
        if !records.iter().any(|r| score(r).is_some_and(|(title, artist, _)| title == 0 && artist < 2)) {
            let fallback = request_json::<Vec<LyricsMatch>>("LRCLIB", endpoint, &[("q", &title_key)]);
            match fallback {
                Ok(extra) => records.extend(extra),
                Err(e) if !records.iter().any(|r| score(r).is_some()) => return Err(e),
                Err(_) => {}
            }
        }
        let mut seen = std::collections::HashSet::new();
        records.retain(|r| seen.insert(r.id) && score(r).is_some());
        records.sort_by_key(score);
        // LRCLIB has multiple album releases with identical synced text.
        let mut seen_text = std::collections::HashSet::new();
        records.retain(|r| seen_text.insert((key(&r.artist_name), r.synced_lyrics.clone())));
        records.truncate(6);
        Ok(records)
    }
}

/// Map LRC times from the reference recording to the trimmed local clip and lyric timeline.
pub(super) fn fit_lyrics(lrc: &str, clip: lyricom::project::SongClip, local_zero: f64, lyric_zero: f64) -> String {
    source_lines(lrc)
        .into_iter()
        .filter_map(|mut line| {
            let source = stamp(&line)? - local_zero;
            if !(clip.in_s..clip.out_s).contains(&source) || strip_stamp(&line).trim().is_empty() {
                return None;
            }
            let cue = lyric_zero + clip.start_s + source - clip.in_s;
            if cue > MAX_STAMP_S {
                return None;
            }
            set_stamp(&mut line, cue);
            Some(line)
        })
        .collect::<Vec<_>>()
        .join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn links_are_canonical_and_restricted_to_track_providers() {
        let yt = TrackLink::parse("https://music.youtube.com/watch?v=dQw4w9WgXcQ&list=private").unwrap();
        assert_eq!(yt.url, "https://www.youtube.com/watch?v=dQw4w9WgXcQ");
        let spotify = TrackLink::parse("https://open.spotify.com/intl-id/track/4cOdK2wGLETKBW3PvgPWqT?si=share").unwrap();
        assert_eq!(spotify.url, "https://open.spotify.com/track/4cOdK2wGLETKBW3PvgPWqT");
        assert!(TrackLink::parse("https://youtube.com@localhost/watch?v=dQw4w9WgXcQ").is_err());
        assert!(TrackLink::parse("https://open.spotify.com/album/4cOdK2wGLETKBW3PvgPWqT").is_err());
    }

    #[test]
    fn excerpt_duration_does_not_hide_a_timed_result() {
        let record = LyricsMatch {
            id: 1,
            track_name: "Example: Song".into(),
            artist_name: "Example Artist feat. Friend".into(),
            duration: 216.0,
            synced_lyrics: Some("[00:12.00]The first line".into()),
        };
        let title = key(clean_title("Example Song (Official Audio)"));
        let artist = key("Example Artist");
        assert_eq!(rank(&record, &title, &artist, Some(43.85)), Some((0, 1, 17_215)));
    }

    #[test]
    fn applying_a_match_crops_and_shifts_excerpt_timestamps() {
        let clip = lyricom::project::SongClip { start_s: 3.0, in_s: 2.0, out_s: 7.0 };
        let lrc = "[00:21.00]before\n[00:22.00]first\n[00:25.50]second\n[00:27.00]after";
        assert_eq!(fit_lyrics(lrc, clip, 20.0, 4.0), "[00:07.00]first\n[00:10.50]second");
    }

    #[test]
    fn auto_fills_only_unstamped_cues_and_preserves_order() {
        let mut lines = source_lines("first\n+continuation\n[00:04.00]second\nthird\nfourth");
        assert_eq!(estimate(&mut lines, &[0, 2, 3, 4], &[1.2, 6.1, 8.0], 1.0, 10.0), 3);
        assert_eq!(lines, ["[00:01.20]first", "+continuation", "[00:04.00]second", "[00:06.10]third", "[00:08.00]fourth"]);
        assert_eq!(estimate(&mut lines, &[0, 2, 3, 4], &[], 1.0, 10.0), 0);
    }
}
