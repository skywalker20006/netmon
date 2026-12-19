<h1 align="center">
  <img src="assets/netmon.png" width="40" height="40" alt="" align="top">
  NETMON
</h1>

<p align="center"><b>See exactly where your data goes.</b></p>

<p align="center">
  A tiny data usage monitor for Windows laptops that goes easy on your battery. It covers
  every WiFi, Ethernet and USB tethered network you've used, with today, last 7 days and
  this month, data caps with alerts and a forecast, usage by app, CSV export and a live
  speed view, all in a retro pixel terminal look.
</p>

<p align="center">
  <a href="https://github.com/skywalker20006/netmon/releases/latest"><img src="https://img.shields.io/badge/download-latest%20release-3dff72?style=for-the-badge&logo=github&logoColor=white&labelColor=555555" alt="Download the latest release"></a>
</p>

<p align="center">
  <img src="https://img.shields.io/badge/Windows-10%20%7C%2011-1b1f24?style=flat-square&labelColor=555555" alt="Windows 10 | 11">
  <img src="https://img.shields.io/badge/Rust-stable-1b1f24?style=flat-square&logo=rust&logoColor=white&labelColor=555555" alt="Rust stable">
  <img src="https://img.shields.io/badge/Win32-software%20renderer-1b1f24?style=flat-square&labelColor=555555" alt="Win32, software renderer">
  <img src="https://img.shields.io/badge/size-~540%20KB-1b1f24?style=flat-square&labelColor=555555" alt="size about 540 KB">
  <img src="https://img.shields.io/badge/admin%20rights-not%20needed-1b1f24?style=flat-square&labelColor=555555" alt="admin rights not needed">
  <img src="https://img.shields.io/badge/license-MIT-1b1f24?style=flat-square&labelColor=555555" alt="license MIT">
</p>

<p align="center">
  <img src="docs/screenshots/main.png" width="49%" alt="Main view: live speed and every saved network, with a data cap bar">
  <img src="docs/screenshots/detail.png" width="49%" alt="Detail view: totals, data cap, forecast and a daily chart of the last 30 days">
</p>
<p align="center">
  <img src="docs/screenshots/apps.png" width="49%" alt="Usage by app for a network">
  <img src="docs/screenshots/months.png" width="49%" alt="Monthly history">
</p>
<p align="center">
  <img src="docs/screenshots/mini.png" width="49%" alt="Mini mode with cap percentage">
</p>

## Download

