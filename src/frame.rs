//! Own title bar, as in Visual Studio: logo, menus and command search sit in the caption,
//! the window buttons are drawn by fude in its theme.
//!
//! The system frame stays. Only the caption is handed to the client area (WM_NCCALCSIZE),
//! so Windows keeps doing everything a frame does: resizing at the edges and corners, Aero
//! Snap and Win+arrows, the shadow, the rounded corners of Windows 11, the system menu.
//! WM_NCHITTEST tells Windows which parts of the bar are caption (drag, double click,
//! right click), which are the maximize button (for the snap layouts of Windows 11) and
//! which belong to fude's own controls. The rectangles come from the last egui frame.

use egui::Rect;

pub const HTCLIENT: u32 = 1;
pub const HTCAPTION: u32 = 2;
pub const HTMAXBUTTON: u32 = 9;
pub const HTTOP: u32 = 12;
pub const HTTOPLEFT: u32 = 13;
pub const HTTOPRIGHT: u32 = 14;

/// The title bar in physical client pixels.
#[derive(Clone, Debug)]
pub struct Caption {
    pub bar: Rect,
    pub max: Rect,
    /// fude's own controls inside the bar (menus, search, buttons, open pop-ups).
    pub controls: Vec<Rect>,
}

impl Default for Caption {
    fn default() -> Self {
        Self { bar: Rect::NOTHING, max: Rect::NOTHING, controls: Vec::new() }
    }
}

/// Hit test of a client point. `edge` is the resize band along the top, which the
/// caption takes over from the system frame (none while maximized).
pub fn hit(c: &Caption, x: f32, y: f32, width: f32, maximized: bool, edge: f32) -> u32 {
    if !maximized && y < edge {
        return if x < edge * 2.0 {
            HTTOPLEFT
        } else if x >= width - edge * 2.0 {
            HTTOPRIGHT
        } else {
            HTTOP
        };
    }
    let p = egui::pos2(x, y);
    if !c.bar.contains(p) {
        HTCLIENT
    } else if c.max.contains(p) {
        HTMAXBUTTON
    } else if c.controls.iter().any(|r| r.contains(p)) {
        HTCLIENT
    } else {
        HTCAPTION
    }
}

/// Client rectangle of a maximized window: the work area of its monitor, one pixel short
/// on an edge where an auto-hide taskbar waits, so it can still slide in.
pub fn maximized_client(work: [i32; 4], autohide: [bool; 4]) -> [i32; 4] {
    let [mut l, mut t, mut r, mut b] = work;
    l += autohide[0] as i32;
    t += autohide[1] as i32;
    r -= autohide[2] as i32;
    b -= autohide[3] as i32;
    [l, t, r, b]
}

pub use imp::*;

#[cfg(windows)]
mod imp {
    use super::{hit, maximized_client, Caption, HTCLIENT, HTMAXBUTTON};
    use std::cell::{Cell, RefCell};
    use std::sync::Arc;
    use std::time::{Duration, Instant};
    use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
    use windows_sys::Win32::Graphics::Dwm::DwmSetWindowAttribute;
    use windows_sys::Win32::Graphics::Gdi::{GetMonitorInfoW, InvalidateRect, MonitorFromRect, MonitorFromWindow, ScreenToClient, MONITORINFO, MONITOR_DEFAULTTONEAREST};
    use windows_sys::Win32::UI::HiDpi::{GetDpiForWindow, GetSystemMetricsForDpi};
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::{TrackMouseEvent, TME_LEAVE, TME_NONCLIENT, TRACKMOUSEEVENT};
    use windows_sys::Win32::UI::Shell::{DefSubclassProc, SHAppBarMessage, SetWindowSubclass, ABM_GETAUTOHIDEBAREX, ABM_GETSTATE, ABS_AUTOHIDE, APPBARDATA, ABE_BOTTOM, ABE_LEFT, ABE_RIGHT, ABE_TOP};
    use windows_sys::Win32::UI::WindowsAndMessaging::*;
    use winit::raw_window_handle::{HasWindowHandle, RawWindowHandle};
    use winit::window::Window;

