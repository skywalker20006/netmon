//! NETMON — a tiny pixel-terminal network data usage monitor for Windows.
//!
//! Battery notes: no GPU, no framework, no polling loop. The window repaints
//! once a second on a coalescable timer while visible, stops completely when
//! minimised, hidden in the tray or when the display turns off, and the
//! process opts into Windows' EcoQoS ("efficiency mode").

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod export;
mod font;
mod gfx;
mod net;
mod plan;
mod settings;
mod ui;

use std::cell::RefCell;
use std::ffi::c_void;
use std::path::Path;
use std::sync::mpsc::Sender;
use std::sync::{Arc, Mutex};
use std::time::Instant;

use windows::core::{w, BOOL, GUID, PCWSTR};
use windows::Win32::Foundation::{COLORREF, HANDLE, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    BeginPaint, CreateBitmap, EndPaint, GetMonitorInfoW, InvalidateRect, MonitorFromPoint, MonitorFromWindow,
    RedrawWindow, SetDIBitsToDevice, BITMAPINFO, BITMAPINFOHEADER, BI_RGB, DIB_RGB_COLORS, MONITORINFO,
    MONITOR_DEFAULTTONEAREST, MONITOR_DEFAULTTONULL, MONITOR_DEFAULTTOPRIMARY, PAINTSTRUCT, RDW_ALLCHILDREN, RDW_ERASE,
    RDW_FRAME, RDW_INVALIDATE,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Power::{RegisterPowerSettingNotification, POWERBROADCAST_SETTING};
use windows::Win32::System::Threading::{
    GetCurrentProcess, ProcessPowerThrottling, SetProcessInformation, PROCESS_POWER_THROTTLING_CURRENT_VERSION,
    PROCESS_POWER_THROTTLING_EXECUTION_SPEED, PROCESS_POWER_THROTTLING_STATE,
};
use windows::Win32::UI::HiDpi::{GetDpiForWindow, SetProcessDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    RegisterHotKey, TrackMouseEvent, UnregisterHotKey, MOD_ALT, MOD_CONTROL, MOD_NOREPEAT, TME_LEAVE,
    TRACKMOUSEEVENT, VIRTUAL_KEY, VK_BACK, VK_DELETE, VK_DOWN, VK_END, VK_ESCAPE, VK_HOME, VK_LEFT, VK_NEXT,
    VK_PRIOR, VK_RETURN, VK_RIGHT, VK_TAB, VK_UP,
};
use windows::Win32::UI::Shell::{
    Shell_NotifyIconW, NIF_ICON, NIF_INFO, NIF_MESSAGE, NIF_SHOWTIP, NIF_TIP, NIIF_WARNING, NIM_ADD, NIM_DELETE,
    NIM_MODIFY, NIM_SETVERSION, NIN_SELECT, NOTIFYICONDATAW, NOTIFYICON_VERSION_4,
};
use windows::Win32::UI::WindowsAndMessaging::*;

use net::{Cmd, Live, Snapshot, DAYS};
use ui::{Act, Tab, View};

const CLASS: PCWSTR = w!("NetmonPixelWnd");
const TIMER_ID: usize = 1;
const TIMER_SLOW: usize = 2;
/// While hidden with a data cap set, usage is checked this often.
const SLOW_EVERY_MS: u32 = 300_000;
const HOTKEY_ID: i32 = 1;
const WM_TRAY: u32 = WM_APP + 2;
const WM_MOUSELEAVE: u32 = 0x02A3;
const NIN_KEYSELECT: u32 = NIN_SELECT + 1;
const MENU_SHOW: usize = 1;
const MENU_MINI: usize = 2;
const MENU_PIN: usize = 3;
const MENU_QUIT: usize = 4;
const MENU_EXPORT: usize = 5;
const GUID_CONSOLE_DISPLAY_STATE: GUID = GUID::from_u128(0x6fe69556_704a_47a0_8f24_c28d936fda47);

enum Fx {
    Place(i32, i32, i32, i32),
    Minimize,
    Close,
    Top(bool),
    Show,
    Hide,
    Opacity(u8),
    Reveal(std::path::PathBuf),
    TrayMenu { x: i32, y: i32, visible: bool, pinned: bool, mini: bool },
}

struct App {
    hwnd: HWND,
    ui: ui::Ui,
    snap: Snapshot,
    live: Live,
    canvas: gfx::Canvas,
    screen: Vec<u32>,
    /// Next paint must redraw and refresh the whole screen buffer.
    full_paint: std::cell::Cell<bool>,
    /// Otherwise only these logical row ranges changed.
    rows: Vec<(i32, i32)>,
    /// The logical frame currently on screen, to find the rows that change.
    shown: Vec<u32>,
    tx: Sender<Cmd>,
    inbox: Arc<Mutex<Option<Snapshot>>>,
    plans: plan::Plans,
    icon: HICON,
    taskbar_msg: u32,
    dpi: u32,
    timer: bool,
    slow: bool,
    active_sent: Option<bool>,
    minimized: bool,
    hidden: bool,
    display_on: bool,
    tracking: bool,
    pos: (i32, i32),
    /// Selection follows the connected network until the user picks one.
    auto_sel: bool,
    tray_hint: bool,
    tip_at: Option<Instant>,
    ticks: u32,
    apps_req: Option<(String, u32)>,
}

thread_local! {
    static APP: RefCell<Option<App>> = const { RefCell::new(None) };
}
fn lo(v: isize) -> i32 {
    (v & 0xffff) as u16 as i16 as i32
}
fn hi(v: isize) -> i32 {
    ((v >> 16) & 0xffff) as u16 as i16 as i32
}

fn work_area(hwnd: Option<HWND>) -> RECT {
    unsafe {
        let mon = match hwnd {
            Some(h) => MonitorFromWindow(h, MONITOR_DEFAULTTONEAREST),
            None => MonitorFromPoint(POINT::default(), MONITOR_DEFAULTTOPRIMARY),
        };
        let mut mi = MONITORINFO { cbSize: std::mem::size_of::<MONITORINFO>() as u32, ..Default::default() };
        let _ = GetMonitorInfoW(mon, &mut mi);
        mi.rcWork
    }
}

fn copy_wide(dst: &mut [u16], s: &str) {
    let mut n = 0;
    for (d, c) in dst.iter_mut().zip(s.encode_utf16()) {
        *d = c;
        n += 1;
    }
    let end = n.min(dst.len() - 1);
    dst[end] = 0;
}

impl App {
    fn px(&self) -> i32 {
        ((self.ui.zoom * self.dpi) / 96).max(1) as i32
    }

    fn size(&self) -> (i32, i32) {
        let p = self.px();
        (ui::W * p, self.ui.height() * p)
    }

    /// Repaint the whole window on the next paint. Needed only when the
    /// picture changes without the frame itself changing (scanlines on/off,
    /// a new size) or while hidden.
    fn invalidate_all(&self) {
        self.full_paint.set(true);
        unsafe {
            let _ = InvalidateRect(Some(self.hwnd), None, false);
        }
    }

    /// Draw the frame now and compare it with what is on screen, row by row:
    /// only rows that actually changed are upscaled and handed to Windows.
    /// Once a second that is usually just the speed readouts, graph, a value
    /// or two and the clock; a hover moves one highlight. Nothing is drawn
    /// while the window is hidden.
    fn invalidate(&mut self) {
        if !self.visible() || self.full_paint.get() {
            return self.invalidate_all();
        }
        let h = self.ui.height();
        self.canvas.resize(ui::W, h);
        ui::render(&mut self.canvas, &mut self.ui, &self.snap, &self.live, &self.plans);
        if self.shown.len() != self.canvas.px.len() {
            return self.invalidate_all();
        }
        let w = ui::W as usize;
        let (cur, shown) = (&self.canvas.px, &mut self.shown);
        let row = |y: usize| y * w..(y + 1) * w;
        let (mut y, rows) = (0, h as usize);
        let mut bands = Vec::new();
        while y < rows {
            if cur[row(y)] == shown[row(y)] {
                y += 1;
                continue;
            }
            let y0 = y;
            while y < rows && cur[row(y)] != shown[row(y)] {
                y += 1;
            }
            shown[y0 * w..y * w].copy_from_slice(&cur[y0 * w..y * w]);
            bands.push((y0 as i32, y as i32));
        }
        let px = self.px();
        for &(y0, y1) in &bands {
            let r = RECT { left: 0, top: y0 * px, right: ui::W * px, bottom: y1 * px };
            unsafe {
                let _ = InvalidateRect(Some(self.hwnd), Some(&r), false);
            }
        }
        self.rows.extend(bands);
    }

    fn window_rect(&self) -> RECT {
        let mut r = RECT::default();
        unsafe {
            let _ = GetWindowRect(self.hwnd, &mut r);
        }
        r
    }

    /// New window rectangle for the current size, keeping either the top or
    /// the bottom edge where it is, clamped to the monitor's work area.
    fn placement(&self, keep_bottom: bool) -> Fx {
        let (w, h) = self.size();
        let r = self.window_rect();
        let wa = work_area(Some(self.hwnd));
        let x = r.left.min(wa.right - w).max(wa.left);
        let y = if keep_bottom { r.bottom - h } else { r.top };
        let y = y.min(wa.bottom - h).max(wa.top);
        Fx::Place(x, y, w, h)
    }

    fn anchor_bottom(&self) -> bool {
        let r = self.window_rect();
        let wa = work_area(Some(self.hwnd));
        (r.top + r.bottom) / 2 > (wa.top + wa.bottom) / 2
    }

    fn visible(&self) -> bool {
        !self.minimized && !self.hidden
    }

    /// Start/stop the 1 s repaint timer, the hidden-cap check timer and the
    /// worker's own wakeups to match what is on screen.
    fn update_running(&mut self) {
        let run = self.visible() && self.display_on;
        unsafe {
            if run != self.timer {
                self.timer = run;
                if run {
                    SetCoalescableTimer(Some(self.hwnd), TIMER_ID, 1000, None, 100);
                    self.live.tick();
                    self.invalidate();
                } else {
                    let _ = KillTimer(Some(self.hwnd), TIMER_ID);
                }
            }
            let slow = !run && self.plans.any_limit();
            if slow != self.slow {
                self.slow = slow;
                if slow {
                    SetCoalescableTimer(Some(self.hwnd), TIMER_SLOW, SLOW_EVERY_MS, None, 30_000);
                } else {
                    let _ = KillTimer(Some(self.hwnd), TIMER_SLOW);
                }
            }
        }
        if self.active_sent != Some(run) {
            self.active_sent = Some(run);
            let _ = self.tx.send(Cmd::Active(run));
        }
    }

    // ------------------------------------------------------------ tray ----

    fn tray_data(&self) -> NOTIFYICONDATAW {
        NOTIFYICONDATAW {
            cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: self.hwnd,
            uID: 1,
            ..Default::default()
        }
    }

    fn tray_add(&self) {
        let mut d = self.tray_data();
        d.uFlags = NIF_ICON | NIF_MESSAGE | NIF_TIP | NIF_SHOWTIP;
        d.uCallbackMessage = WM_TRAY;
        d.hIcon = self.icon;
        copy_wide(&mut d.szTip, "NETMON");
        unsafe {
            let _ = Shell_NotifyIconW(NIM_ADD, &d);
            d.Anonymous.uVersion = NOTIFYICON_VERSION_4;
            let _ = Shell_NotifyIconW(NIM_SETVERSION, &d);
        }
    }

    fn tray_tip(&mut self) {
        if self.tip_at.is_some_and(|t| t.elapsed().as_millis() < 1500) {
            return;
        }
        self.tip_at = Some(Instant::now());
        if !self.timer {
            self.live.poll();
        }
        let mut d = self.tray_data();
        d.uFlags = NIF_TIP | NIF_SHOWTIP;
        copy_wide(&mut d.szTip, &ui::tray_tip(&self.snap, &self.live, &self.plans));
        unsafe {
            let _ = Shell_NotifyIconW(NIM_MODIFY, &d);
        }
    }

    fn tray_balloon(&self, title: &str, text: &str) {
        let mut d = self.tray_data();
        d.uFlags = NIF_INFO;
        d.dwInfoFlags = NIIF_WARNING;
        copy_wide(&mut d.szInfoTitle, title);
        copy_wide(&mut d.szInfo, text);
        unsafe {
            let _ = Shell_NotifyIconW(NIM_MODIFY, &d);
        }
    }

    fn tray_remove(&self) {
        let d = self.tray_data();
        unsafe {
            let _ = Shell_NotifyIconW(NIM_DELETE, &d);
        }
    }

    fn hide_to_tray(&mut self, fx: &mut Vec<Fx>) {
        fx.push(Fx::Hide);
        if !self.tray_hint {
            self.tray_hint = true;
            self.tray_balloon(
                "NETMON is still running",
                "It's in the tray now. Click the icon or press Ctrl+Alt+N to bring it back. Quit from the tray menu or with Q.",
            );
        }
    }

    fn toggle(&mut self, fx: &mut Vec<Fx>) {
        let front = unsafe { GetForegroundWindow() } == self.hwnd;
        if !self.visible() || !front {
            fx.push(Fx::Show);
        } else {
            fx.push(Fx::Hide);
        }
    }

    // ------------------------------------------------------- data caps ----

    /// Raise a notification the first time a network passes 80 % or 100 % of
    /// its cap in a cycle.
    fn check_caps(&mut self) {
        if !self.plans.any_limit() || self.snap.nets.is_empty() {
            return;
        }
        let capped: Vec<(String, plan::Plan)> = self.plans.with_limits().map(|(i, p)| (i.clone(), *p)).collect();
        let mut msgs = Vec::new();
        for (id, p) in capped {
            let Some(n) = self.snap.nets.iter().find(|n| n.id() == id && n.loaded) else { continue };
            let d = ui::eff_days(n, &self.snap, &self.live);
            let (used, cycle) = plan::used(&p, n, &d, &self.snap.labels);
            let lvl = plan::level(used, p.limit);
            if self.plans.raise(&id, cycle, lvl) {
                msgs.push((n.name.clone(), lvl, used, p));
            }
        }
        if msgs.is_empty() {
            return;
        }
        self.plans.save();
        for (name, lvl, used, p) in msgs {
            let per = if p.period == plan::Period::Day { "daily" } else { "monthly" };
            let title = if lvl >= 2 { "Data cap reached" } else { "Data cap at 80%" };
            let text = format!(
                "{} has used {} of its {} {} cap ({}%).",
                ui::trunc(&name, 40),
                ui::bytes(used),
                ui::limit_str(p.limit),
                per,
                used * 100 / p.limit.max(1)
            );
            self.tray_balloon(title, &text);
        }
    }

    // -------------------------------------------------------- snapshot ----

    fn take_snapshot(&mut self) {
        let Some(s) = self.inbox.lock().ok().and_then(|mut g| g.take()) else { return };
        let old = self.snap.current.as_ref().map(|c| c.id());
        let new = s.current.as_ref().map(|c| c.id());
        self.live.set_luid(s.current.as_ref().map_or(0, |c| c.luid));
        if old != new {
            self.live.reset_session();
        }
        if s.usage_seq != self.snap.usage_seq {
            self.live.on_snapshot();
        }
        self.snap = s;
        if self.auto_sel || self.ui.sel.is_none() {
            self.ui.sel = self.order().first().map(|&i| self.snap.nets[i].id());
        }
        if let (Some(a), Some(r)) = (&self.snap.apps, &self.apps_req) {
            if &a.id == &r.0 && a.back == r.1 {
                self.apps_req = None;
            }
        }
        self.ensure_apps();
        if !self.snap.busy {
            self.check_caps();
        }
        self.invalidate();
    }

    /// Ask the worker for per-app usage when the APPS tab needs it.
    fn ensure_apps(&mut self) {
        if self.ui.mini || self.ui.view != View::Detail || self.ui.tab != Tab::Apps {
            return;
        }
        let Some(id) = self.ui.sel.clone() else { return };
        let back = ui::apps_back(&self.snap, &self.plans, &id, self.ui.period);
        let have = self.snap.apps.as_ref().is_some_and(|a| a.id == id && a.back == back);
        let asked = self.apps_req.as_ref().is_some_and(|r| r.0 == id && r.1 == back);
        if !have && !asked {
            self.apps_req = Some((id.clone(), back));
            let _ = self.tx.send(Cmd::Apps(id, back));
        }
    }

    fn paint(&mut self) {
        let lh = self.ui.height();
        let px = self.px() as usize;
        let (w, h) = (ui::W as usize * px, lh as usize * px);
        let full = self.full_paint.replace(false)
            || self.screen.len() != w * h
            || self.shown.len() != (ui::W * lh) as usize;
        if full {
            self.canvas.resize(ui::W, lh);
            ui::render(&mut self.canvas, &mut self.ui, &self.snap, &self.live, &self.plans);
            gfx::upscale(&self.canvas, px, self.ui.scan, &mut self.screen);
            self.shown.clear();
            self.shown.extend_from_slice(&self.canvas.px);
        } else {
            // The frame was drawn when it was invalidated; bring just the
            // rows that changed up to screen size.
            for &(y0, y1) in &self.rows {
                gfx::upscale_rows(&self.canvas, px, self.ui.scan, &mut self.screen, y0, y1);
            }
        }
        self.rows.clear();
        unsafe {
            let mut ps = PAINTSTRUCT::default();
            let hdc = BeginPaint(self.hwnd, &mut ps);
            // Copy only the rows being painted.
            let top = (ps.rcPaint.top.max(0) as usize).min(h);
            let bottom = (ps.rcPaint.bottom.max(0) as usize).min(h);
            if bottom > top {
                let n = bottom - top;
                let bmi = BITMAPINFO {
                    bmiHeader: BITMAPINFOHEADER {
                        biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                        biWidth: w as i32,
                        biHeight: -(n as i32),
                        biPlanes: 1,
                        biBitCount: 32,
                        biCompression: BI_RGB.0,
                        ..Default::default()
                    },
                    ..Default::default()
                };
                let bits = self.screen[top * w..].as_ptr() as *const c_void;
                SetDIBitsToDevice(hdc, 0, top as i32, w as u32, n as u32, 0, 0, 0, n as u32, bits, &bmi, DIB_RGB_COLORS);
            }
            let _ = EndPaint(self.hwnd, &ps);
        }
    }

    fn logical(&self, lp: LPARAM) -> (i32, i32) {
        let p = self.px();
        (lo(lp.0) / p, hi(lp.0) / p)
    }

    // ----------------------------------------------------------- input ----

    /// Networks as listed right now.
    fn order(&self) -> Vec<usize> {
        ui::order(&self.snap, &self.plans, self.ui.show_hidden)
    }

    /// Hide the selected network, or show it again.
    fn toggle_hide(&mut self) {
        let Some(id) = self.ui.sel.clone() else { return };
        let before = self.order();
        let pos = before.iter().position(|&i| self.snap.nets[i].id() == id);
        let hidden = self.plans.toggle_hidden(&id);
        self.plans.save();
        if hidden {
            self.ui.notify("HIDDEN · V LISTS HIDDEN NETWORKS");
            if !self.ui.show_hidden {
                // Out of the list now: select its neighbour instead.
                self.ui.view = View::Main;
                self.auto_sel = false;
                let after = self.order();
                let next = pos.map(|p| p.min(after.len().saturating_sub(1)));
                self.ui.sel = next.and_then(|p| after.get(p)).map(|&i| self.snap.nets[i].id());
            }
        } else {
            self.ui.notify("SHOWN IN THE LIST AGAIN");
        }
    }

    fn toggle_show_hidden(&mut self) {
        self.ui.show_hidden = !self.ui.show_hidden;
        let order = self.order();
        let listed = self.ui.sel.as_ref().is_some_and(|s| order.iter().any(|&i| &self.snap.nets[i].id() == s));
        if !listed {
            self.ui.view = View::Main;
            self.ui.sel = order.first().map(|&i| self.snap.nets[i].id());
        }
        if self.plans.hidden_count() == 0 {
            self.ui.notify("NO HIDDEN NETWORKS · DEL HIDES ONE");
        }
    }

    fn export(&mut self, fx: &mut Vec<Fx>) {
        if !self.timer {
            self.live.poll();
        }
        match export::write(&self.snap, &self.live, &self.plans) {
            Ok((path, rows)) => {
                self.ui.notify(format!("SAVED {rows} ROWS TO DOWNLOADS"));
                fx.push(Fx::Reveal(path));
            }
            Err(e) => self.ui.notify(e),
        }
    }

    fn move_sel(&mut self, delta: i32) {
        self.auto_sel = false;
        let order = self.order();
        if order.is_empty() {
            return;
        }
        let cur = self.ui.sel.as_ref().and_then(|s| order.iter().position(|&i| &self.snap.nets[i].id() == s));
        let idx = match cur {
            Some(c) => (c as i32 + delta).clamp(0, order.len() as i32 - 1) as usize,
            None => 0,
        };
        self.ui.sel = Some(self.snap.nets[order[idx]].id());
        if idx < self.ui.scroll {
            self.ui.scroll = idx;
        } else if idx >= self.ui.scroll + ui::ROWS {
            self.ui.scroll = idx + 1 - ui::ROWS;
        }
    }

    fn open_selected(&mut self) {
        if self.ui.sel.is_none() {
            self.move_sel(0);
        }
        if self.ui.sel.is_some() {
            self.ui.view = View::Detail;
            self.ui.day = DAYS - 1;
            self.ui.month = 11;
        }
    }

    fn open_editor(&mut self) {
        let Some(id) = self.ui.sel.clone() else { return };
        let Some(n) = self.snap.nets.iter().find(|n| n.id() == id) else { return };
        self.ui.help = false;
        self.ui.editor = Some(ui::Editor::new(&id, &n.name, self.plans.get(&id)));
    }

    fn editor_save(&mut self) {
        if let Some(ed) = self.ui.editor.take() {
            self.plans.set(&ed.id, ed.plan());
            self.plans.save();
            self.update_running();
            self.check_caps();
        }
    }

    fn editor_remove(&mut self) {
        if let Some(ed) = self.ui.editor.take() {
            self.plans.remove(&ed.id);
            self.plans.save();
            self.update_running();
        }
    }

    fn toggle_mini(&mut self, fx: &mut Vec<Fx>) {
        let keep_bottom = self.anchor_bottom();
        self.ui.mini = !self.ui.mini;
        self.ui.help = false;
        self.ui.editor = None;
        fx.push(self.placement(keep_bottom));
        fx.push(Fx::Opacity(self.ui.alpha()));
    }

    fn set_zoom(&mut self, z: u32, fx: &mut Vec<Fx>) {
        let z = z.clamp(1, 6);
        if z != self.ui.zoom {
            let keep_bottom = self.anchor_bottom();
            self.ui.zoom = z;
            fx.push(self.placement(keep_bottom));
        }
    }

    fn step(&mut self, d: i32) {
        match self.ui.tab {
            Tab::Days => self.ui.day = (self.ui.day as i32 + d).clamp(0, DAYS as i32 - 1) as usize,
            Tab::Months => self.ui.month = (self.ui.month as i32 + d).clamp(0, 11) as usize,
            Tab::Apps => self.ui.period = (self.ui.period as i32 + d).rem_euclid(ui::PERIODS.len() as i32) as usize,
        }
    }

    fn act(&mut self, a: Act, fx: &mut Vec<Fx>) {
        match a {
            Act::Close => {
                if self.ui.close_to_tray {
                    self.hide_to_tray(fx);
                } else {
                    fx.push(Fx::Close);
                }
            }
            Act::Minimize => fx.push(Fx::Minimize),
            Act::Pin => {
                self.ui.pinned = !self.ui.pinned;
                fx.push(Fx::Top(self.ui.pinned));
            }
            Act::Mini => self.toggle_mini(fx),
            Act::Help => self.ui.help = !self.ui.help,
            Act::Back => self.ui.view = View::Main,
            Act::Open(i) => {
                if let Some(n) = self.snap.nets.get(i) {
                    self.auto_sel = false;
                    self.ui.sel = Some(n.id());
                    self.ui.view = View::Detail;
                    self.ui.day = DAYS - 1;
                    self.ui.month = 11;
                }
            }
            Act::Day(i) => self.ui.day = i.min(DAYS - 1),
            Act::Month(i) => self.ui.month = i.min(11),
            Act::Tab(t) => self.ui.tab = t,
            Act::Plan => self.open_editor(),
            Act::Period(d) => self.ui.period = (self.ui.period as i32 + d as i32).rem_euclid(ui::PERIODS.len() as i32) as usize,
            Act::EdSel(i) => {
                if let Some(ed) = self.ui.editor.as_mut() {
                    ed.field = i;
                }
            }
            Act::EdAdj(i, d) => {
                if let Some(ed) = self.ui.editor.as_mut() {
                    ed.field = i;
                    ed.adjust(i, d);
                }
            }
            Act::EdSave => self.editor_save(),
            Act::EdRemove => self.editor_remove(),
            Act::EdCancel => self.ui.editor = None,
            Act::Hide => self.toggle_hide(),
            Act::Key(c) => self.chr(c, fx),
        }
    }

    fn chr(&mut self, c: char, fx: &mut Vec<Fx>) {
        if self.ui.editor.is_some() {
            return;
        }
        match c.to_ascii_lowercase() {
            'q' => fx.push(Fx::Close),
            'c' => self.toggle_mini(fx),
            'p' => self.act(Act::Pin, fx),
            't' => self.ui.theme = (self.ui.theme + 1) % ui::THEMES.len(),
            's' => {
                // Same frame, different picture: needs a full repaint.
                self.ui.scan = !self.ui.scan;
                self.invalidate_all();
            }
            'h' | '?' => self.ui.help = !self.ui.help && !self.ui.mini,
            'l' if !self.ui.mini => self.open_editor(),
            'm' => self.plans.default_day = self.plans.default_day % 28 + 1,
            'x' => self.ui.close_to_tray = !self.ui.close_to_tray,
            'v' if !self.ui.mini => self.toggle_show_hidden(),
            ui::KEY_HIDE if !self.ui.mini => self.toggle_hide(),
            'e' => self.export(fx),
            'o' => {
                let o = self.ui.next_opacity();
                fx.push(Fx::Opacity(o));
                self.ui.notify(format!("OPACITY {o}%"));
            }
            'r' => {
                let _ = self.tx.send(Cmd::Full);
            }
            '1' if self.ui.view == View::Detail => self.ui.tab = Tab::Days,
            '2' if self.ui.view == View::Detail => self.ui.tab = Tab::Months,
            '3' if self.ui.view == View::Detail => self.ui.tab = Tab::Apps,
            '+' | '=' => self.set_zoom(self.ui.zoom + 1, fx),
            '-' | '_' => self.set_zoom(self.ui.zoom.saturating_sub(1), fx),
            'z' => self.set_zoom(self.ui.zoom % 4 + 1, fx),
            _ => {}
        }
    }

    fn key(&mut self, vk: VIRTUAL_KEY, fx: &mut Vec<Fx>) {
        if let Some(ed) = self.ui.editor.as_mut() {
            match vk {
                VK_UP => ed.field = (ed.field + 2) % 3,
                VK_DOWN | VK_TAB => ed.field = (ed.field + 1) % 3,
                VK_LEFT => ed.adjust(ed.field, -1),
                VK_RIGHT => ed.adjust(ed.field, 1),
                VK_RETURN => self.editor_save(),
                VK_ESCAPE => self.ui.editor = None,
                VK_DELETE => self.editor_remove(),
                _ => {}
            }
            return;
        }
        if self.ui.help {
            if vk == VK_ESCAPE || vk == VK_RETURN {
                self.ui.help = false;
            }
            return;
        }
        if self.ui.mini {
            if vk == VK_RETURN {
                self.toggle_mini(fx);
            }
            return;
        }
        match self.ui.view {
            View::Main => match vk {
                VK_UP => self.move_sel(-1),
                VK_DOWN => self.move_sel(1),
                VK_PRIOR => self.move_sel(-(ui::ROWS as i32)),
                VK_NEXT => self.move_sel(ui::ROWS as i32),
                VK_HOME => self.move_sel(-10_000),
                VK_END => self.move_sel(10_000),
                VK_RETURN | VK_RIGHT => self.open_selected(),
                VK_DELETE => self.toggle_hide(),
                _ => {}
            },
            View::Detail => match vk {
                VK_ESCAPE | VK_BACK => self.ui.view = View::Main,
                VK_TAB => {
                    self.ui.tab = match self.ui.tab {
                        Tab::Days => Tab::Months,
                        Tab::Months => Tab::Apps,
                        Tab::Apps => Tab::Days,
                    }
                }
                VK_LEFT => self.step(-1),
                VK_RIGHT => self.step(1),
                VK_HOME => self.step(-100),
                VK_END => self.step(100),
                VK_UP => self.move_sel(-1),
                VK_DOWN => self.move_sel(1),
                VK_DELETE => self.toggle_hide(),
                _ => {}
            },
        }
    }

    fn handle(&mut self, msg: u32, wp: WPARAM, lp: LPARAM, fx: &mut Vec<Fx>) -> Option<LRESULT> {
        if msg == self.taskbar_msg && msg != 0 {
            self.tray_add();
            return Some(LRESULT(0));
        }
        match msg {
            WM_PAINT => {
                self.paint();
                Some(LRESULT(0))
            }
            WM_ERASEBKGND => Some(LRESULT(1)),
            WM_TIMER => {
                match wp.0 {
                    TIMER_ID => {
                        self.live.tick();
                        self.ui.blink = !self.ui.blink;
                        self.ticks = self.ticks.wrapping_add(1);
                        if self.ticks % 60 == 0 {
                            self.check_caps();
                        }
                        self.invalidate();
                    }
                    TIMER_SLOW => {
                        self.live.poll();
                        if net::local_midnight() != self.snap.day0 {
                            let _ = self.tx.send(Cmd::Usage);
                        } else {
                            self.check_caps();
                        }
                    }
                    _ => {}
                }
                Some(LRESULT(0))
            }
            net::WM_SNAPSHOT => {
                self.take_snapshot();
                Some(LRESULT(0))
            }
            WM_TRAY => {
                match (lp.0 & 0xffff) as u32 {
                    NIN_SELECT | NIN_KEYSELECT => self.toggle(fx),
                    WM_CONTEXTMENU => fx.push(Fx::TrayMenu {
                        x: lo(wp.0 as isize),
                        y: hi(wp.0 as isize),
                        visible: self.visible(),
                        pinned: self.ui.pinned,
                        mini: self.ui.mini,
                    }),
                    WM_MOUSEMOVE => self.tray_tip(),
                    _ => {}
                }
                Some(LRESULT(0))
            }
            WM_HOTKEY => {
                self.toggle(fx);
                Some(LRESULT(0))
            }
            WM_COMMAND => {
                match wp.0 & 0xffff {
                    MENU_SHOW => {
                        if self.visible() {
                            fx.push(Fx::Hide);
                        } else {
                            fx.push(Fx::Show);
                        }
                    }
                    MENU_MINI => {
                        self.toggle_mini(fx);
                        if !self.visible() {
                            fx.push(Fx::Show);
                        }
                    }
                    MENU_PIN => self.act(Act::Pin, fx),
                    MENU_EXPORT => self.export(fx),
                    MENU_QUIT => fx.push(Fx::Close),
                    _ => return None,
                }
                Some(LRESULT(0))
            }
            WM_SHOWWINDOW => {
                self.hidden = wp.0 == 0;
                self.update_running();
                None
            }
            WM_NCHITTEST => {
                let r = self.window_rect();
                let p = self.px();
                let (x, y) = ((lo(lp.0) - r.left) / p, (hi(lp.0) - r.top) / p);
                let caption = y < ui::TITLE_H && self.ui.hit(x, y).is_none();
                Some(LRESULT(if caption { HTCAPTION } else { HTCLIENT } as isize))
            }
            WM_MOUSEMOVE => {
                if !self.tracking {
                    let mut t = TRACKMOUSEEVENT {
                        cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32,
                        dwFlags: TME_LEAVE,
                        hwndTrack: self.hwnd,
                        dwHoverTime: 0,
                    };
                    unsafe {
                        let _ = TrackMouseEvent(&mut t);
                    }
                    self.tracking = true;
                }
                let p = self.logical(lp);
                if self.ui.mouse != Some(p) {
                    let before = self.ui.hover();
                    self.ui.mouse = Some(p);
                    let now = self.ui.hover();
                    if self.ui.view == View::Detail && !self.ui.help && self.ui.editor.is_none() {
                        match now {
                            Some(Act::Day(i)) => self.ui.day = i,
                            Some(Act::Month(i)) => self.ui.month = i,
                            _ => {}
                        }
                    }
                    if before != now {
                        self.invalidate();
                    }
                }
                Some(LRESULT(0))
            }
            WM_MOUSELEAVE => {
                self.tracking = false;
                self.ui.mouse = None;
                self.invalidate();
                Some(LRESULT(0))
            }
            WM_LBUTTONDOWN => {
                let p = self.logical(lp);
                self.ui.mouse = Some(p);
                let hit = self.ui.hit(p.0, p.1);
                if self.ui.help {
                    match hit {
                        Some(Act::Key(c)) => {
                            if !matches!(c, 't' | 's' | 'z' | 'p' | 'm' | 'x' | 'o' | 'v') {
                                self.ui.help = false;
                            }
                            if c == 'l' {
                                self.open_editor();
                            } else {
                                self.chr(c, fx);
                            }
                            if c == 'h' {
                                self.ui.help = false;
                            }
                        }
                        Some(a) => self.act(a, fx),
                        None => self.ui.help = false,
                    }
                } else if let Some(a) = hit {
                    self.act(a, fx);
                } else if self.ui.editor.is_some() && p.1 >= ui::TITLE_H {
                    // clicks outside the editor's controls do nothing
                }
                self.ensure_apps();
                self.invalidate();
                Some(LRESULT(0))
            }
            WM_MOUSEWHEEL => {
                let d = if hi(wp.0 as isize) > 0 { -1 } else { 1 };
                if !self.ui.mini && !self.ui.help && self.ui.editor.is_none() {
                    match self.ui.view {
                        View::Main => {
                            let n = self.order().len().saturating_sub(ui::ROWS);
                            self.ui.scroll = (self.ui.scroll as i32 + d).clamp(0, n as i32) as usize;
                        }
                        View::Detail if self.ui.tab != Tab::Apps => self.step(-d),
                        View::Detail => {}
                    }
                    self.invalidate();
                }
                Some(LRESULT(0))
            }
            WM_KEYDOWN => {
                self.key(VIRTUAL_KEY(wp.0 as u16), fx);
                self.ensure_apps();
                self.invalidate();
                Some(LRESULT(0))
            }
            WM_CHAR => {
                if let Some(c) = char::from_u32(wp.0 as u32).filter(|c| !c.is_control()) {
                    self.chr(c, fx);
                    self.ensure_apps();
                    self.invalidate();
                }
                Some(LRESULT(0))
            }
            WM_SETCURSOR => {
                if (lp.0 & 0xffff) as u32 == HTCLIENT {
                    let hand = self.ui.hover().is_some();
                    unsafe {
                        let cur = LoadCursorW(None, if hand { IDC_HAND } else { IDC_ARROW }).ok();
                        SetCursor(cur);
                    }
                    return Some(LRESULT(1));
                }
                None
            }
            WM_SIZE => {
                let m = wp.0 as u32 == SIZE_MINIMIZED;
                if m != self.minimized {
                    self.minimized = m;
                    self.update_running();
                }
                None
            }
            WM_MOVE => {
                if self.visible() && !unsafe { IsIconic(self.hwnd) }.as_bool() {
                    let r = self.window_rect();
                    self.pos = (r.left, r.top);
                }
                None
            }
            WM_DPICHANGED => {
                self.dpi = (hi(wp.0 as isize) as u32).max(48);
                let r = unsafe { &*(lp.0 as *const RECT) };
                let (w, h) = self.size();
                fx.push(Fx::Place(r.left, r.top, w, h));
                Some(LRESULT(0))
            }
            WM_POWERBROADCAST => {
                if wp.0 as u32 == PBT_POWERSETTINGCHANGE && lp.0 != 0 {
                    let s = unsafe { &*(lp.0 as *const POWERBROADCAST_SETTING) };
                    if s.PowerSetting == GUID_CONSOLE_DISPLAY_STATE {
                        self.display_on = s.Data[0] != 0;
                        self.update_running();
                    }
                }
                Some(LRESULT(1))
            }
            WM_DESTROY => {
                settings::Settings {
                    x: Some(self.pos.0),
                    y: Some(self.pos.1),
                    zoom: self.ui.zoom,
                    theme: self.ui.theme,
                    scan: self.ui.scan,
                    pin: self.ui.pinned,
                    mini: self.ui.mini,
                    close_to_tray: self.ui.close_to_tray,
                    cycle_day: self.plans.default_day,
                    tray_hint: self.tray_hint,
                    opacity: self.ui.opacity,
                    opacity_mini: self.ui.opacity_mini,
                }
                .save();
                if !self.snap.busy && !self.snap.nets.is_empty() {
                    net::save_cache(&self.snap);
                }
                self.tray_remove();
                unsafe {
                    let _ = UnregisterHotKey(Some(self.hwnd), HOTKEY_ID);
                }
                let _ = self.tx.send(Cmd::Quit);
                unsafe { PostQuitMessage(0) };
                Some(LRESULT(0))
            }
            _ => None,
        }
    }
}

fn tray_menu(hwnd: HWND, x: i32, y: i32, visible: bool, pinned: bool, mini: bool) {
    unsafe {
        let Ok(menu) = CreatePopupMenu() else { return };
        let check = |on: bool| if on { MF_STRING | MF_CHECKED } else { MF_STRING };
        let _ = AppendMenuW(menu, MF_STRING, MENU_SHOW, if visible { w!("Hide NETMON") } else { w!("Show NETMON") });
        let _ = AppendMenuW(menu, check(mini), MENU_MINI, w!("Mini mode"));
        let _ = AppendMenuW(menu, check(pinned), MENU_PIN, w!("Pin on top"));
        let _ = AppendMenuW(menu, MF_STRING, MENU_EXPORT, w!("Export usage to CSV"));
        let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
        let _ = AppendMenuW(menu, MF_STRING, MENU_QUIT, w!("Quit NETMON"));
        let _ = SetForegroundWindow(hwnd);
        let cmd = TrackPopupMenu(menu, TPM_RETURNCMD | TPM_RIGHTBUTTON | TPM_BOTTOMALIGN, x, y, None, hwnd, None).0;
        let _ = PostMessageW(Some(hwnd), WM_NULL, WPARAM(0), LPARAM(0));
        let _ = DestroyMenu(menu);
        if cmd > 0 {
            let _ = PostMessageW(Some(hwnd), WM_COMMAND, WPARAM(cmd as usize), LPARAM(0));
        }
    }
}

extern "system" fn wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    let mut fx = Vec::new();
    // Win32 calls made while handling a message can re-enter this procedure,
    // so state is borrowed only for the handler and side effects run after.
    let r = APP.with(|cell| {
        let mut guard = cell.try_borrow_mut().ok()?;
        guard.as_mut()?.handle(msg, wp, lp, &mut fx)
    });
    for e in fx {
        unsafe {
            match e {
                Fx::Place(x, y, w, h) => {
                    let _ = SetWindowPos(hwnd, None, x, y, w, h, SWP_NOZORDER | SWP_NOACTIVATE);
                    let _ = InvalidateRect(Some(hwnd), None, false);
                }
                Fx::Minimize => {
                    let _ = ShowWindow(hwnd, SW_MINIMIZE);
                }
                Fx::Close => {
                    let _ = DestroyWindow(hwnd);
                }
                Fx::Top(on) => {
                    let after = if on { HWND_TOPMOST } else { HWND_NOTOPMOST };
                    let _ = SetWindowPos(hwnd, Some(after), 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE);
                }
                Fx::Show => {
                    let _ = ShowWindow(hwnd, if IsIconic(hwnd).as_bool() { SW_RESTORE } else { SW_SHOW });
                    let _ = SetForegroundWindow(hwnd);
                }
                Fx::Hide => {
                    let _ = ShowWindow(hwnd, SW_HIDE);
                }
                Fx::Opacity(o) => set_opacity(hwnd, o),
                Fx::Reveal(p) => export::reveal(&p),
                Fx::TrayMenu { x, y, visible, pinned, mini } => tray_menu(hwnd, x, y, visible, pinned, mini),
            }
        }
    }
    r.unwrap_or_else(|| unsafe { DefWindowProcW(hwnd, msg, wp, lp) })
}

