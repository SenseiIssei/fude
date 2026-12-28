//! Photoshop's big files (PSB), which is also what it keeps in a smart object: laid out
//! like a PSD, only with longer lengths in some places. One is rewritten as a PSD, so
//! there is a single reader for both.

const CUT: &str = "PSB file is truncated";

/// Blocks whose length takes eight bytes in a PSB.
const LONG: [&[u8; 4]; 14] = [b"LMsk", b"Lr16", b"Lr32", b"Layr", b"Mt16", b"Mt32", b"Mtrn", b"Alph", b"FMsk", b"lnk2", b"FEid", b"FXid", b"PxSD", b"cinf"];

struct R<'a>(&'a [u8]);

impl<'a> R<'a> {
    fn take(&mut self, n: usize) -> Result<&'a [u8], String> {
        let (a, b) = self.0.split_at_checked(n).ok_or(CUT)?;
        self.0 = b;
        Ok(a)
    }
    fn u16(&mut self) -> Result<u16, String> {
        Ok(u16::from_be_bytes(self.take(2)?.try_into().map_err(|_| CUT)?))
    }
    fn u32(&mut self) -> Result<u32, String> {
        Ok(u32::from_be_bytes(self.take(4)?.try_into().map_err(|_| CUT)?))
    }
    fn long(&mut self) -> Result<usize, String> {
        usize::try_from(u64::from_be_bytes(self.take(8)?.try_into().map_err(|_| CUT)?)).map_err(|_| CUT.into())
    }
}

fn put(out: &mut Vec<u8>, n: usize) -> Result<(), String> {
    let n = u32::try_from(n).map_err(|_| "the PSB file is too big to open")?;
    out.extend_from_slice(&n.to_be_bytes());
    Ok(())
}

/// A part with a four byte length, as it is.
fn copy(r: &mut R, out: &mut Vec<u8>) -> Result<(), String> {
    let n = r.u32()? as usize;
    put(out, n)?;
    out.extend_from_slice(r.take(n)?);
    Ok(())
}

/// Row counts of four bytes each become two.
fn counts(from: &[u8], out: &mut Vec<u8>) -> Result<(), String> {
    for c in from.as_chunks::<4>().0 {
        let n = u16::try_from(u32::from_be_bytes(*c)).map_err(|_| "a row of the PSB file is too long")?;
        out.extend_from_slice(&n.to_be_bytes());
    }
    Ok(())
}

/// How many rows the packed channel `d` (without its first word) has: as many as there
/// are counts that add up to the rest.
fn rows(d: &[u8]) -> Option<usize> {
    let mut sum = 0u64;
    for (n, c) in d.as_chunks::<4>().0.iter().enumerate() {
        if sum + 4 * n as u64 == d.len() as u64 {
            return Some(n);
        }
        sum += u32::from_be_bytes(*c) as u64;
        if sum > d.len() as u64 {
            return None;
        }
    }
    let n = d.len() / 4;
    (sum + 4 * n as u64 == d.len() as u64).then_some(n)
}

/// Tagged blocks, with the padding Photoshop puts between them.
fn blocks(r: &mut R, out: &mut Vec<u8>) -> Result<(), String> {
    while r.0.len() >= 12 {
        let all = r.0;
        let mut sig = r.take(4)?;
        if sig != b"8BIM" && sig != b"8B64" {
            // Padding of a block in between; anything else ends the list.
            let skip = (1..4).find(|&n| all[..n].iter().all(|b| *b == 0) && matches!(&all[n..n + 4], b"8BIM" | b"8B64"));
            let Some(n) = skip else { return Ok(()) };
            r.take(n)?;
            sig = &all[n..n + 4];
        }
        let key: [u8; 4] = r.take(4)?.try_into().map_err(|_| CUT)?;
        let n = if sig == b"8B64" || LONG.contains(&&key) { r.long()? } else { r.u32()? as usize };
        let d = r.take(n)?;
        out.extend_from_slice(b"8BIM");
        out.extend_from_slice(&key);
        let at = out.len();
        out.extend_from_slice(&[0; 4]);
        if matches!(&key, b"Layr" | b"Lr16" | b"Lr32") {
            layers(d, out)?;
        } else {
            out.extend_from_slice(d);
        }
        let n = u32::try_from(out.len() - at - 4).map_err(|_| "the PSB file is too big to open")?;
        out[at..at + 4].copy_from_slice(&n.to_be_bytes());
        out.resize(at + (out.len() - at).next_multiple_of(4), 0);
    }
    Ok(())
}

