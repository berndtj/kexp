"""MPRIS2 on the session bus: media keys, Plasma's media controller widget,
the lock screen and KDE Connect all see and control KEXP.

Live: play/pause/stop and the current song. Archive: also previous/next
song, seeking and the position within the show (MPRIS "track" = the show,
so the position bar in Plasma spans the show).

Uses Gio's D-Bus API (PyGObject) because MPRIS needs typed variants that
QtDBus cannot send from Python. Gio runs on the GLib main loop, which Qt's
event dispatcher also drives on Linux.
"""

import logging
from collections.abc import Callable
from datetime import timedelta

from gi.repository import Gio, GLib
from PySide6.QtCore import QObject, QTimer

from kexp import APP_ID, APP_NAME
from kexp.nowplaying import NowPlaying
from kexp.player import Player
from kexp.showplaylist import ShowPlaylist

log = logging.getLogger(__name__)

BUS_NAME = f"org.mpris.MediaPlayer2.{APP_ID}"
OBJECT_PATH = "/org/mpris/MediaPlayer2"
ROOT_IFACE = "org.mpris.MediaPlayer2"
PLAYER_IFACE = "org.mpris.MediaPlayer2.Player"
NO_TRACK = "/org/mpris/MediaPlayer2/TrackList/NoTrack"

INTROSPECTION = """
<node>
  <interface name="org.mpris.MediaPlayer2">
    <method name="Raise"/>
    <method name="Quit"/>
    <property name="CanQuit" type="b" access="read"/>
    <property name="CanRaise" type="b" access="read"/>
    <property name="HasTrackList" type="b" access="read"/>
    <property name="Identity" type="s" access="read"/>
    <property name="DesktopEntry" type="s" access="read"/>
    <property name="SupportedUriSchemes" type="as" access="read"/>
    <property name="SupportedMimeTypes" type="as" access="read"/>
  </interface>
  <interface name="org.mpris.MediaPlayer2.Player">
    <method name="Next"/>
    <method name="Previous"/>
    <method name="Pause"/>
    <method name="PlayPause"/>
    <method name="Stop"/>
    <method name="Play"/>
    <method name="Seek"><arg direction="in" name="Offset" type="x"/></method>
    <method name="SetPosition">
      <arg direction="in" name="TrackId" type="o"/>
      <arg direction="in" name="Position" type="x"/>
    </method>
    <method name="OpenUri"><arg direction="in" name="Uri" type="s"/></method>
    <signal name="Seeked"><arg name="Position" type="x"/></signal>
    <property name="PlaybackStatus" type="s" access="read"/>
    <property name="Rate" type="d" access="readwrite"/>
    <property name="Metadata" type="a{sv}" access="read"/>
    <property name="Volume" type="d" access="readwrite"/>
    <property name="Position" type="x" access="read"/>
    <property name="MinimumRate" type="d" access="read"/>
    <property name="MaximumRate" type="d" access="read"/>
    <property name="CanGoNext" type="b" access="read"/>
    <property name="CanGoPrevious" type="b" access="read"/>
    <property name="CanPlay" type="b" access="read"/>
    <property name="CanPause" type="b" access="read"/>
    <property name="CanSeek" type="b" access="read"/>
    <property name="CanControl" type="b" access="read"/>
  </interface>
</node>
"""


def _us(seconds: float) -> int:
    return int(seconds * 1_000_000)


