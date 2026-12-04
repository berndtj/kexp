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
    QWidget,
)

from kexp.icons import app_icon, themed
from kexp.spotify import PLAYLIST_NAME, REDIRECT_TO_REGISTER, Spotify

_CREDENTIAL = re.compile(r"^[0-9a-fA-F]{32}$")

_STEPS = f"""
<p>Spotify only lets apps like this one connect through a Spotify app that
<b>you</b> register (free, about two minutes):</p>
<ol>
<li>Open the <a href="https://developer.spotify.com/dashboard">Spotify
Developer Dashboard</a> and choose <b>Create app</b>. Any name works,
for example “KEXP tray”.</li>
<li>Under <b>Redirect URIs</b>, add the address below, and tick
<b>Web API</b>.</li>
<li>Save, open the app's <b>Settings</b>, and copy its <b>Client ID</b> and
<b>Client secret</b> (under <i>View client secret</i>) into the boxes below.</li>
</ol>
<p>Spotify requires the app's owner to have <b>Premium</b>. To let other
accounts connect, add them under <b>User Management</b> (up to five).</p>
<p>KEXP asks only for permission to create playlists and add songs to them,
to read your playlists so a song is never added twice, and to read your
account's country so it finds versions of songs available to you. Songs you save go
into a private playlist called <b>{PLAYLIST_NAME}</b>, created the first time
you save one.</p>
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
        self.client_secret = QLineEdit(spotify.client_secret)
        self.client_secret.setPlaceholderText("Client Secret (32 characters)")
        self.client_secret.setEchoMode(QLineEdit.EchoMode.Password)
        self.client_secret.textChanged.connect(self._validate)
        reveal = self.client_secret.addAction(
            themed("view-visible"), QLineEdit.ActionPosition.TrailingPosition
        )
        reveal.setCheckable(True)
        reveal.setToolTip("Show the secret")
        reveal.toggled.connect(
            lambda shown: self.client_secret.setEchoMode(
                QLineEdit.EchoMode.Normal if shown else QLineEdit.EchoMode.Password
            )
        )

        self.status = QLabel()
        self.status.setWordWrap(True)
        self.status.setTextFormat(Qt.TextFormat.PlainText)
        self.status.setTextInteractionFlags(Qt.TextInteractionFlag.TextSelectableByMouse)
        self.status.setForegroundRole(QPalette.ColorRole.PlaceholderText)
        if spotify.needs_reconnect:
            self.status.setText(
                "Your Spotify sign-in is missing a permission KEXP needs (KEXP now also "
                "reads your account's country, to find songs available to you). "
                "Please connect again."
            )

        # Fallback when the browser can't reach KEXP after approving access
        # (sandboxed browser, HTTPS-only mode): paste the address instead.
        self.paste_box = QWidget()
        paste_help = QLabel(
            "Browser says it <b>can't connect</b> after you approve? Copy the whole "
            "address from its address bar (it starts with <i>http://127.0.0.1</i>) "
            "and paste it here:"
        )
        paste_help.setWordWrap(True)
        self.pasted = QLineEdit()
        self.pasted.setPlaceholderText("http://127.0.0.1:…/callback?code=…")
        self.pasted.textChanged.connect(self._validate_paste)
        self.pasted.returnPressed.connect(self._finish_from_paste)
        self.finish_button = QPushButton(themed("dialog-ok-apply"), "Finish")
        self.finish_button.clicked.connect(self._finish_from_paste)
        paste_row = QHBoxLayout()
        paste_row.addWidget(self.pasted, 1)
        paste_row.addWidget(self.finish_button)
        paste_layout = QVBoxLayout(self.paste_box)
        paste_layout.setContentsMargins(0, 0, 0, 0)
        paste_layout.addWidget(paste_help)
        paste_layout.addLayout(paste_row)
        self.paste_box.setVisible(spotify.signing_in)
        self._validate_paste()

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
        layout.addWidget(QLabel("Client Secret:"))
        layout.addWidget(self.client_secret)
        layout.addWidget(self.status)
        layout.addWidget(self.paste_box)
        layout.addWidget(self.buttons)

        spotify.login_finished.connect(self._on_login)
        self._validate()

    def _validate(self) -> None:
        valid = all(
            _CREDENTIAL.match(field.text().strip())
            for field in (self.client_id, self.client_secret)
        )
        self.connect_button.setEnabled(valid)

    def _connect(self) -> None:
        self._show_status("Waiting for you to approve access in the browser…")
        self.connect_button.setEnabled(False)
        self.pasted.clear()
        self.spotify.sign_in(self.client_id.text(), self.client_secret.text())
        self.paste_box.setVisible(self.spotify.signing_in)

    def _validate_paste(self) -> None:
        self.finish_button.setEnabled("code=" in self.pasted.text())

    def _finish_from_paste(self) -> None:
        if not self.finish_button.isEnabled():
            return
        ok, message = self.spotify.complete_sign_in(self.pasted.text())
        self._show_status("Finishing sign-in…" if ok else message, error=not ok)

    def _show_status(self, text: str, error: bool = False) -> None:
        """Progress in the secondary colour; errors in full text colour, selectable
        so the details can be copied."""
        role = QPalette.ColorRole.WindowText if error else QPalette.ColorRole.PlaceholderText
        self.status.setForegroundRole(role)
        self.status.setText(text)
        self.adjustSize()

    def _on_login(self, ok: bool, message: str) -> None:
        if not self.isVisible():
            return
        if ok:
            self.paste_box.hide()
            self.accept()
        else:
            self._show_status(message, error=True)
            self.paste_box.setVisible(self.spotify.signing_in)
            self._validate()
