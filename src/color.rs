//! Colour management in the app: the document's profile, the dialogs to assign one or
//! convert to one, and the list of profiles to choose from.

use std::path::PathBuf;
use std::sync::Arc;

use crate::app::{Action, App, Dialog};
use crate::canvas::{Canvas, Op};
use crate::cmyk::Press;
use crate::display::Proof;
use crate::gpu::Gpu;
use crate::icc::{self, DocProfile, Intent, Profile, Space, Transform};
use crate::depth::Depth;
use crate::theme::{self, Btn, Tip};

#[derive(Clone, Debug, PartialEq)]
pub enum Cmd {
    /// Open the dialogs.
    Assign,
    Convert,
    /// Asks for a profile file for the open dialog's list.
    PickFile,
    /// Show the canvas through the monitor's profile, or not.
    Monitor,
    /// The soft proof: choose the printer, show it, warn of colours out of its reach.
    ProofSetup,
    Proof,
    Gamut,
    /// The export for a press: the dialog, and its button.
    Press,
    PressSave,
    /// Bits per channel of the document.
    Depth(Depth),
}

/// Video memory of a layer that is painted all over.
pub fn layer_mb(w: u32, h: u32, d: Depth) -> u64 {
    w as u64 * h as u64 * d.bytes() as u64 / (1024 * 1024)
}

/// What a reader noted about the colours, as the end of a status message.
pub fn note(n: Option<&'static str>) -> String {
    n.map(|n| format!(". Note: {n}")).unwrap_or_default()
}

/// The profile's name, cut to fit the status bar.
pub fn short_name(p: &DocProfile) -> String {
    let n = icc::name_of(p);
    if n.chars().count() <= 24 { n.to_string() } else { n.chars().take(23).chain(['\u{2026}']).collect() }
}

// ---------- the document ----------

impl Canvas {
    /// The numbers stay, they mean other colours from now on.
    pub fn assign_profile(&mut self, p: DocProfile) {
        let old = self.swap_profile(p);
        self.push_history("Assign profile", vec![Op::Profile(old)]);
    }

    /// The colours stay, every layer's numbers are converted, all drawings of animated
    /// layers and the colours of styles, fills and shapes too. One layer at a time is in
    /// memory, and only the painted part of it goes to the history.
    pub fn convert_profile(&mut self, gpu: &mut Gpu, p: DocProfile, intent: Intent, bpc: bool) -> Result<(), String> {
        let t = Transform::new(&icc::or_srgb(&self.profile), &icc::or_srgb(&p), intent, bpc)?;
        let mut ops = Vec::new();
        // The drawings of an animation that are not shown right now.
        let (w, depth) = (self.w, self.depth);
        let frames = if t.is_identity() {
            None
        } else {
            self.anim_map(gpu, None, w, &mut |_, mut px| {
                t.premul(depth, &mut px);
                px
            })
        };
        for i in 0..self.layers.len() {
            // Shapes are drawn again in their new colours.
            if t.is_identity() || !self.layers[i].pixels() || self.layers[i].source.as_deref().is_some_and(|s| !matches!(s, crate::source::Source::File(_))) {
                continue;
            }
            let mut px = self.read_raw(gpu, i);
            let r = self.depth.bounds(&px, self.w);
            if r.is_empty() {
                continue;
            }
            t.premul(self.depth, &mut px);
            self.ensure_full(gpu, i);
            let mut enc = gpu.encoder("convert profile");
            ops.push(self.snapshot_of(gpu, &mut enc, i, r, false));
            gpu.queue.submit(std::iter::once(enc.finish()));
            self.upload_layer(gpu, i, &px);
        }
        ops.extend(frames);
        if !t.is_identity() {
            ops.extend(self.convert_settings(gpu, &t));
        }
        ops.push(Op::Profile(self.swap_profile(p)));
        self.push_history("Convert to profile", ops);
        Ok(())
    }
}

// ---------- choosing a profile ----------

enum Source {
    Loaded(Option<Arc<Profile>>),
    File(PathBuf),
}

/// A list of profiles: fude's own, the document's, what is installed in Windows and files.
/// Only names are read for the list, a profile is loaded when it is used.
pub struct Picker {
    list: Vec<(String, Source)>,
    sel: usize,
    /// Where loaded profiles came from.
    files: Vec<(Arc<Profile>, PathBuf)>,
    want: Want,
    err: Option<String>,
}

