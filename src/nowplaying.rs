//! Polls the KEXP playlist API and downloads album artwork.
//!
//! Live, it asks for the latest play. For the archive, it asks for the latest
//! play before the air time being heard, so songs and notifications follow
//! the archive.

use std::path::{Path, PathBuf};
use std::time::Duration;

use crate::api::{Api, api_url};
use crate::app::{self, Event};
use crate::archive::iso;
use crate::config::cache_dir;
use crate::rt;
use crate::tracks::{Show, Time, Track, artwork_filename, parse_play, parse_show, results};

const POLL: Duration = Duration::from_secs(15);
const ART_CACHE_LIMIT: usize = 200;
const RECENT_PLAYS: usize = 15; // fetched per poll; air breaks are dropped from `recent`
const RECENT_SONGS: usize = 12;

/// `Changed` fires whenever anything shown changes; `TrackChanged` once per
/// new play, after its artwork is ready (or unavailable); `RecentChanged`
/// when the list of recent songs (newest first) changes.
pub struct NowPlaying {
    api: Api,
    timer: slint::Timer,
    busy: bool,
    generation: u64, // bumps on reset() to drop in-flight replies
    pub track: Option<Track>,
    pub show: Option<Show>,
    pub artwork_path: Option<PathBuf>,
    pub recent: Vec<Track>,
}

fn art_dir() -> PathBuf {
    cache_dir().join("artwork")
}

impl NowPlaying {
    pub fn new(api: Api) -> Self {
        NowPlaying {
            api,
            timer: slint::Timer::default(),
            busy: false,
            generation: 0,
            track: None,
            show: None,
            artwork_path: None,
            recent: Vec::new(),
        }
    }

    pub fn active(&self) -> bool {
        self.timer.running()
    }

    /// Poll only while someone is listening or looking.
    pub fn set_active(&mut self, active: bool, when: Option<Time>) {
        if active && !self.timer.running() {
            self.timer.start(slint::TimerMode::Repeated, POLL, || app::call(|a| a.refresh_nowplaying()));
            self.refresh(when);
        } else if !active && self.timer.running() {
            self.timer.stop();
        }
    }

    /// Forget the current song, e.g. after switching between live and archive.
    pub fn reset(&mut self, when: Option<Time>) {
        self.generation += 1;
        self.busy = false;
        self.track = None;
        self.show = None;
        self.artwork_path = None;
        self.recent.clear();
        app::emit(Event::NowPlayingChanged);
        app::emit(Event::RecentChanged);
        if self.active() {
            self.refresh(when);
        }
    }

    /// The archive position moved: look again now, keeping what is shown
    /// until the answer arrives (no flash of "Loading").
    pub fn jump(&mut self, when: Option<Time>) {
        self.generation += 1;
        self.busy = false;
        if self.active() {
            self.refresh(when);
        }
    }

    pub fn refresh(&mut self, when: Option<Time>) {
        if self.busy {
            return;
        }
        self.busy = true;
        let url = api_url(
            "/v2/plays/",
            &[("limit", Some(RECENT_PLAYS.to_string())), ("airdate_before", when.map(iso))],
        );
        let (api, generation) = (self.api.clone(), self.generation);
        rt::spawn_local(async move {
            let data = api.get_json(url).await;
            app::with(|a| a.nowplaying.borrow_mut().on_plays(generation, data));
        });
    }

    // --- request chain: plays -> (show) -> artwork -> emit -------------------

    fn current(&self, generation: u64) -> bool {
        generation == self.generation
    }

