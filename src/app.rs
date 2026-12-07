//! Application setup: wires the player, playlist poller, tray, window and
//! media controls together.
//!
//! All state lives on the UI thread in one `App`. Components report changes
//! with [`emit`]; events are queued and handled one at a time from the event
//! loop, so a handler never runs while another component is borrowed. Other
//! threads (tray menu, D-Bus, notifications) send [`Command`]s with [`post`].

use std::cell::{Cell, OnceCell, RefCell};
use std::collections::VecDeque;
use std::rc::Rc;
use std::time::Duration;

use chrono::TimeDelta;

use crate::api::Api;
use crate::archive::Archive;
use crate::config::Config;
use crate::dialogs::{AboutBox, SpotifyDialogCtl};
use crate::icons::{self, Rgb};
use crate::mpris::Mpris;
use crate::notifier::{Note, Notifier, NotifyAction};
use crate::nowplaying::NowPlaying;
use crate::player::Player;
use crate::showplaylist::{SKIP, ShowPlaylist};
use crate::spotify::{SaveResult, Spotify, SpotifyEvent};
use crate::text::airtime_text;
use crate::tracks::{Time, Track};
use crate::tray::Tray;
use crate::visualizer::Visualizer;
use crate::window::NowPlayingWin;
use crate::{APP_NAME, VERSION, rt};

/// What changed. Handled on the UI thread, in order.
#[derive(Debug)]
pub enum Event {
    Status,
    Volume,
    Muted,
    Quality,
    Sound,
    Leveling,
    Output,
    /// Audio devices plugged in or removed.
    Outputs,
    /// Switched between live and an archived show.
    SourceChanged,
    /// Archive seek: what is heard changed abruptly.
    PositionJumped,
    /// Once per outage, with the reason.
    StreamLost(String),
    /// That moment is not (yet) in the archive.
    ArchiveUnavailable(Time),
    ShowsChanged,
    NowPlayingChanged,
    TrackChanged(Track),
    RecentChanged,
    ShowPlaylistChanged,
    SpotifyState,
    SpotifyLogin(bool, String),
    WindowVisible,
}

/// What the user asked for, from the tray menu, the window or media controls.
#[derive(Clone, Debug)]
pub enum Command {
    Toggle,
    Play,
    Pause,
    Stop,
    ToggleMute,
    SetMuted(bool),
    SetVolume(i32),
    SetQuality(String),
    SetSound(String),
    SetLeveling(bool),
    SetOutput(String),
    PlayLive,
    PlayArchive(i64),
    OpenWindow,
    SaveCurrent,
    ConnectSpotify,
    DisconnectSpotify,
    OpenPlaylist,
    SetAutoplay(bool),
    SetNotifications(bool),
    SetAnimate(bool),
    About,
    Quit,
    PreviousSong,
    NextSong,
    /// Skip forward (+1) or back (-1) by SKIP.
    Skip(i32),
    /// MPRIS Seek: relative, in microseconds.
    SeekBy(i64),
    /// MPRIS SetPosition: track id, microseconds into the show.
    SetPosition(String, i64),
    /// Timeline click: fraction 0..1 of the show.
    SeekFraction(f32),
}

thread_local! {
    static APP: OnceCell<Rc<App>> = const { OnceCell::new() };
    static QUEUE: RefCell<VecDeque<Event>> = const { RefCell::new(VecDeque::new()) };
    static SCHEDULED: Cell<bool> = const { Cell::new(false) };
}

/// Run `f` with the app, on the UI thread. Does nothing before start-up.
pub fn with<R>(f: impl FnOnce(&App) -> R) -> Option<R> {
    let app = APP.with(|cell| cell.get().cloned())?;
    Some(f(&app))
}

/// Like [`with`], for callbacks that return nothing.
pub fn call(f: impl FnOnce(&App)) {
    with(f);
}

