#!/usr/bin/env python3
"""Regenerate the README screenshots in docs/screenshots/.

Runs the real app (target/release/kexp, built first if needed) against a
stand-in KEXP server on 127.0.0.1 that serves made-up demo shows, songs,
generated artwork and synthetic audio, so the images never depend on what is
on air. Nothing is played aloud: the app runs muted, with its own settings in
a temporary directory, and its window is drawn offscreen.

    python3 scripts/make_screenshots.py

- window-live.png, window-archive-dark.png: the app's --snapshot option.
- tray-menu.png: the tray menu, read from the running app over D-Bus and drawn
  with Qt menus (as Plasma draws it) in the Breeze style.
- tray-animation.gif: the tray icon frames the app publishes while playing
  synthetic music, on light and dark panels.

Needs PySide6 (the pacman `pyside6`, for the Breeze style), dbus-python,
numpy and Pillow. Briefly shows a KEXP icon in the tray while it runs.
"""

import io
import json
import os
import re
import shutil
import struct
import subprocess
import sys
import tempfile
import threading
import time
from datetime import datetime, timedelta
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
from urllib.parse import parse_qs, urlparse

import dbus
import numpy as np
from PIL import Image

ROOT = Path(__file__).resolve().parent.parent
OUT = ROOT / "docs" / "screenshots"
APP = ROOT / "target" / "release" / "kexp"

# The app runs on the normal desktop session (for the tray and D-Bus); only
# this script's own Qt (for drawing menus) is offscreen.
APP_ENV = dict(os.environ)
os.environ["QT_QPA_PLATFORM"] = "offscreen"
os.environ.setdefault("QT_QPA_PLATFORMTHEME", "kde")

from PySide6.QtGui import QActionGroup, QColor, QIcon, QPainter, QPixmap  # noqa: E402
from PySide6.QtWidgets import QApplication, QMenu  # noqa: E402

qt = QApplication(sys.argv)

LIGHT_PANEL, LIGHT_TEXT = "#eff0f1", "#232629"
DARK_PANEL, DARK_TEXT = "#202326", "#fcfcfc"


# --- demo data ----------------------------------------------------------------

PALETTES = [
    ("#1b3a4b", "#f2a541", "#f25c54", "#f7b267", "#4f9d69"),
    ("#2d1e2f", "#5c80bc", "#e8c547", "#cdd1c4", "#30323d"),
    ("#0b3954", "#bfd7ea", "#ff6663", "#e0ff4f", "#fefffe"),
    ("#3d2c2e", "#d1b490", "#7d9d9c", "#e4dfda", "#4b4237"),
]


def rgb(color: str) -> np.ndarray:
    return np.array([int(color[i : i + 2], 16) for i in (1, 3, 5)], dtype=np.float64)


def demo_artwork(size: int = 500, seed: int = 0) -> bytes:
    """Original abstract cover art: overlapping soft circles on a gradient (JPEG)."""
    rng = np.random.default_rng(seed)
    c0, c1, *dots = PALETTES[seed % len(PALETTES)] if seed else PALETTES[0]
    y, x = np.mgrid[0:size, 0:size] + 0.5
    t = ((x + y) / (2 * size))[..., None]
    img = rgb(c0) * (1 - t) + rgb(c1) * t
    spots = [(0.30, 0.35, 0.28), (0.65, 0.55, 0.33), (0.45, 0.75, 0.18)]
    if seed:
        spots = [
            (rng.uniform(0.2, 0.8), rng.uniform(0.2, 0.8), rng.uniform(0.15, 0.35)) for _ in spots
        ]
    for (cx, cy, r), color in zip(spots, dots, strict=True):
        d = np.hypot(x - cx * size, y - cy * size) / (r * size)
        a = np.clip(1 - d, 0, 1)[..., None]
        img = img * (1 - a) + rgb(color) * a
    out = io.BytesIO()
    Image.fromarray(img.round().astype(np.uint8)).save(out, "JPEG", quality=90)
    return out.getvalue()


NOW = datetime.now().astimezone().replace(microsecond=0)


def at(days_ago: int, hour: int, minute: int = 0) -> datetime:
    day = NOW - timedelta(days=days_ago)
    return day.replace(hour=hour, minute=minute, second=0)


