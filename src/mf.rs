//! Films and sound through Media Foundation, the part of Windows that brings the H.264, AAC
//! and MP3 codecs. Its libraries are loaded when a film is written or a sound is read and
//! let go right after, so a painting session without either never sees them.
//!
//! Everything here belongs to the thread it was made on.

/// Pictures and sound of a film to be written.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FilmSpec {
    /// Both even.
    pub w: u32,
    pub h: u32,
    pub fps: u32,
    /// 1 to 100.
    pub quality: u32,
    /// The film has a sound track: 16 bit stereo at `RATE`.
    pub sound: bool,
}

/// Samples a second of every sound track written and played.
pub const RATE: u32 = 48_000;

/// Largest film the encoder of Windows takes.
pub const MAX_SIDE: u32 = 4096;
pub const MAX_AREA: u64 = 4096 * 2304;
pub const MIN_SIDE: u32 = 64;

/// Bits a second for pictures of this size: what the encoder aims at when it cannot go by
/// quality alone.
#[cfg(any(windows, test))]
fn bitrate(s: &FilmSpec) -> u32 {
    let per_px = 0.03 + (s.quality.min(100) as f64 / 100.0).powi(2) * 0.27;
    // Twice the frames of the same movement need far less than twice the room.
    let fps = 24.0 * (s.fps as f64 / 24.0).powf(0.6);
    (s.w as f64 * s.h as f64 * fps * per_px).clamp(400_000.0, 120_000_000.0) as u32
}

#[cfg(not(windows))]
mod imp {
    use super::FilmSpec;
    use std::path::Path;

    const NONE: &str = "films and sound need Windows";

    pub struct FilmWriter;

    impl FilmWriter {
        pub fn new(_: &Path, _: &FilmSpec) -> Result<Self, String> {
            Err(NONE.into())
        }
        pub fn picture(&mut self, _: impl FnOnce(&mut [u8])) -> Result<(), String> {
            Err(NONE.into())
        }
        pub fn sound(&mut self, _: &[i16]) -> Result<(), String> {
            Err(NONE.into())
        }
        pub fn finish(self) -> Result<(), String> {
            Err(NONE.into())
        }
    }

    pub struct FilmReader {
        pub size: [u32; 2],
        pub fps: f64,
    }

    impl FilmReader {
        pub fn open(_: &Path) -> Result<Self, String> {
            Err(NONE.into())
        }
        pub fn next(&mut self) -> Result<Option<(f64, Vec<u8>)>, String> {
            Err(NONE.into())
        }
    }

    pub struct SoundReader {
        pub secs: f64,
    }

    impl SoundReader {
        pub fn open(_: &Path) -> Result<Self, String> {
            Err(NONE.into())
        }
        pub fn seek(&mut self, _: f64) -> Result<(), String> {
            Err(NONE.into())
        }
        pub fn read(&mut self, _: &mut Vec<i16>) -> Result<bool, String> {
            Err(NONE.into())
        }
    }
}

#[cfg(windows)]
mod imp {
    use std::ffi::c_void;
    use std::os::windows::ffi::OsStrExt;
    use std::path::Path;
    use std::ptr::null_mut;

    use windows_sys::Win32::Foundation::{FreeLibrary, HMODULE};
    use windows_sys::Win32::System::LibraryLoader::{GetProcAddress, LOAD_LIBRARY_SEARCH_SYSTEM32, LoadLibraryExW};
    use windows_sys::core::{GUID, HRESULT};

    use super::{FilmSpec, RATE, bitrate};

    type Ptr = *mut c_void;

    const fn id(v: u128) -> GUID {
        GUID::from_u128(v)
    }

