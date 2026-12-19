//! Data caps, billing cycles, forecasts and hidden networks, per network
//! (%LOCALAPPDATA%\netmon\plans.txt).

use std::collections::{HashMap, HashSet};
use std::fs;

use crate::net::{date_key, key_parts, sum_days, DateKey, DayLabel, Days, Net, DAYS};

const MB: u64 = 1 << 20;
const GB: u64 = 1 << 30;

/// Cap sizes offered by the editor (0 = no cap).
pub const LIMITS: [u64; 28] = [
    0,
    100 * MB,
    250 * MB,
    500 * MB,
    GB,
    3 * GB / 2,
    2 * GB,
    3 * GB,
    4 * GB,
    5 * GB,
    6 * GB,
    8 * GB,
    10 * GB,
    12 * GB,
    15 * GB,
    20 * GB,
    25 * GB,
    30 * GB,
    40 * GB,
    50 * GB,
    60 * GB,
    75 * GB,
    100 * GB,
    150 * GB,
    200 * GB,
    300 * GB,
    500 * GB,
    1024 * GB,
];

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Period {
    Day,
    Month,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Plan {
    /// Bytes; 0 = no cap.
    pub limit: u64,
    pub period: Period,
    /// Day of the month the billing cycle starts (1..=28).
    pub cycle_day: u8,
}

pub struct Plans {
    map: HashMap<String, Plan>,
    /// Highest alert level already shown, per network, for a cycle key.
    alerts: HashMap<String, (DateKey, u8)>,
    /// Networks left out of the list.
    hidden: HashSet<String>,
    pub default_day: u8,
}

fn hex(s: &str) -> String {
    s.bytes().map(|b| format!("{b:02x}")).collect()
}

fn unhex(s: &str) -> Option<String> {
    let b: Option<Vec<u8>> =
        (0..s.len()).step_by(2).map(|i| s.get(i..i + 2).and_then(|h| u8::from_str_radix(h, 16).ok())).collect();
    String::from_utf8(b?).ok()
}

impl Plans {
    pub fn empty(default_day: u8) -> Self {
        Plans { map: HashMap::new(), alerts: HashMap::new(), hidden: HashSet::new(), default_day: default_day.clamp(1, 28) }
    }

    pub fn load(default_day: u8) -> Self {
        let mut p = Self::empty(default_day);
        let Some(text) = crate::net::data_dir().and_then(|d| fs::read_to_string(d.join("plans.txt")).ok()) else {
            return p;
        };
        for line in text.lines() {
            let f: Vec<&str> = line.split('\t').collect();
            match f.as_slice() {
                ["plan", id, limit, period, day] => {
                    if let (Some(id), Ok(limit), Ok(day)) = (unhex(id), limit.parse(), day.parse::<u8>()) {
                        let period = if *period == "D" { Period::Day } else { Period::Month };
                        p.map.insert(id, Plan { limit, period, cycle_day: day.clamp(1, 28) });
                    }
                }
                ["alert", id, key, level] => {
                    if let (Some(id), Ok(key), Ok(level)) = (unhex(id), key.parse(), level.parse()) {
                        p.alerts.insert(id, (key, level));
                    }
                }
                ["hide", id] => {
                    if let Some(id) = unhex(id) {
                        p.hidden.insert(id);
                    }
                }
                _ => {}
            }
        }
        p
    }

    pub fn save(&self) {
        let Some(dir) = crate::net::data_dir() else { return };
        let mut out = String::new();
        for (id, p) in &self.map {
            let period = if p.period == Period::Day { "D" } else { "M" };
            out += &format!("plan\t{}\t{}\t{}\t{}\n", hex(id), p.limit, period, p.cycle_day);
        }
        for (id, (key, level)) in &self.alerts {
            out += &format!("alert\t{}\t{}\t{}\n", hex(id), key, level);
        }
        for id in &self.hidden {
            out += &format!("hide\t{}\n", hex(id));
        }
        let _ = fs::write(dir.join("plans.txt"), out);
    }

    pub fn is_hidden(&self, id: &str) -> bool {
        self.hidden.contains(id)
    }

    pub fn hidden_count(&self) -> usize {
        self.hidden.len()
    }

    /// Hide or show a network again; returns true if it is now hidden.
    pub fn toggle_hidden(&mut self, id: &str) -> bool {
        if self.hidden.remove(id) {
            false
        } else {
            self.hidden.insert(id.to_string());
            true
        }
    }

    pub fn get(&self, id: &str) -> Plan {
        self.map
            .get(id)
            .copied()
            .unwrap_or(Plan { limit: 0, period: Period::Month, cycle_day: self.default_day })
    }

    pub fn set(&mut self, id: &str, plan: Plan) {
        if plan.limit == 0 && plan.cycle_day == self.default_day {
            self.map.remove(id);
        } else {
            self.map.insert(id.to_string(), plan);
        }
        self.alerts.remove(id);
    }

    pub fn remove(&mut self, id: &str) {
        self.map.remove(id);
        self.alerts.remove(id);
    }

    pub fn any_limit(&self) -> bool {
        self.map.values().any(|p| p.limit > 0)
    }

    pub fn with_limits(&self) -> impl Iterator<Item = (&String, &Plan)> {
        self.map.iter().filter(|(_, p)| p.limit > 0)
    }

    /// Record an alert level for this cycle; true if it is new and higher.
    pub fn raise(&mut self, id: &str, cycle: DateKey, level: u8) -> bool {
        let prev = self.alerts.get(id).copied();
        let higher = match prev {
            Some((k, l)) if k == cycle => level > l,
            _ => level > 0,
        };
        if higher || prev.map(|(k, _)| k) != Some(cycle) {
            self.alerts.insert(id.to_string(), (cycle, level));
        }
        higher
    }
}

pub fn ordinal(d: u8) -> String {
    let suffix = match (d % 10, d % 100) {
        (1, 11) | (2, 12) | (3, 13) => "TH",
        (1, _) => "ST",
        (2, _) => "ND",
        (3, _) => "RD",
        _ => "TH",
    };
    format!("{d}{suffix}")
}

/// First day of the billing cycle that contains `today`.
pub fn cycle_start(today: DateKey, day: u8) -> DateKey {
    let (y, m, d) = key_parts(today);
    if d >= day {
        date_key(y, m as u16, day as u16)
    } else if m == 1 {
        date_key(y - 1, 12, day as u16)
    } else {
        date_key(y, m as u16 - 1, day as u16)
    }
}

/// Day the next billing cycle starts.
pub fn next_reset(today: DateKey, day: u8) -> DateKey {
    let (y, m, d) = key_parts(today);
    if d < day {
        date_key(y, m as u16, day as u16)
    } else if m == 12 {
        date_key(y + 1, 1, day as u16)
    } else {
        date_key(y, m as u16 + 1, day as u16)
    }
}

/// Usage from `start` (inclusive) to today, using the archive for days older
/// than the 30-day window.
pub fn sum_since(net: &Net, days: &Days, labels: &[DayLabel; DAYS], start: DateKey) -> (u64, u64) {
    let mut s = (0u64, 0u64);
    for (i, l) in labels.iter().enumerate() {
        if l.key() >= start {
            s.0 += days[i].0;
            s.1 += days[i].1;
        }
    }
    let w0 = labels[0].key();
    if start < w0 {
        for &(k, d, u) in &net.archive {
            if k >= start && k < w0 {
                s.0 += d;
                s.1 += u;
            }
        }
    }
    s
}

/// Bytes counted against a plan, and the key identifying the current cycle.
pub fn used(plan: &Plan, net: &Net, days: &Days, labels: &[DayLabel; DAYS]) -> (u64, DateKey) {
    let today = labels[DAYS - 1].key();
    match plan.period {
        Period::Day => (days[DAYS - 1].0 + days[DAYS - 1].1, today),
        Period::Month => {
            let start = cycle_start(today, plan.cycle_day);
            let (d, u) = sum_since(net, days, labels, start);
            (d + u, start)
        }
    }
}

/// 0 = fine, 1 = at least 80 %, 2 = at or over the cap.
pub fn level(used: u64, limit: u64) -> u8 {
    if limit == 0 {
        0
    } else if used >= limit {
        2
    } else if used.saturating_mul(5) >= limit.saturating_mul(4) {
        1
    } else {
        0
    }
}

/// Calendar-month totals for (year, month) pairs.
pub fn month_totals(net: &Net, days: &Days, labels: &[DayLabel; DAYS], months: &[(u16, u8)]) -> Vec<(u64, u64)> {
    let mut out = vec![(0u64, 0u64); months.len()];
    let mut add = |k: DateKey, d: u64, u: u64| {
        let (y, m, _) = key_parts(k);
        if let Some(i) = months.iter().position(|&(my, mm)| my == y && mm == m) {
            out[i].0 += d;
            out[i].1 += u;
        }
    };
    let w0 = labels[0].key();
    for &(k, d, u) in &net.archive {
        if k < w0 {
            add(k, d, u);
        }
    }
    for (i, l) in labels.iter().enumerate() {
        add(l.key(), days[i].0, days[i].1);
    }
    out
}

// ------------------------------------------------------------ forecast ----

/// Days since 1 Jan 1970 for a calendar date.
pub fn day_num(k: DateKey) -> i64 {
    let (y, m, d) = key_parts(k);
    let (y, m, d) = (y as i64 - (m <= 2) as i64, m as i64, d as i64);
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let doy = (153 * (m + if m > 2 { -3 } else { 9 }) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

/// Calendar date for a day number from `day_num`.
pub fn from_day_num(n: i64) -> DateKey {
    let z = n + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + (m <= 2) as i64;
    date_key(y as u16, m as u16, d as u16)
}

pub fn add_days(k: DateKey, n: i64) -> DateKey {
    from_day_num(day_num(k) + n)
}

/// Where usage is heading by the end of the cap's period.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Pace {
    /// Nothing used recently, so there is nothing to project.
    Quiet,
    /// Billing cycle: projected total by the end of `last_day`, and the day
    /// the cap would be reached at this pace.
    Month { end: u64, last_day: DateKey, hit: Option<DateKey> },
    /// Daily cap: projected total by midnight, and the time (h, m) the cap
    /// would be reached.
    Day { end: u64, hit: Option<(u8, u8)> },
}

/// Project usage to the end of the period at the current pace. `frac` is how
/// much of today has passed (0..=1). Early in a period, when the period's
/// own average is too noisy, the last 7 days set the pace instead.
pub fn pace(plan: &Plan, net: &Net, days: &Days, labels: &[DayLabel; DAYS], frac: f64) -> Pace {
    let frac = frac.clamp(0.01, 1.0);
    let week = {
        let (d, u) = sum_days(days, 7);
        (d + u) as f64 / (6.0 + frac)
    };
    let today = labels[DAYS - 1].key();
    let (used, _) = used(plan, net, days, labels);
    match plan.period {
        Period::Day => {
            let hours = frac * 24.0;
            let per_hour = if hours >= 3.0 { used as f64 / hours } else { week / 24.0 };
            if used == 0 && per_hour <= 0.0 {
                return Pace::Quiet;
            }
            let end = used + (per_hour * (24.0 - hours)).max(0.0) as u64;
            let hit = (plan.limit > 0 && used < plan.limit && end > plan.limit && per_hour > 0.0)
                .then(|| hours + (plan.limit - used) as f64 / per_hour)
                .filter(|h| *h < 24.0)
                .map(|h| {
                    let mins = (h * 60.0) as u32;
                    ((mins / 60) as u8, (mins % 60) as u8)
                });
            Pace::Day { end, hit }
        }
        Period::Month => {
            let start = cycle_start(today, plan.cycle_day);
            let next = next_reset(today, plan.cycle_day);
            let elapsed = (day_num(today) - day_num(start)) as f64 + frac;
            let len = (day_num(next) - day_num(start)) as f64;
            let per_day = if elapsed >= 3.0 { used as f64 / elapsed } else { week };
            if used == 0 && per_day <= 0.0 {
                return Pace::Quiet;
            }
            let end = used + (per_day * (len - elapsed).max(0.0)) as u64;
            let hit = (plan.limit > 0 && used < plan.limit && end > plan.limit && per_day > 0.0)
                .then(|| add_days(today, (frac + (plan.limit - used) as f64 / per_day).floor() as i64))
                .filter(|&k| k < next);
            Pace::Month { end, last_day: add_days(next, -1), hit }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::net::Kind;

    fn labels_ending(today: DateKey) -> [DayLabel; DAYS] {
        let mut l = [DayLabel::default(); DAYS];
        for (i, x) in l.iter_mut().enumerate() {
            let (y, m, d) = key_parts(add_days(today, i as i64 - (DAYS as i64 - 1)));
            *x = DayLabel { year: y, month: m, day: d, dow: 0 };
        }
        l
    }

    fn net_with(days: Days) -> Net {
        let mut n = Net::new("TEST", Kind::Wifi);
        n.days = days;
        n.loaded = true;
        n
    }

    #[test]
    fn day_numbers_round_trip() {
        for k in [19700101, 20000229, 20241231, 20250101, 20260228, 20260301, 20281231, 21000301] {
            assert_eq!(from_day_num(day_num(k)), k, "{k}");
        }
        assert_eq!(day_num(19700101), 0);
        assert_eq!(day_num(20260301) - day_num(20260228), 1);
        assert_eq!(day_num(20240301) - day_num(20240228), 2);
        assert_eq!(add_days(20261231, 1), 20270101);
        assert_eq!(add_days(20270101, -1), 20261231);
    }

    #[test]
    fn cycles_wrap_years() {
        assert_eq!(cycle_start(20260105, 5), 20260105);
        assert_eq!(cycle_start(20260104, 5), 20251205);
        assert_eq!(next_reset(20261219, 5), 20270105);
        assert_eq!(next_reset(20261204, 5), 20261205);
    }

    #[test]
    fn monthly_pace_projects_and_finds_the_hit_day() {
        // 1 GB a day for the 10 full days since the cycle began on the 10th,
        // half way through the 20th: 10.5 GB used, about 1 GB a day.
        let today = 20261220;
        let mut d = [(0u64, 0u64); DAYS];
        for i in 0..11 {
            d[DAYS - 1 - i] = (GB, 0);
        }
        d[DAYS - 1] = (GB / 2, 0);
        let n = net_with(d);
        let l = labels_ending(today);
        let p = Plan { limit: 20 * GB + GB / 4, period: Period::Month, cycle_day: 10 };
        match pace(&p, &n, &d, &l, 0.5) {
            Pace::Month { end, last_day, hit } => {
                assert_eq!(last_day, 20270109);
                // 31 day cycle at ~1 GB/day
                let gb = end as f64 / GB as f64;
                assert!((30.0..32.0).contains(&gb), "{gb}");
                // 9.75 GB to go at 1 GB/day from midday on the 20th
                assert_eq!(hit, Some(20261230));
            }
            other => panic!("{other:?}"),
        }
        let roomy = Plan { limit: 50 * GB, ..p };
        assert!(matches!(pace(&roomy, &n, &d, &l, 0.5), Pace::Month { hit: None, .. }));
    }

    #[test]
    fn early_in_a_cycle_the_last_week_sets_the_pace() {
        let today = 20261201;
        let mut d = [(0u64, 0u64); DAYS];
        for i in 1..7 {
            d[DAYS - 1 - i] = (2 * GB, 0);
        }
        let n = net_with(d);
        let l = labels_ending(today);
        let p = Plan { limit: 0, period: Period::Month, cycle_day: 1 };
        match pace(&p, &n, &d, &l, 0.25) {
            Pace::Month { end, hit, .. } => {
                let gb = end as f64 / GB as f64;
                // ~12 GB over 6.25 days is ~1.9 GB/day for the rest of December.
                assert!((55.0..62.0).contains(&gb), "{gb}");
                assert_eq!(hit, None);
            }
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn daily_pace_and_quiet_networks() {
        let today = 20261219;
        let mut d = [(0u64, 0u64); DAYS];
        d[DAYS - 1] = (GB, 0);
        let n = net_with(d);
        let l = labels_ending(today);
        let p = Plan { limit: 2 * GB + 64 * MB, period: Period::Day, cycle_day: 1 };
        // 1 GB by 06:00 → 4 GB by midnight; 1.0625 GB more takes 6.375 h → 12:22.
        match pace(&p, &n, &d, &l, 0.25) {
            Pace::Day { end, hit } => {
                assert_eq!(end / (GB / 10), 40);
                assert_eq!(hit, Some((12, 22)));
            }
            other => panic!("{other:?}"),
        }
        let quiet = net_with([(0, 0); DAYS]);
        assert_eq!(pace(&p, &quiet, &quiet.days, &l, 0.5), Pace::Quiet);
    }
}