/// Report a change; it is handled once the current handler returns.
pub fn emit(event: Event) {
    QUEUE.with(|q| q.borrow_mut().push_back(event));
    if !SCHEDULED.with(|s| s.replace(true)) {
        slint::Timer::single_shot(Duration::ZERO, drain);
    }
}

fn drain() {
    SCHEDULED.with(|s| s.set(false));
    while let Some(event) = QUEUE.with(|q| q.borrow_mut().pop_front()) {
        with(|app| app.handle(event));
    }
}

/// Ask the UI thread to do something, from any thread.
pub fn post(command: Command) {
    rt::on_ui_thread(move || {
        with(|app| app.command(command));
    });
}

pub struct App {
    pub config: RefCell<Config>,
    pub api: Api,
    pub archive: RefCell<Archive>,
    pub player: RefCell<Player>,
    pub nowplaying: RefCell<NowPlaying>,
    pub showplaylist: RefCell<ShowPlaylist>,
    pub spotify: Spotify,
    pub visualizer: RefCell<Visualizer>,
    pub notifier: RefCell<Notifier>,
    pub tray: Tray,
    pub window: NowPlayingWin,
    pub mpris: Mpris,
    spotify_dialog: RefCell<Option<SpotifyDialogCtl>>,
    about: RefCell<Option<AboutBox>>,
    save_after_login: RefCell<Option<Track>>,
    pub panel_color: Cell<Rgb>,
    pub bar_heights: Cell<Option<[i32; 4]>>,
    theme_signature: RefCell<Vec<Option<std::time::SystemTime>>>,
    timers: Vec<slint::Timer>,
    tray_pending: Cell<bool>,
    pending_archive: Cell<Option<Time>>,
}

pub struct Options {
    pub play: bool,
    pub show_window: bool,
    /// Save a picture of the window and quit.
    pub snapshot: Option<std::path::PathBuf>,
    /// Play the archive from this long ago, once the show list is in.
    pub archive_hours_ago: Option<f64>,
}