    const MAJOR_TYPE: GUID = id(0x48eba18e_f8c9_4687_bf11_0a74c9f96a8f);
    const SUBTYPE: GUID = id(0xf7e34c9a_42e8_4714_b74b_cb29d72c35e5);
    const BITRATE: GUID = id(0x20332624_fb0d_4d9e_bd0d_cbf6786c102e);
    const INTERLACE: GUID = id(0xe2724bb8_e676_4806_b4b2_a8d6efb44ccd);
    const FRAME_SIZE: GUID = id(0x1652c33d_d6b2_4012_b834_72030849a37d);
    const FRAME_RATE: GUID = id(0xc459a2e8_3d2c_4e44_b132_fee5156c7bb0);
    const PIXEL_ASPECT: GUID = id(0xc6376a1e_8d0a_4027_be45_6d9a0ad39bb6);
    const STRIDE: GUID = id(0x644b4e48_1e02_4516_b0eb_c01ca9d49ac6);
    const PROFILE: GUID = id(0xad76a80b_2d5c_4e0b_b375_64e520137036);
    const APERTURE: GUID = id(0xd7388766_18fe_48c6_a177_ee894867c8c4);
    const MATRIX: GUID = id(0x3e23d450_2c75_4d25_a00e_b91670d12327);
    const PRIMARIES: GUID = id(0xdbfbe4d7_0740_4ee0_8192_850ab0e21935);
    const TRANSFER: GUID = id(0x5fb0fce9_be5c_4935_a811_ec838f8eed93);
    const RANGE: GUID = id(0xc21b8ee5_b956_4071_8daf_325edf5cab11);
    const CHANNELS: GUID = id(0x37e48bf5_645e_4c5b_89de_ada9e29b696a);
    const SAMPLE_RATE: GUID = id(0x5faeeae7_0290_4c31_9e8a_c534f68d9dba);
    const SAMPLE_BITS: GUID = id(0xf2deb57f_40fa_4764_aa33_ed4f2d1ff669);
    const BLOCK_ALIGN: GUID = id(0x322de230_9eeb_43bd_ab7a_ff412251541d);
    const BYTES_PER_SEC: GUID = id(0x1aab75c8_cfef_451c_ab95_ac034b8e1731);
    const CONTAINER: GUID = id(0x150ff23f_4abc_478b_ac4f_e1916fba1cca);
    const MPEG4: GUID = id(0xdc6cd05d_b9d0_40ef_bd35_fa622c1ab28a);
    const RATE_CONTROL: GUID = id(0x1c0608e9_370c_4710_8a58_cb6181c42423);
    const QUALITY: GUID = id(0xfcbf57a3_7ea5_4b0c_9644_69b40c39c391);
    const B_PICTURES: GUID = id(0x8d390aac_dc5c_4200_b57f_814d04babab2);
    const DURATION: GUID = id(0x6c990d33_bb8e_477a_8598_0d5d96fcd88a);
    const VIDEO: GUID = id(0x73646976_0000_0010_8000_00aa00389b71);
    const AUDIO: GUID = id(0x73647561_0000_0010_8000_00aa00389b71);
    const H264: GUID = id(0x34363248_0000_0010_8000_00aa00389b71);
    const NV12: GUID = id(0x3231564e_0000_0010_8000_00aa00389b71);
    const AAC: GUID = id(0x00001610_0000_0010_8000_00aa00389b71);
    const PCM: GUID = id(0x00000001_0000_0010_8000_00aa00389b71);
    const FLOAT: GUID = id(0x00000003_0000_0010_8000_00aa00389b71);
    const NOTHING: GUID = id(0);

    const FIRST_VIDEO: u32 = -4i32 as u32;
    const FIRST_AUDIO: u32 = -3i32 as u32;
    const ALL_STREAMS: u32 = -2i32 as u32;
    const THE_SOURCE: u32 = -1i32 as u32;
    const END_OF_STREAM: u32 = 2;
    const TYPE_CHANGED: u32 = 32;

    /// Time in Media Foundation: 100 nanoseconds.
    const SEC: i64 = 10_000_000;

    // Places in the tables of methods, IUnknown's three first.
    mod at {
        pub const GET_U32: usize = 7;
        pub const GET_U64: usize = 8;
        pub const GET_GUID: usize = 10;
        pub const GET_BLOB: usize = 15;
        pub const SET_U32: usize = 21;
        pub const SET_U64: usize = 22;
        pub const SET_GUID: usize = 24;

        pub const SAMPLE_TIME: usize = 36;
        pub const SAMPLE_LASTS: usize = 38;
        pub const SAMPLE_JOIN: usize = 41;
        pub const SAMPLE_ADD: usize = 42;

        pub const LOCK: usize = 3;
        pub const UNLOCK: usize = 4;
        pub const SET_LEN: usize = 6;

        pub const ADD_STREAM: usize = 3;
        pub const SET_INPUT: usize = 4;
        pub const BEGIN: usize = 5;
        pub const WRITE: usize = 6;
        pub const FINALIZE: usize = 11;

        pub const SELECT: usize = 4;
        pub const NATIVE_TYPE: usize = 5;
        pub const CURRENT_TYPE: usize = 6;
        pub const SET_TYPE: usize = 7;
        pub const SEEK: usize = 8;
        pub const READ: usize = 9;
        pub const PRESENTATION: usize = 12;
    }

    /// A COM object, released when dropped.
    struct Com(Ptr);

    impl Drop for Com {
        fn drop(&mut self) {
            if !self.0.is_null() {
                // SAFETY: Release is the third method of every COM object, and this is the
                // one reference held here.
                unsafe { method::<unsafe extern "system" fn(Ptr) -> u32>(self.0, 2)(self.0) };
            }
        }
    }

    /// Method `i` of a COM object. `F` has to be its signature.
    unsafe fn method<F: Copy>(p: Ptr, i: usize) -> F {
        // SAFETY: a COM object starts with a pointer to its table of functions; the caller
        // names a place in the table and the type of the function there.
        unsafe {
            let table = *(p as *const *const *const c_void);
            std::mem::transmute_copy::<*const c_void, F>(&*table.add(i))
        }
    }

