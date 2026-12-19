//! Everything you see: layouts for the main list, the per-network detail page
//! (days / months / apps), the data cap editor, the mini bar and the help
//! overlay, drawn onto a small logical canvas.

use std::time::Instant;

use crate::gfx::{tw, Canvas};
use crate::net::{self, key_parts, DateKey, Days, Kind, Live, Net, Snapshot, DAYS};
use crate::plan::{self, ordinal, Pace, Period, Plan, Plans, LIMITS};
use crate::settings::Settings;

pub const W: i32 = 272;
pub const H_FULL: i32 = 244;
pub const H_MINI: i32 = 36;
pub const TITLE_H: i32 = 12;
pub const ROWS: usize = 10;
const ROW_H: i32 = 11;
const LIST_Y: i32 = 117;
const COL: [i32; 3] = [160, 210, 262];
/// Top of the tab content on the detail page.
const TAB_Y: i32 = 127;
const CHART_H: i32 = 46;

const DOW: [&str; 7] = ["SUN", "MON", "TUE", "WED", "THU", "FRI", "SAT"];
const MON: [&str; 12] = ["JAN", "FEB", "MAR", "APR", "MAY", "JUN", "JUL", "AUG", "SEP", "OCT", "NOV", "DEC"];
const MONTH: [&str; 12] = [
    "JANUARY", "FEBRUARY", "MARCH", "APRIL", "MAY", "JUNE", "JULY", "AUGUST", "SEPTEMBER", "OCTOBER", "NOVEMBER",
    "DECEMBER",
];
/// App usage periods on the APPS tab.
pub const PERIODS: [&str; 4] = ["TODAY", "7 DAYS", "MONTH", "30 DAYS"];

pub struct Theme {
    pub name: &'static str,
    pub bg: u32,
    pub panel: u32,
    pub grid: u32,
    pub dim: u32,
    pub fg: u32,
    pub hi: u32,
    pub acc: u32,
    pub caution: u32,
    pub warn: u32,
}

pub const THEMES: [Theme; 3] = [
    Theme { name: "PHOSPHOR", bg: 0x050c07, panel: 0x0b1a0f, grid: 0x163d20, dim: 0x2f8a46, fg: 0x3dff72, hi: 0xd2ffdc, acc: 0xffb43a, caution: 0xffe04a, warn: 0xff5050 },
    Theme { name: "AMBER", bg: 0x0d0802, panel: 0x1c1206, grid: 0x3d2808, dim: 0x9a6a1c, fg: 0xffb000, hi: 0xffe8b0, acc: 0x5ad7ff, caution: 0xff7a2a, warn: 0xff4040 },
    Theme { name: "ICE", bg: 0x030a10, panel: 0x08161f, grid: 0x12354d, dim: 0x2f7fa6, fg: 0x5fd8ff, hi: 0xdaf6ff, acc: 0xff6fd8, caution: 0xffe04a, warn: 0xff5050 },
];

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Tab {
    Days,
    Months,
    Apps,
}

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
    Month(usize),
    Tab(Tab),
    Plan,
    Period(i8),
    EdSel(u8),
    EdAdj(u8, i8),
    EdSave,
    EdRemove,
    EdCancel,
    /// Hide or show again the selected network.
    Hide,
    Key(char),
}

/// Pseudo key for "hide / unhide" lines in the help overlay (the DEL key).
pub const KEY_HIDE: char = '\u{7f}';
/// Window opacity steps, in percent.
pub const OPACITY: [u8; 7] = [100, 90, 80, 70, 60, 50, 40];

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

/// The data cap editor's working copy.
pub struct Editor {
    pub id: String,
    pub name: String,
    pub field: u8,
    pub limit: usize,
    pub period: Period,
    pub day: u8,
}

impl Editor {
    pub fn new(id: &str, name: &str, p: Plan) -> Self {
        let limit = LIMITS
            .iter()
            .enumerate()
            .min_by_key(|(_, l)| l.abs_diff(p.limit))
            .map(|(i, _)| i)
            .unwrap_or(0);
        Editor { id: id.to_string(), name: name.to_string(), field: 0, limit, period: p.period, day: p.cycle_day }
    }

    pub fn adjust(&mut self, field: u8, d: i8) {
        match field {
            0 => self.limit = (self.limit as i32 + d as i32).clamp(0, LIMITS.len() as i32 - 1) as usize,
            1 => self.period = if self.period == Period::Day { Period::Month } else { Period::Day },
            _ => self.day = ((self.day as i32 - 1 + d as i32).rem_euclid(28) + 1) as u8,
        }
    }

    pub fn plan(&self) -> Plan {
        Plan { limit: LIMITS[self.limit], period: self.period, cycle_day: self.day }
    }
}

