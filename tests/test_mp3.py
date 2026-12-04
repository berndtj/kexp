from kexp.mp3 import byte_offset, first_frame, id3_size

# MPEG-1 Layer III, 128 kbps, 44.1 kHz frame header, as in KEXP's archive files
FRAME_128K = bytes([0xFF, 0xFB, 0x90, 0x64])


def id3(payload_len: int) -> bytes:
    size = [(payload_len >> s) & 0x7F for s in (21, 14, 7, 0)]
    return b"ID3" + bytes([4, 0, 0] + size) + b"\0" * payload_len


def test_finds_frame_after_id3_tag():
    head = id3(11) + FRAME_128K + b"\0" * 100
    assert id3_size(head) == 21
    assert first_frame(head) == (21, 128)


def test_skips_false_sync_and_handles_no_tag():
    head = b"\xff\xff\x00\x00junk" + FRAME_128K
    assert first_frame(head) == (8, 128)
    assert first_frame(b"\0" * 64) is None


def test_byte_offset():
    assert byte_offset(21, 128, 7792) == 21 + 7792 * 16_000
    assert byte_offset(21, 128, -5) == 21
