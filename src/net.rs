//! Data layer.
//!
//! * History comes from Windows' own per-network usage records (the same data
//!   shown in Settings > Network & internet > Data usage), queried per day for
//!   the last 30 days. Those queries are slow-ish (~0.4 s each, done by a
//!   system service), so they run on a background thread, only for the
//!   connected network on a slow cadence, and the full list is cached on disk.
//! * Live speed comes from the WiFi adapter's byte counters (GetIfEntry2),
//!   which are practically free to read once a second.

use std::collections::{HashSet, VecDeque};
use std::fs;
use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use windows::core::GUID;
use windows::Foundation::DateTime;
use windows::Networking::Connectivity::{
    ConnectionProfile, DataUsageGranularity, NetworkConnectivityLevel, NetworkInformation,
    NetworkStatusChangedEventHandler, NetworkUsageStates, TriStates,
};
use windows::Win32::Foundation::{FILETIME, HWND, LPARAM, SYSTEMTIME, WPARAM};
use windows::Win32::NetworkManagement::IpHelper::{ConvertInterfaceGuidToLuid, GetIfEntry2, MIB_IF_ROW2};
use windows::Win32::NetworkManagement::Ndis::NET_LUID_LH;
use windows::Win32::System::Com::{CoInitializeEx, COINIT_MULTITHREADED};
use windows::Win32::System::SystemInformation::{GetLocalTime, GetSystemTimeAsFileTime};
use windows::Win32::System::Threading::{GetCurrentThread, SetThreadPriority, THREAD_MODE_BACKGROUND_BEGIN};
use windows::Win32::System::Time::{
    FileTimeToSystemTime, SystemTimeToFileTime, SystemTimeToTzSpecificLocalTime, TzSpecificLocalTimeToSystemTime,
};
use windows::Win32::UI::WindowsAndMessaging::{PostMessageW, WM_APP};

pub const DAYS: usize = 30;
/// One day in FILETIME ticks (100 ns).
pub const DAY: i64 = 864_000_000_000;
pub const WM_SNAPSHOT: u32 = WM_APP + 1;
/// Live samples kept (one per second).
pub const HIST: usize = 180;

/// How often the worker wakes while the window is visible (signal bars).
const LIGHT_EVERY: Duration = Duration::from_secs(15);
/// How often the connected network's history is re-read from Windows. In
/// between, today's figure is kept exact by adding the adapter's byte
/// counters, so this only corrects drift (each read costs ~0.6 s of a system
/// service's time).
const USAGE_EVERY: Duration = Duration::from_secs(600);

/// (bytes down, bytes up) per day, oldest first; the last entry is today.
pub type Days = [(u64, u64); DAYS];

#[derive(Clone)]
pub struct Net {
    pub name: String,
    pub connected: bool,
    pub loaded: bool,
    pub days: Days,
}

pub fn sum_days(d: &Days, n: usize) -> (u64, u64) {
    d[DAYS - n..].iter().fold((0, 0), |a, x| (a.0 + x.0, a.1 + x.1))
}

#[derive(Clone, Default)]
pub struct Current {
    pub ssid: String,
    pub profile: String,
    pub luid: u64,
    pub bars: u8,
}

#[derive(Clone, Copy, Default)]
pub struct DayLabel {
    pub day: u8,
    pub month: u8,
    pub dow: u8,
}