/// The layer info: records, then the pixels of every channel.
fn layers(d: &[u8], out: &mut Vec<u8>) -> Result<(), String> {
    if d.len() < 2 {
        out.extend_from_slice(d);
        return Ok(());
    }
    let mut r = R(d);
    let count = r.u16()?;
    out.extend_from_slice(&count.to_be_bytes());
    // Where a channel's length went, and how long it was.
    let mut chans: Vec<(usize, usize)> = Vec::new();
    for _ in 0..(count as i16).unsigned_abs() {
        out.extend_from_slice(r.take(16)?);
        let n = r.u16()?;
        out.extend_from_slice(&n.to_be_bytes());
        for _ in 0..n {
            out.extend_from_slice(r.take(2)?);
            chans.push((out.len(), r.long()?));
            out.extend_from_slice(&[0; 4]);
        }
        out.extend_from_slice(r.take(12)?);
        let n = r.u32()? as usize;
        let mut e = R(r.take(n)?);
        let at = out.len();
        out.extend_from_slice(&[0; 4]);
        copy(&mut e, out)?;
        copy(&mut e, out)?;
        let name = *e.0.first().ok_or(CUT)? as usize;
        out.extend_from_slice(e.take((name + 1).next_multiple_of(4))?);
        blocks(&mut e, out)?;
        let n = (out.len() - at - 4) as u32;
        out[at..at + 4].copy_from_slice(&n.to_be_bytes());
    }
    for (at, n) in chans {
        let d = r.take(n)?;
        let from = out.len();
        if d.len() >= 2 && d[..2] == [0, 1] {
            let rows = rows(&d[2..]).ok_or("a layer of the PSB file is damaged")?;
            out.extend_from_slice(&d[..2]);
            counts(&d[2..2 + rows * 4], out)?;
            out.extend_from_slice(&d[2 + rows * 4..]);
        } else {
            out.extend_from_slice(d);
        }
        let n = u32::try_from(out.len() - from).map_err(|_| "a layer of the PSB file is too big")?;
        out[at..at + 4].copy_from_slice(&n.to_be_bytes());
    }
    Ok(())
}

pub fn is_psb(b: &[u8]) -> bool {
    b.get(..6) == Some(b"8BPS\0\x02")
}

