"""Slow loudness leveller: evens out the live stream and archived shows.

Measured on KEXP's own streams: the live streams sit at about -16 dBFS RMS
(they are broadcast-processed), while archive recordings vary from about
-15 to -21 dBFS by show. A fixed trim would be wrong, so the leveller tracks
each source's long-term level and steers it towards TARGET_DB:

- the level is a gated energy average over ~10 s, so pauses and quiet talk
  don't count and short peaks don't matter;
- gain moves at most SLEW_DB_PER_S, so changes are inaudible (no pumping);
- gain stays within MIN_GAIN_DB..MAX_GAIN_DB, so near-silence is never
  boosted into noise;
- after a source change it converges faster for the first few seconds.

No Qt or GStreamer here; the player applies `gain_db` to a volume element.
"""

import numpy as np

TARGET_DB = -16.0  # matches the live streams, which need no change
GATE_DB = -40.0  # blocks quieter than this are ignored
MIN_GAIN_DB, MAX_GAIN_DB = -6.0, 9.0
TIME_CONSTANT_S = 10.0
FAST_TIME_CONSTANT_S = 2.0
FAST_PERIOD_S = 4.0
SLEW_DB_PER_S = 1.0
FAST_SLEW_DB_PER_S = 4.0


class Leveller:
    def __init__(self, sample_rate: int) -> None:
        self._rate = sample_rate
        self.reset()

    def reset(self) -> None:
        """Call on a source change (live <-> archive, new show, seek)."""
        self._energy: float | None = None
        self._measured_s = 0.0
        self.gain_db = 0.0

    @property
    def level_db(self) -> float | None:
        return None if self._energy is None else 10 * np.log10(self._energy + 1e-12)

    def update(self, samples: np.ndarray) -> float:
        """Feed newly heard mono samples; returns the gain to apply, in dB."""
        if len(samples) == 0:
            return self.gain_db
        seconds = len(samples) / self._rate
        energy = float(np.mean(samples.astype(np.float64) ** 2))
        fast = self._measured_s < FAST_PERIOD_S

        if 10 * np.log10(energy + 1e-12) > GATE_DB:
            tc = FAST_TIME_CONSTANT_S if fast else TIME_CONSTANT_S
            alpha = 1 - np.exp(-seconds / tc)
            self._energy = (
                energy if self._energy is None else self._energy + alpha * (energy - self._energy)
            )
            self._measured_s += seconds

        if self._energy is not None:
            wanted = float(np.clip(TARGET_DB - self.level_db, MIN_GAIN_DB, MAX_GAIN_DB))
            step = (FAST_SLEW_DB_PER_S if fast else SLEW_DB_PER_S) * seconds
            self.gain_db += float(np.clip(wanted - self.gain_db, -step, step))
        return self.gain_db
