"""The archived show being heard: its time span, its songs, and song-by-song
navigation (previous / next song, skip by minutes) for the window's timeline
and the desktop media controls."""

import logging
from datetime import datetime, timedelta

from PySide6.QtCore import QObject, QTimer, Signal

from kexp.api import ApiClient, api_url
from kexp.archive import Archive
from kexp.player import Player
from kexp.tracks import (
    Show,
    Track,
    next_song_start,
    parse_plays,
    previous_song_start,
    show_span,
)

log = logging.getLogger(__name__)

FOLLOW_MS = 5_000  # notice when playback carries on into the next show
SKIP = timedelta(minutes=15)
PLAYS_LIMIT = 200  # a 3-hour show has about 50


class ShowPlaylist(QObject):
    """`changed` fires when the show (span) or its song list changes."""

    changed = Signal()

    def __init__(
        self, api: ApiClient, archive: Archive, player: Player, parent: QObject | None = None
    ) -> None:
        super().__init__(parent)
        self._api = api
        self._archive = archive
        self._player = player
        self.show: Show | None = None
        self.start: datetime | None = None
        self.end: datetime | None = None
        self.tracks: list[Track] = []  # oldest first, air breaks included
        self._request = 0

        self._timer = QTimer(self)
        self._timer.setInterval(FOLLOW_MS)
        self._timer.timeout.connect(self._follow)
        self._timer.start()
        for signal in (player.source_changed, player.position_jumped):
            signal.connect(self._follow)
        archive.shows_changed.connect(self._follow)
        self._follow()

    # --- navigation -------------------------------------------------------

    @property
    def active(self) -> bool:
        return self.start is not None

    def previous_song(self) -> None:
        when = self._player.airtime()
        if when is None:
            return
        target = previous_song_start(self.tracks, when)
        self._player.seek_to(target if target else self.start or when)

    def next_song(self) -> None:
        when = self._player.airtime()
        if when is None:
            return
        target = next_song_start(self.tracks, when)
        if target is None and self.end and self.end - when > timedelta(seconds=1):
            target = self.end  # on into the next show
        if target is not None:
            self._player.seek_to(target)

    def can_next(self) -> bool:
        when = self._player.airtime()
        return when is not None and (
            next_song_start(self.tracks, when) is not None or self._before_now(self.end, when)
        )

    def skip(self, delta: timedelta = SKIP) -> None:
        when = self._player.airtime()
        if when is None:
            return
        target = when + delta
        now = datetime.now().astimezone()
        self._player.seek_to(min(target, now - timedelta(minutes=1)))

    def _before_now(self, end: datetime | None, when: datetime) -> bool:
        return end is not None and when < end < datetime.now().astimezone()

    # --- following the player --------------------------------------------

    def _follow(self, *_args) -> None:
        when = self._player.airtime()
        span = None
        if when is not None:
            span = show_span(self._archive.shows, when, datetime.now().astimezone())
        if span is None:
            if self.start is not None:
                self.show = self.start = self.end = None
                self.tracks = []
                self._request += 1
                self.changed.emit()
            return
        show, start, end = span
        if (start, end) == (self.start, self.end) and show == self.show:
            return
        self.show, self.start, self.end = show, start, end
        self.tracks = []
        self.changed.emit()
        self._load()

    def _load(self) -> None:
        self._request += 1
        request = self._request
        url = api_url(
            "/v2/plays/",
            limit=PLAYS_LIMIT,
            airdate_after=self.start.isoformat(timespec="seconds"),
            airdate_before=self.end.isoformat(timespec="seconds"),
        )
        self._api.get_json(url, lambda data: self._on_plays(request, data))

    def _on_plays(self, request: int, data) -> None:
        if request != self._request or not isinstance(data, dict):
            return
        try:
            self.tracks = parse_plays(data.get("results") or [])
        except (KeyError, TypeError, ValueError) as exc:
            log.warning("unexpected plays response: %s", exc)
            return
        log.info("show playlist: %d plays", len(self.tracks))
        self.changed.emit()