/// See-through window. At 100 % the window is a plain opaque one again, so
/// the default costs exactly what it did before; below that Windows' own
/// compositor blends it, which needs no extra drawing from us.
fn set_opacity(hwnd: HWND, pct: u8) {
    unsafe {
        let ex = GetWindowLongPtrW(hwnd, GWL_EXSTYLE);
        let layered = ex & WS_EX_LAYERED.0 as isize != 0;
        if pct >= 100 {
            if layered {
                SetWindowLongPtrW(hwnd, GWL_EXSTYLE, ex & !(WS_EX_LAYERED.0 as isize));
                let _ = RedrawWindow(Some(hwnd), None, None, RDW_ERASE | RDW_INVALIDATE | RDW_FRAME | RDW_ALLCHILDREN);
            }
        } else {
            if !layered {
                SetWindowLongPtrW(hwnd, GWL_EXSTYLE, ex | WS_EX_LAYERED.0 as isize);
            }
            let alpha = (pct as u32 * 255 / 100) as u8;
            let _ = SetLayeredWindowAttributes(hwnd, COLORREF(0), alpha, LWA_ALPHA);
        }
    }
}

/// Opt the whole process into EcoQoS: Windows runs it on efficient cores at
/// low clock speeds. Our per-second work is microseconds, so it costs nothing.
fn eco_qos() {
    let state = PROCESS_POWER_THROTTLING_STATE {
        Version: PROCESS_POWER_THROTTLING_CURRENT_VERSION,
        ControlMask: PROCESS_POWER_THROTTLING_EXECUTION_SPEED,
        StateMask: PROCESS_POWER_THROTTLING_EXECUTION_SPEED,
    };
    unsafe {
        let _ = SetProcessInformation(
            GetCurrentProcess(),
            ProcessPowerThrottling,
            &state as *const _ as *const c_void,
            std::mem::size_of::<PROCESS_POWER_THROTTLING_STATE>() as u32,
        );
    }
}

