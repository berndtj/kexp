"""A seek bar for archived shows that knows where the songs are.

The groove spans the show (start to end). Gaps in it mark where each song
starts, the song being heard is drawn a little taller, and hovering names the
song under the pointer. Click or drag to move; the seek happens on release.
All colours come from the palette, so it follows the colour scheme.
"""

from datetime import datetime, timedelta

from PySide6.QtCore import QPointF, QRectF, QSize, Qt, Signal
from PySide6.QtGui import QColor, QPainter, QPalette
from PySide6.QtWidgets import QSizePolicy, QToolTip, QWidget

from kexp.menus import time_text
from kexp.tracks import Track, current_play, songs

GROOVE = 4  # px
CURRENT = 8  # px: height of the song being heard
KNOB = 7  # px radius
GAP = 2  # px between songs


class Timeline(QWidget):
    seek_requested = Signal(object)  # datetime

    def __init__(self, parent: QWidget | None = None) -> None:
        super().__init__(parent)
        self.setMouseTracking(True)
        self.setSizePolicy(QSizePolicy.Policy.Expanding, QSizePolicy.Policy.Fixed)
        self.setCursor(Qt.CursorShape.PointingHandCursor)
        self.setAttribute(Qt.WidgetAttribute.WA_Hover)
        self._start: datetime | None = None
        self._end: datetime | None = None
        self._tracks: list[Track] = []
        self._position: datetime | None = None
        self._drag: datetime | None = None  # where the knob is being dragged
        self._hover: datetime | None = None

    def sizeHint(self) -> QSize:
        return QSize(300, 2 * KNOB + 6)

    def set_show(self, start: datetime | None, end: datetime | None, tracks: list[Track]) -> None:
        self._start, self._end, self._tracks = start, end, tracks
        self.update()

    def set_position(self, when: datetime | None) -> None:
        if when != self._position:
            self._position = when
            self.update()

    # --- geometry -----------------------------------------------------------

    def _span_s(self) -> float:
        return max(1.0, (self._end - self._start).total_seconds())

    def _left_right(self) -> tuple[float, float]:
        return KNOB, self.width() - KNOB

    def _x(self, when: datetime) -> float:
        left, right = self._left_right()
        frac = (when - self._start).total_seconds() / self._span_s()
        return left + max(0.0, min(1.0, frac)) * (right - left)

    def _time(self, x: float) -> datetime:
        left, right = self._left_right()
        frac = max(0.0, min(1.0, (x - left) / max(1.0, right - left)))
        return self._start + timedelta(seconds=frac * self._span_s())

    def _segments(self) -> list[tuple[datetime, datetime, Track | None]]:
        """(start, end, song) runs covering the show; None = talk or air break."""
        marks = [t for t in songs(self._tracks) if self._start <= t.airdate < self._end]
        bounds = [t.airdate for t in self._tracks if self._start <= t.airdate < self._end]
        result = []
        for song in marks:
            later = [b for b in bounds if b > song.airdate]
            result.append((song.airdate, min(later) if later else self._end, song))
        return result

    # --- painting -----------------------------------------------------------

    def paintEvent(self, _event) -> None:
        if self._start is None or self._end is None:
            return
        p = QPainter(self)
        p.setRenderHint(QPainter.RenderHint.Antialiasing)
        pal = self.palette()
        enabled = self.isEnabled()
        text = pal.color(QPalette.ColorRole.WindowText)
        highlight = pal.color(QPalette.ColorRole.Highlight)
        base = QColor(text)
        base.setAlphaF(0.22 if enabled else 0.12)
        played = QColor(highlight) if enabled else QColor(text)
        if not enabled:
            played.setAlphaF(0.3)
        hover_color = QColor(text)
        hover_color.setAlphaF(0.4)

        mid = self.height() / 2
        left, right = self._left_right()
        position = self._drag or self._position
        pos_x = self._x(position) if position else left
        now_track = current_play(self._tracks, position) if position else None

        def bar(x0: float, x1: float, height: float, color: QColor) -> None:
            if x1 - x0 < 0.5:
                return
            p.setPen(Qt.PenStyle.NoPen)
            p.setBrush(color)
            p.drawRoundedRect(QRectF(x0, mid - height / 2, x1 - x0, height), height / 2, height / 2)

        segments = self._segments()
        hover_track = current_play(self._tracks, self._hover) if self._hover else None
        # The groove: songs as separate pieces, talk/breaks as a thin line.
        bar(left, right, 1.5, base)
        for start, end, song in segments:
            x0, x1 = self._x(start) + GAP / 2, self._x(end) - GAP / 2
            tall = CURRENT if song is now_track else GROOVE
            bar(x0, x1, tall, hover_color if song is hover_track else base)
            # The part already heard, in the highlight colour.
            bar(x0, min(x1, pos_x), tall, played)
        if not segments:
            bar(left, right, GROOVE, base)
            bar(left, pos_x, GROOVE, played)
        else:  # heard talk between songs
            bar(left, pos_x, 1.5, played)

        if position:
            knob = QColor(highlight if enabled else text)
            p.setPen(Qt.PenStyle.NoPen)
            p.setBrush(knob)
            radius = KNOB if (self._drag or self.underMouse()) else KNOB - 2
            p.drawEllipse(QPointF(pos_x, mid), radius, radius)

    # --- mouse --------------------------------------------------------------

    def _tooltip(self, event, when: datetime) -> None:
        track = current_play(self._tracks, when)
        label = time_text(when)
        if track is not None and track.airdate >= self._start:
            name = "Air break" if track.airbreak else track.title
            if track.artist:
                name += f" — {track.artist}"
            label += f"  ·  {name}"
        QToolTip.showText(event.globalPosition().toPoint(), label, self)

    def mousePressEvent(self, event) -> None:
        if self._start is None or event.button() != Qt.MouseButton.LeftButton:
            return super().mousePressEvent(event)
        self._drag = self._time(event.position().x())
        self.update()

    def mouseMoveEvent(self, event) -> None:
        if self._start is None:
            return
        when = self._time(event.position().x())
        if self._drag is not None:
            self._drag = when
        self._hover = when
        self._tooltip(event, when)
        self.update()

    def mouseReleaseEvent(self, event) -> None:
        if self._drag is None:
            return super().mouseReleaseEvent(event)
        when, self._drag = self._time(event.position().x()), None
        self._position = when  # show it there until the player catches up
        self.update()
        self.seek_requested.emit(when)

    def leaveEvent(self, event) -> None:
        self._hover = None
        self.update()
        super().leaveEvent(event)
