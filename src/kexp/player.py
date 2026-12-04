"""Playback of the KEXP live stream and archived shows, on GStreamer.

Signal chain:

    playbin (HTTP, buffering, decoding)
      -> audioconvert/resample to 44.1 kHz float stereo
      -> tap (copies what is about to be heard, for the bars and the leveller)
      -> leveller volume -> 3-band EQ -> compressor -> limiter
      -> PipeWire (or the chosen output device)

Live: `stop()` drops the connection rather than pausing, so Play always starts
at the current broadcast instead of a stale buffer.

Archive: the player tracks the *air time* being heard. GStreamer seeks within
KEXP's 3-hour archive files directly. Stopping remembers the air time and Play
resumes there. At the end of a block, the next one is looked up from the air
time, so a show plays straight through block boundaries.

GStreamer's bus is watched through GLib, which Qt's event loop also runs on
Linux, so every handler here runs on the main thread.
"""

import collections
import logging
from collections.abc import Callable
from dataclasses import dataclass
from datetime import datetime, timedelta
from enum import StrEnum

import gi
import numpy as np

gi.require_version("Gst", "1.0")
from gi.repository import Gst
from PySide6.QtCore import QObject, QTimer, Signal

from kexp import ICON_NAME
from kexp.loudness import Leveller
from kexp.spectrum import SAMPLE_RATE as TAP_OUT_RATE
from kexp.tracks import Show

Gst.init(None)
log = logging.getLogger(__name__)

# quality key -> (menu label, live stream URL)
STREAMS = {
    "high": ("High quality (AAC 160 kbps)", "https://kexp.streamguys1.com/kexp160.aac"),
    "standard": ("Standard (MP3 128 kbps)", "https://kexp-mp3-128.streamguys1.com/kexp128.mp3"),
}
DEFAULT_QUALITY = "high"

# sound key -> (menu label, EQ gains in dB at ~100 Hz / 1.1 kHz / 11 kHz, compress)
SOUNDS = {
    "normal": ("Normal", (0.0, 0.0, 0.0), False),
    "bass": ("More bass", (5.0, 0.0, 0.0), False),
    "bright": ("Brighter", (0.0, 0.0, 4.0), False),
    "voice": ("Clearer voices", (-3.0, 3.0, 1.0), False),
    "night": ("Late night (softer peaks)", (-3.0, 0.0, 0.0), True),
}
DEFAULT_SOUND = "normal"

PIPELINE_RATE = 44_100
BUFFER_SECONDS = 4  # network buffer; rides out short Wi-Fi drops
MIN_RETRY_MS = 2_000
MAX_RETRY_MS = 60_000
MIN_BLOCK_S = 5  # an archive block "ending" sooner than this is a failure
TICK_MS = 66  # ~15 fps: feeds the leveller and the visualizer
LIMITER_ABOVE_DB = 0.5  # the limiter only runs while the leveller boosts

_PLAY_FLAG_AUDIO = 0x2

# resolver(when, done): done(url, seconds into that file, ok)
Resolver = Callable[[datetime, Callable[[str | None, float, bool], None]], None]


class Status(StrEnum):
    STOPPED = "Stopped"
    CONNECTING = "Connecting…"
    BUFFERING = "Buffering…"
    PLAYING = "Playing"
    RECONNECTING = "Reconnecting…"


@dataclass(frozen=True)
class Output:
    key: str  # "" = system default
    name: str


def perceptual_to_linear(percent: int) -> float:
    """Map a 0-100 volume slider to linear gain so steps sound even."""
    p = max(0, min(100, percent)) / 100
    return p**3


