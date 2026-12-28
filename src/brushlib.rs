//! The collection of brushes: the list with its search, tags and favourites, the last
//! brush, and brush files to pass on (.fudebrushes: a ZIP with the settings as text and the
//! pictures of the tips and textures).

use std::collections::HashMap;
use std::io::Write;
use std::path::Path;

use egui::{pos2, vec2, Color32, CornerRadius, FontId, Rect, Sense, Stroke, StrokeKind, Ui};

use crate::app::{Action, App, Tool};
use crate::brush::{Brush, TEX_IMAGE, TIP_IMAGE};
use crate::theme::{self, th, Tip};
use crate::zip::{ZipReader, ZipWriter};

/// What the list shows.
#[derive(Clone, Default, PartialEq)]
pub enum Only {
    #[default]
    All,
    Favourites,
    Tag(String),
}

/// Everything about the collection that is not a brush.
#[derive(Default)]
pub struct Library {
    pub find: String,
    pub only: Only,
    /// The brush before this one, as it was left, for the brush and the eraser.
    last: [Option<(usize, Brush)>; 2],
    /// Pictures of the strokes, made when the list is first seen.
    shelf: crate::dabview::Shelf,
    /// A tag being typed.
    tag: String,
}

/// The font has no star, so it is drawn: five kites around the middle.
fn star(p: &egui::Painter, c: egui::Pos2, r: f32, col: Color32) {
    let at = |k: i32, r: f32| c + r * egui::Vec2::angled((k as f32 * 36.0 - 90.0).to_radians());
    for k in (0..10).step_by(2) {
        p.add(egui::Shape::convex_polygon(vec![c, at(k - 1, r * 0.45), at(k, r), at(k + 1, r * 0.45)], col, Stroke::NONE));
    }
}

impl Library {
    /// How many strokes are in the texture.
    pub fn pictures(&self) -> usize {
        self.shelf.len()
    }

    pub fn shows(&self, b: &Brush) -> bool {
        (match &self.only {
            Only::All => true,
            Only::Favourites => b.fav,
            Only::Tag(t) => b.has_tag(t),
        }) && (self.find.trim().is_empty() || self.find.split_whitespace().all(|w| holds(&b.name, w) || holds(&b.tags, w)))
    }
}

/// Whether `text` has `word` in it, whatever the case.
fn holds(text: &str, word: &str) -> bool {
    text.to_lowercase().contains(&word.to_lowercase())
}

/// Every tag in use, sorted, each once.
fn all_tags(list: &[Brush]) -> Vec<String> {
    let mut t: Vec<String> = list.iter().flat_map(|b| b.tags.split(',')).map(str::trim).filter(|t| !t.is_empty()).map(str::to_string).collect();
    t.sort_by_key(|t| t.to_lowercase());
    t.dedup_by(|a, b| a.eq_ignore_ascii_case(b));
    t
}

/// Adds or removes one tag.
pub fn flip_tag(tags: &mut String, tag: &str) {
    let tag: String = tag.replace([',', '\t', '\n'], " ").trim().to_string();
    if tag.is_empty() {
        return;
    }
    let mut list: Vec<&str> = tags.split(',').map(str::trim).filter(|t| !t.is_empty()).collect();
    let n = list.len();
    list.retain(|t| !t.eq_ignore_ascii_case(&tag));
    if list.len() == n {
        list.push(&tag);
    }
    *tags = list.join(", ");
}

enum Do {
    Pick(usize),
    Favourite(usize),
    Tag(usize, String),
    Copy(usize),
    Delete(usize),
    Export(usize),
}

impl App {
    fn list(&self) -> (&Vec<Brush>, usize) {
        if self.tool == Tool::Eraser { (&self.erasers, self.eraser_idx) } else { (&self.brushes, self.brush_idx) }
    }

    fn list_mut(&mut self) -> (&mut Vec<Brush>, &mut usize, &mut Brush) {
        if self.tool == Tool::Eraser {
            (&mut self.erasers, &mut self.eraser_idx, &mut self.eraser)
        } else {
            (&mut self.brushes, &mut self.brush_idx, &mut self.brush)
        }
    }

