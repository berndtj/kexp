"""Find the Spotify track for a KEXP play. No Qt here.

KEXP's playlist writes titles and artists the way DJs log them: "(edit)",
"feat. X", "Live on KEXP", accents and "&" vs "and". Matching is therefore
done on normalised text, with a few search queries from strict to loose,
and a similarity score so a wrong song is never saved.
"""

import re
import unicodedata
from difflib import SequenceMatcher

from kexp.tracks import Track

_FEAT = re.compile(r"\s+(?:feat\.?|ft\.?|featuring|with)\s+.*$", re.IGNORECASE)
_BRACKETS = re.compile(r"\s*[\(\[][^)\]]*[\)\]]")
_DASH_SUFFIX = re.compile(
    r"\s+-\s+.*\b(live|remaster(ed)?|edit|version|mix|mono|stereo|single|demo|kexp)\b.*$",
    re.IGNORECASE,
)
MATCH_THRESHOLD = 0.75


def normalize(text: str) -> str:
    """Lower case, no accents or punctuation, '&' -> 'and', single spaces."""
    text = unicodedata.normalize("NFKD", text)
    text = "".join(c for c in text if not unicodedata.combining(c)).casefold()
    text = text.replace("&", " and ")
    text = re.sub(r"[^\w\s]", " ", text)
    return " ".join(text.split())


def clean_title(title: str) -> str:
    """'Song (Radio Edit) [feat. X] - Live on KEXP' -> 'Song'."""
    cleaned = _DASH_SUFFIX.sub("", _BRACKETS.sub("", title)).strip()
    return cleaned or title.strip()


def primary_artist(artist: str) -> str:
    """'Band feat. Guest & Other' -> 'Band'."""
    cleaned = _FEAT.sub("", artist).strip()
    return cleaned or artist.strip()


def track_key(track: Track) -> str:
    """Identifies a song across plays, to remember what was saved."""
    return f"{normalize(primary_artist(track.artist))}|{normalize(clean_title(track.title))}"


def search_queries(track: Track) -> list[str]:
    """Spotify search queries, strictest first."""
    title, artist = clean_title(track.title), primary_artist(track.artist)
    queries = [f"track:{title} artist:{artist}"]
    if track.album:
        queries.insert(0, f"track:{title} artist:{artist} album:{clean_title(track.album)}")
    queries.append(f"{title} {artist}")
    return list(dict.fromkeys(queries))


def _similar(a: str, b: str) -> float:
    a, b = normalize(a), normalize(b)
    if not a or not b:
        return 0.0
    if a == b:
        return 1.0
    if a in b or b in a:  # "Band" vs "Band and Guest"
        return 0.9
    return SequenceMatcher(None, a, b).ratio()


def score(track: Track, item: dict) -> float:
    """0..1 similarity of a Spotify track object to a KEXP play."""
    title = _similar(clean_title(track.title), clean_title(item.get("name") or ""))
    artists = [a.get("name") or "" for a in item.get("artists") or []]
    artist = max(
        [_similar(primary_artist(track.artist), a) for a in artists]
        + [_similar(track.artist, ", ".join(artists))],
        default=0.0,
    )
    value = 0.6 * title + 0.4 * artist
    album = (item.get("album") or {}).get("name") or ""
    if track.album and album and _similar(clean_title(track.album), clean_title(album)) > 0.9:
        value = min(1.0, value + 0.05)
    return value


def best_match(track: Track, items: list[dict]) -> dict | None:
    """The best-scoring result, if it is a confident match."""
    scored = [(score(track, item), item) for item in items if item and item.get("uri")]
    if not scored:
        return None
    best_score, best = max(scored, key=lambda pair: pair[0])
    return best if best_score >= MATCH_THRESHOLD else None
