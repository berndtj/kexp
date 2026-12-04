"""Just enough MP3 parsing to turn a time offset into a byte offset. No Qt.

KEXP's archive files are constant-bitrate MP3, so byte = audio start +
seconds x bitrate / 8. (A variable-bitrate file would land slightly off.)
"""

# kbps by bitrate index, for MPEG-1 and MPEG-2/2.5 Layer III
_BITRATES = {
    1: (0, 32, 40, 48, 56, 64, 80, 96, 112, 128, 160, 192, 224, 256, 320),
    2: (0, 8, 16, 24, 32, 40, 48, 56, 64, 80, 96, 112, 128, 144, 160),
}


def id3_size(head: bytes) -> int:
    """Length of a leading ID3v2 tag (0 if there is none)."""
    if len(head) < 10 or head[:3] != b"ID3":
        return 0
    size = (head[6] << 21) | (head[7] << 14) | (head[8] << 7) | head[9]
    footer = 10 if head[5] & 0x10 else 0
    return 10 + size + footer


def first_frame(head: bytes) -> tuple[int, int] | None:
    """(byte offset, bitrate in kbps) of the first Layer III frame in `head`."""
    i = id3_size(head)
    while i + 4 <= len(head):
        b1, b2 = head[i + 1], head[i + 2]
        if head[i] == 0xFF and b1 & 0xE0 == 0xE0:
            version = (b1 >> 3) & 3  # 3 = MPEG-1, 2 = MPEG-2, 0 = MPEG-2.5
            layer = (b1 >> 1) & 3  # 1 = Layer III
            index, rate = b2 >> 4, (b2 >> 2) & 3
            if version != 1 and layer == 1 and 0 < index < 15 and rate != 3:
                return i, _BITRATES[1 if version == 3 else 2][index]
        i += 1
    return None


def byte_offset(audio_start: int, bitrate_kbps: int, seconds: float) -> int:
    return audio_start + int(max(0.0, seconds) * bitrate_kbps * 1000 / 8)