/// What the list is for.
#[derive(Clone, Copy, PartialEq)]
enum Want {
    Document,
    /// The proof: printers of every kind.
    Printer,
    /// Files in CMYK.
    Press,
}

/// Where Windows keeps installed profiles.
fn system_folder() -> Option<PathBuf> {
    let root = std::env::var_os("SystemRoot")?;
    Some(PathBuf::from(root).join("System32/spool/drivers/color"))
}

impl Picker {
    pub fn new(current: &DocProfile, printers: bool) -> Self {
        Self::list(current, if printers { Want::Printer } else { Want::Document })
    }

    fn list(current: &DocProfile, want: Want) -> Self {
        let mut list: Vec<(String, Source)> = Vec::new();
        if want == Want::Document {
            list.extend(icc::BUILTIN.iter().enumerate().map(|(k, n)| (n.to_string(), Source::Loaded(icc::builtin(k)))));
        }
        let mut found: Vec<(String, Source)> = system_folder()
            .and_then(|d| std::fs::read_dir(d).ok())
            .into_iter()
            .flatten()
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.extension().is_some_and(|e| e.eq_ignore_ascii_case("icc") || e.eq_ignore_ascii_case("icm")))
            .filter_map(|p| Profile::peek(&p).map(|k| (p, k)))
            .filter(|(_, (_, space, printer))| match want {
                Want::Document => *space == Space::Rgb && !printer,
                Want::Printer => *printer || *space == Space::Cmyk,
                Want::Press => *space == Space::Cmyk,
            })
            .map(|(p, (name, ..))| (name, Source::File(p)))
            .collect();
        found.sort_by_key(|f| f.0.to_lowercase());
        found.dedup_by(|a, b| a.0 == b.0);
        list.extend(found);
        let mut p = Picker { list, sel: 0, files: Vec::new(), want, err: None };
        if let Some(c) = current {
            p.add(c.clone());
        }
        p
    }

    /// Selects a loaded profile, adding it when it is new.
    pub fn add(&mut self, p: Arc<Profile>) {
        self.err = None;
        let same = |s: &Source| matches!(s, Source::Loaded(Some(q)) if *q == p);
        self.sel = self.list.iter().position(|(_, s)| same(s)).unwrap_or_else(|| {
            // Takes the place of the installed file with that name.
            match self.list.iter().position(|(n, s)| *n == p.name && matches!(s, Source::File(_))) {
                Some(i) => {
                    self.list[i].1 = Source::Loaded(Some(p.clone()));
                    i
                }
                None => {
                    self.list.push((p.name.clone(), Source::Loaded(Some(p))));
                    self.list.len() - 1
                }
            }
        });
    }

    fn load(&mut self, path: &std::path::Path) -> Result<Arc<Profile>, String> {
        let p = Profile::parse(std::fs::read(path).map_err(|e| e.to_string())?)?;
        if !p.is_output() {
            return Err("this profile only describes a source, nothing can be converted to it".into());
        }
        if self.want == Want::Document && p.space != Space::Rgb {
            return Err("a document needs an RGB profile".into());
        }
        if self.want == Want::Press && p.space != Space::Cmyk {
            return Err("this is not a CMYK profile".into());
        }
        Ok(p)
    }

    pub fn load_file(&mut self, path: &std::path::Path) {
        match self.load(path) {
            Ok(p) => {
                self.files.push((p.clone(), path.to_path_buf()));
                self.add(p);
            }
            Err(e) => self.err = Some(e),
        }
    }

    /// The selected profile, loaded. None when that failed; the dialog then says why.
    pub fn chosen(&mut self) -> Option<DocProfile> {
        if let Some((_, Source::File(p))) = self.list.get(self.sel) {
            let p = p.clone();
            self.load_file(&p);
        }
        match self.list.get(self.sel) {
            Some((_, Source::Loaded(p))) => Some(p.clone()),
            _ => None,
        }
    }

    /// The selected profile's file, when it was loaded here.
    fn file(&self) -> Option<PathBuf> {
        let Some((_, Source::Loaded(Some(p)))) = self.list.get(self.sel) else { return None };
        self.files.iter().find(|(q, _)| q == p).map(|(_, f)| f.clone())
    }

    pub fn ui(&mut self, ui: &mut egui::Ui, actions: &mut Vec<Action>) {
        ui.horizontal(|ui| {
            let now = self.list.get(self.sel).map_or("None", |l| &l.0).to_string();
            let sel = &mut self.sel;
            let err = &mut self.err;
            let list = &self.list;
            egui::ComboBox::from_id_salt("profile-pick").selected_text(now).width(220.0).truncate().show_ui(ui, |ui| {
                for (i, (n, _)) in list.iter().enumerate() {
                    if ui.selectable_label(*sel == i, n).clicked() {
                        *sel = i;
                        *err = None;
                    }
                }
            });
            if ui.small_button("File...").tip("Load an ICC profile from a file").clicked() {
                actions.push(Action::Color(Cmd::PickFile));
            }
        });
    }

    pub fn error_ui(&self, ui: &mut egui::Ui) {
        if let Some(e) = &self.err {
            theme::hint(ui, &format!("Cannot use it: {e}"));
        }
    }
}

