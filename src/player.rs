//! Playback of the KEXP live stream and archived shows, on GStreamer.
//!
//! Signal chain:
//!
//! ```text
//! playbin (HTTP, buffering, decoding)
//!   -> audioconvert/resample to 44.1 kHz float stereo
//!   -> tap (copies what is about to be heard, for the bars and the leveller)
//!   -> leveller volume -> 3-band EQ -> compressor -> limiter
//!   -> PipeWire (or the chosen output device)
//! ```
//!
//! Live: `stop()` drops the connection rather than pausing, so Play always
//! starts at the current broadcast instead of a stale buffer.
//!
//! Archive: the player tracks the *air time* being heard. GStreamer seeks
//! within KEXP's 3-hour archive files directly. Stopping remembers the air
//! time and Play resumes there. At the end of a block, the next one is looked
//! up from the air time, so a show plays straight through block boundaries.
//!
//! GStreamer's bus messages are forwarded to the UI thread, so every handler
//! here runs there.

use std::collections::VecDeque;
use std::str::FromStr;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use chrono::TimeDelta;
use gstreamer as gst;
use gst::prelude::*;

use crate::app::{self, Event};
use crate::archive::{self, Resolved};
use crate::loudness::Leveller;
use crate::spectrum::SAMPLE_RATE as TAP_OUT_RATE;
use crate::tracks::{Show, Time};
use crate::{APP_NAME, ICON_NAME, api::Api, rt};

/// quality key, menu label, live stream URL.
pub const STREAMS: &[(&str, &str, &str)] = &[
    ("high", "High quality (AAC 160 kbps)", "https://kexp.streamguys1.com/kexp160.aac"),
    ("standard", "Standard (MP3 128 kbps)", "https://kexp-mp3-128.streamguys1.com/kexp128.mp3"),
];
const DEFAULT_QUALITY: &str = "high";

/// sound key, menu label, EQ gains in dB at ~100 Hz / 1.1 kHz / 11 kHz, compress.
pub const SOUNDS: &[(&str, &str, [f64; 3], bool)] = &[
    ("normal", "Normal", [0.0, 0.0, 0.0], false),
    ("bass", "More bass", [5.0, 0.0, 0.0], false),
    ("bright", "Brighter", [0.0, 0.0, 4.0], false),
    ("voice", "Clearer voices", [-3.0, 3.0, 1.0], false),
    ("night", "Late night (softer peaks)", [-3.0, 0.0, 0.0], true),
];
const DEFAULT_SOUND: &str = "normal";

pub fn stream_label(quality: &str) -> &'static str {
    STREAMS.iter().find(|s| s.0 == quality).map_or("", |s| s.1)
}

const PIPELINE_RATE: u32 = 44_100;
const BUFFER_SECONDS: u64 = 4; // network buffer; rides out short Wi-Fi drops
const MIN_RETRY_MS: u64 = 2_000;
const MAX_RETRY_MS: u64 = 60_000;
const MIN_BLOCK_S: u64 = 5; // an archive block "ending" sooner than this is a failure
const TICK: Duration = Duration::from_millis(66); // ~15 fps: feeds the leveller and the visualizer
const LIMITER_ABOVE_DB: f64 = 0.5; // the limiter only runs while the leveller boosts

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Status {
    Stopped,
    Connecting,
    Buffering,
    Playing,
    Reconnecting,
}

impl std::fmt::Display for Status {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Status::Stopped => "Stopped",
            Status::Connecting => "Connecting…",
            Status::Buffering => "Buffering…",
            Status::Playing => "Playing",
            Status::Reconnecting => "Reconnecting…",
        })
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Output {
    /// "" = system default.
    pub key: String,
    pub name: String,
}

/// Map a 0-100 volume slider to linear gain so steps sound even.
pub fn perceptual_to_linear(percent: i32) -> f64 {
    let p = percent.clamp(0, 100) as f64 / 100.0;
    p.powi(3)
}

/// Mono 22 kHz audio stamped with its stream time (ns).
type Heard = Arc<Mutex<VecDeque<(u64, Vec<f32>)>>>;
const HEARD_MAX: usize = 600;

pub struct Player {
    api: Api,
    pipe: gst::Element,
    level_el: gst::Element,
    eq: gst::Element,
    compressor: gst::Element,
    limiter: gst::Element,
    monitor: gst::DeviceMonitor,

