//! Saved selections: masks kept under a name with the document. They are packed in
//! memory and only unpacked for the moment one is used. In a .fude file they are the
//! block "CHAN", in a PSD the alpha channels behind the picture.

use std::sync::Arc;

use egui::{Align2, Context};

use crate::app::{Action, App, Dialog};
use crate::canvas::{Canvas, Op};
use crate::raster::SelMode;
use crate::selcmd::Act;
use crate::theme::{self, Btn, Tip};

/// More than this no file format takes: a PSD holds 56 channels, four are the picture.
pub const MAX: usize = 52;

#[derive(Clone, Debug, PartialEq)]
pub struct Saved {
    pub name: String,
    /// The mask, one byte a pixel of the whole picture, deflated.
    data: Arc<[u8]>,
}

impl Saved {
    pub fn new(name: &str, mask: &[u8]) -> Self {
        Self { name: name.into(), data: miniz_oxide::deflate::compress_to_vec(mask, 2).into() }
    }

    /// The mask. A damaged one comes back empty, but always `n` long.
    pub fn mask(&self, n: usize) -> Vec<u8> {
        let mut m = miniz_oxide::inflate::decompress_to_vec_with_limit(&self.data, n).unwrap_or_default();
        m.resize(n, 0);
        m
    }

    pub fn bytes(&self) -> u64 {
        (self.data.len() + self.name.len() + 48) as u64
    }
}

/// What the block "CHAN" holds.
pub fn write(list: &[Saved], out: &mut Vec<u8>) {
    out.extend_from_slice(&(list.len() as u32).to_le_bytes());
    for s in list {
        for b in [s.name.as_bytes(), &s.data] {
            out.extend_from_slice(&(b.len() as u32).to_le_bytes());
            out.extend_from_slice(b);
        }
    }
}

/// Reads the block of a `w` x `h` picture. None when anything in it is damaged.
pub fn read(b: &mut &[u8], w: u32, h: u32) -> Option<Vec<Saved>> {
    use crate::pack::{take, take_u32};
    let n = take_u32(b)? as usize;
    if n > MAX {
        return None;
    }
    let size = w as usize * h as usize;
    let mut list = Vec::new();
    for _ in 0..n {
        let len = take_u32(b)? as usize;
        let name = String::from_utf8(take(b, len)?.to_vec()).ok()?;
        let len = take_u32(b)? as usize;
        let data = take(b, len)?;
        let whole = miniz_oxide::inflate::decompress_to_vec_with_limit(data, size).ok()?.len();
        if whole != size {
            return None;
        }
        list.push(Saved { name, data: data.into() });
    }
    Some(list)
}

const RES_NAMES: u16 = 1006;
const RES_UNICODE: u16 = 1045;

/// The image resources with the names of the alpha channels. The first one is the
/// transparency of the flattened picture.
pub fn psd_names(list: &[Saved]) -> Vec<u8> {
    let names = || std::iter::once("Transparency").chain(list.iter().map(|s| s.name.as_str()));
    let (mut plain, mut wide) = (Vec::new(), Vec::new());
    for n in names() {
        let ascii: Vec<u8> = n.chars().map(|c| if c.is_ascii() { c as u8 } else { b'?' }).take(255).collect();
        plain.push(ascii.len() as u8);
        plain.extend(ascii);
        let units: Vec<u16> = n.encode_utf16().chain([0]).collect();
        wide.extend((units.len() as u32).to_be_bytes());
        wide.extend(units.iter().flat_map(|u| u.to_be_bytes()));
    }
    let mut out = Vec::new();
    for (id, data) in [(RES_NAMES, plain), (RES_UNICODE, wide)] {
        out.extend(b"8BIM");
        out.extend(id.to_be_bytes());
        out.extend([0; 2]);
        out.extend((data.len() as u32).to_be_bytes());
        let odd = data.len() % 2;
        out.extend(data);
        out.resize(out.len() + odd, 0);
    }
    out
}