pub fn run(options: Options) -> i32 {
    let Options { play, show_window, snapshot, archive_hours_ago } = options;
    // The native style draws widgets with Qt; make Qt pick the Plasma theme.
    let tray = match Tray::spawn() {
        Ok(tray) => tray,
        Err(err) => {
            log::error!("no system tray: {err}");
            crate::dialogs::fatal(&format!("No system tray was detected on this desktop.\n\n{err}"));
            return 1;
        }
    };

    // The window first: it starts Slint's event loop, which the player's
    // GStreamer threads post their messages to.
    let window = NowPlayingWin::new();
    let config = Config::load(None);
    let api = Api::new();
    let player = Player::new(
        api.clone(),
        &config.quality,
        config.volume,
        config.muted,
        &config.sound,
        config.leveling,
        &config.output,
    );
    let spotify = Spotify::new(|event| match event {
        SpotifyEvent::State => emit(Event::SpotifyState),
        SpotifyEvent::Login(ok, message) => emit(Event::SpotifyLogin(ok, message)),
    });
    let mpris = Mpris::start();

    let app = Rc::new(App {
        visualizer: RefCell::new(Visualizer::new(config.animate_icon)),
        archive: RefCell::new(Archive::new(api.clone())),
        nowplaying: RefCell::new(NowPlaying::new(api.clone())),
        showplaylist: RefCell::new(ShowPlaylist::new(api.clone())),
        config: RefCell::new(config),
        api,
        player: RefCell::new(player),
        spotify,
        notifier: RefCell::default(),
        tray,
        window,
        mpris,
        spotify_dialog: RefCell::new(None),
        about: RefCell::new(None),
        save_after_login: RefCell::new(None),
        panel_color: Cell::new(icons::panel_text_color()),
        bar_heights: Cell::new(None),
        theme_signature: RefCell::new(icons::theme_signature()),
        timers: (0..2).map(|_| slint::Timer::default()).collect(),
        tray_pending: Cell::new(false),
        pending_archive: Cell::new(
            archive_hours_ago.map(|h| crate::tracks::now() - TimeDelta::seconds((h * 3600.0) as i64)),
        ),
    });
    APP.with(|cell| {
        let _ = cell.set(app.clone());
    });

    app.archive.borrow().start();
    app.showplaylist.borrow().start_following();
    // The archive's air-time clock moves on its own; keep the menu current.
    app.timers[0].start(slint::TimerMode::Repeated, Duration::from_secs(30), || {
        with(|a| a.schedule_tray());
    });
    // Redraw icons in the new colours when the Plasma theme changes.
    app.timers[1].start(slint::TimerMode::Repeated, Duration::from_secs(2), || {
        with(|a| a.check_theme());
    });
    app.window.bind();
    app.window.refresh_all(&app);
    app.draw_bars(None);
    app.schedule_tray();
    app.mpris_publish();
    log::info!("{APP_NAME} {VERSION} started");

    let autoplay = app.config.borrow().autoplay;
    if play || autoplay {
        app.player.borrow_mut().play();
    }
    if show_window {
        app.window.present();
    }
    if let Some(path) = snapshot {
        // Give the playlist and artwork a moment to load.
        // The dialogs go next to it: NAME-spotify.png and NAME-about.png.
        slint::Timer::single_shot(Duration::from_secs(6), move || {
            call(|a| {
                a.window.save_snapshot(&path);
                a.connect_spotify();
                a.command(Command::About);
            });
            slint::Timer::single_shot(Duration::from_secs(1), move || {
                let beside = |suffix: &str| {
                    let stem = path.file_stem().unwrap_or_default().to_string_lossy();
                    path.with_file_name(format!("{stem}-{suffix}.png"))
                };
                call(|a| {
                    if let Some(dialog) = &*a.spotify_dialog.borrow() {
                        dialog.save_snapshot(&beside("spotify"));
                    }
                    if let Some(about) = &*a.about.borrow() {
                        about.save_snapshot(&beside("about"));
                    }
                });
                let _ = slint::quit_event_loop();
            });
        });
    }

    // Ctrl+C / SIGTERM quit cleanly.
    rt::runtime().spawn(async {
        use tokio::signal::unix::{SignalKind, signal};
        let (Ok(mut int), Ok(mut term)) = (signal(SignalKind::interrupt()), signal(SignalKind::terminate())) else {
            return;
        };
        tokio::select! {
            _ = int.recv() => {}
            _ = term.recv() => {}
        }
        rt::on_ui_thread(|| {
            let _ = slint::quit_event_loop();
        });
    });

    if let Err(err) = slint::run_event_loop_until_quit() {
        log::error!("event loop: {err}");
    }

    app.player.borrow_mut().shutdown();
    app.config.borrow().save();
    app.mpris.close();
    app.tray.shutdown();
    0
}

impl App {
    // --- events ----------------------------------------------------------------

