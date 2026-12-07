//! Turns raw audio samples into four bar heights (bass to treble).
//!
//! Each band is measured against its own running average (about 1.5 s), so a
//! bar rests near half height and jumps with beats and accents, whatever the
//! song's overall loudness. A band's average is never taken as more than
//! BAND_SPREAD_DB below the loudest band's, so spill-over from a strong band
//! does not light up a quiet one. Power is weighted by frequency first,
//! because music has far more energy in the bass than in the treble. Bars rise
//! quickly and fall more slowly, like a VU meter.

use std::sync::Arc;

use realfft::{RealFftPlanner, RealToComplex};

pub const SAMPLE_RATE: u32 = 22_050;
pub const FFT_SIZE: usize = 2048; // ~93 ms of audio per analysis
const BANDS_HZ: [(f64, f64); 4] = [(40.0, 160.0), (160.0, 640.0), (640.0, 2_560.0), (2_560.0, 9_000.0)];
pub const BANDS: usize = BANDS_HZ.len();

const RANGE_DB: f64 = 12.0; // full bar travel: average -6 dB (empty) to +6 dB (full)
const AVERAGE_RATE: f64 = 0.045; // per update; at 15 fps the average spans ~1.5 s
const BAND_SPREAD_DB: f64 = 9.0; // bands this far below the loudest one read as quiet
const SILENCE_DB: f64 = -60.0; // averages are never taken below this
const ATTACK: f64 = 0.7; // fraction of the gap closed per update when rising
const RELEASE: f64 = 0.35; // ... and when falling

pub type Levels = [f64; BANDS];

pub struct BandAnalyzer {
    fft: Arc<dyn RealToComplex<f32>>,
    window: Vec<f32>,
    tilt: Vec<f64>, // +3 dB/octave: flattens a typical music spectrum
    bands: Vec<std::ops::Range<usize>>,
    samples: Vec<f32>,
    average: Option<Levels>, // dB, per band
    pub levels: Levels,
}

impl Default for BandAnalyzer {
    fn default() -> Self {
        Self::new()
    }
}

impl BandAnalyzer {
    pub fn new() -> Self {
        let fft = RealFftPlanner::<f32>::new().plan_fft_forward(FFT_SIZE);
        // numpy.hanning: symmetric window.
        let window = (0..FFT_SIZE)
            .map(|n| {
                let x = 2.0 * std::f64::consts::PI * n as f64 / (FFT_SIZE - 1) as f64;
                (0.5 - 0.5 * x.cos()) as f32
            })
            .collect();
        let bins = FFT_SIZE / 2 + 1;
        let freq = |k: usize| k as f64 * SAMPLE_RATE as f64 / FFT_SIZE as f64;
        let tilt = (0..bins).map(freq).collect();
        let bands = BANDS_HZ
            .iter()
            .map(|&(lo, hi)| {
                let first = (0..bins).find(|&k| freq(k) >= lo).unwrap_or(bins);
                let end = (0..bins).find(|&k| freq(k) >= hi).unwrap_or(bins);
                first..end
            })
            .collect();
        BandAnalyzer {
            fft,
            window,
            tilt,
            bands,
            samples: vec![0.0; FFT_SIZE],
            average: None,
            levels: [0.0; BANDS],
        }
    }

    pub fn reset(&mut self) {
        self.samples = vec![0.0; FFT_SIZE];
        self.average = None;
        self.levels = [0.0; BANDS];
    }

    /// Append mono float samples, keeping the most recent FFT_SIZE.
    pub fn push(&mut self, samples: &[f32]) {
        let n = samples.len();
        if n >= FFT_SIZE {
            self.samples.copy_from_slice(&samples[n - FFT_SIZE..]);
        } else if n > 0 {
            self.samples.drain(..n);
            self.samples.extend_from_slice(samples);
        }
    }

