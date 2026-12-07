//! System tray icon, its menu and tooltip (StatusNotifierItem over D-Bus).
//!
//! Left click: play/stop. Middle click: mute. Right click: menu.
//! On Plasma the menu is drawn by the panel (over DBusMenu), so it
//! automatically uses the Plasma theme; it cannot hold custom widgets such
//! as sliders, which is why volume is a list of presets here and a slider in
//! the Now Playing window.
//!
//! The tray service runs on the I/O runtime. The UI thread builds a
//! [`TrayState`] snapshot and sends it over; menu clicks come back as
//! [`Command`]s.

use chrono::Local;
use ksni::menu::{CheckmarkItem, MenuItem, RadioGroup, RadioItem, StandardItem, SubMenu};
use ksni::{Category, Icon, ToolTip, TrayMethods};
use tokio::sync::mpsc;

use crate::app::{App, Command, post};
use crate::icons::{self, play_icon_name, volume_icon_name};
use crate::player::{SOUNDS, STREAMS, Status};
use crate::spotify::PLAYLIST_NAME;
use crate::text::{airing_text, menu_text, source_text};
use crate::tracks::group_by_program;
use crate::{APP_ID, APP_NAME, ICON_NAME, rt};

const VOLUME_STEPS: [i32; 5] = [10, 25, 50, 75, 100];

/// Everything the menu and tooltip show.
#[derive(Clone, Default)]
pub struct TrayState {
    icon: Vec<Icon>,
    tooltip_title: String,
    tooltip_text: String,
    now_label: String,
    now_icon: Vec<u8>,
    /// Shown for songs: (saved, filled heart PNG).
    favorite: Option<(bool, Vec<u8>)>,
    status_line: String,
    playing: bool,
    live: bool,
    quality: String,
    muted: bool,
    volume: i32,
    sound: String,
    leveling: bool,
    archive: Vec<(String, Vec<(String, i64)>)>,
    outputs: Vec<(String, String)>,
    output: String,
    spotify_connected: bool,
    spotify_name: String,
    spotify_playlist: bool,
    spotify_reconnect: bool,
    autoplay: bool,
    notifications: bool,
    animate: bool,
}

/// DBusMenu treats '_' as a mnemonic marker.
fn label(text: &str) -> String {
    menu_text(text).replace('_', "__")
}

fn item(text: &str, icon: &str, command: Option<Command>) -> MenuItem<TrayState> {
    StandardItem {
        label: label(text),
        icon_name: icon.into(),
        enabled: command.is_some(),
        activate: Box::new(move |_| {
            if let Some(command) = &command {
                post(command.clone());
            }
        }),
        ..Default::default()
    }
    .into()
}

fn check(text: &str, checked: bool, command: impl Fn(bool) -> Command + Send + 'static) -> MenuItem<TrayState> {
    CheckmarkItem {
        label: label(text),
        checked,
        activate: Box::new(move |_| post(command(!checked))),
        ..Default::default()
    }
    .into()
}

/// A radio list; `selected` past the end checks nothing.
fn radio(options: Vec<(String, bool)>, selected: usize, command: impl Fn(usize) -> Command + Send + 'static) -> MenuItem<TrayState> {
    RadioGroup {
        selected,
        select: Box::new(move |_, index| post(command(index))),
        options: options
            .into_iter()
            .map(|(text, enabled)| RadioItem { label: label(&text), enabled, ..Default::default() })
            .collect(),
    }
    .into()
}

fn submenu(text: &str, icon: &str, enabled: bool, items: Vec<MenuItem<TrayState>>) -> MenuItem<TrayState> {
    SubMenu { label: label(text), icon_name: icon.into(), enabled, submenu: items, ..Default::default() }.into()
}

impl ksni::Tray for TrayState {
    fn id(&self) -> String {
        APP_ID.into()
    }

    fn title(&self) -> String {
        APP_NAME.into()
    }

    fn category(&self) -> Category {
        Category::ApplicationStatus
    }

    fn icon_pixmap(&self) -> Vec<Icon> {
        self.icon.clone()
    }

    fn tool_tip(&self) -> ToolTip {
        ToolTip { title: self.tooltip_title.clone(), description: self.tooltip_text.clone(), ..Default::default() }
    }

    fn activate(&mut self, _x: i32, _y: i32) {
        post(Command::Toggle);
    }

    fn secondary_activate(&mut self, _x: i32, _y: i32) {
        post(Command::ToggleMute);
    }

    fn watcher_offline(&self, reason: ksni::OfflineReason) -> bool {
        log::warn!("system tray went away: {reason:?}");
        true // keep running; Plasma's panel may come back
    }

