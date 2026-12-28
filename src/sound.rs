//! The sound track of an animation: one sound file, linked and never copied into the
//! picture. Windows decodes it (mf.rs) piece by piece, so a long song takes no more memory
//! than a short one; what stays is its outline for the timeline, a few KB. Threads and the
//! sound device exist only while something is heard.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use crate::mf::{RATE, SoundReader};
use crate::pack::{take, take_u32};

/// Steps of the outline a second.
pub const PEAKS: u32 = 50;
/// Longest outline kept: two hours.
const MAX_PEAKS: usize = 2 * 3600 * PEAKS as usize;
/// Endings Windows can decode.
pub const ENDINGS: [&str; 7] = ["wav", "mp3", "m4a", "aac", "wma", "flac", "mp4"];

/// Everything runs as usual but nothing is heard (self test).
pub static QUIET: AtomicBool = AtomicBool::new(false);
/// Samples handed to the sound device so far, for the self test.
pub static HEARD: AtomicU32 = AtomicU32::new(0);

/// A document's sound track.
#[derive(Clone, PartialEq, Debug)]
pub struct Sound {
    pub path: PathBuf,
    /// Timeline frame the file starts on; negative leaves out its beginning.
    pub at: i32,
    /// In percent, up to 200.
    pub volume: u32,
    pub muted: bool,
}

impl Sound {
    pub fn new(path: PathBuf) -> Self {
        Self { path, at: 0, volume: 100, muted: false }
    }

    /// The sound as heard from timeline frame `first` on; None when muted.
    pub fn clip(&self, first: u32, fps: u32) -> Option<Clip> {
        (!self.muted && self.volume > 0).then(|| Clip { path: self.path.clone(), start: (self.at - first as i32) as f64 / fps.max(1) as f64, volume: self.volume as f32 / 100.0 })
    }

    pub fn write(&self, out: &mut Vec<u8>) {
        let p = self.path.to_string_lossy();
        out.extend_from_slice(&(p.len() as u32).to_le_bytes());
        out.extend_from_slice(p.as_bytes());
        for v in [self.at as u32, self.volume, self.muted as u32] {
            out.extend_from_slice(&v.to_le_bytes());
        }
    }

    pub fn read(b: &mut &[u8]) -> Option<Self> {
        let n = take_u32(b)? as usize;
        let path = PathBuf::from(std::str::from_utf8(take(b, n.min(32768))?).ok()?);
        let (at, volume, muted) = (take_u32(b)? as i32, take_u32(b)?.min(200), take_u32(b)? != 0);
        (at.unsigned_abs() <= 10 * crate::anim::MAX_FRAMES && !path.as_os_str().is_empty()).then_some(Self { path, at, volume, muted })
    }

    /// The file may have moved together with the document: looks beside it too.
    pub fn find(&mut self, doc: &Path) {
        if !self.path.is_file() {
            if let Some(p) = self.path.file_name().and_then(|n| Some(doc.parent()?.join(n))).filter(|p| p.is_file()) {
                self.path = p;
            }
        }
    }
}

/// A sound placed in time: `start` seconds after the beginning, before it when negative.
#[derive(Clone, PartialEq, Debug)]
pub struct Clip {
    pub path: PathBuf,
    pub start: f64,
    pub volume: f32,
}

impl Clip {
    /// The samples from second `from` on.
    pub fn mix(&self, from: f64) -> Result<Mix, String> {
        let mut reader = SoundReader::open(&self.path).map_err(|e| format!("The sound file: {e}"))?;
        let into = from - self.start;
        if into > 0.0 {
            reader.seek(into)?;
        }
        Ok(Mix { reader: Some(reader), wait: (-into * RATE as f64).round().max(0.0) as u64, at: 0, volume: self.volume, buf: Vec::new(), next: 0 })
    }
}

/// Hands out a clip's samples, with silence before and after it.
pub struct Mix {
    /// None once the file has ended.
    reader: Option<SoundReader>,
    /// Silent samples before the file begins.
    wait: u64,
    at: u64,
    volume: f32,
    buf: Vec<i16>,
    next: usize,
}

