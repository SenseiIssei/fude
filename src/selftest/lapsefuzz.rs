//! Damaged time lapse recordings, played on the graphics card. Every event of a real
//! recording is followed by broken copies of itself: a stroke with a radius of 1e30, a
//! layer number that does not exist, a picture outside the canvas. The replay may leave
//! them out or paint nonsense, but it has to get to the end. (`fuzz.rs` damages the files
//! themselves, without a graphics card.)

use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};

use crate::app::App;
use crate::frames::load_tools;
use crate::lapse::{self, Replay, Saved};

/// Numbers that go wrong when they are believed, as whole numbers and as floats.
const EVIL: [u32; 20] = [
    0, 1, 2, 3, 7, 255, 256, 4096, 16384, 65535, 0x7fff_ffff, 0x8000_0000, 0xffff_ffff, 0xffff_fff0,
    0x7fc0_0000, // not a number
    0x7f80_0000, // infinity
    0xff80_0000,
    0x4e6e_6b28, // 1e9
    0xf149_f2ca, // -1e30
    0xbf80_0000, // -1
];

struct Rng(u32);

impl Rng {
    fn below(&mut self, n: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 17;
        self.0 ^= self.0 << 5;
        self.0 as usize % n.max(1)
    }
    fn evil(&mut self) -> u32 {
        EVIL[self.below(EVIL.len())]
    }
}

fn put(out: &mut Vec<u8>, kind: u8, e: &[u8]) {
    out.push(kind);
    out.extend_from_slice(&(e.len() as u32).to_le_bytes());
    out.extend_from_slice(e);
}

/// A stroke whose dabs have impossible places and sizes, but are packed as they should be.
fn bad_dabs(e: &[u8], rng: &mut Rng) -> Option<Vec<u8>> {
    let count = u32::from_le_bytes(e.get(4..8)?.try_into().ok()?) as usize;
    // The brush's settings before them are of different lengths: look where dabs begin.
    let (at, mut dabs) = (12..e.len().min(160)).find_map(|at| Some((at, lapse::dabs(&mut &e[at..], count)?)))?;
    let every = 1 + rng.below(4);
    let field = rng.below(10);
    for d in dabs.iter_mut().step_by(every) {
        let v = f32::from_bits(rng.evil());
        match field {
            0 => d.pos[0] = v,
            1 => d.pos[1] = v,
            2 => d.radius = v,
            3 => d.angle = v,
            4 => d.roundness = v,
            5 => d.hardness = v,
            6 => d.flow = v,
            7 => d.opacity = v,
            8 => d.seed = v,
            // Large, yet still something a brush could do.
            _ => (d.radius, d.pos) = (5000.0, [d.pos[0] * 1000.0, -d.pos[1]]),
        }
    }
    let mut out = e[..at].to_vec();
    lapse::put_dabs(&mut out, &dabs, true);
    Some(out)
}

/// A broken copy of event `e`.
fn damage(kind: u8, e: &[u8], rng: &mut Rng) -> (u8, Vec<u8>) {
    let mut v = e.to_vec();
    let stroke = lapse::is_stroke(kind);
    let picture = matches!(kind, lapse::PIXELS | lapse::MASK);
    match rng.below(if stroke { 12 } else if picture { 10 } else { 6 }) {
        // The number of another layer, which may be a group or an adjustment layer.
        6 | 7 if picture && v.len() >= 4 => v[..4].copy_from_slice(&(rng.below(14) as u32).to_le_bytes()),
        // The box of the packed picture: its corners far apart, or the wrong way round.
        8 | 9 if v.len() >= 36 => {
            for at in [20, 24, 28, 32] {
                if rng.below(2) == 0 {
                    v[at..at + 4].copy_from_slice(&rng.evil().to_le_bytes());
                }
            }
        }
        // One number, most often in the settings at the start.
        0..=2 if v.len() >= 4 => {
            let near = if rng.below(4) == 0 { v.len() } else { v.len().min(100) };
            let at = rng.below(near - 3);
            v[at..at + 4].copy_from_slice(&rng.evil().to_le_bytes());
        }
        3 => v.truncate(rng.below(e.len() + 1)),
        4 if !v.is_empty() => {
            for _ in 0..1 + rng.below(4) {
                let at = rng.below(v.len());
                v[at] = rng.below(256) as u8;
            }
        }
        // Read as something else. Not as a new canvas size: that would drop all layers.
        5 => return (lapse::LAYERS + rng.below(11) as u8, v),
        6 | 7 if v.len() >= 12 => v[8..12].copy_from_slice(&(rng.below(14) as u32).to_le_bytes()),
        _ => v = bad_dabs(e, rng).unwrap_or(v),
    }
    (kind, v)
}

