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
}

impl Default for Settings {
    fn default() -> Self {
        Self { x: None, y: None, zoom: 2, theme: 0, scan: true, pin: false, mini: false }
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
            "zoom={}\ntheme={}\nscanlines={}\npin={}\nmini={}\n",
            self.zoom, self.theme, self.scan as u8, self.pin as u8, self.mini as u8
        );
        let _ = fs::write(p, out);
    }
}
