//! Data layer.
//!
//! * History comes from Windows' own per-network usage records (the same data
//!   shown in Settings > Network & internet > Data usage). Windows keeps about
//!   60 days; each read asks for all of them, the newest 30 feed the day view
//!   and older days go into NETMON's own archive, which grows into the monthly
//!   history. Reads are slow-ish (~0.5 s, done by a system service), so they
//!   run on a background thread, only for the connected network on a slow
//!   cadence, and everything is cached on disk.
//! * Live speed comes from the adapter's byte counters (GetIfEntry2), which
//!   are practically free to read once a second.

use std::collections::{HashMap, VecDeque};
use std::ffi::c_void;
use std::fs;
use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use windows::core::{GUID, PCWSTR};
use windows::Foundation::DateTime;
use windows::Networking::Connectivity::{
    ConnectionProfile, DataUsageGranularity, NetworkConnectivityLevel, NetworkCostType, NetworkInformation,
    NetworkStatusChangedEventHandler, NetworkUsageStates, TriStates,
};
use windows::Win32::Foundation::{FILETIME, HWND, LPARAM, SYSTEMTIME, WPARAM};
use windows::Win32::NetworkManagement::IpHelper::{ConvertInterfaceGuidToLuid, GetIfEntry2, MIB_IF_ROW2};
use windows::Win32::NetworkManagement::Ndis::NET_LUID_LH;
use windows::Win32::Storage::FileSystem::{
    GetFileVersionInfoSizeW, GetFileVersionInfoW, GetLogicalDrives, QueryDosDeviceW, VerQueryValueW,
};
use windows::Win32::System::Com::{CoInitializeEx, COINIT_MULTITHREADED};
use windows::Win32::System::SystemInformation::{GetLocalTime, GetSystemTimeAsFileTime};
use windows::Win32::System::Threading::{GetCurrentThread, SetThreadPriority, THREAD_MODE_BACKGROUND_BEGIN};
use windows::Win32::System::Time::{
    FileTimeToSystemTime, SystemTimeToFileTime, SystemTimeToTzSpecificLocalTime, TzSpecificLocalTimeToSystemTime,
};
use windows::Win32::UI::WindowsAndMessaging::{PostMessageW, WM_APP};

/// Days shown in the day view (today is the last).
pub const DAYS: usize = 30;
/// Days Windows keeps and returns per read.
const QUERY_DAYS: usize = 60;
/// One day in FILETIME ticks (100 ns).
pub const DAY: i64 = 864_000_000_000;
pub const WM_SNAPSHOT: u32 = WM_APP + 1;
/// Live samples kept (one per second).
pub const HIST: usize = 180;

/// How often the worker wakes while the window is visible (signal, metered).
const LIGHT_EVERY: Duration = Duration::from_secs(15);
/// How often the connected network's history is re-read from Windows. In
/// between, today's figure is kept exact by adding the adapter's byte
/// counters, so this only corrects drift.
const USAGE_EVERY: Duration = Duration::from_secs(600);
/// Per-app results are reused for this long.
const APPS_TTL: Duration = Duration::from_secs(300);

/// (bytes down, bytes up) per day, oldest first; the last entry is today.
pub type Days = [(u64, u64); DAYS];
/// A local calendar date as yyyymmdd.
pub type DateKey = u32;

pub fn date_key(y: u16, m: u16, d: u16) -> DateKey {
    y as u32 * 10_000 + m as u32 * 100 + d as u32
}

pub fn key_parts(k: DateKey) -> (u16, u8, u8) {
    ((k / 10_000) as u16, ((k / 100) % 100) as u8, (k % 100) as u8)
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default, Hash)]
pub enum Kind {
    #[default]
    Wifi,
    Lan,
    Usb,
    Mobile,
    Bt,
}

impl Kind {
    pub fn tag(self) -> &'static str {
        ["WIFI", "LAN", "USB", "MOBILE", "BT"][self as usize]
    }
    fn from_code(c: u8) -> Kind {
        match c {
            1 => Kind::Lan,
            2 => Kind::Usb,
            3 => Kind::Mobile,
            4 => Kind::Bt,
            _ => Kind::Wifi,
        }
    }
}

pub fn net_id(name: &str, kind: Kind) -> String {
    format!("{}:{}", kind as u8, name)
}

#[derive(Clone)]
pub struct Net {
    pub name: String,
    pub kind: Kind,
    pub connected: bool,
    pub metered: bool,
    pub loaded: bool,
    pub days: Days,
    /// Days older than the day view, oldest first (zero days are not kept).
    pub archive: Vec<(DateKey, u64, u64)>,
}

impl Net {
    pub fn new(name: &str, kind: Kind) -> Self {
        Net {
            name: name.to_string(),
            kind,
            connected: false,
            metered: false,
            loaded: false,
            days: [(0, 0); DAYS],
            archive: Vec::new(),
        }
    }
    pub fn id(&self) -> String {
        net_id(&self.name, self.kind)
    }
}

fn archive_put(a: &mut Vec<(DateKey, u64, u64)>, k: DateKey, d: u64, u: u64) {
    match a.binary_search_by_key(&k, |e| e.0) {
        Ok(i) if d + u == 0 => {
            a.remove(i);
        }
        Ok(i) => a[i] = (k, d, u),
        Err(i) if d + u > 0 => a.insert(i, (k, d, u)),
        Err(_) => {}
    }
}

