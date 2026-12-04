"""Spotify: save songs to a "KEXP Favorites" playlist.

Sign-in uses the Authorization Code flow with PKCE, so no client secret is
needed. Each user registers their own Spotify app (Spotify's development
mode requires it) and pastes its Client ID into the app. The browser returns
to a one-shot listener on http://127.0.0.1:<random port>/callback.

Tokens are kept in ~/.config/kexp/spotify.json, readable only by the user.
"""

import base64
import hashlib
import json
import logging
import os
import secrets
import time
from collections.abc import Callable
from dataclasses import dataclass
from pathlib import Path
from urllib.parse import parse_qs, urlencode, urlparse

from PySide6.QtCore import QByteArray, QObject, QTimer, QUrl, Signal
from PySide6.QtGui import QDesktopServices
from PySide6.QtNetwork import (
    QHostAddress,
    QNetworkAccessManager,
    QNetworkReply,
    QNetworkRequest,
    QTcpServer,
    QTcpSocket,
)

from kexp.config import config_dir
from kexp.spotify_match import best_match, search_queries, track_key
from kexp.tracks import Track

log = logging.getLogger(__name__)

AUTHORIZE_URL = "https://accounts.spotify.com/authorize"
TOKEN_URL = "https://accounts.spotify.com/api/token"
API = "https://api.spotify.com/v1"
SCOPES = "playlist-read-private playlist-modify-private playlist-modify-public"
REDIRECT_TO_REGISTER = "http://127.0.0.1/callback"  # Spotify adds the port at sign-in
PLAYLIST_NAME = "KEXP Favorites"
PLAYLIST_DESCRIPTION = "Songs saved while listening to KEXP 90.3 FM."
LOGIN_TIMEOUT_MS = 5 * 60_000
SEARCH_LIMIT = 10  # Spotify's maximum


@dataclass(frozen=True)
class SaveResult:
    ok: bool
    title: str  # notification heading
    detail: str = ""


class _Store:
    """spotify.json: client id, tokens, user, playlist and saved songs."""

    def __init__(self, path: Path) -> None:
        self.path = path
        try:
            self.data = json.loads(path.read_text())
        except (OSError, ValueError):
            self.data = {}
        self.data.setdefault("saved", {})

    def get(self, key: str, default=None):
        return self.data.get(key, default)

    def update(self, **changes) -> None:
        self.data.update(changes)
        self.save()

    def save(self) -> None:
        self.path.parent.mkdir(parents=True, exist_ok=True)
        tmp = self.path.with_suffix(".tmp")
        fd = os.open(tmp, os.O_WRONLY | os.O_CREAT | os.O_TRUNC, 0o600)
        with os.fdopen(fd, "w") as f:
            json.dump(self.data, f, indent=2)
        tmp.replace(self.path)


def _pkce_pair() -> tuple[str, str]:
    verifier = secrets.token_urlsafe(64)[:128]
    digest = hashlib.sha256(verifier.encode()).digest()
    challenge = base64.urlsafe_b64encode(digest).rstrip(b"=").decode()
    return verifier, challenge


_DONE_PAGE = """<!doctype html><meta charset="utf-8"><title>KEXP</title>
<style>body{{font:16px system-ui;margin:4em auto;max-width:32em;color:CanvasText;
background:Canvas}}</style><h1>{heading}</h1><p>{text}</p>"""


