"""The relay against a fake archive server that honours byte ranges."""

import re
import threading
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from urllib.error import HTTPError
from urllib.request import urlopen

import pytest

from kexp.archive_proxy import ArchiveProxy

FRAME_128K = bytes([0xFF, 0xFB, 0x90, 0x64])
ID3 = b"ID3" + bytes([4, 0, 0, 0, 0, 0, 11]) + b"\0" * 11  # 21-byte tag
# 10 s of "audio" at 128 kbps: byte n of the audio holds n % 251
AUDIO = FRAME_128K + bytes(i % 251 for i in range(4, 160_000))
FILE = ID3 + AUDIO


class FakeArchive(BaseHTTPRequestHandler):
    def do_GET(self):
        m = re.match(r"bytes=(\d+)-(\d*)", self.headers.get("Range", ""))
        start, end = (int(m[1]), int(m[2]) if m[2] else len(FILE) - 1) if m else (0, len(FILE) - 1)
        body = FILE[start : end + 1]
        self.send_response(206 if m else 200)
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)

    def log_message(self, *args):
        pass


@pytest.fixture
def servers():
    archive = ThreadingHTTPServer(("127.0.0.1", 0), FakeArchive)
    threading.Thread(target=archive.serve_forever, daemon=True).start()
    proxy = ArchiveProxy("test", frozenset({"127.0.0.1"}), frozenset({"http"}))
    yield proxy, f"http://127.0.0.1:{archive.server_address[1]}/show.mp3"
    proxy.close()
    archive.shutdown()


def test_relay_starts_at_the_time_offset(servers):
    proxy, url = servers
    with urlopen(proxy.url_for(url, 2.5)) as r:
        assert r.headers["Content-Type"] == "audio/mpeg"
        body = r.read()
    start = 21 + int(2.5 * 16_000)
    assert body == FILE[start:]


def test_relay_from_the_beginning(servers):
    proxy, url = servers
    with urlopen(proxy.url_for(url, 0)) as r:
        assert r.read() == FILE[21:]


def test_relay_refuses_other_hosts_and_bad_tokens(servers):
    proxy, _url = servers
    with pytest.raises(HTTPError) as err:
        urlopen(proxy.url_for("http://example.org/x.mp3", 0))
    assert err.value.code == 403
    bad = proxy.url_for("http://127.0.0.1/x.mp3", 0).replace(proxy._token, "nope")
    with pytest.raises(HTTPError) as err:
        urlopen(bad)
    assert err.value.code == 404