    /// What went wrong, in words where the cause is likely.
    fn explain(what: &str, hr: HRESULT) -> String {
        match hr as u32 {
            // No encoder, or a media type nothing on this machine can turn into the other.
            0xC00D5212 | 0x80040154 => format!("{what}: this Windows has no codec for it. Windows N editions need the free Media Feature Pack (Settings, Apps, Optional features)"),
            0xC00D36C4 | 0xC00D36C3 => format!("{what}: Windows cannot read this kind of file"),
            0x80070070 => format!("{what}: the disk is full"),
            0x80070005 => format!("{what}: no permission"),
            0x80070020 => format!("{what}: another program has the file open"),
            0x80070002 | 0x80070003 => format!("{what}: the file is not there"),
            v => format!("{what} (error {v:08X})"),
        }
    }

    fn ok(what: &str, hr: HRESULT) -> Result<(), String> {
        if hr >= 0 { Ok(()) } else { Err(explain(what, hr)) }
    }

    impl Com {
        fn set_u32(&self, k: &GUID, v: u32) {
            // SAFETY: IMFAttributes::SetUINT32. Fails only without memory; the use of the
            // object then reports it.
            unsafe { method::<unsafe extern "system" fn(Ptr, *const GUID, u32) -> HRESULT>(self.0, at::SET_U32)(self.0, k, v) };
        }

        fn set_u64(&self, k: &GUID, v: u64) {
            // SAFETY: IMFAttributes::SetUINT64.
            unsafe { method::<unsafe extern "system" fn(Ptr, *const GUID, u64) -> HRESULT>(self.0, at::SET_U64)(self.0, k, v) };
        }

        fn set_guid(&self, k: &GUID, v: &GUID) {
            // SAFETY: IMFAttributes::SetGUID.
            unsafe { method::<unsafe extern "system" fn(Ptr, *const GUID, *const GUID) -> HRESULT>(self.0, at::SET_GUID)(self.0, k, v) };
        }

        fn get_u32(&self, k: &GUID) -> Option<u32> {
            let mut v = 0;
            // SAFETY: IMFAttributes::GetUINT32 writes one u32.
            let hr = unsafe { method::<unsafe extern "system" fn(Ptr, *const GUID, *mut u32) -> HRESULT>(self.0, at::GET_U32)(self.0, k, &mut v) };
            (hr >= 0).then_some(v)
        }

        fn get_u64(&self, k: &GUID) -> Option<u64> {
            let mut v = 0;
            // SAFETY: IMFAttributes::GetUINT64 writes one u64.
            let hr = unsafe { method::<unsafe extern "system" fn(Ptr, *const GUID, *mut u64) -> HRESULT>(self.0, at::GET_U64)(self.0, k, &mut v) };
            (hr >= 0).then_some(v)
        }

        /// Whether attribute `k` is `v`.
        fn is(&self, k: &GUID, v: &GUID) -> bool {
            let mut g = NOTHING;
            // SAFETY: IMFAttributes::GetGUID writes one GUID.
            let hr = unsafe { method::<unsafe extern "system" fn(Ptr, *const GUID, *mut GUID) -> HRESULT>(self.0, at::GET_GUID)(self.0, k, &mut g) };
            hr >= 0 && (g.data1, g.data2, g.data3, g.data4) == (v.data1, v.data2, v.data3, v.data4)
        }

        fn get_blob<const N: usize>(&self, k: &GUID) -> Option<[u8; N]> {
            let (mut b, mut n) = ([0u8; N], 0u32);
            // SAFETY: IMFAttributes::GetBlob writes at most N bytes.
            let hr = unsafe { method::<unsafe extern "system" fn(Ptr, *const GUID, *mut u8, u32, *mut u32) -> HRESULT>(self.0, at::GET_BLOB)(self.0, k, b.as_mut_ptr(), N as u32, &mut n) };
            (hr >= 0 && n as usize == N).then_some(b)
        }

        /// Runs `f` on a media buffer's memory.
        fn with_bytes<R>(&self, f: impl FnOnce(&mut [u8], usize) -> R) -> Result<R, String> {
            let (mut p, mut max, mut len) = (null_mut::<u8>(), 0u32, 0u32);
            // SAFETY: IMFMediaBuffer::Lock gives `max` bytes that stay valid until Unlock.
            unsafe {
                ok("a picture buffer is not available", method::<unsafe extern "system" fn(Ptr, *mut *mut u8, *mut u32, *mut u32) -> HRESULT>(self.0, at::LOCK)(self.0, &mut p, &mut max, &mut len))?;
                let r = if p.is_null() { None } else { Some(f(std::slice::from_raw_parts_mut(p, max as usize), len as usize)) };
                method::<unsafe extern "system" fn(Ptr) -> HRESULT>(self.0, at::UNLOCK)(self.0);
                r.ok_or_else(|| "a picture buffer is empty".into())
            }
        }
    }

    type Make = unsafe extern "system" fn(*mut Ptr) -> HRESULT;
    type MakeSized = unsafe extern "system" fn(*mut Ptr, u32) -> HRESULT;
    type MakeBuffer = unsafe extern "system" fn(u32, *mut Ptr) -> HRESULT;
    type OpenSink = unsafe extern "system" fn(*const u16, Ptr, Ptr, *mut Ptr) -> HRESULT;
    type OpenSource = unsafe extern "system" fn(*const u16, Ptr, *mut Ptr) -> HRESULT;