class Mpris(QObject):
    def __init__(
        self,
        player: Player,
        nowplaying: NowPlaying,
        showplaylist: ShowPlaylist,
        on_raise: Callable[[], None],
        on_quit: Callable[[], None],
        parent: QObject | None = None,
    ) -> None:
        super().__init__(parent)
        self._player = player
        self._nowplaying = nowplaying
        self._showplaylist = showplaylist
        self._on_raise = on_raise
        self._on_quit = on_quit
        self._connection: Gio.DBusConnection | None = None
        self._registrations: list[int] = []
        self._last: dict[str, GLib.Variant] = {}

        node = Gio.DBusNodeInfo.new_for_xml(INTROSPECTION)
        self._interfaces = {i.name: i for i in node.interfaces}
        self._owner = Gio.bus_own_name(
            Gio.BusType.SESSION,
            BUS_NAME,
            Gio.BusNameOwnerFlags.NONE,
            self._on_bus_acquired,
            None,
            lambda *_: log.warning("could not register %s (media keys)", BUS_NAME),
        )

        for signal in (
            player.status_changed,
            player.volume_changed,
            player.source_changed,
            nowplaying.changed,
            showplaylist.changed,
        ):
            signal.connect(self._publish)
        player.position_jumped.connect(self._on_jumped)

    def close(self) -> None:
        if self._connection is not None:
            for registration in self._registrations:
                self._connection.unregister_object(registration)
        Gio.bus_unown_name(self._owner)

    # --- D-Bus plumbing -----------------------------------------------------

    def _on_bus_acquired(self, connection: Gio.DBusConnection, _name: str) -> None:
        self._connection = connection
        for name in (ROOT_IFACE, PLAYER_IFACE):
            self._registrations.append(
                connection.register_object(
                    OBJECT_PATH, self._interfaces[name], self._on_call, self._on_get, self._on_set
                )
            )
        self._last = self._player_props()

    def _on_call(self, _conn, _sender, _path, _iface, method, params, invocation) -> None:
        args = params.unpack()
        # Run on the Qt side of the loop, after replying, so a slow action
        # never blocks the caller.
        invocation.return_value(None)
        handler = getattr(self, f"_do_{method}", None)
        if handler is not None:
            QTimer.singleShot(0, lambda: handler(*args))

    def _on_get(self, _conn, _sender, _path, iface, prop) -> GLib.Variant | None:
        props = self._root_props() if iface == ROOT_IFACE else self._player_props()
        if prop == "Position":
            return GLib.Variant("x", self._position_us())
        return props.get(prop)

    def _on_set(self, _conn, _sender, _path, _iface, prop, value) -> bool:
        if prop == "Volume":
            volume = max(0.0, min(1.0, value.get_double()))
            QTimer.singleShot(0, lambda: self._player.set_volume(round(volume * 100)))
        return True

    # --- properties ---------------------------------------------------------

    def _root_props(self) -> dict[str, GLib.Variant]:
        return {
            "CanQuit": GLib.Variant("b", True),
            "CanRaise": GLib.Variant("b", True),
            "HasTrackList": GLib.Variant("b", False),
            "Identity": GLib.Variant("s", APP_NAME),
            "DesktopEntry": GLib.Variant("s", APP_ID),
            "SupportedUriSchemes": GLib.Variant("as", []),
            "SupportedMimeTypes": GLib.Variant("as", []),
        }

    def _player_props(self) -> dict[str, GLib.Variant]:
        p, sp = self._player, self._showplaylist
        archive = sp.active and not p.is_live
        # Connecting/buffering counts as playing, so controllers show "on".
        if p.is_playing:
            status = "Playing"
        else:
            status = "Stopped" if p.is_live else "Paused"  # the archive resumes
        return {
            "PlaybackStatus": GLib.Variant("s", status),
            "Rate": GLib.Variant("d", 1.0),
            "MinimumRate": GLib.Variant("d", 1.0),
            "MaximumRate": GLib.Variant("d", 1.0),
            "Metadata": GLib.Variant("a{sv}", self._metadata()),
            "Volume": GLib.Variant("d", p.volume / 100),
            "CanGoNext": GLib.Variant("b", archive),
            "CanGoPrevious": GLib.Variant("b", archive),
            "CanPlay": GLib.Variant("b", True),
            "CanPause": GLib.Variant("b", True),
            "CanSeek": GLib.Variant("b", archive),
            "CanControl": GLib.Variant("b", True),
        }

    def _metadata(self) -> dict[str, GLib.Variant]:
        track, show = self._nowplaying.track, self._nowplaying.show
        sp = self._showplaylist
        # The "track" is the show while in the archive (so seeking spans it),
        # or the current play while live.
        if not self._player.is_live and sp.active:
            track_id = f"/kexp/show/{sp.show.show_id}"
        elif track is not None:
            track_id = f"/kexp/play/{track.play_id}"
        else:
            track_id = NO_TRACK
        meta = {"mpris:trackid": GLib.Variant("o", track_id)}
        if track is not None:
            meta["xesam:title"] = GLib.Variant("s", track.title)
            if track.artist:
                meta["xesam:artist"] = GLib.Variant("as", [track.artist])
            album = track.album or (show.label if show else "")
            if album:
                meta["xesam:album"] = GLib.Variant("s", album)
        else:
            meta["xesam:title"] = GLib.Variant("s", "KEXP 90.3 FM")
        if self._nowplaying.artwork_path is not None:
            meta["mpris:artUrl"] = GLib.Variant("s", self._nowplaying.artwork_path.as_uri())
        if not self._player.is_live and sp.active:
            meta["mpris:length"] = GLib.Variant("x", _us((sp.end - sp.start).total_seconds()))
        return meta

    def _position_us(self) -> int:
        sp, when = self._showplaylist, self._player.airtime()
        if when is None or not sp.active:
            return 0
        return max(0, _us((when - sp.start).total_seconds()))

    def _publish(self, *_args) -> None:
        if self._connection is None:
            return
        props = self._player_props()
        changed = {k: v for k, v in props.items() if self._last.get(k) != v}
        self._last = props
        if not changed:
            return
        self._connection.emit_signal(
            None,
            OBJECT_PATH,
            "org.freedesktop.DBus.Properties",
            "PropertiesChanged",
            GLib.Variant("(sa{sv}as)", (PLAYER_IFACE, changed, [])),
        )

    def _on_jumped(self) -> None:
        self._publish()
        if self._connection is not None:
            self._connection.emit_signal(
                None,
                OBJECT_PATH,
                PLAYER_IFACE,
                "Seeked",
                GLib.Variant("(x)", (self._position_us(),)),
            )

    # --- methods ------------------------------------------------------------

    def _do_Raise(self) -> None:
        self._on_raise()

    def _do_Quit(self) -> None:
        self._on_quit()

    def _do_Play(self) -> None:
        if not self._player.is_playing:
            self._player.play()

    def _do_Pause(self) -> None:
        self._player.stop()  # live has no pause: it resumes at the broadcast

    def _do_Stop(self) -> None:
        self._player.stop()

    def _do_PlayPause(self) -> None:
        self._player.toggle()

    def _do_Next(self) -> None:
        self._showplaylist.next_song()

    def _do_Previous(self) -> None:
        self._showplaylist.previous_song()

    def _do_Seek(self, offset_us: int) -> None:
        when = self._player.airtime()
        if when is not None and self._showplaylist.active:
            self._player.seek_to(when + timedelta(microseconds=offset_us))

    def _do_SetPosition(self, track_id: str, position_us: int) -> None:
        sp = self._showplaylist
        if sp.active and track_id == f"/kexp/show/{sp.show.show_id}":
            self._player.seek_to(sp.start + timedelta(microseconds=position_us))

    def _do_OpenUri(self, _uri: str) -> None:
        pass