    /// Takes preset `i` of the brushes, or of the erasers while erasing.
    pub(crate) fn pick_brush(&mut self, i: usize) {
        let k = (self.tool == Tool::Eraser) as usize;
        let (list, idx, now) = self.list_mut();
        let Some(b) = list.get(i).cloned() else { return };
        let was = (*idx, std::mem::replace(now, b));
        *idx = i;
        if was.0 != i {
            self.library.last[k] = Some(was);
        }
    }

    /// The brush before this one, with the settings it was left with. Again: back.
    pub(crate) fn last_brush(&mut self) {
        let k = (self.tool == Tool::Eraser) as usize;
        let Some((i, b)) = self.library.last[k].take() else {
            return self.say("There is no brush before this one yet");
        };
        let (list, idx, now) = self.list_mut();
        if i >= list.len() {
            return;
        }
        let was = (*idx, std::mem::replace(now, b));
        *idx = i;
        self.library.last[k] = Some(was);
        self.say(self.list().0[i].name.clone());
    }

    /// Whether the brush in hand differs from its preset.
    pub(crate) fn brush_changed(&self) -> bool {
        let now = if self.tool == Tool::Eraser { &self.eraser } else { &self.brush };
        let (list, i) = self.list();
        list.get(i).is_some_and(|b| b != now)
    }

    /// Back to the preset as it is stored.
    pub(crate) fn discard_brush_changes(&mut self) {
        let (list, idx, now) = self.list_mut();
        if let Some(b) = list.get(*idx) {
            *now = b.clone();
        }
    }