    struct Lib(HMODULE);

    impl Drop for Lib {
        fn drop(&mut self) {
            // SAFETY: loaded by `lib` and nothing of it is used any more.
            unsafe { FreeLibrary(self.0) };
        }
    }

    fn lib(name: &str) -> Result<Lib, String> {
        let wide: Vec<u16> = name.encode_utf16().chain([0]).collect();
        // SAFETY: a name with an end, looked for in System32 only.
        let l = unsafe { LoadLibraryExW(wide.as_ptr(), null_mut(), LOAD_LIBRARY_SEARCH_SYSTEM32) };
        if l.is_null() {
            return Err("This Windows comes without Media Foundation, which fude needs for films and sound. Windows N editions get it with the free Media Feature Pack (Settings, Apps, Optional features)".into());
        }
        Ok(Lib(l))
    }

    /// Media Foundation, started. Whatever was made with it has to go first.
    struct Mf {
        shutdown: unsafe extern "system" fn() -> HRESULT,
        media_type: Make,
        sample: Make,
        attributes: MakeSized,
        buffer: MakeBuffer,
        sink: OpenSink,
        source: OpenSource,
        com: bool,
        // Let go last.
        _libs: [Lib; 2],
    }

    impl Drop for Mf {
        fn drop(&mut self) {
            // SAFETY: undoes what `Mf::new` did, on the same thread.
            unsafe {
                (self.shutdown)();
                if self.com {
                    windows_sys::Win32::System::Com::CoUninitialize();
                }
            }
        }
    }

    impl Mf {
        fn new() -> Result<Self, String> {
            use windows_sys::Win32::System::Com::{COINIT_MULTITHREADED, CoInitializeEx, CoUninitialize};
            let plat = lib("mfplat.dll")?;
            let rw = lib("mfreadwrite.dll")?;
            macro_rules! sym {
                ($l:expr, $n:literal) => {{
                    // SAFETY: the function has the type of the field it goes into.
                    let f = unsafe { GetProcAddress($l.0, concat!($n, "\0").as_ptr()) }.ok_or(concat!("Media Foundation has no ", $n))?;
                    unsafe { std::mem::transmute(f) }
                }};
            }
            let start: unsafe extern "system" fn(u32, u32) -> HRESULT = sym!(plat, "MFStartup");
            let shutdown = sym!(plat, "MFShutdown");
            let (media_type, sample, attributes, buffer) = (sym!(plat, "MFCreateMediaType"), sym!(plat, "MFCreateSample"), sym!(plat, "MFCreateAttributes"), sym!(plat, "MFCreateMemoryBuffer"));
            let (sink, source) = (sym!(rw, "MFCreateSinkWriterFromURL"), sym!(rw, "MFCreateSourceReaderFromURL"));
            // SAFETY: started here and ended in Drop on the same thread. A thread that
            // already uses COM in another way keeps it; Media Foundation works there too.
            unsafe {
                let com = CoInitializeEx(std::ptr::null(), COINIT_MULTITHREADED as u32) >= 0;
                // Version 2.70, without the network parts.
                let hr = start(0x0002_0070, 1);
                if hr < 0 {
                    if com {
                        CoUninitialize();
                    }
                    return Err(explain("Media Foundation does not start", hr));
                }
                Ok(Self { shutdown, media_type, sample, attributes, buffer, sink, source, com, _libs: [plat, rw] })
            }
        }

        fn make(&self, f: Make) -> Result<Com, String> {
            let mut p = null_mut();
            // SAFETY: writes one object.
            ok("Media Foundation has no memory", unsafe { f(&mut p) })?;
            Ok(Com(p))
        }

        fn attributes(&self) -> Result<Com, String> {
            let mut p = null_mut();
            // SAFETY: writes one object.
            ok("Media Foundation has no memory", unsafe { (self.attributes)(&mut p, 4) })?;
            Ok(Com(p))
        }

        fn media_type(&self, major: &GUID, sub: &GUID) -> Result<Com, String> {
            let t = self.make(self.media_type)?;
            t.set_guid(&MAJOR_TYPE, major);
            t.set_guid(&SUBTYPE, sub);
            Ok(t)
        }

        /// A sample of `len` bytes filled by `f`.
        fn sample(&self, len: usize, time: i64, lasts: i64, f: impl FnOnce(&mut [u8])) -> Result<Com, String> {
            let mut p = null_mut();
            // SAFETY: writes one buffer of `len` bytes.
            ok("Media Foundation has no memory", unsafe { (self.buffer)(len as u32, &mut p) })?;
            let buf = Com(p);
            buf.with_bytes(|b, _| f(&mut b[..len]))?;
            let s = self.make(self.sample)?;
            // SAFETY: SetCurrentLength of the buffer, then AddBuffer, SetSampleTime and
            // SetSampleDuration of the sample, which keeps its own reference.
            unsafe {
                ok("a picture is too big", method::<unsafe extern "system" fn(Ptr, u32) -> HRESULT>(buf.0, at::SET_LEN)(buf.0, len as u32))?;
                ok("a picture is not taken", method::<unsafe extern "system" fn(Ptr, Ptr) -> HRESULT>(s.0, at::SAMPLE_ADD)(s.0, buf.0))?;
                method::<unsafe extern "system" fn(Ptr, i64) -> HRESULT>(s.0, at::SAMPLE_TIME)(s.0, time);
                method::<unsafe extern "system" fn(Ptr, i64) -> HRESULT>(s.0, at::SAMPLE_LASTS)(s.0, lasts);
            }
            Ok(s)
        }