impl Mix {
    /// Replaces `out` with everything up to sample number `to` that was not handed out yet,
    /// left and right in turn.
    pub fn until(&mut self, to: u64, out: &mut Vec<i16>) -> Result<(), String> {
        out.clear();
        let n = to.saturating_sub(self.at) as usize * 2;
        self.at = self.at.max(to);
        let quiet = self.wait.min(n as u64 / 2);
        self.wait -= quiet;
        out.resize(quiet as usize * 2, 0);
        while out.len() < n {
            if self.next >= self.buf.len() {
                self.buf.clear();
                self.next = 0;
                let more = match &mut self.reader {
                    Some(r) => r.read(&mut self.buf)?,
                    None => false,
                };
                if !more {
                    self.reader = None;
                    if self.buf.is_empty() {
                        out.resize(n, 0);
                        break;
                    }
                }
                continue;
            }
            let part = &self.buf[self.next..self.buf.len().min(self.next + n - out.len())];
            out.extend(part.iter().map(|&v| if self.volume == 1.0 { v } else { (v as f32 * self.volume).clamp(-32768.0, 32767.0) as i16 }));
            self.next += part.len();
        }
        Ok(())
    }
}

// ---------- outline ----------

/// The loudest sample in each fiftieth of a second, and the file's length.
#[derive(Clone, Debug, PartialEq)]
pub struct Outline {
    pub peaks: Vec<u8>,
    pub secs: f64,
}

pub fn outline(path: &Path, stop: &AtomicBool) -> Result<Outline, String> {
    let mut r = SoundReader::open(path)?;
    let step = (RATE / PEAKS) as usize * 2;
    let (mut peaks, mut buf) = (Vec::new(), Vec::new());
    let loudest = |b: &[i16]| b.iter().map(|v| v.unsigned_abs()).max().unwrap_or(0);
    let mut samples = 0;
    loop {
        let had = buf.len();
        let more = r.read(&mut buf)?;
        samples += buf.len() - had;
        let whole = if more { buf.len() / step * step } else { buf.len() };
        peaks.extend(buf[..whole].chunks(step).map(|c| (loudest(c) >> 7).min(255) as u8));
        buf.drain(..whole);
        if !more || peaks.len() >= MAX_PEAKS {
            break;
        }
        if stop.load(Ordering::Relaxed) {
            return Err("stopped".into());
        }
    }
    peaks.shrink_to_fit();
    Ok(Outline { peaks, secs: samples as f64 / 2.0 / RATE as f64 })
}

/// The outline of the file in use, worked out on a thread of its own.
#[derive(Default)]
pub struct Waves {
    path: PathBuf,
    got: Arc<Mutex<Option<Result<Outline, String>>>>,
    stop: Arc<AtomicBool>,
}

impl Drop for Waves {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

impl Waves {
    /// Whether the outline is there.
    pub fn done(&self) -> bool {
        self.got.lock().is_ok_and(|g| matches!(&*g, Some(Ok(_))))
    }

    /// Starts reading `path` unless it is the file already known. `wake` runs once done.
    pub fn want(&mut self, path: &Path, wake: impl FnOnce() + Send + 'static) {
        if self.path == path {
            return;
        }
        *self = Self::default();
        self.path = path.into();
        let (path, got, stop) = (self.path.clone(), self.got.clone(), self.stop.clone());
        let _ = std::thread::Builder::new().name("sound outline".into()).spawn(move || {
            let r = outline(&path, &stop);
            if let Ok(mut g) = got.lock() {
                *g = Some(r);
            }
            wake();
        });
    }

    /// Runs `f` on the outline, or on why there is none. None while it is being read.
    pub fn with<R>(&self, f: impl FnOnce(&Result<Outline, String>) -> R) -> Option<R> {
        self.got.lock().ok()?.as_ref().map(f)
    }
}

// ---------- playing ----------

/// Sound that plays along with the frames. Dropping it stops the sound.
pub struct Playing {
    stop: Arc<AtomicBool>,
    shared: Arc<Mutex<State>>,
}

#[derive(Default)]
struct State {
    /// When the moment the sound began with was, or would have been, heard.
    zero: Option<Instant>,
    error: Option<String>,
}

impl Drop for Playing {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

impl Playing {
    /// Plays `clip` from second `from`. With `round` it goes back to the beginning whenever
    /// that many seconds are over.
    pub fn start(clip: Clip, from: f64, round: Option<f64>) -> Self {
        let p = Self { stop: Default::default(), shared: Default::default() };
        let (stop, shared) = (p.stop.clone(), p.shared.clone());
        let _ = std::thread::Builder::new().name("sound".into()).spawn(move || {
            if let Err(e) = play(&clip, from, round, &stop, &shared) {
                if let Ok(mut s) = shared.lock() {
                    s.error = Some(e);
                }
            }
        });
        p
    }

