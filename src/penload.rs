//! When to load Wintab. wintab32.dll sets a timer that wakes the app every second for as
//! long as it is loaded, so it is loaded only once a pen shows up:
//!
//! - Windows Ink reports the pen (hovering is enough). The load is posted as a message of
//!   its own, so it never runs inside the pen message, and it waits while a stroke is in
//!   progress. That stroke stays with Ink; Wintab can only start the next one (see `Route`
//!   in pen.rs), so a stroke never changes source half way.
//! - Ink lists no pen device when fude starts (a driver with Windows Ink switched off often
//!   hides the pen from Ink): Wintab loads right away, as before.
//! - Ink lists a pen but never reports it (Ink off in a driver that still lists it): the
//!   first mouse button release on the canvas that does not come from Ink loads it, so the
//!   strokes after it get the full pressure range.
//!
//! The setting wintab=0 keeps Wintab out entirely, wintab=1 (the default) is the above.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Ev {
    /// The window is ready. `ink_pen`: Windows Ink lists a pen device.
    Start { ink_pen: bool },
    /// Ink sent a pen message.
    PenSeen,
    /// A mouse button came up over the canvas and did not come from Ink.
    MouseUpOnCanvas,
    /// The posted load message arrived. `stroke`: a pen stroke is in progress.
    Posted { stroke: bool },
    /// The load was tried: whether the context is open.
    Opened(bool),
    /// The Wintab setting changed.
    Want(bool),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Do {
    Nothing,
    /// Post the load message to the window.
    Post,
    /// Load and open Wintab now.
    Open,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Loader {
    pub want: bool,
    pub open: bool,
    /// Tried and failed (no driver): no new attempt until the setting changes.
    tried: bool,
    posted: bool,
    started: bool,
    ink_pen: bool,
}

impl Loader {
    pub const fn new() -> Self {
        Loader { want: true, open: false, tried: false, posted: false, started: false, ink_pen: false }
    }

    /// Waiting for a pen before loading.
    pub fn waiting(&self) -> bool {
        self.want && !self.open && !self.tried
    }

    pub fn step(&mut self, ev: Ev) -> Do {
        match ev {
            Ev::Start { ink_pen } => {
                self.started = true;
                self.ink_pen = ink_pen;
                if self.want && !ink_pen { Do::Open } else { Do::Nothing }
            }
            Ev::PenSeen | Ev::MouseUpOnCanvas => {
                if self.started && self.waiting() && !self.posted {
                    self.posted = true;
                    Do::Post
                } else {
                    Do::Nothing
                }
            }
            Ev::Posted { stroke } => {
                self.posted = false;
                // During a stroke: the next pen message asks again.
                if self.waiting() && !stroke { Do::Open } else { Do::Nothing }
            }
            Ev::Opened(ok) => {
                self.open = ok;
                self.tried = !ok;
                Do::Nothing
            }
            Ev::Want(on) => {
                self.want = on;
                self.tried = false;
                if !on {
                    self.open = false;
                }
                if on && self.started && !self.open && !self.ink_pen { Do::Open } else { Do::Nothing }
            }
        }
    }
}

impl Default for Loader {
    fn default() -> Self {
        Self::new()
    }
}

/// The steps the self test walks through: (event, what must follow).
pub fn script() -> Vec<(Ev, Do)> {
    vec![
        (Ev::Start { ink_pen: true }, Do::Nothing),
        (Ev::PenSeen, Do::Post),
        (Ev::PenSeen, Do::Nothing),
        (Ev::Posted { stroke: true }, Do::Nothing),
        (Ev::PenSeen, Do::Post),
        (Ev::Posted { stroke: false }, Do::Open),
        (Ev::Opened(true), Do::Nothing),
        (Ev::PenSeen, Do::Nothing),
        (Ev::MouseUpOnCanvas, Do::Nothing),
        (Ev::Want(false), Do::Nothing),
        (Ev::PenSeen, Do::Nothing),
        (Ev::Want(true), Do::Nothing),
        (Ev::MouseUpOnCanvas, Do::Post),
        (Ev::Posted { stroke: false }, Do::Open),
        (Ev::Opened(false), Do::Nothing),
        (Ev::PenSeen, Do::Nothing),
    ]
}

/// Runs `script` on a fresh loader; the first step that went otherwise, if any.
pub fn check_script() -> Option<(usize, Ev, Do)> {
    let mut l = Loader::new();
    script().into_iter().enumerate().find_map(|(i, (ev, want))| {
        let got = l.step(ev);
        (got != want).then_some((i, ev, got))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wintab_waits_for_the_pen_and_never_opens_during_a_stroke() {
        assert_eq!(check_script(), None);
    }

    #[test]
    fn without_an_ink_pen_wintab_opens_at_start() {
        let mut l = Loader::new();
        assert_eq!(l.step(Ev::Start { ink_pen: false }), Do::Open);
        let mut off = Loader::new();
        off.step(Ev::Want(false));
        assert_eq!(off.step(Ev::Start { ink_pen: false }), Do::Nothing);
        assert_eq!(off.step(Ev::PenSeen), Do::Nothing);
    }
}