        fn reader(&self, path: &Path) -> Result<Com, String> {
            let wide = wide(path);
            let mut p = null_mut();
            // SAFETY: a path with an end; writes one object.
            ok("The file does not open", unsafe { (self.source)(wide.as_ptr(), null_mut(), &mut p) })?;
            Ok(Com(p))
        }
    }

    fn wide(p: &Path) -> Vec<u16> {
        p.as_os_str().encode_wide().chain([0]).collect()
    }

    fn pair(a: u32, b: u32) -> u64 {
        (a as u64) << 32 | b as u64
    }

    /// Writes a film as MP4: H.264 pictures, AAC sound. One picture is held at a time.
    pub struct FilmWriter {
        // Dropped in this order.
        sink: Com,
        mf: Mf,
        spec: FilmSpec,
        video: u32,
        audio: u32,
        pictures: u64,
        samples: u64,
    }

    impl FilmWriter {
        pub fn new(path: &Path, spec: &FilmSpec) -> Result<Self, String> {
            let mf = Mf::new()?;
            let a = mf.attributes()?;
            // The temporary file does not end in .mp4.
            a.set_guid(&CONTAINER, &MPEG4);
            let mut p = null_mut();
            // SAFETY: a path with an end; writes one object.
            ok("The film cannot be written", unsafe { (mf.sink)(wide(path).as_ptr(), null_mut(), a.0, &mut p) })?;
            let mut w = Self { sink: Com(p), mf, spec: *spec, video: 0, audio: 0, pictures: 0, samples: 0 };
            w.video = w.add_video()?;
            if spec.sound {
                w.audio = w.add_audio()?;
            }
            // SAFETY: IMFSinkWriter::BeginWriting.
            ok("The film cannot be started", unsafe { method::<unsafe extern "system" fn(Ptr) -> HRESULT>(w.sink.0, at::BEGIN)(w.sink.0) })?;
            Ok(w)
        }

        fn stream(&self, what: &str, t: &Com) -> Result<u32, String> {
            let mut n = 0;
            // SAFETY: IMFSinkWriter::AddStream writes the stream's number.
            ok(what, unsafe { method::<unsafe extern "system" fn(Ptr, Ptr, *mut u32) -> HRESULT>(self.sink.0, at::ADD_STREAM)(self.sink.0, t.0, &mut n) })?;
            Ok(n)
        }

        fn input(&self, n: u32, t: &Com, how: Ptr) -> HRESULT {
            // SAFETY: IMFSinkWriter::SetInputMediaType; `how` is null or attributes.
            unsafe { method::<unsafe extern "system" fn(Ptr, u32, Ptr, Ptr) -> HRESULT>(self.sink.0, at::SET_INPUT)(self.sink.0, n, t.0, how) }
        }

        fn add_video(&self) -> Result<u32, String> {
            let s = &self.spec;
            let size = |t: &Com| {
                t.set_u64(&FRAME_SIZE, pair(s.w, s.h));
                t.set_u64(&FRAME_RATE, pair(s.fps, 1));
                t.set_u64(&PIXEL_ASPECT, pair(1, 1));
                t.set_u32(&INTERLACE, 2);
                // What the numbers mean: BT.709 at video levels, as every player assumes.
                for (k, v) in [(&MATRIX, 1), (&PRIMARIES, 2), (&TRANSFER, 5), (&RANGE, 2)] {
                    t.set_u32(k, v);
                }
            };
            let out = self.mf.media_type(&VIDEO, &H264)?;
            size(&out);
            out.set_u32(&BITRATE, bitrate(s));
            out.set_u32(&PROFILE, 100);
            let n = self.stream("H.264 films", &out)?;
            let input = self.mf.media_type(&VIDEO, &NV12)?;
            size(&input);
            input.set_u32(&STRIDE, s.w);
            // By quality: a still scene then takes next to nothing. Encoders that only know
            // bit rates get the one above.
            let how = self.mf.attributes()?;
            how.set_u32(&RATE_CONTROL, 3);
            how.set_u32(&QUALITY, s.quality.clamp(1, 100));
            // Pictures that wait for later ones would start the film one frame late, and the
            // sound would run ahead of it.
            let plain = self.mf.attributes()?;
            for t in [&how, &plain] {
                t.set_u32(&B_PICTURES, 0);
            }
            if self.input(n, &input, how.0) < 0 && self.input(n, &input, plain.0) < 0 {
                ok("H.264 films", self.input(n, &input, null_mut()))?;
            }
            Ok(n)
        }

