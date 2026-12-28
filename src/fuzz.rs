//! Unit tests that feed every reader cut and garbled files. A damaged file may give an
//! error or a wrong picture, but never a panic (it would end the program), a hang or a
//! request for far more memory than the file can be worth. `FUDE_FUZZ=20` makes a run 20
//! times as long.

use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;
use std::io::Cursor;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering::Relaxed};
use std::time::{Duration, Instant};

use crate::adjust::Adjust;
use crate::canvas::IRect;
use crate::depth::Depth;
use crate::fill::{Fill, Tile};
use crate::io::{DocData, Extra, LayerData};
use crate::source::{FileLayer, Source};
use crate::tiff::Tiff;
use crate::vector::{Path as Outline, Vector};
use crate::zip::{ZipReader, ZipWriter};

/// Counts what the current thread holds and the most it held.
struct Counting;

thread_local! {
    static LIVE: Cell<i64> = const { Cell::new(0) };
    static PEAK: Cell<i64> = const { Cell::new(0) };
}

fn count(by: i64) {
    let _ = LIVE.try_with(|l| {
        l.set(l.get() + by);
        let _ = PEAK.try_with(|p| p.set(p.get().max(l.get())));
    });
}

unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, l: Layout) -> *mut u8 {
        count(l.size() as i64);
        unsafe { System.alloc(l) }
    }
    unsafe fn alloc_zeroed(&self, l: Layout) -> *mut u8 {
        count(l.size() as i64);
        unsafe { System.alloc_zeroed(l) }
    }
    unsafe fn dealloc(&self, p: *mut u8, l: Layout) {
        count(-(l.size() as i64));
        unsafe { System.dealloc(p, l) }
    }
    unsafe fn realloc(&self, p: *mut u8, l: Layout, n: usize) -> *mut u8 {
        count(n as i64 - l.size() as i64);
        unsafe { System.realloc(p, l, n) }
    }
}

#[global_allocator]
static COUNTING: Counting = Counting;

/// Small numbers that are the same on every run.
struct Dice(u64);

impl Dice {
    fn next(&mut self, below: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 >> 11) as usize % below.max(1)
    }
}

fn rounds() -> usize {
    std::env::var("FUDE_FUZZ").ok().and_then(|v| v.parse().ok()).unwrap_or(1)
}

/// How often a file is cut short, at lengths spread over all of it.
const CUTS: usize = 60;

/// What a damaged size or count tends to become: huge, negative, just inside the limits.
const FIELDS: [[u8; 4]; 7] = [
    [0xff; 4],
    [0x7f, 0xff, 0xff, 0xff],
    [0xff, 0xff, 0xff, 0x7f],
    [0, 0, 0x40, 0],
    [0, 0x40, 0, 0],
    [0, 0, 0, 0],
    [0x7f, 0xc0, 0, 0],
];

/// Damaged version `k` of `b`: cut short first, then with a few random bytes, pieces
/// taken out or doubled.
fn damage(b: &[u8], k: usize, d: &mut Dice) -> (Vec<u8>, String) {
    let n = b.len();
    if k < CUTS {
        // Every third length near the start, where the headers are, then evenly spread.
        let at = if k < 24 { k * 3 } else { n * (k - 23) / (CUTS - 23) }.min(n);
        return (b[..at].to_vec(), format!("cut to {at} of {n}"));
    }
    let mut v = b.to_vec();
    if n == 0 {
        return (v, "empty".into());
    }
    // Half of the hits land in the first kilobyte: headers matter more than pixels.
    let near = |d: &mut Dice| if d.next(2) == 0 { d.next(n.min(1024)) } else { d.next(n) };
    let at = near(d);
    let to = (at + 1 + d.next(40)).min(n);
    let what = d.next(3);
    match what {
        0 => drop(v.drain(at..to)),
        1 => drop(v.splice(at..at, b[at..to].to_vec())),
        _ => {
            for _ in 0..1 + d.next(6) {
                let i = near(d);
                v[i] = d.next(256) as u8;
            }
        }
    }
    (v, format!("{} at {at}, number {k}", ["piece out", "piece doubled", "bytes"][what]))
}

/// Every field of the first and last `reach` bytes, blown up one at a time.
fn fields(b: &[u8], reach: usize, k: usize) -> Option<(Vec<u8>, String)> {
    let (i, f) = (k / FIELDS.len(), FIELDS[k % FIELDS.len()]);
    let at = if i < reach { i } else { b.len().saturating_sub(reach).max(reach) + i - reach };
    if i >= reach * 2 || at >= b.len() {
        return None;
    }
    let mut v = b.to_vec();
    v.iter_mut().skip(at).zip(f).for_each(|(o, s)| *o = s);
    Some((v, format!("{f:02x?} at {at}")))
}