    fn on_plays(&mut self, generation: u64, data: Option<serde_json::Value>) {
        if !self.current(generation) {
            return;
        }
        let plays: Vec<Track> = match data.as_ref().map(|d| results(d).iter().map(parse_play).collect()) {
            Some(Ok(plays)) => plays,
            Some(Err(err)) => {
                log::warn!("unexpected plays response: {err}");
                Vec::new()
            }
            None => Vec::new(),
        };
        let recent: Vec<Track> = plays.iter().filter(|t| !t.airbreak).take(RECENT_SONGS).cloned().collect();
        if !plays.is_empty() && recent != self.recent {
            self.recent = recent;
            app::emit(Event::RecentChanged);
        }

        let Some(track) = plays.into_iter().next() else {
            self.busy = false;
            return;
        };
        if self.track.as_ref().is_some_and(|t| t.play_id == track.play_id) {
            self.busy = false;
            return;
        }
        match track.show_id {
            Some(show_id) if self.show.as_ref().is_none_or(|s| s.show_id != show_id) => {
                let api = self.api.clone();
                rt::spawn_local(async move {
                    let data = api.get_json(api_url(&format!("/v2/shows/{show_id}/"), &[])).await;
                    app::with(|a| a.nowplaying.borrow_mut().on_show(generation, track, data));
                });
            }
            _ => self.load_art(generation, track),
        }
    }

    fn on_show(&mut self, generation: u64, track: Track, data: Option<serde_json::Value>) {
        if !self.current(generation) {
            return;
        }
        if let Some(data) = data.filter(|d| d.is_object()) {
            match parse_show(&data) {
                Ok(show) => self.show = Some(show),
                Err(err) => log::warn!("unexpected show response: {err}"),
            }
        }
        self.load_art(generation, track);
    }

    fn load_art(&mut self, generation: u64, track: Track) {
        let url = [&track.image_url, &track.thumbnail_url]
            .into_iter()
            .find(|u| !u.is_empty())
            .cloned()
            .or_else(|| self.show.as_ref().map(|s| s.image_url.clone()).filter(|u| !u.is_empty()));
        let Some(url) = url else {
            self.finish(track, None);
            return;
        };
        let api = self.api.clone();
        rt::spawn_local(async move {
            let path = cached_artwork(&api, &url).await;
            app::with(|a| {
                let mut np = a.nowplaying.borrow_mut();
                if np.current(generation) {
                    np.finish(track, path);
                }
            });
        });
    }

    fn finish(&mut self, track: Track, path: Option<PathBuf>) {
        self.busy = false;
        log::info!("now playing: {} - {}", if track.artist.is_empty() { "-" } else { &track.artist }, track.title);
        self.track = Some(track.clone());
        self.artwork_path = path;
        app::emit(Event::NowPlayingChanged);
        app::emit(Event::TrackChanged(track));
    }
}

/// Small cover art for a list row, from the shared artwork cache.
pub async fn load_thumbnail(api: Api, track: Track) -> Option<PathBuf> {
    let url = [track.thumbnail_url, track.image_url].into_iter().find(|u| !u.is_empty())?;
    cached_artwork(&api, &url).await
}

/// The artwork's file in the cache, downloading it first if needed.
async fn cached_artwork(api: &Api, url: &str) -> Option<PathBuf> {
    let path = art_dir().join(artwork_filename(url));
    if path.is_file() {
        return Some(path);
    }
    let data = api.get(url.to_string()).await?;
    let valid = rt::run({
        let data = data.clone();
        async move { image::load_from_memory(&data).is_ok() }
    })
    .await;
    if !valid {
        log::warn!("artwork is not a readable image: {url}");
        return None;
    }
    let saved = (|| -> std::io::Result<()> {
        std::fs::create_dir_all(art_dir())?;
        std::fs::write(&path, &data)
    })();
    if let Err(err) = saved {
        log::warn!("could not cache artwork: {err}");
        return None;
    }
    prune_cache(&art_dir());
    Some(path)
}

fn prune_cache(dir: &Path) {
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    let mut files: Vec<(std::time::SystemTime, PathBuf)> = entries
        .flatten()
        .filter_map(|e| Some((e.metadata().ok()?.modified().ok()?, e.path())))
        .collect();
    files.sort_by_key(|f| std::cmp::Reverse(f.0));
    for (_, old) in files.into_iter().skip(ART_CACHE_LIMIT) {
        let _ = std::fs::remove_file(old);
    }
}