// ---------- dialogs ----------

pub struct ProfileDialog {
    convert: bool,
    pub pick: Picker,
    pub intent: Intent,
    pub bpc: bool,
}

/// Rendering intent and black point compensation, as two grid rows.
fn intent_rows(ui: &mut egui::Ui, intent: &mut Intent, bpc: &mut bool) {
    ui.label("Intent");
    egui::ComboBox::from_id_salt("profile-intent").selected_text(intent.name()).width(220.0).show_ui(ui, |ui| {
        for i in Intent::ALL {
            ui.selectable_value(intent, i, i.name());
        }
    });
    ui.end_row();
    ui.label("");
    ui.add_enabled(*intent != Intent::Absolute, egui::Checkbox::new(bpc, "Black point compensation"))
        .tip("Fits the darkest colour of one profile to the darkest of the other, so shadows keep their detail");
    ui.end_row();
}

/// Shown when there is nothing to choose from.
const NO_PRESS: &str = "Windows has no printer or CMYK profiles installed. File... loads one, for example from your print shop.";

pub struct PressDialog {
    pub pick: Picker,
    intent: Intent,
    bpc: bool,
    pub psd: bool,
}

pub struct ProofDialog {
    pick: Picker,
    /// How it was, for Cancel: changes show at once.
    before: Proof,
}

impl App {
    /// Loads the proof profile when it is needed. False when there is none to use: then
    /// the setup opens.
    fn proof_ready(&mut self) -> bool {
        let p = &mut self.display.proof;
        if p.profile.is_none() {
            p.profile = p.file.as_ref().and_then(|f| Profile::parse(std::fs::read(f).ok()?).ok()).filter(|p| p.is_output());
        }
        p.profile.is_some()
    }

    fn open_proof_setup(&mut self) {
        let before = self.display.proof.clone();
        self.proof_ready();
        let pick = Picker::new(&self.display.proof.profile, true);
        if !pick.list.is_empty() {
            self.display.proof.on = true;
        }
        self.dialog = Dialog::Proof(Box::new(ProofDialog { pick, before }));
    }

    fn save_proof(&mut self) {
        let p = &self.display.proof;
        self.settings.set("proof_profile", p.file.as_ref().map_or("".into(), |f| f.to_string_lossy()));
        self.settings.set("proof_how", (p.intent as u8) | (p.bpc as u8) << 2 | (p.paper as u8) << 3);
        if self.persist {
            self.save_settings();
        }
    }

    /// The proof as it was set up last time, switched off.
    pub(crate) fn saved_proof(s: &crate::settings::Settings) -> Proof {
        let how = s.usize("proof_how", 5);
        let file = Some(s.text("proof_profile")).filter(|t| !t.is_empty()).map(PathBuf::from);
        Proof { file, intent: Intent::ALL[how & 3], bpc: how & 4 != 0, paper: how & 8 != 0, ..Default::default() }
    }