    thread_local! {
        static CAPTION: RefCell<Caption> = RefCell::new(Caption::default());
        static WIN: RefCell<Option<Arc<Window>>> = const { RefCell::new(None) };
        /// Pretend to be maximized (self test of WM_NCCALCSIZE on a hidden window).
        static TEST_ZOOM: Cell<bool> = const { Cell::new(false) };
    }
    static HWND_: std::sync::atomic::AtomicIsize = std::sync::atomic::AtomicIsize::new(0);
    static HOVER: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    static PRESSED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    thread_local! {
        static LAST_TOGGLE: Cell<Option<Instant>> = const { Cell::new(None) };
    }

    fn hwnd() -> HWND {
        HWND_.load(std::sync::atomic::Ordering::Relaxed) as HWND
    }

    pub fn install(window: Arc<Window>) {
        let Ok(handle) = window.window_handle() else { return };
        let RawWindowHandle::Win32(h) = handle.as_raw() else { return };
        let hwnd = h.hwnd.get() as HWND;
        HWND_.store(hwnd as isize, std::sync::atomic::Ordering::Relaxed);
        WIN.with(|w| *w.borrow_mut() = Some(window));
        unsafe {
            SetWindowSubclass(hwnd, Some(subclass), 0x4652_414d, 0);
            // Rounded corners on Windows 11 (the default there, asked for explicitly).
            let round: u32 = 2; // DWMWCP_ROUND
            DwmSetWindowAttribute(hwnd, 33, &round as *const u32 as _, 4);
            // Let Windows compute the client area again, now without the caption.
            SetWindowPos(hwnd, std::ptr::null_mut(), 0, 0, 0, 0, SWP_FRAMECHANGED | SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE | SWP_NOOWNERZORDER);
        }
    }

    /// The window border follows the theme (Windows 11 draws a 1 px line around it).
    pub fn set_theme(light: bool, line: egui::Color32) {
        let h = hwnd();
        if h.is_null() {
            return;
        }
        let dark: i32 = (!light) as i32;
        let border: u32 = line.r() as u32 | (line.g() as u32) << 8 | (line.b() as u32) << 16;
        unsafe {
            DwmSetWindowAttribute(h, 20, &dark as *const i32 as _, 4); // DWMWA_USE_IMMERSIVE_DARK_MODE
            DwmSetWindowAttribute(h, 34, &border as *const u32 as _, 4); // DWMWA_BORDER_COLOR
        }
    }

    pub fn set_caption(c: Caption) {
        CAPTION.with(|v| *v.borrow_mut() = c);
    }

    #[allow(dead_code)]
    pub fn caption() -> Caption {
        CAPTION.with(|v| v.borrow().clone())
    }

    /// Mouse or pen rests on the maximize button (Windows reports it in the frame, so egui
    /// does not see it) and whether it is held down.
    pub fn max_state() -> (bool, bool) {
        (HOVER.load(std::sync::atomic::Ordering::Relaxed), PRESSED.load(std::sync::atomic::Ordering::Relaxed))
    }

    pub fn is_maximized() -> bool {
        let h = hwnd();
        !h.is_null() && unsafe { IsZoomed(h) } != 0
    }

    /// Maximize or restore. A press can reach both Windows' frame and egui (pen with fude's
    /// own 180° turn), so a second toggle right after the first is ignored.
    pub fn toggle_maximized() {
        let now = Instant::now();
        if LAST_TOGGLE.with(|c| c.get()).is_some_and(|t| now - t < Duration::from_millis(400)) {
            return;
        }
        LAST_TOGGLE.with(|c| c.set(Some(now)));
        WIN.with(|w| {
            if let Some(w) = w.borrow().as_ref() {
                w.set_maximized(!is_maximized());
            }
        });
    }

    pub fn minimize() {
        WIN.with(|w| {
            if let Some(w) = w.borrow().as_ref() {
                w.set_minimized(true);
            }
        });
    }

    fn dpi_px(v: i32) -> i32 {
        let dpi = unsafe { GetDpiForWindow(hwnd()) }.max(96);
        v * dpi as i32 / 96
    }

    /// Thickness of the system frame at the window's DPI.
    fn frame_y() -> i32 {
        let dpi = unsafe { GetDpiForWindow(hwnd()) }.max(96);
        unsafe { GetSystemMetricsForDpi(SM_CYFRAME, dpi) + GetSystemMetricsForDpi(SM_CXPADDEDBORDER, dpi) }
    }

