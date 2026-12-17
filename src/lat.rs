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
