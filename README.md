# KEXP

A system tray player for KEXP 90.3 FM, made for KDE Plasma and other Linux desktops.

- Plays the live stream in high quality (AAC 160 kbps) or standard quality
  (MP3 128 kbps).
- Plays any show from the last two weeks of KEXP's archive, with a seek bar
  that shows where each song starts, and previous/next song buttons.
- Works with media keys, Plasma's media controls, the lock screen and KDE
  Connect.
- Lists the songs played recently, each with a heart to save it to Spotify.
- Evens out the volume between live and archived shows, with sound presets
  and a choice of output device.
- Shows a desktop notification with the title, artist, album and cover art
  when the song changes.
- Saves songs you like to a **KEXP Favorites** playlist on Spotify.
- Its tray icon is four bars that move with the music.
- Follows your Plasma theme: colour scheme, icons, fonts, light and dark panels.

![Now Playing window](docs/screenshots/window-live.png)

<sub>The screenshots use made-up demo songs and shows with generated artwork.
Regenerate them with `scripts/make_screenshots.py`.</sub>

## Install

### CachyOS / Arch Linux

```sh
./packaging/arch/build.sh --install
```

This compiles the app with Cargo, builds a pacman package from the source
tree and installs it. Any missing build tools (`cargo`) are installed with
`sudo pacman`. Then start **KEXP**
from the application launcher, or run `kexp`.

- **Start at login:** `cp /usr/share/applications/kexp.desktop ~/.config/autostart/`
- **Uninstall:** `sudo pacman -R kexp`

### Other distributions

To run, KEXP needs Qt 6 and GStreamer 1.20 or newer with these plugins:

| What | Why | Debian / Ubuntu | Fedora |
|---|---|---|---|
| Base plugins | Playback, format conversion, volume | `gstreamer1.0-plugins-base` | `gstreamer1-plugins-base` |
| Good plugins | HTTPS streaming, MP3, equalizer, compressor, limiter | `gstreamer1.0-plugins-good` | `gstreamer1-plugins-good` |
| libav plugin | AAC decoding (the default *High quality* stream) | `gstreamer1.0-libav` | `gstreamer1-plugin-libav` |
| PulseAudio plugin | Sound output (`pulsesink`) | `gstreamer1.0-pulseaudio` | included in good plugins |
| PipeWire plugin | Lists output devices in the **Output** menu | `gstreamer1.0-pipewire` | `pipewire-gstreamer` |
| TLS for GLib | The streams are HTTPS | `glib-networking` | `glib-networking` |
| PulseAudio server | PipeWire's PulseAudio service | `pipewire-pulse` | `pipewire-pulseaudio` |
| Qt Wayland (recommended) | Native windows on Wayland; without it Qt uses XWayland | `qt6-wayland` | `qt6-qtwayland` |
| Breeze icons (recommended) | Icons in the window and menus | `breeze-icon-theme` | `breeze-icon-theme` |

```sh
# Debian / Ubuntu
sudo apt install gstreamer1.0-plugins-base gstreamer1.0-plugins-good \
    gstreamer1.0-libav gstreamer1.0-pulseaudio gstreamer1.0-pipewire \
    glib-networking pipewire-pulse qt6-wayland breeze-icon-theme

# Fedora
sudo dnf install gstreamer1-plugins-base gstreamer1-plugins-good \
    gstreamer1-plugin-libav pipewire-gstreamer glib-networking \
    pipewire-pulseaudio qt6-qtwayland breeze-icon-theme
```

Building also needs Rust 1.85 or newer (Cargo), a C/C++ compiler, `pkg-config`, `qmake6`, and the
development headers for GLib, GStreamer, fontconfig and Qt 6:

```sh
# Debian / Ubuntu
sudo apt install build-essential pkg-config libglib2.0-dev libgstreamer1.0-dev \
    libfontconfig-dev qt6-base-dev qmake6

# Fedora
sudo dnf install gcc gcc-c++ pkgconf-pkg-config glib2-devel gstreamer1-devel \
    fontconfig-devel qt6-qtbase-devel
```

