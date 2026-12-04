# KEXP

A system tray player for KEXP 90.3 FM, made for KDE Plasma and other Linux desktops.

- Plays the live stream in high quality (AAC 160 kbps) or standard quality
  (MP3 128 kbps).
- Plays any show from the last two weeks of KEXP's archive.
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

This builds a pacman package from the source tree and installs it. Any
missing build tools are installed with `sudo pacman`. Then start **KEXP**
from the application launcher, or run `kexp`.

- **Start at login:** `cp /usr/share/applications/kexp.desktop ~/.config/autostart/`
- **Uninstall:** `sudo pacman -R kexp`

### Other distributions

You need Python 3.11 or newer, PySide6 6.8 or newer with Qt Multimedia,
numpy, and `notify-send` (libnotify). Use your distribution's PySide6 package
rather than pip's: pip's bundles its own Qt, which cannot load the Plasma
theme.

```sh
pip install --user --no-deps .   # dependencies come from your distribution
install -Dm644 data/kexp.desktop ~/.local/share/applications/kexp.desktop
install -Dm644 src/kexp/resources/icons/kexp.svg \
    ~/.local/share/icons/hicolor/scalable/apps/kexp.svg
install -Dm644 src/kexp/resources/icons/kexp-tray.svg \
    ~/.local/share/icons/hicolor/scalable/status/kexp-tray.svg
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
| Spotify | Connect or disconnect your account, and open the KEXP Favorites playlist. |
| Play on startup | Starts playing when the app launches. |
| Song notifications | Shows a notification on each song change. |
| Animate tray icon | Turns the moving bars on or off. |

### The Now Playing window

Open it from the first menu item, or with `kexp --window`. It shows the cover
art, title, artist, album and year, and the show and host. Below are
play/stop, a heart to save the song to Spotify, mute and a volume slider. At the bottom are the status, a **Live**
button (only while playing the archive) and an **Archive** button with the
same show list as the tray menu.

![Now Playing window, dark colour scheme, playing the archive](docs/screenshots/window-archive-dark.png)

| Key | What it does |
|---|---|
| Space | Play / stop |
| M | Mute / unmute |
| F | Save the song to KEXP Favorites |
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
- Song titles, cover art and notifications follow the archive.
- **Listen live** (tray) or **Live** (window) goes back to the broadcast.

KEXP keeps about 14 days of shows. Recordings appear in 3-hour blocks, a few
hours after broadcast. If you pick something not published yet, a
notification says so and the app switches to the live stream. The archive
comes in one quality (MP3, 128 kbps), so the Quality menu applies to live
only.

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
3. Copy the app's **Client ID** into the dialog and choose **Connect in
   browser**. Approve access on Spotify's page, and you're done.

Spotify requires the owner of that app to have **Premium**. Other people can
use your app if you add them under **User Management** (up to five accounts).
The app only asks for permission to read and edit your playlists.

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
| `~/.config/kexp/config.json` | Quality, volume, mute and the menu options. Saved automatically. |
| `~/.config/kexp/spotify.json` | Spotify Client ID, sign-in tokens and saved songs. Readable only by you. Removed by **Disconnect** (except the Client ID). |
| `~/.cache/kexp/artwork/` | Cover art cache (newest 200 images). Safe to delete. |

## How it fits into Plasma

- **The window** sets no colours or fonts of its own. It uses your colour
  scheme, Breeze icons and system fonts, and follows theme changes straight
  away. This needs the system PySide6 (the pacman package) and
  `plasma-integration`.
- **The tray icon**, when stopped, is a one-colour icon that Plasma recolours
  to suit the panel. While animating, the app draws each frame in the panel's
  text colour. It reads that from your Plasma style (`~/.config/plasmarc`) and
  colour scheme (`~/.config/kdeglobals`), and redraws when you change either.
- **The menu and notifications** are drawn by Plasma itself, so they always
  match your theme.

## Troubleshooting

| Problem | What to check |
|---|---|
| No tray icon | Your desktop needs StatusNotifierItem support (on GNOME, the AppIndicator extension). Run `kexp -v` for errors. |
| No song notifications | Check that **Song notifications** is ticked, that Do Not Disturb is off, and *System Settings → Notifications → Applications → KEXP*. Air breaks never notify. |
| The window ignores my theme | You are probably running a pip-installed PySide6. Use the distribution package. |
| "Not in the archive yet" | That part of the show hasn't been published. Try again in a few hours. |
| Spotify sign-in fails | Check that the redirect URI is exactly `http://127.0.0.1/callback`, that **Web API** is ticked, and that the app's owner has Premium. Another account must be added under **User Management**. |
| "Not found on Spotify" | The song isn't on Spotify, or is listed too differently to match safely. Search for it in Spotify instead. |
| Silence after a network drop | The app retries after 2 s, 4 s, 8 s and so on, up to once a minute. The status line shows "Reconnecting…". |