        fn add_audio(&self) -> Result<u32, String> {
            let size = |t: &Com| {
                t.set_u32(&CHANNELS, 2);
                t.set_u32(&SAMPLE_RATE, RATE);
                t.set_u32(&SAMPLE_BITS, 16);
            };
            let out = self.mf.media_type(&AUDIO, &AAC)?;
            size(&out);
            // 192 kbit/s.
            out.set_u32(&BYTES_PER_SEC, 24_000);
            let n = self.stream("AAC sound", &out)?;
            let input = self.mf.media_type(&AUDIO, &PCM)?;
            size(&input);
            input.set_u32(&BLOCK_ALIGN, 4);
            input.set_u32(&BYTES_PER_SEC, RATE * 4);
            ok("AAC sound", self.input(n, &input, null_mut()))?;
            Ok(n)
        }

        fn write(&self, n: u32, s: Com) -> Result<(), String> {
            // SAFETY: IMFSinkWriter::WriteSample takes a reference of its own. It waits when
            // the encoder is behind, so pictures never pile up.
            ok("The film cannot be written", unsafe { method::<unsafe extern "system" fn(Ptr, u32, Ptr) -> HRESULT>(self.sink.0, at::WRITE)(self.sink.0, n, s.0) })
        }

        /// The next picture: `f` fills in brightness, then blue and red differences at half
        /// size (NV12).
        pub fn picture(&mut self, f: impl FnOnce(&mut [u8])) -> Result<(), String> {
            let at = |n: u64| (n as i64 * SEC) / self.spec.fps as i64;
            let (t0, t1) = (at(self.pictures), at(self.pictures + 1));
            let s = self.mf.sample((self.spec.w * self.spec.h * 3 / 2) as usize, t0, t1 - t0, f)?;
            self.pictures += 1;
            self.write(self.video, s)
        }

        /// More sound: left and right in turn.
        pub fn sound(&mut self, px: &[i16]) -> Result<(), String> {
            if px.is_empty() {
                return Ok(());
            }
            let at = |n: u64| (n as i64 * SEC) / RATE as i64;
            let n = px.len() as u64 / 2;
            let (t0, t1) = (at(self.samples), at(self.samples + n));
            let s = self.mf.sample(px.len() * 2, t0, t1 - t0, |b| b.copy_from_slice(bytemuck::cast_slice(px)))?;
            self.samples += n;
            self.write(self.audio, s)
        }

        pub fn finish(self) -> Result<(), String> {
            // SAFETY: IMFSinkWriter::Finalize.
            ok("The film cannot be finished", unsafe { method::<unsafe extern "system" fn(Ptr) -> HRESULT>(self.sink.0, at::FINALIZE)(self.sink.0) })
        }
    }

    /// The next sample of a stream, its time, and whether the stream's format changed.
    fn next(reader: &Com, stream: u32) -> Result<Option<(i64, Com, bool)>, String> {
        loop {
            let (mut n, mut flags, mut time, mut p) = (0u32, 0u32, 0i64, null_mut());
            // SAFETY: IMFSourceReader::ReadSample writes these four; the sample may be null.
            ok("The file cannot be read", unsafe {
                method::<unsafe extern "system" fn(Ptr, u32, u32, *mut u32, *mut u32, *mut i64, *mut Ptr) -> HRESULT>(reader.0, at::READ)(reader.0, stream, 0, &mut n, &mut flags, &mut time, &mut p)
            })?;
            let s = Com(p);
            if !s.0.is_null() {
                return Ok(Some((time, s, flags & TYPE_CHANGED != 0)));
            }
            if flags & END_OF_STREAM != 0 {
                return Ok(None);
            }
        }
    }

    /// A sample's bytes in one piece.
    fn joined(s: &Com) -> Result<Com, String> {
        let mut p = null_mut();
        // SAFETY: IMFSample::ConvertToContiguousBuffer writes one buffer.
        ok("The file cannot be read", unsafe { method::<unsafe extern "system" fn(Ptr, *mut Ptr) -> HRESULT>(s.0, at::SAMPLE_JOIN)(s.0, &mut p) })?;
        Ok(Com(p))
    }

    /// Picks the one stream that is read, in the format `t` when given. Returns the format
    /// its samples have.
    fn choose(reader: &Com, stream: u32, t: Option<&Com>) -> Result<Com, String> {
        let mut p = null_mut();
        // SAFETY: SetStreamSelection for all and for one, SetCurrentMediaType and
        // GetCurrentMediaType of IMFSourceReader.
        unsafe {
            let select = method::<unsafe extern "system" fn(Ptr, u32, i32) -> HRESULT>(reader.0, at::SELECT);
            select(reader.0, ALL_STREAMS, 0);
            ok("The file has nothing fude can use", select(reader.0, stream, 1))?;
            if let Some(t) = t {
                ok("The file", method::<unsafe extern "system" fn(Ptr, u32, *mut u32, Ptr) -> HRESULT>(reader.0, at::SET_TYPE)(reader.0, stream, null_mut(), t.0))?;
            }
            ok("The file cannot be read", method::<unsafe extern "system" fn(Ptr, u32, *mut Ptr) -> HRESULT>(reader.0, at::CURRENT_TYPE)(reader.0, stream, &mut p))?;
        }
        Ok(Com(p))
    }