    /// Draws the proof setup; false closes it.
    pub(crate) fn proof_dialog(&mut self, ctx: &egui::Context, d: &mut ProofDialog) -> bool {
        let anchor = (egui::Align2::RIGHT_TOP, egui::vec2(-324.0, 100.0));
        let (closed, b) = crate::ui::tool_dialog(ctx, "proof", "Proof setup", 420.0, anchor.0, anchor.1, true, |ui| {
            egui::Grid::new("proof-grid").num_columns(2).spacing([16.0, 8.0]).show(ui, |ui| {
                ui.label("Printer");
                d.pick.ui(ui, &mut self.actions);
                ui.end_row();
                let p = &mut self.display.proof;
                intent_rows(ui, &mut p.intent, &mut p.bpc);
                ui.label("");
                ui.checkbox(&mut p.paper, "Show paper and ink").tip("The paper's white and the darkest ink as they are, instead of the monitor's white and black");
                ui.end_row();
                ui.label("");
                ui.checkbox(&mut p.warn, "Gamut warning").tip("Colours this printer cannot reach turn grey");
                ui.end_row();
            });
            d.pick.error_ui(ui);
            if d.pick.list.is_empty() {
                theme::hint(ui, NO_PRESS);
            }
            theme::footer(ui, "OK", Some("Cancel"), &[])
        });
        // The picture shows the choice at once.
        if let Some(Some(p)) = d.pick.chosen() {
            if self.display.proof.profile.as_ref() != Some(&p) {
                self.display.proof.profile = Some(p);
                self.display.proof.file = d.pick.file();
                self.display.proof.on = true;
                ctx.request_repaint();
            }
        }
        match if closed { Btn::Cancel } else { b.unwrap_or(Btn::None) } {
            Btn::Primary => {
                if self.display.proof.profile.is_some() {
                    self.save_proof();
                    self.say(format!("Proof: {}", icc::name_of(&self.display.proof.profile)));
                }
                false
            }
            Btn::Cancel => {
                self.display.proof = d.before.clone();
                false
            }
            _ => true,
        }
    }

    /// The export starts with the proof's printer, so the file is what the proof showed.
    fn open_press(&mut self) {
        self.proof_ready();
        let p = &self.display.proof;
        let press = p.profile.clone().filter(|p| p.space == Space::Cmyk);
        self.dialog = Dialog::Press(Box::new(PressDialog { pick: Picker::list(&press, Want::Press), intent: p.intent, bpc: p.bpc, psd: false }));
    }

    /// Asks for the file; the dialog stays open when that is cancelled.
    fn save_press(&mut self) {
        let Dialog::Press(d) = &mut self.dialog else { return };
        let Some(Some(profile)) = d.pick.chosen() else { return };
        let (press, psd) = (Press { profile, intent: d.intent, bpc: d.bpc }, d.psd);
        let (ext, label) = if psd { ("psd", "Photoshop") } else { ("tif", "TIFF") };
        let name = self.path.as_deref().map(crate::io::file_stem).unwrap_or_else(|| "Untitled".into());
        if let Some(p) = rfd::FileDialog::new().add_filter(label, &[ext]).set_file_name(format!("{name} CMYK.{ext}")).save_file() {
            self.dialog = Dialog::None;
            self.export_press(crate::io::ensure_ext(p, ext), press, psd);
        }
    }

    pub(crate) fn export_press(&mut self, path: PathBuf, press: Press, psd: bool) {
        let (w, h) = (self.canvas.w, self.canvas.h);
        let px = self.canvas.read_composite(&mut self.gpu);
        let doc = self.canvas.profile.clone();
        self.export_job(path, move |p| crate::cmyk::export(p, px, w, h, &doc, &press, psd).map(|_| None));
    }

    /// Draws the dialog of the export for a press; false closes it.
    pub(crate) fn press_dialog(&mut self, ctx: &egui::Context, d: &mut PressDialog) -> bool {
        let b = crate::ui::modal(ctx, "press", "Export for print (CMYK)", 420.0, |ui| {
            egui::Grid::new("press-grid").num_columns(2).spacing([16.0, 8.0]).show(ui, |ui| {
                ui.label("Printer");
                d.pick.ui(ui, &mut self.actions);
                ui.end_row();
                intent_rows(ui, &mut d.intent, &mut d.bpc);
                ui.label("File");
                ui.horizontal(|ui| {
                    ui.radio_value(&mut d.psd, false, "TIFF");
                    ui.radio_value(&mut d.psd, true, "Photoshop PSD");
                });
                ui.end_row();
            });
            d.pick.error_ui(ui);
            let hint = if d.pick.list.is_empty() { NO_PRESS } else { "Writes the picture as one flat layer on white paper. The document stays as it is." };
            theme::hint(ui, hint);
            theme::footer(ui, "Export...", Some("Cancel"), &[])
        });
        if b == Btn::Primary && d.pick.chosen().is_some() {
            self.actions.push(Action::Color(Cmd::PressSave));
        }
        b != Btn::Cancel
    }

