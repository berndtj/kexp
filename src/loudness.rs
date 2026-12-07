//! Slow loudness leveller: evens out the live stream and archived shows.
//!
//! Measured on KEXP's own streams: the live streams sit at about -16 dBFS RMS
//! (they are broadcast-processed), while archive recordings vary from about
//! -15 to -21 dBFS by show. A fixed trim would be wrong, so the leveller tracks
//! each source's long-term level and steers it towards TARGET_DB:
//!
//! - the level is a gated energy average over ~10 s, so pauses and quiet talk
//!   don't count and short peaks don't matter;
//! - gain moves at most SLEW_DB_PER_S, so changes are inaudible (no pumping);
//! - gain stays within MIN_GAIN_DB..MAX_GAIN_DB, so near-silence is never
//!   boosted into noise;
//! - after a source change it converges faster for the first few seconds.
//!
//! The player applies `gain_db` to a volume element.

pub const TARGET_DB: f64 = -16.0; // matches the live streams, which need no change
const GATE_DB: f64 = -40.0; // blocks quieter than this are ignored
pub const MIN_GAIN_DB: f64 = -6.0;
pub const MAX_GAIN_DB: f64 = 9.0;
const TIME_CONSTANT_S: f64 = 10.0;
const FAST_TIME_CONSTANT_S: f64 = 2.0;
const FAST_PERIOD_S: f64 = 4.0;
const SLEW_DB_PER_S: f64 = 1.0;
const FAST_SLEW_DB_PER_S: f64 = 4.0;

fn db(energy: f64) -> f64 {
    10.0 * (energy + 1e-12).log10()
}

pub struct Leveller {
    rate: f64,
    energy: Option<f64>,
    measured_s: f64,
    pub gain_db: f64,
}

impl Leveller {
    pub fn new(sample_rate: u32) -> Self {
        Leveller { rate: sample_rate as f64, energy: None, measured_s: 0.0, gain_db: 0.0 }
    }

    /// Call on a source change (live <-> archive, new show, seek).
    pub fn reset(&mut self) {
        self.energy = None;
        self.measured_s = 0.0;
        self.gain_db = 0.0;
    }

    pub fn level_db(&self) -> Option<f64> {
        self.energy.map(db)
    }

    /// Feed newly heard mono samples; returns the gain to apply, in dB.
    pub fn update(&mut self, samples: &[f32]) -> f64 {
        if samples.is_empty() {
            return self.gain_db;
        }
        let seconds = samples.len() as f64 / self.rate;
        let energy = samples.iter().map(|&s| (s as f64) * (s as f64)).sum::<f64>() / samples.len() as f64;
        let fast = self.measured_s < FAST_PERIOD_S;

        if db(energy) > GATE_DB {
            let tc = if fast { FAST_TIME_CONSTANT_S } else { TIME_CONSTANT_S };
            let alpha = 1.0 - (-seconds / tc).exp();
            self.energy = Some(match self.energy {
                None => energy,
                Some(e) => e + alpha * (energy - e),
            });
            self.measured_s += seconds;
        }

        if let Some(level) = self.level_db() {
            let wanted = (TARGET_DB - level).clamp(MIN_GAIN_DB, MAX_GAIN_DB);
            let step = if fast { FAST_SLEW_DB_PER_S } else { SLEW_DB_PER_S } * seconds;
            self.gain_db += (wanted - self.gain_db).clamp(-step, step);
        }
        self.gain_db
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const RATE: u32 = 22_050;
    const FRAME: usize = RATE as usize / 15;

    fn tone(db: f64, seconds: f64) -> Vec<f32> {
        let amplitude = 10f64.powf(db / 20.0) * 2f64.sqrt(); // sine RMS = amplitude / sqrt(2)
        (0..(RATE as f64 * seconds) as usize)
            .map(|i| (amplitude * (2.0 * std::f64::consts::PI * 440.0 * i as f64 / RATE as f64).sin()) as f32)
            .collect()
    }

    fn feed(leveller: &mut Leveller, samples: &[f32]) -> f64 {
        let mut gain = leveller.gain_db;
        for chunk in samples.as_chunks::<FRAME>().0 {
            gain = leveller.update(chunk);
        }
        gain
    }

    #[test]
    fn live_level_needs_no_change() {
        assert!(feed(&mut Leveller::new(RATE), &tone(TARGET_DB, 30.0)).abs() < 0.3);
    }

    #[test]
    fn quiet_archive_is_raised_to_target() {
        let gain = feed(&mut Leveller::new(RATE), &tone(-21.0, 30.0));
        assert!((gain - 5.0).abs() < 0.5, "{gain}");
    }

    #[test]
    fn gain_moves_slowly_after_settling() {
        let mut lev = Leveller::new(RATE);
        feed(&mut lev, &tone(-16.0, 10.0));
        let before = lev.gain_db;
        let gain = feed(&mut lev, &tone(-26.0, 1.0));
        assert!(gain - before <= 1.05);
    }

    #[test]
    fn gain_is_limited_and_silence_is_not_boosted() {
        assert!((feed(&mut Leveller::new(RATE), &tone(-35.0, 60.0)) - MAX_GAIN_DB).abs() < 0.1);
        assert_eq!(feed(&mut Leveller::new(RATE), &vec![0.0; RATE as usize * 10]), 0.0);
    }
}