/// Every quoted number in an XML file, replaced by unlikely ones.
fn numbers(b: &[u8], k: usize) -> Option<(Vec<u8>, String)> {
    const NEW: [&str; 9] = ["0", "-1", "16384", "32768", "2147483647", "-2147483648", "4294967296", "NaN", "1e39"];
    let s = std::str::from_utf8(b).ok()?;
    let mut at = 0;
    let mut found = Vec::new();
    for part in s.split('"') {
        if part.parse::<f64>().is_ok() {
            found.push(at..at + part.len());
        }
        at += part.len() + 1;
    }
    let (r, new) = (found.get(k / NEW.len())?.clone(), NEW[k % NEW.len()]);
    Some(([&s[..r.start], new, &s[r.end..]].concat().into_bytes(), format!("{new} at {}", r.start)))
}

/// Most memory a small damaged file may take while it is read. A header that says 16384 rows
/// is believed: the nine pixel layers of `doc` take 90 MB then in 32 bit.
const LIMIT: i64 = 100 << 20;

/// Runs `read` over damaged versions of every file in `files`, on a thread with the small
/// stack the program's main thread has: `reach` for `fields`, `each` random ones per file.
fn run(kind: &'static str, files: Vec<(String, Vec<u8>)>, reach: usize, each: usize, limit: i64, read: impl Fn(&[u8]) + Send + 'static) {
    let (tx, rx) = std::sync::mpsc::channel::<Option<String>>();
    let work = std::thread::Builder::new().stack_size(1 << 20).spawn(move || {
        let mut bad = Vec::new();
        let (mut most, mut slow) = ((0, String::new()), (Duration::ZERO, String::new()));
        for (name, whole) in files {
            read(&whole);
            let mut d = Dice(0x9e37_79b9_7f4a_7c15 ^ whole.len() as u64);
            let xml = whole.starts_with(b"<?xml");
            let swept = (0..).map_while(|k| if xml { numbers(&whole, k) } else { fields(&whole, reach * rounds(), k) });
            let random = (0..CUTS + each * rounds()).map(|k| damage(&whole, k, &mut d));
            for (b, how) in swept.chain(random) {
                let case = format!("{name}, {how}");
                let _ = tx.send(Some(case.clone()));
                let t = Instant::now();
                let start = LIVE.get();
                PEAK.set(start);
                let ok = catch_unwind(AssertUnwindSafe(|| read(&b))).is_ok();
                let (used, took) = (PEAK.get() - start, t.elapsed());
                if used > most.0 {
                    most = (used, case.clone());
                }
                if took > slow.0 {
                    slow = (took, case.clone());
                }
                if !ok || used > limit {
                    bad.push(format!("{case}: {}", if ok { format!("{} MB", used >> 20) } else { "panic".into() }));
                    if let Ok(dir) = std::env::var("FUDE_FUZZ_KEEP") {
                        let _ = std::fs::write(Path::new(&dir).join(format!("{kind}-{}", bad.len())), &b);
                    }
                }
            }
        }
        println!("{kind}: at most {} MB ({}), slowest {:?} ({})", most.0 >> 20, most.1, slow.0, slow.1);
        let _ = tx.send(None);
        bad
    });
    // A case that takes this long hangs, even on a busy machine.
    let mut last = String::new();
    loop {
        match rx.recv_timeout(Duration::from_secs(60)) {
            Ok(Some(c)) => last = c,
            Ok(None) => break,
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => panic!("{kind} hangs: {last}"),
            Err(_) => break,
        }
    }
    let bad = work.unwrap().join().unwrap_or_else(|_| vec![format!("{last}: ended the thread")]);
    assert!(bad.is_empty(), "{kind}, {} bad:\n{}", bad.len(), bad[..bad.len().min(30)].join("\n"));
}

fn testdata(dir: &str, ext: &str) -> Vec<(String, Vec<u8>)> {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("testdata").join(dir);
    let mut v: Vec<PathBuf> = std::fs::read_dir(dir).unwrap().flatten().map(|f| f.path()).filter(|p| p.extension().is_some_and(|e| e == ext)).collect();
    v.sort();
    v.iter().map(|p| (p.file_name().unwrap().to_string_lossy().into_owned(), std::fs::read(p).unwrap())).collect()
}

