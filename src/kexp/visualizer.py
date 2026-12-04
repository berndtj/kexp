"""Feeds the player's decoded audio through BandAnalyzer and emits bar frames."""

import math
import time

from PySide6.QtCore import QObject, QTimer, Signal
from PySide6.QtMultimedia import QAudioBuffer, QAudioBufferOutput, QAudioFormat

from kexp.player import Player
from kexp.spectrum import SAMPLE_RATE, BandAnalyzer, to_mono_float

FPS = 15
NO_AUDIO_AFTER_S = 0.5  # show the idle wave if no audio arrived for this long

_FORMATS = {
    QAudioFormat.SampleFormat.Float: "float",
    QAudioFormat.SampleFormat.Int16: "int16",
}


class Visualizer(QObject):
    """`frame(levels)`: a tuple of four 0..1 bar levels while playing, or None
    when the static logo should be shown (stopped or animation turned off)."""

    frame = Signal(object)

    def __init__(self, player: Player, enabled: bool = True) -> None:
        super().__init__(player)
        self._player = player
        self._enabled = enabled
        self._analyzer = BandAnalyzer()
        self._last_audio = 0.0

        fmt = QAudioFormat()
        fmt.setSampleFormat(QAudioFormat.SampleFormat.Float)
        fmt.setChannelCount(1)
        fmt.setSampleRate(SAMPLE_RATE)
        self._output = QAudioBufferOutput(fmt, self)
        self._output.audioBufferReceived.connect(self._on_buffer)
        player.set_audio_buffer_output(self._output)

        self._timer = QTimer(self)
        self._timer.setInterval(1000 // FPS)
        self._timer.timeout.connect(self._tick)
        player.status_changed.connect(self._update_running)

    def set_enabled(self, enabled: bool) -> None:
        self._enabled = enabled
        self._update_running()

    def _update_running(self, *_args) -> None:
        if self._enabled and self._player.is_playing:
            if not self._timer.isActive():
                self._timer.start()
        else:
            self._timer.stop()
            self._analyzer.reset()
            self.frame.emit(None)

    def _on_buffer(self, buffer: QAudioBuffer) -> None:
        if not self._timer.isActive():
            return
        fmt = buffer.format()
        kind = _FORMATS.get(fmt.sampleFormat())
        samples = to_mono_float(buffer.constData(), kind or "", fmt.channelCount())
        if samples is not None:
            self._analyzer.push(samples)
            self._last_audio = time.monotonic()

    def _tick(self) -> None:
        now = time.monotonic()
        if now - self._last_audio > NO_AUDIO_AFTER_S:
            # Connecting / buffering: a slow ripple shows the app is working.
            levels = tuple(
                0.2 + 0.25 * (1 + math.sin(2 * math.pi * 0.7 * now - i * 0.9)) / 2
                for i in range(4)
            )
        else:
            levels = tuple(float(v) for v in self._analyzer.update())
        self.frame.emit(levels)