/// The 16x16 pixel-art icon (also exported for the exe's icon resource).
fn icon_canvas() -> gfx::Canvas {
    let th = &ui::THEMES[0];
    let mut c = gfx::Canvas::new(16, 16);
    c.clear(th.bg);
    c.frame(0, 0, 16, 16, th.dim);
    c.glyph(2, 4, '↓', th.fg, 1);
    c.glyph(9, 3, '↑', th.acc, 1);
    c
}

/// Window and tray icon generated at runtime.
fn make_icon() -> HICON {
    let c = icon_canvas();
    let mut px = Vec::new();
    gfx::upscale(&c, 2, false, &mut px);
    for p in &mut px {
        *p |= 0xff00_0000;
    }
    let mask = [0u8; 128];
    unsafe {
        let color = CreateBitmap(32, 32, 1, 32, Some(px.as_ptr() as *const c_void));
        let mask = CreateBitmap(32, 32, 1, 1, Some(mask.as_ptr() as *const c_void));
        let info = ICONINFO { fIcon: BOOL(1), xHotspot: 0, yHotspot: 0, hbmMask: mask, hbmColor: color };
        CreateIconIndirect(&info).unwrap_or_default()
    }
}

fn run(start_hidden: bool) {
    unsafe {
        // One instance is enough: bring the existing window forward instead.
        if let Ok(h) = FindWindowW(CLASS, PCWSTR::null()) {
            if !h.is_invalid() {
                if !start_hidden {
                    let _ = ShowWindow(h, SW_RESTORE);
                    let _ = ShowWindow(h, SW_SHOW);
                    let _ = SetForegroundWindow(h);
                }
                return;
            }
        }
        eco_qos();
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);

        let st = settings::Settings::load();
        let hinst = GetModuleHandleW(PCWSTR::null()).unwrap_or_default();
        let icon = make_icon();
        let wc = WNDCLASSW {
            style: CS_DROPSHADOW,
            lpfnWndProc: Some(wndproc),
            hInstance: hinst.into(),
            hIcon: icon,
            hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
            lpszClassName: CLASS,
            ..Default::default()
        };
        RegisterClassW(&wc);
        let Ok(hwnd) = CreateWindowExW(
            WS_EX_APPWINDOW,
            CLASS,
            w!("NETMON"),
            WS_POPUP | WS_SYSMENU | WS_MINIMIZEBOX,
            0,
            0,
            100,
            100,
            None,
            None,
            Some(hinst.into()),
            None,
        ) else {
            return;
        };
        SendMessageW(hwnd, WM_SETICON, Some(WPARAM(ICON_SMALL as usize)), Some(LPARAM(icon.0 as isize)));
        SendMessageW(hwnd, WM_SETICON, Some(WPARAM(ICON_BIG as usize)), Some(LPARAM(icon.0 as isize)));

        let inbox = Arc::new(Mutex::new(None));
        let tx = net::spawn(hwnd.0 as isize, inbox.clone());
        let mut ui = ui::Ui::new(&st);
        ui.hotkey_ok = RegisterHotKey(Some(hwnd), HOTKEY_ID, MOD_CONTROL | MOD_ALT | MOD_NOREPEAT, 'N' as u32).is_ok();
        let app = App {
            hwnd,
            ui,
            snap: Snapshot::default(),
            live: Live::default(),
            canvas: gfx::Canvas::new(ui::W, ui::H_FULL),
            screen: Vec::new(),
            full_paint: std::cell::Cell::new(true),
            rows: Vec::new(),
            shown: Vec::new(),
            tx,
            inbox,
            plans: plan::Plans::load(st.cycle_day),
            icon,
            taskbar_msg: RegisterWindowMessageW(w!("TaskbarCreated")),
            dpi: GetDpiForWindow(hwnd).max(96),
            timer: false,
            slow: false,
            active_sent: None,
            minimized: false,
            hidden: start_hidden,
            display_on: true,
            tracking: false,
            pos: (0, 0),
            auto_sel: true,
            tray_hint: st.tray_hint || start_hidden,
            tip_at: None,
            ticks: 0,
            apps_req: None,
        };
        let (w, h) = app.size();
        let saved = match (st.x, st.y) {
            (Some(x), Some(y)) if !MonitorFromPoint(POINT { x: x + 24, y: y + 6 }, MONITOR_DEFAULTTONULL).is_invalid() => {
                Some((x, y))
            }
            _ => None,
        };
        let (x, y) = saved.unwrap_or_else(|| {
            let wa = work_area(None);
            (wa.right - w - 16, wa.bottom - h - 16)
        });
        app.tray_add();
        APP.with(|c| *c.borrow_mut() = Some(app));

        set_opacity(hwnd, if st.mini { st.opacity_mini } else { st.opacity });
        let after = if st.pin { HWND_TOPMOST } else { HWND_NOTOPMOST };
        let _ = SetWindowPos(hwnd, Some(after), x, y, w, h, SWP_NOACTIVATE);
        if !start_hidden {
            let _ = ShowWindow(hwnd, SW_SHOW);
        }
        APP.with(|c| {
            if let Some(a) = c.borrow_mut().as_mut() {
                a.pos = (x, y);
                a.update_running();
            }
        });
        let _ = RegisterPowerSettingNotification(HANDLE(hwnd.0), &GUID_CONSOLE_DISPLAY_STATE, DEVICE_NOTIFY_WINDOW_HANDLE);

        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
}