    /// Search, filter and the list.
    pub(crate) fn brush_list(&mut self, ui: &mut Ui) {
        let changed = self.brush_changed();
        let mut todo = None;
        let tags = all_tags(self.list().0);
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 4.0;
            let w = (ui.available_width() - 112.0).max(40.0);
            ui.add(egui::TextEdit::singleline(&mut self.library.find).hint_text("Search").desired_width(w)).tip("Part of a name or tag");
            let name = match &self.library.only {
                Only::All => "All",
                Only::Favourites => "Favourites",
                Only::Tag(t) => t,
            }
            .to_string();
            egui::ComboBox::from_id_salt("brush-filter").width(96.0).selected_text(name).truncate().show_ui(ui, |ui| {
                ui.selectable_value(&mut self.library.only, Only::All, "All");
                ui.selectable_value(&mut self.library.only, Only::Favourites, "Favourites");
                for t in &tags {
                    ui.selectable_value(&mut self.library.only, Only::Tag(t.clone()), t);
                }
            });
        });
        // A tag that nothing carries any more shows nothing.
        if matches!(&self.library.only, Only::Tag(t) if !tags.iter().any(|x| x.eq_ignore_ascii_case(t))) {
            self.library.only = Only::All;
        }
        let shown: Vec<usize> = self.list().0.iter().enumerate().filter(|(_, b)| self.library.shows(b)).map(|(i, _)| i).collect();
        if shown.is_empty() {
            theme::hint(ui, "No brush matches");
        }
        let ctx = ui.ctx().clone();
        self.library.shelf.begin(&ctx);
        let w = (ui.available_width() - 6.0) / 2.0;
        for pair in shown.chunks(2) {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 6.0;
                for &i in pair {
                    let (r, resp) = ui.allocate_exact_size(vec2(w, 44.0), Sense::click());
                    // Long lists: only what can be seen costs anything.
                    if ui.is_rect_visible(r) {
                        self.brush_tile(ui, r, i, resp.hovered(), changed);
                    }
                    if resp.clicked() {
                        todo = Some(Do::Pick(i));
                    }
                    resp.context_menu(|ui| self.tile_menu(ui, i, &tags, &mut todo));
                }
            });
        }
        match todo {
            Some(Do::Pick(i)) => self.pick_brush(i),
            Some(Do::Favourite(i)) => self.edit_preset(i, |b| b.fav = !b.fav),
            Some(Do::Tag(i, t)) => self.edit_preset(i, |b| flip_tag(&mut b.tags, &t)),
            Some(Do::Copy(i)) => self.copy_preset(i),
            Some(Do::Delete(i)) => self.delete_preset(i),
            Some(Do::Export(i)) => self.export_brushes_dialog(vec![i]),
            None => {}
        }
    }

    fn brush_tile(&mut self, ui: &Ui, r: Rect, i: usize, hovered: bool, changed: bool) {
        let (list, sel) = if self.tool == Tool::Eraser { (&self.erasers, self.eraser_idx) } else { (&self.brushes, self.brush_idx) };
        let b = &list[i];
        let t = th();
        let p = ui.painter();
        p.rect_filled(r, CornerRadius::same(theme::RADIUS), if i == sel { t.select } else if hovered { t.hover } else { t.raised });
        if i == sel {
            p.rect_stroke(r, CornerRadius::same(theme::RADIUS), Stroke::new(1.0, t.accent), StrokeKind::Inside);
        }
        let at = Rect::from_min_max(r.min + vec2(8.0, 4.0), pos2(r.max.x - 8.0, r.min.y + 27.0));
        if b.smudge {
            crate::ui::smudge_preview(p, at, b);
        } else if let Some((tex, uv)) = self.library.shelf.picture(ui.ctx(), look_key(b), b) {
            p.image(tex, at, uv, if b.colour_dynamics() { Color32::WHITE } else { t.text });
        }
        let name = if i == sel && changed { format!("{} *", b.name) } else { b.name.clone() };
        // The name ends where the star begins.
        let room = r.width() - if b.fav { 28.0 } else { 16.0 };
        let mut job = egui::text::LayoutJob::simple_singleline(name, FontId::proportional(theme::SMALL), t.text);
        job.wrap = egui::text::TextWrapping::truncate_at_width(room);
        let g = p.layout_job(job);
        p.galley(pos2(r.min.x + 8.0, r.max.y - 4.0 - g.size().y), g, t.text);
        if b.fav {
            star(p, pos2(r.max.x - 13.0, r.max.y - 11.0), 5.5, t.accent);
        }
    }

    fn tile_menu(&mut self, ui: &mut Ui, i: usize, tags: &[String], todo: &mut Option<Do>) {
        let list = self.list().0;
        let (Some(b), many) = (list.get(i), list.len() > 1) else { return };
        let (fav, has): (bool, Vec<bool>) = (b.fav, tags.iter().map(|t| b.has_tag(t)).collect());
        if ui.button(if fav { "Remove from favourites" } else { "Add to favourites" }).clicked() {
            *todo = Some(Do::Favourite(i));
            ui.close();
        }
        ui.menu_button("Tags", |ui| {
            for (t, on) in tags.iter().zip(&has) {
                if ui.selectable_label(*on, t).clicked() {
                    *todo = Some(Do::Tag(i, t.clone()));
                }
            }
            let resp = ui.add(egui::TextEdit::singleline(&mut self.library.tag).hint_text("New tag").desired_width(120.0));
            if resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                *todo = Some(Do::Tag(i, std::mem::take(&mut self.library.tag)));
            }
        });
        ui.separator();
        for (label, on, act) in [("Duplicate", true, Do::Copy(i)), ("Export...", true, Do::Export(i)), ("Delete", many, Do::Delete(i))] {
            if ui.add_enabled(on, egui::Button::new(label)).clicked() {
                *todo = Some(act);
                ui.close();
            }
        }
    }

    /// Changes a preset without touching what is painted with now, except for the same
    /// thing.
    pub(crate) fn edit_preset(&mut self, i: usize, f: impl Fn(&mut Brush)) {
        let (list, idx, now) = self.list_mut();
        let Some(b) = list.get_mut(i) else { return };
        f(b);
        if *idx == i {
            (now.fav, now.tags) = (b.fav, b.tags.clone());
        }
        self.store_presets();
    }

    /// The settings in hand as a new preset, or a copy of preset `i`, right behind it.
    fn copy_preset(&mut self, i: usize) {
        let k = (self.tool == Tool::Eraser) as usize;
        let (list, idx, now) = self.list_mut();
        let Some(b) = list.get(i) else { return };
        let mut b = if i == *idx { now.clone() } else { b.clone() };
        b.name = free_name(list, &b.name);
        list.insert(i + 1, b.clone());
        (*idx, *now) = (i + 1, b);
        self.library.last[k] = None;
        self.store_presets();
    }

    pub(crate) fn new_preset(&mut self) {
        self.copy_preset(self.list().1);
    }

    /// Replaces the preset with the settings in hand.
    pub(crate) fn store_preset(&mut self) {
        let (list, idx, now) = self.list_mut();
        if let Some(b) = list.get_mut(*idx) {
            *b = now.clone();
        }
        self.store_presets();
    }

    pub(crate) fn delete_preset(&mut self, i: usize) {
        let k = (self.tool == Tool::Eraser) as usize;
        let (list, idx, now) = self.list_mut();
        if list.len() < 2 || i >= list.len() {
            return;
        }
        list.remove(i);
        if *idx == i {
            *idx = i.min(list.len() - 1);
            *now = list[*idx].clone();
        } else if *idx > i {
            *idx -= 1;
        }
        self.library.last[k] = None;
        self.store_presets();
    }

    /// The built-in presets that are not in the list any more, at its end. Nothing of the
    /// user's own goes.
    pub(crate) fn add_built_in(&mut self) {
        let n = add_missing(&mut self.brushes, crate::brush::presets()) + add_missing(&mut self.erasers, crate::brush::eraser_presets());
        self.store_presets();
        self.say(if n == 0 { "All built-in brushes are there".to_string() } else { format!("{n} built-in brush{} added", if n == 1 { "" } else { "es" }) });
    }

    pub(crate) fn import_dialog(&mut self) {
        let d = rfd::FileDialog::new()
            .add_filter("Brushes", &["fudebrushes", "abr", "kpp", "bundle"])
            .add_filter("Fude brushes", &["fudebrushes"])
            .add_filter("Photoshop brushes", &["abr"])
            .add_filter("Krita presets and bundles", &["kpp", "bundle"]);
        for f in d.pick_files().unwrap_or_default() {
            self.import_brushes(&f);
        }
    }

    /// Reads a file of brushes, whichever program it is from. Returns how many came in.
    pub(crate) fn import_brushes(&mut self, path: &Path) -> usize {
        let ext = path.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default();
        if ext == "abr" {
            return self.import_abr(path);
        }
        let read = if ext == "fudebrushes" { import(path) } else { crate::kpp::import(path) };
        let got = match read {
            Ok(g) => g,
            Err(e) => {
                self.say(format!("Could not read the brushes: {e}"));
                return 0;
            }
        };
        let (n, m) = (got.brushes.len(), got.erasers.len());
        let (nb, ne) = (self.brushes.len(), self.erasers.len());
        self.brushes.extend(got.brushes);
        self.erasers.extend(got.erasers);
        if n > 0 {
            self.tool = Tool::Brush;
            self.pick_brush(nb);
        } else if m > 0 {
            self.tool = Tool::Eraser;
            self.pick_brush(ne);
        }
        if n + m > 0 {
            (self.library.find, self.library.only) = Default::default();
            self.store_presets();
        }
        let mut text = format!("Imported {} brush{} from {}", n + m, if n + m == 1 { "" } else { "es" }, crate::io::file_stem(path));
        for (k, why) in [(got.engines, "of an engine or with a blend mode Fude's brushes do not have"), (got.missing, "without the picture of the tip"), (got.damaged, "damaged")] {
            if k > 0 {
                text += &format!(", {k} left out ({why})");
            }
        }
        self.say(text);
        n + m
    }

    /// Asks where to, then writes what the list shows now.
    pub(crate) fn export_shown(&mut self) {
        let shown = self.list().0.iter().enumerate().filter(|(_, b)| self.library.shows(b)).map(|(i, _)| i).collect();
        self.export_brushes_dialog(shown);
    }

    fn export_brushes_dialog(&mut self, which: Vec<usize>) {
        let list = self.list().0;
        let Some(first) = which.first().and_then(|i| list.get(*i)) else { return self.say("The list shows no brush") };
        let name: String = if which.len() == 1 { first.name.replace(|c: char| c.is_control() || "\\/:*?\"<>|".contains(c), "") } else { "brushes".into() };
        if let Some(f) = rfd::FileDialog::new().add_filter("Fude brushes", &["fudebrushes"]).set_file_name(format!("{name}.fudebrushes")).save_file() {
            self.export_brushes(&which, &f);
        }
    }

    pub(crate) fn export_brushes(&mut self, which: &[usize], path: &Path) -> bool {
        let list: Vec<&Brush> = which.iter().filter_map(|i| self.list().0.get(*i)).collect();
        let n = list.len();
        let done = export(&list, self.tool == Tool::Eraser, path);
        match done {
            Ok(()) => self.say(format!("Exported {n} brush{} to {}", if n == 1 { "" } else { "es" }, crate::io::file_stem(path))),
            Err(ref e) => self.say(format!("Could not write the brushes: {e}")),
        }
        done.is_ok()
    }

    /// The buttons below the settings.
    pub(crate) fn preset_buttons(&mut self, ui: &mut Ui) {
        let changed = self.brush_changed();
        ui.horizontal_wrapped(|ui| {
            if ui.add_enabled(changed, egui::Button::new("Discard changes")).tip("Back to the stored preset").clicked() {
                self.discard_brush_changes();
            }
            if ui.add_enabled(changed, egui::Button::new("Store as preset")).tip("Replace the selected preset with these settings (kept after closing)").clicked() {
                self.store_preset();
            }
            if ui.button("New preset").tip("Keep these settings as a new preset").clicked() {
                self.new_preset();
            }
            let (list, i) = self.list();
            if ui.add_enabled(list.len() > 1, egui::Button::new("Delete preset")).clicked() {
                self.delete_preset(i);
            }
            if ui.button("Import...").tip("Add brushes from Fude, Photoshop (.abr) or Krita (.kpp, .bundle) as new presets").clicked() {
                self.actions.push(Action::ImportBrushes);
            }
            if ui.button("Export...").tip("Write the presets the list shows to a file, with their tips and textures").clicked() {
                self.actions.push(Action::ExportBrushes);
            }
            if ui.button("Built-in presets").tip("Add the built-in presets that are missing. Your own stay").clicked() {
                self.add_built_in();
            }
        });
    }
}

