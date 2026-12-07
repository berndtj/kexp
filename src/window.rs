//! The Now Playing window: binds the Slint UI to the app's state.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::Duration;

use chrono::Local;
use slint::{ComponentHandle, Model, ModelRc, SharedString, VecModel};

use crate::app::{self, App, Command, Event};
use crate::icons::{self, themed, themed_any};
use crate::player::stream_label;
use crate::spotify::PLAYLIST_NAME;
use crate::text::{airing_text, source_text, time_text};
use crate::tracks::{Time, Track, current_play, group_by_program, songs};
use crate::ui::{Airing, Icons, NowPlayingWindow, Program, RecentRow, Segment, Theme};
use crate::{api::Api, nowplaying, rt};

/// The show on the timeline, kept here for hover texts.
#[derive(Default)]
struct TimelineData {
    start: Option<Time>,
    end: Option<Time>,
    tracks: Vec<Track>,
}

pub struct NowPlayingWin {
    pub ui: NowPlayingWindow,
    visible: Cell<bool>,
    clock: slint::Timer,
    recent: Rc<VecModel<RecentRow>>,
    shown_recent: RefCell<Vec<Track>>,
    timeline: Rc<RefCell<TimelineData>>,
}

/// Set the theme-dependent parts of a window: font size and icons.
pub fn apply_theme_to(theme: &Theme, icons_global: &Icons) {
    theme.set_font_size(crate::icons::system_font_px());
    theme.set_font_family(crate::icons::system_font_family().into());
    icons_global.set_app(icons::app_icon());
    icons_global.set_disc(themed_any(&["media-optical-audio", "media-optical"]));
    icons_global.set_play(themed("media-playback-start"));
    icons_global.set_stop(themed("media-playback-stop"));
    icons_global.set_skip_backward(themed("media-skip-backward"));
    icons_global.set_seek_backward(themed("media-seek-backward"));
    icons_global.set_seek_forward(themed("media-seek-forward"));
    icons_global.set_skip_forward(themed("media-skip-forward"));
    icons_global.set_love(themed_any(&["love", "non-starred"]));
    icons_global.set_live(themed("media-record"));
    icons_global.set_archive(themed("view-history"));
    icons_global.set_arrow_down(themed_any(&["arrow-down", "go-down"]));
    icons_global.set_copy(themed("edit-copy"));
    icons_global.set_visible(themed("view-visible"));
    icons_global.set_browser(themed("internet-web-browser"));
    icons_global.set_apply(themed("dialog-ok-apply"));
}

impl NowPlayingWin {
    pub fn new() -> Self {
        let ui = NowPlayingWindow::new().expect("Now Playing window");
        let recent = Rc::new(VecModel::default());
        ui.set_recent(ModelRc::from(recent.clone()));
        NowPlayingWin {
            ui,
            visible: Cell::new(false),
            clock: slint::Timer::default(),
            recent,
            shown_recent: RefCell::default(),
            timeline: Rc::default(),
        }
    }

    /// Connect the UI's callbacks (once the app exists).
    pub fn bind(&self) {
        let ui = &self.ui;
        let send = |command: Command| move || {
            app::with(|a| a.command(command.clone()));
        };
        ui.on_toggle(send(Command::Toggle));
        ui.on_toggle_mute(send(Command::ToggleMute));
        ui.on_volume_changed(|v| {
            app::with(|a| a.command(Command::SetVolume(v)));
        });
        ui.on_favorite(send(Command::SaveCurrent));
        ui.on_previous(send(Command::PreviousSong));
        ui.on_next(send(Command::NextSong));
        ui.on_back(send(Command::Skip(-1)));
        ui.on_forward(send(Command::Skip(1)));
        ui.on_seek(|f| {
            app::with(|a| a.command(Command::SeekFraction(f)));
        });
        ui.on_go_live(send(Command::PlayLive));
        ui.on_play_archive(|id| {
            app::with(|a| a.command(Command::PlayArchive(id as i64)));
        });
        ui.on_save_recent(|i| {
            app::with(|a| {
                let track = a.window.shown_recent.borrow().get(i as usize).cloned();
                if let Some(track) = track {
                    a.save_track(Some(track));
                }
            });
        });
        ui.on_jump_recent(|i| {
            app::with(|a| {
                let when = a.window.shown_recent.borrow().get(i as usize).and_then(|t| t.airdate);
                if let Some(when) = when.filter(|_| !a.player.borrow().is_live()) {
                    a.player.borrow_mut().seek_to(when);
                }
            });
        });
        ui.on_quit(send(Command::Quit));
        ui.on_close_window(|| {
            app::with(|a| a.window.hide());
        });
        let timeline = self.timeline.clone();
        ui.on_hover_text(move |f| hover_text(&timeline, f).into());
        ui.window().on_close_requested(|| {
            app::with(|a| a.window.hidden());
            slint::CloseRequestResponse::HideWindow
        });
    }

    pub fn save_snapshot(&self, path: &std::path::Path) {
        save_snapshot(self.ui.window(), path);
    }

    pub fn is_visible(&self) -> bool {
        self.visible.get()
    }