pub struct Ui {
    pub view: View,
    pub mini: bool,
    pub help: bool,
    /// Selected network id.
    pub sel: Option<String>,
    pub scroll: usize,
    pub day: usize,
    pub month: usize,
    pub tab: Tab,
    pub period: usize,
    pub editor: Option<Editor>,
    pub theme: usize,
    pub scan: bool,
    pub pinned: bool,
    pub zoom: u32,
    pub close_to_tray: bool,
    pub hotkey_ok: bool,
    /// List hidden networks too (dimmed), so they can be shown again.
    pub show_hidden: bool,
    /// Window opacity in percent, for the full window and the mini bar.
    pub opacity: u8,
    pub opacity_mini: u8,
    /// Short message shown in the footer for a few seconds.
    pub notice: Option<(String, Instant)>,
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
            month: 11,
            tab: Tab::Days,
            period: 3,
            editor: None,
            theme: s.theme % THEMES.len(),
            scan: s.scan,
            pinned: s.pin,
            zoom: s.zoom,
            close_to_tray: s.close_to_tray,
            hotkey_ok: false,
            show_hidden: false,
            opacity: s.opacity,
            opacity_mini: s.opacity_mini,
            notice: None,
            mouse: None,
            blink: true,
            hits: Vec::with_capacity(64),
        }
    }

    /// Opacity for the current mode, in percent.
    pub fn alpha(&self) -> u8 {
        if self.mini {
            self.opacity_mini
        } else {
            self.opacity
        }
    }

    /// Step the current mode's opacity down, wrapping back to 100 %.
    pub fn next_opacity(&mut self) -> u8 {
        let cur = self.alpha();
        let i = OPACITY.iter().position(|&o| o == cur).map_or(0, |i| (i + 1) % OPACITY.len());
        let o = OPACITY[i];
        if self.mini {
            self.opacity_mini = o;
        } else {
            self.opacity = o;
        }
        o
    }

    pub fn notify(&mut self, s: impl Into<String>) {
        self.notice = Some((s.into(), Instant::now()));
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

/// Cap sizes: "10 GB", "1.5 GB", "250 MB", "1 TB".
pub fn limit_str(l: u64) -> String {
    const MB: u64 = 1 << 20;
    const GB: u64 = 1 << 30;
    if l == 0 {
        "NO CAP".into()
    } else if l >= 1024 * GB {
        format!("{} TB", l / (1024 * GB))
    } else if l >= GB {
        let g = l as f64 / GB as f64;
        if g.fract() == 0.0 {
            format!("{g:.0} GB")
        } else {
            format!("{g:.1} GB")
        }
    } else {
        format!("{} MB", l / MB)
    }
}

fn rate_parts(bps: f64) -> (String, &'static str) {
    let (v, i) = scale(bps.max(0.0));
    let n = if i == 0 { format!("{v:.0}") } else { sig3(v) };
    (n, ["B/s", "KB/s", "MB/s", "GB/s", "TB/s"][i])
}

pub fn rate(bps: f64) -> String {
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

pub fn trunc(s: &str, n: usize) -> String {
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

fn date_str(k: DateKey) -> String {
    let (_, m, d) = key_parts(k);
    format!("{d} {}", MON[(m as usize).clamp(1, 12) - 1])
}

fn days_in_month(y: u16, m: u8) -> u8 {
    match m {
        2 if (y % 4 == 0 && y % 100 != 0) || y % 400 == 0 => 29,
        2 => 28,
        4 | 6 | 9 | 11 => 30,
        _ => 31,
    }
}

fn level_color(th: &Theme, level: u8) -> u32 {
    match level {
        0 => th.fg,
        1 => th.caution,
        _ => th.warn,
    }
}

// --------------------------------------------------------------- model ----

/// Networks in list order: connected first, then by 30-day total, then by
/// name. Hidden networks are left out unless `all`.
pub fn order(snap: &Snapshot, plans: &Plans, all: bool) -> Vec<usize> {
    let mut v: Vec<usize> = (0..snap.nets.len()).filter(|&i| all || !plans.is_hidden(&snap.nets[i].id())).collect();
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

/// History with today's live bytes added for the network being watched.
pub fn eff_days(n: &Net, snap: &Snapshot, live: &Live) -> Days {
    let mut d = n.days;
    if snap.is_current(n) {
        d[DAYS - 1].0 += live.since_snap.0;
        d[DAYS - 1].1 += live.since_snap.1;
    }
    d
}

fn month_start(snap: &Snapshot, plan: &Plan) -> DateKey {
    plan::cycle_start(snap.today(), plan.cycle_day)
}

/// Days back (0 = today only) for an APPS period of a network.
pub fn apps_back(snap: &Snapshot, plans: &Plans, id: &str, period: usize) -> u32 {
    match period {
        0 => 0,
        1 => 6,
        2 => {
            let start = month_start(snap, &plans.get(id));
            snap.labels
                .iter()
                .position(|l| l.key() == start)
                .map(|i| (DAYS - 1 - i) as u32)
                .unwrap_or(DAYS as u32)
        }
        _ => DAYS as u32 - 1,
    }
}

fn current_net(snap: &Snapshot) -> Option<&Net> {
    snap.nets.iter().find(|n| snap.is_current(n))
}

/// Cap usage of a network: (used, limit, level), None without a cap.
fn cap_state(n: &Net, d: &Days, snap: &Snapshot, plans: &Plans) -> Option<(u64, u64, u8)> {
    let p = plans.get(&n.id());
    if p.limit == 0 {
        return None;
    }
    let (used, _) = plan::used(&p, n, d, &snap.labels);
    Some((used, p.limit, plan::level(used, p.limit)))
}

/// How much of today has passed (0..=1).
pub fn today_frac(snap: &Snapshot) -> f64 {
    if snap.day0 == 0 {
        return 0.5;
    }
    ((net::now_ticks() - snap.day0) as f64 / net::DAY as f64).clamp(0.0, 1.0)
}

/// The forecast line: text, and 0 = fine, 1 = on pace to pass the cap,
/// 2 = already over it.
fn pace_line(p: &Plan, used: u64, pace: Pace) -> (String, u8) {
    let over = p.limit > 0 && used >= p.limit;
    let (by, hit) = match pace {
        Pace::Quiet => return ("NO RECENT USAGE TO PROJECT".into(), 0),
        Pace::Month { end, last_day, hit } => {
            (format!("~{} BY {}", bytes(end), date_str(last_day)), hit.map(date_str))
        }
        Pace::Day { end, hit } => {
            (format!("~{} BY MIDNIGHT", bytes(end)), hit.map(|(h, m)| format!("{h:02}:{m:02}")))
        }
    };
    let end = match pace {
        Pace::Month { end, .. } | Pace::Day { end, .. } => end,
        Pace::Quiet => 0,
    };
    if over {
        (format!("CAP REACHED · {by}"), 2)
    } else if let Some(h) = hit {
        (format!("CAP HIT ~{h} · {by}"), 1)
    } else if p.limit > 0 {
        (format!("{by} · {}% OF CAP", end * 100 / p.limit), 0)
    } else {
        (by, 0)
    }
}

fn title_case(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut first = true;
    for ch in s.chars() {
        if ch.is_ascii_alphabetic() {
            out.push(if first { ch } else { ch.to_ascii_lowercase() });
            first = false;
        } else {
            out.push(ch);
            first = true;
        }
    }
    out
}

/// Text for the tray icon's tooltip (max 127 characters).
pub fn tray_tip(snap: &Snapshot, live: &Live, plans: &Plans) -> String {
    let Some(n) = current_net(snap) else {
        return "NETMON · not connected".into();
    };
    let d = eff_days(n, snap, live);
    let p = plans.get(&n.id());
    let (md, mu) = plan::sum_since(n, &d, &snap.labels, month_start(snap, &p));
    let mut s = format!(
        "NETMON · {}\nToday {} · Month {}",
        trunc(&n.name, 28),
        bytes(d[DAYS - 1].0 + d[DAYS - 1].1),
        bytes(md + mu)
    );
    if let Some((used, limit, _)) = cap_state(n, &d, snap, plans) {
        let per = if p.period == Period::Day { "day" } else { "month" };
        s += &format!("\nCap {}% of {}/{}", used * 100 / limit.max(1), limit_str(limit), per);
    }
    if n.loaded {
        let line = match plan::pace(&p, n, &d, &snap.labels, today_frac(snap)) {
            Pace::Quiet => None,
            Pace::Month { hit: Some(k), .. } if p.limit > 0 => Some(format!("cap hit ~{}", title_case(&date_str(k)))),
            Pace::Month { end, last_day, .. } => Some(format!("~{} by {}", bytes(end), title_case(&date_str(last_day)))),
            Pace::Day { hit: Some((h, m)), .. } if p.limit > 0 => Some(format!("cap hit ~{h:02}:{m:02}")),
            Pace::Day { end, .. } => Some(format!("~{} by midnight", bytes(end))),
        };
        if let Some(l) = line {
            s += &format!("\nPace: {l}");
        }
    }
    s
}

// -------------------------------------------------------------- render ----

pub fn render(c: &mut Canvas, ui: &mut Ui, snap: &Snapshot, live: &Live, plans: &Plans) {
    let th = &THEMES[ui.theme % THEMES.len()];
    ui.hits.clear();
    c.clear(th.bg);
    if ui.mini {
        mini_view(c, snap, live, plans, th);
    } else {
        match ui.view {
            View::Main => main_view(c, ui, snap, live, plans, th),
            View::Detail => detail_view(c, ui, snap, live, plans, th),
        }
        let hint = if ui.view == View::Main { "ENTER OPEN · L CAP · H HELP" } else { "ESC BACK · TAB VIEW · L CAP" };
        footer(c, ui, snap, th, hint);
    }
    title_bar(c, ui, snap, th);
    c.frame(0, 0, c.w, c.h, th.dim);
    if !ui.mini {
        if ui.editor.is_some() {
            editor(c, ui, snap, th);
        } else if ui.help {
            help(c, ui, plans, th);
        }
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
        "NETMON // NET DATA".into()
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

/// Outlined tag such as "LAN"; returns the x after it.
fn tag(c: &mut Canvas, x: i32, y: i32, s: &str, col: u32) -> i32 {
    let w = tw(s) + 4;
    c.frame(x, y - 2, w, 11, col);
    c.text(x + 2, y, s, col);
    x + w + 3
}

/// Filled badge such as "METERED"; returns the x after it.
fn badge(c: &mut Canvas, x: i32, y: i32, s: &str, fill: u32, ink: u32) -> i32 {
    let w = tw(s) + 4;
    c.rect(x, y - 2, w, 11, fill);
    c.text(x + 2, y, s, ink);
    x + w + 3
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

fn main_view(c: &mut Canvas, ui: &mut Ui, snap: &Snapshot, live: &Live, plans: &Plans, th: &Theme) {
    // ---- live header
    let y = 17;
    match &snap.current {
        Some(cur) => {
            c.rect(5, y - 2, 27, 11, th.fg);
            c.text(7, y, "LIVE", th.bg);
            let wifi = cur.kind == Kind::Wifi;
            let mut right = W - 6 - if wifi { 17 } else { 0 };
            if cur.metered {
                right -= tw("METERED") + 7;
                badge(c, right + 3, y, "METERED", th.caution, th.bg);
            }
            if !wifi {
                right -= tw(cur.kind.tag()) + 7;
                tag(c, right + 3, y, cur.kind.tag(), th.dim);
            }
            let room = ((right - 37) / 6).max(4) as usize;
            c.text(37, y, &trunc(&cur.ssid, room), th.hi);
            if wifi {
                signal_bars(c, W - 20, y, cur.bars, th.fg, th.grid);
            }
        }
        None => {
            c.rect(5, y - 2, 27, 11, th.grid);
            c.text(7, y, "IDLE", th.dim);
            let msg = if snap.busy && snap.nets.is_empty() { "SCANNING…" } else { "NOT CONNECTED" };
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
    if let Some(n) = current_net(snap) {
        let d = eff_days(n, snap, live)[DAYS - 1];
        let s = bytes(d.0 + d.1);
        c.text_r(W - 6, y, &s, th.hi);
        c.text_r(W - 11 - tw(&s), y, "TODAY", th.dim);
    }
    c.hline(4, 103, W - 8, th.grid);

    // ---- network table
    let y = 106;
    let hidden = snap.nets.iter().filter(|n| plans.is_hidden(&n.id())).count();
    if ui.show_hidden && hidden > 0 {
        c.text(13, y, "ALL NETWORKS", th.acc);
    } else {
        let x = c.text(13, y, "NETWORK", th.dim) + 6;
        if hidden > 0 {
            c.text(x, y, &format!("+{hidden} HIDDEN"), th.dim);
        }
    }
    c.text_r(COL[0], y, "TODAY", th.dim);
    c.text_r(COL[1], y, "7 DAYS", th.dim);
    c.text_r(COL[2], y, "MONTH", th.dim);

    let order = order(snap, plans, ui.show_hidden);
    if order.is_empty() {
        let msg = if snap.busy {
            "READING USAGE RECORDS…"
        } else if hidden > 0 {
            "ALL NETWORKS HIDDEN · V SHOWS THEM"
        } else {
            "NO SAVED NETWORKS"
        };
        c.text_c(W / 2, LIST_Y + 36, msg, th.dim);
        return;
    }
    let max_scroll = order.len().saturating_sub(ROWS);
    ui.scroll = ui.scroll.min(max_scroll);
    for (row, &ni) in order.iter().skip(ui.scroll).take(ROWS).enumerate() {
        let y = LIST_Y + row as i32 * ROW_H;
        let net = &snap.nets[ni];
        let id = net.id();
        let p = plans.get(&id);
        let d = eff_days(net, snap, live);
        let (md, mu) = plan::sum_since(net, &d, &snap.labels, month_start(snap, &p));
        let vals = [d[DAYS - 1].0 + d[DAYS - 1].1, {
            let (a, b) = net::sum_days(&d, 7);
            a + b
        }, md + mu];
        let cap = cap_state(net, &d, snap, plans);
        let selected = ui.sel.as_deref() == Some(id.as_str());
        let hidden = plans.is_hidden(&id);
        let (rx, ry, rw) = (4, y - 2, W - 12);
        let hovered = ui.hov(rx, ry, rw, ROW_H);
        let quiet = net::sum_days(&d, DAYS).0 + net::sum_days(&d, DAYS).1 == 0 && vals[2] == 0;
        let (cname, cval) = if selected {
            c.rect(rx, ry, rw, ROW_H, th.fg);
            (th.bg, th.bg)
        } else {
            if hovered {
                c.rect(rx, ry, rw, ROW_H, th.panel);
            }
            let base = if quiet || hidden { th.dim } else { th.fg };
            (if net.connected && !hidden { th.hi } else { base }, base)
        };
        if selected {
            c.glyph(6, y, '►', th.bg, 1);
        } else if hidden {
            c.glyph(6, y, '×', th.dim, 1);
        }
        let wired = net.kind != Kind::Wifi;
        let room = if wired { 17 - net.kind.tag().len() - 1 } else { 17 };
        let mut nx = c.text(13, y, &trunc(&net.name, room), cname);
        if wired {
            nx = c.text(nx + 3, y, net.kind.tag(), if selected { th.bg } else { th.dim });
        }
        if net.connected {
            c.glyph(nx + 1, y, '•', if selected { th.bg } else { th.fg }, 1);
        }
        // cap progress under the name
        if let Some((used, limit, lvl)) = cap {
            let bw = 100;
            let f = ((used as f64 / limit as f64).min(1.0) * bw as f64).round() as i32;
            c.rect(13, y + 8, bw, 1, if selected { th.dim } else { th.grid });
            let f = if used > 0 { f.max(1) } else { 0 };
            c.rect(13, y + 8, f, 1, if selected { th.bg } else { level_color(th, lvl) });
        }
        let capped_col = cap.map(|(_, _, l)| (if p.period == Period::Day { 0 } else { 2 }, l));
        for (k, v) in vals.iter().enumerate() {
            let (s, mut col) = if !net.loaded {
                ("…".to_string(), if selected { th.bg } else { th.dim })
            } else {
                (short(*v), if *v == 0 && !selected { th.dim } else { cval })
            };
            if let Some((ck, l)) = capped_col {
                if ck == k && l > 0 && !selected {
                    col = level_color(th, l);
                }
            }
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
        _ => format!("{} {} {}", DOW[(lb.dow as usize) % 7], lb.day, MON[(lb.month as usize).clamp(1, 12) - 1]),
    }
}

/// Down / up / total line, right-aligned at the edge.
fn dut(c: &mut Canvas, y: i32, dn: u64, up: u64, th: &Theme) {
    let s3 = format!("Σ{}", bytes(dn + up));
    let s2 = format!("↑{}", bytes(up));
    let s1 = format!("↓{}", bytes(dn));
    c.text_r(W - 6, y, &s3, th.hi);
    let x3 = W - 12 - tw(&s3);
    c.text_r(x3, y, &s2, th.acc);
    c.text_r(x3 - 6 - tw(&s2), y, &s1, th.fg);
}

/// Stacked down/up bar from a baseline.
fn stack_bar(c: &mut Canvas, x: i32, base: i32, w: i32, h: i32, dn: u64, up: u64, max: u64, th: &Theme) {
    let t = dn + up;
    if t == 0 || max == 0 {
        c.rect(x, base - 1, w, 1, th.grid);
        return;
    }
    let bh = ((t as f64 / max as f64) * h as f64).ceil().max(1.0) as i32;
    let hd = ((dn as f64 / t as f64) * bh as f64).round() as i32;
    c.rect(x, base - bh, w, bh - hd, th.acc);
    c.rect(x, base - hd, w, hd, th.fg);
}

fn detail_view(c: &mut Canvas, ui: &mut Ui, snap: &Snapshot, live: &Live, plans: &Plans, th: &Theme) {
    let Some(ni) = ui.sel.as_ref().and_then(|s| snap.nets.iter().position(|n| &n.id() == s)) else {
        ui.view = View::Main;
        return main_view(c, ui, snap, live, plans, th);
    };
    let net = &snap.nets[ni];
    let id = net.id();
    let p = plans.get(&id);
    let d = eff_days(net, snap, live);

    // ---- header
    let hv = ui.hov(4, 13, 42, 11);
    if hv {
        c.rect(4, 13, 42, 11, th.fg);
    }
    c.text(6, 15, "◄ BACK", if hv { th.bg } else { th.fg });
    ui.push(4, 13, 42, 11, Act::Back);
    c.text_r(W - 6, 15, &trunc(&net.name, 34), th.hi);
    let y = 28;
    let mut x = tag(c, 6, y, net.kind.tag(), th.dim);
    if net.metered {
        x = badge(c, x, y, "METERED", th.caution, th.bg);
    }
    // hide / unhide (click, or DEL)
    let label = if plans.is_hidden(&id) { "UNHIDE" } else { "HIDE" };
    let w = tw(label) + 4;
    if ui.hov(x, y - 2, w, 11) {
        badge(c, x, y, label, th.fg, th.bg);
    } else {
        tag(c, x, y, label, th.dim);
    }
    ui.push(x, y - 2, w, 11, Act::Hide);
    match &snap.current {
        Some(cur) if snap.is_current(net) => {
            let mut r = W - 6;
            if cur.kind == Kind::Wifi {
                signal_bars(c, W - 20, y, cur.bars, th.fg, th.grid);
                r = W - 25;
            }
            c.text_r(r, y, "CONNECTED", th.fg);
            if ui.blink {
                c.glyph(r - 6 - tw("CONNECTED"), y, '•', th.fg, 1);
            }
        }
        _ if net.connected => c.text_r(W - 6, y, "CONNECTED", th.dim),
        _ => c.text_r(W - 6, y, "SAVED NETWORK", th.dim),
    }

    // ---- totals table
    let cols = [122, 190, 262];
    let y = 40;
    c.text_r(cols[0], y, "↓ DOWN", th.dim);
    c.text_r(cols[1], y, "↑ UP", th.dim);
    c.text_r(cols[2], y, "Σ TOTAL", th.dim);
    let start = month_start(snap, &p);
    let month_label = if p.cycle_day == 1 { "THIS MONTH".to_string() } else { format!("SINCE {}", date_str(start)) };
    let rows = [
        ("TODAY".to_string(), net::sum_days(&d, 1)),
        ("7 DAYS".to_string(), net::sum_days(&d, 7)),
        (month_label, plan::sum_since(net, &d, &snap.labels, start)),
        ("30 DAYS".to_string(), net::sum_days(&d, DAYS)),
    ];
    for (k, (label, (dn, up))) in rows.iter().enumerate() {
        let yy = 50 + k as i32 * 10;
        c.text(8, yy, label, th.dim);
        c.text_r(cols[0], yy, &bytes(*dn), th.fg);
        c.text_r(cols[1], yy, &bytes(*up), th.acc);
        c.text_r(cols[2], yy, &bytes(dn + up), th.hi);
    }

    // ---- forecast: where this period is heading at the current pace
    let y = 101;
    c.text(6, y, "PACE", th.dim);
    if net.loaded {
        let (used, _) = plan::used(&p, net, &d, &snap.labels);
        let pace = plan::pace(&p, net, &d, &snap.labels, today_frac(snap));
        let (s, lvl) = pace_line(&p, used, pace);
        c.text(36, y, &s, level_color(th, lvl));
    } else {
        c.text(36, y, "…", th.dim);
    }

    // ---- data cap line (click to edit)
    let y = 91;
    let hv = ui.hov(4, y - 3, W - 8, 12);
    if hv {
        c.rect(4, y - 3, W - 8, 12, th.panel);
    }
    ui.push(4, y - 3, W - 8, 12, Act::Plan);
    match cap_state(net, &d, snap, plans) {
        Some((used, limit, lvl)) => {
            let col = level_color(th, lvl);
            let per = if p.period == Period::Day { "/DAY" } else { "/MONTH" };
            let mut x = c.text(6, y, "CAP", th.dim) + 6;
            x = c.text(x, y, &format!("{}{}", limit_str(limit), per), th.hi) + 8;
            let pct = format!("{}%", used * 100 / limit.max(1));
            let bw = W - 12 - tw(&pct) - x;
            c.rect(x, y + 1, bw, 5, th.grid);
            let f = ((used as f64 / limit as f64).min(1.0) * bw as f64).round() as i32;
            c.rect(x, y + 1, f.max(if used > 0 { 1 } else { 0 }), 5, col);
            c.text_r(W - 6, y, &pct, col);
        }
        None => {
            c.text(6, y, "NO DATA CAP", th.dim);
            c.text_r(W - 6, y, "L  SET A CAP", if hv { th.hi } else { th.dim });
        }
    }

    // ---- tabs
    c.hline(4, 109, W - 8, th.grid);
    let mut x = 5;
    for (t, label) in [(Tab::Days, "DAYS"), (Tab::Months, "MONTHS"), (Tab::Apps, "APPS")] {
        let w = tw(label) + 8;
        let active = ui.tab == t;
        let hv = ui.hov(x, 111, w, 11);
        if active {
            c.rect(x, 111, w, 11, th.fg);
        } else if hv {
            c.rect(x, 111, w, 11, th.panel);
        }
        c.text(x + 4, 113, label, if active { th.bg } else if hv { th.hi } else { th.dim });
        ui.push(x, 111, w, 11, Act::Tab(t));
        x += w + 3;
    }
    match ui.tab {
        Tab::Days => days_tab(c, ui, snap, &d, th),
        Tab::Months => months_tab(c, ui, snap, net, &d, th),
        Tab::Apps => apps_tab(c, ui, snap, plans, &id, th),
    }
}

fn days_tab(c: &mut Canvas, ui: &mut Ui, snap: &Snapshot, d: &Days, th: &Theme) {
    let max = d.iter().map(|x| x.0 + x.1).max().unwrap_or(0);
    if max > 0 {
        c.text_r(W - 6, 113, &format!("PEAK {}", short(max)), th.dim);
    }
    let (x0, y0, ch, pitch) = (17, TAB_Y, CHART_H, 8);
    let span = DAYS as i32 * pitch;
    for k in 0..4 {
        c.dots_h(x0 - 2, y0 + ch * k / 4, span + 1, 3, th.grid);
    }
    for i in 0..DAYS {
        let x = x0 + i as i32 * pitch;
        let sel = i == ui.day;
        if sel {
            c.rect(x - 1, y0, pitch, ch, th.panel);
        }
        stack_bar(c, x, y0 + ch, 6, ch, d[i].0, d[i].1, max, th);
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
    let y = 192;
    c.text(6, y, &day_name(snap, ui.day), th.hi);
    dut(c, y, d[ui.day].0, d[ui.day].1, th);
    let (a, b) = net::sum_days(d, DAYS);
    let active = d.iter().filter(|x| x.0 + x.1 > 0).count();
    let x = c.text(6, 204, "AVG/DAY", th.dim) + 6;
    c.text(x, 204, &bytes((a + b) / DAYS as u64), th.fg);
    c.text_r(W - 6, 204, &format!("USED ON {active}/30 DAYS"), th.dim);
    if max > 0 {
        if let Some(pi) = (0..DAYS).max_by_key(|&i| d[i].0 + d[i].1) {
            let x = c.text(6, 215, "BUSIEST", th.dim) + 6;
            c.text(x, 215, &format!("{} · {}", day_name(snap, pi), bytes(max)), th.fg);
        }
    }
}

fn months_tab(c: &mut Canvas, ui: &mut Ui, snap: &Snapshot, net: &Net, d: &Days, th: &Theme) {
    let (ty, tm, td) = key_parts(snap.today());
    let months: Vec<(u16, u8)> = (0..12)
        .rev()
        .map(|k| {
            let (mut y, mut m) = (ty as i32, tm as i32 - k);
            while m < 1 {
                m += 12;
                y -= 1;
            }
            (y as u16, m as u8)
        })
        .collect();
    let totals = plan::month_totals(net, d, &snap.labels, &months);
    let (hy, hm, hd) = key_parts(snap.history_start);
    let tracked = |ym: (u16, u8)| snap.history_start == 0 || ym >= (hy, hm);
    let max = totals.iter().map(|x| x.0 + x.1).max().unwrap_or(0);
    if max > 0 {
        c.text_r(W - 6, 113, &format!("PEAK {}", short(max)), th.dim);
    }
    let (x0, y0, ch, pitch, bw) = (17, TAB_Y, CHART_H, 20, 14);
    let span = 12 * pitch;
    for k in 0..4 {
        c.dots_h(x0 - 4, y0 + ch * k / 4, span, 3, th.grid);
    }
    for (i, &ym) in months.iter().enumerate() {
        let x = x0 + i as i32 * pitch;
        let sel = i == ui.month;
        if sel {
            c.rect(x - 3, y0, pitch, ch, th.panel);
        }
        if tracked(ym) {
            stack_bar(c, x, y0 + ch, bw, ch, totals[i].0, totals[i].1, max, th);
        } else {
            c.dots_h(x, y0 + ch - 1, bw, 2, th.grid);
        }
        if sel {
            c.rect(x, y0 + ch + 2, bw, 2, th.hi);
        }
        let col = if i == 11 { th.hi } else { th.dim };
        c.text_c(x + bw / 2, y0 + ch + 6, MON[ym.1 as usize - 1], col);
        ui.push(x - 3, y0, pitch, ch + 14, Act::Month(i));
    }
    c.hline(x0 - 4, y0 + ch, span, th.dim);

    let (y, m) = months[ui.month];
    let (dn, up) = totals[ui.month];
    c.text(6, 192, &format!("{} {}", MONTH[m as usize - 1], y), th.hi);
    if tracked((y, m)) {
        dut(c, 192, dn, up, th);
        let first = snap.history_start != 0 && (y, m) == (hy, hm);
        let (days, note) = if ui.month == 11 {
            (td as u64, "SO FAR")
        } else if first {
            ((days_in_month(y, m) - hd + 1) as u64, "PARTIAL")
        } else {
            (days_in_month(y, m) as u64, "")
        };
        let x = c.text(6, 204, "AVG/DAY", th.dim) + 6;
        c.text(x, 204, &bytes((dn + up) / days.max(1)), th.fg);
        c.text_r(W - 6, 204, note, th.dim);
    } else {
        c.text(6, 204, "NO HISTORY FOR THIS MONTH", th.dim);
    }
    if snap.history_start != 0 {
        c.text(6, 215, &format!("HISTORY FROM {} {}", date_str(snap.history_start), hy), th.dim);
    }
}

fn apps_tab(c: &mut Canvas, ui: &mut Ui, snap: &Snapshot, plans: &Plans, id: &str, th: &Theme) {
    // period selector: ◄ 30 DAYS ►
    let label = PERIODS[ui.period];
    let rx = W - 6 - 5;
    let lx = rx - 8 - tw(label) - 8;
    for (gx, ch, dir) in [(lx, '◄', -1i8), (rx, '►', 1)] {
        let hv = ui.hov(gx - 2, 111, 9, 11);
        c.glyph(gx, 113, ch, if hv { th.hi } else { th.dim }, 1);
        ui.push(gx - 2, 111, 9, 11, Act::Period(dir));
    }
    c.text(lx + 8, 113, label, th.hi);

    let back = apps_back(snap, plans, id, ui.period);
    let ready = snap.apps.as_ref().filter(|a| a.id == id && a.back == back);
    let Some(apps) = ready else {
        c.text_c(W / 2, TAB_Y + 30, "READING APP USAGE…", th.dim);
        return;
    };
    if apps.failed {
        c.text_c(W / 2, TAB_Y + 30, "APP USAGE NOT AVAILABLE", th.dim);
        return;
    }
    if apps.list.is_empty() {
        c.text_c(W / 2, TAB_Y + 30, "NO APP DATA FOR THIS PERIOD", th.dim);
        return;
    }
    let max = apps.list[0].1 + apps.list[0].2;
    let shown = if apps.list.len() > 7 { 6 } else { apps.list.len() };
    let (bx, bw) = (116, W - 6 - 36 - 116);
    for (i, (name, dn, up)) in apps.list.iter().take(shown).enumerate() {
        let y = TAB_Y + 2 + i as i32 * 11;
        let t = dn + up;
        c.text(6, y, &trunc(name, 18), th.fg);
        let full = ((t as f64 / max.max(1) as f64) * bw as f64).round().max(1.0) as i32;
        let dw = ((*dn as f64 / t.max(1) as f64) * full as f64).round() as i32;
        c.rect(bx, y + 1, bw, 5, th.panel);
        c.rect(bx, y + 1, dw, 5, th.fg);
        c.rect(bx + dw, y + 1, full - dw, 5, th.acc);
        c.text_r(W - 6, y, &short(t), th.hi);
    }
    if apps.list.len() > shown {
        let rest: u64 = apps.list[shown..].iter().map(|a| a.1 + a.2).sum();
        let y = TAB_Y + 2 + shown as i32 * 11;
        c.text(6, y, &format!("+{} MORE APPS", apps.list.len() - shown), th.dim);
        c.text_r(W - 6, y, &short(rest), th.dim);
    }
    let total: u64 = apps.list.iter().map(|a| a.1 + a.2).sum();
    c.text(6, 215, &format!("{} APPS · {} TOTAL", apps.list.len(), bytes(total)), th.dim);
}

fn footer(c: &mut Canvas, ui: &Ui, snap: &Snapshot, th: &Theme, hint: &str) {
    let y = c.h - 11;
    c.hline(4, y - 4, c.w - 8, th.grid);
    let notice = ui.notice.as_ref().filter(|(_, t)| t.elapsed().as_secs() < 5);
    if let Some((s, _)) = notice {
        c.text(6, y, &trunc(s, 36), th.hi);
    } else if let Some(e) = &snap.error {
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

fn mini_view(c: &mut Canvas, snap: &Snapshot, live: &Live, plans: &Plans, th: &Theme) {
    let y = 15;
    if snap.current.is_some() {
        let x = c.text(5, y, &format!("↓{}", rate(live.rate.0)), th.fg) + 6;
        c.text(x, y, &format!("↑{}", rate(live.rate.1)), th.acc);
        if let Some(n) = current_net(snap) {
            let d = eff_days(n, snap, live);
            let s = bytes(d[DAYS - 1].0 + d[DAYS - 1].1);
            c.text_r(W - 5, y, &s, th.hi);
            let mut r = W - 10 - tw(&s);
            c.text_r(r, y, "TODAY", th.dim);
            r -= tw("TODAY") + 6;
            if let Some((used, limit, lvl)) = cap_state(n, &d, snap, plans) {
                c.text_r(r, y, &format!("CAP {}%", used * 100 / limit.max(1)), level_color(th, lvl));
            }
        }
    } else {
        c.text(5, y, "NOT CONNECTED", th.warn);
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

fn modal(c: &mut Canvas, ui: &mut Ui, x: i32, y: i32, w: i32, h: i32, title: &str, th: &Theme) {
    ui.hits.retain(|h| matches!(h.act, Act::Close | Act::Minimize | Act::Pin | Act::Mini | Act::Help));
    c.rect(1, TITLE_H, c.w - 2, c.h - TITLE_H - 1, th.bg);
    c.frame(x, y, w, h, th.fg);
    c.frame(x + 2, y + 2, w - 4, h - 4, th.dim);
    c.rect(x + 10, y, tw(title) + 6, 3, th.bg);
    c.text(x + 13, y - 3, title, th.hi);
}

fn button(c: &mut Canvas, ui: &mut Ui, x: i32, y: i32, label: &str, act: Act, th: &Theme) -> i32 {
    let w = tw(label) + 10;
    let hv = ui.hov(x, y, w, 13);
    if hv {
        c.rect(x, y, w, 13, th.fg);
    } else {
        c.frame(x, y, w, 13, th.dim);
    }
    c.text(x + 5, y + 3, label, if hv { th.bg } else { th.fg });
    ui.push(x, y, w, 13, act);
    x + w + 6
}

fn editor(c: &mut Canvas, ui: &mut Ui, snap: &Snapshot, th: &Theme) {
    let (x, y, w, h) = (16, 34, W - 32, 172);
    modal(c, ui, x, y, w, h, "DATA CAP", th);
    let Some(ed) = ui.editor.as_ref() else { return };
    let (name, field, plan) = (ed.name.clone(), ed.field, ed.plan());
    c.text(x + 10, y + 11, &trunc(&name, 36), th.hi);
    let values = [
        limit_str(plan.limit),
        if plan.period == Period::Day { "PER DAY".into() } else { "PER MONTH".into() },
        ordinal(plan.cycle_day),
    ];
    let labels = ["LIMIT", "RESETS", "MONTH STARTS"];
    for i in 0..3u8 {
        let ry = y + 30 + i as i32 * 15;
        let sel = field == i;
        let hv = ui.hov(x + 4, ry - 3, w - 8, 13);
        if sel || hv {
            c.rect(x + 4, ry - 3, w - 8, 13, th.panel);
        }
        if sel {
            c.glyph(x + 8, ry, '►', th.fg, 1);
        }
        c.text(x + 16, ry, labels[i as usize], if sel { th.hi } else { th.dim });
        ui.push(x + 4, ry - 3, w - 8, 13, Act::EdSel(i));
        let (lx, rx) = (x + 108, x + w - 16);
        for (gx, g, dir) in [(lx, '◄', -1i8), (rx, '►', 1)] {
            let ahv = ui.hov(gx - 3, ry - 3, 11, 13);
            c.glyph(gx, ry, g, if ahv { th.hi } else { th.fg }, 1);
            ui.push(gx - 3, ry - 3, 11, 13, Act::EdAdj(i, dir));
        }
        c.text_c((lx + rx + 5) / 2, ry, &values[i as usize], if sel { th.hi } else { th.fg });
    }
    let today = snap.today();
    let note = if plan.limit == 0 {
        "NO CAP: ONLY SETS THE MONTH START".to_string()
    } else {
        "ALERTS AT 80% AND 100%".to_string()
    };
    c.text_c(W / 2, y + 82, &note, th.dim);
    let reset = match plan.period {
        Period::Day if plan.limit > 0 => "CAP RESETS EVERY MIDNIGHT".to_string(),
        _ => format!("NEXT MONTH STARTS {}", date_str(plan::next_reset(today, plan.cycle_day))),
    };
    c.text_c(W / 2, y + 94, &reset, th.dim);
    let total = tw("SAVE") + tw("REMOVE") + tw("CANCEL") + 30 + 12;
    let mut bx = W / 2 - total / 2;
    bx = button(c, ui, bx, y + 114, "SAVE", Act::EdSave, th);
    bx = button(c, ui, bx, y + 114, "REMOVE", Act::EdRemove, th);
    button(c, ui, bx, y + 114, "CANCEL", Act::EdCancel, th);
    c.text_c(W / 2, y + 140, "↑↓ PICK · ←→ CHANGE · ENTER SAVE", th.dim);
    c.text_c(W / 2, y + 152, "ESC CANCEL · DEL REMOVE", th.dim);
}

fn help(c: &mut Canvas, ui: &mut Ui, plans: &Plans, th: &Theme) {
    let (x, y, w, h) = (10, 20, W - 20, 212);
    modal(c, ui, x, y, w, h, "KEYS", th);
    let hotkey = if ui.hotkey_ok { "show / hide from anywhere" } else { "in use by another app" };
    let hidden = plans.hidden_count();
    let lines: [(&str, String, Option<char>); 17] = [
        ("↑ ↓ ENTER", "select · open details".into(), None),
        ("TAB ← →", "views · day, month, period".into(), None),
        ("L", "data cap & month start".into(), Some('l')),
        ("DEL", "hide / unhide network".into(), Some(KEY_HIDE)),
        ("V", format!("hidden networks: {} ({hidden})", if ui.show_hidden { "SHOWN" } else { "OFF" }), Some('v')),
        ("E", "export usage to CSV".into(), Some('e')),
        ("C", "mini mode".into(), Some('c')),
        ("P", format!("pin on top: {}", if ui.pinned { "ON" } else { "OFF" }), Some('p')),
        ("O", format!("opacity: {}%", ui.alpha()), Some('o')),
        ("T", format!("theme: {}", th.name), Some('t')),
        ("S", format!("scanlines: {}", if ui.scan { "ON" } else { "OFF" }), Some('s')),
        ("Z + -", format!("pixel size: x{}", ui.zoom), Some('z')),
        ("M", format!("months start on the {}", ordinal(plans.default_day)), Some('m')),
        ("X", format!("close button: {}", if ui.close_to_tray { "TO TRAY" } else { "QUIT" }), Some('x')),
        ("R", "resync all networks".into(), Some('r')),
        ("CTRL+ALT+N", hotkey.into(), None),
        ("Q", "quit".into(), Some('q')),
    ];
    for (i, (k, desc, act)) in lines.iter().enumerate() {
        let ly = y + 9 + i as i32 * 11;
        let (lx, lw) = (x + 5, w - 10);
        let hv = act.is_some() && ui.hov(lx, ly - 2, lw, 11);
        if hv {
            c.rect(lx, ly - 2, lw, 11, th.panel);
        }
        c.text(x + 10, ly, k, th.fg);
        c.text(x + 76, ly, desc, if act.is_some() { th.hi } else { th.dim });
        if let Some(ch) = act {
            ui.push(lx, ly - 2, lw, 11, Act::Key(*ch));
        }
    }
    c.text_c(W / 2, y + h - 13, "click a line or press a key", th.dim);
}