// ------------------------------------------------------------ snapshot ----
// `netmon.exe --snapshot <dir> [--demo]` renders every screen with real data
// to BMP files (and writes timings) without opening a window. `--demo`
// replaces network and app names with generic ones.

fn write_bmp(path: &Path, w: usize, h: usize, px: &[u32]) -> std::io::Result<()> {
    let size = 54 + w * h * 4;
    let mut b = Vec::with_capacity(size);
    b.extend_from_slice(b"BM");
    for v in [size as u32, 0, 54, 40] {
        b.extend_from_slice(&v.to_le_bytes());
    }
    b.extend_from_slice(&(w as i32).to_le_bytes());
    b.extend_from_slice(&(h as i32).to_le_bytes());
    b.extend_from_slice(&1u16.to_le_bytes());
    b.extend_from_slice(&32u16.to_le_bytes());
    for v in [0u32, (w * h * 4) as u32, 2835, 2835, 0, 0] {
        b.extend_from_slice(&v.to_le_bytes());
    }
    for y in (0..h).rev() {
        for p in &px[y * w..(y + 1) * w] {
            b.extend_from_slice(&p.to_le_bytes());
        }
    }
    std::fs::write(path, b)
}

/// Replace every network and app name with a generic one (for public screenshots).
fn anonymize(snap: &mut Snapshot) {
    const FAKE: [&str; 20] = [
        "HOME-FIBER-5G", "CAMPUS-WIFI", "Coffee_Guest", "PHONE-HOTSPOT", "Library Free WiFi",
        "OFFICE-5G", "Airport_Free", "Hotel-Guest", "Pixel_Hotspot", "Galaxy-A54",
        "TrainStation", "Studio-2.4G", "Guest-Network", "LAB-NET", "Cafe Corner",
        "MyRouter", "Bus_WiFi", "Gym-Members", "Mall_Free", "NETGEAR-42",
    ];
    const APPS: [&str; 10] = [
        "Web Browser", "Game Launcher", "AI Assistant", "Music Streaming", "Code Editor", "Video Calls",
        "Cloud Drive", "Windows (system)", "Chat App", "Photo Backup",
    ];
    let order = ui::order(snap, &plan::Plans::empty(1), true);
    let mut k = 0;
    for &i in &order {
        let n = &mut snap.nets[i];
        let fake = if n.kind == net::Kind::Wifi {
            k += 1;
            FAKE.get(k - 1).map(|s| s.to_string()).unwrap_or_else(|| format!("WIFI-{k}"))
        } else {
            "Ethernet".to_string()
        };
        if let Some(c) = snap.current.as_mut() {
            if c.profile == n.name && c.kind == n.kind {
                c.profile = fake.clone();
                c.ssid = fake.clone();
            }
        }
        n.name = fake;
    }
    if let Some(a) = snap.apps.as_mut() {
        for (i, e) in a.list.iter_mut().enumerate() {
            e.0 = APPS.get(i).map(|s| s.to_string()).unwrap_or_else(|| format!("App {}", i + 1));
        }
    }
}