impl App {
    /// Plays damaged copies of the document's recording to their end.
    pub(super) fn lapse_damage(&mut self, dir: &Path, r: &mut String, check: &mut impl FnMut(&mut String, bool, &str)) {
        self.canvas.lapse_flush(&self.gpu, true);
        let Some(good) = self.canvas.lapse_data() else { return };
        let many = std::env::var("FUDE_FUZZ").ok().and_then(|v| v.parse::<u32>().ok());
        let rounds = many.unwrap_or(1) * 8;
        let (mut broken, mut slowest, mut stuck, mut odd) = (0, Duration::ZERO, 0, 0);
        for round in 0..rounds {
            let mut rng = Rng(0x9e37_79b9 ^ (round + 1).wrapping_mul(0x0101_4f6b));
            let mut out = Vec::new();
            let mut cut = usize::MAX;
            let (mut size, mut layers): (&[u8], &[u8]) = (&[], &[]);
            for (kind, e) in lapse::events(&good.blocks) {
                // In every other round events are missing, so later ones find other layers.
                let lost = round % 2 == 1 && rng.below(12) == 0;
                if !lost {
                    put(&mut out, kind, e);
                }
                match kind {
                    lapse::SIZE => size = e,
                    lapse::LAYERS => layers = e,
                    // A stroke undone on a canvas that is smaller by now.
                    lapse::SWAP if round % 4 == 2 && rng.below(4) == 0 => {
                        for (k, v) in [(lapse::SIZE, &[90, 0, 0, 0, 70, 0, 0, 0][..]), (lapse::LAYERS, layers), (kind, e), (lapse::SIZE, size), (lapse::LAYERS, layers)] {
                            put(&mut out, k, v);
                        }
                        broken += 1;
                    }
                    _ => {}
                }
                // A canvas of another size only now and then: all layers go with the old one.
                if kind == lapse::SIZE && round % 4 != 3 {
                    continue;
                }
                for _ in 0..2 {
                    let (k, v) = damage(kind, e, &mut rng);
                    put(&mut out, k, &v);
                    broken += 1;
                }
                if round % 8 == 7 && out.len() > good.blocks.iter().map(|b| b.len()).sum::<usize>() {
                    cut = out.len() - rng.below(40);
                }
            }
            out.truncate(cut);
            if many.is_some() {
                let _ = std::fs::write(dir.join("lapse_damaged.bin"), &out);
            }
            let blocks: Vec<Arc<[u8]>> = vec![out.into()];
            let mut p = Replay::new(&self.gpu, Saved { blocks, on: false, nums: Vec::new(), layers: 0 });
            let t0 = Instant::now();
            let (loaded, on) = (&mut self.tools_loaded, &mut self.tools_on);
            let mut done = false;
            while !done && t0.elapsed().as_secs() < 60 {
                done = p.run(&mut self.gpu, 1.0, Instant::now() + Duration::from_millis(100), &mut |gpu, t| load_tools(gpu, loaded, on, t));
            }
            // Shown as the export would: the card has to finish all of it.
            let px = p.canvas.read_composite(&mut self.gpu);
            odd += (px.len() != p.canvas.w as usize * p.canvas.h as usize * 4) as u32;
            stuck += !done as u32;
            slowest = slowest.max(t0.elapsed());
        }
        self.test_frame();
        check(
            r,
            broken > 1000 && stuck == 0 && odd == 0,
            &format!("time lapse: {broken} damaged events in {rounds} recordings, each played to its end (slowest {:.1} s, {stuck} stuck, {odd} odd)", slowest.as_secs_f32()),
        );
    }
}
