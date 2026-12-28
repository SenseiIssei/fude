#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

//! Fude: a lean, low latency painting app for pen tablets.

mod abr;
mod abr_presets;
mod adjust;
mod aids;
mod anim;
mod animin;
mod gifread;
mod sheet;
mod frameops;
mod keylist;
mod motion;
mod posed;
mod posepanel;
mod tracks;
mod blendkeys;
mod clone;
mod colour_range;
mod content_fill;
mod crop;
mod onion;
mod ora;
mod pack;
mod psd_adjust;
mod tiff;
mod webp;
mod zip;
mod descriptor;
mod dual;
mod dabview;
mod dynamics;
mod extras;
mod files;
mod fill;
mod fillpsd;
mod fillui;
mod fonts;
mod app;
mod brush;
mod brushlib;
#[cfg(test)]
#[allow(dead_code)]
mod brush_ref;
mod canvas;
mod channels;
mod cmyk;
mod pixelart;
mod quickshape;
mod touch;
mod color;
mod comic;
mod colour_files;
mod colours;
mod gradlib;
mod mixer;
mod depth;
mod planes;
mod display;
mod film;
mod frames;
mod fx;
mod fxlayer;
mod fxui;
#[cfg(test)]
mod fuzz;
mod gif;
mod gpu;
mod guard;
mod histogram;
mod icc;
mod io;
mod keys;
mod kpp;
mod lapse;
mod liquify;
mod maglasso;
mod text;
mod textpsd;
mod textui;
mod frame;
mod lat;
mod mf;
mod sound;
mod theme;
mod tint;
mod tips;
mod timeline;
mod tone;
mod patch;
mod layercmd;
mod object;
mod objectpsd;
mod patt;
mod psb;
mod pathfit;
mod pathops;
mod pathui;
mod rays;
mod patchmatch;
mod pen;
mod quickmask;
mod rich;
mod richui;
mod seam;
mod selbrush;
mod selcmd;
mod selfilm;
mod selhist;
mod selmath;
mod source;
mod splitview;
mod assist;
mod balloon;
mod tile;
mod penload;
mod seltools;
mod sensors;
mod sensorui;
mod raster;
mod recolour;
mod reference;
mod refine;
mod selftest;
mod settings;
mod stabilizer;
mod style;
mod stylegpu;
mod stylelib;
mod stylemore;
mod stylepsd;
mod styleui;
mod svg;
mod ui;
mod vector;
mod vectorui;
mod xformui;
mod wetedge;

use std::sync::Arc;
use std::time::Instant;

use winit::application::ApplicationHandler;
use winit::event::WindowEvent;
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop};
use winit::window::{Window, WindowId};

struct Args {
    open: Option<std::path::PathBuf>,
    selftest: Option<std::path::PathBuf>,
    pos: Option<(i32, i32)>,
    size: Option<(u32, u32)>,
    version: bool,
    #[cfg(feature = "demo")]
    demo: Option<std::path::PathBuf>,
}

fn parse_args() -> Args {
    let mut a = Args {
        open: None,
        selftest: None,
        pos: None,
        size: None,
        version: false,
        #[cfg(feature = "demo")]
        demo: None,
    };
    let mut it = std::env::args_os().skip(1);
    let pair = |s: Option<std::ffi::OsString>, sep: char| -> Option<(String, String)> {
        let s = s?.to_string_lossy().to_string();
        let (x, y) = s.split_once(sep)?;
        Some((x.trim().to_string(), y.trim().to_string()))
    };
    while let Some(arg) = it.next() {
        match arg.to_str() {
            Some("--version" | "-V") => a.version = true,
            Some("--selftest") => a.selftest = it.next().map(Into::into),
            // Only one part of the self test (numbers in selftest.rs); the parts can run at the same time.
            Some("--part") => selftest::set_part(it.next().and_then(|v| v.to_str()?.parse().ok()).unwrap_or(0)),
            Some("--depth") => selftest::set_depth(it.next().and_then(|v| v.to_str()?.parse().ok()).unwrap_or(8)),
            #[cfg(feature = "demo")]
            Some("--demo") => a.demo = it.next().map(Into::into),
            Some("--window-pos") => a.pos = pair(it.next(), ',').and_then(|(x, y)| Some((x.parse().ok()?, y.parse().ok()?))),
            Some("--ui-scale") => {
                if let Some(v) = it.next().and_then(|v| v.to_str()?.trim_end_matches('%').parse::<f32>().ok()) {
                    ui::set_scale_override((v / 100.0).clamp(1.0, 2.0));
                }
            }
            Some("--latency") => lat::enable(),
            Some("--wakes") => {
                lat::enable_wakes();
                #[cfg(windows)]
                lat::hook_messages();
            }
            Some("--size") => a.size = pair(it.next(), 'x').and_then(|(x, y)| Some((x.parse().ok()?, y.parse().ok()?))),
            _ => a.open = Some(arg.into()),
        }
    }
    a
}

