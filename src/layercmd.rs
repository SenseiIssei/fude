//! Commands around the layer list: aligning and spreading layers, links, locks, colour
//! marks, layer comps and stamps, and what a locked layer refuses.

use crate::app::{Action, App, Tool};
use crate::canvas::{ALIGN, lock, LOCKED_ALL, LOCKED_PIXELS, LOCKED_PLACE};
use crate::keys::{Cmd, Target};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LayerCmd {
    /// A position in `ALIGN`.
    Align(u8),
    /// Spread evenly, downwards or across.
    Distribute(bool),
    Link(bool),
    /// Switches a `lock::` bit.
    Lock(u8),
    /// A position in `MARKS`.
    Mark(u8),
    /// A new layer with the picture of all, or of the active layer and what is below.
    Stamp(bool),
    NewComp,
    NextComp,
}

/// Colour marks and what the panel draws for them, in Photoshop's order.
pub const MARKS: [(&str, [u8; 3]); 8] = [
    ("None", [0, 0, 0]),
    ("Red", [214, 72, 72]),
    ("Orange", [222, 138, 58]),
    ("Yellow", [206, 184, 62]),
    ("Green", [96, 170, 88]),
    ("Blue", [82, 130, 214]),
    ("Violet", [150, 104, 204]),
    ("Gray", [136, 136, 140]),
];

pub const LOCKS: [(u8, &str); 3] = [(lock::PIXELS, "Lock pixels"), (lock::POSITION, "Lock position"), (lock::ALL, "Lock all")];

pub fn commands() -> impl Iterator<Item = Cmd> {
    use LayerCmd as L;
    let c = |id, label, default, a| Cmd { id, group: "Layer", label, default, krita: "=", target: Target::Act(Action::Layers(a)) };
    [
        c("align_left", "Align left edges", "", L::Align(0)),
        c("align_centre", "Align horizontal centres", "", L::Align(1)),
        c("align_right", "Align right edges", "", L::Align(2)),
        c("align_top", "Align top edges", "", L::Align(3)),
        c("align_middle", "Align vertical centres", "", L::Align(4)),
        c("align_bottom", "Align bottom edges", "", L::Align(5)),
        c("distribute_h", "Distribute layers horizontally", "", L::Distribute(false)),
        c("distribute_v", "Distribute layers vertically", "", L::Distribute(true)),
        c("link_layers", "Link layers", "", L::Link(true)),
        c("unlink_layers", "Unlink layers", "", L::Link(false)),
        c("lock_pixels", "Lock or unlock the pixels of a layer", "", L::Lock(lock::PIXELS)),
        c("lock_position", "Lock or unlock the position of a layer", "", L::Lock(lock::POSITION)),
        c("lock_all", "Lock or unlock a layer", "Ctrl+/", L::Lock(lock::ALL)),
        c("stamp_visible", "Stamp visible into a new layer", "Ctrl+Alt+Shift+E", L::Stamp(false)),
        c("stamp_below", "Stamp this layer and all below into a new layer", "", L::Stamp(true)),
        c("comp_new", "New layer comp", "", L::NewComp),
        c("comp_next", "Show the next layer comp", "", L::NextComp),
    ]
    .into_iter()
}

