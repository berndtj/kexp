"""System tray icon, its context menu and song-change notifications.

Left click: play/stop. Middle click: mute. Right click: menu.
On Plasma the menu is drawn by the panel (over DBusMenu), so it automatically
uses the Plasma theme; it cannot hold custom widgets such as sliders, which is
why volume is a list of presets here and a slider in the Now Playing window.
"""

import logging
from pathlib import Path

from PySide6.QtCore import QEvent, QFileSystemWatcher, QObject, QTimer, Signal
from PySide6.QtGui import QAction, QActionGroup, QIcon
from PySide6.QtWidgets import QApplication, QMenu, QMessageBox, QSystemTrayIcon

from kexp import APP_NAME, __version__
from kexp.archive import Archive
from kexp.config import Config
from kexp.icons import (
    PLASMA_CONFIG_FILES,
    app_icon,
    bars_icon,
    levels_to_heights,
    panel_text_color,
    play_icon,
    static_tray_icon,
    themed,
    volume_icon,
)
from kexp.menus import airtime_text, menu_text, populate_archive_menu, source_text
from kexp.notifier import Notifier
from kexp.nowplaying import NowPlaying
from kexp.player import STREAMS, Player, Status
from kexp.visualizer import Visualizer

log = logging.getLogger(__name__)

VOLUME_STEPS = (10, 25, 50, 75, 100)


