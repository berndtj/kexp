"""Spotify sign-in (Authorization Code flow) and saving, against a fake
Spotify accounts service and Web API on 127.0.0.1."""

import base64
import hashlib
import json
import threading
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from typing import ClassVar
from urllib.parse import parse_qs, urlparse

import pytest

QtCore = pytest.importorskip("PySide6.QtCore")
from PySide6.QtCore import QCoreApplication, QEventLoop, QTimer, QUrl
from PySide6.QtNetwork import QNetworkAccessManager, QNetworkRequest

from kexp import spotify as spotify_module
from kexp.tracks import Track

CLIENT_ID = "a" * 32
CLIENT_SECRET = "b" * 32
ALL_SCOPES = " ".join(spotify_module.SCOPES)


class FakeSpotify(BaseHTTPRequestHandler):
    state: ClassVar[dict] = {}

    def log_message(self, *_args) -> None:
        pass

    def _reply(self, status: int, body: dict | None = None) -> None:
        data = json.dumps(body or {}).encode()
        self.send_response(status)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(data)))
        self.end_headers()
        self.wfile.write(data)

    def _body(self) -> bytes:
        return self.rfile.read(int(self.headers.get("Content-Length") or 0))

    def do_POST(self) -> None:
        st = self.state
        path = urlparse(self.path).path
        if path == "/api/token":
            form = {k: v[0] for k, v in parse_qs(self._body().decode()).items()}
            st["token_requests"].append({"form": form, "auth": self.headers.get("Authorization")})
            expected = "Basic " + base64.b64encode(f"{CLIENT_ID}:{CLIENT_SECRET}".encode()).decode()
            if self.headers.get("Authorization") != expected:
                return self._reply(401, {"error": "invalid_client"})
            n = len(st["token_requests"])
            return self._reply(
                200,
                {
                    "access_token": f"token-{n}",
                    "expires_in": st.get("expires_in", 3600),
                    "refresh_token": "refresh-1",
                    "scope": st.get("granted", ALL_SCOPES),
                },
            )
        if path == "/v1/me/playlists":
            st["created"] = json.loads(self._body())
            return self._reply(201, {"id": "pl1"})
        if path == "/v1/playlists/pl1/items":
            st["added"].append(json.loads(self._body())["uris"])
            return self._reply(201, {"snapshot_id": "s"})
        self._reply(404)

    def do_GET(self) -> None:
        st = self.state
        url = urlparse(self.path)
        st["bearer"].append(self.headers.get("Authorization"))
        if url.path == "/v1/me":
            return self._reply(200, {"id": "listener", "display_name": "Listener"})
        if url.path == "/v1/me/playlists":
            return self._reply(200, {"items": [], "next": None})
        if url.path == "/v1/playlists/pl1/items":
            return self._reply(200, {"items": [], "next": None})
        if url.path == "/v1/search":
            if st.get("search_scope_error"):
                return self._reply(
                    403, {"error": {"status": 403, "message": "Insufficient client scope"}}
                )
            item = {
                "uri": "spotify:track:xyz",
                "name": "The Emerald Courtyard",
                "artists": [{"name": "Menahan Street Band"}],
                "album": {"name": "Illusions"},
            }
            return self._reply(200, {"tracks": {"items": [item]}})
        self._reply(404)


@pytest.fixture
def fake(monkeypatch, tmp_path):
    app = QCoreApplication.instance() or QCoreApplication([])
    FakeSpotify.state = {"token_requests": [], "bearer": [], "added": []}
    server = ThreadingHTTPServer(("127.0.0.1", 0), FakeSpotify)
    threading.Thread(target=server.serve_forever, daemon=True).start()
    base = f"http://127.0.0.1:{server.server_port}"
    monkeypatch.setenv("XDG_CONFIG_HOME", str(tmp_path))
    monkeypatch.setattr(spotify_module, "TOKEN_URL", f"{base}/api/token")
    monkeypatch.setattr(spotify_module, "API", f"{base}/v1")

    opened: list[str] = []
    net = QNetworkAccessManager()

    def browser(url: QUrl) -> bool:
        """Approve access at once: follow the redirect with a code."""
        opened.append(url.toString())
        query = {k: v[0] for k, v in parse_qs(urlparse(url.toString()).query).items()}
        state = FakeSpotify.state.get("tamper_state") or query["state"]
        callback = f"{query['redirect_uri']}?code=the-code&state={state}"
        reply = net.get(QNetworkRequest(QUrl(callback)))
        reply.finished.connect(reply.deleteLater)
        return True

    monkeypatch.setattr(spotify_module.QDesktopServices, "openUrl", browser)
    yield app, opened
    server.shutdown()


def wait(signal, timeout_ms: int = 5000):
    loop, result = QEventLoop(), []
    signal.connect(lambda *args: (result.append(args), loop.quit()))
    QTimer.singleShot(timeout_ms, loop.quit)
    loop.exec()
    assert result, "timed out"
    return result[0]


def sign_in(spotify, secret: str = CLIENT_SECRET):
    spotify.sign_in(CLIENT_ID, secret)
    return wait(spotify.login_finished)