SHOWS = [
    {"id": i, "program_name": name, "host_names": [host], "start": at(days, hour)}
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
SHOW = SHOWS[2]  # the one the screenshots play
SONGS = [  # (minutes into the show, title, artist)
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
    SONGS.append((minute, None, None) if minute % 5 == 0 else (minute, "Demo Song", "Demo Artist"))
FEATURED = 9  # "Lanterns Over the Sound": the song on screen
FEATURED_AT = SHOW["start"] + timedelta(minutes=SONGS[FEATURED][0])
ARCHIVE_AT = SHOW["start"] + timedelta(minutes=42)  # where the archive shot plays


def plays(shift: timedelta = timedelta(0)) -> list[dict]:
    """The show's plays, newest first; `shift` moves them in time (live)."""
    out = []
    for i, (minute, title, artist) in enumerate(SONGS):
        play = {
            "id": 100 + i,
            "airdate": SHOW["start"] + timedelta(minutes=minute) + shift,
            "show": SHOW["id"],
            "play_type": "airbreak" if title is None else "trackplay",
        }
        if title is not None:
            play |= {"song": title, "artist": artist, "album": "", "release_date": ""}
            play["thumbnail_uri"] = f"/art/{100 + i}-thumb.jpg"
        if i == FEATURED:
            play |= {"album": "Placeholder Skies", "release_date": "2026-03-06"}
            play["image_uri"] = "/art/0.jpg"
        out.append(play)
    return sorted(out, key=lambda p: p["airdate"], reverse=True)


# --- audio ----------------------------------------------------------------------

RATE = 44_100


def wav_header(rate: int, channels: int, bits: int, data_bytes: int) -> bytes:
    block = channels * bits // 8
    return (
        b"RIFF" + struct.pack("<I", min(data_bytes + 36, 0xFFFFFFFF)) + b"WAVE"
        + b"fmt " + struct.pack("<IHHIIHH", 16, 1, channels, rate, rate * block, block, bits)
        + b"data" + struct.pack("<I", min(data_bytes, 0xFFFFFFFF))
    )  # fmt: skip


def synthetic_music(seconds: float) -> bytes:
    """120 bpm: kick on the beat, hi-hat off the beat, a bass line and chords.
    16-bit stereo; loops seamlessly every 8 seconds."""
    t = np.arange(int(seconds * RATE)) / RATE
    beat = (t * 2) % 1  # position within each beat (0..1)
    kick = np.sin(2 * np.pi * 55 * t) * np.exp(-beat * 18)
    rng = np.random.default_rng(7)
    hat = rng.standard_normal(len(t)) * np.exp(-((beat + 0.5) % 1) * 40) * 0.25
    hat = np.diff(hat, prepend=0)  # crude high-pass
    bar = (t / 2).astype(int) % 4
    bass = 0.35 * np.sin(2 * np.pi * np.array([82, 98, 73, 110])[bar] * t)
    swell = 0.5 + 0.5 * np.sin(2 * np.pi * 0.25 * t)
    chord = sum(np.sin(2 * np.pi * f * t) for f in (440, 554, 659)) * 0.12 * swell
    mono = np.clip((0.6 * kick + hat + bass + chord) * 0.5, -1, 1)
    return (np.repeat(mono, 2) * 32767).astype("<i2").tobytes()


MUSIC = synthetic_music(8)
SILENCE = bytes(len(MUSIC))
# The live stream plays MUSIC only for the tray animation, where the app is
# muted; the other shots show an unmuted app playing silence.
music_on = threading.Event()
ARCHIVE_RATE, ARCHIVE_BYTES = 8000, 8000 * 3 * 3600  # 3 hours of 8-bit mono silence


# --- the stand-in server --------------------------------------------------------


def iso(when: datetime) -> str:
    return when.isoformat()


def arg_time(query: dict, key: str) -> datetime | None:
    value = query.get(key, [None])[0]
    return datetime.fromisoformat(value.replace("Z", "+00:00")) if value else None


class Handler(BaseHTTPRequestHandler):
    def log_message(self, *args) -> None:
        pass

    def send(self, body: bytes, kind: str) -> None:
        self.send_response(200)
        self.send_header("Content-Type", kind)
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)

    def json(self, data) -> None:
        def encode(value):
            if isinstance(value, datetime):
                return iso(value)
            raise TypeError(value)

        self.send(json.dumps(data, default=encode).encode(), "application/json")

    def do_GET(self) -> None:  # noqa: N802
        url = urlparse(self.path)
        query = parse_qs(url.query)
        try:
            self.route(url.path, query)
        except (BrokenPipeError, ConnectionResetError):
            pass

    def route(self, path: str, query: dict) -> None:
        if path == "/v2/shows/":
            self.json({"results": [show_json(s) for s in sorted(SHOWS, key=lambda s: s["start"], reverse=True)]})
        elif m := re.fullmatch(r"/v2/shows/(\d+)/", path):
            self.json(show_json(SHOWS[int(m[1])]))
        elif path == "/v2/plays/":
            after, before = arg_time(query, "airdate_after"), arg_time(query, "airdate_before")
            if before is None:  # live: the featured song is on air now
                found = [p for p in plays(NOW - timedelta(minutes=1) - FEATURED_AT) if p["airdate"] <= NOW]
            else:
                found = [p for p in plays() if p["airdate"] <= before and (after is None or p["airdate"] >= after)]
            limit = int(query.get("limit", ["20"])[0])
            self.json({"results": [p | {"image_uri": self.absolute(p.get("image_uri")), "thumbnail_uri": self.absolute(p.get("thumbnail_uri"))} for p in found[:limit]]})
        elif path == "/get_streaming_url/":
            when = arg_time(query, "timestamp")
            show = max((s for s in SHOWS if s["start"] <= when), key=lambda s: s["start"])
            offset = (when - show["start"]).total_seconds()
            self.json({"sg-url": self.absolute(f"/archive/{show['id']}.wav"), "sg-offset": offset})
        elif m := re.fullmatch(r"/art/(\d+)(-thumb)?\.jpg", path):
            self.send(demo_artwork(80 if m[2] else 500, seed=int(m[1])), "image/jpeg")
        elif path.startswith("/stream/"):
            self.send_response(200)
            self.send_header("Content-Type", "audio/x-wav")
            self.end_headers()
            self.wfile.write(wav_header(RATE, 2, 16, 0xFFFFFFF0))
            while True:
                self.wfile.write(MUSIC if music_on.is_set() else SILENCE)
        elif path.startswith("/archive/"):
            self.archive_file()
        else:
            self.send_error(404)

    def absolute(self, path: str | None) -> str:
        return f"http://127.0.0.1:{self.server.server_port}{path}" if path else ""

    def archive_file(self) -> None:
        """A 3-hour block of silence, with byte ranges for seeking."""
        header = wav_header(ARCHIVE_RATE, 1, 8, ARCHIVE_BYTES)
        total = len(header) + ARCHIVE_BYTES
        start = 0
        if m := re.fullmatch(r"bytes=(\d+)-\d*", self.headers.get("Range", "")):
            start = min(int(m[1]), total)
        self.send_response(206 if start else 200)
        self.send_header("Content-Type", "audio/x-wav")
        self.send_header("Accept-Ranges", "bytes")
        self.send_header("Content-Length", str(total - start))
        if start:
            self.send_header("Content-Range", f"bytes {start}-{total - 1}/{total}")
        self.end_headers()
        if start < len(header):
            self.wfile.write(header[start:])
            start = len(header)
        silence = b"\x80" * 65536
        for _ in range(start, total, len(silence)):
            self.wfile.write(silence)


def show_json(show: dict) -> dict:
    return {
        "id": show["id"],
        "program_name": show["program_name"],
        "host_names": show["host_names"],
        "start_time": show["start"],
        "image_uri": "",
    }


def start_server() -> str:
    server = ThreadingHTTPServer(("127.0.0.1", 0), Handler)
    server.daemon_threads = True
    threading.Thread(target=server.serve_forever, daemon=True).start()
    return f"http://127.0.0.1:{server.server_port}"


# --- running the app ----------------------------------------------------------


def settings(base: Path, dark: bool = False, volume: int = 60, muted: bool = False) -> Path:
    """A config dir: Breeze Light or Dark, Noto Sans 10, connected to Spotify."""
    home = base / ("dark" if dark else "light")
    (home / "kexp").mkdir(parents=True, exist_ok=True)
    scheme = Path("/usr/share/color-schemes") / ("BreezeDark.colors" if dark else "BreezeLight.colors")
    colors = scheme.read_text() if scheme.exists() else ""
    general = "[General]\nfont=Noto Sans,10,-1,5,400,0,0,0,0,0,0,0,0,0,0,1\n"
    icons = f"[Icons]\nTheme={'breeze-dark' if dark else 'breeze'}\n"
    (home / "kdeglobals").write_text(f"{general}\n{icons}\n{colors}")
    (home / "plasmarc").write_text(f"[Theme]\nname={'breeze-dark' if dark else 'default'}\n")
    config = {"quality": "high", "volume": volume, "muted": muted, "autoplay": False, "notifications": False,
              "animate_icon": True, "sound": "normal", "leveling": True, "output": ""}  # fmt: skip
    (home / "kexp" / "config.json").write_text(json.dumps(config))
    spotify = {
        "client_id": "0" * 32, "client_secret": "0" * 32, "refresh_token": "demo",
        "access_token": "demo", "expires_at": time.time() + 86400, "display_name": "Demo Listener",
        "scope": "playlist-modify-private playlist-modify-public playlist-read-private user-read-private",
        "saved": {},
    }  # fmt: skip
    (home / "kexp" / "spotify.json").write_text(json.dumps(spotify))
    return home


def app_env(server: str, home: Path, cache: Path, offscreen: bool) -> dict:
    env = APP_ENV | {"KEXP_API": server, "XDG_CONFIG_HOME": str(home), "XDG_CACHE_HOME": str(cache)}
    if offscreen:  # the KDE platform theme reads the colour scheme
        env |= {"QT_QPA_PLATFORM": "offscreen", "QT_QPA_PLATFORMTHEME": "kde"}
    return env


def snapshot(env: dict, args: list[str], name: str, work: Path) -> None:
    shot = work / name  # --snapshot also saves the dialogs beside it; keep only this
    subprocess.run([APP, *args, "--snapshot", shot], env=env, check=True, timeout=60)
    save(QPixmap(str(shot)), name)


def save(image: QPixmap, name: str) -> None:
    OUT.mkdir(parents=True, exist_ok=True)
    image.save(str(OUT / name))
    print("wrote", OUT / name)


def window_shots(server: str, work: Path) -> None:
    light = app_env(server, settings(work), work / "cache", offscreen=True)
    snapshot(light, ["--play"], "window-live.png", work)
    dark = app_env(server, settings(work, dark=True), work / "cache", offscreen=True)
    hours = (NOW - ARCHIVE_AT).total_seconds() / 3600
    snapshot(dark, ["--archive-hours-ago", f"{hours:.4f}"], "window-archive-dark.png", work)


# --- tray: icon frames and menu -------------------------------------------------


def tray_item(bus: dbus.SessionBus, pid: int) -> str:
    name = f"org.kde.StatusNotifierItem-{pid}-1"
    for _ in range(100):
        if bus.name_has_owner(name):
            return name
        time.sleep(0.1)
    raise SystemExit("the app's tray icon did not appear")


def icon_alpha(pixmaps, size: int = 44) -> np.ndarray:
    """The size x size tray pixmap (ARGB32, network order) as an alpha mask."""
    for w, h, data in pixmaps:
        if w == size and h == size:
            return np.frombuffer(bytes(data), np.uint8).reshape(h, w, 4)[..., 0].copy()
    raise SystemExit(f"no {size} px tray icon")


def record_icon(props: dbus.Interface, seconds: float, fps: int = 15) -> list[np.ndarray]:
    """Sample the published tray icon `fps` times a second."""
    frames, start = [], time.monotonic()
    for i in range(int(seconds * fps)):
        time.sleep(max(0.0, start + i / fps - time.monotonic()))
        frames.append(icon_alpha(props.Get("org.kde.StatusNotifierItem", "IconPixmap")))
    return frames


def tray_gif(frames: list[np.ndarray], fps: int = 15) -> None:
    cell, size = 72, frames[0].shape[0]

    def panel(alpha: np.ndarray) -> Image.Image:
        img = Image.new("RGB", (cell * 2, cell))
        for i, (bg, fg) in enumerate(((LIGHT_PANEL, LIGHT_TEXT), (DARK_PANEL, DARK_TEXT))):
            img.paste(Image.new("RGB", (cell, cell), bg), (i * cell, 0))
            bars = Image.new("RGB", (size, size), fg)
            spot = (i * cell + (cell - size) // 2, (cell - size) // 2)
            img.paste(bars, spot, Image.fromarray(alpha, "L"))
        return img

    images = [panel(a) for a in frames]
    OUT.mkdir(parents=True, exist_ok=True)
    images[0].save(
        OUT / "tray-animation.gif",
        save_all=True,
        append_images=images[1:],
        duration=round(1000 / fps),
        loop=0,
    )
    print("wrote", OUT / "tray-animation.gif", f"({len(images)} frames)")


def menu_label(text: str) -> str:
    """dbusmenu label ("__" is a literal underscore) -> QAction text."""
    return text.replace("&", "&&").replace("__", "_")


def build_menu(node, parent: QMenu | None = None) -> QMenu:
    """A QMenu from a dbusmenu layout node (id, properties, children)."""
    menu = QMenu(parent)
    group = None
    for child in node[2]:
        _id, props, kids = child
        props = {str(k): v for k, v in props.items()}
        if props.get("visible", True) is False:
            continue
        if props.get("type") == "separator":
            menu.addSeparator()
            group = None
            continue
        label = menu_label(str(props.get("label", "")))
        if kids:
            sub = build_menu(child, menu)
            action = sub.menuAction()
            action.setText(label)
            menu.addMenu(sub)
        else:
            action = menu.addAction(label)
        if "icon-data" in props:
            pixmap = QPixmap()
            pixmap.loadFromData(bytes(props["icon-data"]))
            action.setIcon(QIcon(pixmap))
        elif props.get("icon-name"):
            action.setIcon(QIcon.fromTheme(str(props["icon-name"])))
        toggle = str(props.get("toggle-type", ""))
        if toggle:
            action.setCheckable(True)
            action.setChecked(int(props.get("toggle-state", 0)) == 1)
            if toggle == "radio":
                group = group or QActionGroup(menu)
                group.addAction(action)
        else:
            group = None
        action.setEnabled(bool(props.get("enabled", True)))
    return menu


def find(menu: QMenu, text: str) -> QMenu:
    for action in menu.actions():
        if action.menu() and action.text().replace("&&", "&") == text:
            return action.menu()
    raise SystemExit(f"no {text!r} submenu")


def grab(menu: QMenu) -> QPixmap:
    menu.adjustSize()
    return menu.grab()


def menu_shot(layout) -> None:
    main = build_menu(layout)
    archive = find(main, "Archive")
    day = find(archive, SHOW["program_name"])
    main_pix, archive_pix, day_pix = grab(main), grab(archive), grab(day)

    # Lay the menus out as they cascade: main -> Archive -> a show's airings.
    archive_y = main.actionGeometry(archive.menuAction()).top()
    day_y = archive_y + archive.actionGeometry(day.menuAction()).top()
    pad, overlap = 16, 6
    width = main_pix.width() + archive_pix.width() + day_pix.width() - 2 * overlap + 2 * pad
    height = max(main_pix.height(), archive_y + archive_pix.height(), day_y + day_pix.height()) + 2 * pad
    canvas = QPixmap(width, height)
    canvas.fill(QColor(LIGHT_PANEL))
    p = QPainter(canvas)
    p.drawPixmap(pad, pad, main_pix)
    p.drawPixmap(pad + main_pix.width() - overlap, pad + archive_y, archive_pix)
    p.drawPixmap(pad + main_pix.width() + archive_pix.width() - 2 * overlap, pad + day_y, day_pix)
    p.end()
    save(canvas, "tray-menu.png")


def run_in_tray(server: str, home: Path, work: Path):
    """Start the app playing live; return it and its tray item's D-Bus name."""
    env = app_env(server, home, work / "cache", offscreen=True)
    app = subprocess.Popen([APP, "--play"], env=env)
    return app, tray_item(dbus.SessionBus(), app.pid)


def stop(app: subprocess.Popen) -> None:
    app.terminate()
    app.wait(timeout=10)


def tray_shots(server: str, work: Path) -> None:
    bus = dbus.SessionBus()

    music_on.set()
    app, item = run_in_tray(server, settings(work, muted=True), work)
    try:
        props = dbus.Interface(bus.get_object(item, "/StatusNotifierItem"), "org.freedesktop.DBus.Properties")
        time.sleep(6)  # connect, then let the bars' automatic gain settle
        tray_gif(record_icon(props, seconds=4))
    finally:
        stop(app)
        music_on.clear()

    app, item = run_in_tray(server, settings(work, volume=75), work)
    try:
        time.sleep(3)  # playing, with the song and its artwork loaded
        menu = dbus.Interface(bus.get_object(item, "/MenuBar"), "com.canonical.dbusmenu")
        _revision, layout = menu.GetLayout(0, -1, dbus.Array([], signature="s"))
        menu_shot(layout)
    finally:
        stop(app)


def main() -> None:
    subprocess.run(["cargo", "build", "--release", "--quiet"], cwd=ROOT, check=True)
    server = start_server()
    with tempfile.TemporaryDirectory(prefix="kexp-shots-") as tmp:
        work = Path(tmp)
        window_shots(server, work)
        tray_shots(server, work)
    shutil.rmtree(ROOT / "scripts" / "__pycache__", ignore_errors=True)


if __name__ == "__main__":
    main()
