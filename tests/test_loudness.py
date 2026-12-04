import pytest

np = pytest.importorskip("numpy")

from kexp.loudness import MAX_GAIN_DB, TARGET_DB, Leveller

RATE = 22_050
FRAME = RATE // 15


def tone(db: float, seconds: float):
    t = np.arange(int(RATE * seconds)) / RATE
    amplitude = 10 ** (db / 20) * np.sqrt(2)  # sine RMS = amplitude / sqrt(2)
    return (amplitude * np.sin(2 * np.pi * 440 * t)).astype(np.float32)


def feed(leveller, samples):
    for i in range(0, len(samples) - FRAME + 1, FRAME):
        gain = leveller.update(samples[i : i + FRAME])
    return gain


def test_live_level_needs_no_change():
    assert abs(feed(Leveller(RATE), tone(TARGET_DB, 30))) < 0.3


def test_quiet_archive_is_raised_to_target():
    gain = feed(Leveller(RATE), tone(-21, 30))
    assert abs(gain - 5.0) < 0.5


def test_gain_moves_slowly_after_settling():
    lev = Leveller(RATE)
    feed(lev, tone(-16, 10))
    before = lev.gain_db
    gain = feed(lev, tone(-26, 1))  # a sudden quiet passage
    assert gain - before <= 1.05  # at most ~1 dB per second


def test_gain_is_limited_and_silence_is_not_boosted():
    assert feed(Leveller(RATE), tone(-35, 60)) == pytest.approx(MAX_GAIN_DB, abs=0.1)
    assert feed(Leveller(RATE), np.zeros(RATE * 10, np.float32)) == 0.0
