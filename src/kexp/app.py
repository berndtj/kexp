"""Qt application setup: wires the player, playlist poller, tray and window."""

import logging
import signal

from PySide6.QtCore import QTimer
from PySide6.QtWidgets import QApplication, QMessageBox, QSystemTrayIcon

from kexp import APP_ID, APP_NAME, __version__
from kexp.api import ApiClient
from kexp.archive import Archive
from kexp.config import Config
from kexp.icons import app_icon
from kexp.mpris import Mpris
from kexp.nowplaying import NowPlaying
from kexp.player import Player
from kexp.showplaylist import ShowPlaylist
from kexp.spotify import Spotify
from kexp.tray import TrayIcon
from kexp.visualizer import Visualizer
from kexp.window import NowPlayingWindow

log = logging.getLogger(__name__)


def run(argv: list[str], play: bool = False, show_window: bool = False) -> int:
    app = QApplication(argv)
    app.setApplicationName(APP_NAME)
    app.setApplicationVersion(__version__)
    app.setDesktopFileName(APP_ID)  # matches data/kexp.desktop (Wayland icon, notifications)
    app.setWindowIcon(app_icon())
    # A tray app has no main window; closing windows must not exit the app.
    app.setQuitOnLastWindowClosed(False)

    if not QSystemTrayIcon.isSystemTrayAvailable():
        QMessageBox.critical(None, APP_NAME, "No system tray was detected on this desktop.")
        return 1

    config = Config.load()
    api = ApiClient()
    archive = Archive(api)
    player = Player(
        config.quality,
        config.volume,
        config.muted,
        resolver=archive.resolve,
        sound=config.sound,
        leveling=config.leveling,
        output=config.output,
    )
    nowplaying = NowPlaying(api, clock=player.airtime)
    player.source_changed.connect(nowplaying.reset)
    # After a seek, ask for the song once the new position has settled.
    player.position_jumped.connect(lambda: QTimer.singleShot(500, nowplaying.jump))
    showplaylist = ShowPlaylist(api, archive, player)
    spotify = Spotify()
    visualizer = Visualizer(player, enabled=config.animate_icon)
    tray = TrayIcon(config, player, nowplaying, visualizer, archive, spotify)
    window = NowPlayingWindow(
        player,
        nowplaying,
        archive,
        spotify,
        showplaylist,
        on_favorite=tray.save_current,
        on_save_track=tray.save_track,
    )
    tray.open_window.connect(window.present)
    mpris = Mpris(player, nowplaying, showplaylist, on_raise=window.present, on_quit=app.quit)

    player.volume_changed.connect(lambda v: config.update(volume=v))
    player.muted_changed.connect(lambda m: config.update(muted=m))
    player.quality_changed.connect(lambda q: config.update(quality=q))
    player.sound_changed.connect(lambda s: config.update(sound=s))
    player.leveling_changed.connect(lambda on: config.update(leveling=on))
    player.output_changed.connect(lambda o: config.update(output=o))

    def update_polling(*_args) -> None:
        nowplaying.set_active(player.is_playing or window.isVisible())

    player.status_changed.connect(update_polling)
    window.visibility_changed.connect(update_polling)

    tray.show()
    log.info("%s %s started (platform theme: %s)", APP_NAME, __version__, app.style().name())

    if play or config.autoplay:
        player.play()
    if show_window:
        window.present()

    # Let Ctrl+C / SIGTERM quit cleanly: Python only handles signals while the
    # interpreter runs, so wake it periodically.
    for sig in (signal.SIGINT, signal.SIGTERM):
        signal.signal(sig, lambda *_: app.quit())
    timer = QTimer()
    timer.timeout.connect(lambda: None)
    timer.start(250)

    app.aboutToQuit.connect(player.stop)
    app.aboutToQuit.connect(mpris.close)
    code = app.exec()
    config.save()
    return code
