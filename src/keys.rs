//! Keyboard shortcuts that can be changed in the preferences. Every command has an id,
//! a label and default keys; changes are stored as `key.<id>=<keys>` in the settings.

use std::collections::HashMap;

use crate::app::{Action, FilterKind, Tool};

#[derive(Clone)]
pub enum Target {
    Act(Action),
    Tool(Tool),
    SwapColors,
    ResetColors,
}

pub struct Cmd {
    pub id: &'static str,
    pub group: &'static str,
    pub label: &'static str,
    /// Default keys, several separated by `|`.
    pub default: &'static str,
    pub target: Target,
}

pub fn commands() -> Vec<Cmd> {
    use Action as A;
    use Target::{Act, Tool as T};
    let c = |id, group, label, default, target| Cmd { id, group, label, default, target };
    vec![
        c("new", "File", "New", "Ctrl+N", Act(A::New)),
        c("open", "File", "Open", "Ctrl+O", Act(A::Open)),
        c("save", "File", "Save", "Ctrl+S", Act(A::Save)),
        c("save_as", "File", "Save as", "Ctrl+Shift+S", Act(A::SaveAs)),
        c("export_png", "File", "Export PNG", "Ctrl+Shift+E", Act(A::ExportPng)),
        c("close", "File", "Close", "Ctrl+W", Act(A::Close)),
        c("prefs", "File", "Preferences", "Ctrl+K", Act(A::Preferences)),
        c("undo", "Edit", "Undo", "Ctrl+Z", Act(A::Undo)),
        c("redo", "Edit", "Redo", "Ctrl+Shift+Z|Ctrl+Y", Act(A::Redo)),
        c("cut", "Edit", "Cut", "Ctrl+X", Act(A::Cut)),
        c("copy", "Edit", "Copy", "Ctrl+C", Act(A::Copy)),
        c("copy_merged", "Edit", "Copy merged", "Ctrl+Shift+C", Act(A::CopyMerged)),
        c("paste", "Edit", "Paste", "Ctrl+V", Act(A::Paste)),
        c("transform", "Edit", "Free transform", "Ctrl+T", Act(A::Transform)),
        c("clear", "Edit", "Clear", "Delete|Backspace", Act(A::ClearLayer)),
        c("fill", "Edit", "Fill with colour", "Alt+Delete|Alt+Backspace", Act(A::FillFg)),
        c("new_layer", "Layer", "New layer", "Ctrl+Shift+N", Act(A::NewLayer)),
        c("duplicate", "Layer", "Duplicate layer", "Ctrl+J", Act(A::DuplicateLayer)),
        c("merge_down", "Layer", "Merge down", "Ctrl+E", Act(A::MergeDown)),
        c("group", "Layer", "Group", "Ctrl+G", Act(A::GroupLayer)),
        c("ungroup", "Layer", "Ungroup", "Ctrl+Shift+G", Act(A::Ungroup)),
        c("clip", "Layer", "Clipping mask", "Ctrl+Alt+G", Act(A::ToggleClip)),
        c("add_mask", "Layer", "Add layer mask", "", Act(A::AddMask)),
        c("image_size", "Image", "Image size", "Ctrl+Alt+I", Act(A::ImageSizeDialog)),
        c("canvas_size", "Image", "Canvas size", "Ctrl+Alt+C", Act(A::CanvasSizeDialog)),
        c("levels", "Image", "Levels", "Ctrl+L", Act(A::LevelsDialog)),
        c("curves", "Image", "Curves", "Ctrl+M", Act(A::CurvesDialog)),
        c("huesat", "Image", "Hue / saturation", "Ctrl+U", Act(A::Filter(FilterKind::HueSat))),
        c("invert", "Image", "Invert", "Ctrl+I", Act(A::Invert)),
        c("select_all", "Select", "Select all", "Ctrl+A", Act(A::SelectAll)),
        c("deselect", "Select", "Deselect", "Ctrl+D", Act(A::Deselect)),
        c("invert_sel", "Select", "Invert selection", "Ctrl+Shift+I", Act(A::InvertSel)),
        c("fit", "View", "Fit to window", "Ctrl+0", Act(A::Fit)),
        c("actual", "View", "Actual pixels", "Ctrl+1", Act(A::ActualSize)),
        c("zoom_in", "View", "Zoom in", "Ctrl+Plus|Ctrl+=", Act(A::ZoomIn)),
        c("zoom_out", "View", "Zoom out", "Ctrl+-", Act(A::ZoomOut)),
        c("rot_left", "View", "Rotate view left", "Ctrl+[", Act(A::RotateBy(-15.0))),
        c("rot_right", "View", "Rotate view right", "Ctrl+]", Act(A::RotateBy(15.0))),
        c("mirror", "View", "Mirror view", "F", Act(A::FlipView)),
        c("toggle_ui", "View", "Hide all panels", "Tab", Act(A::ToggleUi)),
        c("palette", "View", "Command palette", "Ctrl+Shift+P", Act(A::CommandPalette)),
        c("dock", "View", "Show or hide the dock", "Ctrl+Shift+D", Act(A::ToggleDock)),
        c("focus", "View", "Focus mode", "F11", Act(A::FocusMode)),
        c("grid", "View", "Show grid", "Ctrl+'", Act(A::ToggleGrid)),
        c("guides", "View", "Show guides", "Ctrl+;", Act(A::ToggleGuides)),
        c("rulers", "View", "Show rulers", "Ctrl+R", Act(A::ToggleRulers)),
        c("navigator", "View", "Navigator", "", Act(A::ToggleNavigator)),
        c("t_brush", "Tools", "Brush", "B", T(Tool::Brush)),
        c("t_eraser", "Tools", "Eraser", "E", T(Tool::Eraser)),
        c("t_fill", "Tools", "Fill", "G", T(Tool::Fill)),
        c("t_gradient", "Tools", "Gradient", "Shift+G", T(Tool::Gradient)),
        c("t_picker", "Tools", "Eyedropper", "I", T(Tool::Picker)),
        c("t_move", "Tools", "Move", "V", T(Tool::Move)),
        c("t_rect", "Tools", "Rectangle select", "M", T(Tool::RectSel)),
        c("t_ellipse", "Tools", "Ellipse select", "Shift+M", T(Tool::EllipseSel)),
        c("t_lasso", "Tools", "Lasso", "L", T(Tool::Lasso)),
        c("t_lasso_fill", "Tools", "Lasso fill", "Shift+L", T(Tool::LassoFill)),
        c("t_wand", "Tools", "Magic wand", "W", T(Tool::Wand)),
        c("t_shape", "Tools", "Line and shapes", "U", T(Tool::Shape)),
        c("t_text", "Tools", "Text", "T", T(Tool::Text)),
        c("t_hand", "Tools", "Hand", "H", T(Tool::Hand)),
        c("t_zoom", "Tools", "Zoom", "Z", T(Tool::Zoom)),
        c("swap", "Colour", "Swap colours", "X", Target::SwapColors),
        c("reset", "Colour", "Black and white", "D", Target::ResetColors),
    ]
}