    fn menu(&self) -> Vec<MenuItem<Self>> {
        let mut m: Vec<MenuItem<Self>> = Vec::new();
        m.push(
            StandardItem {
                label: label(&self.now_label),
                icon_name: if self.now_icon.is_empty() { ICON_NAME.into() } else { String::new() },
                icon_data: self.now_icon.clone(),
                activate: Box::new(|_| post(Command::OpenWindow)),
                ..Default::default()
            }
            .into(),
        );
        if let Some((saved, heart)) = &self.favorite {
            let text = if *saved { format!("Saved in {PLAYLIST_NAME}") } else { format!("Save to {PLAYLIST_NAME}") };
            m.push(
                StandardItem {
                    label: label(&text),
                    enabled: !saved,
                    icon_name: if *saved { String::new() } else { "love".into() },
                    icon_data: if *saved { heart.clone() } else { Vec::new() },
                    activate: Box::new(|_| post(Command::SaveCurrent)),
                    ..Default::default()
                }
                .into(),
            );
        }
        m.push(item(&self.status_line, "", None));
        let (play_label, play_command) = if self.playing { ("Stop", Command::Stop) } else { ("Play", Command::Play) };
        m.push(item(play_label, play_icon_name(self.playing), Some(play_command)));
        m.push(MenuItem::Separator);

        m.push(
            CheckmarkItem {
                label: "Listen live".into(),
                icon_name: "media-record".into(),
                checked: self.live,
                activate: Box::new(|_| post(Command::PlayLive)),
                ..Default::default()
            }
            .into(),
        );
        let archive: Vec<MenuItem<Self>> = if self.archive.is_empty() {
            vec![item("Loading shows…", "", None)]
        } else {
            self.archive
                .iter()
                .map(|(name, airings)| {
                    let items = airings.iter().map(|(text, id)| item(text, "", Some(Command::PlayArchive(*id)))).collect();
                    submenu(name, "", true, items)
                })
                .collect()
        };
        m.push(submenu("Archive", "view-history", true, archive));
        m.push(MenuItem::Separator);

        // Archive files have one quality.
        let qualities = STREAMS.iter().map(|s| (s.1.to_string(), true)).collect();
        let selected = STREAMS.iter().position(|s| s.0 == self.quality).unwrap_or(usize::MAX);
        m.push(submenu(
            "Quality",
            "audio-x-generic",
            self.live,
            vec![radio(qualities, selected, |i| Command::SetQuality(STREAMS[i].0.into()))],
        ));

        // The window's slider can pick a value that is not a preset.
        let steps = VOLUME_STEPS.iter().map(|v| (format!("{v}%"), true)).collect();
        let selected = VOLUME_STEPS.iter().position(|v| *v == self.volume).unwrap_or(usize::MAX);
        m.push(submenu(
            "Volume",
            volume_icon_name(self.volume, self.muted),
            true,
            vec![
                check("Mute", self.muted, Command::SetMuted),
                MenuItem::Separator,
                radio(steps, selected, |i| Command::SetVolume(VOLUME_STEPS[i])),
            ],
        ));

        let sounds = SOUNDS.iter().map(|s| (s.1.to_string(), true)).collect();
        let selected = SOUNDS.iter().position(|s| s.0 == self.sound).unwrap_or(usize::MAX);
        m.push(submenu(
            "Sound",
            "view-media-equalizer",
            true,
            vec![
                radio(sounds, selected, |i| Command::SetSound(SOUNDS[i].0.into())),
                MenuItem::Separator,
                check("Even out volume", self.leveling, Command::SetLeveling),
            ],
        ));

        let mut outputs: Vec<(String, bool)> = self.outputs.iter().map(|(_, name)| (name.clone(), true)).collect();
        let keys: Vec<String> = self.outputs.iter().map(|(key, _)| key.clone()).collect();
        let selected = match keys.iter().position(|k| *k == self.output) {
            Some(i) => i,
            None => {
                // Chosen device unplugged.
                outputs.push(("Chosen device (not connected)".into(), false));
                outputs.len() - 1
            }
        };
        m.push(submenu(
            "Output",
            "audio-speakers",
            true,
            vec![radio(outputs, selected, move |i| match keys.get(i) {
                Some(key) => Command::SetOutput(key.clone()),
                None => Command::OpenWindow,
            })],
        ));

        let spotify = if self.spotify_connected {
            let mut items = vec![item(&format!("Connected as {}", self.spotify_name), "", None)];
            if self.spotify_playlist {
                items.push(item(&format!("Open {PLAYLIST_NAME}"), "", Some(Command::OpenPlaylist)));
            }
            items.push(MenuItem::Separator);
            items.push(item("Disconnect", "system-log-out", Some(Command::DisconnectSpotify)));
            items
        } else if self.spotify_reconnect {
            vec![
                item("Sign-in needs renewing", "", None),
                item("Reconnect…", "internet-web-browser", Some(Command::ConnectSpotify)),
            ]
        } else {
            vec![item("Not connected", "", None), item("Connect…", "internet-web-browser", Some(Command::ConnectSpotify))]
        };
        m.push(submenu("Spotify", "folder-favorites", true, spotify));
        m.push(MenuItem::Separator);

        m.push(check("Play on startup", self.autoplay, Command::SetAutoplay));
        m.push(check("Song notifications", self.notifications, Command::SetNotifications));
        m.push(check("Animate tray icon", self.animate, Command::SetAnimate));
        m.push(MenuItem::Separator);
        m.push(item("About", "help-about", Some(Command::About)));
        m.push(item("Quit", "application-exit", Some(Command::Quit)));
        m
    }
}