pub(crate) fn layer(name: &str, rgba: Vec<u8>) -> LayerData {
    LayerData { name: name.into(), opacity: 0.8, blend: 3, visible: true, lock_alpha: false, clip: false, group: false, open: true, parent: None, rgba, mask: None, mask_on: true, adjust: None, extra: Default::default() }
}

const W: u32 = 40;
const H: u32 = 30;

fn pixels(seed: u32) -> Vec<u8> {
    let mut v: Vec<u8> = (0..W * H).flat_map(|i| [(i * seed) as u8, (i / 5) as u8, (i * i >> 6) as u8, if i % 7 == 0 { 90 } else { 255 }]).collect();
    crate::io::premultiply(&mut v);
    v
}

/// A document with one of everything files hold.
fn doc() -> DocData {
    let mut layers = vec![layer("Paint", pixels(3))];
    layers[0].mask = Some((0..W * H).map(|i| i as u8).collect());
    let mut style = crate::style::Style::default();
    style.fx.iter_mut().for_each(|f| f.on = true);
    for k in [6, 7, 8, 9, 0, 5] {
        style.more.push(crate::stylemore::More::new(k));
    }
    layers[0].extra.style = Some(style);
    for k in 0..crate::adjust::KINDS.len() {
        layers.push(LayerData { adjust: Some(Adjust::new(k, [0.1; 3], [0.9; 3])), clip: k % 2 == 0, parent: Some(9), ..layer(crate::adjust::KINDS[k], Vec::new()) });
    }
    layers.push(LayerData { group: true, ..layer("Group", Vec::new()) });
    layers.push(layer("Top", pixels(7)));
    // Fill layers have no pixels in a document, file and shape layers do.
    let tile = Tile::Image(crate::io::encode_png_in(&pixels(9), W, H, &None).unwrap().into());
    let mut pattern = Fill::new(2, [0.1; 3], [0.9; 3]);
    if let Fill::Pattern(p) = &mut pattern {
        p.tile = tile;
    }
    for (name, fill) in [("Gradient", Fill::new(1, [0.1; 3], [0.9; 3])), ("Pattern", pattern)] {
        let mut l = layer(name, Vec::new());
        l.extra.fill = Some(fill);
        layers.push(l);
    }
    let shape = Vector { paths: vec![Outline::ellipse([5.0, 5.0], [30.0, 20.0]), Outline::line([1.0, 2.0], [38.0, 25.0])], line_on: true, width: 3.0, ..Default::default() };
    let file = FileLayer::new(Path::new("C:/none/picture.png"), [20, 10], (1, 2), [W, H]);
    let png = crate::io::encode_png_in(&pixels(9), W, H, &None).unwrap();
    let object = FileLayer::of_object(&crate::object::Contents::of_file("inside.png", png, 77).unwrap(), [W, H]);
    let mut text = crate::text::Text { edge: 2.0, frame: Some([30.0, 20.0]), ..Default::default() };
    text.insert(0, "Hey \u{65e5}\u{672c}\nyou", &crate::text::Look { size: 9.0, ..Default::default() });
    text.apply(1..3, &|l| (l.size, l.under) = (12.0, true));
    text.balloon = Some(crate::balloon::Balloon { tails: vec![crate::balloon::Tail { tip: [20.0, 30.0], width: 0.2, bend: 0.3 }], ..Default::default() });
    let on_path = crate::text::Text { track: Some(crate::text::Track { path: Outline::ellipse([5.0, 5.0], [30.0, 20.0]), start: 0.2, flip: true }), balloon: None, frame: None, ..text.clone() };
    let rays = crate::rays::Rays::new(false, [20.0, 12.0], [W as f32, H as f32], [0.0; 3]);
    for source in [Source::Vector(shape), Source::File(file), Source::File(object), Source::Text(text), Source::Text(on_path), Source::Rays(rays)] {
        let mut l = layer("Source", pixels(11));
        l.extra.source = Some(source);
        layers.push(l);
    }
    let cel = Arc::new(crate::pack::Cel::pack(&pixels(5), W, [0, 0]));
    let mask = Arc::new(crate::pack::Cel::pack_mask(&(0..W * H).map(|i| (i * 7) as u8).collect::<Vec<_>>(), W));
    let motion = || {
        let mut m = crate::motion::Motion::new(1, [4.0, 5.0]);
        m.set(5, crate::motion::Pose { x: 3.0, turn: 90.0, opacity: 0.5, ..Default::default() });
        m
    };
    use crate::anim::Key;
    let mut keys = vec![Key::new(0, cel.clone()), Key::new(3, cel.clone()), Key::new(6, cel)];
    keys[2].name = Some("Jump".into());
    (keys[0].mark, keys[1].lit) = (2, true);
    // The mask only counts on a layer that has one; the block is read all the same.
    let masks = (vec![Key::new(0, mask.clone()), Key::new(4, mask)], 0);
    let more = crate::anim::Extras { camera: Some(motion()), sound: Some(crate::sound::Sound::new("C:/none/walk.wav".into())) };
    let anim = crate::anim::AnimData {
        doc: crate::anim::Anim { end: 8, more, ..Default::default() },
        tracks: vec![crate::anim::TrackData { layer: 10, keys, live: 1, onion: true, mask: Some(masks), motion: Some(motion()) }],
        depth: Depth::U8,
    };
    // Two events of the time lapse: a kind, the length, the content.
    let events: [u8; 18] = [8, 4, 0, 0, 0, 1, 0, 0, 0, 8, 4, 0, 0, 0, 2, 0, 0, 0];
    let lapse = crate::lapse::Saved { blocks: vec![events[..].into()], on: true, nums: (1..=layers.len() as u32).collect(), layers: 20 };
    let saved = vec![crate::channels::Saved::new("Hair", &pixels(9)[..(W * H) as usize]), crate::channels::Saved::new("Sky", &[255; (W * H) as usize])];
    DocData { w: W, h: H, active: 1, depth: Depth::U8, layers, profile: crate::icc::builtin(1), note: None, extra: Extra { anim: Some(anim), lapse: Some(lapse), saved, ..Default::default() } }
}

