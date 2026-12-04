"""'Connect Spotify' dialog: one-time setup of the user's Spotify app."""

import re

from PySide6.QtCore import Qt
from PySide6.QtGui import QGuiApplication, QPalette
from PySide6.QtWidgets import (
    QDialog,
    QDialogButtonBox,
    QHBoxLayout,
    QLabel,
    QLineEdit,
    QPushButton,
    QVBoxLayout,
)

from kexp.icons import app_icon, themed
from kexp.spotify import PLAYLIST_NAME, REDIRECT_TO_REGISTER, Spotify

_CLIENT_ID = re.compile(r"^[0-9a-fA-F]{32}$")

_STEPS = f"""
<p>Spotify only lets apps like this one connect through a Spotify app that
<b>you</b> register (free, about two minutes):</p>
<ol>
<li>Open the <a href="https://developer.spotify.com/dashboard">Spotify
Developer Dashboard</a> and choose <b>Create app</b>. Any name works,
for example “KEXP tray”.</li>
<li>Under <b>Redirect URIs</b>, add the address below, and tick
<b>Web API</b>.</li>
<li>Save, then copy the app's <b>Client ID</b> into the box below.</li>
</ol>
<p>Spotify requires the app's owner to have <b>Premium</b>. To let other
accounts connect, add them under <b>User Management</b> (up to five).</p>
<p>Songs you save go into a private playlist called
<b>{PLAYLIST_NAME}</b>, created the first time you save one.</p>
"""


class SpotifyDialog(QDialog):
    def __init__(self, spotify: Spotify) -> None:
        super().__init__()
        self.spotify = spotify
        self.setWindowTitle("Connect Spotify")
        self.setWindowIcon(app_icon())
        self.setMinimumWidth(520)

        steps = QLabel(_STEPS)
        steps.setWordWrap(True)
        steps.setTextFormat(Qt.TextFormat.RichText)
        steps.setOpenExternalLinks(True)

        redirect = QLineEdit(REDIRECT_TO_REGISTER)
        redirect.setReadOnly(True)
        copy = QPushButton(themed("edit-copy"), "Copy")
        copy.clicked.connect(lambda: QGuiApplication.clipboard().setText(REDIRECT_TO_REGISTER))
        redirect_row = QHBoxLayout()
        redirect_row.addWidget(redirect, 1)
        redirect_row.addWidget(copy)

        self.client_id = QLineEdit(spotify.client_id)
        self.client_id.setPlaceholderText("Client ID (32 characters)")
        self.client_id.textChanged.connect(self._validate)

        self.status = QLabel()
        self.status.setWordWrap(True)
        self.status.setForegroundRole(QPalette.ColorRole.PlaceholderText)

        self.buttons = QDialogButtonBox(QDialogButtonBox.StandardButton.Cancel)
        self.connect_button = self.buttons.addButton(
            "Connect in browser", QDialogButtonBox.ButtonRole.AcceptRole
        )
        self.connect_button.setIcon(themed("internet-web-browser"))
        self.buttons.accepted.connect(self._connect)
        self.buttons.rejected.connect(self.reject)

        layout = QVBoxLayout(self)
        layout.addWidget(steps)
        layout.addWidget(QLabel("Redirect URI to add:"))
        layout.addLayout(redirect_row)
        layout.addWidget(QLabel("Client ID:"))
        layout.addWidget(self.client_id)
        layout.addWidget(self.status)
        layout.addWidget(self.buttons)

        spotify.login_finished.connect(self._on_login)
        self._validate()

    def _validate(self) -> None:
        self.connect_button.setEnabled(bool(_CLIENT_ID.match(self.client_id.text().strip())))

    def _connect(self) -> None:
        self.status.setText("Waiting for you to approve access in the browser…")
        self.connect_button.setEnabled(False)
        self.spotify.sign_in(self.client_id.text())

    def _on_login(self, ok: bool, message: str) -> None:
        if not self.isVisible():
            return
        if ok:
            self.accept()
        else:
            self.status.setText(message)
            self._validate()