    /// When the sound's first moment was heard, once it is running: the clock to follow.
    pub fn zero(&self) -> Option<Instant> {
        self.shared.lock().ok()?.zero
    }

    /// Why nothing is heard, told once.
    pub fn error(&self) -> Option<String> {
        self.shared.lock().ok()?.error.take()
    }
}

/// Samples in one of the device's buffers: a twentieth of a second.
const PIECE: usize = RATE as usize / 20;

fn play(clip: &Clip, from: f64, round: Option<f64>, stop: &AtomicBool, shared: &Mutex<State>) -> Result<(), String> {
    let mut mix = clip.mix(from)?;
    // Samples until the next turn round.
    let turn = round.map(|r| (r * RATE as f64).round().max(1.0) as u64);
    let mut left = round.map_or(u64::MAX, |r| ((r - from).max(0.0) * RATE as f64).round() as u64);
    let mut dev = out::Device::open(PIECE, 3)?;
    let (mut wave, mut part) = (Vec::with_capacity(PIECE * 2), Vec::new());
    while !stop.load(Ordering::Relaxed) {
        if !dev.free() {
            dev.wait();
            if let (Some(n), Ok(mut s)) = (dev.played(), shared.lock()) {
                s.zero = Instant::now().checked_sub(Duration::from_secs_f64(n as f64 / RATE as f64));
            }
            continue;
        }
        wave.clear();
        while wave.len() < PIECE * 2 {
            if left == 0 {
                mix = clip.mix(0.0)?;
                left = turn.unwrap_or(u64::MAX);
            }
            let n = (PIECE - wave.len() / 2).min(left as usize);
            mix.until(mix.at + n as u64, &mut part)?;
            wave.extend_from_slice(&part);
            left = left.saturating_sub(n as u64);
        }
        dev.put(&wave);
    }
    Ok(())
}

/// Short bits of the sound while the playhead is dragged or stepped. Its thread goes away
/// a moment after the last one.
#[derive(Default)]
pub struct Scrub {
    tx: Option<(Sender<f64>, Clip)>,
}

impl Scrub {
    /// Lets a moment be heard from second `at`.
    pub fn hear(&mut self, clip: Clip, at: f64) {
        if let Some((tx, c)) = &self.tx {
            if *c == clip && tx.send(at).is_ok() {
                return;
            }
        }
        let (tx, rx) = channel();
        let _ = tx.send(at);
        let c = clip.clone();
        let _ = std::thread::Builder::new().name("sound scrub".into()).spawn(move || {
            // Nothing to say here: playing tells what is wrong with the file.
            let _ = scrub(&c, &rx);
        });
        self.tx = Some((tx, clip));
    }
}

fn scrub(clip: &Clip, rx: &Receiver<f64>) -> Result<(), String> {
    let mut dev = out::Device::open(PIECE, 3)?;
    let mut wave = Vec::new();
    // Kept open between two bits: only the place changes.
    let mut mix = clip.mix(0.0)?;
    loop {
        let mut at = match rx.recv_timeout(Duration::from_secs(2)) {
            Ok(v) => v,
            Err(RecvTimeoutError::Timeout | RecvTimeoutError::Disconnected) => return Ok(()),
        };
        // Only the last place counts.
        while let Ok(v) = rx.try_recv() {
            at = v;
        }
        let into = at - clip.start;
        if into < 0.0 {
            continue;
        }
        let there = match &mut mix.reader {
            Some(r) => r.seek(into).is_ok(),
            None => false,
        };
        if there {
            mix.buf.clear();
            (mix.next, mix.wait) = (0, 0);
        } else {
            mix = clip.mix(at)?;
        }
        mix.until(mix.at + PIECE as u64 * 2, &mut wave)?;
        // Soft ends, or every bit would click.
        let (n, soft) = (wave.len() / 2, RATE as usize / 200);
        for i in 0..soft.min(n / 2) {
            for k in [i * 2, i * 2 + 1, (n - 1 - i) * 2, (n - 1 - i) * 2 + 1] {
                wave[k] = (wave[k] as i32 * i as i32 / soft as i32) as i16;
            }
        }
        for p in wave.chunks(PIECE * 2) {
            while !dev.free() {
                dev.wait();
            }
            dev.put(p);
        }
    }
}

#[cfg(not(windows))]
mod out {
    pub struct Device;

