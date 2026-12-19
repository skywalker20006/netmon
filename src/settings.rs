//! Remembers window position and look between runs (%LOCALAPPDATA%\netmon\settings.ini).

use std::fs;
use std::path::PathBuf;

pub struct Settings {
    pub x: Option<i32>,
    pub y: Option<i32>,
    pub zoom: u32,
    pub theme: usize,
    pub scan: bool,
    pub pin: bool,
    pub mini: bool,
    /// The × button hides to the tray instead of quitting.
    pub close_to_tray: bool,
    /// Default billing-cycle start day for networks without their own.
    pub cycle_day: u8,
    /// The "still running in the tray" notice was shown once already.
    pub tray_hint: bool,
    /// Window opacity in percent, for the full window and for mini mode.
    pub opacity: u8,
    pub opacity_mini: u8,
}

fn percent(v: &str) -> u8 {
    v.parse::<u8>().unwrap_or(100).clamp(20, 100)
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            x: None,
            y: None,
            zoom: 2,
            theme: 0,
            scan: true,
            pin: false,
            mini: false,
            close_to_tray: true,
            cycle_day: 1,
            tray_hint: false,
            opacity: 100,
            opacity_mini: 100,
        }
    }
}

impl Settings {
    fn path() -> Option<PathBuf> {
        crate::net::data_dir().map(|d| d.join("settings.ini"))
    }

    pub fn load() -> Self {
        let mut s = Self::default();
        let Some(text) = Self::path().and_then(|p| fs::read_to_string(p).ok()) else { return s };
        for line in text.lines() {
            let Some((k, v)) = line.split_once('=') else { continue };
            let v = v.trim();
            match k.trim() {
                "x" => s.x = v.parse().ok(),
                "y" => s.y = v.parse().ok(),
                "zoom" => s.zoom = v.parse::<u32>().unwrap_or(2).clamp(1, 6),
                "theme" => s.theme = v.parse().unwrap_or(0),
                "scanlines" => s.scan = v == "1",
                "pin" => s.pin = v == "1",
                "mini" => s.mini = v == "1",
                "close_to_tray" => s.close_to_tray = v == "1",
                "cycle_day" => s.cycle_day = v.parse::<u8>().unwrap_or(1).clamp(1, 28),
                "tray_hint" => s.tray_hint = v == "1",
                "opacity" => s.opacity = percent(v),
                "opacity_mini" => s.opacity_mini = percent(v),
                _ => {}
            }
        }
        s
    }

    pub fn save(&self) {
        let Some(p) = Self::path() else { return };
        let mut out = String::new();
        if let (Some(x), Some(y)) = (self.x, self.y) {
            out += &format!("x={x}\ny={y}\n");
        }
        out += &format!(
            "zoom={}\ntheme={}\nscanlines={}\npin={}\nmini={}\nclose_to_tray={}\ncycle_day={}\ntray_hint={}\nopacity={}\nopacity_mini={}\n",
            self.zoom,
            self.theme,
            self.scan as u8,
            self.pin as u8,
            self.mini as u8,
            self.close_to_tray as u8,
            self.cycle_day,
            self.tray_hint as u8,
            self.opacity,
            self.opacity_mini
        );
        let _ = fs::write(p, out);
    }
}
