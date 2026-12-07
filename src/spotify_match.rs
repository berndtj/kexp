//! Find the Spotify track for a KEXP play. No UI here.
//!
//! KEXP's playlist writes titles and artists the way DJs log them: "(edit)",
//! "feat. X", "Live on KEXP", accents and "&" vs "and". Matching is therefore
//! done on normalised text, with a few search queries from strict to loose,
//! and a similarity score so a wrong song is never saved.

use std::collections::HashMap;
use std::sync::LazyLock;

use regex::Regex;
use serde_json::Value;
use unicode_normalization::{UnicodeNormalization, char::is_combining_mark};

use crate::tracks::Track;

static FEAT: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)\s+(?:feat\.?|ft\.?|featuring|with)\s+.*$").unwrap());
static BRACKETS: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\s*[\(\[][^)\]]*[\)\]]").unwrap());
static DASH_SUFFIX: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)\s+-\s+.*\b(live|remaster(ed)?|edit|version|mix|mono|stereo|single|demo|kexp)\b.*$").unwrap()
});
static PUNCTUATION: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"[^\w\s]").unwrap());
pub const MATCH_THRESHOLD: f64 = 0.75;

/// Lower case, no accents or punctuation, '&' -> 'and', single spaces.
pub fn normalize(text: &str) -> String {
    let stripped: String = text.nfkd().filter(|c| !is_combining_mark(*c)).collect::<String>().to_lowercase();
    let stripped = stripped.replace('&', " and ");
    let stripped = PUNCTUATION.replace_all(&stripped, " ");
    stripped.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// 'Song (Radio Edit) [feat. X] - Live on KEXP' -> 'Song'.
pub fn clean_title(title: &str) -> String {
    let cleaned = BRACKETS.replace_all(title, "");
    let cleaned = DASH_SUFFIX.replace_all(&cleaned, "");
    let cleaned = cleaned.trim();
    if cleaned.is_empty() { title.trim().to_string() } else { cleaned.to_string() }
}

/// 'Band feat. Guest & Other' -> 'Band'.
pub fn primary_artist(artist: &str) -> String {
    let cleaned = FEAT.replace_all(artist, "");
    let cleaned = cleaned.trim();
    if cleaned.is_empty() { artist.trim().to_string() } else { cleaned.to_string() }
}

/// Identifies a song across plays, to remember what was saved.
pub fn track_key(track: &Track) -> String {
    format!("{}|{}", normalize(&primary_artist(&track.artist)), normalize(&clean_title(&track.title)))
}

/// Spotify search queries, strictest first.
pub fn search_queries(track: &Track) -> Vec<String> {
    let (title, artist) = (clean_title(&track.title), primary_artist(&track.artist));
    let mut queries = vec![format!("track:{title} artist:{artist}")];
    if !track.album.is_empty() {
        queries.insert(0, format!("track:{title} artist:{artist} album:{}", clean_title(&track.album)));
    }
    queries.push(format!("{title} {artist}"));
    let mut unique = Vec::new();
    for q in queries {
        if !unique.contains(&q) {
            unique.push(q);
        }
    }
    unique
}

fn similar(a: &str, b: &str) -> f64 {
    let (a, b) = (normalize(a), normalize(b));
    if a.is_empty() || b.is_empty() {
        return 0.0;
    }
    if a == b {
        return 1.0;
    }
    if a.contains(&b) || b.contains(&a) {
        return 0.9; // "Band" vs "Band and Guest"
    }
    ratio(&a, &b)
}

fn str_field<'a>(value: &'a Value, key: &str) -> &'a str {
    value.get(key).and_then(Value::as_str).unwrap_or("")
}