    impl Device {
        pub fn open(_: usize, _: usize) -> Result<Self, String> {
            Err("Sound needs Windows".into())
        }
        pub fn free(&mut self) -> bool {
            true
        }
        pub fn wait(&self) {}
        pub fn put(&mut self, _: &[i16]) {}
        pub fn played(&self) -> Option<u32> {
            None
        }
    }
}

/// The sound device through winmm.dll, loaded only here.
#[cfg(windows)]
mod out {
    use std::ffi::c_void;
    use std::ptr::null_mut;
    use std::sync::atomic::Ordering;

    use windows_sys::Win32::Foundation::{CloseHandle, FreeLibrary, HANDLE, HMODULE};
    use windows_sys::Win32::System::LibraryLoader::{GetProcAddress, LOAD_LIBRARY_SEARCH_SYSTEM32, LoadLibraryExW};
    use windows_sys::Win32::System::Threading::{CreateEventW, WaitForSingleObject};

    #[repr(C, packed(1))]
    struct Format {
        tag: u16,
        channels: u16,
        rate: u32,
        bytes: u32,
        align: u16,
        bits: u16,
        more: u16,
    }

    #[repr(C)]
    struct Header {
        data: *mut u8,
        len: u32,
        recorded: u32,
        user: usize,
        flags: u32,
        loops: u32,
        next: *mut c_void,
        reserved: usize,
    }

    #[repr(C, packed(1))]
    struct Time {
        kind: u32,
        v: u32,
        more: u32,
    }

    const DONE: u32 = 1;
    const QUEUED: u32 = 16;
    const DEFAULT: u32 = u32::MAX;
    const BY_EVENT: u32 = 0x0005_0000;
    const IN_SAMPLES: u32 = 2;

    type Wave = *mut c_void;
    type OnHeader = unsafe extern "system" fn(Wave, *mut Header, u32) -> u32;
    type OnWave = unsafe extern "system" fn(Wave) -> u32;
    type OnTime = unsafe extern "system" fn(Wave, *mut Time, u32) -> u32;
    type Open = unsafe extern "system" fn(*mut Wave, u32, *const Format, usize, usize, u32) -> u32;

    /// Headers and their samples keep their place in memory while the device has them.
    struct Buffer {
        head: Box<Header>,
        px: Box<[i16]>,
    }

    pub struct Device {
        wave: Wave,
        event: HANDLE,
        lib: HMODULE,
        write: OnHeader,
        unprepare: OnHeader,
        reset: OnWave,
        close: OnWave,
        position: OnTime,
        bufs: Vec<Buffer>,
    }

    const HEAD: u32 = std::mem::size_of::<Header>() as u32;

    impl Device {
        /// `count` buffers of `len` samples each.
        pub fn open(len: usize, count: usize) -> Result<Self, String> {
            let name: Vec<u16> = "winmm.dll\0".encode_utf16().collect();
            // SAFETY: the functions of winmm.dll with their documented types. What was
            // opened is closed again when a later step fails.
            unsafe {
                let lib = LoadLibraryExW(name.as_ptr(), null_mut(), LOAD_LIBRARY_SEARCH_SYSTEM32);
                if lib.is_null() {
                    return Err("There is no sound output".into());
                }
                macro_rules! sym {
                    ($n:literal) => {
                        match GetProcAddress(lib, concat!($n, "\0").as_ptr()) {
                            Some(f) => std::mem::transmute(f),
                            None => {
                                FreeLibrary(lib);
                                return Err("There is no sound output".into());
                            }
                        }
                    };
                }
                let (open, prepare): (Open, OnHeader) = (sym!("waveOutOpen"), sym!("waveOutPrepareHeader"));
                let (write, unprepare) = (sym!("waveOutWrite"), sym!("waveOutUnprepareHeader"));
                let (reset, close, position) = (sym!("waveOutReset"), sym!("waveOutClose"), sym!("waveOutGetPosition"));
                let event = CreateEventW(std::ptr::null(), 0, 0, std::ptr::null());
                let f = Format { tag: 1, channels: 2, rate: super::RATE, bytes: super::RATE * 4, align: 4, bits: 16, more: 0 };
                let mut wave = null_mut();
                if event.is_null() || open(&mut wave, DEFAULT, &f, event as usize, 0, BY_EVENT) != 0 {
                    if !event.is_null() {
                        CloseHandle(event);
                    }
                    FreeLibrary(lib);
                    return Err("There is no sound output, or another program keeps it for itself".into());
                }
                let mut d = Self { wave, event, lib, write, unprepare, reset, close, position, bufs: Vec::with_capacity(count) };
                for _ in 0..count {
                    let mut px = vec![0i16; len * 2].into_boxed_slice();
                    let mut head = Box::new(Header { data: px.as_mut_ptr().cast(), len: (len * 4) as u32, recorded: 0, user: 0, flags: 0, loops: 0, next: null_mut(), reserved: 0 });
                    if prepare(wave, &mut *head, HEAD) != 0 {
                        return Err("There is no sound output".into());
                    }
                    d.bufs.push(Buffer { head, px });
                }
                Ok(d)
            }
        }

