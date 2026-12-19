//! CSV export of daily usage per network, written only when asked (key E).

use std::ffi::c_void;
use std::fmt::Write as _;
use std::fs;
use std::path::{Path, PathBuf};

use windows::core::{w, PCWSTR};
use windows::Win32::System::Com::CoTaskMemFree;
use windows::Win32::UI::Shell::{FOLDERID_Downloads, SHGetKnownFolderPath, ShellExecuteW, KF_FLAG_DEFAULT};
use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;

use crate::net::{self, key_parts, DateKey, Live, Snapshot};
use crate::plan::Plans;
use crate::ui;

fn downloads() -> Option<PathBuf> {
    unsafe {
        let p = SHGetKnownFolderPath(&FOLDERID_Downloads, KF_FLAG_DEFAULT, None).ok()?;
        let s = p.to_string().ok();
        CoTaskMemFree(Some(p.0 as *const c_void));
        s.map(PathBuf::from).filter(|d| d.is_dir())
    }
}

/// A quoted CSV cell. Text that a spreadsheet would run as a formula gets a
/// leading apostrophe, since network names are chosen by whoever runs the
/// network.
fn cell(out: &mut String, s: &str) {
    out.push('"');
    if s.starts_with(['=', '+', '-', '@', '\t', '\r']) {
        out.push('\'');
    }
    for ch in s.chars() {
        if ch == '"' {
            out.push('"');
        }
        out.push(ch);
    }
    out.push('"');
}

/// Build the CSV: one row per network per day with any usage, oldest first,
/// networks in list order (hidden ones included). Returns the text and the
/// number of rows.
pub fn csv(snap: &Snapshot, live: &Live, plans: &Plans) -> (String, usize) {
    let mut out = String::from("\u{feff}date,network,type,download_bytes,upload_bytes,total_bytes,total_mb\r\n");
    let mut count = 0;
    let w0 = snap.labels[0].key();
    for i in ui::order(snap, plans, true) {
        let n = &snap.nets[i];
        if !n.loaded {
            continue;
        }
        let d = ui::eff_days(n, snap, live);
        let mut rows: Vec<(DateKey, u64, u64)> = n.archive.iter().filter(|e| e.0 < w0).copied().collect();
        for (k, l) in snap.labels.iter().enumerate() {
            if d[k].0 + d[k].1 > 0 {
                rows.push((l.key(), d[k].0, d[k].1));
            }
        }
        for (k, dn, up) in rows {
            let (y, m, dd) = key_parts(k);
            let _ = write!(out, "{y:04}-{m:02}-{dd:02},");
            cell(&mut out, &n.name);
            let t = dn + up;
            let _ = write!(out, ",{},{dn},{up},{t},{:.2}\r\n", n.kind.tag(), t as f64 / 1_048_576.0);
            count += 1;
        }
    }
    (out, count)
}

/// Write the CSV to the Downloads folder; returns its path and row count.
pub fn write(snap: &Snapshot, live: &Live, plans: &Plans) -> Result<(PathBuf, usize), String> {
    if snap.day0 == 0 || snap.nets.iter().all(|n| !n.loaded) {
        return Err("STILL READING USAGE…".into());
    }
    let (text, rows) = csv(snap, live, plans);
    let dir = downloads()
        .or_else(|| {
            let d = PathBuf::from(std::env::var_os("USERPROFILE")?).join("Downloads");
            d.is_dir().then_some(d)
        })
        .or_else(net::data_dir)
        .ok_or("NO FOLDER TO SAVE TO")?;
    let t = net::local_time(net::now_ticks());
    let name = format!("netmon_usage_{:04}_{:02}_{:02}_{:02}{:02}.csv", t.wYear, t.wMonth, t.wDay, t.wHour, t.wMinute);
    let path = dir.join(name);
    fs::write(&path, text).map_err(|_| "EXPORT FAILED".to_string())?;
    Ok((path, rows))
}

/// Open Explorer with the file selected.
pub fn reveal(path: &Path) {
    let params: Vec<u16> = format!("/select,\"{}\"", path.display()).encode_utf16().chain([0]).collect();
    unsafe {
        ShellExecuteW(None, w!("open"), w!("explorer.exe"), PCWSTR(params.as_ptr()), PCWSTR::null(), SW_SHOWNORMAL);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::net::{DayLabel, Kind, Net, DAYS};

    #[test]
    fn cells_are_quoted_and_formulas_defused() {
        let mut s = String::new();
        cell(&mut s, "Cafe, \"Guest\"");
        assert_eq!(s, "\"Cafe, \"\"Guest\"\"\"");
        let mut s = String::new();
        cell(&mut s, "=HYPERLINK(\"x\")");
        assert!(s.starts_with("\"'="));
    }

    #[test]
    fn rows_cover_archive_and_window_and_skip_empty_days() {
        let mut snap = Snapshot::default();
        snap.day0 = 1;
        for (i, l) in snap.labels.iter_mut().enumerate() {
            *l = DayLabel { year: 2026, month: 12, day: i as u8 + 1, dow: 0 };
        }
        let mut n = Net::new("Home", Kind::Wifi);
        n.loaded = true;
        n.days[DAYS - 1] = (1_048_576, 524_288);
        n.days[0] = (10, 0);
        n.archive.push((20261120, 5, 5));
        snap.nets.push(n);
        let mut quiet = Net::new("Old", Kind::Lan);
        quiet.loaded = true;
        snap.nets.push(quiet);
        let (text, rows) = csv(&snap, &Live::default(), &Plans::empty(1));
        assert_eq!(rows, 3);
        let lines: Vec<&str> = text.trim_end().split("\r\n").collect();
        assert_eq!(lines.len(), 4);
        assert_eq!(lines[1], "2026-11-20,\"Home\",WIFI,5,5,10,0.00");
        assert_eq!(lines[2], "2026-12-01,\"Home\",WIFI,10,0,10,0.00");
        assert_eq!(lines[3], "2026-12-30,\"Home\",WIFI,1048576,524288,1572864,1.50");
    }
}