    pub(crate) fn color_cmd(&mut self, c: Cmd) {
        match c {
            Cmd::Assign | Cmd::Convert => {
                self.dialog = Dialog::Profile(Box::new(ProfileDialog {
                    convert: c == Cmd::Convert,
                    pick: Picker::new(&self.canvas.profile, false),
                    intent: Intent::Relative,
                    bpc: true,
                }));
            }
            Cmd::ProofSetup => self.open_proof_setup(),
            Cmd::Depth(d) => self.convert_depth(d),
            Cmd::Press => self.open_press(),
            Cmd::PressSave => self.save_press(),
            Cmd::Proof | Cmd::Gamut => {
                if !self.proof_ready() {
                    self.open_proof_setup();
                    self.say("Choose the printer to proof for");
                    return;
                }
                let p = &mut self.display.proof;
                let flag = if c == Cmd::Proof { &mut p.on } else { &mut p.warn };
                *flag = !*flag;
                let on = if *flag { "on" } else { "off" };
                let name = icc::name_of(&p.profile).to_string();
                self.say(match (c == Cmd::Proof, on) {
                    (true, "on") => format!("Proof colours on: {name}"),
                    (false, "on") => format!("Gamut warning on: grey is out of reach for {name}"),
                    (true, _) => "Proof colours off".to_string(),
                    _ => "Gamut warning off".to_string(),
                });
            }
            Cmd::Monitor => {
                self.display.on = !self.display.on;
                self.say(match (self.display.on, &self.display.monitor) {
                    (false, _) => "Monitor colours off: the numbers go to the screen as they are".to_string(),
                    (true, None) => "Monitor colours on (this monitor is set to sRGB)".into(),
                    (true, p) => format!("Monitor colours on: {}", icc::name_of(p)),
                });
                if self.persist {
                    self.save_settings();
                }
            }
            Cmd::PickFile => {
                let Some(f) = rfd::FileDialog::new().add_filter("ICC profiles", &["icc", "icm"]).pick_file() else { return };
                if let Some(p) = self.open_picker() {
                    p.load_file(&f);
                }
            }
        }
    }

    pub(crate) fn open_picker(&mut self) -> Option<&mut Picker> {
        match &mut self.dialog {
            Dialog::Profile(d) => Some(&mut d.pick),
            Dialog::NewDoc { prof, .. } => Some(prof),
            Dialog::Proof(d) => Some(&mut d.pick),
            Dialog::Press(d) => Some(&mut d.pick),
            _ => None,
        }
    }

    /// Draws the dialog; false closes it.
    pub(crate) fn profile_dialog(&mut self, ctx: &egui::Context, d: &mut ProfileDialog) -> bool {
        let title = if d.convert { "Convert to colour profile" } else { "Assign colour profile" };
        let b = crate::ui::modal(ctx, "profile", title, 420.0, |ui| {
            egui::Grid::new("profile-grid").num_columns(2).spacing([16.0, 8.0]).show(ui, |ui| {
                ui.label("Document");
                ui.add(egui::Label::new(icc::name_of(&self.canvas.profile)).truncate());
                ui.end_row();
                ui.label(if d.convert { "Convert to" } else { "Profile" });
                d.pick.ui(ui, &mut self.actions);
                ui.end_row();
                if d.convert {
                    intent_rows(ui, &mut d.intent, &mut d.bpc);
                }
            });
            d.pick.error_ui(ui);
            theme::hint(
                ui,
                if d.convert {
                    "Changes the numbers in every layer so the picture keeps its look."
                } else {
                    "Keeps the numbers in every layer and changes what colours they stand for."
                },
            );
            theme::footer(ui, if d.convert { "Convert" } else { "Assign" }, Some("Cancel"), &[])
        });
        match b {
            Btn::Primary => match d.pick.chosen() {
                Some(p) => {
                    self.set_profile(p, d.convert.then_some((d.intent, d.bpc)));
                    false
                }
                None => true,
            },
            Btn::Cancel => false,
            _ => true,
        }
    }

    fn convert_depth(&mut self, d: Depth) {
        if d == self.canvas.depth {
            self.say(format!("The document already has {}", d.name()));
            return;
        }
        if !self.gpu.offers(d) {
            self.say(format!("This graphics card has no {} layers", d.name()));
            return;
        }
        match self.canvas.convert_depth(&mut self.gpu, d) {
            Ok(()) => self.say(format!("Converted to {}, {} MB of video memory per full layer", d.name(), layer_mb(self.canvas.w, self.canvas.h, d))),
            Err(e) => self.say(e),
        }
    }

