"""Desktop notifications through the freedesktop notification service.

Uses `notify-send` (libnotify) because it can pass artwork, replace the
previous notification and link to our .desktop file, which Plasma uses for the
app name, icon and per-app notification settings. Falls back to
QSystemTrayIcon.showMessage when notify-send is missing.

Replacing only happens while the previous popup is still on screen. Plasma
keeps a replaced notification's "expired" state, so replacing one that has
already timed out into the history updates it silently, with no popup.
"""

import html
import logging
import shutil
import time
from collections.abc import Callable
from pathlib import Path

from PySide6.QtCore import QObject, QProcess, Slot
from PySide6.QtDBus import QDBusConnection, QDBusMessage
from PySide6.QtGui import QIcon
from PySide6.QtWidgets import QSystemTrayIcon

from kexp import APP_ID, APP_NAME, ICON_NAME

log = logging.getLogger(__name__)


class Notifier(QObject):
    def __init__(self, tray: QSystemTrayIcon) -> None:
        super().__init__(tray)
        self._tray = tray
        self._exe = shutil.which("notify-send")
        # tag -> (notification id, time it stops showing) while on screen
        self._showing: dict[str, tuple[int, float]] = {}
        # tag -> notify-send process still waiting for a button press
        self._waiting: dict[str, QProcess] = {}
        if not self._exe:
            log.info("notify-send not found; using basic tray notifications")
        # Learn when a popup goes away (timed out, dismissed). The slot takes
        # the whole message: PySide cannot declare the signal's uint arguments.
        QDBusConnection.sessionBus().connect(
            "org.freedesktop.Notifications",
            "/org/freedesktop/Notifications",
            "org.freedesktop.Notifications",
            "NotificationClosed",
            self,
            "1_on_closed(QDBusMessage)",  # "1" is Qt's SLOT() prefix
        )

    def notify(
        self,
        title: str,
        lines: list[str] | None = None,
        image: Path | None = None,
        tag: str = "status",
        timeout_ms: int = 6000,
        actions: dict[str, str] | None = None,
        on_action: Callable[[str], None] | None = None,
    ) -> None:
        """`title` is plain text; each of `lines` is plain text, shown in order.
        A notification with the same `tag` replaces the previous one.
        `actions` maps an action name to a button label; pressing a button
        calls `on_action(name)`."""
        lines = [line for line in (lines or []) if line]
        if not self._exe:
            icon = QIcon(str(image)) if image else self._tray.icon()
            self._tray.showMessage(title, "\n".join(lines), icon, timeout_ms)
            return

        args = [
            f"--app-name={APP_NAME}",
            f"--app-icon={ICON_NAME}",
            f"--hint=string:desktop-entry:{APP_ID}",
            f"--expire-time={timeout_ms}",
            "--print-id",
        ]
        if image:
            args.append(f"--icon={image}")
        for name, label in (actions or {}).items():
            args.append(f"--action={name}={label}")  # makes notify-send wait
        replace_id = self._showing_id(tag)
        if replace_id is not None:
            args.append(f"--replace-id={replace_id}")
        # The body supports simple markup, so escape API text ("Simon & Garfunkel").
        body = "\n".join(html.escape(line, quote=False) for line in lines)
        args += ["--", title, body]

        # The old popup is being replaced, so its button listener is obsolete.
        previous = self._waiting.pop(tag, None)
        if previous is not None:
            previous.kill()

        proc = QProcess(self)
        until = time.monotonic() + timeout_ms / 1000
        state = {"buffer": b"", "id": None}
        valid_actions = set(actions or {})

        def on_output() -> None:
            # First line: the notification id. Later: the pressed button's name.
            state["buffer"] += bytes(proc.readAllStandardOutput().data())
            *lines, state["buffer"] = state["buffer"].split(b"\n")
            for raw in lines:
                line = raw.decode(errors="replace").strip()
                if state["id"] is None and line.isdigit():
                    state["id"] = int(line)
                    self._showing[tag] = (state["id"], until)
                elif line in valid_actions and on_action is not None:
                    on_action(line)

        proc.readyReadStandardOutput.connect(on_output)
        proc.finished.connect(lambda *_: self._on_finished(proc, tag))
        if actions:
            self._waiting[tag] = proc
        proc.start(self._exe, args)

    def _showing_id(self, tag: str) -> int | None:
        """The id of this tag's notification if its popup is still visible."""
        entry = self._showing.get(tag)
        if entry is None:
            return None
        if time.monotonic() >= entry[1] - 0.5:  # timed out (backup for the signal)
            del self._showing[tag]
            return None
        return entry[0]

    @Slot(QDBusMessage)
    def _on_closed(self, message: QDBusMessage) -> None:
        args = message.arguments()
        if not args:
            return
        closed_id = int(args[0])
        for tag, (nid, _until) in list(self._showing.items()):
            if nid == closed_id:
                del self._showing[tag]

    def _on_finished(self, proc: QProcess, tag: str) -> None:
        if self._waiting.get(tag) is proc:
            del self._waiting[tag]
        if proc.exitStatus() == QProcess.ExitStatus.NormalExit and proc.exitCode() != 0:
            err = bytes(proc.readAllStandardError().data()).decode().strip()
            log.warning("notify-send failed: %s", err)
        proc.deleteLater()
