"""Playback of the KEXP live stream and of archived shows.

Live: `stop()` drops the connection rather than pausing, so resuming always
picks up the live broadcast instead of a stale buffer.

Archive: the player tracks the *air time* being heard (when it was broadcast).
Stopping remembers it and Play resumes from there. Archive files are 3-hour
blocks; at the end of one, the next is looked up from the air time, so a show
plays straight through block boundaries. Lost connections reconnect in both
modes, with growing delays.
"""

import logging
from collections.abc import Callable
from datetime import datetime, timedelta
from enum import StrEnum

from PySide6.QtCore import QObject, QTimer, QUrl, Signal
from PySide6.QtMultimedia import QAudioOutput, QMediaPlayer

from kexp.tracks import Show

log = logging.getLogger(__name__)

# quality key -> (menu label, live stream URL)
STREAMS = {
    "high": ("High quality (AAC 160 kbps)", "https://kexp.streamguys1.com/kexp160.aac"),
    "standard": ("Standard (MP3 128 kbps)", "https://kexp-mp3-128.streamguys1.com/kexp128.mp3"),
}
DEFAULT_QUALITY = "high"

MIN_RETRY_MS = 2_000
MAX_RETRY_MS = 60_000
MIN_BLOCK_MS = 5_000  # an archive block "ending" sooner than this is a failure

# resolver(when, done): see kexp.archive.Archive.resolve
Resolver = Callable[[datetime, Callable[[str | None, bool], None]], None]


class Status(StrEnum):
    STOPPED = "Stopped"
    CONNECTING = "Connecting…"
    BUFFERING = "Buffering…"
    PLAYING = "Playing"
    RECONNECTING = "Reconnecting…"


def perceptual_to_linear(percent: int) -> float:
    """Map a 0-100 volume slider to linear gain so steps sound even."""
    p = max(0, min(100, percent)) / 100
    return p**3


