import pytest

np = pytest.importorskip("numpy")

from kexp.spectrum import FFT_SIZE, SAMPLE_RATE, BandAnalyzer, to_mono_float

STEP = SAMPLE_RATE // 15  # samples per frame at 15 fps


def tone(freq_hz: float, seconds: float, amplitude: float = 0.5):
    t = np.arange(int(SAMPLE_RATE * seconds)) / SAMPLE_RATE
    return (amplitude * np.sin(2 * np.pi * freq_hz * t)).astype(np.float32)


def play(analyzer, samples):
    """Feed audio frame by frame, as the visualizer does; return last levels."""
    levels = analyzer.levels
    for i in range(0, len(samples) - STEP + 1, STEP):
        analyzer.push(samples[i : i + STEP])
        levels = analyzer.update()
    return levels


@pytest.mark.parametrize("freq, band", [(80, 0), (400, 1), (1500, 2), (5000, 3)])
def test_tone_lights_its_band(freq, band):
    levels = play(BandAnalyzer(), tone(freq, 0.5))
    assert int(np.argmax(levels)) == band


def test_held_tone_rests_mid_height_and_others_stay_quiet():
    levels = play(BandAnalyzer(), tone(400, 4))
    assert 0.35 < levels[1] < 0.65
    assert np.delete(levels, 1).max() < 0.2


def test_sudden_loud_note_jumps_to_the_top():
    a = BandAnalyzer()
    play(a, tone(80, 3, amplitude=0.05))
    assert play(a, tone(80, 0.2, amplitude=0.5))[0] > 0.9  # +20 dB


def test_bars_fall_when_it_gets_quieter():
    a = BandAnalyzer()
    play(a, tone(80, 3, amplitude=0.5))
    assert play(a, tone(80, 0.3, amplitude=0.05))[0] < 0.1


def test_silence_stays_down():
    levels = play(BandAnalyzer(), np.zeros(FFT_SIZE * 4, np.float32))
    assert levels.max() == 0.0


def test_to_mono_float():
    stereo_i16 = np.array([32767, -32768, 16384, 16384], dtype=np.int16)
    mono = to_mono_float(memoryview(stereo_i16.tobytes()), "int16", 2)
    assert mono.shape == (2,) and abs(mono[0]) < 0.01 and abs(mono[1] - 0.5) < 0.01
    assert to_mono_float(memoryview(b"\0" * 8), "float", 1).shape == (2,)
    assert to_mono_float(memoryview(b""), "int32", 1) is None
