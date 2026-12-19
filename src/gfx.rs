//! Tiny software renderer: a low-resolution "logical pixel" canvas that is
//! upscaled with hard nearest-neighbour edges (plus optional CRT scanlines).

use crate::font::{self, ADV};

pub struct Canvas {
    pub w: i32,
    pub h: i32,
    pub px: Vec<u32>,
}

impl Canvas {
    pub fn new(w: i32, h: i32) -> Self {
        Self { w, h, px: vec![0; (w * h) as usize] }
    }

    pub fn resize(&mut self, w: i32, h: i32) {
        if self.w != w || self.h != h {
            *self = Canvas::new(w, h);
        }
    }

    pub fn clear(&mut self, c: u32) {
        self.px.fill(c);
    }

    #[inline]
    pub fn put(&mut self, x: i32, y: i32, c: u32) {
        if x >= 0 && y >= 0 && x < self.w && y < self.h {
            self.px[(y * self.w + x) as usize] = c;
        }
    }

    pub fn rect(&mut self, x: i32, y: i32, w: i32, h: i32, c: u32) {
        let (x0, y0) = (x.max(0), y.max(0));
        let (x1, y1) = ((x + w).min(self.w), (y + h).min(self.h));
        if x0 >= x1 || y0 >= y1 {
            return;
        }
        for yy in y0..y1 {
            let row = (yy * self.w) as usize;
            self.px[row + x0 as usize..row + x1 as usize].fill(c);
        }
    }

    pub fn frame(&mut self, x: i32, y: i32, w: i32, h: i32, c: u32) {
        self.rect(x, y, w, 1, c);
        self.rect(x, y + h - 1, w, 1, c);
        self.rect(x, y, 1, h, c);
        self.rect(x + w - 1, y, 1, h, c);
    }

    pub fn hline(&mut self, x: i32, y: i32, w: i32, c: u32) {
        self.rect(x, y, w, 1, c);
    }

    pub fn dots_h(&mut self, x: i32, y: i32, w: i32, step: i32, c: u32) {
        let mut i = 0;
        while i < w {
            self.put(x + i, y, c);
            i += step;
        }
    }

    pub fn dots_v(&mut self, x: i32, y: i32, h: i32, step: i32, c: u32) {
        let mut i = 0;
        while i < h {
            self.put(x, y + i, c);
            i += step;
        }
    }

    pub fn glyph(&mut self, x: i32, y: i32, ch: char, c: u32, s: i32) {
        let g = font::glyph(ch);
        for (r, bits) in g.iter().enumerate() {
            if *bits == 0 {
                continue;
            }
            for col in 0..5 {
                if bits & (0x10 >> col) != 0 {
                    if s == 1 {
                        self.put(x + col, y + r as i32, c);
                    } else {
                        self.rect(x + col * s, y + r as i32 * s, s, s, c);
                    }
                }
            }
        }
    }

    /// Draw text at `scale`; returns the x just past the last character.
    pub fn text_s(&mut self, x: i32, y: i32, s: &str, c: u32, scale: i32) -> i32 {
        let mut cx = x;
        for ch in s.chars() {
            if ch != ' ' {
                self.glyph(cx, y, ch, c, scale);
            }
            cx += ADV * scale;
        }
        cx
    }

    pub fn text(&mut self, x: i32, y: i32, s: &str, c: u32) -> i32 {
        self.text_s(x, y, s, c, 1)
    }

    /// Right-aligned: the text ends at `xr`.
    pub fn text_r(&mut self, xr: i32, y: i32, s: &str, c: u32) {
        self.text(xr - tw(s), y, s, c);
    }

    pub fn text_c(&mut self, xc: i32, y: i32, s: &str, c: u32) {
        self.text(xc - tw(s) / 2, y, s, c);
    }
}

/// Pixel width of a string at scale 1.
pub fn tw(s: &str) -> i32 {
    let n = s.chars().count() as i32;
    if n == 0 {
        0
    } else {
        n * ADV - 1
    }
}

#[inline]
fn scan_dim(p: u32) -> u32 {
    let r = ((p >> 16) & 0xff) * 11 / 16;
    let g = ((p >> 8) & 0xff) * 11 / 16;
    let b = (p & 0xff) * 11 / 16;
    (r << 16) | (g << 8) | b
}

/// Nearest-neighbour upscale by an integer factor. With `scan`, the last
/// sub-row of every logical pixel row is darkened for a CRT look.
pub fn upscale(src: &Canvas, s: usize, scan: bool, dst: &mut Vec<u32>) {
    dst.resize(src.w as usize * s * src.h as usize * s, 0);
    upscale_rows(src, s, scan, dst, 0, src.h);
}

/// Upscale only logical rows `y0..y1` into an already sized `dst`.
pub fn upscale_rows(src: &Canvas, s: usize, scan: bool, dst: &mut [u32], y0: i32, y1: i32) {
    let (w, h) = (src.w as usize, src.h as usize);
    let dw = w * s;
    if dst.len() < dw * h * s {
        return;
    }
    let mut line = vec![0u32; dw];
    for y in (y0.max(0) as usize)..(y1.max(0) as usize).min(h) {
        for (x, &p) in src.px[y * w..(y + 1) * w].iter().enumerate() {
            line[x * s..x * s + s].fill(p);
        }
        for sy in 0..s {
            let start = (y * s + sy) * dw;
            let out = &mut dst[start..start + dw];
            if scan && s >= 2 && sy == s - 1 {
                for (o, &p) in out.iter_mut().zip(line.iter()) {
                    *o = scan_dim(p);
                }
            } else {
                out.copy_from_slice(&line);
            }
        }
    }
}
