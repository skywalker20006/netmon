//! NETMON — a tiny pixel-terminal WiFi data usage monitor for Windows.
//!
//! Battery notes: no GPU, no framework, no polling loop. The window repaints
//! once a second on a coalescable timer while visible, stops completely when
//! minimised or when the display turns off, and the process opts into
//! Windows' EcoQoS ("efficiency mode").

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod font;
mod gfx;
mod net;
mod settings;
mod ui;

use std::cell::RefCell;
use std::ffi::c_void;
use std::path::Path;
use std::sync::mpsc::Sender;
use std::sync::{Arc, Mutex};

use windows::core::{w, BOOL, GUID, PCWSTR};
use windows::Win32::Foundation::{HANDLE, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    BeginPaint, CreateBitmap, EndPaint, GetMonitorInfoW, InvalidateRect, MonitorFromPoint, MonitorFromWindow,
    SetDIBitsToDevice, BITMAPINFO, BITMAPINFOHEADER, BI_RGB, DIB_RGB_COLORS, MONITORINFO, MONITOR_DEFAULTTONEAREST,
    MONITOR_DEFAULTTONULL, MONITOR_DEFAULTTOPRIMARY, PAINTSTRUCT,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Power::{RegisterPowerSettingNotification, POWERBROADCAST_SETTING};
use windows::Win32::System::Threading::{
    GetCurrentProcess, ProcessPowerThrottling, SetProcessInformation, PROCESS_POWER_THROTTLING_CURRENT_VERSION,
    PROCESS_POWER_THROTTLING_EXECUTION_SPEED, PROCESS_POWER_THROTTLING_STATE,
};
use windows::Win32::UI::HiDpi::{GetDpiForWindow, SetProcessDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    TrackMouseEvent, TME_LEAVE, TRACKMOUSEEVENT, VIRTUAL_KEY, VK_BACK, VK_DOWN, VK_END, VK_ESCAPE, VK_HOME, VK_LEFT,
    VK_NEXT, VK_PRIOR, VK_RETURN, VK_RIGHT, VK_UP,
};
use windows::Win32::UI::WindowsAndMessaging::*;

use net::{Cmd, Live, Snapshot, DAYS};
use ui::{Act, View};

const CLASS: PCWSTR = w!("NetmonPixelWnd");
const TIMER_ID: usize = 1;
const WM_MOUSELEAVE: u32 = 0x02A3;
const GUID_CONSOLE_DISPLAY_STATE: GUID = GUID::from_u128(0x6fe69556_704a_47a0_8f24_c28d936fda47);

enum Fx {
    Place(i32, i32, i32, i32),
    Minimize,
    Close,
    Top(bool),
}

struct App {
    hwnd: HWND,
    ui: ui::Ui,
    snap: Snapshot,
    live: Live,
    canvas: gfx::Canvas,
    screen: Vec<u32>,
    tx: Sender<Cmd>,
    inbox: Arc<Mutex<Option<Snapshot>>>,
    dpi: u32,
    timer: bool,
    minimized: bool,
    display_on: bool,
    tracking: bool,
    pos: (i32, i32),
    /// Selection follows the connected network until the user picks one.
    auto_sel: bool,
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

fn work_area(hwnd: Option<HWND>, pt: Option<POINT>) -> RECT {
    unsafe {
        let mon = match (hwnd, pt) {
            (Some(h), _) => MonitorFromWindow(h, MONITOR_DEFAULTTONEAREST),
            (None, Some(p)) => MonitorFromPoint(p, MONITOR_DEFAULTTONEAREST),
            _ => MonitorFromPoint(POINT::default(), MONITOR_DEFAULTTOPRIMARY),
        };
        let mut mi = MONITORINFO { cbSize: std::mem::size_of::<MONITORINFO>() as u32, ..Default::default() };
        let _ = GetMonitorInfoW(mon, &mut mi);
        mi.rcWork
    }
}

impl App {
    fn px(&self) -> i32 {
        ((self.ui.zoom * self.dpi) / 96).max(1) as i32
    }

    fn size(&self) -> (i32, i32) {
        let p = self.px();
        (ui::W * p, self.ui.height() * p)
    }

    fn invalidate(&self) {
        unsafe {
            let _ = InvalidateRect(Some(self.hwnd), None, false);
        }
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
        let wa = work_area(Some(self.hwnd), None);
        let x = r.left.min(wa.right - w).max(wa.left);
        let y = if keep_bottom { r.bottom - h } else { r.top };
        let y = y.min(wa.bottom - h).max(wa.top);
        Fx::Place(x, y, w, h)
    }

    fn anchor_bottom(&self) -> bool {
        let r = self.window_rect();
        let wa = work_area(Some(self.hwnd), None);
        (r.top + r.bottom) / 2 > (wa.top + wa.bottom) / 2
    }

    fn update_running(&mut self) {
        let run = !self.minimized && self.display_on;
        if run == self.timer {
            return;
        }
        self.timer = run;
        unsafe {
            if run {
                SetCoalescableTimer(Some(self.hwnd), TIMER_ID, 1000, None, 100);
                self.live.tick();
                self.invalidate();
            } else {
                let _ = KillTimer(Some(self.hwnd), TIMER_ID);
            }
        }
        let _ = self.tx.send(Cmd::Active(run));
    }

    fn take_snapshot(&mut self) {
        let Some(s) = self.inbox.lock().ok().and_then(|mut g| g.take()) else { return };
        let old_profile = self.snap.current.as_ref().map(|c| c.profile.clone());
        let new_profile = s.current.as_ref().map(|c| c.profile.clone());
        self.live.set_luid(s.current.as_ref().map_or(0, |c| c.luid));
        if old_profile != new_profile {
            self.live.reset_session();
        }
        if s.usage_seq != self.snap.usage_seq {
            self.live.on_snapshot();
        }
        self.snap = s;
        if self.auto_sel || self.ui.sel.is_none() {
            self.ui.sel = ui::order(&self.snap).first().map(|&i| self.snap.nets[i].name.clone());
        }
        self.invalidate();
    }

    fn paint(&mut self) {
        let h = self.ui.height();
        self.canvas.resize(ui::W, h);
        ui::render(&mut self.canvas, &mut self.ui, &self.snap, &self.live);
        let px = self.px() as usize;
        gfx::upscale(&self.canvas, px, self.ui.scan, &mut self.screen);
        let (w, h) = (ui::W as usize * px, h as usize * px);
        unsafe {
            let mut ps = PAINTSTRUCT::default();
            let hdc = BeginPaint(self.hwnd, &mut ps);
            let bmi = BITMAPINFO {
                bmiHeader: BITMAPINFOHEADER {
                    biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                    biWidth: w as i32,
                    biHeight: -(h as i32),
                    biPlanes: 1,
                    biBitCount: 32,
                    biCompression: BI_RGB.0,
                    ..Default::default()
                },
                ..Default::default()
            };
            SetDIBitsToDevice(hdc, 0, 0, w as u32, h as u32, 0, 0, 0, h as u32, self.screen.as_ptr() as *const c_void, &bmi, DIB_RGB_COLORS);
            let _ = EndPaint(self.hwnd, &ps);
        }
    }

    fn logical(&self, lp: LPARAM) -> (i32, i32) {
        let p = self.px();
        (lo(lp.0) / p, hi(lp.0) / p)
    }

    fn move_sel(&mut self, delta: i32) {
        self.auto_sel = false;
        let order = ui::order(&self.snap);
        if order.is_empty() {
            return;
        }
        let cur = self
            .ui
            .sel
            .as_ref()
            .and_then(|s| order.iter().position(|&i| &self.snap.nets[i].name == s));
        let idx = match cur {
            Some(c) => (c as i32 + delta).clamp(0, order.len() as i32 - 1) as usize,
            None => 0,
        };
        self.ui.sel = Some(self.snap.nets[order[idx]].name.clone());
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
        }
    }

    fn toggle_mini(&mut self, fx: &mut Vec<Fx>) {
        let keep_bottom = self.anchor_bottom();
        self.ui.mini = !self.ui.mini;
        self.ui.help = false;
        fx.push(self.placement(keep_bottom));
    }

    fn set_zoom(&mut self, z: u32, fx: &mut Vec<Fx>) {
        let z = z.clamp(1, 6);
        if z != self.ui.zoom {
            let keep_bottom = self.anchor_bottom();
            self.ui.zoom = z;
            fx.push(self.placement(keep_bottom));
        }
    }

    fn act(&mut self, a: Act, fx: &mut Vec<Fx>) {
        match a {
            Act::Close => fx.push(Fx::Close),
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
                    self.ui.sel = Some(n.name.clone());
                    self.ui.view = View::Detail;
                    self.ui.day = DAYS - 1;
                }
            }
            Act::Day(i) => self.ui.day = i.min(DAYS - 1),
            Act::Key(c) => self.chr(c, fx),
        }
    }

    fn chr(&mut self, c: char, fx: &mut Vec<Fx>) {
        match c.to_ascii_lowercase() {
            'q' => fx.push(Fx::Close),
            'c' | 'm' => self.toggle_mini(fx),
            'p' => self.act(Act::Pin, fx),
            't' => self.ui.theme = (self.ui.theme + 1) % ui::THEMES.len(),
            's' => self.ui.scan = !self.ui.scan,
            'h' | '?' => self.ui.help = !self.ui.help && !self.ui.mini,
            'r' => {
                let _ = self.tx.send(Cmd::Full);
            }
            '+' | '=' => self.set_zoom(self.ui.zoom + 1, fx),
            '-' | '_' => self.set_zoom(self.ui.zoom.saturating_sub(1), fx),
            'z' => self.set_zoom(self.ui.zoom % 4 + 1, fx),
            _ => {}
        }
    }

    fn key(&mut self, vk: VIRTUAL_KEY, fx: &mut Vec<Fx>) {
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
                _ => {}
            },
            View::Detail => match vk {
                VK_ESCAPE | VK_BACK => self.ui.view = View::Main,
                VK_LEFT => self.ui.day = self.ui.day.saturating_sub(1),
                VK_RIGHT => self.ui.day = (self.ui.day + 1).min(DAYS - 1),
                VK_HOME => self.ui.day = 0,
                VK_END => self.ui.day = DAYS - 1,
                VK_UP => self.move_sel(-1),
                VK_DOWN => self.move_sel(1),
                _ => {}
            },
        }
    }

    fn handle(&mut self, msg: u32, wp: WPARAM, lp: LPARAM, fx: &mut Vec<Fx>) -> Option<LRESULT> {
        match msg {
            WM_PAINT => {
                self.paint();
                Some(LRESULT(0))
            }
            WM_ERASEBKGND => Some(LRESULT(1)),
            WM_TIMER => {
                self.live.tick();
                self.ui.blink = !self.ui.blink;
                self.invalidate();
                Some(LRESULT(0))
            }
            net::WM_SNAPSHOT => {
                self.take_snapshot();
                Some(LRESULT(0))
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
                    if let (View::Detail, Some(Act::Day(i))) = (self.ui.view, now) {
                        if !self.ui.help {
                            self.ui.day = i;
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
                            if !matches!(c, 't' | 's' | 'z' | 'p') {
                                self.ui.help = false;
                            }
                            self.chr(c, fx);
                            if c == 'h' {
                                self.ui.help = false;
                            }
                        }
                        Some(a) => self.act(a, fx),
                        None => self.ui.help = false,
                    }
                } else if let Some(a) = hit {
                    self.act(a, fx);
                }
                self.invalidate();
                Some(LRESULT(0))
            }
            WM_MOUSEWHEEL => {
                let up = hi(wp.0 as isize) > 0;
                if !self.ui.mini && !self.ui.help {
                    match self.ui.view {
                        View::Main => {
                            let n = self.snap.nets.len().saturating_sub(ui::ROWS);
                            self.ui.scroll = if up { self.ui.scroll.saturating_sub(1) } else { (self.ui.scroll + 1).min(n) };
                        }
                        View::Detail => {
                            self.ui.day = if up { (self.ui.day + 1).min(DAYS - 1) } else { self.ui.day.saturating_sub(1) };
                        }
                    }
                    self.invalidate();
                }
                Some(LRESULT(0))
            }
            WM_KEYDOWN => {
                self.key(VIRTUAL_KEY(wp.0 as u16), fx);
                self.invalidate();
                Some(LRESULT(0))
            }
            WM_CHAR => {
                if let Some(c) = char::from_u32(wp.0 as u32).filter(|c| !c.is_control()) {
                    self.chr(c, fx);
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
                if !self.minimized && !unsafe { IsIconic(self.hwnd) }.as_bool() {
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
                }
                .save();
                if !self.snap.busy && !self.snap.nets.is_empty() {
                    net::save_cache(&self.snap);
                }
                let _ = self.tx.send(Cmd::Quit);
                unsafe { PostQuitMessage(0) };
                Some(LRESULT(0))
            }
            _ => None,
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
            }
        }
    }
    r.unwrap_or_else(|| unsafe { DefWindowProcW(hwnd, msg, wp, lp) })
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

