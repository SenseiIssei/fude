//! `--latency`: how long input waits for the picture. From the first pointer or pen event
//! after a present to the next present, split into the parts of the frame. Prints a line
//! every 120 frames that carried input. Off by default: then every call is one load.

use std::cell::RefCell;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Instant;

static ON: AtomicBool = AtomicBool::new(false);

const PARTS: [&str; 5] = ["input", "ui", "actions", "draw", "present"];

struct Lat {
    pending: Option<Instant>,
    start: Option<Instant>,
    last: Option<Instant>,
    part: [u64; 5],
    samples: Vec<u32>,
}

thread_local! {
    static L: RefCell<Lat> = const { RefCell::new(Lat { pending: None, start: None, last: None, part: [0; 5], samples: Vec::new() }) };
}

pub fn enable() {
    ON.store(true, Ordering::Relaxed);
}

#[inline]
fn on() -> bool {
    ON.load(Ordering::Relaxed)
}

/// A pointer or pen event arrived; the clock starts at the first one since the last present.
#[inline]
pub fn input() {
    if on() {
        L.with(|l| {
            l.borrow_mut().pending.get_or_insert_with(Instant::now);
        });
    }
}

/// A frame starts.
#[inline]
pub fn frame() {
    if on() {
        L.with(|l| {
            let mut l = l.borrow_mut();
            let now = Instant::now();
            l.start = Some(now);
            l.last = Some(now);
        });
    }
}

/// Part `k` of the frame (see PARTS) is done.
#[inline]
pub fn mark(k: usize) {
    if !on() {
        return;
    }
    L.with(|l| {
        let mut l = l.borrow_mut();
        let now = Instant::now();
        if let Some(t) = l.last.replace(now) {
            if l.pending.is_some() {
                l.part[k] += (now - t).as_micros() as u64;
            }
        }
        if k + 1 == PARTS.len() {
            if let Some(t) = l.pending.take() {
                let us = (now - t).as_micros().min(u32::MAX as u128) as u32;
                l.samples.push(us);
                if l.samples.len() >= 120 {
                    report(&mut l);
                }
            }
        }
    });
}

fn report(l: &mut Lat) {
    let n = l.samples.len() as u64;
    l.samples.sort_unstable();
    let at = |q: f32| l.samples[((l.samples.len() - 1) as f32 * q) as usize] as f32 / 1000.0;
    let parts: Vec<String> = PARTS.iter().zip(l.part).map(|(p, us)| format!("{p} {:.2}", us as f32 / n as f32 / 1000.0)).collect();
    println!(
        "latency over {n} frames: median {:.2} ms, 95 % {:.2} ms, max {:.2} ms; per frame (ms): {}",
        at(0.5),
        at(0.95),
        at(1.0),
        parts.join(", ")
    );
    l.samples.clear();
    l.part = [0; 5];
}

/// `--wakes`: one line per frame and per window event that is not pointer motion, with the
/// time since start and what asked for it, to find what wakes an idle window.
static WAKES: AtomicBool = AtomicBool::new(false);

thread_local! {
    static T0: Instant = Instant::now();
}

pub fn enable_wakes() {
    WAKES.store(true, Ordering::Relaxed);
    T0.with(|_| {});
}

#[inline]
pub fn wakes() -> bool {
    WAKES.load(Ordering::Relaxed)
}

pub fn wake(what: std::fmt::Arguments) {
    if wakes() {
        let t = T0.with(|t| t.elapsed().as_secs_f32());
        eprintln!("{t:9.3} {what}");
    }
}

/// Diagnostic only: logs every message the main thread takes from its queue, with the
/// class of the window it is for, to find wake-ups that never reach a window event.
#[cfg(windows)]
pub fn hook_messages() {
    use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
    use windows_sys::Win32::System::Threading::GetCurrentThreadId;
    use windows_sys::Win32::UI::WindowsAndMessaging::{CallNextHookEx, GetClassNameW, SetWindowsHookExW, MSG, WH_GETMESSAGE};
    unsafe extern "system" fn hook(code: i32, w: WPARAM, l: LPARAM) -> LRESULT {
        if code >= 0 && l != 0 {
            let m = unsafe { &*(l as *const MSG) };
            if !matches!(m.message, 0x0200 | 0x0084 | 0x0020 | 0x000F) {
                let mut buf = [0u16; 64];
                let n = if m.hwnd.is_null() { 0 } else { unsafe { GetClassNameW(m.hwnd as HWND, buf.as_mut_ptr(), 64) } };
                let class = String::from_utf16_lossy(&buf[..n.max(0) as usize]);
                let mut module = String::new();
                if m.message == 0x0113 && m.lParam != 0 {
                    use windows_sys::Win32::System::LibraryLoader::{GetModuleFileNameW, GetModuleHandleExW, GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS, GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT};
                    let mut hm = std::ptr::null_mut();
                    let flags = GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS | GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT;
                    if unsafe { GetModuleHandleExW(flags, m.lParam as *const u16, &mut hm) } != 0 {
                        let mut name = [0u16; 260];
                        let n = unsafe { GetModuleFileNameW(hm, name.as_mut_ptr(), 260) };
                        module = String::from_utf16_lossy(&name[..n as usize]);
                    }
                }
                wake(format_args!("queue 0x{:04x} class '{class}' w {:x} l {:x} {module}", m.message, m.wParam, m.lParam));
            }
        }
        unsafe { CallNextHookEx(std::ptr::null_mut(), code, w, l) }
    }
    unsafe { SetWindowsHookExW(WH_GETMESSAGE, Some(hook), std::ptr::null_mut(), GetCurrentThreadId()) };
}
