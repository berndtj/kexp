"""Parsing of KEXP API responses (https://api.kexp.org/v2/). No Qt here."""

import hashlib
from dataclasses import dataclass, field
from datetime import date, datetime
from pathlib import PurePosixPath
from urllib.parse import urlparse


@dataclass(frozen=True)
class Track:
    play_id: int
    title: str
    artist: str = ""
    album: str = ""
    release_year: str = ""
    image_url: str = ""
    thumbnail_url: str = ""
    show_id: int | None = None
    airbreak: bool = False

    @property
    def album_line(self) -> str:
        return " · ".join(p for p in (self.album, self.release_year) if p)


@dataclass(frozen=True)
class Show:
    show_id: int
    name: str
    hosts: list[str] = field(default_factory=list)
    image_url: str = ""
    start: datetime | None = None  # timezone-aware

    @property
    def label(self) -> str:
        hosts = " & ".join(self.hosts)
        return f"{self.name} with {hosts}" if hosts else self.name


def _s(value) -> str:
    return (value or "").strip() if isinstance(value, str) or value is None else str(value)


def parse_play(data: dict) -> Track:
    """Turn one item of /v2/plays/ into a Track. Anything that is not a song
    (air breaks, station IDs) becomes an `airbreak` Track."""
    common = {
        "play_id": int(data["id"]),
        "image_url": _s(data.get("image_uri")),
        "thumbnail_url": _s(data.get("thumbnail_uri")),
        "show_id": data.get("show"),
    }
    if data.get("play_type") != "trackplay":
        return Track(title="Air break", airbreak=True, **common)
    return Track(
        title=_s(data.get("song")) or "Unknown title",
        artist=_s(data.get("artist")),
        album=_s(data.get("album")),
        release_year=_s(data.get("release_date"))[:4],
        **common,
    )


def _datetime(value) -> datetime | None:
    try:
        parsed = datetime.fromisoformat(value) if value else None
    except (TypeError, ValueError):
        return None
    return parsed if parsed and parsed.tzinfo else None


def parse_show(data: dict) -> Show:
    return Show(
        show_id=int(data["id"]),
        name=_s(data.get("program_name")) or "KEXP",
        hosts=[h for h in (data.get("host_names") or []) if h],
        image_url=_s(data.get("image_uri")),
        start=_datetime(data.get("start_time")),
    )


def parse_shows(results: list[dict]) -> list[Show]:
    """Shows with a known start time, newest first."""
    shows = [parse_show(d) for d in results]
    return sorted((s for s in shows if s.start), key=lambda s: s.start, reverse=True)


def group_by_day(shows: list[Show]) -> list[tuple[date, list[Show]]]:
    """Group by local calendar day: newest day first, shows in airing order."""
    days: dict[date, list[Show]] = {}
    for show in shows:
        days.setdefault(show.start.astimezone().date(), []).append(show)
    return [
        (day, sorted(day_shows, key=lambda s: s.start))
        for day, day_shows in sorted(days.items(), reverse=True)
    ]


def parse_streaming_url(data: dict) -> tuple[str, float] | None:
    """/get_streaming_url/ -> (archive file URL, seconds into it), or None
    when that moment is not in the archive (too old, or not recorded yet)."""
    url, offset = data.get("sg-url"), data.get("sg-offset")
    if not url or offset is None:
        return None
    try:
        return str(url), max(0.0, float(offset))
    except (TypeError, ValueError):
        return None


def artwork_filename(url: str) -> str:
    """Stable cache file name for an artwork URL."""
    suffix = PurePosixPath(urlparse(url).path).suffix.lower()
    if suffix not in (".jpg", ".jpeg", ".png", ".webp"):
        suffix = ".jpg"
    return hashlib.sha1(url.encode()).hexdigest()[:20] + suffix