    /// The choice of bits per channel. What the graphics card lacks is greyed out.
    pub(crate) fn depth_ui(&self, ui: &mut egui::Ui, depth: &mut Depth) {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 4.0;
            for d in Depth::ALL {
                let tip = match d {
                    Depth::U8 => "For most pictures",
                    Depth::U16 => "Finer steps, for soft gradients and strong corrections",
                    Depth::F32 => "Finest steps and colours brighter than white",
                };
                let r = ui.add_enabled(self.gpu.offers(d), egui::Button::selectable(*depth == d, d.name()));
                if r.clicked() {
                    *depth = d;
                }
                r.tip(tip).on_disabled_hover_text("This graphics card does not have it");
            }
        });
    }

    /// Assigns `p`, or converts to it with an intent and black point compensation.
    pub(crate) fn set_profile(&mut self, p: DocProfile, convert: Option<(Intent, bool)>) {
        if p == self.canvas.profile {
            self.say(format!("The document already uses {}", icc::name_of(&p)));
            return;
        }
        let name = icc::name_of(&p).to_string();
        let Some((intent, bpc)) = convert else {
            self.canvas.assign_profile(p);
            self.say(format!("Assigned {name}"));
            return;
        };
        match self.canvas.convert_profile(&mut self.gpu, p, intent, bpc) {
            Ok(()) => {
                let adj = self.canvas.layers.iter().any(|l| l.adjust.is_some());
                self.say(format!("Converted to {name}{}", if adj { ". Adjustment layers keep their settings and can look slightly different" } else { "" }));
            }
            Err(e) => self.say(format!("Could not convert: {e}")),
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::depth::Depth;
    use crate::icc::{self, Embedded};
    use crate::io;

    fn temp(name: &str) -> std::path::PathBuf {
        std::env::temp_dir().join(format!("fude-color-{}-{name}", std::process::id()))
    }

    /// sRGB documents write a small sRGB profile and read it back as "sRGB, no profile".
    #[test]
    fn srgb_files_say_so() {
        let px = vec![200, 100, 50, 255].repeat(12);
        for ext in ["png", "jpg"] {
            let path = temp(&format!("srgb.{ext}"));
            if ext == "png" { io::export_png(&path, px.clone(), 4, 3, &None).unwrap() } else { io::export_jpeg(&path, px.clone(), 4, 3, &None).unwrap() }
            let bytes = std::fs::read(&path).unwrap();
            let pic = io::import_image(&path).unwrap();
            let _ = std::fs::remove_file(&path);
            let mark: &[u8] = if ext == "png" { b"iCCP" } else { b"ICC_PROFILE" };
            assert!(bytes.windows(mark.len()).any(|w| w == mark), "{ext}");
            assert!(pic.color.profile.is_none() && pic.color.note.is_none(), "{ext}");
        }
    }

    /// A grey picture's curve is applied; colour pictures ignore grey and CMYK profiles
    /// and say so; broken ones count as sRGB.
    #[test]
    fn profiles_that_do_not_fit() {
        let gray = icc::tests::gray(2.2);
        let mut px = [128u8, 128, 128, 255];
        let e = Embedded::read(Some(gray.clone()), true);
        e.apply(Depth::U8, &mut px);
        assert!(e.profile.is_none() && e.note.is_none());
        // 128 at gamma 2.2 is 0.2195 of the light, sRGB's 128.95.
        assert_eq!(px, [129, 129, 129, 255]);
        for bytes in [gray, icc::tests::press_v2(), vec![1, 2, 3], vec![0; 400]] {
            let e = Embedded::read(Some(bytes), false);
            assert!(e.profile.is_none() && e.note.is_some());
        }
    }

    /// A .fude file with a block this version does not know, before and after the profile.
    #[test]
    fn fude_skips_unknown_blocks() {
        let doc = io::DocData { w: 1, h: 1, profile: icc::builtin(2), ..Default::default() };
        let path = temp("blocks.fude");
        io::save_fude(&path, &doc).unwrap();
        let mut b = std::fs::read(&path).unwrap();
        b.splice(24..24, *b"WHAT\x03\0\0\0abc");
        b.extend_from_slice(b"NEXT\0\0\0\0tail");
        std::fs::write(&path, b).unwrap();
        let back = io::load_fude(&path);
        let _ = std::fs::remove_file(&path);
        assert_eq!(back.unwrap().profile, icc::builtin(2));
    }
}