    fn framed(h: HWND) -> bool {
        let style = unsafe { GetWindowLongW(h, GWL_STYLE) } as u32;
        style & WS_CAPTION == WS_CAPTION
    }

    fn zoomed(h: HWND) -> bool {
        TEST_ZOOM.with(|c| c.get()) || unsafe { IsZoomed(h) } != 0
    }

    fn autohide_edges(monitor: RECT) -> [bool; 4] {
        let mut out = [false; 4];
        unsafe {
            let mut abd: APPBARDATA = std::mem::zeroed();
            abd.cbSize = std::mem::size_of::<APPBARDATA>() as u32;
            if SHAppBarMessage(ABM_GETSTATE, &mut abd) as u32 & ABS_AUTOHIDE == 0 {
                return out;
            }
            for (i, edge) in [ABE_LEFT, ABE_TOP, ABE_RIGHT, ABE_BOTTOM].into_iter().enumerate() {
                let mut a: APPBARDATA = std::mem::zeroed();
                a.cbSize = std::mem::size_of::<APPBARDATA>() as u32;
                a.uEdge = edge;
                a.rc = monitor;
                out[i] = SHAppBarMessage(ABM_GETAUTOHIDEBAREX, &mut a) != 0;
            }
        }
        out
    }

    fn invalidate(h: HWND) {
        unsafe { InvalidateRect(h, std::ptr::null(), 0) };
    }

    unsafe extern "system" fn subclass(h: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM, _id: usize, _data: usize) -> LRESULT {
        match msg {
            WM_NCCALCSIZE if wparam != 0 && framed(h) => {
                let params = unsafe { &mut *(lparam as *mut NCCALCSIZE_PARAMS) };
                if zoomed(h) {
                    // The work area of this monitor: nothing hangs over the screen edge
                    // and the taskbar stays free.
                    let m = unsafe { MonitorFromRect(&params.rgrc[0], MONITOR_DEFAULTTONEAREST) };
                    let mut info: MONITORINFO = unsafe { std::mem::zeroed() };
                    info.cbSize = std::mem::size_of::<MONITORINFO>() as u32;
                    if unsafe { GetMonitorInfoW(m, &mut info) } != 0 {
                        let w = info.rcWork;
                        let [l, t, r, b] = maximized_client([w.left, w.top, w.right, w.bottom], autohide_edges(info.rcMonitor));
                        params.rgrc[0] = RECT { left: l, top: t, right: r, bottom: b };
                        return 0;
                    }
                }
                // The system frame on the left, right and bottom (invisible on Windows 10
                // and 11, it is where the resize edges are), no caption at the top.
                let top = params.rgrc[0].top;
                let r = unsafe { DefSubclassProc(h, msg, wparam, lparam) };
                params.rgrc[0].top = top;
                r
            }
            WM_NCHITTEST if framed(h) => {
                let r = unsafe { DefSubclassProc(h, msg, wparam, lparam) };
                if r as u32 != HTCLIENT {
                    return r;
                }
                let mut p = POINT { x: (lparam & 0xffff) as i16 as i32, y: ((lparam >> 16) & 0xffff) as i16 as i32 };
                unsafe { ScreenToClient(h, &mut p) };
                let mut rc = RECT { left: 0, top: 0, right: 0, bottom: 0 };
                unsafe { GetClientRect(h, &mut rc) };
                let edge = if zoomed(h) { 0 } else { frame_y().min(dpi_px(8)) };
                CAPTION.with(|c| hit(&c.borrow(), p.x as f32, p.y as f32, rc.right as f32, zoomed(h), edge as f32)) as LRESULT
            }
            WM_NCMOUSEMOVE => {
                let on = wparam as u32 == HTMAXBUTTON;
                if HOVER.swap(on, std::sync::atomic::Ordering::Relaxed) != on {
                    if !on {
                        PRESSED.store(false, std::sync::atomic::Ordering::Relaxed);
                    }
                    invalidate(h);
                }
                if on {
                    let mut t = TRACKMOUSEEVENT { cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32, dwFlags: TME_LEAVE | TME_NONCLIENT, hwndTrack: h, dwHoverTime: 0 };
                    unsafe { TrackMouseEvent(&mut t) };
                }
                // Windows shows the snap layouts from here.
                unsafe { DefSubclassProc(h, msg, wparam, lparam) }
            }
            WM_DISPLAYCHANGE => {
                crate::display::displays_changed();
                invalidate(h);
                unsafe { DefSubclassProc(h, msg, wparam, lparam) }
            }
            WM_NCMOUSELEAVE => {
                if HOVER.swap(false, std::sync::atomic::Ordering::Relaxed) | PRESSED.swap(false, std::sync::atomic::Ordering::Relaxed) {
                    invalidate(h);
                }
                unsafe { DefSubclassProc(h, msg, wparam, lparam) }
            }
            // Fude draws the maximize button itself: Windows must not press its own.
            WM_NCLBUTTONDOWN | WM_NCLBUTTONDBLCLK if wparam as u32 == HTMAXBUTTON => {
                PRESSED.store(true, std::sync::atomic::Ordering::Relaxed);
                invalidate(h);
                0
            }
            WM_NCLBUTTONUP if wparam as u32 == HTMAXBUTTON => {
                if PRESSED.swap(false, std::sync::atomic::Ordering::Relaxed) {
                    toggle_maximized();
                }
                invalidate(h);
                0
            }
            WM_NCLBUTTONUP => {
                if PRESSED.swap(false, std::sync::atomic::Ordering::Relaxed) {
                    invalidate(h);
                }
                unsafe { DefSubclassProc(h, msg, wparam, lparam) }
            }
            // Alt alone, F10 and Alt+letter belong to fude's own menu bar; Windows would
            // otherwise enter its menu mode and swallow the next key. Alt+Space still
            // opens the system menu.
            WM_SYSCOMMAND if (wparam as u32 & 0xfff0) == SC_KEYMENU && lparam != ' ' as LPARAM => 0,
            _ => unsafe { DefSubclassProc(h, msg, wparam, lparam) },
        }
    }