    /// Reads a film's pictures one after the other.
    pub struct FilmReader {
        reader: Com,
        _mf: Mf,
        pub size: [u32; 2],
        pub fps: f64,
        /// Size of the decoder's pictures, which can be a little larger.
        full: [u32; 2],
        stride: u32,
        /// Whether the numbers use the whole range of a byte, and the older colour matrix.
        full_range: bool,
        old_matrix: bool,
    }

    impl FilmReader {
        pub fn open(path: &Path) -> Result<Self, String> {
            let mf = Mf::new()?;
            let reader = mf.reader(path)?;
            let want = mf.media_type(&VIDEO, &NV12)?;
            let t = choose(&reader, FIRST_VIDEO, Some(&want))?;
            let mut r = Self { reader, _mf: mf, size: [0; 2], fps: 0.0, full: [0; 2], stride: 0, full_range: false, old_matrix: false };
            r.take_type(&t)?;
            Ok(r)
        }

        fn take_type(&mut self, t: &Com) -> Result<(), String> {
            let n = t.get_u64(&FRAME_SIZE).unwrap_or(0);
            self.full = [(n >> 32) as u32, n as u32];
            if self.full.iter().any(|&v| v == 0 || v > 16384) {
                return Err("The film has no size".into());
            }
            self.stride = t.get_u32(&STRIDE).filter(|&v| v >= self.full[0] && v < 65536).unwrap_or(self.full[0]);
            // The part to show: 1080 lines are coded as 1088.
            let part = t.get_blob::<16>(&APERTURE).map(|b| [8, 12].map(|k| u32::from_le_bytes([b[k], b[k + 1], b[k + 2], b[k + 3]])));
            self.size = part.filter(|p| (0..2).all(|k| p[k] > 0 && p[k] <= self.full[k])).unwrap_or(self.full);
            let r = t.get_u64(&FRAME_RATE).unwrap_or(0);
            self.fps = if r as u32 > 0 { (r >> 32) as f64 / (r as u32) as f64 } else { 0.0 };
            self.full_range = t.get_u32(&RANGE) == Some(1);
            self.old_matrix = matches!(t.get_u32(&MATRIX), Some(2)) || (t.get_u32(&MATRIX).is_none() && self.full[1] < 720);
            Ok(())
        }

        /// Time in seconds and opaque RGBA pixels of the next picture; None at the end.
        pub fn next(&mut self) -> Result<Option<(f64, Vec<u8>)>, String> {
            let Some((time, s, changed)) = next(&self.reader, FIRST_VIDEO)? else { return Ok(None) };
            if changed {
                let t = choose(&self.reader, FIRST_VIDEO, None)?;
                self.take_type(&t)?;
            }
            let b = joined(&s)?;
            let (w, h) = (self.size[0], self.size[1]);
            let px = b.with_bytes(|b, len| {
                let (stride, lines) = (self.stride as usize, self.full[1] as usize);
                let b = &b[..len.min(b.len())];
                (b.len() >= stride * lines * 3 / 2).then(|| crate::film::rgba_of(b, stride, lines, w, h, self.full_range, self.old_matrix))
            })?;
            Ok(Some((time as f64 / SEC as f64, px.ok_or("A picture of the film is cut short")?)))
        }
    }

    /// A number with its type, as `SetCurrentPosition` and `GetPresentationAttribute` use it.
    #[repr(C)]
    struct Variant {
        kind: u16,
        pad: [u16; 3],
        v: i64,
        more: i64,
    }

    /// Reads a sound file as 16 bit stereo at `RATE`, a piece at a time.
    pub struct SoundReader {
        reader: Com,
        _mf: Mf,
        pub secs: f64,
        rate: u32,
        channels: usize,
        bytes: usize,
        float: bool,
        /// Where between two of the file's samples the next one is, and the one before.
        phase: f64,
        last: [f32; 2],
        /// Seconds of the file to leave out after a jump.
        skip: Option<f64>,
    }