/// The brushes on the ring of the pop-up palette: the favourites, or without any the first
/// ones, as many as fit side by side.
pub fn ring(list: &[Brush]) -> Vec<usize> {
    const FIT: usize = 20;
    let any = list.iter().any(|b| b.fav);
    list.iter().enumerate().filter(|(_, b)| b.fav || !any).map(|(i, _)| i).take(FIT).collect()
}

/// Adds what `list` has no preset of the same name for.
pub fn add_missing(list: &mut Vec<Brush>, built_in: Vec<Brush>) -> usize {
    let n = list.len();
    for b in built_in {
        if !list.iter().any(|x| x.name == b.name) {
            list.push(b);
        }
    }
    list.len() - n
}

/// "Name copy", "Name copy 2" and so on.
fn free_name(list: &[Brush], name: &str) -> String {
    let base = match name.rsplit_once(" copy") {
        Some((b, n)) if n.trim().is_empty() || n.trim().parse::<u32>().is_ok() => b,
        _ => name,
    };
    (1..).map(|k| if k == 1 { format!("{base} copy") } else { format!("{base} copy {k}") }).find(|n| !list.iter().any(|b| b.name == *n)).unwrap_or_default()
}

/// Says whether two brushes look the same in the list. Asked for every tile in every frame,
/// so nothing is written out for it.
fn look_key(b: &Brush) -> u64 {
    struct Mix(u64);
    impl Mix {
        fn f(&mut self, v: &[f32]) {
            v.iter().for_each(|v| self.0 = (self.0 ^ v.to_bits() as u64).wrapping_mul(0x0100_0000_01b3).rotate_left(23));
        }
        fn s(&mut self, s: &str) {
            s.bytes().for_each(|c| self.0 = (self.0 ^ c as u64).wrapping_mul(0x0100_0000_01b3));
            self.f(&[s.len() as f32]);
        }
    }
    let mut m = Mix(0xcbf2_9ce4_8422_2325);
    m.f(&[b.size, b.opacity, b.flow, b.hardness, b.spacing, b.roundness, b.angle, b.angle_mode as u8 as f32]);
    m.f(&[b.size_pressure, b.flow_pressure, b.opacity_pressure, b.scatter, b.size_jitter, b.angle_jitter]);
    m.f(&[b.hue_jitter, b.sat_jitter, b.val_jitter, b.bg_jitter]);
    m.f(&[b.tip as f32, b.texture as f32, b.grain, b.grain_scale, b.grain_mode as f32, b.grain_invert as u8 as f32]);
    m.s(&b.tip_file);
    m.s(&b.texture_file);
    let d = &b.dual;
    if d.on {
        m.f(&[1.0, d.tip as f32, d.size, d.hardness, d.roundness, d.angle, d.spacing, d.scatter, d.mode as f32]);
        m.s(&d.tip_file);
    }
    let y = &b.dy;
    m.f(&[y.flip[0] as u8 as f32, y.flip[1] as u8 as f32, y.noise, y.wet, y.hair[0], y.hair[1]]);
    for l in &y.links {
        m.f(&[l.param as u8 as f32, l.sensor as u8 as f32, l.amount, l.span, l.repeat as u8 as f32]);
        l.curve.0.iter().for_each(|p| m.f(p));
    }
    m.0
}