/// The same with more bits.
fn deep_doc(d: Depth) -> DocData {
    let mut doc = doc();
    if let Some(a) = &mut doc.extra.anim {
        a.depth = d;
        a.tracks[0].keys.iter_mut().for_each(|k| k.cel = Arc::new(k.cel.in_depth(d)));
    }
    doc.convert(d);
    doc
}

/// The same with pixels in the fill layers: the program works them out before it writes
/// an OpenRaster file, which has no such layers.
fn baked() -> DocData {
    let mut d = doc();
    d.layers.iter_mut().filter(|l| l.extra.fill.is_some()).for_each(|l| l.rgba = pixels(13));
    d
}

fn written(ext: &str, f: impl FnOnce(&Path)) -> (String, Vec<u8>) {
    static N: AtomicU32 = AtomicU32::new(0);
    let p = std::env::temp_dir().join(format!("fude-fuzz-{}-{}.{ext}", std::process::id(), N.fetch_add(1, Relaxed)));
    f(&p);
    let b = std::fs::read(&p).unwrap();
    let _ = std::fs::remove_file(&p);
    (format!("own {ext}"), b)
}

/// Goes through what a reader gave back the way opening it does.
fn use_doc(d: DocData) {
    let px = d.w as usize * d.h as usize;
    for l in &d.layers {
        assert!(l.opacity.is_finite(), "opacity");
        assert!((l.blend as usize) < crate::canvas::BLEND_NAMES.len());
        // A fill layer whose settings are lost has nothing: it opens empty.
        assert!(l.rgba.is_empty() || l.rgba.len() == if l.group || l.adjust.is_some() || l.extra.fill.is_some() { 0 } else { px * d.depth.bytes() }, "pixels");
        assert!(l.mask.as_ref().is_none_or(|m| m.len() == px), "mask");
        if let Some(f) = &l.extra.fill {
            let (w, h, t) = f.table(16384, Depth::U8);
            assert_eq!(t.len(), w as usize * h as usize * 4);
        }
        match &l.extra.source {
            Some(Source::Vector(v)) => {
                if let Some((r, p)) = v.render(IRect::full(d.w, d.h)) {
                    assert!(r.x1 as u32 <= d.w && r.y1 as u32 <= d.h && p.len() == r.w() as usize * r.h() as usize * 4);
                }
            }
            Some(s @ (Source::Text(_) | Source::Rays(_))) => {
                if let Some((r, p)) = crate::vector::render_all(&s.parts().unwrap_or_default(), IRect::full(d.w, d.h)) {
                    assert_eq!(p.len(), r.w() as usize * r.h() as usize * 4);
                }
            }
            Some(s) => drop(s.bounds()),
            None => {}
        }
        if let Some(a) = &l.adjust {
            assert_eq!(a.table(d.depth).len(), 1024);
            assert!(a.hsl().iter().all(|v| v.is_finite()));
        }
    }
    if let Some(a) = &d.extra.anim {
        let mut out = Vec::new();
        for c in a.tracks.iter().flat_map(|t| &t.keys).map(|k| &k.cel) {
            c.unpack(&mut out);
            assert_eq!(out.len(), c.rect.w() as usize * c.rect.h() as usize * c.depth.bytes());
            assert_eq!(c.unpack_doc(d.w, d.h).len(), px * c.depth.bytes());
        }
        for (m, live) in a.tracks.iter().filter_map(|t| t.mask.as_ref()) {
            assert!(*live < m.len() && m.iter().all(|k| k.cel.unpack_mask(d.w, d.h).len() == px));
        }
        for m in a.tracks.iter().filter_map(|t| t.motion.as_ref()).chain(&a.doc.more.camera) {
            let p = m.at(2.5);
            assert!([p.x, p.y, p.turn, p.w, p.h, p.opacity].iter().all(|v| v.is_finite()) && p.w != 0.0 && p.h != 0.0);
        }
    }
}