        fn idle(&self) -> Option<usize> {
            // SAFETY: the device changes the flags behind the compiler's back.
            self.bufs.iter().position(|b| unsafe { std::ptr::read_volatile(&b.head.flags) } & QUEUED == 0)
        }

        /// Whether a buffer can be filled.
        pub fn free(&mut self) -> bool {
            self.idle().is_some()
        }

        /// Sleeps until a buffer has been played.
        pub fn wait(&self) {
            // SAFETY: an event of this device. The limit is for a device that was unplugged.
            unsafe { WaitForSingleObject(self.event, 200) };
        }

        pub fn put(&mut self, px: &[i16]) {
            let Some(i) = self.idle() else { return };
            let b = &mut self.bufs[i];
            let n = px.len().min(b.px.len());
            if super::QUIET.load(Ordering::Relaxed) {
                b.px.fill(0);
            } else {
                b.px[..n].copy_from_slice(&px[..n]);
                b.px[n..].fill(0);
            }
            super::HEARD.fetch_add(n as u32 / 2, Ordering::Relaxed);
            b.head.flags &= !DONE;
            // SAFETY: a prepared header whose samples stay where they are.
            unsafe { (self.write)(self.wave, &mut *b.head, HEAD) };
        }

        /// Samples heard since the device was opened.
        pub fn played(&self) -> Option<u32> {
            let mut t = Time { kind: IN_SAMPLES, v: 0, more: 0 };
            // SAFETY: writes the time asked for, or says in `kind` what it wrote instead.
            let r = unsafe { (self.position)(self.wave, &mut t, std::mem::size_of::<Time>() as u32) };
            (r == 0 && t.kind == IN_SAMPLES).then_some(t.v)
        }
    }

