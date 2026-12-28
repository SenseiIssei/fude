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
//!
//! Wintab: when the driver ships wintab32.dll, strokes come from Wintab instead, for the
//! pen's full pressure range (8192 steps instead of Ink's 1024). Ink still decides canvas
//! or UI and keeps feeding hover and clicks; see `Route` for how the two never double up.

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
    /// Degrees the pen is turned around its own axis, 0 for pens that cannot tell.
    pub twist: f32,
    pub barrel: bool,
    pub eraser: bool,
}

/// Wintab, loaded at run time from the tablet driver (no link time dependency). Windows
/// Ink caps pressure at 1024 steps; Wintab reports the pen's own range, 8192 on the M10K.
#[cfg(windows)]
mod wintab {
    use std::ffi::c_void;
    use std::sync::OnceLock;
    use windows_sys::Win32::Foundation::HWND;
    use windows_sys::Win32::System::LibraryLoader::{GetProcAddress, LOAD_LIBRARY_SEARCH_SYSTEM32, LoadLibraryExW};

    pub type Hctx = *mut c_void;

    pub const WTI_DEFSYSCTX: u32 = 4;
    pub const WTI_DEVICES: u32 = 100;
    pub const WTI_CURSORS: u32 = 200;
    pub const DVC_NAME: u32 = 1;
    pub const DVC_PKTDATA: u32 = 6;
    pub const DVC_NPRESSURE: u32 = 15;
    pub const DVC_ORIENTATION: u32 = 17;
    pub const CSR_NAME: u32 = 1;

    pub const CXO_MESSAGES: u32 = 0x0004;
    pub const CXS_ONTOP: u32 = 0x0004;

    pub const PK_STATUS: u32 = 0x0002;
    pub const PK_CURSOR: u32 = 0x0020;
    pub const PK_BUTTONS: u32 = 0x0040;
    pub const PK_X: u32 = 0x0080;
    pub const PK_Y: u32 = 0x0100;
    pub const PK_NORMAL_PRESSURE: u32 = 0x0400;
    pub const PK_ORIENTATION: u32 = 0x1000;
    pub const PACKETDATA: u32 = PK_STATUS | PK_CURSOR | PK_BUTTONS | PK_X | PK_Y | PK_NORMAL_PRESSURE;

    /// Cursor is out of the context.
    pub const TPS_PROXIMITY: u32 = 0x0001;
    /// Eraser end of the pen.
    pub const TPS_INVERT: u32 = 0x0010;

    pub const WT_DEFBASE: u32 = 0x7FF0;
    pub const WT_PACKET: u32 = WT_DEFBASE;
    pub const WT_CTXOVERLAP: u32 = WT_DEFBASE + 4;
    pub const WT_PROXIMITY: u32 = WT_DEFBASE + 5;

    #[repr(C)]
    #[derive(Clone, Copy, Default, Debug)]
    pub struct Axis {
        pub min: i32,
        pub max: i32,
        pub _units: u32,
        pub _resolution: u32,
    }

    /// LOGCONTEXTW, field for field.
    #[repr(C)]
    #[derive(Clone, Copy, Debug)]
    #[allow(dead_code)]
    pub struct LogContext {
        pub name: [u16; 40],
        pub options: u32,
        pub status: u32,
        pub locks: u32,
        pub msg_base: u32,
        pub device: u32,
        pub pkt_rate: u32,
        pub pkt_data: u32,
        pub pkt_mode: u32,
        pub move_mask: u32,
        pub btn_dn_mask: u32,
        pub btn_up_mask: u32,
        pub in_org: [i32; 3],
        pub in_ext: [i32; 3],
        pub out_org: [i32; 3],
        pub out_ext: [i32; 3],
        pub sens: [u32; 3],
        pub sys_mode: i32,
        pub sys_org: [i32; 2],
        pub sys_ext: [i32; 2],
        pub sys_sens: [u32; 2],
    }
    const _: () = assert!(size_of::<LogContext>() == 212);

    /// One packet for PACKETDATA | PK_ORIENTATION. Wintab lays the fields out in the order of
    /// their PK_ bits, every one 32 bits wide. Without PK_ORIENTATION the packet simply ends
    /// after `pressure`, so the stride is read from `Tab::stride`, never from this size.
    #[repr(C)]
    #[derive(Clone, Copy, Default, Debug)]
    pub struct Packet {
        pub status: u32,
        pub cursor: u32,
        pub buttons: u32,
        pub x: i32,
        pub y: i32,
        pub pressure: u32,
        pub azimuth: i32,
        pub altitude: i32,
        pub twist: i32,
    }
    pub const PACKET_SHORT: usize = 6 * 4;
    const _: () = assert!(size_of::<Packet>() == 9 * 4);

    pub struct Api {
        pub info: unsafe extern "system" fn(u32, u32, *mut c_void) -> u32,
        pub open: unsafe extern "system" fn(HWND, *mut LogContext, i32) -> Hctx,
        pub close: unsafe extern "system" fn(Hctx) -> i32,
        pub packets_get: unsafe extern "system" fn(Hctx, i32, *mut c_void) -> i32,
        pub enable: unsafe extern "system" fn(Hctx, i32) -> i32,
        pub overlap: unsafe extern "system" fn(Hctx, i32) -> i32,
        pub queue_size_set: unsafe extern "system" fn(Hctx, i32) -> i32,
    }