#[test]
fn fude() {
    // Tile mode, a perspective guide and two rulers, as assist.rs writes them, and guides.
    let mut guides = vec![1u8, 1, 2];
    guides.extend((0..6).flat_map(|v| (v as f32 * 9.0).to_le_bytes()));
    guides.extend(2u16.to_le_bytes());
    for _ in 0..2 {
        guides.push(0);
        guides.extend((0..8).flat_map(|v| (v as f32 * 5.0).to_le_bytes()));
    }
    let aids = crate::aids::Aids { guides: vec![(true, 12.0), (false, 7.5)], sym_center: Some([20.0, 9.0]), ..Default::default() };
    let ext = [crate::aids::block(b"ASST", &guides), aids.chunk()].concat();
    let own = written("fude", |p| crate::io::save_fude_ext(p, &doc(), &ext).unwrap());
    // All of it is there before anything is damaged.
    let (d, after) = crate::io::parse_fude(&own.1).unwrap();
    assert!(d.note.is_none() && d.profile.is_some() && d.extra.anim.is_some() && d.extra.lapse.is_some() && d.layers[0].extra.style.is_some());
    assert_eq!(crate::assist::find(&after).unwrap().3.len(), 2);
    assert_eq!(crate::aids::find(&after), Some((aids.guides, aids.sym_center)));
    run("fude", vec![own], 300, 1500, LIMIT, |b| {
        if let Ok((d, after)) = crate::io::parse_fude(b) {
            use_doc(d);
            if let Some((_, _, points, list)) = crate::assist::find(&after) {
                assert!(points.iter().flatten().chain(list.iter().flat_map(|a| a.p.iter().flatten())).all(|v| v.is_finite()));
            }
            if let Some((lines, center)) = crate::aids::find(&after) {
                assert!(lines.iter().map(|g| g.1).chain(center.into_iter().flatten()).all(|v| v.is_finite()));
            }
        }
    });
    let deep = |d| written("fude", |p| crate::io::save_fude(p, &deep_doc(d)).unwrap());
    run("fude", vec![deep(Depth::U16), deep(Depth::F32)], 200, 700, LIMIT, |b| {
        if let Ok((d, _)) = crate::io::parse_fude(b) {
            use_doc(d)
        }
    });
    // The blocks once more on their own: here every field of them is hit.
    for l in doc().layers.into_iter().filter(|l| l.extra.fill.is_some() || l.extra.source.is_some() || l.extra.style.is_some()) {
        run("blocks", vec![(l.name.clone(), l.extra.encode())], 300, 600, LIMIT, |b| {
            let extra = crate::extras::Extras::decode(b);
            let rgba = if extra.fill.is_some() { Vec::new() } else { pixels(1) };
            use_doc(DocData { w: W, h: H, layers: vec![LayerData { extra, ..layer("One", rgba) }], ..Default::default() });
        });
    }
    run("blocks", vec![("guides".into(), ext)], 200, 1500, LIMIT, |b| drop((crate::assist::find(b), crate::aids::find(b))));
}

/// A small file with one of everything.
pub(crate) fn small_psd() -> Vec<u8> {
    crate::io::psd_bytes(&drawn(doc()), pixels(3)).unwrap()
}

/// With the pixels fill layers get before an export: without them the file cannot be read.
fn drawn(mut d: DocData) -> DocData {
    for l in d.layers.iter_mut().filter(|l| l.extra.fill.is_some()) {
        l.rgba = Depth::U8.converted(pixels(5), d.depth);
    }
    d
}

/// A CMYK picture with a printer's profile inside.
fn ink(ext: &str) -> (String, Vec<u8>) {
    let profile = crate::icc::Profile::parse(crate::icc::tests::press_v2()).unwrap();
    let press = crate::cmyk::Press { profile, intent: crate::icc::Intent::Relative, bpc: true };
    written(ext, |p| crate::cmyk::export(p, pixels(3), W, H, &None, &press, ext == "psd").unwrap())
}

