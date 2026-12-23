//! Shows the canvas in the monitor's own colours. The conversion from the document's
//! profile to the monitor's sits in a small 3D table the view shader reads once per pixel.
//! When both mean the same (sRGB on an sRGB monitor) there is no table, no extra pipeline
//! and the shader is the plain one.
//!
//! The soft proof is a second table of the same kind for the canvas alone: document to
//! printer to monitor, with the gamut warning in the fourth channel.
//!
//! The monitor's profile is looked up on the first frame of a document and again only when
//! Windows says something changed: the window moved to another monitor, came back to the
//! front (after a visit to the settings), or the displays were rearranged.

use std::cell::RefCell;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{channel, Receiver, TryRecvError};
use std::sync::Arc;

use winit::event::WindowEvent;
use winit::window::Window;

use crate::gpu::{self, Gpu};
use crate::icc::{self, DocProfile, Gamut, Intent, Profile, Space, Transform};

/// Nodes along each side of the table.
pub const SIDE: usize = 33;

/// Set by the window procedure when displays change.
static CHANGED: AtomicBool = AtomicBool::new(false);

thread_local! {
    /// For colours the interface draws itself (swatches, the colour wheel).
    static SCREEN: RefCell<Option<Arc<Transform>>> = const { RefCell::new(None) };
}

pub fn displays_changed() {
    CHANGED.store(true, Ordering::Relaxed);
}

/// A document colour as this monitor needs it.
pub fn on_screen(c: [f32; 3]) -> [f32; 3] {
    SCREEN.with(|s| s.borrow().as_ref().map_or(c, |t| t.rgb(c)))
}

/// The monitor's profile file and its age, to notice a change.
type File = Option<(PathBuf, Option<std::time::SystemTime>)>;

/// Asks Windows for the monitor's file. The profile comes along when it is not `old`.
fn find(monitor: isize, old: File) -> (File, Option<DocProfile>) {
    let file = profile_file(monitor).map(|p| {
        let t = std::fs::metadata(&p).and_then(|m| m.modified()).ok();
        (p, t)
    });
    if file == old {
        return (file, None);
    }
    let profile = file
        .as_ref()
        .and_then(|(p, _)| Profile::parse(std::fs::read(p).ok()?).ok())
        .filter(|p| p.space == Space::Rgb && p.is_output() && !p.srgb);
    (file, Some(profile))
}

/// How the picture will look in print.
#[derive(Clone, PartialEq)]
pub struct Proof {
    /// Kept as a path between sessions and loaded when a proof is first shown.
    pub file: Option<PathBuf>,
    pub profile: DocProfile,
    pub intent: Intent,
    pub bpc: bool,
    /// Show the paper's white and the ink's black instead of the monitor's.
    pub paper: bool,
    pub on: bool,
    /// Colours the printer cannot reach turn grey.
    pub warn: bool,
}

impl Default for Proof {
    fn default() -> Self {
        Proof { file: None, profile: None, intent: Intent::Relative, bpc: true, paper: false, on: false, warn: false }
    }
}

impl Proof {
    /// The table's nodes: what the monitor shows for each colour of the document.
    fn nodes(&self, doc: &Arc<Profile>, monitor: &Arc<Profile>) -> Result<Vec<[u16; 4]>, String> {
        let p = self.profile.as_ref().ok_or("no proof profile")?;
        let plain = Transform::new(doc, monitor, Intent::Relative, true)?;
        let there = Transform::new(doc, p, self.intent, self.bpc)?;
        let back = Transform::new(p, monitor, if self.paper { Intent::Absolute } else { Intent::Relative }, !self.paper)?;
        let gamut = if self.warn { Some(Gamut::new(doc, p)?) } else { None };
        Ok(table(|c| {
            let o = if self.on { back.color(there.color([c[0], c[1], c[2], 0.0])) } else { plain.color([c[0], c[1], c[2], 0.0]) };
            [o[0], o[1], o[2], gamut.as_ref().map_or(0.0, |g| (g.error(c) * 0.5).min(1.0))]
        }))
    }
}

struct Pipes {
    view: wgpu::RenderPipeline,
    thumb: wgpu::RenderPipeline,
    layout: wgpu::BindGroupLayout,
}