/// The names of a PSD's alpha channels, from what `find` gives for a resource number.
pub fn psd_read_names<'a>(find: impl Fn(u16) -> Option<&'a [u8]>) -> Vec<String> {
    let mut out = Vec::new();
    if let Some(mut d) = find(RES_UNICODE) {
        while d.len() >= 4 {
            let n = u32::from_be_bytes([d[0], d[1], d[2], d[3]]) as usize;
            let Some(s) = n.checked_mul(2).and_then(|n| d.get(4..4 + n)) else { break };
            let units: Vec<u16> = s.chunks_exact(2).map(|c| u16::from_be_bytes([c[0], c[1]])).collect();
            out.push(String::from_utf16_lossy(&units).trim_end_matches('\0').to_string());
            d = &d[4 + n * 2..];
        }
    } else if let Some(mut d) = find(RES_NAMES) {
        while let Some((&n, rest)) = d.split_first() {
            let Some(s) = rest.get(..n as usize) else { break };
            out.push(s.iter().map(|&b| b as char).collect());
            d = &rest[n as usize..];
        }
    }
    out
}

impl Canvas {
    pub fn saved_mask(&self, k: usize) -> Option<Vec<u8>> {
        Some(self.saved.get(k)?.mask((self.w * self.h) as usize))
    }

    /// Changes the list of saved selections as one undo step.
    fn saved_step(&mut self, label: &'static str, f: impl FnOnce(&mut Vec<Saved>)) {
        let old = self.saved.clone();
        f(&mut self.saved);
        if self.saved != old {
            self.push_history(label, vec![Op::Saved(old)]);
        }
    }

    /// Keeps the selection there is under a name; the same name again replaces it.
    pub fn save_selection(&mut self, name: &str) -> Result<(), &'static str> {
        let Some(s) = self.sel.as_ref().filter(|_| !self.qm_blank) else { return Err("Nothing is selected") };
        let new = Saved::new(name, &s.mask);
        let at = self.saved.iter().position(|s| s.name == name);
        if at.is_none() && self.saved.len() >= MAX {
            return Err("There is no room for more saved selections");
        }
        self.saved_step("Save selection", |l| match at {
            Some(k) => l[k] = new,
            None => l.push(new),
        });
        Ok(())
    }

    /// Passes every saved selection through `f`, for a picture that changes its size or
    /// turns. Gives the step that takes it back.
    pub(crate) fn map_saved(&mut self, f: impl Fn(&[u8]) -> Vec<u8>) -> Option<Op> {
        if self.saved.is_empty() {
            return None;
        }
        let n = (self.w * self.h) as usize;
        let new = self.saved.iter().map(|s| Saved::new(&s.name, &f(&s.mask(n)))).collect();
        Some(Op::Saved(std::mem::replace(&mut self.saved, new)))
    }
}

/// The open window: the name typed for a new one, or the one being renamed.
#[derive(Default)]
pub struct State {
    pub name: String,
    rename: Option<(usize, String)>,
}

impl App {
    /// A name no saved selection has yet.
    fn fresh_name(&self) -> String {
        (1..).map(|n| format!("Selection {n}")).find(|n| self.canvas.saved.iter().all(|s| s.name != *n)).unwrap_or_default()
    }

    pub(crate) fn open_saved(&mut self) {
        self.dialog = Dialog::Saved(Box::new(State { name: self.fresh_name(), rename: None }));
    }

    pub(crate) fn load_saved(&mut self, k: usize, mode: SelMode) {
        let Some(m) = self.canvas.saved_mask(k) else { return };
        self.mask_to_selection(m, mode, "Load selection");
        if self.canvas.sel.is_none() {
            self.say("Nothing is selected any more");
        }
    }

    pub(crate) fn save_selection(&mut self, name: &str) {
        match self.canvas.save_selection(name.trim()) {
            Ok(()) => self.say(format!("Selection saved as \"{}\"", name.trim())),
            Err(e) => self.say(e),
        }
    }

