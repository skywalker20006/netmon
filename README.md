<h1 align="center">
  <img src="assets/netmon.png" width="40" height="40" alt="" align="top">
  NETMON
</h1>

<p align="center"><b>See exactly where your WiFi data goes.</b></p>

<p align="center">
  A tiny, battery-friendly data usage monitor for Windows laptops: every WiFi network
  you've used, with today, last 7 days and last 30 days, plus a live speed view, in a
  pixel-terminal look.
</p>

<p align="center">
  <a href="https://github.com/skywalker20006/netmon/releases/latest"><img src="https://img.shields.io/badge/download-latest%20release-3dff72?style=for-the-badge&logo=github&logoColor=white&labelColor=555555" alt="Download the latest release"></a>
</p>

<p align="center">
  <img src="https://img.shields.io/badge/Windows-10%20%7C%2011-1b1f24?style=flat-square&labelColor=555555" alt="Windows 10 | 11">
  <img src="https://img.shields.io/badge/Rust-stable-1b1f24?style=flat-square&logo=rust&logoColor=white&labelColor=555555" alt="Rust stable">
  <img src="https://img.shields.io/badge/Win32-software%20renderer-1b1f24?style=flat-square&labelColor=555555" alt="Win32, software renderer">
  <img src="https://img.shields.io/badge/size-~380%20KB-1b1f24?style=flat-square&labelColor=555555" alt="size about 380 KB">
  <img src="https://img.shields.io/badge/admin%20rights-not%20needed-1b1f24?style=flat-square&labelColor=555555" alt="admin rights not needed">
  <img src="https://img.shields.io/badge/license-MIT-1b1f24?style=flat-square&labelColor=555555" alt="license MIT">
</p>

<p align="center">
  <img src="docs/screenshots/main.png" width="49%" alt="Main view: live speed and every saved WiFi network">
  <img src="docs/screenshots/detail.png" width="49%" alt="Detail view: totals and a 30-day daily chart">
</p>
<p align="center">
  <img src="docs/screenshots/mini.png" width="49%" alt="Mini mode">
</p>

## Download

From the [latest release](https://github.com/skywalker20006/netmon/releases/latest), pick one:

- **`NETMON-Setup-0.1.0.exe`** (recommended) installs NETMON like any other app. You
  get a Start menu entry, an optional desktop icon, an optional "start when I sign in",
  and an uninstaller in Settings → Apps. It installs just for you, so there's no admin
  prompt.
- **`netmon.exe`** is the portable version: a single ~380 KB file you can run from
  anywhere, with nothing installed.

Neither file is code-signed, so the first time you run one, Windows SmartScreen may say
"Windows protected your PC". Click **More info → Run anyway**, or build it yourself
(see below).

## Features

- Lists every WiFi network this laptop has saved, with data used **today**, over the
  **last 7 days** and the **last 30 days**.
- Click a network (or press Enter) for its detail page: down / up / total, a 30-day
  daily bar chart (hover or ←/→ to inspect any day), average per day and busiest day.
- **Live view** of the connected WiFi: download and upload speed, a scrolling scope
  graph, session totals, and a "today" figure that ticks up in real time.
- **Mini mode** (`C`) collapses it into a one-line bar with speeds, today's total and
  a sparkline.
- Retro look: hand-drawn 5×7 pixel font, hard-edged pixels, optional CRT scanlines,
  three phosphor themes (green, amber, ice).

<p>
  <img src="docs/screenshots/theme-amber.png" width="49%" alt="Amber theme">
  <img src="docs/screenshots/theme-ice.png" width="49%" alt="Ice theme, a past day selected">
</p>

## Build from source

Requires Rust (MSVC toolchain) on Windows 10/11.

```powershell
cargo build --release
```

```powershell
.\target\release\netmon.exe
```

To build the installer too, install [Inno Setup 6](https://jrsoftware.org/isinfo.php)
and run the following. It writes `dist\NETMON-Setup-<version>.exe`.

```powershell
ISCC installer\netmon.iss
```

## Keys

| Key | Action |
| --- | --- |
| ↑ ↓ | select network |
| Enter | open details |
| Esc | back |
| ← → | pick a day (details) |
| C | mini mode |
| P | pin on top |
| T | cycle theme |
| S | scanlines on/off |
| Z, + / − | pixel size |
| R | re-read all networks |
| H | help |
| Q | quit |

Drag the title bar to move the window. Title-bar buttons: `?` help, `◇` pin,
`▾` mini mode, `_` minimise, `×` close. Position and look are remembered in
`%LOCALAPPDATA%\netmon\settings.ini`.

## Where the numbers come from

- **History** comes from Windows' own per-network usage records
  (`ConnectionProfile.GetNetworkUsageAsync`), the same data as Settings → Network &
  internet → Data usage. So it includes usage from before NETMON was installed, as
  far back as Windows keeps it (30 days are shown).
- **Live speed** comes from the WiFi adapter's byte counters (`GetIfEntry2`).
- **Today** for the connected network = Windows' figure + adapter bytes counted since
  that figure was read. In testing, the two sources agreed to within about 3%.

## Battery

- No GPU and no UI framework. It is raw Win32 plus a software renderer drawing about
  63k logical pixels, which takes ~0.04 ms to draw and ~0.2 ms to upscale per frame.
- One repaint per second on a *coalescable* timer, so Windows can batch the wakeup
  with others. The timer is killed while minimised or while the display is off.
- Asking Windows for usage history is slow (~0.6 s of system-service time per
  network), so:
  - all networks are read only at startup, when saved networks change, or when you
    press `R`;
  - after that, only the connected network is re-read, every 10 minutes or when you
    join or leave a network;
  - the full list is cached in `%LOCALAPPDATA%\netmon\usage.bin`, so startup shows
    data instantly.
- The process runs in Windows' EcoQoS "efficiency mode", and the worker thread runs in
  background mode.

Measured on a laptop with 18 saved networks (release build): about 0.05% of one CPU
core while visible, 0 ms of CPU over 30 s while minimised, and 4.5 MB private memory.

## Dev

`netmon.exe --snapshot <dir>` renders every screen with real data to BMP files and
writes query/render timings to `log.txt`, without opening a window. Add `--demo` to
replace every network name with a generic one; the screenshots above were made this way.

Source layout: `main.rs` (window, input, power), `net.rs` (Windows usage API, live
counters, cache, worker thread), `ui.rs` (layouts and themes), `gfx.rs` (canvas and
upscaler), `font.rs` (pixel font).

## License

[MIT](LICENSE)