pub fn sum_days(d: &Days, n: usize) -> (u64, u64) {
    d[DAYS - n..].iter().fold((0, 0), |a, x| (a.0 + x.0, a.1 + x.1))
}

#[derive(Clone, Default)]
pub struct Current {
    pub ssid: String,
    pub profile: String,
    pub kind: Kind,
    pub luid: u64,
    pub bars: u8,
    pub metered: bool,
}

impl Current {
    pub fn id(&self) -> String {
        net_id(&self.profile, self.kind)
    }
}

#[derive(Clone, Copy, Default)]
pub struct DayLabel {
    pub year: u16,
    pub month: u8,
    pub day: u8,
    pub dow: u8,
}

impl DayLabel {
    pub fn key(&self) -> DateKey {
        date_key(self.year, self.month as u16, self.day as u16)
    }
}

/// Per-app usage of one network over the last `back + 1` days.
#[derive(Clone, Default)]
pub struct Apps {
    pub id: String,
    pub back: u32,
    pub list: Vec<(String, u64, u64)>,
    pub failed: bool,
}

#[derive(Clone, Default)]
pub struct Snapshot {
    pub nets: Vec<Net>,
    pub current: Option<Current>,
    /// FILETIME of local midnight that starts "today".
    pub day0: i64,
    pub labels: [DayLabel; DAYS],
    /// Oldest date we hold data for.
    pub history_start: DateKey,
    pub busy: bool,
    pub done: usize,
    pub total: usize,
    /// Bumped whenever the connected network's history was re-read.
    pub usage_seq: u64,
    pub apps: Option<Apps>,
    pub error: Option<String>,
}

impl Snapshot {
    pub fn today(&self) -> DateKey {
        self.labels[DAYS - 1].key()
    }
    pub fn is_current(&self, n: &Net) -> bool {
        self.current.as_ref().is_some_and(|c| c.profile == n.name && c.kind == n.kind)
    }
}

// ---------------------------------------------------------------- time ----

fn ft_i64(ft: FILETIME) -> i64 {
    (((ft.dwHighDateTime as u64) << 32) | ft.dwLowDateTime as u64) as i64
}

fn i64_ft(t: i64) -> FILETIME {
    FILETIME { dwLowDateTime: t as u32, dwHighDateTime: ((t as u64) >> 32) as u32 }
}

pub fn now_ticks() -> i64 {
    unsafe { ft_i64(GetSystemTimeAsFileTime()) }
}

/// UTC FILETIME of the most recent local midnight.
pub fn local_midnight() -> i64 {
    unsafe {
        let mut st = GetLocalTime();
        st.wHour = 0;
        st.wMinute = 0;
        st.wSecond = 0;
        st.wMilliseconds = 0;
        let mut utc = SYSTEMTIME::default();
        let mut ft = FILETIME::default();
        if TzSpecificLocalTimeToSystemTime(None, &st, &mut utc).is_ok() && SystemTimeToFileTime(&utc, &mut ft).is_ok() {
            ft_i64(ft)
        } else {
            let now = now_ticks();
            now - now.rem_euclid(DAY)
        }
    }
}

pub fn local_time(t: i64) -> SYSTEMTIME {
    unsafe {
        let ft = i64_ft(t);
        let mut utc = SYSTEMTIME::default();
        let mut loc = SYSTEMTIME::default();
        let _ = FileTimeToSystemTime(&ft, &mut utc);
        let _ = SystemTimeToTzSpecificLocalTime(None, &utc, &mut loc);
        loc
    }
}

/// Date `back` days before the day starting at `day0`.
fn key_at(day0: i64, back: i64) -> DateKey {
    let lt = local_time(day0 - back * DAY + DAY / 2);
    date_key(lt.wYear, lt.wMonth, lt.wDay)
}

pub fn clock() -> (u16, u16) {
    let t = unsafe { GetLocalTime() };
    (t.wHour, t.wMinute)
}

/// Slide a day window forward by `k` days; days that fall out go to the archive.
fn shift(n: &mut Net, k: i64, old_day0: i64) {
    if k <= 0 {
        return;
    }
    let k = (k as usize).min(DAYS);
    for i in 0..k {
        let (d, u) = n.days[i];
        archive_put(&mut n.archive, key_at(old_day0, (DAYS - 1 - i) as i64), d, u);
    }
    let mut out = [(0, 0); DAYS];
    out[..DAYS - k].copy_from_slice(&n.days[k..]);
    n.days = out;
}

// ---------------------------------------------------------------- live ----

pub fn read_counters(luid: u64) -> Option<(u64, u64)> {
    unsafe {
        let mut row: MIB_IF_ROW2 = std::mem::zeroed();
        row.InterfaceLuid.Value = luid;
        if GetIfEntry2(&mut row).0 != 0 {
            return None;
        }
        Some((row.InOctets, row.OutOctets))
    }
}

fn guid_to_luid(g: &GUID) -> Option<u64> {
    unsafe {
        let mut l: NET_LUID_LH = std::mem::zeroed();
        if ConvertInterfaceGuidToLuid(g, &mut l).0 == 0 {
            Some(l.Value)
        } else {
            None
        }
    }
}

fn adapter_luid(p: &ConnectionProfile) -> Option<u64> {
    p.NetworkAdapter().and_then(|a| a.NetworkAdapterId()).ok().and_then(|g| guid_to_luid(&g))
}

