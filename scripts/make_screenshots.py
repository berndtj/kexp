#!/usr/bin/env python3
"""Regenerate the README screenshots in docs/screenshots/.

Renders the app's real widgets offscreen, filled with made-up demo data and
generated artwork, so the images never depend on what is on air. Run with the
system Qt (the pacman `pyside6`) so the Breeze style and icons are used:

    QT_QPA_PLATFORM=offscreen QT_QPA_PLATFORMTHEME=kde \
        python3 scripts/make_screenshots.py

The tray animation runs the real BandAnalyzer on synthetic music. Needs numpy
and Pillow (for the GIF).
"""

import io
import sys
from datetime import datetime, timedelta
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
sys.path.insert(0, str(ROOT / "src"))
OUT = ROOT / "docs" / "screenshots"

import numpy as np
from PIL import Image
from PySide6.QtCore import QBuffer, QObject, QPointF, Qt, Signal
from PySide6.QtGui import (
    QColor,
    QImage,
    QLinearGradient,
    QPainter,
    QPalette,
    QPixmap,
    QRadialGradient,
)
from PySide6.QtWidgets import QApplication

app = QApplication(sys.argv)

from kexp.config import Config
from kexp.icons import bars_icon, levels_to_heights
from kexp.player import Player, Status
from kexp.spectrum import SAMPLE_RATE, BandAnalyzer
from kexp.tracks import Show, Track
from kexp.tray import TrayIcon
from kexp.visualizer import Visualizer
from kexp.window import NowPlayingWindow

LIGHT_PANEL, LIGHT_TEXT = "#eff0f1", "#232629"
DARK_PANEL, DARK_TEXT = "#202326", "#fcfcfc"
BREEZE_DARK = {
    "Window": "#202326", "WindowText": "#fcfcfc", "Base": "#141618",
    "AlternateBase": "#1d1f22", "Text": "#fcfcfc", "Button": "#292c30",
    "ButtonText": "#fcfcfc", "Highlight": "#3daee9", "HighlightedText": "#fcfcfc",
    "PlaceholderText": "#a1a9b1", "ToolTipBase": "#292c30", "ToolTipText": "#fcfcfc",
}  # fmt: skip


# --- demo data ----------------------------------------------------------------


PALETTES = [
    ("#1b3a4b", "#f2a541", "#f25c54", "#f7b267", "#4f9d69"),
    ("#2d1e2f", "#5c80bc", "#e8c547", "#cdd1c4", "#30323d"),
    ("#0b3954", "#bfd7ea", "#ff6663", "#e0ff4f", "#fefffe"),
    ("#3d2c2e", "#d1b490", "#7d9d9c", "#e4dfda", "#4b4237"),
]


def demo_artwork(size: int = 500, seed: int = 0) -> QPixmap:
    """Original abstract cover art: overlapping soft circles on a gradient."""
    rng = np.random.default_rng(seed)
    c0, c1, *dots = PALETTES[seed % len(PALETTES)] if seed else PALETTES[0]
    pixmap = QPixmap(size, size)
    p = QPainter(pixmap)
    p.setRenderHint(QPainter.RenderHint.Antialiasing)
    bg = QLinearGradient(0, 0, size, size)
    bg.setColorAt(0, QColor(c0))
    bg.setColorAt(1, QColor(c1))
    p.fillRect(pixmap.rect(), bg)
    spots = [(0.30, 0.35, 0.28), (0.65, 0.55, 0.33), (0.45, 0.75, 0.18)]
    if seed:
        spots = [
            (rng.uniform(0.2, 0.8), rng.uniform(0.2, 0.8), rng.uniform(0.15, 0.35)) for _ in spots
        ]
    for (x, y, r), color in zip(spots, dots, strict=True):
        glow = QRadialGradient(QPointF(x * size, y * size), r * size)
        c = QColor(color)
        glow.setColorAt(0, c)
        c.setAlpha(0)
        glow.setColorAt(1, c)
        p.setBrush(glow)
        p.setPen(Qt.PenStyle.NoPen)
        p.drawEllipse(QPointF(x * size, y * size), r * size, r * size)
    p.end()
    return pixmap


def at(days_ago: int, hour: int, minute: int = 0) -> datetime:
    day = datetime.now().astimezone() - timedelta(days=days_ago)
    return day.replace(hour=hour, minute=minute, second=0, microsecond=0)


