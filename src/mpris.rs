//! MPRIS2 on the session bus: media keys, Plasma's media controller widget,
//! the lock screen and KDE Connect all see and control KEXP.
//!
//! Live: play/pause/stop and the current song. Archive: also previous/next
//! song, seeking and the position within the show (MPRIS "track" = the
//! show, so the position bar in Plasma spans the show).
//!
//! The D-Bus service runs on the I/O runtime. The UI thread sends it
//! snapshots of the player's state; method calls come back as commands.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Instant;

use tokio::sync::mpsc;
use zbus::object_server::SignalEmitter;
use zbus::zvariant::{ObjectPath, OwnedValue, Value};

use crate::app::{App, Command, post};
use crate::player::Status;
use crate::{APP_ID, APP_NAME, rt};

const BUS_NAME: &str = "org.mpris.MediaPlayer2.kexp";
const OBJECT_PATH: &str = "/org/mpris/MediaPlayer2";
const NO_TRACK: &str = "/org/mpris/MediaPlayer2/TrackList/NoTrack";

pub fn show_track_id(show_id: i64) -> String {
    format!("/kexp/show/{show_id}")
}

#[derive(Clone, Debug, Default, PartialEq)]
struct Metadata {
    track_id: String,
    title: String,
    artist: Option<String>,
    album: Option<String>,
    art_url: Option<String>,
    length_us: Option<i64>,
}

impl Metadata {
    fn to_dbus(&self) -> HashMap<String, OwnedValue> {
        let mut map = HashMap::new();
        let mut put = |key: &str, value: Value<'_>| {
            if let Ok(owned) = value.try_to_owned() {
                map.insert(key.to_string(), owned);
            }
        };
        let path = ObjectPath::try_from(self.track_id.as_str()).unwrap_or_else(|_| ObjectPath::from_static_str_unchecked(NO_TRACK));
        put("mpris:trackid", Value::from(path));
        put("xesam:title", Value::from(self.title.as_str()));
        if let Some(artist) = &self.artist {
            put("xesam:artist", Value::from(vec![artist.as_str()]));
        }
        if let Some(album) = &self.album {
            put("xesam:album", Value::from(album.as_str()));
        }
        if let Some(art) = &self.art_url {
            put("mpris:artUrl", Value::from(art.as_str()));
        }
        if let Some(length) = self.length_us {
            put("mpris:length", Value::from(length));
        }
        map
    }
}

#[derive(Clone, Debug)]
struct Snapshot {
    status: &'static str,
    volume: f64,
    archive: bool,
    metadata: Metadata,
    position_us: i64,
    /// The position advances with the clock (archive, playing).
    advancing: bool,
    at: Instant,
}

impl Default for Snapshot {
    fn default() -> Self {
        Snapshot {
            status: "Stopped",
            volume: 0.8,
            archive: false,
            metadata: Metadata { track_id: NO_TRACK.into(), title: "KEXP 90.3 FM".into(), ..Default::default() },
            position_us: 0,
            advancing: false,
            at: Instant::now(),
        }
    }
}

impl Snapshot {
    fn position(&self) -> i64 {
        if self.advancing { self.position_us + self.at.elapsed().as_micros() as i64 } else { self.position_us }
    }
}

type Shared = Arc<Mutex<Snapshot>>;

struct Root;

#[zbus::interface(name = "org.mpris.MediaPlayer2")]
impl Root {
    fn raise(&self) {
        post(Command::OpenWindow);
    }
    fn quit(&self) {
        post(Command::Quit);
    }
    #[zbus(property)]
    fn can_quit(&self) -> bool {
        true
    }
    #[zbus(property)]
    fn can_raise(&self) -> bool {
        true
    }
    #[zbus(property)]
    fn has_track_list(&self) -> bool {
        false
    }
    #[zbus(property)]
    fn identity(&self) -> String {
        APP_NAME.into()
    }
    #[zbus(property)]
    fn desktop_entry(&self) -> String {
        APP_ID.into()
    }
    #[zbus(property)]
    fn supported_uri_schemes(&self) -> Vec<String> {
        Vec::new()
    }
    #[zbus(property)]
    fn supported_mime_types(&self) -> Vec<String> {
        Vec::new()
    }
}