If Cargo prints `Could not find a Qt installation`, the build still finishes,
but the app quits as soon as it starts. Install the Qt 6 packages above and
rebuild. If you have more than one Qt installed, point `QMAKE` at the Qt 6
one, for example `QMAKE=/usr/bin/qmake6 cargo build --release`.

```sh
cargo build --release
install -Dm755 target/release/kexp ~/.local/bin/kexp
install -Dm644 data/kexp.desktop ~/.local/share/applications/kexp.desktop
install -Dm644 resources/icons/kexp-bars.svg \
    ~/.local/share/icons/hicolor/scalable/apps/kexp-bars.svg
```

On GNOME, tray icons need the AppIndicator extension.

## Using it

### The tray icon

![Tray icon on light and dark panels](docs/screenshots/tray-animation.gif)

| Action | What it does |
|---|---|
| Left click | Play / stop |
| Middle click | Mute / unmute |
| Right click | Open the menu |

While playing, the four bars follow the music: bass, low mids, high mids and
treble, from left to right. Each bar rests near half height and jumps with
beats and accents. While connecting or buffering, the bars ripple slowly.
When stopped, they stand still. To turn the motion off, untick **Animate
tray icon** in the menu.

### The menu

![Tray menu with the archive open](docs/screenshots/tray-menu.png)

