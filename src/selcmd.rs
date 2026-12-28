//! The commands of the Select menu that are more than one line: smooth, border, similar
//! colours, moving and transforming the selection itself, saved selections.

use crate::app::{Action, App, Dialog, Drag, Tool};
use crate::canvas::SEL_XFORM;
use crate::raster::{self, SelMode};
use crate::selmath;

/// Kinds of `Dialog::SelModify` besides grow, shrink and feather.
pub const SMOOTH: u8 = 3;
pub const BORDER: u8 = 4;

#[derive(Clone, Debug, PartialEq)]
pub enum Act {
    /// Free transform of the selection, not of the pixels.
    Transform,
    Smooth(f32),
    Border(f32),
    /// Adds pixels of the colours already selected: touching ones only, or everywhere.
    Colours { touching: bool },
    /// The selection from the active layer's mask.
    FromMask,
    /// Everything a group shows.
    FromGroup,
    /// The window that works out hair and soft edges (refine.rs).
    Refine,
    /// The window with the saved selections.
    Saved,
    Load(usize, SelMode),
    SaveAs(String),
    Rename(usize, String),
    Delete(usize),
}

/// A selection being dragged to another place.
pub struct Moved {
    pub from: [f32; 2],
    pub by: [i32; 2],
}

impl App {
    /// Puts a mask over the selection there is, as one step with this name.
    pub(crate) fn mask_to_selection(&mut self, new: Vec<u8>, mode: SelMode, label: &'static str) {
        let mask = raster::combine(self.canvas.sel.as_ref().map(|s| s.mask.as_slice()), new, mode);
        let outlines = raster::mask_outline(&mask, self.canvas.w, self.canvas.h).unwrap_or_default();
        self.canvas.select(&self.gpu, mask, outlines, label);
    }

    pub(crate) fn sel_act(&mut self, a: Act) {
        let (w, h) = (self.canvas.w, self.canvas.h);
        let needs = matches!(a, Act::Transform | Act::Smooth(_) | Act::Border(_) | Act::Colours { .. });
        if needs && self.canvas.sel.is_none() {
            return self.say("Nothing is selected");
        }
        let mask = self.canvas.sel.as_ref().map_or(&[][..], |s| &s.mask);
        match a {
            Act::Transform => {
                if self.canvas.qm_on {
                    self.say("Leave the quick mask first");
                } else if self.canvas.begin_sel_transform(&self.gpu) {
                    self.say("Transform the selection. Enter applies it, Esc cancels");
                }
            }
            Act::Smooth(r) => {
                let m = selmath::smooth(mask, w, h, r);
                self.mask_to_selection(m, SelMode::Replace, "Smooth selection");
                self.gone();
            }
            Act::Border(r) => {
                let m = selmath::border(mask, w, h, r);
                self.mask_to_selection(m, SelMode::Replace, "Selection border");
                self.gone();
            }
            Act::Colours { touching } => {
                let px = self.wand_pixels();
                let mask = self.canvas.sel.as_ref().map_or(&[][..], |s| &s.mask);
                let m = selmath::by_colour(mask, &px, w, self.wand_tolerance, touching);
                drop(px);
                self.mask_to_selection(m, SelMode::Replace, if touching { "Grow by colour" } else { "Similar colours" });
            }
            Act::FromMask => match self.canvas.read_mask(&self.gpu, self.canvas.active) {
                Some(m) => {
                    let mode = self.sel_mode_now();
                    self.mask_to_selection(m, mode, "Selection from mask");
                }
                None => self.say("The layer has no mask"),
            },
            Act::FromGroup => self.select_group(),
            Act::Refine => self.open_refine(),
            Act::Saved => self.open_saved(),
            a => self.saved_act(a),
        }
    }

    fn gone(&mut self) {
        if self.canvas.sel.is_none() {
            self.say("Nothing is selected any more");
        }
    }

    /// The pixels the colour tools look at: the layer, or the whole picture.
    pub(crate) fn wand_pixels(&mut self) -> Vec<u8> {
        if self.wand_merged || self.canvas.active_no_pixels() {
            self.canvas.read_composite(&mut self.gpu)
        } else {
            self.canvas.read_layer(&self.gpu, self.canvas.active)
        }
    }