#[test]
fn psd() {
    let own = written("psd", |p| crate::io::export_psd(p, &drawn(doc()), pixels(3)).unwrap());
    let deep = crate::io::tests::deep_psd();
    let read = |b: &[u8]| {
        if let Ok((d, _)) = crate::io::parse_psd(b) {
            use_doc(d)
        }
    };
    run("psd", vec![own, ("16 bit ZIP".into(), deep)], 300, 1500, LIMIT, read);
    let layered = |d| written("psd", |p| crate::io::export_psd(p, &drawn(deep_doc(d)), Depth::U8.converted(pixels(3), d)).unwrap());
    run("psd", vec![layered(Depth::U16), layered(Depth::F32)], 200, 700, LIMIT, read);
    run("psd", vec![ink("psd")], 100, 300, LIMIT, read);
    run("psd", vec![("own psb".into(), crate::psb::tests::from_psd(&small_psd()))], 200, 700, LIMIT, read);
}

type Load = fn(ZipReader) -> Result<(DocData, crate::ora::Notes), String>;

fn unzip(b: Vec<u8>, load: Load) -> Result<(), String> {
    let (d, notes) = ZipReader::new(Cursor::new(b)).and_then(load)?;
    let _ = notes.text();
    use_doc(d);
    Ok(())
}

/// The archive again with one entry changed.
fn pack(all: &[(String, Vec<u8>)], name: &str, data: &[u8]) -> Vec<u8> {
    let mut z = ZipWriter::new(Vec::new());
    for (n, d) in all {
        z.add(n, if n == name { data } else { d }, false).unwrap();
    }
    z.finish().unwrap()
}

fn entries(whole: &[u8]) -> Vec<(String, Vec<u8>)> {
    let mut z = ZipReader::new(Cursor::new(whole.to_vec())).unwrap();
    let names: Vec<String> = z.entries.iter().map(|e| e.name.clone()).collect();
    names.iter().map(|n| (n.clone(), z.read(n, 1 << 24).unwrap())).collect()
}

/// The archive itself, then single entries changed before they are packed, so the damage
/// gets past the checksum.
fn archive(ext: &'static str, whole: Vec<u8>, inside: &[&str], load: Load) {
    let all = entries(&whole);
    // A big file takes long to go through, and its archive is built like a small one's.
    let (reach, each) = if whole.len() > 10_000 { (30, 100) } else { (300, 1000) };
    run(ext, vec![("the archive".into(), whole)], reach, each, LIMIT, move |b| drop(unzip(b.to_vec(), load)));
    for (name, data) in all.iter().filter(|(n, _)| inside.contains(&n.as_str())) {
        let (all, name) = (all.clone(), name.clone());
        run(ext, vec![(name.clone(), data.clone())], 200, 500, LIMIT, move |b| drop(unzip(pack(&all, &name, b), load)));
    }
}

#[test]
fn ora() {
    let own = written("ora", |p| {
        crate::ora::export_ora(p, &baked(), pixels(3)).unwrap();
    });
    archive("ora", own.1, &["stack.xml", "data/layer0.png"], crate::ora::read_ora);
}

#[test]
fn kra() {
    for (name, whole) in testdata("", "kra") {
        let all = entries(&whole);
        // The first layer with pixels stands for all of them, they are read alike.
        let layer = all.iter().map(|e| e.0.as_str()).find(|n| n.contains("/layers/") && !n.contains('.')).unwrap();
        let mut inside = vec![layer, "maindoc.xml"];
        // The other file has dozens of layers, which takes long and shows nothing new.
        inside.truncate(if name == "krita-p3.kra" { 2 } else { 1 });
        archive("kra", whole, &inside, crate::ora::read_kra);
    }
}

fn flat(b: &[u8]) {
    let r = image::ImageReader::new(Cursor::new(b)).with_guessed_format().unwrap();
    if let Ok(pic) = crate::io::decode_picture(r, true) {
        assert_eq!(pic.rgba.len(), pic.w as usize * pic.h as usize * pic.depth.bytes());
    }
}

fn read_tiff(b: &[u8]) {
    if let Ok((w, h, px, ..)) = Tiff::new(Cursor::new(b)).and_then(crate::tiff::pixels) {
        assert_eq!(px.len(), w as usize * h as usize * 4);
    }
}

#[test]
fn tiff() {
    run("tif", vec![ink("tif")], 100, 300, 3 * LIMIT, read_tiff);
    run("tif", testdata("tiff", "tif"), 300, 1000, 3 * LIMIT, read_tiff);
}