    impl SoundReader {
        pub fn open(path: &Path) -> Result<Self, String> {
            let mf = Mf::new()?;
            let reader = mf.reader(path)?;
            let mut p = null_mut();
            // SAFETY: IMFSourceReader::GetNativeMediaType writes one object.
            ok("The file has no sound", unsafe { method::<unsafe extern "system" fn(Ptr, u32, u32, *mut Ptr) -> HRESULT>(reader.0, at::NATIVE_TYPE)(reader.0, FIRST_AUDIO, 0, &mut p) })?;
            let native = Com(p);
            // Plain samples of any width are taken as they are, everything else is decoded.
            let plain = native.is(&SUBTYPE, &PCM) || native.is(&SUBTYPE, &FLOAT);
            let want = mf.media_type(&AUDIO, &PCM)?;
            want.set_u32(&SAMPLE_BITS, 16);
            let t = choose(&reader, FIRST_AUDIO, (!plain).then_some(&want))?;
            let get = |k: &GUID| t.get_u32(k).unwrap_or(0);
            let (rate, channels, bits) = (get(&SAMPLE_RATE), get(&CHANNELS) as usize, get(&SAMPLE_BITS));
            let float = t.is(&SUBTYPE, &FLOAT);
            if !(1000..=768_000).contains(&rate) || channels == 0 || channels > 32 || !matches!((float, bits), (false, 8 | 16 | 24 | 32) | (true, 32)) {
                return Err("This kind of sound file is not supported".into());
            }
            let mut v = Variant { kind: 0, pad: [0; 3], v: 0, more: 0 };
            // SAFETY: IMFSourceReader::GetPresentationAttribute writes a PROPVARIANT, which
            // for the duration is a plain number and needs no clearing.
            let hr = unsafe { method::<unsafe extern "system" fn(Ptr, u32, *const GUID, *mut Variant) -> HRESULT>(reader.0, at::PRESENTATION)(reader.0, THE_SOURCE, &DURATION, &mut v) };
            let secs = if hr >= 0 && v.kind == 21 { v.v.max(0) as f64 / SEC as f64 } else { 0.0 };
            Ok(Self { reader, _mf: mf, secs, rate, channels, bytes: bits as usize / 8, float, phase: 0.0, last: [0.0; 2], skip: None })
        }

        /// Goes to a time in seconds.
        pub fn seek(&mut self, to: f64) -> Result<(), String> {
            let v = Variant { kind: 20, pad: [0; 3], v: (to.max(0.0) * SEC as f64) as i64, more: 0 };
            // SAFETY: IMFSourceReader::SetCurrentPosition with a time (GUID_NULL).
            ok("The sound cannot be read there", unsafe { method::<unsafe extern "system" fn(Ptr, *const GUID, *const Variant) -> HRESULT>(self.reader.0, at::SEEK)(self.reader.0, &NOTHING, &v) })?;
            (self.phase, self.last, self.skip) = (0.0, [0.0; 2], Some(to.max(0.0)));
            Ok(())
        }

        /// Appends the next piece to `out`, left and right in turn. False at the end.
        pub fn read(&mut self, out: &mut Vec<i16>) -> Result<bool, String> {
            let Some((time, s, _)) = next(&self.reader, FIRST_AUDIO)? else { return Ok(false) };
            let b = joined(&s)?;
            let (n, bytes, float) = (self.channels, self.bytes, self.float);
            let one = |b: &[u8]| match (bytes, float) {
                (4, true) => f32::from_le_bytes([b[0], b[1], b[2], b[3]]),
                (1, _) => (b[0] as f32 - 128.0) / 128.0,
                (2, _) => i16::from_le_bytes([b[0], b[1]]) as f32 / 32768.0,
                (3, _) => (i32::from_le_bytes([0, b[0], b[1], b[2]]) >> 8) as f32 / 8_388_608.0,
                _ => i32::from_le_bytes([b[0], b[1], b[2], b[3]]) as f32 / 2_147_483_648.0,
            };
            // A jump lands on the start of a coded block, up to a tenth of a second early.
            let mut leave = self.skip.map_or(0, |to| ((to - time as f64 / SEC as f64) * self.rate as f64).round().max(0.0) as usize);
            let step = self.rate as f64 / RATE as f64;
            b.with_bytes(|b, len| {
                for f in b[..len.min(b.len())].chunks_exact(n * bytes) {
                    if leave > 0 {
                        leave -= 1;
                        continue;
                    }
                    let c = |k: usize| one(&f[k * bytes..]);
                    let now = match n {
                        1 => [c(0); 2],
                        2 => [c(0), c(1)],
                        // Front left, front right and half of the middle.
                        _ => [c(0) + c(2) * 0.5, c(1) + c(2) * 0.5],
                    };
                    while self.phase < 1.0 {
                        let t = self.phase as f32;
                        for k in 0..2 {
                            let v = if step == 1.0 { now[k] } else { self.last[k] + (now[k] - self.last[k]) * t };
                            out.push((v * 32768.0).clamp(-32768.0, 32767.0) as i16);
                        }
                        self.phase += step;
                    }
                    self.phase -= 1.0;
                    self.last = now;
                }
            })?;
            if leave == 0 {
                self.skip = None;
            }
            Ok(true)
        }
    }
}

pub use imp::{FilmReader, FilmWriter, SoundReader};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn better_and_bigger_films_get_more_room() {
        let s = |w, h, fps, quality| FilmSpec { w, h, fps, quality, sound: false };
        let r = [s(1920, 1080, 24, 40), s(1920, 1080, 24, 70), s(1920, 1080, 60, 70), s(3840, 2160, 60, 70)].map(|s| bitrate(&s));
        assert!(r.windows(2).all(|w| w[0] < w[1]), "{r:?}");
        assert!((3_000_000..12_000_000).contains(&r[1]), "{r:?}");
        assert_eq!(bitrate(&s(64, 64, 12, 1)), 400_000);
    }
}