class Player(QObject):
    status_changed = Signal(str)
    volume_changed = Signal(int)
    muted_changed = Signal(bool)
    quality_changed = Signal(str)
    sound_changed = Signal(str)
    leveling_changed = Signal(bool)
    output_changed = Signal(str)
    outputs_changed = Signal()  # devices plugged in or removed
    source_changed = Signal()  # switched between live and an archived show
    position_jumped = Signal()  # archive seek: what is heard changed abruptly
    stream_lost = Signal(str)  # emitted once per outage, with the reason
    archive_unavailable = Signal(object)  # datetime not (yet) in the archive

    def __init__(
        self,
        quality: str,
        volume: int,
        muted: bool = False,
        resolver: Resolver | None = None,
        sound: str = DEFAULT_SOUND,
        leveling: bool = True,
        output: str = "",
        parent: QObject | None = None,
    ) -> None:
        super().__init__(parent)
        self._resolver = resolver
        self._wanted = False
        self._status = Status.STOPPED
        self._retry_ms = MIN_RETRY_MS
        self._in_outage = False
        self._retry = QTimer(self, singleShot=True)
        self._retry.timeout.connect(self._start)

        # Archive state. _show is None while live.
        self._show: Show | None = None
        self._resume_at: datetime | None = None
        self._file_start: datetime | None = None  # air time at position 0 of the file
        self._pending_seek_s: float | None = None
        self._seeking_to: datetime | None = None  # in-file seek not finished yet
        self._request = 0

        self._buffering = False
        self._heard: collections.deque = collections.deque(maxlen=600)  # (pts ns, samples)
        self._min_pts = 0
        self._for_visualizer: list[np.ndarray] = []
        self._leveller = Leveller(TAP_OUT_RATE)

        self._quality = quality if quality in STREAMS else DEFAULT_QUALITY
        self._sound = sound if sound in SOUNDS else DEFAULT_SOUND
        self._leveling = leveling
        self._output = output
        self._sink_dirty = True
        self._on_fallback = False  # chosen output missing; using the default
        self._volume = -1
        self._muted: bool | None = None

        self._build_pipeline()
        self.set_volume(volume)
        self.set_muted(muted)
        self._apply_sound()

        self._tick_timer = QTimer(self)
        self._tick_timer.setInterval(TICK_MS)
        self._tick_timer.timeout.connect(self._tick)

        self._monitor = Gst.DeviceMonitor.new()
        self._monitor.add_filter("Audio/Sink", None)
        monitor_bus = self._monitor.get_bus()
        monitor_bus.add_signal_watch()
        monitor_bus.connect("message", self._on_device_message)
        self._monitor.start()

    # --- pipeline ---------------------------------------------------------

    def _build_pipeline(self) -> None:
        self._pipe = Gst.ElementFactory.make("playbin", "kexp-player")
        self._pipe.set_property("flags", _PLAY_FLAG_AUDIO)
        self._pipe.set_property("buffer-duration", BUFFER_SECONDS * Gst.SECOND)
        self._filter = Gst.parse_bin_from_description(
            "audioconvert ! audioresample ! "
            f"audio/x-raw,format=F32LE,rate={PIPELINE_RATE},channels=2 ! "
            "identity name=tap ! volume name=leveller ! "
            "equalizer-3bands name=eq ! audiodynamic name=compressor ! "
            "rglimiter name=limiter ! audioconvert",
            True,
        )
        self._level_el = self._filter.get_by_name("leveller")
        self._eq = self._filter.get_by_name("eq")
        self._compressor = self._filter.get_by_name("compressor")
        self._compressor.set_property("mode", "compressor")
        self._compressor.set_property("characteristics", "soft-knee")
        self._compressor.set_property("threshold", 0.25)
        self._compressor.set_property("ratio", 0.5)
        self._limiter = self._filter.get_by_name("limiter")
        self._limiter.set_property("enabled", False)
        tap_pad = self._filter.get_by_name("tap").get_static_pad("src")
        tap_pad.add_probe(Gst.PadProbeType.BUFFER, self._on_tap)
        self._pipe.set_property("audio-filter", self._filter)

        bus = self._pipe.get_bus()
        bus.add_signal_watch()
        bus.connect("message", self._on_message)

    def _on_tap(self, _pad, info) -> Gst.PadProbeReturn:
        """Streaming thread: keep a mono 22 kHz copy, stamped with its time."""
        buffer = info.get_buffer()
        ok, mapped = buffer.map(Gst.MapFlags.READ)
        if ok:
            try:
                stereo = np.frombuffer(mapped.data, np.float32)
                mono = stereo[: len(stereo) // 4 * 4].reshape(-1, 4).mean(axis=1)  # 2ch x 2:1
                self._heard.append((buffer.pts, mono.copy()))
            finally:
                buffer.unmap(mapped)
        return Gst.PadProbeReturn.OK

    def _make_sink(self) -> Gst.Element:
        sink = None
        self._on_fallback = bool(self._output)
        if self._output:
            for device in self._monitor.get_devices():
                if _device_key(device) == self._output:
                    sink = device.create_element(None)
                    self._on_fallback = False
                    break
            else:
                log.warning("output %s not found; using the default", self._output)
        if sink is None:
            sink = Gst.ElementFactory.make("pipewiresink") or Gst.ElementFactory.make(
                "autoaudiosink"
            )
        if sink.get_factory().get_name() == "pipewiresink":
            # Shows up as "KEXP" with its icon in Plasma's volume control.
            props = Gst.Structure.new_from_string(
                "props, media.role=(string)Music, application.name=(string)KEXP, "
                f"application.icon-name=(string){ICON_NAME}, media.name=(string)KEXP"
            )
            sink.set_property("stream-properties", props)
        return sink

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
    def sound(self) -> str:
        return self._sound

    @property
    def leveling(self) -> bool:
        return self._leveling

    @property
    def volume(self) -> int:
        return self._volume

    @property
    def muted(self) -> bool:
        return bool(self._muted)

    @property
    def output(self) -> str:
        return self._output

    @property
    def is_live(self) -> bool:
        return self._show is None

    @property
    def archive_show(self) -> Show | None:
        return self._show

    @property
    def can_seek(self) -> bool:
        return self._show is not None

    def outputs(self) -> list[Output]:
        devices = [
            Output(_device_key(d), d.get_display_name()) for d in self._monitor.get_devices()
        ]
        return [Output("", "System default")] + sorted(devices, key=lambda o: o.name.casefold())

    def airtime(self) -> datetime | None:
        """When the audio being heard was broadcast; None while live."""
        if self._show is None:
            return None
        if self._seeking_to is not None:
            return self._seeking_to
        if self._file_start is not None and self._pending_seek_s is None:
            ok, position = self._pipe.query_position(Gst.Format.TIME)
            if ok and position >= 0:
                return self._file_start + timedelta(microseconds=position // 1000)
        return self._resume_at

    def play(self) -> None:
        self._retry_ms = MIN_RETRY_MS
        self._in_outage = False
        self._start()

    def play_live(self) -> None:
        if self._show is not None:
            self._halt()
            self._show = self._resume_at = None
            self._leveller.reset()
            self.source_changed.emit()
        self.play()

    def play_archive(self, show: Show, at: datetime | None = None) -> None:
        if self._resolver is None or show.start is None:
            return
        self._halt()
        self._show = show
        self._resume_at = at or show.start
        self._leveller.reset()
        self.source_changed.emit()
        self.play()

    def seek_to(self, when: datetime) -> None:
        """Archive: jump to an air time (within the show or beyond)."""
        if self._show is None:
            return
        if not self._wanted:
            self._resume_at = when
            self.position_jumped.emit()
            return
        offset = (when - self._file_start).total_seconds() if self._file_start else -1
        ok, duration = self._pipe.query_duration(Gst.Format.TIME)
        if self._pending_seek_s is None and 0 <= offset and ok and offset < duration / 1e9 - 10:
            self._flush_heard(int(offset * Gst.SECOND))
            self._seeking_to = when
            self._pipe.seek_simple(
                Gst.Format.TIME,
                Gst.SeekFlags.FLUSH | Gst.SeekFlags.KEY_UNIT,
                int(offset * Gst.SECOND),
            )
        else:  # another 3-hour block: look it up
            self._halt(keep_wanted=True)
            self._resume_at = when
            self._start()
        self.position_jumped.emit()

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
            self.play()

    def set_volume(self, percent: int) -> None:
        percent = max(0, min(100, int(percent)))
        if percent != self._volume:
            self._volume = percent
            self._pipe.set_property("volume", perceptual_to_linear(percent))
            self.volume_changed.emit(percent)

    def set_muted(self, muted: bool) -> None:
        if muted != self._muted:
            self._muted = muted
            self._pipe.set_property("mute", muted)
            self.muted_changed.emit(muted)

    def set_sound(self, sound: str) -> None:
        sound = sound if sound in SOUNDS else DEFAULT_SOUND
        if sound != self._sound:
            self._sound = sound
            self._apply_sound()
            self.sound_changed.emit(sound)

    def set_leveling(self, on: bool) -> None:
        if on != self._leveling:
            self._leveling = on
            if not on:
                self._set_level_gain(0.0)
            self.leveling_changed.emit(on)

    def set_output(self, key: str) -> None:
        if key == self._output:
            return
        self._output = key
        self._sink_dirty = True
        self.output_changed.emit(key)
        if self._wanted:  # the sink can only change while stopped
            self._halt(keep_wanted=True)
            self._start()

    def take_audio(self) -> np.ndarray | None:
        """Mono 22 kHz samples heard since the last call (for the visualizer)."""
        if not self._for_visualizer:
            return None
        samples = np.concatenate(self._for_visualizer)
        self._for_visualizer.clear()
        return samples

    # --- internals --------------------------------------------------------

    def _apply_sound(self) -> None:
        _label, (low, mid, high), compress = SOUNDS[self._sound]
        for band, gain in enumerate((low, mid, high)):
            self._eq.set_property(f"band{band}", gain)
        self._compressor.set_property("ratio", 0.5 if compress else 1.0)

    def _set_level_gain(self, gain_db: float) -> None:
        self._level_el.set_property("volume", 10 ** (gain_db / 20))
        self._limiter.set_property("enabled", gain_db > LIMITER_ABOVE_DB)

    def _flush_heard(self, min_pts: int = 0) -> None:
        self._heard.clear()
        self._for_visualizer.clear()
        self._min_pts = min_pts

    def _tick(self) -> None:
        """Move audio that has now been heard to the leveller and visualizer."""
        ok, position = self._pipe.query_position(Gst.Format.TIME)
        if not ok:
            return
        fresh = []
        while self._heard and self._heard[0][0] <= position:
            pts, samples = self._heard.popleft()
            if pts >= self._min_pts:
                fresh.append(samples)
        if not fresh:
            return
        samples = np.concatenate(fresh)
        self._for_visualizer.append(samples)
        del self._for_visualizer[:-30]  # never hoard if nobody reads
        if self._leveling:
            self._set_level_gain(self._leveller.update(samples))

    def _halt(self, keep_wanted: bool = False) -> None:
        """Stop audio and networking, remembering the archive position."""
        self._hold_position()
        if not keep_wanted:
            self._wanted = False
        self._retry.stop()
        self._request += 1
        self._tick_timer.stop()
        self._pipe.set_state(Gst.State.NULL)
        self._flush_heard()

    def _hold_position(self) -> None:
        if self._show is not None and self._file_start is not None:
            self._resume_at = self.airtime()
        self._file_start = None
        self._pending_seek_s = None
        self._seeking_to = None

    def _start(self) -> None:
        self._wanted = True
        self._retry.stop()
        self._set_status(Status.CONNECTING)
        if self._show is None:
            self._open(STREAMS[self._quality][1], None, None)
            return
        self._request += 1
        request, when = self._request, self._resume_at
        self._resolver(
            when, lambda url, offset, ok: self._on_resolved(request, when, url, offset, ok)
        )

    def _on_resolved(self, request, when, url, offset, ok) -> None:
        if request != self._request or not self._wanted:
            return
        if not ok:
            self._schedule_reconnect("could not reach the KEXP archive")
        elif url is None:
            log.info("%s is not in the archive", when.isoformat())
            self._wanted = False
            self._set_status(Status.STOPPED)
            self.archive_unavailable.emit(when)
        else:
            self._open(url, when - timedelta(seconds=offset), offset)

    def _open(self, url: str, file_start: datetime | None, seek_s: float | None) -> None:
        log.info("opening %s%s", url, f" at {seek_s:.0f} s" if seek_s else "")
        self._pipe.set_state(Gst.State.NULL)
        if self._sink_dirty:
            self._pipe.set_property("audio-sink", self._make_sink())
            self._sink_dirty = False
        self._flush_heard(int((seek_s or 0) * Gst.SECOND))
        self._file_start = file_start
        self._pending_seek_s = seek_s if seek_s else None
        self._buffering = False
        self._pipe.set_property("uri", url)
        # Preroll first; play once buffered (and, for the archive, once seeked).
        self._pipe.set_state(Gst.State.PAUSED)
        self._tick_timer.start()

    def _set_status(self, status: Status) -> None:
        if status != self._status:
            self._status = status
            log.debug("status: %s", status)
            self.status_changed.emit(str(status))

    def _go_playing_if_ready(self) -> None:
        if self._wanted and not self._buffering and self._pending_seek_s is None:
            self._pipe.set_state(Gst.State.PLAYING)

    def _on_message(self, _bus, message: Gst.Message) -> None:
        if not self._wanted or self._retry.isActive():
            return
        t = message.type
        if t == Gst.MessageType.BUFFERING:
            percent = message.parse_buffering()
            buffering = percent < 100
            if buffering != self._buffering:
                self._buffering = buffering
                if buffering:
                    self._pipe.set_state(Gst.State.PAUSED)
                    self._set_status(Status.BUFFERING)
                else:
                    self._go_playing_if_ready()
        elif t == Gst.MessageType.ASYNC_DONE:
            self._seeking_to = None
            if self._pending_seek_s is not None:
                target = int(self._pending_seek_s * Gst.SECOND)
                self._pending_seek_s = None
                self._pipe.seek_simple(
                    Gst.Format.TIME, Gst.SeekFlags.FLUSH | Gst.SeekFlags.KEY_UNIT, target
                )
            self._go_playing_if_ready()
        elif t == Gst.MessageType.STATE_CHANGED and message.src == self._pipe:
            _old, new, _pending = message.parse_state_changed()
            if new == Gst.State.PLAYING:
                self._retry_ms = MIN_RETRY_MS
                self._in_outage = False
                self._set_status(Status.PLAYING)
        elif t == Gst.MessageType.EOS:
            ok, position = self._pipe.query_position(Gst.Format.TIME)
            if self._show is not None and ok and position > MIN_BLOCK_S * Gst.SECOND:
                log.info("archive block ended; continuing")
                self._halt(keep_wanted=True)
                self._start()
            else:
                self._schedule_reconnect("stream ended")
        elif t == Gst.MessageType.ERROR:
            error, debug = message.parse_error()
            log.debug("gstreamer: %s", debug)
            self._schedule_reconnect(error.message)

    def _on_device_message(self, _bus, message: Gst.Message) -> None:
        t = message.type
        if t not in (Gst.MessageType.DEVICE_ADDED, Gst.MessageType.DEVICE_REMOVED):
            return
        self._sink_dirty = True  # the next connection picks the device afresh
        self.outputs_changed.emit()
        returned = (
            t == Gst.MessageType.DEVICE_ADDED
            and self._on_fallback
            and self._wanted
            and _device_key(message.parse_device_added()) == self._output
        )
        if returned:
            log.info("chosen output is back; switching to it")
            self._halt(keep_wanted=True)
            self._start()

    def _schedule_reconnect(self, reason: str) -> None:
        if self._retry.isActive():
            return
        log.warning("%s; reconnecting in %.0fs", reason, self._retry_ms / 1000)
        self._halt(keep_wanted=True)
        self._set_status(Status.RECONNECTING)
        self._retry.start(self._retry_ms)
        self._retry_ms = min(self._retry_ms * 2, MAX_RETRY_MS)
        if not self._in_outage:
            self._in_outage = True
            self.stream_lost.emit(reason)


def _device_key(device: Gst.Device) -> str:
    props = device.get_properties()
    if props is not None:
        for field in ("node.name", "object.path", "device.name"):
            value = props.get_string(field)
            if value:
                return value
    return device.get_display_name()