    wanted: bool,
    status: Status,
    retry_ms: u64,
    in_outage: bool,
    retry: slint::Timer,
    tick_timer: slint::Timer,

    // Archive state. `show` is None while live.
    show: Option<Show>,
    resume_at: Option<Time>,
    file_start: Option<Time>, // air time at position 0 of the file
    pending_seek_s: Option<f64>,
    seeking_to: Option<Time>, // in-file seek not finished yet
    request: u64,

    buffering: bool,
    heard: Heard,
    min_pts: u64,
    for_visualizer: Vec<Vec<f32>>,
    leveller: Leveller,

    quality: String,
    sound: String,
    leveling: bool,
    output: String,
    sink_dirty: bool,
    on_fallback: bool, // chosen output missing; using the default
    volume: i32,
    muted: Option<bool>,
}

fn element(bin: &gst::Bin, name: &str) -> gst::Element {
    bin.by_name(name).unwrap_or_else(|| panic!("filter element {name}"))
}

impl Player {
    pub fn new(api: Api, quality: &str, volume: i32, muted: bool, sound: &str, leveling: bool, output: &str) -> Self {
        let pipe = gst::ElementFactory::make("playbin").name("kexp-player").build().expect("GStreamer playbin");
        pipe.set_property_from_str("flags", "audio");
        pipe.set_property("buffer-duration", (BUFFER_SECONDS * 1_000_000_000) as i64);
        let filter = gst::parse::bin_from_description(
            &format!(
                "audioconvert ! audioresample ! audio/x-raw,format=F32LE,rate={PIPELINE_RATE},channels=2 ! \
                 identity name=tap ! volume name=leveller ! equalizer-3bands name=eq ! \
                 audiodynamic name=compressor ! rglimiter name=limiter ! audioconvert"
            ),
            true,
        )
        .expect("GStreamer audio filter (gst-plugins-base/good)");
        let level_el = element(&filter, "leveller");
        let eq = element(&filter, "eq");
        let compressor = element(&filter, "compressor");
        compressor.set_property_from_str("mode", "compressor");
        compressor.set_property_from_str("characteristics", "soft-knee");
        compressor.set_property("threshold", 0.25f32);
        compressor.set_property("ratio", 0.5f32);
        let limiter = element(&filter, "limiter");
        limiter.set_property("enabled", false);

        let heard: Heard = Arc::default();
        let tap_heard = heard.clone();
        let tap = element(&filter, "tap").static_pad("src").expect("tap pad");
        tap.add_probe(gst::PadProbeType::BUFFER, move |_pad, info| {
            // Streaming thread: keep a mono 22 kHz copy, stamped with its time.
            if let Some(buffer) = info.buffer()
                && let Ok(map) = buffer.map_readable()
            {
                let mono: Vec<f32> = map
                    .as_slice()
                    .as_chunks::<16>().0.iter() // 2 channels x 2:1, 4 bytes each
                    .map(|frame| {
                        let s = |i: usize| f32::from_le_bytes(frame[i * 4..i * 4 + 4].try_into().unwrap());
                        (s(0) + s(1) + s(2) + s(3)) / 4.0
                    })
                    .collect();
                let pts = buffer.pts().map_or(0, |t| t.nseconds());
                let mut heard = tap_heard.lock().unwrap();
                if heard.len() >= HEARD_MAX {
                    heard.pop_front();
                }
                heard.push_back((pts, mono));
            }
            gst::PadProbeReturn::Ok
        });
        pipe.set_property("audio-filter", &filter);

        let bus = pipe.bus().expect("pipeline bus");
        std::thread::Builder::new()
            .name("kexp-gst-bus".into())
            .spawn(move || {
                for message in bus.iter_timed(gst::ClockTime::NONE) {
                    rt::on_ui_thread(move || app::call(|a| a.player.borrow_mut().on_message(&message)));
                }
            })
            .expect("bus thread");

        let monitor = gst::DeviceMonitor::new();
        monitor.add_filter(Some("Audio/Sink"), None);
        let monitor_bus = monitor.bus();
        std::thread::Builder::new()
            .name("kexp-devices".into())
            .spawn(move || {
                for message in monitor_bus.iter_timed(gst::ClockTime::NONE) {
                    rt::on_ui_thread(move || app::call(|a| a.player.borrow_mut().on_device_message(&message)));
                }
            })
            .expect("device thread");
        if let Err(err) = monitor.start() {
            log::warn!("could not list audio outputs: {err}");
        }

        let quality = if STREAMS.iter().any(|s| s.0 == quality) { quality } else { DEFAULT_QUALITY };
        let sound = if SOUNDS.iter().any(|s| s.0 == sound) { sound } else { DEFAULT_SOUND };
        let mut player = Player {
            api,
            pipe,
            level_el,
            eq,
            compressor,
            limiter,
            monitor,
            wanted: false,
            status: Status::Stopped,
            retry_ms: MIN_RETRY_MS,
            in_outage: false,
            retry: slint::Timer::default(),
            tick_timer: slint::Timer::default(),
            show: None,
            resume_at: None,
            file_start: None,
            pending_seek_s: None,
            seeking_to: None,
            request: 0,
            buffering: false,
            heard,
            min_pts: 0,
            for_visualizer: Vec::new(),
            leveller: Leveller::new(TAP_OUT_RATE),
            quality: quality.into(),
            sound: sound.into(),
            leveling,
            output: output.into(),
            sink_dirty: true,
            on_fallback: false,
            volume: -1,
            muted: None,
        };
        player.set_volume(volume);
        player.set_muted(muted);
        player.apply_sound();
        player
    }