    pub fn present(&self) {
        if let Err(err) = self.ui.show() {
            log::warn!("could not show the window: {err}");
        }
        if !self.visible.replace(true) {
            app::emit(Event::WindowVisible);
        }
    }

    pub fn hide(&self) {
        let _ = self.ui.hide();
        self.hidden();
    }

    fn hidden(&self) {
        self.clock.stop();
        if self.visible.replace(false) {
            app::emit(Event::WindowVisible);
        }
    }

    pub fn refresh_all(&self, app: &App) {
        self.apply_theme(app);
        self.fill_archive_menu(app);
        self.refresh_controls(app);
        self.refresh_track(app);
        self.refresh_timeline(app);
        self.rebuild_recent(app);
    }

    pub fn apply_theme(&self, app: &App) {
        apply_theme_to(&self.ui.global::<Theme>(), &self.ui.global::<Icons>());
        self.refresh_controls(app);
        self.rebuild_recent_force(app);
    }

    pub fn refresh_track(&self, app: &App) {
        let np = app.nowplaying.borrow();
        let ui = &self.ui;
        match &np.track {
            None => {
                ui.set_track_title("KEXP 90.3 FM".into());
                ui.set_artist(if np.active() { "Loading playlist…".into() } else { SharedString::new() });
                ui.set_album(SharedString::new());
            }
            Some(track) => {
                ui.set_track_title(track.title.as_str().into());
                ui.set_artist(track.artist.as_str().into());
                ui.set_album(track.album_line().into());
            }
        }
        ui.set_show_name(np.show.as_ref().map(|s| s.label()).unwrap_or_default().into());
        let art = np.artwork_path.as_ref().and_then(|p| slint::Image::load_from_path(p).ok());
        ui.set_has_art(art.is_some());
        ui.set_art(art.unwrap_or_default());

        let song = np.track.as_ref().filter(|t| !t.airbreak);
        let saved = app.spotify.is_saved(song);
        ui.set_favorite_visible(song.is_some());
        ui.set_favorite_saved(saved);
        let tip = if saved {
            format!("Saved in {PLAYLIST_NAME}")
        } else if app.spotify.connected() {
            format!("Save to {PLAYLIST_NAME} on Spotify (F)")
        } else {
            "Connect Spotify to save songs (F)".into()
        };
        ui.set_favorite_tip(tip.into());
    }

    pub fn refresh_controls(&self, app: &App) {
        let p = app.player.borrow();
        let ui = &self.ui;
        ui.set_playing(p.is_playing());
        ui.set_muted(p.muted());
        ui.set_volume(p.volume() as f32);
        ui.global::<Icons>().set_volume(themed(icons::volume_icon_name(p.volume(), p.muted())));
        ui.set_live(p.is_live());
        ui.set_status_tip(if p.is_live() { stream_label(p.quality()).into() } else { SharedString::new() });
        // The archive air time advances every second; tick only while useful.
        let ticking = !p.is_live() && p.is_playing() && self.visible.get();
        if ticking != self.clock.running() {
            if ticking {
                self.clock.start(slint::TimerMode::Repeated, Duration::from_secs(1), || {
                    app::with(|a| a.window.refresh_status(a));
                });
            } else {
                self.clock.stop();
            }
        }
        drop(p);
        self.refresh_status(app);
    }

    pub fn refresh_status(&self, app: &App) {
        let text = {
            let p = app.player.borrow();
            format!("{} · {}", p.status(), source_text(&p))
        };
        self.ui.set_status_text(text.into());
        self.refresh_position(app);
    }

    pub fn refresh_position(&self, app: &App) {
        let when = app.player.borrow().airtime();
        let data = self.timeline.borrow();
        match (when, data.start, data.end) {
            (Some(when), Some(start), Some(end)) => {
                let span = (end - start).as_seconds_f64().max(1.0);
                self.ui.set_position(((when - start).as_seconds_f64() / span) as f32);
                self.ui.set_has_position(true);
            }
            _ => self.ui.set_has_position(false),
        }
    }

    pub fn refresh_timeline(&self, app: &App) {
        let sp = app.showplaylist.borrow();
        self.ui.set_timeline_visible(sp.active());
        {
            let mut data = self.timeline.borrow_mut();
            data.start = sp.start;
            data.end = sp.end;
            data.tracks = sp.tracks.clone();
        }
        if let (Some(start), Some(end)) = (sp.start, sp.end) {
            self.ui.set_show_start(time_text(start).into());
            self.ui.set_show_end(time_text(end).into());
            let segments: Vec<Segment> = segments(&sp.tracks, start, end);
            self.ui.set_segments(ModelRc::new(VecModel::from(segments)));
        } else {
            self.ui.set_segments(ModelRc::default());
        }
        drop(sp);
        self.refresh_position(app);
    }

