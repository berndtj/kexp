"""The Now Playing window.

Theme awareness: nothing here sets a colour, font family or margin by hand.
Text uses palette roles (WindowText; PlaceholderText for secondary lines), icons
come from the icon theme, and spacing comes from the widget style. On Plasma
that means the active colour scheme, Breeze icons and system fonts, and it
updates live when the user switches theme.
"""

from PySide6.QtCore import QRect, QRectF, Qt, QTimer, Signal
from PySide6.QtGui import QKeySequence, QPainter, QPainterPath, QPalette, QPixmap, QShortcut
from PySide6.QtWidgets import (
    QApplication,
    QHBoxLayout,
    QLabel,
    QMenu,
    QSlider,
    QToolButton,
    QVBoxLayout,
    QWidget,
)

from kexp import APP_NAME
from kexp.archive import Archive
from kexp.icons import app_icon, favorite_icon, play_icon, themed, volume_icon
from kexp.menus import populate_archive_menu, source_text, time_text
from kexp.nowplaying import NowPlaying
from kexp.player import STREAMS, Player
from kexp.recentlist import RecentList
from kexp.showplaylist import SKIP, ShowPlaylist
from kexp.spotify import PLAYLIST_NAME, Spotify
from kexp.timeline import Timeline
from kexp.tracks import Track

ART_SIZE = 160
ART_RADIUS = 6


class ArtworkView(QWidget):
    """Album art, centre-cropped into a rounded square."""

    def __init__(self, parent: QWidget | None = None) -> None:
        super().__init__(parent)
        self.setFixedSize(ART_SIZE, ART_SIZE)
        self._pixmap = QPixmap()

    def set_pixmap(self, pixmap: QPixmap) -> None:
        self._pixmap = pixmap
        self.update()

    def paintEvent(self, _event) -> None:
        painter = QPainter(self)
        painter.setRenderHints(
            QPainter.RenderHint.Antialiasing | QPainter.RenderHint.SmoothPixmapTransform
        )
        clip = QPainterPath()
        clip.addRoundedRect(QRectF(self.rect()), ART_RADIUS, ART_RADIUS)
        painter.setClipPath(clip)

        if self._pixmap.isNull():
            painter.fillPath(clip, self.palette().color(QPalette.ColorRole.AlternateBase))
            icon = themed("media-optical-audio")
            if icon.isNull():
                icon = app_icon()
            size = ART_SIZE // 2
            offset = (ART_SIZE - size) // 2
            icon.paint(painter, QRect(offset, offset, size, size), mode=icon.Mode.Disabled)
            return

        dpr = self.devicePixelRatioF()
        target = self.size() * dpr
        scaled = self._pixmap.scaled(
            target,
            Qt.AspectRatioMode.KeepAspectRatioByExpanding,
            Qt.TransformationMode.SmoothTransformation,
        )
        x = (scaled.width() - target.width()) // 2
        y = (scaled.height() - target.height()) // 2
        painter.drawPixmap(self.rect(), scaled, QRect(x, y, target.width(), target.height()))


def _label(scale: float = 1.0, bold: bool = False, secondary: bool = False) -> QLabel:
    label = QLabel()
    label.setTextFormat(Qt.TextFormat.PlainText)  # API text is never markup
    label.setWordWrap(True)
    label.setTextInteractionFlags(Qt.TextInteractionFlag.TextSelectableByMouse)
    font = label.font()
    font.setPointSizeF(font.pointSizeF() * scale)
    font.setBold(bold)
    label.setFont(font)
    if secondary:
        label.setForegroundRole(QPalette.ColorRole.PlaceholderText)
    return label