#[derive(Clone, Default)]
pub struct Snapshot {
    pub nets: Vec<Net>,
    pub current: Option<Current>,
    /// FILETIME of local midnight that starts "today".
    pub day0: i64,
    pub labels: [DayLabel; DAYS],
    pub busy: bool,
    pub done: usize,
    pub total: usize,
    /// Bumped whenever the connected network's history was re-read.
    pub usage_seq: u64,
    pub error: Option<String>,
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

pub fn clock() -> (u16, u16) {
    let t = unsafe { GetLocalTime() };
    (t.wHour, t.wMinute)
}

fn shift(d: &Days, k: i64) -> Days {
    if k <= 0 {
        return *d;
    }
    let k = k as usize;
    let mut out = [(0, 0); DAYS];
    for i in 0..DAYS {
        if i + k < DAYS {
            out[i] = d[i + k];
        }
    }
    out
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

/// Per-second view of the WiFi adapter, owned by the UI thread.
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
    let mut b = Vec::with_capacity(16 + st.nets.len() * (DAYS * 16 + 34));
    b.extend_from_slice(b"NMC1");
    b.extend_from_slice(&st.day0.to_le_bytes());
    let nets: Vec<&Net> = st.nets.iter().filter(|n| n.loaded).collect();
    b.extend_from_slice(&(nets.len() as u32).to_le_bytes());
    for n in nets {
        let name = n.name.as_bytes();
        let len = name.len().min(u16::MAX as usize);
        b.extend_from_slice(&(len as u16).to_le_bytes());
        b.extend_from_slice(&name[..len]);
        for (d, u) in n.days {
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
}

fn load_cache() -> Option<(i64, Vec<Net>)> {
    let b = fs::read(data_dir()?.join("usage.bin")).ok()?;
    let mut r = Reader { b: &b, i: 0 };
    if r.take(4)? != b"NMC1" {
        return None;
    }
    let day0 = r.u64()? as i64;
    let n = u32::from_le_bytes(r.take(4)?.try_into().ok()?) as usize;
    let mut nets = Vec::with_capacity(n.min(512));
    for _ in 0..n {
        let len = u16::from_le_bytes(r.take(2)?.try_into().ok()?) as usize;
        let name = String::from_utf8_lossy(r.take(len)?).into_owned();
        let mut days = [(0, 0); DAYS];
        for d in days.iter_mut() {
            *d = (r.u64()?, r.u64()?);
        }
        nets.push(Net { name, connected: false, loaded: true, days });
    }
    Some((day0, nets))
}

// -------------------------------------------------------------- worker ----

pub enum Cmd {
    /// Re-read every saved WiFi network (startup, manual resync).
    Full,
    /// Windows reported a network change.
    Changed,
    /// Window visible (and display on) or not.
    Active(bool),
    Quit,
}

type Profiles = Vec<(String, ConnectionProfile, bool)>;

fn profiles() -> windows::core::Result<Profiles> {
    let mut out: Profiles = Vec::new();
    for p in NetworkInformation::GetConnectionProfiles()? {
        if !p.IsWlanConnectionProfile().unwrap_or(false) {
            continue;
        }
        let name = p.ProfileName().map(|h| h.to_string_lossy()).unwrap_or_default();
        if name.is_empty() {
            continue;
        }
        let connected = p
            .GetNetworkConnectivityLevel()
            .map(|l| l != NetworkConnectivityLevel::None)
            .unwrap_or(false);
        out.push((name, p, connected));
    }
    out.sort_by_key(|x| !x.2); // connected network first
    Ok(out)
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
            log: Vec::new(),
        };
        w.roll_days();
        if let Some((d0, nets)) = load_cache() {
            let k = ((w.st.day0 - d0) as f64 / DAY as f64).round() as i64;
            w.st.nets = nets
                .into_iter()
                .map(|mut n| {
                    n.days = shift(&n.days, k);
                    n
                })
                .collect();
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

    /// Move to a new day: slide every history window (past days never change,
    /// so no re-query is needed for networks that are not connected).
    fn roll_days(&mut self) -> bool {
        let m = local_midnight();
        if m == self.st.day0 {
            return false;
        }
        if self.st.day0 != 0 {
            let k = ((m - self.st.day0) as f64 / DAY as f64).round() as i64;
            for n in &mut self.st.nets {
                n.days = shift(&n.days, k);
            }
        }
        self.st.day0 = m;
        for i in 0..DAYS {
            let lt = local_time(m - (DAYS - 1 - i) as i64 * DAY + DAY / 2);
            self.st.labels[i] = DayLabel { day: lt.wDay as u8, month: lt.wMonth as u8, dow: lt.wDayOfWeek as u8 };
        }
        true
    }

    fn query(&self, p: &ConnectionProfile) -> windows::core::Result<Days> {
        let start = DateTime { universal_time: self.st.day0 - (DAYS as i64 - 1) * DAY };
        let end = DateTime { universal_time: now_ticks() };
        let states = NetworkUsageStates { Roaming: TriStates::DoNotCare, Shared: TriStates::DoNotCare };
        let v = p.GetNetworkUsageAsync(start, end, DataUsageGranularity::PerDay, states)?.join()?;
        let n = v.Size()? as usize;
        let mut d = [(0u64, 0u64); DAYS];
        let (off, skip) = (DAYS.saturating_sub(n), n.saturating_sub(DAYS));
        for (i, u) in v.into_iter().skip(skip).enumerate() {
            d[off + i] = (u.BytesReceived()?, u.BytesSent()?);
        }
        Ok(d)
    }

    fn set_current(&mut self, list: &Profiles) {
        self.cur = None;
        self.st.current = None;
        if let Some((name, p, _)) = list.iter().find(|x| x.2) {
            let ssid = p
                .WlanConnectionProfileDetails()
                .and_then(|d| d.GetConnectedSsid())
                .map(|s| s.to_string_lossy())
                .ok()
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| name.clone());
            let luid = p
                .NetworkAdapter()
                .and_then(|a| a.NetworkAdapterId())
                .ok()
                .and_then(|g| guid_to_luid(&g))
                .unwrap_or(0);
            self.st.current = Some(Current { ssid, profile: name.clone(), luid, bars: signal(p) });
            self.cur = Some(p.clone());
        }
        let cur = self.st.current.as_ref().map(|c| c.profile.clone());
        for n in &mut self.st.nets {
            n.connected = cur.as_deref() == Some(n.name.as_str());
        }
    }

    /// Query every profile with this name (duplicates are merged) and store it.
    fn query_name(&mut self, list: &Profiles, name: &str) {
        let mut acc = [(0u64, 0u64); DAYS];
        let mut ok = false;
        for (_, p, _) in list.iter().filter(|x| x.0 == name) {
            if let Ok(d) = self.query(p) {
                for i in 0..DAYS {
                    acc[i].0 += d[i].0;
                    acc[i].1 += d[i].1;
                }
                ok = true;
            }
        }
        if !ok {
            return;
        }
        let connected = self.st.current.as_ref().is_some_and(|c| c.profile == name);
        if let Some(n) = self.st.nets.iter_mut().find(|n| n.name == name) {
            n.days = acc;
            n.loaded = true;
        } else {
            self.st.nets.push(Net { name: name.to_string(), connected, loaded: true, days: acc });
        }
        if connected {
            self.st.usage_seq += 1;
        }
    }

    pub fn full(&mut self) {
        match profiles() {
            Ok(list) => self.full_with(list),
            Err(e) => {
                self.st.error = Some(format!("USAGE API ERROR {:08X}", e.code().0));
                self.st.busy = false;
                self.publish();
            }
        }
    }

    fn full_with(&mut self, list: Profiles) {
        let t0 = Instant::now();
        self.st.error = None;
        self.roll_days();
        let mut order: Vec<String> = Vec::new();
        for (name, _, _) in &list {
            if !order.contains(name) {
                order.push(name.clone());
            }
        }
        self.st.nets.retain(|n| order.contains(&n.name));
        for name in &order {
            if !self.st.nets.iter().any(|n| &n.name == name) {
                self.st.nets.push(Net { name: name.clone(), connected: false, loaded: false, days: [(0, 0); DAYS] });
            }
        }
        self.set_current(&list);
        self.st.busy = true;
        self.st.done = 0;
        self.st.total = order.len();
        self.publish();
        for name in &order {
            let t = Instant::now();
            self.query_name(&list, name);
            self.log.push(format!("{:>6} ms  {}", t.elapsed().as_millis(), name));
            self.st.done += 1;
            self.publish();
        }
        self.st.busy = false;
        self.last_usage = Instant::now();
        self.log.push(format!("full refresh: {} networks in {} ms", order.len(), t0.elapsed().as_millis()));
        self.publish();
        save_cache(&self.st);
    }

    /// Cheap periodic refresh: only the connected network is re-read.
    pub fn usage(&mut self) {
        self.roll_days();
        let Ok(list) = profiles() else { return };
        self.set_current(&list);
        if let Some(name) = self.st.current.as_ref().map(|c| c.profile.clone()) {
            self.query_name(&list, &name);
        }
        self.last_usage = Instant::now();
        self.publish();
    }

    /// Network change: re-read only the networks we left and joined, unless
    /// the set of saved profiles itself changed.
    pub fn changed(&mut self) {
        let Ok(list) = profiles() else { return };
        let names: HashSet<&str> = list.iter().map(|x| x.0.as_str()).collect();
        let known: HashSet<&str> = self.st.nets.iter().map(|n| n.name.as_str()).collect();
        if names != known {
            return self.full_with(list);
        }
        self.roll_days();
        let before = self.st.current.as_ref().map(|c| c.profile.clone());
        self.set_current(&list);
        let after = self.st.current.as_ref().map(|c| c.profile.clone());
        let mut targets: Vec<String> = after.into_iter().collect();
        if let Some(b) = before {
            if !targets.contains(&b) {
                targets.push(b);
            }
        }
        for t in &targets {
            self.query_name(&list, t);
        }
        self.last_usage = Instant::now();
        self.publish();
    }

    /// Signal strength only.
    pub fn light(&mut self) {
        if let (Some(p), Some(c)) = (&self.cur, self.st.current.as_mut()) {
            let b = signal(p);
            if b != c.bars {
                c.bars = b;
                self.publish();
            }
        }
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
fn debounce(rx: &Receiver<Cmd>, active: &mut bool) -> (bool, bool) {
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
            Ok(Cmd::Changed) => {}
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
            Some(Cmd::Full) => w.full(),
            Some(Cmd::Changed) => {
                let (keep, full) = debounce(&rx, &mut active);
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