fn adapter_desc(luid: u64) -> Option<String> {
    unsafe {
        let mut row: MIB_IF_ROW2 = std::mem::zeroed();
        row.InterfaceLuid.Value = luid;
        if GetIfEntry2(&mut row).0 != 0 {
            return None;
        }
        let n = row.Description.iter().position(|&c| c == 0).unwrap_or(row.Description.len());
        Some(String::from_utf16_lossy(&row.Description[..n]))
    }
}

/// Per-second view of the active adapter, owned by the UI thread.
#[derive(Default)]
pub struct Live {
    pub luid: u64,
    prev: Option<(u64, u64, Instant)>,
    pub rate: (f64, f64),
    pub hist: VecDeque<(f32, f32)>,
    /// Bytes since the app started watching the current network.
    pub session: (u64, u64),
    /// Bytes since the connected network's history was last read.
    pub since_snap: (u64, u64),
}

impl Live {
    pub fn set_luid(&mut self, luid: u64) {
        if luid != self.luid {
            self.luid = luid;
            self.prev = None;
        }
    }

    pub fn reset_session(&mut self) {
        self.session = (0, 0);
        self.since_snap = (0, 0);
    }

    fn sample(&mut self, graph: bool) {
        let now = Instant::now();
        let read = if self.luid != 0 { read_counters(self.luid) } else { None };
        let Some((rx, tx)) = read else {
            self.prev = None;
            if graph {
                self.rate = (0.0, 0.0);
                self.push(0.0, 0.0);
            }
            return;
        };
        if let Some((prx, ptx, pt)) = self.prev {
            // Counters restart when the adapter reconnects.
            let drx = if rx >= prx { rx - prx } else { rx };
            let dtx = if tx >= ptx { tx - ptx } else { tx };
            self.session.0 += drx;
            self.session.1 += dtx;
            self.since_snap.0 += drx;
            self.since_snap.1 += dtx;
            if graph {
                let dt = now.duration_since(pt).as_secs_f64().max(0.05);
                self.rate = (drx as f64 / dt, dtx as f64 / dt);
                self.push(self.rate.0, self.rate.1);
            }
        }
        self.prev = Some((rx, tx, now));
    }

    pub fn tick(&mut self) {
        self.sample(true);
    }

    /// Account bytes without touching the graph (used while hidden).
    pub fn poll(&mut self) {
        self.sample(false);
    }

    /// Called when fresh history arrived: account bytes so far, then restart
    /// the "since snapshot" counter so today's total is never double counted.
    pub fn on_snapshot(&mut self) {
        self.sample(false);
        self.since_snap = (0, 0);
    }

    fn push(&mut self, d: f64, u: f64) {
        if self.hist.len() == HIST {
            self.hist.pop_front();
        }
        self.hist.push_back((d as f32, u as f32));
    }
}

// --------------------------------------------------------------- cache ----

pub fn data_dir() -> Option<PathBuf> {
    let d = PathBuf::from(std::env::var_os("LOCALAPPDATA")?).join("netmon");
    fs::create_dir_all(&d).ok()?;
    Some(d)
}

pub fn save_cache(st: &Snapshot) {
    let Some(dir) = data_dir() else { return };
    let mut b = Vec::with_capacity(32 + st.nets.len() * (DAYS * 16 + 64));
    b.extend_from_slice(b"NMC2");
    b.extend_from_slice(&st.day0.to_le_bytes());
    b.extend_from_slice(&st.history_start.to_le_bytes());
    let nets: Vec<&Net> = st.nets.iter().filter(|n| n.loaded).collect();
    b.extend_from_slice(&(nets.len() as u32).to_le_bytes());
    for n in nets {
        b.push(n.kind as u8);
        let name = n.name.as_bytes();
        let len = name.len().min(u16::MAX as usize);
        b.extend_from_slice(&(len as u16).to_le_bytes());
        b.extend_from_slice(&name[..len]);
        for (d, u) in n.days {
            b.extend_from_slice(&d.to_le_bytes());
            b.extend_from_slice(&u.to_le_bytes());
        }
        b.extend_from_slice(&(n.archive.len() as u32).to_le_bytes());
        for (k, d, u) in &n.archive {
            b.extend_from_slice(&k.to_le_bytes());
            b.extend_from_slice(&d.to_le_bytes());
            b.extend_from_slice(&u.to_le_bytes());
        }
    }
    let tmp = dir.join("usage.tmp");
    if fs::write(&tmp, &b).is_ok() {
        let _ = fs::rename(&tmp, dir.join("usage.bin"));
    }
}

struct Reader<'a> {
    b: &'a [u8],
    i: usize,
}

impl<'a> Reader<'a> {
    fn take(&mut self, n: usize) -> Option<&'a [u8]> {
        let s = self.b.get(self.i..self.i + n)?;
        self.i += n;
        Some(s)
    }
    fn u64(&mut self) -> Option<u64> {
        Some(u64::from_le_bytes(self.take(8)?.try_into().ok()?))
    }
    fn u32(&mut self) -> Option<u32> {
        Some(u32::from_le_bytes(self.take(4)?.try_into().ok()?))
    }
    fn u16(&mut self) -> Option<u16> {
        Some(u16::from_le_bytes(self.take(2)?.try_into().ok()?))
    }
}