    /// Analyse the latest samples; returns levels in 0..1, one per band.
    pub fn update(&mut self) -> Levels {
        let mut input: Vec<f32> = self.samples.iter().zip(&self.window).map(|(s, w)| s * w).collect();
        let mut spectrum = self.fft.make_output_vec();
        self.fft.process(&mut input, &mut spectrum).expect("FFT sizes match");

        let mut db = [0.0; BANDS];
        for (b, range) in self.bands.iter().enumerate() {
            let energy = if range.is_empty() {
                0.0
            } else {
                range.clone().map(|k| spectrum[k].norm_sqr() as f64 * self.tilt[k]).sum::<f64>()
                    / range.len() as f64
            };
            db[b] = (10.0 * (energy + 1e-12).log10()).max(SILENCE_DB);
        }

        let average = self.average.get_or_insert(db);
        for b in 0..BANDS {
            average[b] += (db[b] - average[b]) * AVERAGE_RATE;
        }
        let loudest = average.iter().cloned().fold(f64::MIN, f64::max);
        for b in 0..BANDS {
            let reference = average[b].max(loudest - BAND_SPREAD_DB);
            let mut target = (0.5 + (db[b] - reference) / RANGE_DB).clamp(0.0, 1.0);
            if loudest <= SILENCE_DB {
                target = 0.0; // true silence: bars down, not at half height
            }
            let rate = if target > self.levels[b] { ATTACK } else { RELEASE };
            self.levels[b] += (target - self.levels[b]) * rate;
        }
        self.levels
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const STEP: usize = SAMPLE_RATE as usize / 15;

    fn tone(freq: f64, seconds: f64, amplitude: f64) -> Vec<f32> {
        (0..(SAMPLE_RATE as f64 * seconds) as usize)
            .map(|i| (amplitude * (2.0 * std::f64::consts::PI * freq * i as f64 / SAMPLE_RATE as f64).sin()) as f32)
            .collect()
    }

    fn play(a: &mut BandAnalyzer, samples: &[f32]) -> Levels {
        let mut levels = a.levels;
        for chunk in samples.as_chunks::<STEP>().0 {
            a.push(chunk);
            levels = a.update();
        }
        levels
    }

    fn argmax(levels: &Levels) -> usize {
        (0..BANDS).max_by(|&a, &b| levels[a].total_cmp(&levels[b])).unwrap()
    }

    #[test]
    fn tone_lights_its_band() {
        for (freq, band) in [(80.0, 0), (400.0, 1), (1500.0, 2), (5000.0, 3)] {
            let levels = play(&mut BandAnalyzer::new(), &tone(freq, 0.5, 0.5));
            assert_eq!(argmax(&levels), band, "{freq} Hz: {levels:?}");
        }
    }

    #[test]
    fn held_tone_rests_mid_height_and_others_stay_quiet() {
        let levels = play(&mut BandAnalyzer::new(), &tone(400.0, 4.0, 0.5));
        assert!(0.35 < levels[1] && levels[1] < 0.65, "{levels:?}");
        assert!([levels[0], levels[2], levels[3]].iter().all(|&v| v < 0.2), "{levels:?}");
    }

    #[test]
    fn sudden_loud_note_jumps_to_the_top() {
        let mut a = BandAnalyzer::new();
        play(&mut a, &tone(80.0, 3.0, 0.05));
        assert!(play(&mut a, &tone(80.0, 0.2, 0.5))[0] > 0.9);
    }

    #[test]
    fn bars_fall_when_it_gets_quieter() {
        let mut a = BandAnalyzer::new();
        play(&mut a, &tone(80.0, 3.0, 0.5));
        assert!(play(&mut a, &tone(80.0, 0.3, 0.05))[0] < 0.1);
    }

    #[test]
    fn silence_stays_down() {
        let levels = play(&mut BandAnalyzer::new(), &vec![0.0; FFT_SIZE * 4]);
        assert!(levels.iter().all(|&v| v == 0.0));
    }
}
