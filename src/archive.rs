//! KEXP's two-week show archive: the list of shows, and where to stream from.

use std::time::Duration;

use chrono::{SecondsFormat, TimeDelta};

use crate::api::{Api, api_url};
use crate::app::{self, Event};
use crate::tracks::{Show, Time, now, parse_shows, parse_streaming_url, results};

const ARCHIVE_DAYS: i64 = 14;
const REFRESH: Duration = Duration::from_secs(30 * 60);

pub fn iso(t: Time) -> String {
    t.to_rfc3339_opts(SecondsFormat::Secs, false)
}

/// Where a moment of the archive can be streamed from.
pub enum Resolved {
    /// The archive file holding it, and how many seconds into the file it is.
    Found(String, f64),
    /// Not in the archive (too old, or not published yet).
    Missing,
    /// The API could not be reached.
    Unreachable,
}

pub struct Archive {
    api: Api,
    pub shows: Vec<Show>,
    timer: slint::Timer,
}

impl Archive {
    pub fn new(api: Api) -> Self {
        Archive { api, shows: Vec::new(), timer: slint::Timer::default() }
    }

    pub fn start(&self) {
        self.timer.start(slint::TimerMode::Repeated, REFRESH, || app::call(|a| a.archive.borrow().refresh()));
        self.refresh();
    }

    pub fn refresh(&self) {
        let now = now();
        let url = api_url(
            "/v2/shows/",
            &[
                ("limit", Some("500".into())),
                ("start_time_after", Some(iso(now - TimeDelta::days(ARCHIVE_DAYS)))),
                ("start_time_before", Some(iso(now))),
            ],
        );
        let api = self.api.clone();
        crate::rt::spawn_local(async move {
            let Some(data) = api.get_json(url).await else { return };
            match parse_shows(results(&data)) {
                Ok(shows) => app::call(|a| a.archive.borrow_mut().set_shows(shows)),
                Err(err) => log::warn!("unexpected shows response: {err}"),
            }
        });
    }

    fn set_shows(&mut self, shows: Vec<Show>) {
        if shows != self.shows {
            log::info!("archive: {} shows", shows.len());
            self.shows = shows;
            app::emit(Event::ShowsChanged);
        }
    }

    pub fn find(&self, show_id: i64) -> Option<Show> {
        self.shows.iter().find(|s| s.show_id == show_id).cloned()
    }
}

/// Find the archive file holding `when`, and the offset into it.
pub async fn resolve(api: &Api, when: Time) -> Resolved {
    let url = api_url("/get_streaming_url/", &[("timestamp", Some(iso(when))), ("location", Some("1".into()))]);
    match api.get_json(url).await {
        Some(data) if data.is_object() => match parse_streaming_url(&data) {
            Some((url, offset)) => Resolved::Found(url, offset),
            None => Resolved::Missing,
        },
        _ => Resolved::Unreachable,
    }
}