    impl Drop for Device {
        fn drop(&mut self) {
            // SAFETY: the device gives every buffer back on reset, then all of it can go.
            unsafe {
                (self.reset)(self.wave);
                for b in &mut self.bufs {
                    (self.unprepare)(self.wave, &mut *b.head, HEAD);
                }
                (self.close)(self.wave);
                CloseHandle(self.event);
                FreeLibrary(self.lib);
            }
        }
    }
}

/// A plain sound file for the tests: 16 bit samples, `channels` of them side by side.
pub fn wav(rate: u32, channels: u16, px: &[i16]) -> Vec<u8> {
    let n = px.len() as u32 * 2;
    let mut b = Vec::with_capacity(44 + n as usize);
    b.extend_from_slice(b"RIFF");
    b.extend_from_slice(&(36 + n).to_le_bytes());
    b.extend_from_slice(b"WAVEfmt \x10\0\0\0\x01\0");
    b.extend_from_slice(&channels.to_le_bytes());
    b.extend_from_slice(&rate.to_le_bytes());
    b.extend_from_slice(&(rate * channels as u32 * 2).to_le_bytes());
    b.extend_from_slice(&(channels * 2).to_le_bytes());
    b.extend_from_slice(b"\x10\0data");
    b.extend_from_slice(&n.to_le_bytes());
    px.iter().for_each(|v| b.extend_from_slice(&v.to_le_bytes()));
    b
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn files_keep_the_sound() {
        let s = Sound { path: "C:/a b/song.mp3".into(), at: -12, volume: 80, muted: true };
        let mut b = Vec::new();
        s.write(&mut b);
        assert_eq!(Sound::read(&mut &b[..]).as_ref(), Some(&s));
        for cut in 0..b.len() {
            assert!(Sound::read(&mut &b[..cut]).is_none());
        }
        assert!(s.clip(0, 12).is_none());
        let c = Sound { muted: false, ..s }.clip(6, 12).unwrap();
        assert_eq!((c.start, c.volume), (-1.5, 0.8));
    }

    /// Silence, the file at its place, silence: from the start and from the middle.
    #[cfg(windows)]
    #[test]
    fn the_sound_sits_where_it_was_put() {
        let path = std::env::temp_dir().join(format!("fude-sound-{}.wav", std::process::id()));
        // One second of a ramp, mono at the rate used here.
        let ramp: Vec<i16> = (0..RATE).map(|i| (i / 2) as i16).collect();
        std::fs::write(&path, wav(RATE, 1, &ramp)).unwrap();
        let clip = Clip { path: path.clone(), start: 0.5, volume: 1.0 };
        let mut m = match clip.mix(0.0) {
            Ok(m) => m,
            Err(e) => {
                assert!(e.contains("Media Feature Pack"), "{e}");
                return;
            }
        };
        let (mut all, mut part) = (Vec::new(), Vec::new());
        for k in 1..=20 {
            m.until(k * 4800, &mut part).unwrap();
            assert_eq!(part.len(), 9600);
            all.extend_from_slice(&part);
        }
        let at = |i: usize| all[i * 2];
        assert!((0..24000).all(|i| at(i) == 0));
        assert!((0..48000).all(|i| at(24000 + i) == ramp[i] && all[(24000 + i) * 2 + 1] == ramp[i]));
        assert!((72000..96000).all(|i| at(i) == 0));
        clip.mix(1.0).unwrap().until(100, &mut part).unwrap();
        assert!((0..100).all(|i| part[i * 2].abs_diff(ramp[24000 + i]) <= 1), "{:?} instead of {:?}", &part[..8], &ramp[24000..24004]);
        let o = outline(&path, &AtomicBool::new(false)).unwrap();
        assert_eq!((o.peaks.len(), o.secs), (PEAKS as usize, 1.0));
        assert!(o.peaks.windows(2).all(|w| w[0] <= w[1]) && o.peaks[49] > 180);
        std::fs::remove_file(&path).unwrap();
    }

    /// An MP3 file made by hand: 100 frames, 44100 Hz, mono, one low tone all the way.
    #[cfg(windows)]
    #[test]
    fn mp3_files_are_heard() {
        // The side information of a frame, bit by bit: both halves have one step of 1/4 in
        // the eleventh of the 576 frequencies, in 8 bits of Huffman table 1.
        let mut bits: Vec<bool> = vec![false; 18];
        for _ in 0..2 {
            for (v, n) in [(8u32, 12u32), (6, 9), (202, 8), (0, 4), (0, 1), (1, 5), (1, 5), (1, 5), (0, 4), (0, 3), (0, 3)] {
                bits.extend((0..n).rev().map(|k| v >> k & 1 == 1));
            }
        }
        let mut frame = vec![0xFF, 0xFB, 0x50, 0xC0];
        frame.extend(bits.chunks(8).map(|c| c.iter().fold(0u8, |a, &b| a << 1 | b as u8)));
        assert_eq!(frame.len(), 21);
        frame.extend([0b1111_1010; 2]);
        frame.resize(208, 0);
        let path = std::env::temp_dir().join(format!("fude-sound-{}.mp3", std::process::id()));
        std::fs::write(&path, frame.repeat(100)).unwrap();
        let got = outline(&path, &AtomicBool::new(false));
        std::fs::remove_file(&path).unwrap();
        let o = match got {
            Ok(o) => o,
            Err(e) => {
                assert!(e.contains("Media Feature Pack"), "{e}");
                return;
            }
        };
        let want = 100.0 * 1152.0 / 44100.0;
        assert!((o.secs - want).abs() < 0.08, "{} instead of {want} seconds", o.secs);
        let mid = &o.peaks[o.peaks.len() / 4..o.peaks.len() * 3 / 4];
        let (low, high) = (mid.iter().min().unwrap(), mid.iter().max().unwrap());
        assert!(*low > 8 && *high < 250, "peaks from {low} to {high}");
    }
}