| Item | What it does |
|---|---|
| *Current song* | Opens the Now Playing window. Shows the cover art and "title — artist". |
| Save to KEXP Favorites | Saves the current song to your Spotify playlist (see [Spotify](#spotify)). Shows a filled heart once saved. |
| *Status line* | What is happening, and what is playing: live or an archived show. |
| Play / Stop | Starts or stops playback. |
| Listen live | Switches to the live broadcast. |
| Archive | Lists the last two weeks of shows by name. Pick a show, then an airing. |
| Quality | Chooses the live stream: AAC 160 kbps or MP3 128 kbps. |
| Volume | Mute, plus volume steps. The window has a slider. |
| Sound | Sound presets (Normal, More bass, Brighter, Clearer voices, Late night) and **Even out volume**. See [Sound](#sound). |
| Output | Plays through the system default, or a device you choose (speakers, headphones, HDMI…). |
| Spotify | Connect or disconnect your account, and open the KEXP Favorites playlist. |
| Play on startup | Starts playing when the app launches. |
| Song notifications | Shows a notification on each song change. |
| Animate tray icon | Turns the moving bars on or off. |

### The Now Playing window

Open it from the first menu item, or with `kexp --window`. It shows the cover
art, title, artist, album and year, and the show and host. Below are
play/stop, a heart to save the song to Spotify, mute and a volume slider. Then
come the status, a **Live** button (only while playing the archive) and an
**Archive** button with the same show list as the tray menu.

**Recently played** lists the last dozen songs, newest first, with cover art
and the time each one aired. Each has a heart to save it to Spotify. While
you're playing the archive, click a song to play from it.

While playing the archive, the window also shows:

- **A seek bar** spanning the show, from its start time to its end time. Each
  song is a separate piece of the bar, and the song you're hearing is drawn
  taller. Hover over the bar to see which song played when. Click or drag to
  move.
- **Previous song / back 15 minutes / forward 15 minutes / next song**
  buttons, either side of play. Previous song works like a CD player: it goes
  back to the start of the current song, or, in its first few seconds, to the
  song before.

![Now Playing window, dark colour scheme, playing the archive](docs/screenshots/window-archive-dark.png)

| Key | What it does |
|---|---|
| Space | Play / stop |
| M | Mute / unmute |
| F | Save the song to KEXP Favorites |
| ← / → | Previous / next song (archive) |
| Shift+← / Shift+→ | Back / forward 15 minutes (archive) |
| Esc or Ctrl+W | Close the window (the app keeps running in the tray) |
| Ctrl+Q | Quit |

### The archive

Open **Archive** in the tray menu or the window, pick a show (listed A–Z,
ignoring a leading "The"), then one of its airings, newest first (for example
*Yesterday, 7:00 AM · Host*). The show plays from its start and carries on
into whatever aired next, like listening to the radio at that time.

- The status line shows the show and when the audio was broadcast, for
  example *Archive: The Morning Show, Thu 3 Dec, 7:42 AM*.
- **Stop** then **Play** resumes where you left off.
- Move around with the window's seek bar, the previous/next song buttons, the
  arrow keys, or your media keys.
- Song titles, cover art and notifications follow the archive.
- **Listen live** (tray) or **Live** (window) goes back to the broadcast.

KEXP keeps about 14 days of shows. Recordings appear in 3-hour blocks, a few
hours after broadcast. If you pick something not published yet, a
notification says so and the app switches to the live stream. The archive
comes in one quality (MP3, 128 kbps), so the Quality menu applies to live
only.

### Media keys and Plasma's media controls

KEXP shows up wherever Plasma lists media players: the **Media Player**
widget in the panel or system tray, the lock screen, and KDE Connect on your
phone. The play/pause key on your keyboard works too.

- **Live:** play and stop, with the current song and cover art. Live has no
  pause: Play always rejoins the broadcast.
- **Archive:** also previous and next song, and a position bar spanning the
  show that you can drag. Pause keeps your place.
- Clicking the player's name (or *Raise*) opens the Now Playing window.

### Sound

Open **Sound** in the tray menu.

- **Even out volume** (on by default). The live stream is mastered louder than
  most archived shows, and archived shows differ from each other. This keeps
  them at a similar loudness. It adjusts slowly (about 1 dB a second), so it
  never pumps with the music. It only turns quiet material up by as much as
  needed, and a limiter stops the boost from ever clipping.
- **Presets:**

  | Preset | What it does |
  |---|---|
  | Normal | Untouched. |
  | More bass | +5 dB in the low end. |
  | Brighter | +4 dB in the treble. |
  | Clearer voices | Less boom, more presence: easier to follow talk on a laptop. |
  | Late night | Softens loud peaks and trims the bass, for low-volume listening. |

**Output** chooses where the sound goes. The list updates when you plug a
device in or out. If the device you chose is unplugged, the app uses the
system default until it's back. In Plasma's volume control, the stream is
listed as *KEXP* with the app icon, so you can also move it there.

### Notifications

On each new song, a Plasma notification shows the title, artist, album and
cover art. If you're still looking at the previous song's popup, the new one
replaces it. Otherwise a fresh popup appears. Past songs stay in Plasma's
notification history under *KEXP*, so the history works as a list of what
played. Air breaks don't notify. A notification also appears if the stream
drops (the app reconnects by itself) or an archived show isn't available yet.

When Spotify is connected, song notifications have a **♥ Save to Spotify**
button.

Turn song notifications off with **Song notifications** in the menu. For more
control (sounds, history, Do Not Disturb), go to *System Settings →
Notifications → Applications → KEXP*.

### Spotify

Save the song you're hearing, live or from the archive, to a private Spotify
playlist called **KEXP Favorites**. Use the heart in the tray menu or the
window (key **F**), or the button on the song notification. The playlist is
created the first time you save a song. A notification confirms each save, or
says the song is already there or wasn't found on Spotify.

**One-time setup.** Spotify only lets apps like this connect through a Spotify
app that you register yourself. Choose **Spotify → Connect…** in the tray menu.
The dialog walks you through these steps:

1. Open the [Spotify Developer Dashboard](https://developer.spotify.com/dashboard)
   and choose **Create app**. Any name works.
2. Under **Redirect URIs**, add `http://127.0.0.1/callback`, and tick
   **Web API**.
3. Open the app's **Settings** and copy its **Client ID** and **Client
   secret** (*View client secret*) into the dialog. Choose **Connect in
   browser**, approve access on Spotify's page, and you're done.

Spotify requires the owner of that app to have **Premium**. Other people can
use your app if you add them under **User Management** (up to five accounts).
The app asks only for permission to create playlists and add songs to them
(`playlist-modify-private`, `playlist-modify-public`), to read your
playlists so a song is never added twice (`playlist-read-private`), and to
read your account's country so searches find versions available to you
(`user-read-private`). If
Spotify grants less than that, the sign-in is refused with a message saying
what's missing.

If you connected with an earlier version of KEXP, or Spotify reports a
missing permission, the Spotify menu says **Sign-in needs renewing**: choose
**Reconnect…** (add the Client Secret if asked) and approve again.

**Finding the song.** KEXP's playlist sometimes logs titles differently from
Spotify (*(edit)*, *feat.*, *Live on KEXP*, accents). The app tidies these up,
tries a few searches from exact to loose, and only saves a close match, so a
wrong song is never added. Songs that aren't on Spotify are reported as not
found.

### Command line

```
kexp            start in the tray
kexp --play     start playing straight away
kexp --window   open the Now Playing window
kexp -v         log details to the terminal (for troubleshooting)
```

### Settings and files

| Path | Contents |
|---|---|
| `~/.config/kexp/config.json` | Quality, volume, mute, sound preset, output device and the menu options. Saved automatically. |
| `~/.config/kexp/spotify.json` | Spotify Client ID and Secret, sign-in tokens and saved songs. Readable only by you. **Disconnect** removes everything except the Client ID and Secret. |
| `~/.cache/kexp/artwork/` | Cover art cache (newest 200 images). Safe to delete. |

## How it fits into Plasma

- **The window** sets no colours or fonts of its own. It reads your colour
  scheme and font from `~/.config/kdeglobals`, uses Breeze icons drawn in your
  colours, and follows theme changes within a couple of seconds.
- **The tray icon** is the four-bar logo, standing still when stopped and
  moving while playing. The app draws it in the panel's text colour. It reads that from your Plasma style (`~/.config/plasmarc`) and
  colour scheme (`~/.config/kdeglobals`), and redraws when you change either.
- **The menu and notifications** are drawn by Plasma itself, so they always
  match your theme.

## Troubleshooting

| Problem | What to check |
|---|---|
| No tray icon | Your desktop needs StatusNotifierItem support (on GNOME, the AppIndicator extension). Run `kexp -v` for errors. |
| No song notifications | Check that **Song notifications** is ticked, that Do Not Disturb is off, and *System Settings → Notifications → Applications → KEXP*. Air breaks never notify. |
| The window ignores my theme | The window follows the colour scheme and font in `~/.config/kdeglobals`, and Breeze icons (`breeze-icons`). Other desktops get Breeze's light colours. |
| "Not in the archive yet" | That part of the show hasn't been published. Try again in a few hours. |
| Spotify sign-in fails | Check that the redirect URI is exactly `http://127.0.0.1/callback`, that **Web API** is ticked, and that the app's owner has Premium. Another account must be added under **User Management**. "Check the Client ID and Client Secret" means one of them is wrong, or the secret was rotated in the dashboard. |
| "Not found on Spotify" | The song isn't on Spotify, or is listed too differently to match safely. Search for it in Spotify instead. |
| No sound | Check **Output** in the tray menu, and that *KEXP* isn't muted in Plasma's volume control. Run `kexp -v` to see GStreamer errors; a missing plugin package shows up there. Install the packages listed under [Other distributions](#other-distributions) (on Arch: `gst-plugins-good`, `gst-libav`). If only *Standard quality* plays, the libav plugin is missing. |
| No media controls | Another copy of KEXP may already be running. Check with `busctl --user list \| grep mpris`. |
| Silence after a network drop | The app retries after 2 s, 4 s, 8 s and so on, up to once a minute. The status line shows "Reconnecting…". |

## How it works

- **Live stream:** Stop closes the connection, so the next Play always starts
  at the current broadcast instead of from a buffer.
- **Playlist:** song details come from KEXP's public API (`api.kexp.org`). The
  app checks it every 15 seconds, only while playing or while the window is
  open. For the archive, it asks which song was playing at the time being
  heard.
- **Audio engine:** GStreamer. Audio is decoded, converted to 44.1 kHz float,
  then runs through the volume leveller, a three-band EQ, a compressor (Late
  night only) and a limiter (only while the leveller boosts), and out to
  PipeWire (through its PulseAudio service). The network buffer holds 4 seconds, so short Wi-Fi drops don't
  interrupt the music.
- **Archive:** KEXP's API gives the 3-hour archive file holding a given moment,
  and the offset into it. GStreamer opens the file and seeks there directly.
  Seeking within the file is instant; a seek into another block looks that
  block up first.
- **Seek bar:** the songs come from the playlist for the show's time span. The
  air time of what you hear is the file's start time plus the playback
  position.
- **Even out volume:** measures the loudness of what you've just heard (RMS,
  ignoring silence), averaged over about 10 seconds, and moves the gain
  towards −16 dBFS, within −6 to +9 dB.
- **Media controls:** an MPRIS2 service on the session bus
  (`org.mpris.MediaPlayer2.kexp`).
- **Spotify:** sign-in uses Spotify's Authorization Code flow, with PKCE. The browser
  returns to a one-time listener on 127.0.0.1, with a random `state` value
  that must match. The app then exchanges the code for tokens, authenticating
  with your Spotify app's Client ID and Secret, and renews the token the same
  way. Before adding a song, the app checks the playlist so
  nothing is added twice, even after reconnecting.
- **Tray bars:** the app keeps a copy of the decoded audio, time-stamped, and
  analyses each part as it is heard, so the bars stay in step with the sound
  even with the network buffer. It measures four frequency bands 15 times a
  second and compares each band with its own recent average.

## Development

```sh
cargo run -- -v -w   # run from the source tree, with logging and the window open
cargo test           # run the tests
cargo clippy         # lint
```

To regenerate the README screenshots after changing the UI (needs the pacman
`pyside6`, `python-dbus`, `python-numpy` and `python-pillow`):

```sh
python3 scripts/make_screenshots.py
```

It runs the app, muted and offscreen, against a stand-in KEXP server with demo
songs (the hidden `KEXP_API` setting points the app at it).

To check the look against the real station, save the window and dialogs as
images (hidden test options; `--archive-hours-ago` plays the archive from that
many hours back):

```sh
cargo run -- --snapshot /tmp/window.png                         # also window-spotify.png, window-about.png
cargo run -- --snapshot /tmp/archive.png --archive-hours-ago 5
```

### Source layout

```
src/
  main.rs            Command line (clap, logging)
  app.rs             Starts the event loop and connects the parts
  rt.rs              Threads: the UI thread and a small tokio runtime for I/O
  player.rs          GStreamer playback, seeking, sound processing, outputs
  loudness.rs        Volume leveller (unit tested)
  api.rs             Client for api.kexp.org
  archive.rs         Two-week show list, archive stream lookup
  showplaylist.rs    The archived show's songs; previous/next song, skipping
  nowplaying.rs      Playlist polling (live or archive time), recent songs, cover art
  mpris.rs           Media keys and Plasma media controls (MPRIS2 over D-Bus)
  spotify.rs         Spotify sign-in, search and KEXP Favorites playlist (spotify/tests.rs)
  spotify_match.rs   Matching KEXP plays to Spotify tracks (unit tested)
  spotify_errors.rs  Readable Spotify error messages (unit tested)
  dialogs.rs         "Connect Spotify" setup dialog, About box
  tracks.rs          API response parsing (unit tested)
  text.rs            Menu, time and status texts in the system locale
  notifier.rs        Desktop notifications (freedesktop D-Bus)
  spectrum.rs        Audio -> four bar levels (unit tested)
  visualizer.rs      Reads the player's audio, draws bar frames
  icons.rs           Plasma colours and fonts, theme icons, tray bars
  tray.rs            Tray icon and menu (StatusNotifierItem)
  window.rs          Now Playing window
  config.rs          Settings file
ui/                  Slint markup: window, seek bar, widgets, dialogs
resources/icons/     App icon and tray icon (SVG)
data/kexp.desktop    Launcher entry (also used for autostart)
packaging/arch/      PKGBUILD and build script
scripts/             Screenshot generator (Python)
docs/screenshots/    README images
```
