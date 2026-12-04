"""KEXP's two-week show archive: the list of shows, and where to stream from."""

import logging
from collections.abc import Callable
from datetime import datetime, timedelta

from PySide6.QtCore import QObject, QTimer, Signal

from kexp.api import USER_AGENT, ApiClient, api_url
from kexp.archive_proxy import ArchiveProxy
from kexp.tracks import Show, parse_shows, parse_streaming_url

log = logging.getLogger(__name__)

ARCHIVE_DAYS = 14
REFRESH_MS = 30 * 60_000

# done(url, ok): url to play from the requested moment; (None, True) means
# that moment is not in the archive; ok=False means the API was unreachable.
ResolveDone = Callable[[str | None, bool], None]


class Archive(QObject):
    shows_changed = Signal()

    def __init__(self, api: ApiClient, parent: QObject | None = None) -> None:
        super().__init__(parent)
        self._api = api
        self._proxy = ArchiveProxy(USER_AGENT)
        self.shows: list[Show] = []
        self._timer = QTimer(self)
        self._timer.setInterval(REFRESH_MS)
        self._timer.timeout.connect(self.refresh)
        self._timer.start()
        self.refresh()

    def close(self) -> None:
        self._proxy.close()

    def refresh(self) -> None:
        now = datetime.now().astimezone()
        url = api_url(
            "/v2/shows/",
            limit=500,
            start_time_after=(now - timedelta(days=ARCHIVE_DAYS)).isoformat(timespec="seconds"),
            start_time_before=now.isoformat(timespec="seconds"),
        )
        self._api.get_json(url, self._on_shows)

    def _on_shows(self, data) -> None:
        if not isinstance(data, dict):
            return
        try:
            shows = parse_shows(data.get("results") or [])
        except (KeyError, TypeError, ValueError) as exc:
            log.warning("unexpected shows response: %s", exc)
            return
        if shows != self.shows:
            self.shows = shows
            log.info("archive: %d shows", len(shows))
            self.shows_changed.emit()

    def resolve(self, when: datetime, done: ResolveDone) -> None:
        """Find a stream URL that starts playing at `when`."""
        url = api_url("/get_streaming_url/", timestamp=when.isoformat(timespec="seconds"), location=1)

        def on_reply(data) -> None:
            if not isinstance(data, dict):
                done(None, False)
                return
            found = parse_streaming_url(data)
            if found is None:
                done(None, True)
            else:
                done(self._proxy.url_for(*found), True)

        self._api.get_json(url, on_reply)
