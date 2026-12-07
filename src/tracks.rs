//! Parsing of KEXP API responses (https://api.kexp.org/v2/), and navigation
//! within an archived show. No UI here.

use chrono::{DateTime, FixedOffset, TimeDelta};
use serde_json::Value;
use sha1::{Digest, Sha1};

/// Air times keep the offset the API gave them; comparisons work across offsets.
pub type Time = DateTime<FixedOffset>;

pub fn now() -> Time {
    chrono::Local::now().fixed_offset()
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Track {
    pub play_id: i64,
    pub title: String,
    pub artist: String,
    pub album: String,
    pub release_year: String,
    pub image_url: String,
    pub thumbnail_url: String,
    pub show_id: Option<i64>,
    pub airbreak: bool,
    /// When it started on air.
    pub airdate: Option<Time>,
}

impl Track {
    #[cfg(test)]
    pub fn new(play_id: i64, title: &str, artist: &str, album: &str) -> Self {
        Track {
            play_id,
            title: title.into(),
            artist: artist.into(),
            album: album.into(),
            ..Default::default()
        }
    }

    pub fn album_line(&self) -> String {
        join_nonempty(&[&self.album, &self.release_year], " · ")
    }

    /// "Title — Artist", or just the title.
    pub fn label(&self) -> String {
        if self.artist.is_empty() {
            self.title.clone()
        } else {
            format!("{} — {}", self.title, self.artist)
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Show {
    pub show_id: i64,
    pub name: String,
    pub hosts: Vec<String>,
    pub image_url: String,
    pub start: Option<Time>,
}

impl Show {
    #[cfg(test)]
    pub fn new(show_id: i64, name: &str, start: Option<Time>) -> Self {
        Show { show_id, name: name.into(), start, ..Default::default() }
    }

    pub fn label(&self) -> String {
        let hosts = self.hosts.join(" & ");
        if hosts.is_empty() { self.name.clone() } else { format!("{} with {hosts}", self.name) }
    }
}

pub fn join_nonempty(parts: &[&str], sep: &str) -> String {
    parts.iter().filter(|p| !p.is_empty()).copied().collect::<Vec<_>>().join(sep)
}

#[derive(Debug)]
pub struct ParseError(pub String);

impl std::fmt::Display for ParseError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

/// A string field, trimmed; null and missing become "", numbers their text.
fn s(value: Option<&Value>) -> String {
    match value {
        Some(Value::String(text)) => text.trim().to_string(),
        None | Some(Value::Null) => String::new(),
        Some(other) => other.to_string(),
    }
}

fn int(value: Option<&Value>) -> Option<i64> {
    match value? {
        Value::Number(n) => n.as_i64(),
        Value::String(text) => text.trim().parse().ok(),
        _ => None,
    }
}

fn id(data: &Value) -> Result<i64, ParseError> {
    int(data.get("id")).ok_or_else(|| ParseError("missing id".into()))
}

/// An ISO 8601 time with an offset; anything else (naive, malformed) is None.
pub fn parse_time(value: Option<&Value>) -> Option<Time> {
    let text = value?.as_str()?;
    DateTime::parse_from_rfc3339(text).ok()
}

/// One item of /v2/plays/. Anything that is not a song (air breaks,
/// station IDs) becomes an `airbreak` Track.
pub fn parse_play(data: &Value) -> Result<Track, ParseError> {
    let common = Track {
        play_id: id(data)?,
        image_url: s(data.get("image_uri")),
        thumbnail_url: s(data.get("thumbnail_uri")),
        show_id: int(data.get("show")),
        airdate: parse_time(data.get("airdate")),
        ..Default::default()
    };
    if data.get("play_type").and_then(Value::as_str) != Some("trackplay") {
        return Ok(Track { title: "Air break".into(), airbreak: true, ..common });
    }
    let title = s(data.get("song"));
    Ok(Track {
        title: if title.is_empty() { "Unknown title".into() } else { title },
        artist: s(data.get("artist")),
        album: s(data.get("album")),
        release_year: s(data.get("release_date")).chars().take(4).collect(),
        ..common
    })
}

/// Plays with a known air date, oldest first.
pub fn parse_plays(results: &[Value]) -> Result<Vec<Track>, ParseError> {
    let mut plays = results
        .iter()
        .map(parse_play)
        .filter(|t| t.as_ref().map_or(true, |t| t.airdate.is_some()))
        .collect::<Result<Vec<_>, _>>()?;
    plays.sort_by_key(|t| t.airdate);
    Ok(plays)
}

pub fn parse_show(data: &Value) -> Result<Show, ParseError> {
    let name = s(data.get("program_name"));
    let hosts = data
        .get("host_names")
        .and_then(Value::as_array)
        .map(|hosts| {
            hosts
                .iter()
                .filter_map(Value::as_str)
                .filter(|h| !h.is_empty())
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default();
    Ok(Show {
        show_id: id(data)?,
        name: if name.is_empty() { "KEXP".into() } else { name },
        hosts,
        image_url: s(data.get("image_uri")),
        start: parse_time(data.get("start_time")),
    })
}

/// Shows with a known start time, newest first.
pub fn parse_shows(results: &[Value]) -> Result<Vec<Show>, ParseError> {
    let mut shows = results
        .iter()
        .map(parse_show)
        .filter(|s| s.as_ref().map_or(true, |s| s.start.is_some()))
        .collect::<Result<Vec<_>, _>>()?;
    shows.sort_by_key(|s| std::cmp::Reverse(s.start));
    Ok(shows)
}

/// The "results" array of an API page.
pub fn results(data: &Value) -> &[Value] {
    data.get("results").and_then(Value::as_array).map_or(&[], Vec::as_slice)
}

/// 'The Morning Show' sorts under M, as in music libraries.
fn sort_name(name: &str) -> String {
    let folded = name.to_lowercase();
    folded.strip_prefix("the ").map(str::to_string).unwrap_or(folded)
}

/// Group airings by show name: names A-Z (ignoring a leading "The"), each
/// show's airings newest first.
pub fn group_by_program(shows: &[Show]) -> Vec<(String, Vec<Show>)> {
    let mut programs: Vec<(String, Vec<Show>)> = Vec::new();
    for show in shows {
        match programs.iter_mut().find(|(name, _)| *name == show.name) {
            Some((_, airings)) => airings.push(show.clone()),
            None => programs.push((show.name.clone(), vec![show.clone()])),
        }
    }
    for (_, airings) in &mut programs {
        airings.sort_by_key(|s| std::cmp::Reverse(s.start));
    }
    programs.sort_by_key(|(name, _)| sort_name(name));
    programs
}

/// /get_streaming_url/ -> (archive file URL, seconds into it), or None when
/// that moment is not in the archive (too old, or not recorded yet).
pub fn parse_streaming_url(data: &Value) -> Option<(String, f64)> {
    let url = data.get("sg-url").and_then(Value::as_str).filter(|u| !u.is_empty())?;
    let offset = match data.get("sg-offset")? {
        Value::Number(n) => n.as_f64()?,
        Value::String(text) => text.trim().parse().ok()?,
        _ => return None,
    };
    Some((url.to_string(), offset.max(0.0)))
}

/// Stable cache file name for an artwork URL.
pub fn artwork_filename(url: &str) -> String {
    let path = url::Url::parse(url).map(|u| u.path().to_string()).unwrap_or_default();
    let suffix = std::path::Path::new(&path)
        .extension()
        .map(|e| format!(".{}", e.to_string_lossy().to_lowercase()))
        .filter(|e| [".jpg", ".jpeg", ".png", ".webp"].contains(&e.as_str()))
        .unwrap_or_else(|| ".jpg".into());
    let digest = Sha1::digest(url.as_bytes());
    let hex: String = digest.iter().map(|b| format!("{b:02x}")).collect();
    format!("{}{suffix}", &hex[..20])
}

// --- archive navigation (tracks oldest first, as parse_plays returns them) ----

/// "Previous" restarts the song after this long into it.
pub const RESTART_WITHIN: TimeDelta = TimeDelta::seconds(5);

/// The show on air at `when`, with its start and end (the next show's start,
/// or `now` for the show still on air).
pub fn show_span(shows: &[Show], when: Time, now: Time) -> Option<(Show, Time, Time)> {
    let show = shows
        .iter()
        .filter(|s| s.start.is_some_and(|start| start <= when))
        .max_by_key(|s| s.start)?;
    let start = show.start?;
    let end = shows
        .iter()
        .filter_map(|s| s.start)
        .filter(|s| *s > start)
        .min()
        .unwrap_or(now.max(when));
    Some((show.clone(), start, end))
}

pub fn songs(tracks: &[Track]) -> impl Iterator<Item = &Track> {
    tracks.iter().filter(|t| !t.airbreak)
}

/// The play (song or air break) on air at `when`.
pub fn current_play(tracks: &[Track], when: Time) -> Option<&Track> {
    let mut current = None;
    for track in tracks {
        if track.airdate.is_some_and(|a| a > when) {
            break;
        }
        current = Some(track);
    }
    current
}

/// Like a CD player: back to the start of this song, or, within the first
/// few seconds of it, to the start of the song before.
pub fn previous_song_start(tracks: &[Track], when: Time) -> Option<Time> {
    let starts: Vec<Time> = songs(tracks).filter_map(|t| t.airdate).filter(|a| *a <= when).collect();
    let last = *starts.last()?;
    if when - last > RESTART_WITHIN || starts.len() == 1 {
        Some(last)
    } else {
        Some(starts[starts.len() - 2])
    }
}

pub fn next_song_start(tracks: &[Track], when: Time) -> Option<Time> {
    songs(tracks).filter_map(|t| t.airdate).find(|a| *a > when)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn trackplay() -> Value {
        json!({
            "id": 3740662, "show": 68493,
            "image_uri": "https://example.org/art_thumb500.jpg",
            "thumbnail_uri": "https://example.org/art_thumb250.jpg",
            "song": "The Emerald Courtyard",
            "artist": "Menahan Street Band feat. Arthur Verocai & Rogê",
            "album": "Illusions", "release_date": "2026-11-13", "play_type": "trackplay",
        })
    }

    fn t(text: &str) -> Time {
        DateTime::parse_from_rfc3339(text).unwrap()
    }

    #[test]
    fn parse_trackplay() {
        let t = parse_play(&trackplay()).unwrap();
        assert_eq!(
            (t.play_id, t.title.as_str(), t.album.as_str(), t.release_year.as_str()),
            (3740662, "The Emerald Courtyard", "Illusions", "2026")
        );
        assert!(t.artist.ends_with("& Rogê"));
        assert_eq!(t.album_line(), "Illusions · 2026");
        assert!(!t.airbreak);
    }

    #[test]
    fn parse_airbreak_and_missing_fields() {
        let air = json!({"id": 3740661, "show": 68493, "image_uri": "", "play_type": "airbreak"});
        let t = parse_play(&air).unwrap();
        assert!(t.airbreak && t.title == "Air break" && t.image_url.is_empty());
        let t = parse_play(&json!({"id": 1, "play_type": "trackplay", "song": null,
                                   "album": null, "release_date": null}))
        .unwrap();
        assert_eq!((t.title.as_str(), t.album.as_str(), t.album_line().as_str()), ("Unknown title", "", ""));
    }

    #[test]
    fn parse_show_label() {
        let s = parse_show(&json!({"id": 68493, "program_name": "The Midday Show",
                                   "host_names": ["John Richards"]}))
        .unwrap();
        assert_eq!(s.label(), "The Midday Show with John Richards");
        let s = parse_show(&json!({"id": 1, "program_name": "Overnight", "host_names": []})).unwrap();
        assert_eq!(s.label(), "Overnight");
    }

    #[test]
    fn artwork_filename_is_stable() {
        let a = artwork_filename("https://example.org/a/b_thumb500.jpg");
        assert_eq!(a, artwork_filename("https://example.org/a/b_thumb500.jpg"));
        assert!(a.ends_with(".jpg") && a.len() == 24);
        assert!(artwork_filename("https://example.org/img?id=3").ends_with(".jpg"));
        assert!(artwork_filename("https://example.org/x.PNG").ends_with(".png"));
    }

    #[test]
    fn parse_shows_and_group_by_program() {
        let show = |i: i64, name: &str, start: Value| json!({"id": i, "program_name": name, "start_time": start});
        let shows = parse_shows(&[
            show(1, "The Morning Show", json!("2026-12-03T07:03:08-08:00")),
            show(2, "the Midday Show", json!("2026-12-03T10:00:00-08:00")),
            show(3, "The Morning Show", json!("2026-12-04T07:00:00-08:00")),
            show(5, "Early", json!("2026-12-04T05:00:00-08:00")),
            show(4, "Variety Mix", Value::Null),
        ])
        .unwrap();
        assert_eq!(shows.iter().map(|s| s.show_id).collect::<Vec<_>>(), [3, 5, 2, 1]);
        assert_eq!(shows[0].start.unwrap().offset().local_minus_utc(), -8 * 3600);
        let groups = group_by_program(&shows);
        let names: Vec<_> = groups.iter().map(|(n, _)| n.as_str()).collect();
        assert_eq!(names, ["Early", "the Midday Show", "The Morning Show"]);
        assert_eq!(groups[2].1.iter().map(|s| s.show_id).collect::<Vec<_>>(), [3, 1]);
    }

    #[test]
    fn streaming_url() {
        let ok = json!({"sg-url": "https://example.org/a.mp3", "sg-url-next": "x", "sg-offset": 7792});
        assert_eq!(parse_streaming_url(&ok), Some(("https://example.org/a.mp3".into(), 7792.0)));
        assert_eq!(parse_streaming_url(&json!({"sg-url": null, "sg-offset": null})), None);
    }

    fn t0() -> Time {
        t("2026-12-03T07:00:00-08:00")
    }

    fn plays() -> Vec<Track> {
        let play = |i: i64, minutes: i64, kind: &str| {
            json!({"id": i, "play_type": kind, "song": format!("Song {i}"), "artist": "A",
                   "airdate": (t0() + TimeDelta::minutes(minutes)).to_rfc3339()})
        };
        parse_plays(&[
            play(4, 12, "trackplay"),
            play(3, 9, "airbreak"),
            play(2, 4, "trackplay"),
            play(1, 0, "trackplay"),
            json!({"id": 9, "play_type": "trackplay"}),
        ])
        .unwrap()
    }

    #[test]
    fn parse_plays_sorts_oldest_first_and_drops_undated() {
        let p = plays();
        assert_eq!(p.iter().map(|t| t.play_id).collect::<Vec<_>>(), [1, 2, 3, 4]);
        assert_eq!(p[0].airdate, Some(t0()));
    }

    #[test]
    fn current_play_at() {
        let p = plays();
        assert!(current_play(&p, t0() - TimeDelta::seconds(1)).is_none());
        assert_eq!(current_play(&p, t0() + TimeDelta::minutes(10)).unwrap().play_id, 3);
        assert_eq!(current_play(&p, t0() + TimeDelta::minutes(30)).unwrap().play_id, 4);
    }

    #[test]
    fn previous_song_restarts_then_goes_back() {
        let p = plays();
        let m = TimeDelta::minutes;
        assert_eq!(previous_song_start(&p, t0() + m(6)), Some(t0() + m(4)));
        assert_eq!(previous_song_start(&p, t0() + m(4) + TimeDelta::seconds(2)), Some(t0()));
        assert_eq!(previous_song_start(&p, t0() + TimeDelta::seconds(2)), Some(t0()));
        assert_eq!(previous_song_start(&p, t0() + m(10)), Some(t0() + m(4)));
    }

    #[test]
    fn next_song_skips_air_breaks() {
        let p = plays();
        assert_eq!(next_song_start(&p, t0() + TimeDelta::minutes(5)), Some(t0() + TimeDelta::minutes(12)));
        assert_eq!(next_song_start(&p, t0() + TimeDelta::minutes(20)), None);
    }

    #[test]
    fn show_span_bounds() {
        let h = TimeDelta::hours;
        let shows = [Show::new(2, "B", Some(t0() + h(3))), Show::new(1, "A", Some(t0()))];
        let now = t0() + h(4);
        let (show, start, end) = show_span(&shows, t0() + h(1), now).unwrap();
        assert_eq!((show.name.as_str(), start, end), ("A", t0(), t0() + h(3)));
        let (show, _, end) = show_span(&shows, t0() + h(3) + TimeDelta::minutes(5), now).unwrap();
        assert_eq!((show.name.as_str(), end), ("B", now));
        assert!(show_span(&shows, t0() - h(1), now).is_none());
    }
}