DEMO_SHOWS = [
    Show(i, name, [host], start=at(days, hour))
    for i, (days, hour, name, host) in enumerate(
        [
            (1, 1, "Variety Mix", "Night Owl"),
            (1, 5, "Early", "Sunrise Host"),
            (1, 7, "The Morning Show", "Morning Host"),
            (1, 10, "The Midday Show", "Midday Host"),
            (1, 13, "The Afternoon Show", "Afternoon Host"),
            (1, 18, "Drive Time", "Evening Host"),
            (1, 21, "Sonarchy", "Local Host"),
            (2, 7, "The Morning Show", "Morning Host"),
            (2, 10, "The Midday Show", "Midday Host"),
            (3, 7, "The Morning Show", "Morning Host"),
            (4, 7, "The Morning Show", "Morning Host"),
            (5, 7, "The Morning Show", "Morning Host"),
        ]
    )
]
DEMO_SONGS = [  # (minutes into the show, title, artist)
    (2, "Morning Static", "Paper Lighthouse"),
    (6, "Ferry Schedule", "The Tidal Clerks"),
    (11, "Slow Ascent", "Marlow & Finch"),
    (15, None, None),  # air break
    (19, "Copper Weather", "Gentle Machinery"),
    (23, "Northbound", "Ada Vane"),
    (27, "Small Hours", "Kettle Choir"),
    (32, "Signal Fires", "The Quiet Rooms"),
    (36, None, None),
    (40, "Lanterns Over the Sound", "The Example Ensemble"),
    (45, "Lowland Rain", "Fennimore"),
    (49, "Second Guess", "Oak & Wire"),
]
for minute in range(53, 180, 4):
    DEMO_SONGS.append(
        (minute, None, None) if minute % 5 == 0 else (minute, "Demo Song", "Demo Artist")
    )


def demo_plays(show: Show) -> list[Track]:
    return [
        Track(
            play_id=100 + i,
            title=title or "Air break",
            artist=artist or "",
            airbreak=title is None,
            airdate=show.start + timedelta(minutes=minute),
            show_id=show.show_id,
        )
        for i, (minute, title, artist) in enumerate(DEMO_SONGS)
    ]


DEMO_PLAYS = demo_plays(DEMO_SHOWS[2])
DEMO_TRACK = Track(
    play_id=109,
    title="Lanterns Over the Sound",
    artist="The Example Ensemble",
    album="Placeholder Skies",
    release_year="2026",
    show_id=DEMO_SHOWS[2].show_id,
    airdate=DEMO_SHOWS[2].start + timedelta(minutes=40),
)


class DemoArchive(QObject):
    """Stands in for kexp.archive.Archive: just the show list."""

    shows_changed = Signal()

    def __init__(self) -> None:
        super().__init__()
        self.shows = sorted(DEMO_SHOWS, key=lambda s: s.start, reverse=True)


class DemoNowPlaying(QObject):
    """Stands in for kexp.nowplaying.NowPlaying with a fixed track."""

    changed = Signal()
    track_changed = Signal(object)
    recent_changed = Signal()

    def __init__(self) -> None:
        super().__init__()
        self.track, self.show = DEMO_TRACK, DEMO_SHOWS[2]
        self.artwork, self.artwork_path, self.active = demo_artwork(), None, True
        heard = [t for t in DEMO_PLAYS if not t.airbreak and t.airdate < DEMO_TRACK.airdate]
        self.recent = [DEMO_TRACK, *reversed(heard)]

    def load_thumbnail(self, track, done) -> None:
        done(demo_artwork(80, seed=track.play_id))


class DemoShowPlaylist(QObject):
    """Stands in for kexp.showplaylist.ShowPlaylist."""

    changed = Signal()

    def __init__(self, archived: bool) -> None:
        super().__init__()
        show = DEMO_SHOWS[2]
        self.active = archived
        self.show = show if archived else None
        self.start = show.start if archived else None
        self.end = show.start + timedelta(hours=3) if archived else None
        self.tracks = DEMO_PLAYS if archived else []

    def previous_song(self) -> None: ...

    def next_song(self) -> None: ...

    def skip(self, delta) -> None: ...


class DemoSpotify(QObject):
    """Stands in for kexp.spotify.Spotify: connected, nothing saved yet."""

    state_changed = Signal()
    login_finished = Signal(bool, str)
    connected, display_name, client_id, playlist_url = True, "Demo Listener", "", ""
    client_secret, needs_reconnect = "", False

    def is_saved(self, track) -> bool:
        return False

    def sign_in(self, client_id: str, client_secret: str) -> None:
        pass

    def sign_out(self) -> None:
        pass


def pretend_playing(player: Player, show: Show | None = None) -> None:
    """Put the player into a 'playing' state without any audio."""
    player._wanted = True
    if show is not None:
        player._show = show
        player._resume_at = show.start + timedelta(minutes=42)
        player.airtime = lambda: player._resume_at
    player._set_status(Status.PLAYING)
    player.source_changed.emit()


def save(pixmap: QPixmap | QImage, name: str) -> None:
    OUT.mkdir(parents=True, exist_ok=True)
    pixmap.save(str(OUT / name))
    print("wrote", OUT / name)


# --- screenshots ----------------------------------------------------------------


