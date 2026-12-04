"""A loopback relay that starts an archive MP3 at a given time offset.

Qt's FFmpeg backend cannot seek reliably in these long remote MP3 files: the
seek stalls indefinitely. The relay finds the first MP3 frame and bitrate,
turns the time offset into a byte offset, and requests the file from there
with an HTTP Range header. It then passes the audio through, so the player sees
an ordinary stream, just like the live one. Runs in a background thread with
blocking sockets, so no Qt objects cross threads.

Only listens on 127.0.0.1, needs a random per-run token in the path, and only
forwards to the hosts in `allowed_hosts`, so it is not an open proxy.
"""

import logging
import secrets
import threading
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from urllib.parse import parse_qs, urlencode, urlparse
from urllib.request import Request, urlopen

from kexp.mp3 import byte_offset, first_frame

log = logging.getLogger(__name__)

ARCHIVE_HOSTS = frozenset({"kexp-archive.streamguys1.com"})
HEAD_BYTES = 16_384
CHUNK = 32_768
TIMEOUT_S = 20


class ArchiveProxy:
    def __init__(
        self,
        user_agent: str,
        allowed_hosts: frozenset[str] = ARCHIVE_HOSTS,
        allowed_schemes: frozenset[str] = frozenset({"https"}),
    ) -> None:
        self._token = secrets.token_urlsafe(16)
        handler = _make_handler(self._token, user_agent, allowed_hosts, allowed_schemes)
        self._server = ThreadingHTTPServer(("127.0.0.1", 0), handler)
        self._server.daemon_threads = True
        self._thread = threading.Thread(
            target=self._server.serve_forever, name="archive-proxy", daemon=True
        )
        self._thread.start()

    @property
    def port(self) -> int:
        return self._server.server_address[1]

    def url_for(self, archive_url: str, offset_s: float) -> str:
        query = urlencode({"u": archive_url, "t": f"{offset_s:.3f}"})
        return f"http://127.0.0.1:{self.port}/{self._token}/archive.mp3?{query}"

    def close(self) -> None:
        self._server.shutdown()
        self._server.server_close()


def _make_handler(token, user_agent, allowed_hosts, allowed_schemes):
    class Handler(BaseHTTPRequestHandler):
        protocol_version = "HTTP/1.0"  # close when done; no length known up front

        def do_GET(self) -> None:
            parsed = urlparse(self.path)
            query = parse_qs(parsed.query)
            url = (query.get("u") or [""])[0]
            upstream = urlparse(url)
            if parsed.path != f"/{token}/archive.mp3" or not url:
                self.send_error(404)
                return
            if upstream.scheme not in allowed_schemes or upstream.hostname not in allowed_hosts:
                self.send_error(403, "host not allowed")
                return
            try:
                offset_s = float((query.get("t") or ["0"])[0])
            except ValueError:
                self.send_error(400, "bad offset")
                return

            try:
                with urlopen(self._request(url, f"bytes=0-{HEAD_BYTES - 1}"), timeout=TIMEOUT_S) as r:
                    head = r.read(HEAD_BYTES)
                frame = first_frame(head)
                if frame is None:
                    self.send_error(502, "no MP3 frame found")
                    return
                start = byte_offset(frame[0], frame[1], offset_s)
                source = urlopen(self._request(url, f"bytes={start}-"), timeout=TIMEOUT_S)
            except OSError as exc:
                log.warning("archive fetch failed: %s", exc)
                self.send_error(502, "archive unreachable")
                return

            log.debug("relaying %s from byte %d (%.0f s)", upstream.path, start, offset_s)
            with source:
                if start > 0 and source.status != 206:
                    self.send_error(502, "archive ignored the byte range")
                    return
                self.send_response(200)
                self.send_header("Content-Type", "audio/mpeg")
                self.send_header("Cache-Control", "no-store")
                self.end_headers()
                try:
                    while chunk := source.read(CHUNK):
                        self.wfile.write(chunk)
                except (BrokenPipeError, ConnectionResetError):
                    pass  # the player stopped or moved on
                except OSError as exc:
                    log.warning("archive relay interrupted: %s", exc)

        def _request(self, url: str, byte_range: str) -> Request:
            return Request(url, headers={"Range": byte_range, "User-Agent": user_agent})

        def log_message(self, fmt, *args) -> None:
            log.debug("proxy: " + fmt, *args)

    return Handler