    /// The window with every saved selection. False once it is closed.
    pub(crate) fn saved_window(&mut self, ctx: &Context, s: &mut State) -> bool {
        let list: Vec<String> = self.canvas.saved.iter().map(|s| s.name.clone()).collect();
        let has_sel = self.canvas.sel.is_some();
        let mut acts = Vec::new();
        let mut added = false;
        let (closed, b) = crate::ui::tool_dialog(ctx, "saved-selections", "Saved selections", 320.0, Align2::LEFT_TOP, egui::vec2(56.0, 100.0), true, |ui| {
            ui.horizontal(|ui| {
                let e = ui.add(egui::TextEdit::singleline(&mut s.name).desired_width(190.0));
                let enter = e.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                let ok = has_sel && !s.name.trim().is_empty();
                if (ui.add_enabled(ok, egui::Button::new("Save selection")).clicked() || enter) && ok {
                    acts.push(Act::SaveAs(s.name.clone()));
                    added = true;
                }
            });
            if list.is_empty() {
                theme::hint(ui, "Selections kept here stay in the document, also as channels of a PSD.");
            }
            egui::ScrollArea::vertical().max_height(260.0).show(ui, |ui| {
                for (k, name) in list.iter().enumerate() {
                    ui.horizontal(|ui| {
                        if let Some((_, text)) = s.rename.as_mut().filter(|r| r.0 == k) {
                            let e = ui.add(egui::TextEdit::singleline(text).desired_width(120.0));
                            e.request_focus();
                            if e.lost_focus() {
                                acts.push(Act::Rename(k, text.trim().to_string()));
                                s.rename = None;
                            }
                        } else {
                            let r = ui.add_sized([120.0, 20.0], egui::Button::new(name).truncate().frame(false)).tip("Click to select it, double click to rename it");
                            if r.double_clicked() {
                                s.rename = Some((k, name.clone()));
                            } else if r.clicked() {
                                acts.push(Act::Load(k, SelMode::Replace));
                            }
                        }
                        for (t, m, tip) in [("+", SelMode::Add, "Add to the selection"), ("\u{2212}", SelMode::Subtract, "Take away from the selection"), ("\u{d7}", SelMode::Intersect, "Keep what is in both")] {
                            if ui.small_button(t).tip(tip).clicked() {
                                acts.push(Act::Load(k, m));
                            }
                        }
                        if ui.add_enabled(has_sel, egui::Button::new("Replace").small()).tip("Keep the selection there is now under this name").clicked() {
                            acts.push(Act::SaveAs(name.clone()));
                        }
                        if ui.small_button("Delete").clicked() {
                            acts.push(Act::Delete(k));
                        }
                    });
                }
            });
            theme::footer(ui, "Close", None, &[])
        });
        if added {
            s.name = (1..).map(|n| format!("Selection {n}")).find(|n| *n != s.name && !list.contains(n)).unwrap_or_default();
        }
        self.actions.extend(acts.into_iter().map(Action::Sel));
        !(closed || matches!(b, Some(Btn::Primary | Btn::Cancel)))
    }

    pub(crate) fn saved_act(&mut self, a: Act) {
        match a {
            Act::Load(k, m) => self.load_saved(k, m),
            Act::SaveAs(n) => self.save_selection(&n),
            Act::Rename(k, n) if !n.is_empty() && self.canvas.saved.iter().all(|s| s.name != n) => self.canvas.saved_step("Rename selection", |l| {
                if let Some(s) = l.get_mut(k) {
                    s.name = n;
                }
            }),
            Act::Rename(..) => self.say("Another selection has this name"),
            Act::Delete(k) if k < self.canvas.saved.len() => self.canvas.saved_step("Delete saved selection", |l| {
                l.remove(k);
            }),
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_block_goes_there_and_back_and_damage_shows() {
        let m: Vec<u8> = (0..64).map(|i| if i % 9 == 0 { 200 } else { 0 }).collect();
        let list = vec![Saved::new("Hair", &m), Saved::new("Fl\u{fc}gel", &[255; 64])];
        let mut b = Vec::new();
        write(&list, &mut b);
        assert_eq!(read(&mut &b[..], 8, 8).as_ref(), Some(&list));
        assert_eq!(list[0].mask(64), m);
        // Another picture size, or a cut off block.
        assert!(read(&mut &b[..], 8, 9).is_none());
        assert!(read(&mut &b[..], 4, 4).is_none());
        for n in 0..b.len() {
            assert!(read(&mut &b[..n], 8, 8).is_none(), "{n}");
        }
        assert!(read(&mut &[255u8; 40][..], 8, 8).is_none());
    }

    #[test]
    fn psd_names_go_there_and_back() {
        let list = vec![Saved::new("Hair", &[0]), Saved::new("Fl\u{fc}gel", &[0])];
        let r = psd_names(&list);
        let wide = r.windows(6).position(|w| w == b"8BIM\x04\x15").unwrap();
        let find = |from: usize| {
            let n = u32::from_be_bytes(r[from + 8..from + 12].try_into().unwrap()) as usize;
            &r[from + 12..from + 12 + n]
        };
        assert_eq!(psd_read_names(|id| (id == 1045).then(|| find(wide))), ["Transparency", "Hair", "Fl\u{fc}gel"]);
        assert_eq!(psd_read_names(|id| (id == 1006).then(|| find(0))), ["Transparency", "Hair", "Fl?gel"]);
        assert!(psd_read_names(|id| (id == 1045).then_some(&[255u8, 255, 255, 255, 1][..])).is_empty());
    }
}
