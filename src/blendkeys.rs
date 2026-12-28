//! The layer blend mode from the keyboard and the command palette: one command per mode
//! with the keys Photoshop and Krita share (Shift+Alt+letter), and stepping through the
//! list (Shift+Plus and Shift+Minus in Photoshop, with Alt in Krita).

use crate::app::{Action, App};
use crate::canvas::{BLEND_MENU, BLEND_NAMES};
use crate::keys::{Cmd, Target};

/// (id, label, letter with Shift+Alt, blend index), in the menu's order.
const MODES: [(&str, &str, &str, u32); 31] = [
    ("blend_normal", "Blend mode: Normal", "Alt+Shift+N", 0),
    ("blend_dissolve", "Blend mode: Dissolve", "Alt+Shift+I", 26),
    ("blend_darken", "Blend mode: Darken", "Alt+Shift+K", 4),
    ("blend_multiply", "Blend mode: Multiply", "Alt+Shift+M", 1),
    ("blend_color_burn", "Blend mode: Color Burn", "Alt+Shift+B", 7),
    ("blend_linear_burn", "Blend mode: Linear Burn", "Alt+Shift+A", 18),
    ("blend_gamma_dark", "Blend mode: Gamma Dark", "", 30),
    ("blend_darker_color", "Blend mode: Darker Color", "", 24),
    ("blend_lighten", "Blend mode: Lighten", "Alt+Shift+G", 5),
    ("blend_screen", "Blend mode: Screen", "Alt+Shift+S", 2),
    ("blend_color_dodge", "Blend mode: Color Dodge", "Alt+Shift+D", 6),
    ("blend_add", "Blend mode: Add (Linear Dodge)", "Alt+Shift+W", 12),
    ("blend_easy_dodge", "Blend mode: Easy Dodge", "", 29),
    ("blend_lighter_color", "Blend mode: Lighter Color", "", 25),
    ("blend_overlay", "Blend mode: Overlay", "Alt+Shift+O", 3),
    ("blend_soft_light", "Blend mode: Soft Light", "Alt+Shift+F", 9),
    ("blend_hard_light", "Blend mode: Hard Light", "Alt+Shift+H", 8),
    ("blend_vivid_light", "Blend mode: Vivid Light", "Alt+Shift+V", 20),
    ("blend_linear_light", "Blend mode: Linear Light", "Alt+Shift+J", 19),
    ("blend_pin_light", "Blend mode: Pin Light", "Alt+Shift+Z", 21),
    ("blend_hard_mix", "Blend mode: Hard Mix", "Alt+Shift+L", 22),
    ("blend_grain_merge", "Blend mode: Grain Merge", "", 27),
    ("blend_difference", "Blend mode: Difference", "Alt+Shift+E", 10),
    ("blend_exclusion", "Blend mode: Exclusion", "Alt+Shift+X", 11),
    ("blend_subtract", "Blend mode: Subtract", "", 13),
    ("blend_divide", "Blend mode: Divide", "", 23),
    ("blend_grain_extract", "Blend mode: Grain Extract", "", 28),
    ("blend_hue", "Blend mode: Hue", "Alt+Shift+U", 14),
    ("blend_saturation", "Blend mode: Saturation", "Alt+Shift+T", 15),
    ("blend_color", "Blend mode: Color", "Alt+Shift+C", 16),
    ("blend_luminosity", "Blend mode: Luminosity", "Alt+Shift+Y", 17),
];

pub fn commands() -> impl Iterator<Item = Cmd> {
    let c = |id, label, default, krita, a| Cmd { id, group: "Blend mode", label, default, krita, target: Target::Act(a) };
    // Shift+= is the plus key on keyboards that have plus above the equals sign.
    let steps = [
        c("blend_next", "Next blend mode", "Shift+Plus|Shift+=", "Alt+Shift+Plus|Alt+Shift+=", Action::BlendStep(true)),
        c("blend_prev", "Previous blend mode", "Shift+-", "Alt+Shift+-", Action::BlendStep(false)),
    ];
    steps.into_iter().chain(MODES.iter().map(move |&(id, label, key, m)| c(id, label, key, "=", Action::Blend(m))))
}

impl App {
    /// Gives the picked layers a blend mode, as one history step.
    pub(crate) fn set_layer_blend(&mut self, mode: u32) {
        self.canvas.change_picks("Layer properties", |l| l.blend = mode);
        self.say(format!("Blend mode: {}", BLEND_NAMES[mode as usize]));
    }

    /// The next or previous mode in the menu's order, round and round.
    pub(crate) fn step_layer_blend(&mut self, next: bool) {
        let order: Vec<u32> = BLEND_MENU.iter().flat_map(|g| g.iter().copied()).collect();
        let at = order.iter().position(|&m| m == self.canvas.layers[self.canvas.active].blend).unwrap_or(0);
        self.set_layer_blend(order[(at + if next { 1 } else { order.len() - 1 }) % order.len()]);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_mode_has_a_command_in_menu_order() {
        let menu: Vec<u32> = BLEND_MENU.iter().flat_map(|g| g.iter().copied()).collect();
        assert_eq!(MODES.map(|m| m.3).to_vec(), menu);
        for (_, label, _, m) in MODES {
            assert!(label.contains(BLEND_NAMES[m as usize]), "{label}");
        }
    }
}