    fn handle(&self, event: Event) {
        match event {
            Event::Status => {
                self.update_polling();
                let playing = self.player.borrow().is_playing();
                if self.visualizer.borrow_mut().update_running(playing) {
                    self.draw_bars(None);
                }
                self.schedule_tray();
                self.window.refresh_controls(self);
                self.mpris_publish();
            }
            Event::Volume | Event::Muted => {
                let (volume, muted) = {
                    let p = self.player.borrow();
                    (p.volume(), p.muted())
                };
                self.config.borrow_mut().update(|c| {
                    c.volume = volume;
                    c.muted = muted;
                });
                self.schedule_tray();
                self.window.refresh_controls(self);
                self.mpris_publish();
            }
            Event::Quality => {
                let quality = self.player.borrow().quality().to_string();
                self.config.borrow_mut().update(|c| c.quality = quality);
                self.schedule_tray();
                self.window.refresh_controls(self);
            }
            Event::Sound | Event::Leveling | Event::Output => {
                let (sound, leveling, output) = {
                    let p = self.player.borrow();
                    (p.sound().to_string(), p.leveling(), p.output().to_string())
                };
                self.config.borrow_mut().update(|c| {
                    c.sound = sound;
                    c.leveling = leveling;
                    c.output = output;
                });
                self.schedule_tray();
            }
            Event::Outputs => self.schedule_tray(),
            Event::SourceChanged => {
                let when = self.player.borrow().airtime();
                self.nowplaying.borrow_mut().reset(when);
                self.follow_show();
                self.schedule_tray();
                self.window.refresh_controls(self);
                self.mpris_publish();
            }
            Event::PositionJumped => {
                // Ask for the song once the new position has settled.
                slint::Timer::single_shot(Duration::from_millis(500), || {
                    with(|a| {
                        let when = a.player.borrow().airtime();
                        a.nowplaying.borrow_mut().jump(when);
                    });
                });
                self.follow_show();
                self.window.refresh_position(self);
                self.mpris_publish();
                self.mpris.seeked(self);
            }
            Event::StreamLost(reason) => {
                if self.config.borrow().notifications {
                    self.notify(Note::new("Stream interrupted", vec![format!("{reason}. Reconnecting…")]));
                }
            }
            Event::ArchiveUnavailable(when) => {
                self.notify(Note::new(
                    "Not in the archive yet",
                    vec![
                        format!(
                            "{} has not been published yet; it usually appears a few hours after broadcast.",
                            airtime_text(when)
                        ),
                        "Switching to the live stream.".into(),
                    ],
                ));
                self.player.borrow_mut().play_live();
            }
            Event::ShowsChanged => {
                if let Some(at) = self.pending_archive.take() {
                    let span = crate::tracks::show_span(&self.archive.borrow().shows, at, crate::tracks::now());
                    if let Some((show, _, _)) = span {
                        self.player.borrow_mut().play_archive(show, Some(at));
                    }
                }
                self.schedule_tray();
                self.window.fill_archive_menu(self);
                self.follow_show();
            }
            Event::NowPlayingChanged => {
                self.schedule_tray();
                self.window.refresh_track(self);
                self.mpris_publish();
            }
            Event::TrackChanged(track) => self.on_track_changed(track),
            Event::RecentChanged => self.window.rebuild_recent(self),
            Event::ShowPlaylistChanged => {
                self.window.refresh_timeline(self);
                self.mpris_publish();
            }
            Event::SpotifyState => {
                self.schedule_tray();
                self.window.refresh_track(self);
                self.window.refresh_hearts(self);
            }
            Event::SpotifyLogin(ok, message) => self.on_spotify_login(ok, message),
            Event::WindowVisible => {
                self.update_polling();
                self.window.refresh_controls(self);
            }
        }
    }