/// Window icon generated at runtime.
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

fn run() {
    unsafe {
        // One instance is enough: bring the existing window forward instead.
        if let Ok(h) = FindWindowW(CLASS, PCWSTR::null()) {
            if !h.is_invalid() {
                let _ = ShowWindow(h, SW_RESTORE);
                let _ = SetForegroundWindow(h);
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
        let app = App {
            hwnd,
            ui: ui::Ui::new(&st),
            snap: Snapshot::default(),
            live: Live::default(),
            canvas: gfx::Canvas::new(ui::W, ui::H_FULL),
            screen: Vec::new(),
            tx,
            inbox,
            dpi: GetDpiForWindow(hwnd).max(96),
            timer: false,
            minimized: false,
            display_on: true,
            tracking: false,
            pos: (0, 0),
            auto_sel: true,
        };
        let (w, h) = app.size();
        let saved = match (st.x, st.y) {
            (Some(x), Some(y)) if !MonitorFromPoint(POINT { x: x + 24, y: y + 6 }, MONITOR_DEFAULTTONULL).is_invalid() => {
                Some((x, y))
            }
            _ => None,
        };
        let (x, y) = saved.unwrap_or_else(|| {
            let wa = work_area(None, None);
            (wa.right - w - 16, wa.bottom - h - 16)
        });
        APP.with(|c| *c.borrow_mut() = Some(app));

        let after = if st.pin { HWND_TOPMOST } else { HWND_NOTOPMOST };
        let _ = SetWindowPos(hwnd, Some(after), x, y, w, h, SWP_NOACTIVATE);
        let _ = ShowWindow(hwnd, SW_SHOW);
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
// `netmon.exe --snapshot <dir>` renders every screen with real data to BMP
// files (and writes query timings) without opening a window.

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

/// Replace every network name with a generic one (for public screenshots).
fn anonymize(snap: &mut Snapshot) {
    const FAKE: [&str; 20] = [
        "HOME-FIBER-5G", "CAMPUS-WIFI", "Coffee_Guest", "PHONE-HOTSPOT", "Library Free WiFi",
        "OFFICE-5G", "Airport_Free", "Hotel-Guest", "Pixel_Hotspot", "Galaxy-A54",
        "TrainStation", "Studio-2.4G", "Guest-Network", "LAB-NET", "Cafe Corner",
        "MyRouter", "Bus_WiFi", "Gym-Members", "Mall_Free", "NETGEAR-42",
    ];
    let order = ui::order(snap);
    for (k, &i) in order.iter().enumerate() {
        let fake = FAKE.get(k).map(|s| s.to_string()).unwrap_or_else(|| format!("WIFI-{k}"));
        if let Some(c) = snap.current.as_mut() {
            if c.profile == snap.nets[i].name {
                c.profile = fake.clone();
                c.ssid = fake.clone();
            }
        }
        snap.nets[i].name = fake;
    }
}

fn snapshot(dir: &str, demo: bool) {
    use std::time::{Duration, Instant};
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
    let mut snap = wk.st.clone();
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
    let t = Instant::now();
    let mut ui = ui::Ui::new(&settings::Settings::default());
    ui.sel = ui::order(&snap).first().map(|&i| snap.nets[i].name.clone());
    let mut c = gfx::Canvas::new(ui::W, ui::H_FULL);
    let mut out = Vec::new();
    let shots: [(&str, View, bool, bool, usize); 6] = [
        ("main", View::Main, false, false, 0),
        ("detail", View::Detail, false, false, 0),
        ("mini", View::Main, true, false, 0),
        ("help", View::Main, false, true, 0),
        ("amber", View::Main, false, false, 1),
        ("ice_detail", View::Detail, false, false, 2),
    ];
    for (name, view, mini, help, theme) in shots {
        ui.view = view;
        ui.mini = mini;
        ui.help = help;
        ui.theme = theme;
        ui.day = if name == "ice_detail" { DAYS - 4 } else { DAYS - 1 };
        c.resize(ui::W, ui.height());
        ui::render(&mut c, &mut ui, &snap, &live);
        gfx::upscale(&c, 2, true, &mut out);
        let _ = write_bmp(&dir.join(format!("{name}.bmp")), (c.w * 2) as usize, (c.h * 2) as usize, &out);
    }
    wk.log.push(format!("render+upscale 6 frames: {} us", t.elapsed().as_micros()));
    ui.view = View::Main;
    ui.mini = false;
    ui.help = false;
    c.resize(ui::W, ui::H_FULL);
    let t = Instant::now();
    for _ in 0..100 {
        ui::render(&mut c, &mut ui, &snap, &live);
    }
    let r = t.elapsed().as_micros() / 100;
    let t = Instant::now();
    for _ in 0..100 {
        gfx::upscale(&c, 2, true, &mut out);
    }
    wk.log.push(format!("main view: render {} us, upscale x2 {} us (per frame)", r, t.elapsed().as_micros() / 100));
    let _ = std::fs::write(dir.join("log.txt"), wk.log.join("\n"));
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    if let Some(i) = args.iter().position(|a| a == "--snapshot") {
        let dir = args.get(i + 1).filter(|a| !a.starts_with("--")).map(String::as_str);
        snapshot(dir.unwrap_or("netmon-snapshot"), args.iter().any(|a| a == "--demo"));
        return;
    }
    run();
}