/// Largest picture and text taken from a file.
const MAX_FILE: u64 = 8 << 20;
const MAX_BRUSHES: usize = 5000;

fn export(list: &[&Brush], eraser: bool, path: &Path) -> Result<(), String> {
    let mut text = String::from("fude brushes 1\n");
    let mut files: Vec<&str> = Vec::new();
    for b in list {
        text += if eraser { "E\t" } else { "B\t" };
        text += &b.to_line();
        text.push('\n');
        files.extend([(b.tip == TIP_IMAGE, &b.tip_file), (b.texture == TEX_IMAGE, &b.texture_file), (b.dual.on && b.dual.tip == TIP_IMAGE, &b.dual.tip_file)].iter().filter(|f| f.0 && !f.1.is_empty()).map(|f| f.1.as_str()));
    }
    files.sort_unstable();
    files.dedup();
    let err = |e: std::io::Error| e.to_string();
    // Only a whole file takes the place of an older one.
    let part = path.with_extension("fudebrushes.part");
    let write = || {
        let mut z = ZipWriter::new(std::io::BufWriter::new(std::fs::File::create(&part).map_err(err)?));
        z.add("brushes.txt", text.as_bytes(), true).map_err(err)?;
        for f in files {
            if let Ok(b) = std::fs::read(crate::brush::tips_dir().join(f)) {
                z.add(&format!("tips/{f}"), &b, false).map_err(err)?;
            }
        }
        z.finish().map_err(err)?.flush().map_err(err)
    };
    let done = write().and_then(|_| std::fs::rename(&part, path).map_err(err));
    if done.is_err() {
        let _ = std::fs::remove_file(&part);
    }
    done
}