#[derive(Default)]
pub struct Display {
    /// Preference: use the monitor's profile.
    pub on: bool,
    /// Look the profile up in Windows (off in the self test, which sets `monitor` itself).
    pub auto: bool,
    due: bool,
    handle: isize,
    file: File,
    /// A later lookup, on its own short thread: Windows can take some milliseconds.
    asked: Option<Receiver<(File, Option<DocProfile>)>>,
    /// None is sRGB.
    pub monitor: DocProfile,
    /// What the table was made for.
    made: Option<(DocProfile, DocProfile)>,
    table: Option<wgpu::BindGroup>,
    pub proof: Proof,
    /// The proof the second table shows.
    proofed: Option<Proof>,
    proof_table: Option<wgpu::BindGroup>,
    pipes: Option<Pipes>,
}

/// Compares by address: cheap enough for every frame.
fn same(a: &DocProfile, b: &DocProfile) -> bool {
    match (a, b) {
        (None, None) => true,
        (Some(a), Some(b)) => Arc::ptr_eq(a, b),
        _ => false,
    }
}

impl Display {
    pub fn new(on: bool, proof: Proof) -> Self {
        Display { on, proof, auto: true, due: true, ..Default::default() }
    }

    /// True when the view has to be drawn again.
    pub fn on_event(&mut self, window: &Window, e: &WindowEvent) -> bool {
        match e {
            WindowEvent::Moved(_) => self.due |= self.auto && self.handle != 0 && monitor_of(window) != self.handle,
            WindowEvent::Focused(true) => self.due = true,
            _ => return false,
        }
        self.due
    }

    fn look_up(&mut self, window: &Arc<Window>) {
        self.due = false;
        if !self.auto {
            return;
        }
        let first = self.handle == 0;
        self.handle = monitor_of(window);
        if first {
            self.found(find(self.handle, None));
            return;
        }
        let (tx, rx) = channel();
        let (monitor, old, window) = (self.handle, self.file.clone(), window.clone());
        let thread = std::thread::Builder::new().name("monitor profile".into()).stack_size(256 << 10);
        let started = thread.spawn(move || {
            let found = find(monitor, old);
            let news = found.1.is_some();
            let _ = tx.send(found);
            if news {
                window.request_redraw();
            }
        });
        self.asked = started.is_ok().then_some(rx);
    }

    fn found(&mut self, (file, profile): (File, Option<DocProfile>)) {
        self.file = file;
        if let Some(p) = profile {
            self.monitor = p;
        }
    }

    /// Brings the table up to date before a frame. True when what is on the screen changed.
    pub fn prepare(&mut self, gpu: &Gpu, window: &Arc<Window>, doc: &DocProfile) -> bool {
        match self.asked.as_ref().map(|a| a.try_recv()) {
            Some(Ok(f)) => {
                self.asked = None;
                self.found(f);
            }
            Some(Err(TryRecvError::Disconnected)) => self.asked = None,
            _ => {}
        }
        if self.due || CHANGED.swap(false, Ordering::Relaxed) {
            self.look_up(window);
        }
        let monitor = if self.on { self.monitor.clone() } else { None };
        let current = self.made.as_ref().is_some_and(|(d, m)| same(d, doc) && same(m, &monitor));
        self.prepare_proof(gpu, doc, &monitor, current);
        if current {
            return false;
        }
        let was = self.table.take().is_some();
        let t = Transform::new(&icc::or_srgb(doc), &icc::or_srgb(&monitor), Intent::Relative, true).ok().filter(|t| !t.is_identity());
        if let Some(t) = &t {
            self.table = Some(self.upload(gpu, &table(|c| t.color([c[0], c[1], c[2], 0.0]))));
        }
        let now = t.is_some();
        SCREEN.with(|s| *s.borrow_mut() = t.map(Arc::new));
        self.made = Some((doc.clone(), monitor));
        was || now
    }

    fn prepare_proof(&mut self, gpu: &Gpu, doc: &DocProfile, monitor: &DocProfile, current: bool) {
        if !(self.proof.on || self.proof.warn) {
            (self.proofed, self.proof_table) = (None, None);
            return;
        }
        if current && self.proofed.as_ref() == Some(&self.proof) {
            return;
        }
        self.proof_table = match self.proof.nodes(&icc::or_srgb(doc), &icc::or_srgb(monitor)) {
            Ok(n) => Some(self.upload(gpu, &n)),
            Err(_) => None,
        };
        self.proofed = Some(self.proof.clone());
    }