impl App {
    pub(crate) fn layer_cmd(&mut self, c: LayerCmd) {
        let canvas = &mut self.canvas;
        match c {
            LayerCmd::Align(how) => {
                let to = if canvas.sel.is_some() { "the selection" } else if canvas.several() { "each other" } else { "the canvas" };
                let msg = match canvas.align(&mut self.gpu, how) {
                    Some(true) => format!("{} aligned with {to}", ALIGN[how as usize % 6]),
                    Some(false) => "Already aligned".into(),
                    None => "Nothing to align: the layer is empty or locked in its place".into(),
                };
                self.say(msg);
            }
            LayerCmd::Distribute(down) => match canvas.distribute(&mut self.gpu, down) {
                Some(true) => self.say("Layers spread evenly"),
                Some(false) => self.say("Already spread evenly"),
                None => self.say("Select at least three layers with paint to spread them"),
            },
            LayerCmd::Link(true) if !canvas.several() => self.say("Select the layers to link first (Ctrl+click in the layers panel)"),
            LayerCmd::Link(on) => {
                if canvas.link_picks(on) {
                    self.say(if on { "Linked: these layers move together now" } else { "Unlinked" });
                }
            }
            LayerCmd::Lock(bit) => {
                let on = canvas.lock_picks(bit);
                let what = match bit {
                    lock::PIXELS => "Pixels",
                    lock::POSITION => "Position",
                    _ => "Layer",
                };
                self.say(format!("{what} {}", if on { "locked" } else { "unlocked" }));
            }
            LayerCmd::Mark(k) => {
                canvas.change_picks("Colour mark", |l| l.tags.mark = k);
            }
            LayerCmd::Stamp(below) => {
                if !canvas.stamp_layers(&mut self.gpu, below) {
                    self.say("Nothing is shown there");
                }
            }
            LayerCmd::NewComp => {
                let name = std::mem::take(&mut self.ui.layers.comp_name);
                if self.canvas.add_comp(&name) {
                    self.say("Layer comp kept: which layers show, their opacity, mode and style");
                } else {
                    self.say("There is no room for more layer comps");
                }
            }
            LayerCmd::NextComp => {
                let n = canvas.comps.len();
                if n == 0 {
                    self.say("There are no layer comps yet");
                    return;
                }
                let k = (0..n).find(|&k| canvas.shows_comp(k)).map_or(0, |k| (k + 1) % n);
                canvas.show_comp(k);
                let name = canvas.comps[k].name.clone();
                self.say(format!("Layer comp: {name}"));
            }
        }
    }

    /// Why a lock keeps command `a` from running, if one does.
    pub(crate) fn lock_refuses(&self, a: &Action) -> Option<&'static str> {
        use Action as A;
        let c = &self.canvas;
        let i = c.active;
        if i >= c.layers.len() {
            return None;
        }
        // Without a lock anywhere this ends here.
        if c.layers.iter().all(|l| l.tags.lock == 0) {
            return None;
        }
        use crate::{object::Cmd as Obj, pathui::Cmd as Shape, xformui::Act as Xf};
        let flips = matches!(a, A::FlipLayerH | A::FlipLayerV);
        let xform = matches!(a, A::Transform | A::Xf(Xf::Begin(_) | Xf::Again)) && c.xform.is_none();
        let paints = flips
            || matches!(
                a,
                A::Cut | A::ClearLayer | A::FillFg | A::FillBg | A::Filter(_) | A::Liquify | A::Invert | A::Desaturate | A::LevelsDialog | A::CurvesDialog | A::Tint(_) | A::ApplyMask | A::ContentFill | A::RasterizeStyle
            )
            || matches!(a, A::LastFilter | A::Fade | A::AutoLevels(_) | A::RasterizeLayer | A::RelinkFile)
            || matches!(a, A::Path(Shape::RoundCorners | Shape::Join(_) | Shape::ToShapes | Shape::DeletePoint | Shape::TurnPoint | Shape::EditRays))
            || matches!(a, A::Object(Obj::Edit | Obj::Replace | Obj::Split))
            || xform;
        if paints && c.locked(i, if c.painting_mask() { lock::ALL } else { lock::PIXELS }) {
            return Some(LOCKED_PIXELS);
        }
        if (flips || xform) && c.locked(i, lock::POSITION) {
            return Some(LOCKED_PLACE);
        }
        if matches!(a, A::EditAdjust | A::EditFill) && c.locked(i, lock::ALL) {
            return Some(LOCKED_ALL);
        }
        if matches!(a, A::DeleteLayer | A::MergeDown) && c.picks().iter().any(|&k| c.locked(k, lock::ALL)) {
            return Some(LOCKED_ALL);
        }
        None
    }

    /// Why a lock keeps a tool from painting on the active layer, if one does.
    pub(crate) fn lock_refuses_tool(&self, tool: Tool) -> Option<&'static str> {
        let c = &self.canvas;
        let paints = matches!(tool, Tool::Brush | Tool::Eraser | Tool::Fill | Tool::LassoFill | Tool::Shape | Tool::Gradient | Tool::Clone | Tool::Heal | Tool::Tone);
        let bit = if c.painting_mask() { lock::ALL } else { lock::PIXELS };
        let shape = tool == Tool::Path && matches!(c.active_source(), Some(crate::source::Source::Vector(_)));
        ((paints && !c.qm_on || shape) && c.active < c.layers.len() && c.locked(c.active, bit)).then_some(LOCKED_PIXELS)
    }
}