class TrayIcon(QSystemTrayIcon):
    open_window = Signal()

    def __init__(
        self,
        config: Config,
        player: Player,
        nowplaying: NowPlaying,
        visualizer: Visualizer,
        archive: Archive,
    ) -> None:
        self._panel_color = panel_text_color()
        super().__init__(static_tray_icon(self._panel_color))
        self.config = config
        self.player = player
        self.nowplaying = nowplaying
        self.visualizer = visualizer
        self.archive = archive
        self.notifier = Notifier(self)
        self._bar_heights: tuple[int, ...] | None = None  # None: static logo shown

        self.menu = QMenu()
        self._build_menu()
        self.setContextMenu(self.menu)

        self.activated.connect(self._on_activated)
        player.status_changed.connect(self._refresh)
        for signal in (player.volume_changed, player.muted_changed, player.quality_changed):
            signal.connect(self._refresh)
        player.stream_lost.connect(self._on_stream_lost)
        player.source_changed.connect(self._refresh)
        player.archive_unavailable.connect(self._on_archive_unavailable)
        archive.shows_changed.connect(self._fill_archive_menu)
        # The archive's air-time clock moves on its own; keep the menu current.
        self._clock = QTimer(self)
        self._clock.setInterval(30_000)
        self._clock.timeout.connect(self._refresh)
        self._clock.start()
        nowplaying.changed.connect(self._refresh)
        nowplaying.track_changed.connect(self._on_track_changed)
        visualizer.frame.connect(self._on_frame)

        # Redraw the tray logo in the new colour when the Plasma theme changes.
        self._theme_watcher = _ThemeWatcher(self._on_theme_changed)
        self._refresh()

    # --- menu -------------------------------------------------------------

    def _build_menu(self) -> None:
        m = self.menu
        self.now_action = m.addAction(app_icon(), "Now Playing…", self.open_window.emit)
        self.status_action = m.addAction("")
        self.status_action.setEnabled(False)
        self.play_action = m.addAction("", self.player.toggle)
        m.addSeparator()

        self.live_action = m.addAction(themed("media-record"), "Listen live", self.player.play_live)
        self.live_action.setCheckable(True)
        self.archive_menu = m.addMenu(themed("view-history"), "Archive")
        self._fill_archive_menu()
        m.addSeparator()

        self.quality_menu = m.addMenu(themed("audio-x-generic"), "Quality")
        group = QActionGroup(self.quality_menu)
        self.quality_actions: dict[str, QAction] = {}
        for key, (label, _url) in STREAMS.items():
            action = QAction(label, group, checkable=True)
            action.triggered.connect(lambda _=False, k=key: self.player.set_quality(k))
            self.quality_menu.addAction(action)
            self.quality_actions[key] = action

        self.volume_menu = m.addMenu("Volume")
        self.mute_action = self.volume_menu.addAction("Mute")
        self.mute_action.setCheckable(True)
        self.mute_action.triggered.connect(self.player.set_muted)
        self.volume_menu.addSeparator()
        group = QActionGroup(self.volume_menu)
        # Optional: the window's slider can pick a value that is not a preset.
        group.setExclusionPolicy(QActionGroup.ExclusionPolicy.ExclusiveOptional)
        self.volume_actions: dict[int, QAction] = {}
        for step in VOLUME_STEPS:
            action = QAction(f"{step}%", group, checkable=True)
            action.triggered.connect(lambda _=False, v=step: self.player.set_volume(v))
            self.volume_menu.addAction(action)
            self.volume_actions[step] = action

        m.addSeparator()
        self._add_toggle("Play on startup", "autoplay")
        self._add_toggle("Song notifications", "notifications")
        animate = self._add_toggle("Animate tray icon", "animate_icon")
        animate.toggled.connect(self.visualizer.set_enabled)
        m.addSeparator()
        m.addAction(themed("help-about"), "About", self._show_about)
        m.addAction(themed("application-exit"), "Quit", QApplication.quit)

    def _add_toggle(self, label: str, attr: str) -> QAction:
        action = self.menu.addAction(label)
        action.setCheckable(True)
        action.setChecked(getattr(self.config, attr))
        action.toggled.connect(lambda checked: self.config.update(**{attr: checked}))
        return action

    def _refresh(self, *_args) -> None:
        p, track = self.player, self.nowplaying.track

        if track:
            line = f"{track.title} — {track.artist}" if track.artist else track.title
            self.now_action.setText(menu_text(line))
            art = self.nowplaying.artwork
            self.now_action.setIcon(QIcon(art) if not art.isNull() else app_icon())
        else:
            self.now_action.setText("Now Playing…")
            self.now_action.setIcon(app_icon())

        status = str(p.status)
        if p.muted and p.is_playing:
            status += " (muted)"
        source = source_text(p)
        self.status_action.setText(menu_text(f"{status} · {source}"))
        self.live_action.setChecked(p.is_live)
        self.quality_menu.setEnabled(p.is_live)  # archive files have one quality
        self.play_action.setText("Stop" if p.is_playing else "Play")
        self.play_action.setIcon(play_icon(p.is_playing))

        for key, action in self.quality_actions.items():
            action.setChecked(key == p.quality)
        self.mute_action.setChecked(p.muted)
        for step, action in self.volume_actions.items():
            action.setChecked(step == p.volume)
        self.volume_menu.setIcon(volume_icon(p.volume, p.muted))

        tooltip = [f"{APP_NAME}: {status} · {source}"]
        if track and p.status == Status.PLAYING:
            tooltip.append(track.title + (f" — {track.artist}" if track.artist else ""))
        if self.nowplaying.show:
            tooltip.append(self.nowplaying.show.label)
        self.setToolTip("\n".join(tooltip))

    # --- events -----------------------------------------------------------

    def _on_activated(self, reason: QSystemTrayIcon.ActivationReason) -> None:
        R = QSystemTrayIcon.ActivationReason
        if reason == R.Trigger:
            self.player.toggle()
        elif reason == R.MiddleClick:
            self.player.set_muted(not self.player.muted)

    def _on_track_changed(self, track) -> None:
        if track.airbreak or not self.player.is_playing or not self.config.notifications:
            return
        self.notifier.notify(
            track.title,
            [track.artist, track.album_line],
            image=self.nowplaying.artwork_path,
            tag="track",
        )

    def _fill_archive_menu(self) -> None:
        populate_archive_menu(self.archive_menu, self.archive.shows, self.player.play_archive)

    def _on_archive_unavailable(self, when) -> None:
        self.notifier.notify(
            "Not in the archive yet",
            [
                (
                    f"{airtime_text(when)} has not been published yet; it usually appears "
                    "a few hours after broadcast."
                ),
                "Switching to the live stream.",
            ],
        )
        self.player.play_live()

    def _on_stream_lost(self, reason: str) -> None:
        if self.config.notifications:
            self.notifier.notify("Stream interrupted", [f"{reason}. Reconnecting…"])

    def _on_frame(self, levels) -> None:
        heights = levels_to_heights(levels) if levels is not None else None
        if heights != self._bar_heights:  # skip D-Bus updates that change nothing
            self._draw_bars(heights)

    def _draw_bars(self, heights: tuple[int, ...] | None) -> None:
        self._bar_heights = heights
        if heights is None:
            self.setIcon(static_tray_icon(self._panel_color))
        else:
            self.setIcon(bars_icon(heights, self._panel_color))

    def _on_theme_changed(self) -> None:
        self._panel_color = panel_text_color()
        self._draw_bars(self._bar_heights)
        self._refresh()

    def _show_about(self) -> None:
        QMessageBox.about(
            None,
            f"About {APP_NAME}",
            f"{APP_NAME} {__version__}\n\n"
            "Listen to KEXP 90.3 FM Seattle from your system tray.\n"
            "Playlist data and artwork: api.kexp.org",
        )


class _ThemeWatcher(QObject):
    """Calls back when the colour scheme or the Plasma style changes."""

    def __init__(self, callback) -> None:
        super().__init__()
        self._callback = callback
        app = QApplication.instance()
        app.installEventFilter(self)
        app.styleHints().colorSchemeChanged.connect(lambda *_: callback())
        # The Plasma style lives in plasmarc, which no Qt event reports.
        self._files = QFileSystemWatcher(self)
        self._files.fileChanged.connect(self._on_file_changed)
        self._watch()

    def _watch(self) -> None:
        missing = [str(p) for p in PLASMA_CONFIG_FILES if str(p) not in self._files.files()]
        existing = [p for p in missing if Path(p).exists()]
        if existing:
            self._files.addPaths(existing)

    def _on_file_changed(self, _path: str) -> None:
        self._watch()  # KDE saves by replacing the file, which drops the watch
        self._callback()

    def eventFilter(self, obj, event) -> bool:
        if obj is QApplication.instance() and event.type() == QEvent.Type.ApplicationPaletteChange:
            self._callback()
        return False