    fn upload(&mut self, gpu: &Gpu, nodes: &[[u16; 4]]) -> wgpu::BindGroup {
        let d = &gpu.device;
        let pipes = self.pipes.get_or_insert_with(|| Pipes::new(gpu));
        let n = SIDE as u32;
        let size = wgpu::Extent3d { width: n, height: n, depth_or_array_layers: n };
        let tex = d.create_texture(&wgpu::TextureDescriptor {
            label: Some("display table"),
            size,
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D3,
            format: wgpu::TextureFormat::Rgba16Float,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        gpu.queue.write_texture(
            tex.as_image_copy(),
            bytemuck::cast_slice(nodes),
            wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(n * 8), rows_per_image: Some(n) },
            size,
        );
        d.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("display table"),
            layout: &pipes.layout,
            entries: &[wgpu::BindGroupEntry { binding: 0, resource: wgpu::BindingResource::TextureView(&tex.create_view(&Default::default())) }],
        })
    }

    /// Sets the pipeline that draws the picture to the window.
    pub fn set_view(&self, pass: &mut wgpu::RenderPass, gpu: &Gpu) {
        self.set(pass, self.proof_table.as_ref().or(self.table.as_ref()), &gpu.view_pipeline, |p| &p.view);
    }

    /// The same for the small pictures in the panels.
    pub fn set_thumb(&self, pass: &mut wgpu::RenderPass, gpu: &Gpu) {
        self.set(pass, self.table.as_ref(), &gpu.thumb_pipeline, |p| &p.thumb);
    }

    fn set(&self, pass: &mut wgpu::RenderPass, table: Option<&wgpu::BindGroup>, plain: &wgpu::RenderPipeline, pick: impl Fn(&Pipes) -> &wgpu::RenderPipeline) {
        match (table, &self.pipes) {
            (Some(t), Some(p)) => {
                pass.set_pipeline(pick(p));
                pass.set_bind_group(1, t, &[]);
            }
            _ => pass.set_pipeline(plain),
        }
    }

    /// The monitor's profile for the status bar.
    pub fn label(&self) -> &str {
        if self.on { icc::name_of(&self.monitor) } else { "not converted" }
    }

    /// Self test and demo: the same pictures on every computer, sRGB without a lookup.
    pub fn plain(&mut self) {
        (self.auto, self.on, self.monitor, self.proof) = (false, true, None, Proof::default());
    }

    /// Self test: whether a table is in use, and what Windows says about the monitor.
    pub fn state(&self) -> bool {
        self.table.is_some() || self.proof_table.is_some()
    }

    pub fn asked(&self) -> bool {
        self.asked.is_some()
    }

    pub fn probe(window: &Window) -> Option<PathBuf> {
        profile_file(monitor_of(window))
    }
}

impl Pipes {
    fn new(gpu: &Gpu) -> Self {
        let d = &gpu.device;
        let module = d.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("view with display table"),
            source: wgpu::ShaderSource::Wgsl(concat!(include_str!("shaders/view.wgsl"), include_str!("shaders/view_table.wgsl")).into()),
        });
        let layout = d.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("display table"),
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Texture {
                    sample_type: wgpu::TextureSampleType::Float { filterable: true },
                    view_dimension: wgpu::TextureViewDimension::D3,
                    multisampled: false,
                },
                count: None,
            }],
        });
        let make = |label, format| gpu::fullscreen_pipeline_at(d, label, &module, &[Some(&gpu.view_layout), Some(&layout)], format, None, "fs_table");
        Pipes { view: make("view, display table", gpu.config.format), thumb: make("thumb, display table", gpu::THUMB_FORMAT), layout }
    }
}

/// The table's nodes, red fastest, as half floats.
fn table(f: impl Fn([f32; 3]) -> [f32; 4] + Sync) -> Vec<[u16; 4]> {
    let k = (SIDE - 1) as f32;
    let mut v: Vec<[f32; 4]> = Vec::with_capacity(SIDE * SIDE * SIDE);
    for b in 0..SIDE {
        for g in 0..SIDE {
            v.extend((0..SIDE).map(|r| [r as f32 / k, g as f32 / k, b as f32 / k, 0.0]));
        }
    }
    icc::in_parallel(&mut v, 1, |part| {
        for c in part {
            *c = f([c[0], c[1], c[2]]);
        }
    });
    v.iter().map(|c| c.map(half)).collect()
}

/// 0..1 as a half float.
fn half(v: f32) -> u16 {
    let v = v.clamp(0.0, 1.0);
    if v < 1.0 / 16384.0 {
        return (v * 16_777_216.0).round() as u16;
    }
    // Drop 13 bits of the fraction, rounding; the exponent moves from bias 127 to 15.
    ((v.to_bits() + (1 << 12) - (112 << 23)) >> 13) as u16
}

// ---------- Windows ----------

