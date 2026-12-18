//! Everything you see: layouts for the main list, the per-network detail page,
//! the mini bar and the help overlay, drawn onto a small logical canvas.

use crate::gfx::{tw, Canvas};
use crate::net::{self, Days, Live, Net, Snapshot, DAYS};
use crate::settings::Settings;

pub const W: i32 = 272;
pub const H_FULL: i32 = 232;
pub const H_MINI: i32 = 36;
pub const TITLE_H: i32 = 12;
pub const ROWS: usize = 9;
const ROW_H: i32 = 11;
const LIST_Y: i32 = 117;
const COL: [i32; 3] = [160, 210, 262];

const DOW: [&str; 7] = ["SUN", "MON", "TUE", "WED", "THU", "FRI", "SAT"];
const MON: [&str; 12] = ["JAN", "FEB", "MAR", "APR", "MAY", "JUN", "JUL", "AUG", "SEP", "OCT", "NOV", "DEC"];

pub struct Theme {
    pub name: &'static str,
    pub bg: u32,
    pub panel: u32,
    pub grid: u32,
    pub dim: u32,
    pub fg: u32,
    pub hi: u32,
    pub acc: u32,
    pub warn: u32,
}

pub const THEMES: [Theme; 3] = [
    Theme { name: "PHOSPHOR", bg: 0x050c07, panel: 0x0b1a0f, grid: 0x163d20, dim: 0x2f8a46, fg: 0x3dff72, hi: 0xd2ffdc, acc: 0xffb43a, warn: 0xff5050 },
    Theme { name: "AMBER", bg: 0x0d0802, panel: 0x1c1206, grid: 0x3d2808, dim: 0x9a6a1c, fg: 0xffb000, hi: 0xffe8b0, acc: 0x5ad7ff, warn: 0xff5050 },
    Theme { name: "ICE", bg: 0x030a10, panel: 0x08161f, grid: 0x12354d, dim: 0x2f7fa6, fg: 0x5fd8ff, hi: 0xdaf6ff, acc: 0xff6fd8, warn: 0xff5050 },
];

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Act {
    Close,
    Minimize,
    Pin,
    Mini,
    Help,
    Back,
    Open(usize),
    Day(usize),
    Key(char),
}

#[derive(Clone, Copy)]
pub struct Hit {
    x: i32,
    y: i32,
    w: i32,
    h: i32,
    pub act: Act,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum View {
    Main,
    Detail,
}

pub struct Ui {
    pub view: View,
    pub mini: bool,
    pub help: bool,
    pub sel: Option<String>,
    pub scroll: usize,
    pub day: usize,
    pub theme: usize,
    pub scan: bool,
    pub pinned: bool,
    pub zoom: u32,
    pub mouse: Option<(i32, i32)>,
    pub blink: bool,
    pub hits: Vec<Hit>,
}

impl Ui {
    pub fn new(s: &Settings) -> Self {
        Ui {
            view: View::Main,
            mini: s.mini,
            help: false,
            sel: None,
            scroll: 0,
            day: DAYS - 1,
            theme: s.theme % THEMES.len(),
            scan: s.scan,
            pinned: s.pin,
            zoom: s.zoom,
            mouse: None,
            blink: true,
            hits: Vec::with_capacity(48),
        }
    }

    pub fn hit(&self, x: i32, y: i32) -> Option<Act> {
        self.hits
            .iter()
            .rev()
            .find(|h| x >= h.x && y >= h.y && x < h.x + h.w && y < h.y + h.h)
            .map(|h| h.act)
    }

    pub fn hover(&self) -> Option<Act> {
        self.mouse.and_then(|(x, y)| self.hit(x, y))
    }

    fn hov(&self, x: i32, y: i32, w: i32, h: i32) -> bool {
        self.mouse.is_some_and(|(mx, my)| mx >= x && my >= y && mx < x + w && my < y + h)
    }

    fn push(&mut self, x: i32, y: i32, w: i32, h: i32, act: Act) {
        self.hits.push(Hit { x, y, w, h, act });
    }