    /// Everything painted on the layers of the active group that show.
    fn select_group(&mut self) {
        let top = self.canvas.active;
        let mut all: Option<Vec<u8>> = None;
        for i in self.canvas.block_start(top)..top {
            let l = &self.canvas.layers[i];
            if !l.pixels() || !l.visible {
                continue;
            }
            let m = self.canvas.alpha_mask(&self.gpu, i);
            all = Some(raster::combine(all.as_deref(), m, SelMode::Add));
        }
        match all {
            Some(m) => {
                let mode = self.sel_mode_now();
                self.mask_to_selection(m, mode, "Selection from group");
                self.gone();
            }
            None => self.say("The group is empty"),
        }
    }

    /// A press with a selection tool inside the selection drags it along. False when the
    /// press is none of that.
    pub(crate) fn sel_move_press(&mut self, tool: Tool, d: [f32; 2]) -> bool {
        if !matches!(tool, Tool::RectSel | Tool::EllipseSel | Tool::Lasso) || self.sel_mode_now() != SelMode::Replace || self.canvas.qm_on {
            return false;
        }
        let (w, h) = (self.canvas.w as f32, self.canvas.h as f32);
        let inside = d[0] >= 0.0 && d[1] >= 0.0 && d[0] < w && d[1] < h;
        let hit = |m: &[u8]| m[d[1] as usize * w as usize + d[0] as usize] >= 128;
        if !inside || !self.canvas.sel.as_ref().is_some_and(|s| hit(&s.mask)) {
            return false;
        }
        self.drag = Drag::MoveSel(Moved { from: d, by: [0, 0] });
        true
    }

    /// The selection is let go. Without a move it was a click, which selects nothing.
    pub(crate) fn sel_move_drop(&mut self, m: Moved) {
        if m.by == [0, 0] {
            return self.canvas.deselect(&self.gpu);
        }
        let Some(s) = &self.canvas.sel else { return };
        let mask = selmath::shifted(&s.mask, self.canvas.w, self.canvas.h, m.by);
        let by = m.by.map(|v| v as f32);
        let outlines = s.outlines.iter().map(|o| o.iter().map(|p| [p[0] + by[0], p[1] + by[1]]).collect()).collect();
        self.canvas.select(&self.gpu, mask, outlines, "Move selection");
        self.gone();
    }

    /// Where a point of the selection's outline shows while the selection is dragged or
    /// transformed.
    pub(crate) fn sel_shown(&self, p: [f32; 2]) -> [f32; 2] {
        if let Drag::MoveSel(m) = &self.drag {
            return [p[0] + m.by[0] as f32, p[1] + m.by[1] as f32];
        }
        match &self.canvas.xform {
            Some(x) if x.layer == SEL_XFORM => x.forward(p),
            _ => p,
        }
    }

    /// The diameter of the pen that selects, while the canvas shows it.
    pub(crate) fn sel_pen_size(&self) -> Option<f32> {
        match &self.dialog {
            Dialog::Refine(s) => Some(s.size),
            _ if self.tool == Tool::SelBrush => Some(self.sel_opts.size),
            _ => None,
        }
    }

    /// The Select menu below its first part.
    pub(crate) fn select_menu(&mut self, ui: &mut egui::Ui) {
        self.item(ui, "Smooth...", "", Action::SelModifyDialog(SMOOTH));
        self.item(ui, "Border...", "", Action::SelModifyDialog(BORDER));
        self.item(ui, "Refine edge...", "", Action::Sel(Act::Refine));
        self.item(ui, "Grow by colour", "", Action::Sel(Act::Colours { touching: true }));
        self.item(ui, "Similar colours", "", Action::Sel(Act::Colours { touching: false }));
        ui.separator();
        self.item(ui, "Transform selection", "", Action::Sel(Act::Transform));
        self.item(ui, "From layer mask", "Ctrl+click mask", Action::Sel(Act::FromMask));
        self.item(ui, "Saved selections...", "", Action::Sel(Act::Saved));
    }

    /// What the window for smooth and border does once it is confirmed; None for the
    /// other kinds.
    pub(crate) fn sel_modify_act(kind: u8, r: f32) -> Option<Action> {
        match kind {
            SMOOTH => Some(Action::Sel(Act::Smooth(r))),
            BORDER => Some(Action::Sel(Act::Border(r))),
            _ => None,
        }
    }

    pub(crate) fn sel_dialog_open(&mut self, kind: u8) {
        let r = match kind {
            2 => 8.0,
            SMOOTH => 6.0,
            _ => 4.0,
        };
        self.dialog = Dialog::SelModify { kind, r };
    }
}