#[cfg(windows)]
fn monitor_of(w: &Window) -> isize {
    use windows_sys::Win32::Graphics::Gdi::{MonitorFromWindow, MONITOR_DEFAULTTONEAREST};
    use winit::raw_window_handle::{HasWindowHandle, RawWindowHandle};
    match w.window_handle().map(|h| h.as_raw()) {
        Ok(RawWindowHandle::Win32(h)) => unsafe { MonitorFromWindow(h.hwnd.get() as _, MONITOR_DEFAULTTONEAREST) as isize },
        _ => 0,
    }
}

/// The profile Windows has for a monitor.
#[cfg(windows)]
fn profile_file(monitor: isize) -> Option<PathBuf> {
    use std::os::windows::ffi::OsStringExt;
    use windows_sys::Win32::Graphics::Gdi::{CreateDCW, DeleteDC, GetMonitorInfoW, MONITORINFOEXW};
    use windows_sys::Win32::UI::ColorSystem::GetICMProfileW;
    unsafe {
        let mut info: MONITORINFOEXW = std::mem::zeroed();
        info.monitorInfo.cbSize = std::mem::size_of::<MONITORINFOEXW>() as u32;
        if GetMonitorInfoW(monitor as _, &mut info as *mut _ as *mut _) == 0 {
            return None;
        }
        let dc = CreateDCW(info.szDevice.as_ptr(), info.szDevice.as_ptr(), std::ptr::null(), std::ptr::null());
        if dc.is_null() {
            return None;
        }
        let mut buf = [0u16; 1024];
        let mut n = buf.len() as u32;
        let ok = GetICMProfileW(dc, &mut n, buf.as_mut_ptr()) != 0;
        DeleteDC(dc);
        let len = buf.iter().position(|&c| c == 0)?;
        (ok && len > 0).then(|| PathBuf::from(std::ffi::OsString::from_wide(&buf[..len])))
    }
}

#[cfg(not(windows))]
fn monitor_of(_: &Window) -> isize {
    0
}

#[cfg(not(windows))]
fn profile_file(_: isize) -> Option<PathBuf> {
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn unhalf(h: u16) -> f32 {
        let (e, m) = ((h >> 10) as i32, (h & 1023) as f32);
        if e == 0 { m / 16_777_216.0 } else { (1.0 + m / 1024.0) * 2f32.powi(e - 15) }
    }

    #[test]
    fn half_floats() {
        for v in [0.0, 1e-7, 3e-5, 0.0001, 0.02, 0.333, 0.5, 0.9999, 1.0] {
            assert!((unhalf(half(v)) - v).abs() <= v / 2000.0 + 4e-8, "{v}");
        }
    }

    /// Reading between the nodes as the graphics card does stays close to the real thing.
    #[test]
    fn table_is_close() {
        for (a, b) in [(0, 1), (0, 2), (1, 0), (2, 1)] {
            let t = Transform::new(&icc::or_srgb(&icc::builtin(a)), &icc::or_srgb(&icc::builtin(b)), Intent::Relative, true).unwrap();
            let n = table(|c| t.color([c[0], c[1], c[2], 0.0]));
            let read = |c: [f32; 3]| {
                let p = c.map(|v| v * (SIDE - 1) as f32);
                let i = p.map(|v| (v as usize).min(SIDE - 2));
                let f = [0, 1, 2].map(|k| p[k] - i[k] as f32);
                let mut o = [0.0f32; 3];
                for c in 0..8 {
                    let q = [0, 1, 2].map(|k| i[k] + (c >> k & 1));
                    let w: f32 = [0, 1, 2].map(|k| if c >> k & 1 == 1 { f[k] } else { 1.0 - f[k] }).iter().product();
                    for k in 0..3 {
                        o[k] += w * unhalf(n[(q[2] * SIDE + q[1]) * SIDE + q[0]][k]);
                    }
                }
                o
            };
            let (mut sum, mut worst, mut count) = (0.0f32, 0.0f32, 0);
            for i in 0..4096u32 {
                let c = [i % 16, i / 16 % 16, i / 256].map(|v| (v as f32 + 0.5) / 16.0);
                let (x, y) = (read(c), t.rgb(c));
                let e = (0..3).map(|k| (x[k] - y[k]).abs()).fold(0.0, f32::max) * 255.0;
                (sum, worst, count) = (sum + e, worst.max(e), count + 1);
            }
            println!("{a} to {b}: mean {:.2}, worst {worst:.2}", sum / count as f32);
            assert!(sum / (count as f32) < 0.5, "{a} to {b}: mean {}", sum / count as f32);
        }
    }
}
