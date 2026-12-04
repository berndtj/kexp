"""Polls the KEXP playlist API and downloads album artwork.

Live, it asks for the latest play. For the archive, it asks for the latest play
before the air time being heard, so songs and notifications follow the archive.
"""

import logging
from collections.abc import Callable
from datetime import datetime
from pathlib import Path

from PySide6.QtCore import QObject, QTimer, Signal
from PySide6.QtGui import QPixmap

from kexp.api import ApiClient, api_url
from kexp.config import cache_dir
from kexp.tracks import Show, Track, artwork_filename, parse_play, parse_show

log = logging.getLogger(__name__)

POLL_MS = 15_000
ART_CACHE_LIMIT = 200
RECENT_PLAYS = 15  # fetched per poll; air breaks are dropped from `recent`
RECENT_SONGS = 12


class NowPlaying(QObject):
    """`changed` fires whenever anything shown changes; `track_changed(Track)`
    fires once per new play, after its artwork is ready (or unavailable);
    `recent_changed` when the list of recent songs (newest first) changes."""

    changed = Signal()
    track_changed = Signal(object)
    recent_changed = Signal()

    def __init__(
        self,
        api: ApiClient,
        clock: Callable[[], datetime | None] = lambda: None,
        parent: QObject | None = None,
    ) -> None:
        super().__init__(parent)
        self._api = api
        self._clock = clock  # air time being heard; None means live
        self._timer = QTimer(self)
        self._timer.setInterval(POLL_MS)
        self._timer.timeout.connect(self.refresh)
        self._busy = False
        self._generation = 0  # bumps on reset() to drop in-flight replies
        self._art_dir = cache_dir() / "artwork"

        self.track: Track | None = None
        self.show: Show | None = None
        self.artwork = QPixmap()
        self.artwork_path: Path | None = None
        self.recent: list[Track] = []

    @property
    def active(self) -> bool:
        return self._timer.isActive()

    def set_active(self, active: bool) -> None:
        """Poll only while someone is listening or looking."""
        if active and not self._timer.isActive():
            self._timer.start()
            self.refresh()
        elif not active and self._timer.isActive():
            self._timer.stop()

    def reset(self) -> None:
        """Forget the current song, e.g. after switching between live and archive."""
        self._generation += 1
        self._busy = False
        self.track = self.show = self.artwork_path = None
        self.artwork = QPixmap()
        self.recent = []
        self.changed.emit()
        self.recent_changed.emit()
        if self.active:
            self.refresh()

    def jump(self) -> None:
        """The archive position moved: look again now, keeping what is shown
        until the answer arrives (no flash of "Loading")."""
        self._generation += 1
        self._busy = False
        if self.active:
            self.refresh()

    def refresh(self) -> None:
        if self._busy:
            return
        self._busy = True
        when = self._clock()
        before = when.isoformat(timespec="seconds") if when else None
        url = api_url("/v2/plays/", limit=RECENT_PLAYS, airdate_before=before)
        self._get(url, self._on_plays, json=True)

    # --- request chain: plays -> (show) -> artwork -> emit ------------------

    def _get(self, url: str, callback, json: bool = False) -> None:
        generation = self._generation

        def guarded(data) -> None:
            if generation == self._generation:
                callback(data)

        (self._api.get_json if json else self._api.get)(url, guarded)

    def _on_plays(self, data) -> None:
        track, plays = None, []
        try:
            results = data.get("results") if isinstance(data, dict) else None
            plays = [parse_play(d) for d in results or []]
            track = plays[0] if plays else None
        except (ValueError, KeyError, TypeError) as exc:
            log.warning("unexpected plays response: %s", exc)

        recent = [t for t in plays if not t.airbreak][:RECENT_SONGS]
        if plays and recent != self.recent:
            self.recent = recent
            self.recent_changed.emit()

        if track is None or (self.track and track.play_id == self.track.play_id):
            self._busy = False
            return
        if track.show_id and (self.show is None or self.show.show_id != track.show_id):
            self._get(
                api_url(f"/v2/shows/{track.show_id}/"), lambda d: self._on_show(track, d), json=True
            )
        else:
            self._load_art(track)

    def _on_show(self, track: Track, data) -> None:
        try:
            if isinstance(data, dict):
                self.show = parse_show(data)
        except (ValueError, KeyError, TypeError) as exc:
            log.warning("unexpected show response: %s", exc)
        self._load_art(track)

    def _load_art(self, track: Track) -> None:
        url = track.image_url or track.thumbnail_url or (self.show.image_url if self.show else "")
        if not url:
            self._finish(track, None)
            return
        path = self._art_dir / artwork_filename(url)
        if path.is_file():
            self._finish(track, path)
        else:
            self._get(url, lambda d: self._on_art(track, path, d))

    def _on_art(self, track: Track, path: Path, data: bytes | None) -> None:
        if data and not QPixmap().loadFromData(data):
            log.warning("artwork is not a readable image: %s", track.image_url)
            data = None
        if data:
            path.parent.mkdir(parents=True, exist_ok=True)
            path.write_bytes(data)
            self._prune_cache()
        self._finish(track, path if data else None)

    def _finish(self, track: Track, path: Path | None) -> None:
        self._busy = False
        self.track = track
        self.artwork_path = path
        self.artwork = QPixmap(str(path)) if path else QPixmap()
        log.info("now playing: %s - %s", track.artist or "-", track.title)
        self.changed.emit()
        self.track_changed.emit(track)

    def load_thumbnail(self, track: Track, done: Callable[[QPixmap], None]) -> None:
        """Small cover art for a list row, from the shared artwork cache."""
        url = track.thumbnail_url or track.image_url
        if not url:
            done(QPixmap())
            return
        path = self._art_dir / artwork_filename(url)
        if path.is_file():
            done(QPixmap(str(path)))
            return

        def on_data(data: bytes | None) -> None:
            pixmap = QPixmap()
            if data and pixmap.loadFromData(data):
                path.parent.mkdir(parents=True, exist_ok=True)
                path.write_bytes(data)
                self._prune_cache()
            done(pixmap)

        self._api.get(url, on_data)

    def _prune_cache(self) -> None:
        files = sorted(self._art_dir.glob("*"), key=lambda p: p.stat().st_mtime, reverse=True)
        for old in files[ART_CACHE_LIMIT:]:
            old.unlink(missing_ok=True)