    pub fn fill_archive_menu(&self, app: &App) {
        let today = Local::now().date_naive();
        let programs: Vec<Program> = group_by_program(&app.archive.borrow().shows)
            .into_iter()
            .map(|(name, airings)| Program {
                name: crate::text::menu_text(&name).into(),
                airings: ModelRc::new(VecModel::from(
                    airings
                        .iter()
                        .filter_map(|show| {
                            Some(Airing {
                                label: airing_text(show.start?, &show.hosts, today).into(),
                                show_id: show.show_id as i32,
                            })
                        })
                        .collect::<Vec<_>>(),
                )),
            })
            .collect();
        self.ui.set_programs(ModelRc::new(VecModel::from(programs)));
    }

    // --- recently played --------------------------------------------------------

    pub fn rebuild_recent(&self, app: &App) {
        if *self.shown_recent.borrow() == app.nowplaying.borrow().recent {
            return;
        }
        self.rebuild_recent_force(app);
    }

    fn rebuild_recent_force(&self, app: &App) {
        let tracks = app.nowplaying.borrow().recent.clone();
        let rows: Vec<RecentRow> = tracks
            .iter()
            .enumerate()
            .map(|(i, track)| {
                let when = if i == 0 { "Now".to_string() } else { track.airdate.map(time_text).unwrap_or_default() };
                RecentRow {
                    title: track.title.as_str().into(),
                    detail: crate::tracks::join_nonempty(&[&track.artist, &when], "  ·  ").into(),
                    ..Default::default()
                }
            })
            .collect();
        self.recent.set_vec(rows);
        *self.shown_recent.borrow_mut() = tracks.clone();
        self.refresh_hearts(app);
        for track in tracks {
            load_thumb(app.api.clone(), track);
        }
    }

    pub fn refresh_hearts(&self, app: &App) {
        let connected = app.spotify.connected();
        let shown = self.shown_recent.borrow();
        for (i, track) in shown.iter().enumerate() {
            let Some(mut row) = self.recent.row_data(i) else { continue };
            let saved = app.spotify.is_saved(Some(track));
            row.saved = saved;
            row.heart_tip = if saved {
                format!("Saved in {PLAYLIST_NAME}")
            } else if connected {
                format!("Save to {PLAYLIST_NAME} on Spotify")
            } else {
                "Connect Spotify to save songs".into()
            }
            .into();
            self.recent.set_row_data(i, row);
        }
    }

    fn set_thumb(&self, track: &Track, image: slint::Image) {
        let shown = self.shown_recent.borrow();
        // The row may be gone by now.
        if let Some(i) = shown.iter().position(|t| t == track)
            && let Some(mut row) = self.recent.row_data(i)
        {
            row.thumb = image;
            row.has_thumb = true;
            self.recent.set_row_data(i, row);
        }
    }
}

fn load_thumb(api: Api, track: Track) {
    rt::spawn_local(async move {
        let path = nowplaying::load_thumbnail(api, track.clone()).await;
        if let Some(image) = path.and_then(|p| slint::Image::load_from_path(&p).ok()) {
            app::with(|a| a.window.set_thumb(&track, image));
        }
    });
}

/// (start, end) runs covering the show, one per song, as fractions.
fn segments(tracks: &[Track], start: Time, end: Time) -> Vec<Segment> {
    let span = (end - start).as_seconds_f64().max(1.0);
    let frac = |t: Time| ((t - start).as_seconds_f64() / span).clamp(0.0, 1.0) as f32;
    let in_show = |t: &Time| start <= *t && *t < end;
    let bounds: Vec<Time> = tracks.iter().filter_map(|t| t.airdate).filter(in_show).collect();
    songs(tracks)
        .filter_map(|song| song.airdate.filter(in_show))
        .map(|from| {
            let to = bounds.iter().copied().filter(|b| *b > from).min().unwrap_or(end);
            Segment { start: frac(from), end: frac(to) }
        })
        .collect()
}

fn hover_text(timeline: &RefCell<TimelineData>, fraction: f32) -> String {
    let Ok(data) = timeline.try_borrow() else { return String::new() };
    let (Some(start), Some(end)) = (data.start, data.end) else { return String::new() };
    let span = (end - start).as_seconds_f64().max(1.0);
    let when = start + chrono::TimeDelta::milliseconds((fraction.clamp(0.0, 1.0) as f64 * span * 1000.0) as i64);
    let mut label = time_text(when);
    if let Some(track) = current_play(&data.tracks, when).filter(|t| t.airdate.is_some_and(|a| a >= start)) {
        let name = if track.airbreak { "Air break".to_string() } else { track.title.clone() };
        let name = if track.artist.is_empty() { name } else { format!("{name} — {}", track.artist) };
        label += &format!("  ·  {name}");
    }
    label
}

/// Save what `window` shows as a PNG (--snapshot, for screenshots and checks).
pub fn save_snapshot(window: &slint::Window, path: &std::path::Path) {
    let result = window.take_snapshot().map_err(|e| e.to_string()).and_then(|buffer| {
        image::RgbaImage::from_raw(buffer.width(), buffer.height(), buffer.as_bytes().to_vec())
            .ok_or_else(|| "bad snapshot".to_string())?
            .save(path)
            .map_err(|e| e.to_string())
    });
    match result {
        Ok(()) => log::info!("saved {}", path.display()),
        Err(err) => log::error!("could not save {}: {err}", path.display()),
    }
}
