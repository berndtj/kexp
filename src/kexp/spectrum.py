"""Turns raw audio samples into four bar heights (bass to treble). No Qt here.

Each band is measured against its own running average (about 1.5 s), so a bar
rests near half height and jumps with beats and accents, whatever the song's
overall loudness. A band's average is never taken as more than
BAND_SPREAD_DB below the loudest band's, so spill-over from a strong band does
not light up a quiet one. Power is weighted by frequency first, because music
has far more energy in the bass than in the treble. Bars rise quickly and
fall more slowly, like a VU meter.
"""

import numpy as np

SAMPLE_RATE = 22_050
FFT_SIZE = 2048  # ~93 ms of audio per analysis
BANDS_HZ = ((40, 160), (160, 640), (640, 2_560), (2_560, 9_000))

RANGE_DB = 12.0  # full bar travel: average -6 dB (empty) to +6 dB (full)
AVERAGE_RATE = 0.045  # per update; at 15 fps the average spans ~1.5 s
BAND_SPREAD_DB = 9.0  # bands this far below the loudest one read as quiet
SILENCE_DB = -60.0  # averages are never taken below this
ATTACK = 0.7  # fraction of the gap closed per update when rising
RELEASE = 0.35  # ... and when falling


class BandAnalyzer:
    def __init__(
        self,
        sample_rate: int = SAMPLE_RATE,
        fft_size: int = FFT_SIZE,
        bands_hz: tuple[tuple[int, int], ...] = BANDS_HZ,
    ) -> None:
        self._size = fft_size
        self._window = np.hanning(fft_size).astype(np.float32)
        freqs = np.fft.rfftfreq(fft_size, 1 / sample_rate)
        self._tilt = freqs  # +3 dB/octave: flattens a typical music spectrum
        self._masks = [(freqs >= lo) & (freqs < hi) for lo, hi in bands_hz]
        self.reset()

    def reset(self) -> None:
        self._samples = np.zeros(self._size, np.float32)
        self._average: np.ndarray | None = None  # dB, per band
        self.levels = np.zeros(len(self._masks))

    def push(self, samples: np.ndarray) -> None:
        """Append mono float samples, keeping the most recent FFT_SIZE."""
        n = len(samples)
        if n >= self._size:
            self._samples = samples[-self._size :].astype(np.float32)
        elif n:
            self._samples = np.concatenate((self._samples[n:], samples.astype(np.float32)))

    def update(self) -> np.ndarray:
        """Analyse the latest samples; returns levels in 0..1, one per band."""
        power = np.abs(np.fft.rfft(self._samples * self._window)) ** 2 * self._tilt
        energy = np.array([power[m].mean() if m.any() else 0.0 for m in self._masks])
        db = 10 * np.log10(energy + 1e-12)

        db = np.maximum(db, SILENCE_DB)
        if self._average is None:
            self._average = db.copy()
        self._average += (db - self._average) * AVERAGE_RATE
        reference = np.maximum(self._average, self._average.max() - BAND_SPREAD_DB)
        target = np.clip(0.5 + (db - reference) / RANGE_DB, 0.0, 1.0)
        if self._average.max() <= SILENCE_DB:
            target[:] = 0.0  # true silence: bars down, not at half height
        rate = np.where(target > self.levels, ATTACK, RELEASE)
        self.levels = self.levels + (target - self.levels) * rate
        return self.levels


def to_mono_float(raw: memoryview, sample_format: str, channels: int) -> np.ndarray | None:
    """Decode a raw PCM buffer ('float' or 'int16') into mono float32."""
    if sample_format == "float":
        data = np.frombuffer(raw, dtype=np.float32)
    elif sample_format == "int16":
        data = np.frombuffer(raw, dtype=np.int16).astype(np.float32) / 32768.0
    else:
        return None
    if channels > 1:
        data = data[: len(data) - len(data) % channels].reshape(-1, channels).mean(axis=1)
    return data