/// 0..1 similarity of a Spotify track object to a KEXP play.
pub fn score(track: &Track, item: &Value) -> f64 {
    let title = similar(&clean_title(&track.title), &clean_title(str_field(item, "name")));
    let artists: Vec<&str> = item
        .get("artists")
        .and_then(Value::as_array)
        .map(|a| a.iter().map(|a| str_field(a, "name")).collect())
        .unwrap_or_default();
    let primary = primary_artist(&track.artist);
    let artist = artists
        .iter()
        .map(|a| similar(&primary, a))
        .chain([similar(&track.artist, &artists.join(", "))])
        .fold(0.0, f64::max);
    let mut value = 0.6 * title + 0.4 * artist;
    let album = item.get("album").map(|a| str_field(a, "name")).unwrap_or("");
    if !track.album.is_empty() && !album.is_empty() && similar(&clean_title(&track.album), &clean_title(album)) > 0.9 {
        value = (value + 0.05).min(1.0);
    }
    value
}

/// The best-scoring result, if it is a confident match.
pub fn best_match<'a>(track: &Track, items: &'a [Value]) -> Option<&'a Value> {
    let mut best: Option<(f64, &Value)> = None;
    for item in items {
        if item.get("uri").and_then(Value::as_str).is_none_or(str::is_empty) {
            continue;
        }
        let s = score(track, item);
        if best.is_none_or(|(b, _)| s > b) {
            best = Some((s, item));
        }
    }
    best.filter(|(s, _)| *s >= MATCH_THRESHOLD).map(|(_, item)| item)
}

// --- difflib.SequenceMatcher(None, a, b).ratio(), on characters ---------------

/// Python's difflib ratio: 2 * matches / total length, where matches come from
/// recursively taking the longest common block.
pub fn ratio(a: &str, b: &str) -> f64 {
    let a: Vec<char> = a.chars().collect();
    let b: Vec<char> = b.chars().collect();
    let total = a.len() + b.len();
    if total == 0 {
        return 1.0;
    }
    let matches: usize = matching_blocks(&a, &b).iter().map(|&(_, _, n)| n).sum();
    2.0 * matches as f64 / total as f64
}