struct Runner {
    state: Option<(Arc<Window>, egui_winit::State, app::App)>,
    args: Args,
    wake_at: Option<Instant>,
    /// One display refresh, the pace of view animations.
    frame: std::time::Duration,
}

#[cfg(windows)]
fn with_icons(attrs: winit::window::WindowAttributes) -> winit::window::WindowAttributes {
    use winit::platform::windows::{IconExtWindows, WindowAttributesExtWindows};
    use winit::window::Icon;
    // Resource 1 is the icon build.rs puts into the exe.
    let big = Icon::from_resource(1, None).ok();
    let small = Icon::from_resource(1, Some(winit::dpi::PhysicalSize::new(16, 16))).ok();
    attrs.with_window_icon(small.or(big.clone())).with_taskbar_icon(big)
}

#[cfg(not(windows))]
fn with_icons(attrs: winit::window::WindowAttributes) -> winit::window::WindowAttributes {
    attrs
}

impl ApplicationHandler for Runner {
    fn new_events(&mut self, _el: &ActiveEventLoop, cause: winit::event::StartCause) {
        if lat::wakes() && !matches!(cause, winit::event::StartCause::Init) {
            lat::wake(format_args!("wake {cause:?}"));
        }
    }

    fn device_event(&mut self, _el: &ActiveEventLoop, _id: winit::event::DeviceId, event: winit::event::DeviceEvent) {
        if lat::wakes() {
            lat::wake(format_args!("device {event:?}"));
        }
    }

