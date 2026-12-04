"""Theme-aware icons, including the tray's four-bar logo.

The tray logo is four vertical bars on a 22 px grid (Plasma's panel icon size).
- Stopped: the bars stand at fixed heights. When installed, the icon is looked
  up by name (hicolor/scalable/status/kexp-tray.svg), and Plasma recolours it
  to fit the panel, as it does for its own symbolic icons.
- Playing: the bars move with the music. Each frame is drawn here in the
  panel's text colour, read from the Plasma settings.
"""

import configparser
import os
from importlib import resources
from pathlib import Path

from PySide6.QtCore import QRectF, Qt
from PySide6.QtGui import (
    QColor,
    QGuiApplication,
    QIcon,
    QPainter,
    QPainterPath,
    QPalette,
    QPixmap,
)
from PySide6.QtWidgets import QApplication, QStyle

ICON_DIR = resources.files("kexp") / "resources" / "icons"
SP = QStyle.StandardPixmap

# Tray logo geometry on a 22 px grid; must match resources/icons/kexp-tray.svg.
GRID = 22
BAR_X = (0, 6, 12, 18)
BAR_WIDTH = 4
BAR_BOTTOM = 20
BAR_MAX = 18  # tallest bar, in px at 22 px
BAR_MIN = 2  # bars never vanish completely
STATIC_HEIGHTS = (13, 8, 18, 14)
RENDER_SIZES = (16, 22, 24, 32, 44, 64)  # 44 = 22 px at 2x HiDPI

DARK_TEXT, LIGHT_TEXT = "#232629", "#fcfcfc"  # Breeze text colours


def app_icon() -> QIcon:
    return QIcon.fromTheme("kexp", QIcon(str(ICON_DIR / "kexp.svg")))


def themed(name: str, fallback: QStyle.StandardPixmap | None = None) -> QIcon:
    """An icon from the user's icon theme (Breeze on Plasma), with a Qt fallback."""
    icon = QIcon.fromTheme(name)
    if icon.isNull() and fallback is not None:
        icon = QApplication.style().standardIcon(fallback)
    return icon


def volume_icon(volume: int, muted: bool) -> QIcon:
    if muted or volume == 0:
        return themed("audio-volume-muted", SP.SP_MediaVolumeMuted)
    level = "high" if volume > 66 else "medium" if volume > 33 else "low"
    return themed(f"audio-volume-{level}", SP.SP_MediaVolume)


def favorite_icon(saved: bool) -> QIcon:
    """Outline heart from the icon theme; filled heart in the accent colour."""
    if not saved:
        icon = themed("love")
        return icon if not icon.isNull() else themed("non-starred")
    color = QGuiApplication.palette().color(QPalette.ColorRole.Highlight)
    icon = QIcon()
    for size in (16, 22, 24, 32, 48):
        pixmap = QPixmap(size, size)
        pixmap.fill(Qt.GlobalColor.transparent)
        painter = QPainter(pixmap)
        painter.setRenderHint(QPainter.RenderHint.Antialiasing)
        s = size / 24  # heart drawn on a 24 px grid
        path = QPainterPath()
        path.moveTo(12 * s, 20.5 * s)
        path.cubicTo(5 * s, 15.5 * s, 2 * s, 12 * s, 2 * s, 8.25 * s)
        path.cubicTo(2 * s, 5.4 * s, 4.3 * s, 3.5 * s, 6.9 * s, 3.5 * s)
        path.cubicTo(9.1 * s, 3.5 * s, 10.9 * s, 4.7 * s, 12 * s, 6.5 * s)
        path.cubicTo(13.1 * s, 4.7 * s, 14.9 * s, 3.5 * s, 17.1 * s, 3.5 * s)
        path.cubicTo(19.7 * s, 3.5 * s, 22 * s, 5.4 * s, 22 * s, 8.25 * s)
        path.cubicTo(22 * s, 12 * s, 19 * s, 15.5 * s, 12 * s, 20.5 * s)
        painter.fillPath(path, color)
        painter.end()
        icon.addPixmap(pixmap)
    return icon


def play_icon(playing: bool) -> QIcon:
    if playing:
        return themed("media-playback-stop", SP.SP_MediaStop)
    return themed("media-playback-start", SP.SP_MediaPlay)


# --- tray logo ------------------------------------------------------------


def levels_to_heights(levels) -> tuple[int, ...]:
    """0..1 levels -> whole-pixel bar heights on the 22 px grid."""
    return tuple(
        max(BAR_MIN, min(BAR_MAX, round(BAR_MIN + v * (BAR_MAX - BAR_MIN)))) for v in levels
    )


def bars_icon(heights: tuple[int, ...], color: QColor) -> QIcon:
    icon = QIcon()
    for size in RENDER_SIZES:
        scale = size / GRID
        pixmap = QPixmap(size, size)
        pixmap.fill(Qt.GlobalColor.transparent)
        painter = QPainter(pixmap)
        for x, h in zip(BAR_X, heights, strict=True):
            rect = QRectF(x * scale, (BAR_BOTTOM - h) * scale, BAR_WIDTH * scale, h * scale)
            painter.fillRect(rect, color)
        painter.end()
        icon.addPixmap(pixmap)
    return icon


def static_tray_icon(color: QColor) -> QIcon:
    if QIcon.hasThemeIcon("kexp-tray"):
        return QIcon.fromTheme("kexp-tray")  # by name: Plasma recolours it
    return bars_icon(STATIC_HEIGHTS, color)


def _config_home() -> Path:
    return Path(os.environ.get("XDG_CONFIG_HOME") or Path.home() / ".config")


PLASMA_CONFIG_FILES = (_config_home() / "plasmarc", _config_home() / "kdeglobals")


def _ini(path: Path, section: str, key: str) -> str | None:
    parser = configparser.ConfigParser(interpolation=None, strict=False)
    parser.optionxform = str  # KDE keys are case-sensitive
    try:
        parser.read(path, encoding="utf-8")
        return parser.get(section, key, fallback=None)
    except (configparser.Error, UnicodeDecodeError):
        return None


def panel_text_color() -> QColor:
    """Best guess at the Plasma panel's text colour.

    Plasma styles other than the default one ("Breeze Dark", "Breeze Light",
    third-party) have their own colours; the default follows the colour scheme
    in kdeglobals. Outside Plasma, the application palette is used.
    """
    style = (_ini(PLASMA_CONFIG_FILES[0], "Theme", "name") or "default").lower()
    if style != "default":
        return QColor(LIGHT_TEXT if "dark" in style else DARK_TEXT)
    rgb = _ini(PLASMA_CONFIG_FILES[1], "Colors:Window", "ForegroundNormal")
    if rgb:
        try:
            r, g, b = (int(c) for c in rgb.split(",")[:3])
            return QColor(r, g, b)
        except ValueError:
            pass
    return QGuiApplication.palette().color(QPalette.ColorRole.WindowText)