    pub fn command(&self, command: Command) {
        match command {
            Command::Toggle => self.player.borrow_mut().toggle(),
            Command::Play => {
                let playing = self.player.borrow().is_playing();
                if !playing {
                    self.player.borrow_mut().play();
                }
            }
            // Live has no pause: it resumes at the broadcast.
            Command::Pause | Command::Stop => self.player.borrow_mut().stop(),
            Command::ToggleMute => {
                let muted = self.player.borrow().muted();
                self.player.borrow_mut().set_muted(!muted);
            }
            Command::SetMuted(muted) => self.player.borrow_mut().set_muted(muted),
            Command::SetVolume(volume) => self.player.borrow_mut().set_volume(volume),
            Command::SetQuality(quality) => self.player.borrow_mut().set_quality(&quality),
            Command::SetSound(sound) => self.player.borrow_mut().set_sound(&sound),
            Command::SetLeveling(on) => self.player.borrow_mut().set_leveling(on),
            Command::SetOutput(key) => self.player.borrow_mut().set_output(&key),
            Command::PlayLive => self.player.borrow_mut().play_live(),
            Command::PlayArchive(show_id) => {
                let show = self.archive.borrow().find(show_id);
                if let Some(show) = show {
                    self.player.borrow_mut().play_archive(show, None);
                }
            }
            Command::OpenWindow => self.window.present(),
            Command::SaveCurrent => {
                let track = self.nowplaying.borrow().track.clone();
                self.save_track(track);
            }
            Command::ConnectSpotify => self.connect_spotify(),
            Command::DisconnectSpotify => self.spotify.sign_out(),
            Command::OpenPlaylist => {
                let url = self.spotify.playlist_url();
                if !url.is_empty()
                    && let Err(err) = open::that_detached(&url)
                {
                    log::warn!("could not open {url}: {err}");
                }
            }
            Command::SetAutoplay(on) => self.config.borrow_mut().update(|c| c.autoplay = on),
            Command::SetNotifications(on) => self.config.borrow_mut().update(|c| c.notifications = on),
            Command::SetAnimate(on) => {
                self.config.borrow_mut().update(|c| c.animate_icon = on);
                let playing = self.player.borrow().is_playing();
                if self.visualizer.borrow_mut().set_enabled(on, playing) {
                    self.draw_bars(None);
                }
                self.schedule_tray();
            }
            Command::About => {
                let mut about = self.about.borrow_mut();
                about.get_or_insert_with(AboutBox::new).show();
            }
            Command::Quit => {
                let _ = slint::quit_event_loop();
            }
            Command::PreviousSong => {
                let when = self.player.borrow().airtime();
                if let Some(when) = when {
                    let target = self.showplaylist.borrow().previous_song(when);
                    self.player.borrow_mut().seek_to(target);
                }
            }
            Command::NextSong => {
                let when = self.player.borrow().airtime();
                if let Some(target) = when.and_then(|w| self.showplaylist.borrow().next_song(w)) {
                    self.player.borrow_mut().seek_to(target);
                }
            }
            Command::Skip(direction) => {
                let when = self.player.borrow().airtime();
                if let Some(when) = when {
                    let target = self.showplaylist.borrow().skip(when, SKIP * direction);
                    self.player.borrow_mut().seek_to(target);
                }
            }
            Command::SeekBy(offset_us) => {
                let when = self.player.borrow().airtime();
                if let Some(when) = when.filter(|_| self.showplaylist.borrow().active()) {
                    self.player.borrow_mut().seek_to(when + TimeDelta::microseconds(offset_us));
                }
            }
            Command::SetPosition(track_id, position_us) => {
                let target = {
                    let sp = self.showplaylist.borrow();
                    sp.show
                        .as_ref()
                        .filter(|show| track_id == crate::mpris::show_track_id(show.show_id))
                        .and(sp.start)
                        .map(|start| start + TimeDelta::microseconds(position_us))
                };
                if let Some(target) = target {
                    self.player.borrow_mut().seek_to(target);
                }
            }
            Command::SeekFraction(fraction) => {
                let target = {
                    let sp = self.showplaylist.borrow();
                    sp.start.zip(sp.end).map(|(start, end)| {
                        let span = (end - start).as_seconds_f64().max(1.0);
                        start + TimeDelta::milliseconds((fraction.clamp(0.0, 1.0) as f64 * span * 1000.0) as i64)
                    })
                };
                if let Some(target) = target {
                    self.player.borrow_mut().seek_to(target);
                }
            }
        }
    }

    // --- coordination ------------------------------------------------------------

    fn update_polling(&self) {
        let active = self.player.borrow().is_playing() || self.window.is_visible();
        let when = self.player.borrow().airtime();
        self.nowplaying.borrow_mut().set_active(active, when);
    }

    pub fn refresh_nowplaying(&self) {
        let when = self.player.borrow().airtime();
        self.nowplaying.borrow_mut().refresh(when);
    }

    pub fn follow_show(&self) {
        let when = self.player.borrow().airtime();
        let shows = self.archive.borrow().shows.clone();
        self.showplaylist.borrow_mut().follow(when, &shows);
    }

    pub fn tick_audio(&self) {
        self.player.borrow_mut().tick();
    }