    static API: OnceLock<Option<Api>> = OnceLock::new();

    /// The API if wintab32.dll was loaded already; never loads it.
    pub fn loaded() -> Option<&'static Api> {
        API.get().and_then(|a| a.as_ref())
    }

    /// The driver ships Wintab (checked without loading it).
    pub fn present() -> bool {
        std::env::var_os("SystemRoot").is_some_and(|r| std::path::Path::new(&r).join("System32").join("wintab32.dll").is_file())
    }

    /// Loads wintab32.dll from System32 once. None if the driver brings no Wintab.
    pub fn api() -> Option<&'static Api> {
        API.get_or_init(|| unsafe {
            let name: [u16; 13] = [
                b'w' as u16, b'i' as u16, b'n' as u16, b't' as u16, b'a' as u16, b'b' as u16, b'3' as u16,
                b'2' as u16, b'.' as u16, b'd' as u16, b'l' as u16, b'l' as u16, 0,
            ];
            let lib = LoadLibraryExW(name.as_ptr(), std::ptr::null_mut(), LOAD_LIBRARY_SEARCH_SYSTEM32);
            if lib.is_null() {
                return None;
            }
            macro_rules! sym {
                ($n:literal) => {
                    std::mem::transmute(GetProcAddress(lib, concat!($n, "\0").as_ptr())?)
                };
            }
            Some(Api {
                info: sym!("WTInfoW"),
                open: sym!("WTOpenW"),
                close: sym!("WTClose"),
                packets_get: sym!("WTPacketsGet"),
                enable: sym!("WTEnable"),
                overlap: sym!("WTOverlap"),
                queue_size_set: sym!("WTQueueSizeSet"),
            })
        })
        .as_ref()
    }

    impl Api {
        /// Reads a fixed size item. Asks for the size first so the driver never writes
        /// past `T`.
        pub fn get<T: Copy>(&self, cat: u32, idx: u32, out: &mut T) -> bool {
            let n = unsafe { (self.info)(cat, idx, std::ptr::null_mut()) } as usize;
            if n == 0 || n > size_of::<T>() {
                return false;
            }
            unsafe { (self.info)(cat, idx, out as *mut T as *mut c_void) != 0 }
        }

        /// Reads a string item into `buf`, None if it does not fit.
        pub fn get_str<'a>(&self, cat: u32, idx: u32, buf: &'a mut [u16]) -> Option<&'a [u16]> {
            let n = unsafe { (self.info)(cat, idx, std::ptr::null_mut()) } as usize;
            if n == 0 || n > buf.len() * 2 {
                return None;
            }
            unsafe { (self.info)(cat, idx, buf.as_mut_ptr() as *mut c_void) };
            let len = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
            Some(&buf[..len])
        }

        /// Pressure range (min, max) of the first device.
        pub fn pressure(&self) -> Option<(i32, i32)> {
            let mut ax = Axis::default();
            (self.get(WTI_DEVICES, DVC_NPRESSURE, &mut ax) && ax.max > ax.min).then_some((ax.min, ax.max))
        }

        pub fn device_name(&self) -> String {
            let mut buf = [0u16; 128];
            self.get_str(WTI_DEVICES, DVC_NAME, &mut buf).map(String::from_utf16_lossy).unwrap_or_default()
        }
    }
}