    fn make_sink(&mut self) -> Option<gst::Element> {
        let mut sink = None;
        self.on_fallback = !self.output.is_empty();
        if !self.output.is_empty() {
            match self.monitor.devices().into_iter().find(|d| device_key(d) == self.output) {
                Some(device) => {
                    sink = device.create_element(None).ok();
                    self.on_fallback = sink.is_none();
                }
                None => log::warn!("output {} not found; using the default", self.output),
            }
        }
        // pulsesink (served by pipewire-pulse) rather than pipewiresink:
        // pipewiresink 1.6 can deadlock on a flushing seek right after
        // preroll, which is how archive playback starts.
        let sink = sink
            .or_else(|| gst::ElementFactory::make("pulsesink").property("client-name", APP_NAME).build().ok())
            .or_else(|| gst::ElementFactory::make("pipewiresink").build().ok())
            .or_else(|| gst::ElementFactory::make("autoaudiosink").build().ok())?;
        // Shows up as "KEXP" with its icon in Plasma's volume control.
        let props = match sink.factory().map(|f| f.name()).as_deref() {
            Some("pulsesink") => Some(format!(
                "props, media.role=(string)music, application.name=(string){APP_NAME}, \
                 application.icon_name=(string){ICON_NAME}, media.name=(string){APP_NAME}"
            )),
            Some("pipewiresink") => Some(format!(
                "props, media.role=(string)Music, application.name=(string){APP_NAME}, \
                 application.icon-name=(string){ICON_NAME}, media.name=(string){APP_NAME}"
            )),
            _ => None,
        };
        if let Some(Ok(props)) = props.map(|p| gst::Structure::from_str(&p)) {
            sink.set_property("stream-properties", props);
        }
        Some(sink)
    }

    // --- public API ----------------------------------------------------------

    pub fn is_playing(&self) -> bool {
        self.wanted
    }
    pub fn status(&self) -> Status {
        self.status
    }
    pub fn quality(&self) -> &str {
        &self.quality
    }
    pub fn sound(&self) -> &str {
        &self.sound
    }
    pub fn leveling(&self) -> bool {
        self.leveling
    }
    pub fn volume(&self) -> i32 {
        self.volume
    }
    pub fn muted(&self) -> bool {
        self.muted.unwrap_or(false)
    }
    pub fn output(&self) -> &str {
        &self.output
    }
    pub fn is_live(&self) -> bool {
        self.show.is_none()
    }
    pub fn archive_show(&self) -> Option<&Show> {
        self.show.as_ref()
    }

    pub fn outputs(&self) -> Vec<Output> {
        let mut devices: Vec<Output> = self
            .monitor
            .devices()
            .into_iter()
            .map(|d| Output { key: device_key(&d), name: d.display_name().to_string() })
            .collect();
        devices.sort_by_key(|o| o.name.to_lowercase());
        let mut outputs = vec![Output { key: String::new(), name: "System default".into() }];
        outputs.extend(devices);
        outputs
    }

    fn position_ns(&self) -> Option<u64> {
        self.pipe.query_position::<gst::ClockTime>().map(|t| t.nseconds())
    }

