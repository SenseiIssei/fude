//! Pen tablet input straight from Windows Ink (WM_POINTER).
//!
//! winit turns pens into touches and drops tilt, the barrel button and the coalesced
//! samples in between frames. We subclass the window and read every sample ourselves:
//! sub pixel positions from HIMETRIC coordinates, pressure, tilt, barrel and eraser.
//! A pen contact that starts on the canvas is consumed here; anything else falls through
//! to Windows, which turns it into mouse input for the UI.
//!
//! Left-handed mode (tablet turned 180 degrees): positions are mirrored through the centre
//! of the area the tablet is mapped to and tilt is negated. Windows would still move its
//! cursor and send mouse input at the unrotated spot, so in this mode every pen message
//! is consumed and the app routes hover and clicks to the UI itself.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PenPhase {
    Down,
    Move,
    Up,
    /// In range but not touching (left-handed mode only).
    Hover,
    /// Left the window or went out of range (left-handed mode only).
    Leave,
}

/// Mirrors a screen position through the centre of the rectangle [l, t, r, b].
pub fn rotate180(x: f32, y: f32, rect: [f32; 4]) -> (f32, f32) {
    (rect[0] + rect[2] - x, rect[1] + rect[3] - y)
}

#[derive(Clone, Copy, Debug)]
pub struct PenEvent {
    pub phase: PenPhase,
    /// Client area position in physical pixels.
    pub x: f32,
    pub y: f32,
    pub pressure: f32,
    pub tilt: [f32; 2],
    pub barrel: bool,
    pub eraser: bool,
}

