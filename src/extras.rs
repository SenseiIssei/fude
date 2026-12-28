//! What a layer carries besides pixels, mask and properties, for saving and loading: its
//! style, what fills it and what it is drawn from. In a .fude file (from version 5 on)
//! this is a list of tagged blocks after each layer, so a block a version does not know is
//! skipped, not an error.

use crate::fill::Fill;
use crate::source::Source;
use crate::style::Style;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Extras {
    pub style: Option<Style>,
    pub fill: Option<Fill>,
    pub source: Option<Source>,
    /// Reading only: an adjustment of a kind older versions do not have. They find one that
    /// comes close in the place adjustments always had.
    pub adjust: Option<crate::adjust::Adjust>,
    /// The layer is cut out by a vector shape (Photoshop files only).
    pub shaped: bool,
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
        if let Some(f) = &self.fill {
            block(b"fill", f.encode());
        }
        if let Some(s) = &self.source {
            block(b"srce", s.encode());
        }
        out
    }

    /// `encode` with the settings of an adjustment layer older versions do not know.
    pub fn encode_with(&self, a: Option<&crate::adjust::Adjust>) -> Vec<u8> {
        let mut out = self.encode();
        if let Some(a) = a.filter(|a| a.older().is_some()) {
            let data = a.encode();
            out.extend_from_slice(b"adjs");
            out.extend_from_slice(&(data.len() as u32).to_le_bytes());
            out.extend_from_slice(&data);
        }
        out
    }

    /// Reads what `encode` wrote. Damaged or unknown blocks are left out.
    pub fn decode(mut b: &[u8]) -> Self {
        let mut e = Self::default();
        while b.len() >= 8 {
            let len = u32::from_le_bytes([b[4], b[5], b[6], b[7]]) as usize;
            let Some(data) = b.get(8..8usize.saturating_add(len)) else { break };
            match &b[..4] {
                b"styl" => e.style = Style::decode(data),
                b"fill" => e.fill = Fill::decode(data),
                b"srce" => e.source = Source::decode(data),
                b"adjs" => e.adjust = crate::adjust::Adjust::decode(data),
                _ => {}
            }
            b = &b[8 + len..];
        }
        e
    }
}

impl Extras {
    /// The tagged blocks of a layer record in a Photoshop file.
    pub fn psd_blocks(&self, masked: bool) -> Vec<u8> {
        // The mask is part of the pixels there, which a fill made anew would not know.
        let mut out = crate::fillpsd::block(self.fill.as_ref().filter(|_| !masked));
        out.extend(crate::stylepsd::block(self.style.as_ref()));
        out
    }

    /// Takes in one tagged block of a Photoshop layer record. `rank`: how new the format
    /// of the effects read so far is.
    pub fn take_psd(&mut self, key: &[u8; 4], d: &[u8], rank: &mut u8) {
        match key {
            b"SoCo" | b"GdFl" => self.fill = crate::fillpsd::read(key, d),
            b"vmsk" | b"vsms" => self.shaped = true,
            b"SoLd" | b"SoLE" | b"PlLd" => self.lost.push("smart objects (kept as pixels)"),
            _ => crate::stylepsd::take_block(key, d, rank, self),
        }
    }

    /// What of this a layer with pixels can use, once its whole record is read.
    pub fn settled(&self) -> Self {
        let mut e = self.clone();
        // A shape is more than its fill: its pixels are right, a fill would cover all.
        if e.shaped {
            e.fill = None;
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