    /// When the audio being heard was broadcast; None while live.
    pub fn airtime(&self) -> Option<Time> {
        self.show.as_ref()?;
        if self.seeking_to.is_some() {
            return self.seeking_to;
        }
        if let (Some(start), None) = (self.file_start, self.pending_seek_s)
            && let Some(position) = self.position_ns()
        {
            return Some(start + TimeDelta::microseconds((position / 1000) as i64));
        }
        self.resume_at
    }

    pub fn play(&mut self) {
        self.retry_ms = MIN_RETRY_MS;
        self.in_outage = false;
        self.start();
    }

    pub fn play_live(&mut self) {
        if self.show.is_some() {
            self.halt(false);
            self.show = None;
            self.resume_at = None;
            self.leveller.reset();
            app::emit(Event::SourceChanged);
        }
        self.play();
    }

    pub fn play_archive(&mut self, show: Show, at: Option<Time>) {
        let Some(start) = show.start else { return };
        self.halt(false);
        self.show = Some(show);
        self.resume_at = Some(at.unwrap_or(start));
        self.leveller.reset();
        app::emit(Event::SourceChanged);
        self.play();
    }

    /// Archive: jump to an air time (within the show or beyond).
    pub fn seek_to(&mut self, when: Time) {
        if self.show.is_none() {
            return;
        }
        if !self.wanted {
            self.resume_at = Some(when);
            app::emit(Event::PositionJumped);
            return;
        }
        let offset = self.file_start.map_or(-1.0, |start| (when - start).as_seconds_f64());
        let duration = self.pipe.query_duration::<gst::ClockTime>().map(|d| d.seconds_f64());
        let in_file = self.pending_seek_s.is_none()
            && offset >= 0.0
            && duration.is_some_and(|d| offset < d - 10.0);
        if in_file {
            let target = (offset * 1e9) as u64;
            self.flush_heard(target);
            self.seeking_to = Some(when);
            let flags = gst::SeekFlags::FLUSH | gst::SeekFlags::KEY_UNIT;
            if let Err(err) = self.pipe.seek_simple(flags, gst::ClockTime::from_nseconds(target)) {
                log::warn!("seek failed: {err}");
                self.seeking_to = None;
            }
        } else {
            // Another 3-hour block: look it up.
            self.halt(true);
            self.resume_at = Some(when);
            self.start();
        }
        app::emit(Event::PositionJumped);
    }

    pub fn stop(&mut self) {
        self.halt(false);
        self.set_status(Status::Stopped);
    }

    pub fn toggle(&mut self) {
        if self.wanted { self.stop() } else { self.play() }
    }

    pub fn set_quality(&mut self, quality: &str) {
        let quality = if STREAMS.iter().any(|s| s.0 == quality) { quality } else { DEFAULT_QUALITY };
        if quality == self.quality {
            return;
        }
        self.quality = quality.into();
        app::emit(Event::Quality);
        if self.wanted && self.is_live() {
            self.play();
        }
    }

    pub fn set_volume(&mut self, percent: i32) {
        let percent = percent.clamp(0, 100);
        if percent != self.volume {
            self.volume = percent;
            self.pipe.set_property("volume", perceptual_to_linear(percent));
            app::emit(Event::Volume);
        }
    }

    pub fn set_muted(&mut self, muted: bool) {
        if Some(muted) != self.muted {
            self.muted = Some(muted);
            self.pipe.set_property("mute", muted);
            app::emit(Event::Muted);
        }
    }

    pub fn set_sound(&mut self, sound: &str) {
        let sound = if SOUNDS.iter().any(|s| s.0 == sound) { sound } else { DEFAULT_SOUND };
        if sound != self.sound {
            self.sound = sound.into();
            self.apply_sound();
            app::emit(Event::Sound);
        }
    }

    pub fn set_leveling(&mut self, on: bool) {
        if on != self.leveling {
            self.leveling = on;
            if !on {
                self.set_level_gain(0.0);
            }
            app::emit(Event::Leveling);
        }
    }

    pub fn set_output(&mut self, key: &str) {
        if key == self.output {
            return;
        }
        self.output = key.into();
        self.sink_dirty = true;
        app::emit(Event::Output);
        if self.wanted {
            // The sink can only change while stopped.
            self.halt(true);
            self.start();
        }
    }

    /// Mono 22 kHz samples heard since the last call (for the visualizer).
    pub fn take_audio(&mut self) -> Option<Vec<f32>> {
        if self.for_visualizer.is_empty() {
            return None;
        }
        Some(std::mem::take(&mut self.for_visualizer).concat())
    }