#[cfg(windows)]
mod imp {
    use super::*;
    use std::cell::{Cell, RefCell};
    use std::sync::Arc;
    use windows_sys::Win32::Foundation::{HANDLE, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
    use windows_sys::Win32::Graphics::Gdi::ClientToScreen;
    use windows_sys::Win32::UI::Controls::*;
    use windows_sys::Win32::UI::Input::Pointer::*;
    use windows_sys::Win32::UI::Shell::{DefSubclassProc, SetWindowSubclass};
    use windows_sys::Win32::UI::WindowsAndMessaging::*;
    use winit::raw_window_handle::{HasWindowHandle, RawWindowHandle};
    use winit::window::Window;

    type HitFn = Box<dyn Fn(f32, f32) -> bool>;

    thread_local! {
        static QUEUE: RefCell<Vec<PenEvent>> = RefCell::new(Vec::with_capacity(256));
        static HIT: RefCell<Option<HitFn>> = const { RefCell::new(None) };
        static WAKE: RefCell<Option<Arc<Window>>> = const { RefCell::new(None) };
        static ACTIVE: Cell<Option<u32>> = const { Cell::new(None) };
        static LAST: Cell<Option<PenEvent>> = const { Cell::new(None) };
        static RECTS: RefCell<Vec<(HANDLE, RECT, RECT)>> = const { RefCell::new(Vec::new()) };
        static HIST: RefCell<Vec<POINTER_PEN_INFO>> = RefCell::new(Vec::with_capacity(64));
        static SEEN: Cell<bool> = const { Cell::new(false) };
        static ROT180: Cell<bool> = const { Cell::new(false) };
    }

    pub fn set_rotate180(on: bool) {
        ROT180.with(|c| c.set(on));
    }

    /// Feeds a synthetic event through the same queue (self test).
    pub fn inject(e: PenEvent) {
        QUEUE.with(|q| q.borrow_mut().push(e));
    }

    pub fn install(window: Arc<Window>, hit: HitFn) {
        let Ok(handle) = window.window_handle() else { return };
        let RawWindowHandle::Win32(h) = handle.as_raw() else { return };
        let hwnd = h.hwnd.get() as HWND;
        HIT.with(|c| *c.borrow_mut() = Some(hit));
        WAKE.with(|c| *c.borrow_mut() = Some(window.clone()));
        unsafe {
            SetWindowSubclass(hwnd, Some(subclass), 0x46554445, 0);
            // No press and hold right click ring, no tap ripples, no flicks.
            let name: Vec<u16> = "MicrosoftTabletPenServiceProperty\0".encode_utf16().collect();
            SetPropW(hwnd, name.as_ptr(), 0x0001_0019usize as HANDLE);
            let off: i32 = 0;
            for f in [
                FEEDBACK_PEN_BARRELVISUALIZATION,
                FEEDBACK_PEN_TAP,
                FEEDBACK_PEN_DOUBLETAP,
                FEEDBACK_PEN_PRESSANDHOLD,
                FEEDBACK_PEN_RIGHTTAP,
            ] {
                SetWindowFeedbackSetting(hwnd, f, 0, 4, &off as *const i32 as *const _);
            }
        }
    }

    pub fn drain(out: &mut Vec<PenEvent>) {
        QUEUE.with(|q| out.append(&mut q.borrow_mut()));
    }

    pub fn seen() -> bool {
        SEEN.with(|c| c.get())
    }

    fn wake() {
        WAKE.with(|w| {
            if let Some(w) = w.borrow().as_ref() {
                w.request_redraw();
            }
        });
    }

    fn device_rects(dev: HANDLE) -> Option<(RECT, RECT)> {
        RECTS.with(|r| {
            let mut r = r.borrow_mut();
            if let Some((_, a, b)) = r.iter().find(|(d, _, _)| *d == dev) {
                return Some((*a, *b));
            }
            let mut a = RECT { left: 0, top: 0, right: 0, bottom: 0 };
            let mut b = a;
            if unsafe { GetPointerDeviceRects(dev, &mut a, &mut b) } == 0 {
                return None;
            }
            if a.right <= a.left || a.bottom <= a.top {
                return None;
            }
            r.push((dev, a, b));
            Some((a, b))
        })
    }

    fn to_event(hwnd: HWND, info: &POINTER_PEN_INFO, phase: PenPhase) -> PenEvent {
        let pi = &info.pointerInfo;
        let mut origin = POINT { x: 0, y: 0 };
        unsafe { ClientToScreen(hwnd, &mut origin) };
        let px = pi.ptPixelLocation.x as f32;
        let py = pi.ptPixelLocation.y as f32;
        // HIMETRIC is far finer than screen pixels; map it through the device rectangles
        // for sub pixel precision, and trust the pixel position if the two disagree.
        let (mut sx, mut sy) = (px, py);
        let rects = device_rects(pi.sourceDevice);
        if let Some((dev, disp)) = rects {
            let hx = pi.ptHimetricLocation.x as f64;
            let hy = pi.ptHimetricLocation.y as f64;
            let fx = disp.left as f64
                + (hx - dev.left as f64) * (disp.right - disp.left) as f64 / (dev.right - dev.left) as f64;
            let fy = disp.top as f64
                + (hy - dev.top as f64) * (disp.bottom - disp.top) as f64 / (dev.bottom - dev.top) as f64;
            if (fx as f32 - px).abs() < 2.0 && (fy as f32 - py).abs() < 2.0 {
                sx = fx as f32;
                sy = fy as f32;
            }
        }
        let pressure = if info.penMask & PEN_MASK_PRESSURE != 0 {
            info.pressure as f32 / 1024.0
        } else if pi.pointerFlags & POINTER_FLAG_INCONTACT != 0 {
            1.0
        } else {
            0.0
        };
        let mut tilt = [
            if info.penMask & PEN_MASK_TILT_X != 0 { info.tiltX as f32 } else { 0.0 },
            if info.penMask & PEN_MASK_TILT_Y != 0 { info.tiltY as f32 } else { 0.0 },
        ];
        if ROT180.with(|c| c.get()) {
            if let Some((_, d)) = rects {
                (sx, sy) = rotate180(sx, sy, [d.left as f32, d.top as f32, d.right as f32, d.bottom as f32]);
                tilt = [-tilt[0], -tilt[1]];
            }
        }
        PenEvent {
            phase,
            x: sx - origin.x as f32,
            y: sy - origin.y as f32,
            pressure: pressure.clamp(0.0, 1.0),
            tilt,
            barrel: info.penFlags & PEN_FLAG_BARREL != 0,
            eraser: info.penFlags & (PEN_FLAG_INVERTED | PEN_FLAG_ERASER) != 0,
        }
    }

    fn push(e: PenEvent) {
        LAST.with(|c| c.set(Some(e)));
        QUEUE.with(|q| q.borrow_mut().push(e));
    }

    fn push_history(hwnd: HWND, pid: u32, info: &POINTER_PEN_INFO) {
        let count = info.pointerInfo.historyCount.max(1);
        HIST.with(|h| {
            let mut h = h.borrow_mut();
            h.clear();
            h.resize(count as usize, unsafe { std::mem::zeroed() });
            let mut n = count;
            let ok = unsafe { GetPointerPenInfoHistory(pid, &mut n, h.as_mut_ptr()) } != 0;
            if ok && n > 0 {
                let n = (n as usize).min(h.len());
                for i in (0..n).rev() {
                    if h[i].pointerInfo.pointerFlags & POINTER_FLAG_INCONTACT != 0 {
                        push(to_event(hwnd, &h[i], PenPhase::Move));
                    }
                }
            } else {
                push(to_event(hwnd, info, PenPhase::Move));
            }
        });
    }

    /// Left-handed mode: every pen message is ours, the app decides canvas or UI.
    unsafe fn rotated(hwnd: HWND, msg: u32, pid: u32, info: &POINTER_PEN_INFO, active: bool) -> LRESULT {
        match msg {
            WM_POINTERDOWN => {
                ACTIVE.with(|c| c.set(Some(pid)));
                push(to_event(hwnd, info, PenPhase::Down));
            }
            WM_POINTERUPDATE => {
                if active {
                    push_history(hwnd, pid, info);
                    if info.pointerInfo.pointerFlags & POINTER_FLAG_INCONTACT == 0 {
                        push(to_event(hwnd, info, PenPhase::Up));
                        ACTIVE.with(|c| c.set(None));
                    }
                } else {
                    push(to_event(hwnd, info, PenPhase::Hover));
                }
            }
            _ => {
                if active {
                    push(to_event(hwnd, info, PenPhase::Up));
                    ACTIVE.with(|c| c.set(None));
                }
            }
        }
        wake();
        0
    }

    unsafe extern "system" fn subclass(
        hwnd: HWND,
        msg: u32,
        wparam: WPARAM,
        lparam: LPARAM,
        _id: usize,
        _data: usize,
    ) -> LRESULT {
        match msg {
            WM_POINTERDOWN | WM_POINTERUPDATE | WM_POINTERUP => {
                let pid = (wparam & 0xffff) as u32;
                let mut ty = 0;
                if unsafe { GetPointerType(pid, &mut ty) } == 0 || ty != PT_PEN {
                    return unsafe { DefSubclassProc(hwnd, msg, wparam, lparam) };
                }
                SEEN.with(|c| c.set(true));
                let mut info: POINTER_PEN_INFO = unsafe { std::mem::zeroed() };
                if unsafe { GetPointerPenInfo(pid, &mut info) } == 0 {
                    return unsafe { DefSubclassProc(hwnd, msg, wparam, lparam) };
                }
                let active = ACTIVE.with(|c| c.get()) == Some(pid);
                if ROT180.with(|c| c.get()) {
                    return unsafe { rotated(hwnd, msg, pid, &info, active) };
                }
                match msg {
                    WM_POINTERDOWN => {
                        let e = to_event(hwnd, &info, PenPhase::Down);
                        let on_canvas = HIT.with(|h| h.borrow().as_ref().map(|f| f(e.x, e.y)).unwrap_or(false));
                        if on_canvas {
                            ACTIVE.with(|c| c.set(Some(pid)));
                            push(e);
                            wake();
                            return 0;
                        }
                    }
                    WM_POINTERUPDATE => {
                        if active {
                            let count = info.pointerInfo.historyCount.max(1);
                            HIST.with(|h| {
                                let mut h = h.borrow_mut();
                                h.clear();
                                h.resize(count as usize, unsafe { std::mem::zeroed() });
                                let mut n = count;
                                let ok = unsafe { GetPointerPenInfoHistory(pid, &mut n, h.as_mut_ptr()) } != 0;
                                if ok && n > 0 {
                                    let n = (n as usize).min(h.len());
                                    // Newest first in the buffer.
                                    for i in (0..n).rev() {
                                        if h[i].pointerInfo.pointerFlags & POINTER_FLAG_INCONTACT != 0 {
                                            push(to_event(hwnd, &h[i], PenPhase::Move));
                                        }
                                    }
                                } else {
                                    push(to_event(hwnd, &info, PenPhase::Move));
                                }
                            });
                            if info.pointerInfo.pointerFlags & POINTER_FLAG_INCONTACT == 0 {
                                push(to_event(hwnd, &info, PenPhase::Up));
                                ACTIVE.with(|c| c.set(None));
                            }
                            wake();
                            return 0;
                        }
                        LAST.with(|c| c.set(Some(to_event(hwnd, &info, PenPhase::Move))));
                    }
                    _ => {
                        if active {
                            push(to_event(hwnd, &info, PenPhase::Up));
                            ACTIVE.with(|c| c.set(None));
                            wake();
                            return 0;
                        }
                    }
                }
                unsafe { DefSubclassProc(hwnd, msg, wparam, lparam) }
            }
            WM_POINTERLEAVE => {
                if ROT180.with(|c| c.get()) && ACTIVE.with(|c| c.get()).is_none() {
                    if let Some(mut l) = LAST.with(|c| c.get()) {
                        l.phase = PenPhase::Leave;
                        push(l);
                        wake();
                    }
                }
                unsafe { DefSubclassProc(hwnd, msg, wparam, lparam) }
            }
            WM_POINTERCAPTURECHANGED => {
                if let Some(e) = ACTIVE.with(|c| c.take()) {
                    let _ = e;
                    if let Some(mut l) = LAST.with(|c| c.get()) {
                        l.phase = PenPhase::Up;
                        push(l);
                        wake();
                    }
                }
                unsafe { DefSubclassProc(hwnd, msg, wparam, lparam) }
            }
            _ => unsafe { DefSubclassProc(hwnd, msg, wparam, lparam) },
        }
    }
}

#[cfg(not(windows))]
mod imp {
    use super::*;
    use std::sync::Arc;
    use winit::window::Window;
    pub fn install(_w: Arc<Window>, _hit: Box<dyn Fn(f32, f32) -> bool>) {}
    pub fn drain(_out: &mut Vec<PenEvent>) {}
    pub fn seen() -> bool {
        false
    }
    pub fn set_rotate180(_on: bool) {}
    pub fn inject(_e: PenEvent) {}
}

pub use imp::{drain, inject, install, seen, set_rotate180};
