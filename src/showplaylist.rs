//! The archived show being heard: its time span, its songs, and song-by-song
//! navigation (previous / next song, skip by minutes) for the window's
//! timeline and the desktop media controls.

use std::time::Duration;

use chrono::TimeDelta;

use crate::api::{Api, api_url};
use crate::app::{self, Event};
use crate::archive::iso;
use crate::rt;
use crate::tracks::{Show, Time, Track, next_song_start, now, parse_plays, previous_song_start, results, show_span};

const FOLLOW: Duration = Duration::from_secs(5); // notice when playback carries on into the next show
pub const SKIP: TimeDelta = TimeDelta::minutes(15);
const PLAYS_LIMIT: usize = 200; // a 3-hour show has about 50

/// `ShowPlaylistChanged` fires when the show (span) or its song list changes.
#[derive(Default)]
pub struct ShowPlaylist {
    api: Api,
    pub show: Option<Show>,
    pub start: Option<Time>,
    pub end: Option<Time>,
    /// Oldest first, air breaks included.
    pub tracks: Vec<Track>,
    request: u64,
    timer: slint::Timer,
}

impl ShowPlaylist {
    pub fn new(api: Api) -> Self {
        ShowPlaylist { api, ..Default::default() }
    }

    pub fn start_following(&self) {
        self.timer.start(slint::TimerMode::Repeated, FOLLOW, || app::call(|a| a.follow_show()));
    }

    pub fn active(&self) -> bool {
        self.start.is_some()
    }

    // --- navigation (targets for the player to seek to) -----------------------

    pub fn previous_song(&self, when: Time) -> Time {
        previous_song_start(&self.tracks, when).or(self.start).unwrap_or(when)
    }

    pub fn next_song(&self, when: Time) -> Option<Time> {
        next_song_start(&self.tracks, when).or_else(|| {
            // On into the next show.
            self.end.filter(|end| *end - when > TimeDelta::seconds(1))
        })
    }

    pub fn skip(&self, when: Time, delta: TimeDelta) -> Time {
        (when + delta).min(now() - TimeDelta::minutes(1))
    }

    // --- following the player ------------------------------------------------

    pub fn follow(&mut self, when: Option<Time>, shows: &[Show]) {
        let span = when.and_then(|when| show_span(shows, when, now()));
        let Some((show, start, end)) = span else {
            if self.start.is_some() {
                self.show = None;
                self.start = None;
                self.end = None;
                self.tracks.clear();
                self.request += 1;
                app::emit(Event::ShowPlaylistChanged);
            }
            return;
        };
        if (Some(start), Some(end)) == (self.start, self.end) && Some(&show) == self.show.as_ref() {
            return;
        }
        self.show = Some(show);
        self.start = Some(start);
        self.end = Some(end);
        self.tracks.clear();
        app::emit(Event::ShowPlaylistChanged);
        self.load(start, end);
    }

    fn load(&mut self, start: Time, end: Time) {
        self.request += 1;
        let (request, api) = (self.request, self.api.clone());
        let url = api_url(
            "/v2/plays/",
            &[
                ("limit", Some(PLAYS_LIMIT.to_string())),
                ("airdate_after", Some(iso(start))),
                ("airdate_before", Some(iso(end))),
            ],
        );
        rt::spawn_local(async move {
            let data = api.get_json(url).await;
            app::with(|a| a.showplaylist.borrow_mut().on_plays(request, data));
        });
    }

    fn on_plays(&mut self, request: u64, data: Option<serde_json::Value>) {
        let Some(data) = data.filter(|d| request == self.request && d.is_object()) else { return };
        match parse_plays(results(&data)) {
            Ok(tracks) => {
                log::info!("show playlist: {} plays", tracks.len());
                self.tracks = tracks;
                app::emit(Event::ShowPlaylistChanged);
            }
            Err(err) => log::warn!("unexpected plays response: {err}"),
        }
    }
}