## How it works

- **Live stream:** Stop closes the connection, so the next Play always starts
  at the current broadcast instead of from a buffer.
- **Playlist:** song details come from KEXP's public API (`api.kexp.org`). The
  app checks it every 15 seconds, only while playing or while the window is
  open. For the archive, it asks which song was playing at the time being
  heard.
- **Archive:** Qt's player can't jump to a point inside KEXP's long archive MP3s
  (the jump stalls). So the app runs a small relay on 127.0.0.1. The relay
  works out the byte position from the MP3's bitrate, requests the file from
  there, and passes the audio to the player. It only accepts connections from
  this computer, only forwards to KEXP's archive server, and needs a random
  code that changes each run.
- **Spotify:** sign-in uses Spotify's browser flow for desktop apps (PKCE),
  so no secret is stored in the app. The browser returns to a one-time
  listener on 127.0.0.1. Before adding a song, the app checks the playlist so
  nothing is added twice, even after reconnecting.
- **Tray bars:** the app reads a copy of the decoded audio, measures four
  frequency bands 15 times a second, and compares each band with its own
  recent average.

## Development

```sh
python -m venv --system-site-packages .venv   # reuse the system PySide6 and numpy
source .venv/bin/activate
pip install -e '.[dev]'

kexp -v -w         # run from the source tree, with logging and the window open
pytest             # run the tests
ruff check .       # lint
```

Running from the source tree, the stopped tray icon follows the app's colour
scheme rather than the panel's, because the icon isn't installed in the icon
theme.

To regenerate the screenshots after changing the UI:

```sh
QT_QPA_PLATFORM=offscreen QT_QPA_PLATFORMTHEME=kde python3 scripts/make_screenshots.py
```

### Source layout

```
src/kexp/
  __main__.py        Command line (argparse, logging)
  app.py             Starts Qt and connects the parts
  player.py          Live and archive playback, reconnection, air time
  api.py             Async client for api.kexp.org
  archive.py         Two-week show list, archive stream lookup
  archive_proxy.py   Local relay that starts archive MP3s at a given time
  mp3.py             MP3 header parsing, for time -> byte position
  nowplaying.py      Playlist polling (live or archive time), cover art
  spotify.py         Spotify sign-in, search and KEXP Favorites playlist
  spotify_match.py   Matching KEXP plays to Spotify tracks (no Qt; unit tested)
  spotify_dialog.py  "Connect Spotify" setup dialog
  tracks.py          API response parsing (no Qt; unit tested)
  notifier.py        Desktop notifications via notify-send
  spectrum.py        Audio -> four bar levels (numpy; unit tested)
  visualizer.py      Reads the player's audio, emits bar frames
  icons.py           Theme icons, tray bars, panel colour lookup
  menus.py           Archive menu and label helpers
  tray.py            Tray icon, menu, song notifications
  window.py          Now Playing window
  config.py          Settings file
  resources/icons/   App icon and tray icon (SVG)
data/kexp.desktop    Launcher entry (also used for autostart)
packaging/arch/      PKGBUILD and build script
scripts/             Screenshot generator
tests/               pytest tests
docs/screenshots/    README images
```