/// These two formats can claim much for little; the image crate stops at 512 MB.
#[test]
fn webp_png_jpeg() {
    run("webp", testdata("webp", "webp"), 150, 500, 700 << 20, flat);
    let p3 = crate::icc::builtin(1);
    run("png", vec![written("png", |p| crate::io::export_png(p, pixels(3), W, H, &p3).unwrap())], 60, 200, LIMIT, flat);
    let fine = |p: &Path| crate::io::export_png16(p, Depth::U8.converted(pixels(3), Depth::U16), Depth::U16, W, H, &p3).unwrap();
    run("png", vec![written("png", fine)], 60, 200, LIMIT, flat);
    run("jpg", vec![written("jpg", |p| crate::io::export_jpeg(p, pixels(3), W, H, &p3).unwrap())], 60, 200, 700 << 20, flat);
}

#[test]
fn gif() {
    run("gif", vec![("film".into(), crate::gifread::tests::film())], 800, 1500, 700 << 20, |b| {
        let Ok(mut g) = crate::gifread::Reader::new(b) else { return };
        let n = g.w * g.h * 4;
        while let Ok(Some((px, _))) = g.next() {
            assert_eq!(px.len(), n);
        }
    });
}

#[test]
fn abr() {
    use crate::abr::fixtures;
    use crate::abr_presets::fixtures as newer;
    let files = vec![("version 2".to_string(), fixtures::v2_file()), ("version 6".into(), fixtures::v6_file()), ("version 10".into(), newer::v10_file())];
    run("abr", files, 3000, 3000, LIMIT, |b| {
        let _ = crate::abr::parse(b, &mut |t| {
            assert_eq!(t.px.len(), t.w as usize * t.h as usize);
            assert!(t.w > 0 && t.h > 0);
        });
        for p in crate::abr_presets::presets(b) {
            let b = &p.brush;
            assert!([b.size, b.hardness, b.spacing, b.dual.size, b.dual.spacing, b.dual.angle].iter().all(|v| v.is_finite()));
        }
        let _ = crate::abr_presets::pattern(b, newer::WEAVE);
    });
}

#[test]
fn krita_presets() {
    use crate::kpp::{self, fixtures};
    let files = vec![("packed".to_string(), fixtures::kpp(&fixtures::rich(), true)), ("plain".into(), fixtures::kpp(&fixtures::rich(), false))];
    run("kpp", files, 1500, 2500, LIMIT, |b| {
        if let Ok(p) = kpp::preset(b) {
            let b = &p.brush;
            assert!([b.size, b.hardness, b.spacing, b.roundness, b.angle, b.scatter, b.dual.size, b.dual.spacing, p.scale, p.pattern_scale].iter().all(|v| v.is_finite()));
            assert!(b.size >= 1.0 && b.spacing > 0.0 && b.dy.links.len() <= crate::sensors::MAX_LINKS);
            // A line that reads back, and a picture for the list.
            assert!(crate::brush::Brush::from_line(&b.to_line()).is_some());
        }
        if let Some(g) = kpp::picture(b, true) {
            assert_eq!(g.px.len(), g.w as usize * g.h as usize);
        }
    });
}

#[test]
fn gpl() {
    let text = "GIMP Palette\nName: Test\nColumns: 4\n# c\n255 0 0 Red\n  0 128 255\tBlue\n300 -1 2 x\n".repeat(20);
    run("gpl", vec![("palette".into(), text.into_bytes())], 100, 1000, LIMIT, |b| {
        let _ = crate::app::parse_gpl(&String::from_utf8_lossy(b), "x");
    });
}

#[test]
fn icc() {
    use crate::icc::{self, Intent, Profile, Transform};
    let mut files: Vec<(String, Vec<u8>)> = vec![(icc::BUILTIN[1].to_string(), icc::or_srgb(&icc::builtin(1)).bytes.clone())];
    files.push(("grey".into(), icc::tests::gray(2.2)));
    files.push(("printer 2".into(), icc::tests::press_v2()));
    files.push(("printer 4".into(), icc::tests::press_v4()));
    run("icc", files, 60, 100, LIMIT, |b| {
        let _ = icc::Embedded::read(Some(b.to_vec()), true);
        let Ok(p) = Profile::parse(b.to_vec()) else { return };
        let mut px: Vec<u8> = (0..=255).flat_map(|i| [i, 255 - i, i / 2, 255]).collect();
        for t in [Transform::new(&p, &icc::srgb(), Intent::Relative, true), Transform::new(&icc::srgb(), &p, Intent::Perceptual, false)].into_iter().flatten() {
            t.premul8(&mut px);
        }
    });
    // The short look for the list of profiles reads from the disk.
    let own = vec![("P3".to_string(), icc::or_srgb(&icc::builtin(1)).bytes.clone())];
    let p = std::env::temp_dir().join(format!("fude-fuzz-{}.icc", std::process::id()));
    let q = p.clone();
    run("icc", own, 10, 100, LIMIT, move |b| {
        std::fs::write(&p, b).unwrap();
        let _ = Profile::peek(&p);
    });
    let _ = std::fs::remove_file(q);
}

