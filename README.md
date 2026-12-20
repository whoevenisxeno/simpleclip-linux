<p align="center">
  <img src="docs/screenshots/banner.png?v=4" alt="SimpleClip, instant replay for Linux. Why go extra, when you can go simple." width="100%">
</p>

<p align="center">
  <a href="https://github.com/whoevenisxeno/simpleclip-linux/releases/latest"><img src="https://img.shields.io/github/v/release/whoevenisxeno/simpleclip-linux?label=release&color=1f6bff&style=for-the-badge" alt="The latest release"></a>
  <img src="https://img.shields.io/badge/Linux-Wayland%20%2F%20X11-101013?style=for-the-badge" alt="Linux, Wayland and X11">
  <a href="LICENSE"><img src="https://img.shields.io/badge/licence-MIT-101013?style=for-the-badge" alt="MIT licence"></a>
</p>

<p align="center">
  SimpleClip keeps the last moments of your screen in memory.<br>
  Something good happens, you press <kbd>Alt</kbd> + <kbd>F10</kbd>, and it is an MP4.<br>
  No record button, no account, nothing uploaded.
</p>

<p align="center">
  <a href="#install"><b>Install</b></a> &nbsp;·&nbsp;
  <a href="#what-you-get"><b>Features</b></a> &nbsp;·&nbsp;
  <a href="#add-ons"><b>Add-ons</b></a> &nbsp;·&nbsp;
  <a href="#build-from-source"><b>Build</b></a> &nbsp;·&nbsp;
  <a href="CHANGELOG.md"><b>Changelog</b></a>
</p>