/// The same picture as a PSD.
pub fn to_psd(b: &[u8]) -> Result<Vec<u8>, String> {
    if !is_psb(b) {
        return Err("not a PSB file".into());
    }
    let mut r = R(b);
    let mut out = Vec::with_capacity(b.len());
    out.extend_from_slice(r.take(26)?);
    out[5] = 1;
    let (chans, h) = (u16::from_be_bytes([b[12], b[13]]) as usize, u32::from_be_bytes([b[14], b[15], b[16], b[17]]) as usize);
    copy(&mut r, &mut out)?;
    copy(&mut r, &mut out)?;
    let n = r.long()?;
    let mut lm = R(r.take(n)?);
    let at = out.len();
    out.extend_from_slice(&[0; 4]);
    if !lm.0.is_empty() {
        let n = lm.long()?;
        let info = lm.take(n)?;
        let from = out.len();
        out.extend_from_slice(&[0; 4]);
        if !info.is_empty() {
            layers(info, &mut out)?;
        }
        let n = u32::try_from(out.len() - from - 4).map_err(|_| "the PSB file is too big to open")?;
        out[from..from + 4].copy_from_slice(&n.to_be_bytes());
        if lm.0.len() >= 4 {
            copy(&mut lm, &mut out)?;
            blocks(&mut lm, &mut out)?;
        }
    }
    let n = u32::try_from(out.len() - at - 4).map_err(|_| "the PSB file is too big to open")?;
    out[at..at + 4].copy_from_slice(&n.to_be_bytes());
    // The flat picture at the end.
    let rest = r.0;
    if rest.len() >= 2 && rest[..2] == [0, 1] {
        out.extend_from_slice(r.take(2)?);
        let n = h.checked_mul(chans).and_then(|n| n.checked_mul(4)).ok_or(CUT)?;
        counts(r.take(n)?, &mut out)?;
    }
    out.extend_from_slice(r.0);
    Ok(out)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// The reverse, for a PSD that fude wrote with 8 bits: what Photoshop would store.
    pub(crate) fn from_psd(b: &[u8]) -> Vec<u8> {
        let be = |b: &[u8]| u32::from_be_bytes(b[..4].try_into().unwrap()) as usize;
        let long = |out: &mut Vec<u8>, n: usize| out.extend_from_slice(&(n as u64).to_be_bytes());
        let wide = |d: &[u8], out: &mut Vec<u8>| d.as_chunks::<2>().0.iter().for_each(|c| out.extend_from_slice(&[0, 0, c[0], c[1]]));
        let (chans, h) = (b[13] as usize, be(&b[14..]));
        let mut out = b[..26].to_vec();
        out[5] = 2;
        let mut at = 26;
        for _ in 0..2 {
            let n = be(&b[at..]) + 4;
            out.extend_from_slice(&b[at..at + n]);
            at += n;
        }
        let lm = &b[at + 4..at + 4 + be(&b[at..])];
        at += 4 + lm.len();
        let li = &lm[4..4 + be(lm)];
        let mut info = li[..2].to_vec();
        let (mut p, mut lens) = (2, Vec::new());
        // Below zero when the picture has transparency.
        for _ in 0..i16::from_be_bytes([li[0], li[1]]).unsigned_abs() {
            info.extend_from_slice(&li[p..p + 18]);
            let n = li[p + 17] as usize;
            p += 18;
            for _ in 0..n {
                info.extend_from_slice(&li[p..p + 2]);
                lens.push((info.len(), be(&li[p + 2..])));
                info.extend_from_slice(&[0; 8]);
                p += 6;
            }
            let n = 16 + be(&li[p + 12..]);
            info.extend_from_slice(&li[p..p + n]);
            p += n;
        }
        for (to, n) in lens {
            let d = &li[p..p + n];
            p += n;
            let from = info.len();
            // Every channel is packed row by row, or empty.
            let rows = (0..=n / 2).find(|&r| 2 + 2 * r <= n && d[..2] == [0, 1] && 2 + 2 * r + d[2..2 + 2 * r].as_chunks::<2>().0.iter().map(|c| u16::from_be_bytes(*c) as usize).sum::<usize>() == n);
            info.extend_from_slice(&d[..2]);
            let r = rows.unwrap_or(0);
            wide(&d[2..2 + 2 * r], &mut info);
            info.extend_from_slice(&d[2 + 2 * r..]);
            let n = (info.len() - from) as u64;
            info[to..to + 8].copy_from_slice(&n.to_be_bytes());
        }
        let rest = &lm[4 + li.len()..];
        long(&mut out, 8 + info.len() + rest.len());
        long(&mut out, info.len());
        out.extend_from_slice(&info);
        let start = out.len();
        out.extend_from_slice(rest);
        // The files of the objects come last and have a long length.
        if let Some(i) = rest.windows(8).position(|w| w == b"8BIMlnk2") {
            out.splice(start + i + 8..start + i + 8, [0; 4]);
            let n = (8 + info.len() + rest.len() + 4) as u64;
            out[start - info.len() - 16..start - info.len() - 8].copy_from_slice(&n.to_be_bytes());
        }
        out.extend_from_slice(&b[at..at + 2]);
        let n = 2 * h * chans;
        wide(&b[at + 2..at + 2 + n], &mut out);
        out.extend_from_slice(&b[at + 2 + n..]);
        out
    }

    #[test]
    fn a_big_file_opens_like_a_small_one() {
        let psd = crate::fuzz::small_psd();
        let psb = from_psd(&psd);
        let (a, _) = crate::io::parse_psd(&psd).unwrap();
        let (b, _) = crate::io::parse_psd(&psb).unwrap();
        assert!(a.layers.len() > 5 && a.layers.len() == b.layers.len());
        for (a, b) in a.layers.iter().zip(&b.layers) {
            assert_eq!((&a.name, a.parent, a.group, &a.extra.style), (&b.name, b.parent, b.group, &b.extra.style));
            assert!(a.rgba == b.rgba && a.mask == b.mask, "{}", a.name);
        }
        for n in (0..psb.len()).step_by(7) {
            let _ = to_psd(&psb[..n]);
        }
    }

    #[test]
    fn rows_are_counted_from_their_lengths() {
        assert_eq!(rows(&[]), Some(0));
        assert_eq!(rows(&[0, 0, 0, 2, 0, 0, 0, 1, 9, 9, 9]), Some(2));
        assert_eq!(rows(&[0, 0, 0, 9, 1]), None);
    }
}