fn snapshot(dir: &str, demo: bool) {
    use std::time::Duration;
    unsafe {
        let _ = windows::Win32::System::Com::CoInitializeEx(None, windows::Win32::System::Com::COINIT_MULTITHREADED);
    }
    let dir = Path::new(dir);
    let _ = std::fs::create_dir_all(dir);
    let mut wk = net::Worker::new(0, Arc::new(Mutex::new(None)));
    wk.full();
    let t = Instant::now();
    wk.usage();
    wk.log.push(format!("connected-only refresh: {} ms", t.elapsed().as_millis()));
    let t = Instant::now();
    wk.light();
    wk.log.push(format!("signal refresh: {} us", t.elapsed().as_micros()));
    let cur_id = wk.st.current.as_ref().map(|c| c.id());
    if let Some(id) = &cur_id {
        let t = Instant::now();
        let apps = wk.apps(id, DAYS as u32 - 1);
        wk.log.push(format!("apps (30 days): {} apps in {} ms", apps.list.len(), t.elapsed().as_millis()));
        wk.st.apps = Some(apps);
    }
    let mut snap = wk.st.clone();
    wk.log.push(format!(
        "history from {}, archive entries: {}",
        snap.history_start,
        snap.nets.iter().map(|n| n.archive.len()).sum::<usize>()
    ));
    if demo {
        anonymize(&mut snap);
        wk.log.retain(|l| !l.contains(" ms  "));
    }
    let icon = icon_canvas();
    let _ = write_bmp(&dir.join("icon16.bmp"), 16, 16, &icon.px);

    let mut live = Live::default();
    live.set_luid(snap.current.as_ref().map_or(0, |c| c.luid));
    live.on_snapshot();
    for _ in 0..16 {
        std::thread::sleep(Duration::from_millis(500));
        live.tick();
    }

    // A demo cap on the watched network, set so it sits in the warning zone.
    let mut plans = plan::Plans::empty(1);
    let mut ui = ui::Ui::new(&settings::Settings::default());
    ui.hotkey_ok = true;
    let order = ui::order(&snap, &plans, true);
    // Two quiet networks hidden, as someone tidying the list would.
    for &i in order.iter().rev().take(2) {
        plans.toggle_hidden(&snap.nets[i].id());
    }
    ui.sel = order.first().map(|&i| snap.nets[i].id());
    if let Some(&i) = order.first() {
        let n = &snap.nets[i];
        let p = plan::Plan { limit: 0, period: plan::Period::Month, cycle_day: 5 };
        let (used, _) = plan::used(&p, n, &n.days, &snap.labels);
        let limit = plan::LIMITS.iter().copied().find(|l| *l as f64 >= used as f64 * 1.15).unwrap_or(plan::LIMITS[27]);
        plans.set(&n.id(), plan::Plan { limit, ..p });
    }
    if let Some(&i) = order.get(1) {
        plans.set(&snap.nets[i].id(), plan::Plan { limit: plan::LIMITS[4], period: plan::Period::Day, cycle_day: 1 });
    }
    let sel_id = ui.sel.clone().unwrap_or_default();
    let back = ui::apps_back(&snap, &plans, &sel_id, 3);
    if let Some(a) = snap.apps.as_mut() {
        a.id = sel_id;
        a.back = back;
    }

    let t = Instant::now();
    let mut c = gfx::Canvas::new(ui::W, ui::H_FULL);
    let mut out = Vec::new();
    struct Shot {
        name: &'static str,
        view: View,
        tab: Tab,
        mini: bool,
        help: bool,
        editor: bool,
        theme: usize,
        all: bool,
    }
    let shots = [
        Shot { name: "main", view: View::Main, tab: Tab::Days, mini: false, help: false, editor: false, theme: 0, all: false },
        Shot { name: "detail", view: View::Detail, tab: Tab::Days, mini: false, help: false, editor: false, theme: 0, all: false },
        Shot { name: "months", view: View::Detail, tab: Tab::Months, mini: false, help: false, editor: false, theme: 0, all: false },
        Shot { name: "apps", view: View::Detail, tab: Tab::Apps, mini: false, help: false, editor: false, theme: 0, all: false },
        Shot { name: "cap", view: View::Detail, tab: Tab::Days, mini: false, help: false, editor: true, theme: 0, all: false },
        Shot { name: "main_all", view: View::Main, tab: Tab::Days, mini: false, help: false, editor: false, theme: 0, all: true },
        Shot { name: "help", view: View::Main, tab: Tab::Days, mini: false, help: true, editor: false, theme: 0, all: false },
        Shot { name: "mini", view: View::Main, tab: Tab::Days, mini: true, help: false, editor: false, theme: 0, all: false },
        Shot { name: "amber", view: View::Main, tab: Tab::Days, mini: false, help: false, editor: false, theme: 1, all: false },
        Shot { name: "ice_months", view: View::Detail, tab: Tab::Months, mini: false, help: false, editor: false, theme: 2, all: false },
    ];
    for s in shots {
        ui.view = s.view;
        ui.tab = s.tab;
        ui.mini = s.mini;
        ui.help = s.help;
        ui.theme = s.theme;
        ui.show_hidden = s.all;
        ui.scroll = if s.all { 99 } else { 0 };
        ui.day = DAYS - 1;
        ui.month = 11;
        ui.editor = if s.editor {
            let id = ui.sel.clone().unwrap_or_default();
            let name = snap.nets.iter().find(|n| n.id() == id).map(|n| n.name.clone()).unwrap_or_default();
            Some(ui::Editor::new(&id, &name, plans.get(&id)))
        } else {
            None
        };
        c.resize(ui::W, ui.height());
        ui::render(&mut c, &mut ui, &snap, &live, &plans);
        gfx::upscale(&c, 2, true, &mut out);
        let _ = write_bmp(&dir.join(format!("{}.bmp", s.name)), (c.w * 2) as usize, (c.h * 2) as usize, &out);
    }
    wk.log.push(format!("render+upscale 10 frames: {} us", t.elapsed().as_micros()));
    ui.view = View::Main;
    ui.mini = false;
    ui.help = false;
    ui.editor = None;
    c.resize(ui::W, ui::H_FULL);
    let t = Instant::now();
    for _ in 0..100 {
        ui::render(&mut c, &mut ui, &snap, &live, &plans);
    }
    let r = t.elapsed().as_micros() / 100;
    let t = Instant::now();
    for _ in 0..100 {
        gfx::upscale(&c, 2, true, &mut out);
    }
    wk.log.push(format!("main view: render {} us, upscale x2 {} us (per frame)", r, t.elapsed().as_micros() / 100));
    wk.log.push(format!("tray tip: {}", ui::tray_tip(&snap, &live, &plans).replace('\n', " | ")));
    let t = Instant::now();
    let (csv, rows) = export::csv(&snap, &live, &plans);
    let _ = std::fs::write(dir.join("usage.csv"), csv);
    wk.log.push(format!("csv: {rows} rows in {} us", t.elapsed().as_micros()));
    let _ = std::fs::write(dir.join("log.txt"), wk.log.join("\n"));
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    if let Some(i) = args.iter().position(|a| a == "--snapshot") {
        let dir = args.get(i + 1).filter(|a| !a.starts_with("--")).map(String::as_str);
        snapshot(dir.unwrap_or("netmon-snapshot"), args.iter().any(|a| a == "--demo"));
        return;
    }
    run(args.iter().any(|a| a == "--tray"));
}