fn matching_blocks(a: &[char], b: &[char]) -> Vec<(usize, usize, usize)> {
    // b2j without junk; "popular" elements dropped as difflib's autojunk does.
    let mut b2j: HashMap<char, Vec<usize>> = HashMap::new();
    for (j, c) in b.iter().enumerate() {
        b2j.entry(*c).or_default().push(j);
    }
    if b.len() >= 200 {
        let ntest = b.len() / 100 + 1;
        b2j.retain(|_, idx| idx.len() <= ntest);
    }

    let find_longest = |alo: usize, ahi: usize, blo: usize, bhi: usize| {
        let (mut besti, mut bestj, mut bestsize) = (alo, blo, 0usize);
        let mut j2len: HashMap<usize, usize> = HashMap::new();
        for (i, item) in a.iter().enumerate().take(ahi).skip(alo) {
            let mut new: HashMap<usize, usize> = HashMap::new();
            if let Some(js) = b2j.get(item) {
                for &j in js {
                    if j < blo {
                        continue;
                    }
                    if j >= bhi {
                        break;
                    }
                    let k = j.checked_sub(1).and_then(|p| j2len.get(&p)).copied().unwrap_or(0) + 1;
                    new.insert(j, k);
                    if k > bestsize {
                        besti = i + 1 - k;
                        bestj = j + 1 - k;
                        bestsize = k;
                    }
                }
            }
            j2len = new;
        }
        // Extend over "popular" elements, which b2j left out.
        while besti > alo && bestj > blo && a[besti - 1] == b[bestj - 1] {
            besti -= 1;
            bestj -= 1;
            bestsize += 1;
        }
        while besti + bestsize < ahi && bestj + bestsize < bhi && a[besti + bestsize] == b[bestj + bestsize] {
            bestsize += 1;
        }
        (besti, bestj, bestsize)
    };

    let mut queue = vec![(0, a.len(), 0, b.len())];
    let mut blocks = Vec::new();
    while let Some((alo, ahi, blo, bhi)) = queue.pop() {
        let (i, j, k) = find_longest(alo, ahi, blo, bhi);
        if k > 0 {
            blocks.push((i, j, k));
            if alo < i && blo < j {
                queue.push((alo, i, blo, j));
            }
            if i + k < ahi && j + k < bhi {
                queue.push((i + k, ahi, j + k, bhi));
            }
        }
    }
    blocks.sort();
    blocks
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn item(name: &str, artists: &[&str], album: &str, uri: &str) -> Value {
        json!({"name": name, "uri": uri, "artists": artists.iter().map(|a| json!({"name": a})).collect::<Vec<_>>(),
               "album": {"name": album}})
    }

    #[test]
    fn normalize_and_cleaning() {
        assert_eq!(normalize("Rogê & Friends!"), "roge and friends");
        assert_eq!(clean_title("Song (Radio Edit) [feat. X]"), "Song");
        assert_eq!(clean_title("Song - Live on KEXP"), "Song");
        assert_eq!(clean_title("Song - Remastered 2011"), "Song");
        assert_eq!(clean_title("Under Pressure - Pt. 2"), "Under Pressure - Pt. 2");
        assert_eq!(primary_artist("Menahan Street Band feat. Arthur Verocai & Rogê"), "Menahan Street Band");
        assert_eq!(primary_artist("Simon & Garfunkel"), "Simon & Garfunkel");
    }

    #[test]
    fn queries_go_strict_to_loose() {
        let t = Track::new(1, "From Healer to Dealer (edit)", "A ft. B", "LP");
        assert_eq!(
            search_queries(&t),
            [
                "track:From Healer to Dealer artist:A album:LP",
                "track:From Healer to Dealer artist:A",
                "From Healer to Dealer A",
            ]
        );
    }

    #[test]
    fn best_match_prefers_the_right_song() {
        let t = Track::new(1, "Continuation (edit)", "Factory Floor", "One Trip");
        let results = [
            item("Continuation", &["Some Cover Band"], "", "spotify:track:cover"),
            item("Continuation", &["Factory Floor"], "One Trip", "spotify:track:right"),
            item("Continuum", &["Factory Floor"], "", "spotify:track:near"),
        ];
        assert_eq!(best_match(&t, &results).unwrap()["uri"], "spotify:track:right");
    }

    #[test]
    fn best_match_refuses_a_wrong_song() {
        let t = Track::new(1, "Lanterns Over the Sound", "The Example Ensemble", "");
        assert!(best_match(&t, &[item("Something Else", &["Another Artist"], "", "x")]).is_none());
        assert!(best_match(&t, &[]).is_none());
    }

    #[test]
    fn featured_artists_still_match() {
        let t = Track::new(1, "The Emerald Courtyard", "Menahan Street Band feat. Arthur Verocai & Rogê", "");
        let hit = item("The Emerald Courtyard", &["Menahan Street Band", "Arthur Verocai", "Rogê"], "", "x");
        assert_eq!(best_match(&t, std::slice::from_ref(&hit)), Some(&hit));
    }

    #[test]
    fn track_key_ignores_noise() {
        let a = Track::new(1, "Song (edit)", "Band feat. Guest", "");
        let b = Track::new(2, "Song", "BAND", "");
        assert_eq!(track_key(&a), track_key(&b));
    }

    #[test]
    fn difflib_ratio_matches_python() {
        // Values from Python's difflib.SequenceMatcher(None, a, b).ratio().
        assert!((ratio("continuation", "continuum") - 0.6666666666666666).abs() < 1e-9);
        assert!((ratio("abcd", "bcde") - 0.75).abs() < 1e-9);
        assert_eq!(ratio("", ""), 1.0);
        assert!((ratio("lanterns over the sound", "something else") - 0.2702702702702703).abs() < 1e-9);
        assert!((ratio("menahan street band", "arthur verocai") - 0.12121212121212122).abs() < 1e-9);
        // Long strings: difflib's "autojunk" ignores very common characters.
        let (a, b) = ("x".repeat(150) + &"ab".repeat(60), "ab".repeat(70) + &"x".repeat(140));
        assert_eq!(ratio(&a, &b), 0.0);
    }
}