    // --- internals ---------------------------------------------------------

    fn apply_sound(&self) {
        let (_, _, gains, compress) = SOUNDS.iter().find(|s| s.0 == self.sound).copied().unwrap_or(SOUNDS[0]);
        for (band, gain) in gains.iter().enumerate() {
            self.eq.set_property(&format!("band{band}"), gain);
        }
        self.compressor.set_property("ratio", if compress { 0.5f32 } else { 1.0f32 });
    }

    fn set_level_gain(&self, gain_db: f64) {
        self.level_el.set_property("volume", 10f64.powf(gain_db / 20.0));
        self.limiter.set_property("enabled", gain_db > LIMITER_ABOVE_DB);
    }

    fn flush_heard(&mut self, min_pts: u64) {
        self.heard.lock().unwrap().clear();
        self.for_visualizer.clear();
        self.min_pts = min_pts;
    }

    /// Move audio that has now been heard to the leveller and visualizer.
    pub fn tick(&mut self) {
        let Some(position) = self.position_ns() else { return };
        let mut fresh = Vec::new();
        {
            let mut heard = self.heard.lock().unwrap();
            while heard.front().is_some_and(|(pts, _)| *pts <= position) {
                let (pts, samples) = heard.pop_front().unwrap();
                if pts >= self.min_pts {
                    fresh.extend(samples);
                }
            }
        }
        if fresh.is_empty() {
            return;
        }
        if self.leveling {
            let gain = self.leveller.update(&fresh);
            self.set_level_gain(gain);
        }
        self.for_visualizer.push(fresh);
        let excess = self.for_visualizer.len().saturating_sub(30); // never hoard if nobody reads
        self.for_visualizer.drain(..excess);
    }

    /// Stop audio and networking, remembering the archive position.
    fn halt(&mut self, keep_wanted: bool) {
        self.hold_position();
        if !keep_wanted {
            self.wanted = false;
        }
        self.retry.stop();
        self.request += 1;
        self.tick_timer.stop();
        let _ = self.pipe.set_state(gst::State::Null);
        self.flush_heard(0);
    }

    fn hold_position(&mut self) {
        if self.show.is_some() && self.file_start.is_some() {
            self.resume_at = self.airtime();
        }
        self.file_start = None;
        self.pending_seek_s = None;
        self.seeking_to = None;
    }

    fn start(&mut self) {
        self.wanted = true;
        self.retry.stop();
        self.set_status(Status::Connecting);
        let Some(when) = self.resume_at.filter(|_| self.show.is_some()) else {
            let url = STREAMS.iter().find(|s| s.0 == self.quality).map_or(STREAMS[0].2, |s| s.2);
            let url = match crate::api::test_server() {
                Some(server) => format!("{server}/stream/{}", self.quality),
                None => url.to_string(),
            };
            self.open(&url, None, None);
            return;
        };
        self.request += 1;
        let (request, api) = (self.request, self.api.clone());
        rt::spawn_local(async move {
            let resolved = archive::resolve(&api, when).await;
            app::with(|a| a.player.borrow_mut().on_resolved(request, when, resolved));
        });
    }

    fn on_resolved(&mut self, request: u64, when: Time, resolved: Resolved) {
        if request != self.request || !self.wanted {
            return;
        }
        match resolved {
            Resolved::Unreachable => self.schedule_reconnect("could not reach the KEXP archive"),
            Resolved::Missing => {
                log::info!("{} is not in the archive", archive::iso(when));
                self.wanted = false;
                self.set_status(Status::Stopped);
                app::emit(Event::ArchiveUnavailable(when));
            }
            Resolved::Found(url, offset) => {
                let file_start = when - TimeDelta::milliseconds((offset * 1000.0) as i64);
                self.open(&url, Some(file_start), Some(offset));
            }
        }
    }

    fn open(&mut self, url: &str, file_start: Option<Time>, seek_s: Option<f64>) {
        match seek_s {
            Some(s) if s > 0.0 => log::info!("opening {url} at {s:.0} s"),
            _ => log::info!("opening {url}"),
        }
        let _ = self.pipe.set_state(gst::State::Null);
        if self.sink_dirty {
            if let Some(sink) = self.make_sink() {
                self.pipe.set_property("audio-sink", &sink);
            }
            self.sink_dirty = false;
        }
        let seek_s = seek_s.filter(|s| *s > 0.0);
        self.flush_heard((seek_s.unwrap_or(0.0) * 1e9) as u64);
        self.file_start = file_start;
        self.pending_seek_s = seek_s;
        self.buffering = false;
        self.pipe.set_property("uri", url);
        // Preroll first; play once buffered (and, for the archive, once seeked).
        if let Err(err) = self.pipe.set_state(gst::State::Paused) {
            log::warn!("could not open the stream: {err}");
        }
        self.tick_timer.start(slint::TimerMode::Repeated, TICK, || app::call(|a| a.tick_audio()));
    }

