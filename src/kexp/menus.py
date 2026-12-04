"""Menu and label helpers shared by the tray and the Now Playing window."""

from collections.abc import Callable
from datetime import date, datetime, timedelta

from PySide6.QtCore import QDate, QLocale, QTime
from PySide6.QtWidgets import QMenu

from kexp.player import Player
from kexp.tracks import Show, group_by_program

MENU_TEXT_MAX = 60


def menu_text(text: str) -> str:
    """Shorten and escape '&', which Qt menus treat as a shortcut marker."""
    if len(text) > MENU_TEXT_MAX:
        text = text[: MENU_TEXT_MAX - 1].rstrip() + "…"
    return text.replace("&", "&&")


def _qdate(d: date) -> QDate:
    return QDate(d.year, d.month, d.day)


def time_text(dt: datetime) -> str:
    """Local clock time in the user's locale format (e.g. 7:03 AM or 07:03)."""
    local = dt.astimezone()
    return QLocale().toString(QTime(local.hour, local.minute), QLocale.FormatType.ShortFormat)


def day_text(d: date, today: date | None = None) -> str:
    today = today or date.today()
    if d == today:
        return "Today"
    if d == today - timedelta(days=1):
        return "Yesterday"
    return QLocale().toString(_qdate(d), "dddd d MMMM")


def airtime_text(dt: datetime) -> str:
    """e.g. 'Thu 3 Dec, 8:12 AM' in local time."""
    local = dt.astimezone()
    return f"{QLocale().toString(_qdate(local.date()), 'ddd d MMM')}, {time_text(local)}"


def source_text(player: Player) -> str:
    """One line saying what is playing: live, or which archived show and when."""
    show = player.archive_show
    if show is None:
        return "Live"
    when = player.airtime()
    return f"Archive: {show.name}" + (f", {airtime_text(when)}" if when else "")


def populate_archive_menu(
    menu: QMenu, shows: list[Show], on_select: Callable[[Show], None]
) -> None:
    """Shows (A-Z) as submenus, each listing its airings, newest first."""
    menu.clear()
    if not shows:
        menu.addAction("Loading shows…").setEnabled(False)
        return
    today = date.today()
    for name, airings in group_by_program(shows):
        submenu = menu.addMenu(menu_text(name))
        for show in airings:
            local = show.start.astimezone()
            when = f"{day_text(local.date(), today)}, {time_text(local)}"
            hosts = " & ".join(show.hosts)
            action = submenu.addAction(menu_text(f"{when}  ·  {hosts}" if hosts else when))
            action.triggered.connect(lambda _=False, s=show: on_select(s))