class Spotify(QObject):
    """`state_changed` fires on sign-in, sign-out and after each save."""

    state_changed = Signal()
    login_finished = Signal(bool, str)  # ok, message

    def __init__(self, parent: QObject | None = None) -> None:
        super().__init__(parent)
        self._net = QNetworkAccessManager(self)
        self._store = _Store(config_dir() / "spotify.json")
        self._login: dict | None = None
        self._token_waiters: list[Callable[[str | None], None]] = []
        self._playlist_uris: set[str] | None = None  # loaded once per session

    # --- state ------------------------------------------------------------

    @property
    def client_id(self) -> str:
        return self._store.get("client_id", "")

    @property
    def connected(self) -> bool:
        return bool(self._store.get("refresh_token"))

    @property
    def display_name(self) -> str:
        return self._store.get("display_name") or self._store.get("user_id") or ""

    @property
    def playlist_url(self) -> str:
        pid = self._store.get("playlist_id")
        return f"https://open.spotify.com/playlist/{pid}" if pid else ""

    def is_saved(self, track: Track | None) -> bool:
        return bool(track and not track.airbreak and track_key(track) in self._store.get("saved"))

    # --- sign-in ----------------------------------------------------------

    def sign_in(self, client_id: str) -> None:
        """Open the browser at Spotify's consent page."""
        self._cancel_login()
        client_id = client_id.strip()
        server = QTcpServer(self)
        if not server.listen(QHostAddress.SpecialAddress.LocalHost, 0):
            self.login_finished.emit(False, "Could not open a local port for the sign-in.")
            return
        verifier, challenge = _pkce_pair()
        redirect = f"http://127.0.0.1:{server.serverPort()}/callback"
        state = secrets.token_urlsafe(16)
        timer = QTimer(self, singleShot=True)
        timer.timeout.connect(lambda: self._finish_login(False, "Sign-in timed out."))
        timer.start(LOGIN_TIMEOUT_MS)
        self._login = {
            "server": server, "verifier": verifier, "state": state,
            "redirect": redirect, "client_id": client_id, "timer": timer,
        }  # fmt: skip
        server.newConnection.connect(self._on_connection)
        self._store.update(client_id=client_id)
        query = urlencode({
            "client_id": client_id,
            "response_type": "code",
            "redirect_uri": redirect,
            "code_challenge_method": "S256",
            "code_challenge": challenge,
            "scope": SCOPES,
            "state": state,
        })  # fmt: skip
        QDesktopServices.openUrl(QUrl(f"{AUTHORIZE_URL}?{query}"))

    def sign_out(self) -> None:
        for key in ("access_token", "refresh_token", "expires_at", "user_id", "display_name",
                    "playlist_id"):  # fmt: skip
            self._store.data.pop(key, None)
        self._store.update(saved={})
        self._playlist_uris = None
        self.state_changed.emit()

    def _on_connection(self) -> None:
        login = self._login
        if login is None:
            return
        socket: QTcpSocket = login["server"].nextPendingConnection()
        buffer = bytearray()

        def on_ready() -> None:
            buffer.extend(bytes(socket.readAll().data()))
            if b"\r\n\r\n" not in buffer and len(buffer) < 16_384:
                return
            line = buffer.split(b"\r\n", 1)[0].decode("latin-1")
            parts = line.split()
            target = urlparse(parts[1]) if len(parts) >= 2 else urlparse("/")
            if target.path != "/callback":
                socket.write(b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\n\r\n")
                socket.disconnectFromHost()
                return
            params = {k: v[0] for k, v in parse_qs(target.query).items()}
            ok = params.get("state") == login["state"] and "code" in params
            if ok:
                page = _DONE_PAGE.format(heading="Connected to Spotify",
                                         text="You can close this tab and return to KEXP.")  # fmt: skip
            else:
                reason = params.get("error", "the sign-in was not completed")
                page = _DONE_PAGE.format(heading="Spotify sign-in failed",
                                         text=f"Spotify said: {reason}. You can close this tab.")  # fmt: skip
            body = page.encode()
            socket.write(
                b"HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\n"
                + f"Content-Length: {len(body)}\r\nConnection: close\r\n\r\n".encode()
                + body
            )
            socket.disconnectFromHost()
            if ok:
                self._exchange_code(params["code"])
            else:
                self._finish_login(
                    False, f"Spotify sign-in failed: {params.get('error', 'cancelled')}."
                )

        socket.readyRead.connect(on_ready)
        socket.disconnected.connect(socket.deleteLater)

    def _exchange_code(self, code: str) -> None:
        login = self._login
        form = {
            "grant_type": "authorization_code",
            "code": code,
            "redirect_uri": login["redirect"],
            "client_id": login["client_id"],
            "code_verifier": login["verifier"],
        }
        self._post_form(TOKEN_URL, form, self._on_tokens_for_login)

    def _on_tokens_for_login(self, status: int, data, _retry_after: int = 0) -> None:
        if status != 200 or not isinstance(data, dict) or "access_token" not in data:
            message = data.get("error_description") if isinstance(data, dict) else None
            self._finish_login(False, f"Spotify refused the sign-in ({message or status}).")
            return
        self._store_tokens(data)
        self._api("GET", "/me", self._on_me)

    def _on_me(self, status: int, data) -> None:
        if status != 200 or not isinstance(data, dict):
            hint = " Is your account on the app's user list?" if status == 403 else ""
            self._finish_login(False, f"Could not read your Spotify profile ({status}).{hint}")
            return
        self._store.update(user_id=data.get("id"), display_name=data.get("display_name") or "")
        self._finish_login(True, f"Connected as {self.display_name}.")

    def _finish_login(self, ok: bool, message: str) -> None:
        if self._login is None:
            return
        if not ok and not self.connected:
            self._store.data.pop("access_token", None)
        self._cancel_login()
        log.info("spotify sign-in: %s", message)
        self.state_changed.emit()
        self.login_finished.emit(ok, message)

    def _cancel_login(self) -> None:
        if self._login:
            self._login["timer"].stop()
            self._login["server"].close()
            self._login["server"].deleteLater()
        self._login = None

    # --- tokens -----------------------------------------------------------

    def _store_tokens(self, data: dict) -> None:
        changes = {
            "access_token": data["access_token"],
            "expires_at": time.time() + int(data.get("expires_in", 3600)),
        }
        if data.get("refresh_token"):
            changes["refresh_token"] = data["refresh_token"]
        self._store.update(**changes)

    def _with_token(self, callback: Callable[[str | None], None]) -> None:
        token = self._store.get("access_token")
        if token and self._store.get("expires_at", 0) - 60 > time.time():
            callback(token)
            return
        if not self.connected:
            callback(None)
            return
        self._token_waiters.append(callback)
        if len(self._token_waiters) == 1:
            form = {
                "grant_type": "refresh_token",
                "refresh_token": self._store.get("refresh_token"),
                "client_id": self.client_id,
            }
            self._post_form(TOKEN_URL, form, self._on_refreshed)

    def _on_refreshed(self, status: int, data, _retry_after: int = 0) -> None:
        token = None
        if status == 200 and isinstance(data, dict) and "access_token" in data:
            self._store_tokens(data)
            token = data["access_token"]
        elif status in (400, 401):  # refresh token revoked or app removed
            log.warning("spotify refresh rejected; signing out")
            self.sign_out()
        waiters, self._token_waiters = self._token_waiters, []
        for waiter in waiters:
            waiter(token)

    # --- HTTP -------------------------------------------------------------

    def _post_form(self, url: str, form: dict, callback) -> None:
        request = QNetworkRequest(QUrl(url))
        request.setHeader(
            QNetworkRequest.KnownHeaders.ContentTypeHeader, "application/x-www-form-urlencoded"
        )
        request.setTransferTimeout(15_000)
        reply = self._net.post(request, QByteArray(urlencode(form).encode()))
        reply.finished.connect(lambda: self._done(reply, callback))

    def _api(self, method: str, path: str, callback, params=None, body=None, attempt=0) -> None:
        """Call the Web API; callback(status, json). Refreshes the token on
        401 and waits out one rate limit (429) before giving up."""

        def send(token: str | None) -> None:
            if token is None:
                callback(401, {"error": "not signed in"})
                return
            url = f"{API}{path}" + (f"?{urlencode(params)}" if params else "")
            request = QNetworkRequest(QUrl(url))
            request.setRawHeader(b"Authorization", f"Bearer {token}".encode())
            request.setTransferTimeout(15_000)
            data = QByteArray()
            if body is not None:
                request.setHeader(
                    QNetworkRequest.KnownHeaders.ContentTypeHeader, "application/json"
                )
                data = QByteArray(json.dumps(body).encode())
            reply = self._net.sendCustomRequest(request, method.encode(), data)
            reply.finished.connect(lambda: self._done(reply, retry_or_callback))

        def retry_or_callback(status: int, data, retry_after: int = 0) -> None:
            if status == 401 and attempt == 0:
                self._store.data.pop("access_token", None)
                self._api(method, path, callback, params, body, attempt + 1)
            elif status == 429 and attempt == 0 and retry_after <= 30:
                QTimer.singleShot(
                    max(1, retry_after) * 1000,
                    lambda: self._api(method, path, callback, params, body, attempt + 1),
                )
            else:
                callback(status, data)

        self._with_token(send)

    @staticmethod
    def _done(reply: QNetworkReply, callback) -> None:
        status = reply.attribute(QNetworkRequest.Attribute.HttpStatusCodeAttribute) or 0
        raw = bytes(reply.readAll().data())
        retry_after = int(bytes(reply.rawHeader("Retry-After").data()) or 0)
        reply.deleteLater()
        try:
            data = json.loads(raw) if raw else None
        except ValueError:
            data = None
        if status >= 400 or status == 0:
            error = data.get("error") if isinstance(data, dict) else ""
            log.warning("spotify %s -> %s %s", reply.url().path(), status, error)
        callback(status, data, retry_after)

    # --- saving -----------------------------------------------------------

    def save(self, track: Track, done: Callable[[SaveResult], None]) -> None:
        """Find `track` on Spotify and add it to the KEXP Favorites playlist."""
        label = f"{track.title} — {track.artist}" if track.artist else track.title
        if track.airbreak:
            done(SaveResult(False, "Nothing to save", "No song is playing right now."))
            return
        if not self.connected:
            done(SaveResult(False, "Spotify is not connected", "Connect it from the KEXP menu."))
            return
        if self.is_saved(track):
            done(SaveResult(True, f"Already in {PLAYLIST_NAME}", label))
            return
        self._search(track, search_queries(track), done, label)

    def _search(self, track: Track, queries: list[str], done, label: str) -> None:
        if not queries:
            done(SaveResult(False, "Not found on Spotify", label))
            return
        params = {"q": queries[0], "type": "track", "limit": SEARCH_LIMIT, "market": "from_token"}

        def on_results(status: int, data) -> None:
            if status != 200:
                done(SaveResult(False, "Spotify search failed", f"{label} (error {status})"))
                return
            items = ((data or {}).get("tracks") or {}).get("items") or []
            match = best_match(track, items)
            if match is None:
                self._search(track, queries[1:], done, label)
            else:
                self._add(track, match, done, label, retried=False)

        self._api("GET", "/search", on_results, params=params)

    def _add(self, track: Track, match: dict, done, label: str, retried: bool) -> None:
        def with_playlist(playlist_id: str | None) -> None:
            if not playlist_id:
                done(SaveResult(False, f"Could not open {PLAYLIST_NAME}", label))
                return
            self._load_playlist_uris(playlist_id, lambda uris: with_contents(playlist_id, uris))

        def with_contents(playlist_id: str, uris: set[str]) -> None:
            if match["uri"] in uris:  # saved earlier, e.g. before a reconnect
                self._remember(track, match)
                done(SaveResult(True, f"Already in {PLAYLIST_NAME}", label))
                return
            self._api(
                "POST", f"/playlists/{playlist_id}/items", on_added, body={"uris": [match["uri"]]}
            )

        def on_added(status: int, data) -> None:
            if status in (403, 404) and not retried:  # playlist deleted or not ours any more
                self._store.data.pop("playlist_id", None)
                self._playlist_uris = None
                self._add(track, match, done, label, retried=True)
                return
            if status not in (200, 201):
                done(
                    SaveResult(
                        False, f"Could not save to {PLAYLIST_NAME}", f"{label} (error {status})"
                    )
                )
                return
            if self._playlist_uris is not None:
                self._playlist_uris.add(match["uri"])
            self._remember(track, match)
            artists = ", ".join(a.get("name", "") for a in match.get("artists") or [])
            done(SaveResult(True, f"Saved to {PLAYLIST_NAME}", f"{match.get('name')} — {artists}"))

        self._playlist(with_playlist)

    def _remember(self, track: Track, match: dict) -> None:
        saved = dict(self._store.get("saved"))
        saved[track_key(track)] = match["uri"]
        self._store.update(saved=saved)
        self.state_changed.emit()

    def _load_playlist_uris(
        self, playlist_id: str, callback: Callable[[set[str]], None], offset: int = 0,
        found: set[str] | None = None,
    ) -> None:  # fmt: skip
        """The track URIs already in the playlist (read once, then kept up to date)."""
        if self._playlist_uris is not None:
            callback(self._playlist_uris)
            return
        found = set() if found is None else found

        def on_page(status: int, data) -> None:
            if status != 200 or not isinstance(data, dict):
                callback(found)  # unknown contents: fall back to adding
                return
            for entry in data.get("items") or []:
                # Feb 2026 API: entries hold "item"; older responses used "track".
                obj = (entry or {}).get("item") or (entry or {}).get("track") or {}
                if obj.get("uri"):
                    found.add(obj["uri"])
            if data.get("next"):
                self._load_playlist_uris(playlist_id, callback, offset + 50, found)
            else:
                self._playlist_uris = found
                callback(found)

        self._api("GET", f"/playlists/{playlist_id}/items", on_page,
                  params={"limit": 50, "offset": offset})  # fmt: skip

    def _playlist(self, callback: Callable[[str | None], None], offset: int = 0) -> None:
        """The KEXP Favorites playlist id: remembered, found, or created."""
        pid = self._store.get("playlist_id")
        if pid:
            callback(pid)
            return

        def on_page(status: int, data) -> None:
            if status != 200 or not isinstance(data, dict):
                callback(None)
                return
            for playlist in data.get("items") or []:
                owner = (playlist.get("owner") or {}).get("id")
                if playlist.get("name") == PLAYLIST_NAME and owner == self._store.get("user_id"):
                    self._store.update(playlist_id=playlist["id"])
                    callback(playlist["id"])
                    return
            if data.get("next"):
                self._playlist(callback, offset + 50)
            else:
                self._api("POST", "/me/playlists", on_created,
                          body={"name": PLAYLIST_NAME, "public": False,
                                "description": PLAYLIST_DESCRIPTION})  # fmt: skip

        def on_created(status: int, data) -> None:
            if status in (200, 201) and isinstance(data, dict) and data.get("id"):
                log.info("created spotify playlist %s", data["id"])
                self._store.update(playlist_id=data["id"])
                callback(data["id"])
            else:
                callback(None)

        self._api("GET", "/me/playlists", on_page, params={"limit": 50, "offset": offset})