def window_shots() -> None:
    archive, nowplaying = DemoArchive(), DemoNowPlaying()

    player = Player("high", 60)
    pretend_playing(player)
    window = NowPlayingWindow(
        player,
        nowplaying,
        archive,
        DemoSpotify(),
        DemoShowPlaylist(archived=False),
        on_favorite=lambda: None,
        on_save_track=lambda _t: None,
    )
    window._refresh_track()
    window.resize(560, window.sizeHint().height())
    window.show()
    save(window.grab(), "window-live.png")

    original = QApplication.palette()
    dark = QPalette(original)
    for role, color in BREEZE_DARK.items():
        dark.setColor(getattr(QPalette.ColorRole, role), QColor(color))
    QApplication.setPalette(dark)
    archived = Player("high", 60)
    pretend_playing(archived, DEMO_SHOWS[2])
    window2 = NowPlayingWindow(
        archived,
        nowplaying,
        archive,
        DemoSpotify(),
        DemoShowPlaylist(archived=True),
        on_favorite=lambda: None,
        on_save_track=lambda _t: None,
    )
    window2._refresh_track()
    window2.resize(560, window2.sizeHint().height())
    window2.show()
    window2._refresh_status()
    save(window2.grab(), "window-archive-dark.png")
    QApplication.setPalette(original)
    window.close()
    window2.close()


def menu_shot() -> None:
    player = Player("high", 75)
    pretend_playing(player)
    config = Config(path=Path("/dev/null"))
    tray = TrayIcon(
        config, player, DemoNowPlaying(), Visualizer(player), DemoArchive(), DemoSpotify()
    )
    tray._refresh()

    main = tray.menu.grab()
    archive_menu = tray.archive_menu
    archive_menu.adjustSize()
    archive = archive_menu.grab()
    day_menu = archive_menu.actions()[0].menu()
    day_menu.adjustSize()
    day = day_menu.grab()

    # Lay the menus out as they cascade: main -> Archive -> a day.
    archive_y = tray.menu.actionGeometry(tray.archive_menu.menuAction()).top()
    pad, overlap = 16, 6
    width = main.width() + archive.width() + day.width() - 2 * overlap + 2 * pad
    height = max(main.height(), archive_y + archive.height(), archive_y + day.height()) + 2 * pad
    canvas = QPixmap(width, height)
    canvas.fill(QColor(LIGHT_PANEL))
    p = QPainter(canvas)
    p.drawPixmap(pad, pad, main)
    p.drawPixmap(pad + main.width() - overlap, pad + archive_y, archive)
    p.drawPixmap(pad + main.width() + archive.width() - 2 * overlap, pad + archive_y, day)
    p.end()
    save(canvas, "tray-menu.png")


def synthetic_music(seconds: float) -> np.ndarray:
    """120 bpm: kick on the beat, hi-hat off the beat, a bass line and chords."""
    t = np.arange(int(seconds * SAMPLE_RATE)) / SAMPLE_RATE
    beat = (t * 2) % 1  # position within each beat (0..1)
    kick = np.sin(2 * np.pi * 55 * t) * np.exp(-beat * 18)
    rng = np.random.default_rng(7)
    hat = rng.standard_normal(len(t)) * np.exp(-((beat + 0.5) % 1) * 40) * 0.25
    hat = np.diff(hat, prepend=0)  # crude high-pass
    bar = (t / 2).astype(int) % 4
    bass = 0.35 * np.sin(2 * np.pi * np.array([82, 98, 73, 110])[bar] * t)
    swell = 0.5 + 0.5 * np.sin(2 * np.pi * 0.25 * t)
    chord = sum(np.sin(2 * np.pi * f * t) for f in (440, 554, 659)) * 0.12 * swell
    return (0.6 * kick + hat + bass + chord).astype(np.float32)


def tray_gif() -> None:
    fps, step = 15, SAMPLE_RATE // 15
    audio = synthetic_music(8)
    analyzer = BandAnalyzer()
    frames = []
    for i in range(0, len(audio) - step, step):
        analyzer.push(audio[i : i + step])
        levels = analyzer.update()
        if i >= 4 * SAMPLE_RATE:  # let the automatic gain settle first
            frames.append(levels_to_heights(levels))

    def panel(heights) -> Image.Image:
        cell, icon = 72, 44  # 22 px icon at 2x
        img = QImage(cell * 2, cell, QImage.Format.Format_ARGB32)
        p = QPainter(img)
        for i, (bg, fg) in enumerate(((LIGHT_PANEL, LIGHT_TEXT), (DARK_PANEL, DARK_TEXT))):
            p.fillRect(i * cell, 0, cell, cell, QColor(bg))
            pix = bars_icon(heights, QColor(fg)).pixmap(icon, icon)
            p.drawPixmap(i * cell + (cell - icon) // 2, (cell - icon) // 2, pix)
        p.end()
        buf = QBuffer()
        buf.open(QBuffer.OpenModeFlag.WriteOnly)
        img.save(buf, "PNG")
        return Image.open(io.BytesIO(bytes(buf.data()))).convert("RGB")

    images = [panel(h) for h in frames]
    OUT.mkdir(parents=True, exist_ok=True)
    images[0].save(
        OUT / "tray-animation.gif",
        save_all=True,
        append_images=images[1:],
        duration=round(1000 / fps),
        loop=0,
    )
    print("wrote", OUT / "tray-animation.gif", f"({len(images)} frames)")


if __name__ == "__main__":
    window_shots()
    menu_shot()
    tray_gif()
