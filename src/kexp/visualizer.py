"""Feeds the audio the player has just played through BandAnalyzer and emits
bar frames."""

import math
import time

from PySide6.QtCore import QObject, QTimer, Signal

from kexp.player import Player
from kexp.spectrum import BandAnalyzer

FPS = 15
NO_AUDIO_AFTER_S = 0.5  # show the idle wave if no audio arrived for this long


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

    def _tick(self) -> None:
        now = time.monotonic()
        samples = self._player.take_audio()  # what was heard since the last frame
        if samples is not None and len(samples):
            self._analyzer.push(samples)
            self._last_audio = now
        if now - self._last_audio > NO_AUDIO_AFTER_S:
            # Connecting / buffering: a slow ripple shows the app is working.
            levels = tuple(
                0.2 + 0.25 * (1 + math.sin(2 * math.pi * 0.7 * now - i * 0.9)) / 2 for i in range(4)
            )
        else:
            levels = tuple(float(v) for v in self._analyzer.update())
        self.frame.emit(levels)