/// Reads the v2 cache, or v0.1's format (WiFi only, no archive).
fn load_cache() -> Option<(i64, DateKey, Vec<Net>)> {
    let b = fs::read(data_dir()?.join("usage.bin")).ok()?;
    let mut r = Reader { b: &b, i: 0 };
    let v2 = match r.take(4)? {
        b"NMC2" => true,
        b"NMC1" => false,
        _ => return None,
    };
    let day0 = r.u64()? as i64;
    let start = if v2 { r.u32()? } else { 0 };
    let n = r.u32()? as usize;
    let mut nets = Vec::with_capacity(n.min(512));
    for _ in 0..n {
        let kind = if v2 { Kind::from_code(r.take(1)?[0]) } else { Kind::Wifi };
        let len = r.u16()? as usize;
        let name = String::from_utf8_lossy(r.take(len)?).into_owned();
        let mut net = Net::new(&name, kind);
        net.loaded = true;
        for d in net.days.iter_mut() {
            *d = (r.u64()?, r.u64()?);
        }
        if v2 {
            let a = r.u32()? as usize;
            net.archive.reserve(a.min(4096));
            for _ in 0..a {
                net.archive.push((r.u32()?, r.u64()?, r.u64()?));
            }
        }
        nets.push(net);
    }
    Some((day0, start, nets))
}

// ----------------------------------------------------------- app names ----

/// Map of NT device prefixes ("\device\harddiskvolume3") to drive letters.
fn dos_map() -> Vec<(String, String)> {
    let mut v = Vec::new();
    let mask = unsafe { GetLogicalDrives() };
    for i in 0..26u8 {
        if mask & (1 << i) == 0 {
            continue;
        }
        let drive = format!("{}:", (b'A' + i) as char);
        let w: Vec<u16> = drive.encode_utf16().chain([0]).collect();
        let mut buf = [0u16; 512];
        let n = unsafe { QueryDosDeviceW(PCWSTR(w.as_ptr()), Some(&mut buf)) };
        if n > 0 {
            let end = buf.iter().position(|&c| c == 0).unwrap_or(0);
            v.push((String::from_utf16_lossy(&buf[..end]).to_lowercase(), drive));
        }
    }
    v
}

/// The "File description" of an exe, e.g. "Microsoft Edge".
fn file_description(path: &str) -> Option<String> {
    let w: Vec<u16> = path.encode_utf16().chain([0]).collect();
    unsafe {
        let size = GetFileVersionInfoSizeW(PCWSTR(w.as_ptr()), None);
        if size == 0 {
            return None;
        }
        let mut buf = vec![0u8; size as usize];
        GetFileVersionInfoW(PCWSTR(w.as_ptr()), None, size, buf.as_mut_ptr() as *mut c_void).ok()?;
        let mut p: *mut c_void = std::ptr::null_mut();
        let mut len = 0u32;
        let mut langs = vec![(0x0409u16, 0x04b0u16), (0x0409, 0x04e4)];
        let tq: Vec<u16> = "\\VarFileInfo\\Translation".encode_utf16().chain([0]).collect();
        if VerQueryValueW(buf.as_ptr() as *const c_void, PCWSTR(tq.as_ptr()), &mut p, &mut len).as_bool() && len >= 4 {
            let t = p as *const u16;
            langs.insert(0, (*t, *t.add(1)));
        }
        for (l, cp) in langs {
            let q: Vec<u16> =
                format!("\\StringFileInfo\\{l:04x}{cp:04x}\\FileDescription").encode_utf16().chain([0]).collect();
            if VerQueryValueW(buf.as_ptr() as *const c_void, PCWSTR(q.as_ptr()), &mut p, &mut len).as_bool() && len > 1 {
                let s = std::slice::from_raw_parts(p as *const u16, len as usize);
                let end = s.iter().position(|&c| c == 0).unwrap_or(s.len());
                let d = String::from_utf16_lossy(&s[..end]).trim().to_string();
                if !d.is_empty() {
                    return Some(d);
                }
            }
        }
        None
    }
}

/// "SpotifyMusic" -> "Spotify Music"
fn spaced(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 4);
    let mut prev_lower = false;
    for ch in s.chars() {
        if ch.is_uppercase() && prev_lower {
            out.push(' ');
        }
        prev_lower = ch.is_lowercase();
        out.push(ch);
    }
    out
}

// -------------------------------------------------------------- worker ----

pub enum Cmd {
    /// Re-read every saved network (startup, manual resync).
    Full,
    /// Re-read the connected network now.
    Usage,
    /// Windows reported a network change.
    Changed,
    /// Window visible (and display on) or not.
    Active(bool),
    /// Per-app usage for a network id over the last n+1 days.
    Apps(String, u32),
    Quit,
}

struct Prof {
    name: String,
    kind: Kind,
    p: ConnectionProfile,
    connected: bool,
    /// Only read for connected networks, or for all during a full refresh.
    metered: Option<bool>,
}

const VIRTUAL: [&str; 13] = [
    "virtual", "hyper-v", "vmware", "virtualbox", "tap-", "wintun", "wireguard", "loopback", "npcap", "zerotier",
    "tailscale", "miniport", "vpn",
];