    pub fn height(&self) -> i32 {
        if self.mini {
            H_MINI
        } else {
            H_FULL
        }
    }
}

// -------------------------------------------------------------- format ----

fn scale(b: f64) -> (f64, usize) {
    let (mut v, mut i) = (b, 0);
    while v >= 1000.0 && i < 4 {
        v /= 1024.0;
        i += 1;
    }
    (v, i)
}

fn sig3(v: f64) -> String {
    if v >= 99.95 {
        format!("{v:.0}")
    } else if v >= 9.995 {
        format!("{v:.1}")
    } else {
        format!("{v:.2}")
    }
}

const UNITS: [&str; 5] = ["B", "KB", "MB", "GB", "TB"];

/// "3.41 GB"
pub fn bytes(b: u64) -> String {
    let (v, i) = scale(b as f64);
    if i == 0 {
        format!("{b} B")
    } else {
        format!("{} {}", sig3(v), UNITS[i])
    }
}

/// "3.41G" for tight columns, "-" for nothing.
pub fn short(b: u64) -> String {
    if b == 0 {
        return "-".into();
    }
    let (v, i) = scale(b as f64);
    if i == 0 {
        format!("{b}B")
    } else {
        format!("{}{}", sig3(v), &UNITS[i][..1])
    }
}

fn rate_parts(bps: f64) -> (String, &'static str) {
    let (v, i) = scale(bps.max(0.0));
    let n = if i == 0 { format!("{v:.0}") } else { sig3(v) };
    (n, ["B/s", "KB/s", "MB/s", "GB/s", "TB/s"][i])
}

fn rate(bps: f64) -> String {
    let (n, u) = rate_parts(bps);
    format!("{n}{u}")
}

/// Round a graph ceiling up to 1/2/5 steps; returns (bytes/s, label).
fn nice(v: f64) -> (f64, String) {
    let (val, mut i) = scale(v.max(8.0 * 1024.0));
    let mut n = [1.0, 2.0, 5.0, 10.0, 20.0, 50.0, 100.0, 200.0, 500.0, 1000.0]
        .into_iter()
        .find(|s| *s >= val)
        .unwrap_or(1000.0);
    if n >= 1000.0 && i < 4 {
        n = 1.0;
        i += 1;
    }
    (n * 1024f64.powi(i as i32), format!("{}{}/s", n, &UNITS[i][..1]))
}

fn trunc(s: &str, n: usize) -> String {
    if s.chars().count() <= n {
        s.to_string()
    } else {
        let mut t: String = s.chars().take(n.saturating_sub(1)).collect();
        t.push('…');
        t
    }
}

fn bar_h(v: f32, max: f64, full: i32) -> i32 {
    if v <= 0.0 || max <= 0.0 {
        0
    } else {
        ((v as f64 / max) * full as f64).ceil().clamp(1.0, full as f64) as i32
    }
}

// --------------------------------------------------------------- model ----

/// Connected network order first, then by 30-day total, then by name.
pub fn order(snap: &Snapshot) -> Vec<usize> {
    let mut v: Vec<usize> = (0..snap.nets.len()).collect();
    let tot = |n: &Net| {
        let (d, u) = net::sum_days(&n.days, DAYS);
        d + u
    };
    v.sort_by(|&a, &b| {
        let (na, nb) = (&snap.nets[a], &snap.nets[b]);
        nb.connected
            .cmp(&na.connected)
            .then(tot(nb).cmp(&tot(na)))
            .then(na.name.to_lowercase().cmp(&nb.name.to_lowercase()))
    });
    v
}

/// History with today's live bytes added for the connected network.
fn eff_days(n: &Net, snap: &Snapshot, live: &Live) -> Days {
    let mut d = n.days;
    if n.connected && snap.current.is_some() {
        d[DAYS - 1].0 += live.since_snap.0;
        d[DAYS - 1].1 += live.since_snap.1;
    }
    d
}

fn today_total(snap: &Snapshot, live: &Live) -> Option<u64> {
    snap.nets.iter().find(|n| n.connected).map(|n| {
        let d = eff_days(n, snap, live)[DAYS - 1];
        d.0 + d.1
    })
}

// -------------------------------------------------------------- render ----

pub fn render(c: &mut Canvas, ui: &mut Ui, snap: &Snapshot, live: &Live) {
    let th = &THEMES[ui.theme % THEMES.len()];
    ui.hits.clear();
    c.clear(th.bg);
    if ui.mini {
        mini_view(c, ui, snap, live, th);
    } else {
        match ui.view {
            View::Main => main_view(c, ui, snap, live, th),
            View::Detail => detail_view(c, ui, snap, live, th),
        }
        let hint = if ui.view == View::Main { "ENTER OPEN · C MINI · H HELP" } else { "ESC BACK · ←→ DAY · ↑↓ NET" };
        footer(c, ui, snap, th, hint);
    }
    title_bar(c, ui, snap, th);
    c.frame(0, 0, c.w, c.h, th.dim);
    if ui.help && !ui.mini {
        help(c, ui, th);
    }
}

fn title_bar(c: &mut Canvas, ui: &mut Ui, snap: &Snapshot, th: &Theme) {
    c.rect(0, 0, c.w, TITLE_H, th.fg);
    for i in 0..3 {
        let h = 3 + i * 2;
        c.rect(4 + i * 3, 9 - h, 2, h, th.bg);
    }
    let title = if ui.mini {
        snap.current.as_ref().map(|cur| trunc(&cur.ssid, 28)).unwrap_or_else(|| "NETMON".into())
    } else {
        "NETMON // WIFI DATA".into()
    };
    c.text(15, 2, &title, th.bg);
    let btns = [
        ('?', Act::Help),
        (if ui.pinned { '◆' } else { '◇' }, Act::Pin),
        (if ui.mini { '▴' } else { '▾' }, Act::Mini),
        ('_', Act::Minimize),
        ('×', Act::Close),
    ];
    let mut x = c.w - 1 - 11 * btns.len() as i32;
    for (g, act) in btns {
        if act == Act::Help && ui.mini {
            x += 11;
            continue;
        }
        let hv = ui.hov(x, 0, 11, TITLE_H);
        let close = act == Act::Close;
        if hv {
            c.rect(x, 1, 11, TITLE_H - 2, if close { th.warn } else { th.bg });
        }
        c.glyph(x + 3, 2, g, if hv && !close { th.fg } else { th.bg }, 1);
        ui.push(x, 0, 11, TITLE_H, act);
        x += 11;
    }
}

fn signal_bars(c: &mut Canvas, x: i32, y: i32, bars: u8, on: u32, off: u32) {
    const H: [i32; 5] = [2, 3, 5, 6, 8];
    for (i, h) in H.iter().enumerate() {
        c.rect(x + i as i32 * 3, y + 7 - h, 2, *h, if (i as u8) < bars { on } else { off });
    }
}

fn readout(c: &mut Canvas, x: i32, y: i32, arrow: char, bps: f64, col: u32, dim: u32) {
    let (n, u) = rate_parts(bps);
    c.glyph(x, y + 6, arrow, col, 1);
    let x2 = c.text_s(x + 8, y, &n, col, 2);
    c.text(x2 + 1, y + 7, u, dim);
}

fn scope(c: &mut Canvas, x0: i32, y0: i32, w: i32, h: i32, live: &Live, th: &Theme) {
    c.rect(x0, y0, w, h, th.panel);
    c.frame(x0 - 1, y0 - 1, w + 2, h + 2, th.grid);
    let mid = y0 + h / 2;
    for gx in (x0 + 23..x0 + w).step_by(24) {
        c.dots_v(gx, y0 + 1, h - 1, 3, th.grid);
    }
    c.dots_h(x0, y0 + h / 4, w, 3, th.grid);
    c.dots_h(x0, y0 + 3 * h / 4, w, 3, th.grid);
    c.dots_h(x0, mid, w, 2, th.dim);
    let n = (w / 3) as usize;
    let samples: Vec<(f32, f32)> = live.hist.iter().rev().take(n).copied().collect();
    let (md, ld) = nice(samples.iter().map(|s| s.0).fold(0.0, f32::max) as f64);
    let (mu, lu) = nice(samples.iter().map(|s| s.1).fold(0.0, f32::max) as f64);
    let up_room = mid - y0 - 1;
    let dn_room = y0 + h - mid - 2;
    for (i, s) in samples.iter().enumerate() {
        let x = x0 + w - 3 - i as i32 * 3;
        let hd = bar_h(s.0, md, up_room);
        if hd > 0 {
            c.rect(x, mid - hd, 2, hd, th.fg);
            c.rect(x, mid - hd, 2, 1, th.hi);
        }
        let hu = bar_h(s.1, mu, dn_room);
        if hu > 0 {
            c.rect(x, mid + 1, 2, hu, th.acc);
        }
    }
    c.rect(x0, y0, tw(&ld) + 3, 9, th.panel);
    c.text(x0 + 1, y0 + 1, &ld, th.dim);
    c.rect(x0, y0 + h - 9, tw(&lu) + 3, 9, th.panel);
    c.text(x0 + 1, y0 + h - 8, &lu, th.dim);
}

fn main_view(c: &mut Canvas, ui: &mut Ui, snap: &Snapshot, live: &Live, th: &Theme) {
    // ---- live header
    let y = 17;
    match &snap.current {
        Some(cur) => {
            c.rect(5, y - 2, 27, 11, th.fg);
            c.text(7, y, "LIVE", th.bg);
            c.text(37, y, &trunc(&cur.ssid, 33), th.hi);
            signal_bars(c, W - 20, y, cur.bars, th.fg, th.grid);
        }
        None => {
            c.rect(5, y - 2, 27, 11, th.grid);
            c.text(7, y, "IDLE", th.dim);
            let msg = if snap.busy && snap.nets.is_empty() { "SCANNING…" } else { "NOT CONNECTED TO WIFI" };
            c.text(37, y, msg, th.warn);
        }
    }
    readout(c, 6, 29, '↓', live.rate.0, th.fg, th.dim);
    readout(c, 140, 29, '↑', live.rate.1, th.acc, th.dim);
    scope(c, 5, 48, W - 10, 38, live, th);

    // ---- session + today
    let y = 91;
    let mut x = c.text(6, y, "SESSION", th.dim) + 5;
    x = c.text(x, y, &format!("↓{}", short(live.session.0)), th.fg) + 5;
    c.text(x, y, &format!("↑{}", short(live.session.1)), th.acc);
    if let Some(t) = today_total(snap, live) {
        let s = bytes(t);
        c.text_r(W - 6, y, &s, th.hi);
        c.text_r(W - 11 - tw(&s), y, "TODAY", th.dim);
    }
    c.hline(4, 103, W - 8, th.grid);

    // ---- network table
    let y = 106;
    c.text(13, y, "WIFI NETWORK", th.dim);
    c.text_r(COL[0], y, "TODAY", th.dim);
    c.text_r(COL[1], y, "7 DAYS", th.dim);
    c.text_r(COL[2], y, "30 DAYS", th.dim);

    let order = order(snap);
    if order.is_empty() {
        let msg = if snap.busy { "READING USAGE RECORDS…" } else { "NO SAVED WIFI NETWORKS" };
        c.text_c(W / 2, LIST_Y + 36, msg, th.dim);
        return;
    }
    let max_scroll = order.len().saturating_sub(ROWS);
    ui.scroll = ui.scroll.min(max_scroll);
    for (row, &ni) in order.iter().skip(ui.scroll).take(ROWS).enumerate() {
        let y = LIST_Y + row as i32 * ROW_H;
        let net = &snap.nets[ni];
        let d = eff_days(net, snap, live);
        let vals = [1usize, 7, 30].map(|n| {
            let (a, b) = net::sum_days(&d, n);
            a + b
        });
        let selected = ui.sel.as_deref() == Some(net.name.as_str());
        let (rx, ry, rw) = (4, y - 2, W - 12);
        let hovered = ui.hov(rx, ry, rw, ROW_H);
        let quiet = vals[2] == 0;
        let (cname, cval) = if selected {
            c.rect(rx, ry, rw, ROW_H, th.fg);
            (th.bg, th.bg)
        } else {
            if hovered {
                c.rect(rx, ry, rw, ROW_H, th.panel);
            }
            let base = if quiet { th.dim } else { th.fg };
            (if net.connected { th.hi } else { base }, base)
        };
        if selected {
            c.glyph(6, y, '►', th.bg, 1);
        }
        let nx = c.text(13, y, &trunc(&net.name, 17), cname);
        if net.connected {
            c.glyph(nx + 1, y, '•', if selected { th.bg } else { th.fg }, 1);
        }
        for (k, v) in vals.iter().enumerate() {
            let (s, col) = if !net.loaded {
                ("…".to_string(), if selected { th.bg } else { th.dim })
            } else {
                (short(*v), if *v == 0 && !selected { th.dim } else { cval })
            };
            c.text_r(COL[k], y, &s, col);
        }
        ui.push(rx, ry, rw, ROW_H, Act::Open(ni));
    }
    if order.len() > ROWS {
        let (ty, th_) = (LIST_Y - 2, ROWS as i32 * ROW_H);
        c.rect(W - 6, ty, 2, th_, th.grid);
        let kh = (th_ * ROWS as i32 / order.len() as i32).max(6);
        let ky = ty + (th_ - kh) * ui.scroll as i32 / max_scroll.max(1) as i32;
        c.rect(W - 6, ky, 2, kh, th.dim);
    }
}

fn day_name(snap: &Snapshot, i: usize) -> String {
    let lb = snap.labels[i];
    match DAYS - 1 - i {
        0 => "TODAY".into(),
        1 => "YESTERDAY".into(),
        _ => format!(
            "{} {} {}",
            DOW[(lb.dow as usize) % 7],
            lb.day,
            MON[(lb.month as usize).clamp(1, 12) - 1]
        ),
    }
}

fn detail_view(c: &mut Canvas, ui: &mut Ui, snap: &Snapshot, live: &Live, th: &Theme) {
    let Some(ni) = ui.sel.as_ref().and_then(|s| snap.nets.iter().position(|n| &n.name == s)) else {
        ui.view = View::Main;
        return main_view(c, ui, snap, live, th);
    };
    let net = &snap.nets[ni];
    let d = eff_days(net, snap, live);

    // ---- header
    let hv = ui.hov(4, 14, 42, 11);
    if hv {
        c.rect(4, 14, 42, 11, th.fg);
    }
    c.text(6, 16, "◄ BACK", if hv { th.bg } else { th.fg });
    ui.push(4, 14, 42, 11, Act::Back);
    c.text_r(W - 6, 16, &trunc(&net.name, 34), th.hi);
    let y = 28;
    match (&snap.current, net.connected) {
        (Some(cur), true) => {
            signal_bars(c, W - 20, y, cur.bars, th.fg, th.grid);
            c.text_r(W - 25, y, "CONNECTED", th.fg);
            if ui.blink {
                c.glyph(W - 31 - tw("CONNECTED"), y, '•', th.fg, 1);
            }
        }
        _ => c.text_r(W - 6, y, "SAVED NETWORK", th.dim),
    }

    // ---- totals table
    let cols = [122, 190, 262];
    let y = 42;
    c.text_r(cols[0], y, "↓ DOWN", th.dim);
    c.text_r(cols[1], y, "↑ UP", th.dim);
    c.text_r(cols[2], y, "Σ TOTAL", th.dim);
    for (k, (label, n)) in [("TODAY", 1), ("7 DAYS", 7), ("30 DAYS", 30)].into_iter().enumerate() {
        let yy = 54 + k as i32 * 11;
        let (dn, up) = net::sum_days(&d, n);
        c.text(8, yy, label, th.dim);
        c.text_r(cols[0], yy, &bytes(dn), th.fg);
        c.text_r(cols[1], yy, &bytes(up), th.acc);
        c.text_r(cols[2], yy, &bytes(dn + up), th.hi);
    }
    c.hline(4, 88, W - 8, th.grid);

    // ---- 30 day chart
    let max = d.iter().map(|x| x.0 + x.1).max().unwrap_or(0);
    c.text(6, 92, "DAILY · LAST 30 DAYS", th.dim);
    if max > 0 {
        c.text_r(W - 6, 92, &format!("PEAK {}", short(max)), th.dim);
    }
    let (x0, y0, ch, pitch) = (17, 104, 62, 8);
    let span = DAYS as i32 * pitch;
    for k in 0..4 {
        c.dots_h(x0 - 2, y0 + ch * k / 4, span + 1, 3, th.grid);
    }
    for i in 0..DAYS {
        let x = x0 + i as i32 * pitch;
        let (dn, up) = d[i];
        let t = dn + up;
        let sel = i == ui.day;
        if sel {
            c.rect(x - 1, y0, pitch, ch, th.panel);
        }
        if t > 0 && max > 0 {
            let h = ((t as f64 / max as f64) * ch as f64).ceil().max(1.0) as i32;
            let hd = ((dn as f64 / t as f64) * h as f64).round() as i32;
            c.rect(x, y0 + ch - h, 6, h - hd, th.acc);
            c.rect(x, y0 + ch - hd, 6, hd, th.fg);
            if sel {
                c.rect(x, y0 + ch - h, 6, 1, th.hi);
            }
        } else {
            c.rect(x, y0 + ch - 1, 6, 1, th.grid);
        }
        if sel {
            c.rect(x, y0 + ch + 2, 6, 2, th.hi);
        }
        ui.push(x - 1, y0, pitch, ch + 14, Act::Day(i));
    }
    c.hline(x0 - 2, y0 + ch, span + 1, th.dim);
    for i in (0..DAYS).filter(|i| (DAYS - 1 - i) % 7 == 0) {
        let x = x0 + i as i32 * pitch;
        let col = if i == DAYS - 1 { th.hi } else { th.dim };
        c.text_c(x + 3, y0 + ch + 6, &snap.labels[i].day.to_string(), col);
    }

    // ---- selected day + stats
    let y = 184;
    let (dn, up) = d[ui.day];
    c.text(6, y, &day_name(snap, ui.day), th.hi);
    let s3 = format!("Σ{}", bytes(dn + up));
    let s2 = format!("↑{}", bytes(up));
    let s1 = format!("↓{}", bytes(dn));
    c.text_r(W - 6, y, &s3, th.hi);
    let x3 = W - 12 - tw(&s3);
    c.text_r(x3, y, &s2, th.acc);
    c.text_r(x3 - 6 - tw(&s2), y, &s1, th.fg);

    let (a, b) = net::sum_days(&d, DAYS);
    let active = d.iter().filter(|x| x.0 + x.1 > 0).count();
    let y = 196;
    let x = c.text(6, y, "AVG/DAY", th.dim) + 6;
    c.text(x, y, &bytes((a + b) / DAYS as u64), th.fg);
    c.text_r(W - 6, y, &format!("USED ON {active}/30 DAYS"), th.dim);
    if max > 0 {
        if let Some(pi) = (0..DAYS).max_by_key(|&i| d[i].0 + d[i].1) {
            let y = 207;
            let x = c.text(6, y, "BUSIEST", th.dim) + 6;
            c.text(x, y, &format!("{} · {}", day_name(snap, pi), bytes(max)), th.fg);
        }
    }
}

fn footer(c: &mut Canvas, ui: &Ui, snap: &Snapshot, th: &Theme, hint: &str) {
    let y = c.h - 11;
    c.hline(4, y - 4, c.w - 8, th.grid);
    if let Some(e) = &snap.error {
        c.text(6, y, &trunc(e, 30), th.warn);
    } else {
        c.text(6, y, hint, th.dim);
    }
    if snap.busy && snap.total > 0 {
        c.text_r(c.w - 6, y, &format!("SYNC {}/{}", snap.done, snap.total), th.fg);
    } else {
        let (h, m) = net::clock();
        let s = format!("{:02}{}{:02}", h, if ui.blink { ':' } else { ' ' }, m);
        c.text_r(c.w - 6, y, &s, th.dim);
    }
}

fn mini_view(c: &mut Canvas, ui: &mut Ui, snap: &Snapshot, live: &Live, th: &Theme) {
    let _ = &ui;
    let y = 15;
    if snap.current.is_some() {
        let x = c.text(5, y, &format!("↓{}", rate(live.rate.0)), th.fg) + 6;
        c.text(x, y, &format!("↑{}", rate(live.rate.1)), th.acc);
        if let Some(t) = today_total(snap, live) {
            let s = bytes(t);
            c.text_r(W - 5, y, &s, th.hi);
            c.text_r(W - 10 - tw(&s), y, "TODAY", th.dim);
        }
    } else {
        c.text(5, y, "NOT CONNECTED TO WIFI", th.warn);
    }
    let (x0, y0, w, h) = (4, 25, W - 8, 8);
    c.rect(x0, y0, w, h, th.panel);
    let n = (w / 2) as usize;
    let s: Vec<(f32, f32)> = live.hist.iter().rev().take(n).copied().collect();
    let (md, _) = nice(s.iter().map(|v| v.0).fold(0.0, f32::max) as f64);
    let (mu, _) = nice(s.iter().map(|v| v.1).fold(0.0, f32::max) as f64);
    for (i, v) in s.iter().enumerate() {
        let x = x0 + w - 2 - i as i32 * 2;
        let hd = bar_h(v.0, md, h);
        c.rect(x, y0 + h - hd, 1, hd, th.fg);
        let hu = bar_h(v.1, mu, h);
        c.rect(x + 1, y0 + h - hu, 1, hu, th.acc);
    }
}

fn help(c: &mut Canvas, ui: &mut Ui, th: &Theme) {
    ui.hits.retain(|h| matches!(h.act, Act::Close | Act::Minimize | Act::Pin | Act::Mini | Act::Help));
    c.rect(1, TITLE_H, c.w - 2, c.h - TITLE_H - 1, th.bg);
    let (x, y, w, h) = (14, 22, W - 28, 184);
    c.frame(x, y, w, h, th.fg);
    c.frame(x + 2, y + 2, w - 4, h - 4, th.dim);
    c.rect(x + 10, y, 40, 3, th.bg);
    c.text(x + 13, y - 3, "KEYS", th.hi);
    let lines: [(&str, String, Option<char>); 12] = [
        ("↑ ↓", "select network".into(), None),
        ("ENTER", "open details".into(), None),
        ("ESC", "back".into(), None),
        ("← →", "pick a day".into(), None),
        ("C", "mini mode".into(), Some('c')),
        ("P", format!("pin on top: {}", if ui.pinned { "ON" } else { "OFF" }), Some('p')),
        ("T", format!("theme: {}", th.name), Some('t')),
        ("S", format!("scanlines: {}", if ui.scan { "ON" } else { "OFF" }), Some('s')),
        ("Z + -", format!("pixel size: x{}", ui.zoom), Some('z')),
        ("R", "resync all networks".into(), Some('r')),
        ("H", "close this help".into(), Some('h')),
        ("Q", "quit".into(), Some('q')),
    ];
    for (i, (k, desc, act)) in lines.iter().enumerate() {
        let ly = y + 10 + i as i32 * 12;
        let (lx, lw) = (x + 5, w - 10);
        let hv = act.is_some() && ui.hov(lx, ly - 2, lw, 12);
        if hv {
            c.rect(lx, ly - 2, lw, 11, th.panel);
        }
        c.text(x + 12, ly, k, th.fg);
        c.text(x + 52, ly, desc, if act.is_some() { th.hi } else { th.dim });
        if let Some(ch) = act {
            ui.push(lx, ly - 2, lw, 12, Act::Key(*ch));
        }
    }
    c.text_c(W / 2, y + h - 13, "data: windows usage records", th.dim);
}