def test_authorization_code_flow_with_client_secret(fake):
    _app, opened = fake
    spotify = spotify_module.Spotify()
    ok, message = sign_in(spotify)
    assert ok, message
    assert spotify.connected and spotify.display_name == "Listener"

    query = parse_qs(urlparse(opened[0]).query)
    assert query["response_type"] == ["code"]
    assert set(query["scope"][0].split()) == {
        "playlist-modify-private",
        "playlist-modify-public",
        "playlist-read-private",
        "user-read-private",
    }
    assert query["code_challenge_method"] == ["S256"]
    assert "show_dialog" not in query

    (exchange,) = FakeSpotify.state["token_requests"]
    assert exchange["form"]["grant_type"] == "authorization_code"
    assert exchange["form"]["code"] == "the-code"
    assert exchange["form"]["redirect_uri"] == query["redirect_uri"][0]
    assert "client_secret" not in exchange["form"]  # sent as HTTP Basic instead
    # PKCE: the verifier must hash to the challenge sent to the browser.
    digest = hashlib.sha256(exchange["form"]["code_verifier"].encode()).digest()
    challenge = base64.urlsafe_b64encode(digest).rstrip(b"=").decode()
    assert query["code_challenge"] == [challenge]
    assert exchange["auth"].startswith("Basic ")


def test_save_creates_playlist_and_adds_song(fake):
    spotify = spotify_module.Spotify()
    assert sign_in(spotify)[0]
    track = Track(1, "The Emerald Courtyard", "Menahan Street Band", "Illusions")
    spotify.save(track, lambda result: spotify.state_changed.emit())
    wait(spotify.state_changed)
    assert FakeSpotify.state["created"]["name"] == spotify_module.PLAYLIST_NAME
    assert FakeSpotify.state["created"]["public"] is False
    assert FakeSpotify.state["added"] == [["spotify:track:xyz"]]
    assert spotify.is_saved(track)


def test_refresh_uses_client_credentials(fake):
    FakeSpotify.state["expires_in"] = 0  # every token is already stale
    spotify = spotify_module.Spotify()
    assert sign_in(spotify)[0]
    spotify._api("GET", "/me", lambda *_: spotify.state_changed.emit())
    wait(spotify.state_changed)
    refresh = FakeSpotify.state["token_requests"][-1]
    assert refresh["form"] == {"grant_type": "refresh_token", "refresh_token": "refresh-1"}
    assert refresh["auth"].startswith("Basic ")


def test_wrong_secret_is_reported(fake):
    spotify = spotify_module.Spotify()
    ok, message = sign_in(spotify, secret="c" * 32)
    assert not ok and "Client Secret" in message
    assert not spotify.connected


def test_missing_playlist_scope_is_refused(fake):
    FakeSpotify.state["granted"] = "playlist-read-private"
    spotify = spotify_module.Spotify()
    ok, message = sign_in(spotify)
    assert not ok and "playlist-modify-private" in message
    assert not spotify.connected


def test_state_mismatch_is_refused(fake):
    FakeSpotify.state["tamper_state"] = "forged"
    spotify = spotify_module.Spotify()
    spotify.sign_in(CLIENT_ID, CLIENT_SECRET)
    loop = QEventLoop()
    QTimer.singleShot(1000, loop.quit)  # let the forged callback arrive
    loop.exec()
    # Refused without a token request, and the real answer can still come.
    assert not FakeSpotify.state["token_requests"]
    assert spotify.signing_in and not spotify.connected


def test_old_pkce_sign_in_needs_reconnect(fake, tmp_path):
    store = tmp_path / "kexp" / "spotify.json"
    store.parent.mkdir(parents=True)
    store.write_text(json.dumps({"client_id": CLIENT_ID, "refresh_token": "old", "saved": {}}))
    spotify = spotify_module.Spotify()
    assert not spotify.connected and spotify.needs_reconnect


def test_finish_by_pasting_the_address(fake, monkeypatch):
    """The browser couldn't reach the app: the user pastes the address."""
    pasted: list[str] = []

    def unreachable_browser(url: QUrl) -> bool:
        query = {k: v[0] for k, v in parse_qs(urlparse(url.toString()).query).items()}
        pasted.append(f"{query['redirect_uri']}?code=the-code&state={query['state']}")
        return True

    monkeypatch.setattr(spotify_module.QDesktopServices, "openUrl", unreachable_browser)
    spotify = spotify_module.Spotify()
    spotify.sign_in(CLIENT_ID, CLIENT_SECRET)
    assert spotify.signing_in
    assert spotify.complete_sign_in("http://127.0.0.1:1/callback?code=x&state=forged")[0] is False
    assert spotify.complete_sign_in("  " + pasted[0] + "\n")[0] is True
    assert spotify.complete_sign_in(pasted[0])[0] is True  # duplicate: ignored, no 2nd exchange
    ok, message = wait(spotify.login_finished)
    assert ok, message
    assert spotify.connected
    assert len(FakeSpotify.state["token_requests"]) == 1


def test_scope_error_asks_for_reconnect(fake):
    spotify = spotify_module.Spotify()
    assert sign_in(spotify)[0]
    FakeSpotify.state["search_scope_error"] = True
    results = []
    track = Track(1, "The Emerald Courtyard", "Menahan Street Band", "Illusions")
    spotify.save(
        track, lambda result: (results.append(result), spotify.login_finished.emit(True, ""))
    )
    wait(spotify.login_finished)
    assert not results[0].ok
    assert "Insufficient client scope" in results[0].detail
    assert "Reconnect" in results[0].detail
    assert not spotify.connected and spotify.needs_reconnect
