"""The window's "Recently played" list: the last dozen songs, newest first,
each with a heart to save it to Spotify. While playing the archive, clicking
a song plays the show from that song."""

from collections.abc import Callable

from PySide6.QtCore import QSize, Qt
from PySide6.QtGui import QPainter, QPainterPath, QPalette, QPixmap
from PySide6.QtWidgets import (
    QHBoxLayout,
    QLabel,
    QListWidget,
    QListWidgetItem,
    QToolButton,
    QVBoxLayout,
    QWidget,
)

from kexp.icons import favorite_icon, themed
from kexp.menus import time_text
from kexp.nowplaying import NowPlaying
from kexp.spotify import PLAYLIST_NAME, Spotify
from kexp.tracks import Track

THUMB = 36
VISIBLE_ROWS = 4


def _rounded(pixmap: QPixmap, size: int, dpr: float) -> QPixmap:
    px = round(size * dpr)
    scaled = pixmap.scaled(
        px,
        px,
        Qt.AspectRatioMode.KeepAspectRatioByExpanding,
        Qt.TransformationMode.SmoothTransformation,
    )
    out = QPixmap(px, px)
    out.fill(Qt.GlobalColor.transparent)
    p = QPainter(out)
    p.setRenderHint(QPainter.RenderHint.Antialiasing)
    clip = QPainterPath()
    clip.addRoundedRect(0, 0, px, px, 4 * dpr, 4 * dpr)
    p.setClipPath(clip)
    p.drawPixmap((px - scaled.width()) // 2, (px - scaled.height()) // 2, scaled)
    p.end()
    out.setDevicePixelRatio(dpr)
    return out


class _Row(QWidget):
    def __init__(self, track: Track, now: bool, on_save: Callable[[Track], None]) -> None:
        super().__init__()
        self.track = track
        self.thumb = QLabel()
        self.thumb.setFixedSize(THUMB, THUMB)
        self.thumb.setPixmap(themed("media-optical-audio").pixmap(THUMB, THUMB))

        title = QLabel(track.title)
        title.setTextFormat(Qt.TextFormat.PlainText)
        font = title.font()
        font.setBold(now)
        title.setFont(font)
        when = "Now" if now else (time_text(track.airdate) if track.airdate else "")
        detail = QLabel("  ·  ".join(x for x in (track.artist, when) if x))
        detail.setTextFormat(Qt.TextFormat.PlainText)
        detail.setForegroundRole(QPalette.ColorRole.PlaceholderText)
        for label in (title, detail):
            label.setMinimumWidth(1)  # elide by clipping instead of widening the window

        text = QVBoxLayout()
        text.setContentsMargins(0, 0, 0, 0)
        text.setSpacing(0)
        text.addWidget(title)
        text.addWidget(detail)

        self.heart = QToolButton(autoRaise=True)
        self.heart.clicked.connect(lambda: on_save(track))

        layout = QHBoxLayout(self)
        layout.setContentsMargins(4, 2, 4, 2)
        layout.addWidget(self.thumb)
        layout.addLayout(text, 1)
        layout.addWidget(self.heart)

    def set_thumbnail(self, pixmap: QPixmap) -> None:
        if not pixmap.isNull():
            self.thumb.setPixmap(_rounded(pixmap, THUMB, self.devicePixelRatioF()))

    def set_saved(self, saved: bool, connected: bool) -> None:
        self.heart.setIcon(favorite_icon(saved))
        self.heart.setEnabled(not saved)
        if saved:
            self.heart.setToolTip(f"Saved in {PLAYLIST_NAME}")
        elif connected:
            self.heart.setToolTip(f"Save to {PLAYLIST_NAME} on Spotify")
        else:
            self.heart.setToolTip("Connect Spotify to save songs")


class RecentList(QListWidget):
    def __init__(
        self,
        nowplaying: NowPlaying,
        spotify: Spotify,
        on_save: Callable[[Track], None],
        on_jump: Callable[[Track], None],
        parent: QWidget | None = None,
    ) -> None:
        super().__init__(parent)
        self._nowplaying = nowplaying
        self._spotify = spotify
        self._on_save = on_save
        self._on_jump = on_jump
        self._can_jump = False
        self._shown: list[Track] = []
        self.setSelectionMode(QListWidget.SelectionMode.NoSelection)
        self.setVerticalScrollMode(QListWidget.ScrollMode.ScrollPerPixel)
        self.setHorizontalScrollBarPolicy(Qt.ScrollBarPolicy.ScrollBarAlwaysOff)
        self.setUniformItemSizes(True)
        self.itemClicked.connect(self._clicked)
        nowplaying.recent_changed.connect(self._rebuild)
        spotify.state_changed.connect(self._refresh_hearts)
        self._rebuild()

    def _row_height(self) -> int:
        return THUMB + 2 * 2 + 4

    def sizeHint(self) -> QSize:
        frame = 2 * self.frameWidth()
        return QSize(300, VISIBLE_ROWS * self._row_height() + frame)

    def set_can_jump(self, can_jump: bool) -> None:
        """Archive mode: rows are clickable and play from that song."""
        self._can_jump = can_jump
        self.viewport().setCursor(
            Qt.CursorShape.PointingHandCursor if can_jump else Qt.CursorShape.ArrowCursor
        )
        for i in range(self.count()):
            item = self.item(i)
            item.setToolTip("Play from this song" if can_jump and i > 0 else "")

    def _rebuild(self) -> None:
        tracks = self._nowplaying.recent
        if tracks == self._shown:
            return
        self._shown = list(tracks)
        self.clear()
        if not tracks:
            item = QListWidgetItem("Recently played songs appear here.")
            item.setFlags(Qt.ItemFlag.NoItemFlags)
            self.addItem(item)
            return
        for i, track in enumerate(tracks):
            row = _Row(track, now=i == 0, on_save=self._on_save)
            item = QListWidgetItem()
            item.setSizeHint(QSize(0, self._row_height()))
            item.setData(Qt.ItemDataRole.UserRole, i)
            self.addItem(item)
            self.setItemWidget(item, row)
            self._nowplaying.load_thumbnail(track, lambda pm, r=row: self._set_thumb(r, pm))
        self._refresh_hearts()
        self.set_can_jump(self._can_jump)

    def _set_thumb(self, row: _Row, pixmap: QPixmap) -> None:
        if row.track in self._shown:  # the row may be gone by now
            try:
                row.set_thumbnail(pixmap)
            except RuntimeError:  # deleted on the C++ side
                pass

    def _rows(self) -> list[_Row]:
        rows = (self.itemWidget(self.item(i)) for i in range(self.count()))
        return [r for r in rows if isinstance(r, _Row)]

    def _refresh_hearts(self) -> None:
        for row in self._rows():
            row.set_saved(self._spotify.is_saved(row.track), self._spotify.connected)

    def _clicked(self, item: QListWidgetItem) -> None:
        index = item.data(Qt.ItemDataRole.UserRole)
        if self._can_jump and index and index < len(self._shown):
            self._on_jump(self._shown[index])