/// What kind of link a profile is; None for virtual adapters and VPNs.
fn kind_of(p: &ConnectionProfile, name: &str, known: &HashMap<String, Kind>) -> Option<Kind> {
    if p.IsWlanConnectionProfile().unwrap_or(false) {
        return Some(Kind::Wifi);
    }
    if p.IsWwanConnectionProfile().unwrap_or(false) {
        return Some(Kind::Mobile);
    }
    match p.NetworkAdapter().and_then(|a| a.IanaInterfaceType()).ok() {
        Some(6) | None => {}
        Some(71) => return Some(Kind::Wifi),
        Some(243 | 244) => return Some(Kind::Mobile),
        Some(_) => return None,
    }
    match adapter_luid(p).and_then(adapter_desc) {
        Some(desc) => {
            let l = desc.to_lowercase();
            if VIRTUAL.iter().any(|v| l.contains(v)) {
                None
            } else if l.contains("ndis") || l.contains("usb") || l.contains("apple mobile device") {
                Some(Kind::Usb)
            } else if l.contains("bluetooth") {
                Some(Kind::Bt)
            } else {
                Some(Kind::Lan)
            }
        }
        // Adapter unplugged: keep what we knew it to be.
        None => Some(known.get(name).copied().filter(|k| *k != Kind::Wifi).unwrap_or(Kind::Lan)),
    }
}

fn is_metered(p: &ConnectionProfile) -> bool {
    p.GetConnectionCost()
        .and_then(|c| c.NetworkCostType())
        .map(|t| t == NetworkCostType::Fixed || t == NetworkCostType::Variable)
        .unwrap_or(false)
}

fn signal(p: &ConnectionProfile) -> u8 {
    p.GetSignalBars().and_then(|r| r.Value()).unwrap_or(0)
}

pub struct Worker {
    hwnd: isize,
    inbox: Arc<Mutex<Option<Snapshot>>>,
    pub st: Snapshot,
    cur: Option<ConnectionProfile>,
    last_usage: Instant,
    /// Days asked for per read: 60 only when older days may be missing
    /// from the archive (first run, or NETMON was off for a while).
    span: usize,
    dos: Option<Vec<(String, String)>>,
    names: HashMap<String, String>,
    apps_cache: HashMap<(String, u32), (Instant, Apps)>,
    pub log: Vec<String>,
}

impl Worker {
    pub fn new(hwnd: isize, inbox: Arc<Mutex<Option<Snapshot>>>) -> Self {
        let mut w = Worker {
            hwnd,
            inbox,
            st: Snapshot::default(),
            cur: None,
            last_usage: Instant::now(),
            span: QUERY_DAYS,
            dos: None,
            names: HashMap::new(),
            apps_cache: HashMap::new(),
            log: Vec::new(),
        };
        w.roll_days();
        if let Some((d0, start, mut nets)) = load_cache() {
            let k = ((w.st.day0 - d0) as f64 / DAY as f64).round() as i64;
            for n in &mut nets {
                shift(n, k, d0);
            }
            w.st.nets = nets;
            w.st.history_start = start;
            if start != 0 {
                // Days that left the 30-day window while we were off still
                // need reading; everything older is already archived.
                w.span = (DAYS as i64 + k.max(0) + 1).clamp(DAYS as i64, QUERY_DAYS as i64) as usize;
            }
        }
        w
    }

    fn publish(&mut self) {
        if self.hwnd == 0 {
            return;
        }
        if let Ok(mut slot) = self.inbox.lock() {
            *slot = Some(self.st.clone());
        }
        unsafe {
            let _ = PostMessageW(Some(HWND(self.hwnd as *mut _)), WM_SNAPSHOT, WPARAM(0), LPARAM(0));
        }
    }

    fn day_changed(&self) -> bool {
        local_midnight() != self.st.day0
    }

    /// Move to a new day: slide every day window (past days never change, so
    /// no re-query is needed for networks that are not connected).
    fn roll_days(&mut self) -> bool {
        let m = local_midnight();
        if m == self.st.day0 {
            return false;
        }
        if self.st.day0 != 0 {
            let old = self.st.day0;
            let k = ((m - old) as f64 / DAY as f64).round() as i64;
            for n in &mut self.st.nets {
                shift(n, k, old);
            }
            self.apps_cache.clear();
        }
        self.st.day0 = m;
        for i in 0..DAYS {
            let lt = local_time(m - (DAYS - 1 - i) as i64 * DAY + DAY / 2);
            self.st.labels[i] =
                DayLabel { year: lt.wYear, month: lt.wMonth as u8, day: lt.wDay as u8, dow: lt.wDayOfWeek as u8 };
        }
        true
    }

    fn known_kinds(&self) -> HashMap<String, Kind> {
        self.st.nets.iter().map(|n| (n.name.clone(), n.kind)).collect()
    }

    fn profiles(&self, all_costs: bool) -> windows::core::Result<Vec<Prof>> {
        let known = self.known_kinds();
        let mut out = Vec::new();
        for p in NetworkInformation::GetConnectionProfiles()? {
            let name = p.ProfileName().map(|h| h.to_string_lossy()).unwrap_or_default();
            if name.is_empty() {
                continue;
            }
            let Some(kind) = kind_of(&p, &name, &known) else { continue };
            let connected =
                p.GetNetworkConnectivityLevel().map(|l| l != NetworkConnectivityLevel::None).unwrap_or(false);
            let metered = (all_costs || connected).then(|| is_metered(&p));
            out.push(Prof { name, kind, p, connected, metered });
        }
        out.sort_by_key(|x| !x.connected); // connected networks first
        Ok(out)
    }