class Player(QObject):
    status_changed = Signal(str)
    volume_changed = Signal(int)
    muted_changed = Signal(bool)
    quality_changed = Signal(str)
    source_changed = Signal()  # switched between live and an archived show
    stream_lost = Signal(str)  # emitted once per outage, with the reason
    archive_unavailable = Signal(object)  # datetime not (yet) in the archive

    def __init__(
        self,
        quality: str,
        volume: int,
        muted: bool = False,
        resolver: Resolver | None = None,
        parent: QObject | None = None,
    ) -> None:
        super().__init__(parent)
        self._audio = QAudioOutput(self)
        self._player = QMediaPlayer(self)
        self._player.setAudioOutput(self._audio)
        self._resolver = resolver

        self._wanted = False  # user wants audio; drives reconnects
        self._status = Status.STOPPED
        self._retry_ms = MIN_RETRY_MS
        self._in_outage = False
        self._retry = QTimer(self, singleShot=True)
        self._retry.timeout.connect(self._start)

        # Archive state. _show is None while live.
        self._show: Show | None = None
        self._resume_at: datetime | None = None  # where the next start begins
        self._started_at: datetime | None = None  # air time at source position 0
        self._position_ms = 0  # last known position in the current source
        self._request = 0  # bumps to ignore stale archive lookups

        self._quality = quality if quality in STREAMS else DEFAULT_QUALITY
        self._volume = -1
        self._muted: bool | None = None
        self.set_volume(volume)
        self.set_muted(muted)

        self._player.mediaStatusChanged.connect(self._on_media_status)
        self._player.errorOccurred.connect(self._on_error)
        self._player.positionChanged.connect(self._on_position)

    # --- public API -------------------------------------------------------

    @property
    def is_playing(self) -> bool:
        return self._wanted

    @property
    def status(self) -> Status:
        return self._status

    @property
    def quality(self) -> str:
        return self._quality

    @property
    def volume(self) -> int:
        return self._volume

    @property
    def muted(self) -> bool:
        return bool(self._muted)

    @property
    def is_live(self) -> bool:
        return self._show is None

    @property
    def archive_show(self) -> Show | None:
        return self._show

    def airtime(self) -> datetime | None:
        """When the audio being heard was broadcast; None while live."""
        if self._show is None:
            return None
        if self._started_at is not None:
            return self._started_at + timedelta(milliseconds=self._position_ms)
        return self._resume_at

    def play(self) -> None:
        self._retry_ms = MIN_RETRY_MS
        self._in_outage = False
        self._start()

    def play_live(self) -> None:
        if self._show is not None:
            self._halt()
            self._show = self._resume_at = None
            self.source_changed.emit()
        self.play()

    def play_archive(self, show: Show, at: datetime | None = None) -> None:
        if self._resolver is None or show.start is None:
            return
        self._halt()
        self._show = show
        self._resume_at = at or show.start
        self.source_changed.emit()
        self.play()

    def stop(self) -> None:
        self._halt()
        self._set_status(Status.STOPPED)

    def toggle(self) -> None:
        self.stop() if self._wanted else self.play()

    def set_quality(self, quality: str) -> None:
        quality = quality if quality in STREAMS else DEFAULT_QUALITY
        if quality == self._quality:
            return
        self._quality = quality
        self.quality_changed.emit(quality)
        if self._wanted and self.is_live:
            self.play()  # reconnect to the new stream

    def set_volume(self, percent: int) -> None:
        percent = max(0, min(100, int(percent)))
        if percent != self._volume:
            self._volume = percent
            self._audio.setVolume(perceptual_to_linear(percent))
            self.volume_changed.emit(percent)

    def set_muted(self, muted: bool) -> None:
        if muted != self._muted:
            self._muted = muted
            self._audio.setMuted(muted)
            self.muted_changed.emit(muted)

    def set_audio_buffer_output(self, output) -> None:
        """Receive a copy of the decoded audio (used by the tray visualizer)."""
        self._player.setAudioBufferOutput(output)

    # --- internals --------------------------------------------------------

    def _halt(self) -> None:
        """Stop audio and networking, remembering the archive position."""
        self._hold_position()
        self._wanted = False
        self._retry.stop()
        self._request += 1
        self._player.stop()
        self._player.setSource(QUrl())  # close the HTTP connection

    def _hold_position(self) -> None:
        if self._show is not None and self._started_at is not None:
            self._resume_at = self.airtime()
        self._started_at = None
        self._position_ms = 0

    def _start(self) -> None:
        self._wanted = True
        self._retry.stop()
        self._set_status(Status.CONNECTING)
        if self._show is None:
            self._open(STREAMS[self._quality][1], None)
            return
        self._request += 1
        request, when = self._request, self._resume_at
        self._resolver(when, lambda url, ok: self._on_resolved(request, when, url, ok))

    def _on_resolved(self, request: int, when: datetime, url: str | None, ok: bool) -> None:
        if request != self._request or not self._wanted:
            return  # superseded by a newer start, or stopped meanwhile
        if not ok:
            self._schedule_reconnect("could not reach the KEXP archive")
        elif url is None:
            log.info("%s is not in the archive", when.isoformat())
            self._wanted = False
            self._set_status(Status.STOPPED)
            self.archive_unavailable.emit(when)
        else:
            self._open(url, when)

    def _open(self, url: str, started_at: datetime | None) -> None:
        log.info("connecting to %s", url.split("?")[0])
        self._started_at = started_at
        self._position_ms = 0
        self._player.setSource(QUrl())  # force a fresh connection
        self._player.setSource(QUrl(url))
        self._player.play()

    def _set_status(self, status: Status) -> None:
        if status != self._status:
            self._status = status
            log.debug("status: %s", status)
            self.status_changed.emit(str(status))

    def _on_position(self, ms: int) -> None:
        if ms > 0:
            self._position_ms = ms

    def _on_media_status(self, status: QMediaPlayer.MediaStatus) -> None:
        if not self._wanted or self._retry.isActive():
            return
        S = QMediaPlayer.MediaStatus
        if status == S.LoadingMedia:
            self._set_status(Status.CONNECTING)
        elif status in (S.BufferingMedia, S.StalledMedia):
            self._set_status(Status.BUFFERING)
        elif status == S.BufferedMedia:
            self._retry_ms = MIN_RETRY_MS
            self._in_outage = False
            self._set_status(Status.PLAYING)
        elif status == S.EndOfMedia and self._show is not None and self._position_ms > MIN_BLOCK_MS:
            log.info("archive block ended; continuing")
            self._hold_position()
            self._start()
        elif status in (S.EndOfMedia, S.InvalidMedia):
            self._schedule_reconnect("stream ended" if status == S.EndOfMedia else "invalid stream")

    def _on_error(self, error: QMediaPlayer.Error, message: str) -> None:
        if error != QMediaPlayer.Error.NoError and self._wanted:
            self._schedule_reconnect(message or str(error))

    def _schedule_reconnect(self, reason: str) -> None:
        if self._retry.isActive():
            return
        log.warning("%s; reconnecting in %.0fs", reason, self._retry_ms / 1000)
        self._set_status(Status.RECONNECTING)
        self._hold_position()
        self._player.stop()
        self._retry.start(self._retry_ms)
        self._retry_ms = min(self._retry_ms * 2, MAX_RETRY_MS)
        if not self._in_outage:
            self._in_outage = True
            self.stream_lost.emit(reason)
