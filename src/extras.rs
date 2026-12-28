//! What a layer carries besides pixels, mask and properties, for saving and loading: its
//! style, what fills it and what it is drawn from. In a .fude file (from version 5 on)
//! this is a list of tagged blocks after each layer, so a block a version does not know is
//! skipped, not an error.

use crate::canvas::{lock, Tags};
use crate::fill::Fill;
use crate::source::Source;
use crate::style::Style;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Extras {
    pub style: Option<Style>,
    pub fill: Option<Fill>,
    pub source: Option<Source>,
    /// Colour mark, locks and link. While a Photoshop file is read, `link` is the number of
    /// the layer's record.
    pub tags: Tags,
    /// Reading only: an adjustment of a kind older versions do not have. They find one that
    /// comes close in the place adjustments always had.
    pub adjust: Option<crate::adjust::Adjust>,
    /// The layer is cut out by a vector shape (Photoshop files only).
    pub shaped: bool,
    /// Effects of the style that follow the document's light direction (their numbers in
    /// the style, Photoshop files only; settled once the direction is known).
    pub light: Vec<usize>,
    /// Names of things in the file that fude left out.
    pub lost: Vec<&'static str>,
}

/// A group's mask in a .fude file: whether it is on, then a grey PNG.
pub const GROUP_MASK: &[u8; 4] = b"gmsk";

/// A blend mode older versions do not know; they read the nearest one before this.
pub const BLEND: &[u8; 4] = b"blnd";

/// The first block called `tag`.
pub fn find<'a>(mut b: &'a [u8], tag: &[u8; 4]) -> Option<&'a [u8]> {
    while b.len() >= 8 {
        let len = u32::from_le_bytes([b[4], b[5], b[6], b[7]]) as usize;
        let data = b.get(8..8usize.saturating_add(len))?;
        if &b[..4] == tag {
            return Some(data);
        }
        b = &b[8 + len..];
    }
    None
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
        if self.tags != Tags::default() {
            let mut b = vec![self.tags.mark, self.tags.lock];
            b.extend_from_slice(&self.tags.link.to_le_bytes());
            block(b"tags", b);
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
                b"tags" if data.len() >= 6 => e.tags = Tags { mark: data[0].min(7), lock: data[1] & 7, link: u32::from_le_bytes([data[2], data[3], data[4], data[5]]) },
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
        out.extend(crate::objectpsd::block(self.source.as_ref()));
        out
    }

    /// Takes in one tagged block of a Photoshop layer record. `rank`: how new the format
    /// of the effects read so far is.
    pub fn take_psd(&mut self, key: &[u8; 4], d: &[u8], rank: &mut u8) {
        match key {
            b"SoCo" | b"GdFl" => self.fill = crate::fillpsd::read(key, d),
            b"vmsk" | b"vsms" => self.shaped = true,
            b"lclr" if d.len() >= 2 => self.tags.mark = u16::from_be_bytes([d[0], d[1]]).min(7) as u8,
            b"SoLd" | b"SoLE" | b"PlLd" => crate::objectpsd::take(key, d, self),
            b"TySh" => match crate::textpsd::read(d, &crate::fonts::list) {
                Ok(t) => self.source = Some(Source::Text(t)),
                Err(why) => self.lost.push(why),
            },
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

/// A layer's locks and colour mark as blocks of a Photoshop layer record.
pub fn psd_tags(l: &crate::io::LayerData) -> Vec<u8> {
    let mut out = Vec::new();
    let t = l.extra.tags;
    if t.lock != 0 {
        out.extend_from_slice(b"8BIMlspf\0\0\0\x04");
        out.extend_from_slice(&psd_lock(t.lock, l.lock_alpha).to_be_bytes());
    }
    if t.mark != 0 {
        out.extend_from_slice(b"8BIMlclr\0\0\0\x08");
        out.extend_from_slice(&[0, t.mark, 0, 0, 0, 0, 0, 0]);
    }
    out
}

const PSD_LOCKS: [(u8, u32); 3] = [(lock::PIXELS, 2), (lock::POSITION, 4), (lock::ALL, 1 << 31)];

fn psd_lock(lock: u8, alpha: bool) -> u32 {
    PSD_LOCKS.iter().filter(|l| lock & l.0 != 0).fold(alpha as u32, |v, l| v | l.1)
}

pub fn lock_from_psd(v: u32) -> u8 {
    PSD_LOCKS.iter().filter(|l| v & l.1 != 0).fold(0, |b, l| b | l.0)
}

/// Photoshop's image resource with a number for every layer record: those with the same
/// one move together.
pub const PSD_LINKS: u16 = 1026;

/// `recs`: the layer of each record, None for the end of a group.
pub fn psd_links<'a>(recs: impl Iterator<Item = Option<&'a crate::io::LayerData>> + Clone) -> Option<Vec<u8>> {
    recs.clone().flatten().any(|l| l.extra.tags.link != 0).then(|| recs.flat_map(|l| (l.map_or(0, |l| l.extra.tags.link) as u16).to_be_bytes()).collect())
}

/// Turns the record numbers in `link` into what the resource `d` says.
pub fn settle_links(layers: &mut [crate::io::LayerData], d: Option<&[u8]>) {
    for l in layers {
        let k = (l.extra.tags.link as usize).wrapping_sub(1).wrapping_mul(2);
        l.extra.tags.link = d.and_then(|d| d.get(k..k.checked_add(2)?)).map_or(0, |b| u16::from_be_bytes([b[0], b[1]]) as u32);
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
