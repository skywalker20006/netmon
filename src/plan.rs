//! Data caps and billing cycles, per network
//! (%LOCALAPPDATA%\netmon\plans.txt).

use std::collections::HashMap;
use std::fs;

use crate::net::{date_key, key_parts, DateKey, DayLabel, Days, Net, DAYS};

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
        Plans { map: HashMap::new(), alerts: HashMap::new(), default_day: default_day.clamp(1, 28) }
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
        let _ = fs::write(dir.join("plans.txt"), out);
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