enum Update {
    State(Box<TrayState>),
    Icon(Vec<Icon>),
}

pub struct Tray {
    updates: mpsc::UnboundedSender<Update>,
    handle: ksni::Handle<TrayState>,
    /// The menu's artwork icon, converted once per song.
    art: std::cell::RefCell<Option<(std::path::PathBuf, Vec<u8>)>>,
}

impl Tray {
    pub fn spawn() -> Result<Tray, ksni::Error> {
        let handle = rt::runtime().block_on(TrayState::default().spawn())?;
        let (updates, mut rx) = mpsc::unbounded_channel::<Update>();
        let service = handle.clone();
        rt::runtime().spawn(async move {
            while let Some(first) = rx.recv().await {
                // Apply only the newest of what queued up.
                let mut updates = vec![first];
                while let Ok(next) = rx.try_recv() {
                    updates.push(next);
                }
                let state = updates.iter().rev().find_map(|u| match u {
                    Update::State(s) => Some(s.clone()),
                    _ => None,
                });
                let icon = updates.into_iter().rev().find_map(|u| match u {
                    Update::Icon(i) => Some(i),
                    _ => None,
                });
                service
                    .update(move |tray| {
                        if let Some(state) = state {
                            let current_icon = std::mem::take(&mut tray.icon);
                            *tray = *state;
                            tray.icon = current_icon;
                        }
                        if let Some(icon) = icon {
                            tray.icon = icon;
                        }
                    })
                    .await;
            }
        });
        Ok(Tray { updates, handle, art: Default::default() })
    }

    pub fn set_icon(&self, icon: Vec<Icon>) {
        let _ = self.updates.send(Update::Icon(icon));
    }

    /// Rebuild the menu and tooltip from the app's state.
    pub fn refresh(&self, app: &App) {
        let p = app.player.borrow();
        let np = app.nowplaying.borrow();
        let config = app.config.borrow();
        let track = np.track.as_ref();

        let (now_label, now_icon) = match track {
            Some(t) => (t.label(), np.artwork_path.as_deref().map(|path| self.artwork(path)).unwrap_or_default()),
            None => ("Now Playing…".to_string(), Vec::new()),
        };
        let song = track.filter(|t| !t.airbreak);
        let favorite = song.map(|t| {
            let saved = app.spotify.is_saved(Some(t));
            (saved, if saved { icons::heart_png(icons::accent_color(), 32) } else { Vec::new() })
        });

        let mut status = p.status().to_string();
        if p.muted() && p.is_playing() {
            status += " (muted)";
        }
        let source = source_text(&p);
        let mut tooltip = Vec::new();
        if let Some(t) = track.filter(|_| p.status() == Status::Playing) {
            tooltip.push(t.label());
        }
        if let Some(show) = &np.show {
            tooltip.push(show.label());
        }

        let today = Local::now().date_naive();
        let archive = group_by_program(&app.archive.borrow().shows)
            .into_iter()
            .map(|(name, airings)| {
                let airings =
                    airings.iter().filter_map(|s| Some((airing_text(s.start?, &s.hosts, today), s.show_id))).collect();
                (name, airings)
            })
            .collect();

        let state = TrayState {
            icon: Vec::new(),
            tooltip_title: format!("{APP_NAME}: {status} · {source}"),
            tooltip_text: tooltip.join("\n"),
            now_label,
            now_icon,
            favorite,
            status_line: format!("{status} · {source}"),
            playing: p.is_playing(),
            live: p.is_live(),
            quality: p.quality().into(),
            muted: p.muted(),
            volume: p.volume(),
            sound: p.sound().into(),
            leveling: p.leveling(),
            archive,
            outputs: p.outputs().into_iter().map(|o| (o.key, o.name)).collect(),
            output: p.output().into(),
            spotify_connected: app.spotify.connected(),
            spotify_name: app.spotify.display_name(),
            spotify_playlist: !app.spotify.playlist_url().is_empty(),
            spotify_reconnect: app.spotify.needs_reconnect(),
            autoplay: config.autoplay,
            notifications: config.notifications,
            animate: config.animate_icon,
        };
        let _ = self.updates.send(Update::State(Box::new(state)));
    }

    fn artwork(&self, path: &std::path::Path) -> Vec<u8> {
        let mut cache = self.art.borrow_mut();
        match &*cache {
            Some((cached, png)) if cached == path => png.clone(),
            _ => {
                let png = icons::artwork_png(path).unwrap_or_default();
                *cache = Some((path.to_path_buf(), png.clone()));
                png
            }
        }
    }

    pub fn shutdown(&self) {
        let awaiter = self.handle.shutdown();
        rt::runtime().block_on(awaiter);
    }
}