    /// Up to `span` days, oldest first, today last.
    fn query(&self, p: &ConnectionProfile) -> windows::core::Result<Vec<(u64, u64)>> {
        let end = DateTime { universal_time: now_ticks() };
        let states = NetworkUsageStates { Roaming: TriStates::DoNotCare, Shared: TriStates::DoNotCare };
        let mut last = None;
        for span in [self.span, DAYS] {
            let start = DateTime { universal_time: self.st.day0 - (span as i64 - 1) * DAY };
            match p.GetNetworkUsageAsync(start, end, DataUsageGranularity::PerDay, states).and_then(|op| op.join()) {
                Ok(v) => {
                    let mut out = vec![(0u64, 0u64); span];
                    let n = v.Size()? as usize;
                    let (off, skip) = (span.saturating_sub(n), n.saturating_sub(span));
                    for (i, u) in v.into_iter().skip(skip).enumerate() {
                        out[off + i] = (u.BytesReceived()?, u.BytesSent()?);
                    }
                    return Ok(out);
                }
                Err(e) => last = Some(e),
            }
        }
        Err(last.unwrap_or_else(windows::core::Error::empty))
    }

    fn set_current(&mut self, list: &[Prof]) {
        self.cur = None;
        self.st.current = None;
        let inet = NetworkInformation::GetInternetConnectionProfile()
            .ok()
            .and_then(|p| p.ProfileName().ok())
            .map(|h| h.to_string_lossy());
        let pick = list
            .iter()
            .filter(|x| x.connected)
            .find(|x| Some(&x.name) == inet.as_ref())
            .or_else(|| list.iter().find(|x| x.connected));
        if let Some(x) = pick {
            let wifi = x.kind == Kind::Wifi;
            let ssid = if wifi {
                x.p.WlanConnectionProfileDetails()
                    .and_then(|d| d.GetConnectedSsid())
                    .map(|s| s.to_string_lossy())
                    .ok()
                    .filter(|s| !s.is_empty())
                    .unwrap_or_else(|| x.name.clone())
            } else {
                x.name.clone()
            };
            self.st.current = Some(Current {
                ssid,
                profile: x.name.clone(),
                kind: x.kind,
                luid: adapter_luid(&x.p).unwrap_or(0),
                bars: if wifi { signal(&x.p) } else { 0 },
                metered: x.metered.unwrap_or(false),
            });
            self.cur = Some(x.p.clone());
        }
        for n in &mut self.st.nets {
            let (mut c, mut m) = (false, None::<bool>);
            for x in list.iter().filter(|x| x.name == n.name && x.kind == n.kind) {
                c |= x.connected;
                if let Some(v) = x.metered {
                    m = Some(m.unwrap_or(false) | v);
                }
            }
            n.connected = c;
            if let Some(v) = m {
                n.metered = v;
            }
        }
    }

    /// Re-read every profile with this name and kind (duplicates are merged).
    fn query_net(&mut self, list: &[Prof], name: &str, kind: Kind) {
        let mut acc: Option<Vec<(u64, u64)>> = None;
        for x in list.iter().filter(|x| x.name == name && x.kind == kind) {
            if let Ok(d) = self.query(&x.p) {
                match acc.as_mut() {
                    None => acc = Some(d),
                    Some(a) => {
                        let off = a.len().saturating_sub(d.len());
                        for (i, v) in d.iter().enumerate() {
                            if let Some(t) = a.get_mut(off + i) {
                                t.0 += v.0;
                                t.1 += v.1;
                            }
                        }
                    }
                }
            }
        }
        let Some(data) = acc else { return };
        let span = data.len();
        let day0 = self.st.day0;
        let idx = match self.st.nets.iter().position(|n| n.name == name && n.kind == kind) {
            Some(i) => i,
            None => {
                self.st.nets.push(Net::new(name, kind));
                self.st.nets.len() - 1
            }
        };
        let n = &mut self.st.nets[idx];
        n.days.copy_from_slice(&data[span - DAYS..]);
        for (j, v) in data[..span - DAYS].iter().enumerate() {
            archive_put(&mut n.archive, key_at(day0, (span - 1 - j) as i64), v.0, v.1);
        }
        n.loaded = true;
        let first = key_at(day0, span as i64 - 1);
        if self.st.history_start == 0 || first < self.st.history_start {
            self.st.history_start = first;
        }
        if self.st.current.as_ref().is_some_and(|c| c.profile == name && c.kind == kind) {
            self.st.usage_seq += 1;
        }
    }

    pub fn full(&mut self) {
        match self.profiles(true) {
            Ok(list) => self.full_with(list),
            Err(e) => {
                self.st.error = Some(format!("USAGE API ERROR {:08X}", e.code().0));
                self.st.busy = false;
                self.publish();
            }
        }
    }