#[cfg(windows)]
mod imp {
    use super::wintab::{self as wt, Api, Hctx, Packet};
    use super::*;
    use std::cell::{Cell, RefCell};
    use std::sync::Arc;
    use std::time::{Duration, Instant};
    use windows_sys::Win32::Foundation::{HANDLE, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
    use windows_sys::Win32::Graphics::Gdi::ClientToScreen;
    use windows_sys::Win32::UI::Controls::*;
    use windows_sys::Win32::UI::Input::Pointer::*;
    use windows_sys::Win32::UI::Shell::{DefSubclassProc, SetWindowSubclass};
    use windows_sys::Win32::UI::WindowsAndMessaging::*;
    use winit::raw_window_handle::{HasWindowHandle, RawWindowHandle};
    use winit::window::Window;

    type HitFn = Box<dyn Fn(f32, f32) -> bool>;

    /// Which source produces the samples of the canvas stroke in progress.
    #[derive(Clone, Copy, PartialEq, Eq)]
    enum Src {
        None,
        Ink,
        Tab,
    }

    /// Wintab is the full source of a stroke, not a pressure patch on top of Ink: pairing
    /// Wintab pressure with Ink positions would mean lining up two streams by time and lagging
    /// a frame whenever Wintab arrives second. As the full source every tablet report is used
    /// once, with 8192 pressure steps and sub pixel positions from tablet counts.
    ///
    /// Ink still routes: whichever source sees a contact first decides canvas or UI, Ink
    /// messages of a canvas contact are consumed (so Windows sends no mouse input) and those
    /// of a UI contact pass through. Exactly one source owns a stroke (`stroke`), the other
    /// stays silent, so there are no doubles.
    ///
    /// Instead of a "packet in the last 100 ms" rule, Wintab counts as live while the pen is
    /// in its proximity and its positions agree with Ink. A pen held still sends no packets,
    /// so a timeout would hand the next stroke to Ink for nothing. If Wintab stays silent on
    /// a contact Ink handed over anyway, Ink takes it back after `TAKEOVER`.
    #[derive(Clone, Copy)]
    struct Route {
        stroke: Src,
        /// Ink sees the pen touching.
        ink_touch: bool,
        /// Wintab sees the pen touching.
        tab_touch: bool,
    }

    const TAKEOVER: Duration = Duration::from_millis(50);

    /// The open Wintab context and what turns its packets into events. Copy, so the packet
    /// loop holds no borrow while it calls the hit test.
    #[derive(Clone, Copy)]
    struct Tab {
        api: &'static Api,
        ctx: Hctx,
        /// Bytes per packet.
        stride: usize,
        /// Output extent in tablet counts.
        ext: [f32; 2],
        /// Screen area of the default system context, until Ink tells us the pen's own.
        sys: [f32; 4],
        p_min: u32,
        p_span: f32,
        levels: u32,
        tilt: bool,
        az_scale: f32,
        alt_scale: f32,
        /// Degrees per count, 0 for pens that do not know how they are turned.
        twist_scale: f32,
    }

    /// Wintab axis directions differ between drivers and the mapped area can change in the
    /// driver, so Wintab positions are checked against the Ink cursor before Wintab may start
    /// strokes. An axis is settled by a sample where both directions are far apart.
    #[derive(Clone, Copy)]
    struct Calib {
        flip: [bool; 2],
        known: [bool; 2],
        hits: u8,
        misses: u8,
    }

    /// Wintab's own convention: x to the right, y up.
    const CALIB0: Calib = Calib { flip: [false, true], known: [false; 2], hits: 0, misses: 0 };

    thread_local! {
        static QUEUE: RefCell<Vec<PenEvent>> = RefCell::new(Vec::with_capacity(256));
        static HIT: RefCell<Option<HitFn>> = const { RefCell::new(None) };
        static WAKE: RefCell<Option<Arc<Window>>> = const { RefCell::new(None) };
        static ACTIVE: Cell<Option<u32>> = const { Cell::new(None) };
        static LAST: Cell<Option<PenEvent>> = const { Cell::new(None) };
        static RECTS: RefCell<Vec<(HANDLE, RECT, RECT)>> = const { RefCell::new(Vec::new()) };
        static HIST: RefCell<Vec<POINTER_PEN_INFO>> = RefCell::new(Vec::with_capacity(64));
        static SEEN: Cell<bool> = const { Cell::new(false) };
        static NEAR: Cell<Option<Instant>> = const { Cell::new(None) };
        static ROT180: Cell<bool> = const { Cell::new(false) };
        static HWND_: Cell<HWND> = const { Cell::new(std::ptr::null_mut()) };
        static WANT_TAB: Cell<bool> = const { Cell::new(true) };
        static TAB: Cell<Option<Tab>> = const { Cell::new(None) };
        static ROUTE: Cell<Route> = const { Cell::new(Route { stroke: Src::None, ink_touch: false, tab_touch: false }) };
        /// Ink found a canvas contact and left it to Wintab: when, and its Down event.
        static DEFER: Cell<Option<(Instant, PenEvent)>> = const { Cell::new(None) };
        static IN_PROX: Cell<bool> = const { Cell::new(false) };
        static CALIB: Cell<Calib> = const { Cell::new(CALIB0) };
        /// Last Wintab position in tablet counts and when it came.
        static TAB_RAW: Cell<Option<([f32; 2], Instant)>> = const { Cell::new(None) };
        /// Screen area the pen is mapped to, from Ink's device rectangles.
        static MAP_RECT: Cell<Option<[f32; 4]>> = const { Cell::new(None) };
        /// Per Wintab cursor index: 0 unknown, 1 pen, 2 eraser.
        static ERASER: Cell<[u8; 32]> = const { Cell::new([0; 32]) };
        static INK_TILT: Cell<bool> = const { Cell::new(false) };
        /// When to load Wintab (penload.rs).
        static LOADER: Cell<crate::penload::Loader> = const { Cell::new(crate::penload::Loader::new()) };
    }

    /// Posted to the window to load Wintab outside any pen message.
    const WM_TAB_LOAD: u32 = WM_APP + 0x1f0d;

    /// Feeds the loader and does what it says.
    fn load_step(ev: crate::penload::Ev) {
        use crate::penload::Do;
        let mut l = LOADER.get();
        let d = l.step(ev);
        LOADER.set(l);
        let hwnd = HWND_.get();
        match d {
            Do::Nothing => {}
            Do::Post => unsafe {
                PostMessageW(hwnd, WM_TAB_LOAD, 0, 0);
            },
            Do::Open => {
                let t0 = Instant::now();
                let ok = !hwnd.is_null() && tab_open(hwnd);
                if crate::lat::wakes() {
                    crate::lat::wake(format_args!("wintab load after {ev:?}: open {ok}, {:.1} ms", t0.elapsed().as_secs_f64() * 1000.0));
                }
                load_step(crate::penload::Ev::Opened(ok));
            }
        }
    }

    /// Windows Ink lists a pen device (integrated or external).
    pub fn ink_has_pen() -> bool {
        let mut n = 0u32;
        unsafe {
            if GetPointerDevices(&mut n, std::ptr::null_mut()) == 0 || n == 0 {
                return false;
            }
            let mut v: Vec<POINTER_DEVICE_INFO> = vec![std::mem::zeroed(); n as usize];
            if GetPointerDevices(&mut n, v.as_mut_ptr()) == 0 {
                return false;
            }
            v.iter().take(n as usize).any(|d| d.pointerDeviceType == POINTER_DEVICE_TYPE_INTEGRATED_PEN || d.pointerDeviceType == POINTER_DEVICE_TYPE_EXTERNAL_PEN)
        }
    }

    /// wintab32.dll is in the process (loaded by us or anyone else).
    pub fn wintab_in_process() -> bool {
        let name: Vec<u16> = "wintab32.dll\0".encode_utf16().collect();
        unsafe { !windows_sys::Win32::System::LibraryLoader::GetModuleHandleW(name.as_ptr()).is_null() }
    }

    /// Wintab is on and present but waits for the pen.
    pub fn wintab_waiting() -> bool {
        TAB.get().is_none() && LOADER.get().waiting() && wt::loaded().is_none() && wt::present()
    }

    pub fn set_rotate180(on: bool) {
        ROT180.with(|c| c.set(on));
    }

    /// Feeds a synthetic event through the same queue (self test).
    pub fn inject(e: PenEvent) {
        NEAR.set(Some(Instant::now()));
        QUEUE.with(|q| q.borrow_mut().push(e));
    }

    pub fn install(window: Arc<Window>, hit: HitFn) {
        let Ok(handle) = window.window_handle() else { return };
        let RawWindowHandle::Win32(h) = handle.as_raw() else { return };
        let hwnd = h.hwnd.get() as HWND;
        HIT.with(|c| *c.borrow_mut() = Some(hit));
        WAKE.with(|c| *c.borrow_mut() = Some(window.clone()));
        HWND_.set(hwnd);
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
        load_step(crate::penload::Ev::Start { ink_pen: ink_has_pen() });
    }

    /// Switches Wintab on or off (on by default). Returns whether Wintab is available and
    /// open. Before `install` it only records the choice and reports availability.
    pub fn set_wintab(on: bool) -> bool {
        WANT_TAB.set(on);
        if !on {
            tab_close();
            load_step(crate::penload::Ev::Want(false));
            return false;
        }
        load_step(crate::penload::Ev::Want(true));
        TAB.get().is_some() || (wt::loaded().is_none() && wt::present())
    }

    /// Wintab device name and pressure levels, if the driver offers Wintab (open or not).
    pub fn wintab_info() -> Option<(String, u32)> {
        if let Some(t) = TAB.get() {
            return Some((t.api.device_name(), t.levels));
        }
        let api = wt::loaded()?;
        let (min, max) = api.pressure()?;
        Some((api.device_name(), (max - min + 1) as u32))
    }

    pub fn drain(out: &mut Vec<PenEvent>) {
        QUEUE.with(|q| out.append(&mut q.borrow_mut()));
    }

    pub fn seen() -> bool {
        SEEN.with(|c| c.get())
    }

    /// The pen touches or hovers, or did a moment ago (a hand comes down with it).
    pub fn near() -> bool {
        NEAR.get().is_some_and(|t| t.elapsed() < Duration::from_millis(500))
    }

    fn wake() {
        WAKE.with(|w| {
            if let Some(w) = w.borrow().as_ref() {
                w.request_redraw();
            }
        });
    }

    fn hit(x: f32, y: f32) -> bool {
        HIT.with(|h| h.borrow().as_ref().map(|f| f(x, y)).unwrap_or(false))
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
        let mut twist = if info.penMask & PEN_MASK_ROTATION != 0 { info.rotation as f32 } else { 0.0 };
        if ROT180.with(|c| c.get()) {
            if let Some((_, d)) = rects {
                (sx, sy) = rotate180(sx, sy, [d.left as f32, d.top as f32, d.right as f32, d.bottom as f32]);
                tilt = [-tilt[0], -tilt[1]];
                twist = (twist + 180.0) % 360.0;
            }
        }
        PenEvent {
            phase,
            x: sx - origin.x as f32,
            y: sy - origin.y as f32,
            pressure: pressure.clamp(0.0, 1.0),
            tilt,
            twist,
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
                // Newest first in the buffer.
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

    /// One Ink pen message. Returns true if it is consumed. Left-handed mode consumes every
    /// pen message and leaves canvas or UI to the app.
    fn ink(hwnd: HWND, msg: u32, pid: u32, info: &POINTER_PEN_INFO) -> bool {
        let pi = &info.pointerInfo;
        if TAB.get().is_some() {
            if info.penMask & PEN_MASK_TILT_X != 0 {
                INK_TILT.set(true);
            }
            if let Some((_, d)) = device_rects(pi.sourceDevice) {
                MAP_RECT.set(Some([d.left as f32, d.top as f32, d.right as f32, d.bottom as f32]));
            }
            calibrate(pi.ptPixelLocation.x as f32, pi.ptPixelLocation.y as f32);
        }
        let rot = ROT180.get();
        let active = ACTIVE.get() == Some(pid);
        let contact = pi.pointerFlags & POINTER_FLAG_INCONTACT != 0;
        let mut r = ROUTE.get();
        let consumed = match msg {
            WM_POINTERDOWN => {
                r.ink_touch = true;
                let e = to_event(hwnd, info, PenPhase::Down);
                let live = tab_live();
                let tab_owns = r.tab_touch && r.stroke == Src::Tab;
                // Whichever source sees the contact first decides canvas or UI.
                let canvas = rot || tab_owns || if r.tab_touch && live { false } else { hit(e.x, e.y) };
                if canvas {
                    ACTIVE.set(Some(pid));
                    if tab_owns {
                    } else if live && !r.tab_touch {
                        r.stroke = Src::None;
                        DEFER.set(Some((Instant::now(), e)));
                    } else {
                        r.stroke = Src::Ink;
                        push(e);
                    }
                }
                canvas
            }
            WM_POINTERUPDATE if active => {
                if r.stroke == Src::None {
                    if let Some((at, down)) = DEFER.get() {
                        // Wintab never answered this contact: Ink takes it back.
                        if at.elapsed() > TAKEOVER {
                            DEFER.set(None);
                            r.stroke = Src::Ink;
                            push(down);
                        }
                    }
                }
                if r.stroke == Src::Ink {
                    push_history(hwnd, pid, info);
                }
                if !contact {
                    if r.stroke == Src::Ink {
                        push(to_event(hwnd, info, PenPhase::Up));
                        r.stroke = Src::None;
                    }
                    ACTIVE.set(None);
                    r.ink_touch = false;
                    DEFER.set(None);
                }
                true
            }
            WM_POINTERUPDATE => {
                if !contact {
                    r.ink_touch = false;
                }
                if r.stroke != Src::Tab {
                    if rot {
                        push(to_event(hwnd, info, PenPhase::Hover));
                    } else {
                        LAST.set(Some(to_event(hwnd, info, PenPhase::Move)));
                    }
                }
                rot
            }
            _ => {
                r.ink_touch = false;
                DEFER.set(None);
                if active {
                    if r.stroke == Src::Ink {
                        push(to_event(hwnd, info, PenPhase::Up));
                        r.stroke = Src::None;
                    }
                    ACTIVE.set(None);
                    true
                } else {
                    rot
                }
            }
        };
        ROUTE.set(r);
        if consumed {
            wake();
        }
        consumed
    }

    fn tab_live() -> bool {
        TAB.get().is_some() && IN_PROX.get() && trusted()
    }

    fn trusted() -> bool {
        let c = CALIB.get();
        c.known[0] && c.known[1] && c.hits >= 4
    }

    fn map_rect(t: &Tab) -> [f32; 4] {
        MAP_RECT.get().unwrap_or(t.sys)
    }

    /// Compares the latest Wintab position with the Ink cursor (screen pixels, unrotated).
    fn calibrate(px: f32, py: f32) {
        let Some(t) = TAB.get() else { return };
        let Some((raw, when)) = TAB_RAW.get() else { return };
        if when.elapsed() > Duration::from_millis(30) {
            return;
        }
        let r = map_rect(&t);
        let mut c = CALIB.get();
        let mut worst = 0.0f32;
        for a in 0..2 {
            let f = raw[a] / t.ext[a];
            let (lo, span) = (r[a], r[a + 2] - r[a]);
            let p = if a == 0 { px } else { py };
            let straight = (lo + f * span - p).abs();
            let flipped = (lo + (1.0 - f) * span - p).abs();
            if ((2.0 * f - 1.0) * span).abs() > 96.0 && straight.min(flipped) < 24.0 {
                c.flip[a] = flipped < straight;
                c.known[a] = true;
            }
            worst = worst.max(if c.flip[a] { flipped } else { straight });
        }
        // Fast strokes leave the two streams a few pixels apart; only clear misses count.
        if worst < 24.0 {
            c.hits = c.hits.saturating_add(1);
            c.misses = 0;
        } else if worst > 96.0 {
            c.misses += 1;
            if c.misses >= 16 {
                c = CALIB0;
            }
        }
        CALIB.set(c);
    }

    fn tab_open(hwnd: HWND) -> bool {
        if TAB.get().is_some() {
            return true;
        }
        let Some(api) = wt::api() else { return false };
        let Some((p_min, p_max)) = api.pressure() else { return false };
        let mut lc: wt::LogContext = unsafe { std::mem::zeroed() };
        if !api.get(wt::WTI_DEFSYSCTX, 0, &mut lc) || lc.in_ext[0] <= 0 || lc.in_ext[1] <= 0 {
            return false;
        }
        let mut avail = 0u32;
        api.get(wt::WTI_DEVICES, wt::DVC_PKTDATA, &mut avail);
        let mut ori = [wt::Axis::default(); 3];
        let tilt = avail & wt::PK_ORIENTATION != 0
            && api.get(wt::WTI_DEVICES, wt::DVC_ORIENTATION, &mut ori)
            && ori[0].max > 0
            && ori[1].max > 0;
        let (so, se) = if lc.sys_ext[0] != 0 && lc.sys_ext[1] != 0 {
            (lc.sys_org, lc.sys_ext)
        } else {
            ([lc.out_org[0], lc.out_org[1]], [lc.out_ext[0], lc.out_ext[1]])
        };
        let sys = [so[0] as f32, so[1] as f32, (so[0] + se[0].abs()) as f32, (so[1] + se[1].abs()) as f32];
        let ext = [lc.in_ext[0] as f32, lc.in_ext[1] as f32];
        // The default system context (it keeps moving the cursor as usual) that also posts
        // packets to us, in raw tablet counts for sub pixel positions.
        lc.options |= wt::CXO_MESSAGES;
        lc.msg_base = wt::WT_DEFBASE;
        lc.pkt_data = wt::PACKETDATA | if tilt { wt::PK_ORIENTATION } else { 0 };
        lc.pkt_mode = 0;
        lc.move_mask = lc.pkt_data;
        lc.out_org = [0; 3];
        lc.out_ext = lc.in_ext;
        let fg = unsafe { GetForegroundWindow() } == hwnd;
        let ctx = unsafe { (api.open)(hwnd, &mut lc, fg as i32) };
        if ctx.is_null() {
            return false;
        }
        unsafe {
            // Room for a few frames of packets at 400 Hz so none are dropped.
            for n in [128, 64, 32] {
                if (api.queue_size_set)(ctx, n) != 0 {
                    break;
                }
            }
            if fg {
                (api.overlap)(ctx, 1);
            }
        }
        TAB.set(Some(Tab {
            api,
            ctx,
            stride: if tilt { size_of::<Packet>() } else { wt::PACKET_SHORT },
            ext,
            sys,
            p_min: p_min.max(0) as u32,
            p_span: (p_max - p_min) as f32,
            levels: (p_max - p_min + 1) as u32,
            tilt,
            az_scale: std::f32::consts::TAU / ori[0].max.max(1) as f32,
            alt_scale: std::f32::consts::FRAC_PI_2 / ori[1].max.max(1) as f32,
            twist_scale: if ori[2].max > 0 { 360.0 / (ori[2].max as f32 + 1.0) } else { 0.0 },
        }));
        true
    }

    fn tab_close() {
        if let Some(t) = TAB.take() {
            if end_tab() {
                wake();
            }
            unsafe { (t.api.close)(t.ctx) };
        }
        IN_PROX.set(false);
        CALIB.set(CALIB0);
        TAB_RAW.set(None);
        DEFER.set(None);
    }

    /// Ends a Wintab stroke whose pen went away (proximity, focus, context order). Returns
    /// whether an event was queued.
    fn end_tab() -> bool {
        let mut r = ROUTE.get();
        r.tab_touch = false;
        let mut pushed = false;
        if r.stroke == Src::Tab {
            r.stroke = Src::None;
            if let Some(mut l) = LAST.get() {
                l.phase = PenPhase::Up;
                push(l);
                pushed = true;
            }
        }
        ROUTE.set(r);
        pushed
    }

    /// Drains every queued packet: one WT_PACKET may stand for several.
    fn tab_packets(hwnd: HWND, t: &Tab) {
        let mut buf = [Packet::default(); 64];
        let mut origin = POINT { x: 0, y: 0 };
        unsafe { ClientToScreen(hwnd, &mut origin) };
        let mut pushed = false;
        loop {
            let n = unsafe { (t.api.packets_get)(t.ctx, buf.len() as i32, buf.as_mut_ptr().cast()) }.max(0) as usize;
            if n > 0 {
                NEAR.set(Some(Instant::now()));
            }
            let base = buf.as_ptr().cast::<u8>();
            for i in 0..n.min(buf.len()) {
                // Packets sit `stride` bytes apart. The read stays inside `buf` because the
                // stride is never larger than a full Packet.
                let mut p = unsafe { base.add(i * t.stride).cast::<Packet>().read_unaligned() };
                if t.stride < size_of::<Packet>() {
                    p.azimuth = 0;
                    p.altitude = 0;
                }
                pushed |= tab_packet(hwnd, t, origin, &p);
            }
            if n < buf.len() {
                break;
            }
        }
        if pushed {
            wake();
        }
    }

    fn tab_packet(hwnd: HWND, t: &Tab, origin: POINT, p: &Packet) -> bool {
        if p.status & wt::TPS_PROXIMITY != 0 {
            IN_PROX.set(false);
            return end_tab();
        }
        IN_PROX.set(true);
        SEEN.set(true);
        TAB_RAW.set(Some(([p.x as f32, p.y as f32], Instant::now())));
        let touch = p.buttons & 1 != 0 || p.pressure > t.p_min;
        let mut r = ROUTE.get();
        let mut pushed = false;
        if touch && !r.tab_touch {
            r.tab_touch = true;
            if r.stroke == Src::None && trusted() {
                let e = tab_event(t, origin, p, PenPhase::Down);
                let canvas = if r.ink_touch {
                    // Ink saw the contact first; ACTIVE also covers a pressure bounce
                    // within one Ink contact.
                    ACTIVE.get().is_some()
                } else {
                    // Like Ink messages, only a contact over our own window counts.
                    let (sx, sy) = tab_screen(t, p);
                    let under = unsafe { WindowFromPoint(POINT { x: sx as i32, y: sy as i32 }) };
                    under == hwnd && (ROT180.get() || hit(e.x, e.y))
                };
                if canvas {
                    DEFER.set(None);
                    r.stroke = Src::Tab;
                    push(e);
                    pushed = true;
                }
            }
        } else if touch {
            if r.stroke == Src::Tab {
                push(tab_event(t, origin, p, PenPhase::Move));
                pushed = true;
            }
        } else if r.tab_touch {
            r.tab_touch = false;
            if r.stroke == Src::Tab {
                push(tab_event(t, origin, p, PenPhase::Up));
                r.stroke = Src::None;
                pushed = true;
            }
        }
        ROUTE.set(r);
        pushed
    }

    /// Screen position of a packet before any left-handed rotation, sub pixel.
    fn tab_screen(t: &Tab, p: &Packet) -> (f32, f32) {
        let r = map_rect(t);
        let c = CALIB.get();
        let mut f = [p.x as f32 / t.ext[0], p.y as f32 / t.ext[1]];
        for a in 0..2 {
            if c.flip[a] {
                f[a] = 1.0 - f[a];
            }
        }
        (r[0] + f[0] * (r[2] - r[0]), r[1] + f[1] * (r[3] - r[1]))
    }

    fn tab_event(t: &Tab, origin: POINT, p: &Packet, phase: PenPhase) -> PenEvent {
        let (mut sx, mut sy) = tab_screen(t, p);
        let mut tilt = tab_tilt(t, p);
        let mut twist = if t.tilt { p.twist as f32 * t.twist_scale } else { 0.0 };
        if ROT180.get() {
            (sx, sy) = rotate180(sx, sy, map_rect(t));
            tilt = [-tilt[0], -tilt[1]];
            twist = (twist + 180.0) % 360.0;
        }
        PenEvent {
            phase,
            x: sx - origin.x as f32,
            y: sy - origin.y as f32,
            pressure: (p.pressure.saturating_sub(t.p_min) as f32 / t.p_span).clamp(0.0, 1.0),
            tilt,
            twist,
            barrel: p.buttons & 0b110 != 0,
            eraser: p.status & wt::TPS_INVERT != 0 || is_eraser(t, p.cursor),
        }
    }

    /// Azimuth and altitude to Ink style tilt in degrees (x to the right, y towards the user).
    fn tab_tilt(t: &Tab, p: &Packet) -> [f32; 2] {
        // Some drivers fill orientation for pens without a tilt sensor, so only trust it when
        // Ink reports tilt for the pen as well.
        if !t.tilt || !INK_TILT.get() {
            return [0.0; 2];
        }
        let alt = p.altitude.unsigned_abs() as f32 * t.alt_scale;
        // Pens without a tilt sensor report 0 here; a real pen never lies flat.
        if alt < 0.1 {
            return [0.0; 2];
        }
        let az = p.azimuth as f32 * t.az_scale;
        let ta = alt.tan();
        [(az.sin() / ta).atan().to_degrees(), -(az.cos() / ta).atan().to_degrees()]
    }

    /// Cursors named "eraser" are the eraser end; asked once per cursor index.
    fn is_eraser(t: &Tab, cursor: u32) -> bool {
        let i = cursor as usize;
        if i >= 32 {
            return false;
        }
        let mut v = ERASER.get();
        if v[i] == 0 {
            let mut buf = [0u16; 64];
            let eraser = t.api.get_str(wt::WTI_CURSORS + cursor, wt::CSR_NAME, &mut buf).is_some_and(|s| {
                s.windows(6).any(|w| w.iter().zip(b"eraser").all(|(&c, &b)| c < 128 && (c as u8).to_ascii_lowercase() == b))
            });
            v[i] = if eraser { 2 } else { 1 };
            ERASER.set(v);
        }
        v[i] == 2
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
                NEAR.set(Some(Instant::now()));
                load_step(crate::penload::Ev::PenSeen);
                let mut info: POINTER_PEN_INFO = unsafe { std::mem::zeroed() };
                if unsafe { GetPointerPenInfo(pid, &mut info) } == 0 {
                    return unsafe { DefSubclassProc(hwnd, msg, wparam, lparam) };
                }
                if ink(hwnd, msg, pid, &info) {
                    return 0;
                }
                unsafe { DefSubclassProc(hwnd, msg, wparam, lparam) }
            }
            WM_POINTERLEAVE => {
                if ROT180.with(|c| c.get()) && ACTIVE.with(|c| c.get()).is_none() && ROUTE.get().stroke != Src::Tab {
                    if let Some(mut l) = LAST.with(|c| c.get()) {
                        l.phase = PenPhase::Leave;
                        push(l);
                        wake();
                    }
                }
                unsafe { DefSubclassProc(hwnd, msg, wparam, lparam) }
            }
            WM_POINTERCAPTURECHANGED => {
                if ACTIVE.with(|c| c.take()).is_some() {
                    let mut r = ROUTE.get();
                    r.ink_touch = false;
                    DEFER.set(None);
                    if r.stroke == Src::Ink {
                        r.stroke = Src::None;
                        if let Some(mut l) = LAST.with(|c| c.get()) {
                            l.phase = PenPhase::Up;
                            push(l);
                            wake();
                        }
                    }
                    ROUTE.set(r);
                }
                unsafe { DefSubclassProc(hwnd, msg, wparam, lparam) }
            }
            WM_ACTIVATE => {
                // The Wintab spec: enable the context and put it on top while we have focus.
                if let Some(t) = TAB.get() {
                    let on = (wparam & 0xffff) as u32 != WA_INACTIVE;
                    if !on {
                        IN_PROX.set(false);
                        if end_tab() {
                            wake();
                        }
                    }
                    unsafe {
                        (t.api.enable)(t.ctx, on as i32);
                        if on {
                            (t.api.overlap)(t.ctx, 1);
                        }
                    }
                }
                unsafe { DefSubclassProc(hwnd, msg, wparam, lparam) }
            }
            WM_TAB_LOAD => {
                let stroke = ACTIVE.get().is_some() || ROUTE.get().stroke != Src::None;
                load_step(crate::penload::Ev::Posted { stroke });
                0
            }
            WM_LBUTTONUP | WM_RBUTTONUP => {
                // Not from Ink (mouse, or a pen whose driver has Ink switched off).
                let from_ink = (unsafe { GetMessageExtraInfo() } as u32 & 0xffff_ff00) == 0xff51_5700;
                let (x, y) = ((lparam & 0xffff) as i16 as f32, ((lparam >> 16) & 0xffff) as i16 as f32);
                if !from_ink && LOADER.get().waiting() && hit(x, y) {
                    load_step(crate::penload::Ev::MouseUpOnCanvas);
                }
                unsafe { DefSubclassProc(hwnd, msg, wparam, lparam) }
            }
            WM_DESTROY => {
                tab_close();
                unsafe { DefSubclassProc(hwnd, msg, wparam, lparam) }
            }
            wt::WT_PACKET => match TAB.get() {
                Some(t) if lparam as Hctx == t.ctx => {
                    tab_packets(hwnd, &t);
                    0
                }
                _ => unsafe { DefSubclassProc(hwnd, msg, wparam, lparam) },
            },
            wt::WT_PROXIMITY | wt::WT_CTXOVERLAP => match TAB.get() {
                Some(t) if wparam as Hctx == t.ctx => {
                    // Pen left the context, or another context went on top of ours.
                    let gone = if msg == wt::WT_PROXIMITY {
                        lparam & 0xffff == 0
                    } else {
                        lparam as u32 & wt::CXS_ONTOP == 0
                    };
                    if gone {
                        IN_PROX.set(false);
                        if end_tab() {
                            wake();
                        }
                    }
                    0
                }
                _ => unsafe { DefSubclassProc(hwnd, msg, wparam, lparam) },
            },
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
    pub fn near() -> bool {
        false
    }
    pub fn set_wintab(_on: bool) -> bool {
        false
    }
    pub fn wintab_info() -> Option<(String, u32)> {
        None
    }
    pub fn wintab_waiting() -> bool {
        false
    }
    pub fn ink_has_pen() -> bool {
        false
    }
    pub fn wintab_in_process() -> bool {
        false
    }
}

pub use imp::{drain, inject, install, near, seen, set_rotate180};
// For the app's settings; Wintab is on by default until the app calls these.
#[allow(unused_imports)]
pub use imp::{ink_has_pen, set_wintab, wintab_in_process, wintab_info, wintab_waiting};

#[cfg(all(test, windows))]
mod tests {
    use super::wintab::*;

    /// Needs the tablet driver: loads wintab32.dll and reads the device name and pressure range.
    #[test]
    fn wintab_device_info() {
        let Some(api) = api() else {
            println!("wintab32.dll not available, Windows Ink only");
            return;
        };
        let name = api.device_name();
        let Some((min, max)) = api.pressure() else {
            println!("wintab device {name:?} reports no pressure axis");
            return;
        };
        println!("wintab device: {name:?}, pressure {min}..{max}, {} levels", max - min + 1);
        assert_eq!(Some((name, (max - min + 1) as u32)), super::wintab_info());
        let mut lc: LogContext = unsafe { std::mem::zeroed() };
        if api.get(WTI_DEFSYSCTX, 0, &mut lc) {
            let ctx = String::from_utf16_lossy(&lc.name[..lc.name.iter().position(|&c| c == 0).unwrap_or(40)]);
            println!(
                "system context {ctx:?}: tablet {}x{} counts, screen area {:?} + {:?}, {} Hz",
                lc.in_ext[0], lc.in_ext[1], lc.sys_org, lc.sys_ext, lc.pkt_rate
            );
        }
        let mut pkt = 0u32;
        api.get(WTI_DEVICES, DVC_PKTDATA, &mut pkt);
        println!("packet data 0x{pkt:x}, orientation: {}", pkt & PK_ORIENTATION != 0);
    }
}
