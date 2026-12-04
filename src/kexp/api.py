"""Small async HTTP client for api.kexp.org, shared by the app's components."""

import json
import logging
from collections.abc import Callable
from urllib.parse import urlencode

from PySide6.QtCore import QObject, QUrl
from PySide6.QtNetwork import QNetworkAccessManager, QNetworkReply, QNetworkRequest

from kexp import __version__

log = logging.getLogger(__name__)

API = "https://api.kexp.org"
USER_AGENT = f"kexp-tray/{__version__}"


def api_url(path: str, **params) -> str:
    query = urlencode({k: v for k, v in params.items() if v is not None})
    return f"{API}{path}" + (f"?{query}" if query else "")


class ApiClient(QObject):
    def __init__(self, parent: QObject | None = None) -> None:
        super().__init__(parent)
        self._net = QNetworkAccessManager(self)

    def get(self, url: str, callback: Callable[[bytes | None], None]) -> None:
        """Fetch `url`; `callback(body)` gets None on any network or HTTP error."""
        request = QNetworkRequest(QUrl(url))
        request.setRawHeader(b"User-Agent", USER_AGENT.encode())
        request.setTransferTimeout(15_000)
        reply = self._net.get(request)

        def done() -> None:
            data = None
            if reply.error() == QNetworkReply.NetworkError.NoError:
                data = bytes(reply.readAll().data())
            else:
                log.warning("GET %s failed: %s", url, reply.errorString())
            reply.deleteLater()
            callback(data)

        reply.finished.connect(done)

    def get_json(self, url: str, callback: Callable[[object | None], None]) -> None:
        def parse(data: bytes | None) -> None:
            try:
                callback(json.loads(data) if data else None)
            except ValueError as exc:
                log.warning("bad JSON from %s: %s", url, exc)
                callback(None)

        self.get(url, parse)