struct PlayerIface {
    state: Shared,
}

impl PlayerIface {
    fn get(&self) -> Snapshot {
        self.state.lock().unwrap().clone()
    }
}

#[zbus::interface(name = "org.mpris.MediaPlayer2.Player")]
impl PlayerIface {
    fn next(&self) {
        post(Command::NextSong);
    }
    fn previous(&self) {
        post(Command::PreviousSong);
    }
    fn pause(&self) {
        post(Command::Pause);
    }
    fn play_pause(&self) {
        post(Command::Toggle);
    }
    fn stop(&self) {
        post(Command::Stop);
    }
    fn play(&self) {
        post(Command::Play);
    }
    fn seek(&self, offset: i64) {
        post(Command::SeekBy(offset));
    }
    fn set_position(&self, track_id: ObjectPath<'_>, position: i64) {
        post(Command::SetPosition(track_id.to_string(), position));
    }
    fn open_uri(&self, _uri: &str) {}

    #[zbus(signal)]
    async fn seeked(emitter: &SignalEmitter<'_>, position: i64) -> zbus::Result<()>;

    #[zbus(property)]
    fn playback_status(&self) -> String {
        self.get().status.into()
    }
    #[zbus(property)]
    fn rate(&self) -> f64 {
        1.0
    }
    #[zbus(property)]
    fn set_rate(&self, _rate: f64) {}
    #[zbus(property)]
    fn metadata(&self) -> HashMap<String, OwnedValue> {
        self.get().metadata.to_dbus()
    }
    #[zbus(property)]
    fn volume(&self) -> f64 {
        self.get().volume
    }
    #[zbus(property)]
    fn set_volume(&self, volume: f64) {
        post(Command::SetVolume((volume.clamp(0.0, 1.0) * 100.0).round() as i32));
    }
    #[zbus(property(emits_changed_signal = "false"))]
    fn position(&self) -> i64 {
        self.get().position()
    }
    #[zbus(property)]
    fn minimum_rate(&self) -> f64 {
        1.0
    }
    #[zbus(property)]
    fn maximum_rate(&self) -> f64 {
        1.0
    }
    #[zbus(property)]
    fn can_go_next(&self) -> bool {
        self.get().archive
    }
    #[zbus(property)]
    fn can_go_previous(&self) -> bool {
        self.get().archive
    }
    #[zbus(property)]
    fn can_play(&self) -> bool {
        true
    }
    #[zbus(property)]
    fn can_pause(&self) -> bool {
        true
    }
    #[zbus(property)]
    fn can_seek(&self) -> bool {
        self.get().archive
    }
    #[zbus(property)]
    fn can_control(&self) -> bool {
        true
    }
}

enum Message {
    Update(Snapshot),
    Seeked(i64),
    Close,
}

pub struct Mpris {
    tx: mpsc::UnboundedSender<Message>,
}

impl Mpris {
    pub fn start() -> Self {
        let (tx, mut rx) = mpsc::unbounded_channel::<Message>();
        let state: Shared = Arc::default();
        rt::runtime().spawn(async move {
            let connection = async {
                zbus::connection::Builder::session()?
                    .serve_at(OBJECT_PATH, Root)?
                    .serve_at(OBJECT_PATH, PlayerIface { state: state.clone() })?
                    .build()
                    .await
            }
            .await;
            let connection: zbus::Connection = match connection {
                Ok(connection) => connection,
                Err(err) => {
                    log::warn!("media keys unavailable (no session bus): {err}");
                    return;
                }
            };
            // A second copy (another user's session, a test run) takes the
            // spec's per-instance name instead of giving up.
            let unqueued = || zbus::fdo::RequestNameFlags::DoNotQueue.into();
            if let Err(err) = connection.request_name_with_flags(BUS_NAME, unqueued()).await {
                let instance = format!("{BUS_NAME}.instance{}", std::process::id());
                log::info!("{BUS_NAME} is taken ({err}); using {instance}");
                if let Err(err) = connection.request_name_with_flags(instance.as_str(), unqueued()).await {
                    log::warn!("could not register {instance} (media keys): {err}");
                    return;
                }
            }
            let Ok(iface) = connection.object_server().interface::<_, PlayerIface>(OBJECT_PATH).await else { return };
            while let Some(message) = rx.recv().await {
                let emitter = iface.signal_emitter();
                match message {
                    Message::Update(new) => {
                        let old = std::mem::replace(&mut *state.lock().unwrap(), new.clone());
                        let player = iface.get().await;
                        if old.status != new.status {
                            let _ = player.playback_status_changed(emitter).await;
                        }
                        if old.metadata != new.metadata {
                            let _ = player.metadata_changed(emitter).await;
                        }
                        if old.volume != new.volume {
                            let _ = player.volume_changed(emitter).await;
                        }
                        if old.archive != new.archive {
                            let _ = player.can_go_next_changed(emitter).await;
                            let _ = player.can_go_previous_changed(emitter).await;
                            let _ = player.can_seek_changed(emitter).await;
                        }
                    }
                    Message::Seeked(position) => {
                        let _ = PlayerIface::seeked(emitter, position).await;
                    }
                    Message::Close => break,
                }
            }
            drop(connection);
        });
        Mpris { tx }
    }