This is the Linux version of [SimpleClip for Windows](https://github.com/whoevenisxeno/simpleclip-windows):
the same app with the same features and the same look, on Wayland, X11 and PipeWire.

## Install

```sh
git clone https://github.com/whoevenisxeno/simpleclip-linux && cd simpleclip-linux && ./packaging/install.sh
```

That builds SimpleClip and installs it for your user only, into `~/.local/bin`, with a launcher in
your app menu. It never asks for root. Then open SimpleClip, follow the setup guide, and press
<kbd>Alt</kbd> + <kbd>F10</kbd> whenever something is worth keeping.

To update, run `git pull && ./packaging/install.sh` in the same folder, or accept the update the app
offers. To uninstall, run `~/.local/share/simpleclip/uninstall.sh`. Your clips are never touched.

**What you need first:** Wayland or X11 with PipeWire, and the build tools and libraries below.
FFmpeg has to be version 9, which is why Arch and Arch-based distros (CachyOS, EndeavourOS, Manjaro)
are the ones that work today. On these, installing the packages is the only step that uses `sudo`:

```sh
sudo pacman -S --needed base-devel git rust clang ffmpeg libpipewire alsa-lib libva libxkbcommon wayland libglvnd
```

Other distros work once they ship FFmpeg 9 with its development files. Ubuntu and Debian stable ship
an older FFmpeg, so the build fails there for now.

| What | Where |
|---|---|
| Clips | `~/Videos/SimpleClip`, a folder per day |
| Settings | `~/.config/simpleclip/config.toml` |
| Bookmarks and notes | `~/.local/share/simpleclip/library.json` |
| Logs | `~/.local/share/simpleclip/logs` |
| Add-ons | `~/.local/share/simpleclip/addons` |

<br>

<p align="center"><img src="docs/screenshots/home.png" alt="Home: how full the buffer is, the save button and recent clips" width="860"></p>

## How it works

| 1. It runs quietly | 2. Something happens | 3. You have the clip |
|---|---|---|
| A small service holds the last 15 seconds to 5 minutes of your screen and sound, encoded on the GPU, in RAM. | Press <kbd>Alt</kbd> + <kbd>F10</kbd> in any game. Nothing had to be started first. | An MP4 named after the game lands in your clips, and a card tells you it worked. |

<p align="center"><img src="docs/screenshots/save-card.png" alt="The save card: detailed, minimal, and the one for a failed save" width="860"></p>

The mint tick means saved, the red cross means it did not work, and both sit on the same stacked
frames as the logo. The card can go in any corner or the center, be one line, or be off. The save
sound is a camera shutter, SimpleClip's own three rising notes, or your own WAV file.

You pick the screen in the app, from live pictures of each one. KDE and GNOME only allow that through
their own share dialog, which asks once and remembers.

## What you get

### A library that sorts itself

Clips are grouped by game, date, folder or the bookmarks you make, with previews, lengths and
search. Rename, move, bookmark and add notes without leaving the app.

<table>
  <tr>
    <td width="50%"><img src="docs/screenshots/clips.png" alt="Clips grouped by game"></td>
    <td width="50%"><img src="docs/screenshots/details.png" alt="Details panel beside the gallery"></td>
  </tr>
  <tr>
    <td align="center">Every clip, grouped by game</td>
    <td align="center">Details open beside the gallery</td>
  </tr>
</table>

### A real editor, built in

Split at the playhead, delete any piece, drag the edges, undo as far back as you like. Give each
piece its own speed from 0.25x to 4x with the pitch kept, change volume, fade in and out, crop to
16:9, 9:16, 1:1, 4:5, 21:9 or any shape, rotate and flip. The preview plays every change as you
make it.

<table>
  <tr>
    <td width="50%"><img src="docs/screenshots/editor.png" alt="Editor with a split timeline and speed controls"></td>
    <td width="50%"><img src="docs/screenshots/crop.png" alt="Editor cropping a clip to a square"></td>
  </tr>
  <tr>
    <td align="center">Cut, split, speed up, slow down</td>
    <td align="center">Reframe for any shape</td>
  </tr>
</table>

Save as a new clip, or replace the original (which goes to the trash). Edits are re-encoded so cuts
are frame accurate. A plain trim can also be done as an instant lossless cut.

### Made to be shared

<table>
  <tr>
    <td width="50%"><img src="docs/screenshots/compress.png" alt="Compress for Discord dialog"></td>
    <td width="50%" valign="middle">
      <b>Compress for Discord</b> makes a copy that fits 8, 10, 20, 25, 50, 100 or 500 MB, or any
      size from 1 to 500 MB, scaling down only as far as it must. Cap the resolution or frame rate,
      or drop the sound, and see what you will get before you start.<br><br>
      <b>Copy file</b> puts the clip on the clipboard, so pasting into a chat attaches it.<br><br>
      Compressed and edited copies get their own sections, so they never clutter your clips.
    </td>
  </tr>
</table>

### Yours to colour

Black by default, with **Auto** (follows your desktop's light and dark) and ten more themes. Add any
accent colour on top: the buttons, the sidebar and the C in the logo follow it.

<p align="center"><img src="docs/screenshots/themes.png" alt="SimpleClip in black, light, a pink accent and the Sand theme" width="860"></p>

### Set it once

<table>
  <tr>
    <td width="33%"><img src="docs/screenshots/setup.png" alt="Setup guide"></td>
    <td width="33%"><img src="docs/screenshots/hotkeys.png" alt="Hotkey settings"></td>
    <td width="33%"><img src="docs/screenshots/bookmarks.png" alt="Bookmark manager"></td>
  </tr>
  <tr>
    <td align="center">A short setup guide</td>
    <td align="center">Up to 12 shortcuts of your own</td>
    <td align="center">Bookmarks you name and colour</td>
  </tr>
</table>

### Everything else

| | |
|---|---|
| **Hardware encoding** | VA-API (AMD, Intel), NVENC (NVIDIA), then software x264. The first that works. |
| **Light on your PC** | With VA-API (AMD, Intel) the picture never leaves the graphics card: the compositor hands it over as a DMA-BUF, and the card converts and encodes it. HEVC makes clips smaller still, and AV1 more so. A still screen is encoded only twice a second, and it can record only while a game is open. |
| **Audio** | Game and app sound through PipeWire plus an optional microphone, mixed or on its own track, with a sound timing control. |
| **Hotkeys** | <kbd>Alt</kbd>+<kbd>F10</kbd> save, <kbd>Alt</kbd>+<kbd>F9</kbd> screenshot, <kbd>Alt</kbd>+<kbd>F8</kbd> open or minimise. Registered with your desktop, so nothing needs root: managed binds on Hyprland (where the app also opens floating, and the same key puts it away), the GlobalShortcuts portal on KDE, GNOME and COSMIC. |
| **Frame rates** | 30, 60, 120, 144, 165 and 240. |
| **Presets** | Balanced, Light, Sharp and your own. |
| **Your stats** | Clips saved, space used, day streak, last 14 days and top games, counted on your PC. |
| **Storage warning** | Home tells you when your clips pass the size you choose. It never deletes anything. |
| **Duplicate cleanup** | Finds extra versions of a clip and shows exactly what stays before anything moves to the trash. |
| **More clip folders** | Add as many extra folders to your library as you like. |
| **Discord status** | While you are in a game, your profile can show "Clipping <game> with SimpleClip", with the game's picture. Steam (Proton included), Heroic, Lutris, GOG and itch games are recognised. Only games, through the Discord app on your PC, and you can turn it off. |
| **Updates** | The app checks GitHub, shows the changelog, and updates in place. You can turn the check off. |
| **Tray, autostart, `sc`** | A tray icon, start at login, and a command line tool on your `PATH`. |

## Add-ons

Optional extras from Settings > Add-ons. None of them are built into the app, nothing is installed
until you choose it, each download is checked against its checksum, and they update on their own.

<table>
  <tr>
    <td width="46%"><img src="docs/screenshots/addons.png" alt="Add-on settings with the key overlay"></td>
    <td valign="top">
      <b>Clip that</b><br>Say "simple clip that", or your own phrase, and it saves. The listening happens on your computer with Vosk. The speech model (40 MB) is downloaded once, the first time it starts.<br><br>
      <b>Key overlay</b><br>Adds the keys and mouse buttons you press to your clips, without putting anything on your screen. Nothing you type is saved or sent. It sees keys on X11 and in XWayland games (most games through Proton and Wine), not in native Wayland windows.<br><br>
      <b>Game events</b> (experimental)<br>Saves a clip on a multi-kill in Counter-Strike 2 or Dota 2.<br><br>
      <b>Clip sharing</b><br>Send clips straight to a friend, or keep them in a vault on your own server. It connects your PC to others, so read <a href="addons/share/SECURITY.md">its security notes</a> first.<br><br>
      <b>Meme captions</b><br>Big top and bottom text on a copy of a clip.<br><br>
      <b>Clip roulette</b><br>One button, one random old clip.
    </td>
  </tr>
</table>

On Linux each add-on's page opens in its own window. You can write your own: see
[docs/ADDONS.md](docs/ADDONS.md).

## Reference

<details>
<summary><b>The command line</b></summary>

The `sc` command talks to the running service. Example output:

```
> sc status
state:     Active
recording: false
buffer:    30s (98% full)
monitor:   captured display (1920x1080)
encoder:   Vaapi
drift:     0.0 ms
daemon:    v8.10.2

> sc save
saved /home/you/Videos/SimpleClip/2026-12-17/sc-cs2-20261217-182103.mp4 (11.9s)

> sc screenshot
saved /home/you/Videos/SimpleClip/2026-12-17/sc-cs2-20261217-182110.png (0.0s)

> sc trim <clip> --start 2 --end 6
saved .../sc-cs2-20261217-182103-trim.mp4 (4.0s)

> sc compress <clip> --mb 10
saved .../sc-cs2-20261217-182103-10mb.mp4 (11.9s)
```

`sc compress` also takes `--height 720`, `--fps 30` and `--mute`. Other commands: `pause`,
`resume`, `open`, `choose-screen`, `quit`, `monitors`, `audio-devices`, `thumbnail`,
`test-notification`.

On a desktop without the shortcuts portal, bind keys to `sc save`, `sc screenshot` and `sc open` in
its own settings.

</details>

<details>
<summary><b>Default config</b></summary>

What a fresh install writes, printed by the code itself. Comments added by hand.

```toml
[capture]
monitor-id = ""               # such as "DP-1"; empty is the first one, or the share dialog's choice
show-cursor = true
target-fps = 60
fullscreen-fallback = "auto"  # Windows only, unused here

[audio]
desktop-enabled = true
desktop-device = ""           # a PipeWire sink name (see `sc audio-devices`); empty is the default
mic-enabled = true
tracks = "mixed"
desktop-volume = 100          # percent, 0 to 200
mic-volume = 100
sync-offset-ms = 0            # moves the sound later (plus) or earlier (minus), up to 2000

[buffer]
replay-duration-secs = 30
ram-cap-mb = 2048

[encode]
codec = "h264"                # or "hevc"
bitrate-kbps = 8000
gop-frames = 120
gpu-convert = true            # NVENC only: let the GPU convert colours

[save]
library-folders = []
filename-template = "sc-{app}-{date}"
folder-policy = "per-day"     # or "flat", "per-app"
container = "mp4"
warn-at-gb = 50

[hotkeys]
save = "ALT+F10"
screenshot = "ALT+F9"
open = "ALT+F8"               # empty turns it off
extra = []                    # [[hotkeys.extra]] keys, action, secs

[general]
update-check = true
save-sound = true
update-sound = true
save-sound-style = "shutter"  # or "stack"
# save-sound-file = '/path/to/your.wav'
popup-style = "detailed"      # or "minimal"
popup-position = "top-right"  # top-left, bottom-right, bottom-left, center
popup-animation = true
star-prompt-done = false
theme = "system"              # SimpleClip black. Or auto, midnight, graphite, ember, forest,
                              # violet, rose, ocean, daylight, sand, mint
# accent = "#8b5cf6"          # optional accent colour over any theme
share-prompt = true
discord-presence = true
notify = true
games-only = false            # ignored where the front window can't be seen
extra-games = []
autostart = true
setup-complete = false
debug-logging = false

[events]                      # the optional game events add-on
enabled = false
cs2 = true
league = true                 # unused on Linux
r6 = true                     # unused on Linux
dota2 = true
min-kills = 2                 # 1 to 5
save-secs = 20
test-mode = false

[addons]
auto-update = true
```

</details>

<details>
<summary><b>Typical numbers</b></summary>

On the PC it is developed on (RX 6650 XT, Hyprland, PipeWire) at 1920x1080, 60 fps, H.264 through
VA-API, a save takes about a tenth of a second and a clip is about 60 MB per minute of video at
8 Mbps (about 40 MB or less with HEVC).

Recording cost of the background service, measured on that PC while recording the screen, desktop
sound and the microphone:

| | One processor core | Memory |
|---|---|---|
| Through memory (8.9.0 before release) | 51% | 397 MB |
| On the graphics card | 4.8% | 153 MB |

Video alone on the card path costs about 0.16 ms of processor time a frame (2.5% of a core at 60
fps); the rest is sound. Other encoders (NVENC, x264) and X11 still go through memory.

</details>

## Things that are not finished

Being straight about this so you don't hit it by surprise:

- **Tested on one setup.** Everything was run on Hyprland with an AMD card, and recording and game
  detection on sway too. The shortcuts for a Hyprland still on `hyprland.conf` were rewritten without
  one to run them on. Game detection on KDE was tried in a virtual KWin session. NVENC, AV1 (no
  card here encodes it), the KDE, GNOME and COSMIC shortcut portal, niri, X11 capture on a real X11
  desktop and the save card on other compositors are written but have not been run on real systems.
- **GNOME and COSMIC only show games that run through XWayland.** That is most Steam, Proton and Wine
  games. For a native Wayland game, clips are named without it, and "record only while a game is
  open" does not see it.
- **Rotated and HDR (10-bit) screens go through the share dialog**, not the in-app picker.
- **A shortcut your desktop already owns can't be recorded in the app**, because the desktop never
  passes that key on. Type it in `config.toml`, or pick a free one.
- **MP4 only.** The config has a `container` field, but MKV is not implemented. Edited and compressed copies are always H.264.
- **`post_save_hook` is in the config but does nothing.**
- **`ram-cap-mb` is only used to estimate and validate the buffer size**, it is not a hard limit.
- **Quick trims and `sc trim` cut on keyframes.** With the default 2 second keyframe spacing at
  60 fps, cuts can land up to about 2 seconds early. The editor avoids this because it re-encodes.
- **Several audio tracks are mixed into one when you save an edit.**
- **Game events has no Rainbow Six Siege or League of Legends here.** On Windows both read the
  game's screen through Windows APIs.
- **No AppImage or Flatpak yet.** Release tarballs are built against current Arch, and there is a
  `PKGBUILD` in `packaging/aur`.

## Build from source

`./packaging/install.sh` does all of this for you. By hand:

```sh
cargo build --release
cargo clippy --workspace --all-targets
cargo test --workspace
```

The add-ons are built and packed by `packaging/addons/build.py`, which writes the zips and
`catalog.json` to `dist/addons`. More is in [packaging/README.md](packaging/README.md).

| Crate | What it is |
|---|---|
| `sc-core` | config, the IPC messages, the ring buffer, the logo |
| `sc-capture` | the screen through wlr-screencopy, or the ScreenCast portal and PipeWire (or X11), desktop sound and the microphone |
| `sc-ffmpeg` | encoders, muxing, edit rendering, trim, thumbnails |
| `scd` | the background service: pipeline, tray, shortcuts, save card, IPC server |
| `sc` | the command line client |
| `sc-gui` | the app (egui) |
| `sc-events`, `sc-voice`, `sc-keys`, `sc-meme`, `sc-roulette` | the add-ons, plus `addons/share` |

The service and the clients talk over a local socket, `simpleclip.sock`, using one JSON message per
line. Design notes are in [docs/DECISIONS.md](docs/DECISIONS.md).

## Credits and licence

MIT licence, see [LICENSE](LICENSE). FFmpeg is a separate project under its own licence. The
Geist and Inter typefaces and the Anton font used by Meme captions are under the SIL Open Font
License, and the Phosphor icons under MIT. Speech recognition in Clip that is
[Vosk](https://alphacephei.com/vosk/) (Apache 2.0).

<sub>Screenshots come from the app's own screenshot mode, with drawn stand-in footage and made-up
clip names. They were taken on Windows; the Linux app looks the same.</sub>
