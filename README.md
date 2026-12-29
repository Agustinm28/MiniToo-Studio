<div align="center">

# MiniToo Studio

**Everything on the screen of a Divoom MiniToo speaker** — pictures and GIFs, a live mirror of
your desktop, clocks and dashboards, desktop notifications and the status of your Claude Code
sessions.

**English** · [Русский](README.ru.md) · [Website](https://johnhenryspike.github.io/MiniToo-Studio/)

[![Rust](https://img.shields.io/badge/Rust-2024-dea584?logo=rust&logoColor=white)](https://www.rust-lang.org)
[![egui](https://img.shields.io/badge/UI-egui-d97757)](https://github.com/emilk/egui)
[![Platform](https://img.shields.io/badge/platform-Linux%20%C2%B7%20Windows-1d99f3)](#platforms)
[![Release](https://img.shields.io/github/v/release/JohnHenrySpike/MiniToo-Studio?label=release)](https://github.com/JohnHenrySpike/MiniToo-Studio/releases/latest)
[![License: MIT](https://img.shields.io/badge/license-MIT-4c8a3f)](LICENSE)

<img src="docs/images/en/modes.png" alt="MiniToo Studio: the Modes page with the clock on the speaker" width="880">

</div>

The [Divoom MiniToo](https://divoom.com) is a Bluetooth speaker shaped like a tiny beige retro
computer, with a 160×128 LCD for a screen. MiniToo Studio talks to it directly over Bluetooth
RFCOMM — no phone and no Divoom app — and turns that little screen into a desk companion.

<table>
  <tr>
    <td align="center"><img src="docs/images/scenes/working-hammer.gif" width="200" alt="Working: Blacksmith"><br><sub>working</sub></td>
    <td align="center"><img src="docs/images/scenes/alerting-bell.gif" width="200" alt="Needs you: Bell"><br><sub>needs you</sub></td>
    <td align="center"><img src="docs/images/scenes/chilling-fishing.gif" width="200" alt="Resting: Fishing"><br><sub>resting</sub></td>
  </tr>
</table>

## Features

- 🖼️ **Pictures and GIFs.** PNG, JPEG, GIF, WebP, APNG, BMP, TIFF, SVG and JPEG XL (AVIF and HEIC
  through ImageMagick, if installed), straight to a local gallery with favourites or to the editor.
- ✏️ **Editor with layers.** Pictures and GIFs to move and zoom, texts in any font of the system,
  and pixel drawings at 40×32, 80×64 or 160×128 points (pencil, eraser, fill, colour picker, lines and shapes, up to
  92 frames), one over the other. The time, the date and the weather are layers too, and the
  speaker keeps them up to date by itself; it holds five of those faces, and the next one takes the
  place of the one shown longest ago. Everything opens again with its layers.
- 🌐 **Community.** Search and browse the works of the Divoom community without an account, always
  with their author, and send one to the speaker, keep it in the gallery or use it as the background
  of your own face. The service is not
  official and may change; encrypted works are left out.
- 🕰️ **Faces.** Clocks of Divoom's store, with favorites, written to the speaker's memory. Needs a
  Divoom account (e-mail and password) and a speaker connected once to the phone app. Faces with
  weather get a five-day forecast for the city of the clock.
- 🖥️ **Screen mirroring.** Pick a monitor or a window through the desktop portal and stream an
  area of it at up to 20 fps. The choice is remembered, so the dialog shows up only once.
- 🎛️ **Studio.** Screens that draw themselves and keep the speaker up to date: a clock (three
  faces, run by the speaker itself or with the weather from Open-Meteo), a five-day forecast, calm
  scenes (rain, fire, stars, snow, aurora, sea), a landscape under the real sky of your city, a
  clock of falling blocks, an aquarium that feels how hard the computer works, a system monitor
  (CPU, GPU, RAM, VRAM, temperatures), GitHub Actions status and Claude Code statistics (tokens,
  sessions and plan limits, six looks). Several can take turns in a **rotation**.
- 📟 **Faces like old games.** A terminal, a shelter, a neon city, a campfire, a codec call and an
  inventory, with the time, the weather and the load of the computer. Each has its colour and the
  effects of an old tube. The **offline terminal** lives in the speaker's memory and goes on with
  the computer off, with a line of your own.
- 🎵 **Interactive modes.** Now playing (cover and track of the player), a turning record, song
  lyrics (from lrclib.net, off until you turn them on), an audio spectrum visualizer, Pomodoro, a
  stopwatch, a countdown, a scoreboard, a cat that lives with your computer, a reminder to drink
  water, and coin and dice.
- 🤖 **Claude Code status.** One click installs hooks into `~/.claude/settings.json`; from then on
  the speaker shows whether Claude is working, resting or **waiting for you** — with the project
  name and the question (“Allow Bash?”). 18 hand-drawn pixel animations, or your own GIF. Each
  status change comes with a short 8-bit tune from the speaker itself (when it is connected as audio), four to choose from per status.
- 🔔 **Desktop notifications** as cards with the sender's icon, on top of whatever is showing.
- 🔒 **Screen lock and night hours.** When the computer locks, the speaker shows a clock and dims;
  after unlocking everything comes back as it was. At night it can dim by itself.
- ⚙️ **Rules.** What the speaker shows, its volume and its brightness while a program is in front,
  open or playing, and when the computer starts, locks, sleeps, wakes or shuts down.
- 🔊 **Speaker control.** Brightness, volume, playback, screen on/off, clock sync, battery level and
  the speaker's built-in screens and games. The sound of the computer over USB or Bluetooth, alarms
  that ring with the computer off, and white noise.
- ⌨️ **Global shortcuts** and a tray menu for what you use most.
- 🧩 **Scriptable.** A local HTTP API and a command line: send a picture from a script, switch
  modes, push a notification card from your build.
- 🌐 **English, Spanish and Russian**, 24/12-hour time and date formats; translations are plain text files.
- 🎨 **An interface that looks like the speaker**: plastic panels, keys with travel, pixel text,
  a beige and a night theme.

<p align="center">
  <img src="docs/images/en/live-modes.png" alt="Live modes on the 160×128 screen" width="760">
  <br><sub>Live modes as the speaker shows them (enlarged ×2)</sub>
</p>

## Screenshots

| | |
|:---:|:---:|
| <img src="docs/images/en/claude.png" alt="Claude page" width="430"><br><sub>Claude Code status and scenes</sub> | <img src="docs/images/en/image.png" alt="Image page" width="430"><br><sub>Pictures, crop frame and gallery</sub> |
| <img src="docs/images/en/speaker.png" alt="Speaker page" width="430"><br><sub>Speaker: battery, sound, lock screen, built-in screens</sub> | <img src="docs/images/en/modes-dark.png" alt="Night theme" width="430"><br><sub>Night theme</sub> |

<details>
<summary><b>All 18 Claude scenes</b></summary>
<br>
<p align="center"><img src="docs/images/en/scenes.png" alt="All Claude scenes" width="880"></p>
<p align="center">
  <img src="docs/images/scenes/working-gears.gif" width="200" alt="Gears">
  <img src="docs/images/scenes/alerting-knock.gif" width="200" alt="Knock-knock">
  <img src="docs/images/scenes/chilling-beach.gif" width="200" alt="Beach">
</p>
</details>

## Getting started

### What you need

- A **Divoom MiniToo** and a Bluetooth adapter. Pairing is not required: the app connects to
  RFCOMM channel 1 by MAC address. **Settings → Speaker → Find** scans for it.
- **Linux** with KDE Plasma on Wayland, or **Windows**; see [Platforms](#platforms) for what each has.

### Download

Download `minitoo-studio-X.Y.Z-linux-x86_64.tar.gz` from the
[Releases](https://github.com/JohnHenrySpike/MiniToo-Studio/releases) page, then:

```bash
tar xzf minitoo-studio-*-linux-x86_64.tar.gz
cd minitoo-studio-*-linux-x86_64
./minitoo-studio
```

### Build

The recommended way builds in a container, so nothing is installed on the host — only Docker is
needed:

```bash
./build.sh            # release build + tests → build/minitoo-studio
./build.sh --windows  # also type-check the Windows target
```

Or with a local toolchain (Rust 1.88+, PipeWire headers, clang for bindgen, pkg-config):

```bash
# Arch / CachyOS: sudo pacman -S rustup clang pkgconf libpipewire
# Debian / Ubuntu: sudo apt install clang pkg-config libpipewire-0.3-dev
cargo build --release
```

### Run

```bash
./build/minitoo-studio                       # window + tray icon
./build/minitoo-studio --hidden              # start in the tray
./build/minitoo-studio --headless            # no window or tray: speaker + HTTP API only
./packaging/install-desktop.sh --autostart   # app menu entry and autostart (--uninstall to undo)
```

On the first start open **Settings**, put in the speaker's MAC address (or press **Find**), and
you are set. Closing the window keeps the app running in the tray.

Settings are stored in `~/.config/minitoo-studio/minitoo-studio.conf`, the gallery in
`~/.local/share/minitoo-studio/MiniToo Studio/gallery/`.

### Claude Code

Open **Automatic → Claude** and press **Install hooks**. The app backs up `~/.claude/settings.json`,
adds a small `curl` hook for each session event and leaves your other hooks alone. New Claude Code
sessions start reporting their status; turn on **Show on the device** to give the speaker to
Claude. Alerts can also break through pictures and streams.

## Command line

```
minitoo-studio                      window + tray
minitoo-studio --hidden             start in the tray
minitoo-studio --headless           no window or tray (speaker and HTTP API only)
minitoo-studio --send f.gif [--fit crop|fit|stretch]   via the running app, otherwise directly
minitoo-studio --mode claude|idle   switch the running app
minitoo-studio --state working|alerting|chilling
minitoo-studio --status             JSON /status
minitoo-studio --no-device          don't connect at startup
minitoo-studio --image f.png        open an image at startup
minitoo-studio --debug              log in the right panel, protocol diagnostics
```

Only one instance runs at a time: a second launch brings the window of the first one forward.

## HTTP API

The app listens on `127.0.0.1:47800` (local only; the port is configurable).

| Request | Body | What it does |
|---|---|---|
| `POST /show` | `{"path": "…", "fit": "crop\|fit\|stretch"}` | open a file and send it |
| `POST /notify` | `{"app", "summary", "body", "icon"}` | show a notification card |
| `POST /live/<id>` | — | show a live mode: `clock`, `weather`, `terminal`, `terminal_own`, `shelter`, `neon`, `bonfire`, `codec`, `inventory`, `window`, `blocks`, `aquarium`, `atmosphere`, `sysmon`, `github`, `claudestats`, `nowplaying`, `vinyl`, `lyrics`, `pet`, `water`, `dice`, `pomodoro`, `stopwatch`, `countdown`, `scoreboard`, `visualizer` |
| `POST /mode/<claude\|idle>` | — | give the screen to Claude, or release it |
| `POST /state/<working\|alerting\|chilling>` | — | fake a Claude session in that state |
| `POST /sound/<working\|alerting\|chilling>[/<id>]` | — | play that status sound (or sound `id`) on the speaker |
| `POST /hook` | Claude Code hook JSON | what the installed hooks call |
| `GET /status` | — | Claude state, sessions and their running subagents |
| `GET /device` | — | connection, speaker info, last transfer |
| `GET /frame/<id\|device>` | — | PNG of a mode's frame, or of what the speaker shows |

```bash
curl -X POST -d '{"app":"build","summary":"Build finished","body":"0 errors"}' \
     http://127.0.0.1:47800/notify
```

## Platforms

| | Linux (KDE / Wayland) | Windows | macOS |
|---|---|---|---|
| Speaker link | RFCOMM socket by MAC or `/dev/rfcommN` | RFCOMM socket by MAC or COM port | serial port of the paired speaker |
| Pictures, gallery, live modes, Claude, HTTP, CLI | ✅ | ✅ | ✅ |
| Screen mirroring | portal + PipeWire | xcap | xcap |
| Audio visualizer | PipeWire | cpal (loopback) | cpal (input) |
| Now playing, notifications, lock screen, battery | D-Bus | ✅ | — |
| Tray | StatusNotifierItem | tray-icon | tray-icon |
| Rules per app | KWin script (KDE only) | ✅ | — |
| Global shortcuts | KGlobalAccel (KDE only) | ✅ | — |
| Sound over USB or Bluetooth, volume of the computer | PipeWire / WirePlumber | ✅ | — |
| Rules for sleep, wake and shutdown | logind | ✅ | — |
| Start on login | `~/.config/autostart` | ✅ | — |

Linux and Windows are tried on a real speaker; macOS is untested. There is no Windows download yet:
build it with `cargo build --release`. `./build.sh --windows` type-checks it from Linux.

## Translations

English, Spanish and Russian are built in. To add a language, press **Settings → Language and formats →
Translations folder**, copy `en.lang.template` to `<code>.lang` and translate the lines you want —
anything missing falls back to English. The format is described in
[`locales/README.md`](locales/README.md).

## How it works

```
src/
  protocol.rs   message frames, reply parsing, media encoding (zstd with the speaker's parameters)
  transport.rs  RFCOMM: AF_BLUETOOTH (Linux), AF_BTH (Windows), serial port (macOS)
  worker.rs     the link thread: reconnects, command queue, "latest wins", keepalive
  app.rs        the controller: what is on screen, Claude, lock, rotation, mirroring, HTTP routes
  api.rs        core ↔ UI contract: an immutable Snapshot plus Commands
  live/         live modes on top of a shared LiveMode contract
  watchfaces.rs clock faces of Divoom's store
  layers.rs     works of the editor: layers, undo, files
  ownface.rs    faces with the time over them, in the speaker's memory
  faces.rs      Claude scenes, drawn pixel by pixel on a 40×32 grid
  platform/     screen capture (portal + PipeWire), notifications, lock, BlueZ, tray, icons
  ui/           the egui interface
```

All logic runs in one event loop: UI commands, HTTP, link events, mode timers, D-Bus and capture
arrive as messages and are handled one at a time. The window only reads a snapshot of the state
and sends commands, so it can close and reopen while the core and the tray keep running.

A few things the speaker taught along the way:

- the screen is **160×128**, not 128×128;
- media must be zstd with a 2<sup>17</sup> window and the content size in the header, otherwise
  the speaker silently drops it;
- every transfer costs ~0.3 s regardless of size, but the speaker plays up to 92 frames on its
  own — so anything predictable (a clock, a timer) is sent **a minute at a time**, not every
  second.

The full reverse-engineered protocol and the behaviour of every screen are written down in
[`docs/SPEC.md`](docs/SPEC.md) (in Russian).

### Tests and debugging

```bash
cargo test --lib
```

Covers the protocol (test vectors, checksum, packets, zstd window and header), the link against a
simulated speaker (data requests, chunk resend, "latest wins"), Claude scenes, sessions and hooks,
rotation, gallery, settings and media. For a look without a speaker, `GET /frame/device` returns
exactly what was last sent to the screen, and `cargo run --example ui_preview` opens the window
with a mock core.

## License

[MIT](LICENSE) © John Henry Spike

MiniToo Studio is an independent project and is not affiliated with Divoom or Anthropic.