class NowPlayingWindow(QWidget):
    visibility_changed = Signal(bool)

    def __init__(
        self,
        player: Player,
        nowplaying: NowPlaying,
        archive: Archive,
        spotify: Spotify,
        showplaylist: ShowPlaylist,
        on_favorite,
        on_save_track,
    ) -> None:
        super().__init__()
        self.player = player
        self.nowplaying = nowplaying
        self.archive = archive
        self.spotify = spotify
        self.showplaylist = showplaylist
        self.setWindowTitle(f"{APP_NAME}: Now Playing")
        self.setWindowIcon(app_icon())
        self.setMinimumWidth(500)

        self.art = ArtworkView()
        self.title = _label(1.4, bold=True)
        self.artist = _label(1.1)
        self.album = _label(secondary=True)
        self.show_name = _label(0.9, secondary=True)

        text = QVBoxLayout()
        for widget in (self.title, self.artist, self.album):
            text.addWidget(widget)
        text.addStretch(1)
        text.addWidget(self.show_name)

        top = QHBoxLayout()
        top.addWidget(self.art, 0, Qt.AlignmentFlag.AlignTop)
        top.addLayout(text, 1)

        self.play_button = QToolButton(autoRaise=True)
        self.play_button.setIconSize(self.play_button.iconSize() * 1.5)
        self.play_button.clicked.connect(player.toggle)
        self.mute_button = QToolButton(autoRaise=True, checkable=True)
        self.mute_button.toggled.connect(player.set_muted)
        self.volume = QSlider(Qt.Orientation.Horizontal)
        self.volume.setRange(0, 100)
        self.volume.setToolTip("Volume")
        self.volume.valueChanged.connect(player.set_volume)
        self.favorite_button = QToolButton(autoRaise=True)
        self.favorite_button.clicked.connect(on_favorite)

        # Archive only: song-aware seek bar and transport buttons.
        sp = showplaylist
        self.previous_button = self._transport(
            "media-skip-backward", "Previous song (←)", sp.previous_song
        )
        self.back_button = self._transport(
            "media-seek-backward", "Back 15 minutes (Shift+←)", lambda: sp.skip(-SKIP)
        )
        self.forward_button = self._transport(
            "media-seek-forward", "Forward 15 minutes (Shift+→)", lambda: sp.skip(SKIP)
        )
        self.next_button = self._transport("media-skip-forward", "Next song (→)", sp.next_song)
        self.timeline = Timeline()
        self.timeline.seek_requested.connect(player.seek_to)
        self.show_start = _label(0.85, secondary=True)
        self.show_end = _label(0.85, secondary=True)
        for label in (self.show_start, self.show_end):
            label.setWordWrap(False)
        self.timeline_row = QWidget()
        timeline_layout = QHBoxLayout(self.timeline_row)
        timeline_layout.setContentsMargins(0, 0, 0, 0)
        timeline_layout.addWidget(self.show_start)
        timeline_layout.addWidget(self.timeline, 1)
        timeline_layout.addWidget(self.show_end)

        self.recent_label = _label(0.9, bold=True)
        self.recent_label.setText("Recently played")
        self.recent = RecentList(nowplaying, spotify, on_save=on_save_track, on_jump=self._jump_to)
        self.status = _label(0.9, secondary=True)
        self.status.setWordWrap(False)

        self.live_button = QToolButton(autoRaise=True)
        self.live_button.setText("Live")
        self.live_button.setIcon(themed("media-record"))
        self.live_button.setToolButtonStyle(Qt.ToolButtonStyle.ToolButtonTextBesideIcon)
        self.live_button.setToolTip("Back to the live stream")
        self.live_button.clicked.connect(player.play_live)
        self.archive_button = QToolButton(autoRaise=True)
        self.archive_button.setText("Archive")
        self.archive_button.setIcon(themed("view-history"))
        self.archive_button.setToolButtonStyle(Qt.ToolButtonStyle.ToolButtonTextBesideIcon)
        self.archive_button.setToolTip("Play a show from the last two weeks")
        self.archive_button.setPopupMode(QToolButton.ToolButtonPopupMode.InstantPopup)
        self.archive_menu = QMenu(self.archive_button)
        self.archive_button.setMenu(self.archive_menu)

        controls = QHBoxLayout()
        controls.addWidget(self.previous_button)
        controls.addWidget(self.back_button)
        controls.addWidget(self.play_button)
        controls.addWidget(self.forward_button)
        controls.addWidget(self.next_button)
        controls.addWidget(self.favorite_button)
        controls.addWidget(self.mute_button)
        controls.addWidget(self.volume, 1)

        source = QHBoxLayout()
        source.addWidget(self.status, 1)
        source.addWidget(self.live_button)
        source.addWidget(self.archive_button)

        layout = QVBoxLayout(self)
        layout.addLayout(top)
        layout.addWidget(self.timeline_row)
        layout.addLayout(controls)
        layout.addLayout(source)
        layout.addSpacing(layout.spacing())
        layout.addWidget(self.recent_label)
        layout.addWidget(self.recent, 1)

        # The archive air time advances every second; tick only while useful.
        self._clock = QTimer(self)
        self._clock.setInterval(1000)
        self._clock.timeout.connect(self._refresh_status)

        QShortcut(QKeySequence(Qt.Key.Key_Space), self, player.toggle)
        QShortcut(QKeySequence(Qt.Key.Key_M), self, self.mute_button.toggle)
        QShortcut(QKeySequence(Qt.Key.Key_F), self, self.favorite_button.click)
        QShortcut(QKeySequence(Qt.Key.Key_Left), self, self.previous_button.click)
        QShortcut(QKeySequence(Qt.Key.Key_Right), self, self.next_button.click)
        QShortcut(QKeySequence("Shift+Left"), self, self.back_button.click)
        QShortcut(QKeySequence("Shift+Right"), self, self.forward_button.click)
        QShortcut(QKeySequence(QKeySequence.StandardKey.Close), self, self.close)
        QShortcut(QKeySequence(Qt.Key.Key_Escape), self, self.close)
        QShortcut(QKeySequence(QKeySequence.StandardKey.Quit), self, QApplication.quit)

        for signal in (
            player.status_changed,
            player.volume_changed,
            player.muted_changed,
            player.quality_changed,
            player.source_changed,
        ):
            signal.connect(self._refresh_controls)
        player.position_jumped.connect(self._refresh_position)
        showplaylist.changed.connect(self._refresh_timeline)
        nowplaying.changed.connect(self._refresh_track)
        spotify.state_changed.connect(self._refresh_track)
        archive.shows_changed.connect(self._fill_archive_menu)
        self._fill_archive_menu()
        self._refresh_controls()
        self._refresh_track()
        self._refresh_timeline()

    def _transport(self, icon: str, tip: str, slot) -> QToolButton:
        button = QToolButton(autoRaise=True)
        button.setIcon(themed(icon))
        button.setToolTip(tip)
        button.clicked.connect(slot)
        return button

    def _jump_to(self, track: Track) -> None:
        if track.airdate is not None:
            self.player.seek_to(track.airdate)

    def present(self) -> None:
        self.show()
        self.raise_()
        self.activateWindow()

    def _refresh_track(self) -> None:
        track, show = self.nowplaying.track, self.nowplaying.show
        if track is None:
            self.title.setText("KEXP 90.3 FM")
            self.artist.setText("Loading playlist…" if self.nowplaying.active else "")
            self.album.setText("")
        else:
            self.title.setText(track.title)
            self.artist.setText(track.artist)
            self.album.setText(track.album_line)
        self.show_name.setText(show.label if show else "")
        for label in (self.artist, self.album, self.show_name):
            label.setVisible(bool(label.text()))
        self.art.set_pixmap(self.nowplaying.artwork)

        song = track is not None and not track.airbreak
        saved = song and self.spotify.is_saved(track)
        self.favorite_button.setVisible(song)
        self.favorite_button.setEnabled(not saved)
        self.favorite_button.setIcon(favorite_icon(saved))
        if saved:
            self.favorite_button.setToolTip(f"Saved in {PLAYLIST_NAME}")
        elif self.spotify.connected:
            self.favorite_button.setToolTip(f"Save to {PLAYLIST_NAME} on Spotify (F)")
        else:
            self.favorite_button.setToolTip("Connect Spotify to save songs (F)")

    def _refresh_controls(self, *_args) -> None:
        p = self.player
        self.play_button.setIcon(play_icon(p.is_playing))
        self.play_button.setToolTip("Stop (Space)" if p.is_playing else "Play (Space)")
        self.mute_button.setIcon(volume_icon(p.volume, p.muted))
        self.mute_button.setToolTip("Unmute (M)" if p.muted else "Mute (M)")
        # Player setters ignore unchanged values, so syncing cannot loop.
        self.mute_button.setChecked(p.muted)
        self.volume.setValue(p.volume)
        self.live_button.setVisible(not p.is_live)
        archive = not p.is_live
        for button in (
            self.previous_button,
            self.back_button,
            self.forward_button,
            self.next_button,
        ):
            button.setVisible(archive)
        self.recent.set_can_jump(archive)
        self.status.setToolTip(STREAMS[p.quality][0] if p.is_live else "")
        ticking = archive and p.is_playing and self.isVisible()
        if ticking != self._clock.isActive():
            self._clock.start() if ticking else self._clock.stop()
        self._refresh_status()

    def _refresh_status(self) -> None:
        self.status.setText(f"{self.player.status} · {source_text(self.player)}")
        self._refresh_position()

    def _refresh_position(self) -> None:
        self.timeline.set_position(self.player.airtime())

    def _refresh_timeline(self) -> None:
        sp = self.showplaylist
        self.timeline_row.setVisible(sp.active)
        if sp.active:
            self.timeline.set_show(sp.start, sp.end, sp.tracks)
            self.show_start.setText(time_text(sp.start))
            self.show_end.setText(time_text(sp.end))
        self._refresh_position()

    def _fill_archive_menu(self) -> None:
        populate_archive_menu(self.archive_menu, self.archive.shows, self.player.play_archive)

    def showEvent(self, event) -> None:
        super().showEvent(event)
        self._refresh_controls()
        self.visibility_changed.emit(True)

    def hideEvent(self, event) -> None:
        super().hideEvent(event)
        self._clock.stop()
        self.visibility_changed.emit(False)

    def changeEvent(self, event) -> None:
        # Placeholder artwork is drawn from the palette; repaint on theme change.
        if event.type() in (event.Type.PaletteChange, event.Type.StyleChange):
            self.art.update()
        super().changeEvent(event)