    fn full_with(&mut self, list: Vec<Prof>) {
        let t0 = Instant::now();
        self.st.error = None;
        self.roll_days();
        let mut order: Vec<(String, Kind)> = Vec::new();
        for x in &list {
            if !order.iter().any(|(n, k)| n == &x.name && *k == x.kind) {
                order.push((x.name.clone(), x.kind));
            }
        }
        // Forgotten networks drop out, unless they hold history worth keeping.
        self.st.nets.retain(|n| {
            order.iter().any(|(name, k)| name == &n.name && *k == n.kind)
                || !n.archive.is_empty()
                || n.days.iter().any(|d| d.0 + d.1 > 0)
        });
        for (name, kind) in &order {
            if !self.st.nets.iter().any(|n| &n.name == name && n.kind == *kind) {
                self.st.nets.push(Net::new(name, *kind));
            }
        }
        self.set_current(&list);
        self.st.busy = true;
        self.st.done = 0;
        self.st.total = order.len();
        self.publish();
        for (name, kind) in &order {
            let t = Instant::now();
            self.query_net(&list, name, *kind);
            self.log.push(format!("{:>6} ms  {} [{}]", t.elapsed().as_millis(), name, kind.tag()));
            self.st.done += 1;
            self.publish();
        }
        self.st.busy = false;
        self.last_usage = Instant::now();
        // From now on every day passes through the 30-day window while we
        // watch it, so reads never need more than that.
        self.span = DAYS + 1;
        self.log.push(format!("full refresh: {} networks in {} ms", order.len(), t0.elapsed().as_millis()));
        self.publish();
        save_cache(&self.st);
    }

    /// Cheap periodic refresh: only the connected network is re-read.
    pub fn usage(&mut self) {
        let rolled = self.roll_days();
        let Ok(list) = self.profiles(false) else { return };
        self.set_current(&list);
        if let Some((name, kind)) = self.st.current.as_ref().map(|c| (c.profile.clone(), c.kind)) {
            self.query_net(&list, &name, kind);
        }
        self.last_usage = Instant::now();
        self.publish();
        if rolled {
            save_cache(&self.st);
        }
    }

    /// Network change: re-read only the networks we left and joined, unless
    /// the set of saved profiles itself changed.
    pub fn changed(&mut self) {
        let Ok(list) = self.profiles(false) else { return };
        self.roll_days();
        let before = self.st.current.as_ref().map(|c| (c.profile.clone(), c.kind));
        self.set_current(&list);
        let after = self.st.current.as_ref().map(|c| (c.profile.clone(), c.kind));
        let mut targets: Vec<(String, Kind)> = after.into_iter().collect();
        if let Some(b) = before {
            if !targets.contains(&b) {
                targets.push(b);
            }
        }
        // A network seen for the first time is read on its own; there is no
        // need to re-read every other network (profiles can come and go,
        // e.g. virtual or Wi-Fi Direct links).
        for x in &list {
            let key = (x.name.clone(), x.kind);
            let known = self.st.nets.iter().any(|n| n.name == x.name && n.kind == x.kind);
            if !known && !targets.contains(&key) {
                targets.push(key);
            }
        }
        for (name, kind) in &targets {
            self.query_net(&list, name, *kind);
        }
        self.last_usage = Instant::now();
        self.publish();
    }

    /// Signal strength of the connected network. (Metered changes arrive
    /// through Windows' network-change event, so they are not polled.)
    pub fn light(&mut self) {
        if let (Some(p), Some(c)) = (&self.cur, self.st.current.as_mut()) {
            if c.kind != Kind::Wifi {
                return;
            }
            let bars = signal(p);
            if bars != c.bars {
                c.bars = bars;
                self.publish();
            }
        }
    }

    /// Display name for an app id. `rich` reads the exe's own description
    /// (a file read, so only done for the apps that are shown).
    fn app_name(&mut self, id: &str, rich: bool) -> String {
        if let Some(n) = self.names.get(id) {
            return n.clone();
        }
        if id.is_empty() {
            return "Windows (system)".to_string();
        }
        if !id.starts_with('\\') {
            // Store app: package family name such as "Publisher.AppName_hash".
            let base = id.split('_').next().unwrap_or(id);
            return spaced(base.rsplit('.').next().unwrap_or(base));
        }
        let lower = id.to_lowercase();
        let file = lower.rsplit('\\').next().unwrap_or(&lower).trim_end_matches(".exe");
        let mut stem = file.to_string();
        if let Some(first) = stem.get_mut(..1) {
            first.make_ascii_uppercase();
        }
        if !rich {
            return stem;
        }
        let dos = self.dos.get_or_insert_with(dos_map);
        let path = dos
            .iter()
            .find(|(dev, _)| lower.starts_with(dev.as_str()) && lower[dev.len()..].starts_with('\\'))
            .map(|(dev, drive)| format!("{drive}{}", &lower[dev.len()..]));
        let name = path.as_deref().and_then(file_description).unwrap_or(stem);
        self.names.insert(id.to_string(), name.clone());
        name
    }