/// Reads a .fudebrushes file. Its pictures get new names in the folder of tips, so nothing
/// there is ever replaced.
fn import(path: &Path) -> Result<crate::kpp::Import, String> {
    let mut z = ZipReader::open(path)?;
    let text = String::from_utf8_lossy(&z.read("brushes.txt", MAX_FILE)?).into_owned();
    let mut out = crate::kpp::Import::default();
    let mut saved: HashMap<String, Option<String>> = HashMap::new();
    let mut picture = |name: &mut String| {
        let n = saved.len();
        let f = saved.entry(name.clone()).or_insert_with(|| {
            let b = z.read(&format!("tips/{name}"), MAX_FILE).ok()?;
            crate::tips::keep_picture(&b, n).ok()
        });
        *name = f.clone().unwrap_or_default();
        f.is_some()
    };
    for line in text.lines().take(MAX_BRUSHES) {
        let Some((kind @ ("B" | "E"), rest)) = line.split_once('\t') else { continue };
        let Some(mut b) = Brush::from_line(rest) else {
            out.damaged += 1;
            continue;
        };
        if b.tip == TIP_IMAGE && !picture(&mut b.tip_file) {
            out.missing += 1;
            continue;
        }
        if b.texture == TEX_IMAGE && !picture(&mut b.texture_file) {
            b.grain = 0.0;
        }
        if b.dual.on && b.dual.tip == TIP_IMAGE && !picture(&mut b.dual.tip_file) {
            b.dual.on = false;
        }
        if kind == "E" { out.erasers.push(b) } else { out.brushes.push(b) }
    }
    if out.brushes.len() + out.erasers.len() + out.missing + out.damaged == 0 {
        return Err("there are no brushes in it".into());
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::brush::presets;

    #[test]
    fn search_tags_and_favourites_choose_what_is_shown() {
        let mut b = Brush { tags: "Ink, Dry".into(), ..Brush::base("Rough Pen") };
        let mut l = Library::default();
        assert!(l.shows(&b));
        for (find, yes) in [("pen", true), ("PEN rou", true), ("dry", true), ("wet", false), ("  ", true)] {
            l.find = find.into();
            assert_eq!(l.shows(&b), yes, "{find}");
        }
        (l.find, l.only) = (String::new(), Only::Favourites);
        assert!(!l.shows(&b));
        b.fav = true;
        assert!(l.shows(&b));
        l.only = Only::Tag("ink".into());
        assert!(l.shows(&b));
        flip_tag(&mut b.tags, "INK");
        assert!(!l.shows(&b) && b.tags == "Dry");
        flip_tag(&mut b.tags, "a,b\tc");
        assert_eq!(b.tags, "Dry, a b c");
        assert_eq!(all_tags(&[b.clone(), b]), ["a b c", "Dry"]);
    }

    #[test]
    fn copies_get_a_name_of_their_own_and_missing_built_ins_come_back() {
        let mut list = presets();
        assert_eq!(free_name(&list, "Chalk"), "Chalk copy");
        list.push(Brush::base("Chalk copy"));
        assert_eq!(free_name(&list, "Chalk"), "Chalk copy 2");
        assert_eq!(free_name(&list, "Chalk copy"), "Chalk copy 2");
        list.retain(|b| b.name != "Chalk" && b.name != "Marker");
        let n = list.len();
        assert_eq!(add_missing(&mut list, presets()), 2);
        assert_eq!((list.len(), add_missing(&mut list, presets())), (n + 2, 0));
    }

    #[test]
    fn the_picture_follows_every_setting_that_shows() {
        let a = Brush::base("A");
        let k = look_key(&a);
        assert_eq!(k, look_key(&Brush { name: "B".into(), fav: true, tags: "x".into(), ..a.clone() }));
        let mut keys = std::collections::HashSet::from([k]);
        let all = presets();
        assert!(all.iter().all(|b| keys.insert(look_key(b))));
    }

    #[test]
    fn a_brush_file_brings_every_setting_back() {
        let dir = std::env::temp_dir().join(format!("fude-lib-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let f = dir.join("x.fudebrushes");
        let all = presets();
        export(&all.iter().collect::<Vec<_>>(), false, &f).unwrap();
        let got = import(&f).unwrap();
        assert!(got.brushes == all && got.erasers.is_empty());
        std::fs::write(&f, b"not a zip").unwrap();
        assert!(import(&f).is_err());
        // Names that point somewhere else find nothing.
        let mut z = ZipWriter::new(Vec::new());
        let odd = Brush { tip: TIP_IMAGE, tip_file: "../../x.png".into(), ..Brush::base("Odd") };
        z.add("brushes.txt", format!("B\t{}\nB\tbroken\n", odd.to_line()).as_bytes(), true).unwrap();
        std::fs::write(&f, z.finish().unwrap()).unwrap();
        let got = import(&f).unwrap();
        assert_eq!((got.brushes.len(), got.missing, got.damaged), (0, 1, 1));
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