/// Files that are whole but for a picture size far beyond what they hold.
#[test]
fn claimed_sizes() {
    let peak = |what: &str, f: &dyn Fn() -> Option<String>| {
        let start = LIVE.get();
        PEAK.set(start);
        let e = f().unwrap_or_else(|| panic!("{what} opened"));
        let used = PEAK.get() - start;
        assert!(used < LIMIT, "{what} took {} MB: {e}", used >> 20);
    };
    let side = 16384u32;
    for d in [Depth::U8, Depth::U16, Depth::F32] {
        let whole = if d == Depth::U8 { doc() } else { deep_doc(d) };
        let (_, mut f) = written("fude", |p| crate::io::save_fude(p, &whole).unwrap());
        f[8..12].copy_from_slice(&side.to_le_bytes());
        f[12..16].copy_from_slice(&side.to_le_bytes());
        peak("fude", &|| crate::io::parse_fude(&f).err());
        let (_, mut f) = written("psd", |p| crate::io::export_psd(p, &whole, Depth::U8.converted(pixels(3), d)).unwrap());
        f[14..18].copy_from_slice(&side.to_be_bytes());
        f[18..22].copy_from_slice(&side.to_be_bytes());
        peak("psd", &|| crate::io::parse_psd(&f).err());
    }
    let mut f = crate::io::tests::deep_psd();
    f[14..18].copy_from_slice(&side.to_be_bytes());
    f[18..22].copy_from_slice(&side.to_be_bytes());
    peak("psd", &|| crate::io::parse_psd(&f).err());
    let mut f = crate::io::tests::deep_psd();
    f[14..18].copy_from_slice(&side.to_be_bytes());
    f[18..22].copy_from_slice(&side.to_be_bytes());
    peak("psd", &|| crate::io::parse_psd(&f).err());
    // The size the archives' XML gives, by its first two numbers.
    let (_, own) = written("ora", |p| {
        crate::ora::export_ora(p, &baked(), pixels(3)).unwrap();
    });
    let all = entries(&own);
    let xml = String::from_utf8(all.iter().find(|e| e.0 == "stack.xml").unwrap().1.clone()).unwrap();
    let big = xml.replacen(&format!("w=\"{W}\" h=\"{H}\""), &format!("w=\"{side}\" h=\"{side}\""), 1);
    assert_ne!(xml, big);
    let f = pack(&all, "stack.xml", big.as_bytes());
    peak("ora", &|| unzip(f.clone(), crate::ora::read_ora).err());
    // A TIFF of one long strip: 16384 x 16384, 32 bit float RGB, no data.
    let mut f = b"II*\0\x08\0\0\0".to_vec();
    let tags = [(256u16, 4u16, side), (257, 4, side), (258, 3, 32), (259, 3, 8), (262, 3, 2), (273, 4, 8), (277, 3, 3), (278, 4, side), (279, 4, 50), (339, 3, 3)];
    f.extend_from_slice(&(tags.len() as u16).to_le_bytes());
    for (t, ty, v) in tags {
        f.extend_from_slice(&t.to_le_bytes());
        f.extend_from_slice(&ty.to_le_bytes());
        f.extend_from_slice(&1u32.to_le_bytes());
        f.extend_from_slice(&v.to_le_bytes());
    }
    f.extend_from_slice(&[0; 4]);
    peak("tiff", &|| Tiff::new(Cursor::new(&f[..])).and_then(crate::tiff::pixels).err());
}

/// Pictures over the image crate's 512 MB come back from fude's own files. Takes over a
/// gigabyte, so only when asked for.
#[test]
#[ignore]
fn large_layers_come_back() {
    let (w, h) = (12000u32, 11500u32);
    let mut d = doc();
    (d.w, d.h) = (w, h);
    d.layers = vec![layer("Large", vec![200; (w * h * 4) as usize])];
    d.extra = Extra::default();
    let (_, b) = written("fude", |p| crate::io::save_fude(p, &d).unwrap());
    assert!(crate::io::parse_fude(&b).unwrap().0.layers[0].rgba == d.layers[0].rgba);
}