    /// Per-app usage for one network over the last `back + 1` days.
    pub fn apps(&mut self, id: &str, back: u32) -> Apps {
        let key = (id.to_string(), back);
        if let Some((t, a)) = self.apps_cache.get(&key) {
            if t.elapsed() < APPS_TTL {
                return a.clone();
            }
        }
        let mut out = Apps { id: id.to_string(), back, list: Vec::new(), failed: false };
        let Ok(list) = self.profiles(false) else {
            out.failed = true;
            return out;
        };
        let start = DateTime { universal_time: self.st.day0 - back as i64 * DAY };
        let end = DateTime { universal_time: now_ticks() };
        let states = NetworkUsageStates { Roaming: TriStates::DoNotCare, Shared: TriStates::DoNotCare };
        let mut by_id: HashMap<String, (u64, u64)> = HashMap::new();
        let mut any = false;
        for x in list.iter().filter(|x| net_id(&x.name, x.kind) == id) {
            match x.p.GetAttributedNetworkUsageAsync(start, end, states).and_then(|op| op.join()) {
                Ok(v) => {
                    any = true;
                    for u in v {
                        let aid = u.AttributionId().map(|h| h.to_string_lossy()).unwrap_or_default();
                        let rx = u.BytesReceived().unwrap_or(0);
                        let tx = u.BytesSent().unwrap_or(0);
                        if rx + tx > 0 {
                            let e = by_id.entry(aid).or_insert((0, 0));
                            e.0 += rx;
                            e.1 += tx;
                        }
                    }
                }
                Err(_) => out.failed = true,
            }
        }
        if any {
            out.failed = false;
        }
        let mut ids: Vec<(String, u64, u64)> = by_id.into_iter().map(|(a, (d, u))| (a, d, u)).collect();
        ids.sort_by(|a, b| (b.1 + b.2).cmp(&(a.1 + a.2)));
        // Same app under two ids (e.g. Store package and exe path) is merged by name.
        for (i, (aid, d, u)) in ids.into_iter().enumerate() {
            let name = self.app_name(&aid, i < 12);
            let key = name.to_lowercase();
            match out.list.iter_mut().find(|e| e.0.to_lowercase() == key) {
                Some(e) => {
                    e.1 += d;
                    e.2 += u;
                }
                None => out.list.push((name, d, u)),
            }
        }
        out.list.sort_by(|a, b| (b.1 + b.2).cmp(&(a.1 + a.2)).then(a.0.cmp(&b.0)));
        self.apps_cache.insert(key, (Instant::now(), out.clone()));
        out
    }
}

pub fn spawn(hwnd: isize, inbox: Arc<Mutex<Option<Snapshot>>>) -> Sender<Cmd> {
    let (tx, rx) = mpsc::channel();
    let tx2 = tx.clone();
    std::thread::Builder::new()
        .name("netmon-worker".into())
        .stack_size(256 * 1024)
        .spawn(move || run(hwnd, inbox, rx, tx2))
        .expect("worker thread");
    tx
}

/// Swallow a burst of change events; returns (keep running, full requested).
fn debounce(rx: &Receiver<Cmd>, active: &mut bool, w: &mut Worker) -> (bool, bool) {
    let until = Instant::now() + Duration::from_millis(1500);
    let mut full = false;
    loop {
        let left = until.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return (true, full);
        }
        match rx.recv_timeout(left) {
            Ok(Cmd::Quit) | Err(RecvTimeoutError::Disconnected) => return (false, full),
            Ok(Cmd::Active(a)) => *active = a,
            Ok(Cmd::Full) => full = true,
            Ok(Cmd::Apps(id, back)) => {
                w.st.apps = Some(w.apps(&id, back));
                w.publish();
            }
            Ok(Cmd::Changed | Cmd::Usage) => {}
            Err(RecvTimeoutError::Timeout) => return (true, full),
        }
    }
}

fn run(hwnd: isize, inbox: Arc<Mutex<Option<Snapshot>>>, rx: Receiver<Cmd>, tx: Sender<Cmd>) {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        let _ = SetThreadPriority(GetCurrentThread(), THREAD_MODE_BACKGROUND_BEGIN);
    }
    let mut w = Worker::new(hwnd, inbox);
    w.st.busy = true;
    w.publish();

    let handler = NetworkStatusChangedEventHandler::new(move |_| {
        let _ = tx.send(Cmd::Changed);
        Ok(())
    });
    let token = NetworkInformation::NetworkStatusChanged(&handler).ok();

    w.full();
    let mut active = true;
    loop {
        // While hidden we block indefinitely: zero wakeups.
        let cmd = if active {
            match rx.recv_timeout(LIGHT_EVERY) {
                Ok(c) => Some(c),
                Err(RecvTimeoutError::Timeout) => None,
                Err(RecvTimeoutError::Disconnected) => break,
            }
        } else {
            match rx.recv() {
                Ok(c) => Some(c),
                Err(_) => break,
            }
        };
        match cmd {
            Some(Cmd::Quit) => break,
            Some(Cmd::Full) => {
                w.span = QUERY_DAYS;
                w.full()
            }
            Some(Cmd::Usage) => w.usage(),
            Some(Cmd::Apps(id, back)) => {
                w.st.apps = Some(w.apps(&id, back));
                w.publish();
            }
            Some(Cmd::Changed) => {
                let (keep, full) = debounce(&rx, &mut active, &mut w);
                if !keep {
                    break;
                }
                if full {
                    w.full()
                } else {
                    w.changed()
                }
            }
            Some(Cmd::Active(a)) => {
                active = a;
                if a && (w.day_changed() || w.last_usage.elapsed() >= Duration::from_secs(30)) {
                    w.usage();
                }
            }
            None => {
                if w.day_changed() || w.last_usage.elapsed() >= USAGE_EVERY {
                    w.usage()
                } else {
                    w.light()
                }
            }
        }
    }
    if let Some(t) = token {
        let _ = NetworkInformation::RemoveNetworkStatusChanged(t);
    }
}
