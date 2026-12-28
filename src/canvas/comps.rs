//! Layer comps: named states of the layer list. One remembers for every layer whether it
//! shows, its opacity, blend mode and style, and brings all of it back in one step.

use crate::source::Bytes;
use crate::style::Style;
use super::{Canvas, Op};

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Comp {
    pub name: String,
    pub layers: Vec<State>,
}

/// One layer in a comp. `id`: the layer, in a file its position.
#[derive(Clone, Debug, PartialEq)]
pub struct State {
    pub id: u64,
    pub visible: bool,
    pub mask_on: bool,
    pub opacity: f32,
    pub blend: u32,
    pub style: Option<Style>,
}

/// More than anyone keeps, and a limit for damaged files.
pub const MAX: usize = 200;

pub fn write(list: &[Comp], out: &mut Vec<u8>) {
    let put = |out: &mut Vec<u8>, b: &[u8]| {
        out.extend_from_slice(&(b.len() as u32).to_le_bytes());
        out.extend_from_slice(b);
    };
    out.extend_from_slice(&(list.len() as u32).to_le_bytes());
    for c in list {
        put(out, c.name.as_bytes());
        out.extend_from_slice(&(c.layers.len() as u32).to_le_bytes());
        for s in &c.layers {
            out.extend_from_slice(&(s.id as u32).to_le_bytes());
            out.push(s.visible as u8 | (s.mask_on as u8) << 1);
            out.extend_from_slice(&s.opacity.to_le_bytes());
            out.extend_from_slice(&s.blend.to_le_bytes());
            put(out, &s.style.as_ref().map(|s| s.encode()).unwrap_or_default());
        }
    }
}

/// `layers`: how many the document has.
pub fn read(b: &[u8], layers: usize) -> Option<Vec<Comp>> {
    let mut b = Bytes(b);
    let n = b.u32()? as usize;
    if n > MAX {
        return None;
    }
    let mut out = Vec::new();
    for _ in 0..n {
        let len = b.u32()? as usize;
        let name = String::from_utf8_lossy(b.take(len)?).into_owned();
        let mut c = Comp { name, layers: Vec::new() };
        for _ in 0..b.u32()? {
            let (id, f) = (b.u32()? as u64, b.u8()?);
            let (opacity, blend) = (b.f32()?.clamp(0.0, 1.0), b.u32()?.min(crate::io::LAST_BLEND));
            let len = b.u32()? as usize;
            let style = Style::decode(b.take(len)?).filter(|_| len > 0);
            if id < layers as u64 && c.layers.len() < layers {
                c.layers.push(State { id, visible: f & 1 != 0, mask_on: f & 2 != 0, opacity, blend, style });
            }
        }
        out.push(c);
    }
    Some(out)
}

impl Canvas {
    fn comp_now(&self, name: &str) -> Comp {
        let layers = self.layers.iter().map(|l| State { id: l.id, visible: l.visible, mask_on: l.mask_on, opacity: l.opacity, blend: l.blend, style: l.style.as_ref().map(|s| s.set.clone()) }).collect();
        Comp { name: name.into(), layers }
    }

    /// Swaps the list (history).
    pub(crate) fn swap_comps(&mut self, list: Vec<Comp>) -> Op {
        Op::Comps(std::mem::replace(&mut self.comps, list))
    }

    fn change_comps(&mut self, label: &'static str, f: impl FnOnce(&mut Vec<Comp>)) {
        let mut list = self.comps.clone();
        f(&mut list);
        let op = self.swap_comps(list);
        self.push_history(label, vec![op]);
    }

    /// Keeps the state of all layers under `name`, or a number when that is empty.
    pub fn add_comp(&mut self, name: &str) -> bool {
        if self.comps.len() >= MAX {
            return false;
        }
        let name = if name.trim().is_empty() { format!("Comp {}", self.comps.len() + 1) } else { name.trim().to_string() };
        let c = self.comp_now(&name);
        self.change_comps("New layer comp", |l| l.push(c));
        true
    }

    pub fn update_comp(&mut self, k: usize) {
        let Some(name) = self.comps.get(k).map(|c| c.name.clone()) else { return };
        let c = self.comp_now(&name);
        self.change_comps("Update layer comp", |l| l[k] = c);
    }

    pub fn delete_comp(&mut self, k: usize) {
        if k < self.comps.len() {
            self.change_comps("Delete layer comp", |l| drop(l.remove(k)));
        }
    }

    /// Whether the layers are just as comp `k` has them. Layers it does not know do not
    /// count.
    pub fn shows_comp(&self, k: usize) -> bool {
        self.comps.get(k).is_some_and(|c| {
            c.layers.iter().filter_map(|s| Some((s, &self.layers[self.index_of(s.id)?]))).all(|(s, l)| {
                (l.visible, l.mask_on, l.opacity, l.blend) == (s.visible, s.mask_on, s.opacity, s.blend) && l.style.as_ref().map(|s| &s.set) == s.style.as_ref()
            })
        })
    }

    /// Brings back what comp `k` remembers, as one step. Layers made since stay as they are.
    pub fn show_comp(&mut self, k: usize) {
        let Some(list) = self.comps.get(k).map(|c| c.layers.clone()) else { return };
        let mut ops = Vec::new();
        for s in list {
            let Some(i) = self.index_of(s.id) else { continue };
            let l = &mut self.layers[i];
            let old = l.props();
            (l.visible, l.mask_on, l.opacity, l.blend) = (s.visible, s.mask_on, s.opacity, s.blend);
            if l.props() != old {
                ops.push(Op::Props { id: s.id, props: old });
            }
            if l.style.as_ref().map(|s| &s.set) != s.style.as_ref() {
                let old = self.set_style(i, s.style);
                ops.push(Op::Style { id: s.id, style: old.map(Box::new) });
            }
        }
        self.full_dirty = true;
        if !ops.is_empty() {
            self.push_history("Show layer comp", ops);
        }
    }

    /// The comps for a file: layers by their position.
    pub(crate) fn comp_data(&self) -> Vec<Comp> {
        let mut list = self.comps.clone();
        for c in &mut list {
            c.layers.retain_mut(|s| self.index_of(s.id).map(|i| s.id = i as u64).is_some());
        }
        list
    }

    /// The reverse, for a document just read.
    pub(crate) fn set_comp_data(&mut self, mut list: Vec<Comp>) {
        for c in &mut list {
            c.layers.retain_mut(|s| self.layers.get(s.id as usize).map(|l| s.id = l.id).is_some());
        }
        self.comps = list;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn comps_survive_saving() {
        let mut style = Style::default();
        style.fx[2].on = true;
        let s = |id, style| State { id, visible: id == 1, mask_on: id == 0, opacity: 0.25, blend: 3, style };
        let list = vec![Comp { name: "Day \u{fc}".into(), layers: vec![s(0, None), s(1, Some(style))] }, Comp { name: String::new(), layers: Vec::new() }];
        let mut b = Vec::new();
        write(&list, &mut b);
        assert_eq!(read(&b, 2), Some(list.clone()));
        assert_eq!(read(&b, 1).unwrap()[0].layers.len(), 1);
        (0..b.len()).for_each(|n| assert_eq!(read(&b[..n], 2), None));
        assert_eq!(read(&[255; 40], 2), None);
    }
}