From the [latest release](https://github.com/skywalker20006/netmon/releases/latest), pick one:

* **`NETMON-Setup-<version>.exe`** (recommended) installs NETMON like any other app. You
  get a Start menu entry, an optional desktop icon, an optional "start in the tray when
  I sign in", and an uninstaller in Settings → Apps. It installs just for you, so there's
  no admin prompt.
* **`netmon.exe`** is the portable version: a single ~540 KB file you can run from
  anywhere, with nothing installed.

Neither file is digitally signed, so the first time you run one, Windows SmartScreen may say
"Windows protected your PC". Click **More info → Run anyway**, or build it yourself
(see below).

## Features

* **Every saved network:** WiFi, plus Ethernet, USB tethering and Bluetooth tethering,
  with data used **today**, over the **last 7 days** and **this month**. Virtual
  adapters (VPNs, VMware, VirtualBox…) are left out so nothing is counted twice.
* **Data caps with alerts.** Give any network a daily or monthly cap (press `L`). Its
  row gets a fill bar that turns amber at 80% and red at 100%, and Windows shows a
  notification the first time each is crossed in a cycle.
* **Usage forecast.** Each network's page shows where this month is heading at your
  current pace, and the day a cap would be hit (for a daily cap: by midnight, and at
  what time). Early in a cycle, when there is little to go on, the last 7 days set the
  pace. The tray tooltip shows it too.
* **Billing cycle months.** "This month" can start on the day your plan resets (the 1st
  to the 28th), set per network or as a default (`M`).
* **Detail page** for each network, with three tabs:
  * **Days:** a daily chart of the last 30 days; hover or ←/→ to inspect any day.
  * **Months:** monthly totals. Windows keeps 60 days of history, and NETMON archives
    older days itself, so this grows into a full year.
  * **Apps:** which apps used the data (today, 7 days, this month or 30 days).
* **Hide networks** you'll never join again: press `Del` on one, or click HIDE on its
  page. `V` lists hidden networks too, so you can bring them back the same way.
* **CSV export.** `E` (or the tray menu) saves daily usage for every network to your
  Downloads folder, ready for Excel or Google Sheets, and opens the folder.
* **Metered badge** when Windows treats a network as metered.
* **Live view** of the active connection: download and upload speed, a scrolling scope
  graph, session totals, and a "today" figure that ticks up in real time.
* **System tray.** The × button hides NETMON to the tray (switchable with `X`). The tray
  icon's tooltip shows today's total and cap; click it to show or hide, or right click
  it for a menu.
* **Global hotkey** `Ctrl+Alt+N` shows or hides it from anywhere.
* **Mini mode** (`C`) collapses it into a single slim bar with speeds, today's total,
  cap percentage and a sparkline.
* **Adjustable opacity.** `O` steps the window from solid down to 40% so it can sit over
  other windows. The full window and the mini bar each remember their own setting.
* Retro look: a hand drawn 5×7 pixel font, crisp square pixels, optional CRT scanlines
  and three phosphor themes (green, amber, ice).

<p>
  <img src="docs/screenshots/cap.png" width="49%" alt="Data cap editor">
  <img src="docs/screenshots/theme-amber.png" width="49%" alt="Amber theme">
</p>

## Build from source

Requires Rust (MSVC toolchain) on Windows 10/11.

```powershell
cargo build --release
```

```powershell
.\target\release\netmon.exe
```

Add `--tray` to start hidden in the tray.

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
| Tab, 1 2 3 | days / months / apps (details) |
| ← → | pick a day, month or app period |
| L | data cap and month start for the selected network |
| Del | hide or unhide the selected network |
| V | list hidden networks too |
| E | export usage to CSV |
| C | mini mode |
| P | pin on top |
| O | opacity (full window and mini bar separately) |
| T | cycle theme |
| S | scanlines on/off |
| Z, Plus, Minus | pixel size |
| M | default day months start on |
| X | × button: hide to tray or quit |
| R | refresh all networks |
| Ctrl+Alt+N | show / hide from anywhere |
| H | help |
| Q | quit |

Drag the title bar to move the window. Its buttons: `?` help, `◇` pin,
`▾` mini mode, `_` minimise, `×` close (to the tray by default). Settings live in
`%LOCALAPPDATA%\netmon\settings.ini`, and caps and hidden networks in `plans.txt` next
to it.

## Where the numbers come from

* **History** comes from the usage records Windows keeps for each network
  (`ConnectionProfile.GetNetworkUsageAsync`), the same data as Settings → Network &
  internet → Data usage. So it includes usage from before NETMON was installed, as far
  back as Windows keeps it (60 days). Older days are kept in NETMON's own archive.
* **Usage by app** comes from the same records
  (`ConnectionProfile.GetAttributedNetworkUsageAsync`). App names are read from each
  exe's own description.
* **Live speed** comes from the active adapter's byte counters (`GetIfEntry2`).
* **Today** for the connected network = Windows' figure + adapter bytes counted since
  that figure was read. In testing, the two sources agreed to within about 3%.

## Battery

* No GPU and no UI framework. It is raw Win32 plus a software renderer drawing about
  66k logical pixels, which takes ~0.03 ms to draw and ~0.1 ms to upscale per frame.
* One update per second on a *coalescable* timer, so Windows can batch the wakeup
  with others. Each new frame is compared with what is already on screen, row by row,
  and only the rows that actually changed are upscaled and handed to Windows: usually
  just the speed readouts, the graph, a value or two and the clock. A hover redraws
  one highlighted row, not the window.
* Nothing is drawn while it's hidden in the tray, minimised, or the display is off.
  The only exception: if you've set a data cap, it checks once every 5 minutes while
  hidden, so alerts still arrive.
* Opacity below 100% is blended by Windows' own compositor, so it costs NETMON nothing;
  at 100% the window is a plain opaque one.
* Asking Windows for usage history is slow (~0.5 s of system service time per
  network), so:
  * all networks are read only at startup, when saved networks change, or when you
    press `R`;
  * after that, only the connected network is read again, every 10 minutes or when you
    join or leave a network;
  * usage by app is read only when you open the Apps tab, and kept for 5 minutes;
  * everything is cached in `%LOCALAPPDATA%\netmon\usage.bin`, so startup shows data
    instantly.
* The tray tooltip is only refreshed when you hover the icon, and the global hotkey is
  handled by Windows, so neither costs anything while idle.
* The process runs in Windows' EcoQoS "efficiency mode", and the worker thread runs in
  background mode.

Measured on a laptop with 19 saved networks (release build, exact CPU cycle counts over
4 rounds of 90 seconds, alternating with v0.2.0): while visible, v0.3 averages about
61 ms of CPU per minute (about 0.1% of one core) against 65 ms for v0.2.0, and it was
the lighter of the two in every round. Hidden in the tray, both use under 1 ms per
minute. It needs about 5 MB of private memory.

## Dev

`netmon.exe --snapshot <dir>` renders every screen with real data to BMP files, writes
the CSV export to `usage.csv` and query/render timings to `log.txt`, without opening a
window. Add `--demo` to
replace every network and app name with a generic one; the screenshots above were made
this way.

Source layout: `main.rs` (window, tray, hotkey, input, power), `net.rs` (Windows usage
API, live counters, archive and cache, worker thread), `plan.rs` (data caps and billing
cycles, forecasts, hidden networks), `export.rs` (CSV export), `ui.rs` (layouts and
themes), `gfx.rs` (canvas and upscaler), `font.rs` (pixel font). `cargo test` runs the
forecast and CSV tests.

## License

[MIT](LICENSE)