/// Text for a key press, as shown in menus: "Ctrl+Shift+E", "F", "Delete".
pub fn combo(ctrl: bool, shift: bool, alt: bool, key: &str) -> String {
    let mut s = String::new();
    if ctrl {
        s.push_str("Ctrl+");
    }
    if alt {
        s.push_str("Alt+");
    }
    if shift {
        s.push_str("Shift+");
    }
    let k = match key {
        "+" => "Plus".to_string(),
        k if k.chars().count() == 1 => k.to_uppercase(),
        k => k.to_string(),
    };
    s.push_str(&k);
    s
}

pub struct Keymap {
    pub cmds: Vec<Cmd>,
    /// Keys per command (index into `cmds`), several allowed.
    keys: Vec<Vec<String>>,
    lookup: HashMap<String, usize>,
}

impl Keymap {
    pub fn new(settings: &crate::settings::Settings) -> Self {
        let cmds = commands();
        let keys = cmds
            .iter()
            .map(|c| {
                let k = format!("key.{}", c.id);
                let stored = settings.text(&k);
                let src = if settings.has(&k) { stored } else { c.default };
                split(src)
            })
            .collect();
        let mut m = Self { cmds, keys, lookup: HashMap::new() };
        m.rebuild();
        m
    }

    fn rebuild(&mut self) {
        self.lookup.clear();
        for (i, ks) in self.keys.iter().enumerate() {
            for k in ks {
                self.lookup.entry(k.clone()).or_insert(i);
            }
        }
    }

    pub fn find(&self, combo: &str) -> Option<&Cmd> {
        self.lookup.get(combo).map(|&i| &self.cmds[i])
    }

    /// First key of the command that runs `a`, for menus.
    /// Whether the action has a command in the keymap (with or without keys).
    pub fn knows(&self, a: &Action) -> bool {
        self.cmds.iter().any(|c| matches!(&c.target, Target::Act(x) if x == a))
    }

    pub fn label_for(&self, a: &Action) -> Option<&str> {
        let i = self.cmds.iter().position(|c| matches!(&c.target, Target::Act(x) if x == a))?;
        self.keys[i].first().map(String::as_str)
    }

    pub fn keys(&self, i: usize) -> String {
        self.keys[i].join(", ")
    }

    /// Gives command `i` exactly this key, taking it away from any other command.
    /// Returns the label of the command that lost it.
    pub fn assign(&mut self, i: usize, combo: String, settings: &mut crate::settings::Settings) -> Option<&'static str> {
        let mut lost = None;
        for j in 0..self.keys.len() {
            if j != i && self.keys[j].contains(&combo) {
                self.keys[j].retain(|k| *k != combo);
                settings.set(&format!("key.{}", self.cmds[j].id), self.keys[j].join("|"));
                lost = Some(self.cmds[j].label);
            }
        }
        self.keys[i] = vec![combo];
        settings.set(&format!("key.{}", self.cmds[i].id), self.keys[i].join("|"));
        self.rebuild();
        lost
    }

    pub fn clear(&mut self, i: usize, settings: &mut crate::settings::Settings) {
        self.keys[i].clear();
        settings.set(&format!("key.{}", self.cmds[i].id), "");
        self.rebuild();
    }

    pub fn reset_all(&mut self, settings: &mut crate::settings::Settings) {
        for (i, c) in self.cmds.iter().enumerate() {
            self.keys[i] = split(c.default);
            settings.remove(&format!("key.{}", c.id));
        }
        self.rebuild();
    }
}

fn split(s: &str) -> Vec<String> {
    s.split('|').map(str::trim).filter(|k| !k.is_empty()).map(String::from).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_have_no_clashes() {
        let mut seen = HashMap::new();
        for c in commands() {
            for k in split(c.default) {
                assert!(seen.insert(k.clone(), c.id).is_none(), "{k} used twice");
            }
        }
    }

    #[test]
    fn combo_text() {
        assert_eq!(combo(true, true, false, "e"), "Ctrl+Shift+E");
        assert_eq!(combo(true, false, false, "+"), "Ctrl+Plus");
        assert_eq!(combo(false, false, true, "Delete"), "Alt+Delete");
    }
}
