#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

//! Fude: a lean, low latency painting app for pen tablets.

mod app;
mod brush;
mod canvas;
mod gpu;
mod io;
mod pen;
mod raster;
mod selftest;
mod settings;
mod ui;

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
}

fn parse_args() -> Args {
    let mut a = Args { open: None, selftest: None, pos: None, size: None };
    let mut it = std::env::args_os().skip(1);
    let pair = |s: Option<std::ffi::OsString>, sep: char| -> Option<(String, String)> {
        let s = s?.to_string_lossy().to_string();
        let (x, y) = s.split_once(sep)?;
        Some((x.trim().to_string(), y.trim().to_string()))
    };
    while let Some(arg) = it.next() {
        match arg.to_str() {
            Some("--selftest") => a.selftest = it.next().map(Into::into),
            Some("--window-pos") => a.pos = pair(it.next(), ',').and_then(|(x, y)| Some((x.parse().ok()?, y.parse().ok()?))),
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
}

impl ApplicationHandler for Runner {
    fn resumed(&mut self, el: &ActiveEventLoop) {
        if self.state.is_some() {
            return;
        }
        let mut attrs = Window::default_attributes()
            .with_title("Fude")
            .with_inner_size(winit::dpi::LogicalSize::new(1440.0, 900.0))
            .with_min_inner_size(winit::dpi::LogicalSize::new(800.0, 520.0))
            .with_maximized(self.args.pos.is_none() && self.args.selftest.is_none())
            .with_visible(false);
        if let Some((x, y)) = self.args.pos {
            attrs = attrs.with_position(winit::dpi::PhysicalPosition::new(x, y)).with_active(false);
        }
        if let Some((w, h)) = self.args.size {
            attrs = attrs.with_inner_size(winit::dpi::PhysicalSize::new(w, h));
        }
        let window = match el.create_window(attrs) {
            Ok(w) => Arc::new(w),
            Err(e) => {
                eprintln!("could not create window: {e}");
                el.exit();
                return;
            }
        };
        let gpu = match gpu::Gpu::new(window.clone()) {
            Ok(g) => g,
            Err(e) => {
                eprintln!("GPU init failed: {e}");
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
            let rect = app.canvas_rect.clone();
            let ctx = ctx.clone();
            pen::install(window.clone(), Box::new(move |x, y| app::hit_test(&ctx, &rect, x, y)));
        }
        pen::set_rotate180(app.lefty);
        if let Some(dir) = self.args.selftest.take() {
            let report = app.selftest(&dir);
            println!("{report}");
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
                let pen_events = app.process_pen();
                egui_state.egui_input_mut().events.extend(pen_events);
                let raw = egui_state.take_egui_input(window);
                let ctx = app.ctx.clone();
                let full = ctx.run_ui(raw, |ui| app.ui(ui));
                let platform = full.platform_output.clone();
                egui_state.handle_platform_output(window, platform);
                app.run_actions();
                let repaint = full.viewport_output.get(&egui::ViewportId::ROOT).map(|v| v.repaint_delay);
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

fn main() {
    let event_loop = match EventLoop::new() {
        Ok(e) => e,
        Err(e) => {
            eprintln!("{e}");
            return;
        }
    };
    event_loop.set_control_flow(ControlFlow::Wait);
    let args = parse_args();
    let mut runner = Runner { state: None, args, wake_at: None };
    let _ = event_loop.run_app(&mut runner);
}