    /// Self test: runs WM_NCCALCSIZE as if maximized on the window's monitor and returns
    /// the client rectangle Windows would get, with the monitor's work area.
    pub fn test_maximized_client() -> Option<([i32; 4], [i32; 4])> {
        let h = hwnd();
        if h.is_null() {
            return None;
        }
        unsafe {
            let m = MonitorFromWindow(h, MONITOR_DEFAULTTONEAREST);
            let mut info: MONITORINFO = std::mem::zeroed();
            info.cbSize = std::mem::size_of::<MONITORINFO>() as u32;
            GetMonitorInfoW(m, &mut info);
            // A maximized window reaches past the monitor by its frame on every side.
            let f = frame_y();
            let mon = info.rcMonitor;
            let mut params: NCCALCSIZE_PARAMS = std::mem::zeroed();
            params.rgrc[0] = RECT { left: mon.left - f, top: mon.top - f, right: mon.right + f, bottom: mon.bottom + f };
            // The rest as Windows sends it: graphics drivers read this message too, and
            // NVIDIA's Vulkan driver swallows one without a window position.
            let r = params.rgrc[0];
            GetWindowRect(h, &mut params.rgrc[1]);
            params.rgrc[2] = params.rgrc[1];
            let mut pos = WINDOWPOS { hwnd: h, hwndInsertAfter: std::ptr::null_mut(), x: r.left, y: r.top, cx: r.right - r.left, cy: r.bottom - r.top, flags: SWP_FRAMECHANGED | SWP_NOZORDER };
            params.lppos = &mut pos;
            TEST_ZOOM.with(|c| c.set(true));
            SendMessageW(h, WM_NCCALCSIZE, 1, &mut params as *mut _ as LPARAM);
            TEST_ZOOM.with(|c| c.set(false));
            let c = params.rgrc[0];
            let w = info.rcWork;
            let expect = maximized_client([w.left, w.top, w.right, w.bottom], autohide_edges(mon));
            Some(([c.left, c.top, c.right, c.bottom], expect))
        }
    }

