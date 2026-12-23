//! What a layer carries besides pixels, mask and properties, for saving and loading: its
//! style for now. In a .fude file (from version 5 on) this is a list of tagged blocks
//! after each layer, so a block a version does not know is skipped, not an error.

use crate::style::Style;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Extras {
    pub style: Option<Style>,
    /// Effects of the style that follow the document's light direction (one bit each,
    /// Photoshop files only; settled once the direction is known).
    pub light: u8,
    /// Names of things in the file that fude left out.
    pub lost: Vec<&'static str>,
}

impl Extras {
    pub fn encode(&self) -> Vec<u8> {
        let mut out = Vec::new();
        let mut block = |tag: &[u8; 4], data: Vec<u8>| {
            out.extend_from_slice(tag);
            out.extend_from_slice(&(data.len() as u32).to_le_bytes());
            out.extend_from_slice(&data);
        };
        if let Some(s) = &self.style {
            block(b"styl", s.encode());
        }
        out
    }

    /// Reads what `encode` wrote. Damaged or unknown blocks are left out.
    pub fn decode(mut b: &[u8]) -> Self {
        let mut e = Self::default();
        while b.len() >= 8 {
            let len = u32::from_le_bytes([b[4], b[5], b[6], b[7]]) as usize;
            let Some(data) = b.get(8..8usize.saturating_add(len)) else { break };
            if &b[..4] == b"styl" {
                e.style = Style::decode(data);
            }
            b = &b[8 + len..];
        }
        e
    }
}

/// The names of everything left out of `layers`, each once, or None.
pub fn lost(layers: &[crate::io::LayerData]) -> Option<String> {
    let mut v: Vec<&str> = layers.iter().flat_map(|l| l.extra.lost.iter().copied()).collect();
    v.sort_unstable();
    v.dedup();
    (!v.is_empty()).then(|| v.join(", "))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unknown_and_damaged_blocks_are_skipped() {
        let mut s = Style::default();
        s.fx[2].on = true;
        let e = Extras { style: Some(s), ..Default::default() };
        let mut b = b"newx\x03\0\0\0abc".to_vec();
        b.extend_from_slice(&e.encode());
        assert_eq!(Extras::decode(&b), e);
        b.extend_from_slice(b"more\xff\xff\xff\xff");
        assert_eq!(Extras::decode(&b), e);
        assert_eq!(Extras::decode(&b[..20]), Extras::default());
        assert_eq!(Extras::decode(&[]), Extras::default());
    }
}