    fn resumed(&mut self, el: &ActiveEventLoop) {
        if self.state.is_some() {
            return;
        }
        let attrs = Window::default_attributes()
            .with_title("Fude")
            .with_inner_size(winit::dpi::LogicalSize::new(1440.0, 900.0))
            .with_min_inner_size(winit::dpi::LogicalSize::new(800.0, 520.0))
            .with_maximized(self.args.pos.is_none() && self.args.selftest.is_none())
            .with_visible(false);
        let mut attrs = with_icons(attrs);
        // The self test window stays hidden; without --window-pos it still goes to a
        // screen other than the main one, if there is one.
        if self.args.selftest.is_some() && self.args.pos.is_none() {
            let main = el.primary_monitor();
            if let Some(m) = el.available_monitors().find(|m| Some(m) != main.as_ref()) {
                let p = m.position();
                self.args.pos = Some((p.x + 40, p.y + 40));
            }
        }
        if let Some((x, y)) = self.args.pos {
            attrs = attrs.with_position(winit::dpi::PhysicalPosition::new(x, y)).with_active(false);
        }
        if let Some((w, h)) = self.args.size {
            attrs = attrs.with_inner_size(winit::dpi::PhysicalSize::new(w, h));
        }
        let quiet = self.args.selftest.is_some();
        let window = match el.create_window(attrs) {
            Ok(w) => Arc::new(w),
            Err(e) => {
                fatal(&format!("Fude could not open its window.

{e}"), quiet);
                el.exit();
                return;
            }
        };
        if let Some(mhz) = window.current_monitor().and_then(|m| m.refresh_rate_millihertz()) {
            if mhz >= 30_000 {
                self.frame = std::time::Duration::from_secs_f64(1000.0 / mhz as f64);
            }
        }
        let gpu = match gpu::Gpu::new(window.clone()) {
            Ok(g) => g,
            Err(e) => {
                fatal(
                    &format!(
                        "Fude could not start the graphics card.

{e}

Updating the graphics driver usually helps.                          Fude needs Direct3D 12 or Vulkan."
                    ),
                    quiet,
                );
                el.exit();
                return;
            }
        };
        let ctx = egui::Context::default();
        ui::setup_style(&ctx);
        let max_tex = gpu.max_tex as usize;
        let egui_state = egui_winit::State::new(ctx.clone(), egui::ViewportId::ROOT, &window, Some(window.scale_factor() as f32), None, Some(max_tex));
        let mut app = app::App::new(window.clone(), gpu, ctx.clone());
        {
            let rect = app.canvas_all.clone();
            let ctx = ctx.clone();
            pen::install(window.clone(), Box::new(move |x, y| app::hit_test(&ctx, &rect, x, y)));
        }
        frame::install(window.clone());
        frame::set_theme(theme::is_light(), theme::th().line);
        pen::set_rotate180(app.lefty);
        if let Some(dir) = self.args.selftest.take() {
            let report = app.selftest(&dir);
            println!("{report}");
            el.exit();
            return;
        }
        #[cfg(feature = "demo")]
        if let Some(dir) = self.args.demo.take() {
            println!("{}", app.demo(&dir));
            el.exit();
            return;
        }
        if let Some(p) = self.args.open.take() {
            app.actions.push(app::Action::OpenPath(p));
        }
        window.set_visible(true);
        window.request_redraw();
        self.state = Some((window, egui_state, app));
    }

    fn window_event(&mut self, el: &ActiveEventLoop, _id: WindowId, event: WindowEvent) {
        let Some((window, egui_state, app)) = self.state.as_mut() else { return };
        if lat::wakes() && !matches!(event, WindowEvent::RedrawRequested | WindowEvent::CursorMoved { .. }) {
            lat::wake(format_args!("event {event:?}"));
        }
        match &event {
            WindowEvent::CloseRequested => {
                app.actions.push(app::Action::Quit);
                window.request_redraw();
                return;
            }
            WindowEvent::Resized(size) => {
                app.gpu.resize(size.width, size.height);
                window.request_redraw();
            }
            WindowEvent::RedrawRequested => {
                lat::frame();
                app.tick();
                let pen_events = app.process_pen();
                egui_state.egui_input_mut().events.extend(pen_events);
                let raw = egui_state.take_egui_input(window);
                lat::mark(0);
                let ctx = app.ctx.clone();
                let full = ctx.run_ui(raw, |ui| app.ui(ui));
                let platform = full.platform_output.clone();
                egui_state.handle_platform_output(window, platform);
                lat::mark(1);
                app.run_actions();
                lat::mark(2);
                let repaint = full.viewport_output.get(&egui::ViewportId::ROOT).map(|v| v.repaint_delay);
                if lat::wakes() {
                    lat::wake(format_args!("frame, next {:?}, causes {:?}", repaint, ctx.repaint_causes()));
                }
                app.paint(full);
                if app.exit {
                    app.on_quit();
                    el.exit();
                    return;
                }
                self.wake_at = None;
                if let Some(d) = repaint {
                    if d.is_zero() {
                        window.request_redraw();
                    } else if d < std::time::Duration::from_secs(3600) {
                        self.wake_at = Some(Instant::now() + d);
                    }
                }
                if let Some(t) = app.autosave_due() {
                    self.wake_at = Some(self.wake_at.map_or(t, |w| w.min(t)));
                }
                if let Some(t) = app.compact_due() {
                    self.wake_at = Some(self.wake_at.map_or(t, |w| w.min(t)));
                }
                if let Some(t) = app.play_due() {
                    self.wake_at = Some(self.wake_at.map_or(t, |w| w.min(t)));
                }
                if let Some(t) = app.quick_due() {
                    self.wake_at = Some(self.wake_at.map_or(t, |w| w.min(t)));
                }
                // A view animation runs at the display's pace, then everything sleeps again.
                if app.goal.is_some() {
                    let t = Instant::now() + self.frame;
                    self.wake_at = Some(self.wake_at.map_or(t, |w| w.min(t)));
                }
                return;
            }
            _ => {}
        }
        let resp = egui_state.on_window_event(window, &event);
        app.on_window_event(&event);
        if resp.repaint || matches!(event, WindowEvent::KeyboardInput { .. } | WindowEvent::MouseInput { .. } | WindowEvent::CursorMoved { .. } | WindowEvent::MouseWheel { .. } | WindowEvent::ModifiersChanged(_) | WindowEvent::DroppedFile(_)) {
            window.request_redraw();
        }
    }

    fn about_to_wait(&mut self, el: &ActiveEventLoop) {
        match self.wake_at {
            Some(t) if t <= Instant::now() => {
                lat::wake(format_args!("timer"));
                self.wake_at = None;
                if let Some((w, _, _)) = &self.state {
                    w.request_redraw();
                }
                el.set_control_flow(ControlFlow::Wait);
            }
            Some(t) => el.set_control_flow(ControlFlow::WaitUntil(t)),
            None => el.set_control_flow(ControlFlow::Wait),
        }
    }
}

/// The release build has no console, so anything that stops the app is shown in a message
/// box as well (not in the self test, which runs unattended).
fn fatal(msg: &str, quiet: bool) {
    eprintln!("{msg}");
    #[cfg(windows)]
    if !quiet {
        use windows_sys::Win32::UI::WindowsAndMessaging::{MB_ICONERROR, MB_OK, MB_SETFOREGROUND, MessageBoxW};
        let wide = |s: &str| s.encode_utf16().chain(std::iter::once(0)).collect::<Vec<u16>>();
        let (text, title) = (wide(msg), wide("Fude"));
        unsafe { MessageBoxW(std::ptr::null_mut(), text.as_ptr(), title.as_ptr(), MB_OK | MB_ICONERROR | MB_SETFOREGROUND) };
    }
    #[cfg(not(windows))]
    let _ = quiet;
}

/// A panic writes `crash.txt` next to the recovery file and says so, instead of the window
/// just vanishing.
fn crash_report(quiet: bool) {
    std::panic::set_hook(Box::new(move |info| {
        let path = settings::dir("LOCALAPPDATA").join("crash.txt");
        let text = format!("Fude {} ({})
{info}
", env!("CARGO_PKG_VERSION"), std::env::consts::ARCH);
        let _ = std::fs::create_dir_all(settings::dir("LOCALAPPDATA"));
        let written = std::fs::write(&path, &text).is_ok();
        let mut msg = format!("Fude ran into a bug and has to close.

{info}

");
        msg.push_str("Unsaved work is kept as a recovery copy every few minutes and is offered on the next start.");
        if written {
            msg.push_str(&format!("

Details: {}", path.display()));
        }
        fatal(&msg, quiet);
    }));
}

fn main() {
    let args = parse_args();
    if args.version {
        println!("fude {}", env!("CARGO_PKG_VERSION"));
        return;
    }
    let quiet = args.selftest.is_some();
    crash_report(quiet);
    let event_loop = match EventLoop::new() {
        Ok(e) => e,
        Err(e) => {
            fatal(&format!("Fude could not start.

{e}"), quiet);
            return;
        }
    };
    event_loop.set_control_flow(ControlFlow::Wait);
    // Raw mouse and keyboard input is not used, and winit would otherwise wake the app for
    // every mouse move anywhere on the screen, even in the background.
    event_loop.listen_device_events(winit::event_loop::DeviceEvents::Never);
    let mut runner = Runner { state: None, args, wake_at: None, frame: std::time::Duration::from_micros(16_667) };
    let _ = event_loop.run_app(&mut runner);
}