    pub fn visualizer_tick(&self) {
        let samples = self.player.borrow_mut().take_audio();
        let levels = self.visualizer.borrow_mut().frame(samples);
        let heights = icons::levels_to_heights(&levels);
        if self.bar_heights.get() != Some(heights) {
            // Skip D-Bus updates that change nothing.
            self.draw_bars(Some(heights));
        }
    }

    /// The tray logo: moving bars, or the static logo when `None`.
    fn draw_bars(&self, heights: Option<[i32; 4]>) {
        self.bar_heights.set(heights);
        let pixmaps = icons::bars_pixmaps(heights.unwrap_or(icons::STATIC_HEIGHTS), self.panel_color.get());
        self.tray.set_icon(pixmaps);
    }

    fn check_theme(&self) {
        let signature = icons::theme_signature();
        if *self.theme_signature.borrow() == signature {
            return;
        }
        *self.theme_signature.borrow_mut() = signature;
        self.panel_color.set(icons::panel_text_color());
        icons::clear_cache();
        self.draw_bars(self.bar_heights.get());
        self.window.apply_theme(self);
        if let Some(dialog) = &*self.spotify_dialog.borrow() {
            dialog.apply_theme();
        }
        self.schedule_tray();
    }

    /// Rebuild the tray menu and tooltip once the current events are handled.
    pub fn schedule_tray(&self) {
        if !self.tray_pending.replace(true) {
            slint::Timer::single_shot(Duration::ZERO, || {
                with(|a| {
                    a.tray_pending.set(false);
                    a.tray.refresh(a);
                });
            });
        }
    }

    fn mpris_publish(&self) {
        self.mpris.publish(self);
    }

    pub fn notify(&self, note: Note) {
        self.notifier.borrow_mut().notify(note);
    }

    pub fn notify_action(&self, action: NotifyAction) {
        match action {
            NotifyAction::SaveTrack(track) => self.save_track(Some(track)),
        }
    }

    fn on_track_changed(&self, track: Track) {
        if track.airbreak || !self.player.borrow().is_playing() || !self.config.borrow().notifications {
            return;
        }
        let offer_save = self.spotify.connected() && !self.spotify.is_saved(Some(&track));
        let mut note = Note::new(track.title.clone(), vec![track.artist.clone(), track.album_line()]);
        note.image = self.nowplaying.borrow().artwork_path.clone();
        note.tag = "track";
        if offer_save {
            note.action = Some(("save", "♥ Save to Spotify", NotifyAction::SaveTrack(track)));
        }
        self.notify(note);
    }

    // --- Spotify -----------------------------------------------------------------

    pub fn connect_spotify(&self) {
        let mut dialog = self.spotify_dialog.borrow_mut();
        dialog.get_or_insert_with(|| SpotifyDialogCtl::new(self.spotify.clone())).present();
    }

    pub fn save_track(&self, track: Option<Track>) {
        let Some(track) = track.filter(|t| !t.airbreak) else { return };
        if !self.spotify.connected() {
            *self.save_after_login.borrow_mut() = Some(track);
            self.connect_spotify();
            return;
        }
        self.start_save(track);
    }

    fn start_save(&self, track: Track) {
        let spotify = self.spotify.clone();
        rt::spawn_local(async move {
            let result = spotify.save(track).await;
            with(|a| a.on_saved(result));
        });
    }

    fn on_saved(&self, result: SaveResult) {
        // Always shown, even with song notifications off: the user asked for it.
        let mut note = Note::new(result.title, vec![result.detail]);
        note.tag = "spotify";
        note.timeout_ms = 4000;
        self.notify(note);
        self.schedule_tray();
    }

    fn on_spotify_login(&self, ok: bool, message: String) {
        let title = if ok { "Spotify connected" } else { "Spotify not connected" };
        let mut note = Note::new(title, vec![message.clone()]);
        note.tag = "spotify";
        self.notify(note);
        if let Some(dialog) = &*self.spotify_dialog.borrow() {
            dialog.on_login(ok, &message);
        }
        let track = self.save_after_login.take();
        if let Some(track) = track.filter(|_| ok) {
            self.start_save(track);
        }
    }
}