    fn snapshot(app: &App) -> Snapshot {
        let p = app.player.borrow();
        let sp = app.showplaylist.borrow();
        let np = app.nowplaying.borrow();
        let archive = sp.active() && !p.is_live();
        // Connecting/buffering counts as playing, so controllers show "on".
        let status = if p.is_playing() {
            "Playing"
        } else if p.is_live() {
            "Stopped"
        } else {
            "Paused" // the archive resumes
        };

        // The "track" is the show while in the archive (so seeking spans it),
        // or the current play while live.
        let track_id = match (&sp.show, &np.track) {
            (Some(show), _) if archive => show_track_id(show.show_id),
            (_, Some(track)) => format!("/kexp/play/{}", track.play_id),
            _ => NO_TRACK.into(),
        };
        let mut metadata = Metadata { track_id, title: "KEXP 90.3 FM".into(), ..Default::default() };
        if let Some(track) = &np.track {
            metadata.title = track.title.clone();
            metadata.artist = Some(track.artist.clone()).filter(|a| !a.is_empty());
            let album = if track.album.is_empty() { np.show.as_ref().map(|s| s.label()).unwrap_or_default() } else { track.album.clone() };
            metadata.album = Some(album).filter(|a| !a.is_empty());
        }
        if let Some(path) = &np.artwork_path {
            metadata.art_url = url::Url::from_file_path(path).ok().map(String::from);
        }
        if let (true, Some(start), Some(end)) = (archive, sp.start, sp.end) {
            metadata.length_us = Some((end - start).num_microseconds().unwrap_or(0));
        }

        let position_us = match (p.airtime(), sp.start) {
            (Some(when), Some(start)) => (when - start).num_microseconds().unwrap_or(0).max(0),
            _ => 0,
        };
        Snapshot {
            status,
            volume: p.volume() as f64 / 100.0,
            archive,
            metadata,
            position_us,
            advancing: archive && p.status() == Status::Playing,
            at: Instant::now(),
        }
    }

    pub fn publish(&self, app: &App) {
        let _ = self.tx.send(Message::Update(Self::snapshot(app)));
    }

    pub fn seeked(&self, app: &App) {
        let position = Self::snapshot(app).position_us;
        let _ = self.tx.send(Message::Seeked(position));
    }

    pub fn close(&self) {
        let _ = self.tx.send(Message::Close);
    }
}