    /// Self test: window and client rectangle on screen, as Windows has them now.
    pub fn test_normal_client() -> Option<([i32; 4], [i32; 4])> {
        let h = hwnd();
        if h.is_null() {
            return None;
        }
        unsafe {
            let mut wr = RECT { left: 0, top: 0, right: 0, bottom: 0 };
            GetWindowRect(h, &mut wr);
            let mut cr = RECT { left: 0, top: 0, right: 0, bottom: 0 };
            GetClientRect(h, &mut cr);
            let mut p = POINT { x: 0, y: 0 };
            windows_sys::Win32::Graphics::Gdi::ClientToScreen(h, &mut p);
            Some(([wr.left, wr.top, wr.right, wr.bottom], [p.x, p.y, p.x + cr.right, p.y + cr.bottom]))
        }
    }

    /// Self test: client size of the real window and whether it is shown.
    pub fn test_client() -> Option<(u32, u32, bool)> {
        let h = hwnd();
        if h.is_null() {
            return None;
        }
        let mut cr = RECT { left: 0, top: 0, right: 0, bottom: 0 };
        unsafe { GetClientRect(h, &mut cr) };
        Some((cr.right as u32, cr.bottom as u32, unsafe { IsWindowVisible(h) } != 0))
    }

    /// Self test: what Windows hears from WM_NCHITTEST at a client point.
    pub fn test_hit(x: i32, y: i32) -> u32 {
        let h = hwnd();
        if h.is_null() {
            return 0;
        }
        let mut p = POINT { x, y };
        unsafe {
            windows_sys::Win32::Graphics::Gdi::ClientToScreen(h, &mut p);
            let lp = ((p.y as u16 as u32) << 16 | p.x as u16 as u32) as LPARAM;
            SendMessageW(h, WM_NCHITTEST, 0, lp) as u32
        }
    }
}

#[cfg(not(windows))]
mod imp {
    use super::Caption;
    pub fn install(_w: std::sync::Arc<winit::window::Window>) {}
    pub fn set_theme(_light: bool, _line: egui::Color32) {}
    pub fn set_caption(_c: Caption) {}
    pub fn caption() -> Caption {
        Caption::default()
    }
    pub fn max_state() -> (bool, bool) {
        (false, false)
    }
    pub fn is_maximized() -> bool {
        false
    }
    pub fn toggle_maximized() {}
    pub fn minimize() {}
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bar() -> Caption {
        Caption {
            bar: Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1600.0, 32.0)),
            max: Rect::from_min_max(egui::pos2(1508.0, 0.0), egui::pos2(1554.0, 32.0)),
            controls: vec![Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(300.0, 32.0)), Rect::from_min_max(egui::pos2(1554.0, 0.0), egui::pos2(1600.0, 32.0))],
        }
    }

    #[test]
    fn the_bar_drags_except_on_controls_and_the_top_edge_resizes() {
        let c = bar();
        assert_eq!(hit(&c, 800.0, 16.0, 1600.0, false, 6.0), HTCAPTION);
        assert_eq!(hit(&c, 100.0, 16.0, 1600.0, false, 6.0), HTCLIENT);
        assert_eq!(hit(&c, 1530.0, 16.0, 1600.0, false, 6.0), HTMAXBUTTON);
        assert_eq!(hit(&c, 1580.0, 16.0, 1600.0, false, 6.0), HTCLIENT);
        assert_eq!(hit(&c, 800.0, 400.0, 1600.0, false, 6.0), HTCLIENT);
        assert_eq!(hit(&c, 800.0, 2.0, 1600.0, false, 6.0), HTTOP);
        assert_eq!(hit(&c, 3.0, 2.0, 1600.0, false, 6.0), HTTOPLEFT);
        assert_eq!(hit(&c, 1598.0, 2.0, 1600.0, false, 6.0), HTTOPRIGHT);
        // Maximized there is nothing to resize: the very top still drags or presses.
        assert_eq!(hit(&c, 800.0, 0.0, 1600.0, true, 0.0), HTCAPTION);
        assert_eq!(hit(&c, 1530.0, 0.0, 1600.0, true, 0.0), HTMAXBUTTON);
    }

    #[test]
    fn maximized_fills_the_work_area_and_leaves_auto_hide_taskbars_a_pixel() {
        assert_eq!(maximized_client([0, 0, 1920, 1040], [false; 4]), [0, 0, 1920, 1040]);
        assert_eq!(maximized_client([0, 0, 1920, 1080], [false, false, false, true]), [0, 0, 1920, 1079]);
    }
}