    fn set_status(&mut self, status: Status) {
        if status != self.status {
            self.status = status;
            log::debug!("status: {status}");
            app::emit(Event::Status);
        }
    }

    fn go_playing_if_ready(&self) {
        if self.wanted && !self.buffering && self.pending_seek_s.is_none() {
            let _ = self.pipe.set_state(gst::State::Playing);
        }
    }

    fn on_message(&mut self, message: &gst::Message) {
        use gst::MessageView;
        if !self.wanted || self.retry.running() {
            return;
        }
        match message.view() {
            MessageView::Buffering(b) => {
                let buffering = b.percent() < 100;
                if buffering != self.buffering {
                    self.buffering = buffering;
                    if buffering {
                        let _ = self.pipe.set_state(gst::State::Paused);
                        self.set_status(Status::Buffering);
                    } else {
                        self.go_playing_if_ready();
                    }
                }
            }
            MessageView::AsyncDone(_) => {
                self.seeking_to = None;
                if let Some(seek_s) = self.pending_seek_s.take() {
                    let flags = gst::SeekFlags::FLUSH | gst::SeekFlags::KEY_UNIT;
                    let target = gst::ClockTime::from_nseconds((seek_s * 1e9) as u64);
                    if let Err(err) = self.pipe.seek_simple(flags, target) {
                        log::warn!("seek failed: {err}");
                    }
                }
                self.go_playing_if_ready();
            }
            MessageView::StateChanged(s) if message.src() == Some(self.pipe.upcast_ref()) => {
                if s.current() == gst::State::Playing {
                    self.retry_ms = MIN_RETRY_MS;
                    self.in_outage = false;
                    self.set_status(Status::Playing);
                }
            }
            MessageView::Eos(_) => {
                let position = self.position_ns().unwrap_or(0);
                if self.show.is_some() && position > MIN_BLOCK_S * 1_000_000_000 {
                    log::info!("archive block ended; continuing");
                    self.halt(true);
                    self.start();
                } else {
                    self.schedule_reconnect("stream ended");
                }
            }
            MessageView::Error(e) => {
                log::debug!("gstreamer: {:?}", e.debug());
                self.schedule_reconnect(&e.error().to_string());
            }
            _ => {}
        }
    }

    fn on_device_message(&mut self, message: &gst::Message) {
        use gst::MessageView;
        let added = match message.view() {
            MessageView::DeviceAdded(d) => Some(d.device()),
            MessageView::DeviceRemoved(_) => None,
            _ => return,
        };
        self.sink_dirty = true; // the next connection picks the device afresh
        app::emit(Event::Outputs);
        let returned = added.is_some_and(|d| self.on_fallback && self.wanted && device_key(&d) == self.output);
        if returned {
            log::info!("chosen output is back; switching to it");
            self.halt(true);
            self.start();
        }
    }

    fn schedule_reconnect(&mut self, reason: &str) {
        if self.retry.running() {
            return;
        }
        log::warn!("{reason}; reconnecting in {:.0}s", self.retry_ms as f64 / 1000.0);
        self.halt(true);
        self.set_status(Status::Reconnecting);
        self.retry.start(slint::TimerMode::SingleShot, Duration::from_millis(self.retry_ms), || {
            app::call(|a| a.player.borrow_mut().start())
        });
        self.retry_ms = (self.retry_ms * 2).min(MAX_RETRY_MS);
        if !self.in_outage {
            self.in_outage = true;
            app::emit(Event::StreamLost(reason.to_string()));
        }
    }

    pub fn shutdown(&mut self) {
        self.halt(false);
        self.monitor.stop();
    }
}

fn device_key(device: &gst::Device) -> String {
    if let Some(props) = device.properties() {
        for field in ["node.name", "object.path", "device.name"] {
            if let Ok(value) = props.get::<String>(field)
                && !value.is_empty()
            {
                return value;
            }
        }
    }
    device.display_name().to_string()
}
