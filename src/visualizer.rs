//! Feeds the audio the player has just played through BandAnalyzer and
//! produces bar frames for the tray icon.

use std::time::{Duration, Instant};

use crate::app;
use crate::spectrum::{BANDS, BandAnalyzer, Levels};

const FPS: u64 = 15;
const NO_AUDIO_AFTER: Duration = Duration::from_millis(500); // idle wave if no audio this long

pub struct Visualizer {
    enabled: bool,
    analyzer: BandAnalyzer,
    last_audio: Option<Instant>,
    started: Instant,
    timer: slint::Timer,
}

impl Visualizer {
    pub fn new(enabled: bool) -> Self {
        Visualizer {
            enabled,
            analyzer: BandAnalyzer::new(),
            last_audio: None,
            started: Instant::now(),
            timer: slint::Timer::default(),
        }
    }

    pub fn set_enabled(&mut self, enabled: bool, playing: bool) -> bool {
        self.enabled = enabled;
        self.update_running(playing)
    }

    /// Start or stop with playback. Returns true when the static logo should
    /// be shown now.
    pub fn update_running(&mut self, playing: bool) -> bool {
        if self.enabled && playing {
            if !self.timer.running() {
                self.timer.start(slint::TimerMode::Repeated, Duration::from_millis(1000 / FPS), || {
                    app::call(|a| a.visualizer_tick())
                });
            }
            false
        } else {
            self.timer.stop();
            self.analyzer.reset();
            true
        }
    }

    /// One frame: four 0..1 bar levels.
    pub fn frame(&mut self, samples: Option<Vec<f32>>) -> Levels {
        let now = Instant::now();
        if let Some(samples) = samples.filter(|s| !s.is_empty()) {
            self.analyzer.push(&samples);
            self.last_audio = Some(now);
        }
        if self.last_audio.is_none_or(|t| now - t > NO_AUDIO_AFTER) {
            // Connecting / buffering: a slow ripple shows the app is working.
            let t = (now - self.started).as_secs_f64();
            let mut levels = [0.0; BANDS];
            for (i, level) in levels.iter_mut().enumerate() {
                let phase = 2.0 * std::f64::consts::PI * 0.7 * t - i as f64 * 0.9;
                *level = 0.2 + 0.25 * (1.0 + phase.sin()) / 2.0;
            }
            levels
        } else {
            self.analyzer.update()
        }
    }
}
