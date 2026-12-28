//! Keyboard shortcuts that can be changed in the preferences. Every command has an id,
//! a label and default keys; changes are stored as `key.<id>=<keys>` in the settings.

use std::collections::HashMap;

use crate::app::{Action, FilterKind, Tool};
use crate::fx::Kind as F;

#[derive(Clone)]
pub enum Target {
    Act(Action),
    Tool(Tool),
    SwapColors,
    ResetColors,
}

pub struct Cmd {
    pub id: &'static str,
    pub group: &'static str,
    pub label: &'static str,
    /// Default keys in the Photoshop profile, several separated by `|`.
    pub default: &'static str,
    /// Default keys in the Krita profile; "=" means the same as `default`.
    pub krita: &'static str,
    pub target: Target,
}

/// The two sets of default keys. Photoshop is the default.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Profile {
    Photoshop,
    Krita,
}

impl Profile {
    pub fn load(s: &crate::settings::Settings) -> Self {
        if s.text("key_profile") == "krita" { Profile::Krita } else { Profile::Photoshop }
    }

    pub fn key(self) -> &'static str {
        match self {
            Profile::Photoshop => "photoshop",
            Profile::Krita => "krita",
        }
    }
}

impl Cmd {
    pub fn default_for(&self, p: Profile) -> &'static str {
        match p {
            Profile::Krita if self.krita != "=" => self.krita,
            _ => self.default,
        }
    }
}

/// Keys fude keeps for itself: Space pans, R turns the view while held, Esc cancels,
/// Enter confirms, F6 and F10 move between areas, Alt+letter opens a menu.
pub const RESERVED: [&str; 6] = ["Space", "R", "Escape", "Enter", "F6", "F10"];

/// Every command fude has. Each one can be bound to keys and is in the command palette.
/// Photoshop's key where it has one, else Krita's; fude's own where neither has one.
pub fn commands() -> Vec<Cmd> {
    use Action as A;
    use Target::{Act, Tool as T};
    use crate::anim::Cmd as Frame;
    use crate::selcmd::Act as Sel;
    use crate::{canvas::XMode, xformui::Act as Xf};
    use crate::frameops::Edit;
    use crate::timeline::Act as Do;
    use crate::pathui::Cmd as Shape;
    let t = |a| Act(A::Time(a));
    let c = |id, group, label, default, krita, target| Cmd { id, group, label, default, krita, target };
    vec![
        c("new", "File", "New", "Ctrl+N", "=", Act(A::New)),
        c("open", "File", "Open", "Ctrl+O", "=", Act(A::Open)),
        c("save", "File", "Save", "Ctrl+S", "=", Act(A::Save)),
        c("save_as", "File", "Save as", "Ctrl+Shift+S", "=", Act(A::SaveAs)),
        c("place", "File", "Place image as layer", "", "=", Act(A::PlaceImage)),
        c("svg_place", "File", "Place SVG as shapes", "", "=", Act(A::Path(Shape::SvgOpen))),
        c("svg_export", "File", "Export SVG (shapes)", "", "=", Act(A::Path(Shape::SvgSave))),
        c("export_png", "File", "Export PNG", "Ctrl+Alt+Shift+W", "=", Act(A::ExportPng)),
        c("export_jpeg", "File", "Export JPEG", "Ctrl+Alt+Shift+S", "=", Act(A::ExportJpeg)),
        c("export_psd", "File", "Export Photoshop PSD", "", "=", Act(A::ExportPsd)),
        c("export_frames", "File", "Export animation", "", "", Act(A::ExportFrames)),
        c("import_frames", "File", "Import animation", "", "", Act(A::ImportFrames)),
        c("lapse_record", "File", "Start or stop recording the time lapse", "", "", Act(A::LapseRecord)),
        c("lapse_export", "File", "Export time lapse", "", "", Act(A::LapseExport)),
        c("export_ora", "File", "Export OpenRaster ORA", "", "", Act(A::ExportOra)),
        c("export_tiff", "File", "Export TIFF", "", "", Act(A::ExportTiff)),
        c("export_webp", "File", "Export WebP", "", "", Act(A::ExportWebp)),
        c("export_cmyk", "File", "Export for print (CMYK)", "", "", Act(A::Color(crate::color::Cmd::Press))),
        c("close", "File", "Close", "Ctrl+W", "=", Act(A::Close)),
        c("prefs", "File", "Preferences", "Ctrl+K", "=", Act(A::Preferences)),
        c("quit", "File", "Quit", "Ctrl+Q", "=", Act(A::Quit)),
        c("undo", "Edit", "Undo", "Ctrl+Z", "=", Act(A::Undo)),
        c("redo", "Edit", "Redo", "Ctrl+Shift+Z", "=", Act(A::Redo)),
        c("cut", "Edit", "Cut", "Ctrl+X", "=", Act(A::Cut)),
        c("copy", "Edit", "Copy", "Ctrl+C", "=", Act(A::Copy)),
        c("copy_merged", "Edit", "Copy merged", "Ctrl+Shift+C", "=", Act(A::CopyMerged)),
        c("paste", "Edit", "Paste", "Ctrl+V", "=", Act(A::Paste)),
        c("transform", "Edit", "Free transform", "Ctrl+T", "=", Act(A::Transform)),
        c("xf_again", "Edit", "Transform again", "Ctrl+Shift+T", "=", Act(A::Xf(Xf::Again))),
        c("xf_again_copy", "Edit", "Transform again on a copy", "Ctrl+Alt+Shift+T", "=", Act(A::Xf(Xf::AgainCopy))),
        c("xf_perspective", "Edit", "Perspective transform", "", "=", Act(A::Xf(Xf::Begin(XMode::Perspective)))),
        c("xf_warp", "Edit", "Warp transform", "", "=", Act(A::Xf(Xf::Begin(XMode::Warp)))),
        c("xf_mesh", "Edit", "Mesh transform", "", "=", Act(A::Xf(Xf::Begin(XMode::Mesh)))),
        c("xf_cage", "Edit", "Cage transform", "", "=", Act(A::Xf(Xf::Begin(XMode::Cage)))),
        c("xf_puppet", "Edit", "Puppet transform", "", "=", Act(A::Xf(Xf::Begin(XMode::Puppet)))),
        c("clear", "Edit", "Clear", "Delete|Backspace", "Delete", Act(A::ClearLayer)),
        c("fill", "Edit", "Fill with foreground colour", "Alt+Delete|Alt+Backspace", "Shift+Backspace", Act(A::FillFg)),
        c("content_fill", "Edit", "Content-aware fill", "Shift+F5", "=", Act(A::ContentFill)),
        c("fill_bg", "Edit", "Fill with background colour", "Ctrl+Delete|Ctrl+Backspace", "Backspace", Act(A::FillBg)),
        c("def_pattern", "Edit", "Define pattern", "", "=", Act(A::DefinePattern)),
        c("assign_profile", "Edit", "Assign colour profile", "", "=", Act(A::Color(crate::color::Cmd::Assign))),
        c("convert_profile", "Edit", "Convert to colour profile", "", "=", Act(A::Color(crate::color::Cmd::Convert))),
        c("new_layer", "Layer", "New layer", "Ctrl+Shift+N", "Insert", Act(A::NewLayer)),
        c("adj_levels", "Layer", "New adjustment layer: Levels", "", "=", Act(A::NewAdjust(0))),
        c("adj_curves", "Layer", "New adjustment layer: Curves", "", "=", Act(A::NewAdjust(1))),
        c("adj_huesat", "Layer", "New adjustment layer: Hue / Saturation", "", "=", Act(A::NewAdjust(2))),
        c("adj_bright", "Layer", "New adjustment layer: Brightness / Contrast", "", "=", Act(A::NewAdjust(3))),
        c("adj_invert", "Layer", "New adjustment layer: Invert", "", "=", Act(A::NewAdjust(4))),
        c("adj_posterize", "Layer", "New adjustment layer: Posterize", "", "=", Act(A::NewAdjust(5))),
        c("adj_gradient", "Layer", "New adjustment layer: Gradient map", "", "=", Act(A::NewAdjust(6))),
        c("adj_bw", "Layer", "New adjustment layer: Black and white", "", "=", Act(A::NewAdjust(7))),
        c("adj_balance", "Layer", "New adjustment layer: Colour balance", "", "=", Act(A::NewAdjust(8))),
        c("adj_photo", "Layer", "New adjustment layer: Photo filter", "", "=", Act(A::NewAdjust(9))),
        c("adj_threshold", "Layer", "New adjustment layer: Threshold", "", "=", Act(A::NewAdjust(10))),
        c("adj_exposure", "Layer", "New adjustment layer: Exposure", "", "=", Act(A::NewAdjust(11))),
        c("adj_vibrance", "Layer", "New adjustment layer: Vibrance", "", "=", Act(A::NewAdjust(12))),
        c("adj_mixer", "Layer", "New adjustment layer: Channel mixer", "", "=", Act(A::NewAdjust(13))),
        c("adj_selective", "Layer", "New adjustment layer: Selective colour", "", "=", Act(A::NewAdjust(14))),
        c("adj_lookup", "Layer", "New adjustment layer: Colour lookup", "", "=", Act(A::NewAdjust(15))),
        c("adj_blur", "Layer", "New adjustment layer: Gaussian blur", "", "=", Act(A::NewAdjust(16))),
        c("adj_unsharp", "Layer", "New adjustment layer: Unsharp mask", "", "=", Act(A::NewAdjust(17))),
        c("adj_high_pass", "Layer", "New adjustment layer: High pass", "", "=", Act(A::NewAdjust(18))),
        c("adj_edit", "Layer", "Adjustment layer settings", "", "=", Act(A::EditAdjust)),
        c("fill_color", "Layer", "New fill layer: Colour", "", "=", Act(A::NewFill(0))),
        c("fill_gradient", "Layer", "New fill layer: Gradient", "", "=", Act(A::NewFill(1))),
        c("fill_pattern", "Layer", "New fill layer: Pattern", "", "=", Act(A::NewFill(2))),
        c("fill_edit", "Layer", "Fill layer settings", "", "=", Act(A::EditFill)),
        c("file_place", "Layer", "Place image as file layer", "", "=", Act(A::PlaceFile)),
        c("file_open", "Layer", "File layer: open the file", "", "=", Act(A::OpenFile)),
        c("file_reload", "Layer", "File layer: load again", "", "=", Act(A::ReloadFile)),
        c("file_relink", "Layer", "File layer: choose another file", "", "=", Act(A::RelinkFile)),
        c("object_make", "Layer", "Convert layers to an object", "", "=", Act(A::Object(crate::object::Cmd::Make))),
        c("object_edit", "Layer", "Object: edit contents", "", "=", Act(A::Object(crate::object::Cmd::Edit))),
        c("object_done", "Layer", "Object: keep the changes and close", "", "=", Act(A::Object(crate::object::Cmd::Done(true)))),
        c("object_discard", "Layer", "Object: close without the changes", "", "=", Act(A::Object(crate::object::Cmd::Done(false)))),
        c("object_replace", "Layer", "Object: replace contents", "", "=", Act(A::Object(crate::object::Cmd::Replace))),
        c("object_export", "Layer", "Object: export contents", "", "=", Act(A::Object(crate::object::Cmd::Export))),
        c("object_split", "Layer", "Object: separate from its copies", "", "=", Act(A::Object(crate::object::Cmd::Split))),
        c("object_place", "Layer", "Place image or document as object", "", "=", Act(A::Object(crate::object::Cmd::Place))),
        c("raster_layer", "Layer", "Rasterize layer", "", "=", Act(A::RasterizeLayer)),
        c("path_sel", "Layer", "Path to selection", "Ctrl+Enter", "", Act(A::Path(Shape::ToSelection))),
        c("sel_path", "Layer", "Selection to path", "", "=", Act(A::Path(Shape::FromSelection))),
        c("path_stroke", "Layer", "Draw along path with brush", "", "=", Act(A::Path(Shape::Stroke))),
        c("path_fill", "Layer", "Fill path", "", "=", Act(A::Path(Shape::Fill))),
        c("path_round", "Layer", "Round corners of a shape", "", "=", Act(A::Path(Shape::RoundCorners))),
        c("shape_unite", "Layer", "Unite shapes", "", "=", Act(A::Path(Shape::Join(0)))),
        c("shape_subtract", "Layer", "Subtract shapes", "", "=", Act(A::Path(Shape::Join(1)))),
        c("shape_intersect", "Layer", "Intersect shapes", "", "=", Act(A::Path(Shape::Join(2)))),
        c("shape_exclude", "Layer", "Exclude overlapping shapes", "", "=", Act(A::Path(Shape::Join(3)))),
        c("to_shapes", "Layer", "Text or lines to shapes", "", "=", Act(A::Path(Shape::ToShapes))),
        c("point_turn", "Layer", "Path point: corner or curve", "", "=", Act(A::Path(Shape::TurnPoint))),
        c("point_delete", "Layer", "Delete path point", "", "=", Act(A::Path(Shape::DeletePoint))),
        c("balloon_oval", "Layer", "Speech balloon: Oval", "", "=", Act(A::Path(Shape::Balloon(0)))),
        c("balloon_round", "Layer", "Speech balloon: Rounded box", "", "=", Act(A::Path(Shape::Balloon(1)))),
        c("balloon_box", "Layer", "Speech balloon: Box", "", "=", Act(A::Path(Shape::Balloon(2)))),
        c("balloon_thought", "Layer", "Speech balloon: Thought", "", "=", Act(A::Path(Shape::Balloon(3)))),
        c("balloon_shout", "Layer", "Speech balloon: Shout", "", "=", Act(A::Path(Shape::Balloon(4)))),
        c("focus_lines", "Layer", "Focus lines", "", "=", Act(A::Path(Shape::Rays(false)))),
        c("speed_lines", "Layer", "Speed lines", "", "=", Act(A::Path(Shape::Rays(true)))),
        c("edit_lines", "Layer", "Settings of focus or speed lines", "", "=", Act(A::Path(Shape::EditRays))),
        c("fill_tone", "Layer", "New fill layer: Screentone", "", "=", Act(A::Path(Shape::Tone))),
        c("panel_grid", "Layer", "Panel grid", "", "=", Act(A::Path(Shape::Panels))),
        c("style", "Layer", "Layer style", "", "=", Act(A::StyleDialog)),
        c("style_copy", "Layer", "Copy layer style", "", "=", Act(A::CopyStyle)),
        c("style_paste", "Layer", "Paste layer style", "", "=", Act(A::PasteStyle)),
        c("style_clear", "Layer", "Clear layer style", "", "=", Act(A::ClearStyle)),
        c("style_toggle", "Layer", "Show or hide layer style", "", "=", Act(A::ToggleStyle)),
        c("style_raster", "Layer", "Rasterize layer style", "", "=", Act(A::RasterizeStyle)),
        c("duplicate", "Layer", "Duplicate layer", "Ctrl+J", "=", Act(A::DuplicateLayer)),
        c("delete_layer", "Layer", "Delete layer", "Shift+Delete", "=", Act(A::DeleteLayer)),
        c("merge_down", "Layer", "Merge down", "Ctrl+E", "=", Act(A::MergeDown)),
        c("merge_visible", "Layer", "Merge visible", "Ctrl+Shift+E", "", Act(A::MergeVisible)),
        c("flatten", "Layer", "Flatten image", "", "Ctrl+Shift+E", Act(A::FlattenImage)),
        c("group", "Layer", "Group", "Ctrl+G", "=", Act(A::GroupLayer)),
        c("ungroup", "Layer", "Ungroup", "Ctrl+Shift+G", "Ctrl+Alt+G", Act(A::Ungroup)),
        c("clip", "Layer", "Clipping mask", "Ctrl+Alt+G", "Ctrl+Shift+G", Act(A::ToggleClip)),
        c("layer_up", "Layer", "Move layer up", "Ctrl+]", "Ctrl+PageUp", Act(A::MoveLayerUp)),
        c("layer_down", "Layer", "Move layer down", "Ctrl+[", "Ctrl+PageDown", Act(A::MoveLayerDown)),
        c("layer_above", "Layer", "Select layer above", "Alt+]", "PageUp", Act(A::StepLayer(true))),
        c("layer_below", "Layer", "Select layer below", "Alt+[", "PageDown", Act(A::StepLayer(false))),
        c("pick_layers", "Layer", "Select all layers", "Ctrl+Alt+A", "=", Act(A::PickLayers)),
        c("flip_layer_h", "Layer", "Flip layer horizontally", "", "=", Act(A::FlipLayerH)),
        c("flip_layer_v", "Layer", "Flip layer vertically", "", "=", Act(A::FlipLayerV)),
        c("add_mask", "Layer", "Add layer mask", "", "=", Act(A::AddMask)),
        c("delete_mask", "Layer", "Delete layer mask", "", "=", Act(A::DeleteMask)),
        c("apply_mask", "Layer", "Apply layer mask", "", "=", Act(A::ApplyMask)),
        c("invert_mask", "Layer", "Invert layer mask", "", "=", Act(A::InvertMask)),
        c("image_size", "Image", "Image size", "Ctrl+Alt+I", "=", Act(A::ImageSizeDialog)),
        c("canvas_size", "Image", "Canvas size", "Ctrl+Alt+C", "=", Act(A::CanvasSizeDialog)),
        c("crop", "Image", "Crop to selection", "", "=", Act(A::CropToSelection)),
        c("crop_content", "Image", "Crop to content", "", "=", Act(A::CropToContent)),
        c("seam_scale", "Image", "Content-aware scale", "Ctrl+Alt+Shift+C", "=", Act(A::SeamScale)),
        c("rot_cw", "Image", "Rotate image 90\u{b0} clockwise", "", "=", Act(A::Reorient(1))),
        c("rot_ccw", "Image", "Rotate image 90\u{b0} counter-clockwise", "", "=", Act(A::Reorient(3))),
        c("rot_180", "Image", "Rotate image 180\u{b0}", "", "=", Act(A::Reorient(2))),
        c("flip_h", "Image", "Flip image horizontally", "", "=", Act(A::Reorient(4))),
        c("flip_v", "Image", "Flip image vertically", "", "=", Act(A::Reorient(5))),
        c("depth_8", "Image", "Convert to 8 bit", "", "=", Act(A::Color(crate::color::Cmd::Depth(crate::depth::Depth::U8)))),
        c("depth_16", "Image", "Convert to 16 bit", "", "=", Act(A::Color(crate::color::Cmd::Depth(crate::depth::Depth::U16)))),
        c("depth_32", "Image", "Convert to 32 bit float", "", "=", Act(A::Color(crate::color::Cmd::Depth(crate::depth::Depth::F32)))),
        c("levels", "Image", "Levels", "Ctrl+L", "=", Act(A::LevelsDialog)),
        c("colour_balance", "Image", "Colour balance", "Ctrl+B", "=", Act(A::Tint(8))),
        c("photo_filter", "Image", "Photo filter", "", "=", Act(A::Tint(9))),
        c("auto_tone", "Image", "Auto tone", "Ctrl+Shift+L", "=", Act(A::AutoLevels(0))),
        c("auto_contrast", "Image", "Auto contrast", "Ctrl+Alt+Shift+L", "=", Act(A::AutoLevels(1))),
        c("auto_colour", "Image", "Auto colour", "Ctrl+Shift+B", "=", Act(A::AutoLevels(2))),
        c("black_white", "Image", "Black and white mix", "Ctrl+Alt+Shift+B", "=", Act(A::Tint(7))),
        c("threshold", "Image", "Threshold", "", "=", Act(A::Tint(10))),
        c("exposure", "Image", "Exposure", "", "=", Act(A::Tint(11))),
        c("vibrance", "Image", "Vibrance", "", "=", Act(A::Tint(12))),
        c("channel_mixer", "Image", "Channel mixer", "", "=", Act(A::Tint(13))),
        c("selective_colour", "Image", "Selective colour", "", "=", Act(A::Tint(14))),
        c("colour_lookup", "Image", "Colour lookup", "", "=", Act(A::Tint(15))),
        c("curves", "Image", "Curves", "Ctrl+M", "=", Act(A::CurvesDialog)),
        c("huesat", "Image", "Hue / saturation", "Ctrl+U", "=", Act(A::Tint(2))),
        c("brightness", "Image", "Brightness / contrast", "", "=", Act(A::Filter(FilterKind::BrightContrast))),
        c("posterize", "Image", "Posterize", "", "=", Act(A::Filter(FilterKind::Posterize))),
        c("invert", "Image", "Invert", "Ctrl+I", "=", Act(A::Invert)),
        c("desaturate", "Image", "Desaturate", "Ctrl+Shift+U", "=", Act(A::Desaturate)),
        c("gradient_map", "Image", "Gradient map", "", "=", Act(A::Filter(FilterKind::GradientMap))),
        c("liquify", "Image", "Liquify", "Ctrl+Shift+X", "=", Act(A::Liquify)),
        c("import_abr", "File", "Import brushes", "", "=", Act(A::ImportBrushes)),
        c("export_brushes", "File", "Export the brushes in the list", "", "=", Act(A::ExportBrushes)),
        c("last_filter", "Filter", "Last filter again", "Ctrl+Alt+F", "Ctrl+F", Act(A::LastFilter)),
        c("fade", "Filter", "Fade the last filter", "Ctrl+Shift+F", "", Act(A::Fade)),
        c("blur", "Filter", "Gaussian blur", "", "=", Act(A::Filter(FilterKind::Fx(F::Blur)))),
        c("motion_blur", "Filter", "Motion blur", "", "=", Act(A::Filter(FilterKind::Fx(F::Motion)))),
        c("spin_blur", "Filter", "Spin blur", "", "=", Act(A::Filter(FilterKind::Fx(F::Spin)))),
        c("zoom_blur", "Filter", "Zoom blur", "", "=", Act(A::Filter(FilterKind::Fx(F::Zoom)))),
        c("lens_blur", "Filter", "Lens blur", "", "=", Act(A::Filter(FilterKind::Fx(F::Lens)))),
        c("surface_blur", "Filter", "Surface blur", "", "=", Act(A::Filter(FilterKind::Fx(F::Surface)))),
        c("sharpen", "Filter", "Sharpen", "", "=", Act(A::Filter(FilterKind::Fx(F::Sharpen)))),
        c("unsharp", "Filter", "Unsharp mask", "", "=", Act(A::Filter(FilterKind::Fx(F::Unsharp)))),
        c("high_pass", "Filter", "High pass", "", "=", Act(A::Filter(FilterKind::Fx(F::HighPass)))),
        c("median", "Filter", "Median", "", "=", Act(A::Filter(FilterKind::Fx(F::Median)))),
        c("dust", "Filter", "Dust and scratches", "", "=", Act(A::Filter(FilterKind::Fx(F::Dust)))),
        c("reduce_noise", "Filter", "Reduce noise", "", "=", Act(A::Filter(FilterKind::Fx(F::Denoise)))),
        c("noise", "Filter", "Add noise", "", "=", Act(A::Filter(FilterKind::Fx(F::Noise)))),
        c("find_edges", "Filter", "Find edges", "", "=", Act(A::Filter(FilterKind::Fx(F::Edges)))),
        c("emboss", "Filter", "Emboss", "", "=", Act(A::Filter(FilterKind::Fx(F::Emboss)))),
        c("oil_paint", "Filter", "Oil paint", "", "=", Act(A::Filter(FilterKind::Fx(F::Oil)))),
        c("halftone", "Filter", "Halftone", "", "=", Act(A::Filter(FilterKind::Fx(F::Halftone)))),
        c("pixelate", "Filter", "Pixelate", "", "=", Act(A::Filter(FilterKind::Fx(F::Pixelate)))),
        c("glow", "Filter", "Glow", "", "=", Act(A::Filter(FilterKind::Fx(F::Glow)))),
        c("vignette", "Filter", "Vignette", "", "=", Act(A::Filter(FilterKind::Fx(F::Vignette)))),
        c("clouds", "Filter", "Clouds", "", "=", Act(A::Filter(FilterKind::Fx(F::Clouds)))),
        c("lens_correction", "Filter", "Lens correction", "", "=", Act(A::Filter(FilterKind::Fx(F::Undistort)))),
        c("fringe", "Filter", "Colour fringes", "", "=", Act(A::Filter(FilterKind::Fx(F::Fringe)))),
        c("waves", "Filter", "Waves", "", "=", Act(A::Filter(FilterKind::Fx(F::Ripple)))),
        c("twirl", "Filter", "Twirl", "", "=", Act(A::Filter(FilterKind::Fx(F::Twirl)))),
        c("sphere", "Filter", "Sphere", "", "=", Act(A::Filter(FilterKind::Fx(F::Sphere)))),
        c("polar", "Filter", "Polar coordinates", "", "=", Act(A::Filter(FilterKind::Fx(F::Polar)))),
        c("displace", "Filter", "Displace", "", "=", Act(A::Filter(FilterKind::Fx(F::Displace)))),
        c("offset", "Filter", "Offset", "", "=", Act(A::Filter(FilterKind::Fx(F::Offset)))),
        c("line_art", "Filter", "White to transparent", "", "=", Act(A::Filter(FilterKind::Fx(F::LineArt)))),
        c("shadows_highlights", "Filter", "Shadows / Highlights", "", "=", Act(A::Filter(FilterKind::Fx(F::Tones)))),
        c("select_all", "Select", "Select all", "Ctrl+A", "=", Act(A::SelectAll)),
        c("deselect", "Select", "Deselect", "Ctrl+D", "Ctrl+Shift+A", Act(A::Deselect)),
        c("invert_sel", "Select", "Invert selection", "Ctrl+Shift+I", "=", Act(A::InvertSel)),
        c("quick_mask", "Select", "Quick mask", "Q", "=", Act(A::QuickMask)),
        c("layer_pixels", "Select", "Layer pixels", "", "=", Act(A::SelectLayerPixels)),
        c("colour_range", "Select", "Colour range", "", "=", Act(A::ColourRange)),
        c("grow", "Select", "Grow selection", "", "=", Act(A::SelModifyDialog(0))),
        c("shrink", "Select", "Shrink selection", "", "=", Act(A::SelModifyDialog(1))),
        c("feather", "Select", "Feather selection", "Shift+F6", "=", Act(A::SelModifyDialog(2))),
        c("sel_smooth", "Select", "Smooth selection", "", "=", Act(A::SelModifyDialog(crate::selcmd::SMOOTH))),
        c("sel_border", "Select", "Selection border", "", "=", Act(A::SelModifyDialog(crate::selcmd::BORDER))),
        c("sel_refine", "Select", "Refine edge", "Ctrl+Alt+R", "=", Act(A::Sel(Sel::Refine))),
        c("sel_by_colour", "Select", "Grow selection by colour", "", "=", Act(A::Sel(Sel::Colours { touching: true }))),
        c("sel_similar", "Select", "Similar colours", "", "=", Act(A::Sel(Sel::Colours { touching: false }))),
        c("sel_transform", "Select", "Transform selection", "", "=", Act(A::Sel(Sel::Transform))),
        c("sel_mask", "Select", "Selection from layer mask", "", "=", Act(A::Sel(Sel::FromMask))),
        c("sel_saved", "Select", "Saved selections", "", "=", Act(A::Sel(Sel::Saved))),
        c("fit", "View", "Fit to window", "Ctrl+0", "2", Act(A::Fit)),
        c("actual", "View", "Actual pixels", "Ctrl+1", "1|Ctrl+0", Act(A::ActualSize)),
        c("zoom_in", "View", "Zoom in", "Ctrl+Plus|Ctrl+=", "=", Act(A::ZoomIn)),
        c("zoom_out", "View", "Zoom out", "Ctrl+-", "=", Act(A::ZoomOut)),
        c("rot_left", "View", "Rotate view left", "Alt+Left", "4|Ctrl+[", Act(A::RotateBy(-15.0))),
        c("rot_right", "View", "Rotate view right", "Alt+Right", "6|Ctrl+]", Act(A::RotateBy(15.0))),
        c("rot_reset", "View", "Reset rotation", "Shift+R", "5", Act(A::ResetRotation)),
        c("mirror", "View", "Mirror view", "F", "M", Act(A::FlipView)),
        c("toggle_ui", "View", "Hide all panels", "Tab", "=", Act(A::ToggleUi)),
        c("focus", "View", "Focus mode", "F11", "Ctrl+Shift+F|F11", Act(A::FocusMode)),
        c("palette", "View", "Command palette", "Ctrl+Shift+P|Ctrl+F", "Ctrl+Enter|Ctrl+Shift+P", Act(A::CommandPalette)),
        c("dock", "View", "Show or hide the dock", "Ctrl+Shift+D", "=", Act(A::ToggleDock)),
        c("grid", "View", "Show grid", "Ctrl+'", "Ctrl+Shift+'", Act(A::ToggleGrid)),
        c("guides", "View", "Show guides", "Ctrl+;", "=", Act(A::ToggleGuides)),
        c("proof_setup", "View", "Proof setup", "", "=", Act(A::Color(crate::color::Cmd::ProofSetup))),
        c("proof", "View", "Proof colours", "Ctrl+Y", "=", Act(A::Color(crate::color::Cmd::Proof))),
        c("gamut", "View", "Gamut warning", "Ctrl+Shift+Y", "=", Act(A::Color(crate::color::Cmd::Gamut))),
        c("monitor_colors", "View", "Monitor colours", "", "=", Act(A::Color(crate::color::Cmd::Monitor))),
        c("rulers", "View", "Show rulers", "Ctrl+R", "", Act(A::ToggleRulers)),
        c("clear_guides", "View", "Clear guides", "", "=", Act(A::ClearGuides)),
        c("navigator", "View", "Navigator", "", "=", Act(A::ToggleNavigator)),
        c("split_view", "View", "Second view", "", "=", Act(A::SplitView)),
        c("pixel_grid", "View", "Pixel grid", "", "=", Act(A::PixelGrid)),
        c("pixel_mode", "Brush", "Pixel art mode", "", "=", Act(A::PixelMode)),
        c("reference", "View", "Reference image", "", "=", Act(A::OpenReference)),
        c("persp_off", "View", "Perspective guide off", "", "=", Act(A::Perspective(0))),
        c("persp_1", "View", "Perspective guide, one point", "", "=", Act(A::Perspective(1))),
        c("persp_2", "View", "Perspective guide, two point", "", "=", Act(A::Perspective(2))),
        c("persp_3", "View", "Perspective guide, three point", "", "=", Act(A::Perspective(3))),
        c("assist_ruler", "View", "Assistant: ruler", "", "=", Act(A::AddAssist(crate::assist::Kind::Ruler))),
        c("assist_parallel", "View", "Assistant: parallel lines", "", "=", Act(A::AddAssist(crate::assist::Kind::Parallel))),
        c("assist_ellipse", "View", "Assistant: ellipse", "", "=", Act(A::AddAssist(crate::assist::Kind::Ellipse))),
        c("assist_concentric", "View", "Assistant: concentric ellipses", "", "=", Act(A::AddAssist(crate::assist::Kind::Concentric))),
        c("assist_curve", "View", "Assistant: curve", "", "=", Act(A::AddAssist(crate::assist::Kind::Curve))),
        c("assist_clear", "View", "Remove assistants", "", "=", Act(A::ClearAssists)),
        c("tile_mode", "View", "Tile mode", "", "W", Act(A::TileMode)),
        c("theme_dark", "View", "Dark theme", "", "=", Act(A::Theme(Some(false)))),
        c("theme_light", "View", "Light theme", "", "=", Act(A::Theme(Some(true)))),
        c("theme_system", "View", "Theme like Windows", "", "=", Act(A::Theme(None))),
        c("ws_painting", "View", "Workspace: Painting", "", "=", Act(A::Workspace("Painting".into()))),
        c("ws_editing", "View", "Workspace: Editing", "", "=", Act(A::Workspace("Editing".into()))),
        c("ws_save", "View", "Save workspace as", "", "=", Act(A::SaveWorkspaceDialog)),
        c("t_brush", "Tools", "Brush", "B", "=", T(Tool::Brush)),
        c("t_eraser", "Tools", "Eraser", "E", "=", T(Tool::Eraser)),
        c("t_clone", "Tools", "Clone stamp", "S", "", T(Tool::Clone)),
        c("t_heal", "Tools", "Healing brush", "J", "", T(Tool::Heal)),
        c("t_tone", "Tools", "Dodge, burn, sponge", "O", "", T(Tool::Tone)),
        c("t_fill", "Tools", "Fill", "G", "F", T(Tool::Fill)),
        c("t_gradient", "Tools", "Gradient", "Shift+G", "G", T(Tool::Gradient)),
        c("t_picker", "Tools", "Eyedropper", "I", "P", T(Tool::Picker)),
        c("t_move", "Tools", "Move", "V", "T", T(Tool::Move)),
        c("t_rect", "Tools", "Rectangle select", "M", "Ctrl+R", T(Tool::RectSel)),
        c("t_ellipse", "Tools", "Ellipse select", "Shift+M", "J", T(Tool::EllipseSel)),
        c("t_lasso", "Tools", "Lasso", "L", "=", T(Tool::Lasso)),
        c("t_poly_lasso", "Tools", "Polygon lasso", "", "=", T(Tool::PolyLasso)),
        c("t_mag_lasso", "Tools", "Magnetic lasso", "", "=", T(Tool::MagLasso)),
        c("t_sel_brush", "Tools", "Selection brush", "", "=", T(Tool::SelBrush)),
        c("t_lasso_fill", "Tools", "Lasso fill", "Shift+L", "=", T(Tool::LassoFill)),
        c("t_wand", "Tools", "Magic wand", "W", "", T(Tool::Wand)),
        c("t_crop", "Tools", "Crop", "C", "=", T(Tool::Crop)),
        c("t_shape", "Tools", "Line and shapes", "U", "=", T(Tool::Shape)),
        c("t_path", "Tools", "Path", "P", "", T(Tool::Path)),
        c("t_text", "Tools", "Text", "T", "", T(Tool::Text)),
        c("t_panel", "Tools", "Comic panels", "", "=", T(Tool::Panel)),
        c("t_hand", "Tools", "Hand", "H", "=", T(Tool::Hand)),
        c("t_zoom", "Tools", "Zoom", "Z", "=", T(Tool::Zoom)),
        c("swap", "Colour", "Swap colours", "X", "=", Target::SwapColors),
        c("reset", "Colour", "Black and white", "D", "=", Target::ResetColors),
        c("last_brush", "Brush", "Last brush", "", "/", Act(A::LastBrush)),
        c("discard_brush", "Brush", "Discard changes to the brush", "", "=", Act(A::DiscardBrush)),
        c("store_brush", "Brush", "Store as preset", "", "=", Act(A::StoreBrush)),
        c("new_brush", "Brush", "New preset", "", "=", Act(A::NewBrush)),
        c("built_in_brushes", "Brush", "Add the built-in presets that are missing", "", "=", Act(A::BuiltInBrushes)),
        c("tip", "Brush", "Define brush tip from selection", "", "=", Act(A::DefineTip)),
        c("texture", "Brush", "Define paper texture from selection", "", "=", Act(A::DefineTexture)),
        c("save_palette", "Colour", "Save palette", "", "=", Act(A::SavePalette)),
        c("import_palette", "Colour", "Import palette", "", "=", Act(A::ImportPalette)),
        c("export_palette", "Colour", "Export palette", "", "=", Act(A::ExportPalette)),
        c("picture_palette", "Colour", "Palette from this picture", "", "=", Act(A::PaletteFromPicture)),
        c("gradients", "Colour", "Edit gradients", "", "=", Act(A::EditGradient)),
        c("import_gradients", "Colour", "Import gradients", "", "=", Act(A::ImportGradients)),
        c("sym_radial", "Brush", "Radial symmetry", "", "=", Act(A::RadialSym)),
        c("sym_centre", "Brush", "Move the symmetry centre", "", "=", Act(A::SymCenter)),
        c("smaller", "Brush", "Brush smaller", "[", "=", Act(A::BrushSize(false))),
        c("bigger", "Brush", "Brush bigger", "]", "=", Act(A::BrushSize(true))),
        c("softer", "Brush", "Brush softer", "Shift+[", "=", Act(A::BrushHardness(false))),
        c("harder", "Brush", "Brush harder", "Shift+]", "=", Act(A::BrushHardness(true))),
        c("opacity_down", "Brush", "Less opacity", "", "I", Act(A::OpacityStep(false))),
        c("opacity_up", "Brush", "More opacity", "", "O", Act(A::OpacityStep(true))),
        c("opacity_10", "Brush", "Opacity 10%", "1", "", Act(A::Opacity(1))),
        c("opacity_20", "Brush", "Opacity 20%", "2", "", Act(A::Opacity(2))),
        c("opacity_30", "Brush", "Opacity 30%", "3", "", Act(A::Opacity(3))),
        c("opacity_40", "Brush", "Opacity 40%", "4", "", Act(A::Opacity(4))),
        c("opacity_50", "Brush", "Opacity 50%", "5", "", Act(A::Opacity(5))),
        c("opacity_60", "Brush", "Opacity 60%", "6", "", Act(A::Opacity(6))),
        c("opacity_70", "Brush", "Opacity 70%", "7", "", Act(A::Opacity(7))),
        c("opacity_80", "Brush", "Opacity 80%", "8", "", Act(A::Opacity(8))),
        c("opacity_90", "Brush", "Opacity 90%", "9", "", Act(A::Opacity(9))),
        c("opacity_100", "Brush", "Opacity 100%", "0", "", Act(A::Opacity(10))),
        c("timeline", "Animation", "Show or hide the timeline", "F9", "=", t(Do::Show)),
        c("anim_play", "Animation", "Play or stop the animation", "K", "=", t(Do::Play)),
        c("anim_next", "Animation", "Next frame", "Right", "=", t(Do::Step(true))),
        c("anim_prev", "Animation", "Previous frame", "Left", "=", t(Do::Step(false))),
        c("anim_next_key", "Animation", "Next drawing", "Shift+Right", "=", t(Do::Drawing(true))),
        c("anim_prev_key", "Animation", "Previous drawing", "Shift+Left", "=", t(Do::Drawing(false))),
        c("anim_first", "Animation", "First frame", "Home", "=", t(Do::First)),
        c("anim_last", "Animation", "Last frame", "End", "=", t(Do::Last)),
        c("anim_loop", "Animation", "Play in a loop", "", "=", t(Do::Loop)),
        c("anim_new", "Animation", "New frame", "F7", "=", t(Do::Cmd(Frame::New))),
        c("anim_dup", "Animation", "Duplicate frame", "F8", "=", t(Do::Cmd(Frame::Duplicate))),
        c("anim_delete", "Animation", "Delete frame", "Shift+F7", "=", t(Do::Cmd(Frame::Delete))),
        c("anim_longer", "Animation", "Hold frame longer", "F5", "=", t(Do::Cmd(Frame::Hold(true)))),
        c("anim_shorter", "Animation", "Hold frame shorter", "Ctrl+F5", "=", t(Do::Cmd(Frame::Hold(false)))),
        c("anim_earlier", "Animation", "Move frame earlier", "Ctrl+Shift+Left", "=", t(Do::Cmd(Frame::Swap(false)))),
        c("anim_later", "Animation", "Move frame later", "Ctrl+Shift+Right", "=", t(Do::Cmd(Frame::Swap(true)))),
        c("anim_onion", "Animation", "Onion skin of the layer", "Shift+F9", "=", t(Do::Onion)),
        c("anim_layer", "Animation", "Animate the layer, or stop animating it", "", "=", t(Do::Cmd(Frame::Animate))),
        c("anim_mask", "Animation", "Animate the mask, or stop animating it", "", "=", t(Do::Cmd(Frame::AnimateMask))),
        c("anim_copy", "Animation", "Copy frames", "", "=", t(Do::Copy)),
        c("anim_cut", "Animation", "Cut frames", "", "=", t(Do::Cut)),
        c("anim_paste", "Animation", "Paste frames", "", "=", t(Do::Paste)),
        c("anim_pick_row", "Animation", "Select all frames of the layer", "", "=", t(Do::PickAll(false))),
        c("anim_pick_all", "Animation", "Select all frames", "", "=", t(Do::PickAll(true))),
        c("anim_reverse", "Animation", "Reverse the selected frames", "", "=", t(Do::Edit(Edit::Reverse))),
        c("anim_sel_delete", "Animation", "Delete the selected frames", "", "=", t(Do::Edit(Edit::Delete(false)))),
        c("anim_sel_close", "Animation", "Delete the selected frames and close the gap", "", "=", t(Do::Edit(Edit::Delete(true)))),
        c("anim_sel_left", "Animation", "Move the selected frames to the left", "", "=", t(Do::Edit(Edit::Move(-1)))),
        c("anim_sel_right", "Animation", "Move the selected frames to the right", "", "=", t(Do::Edit(Edit::Move(1)))),
        c("anim_sel_longer", "Animation", "Hold the selected frames longer", "", "=", t(Do::Edit(Edit::HoldBy(1)))),
        c("anim_sel_shorter", "Animation", "Hold the selected frames shorter", "", "=", t(Do::Edit(Edit::HoldBy(-1)))),
        c("anim_name", "Animation", "Name frames", "", "=", t(Do::Name)),
        c("anim_lit", "Animation", "Light table for the selected frames", "", "=", t(Do::Edit(Edit::Lit))),
        c("anim_keyframe", "Animation", "Keyframe for motion, or take it away", "", "=", t(Do::Keyframe)),
        c("anim_motion", "Animation", "Show motion, or layers as they were painted", "", "=", t(Do::ShowMotion)),
        c("anim_camera", "Animation", "Add or delete the camera", "", "=", t(Do::Camera)),
        c("anim_sound", "Animation", "Sound file", "", "=", t(Do::Sound)),
        c("anim_mute", "Animation", "Mute the sound", "", "=", t(Do::Mute)),
        c("help_keys", "Help", "Shortcuts and tablet setup", "F1", "=", Act(A::Shortcuts)),
        c("about", "Help", "About Fude", "", "=", Act(A::About)),
    ]
    .into_iter()
    .chain(crate::blendkeys::commands())
    .chain(crate::layercmd::commands())
    .collect()
}

/// Text for a key press, as shown in menus: "Ctrl+Shift+E", "F", "Delete".
pub fn combo(ctrl: bool, shift: bool, alt: bool, key: &str) -> String {
    let mut s = String::new();
    if ctrl {
        s.push_str("Ctrl+");
    }
    if alt {
        s.push_str("Alt+");
    }
    if shift {
        s.push_str("Shift+");
    }
    let k = match key {
        "+" => "Plus".to_string(),
        k if k.chars().count() == 1 => k.to_uppercase(),
        k => k.to_string(),
    };
    s.push_str(&k);
    s
}

pub struct Keymap {
    pub cmds: Vec<Cmd>,
    pub profile: Profile,
    /// Keys per command (index into `cmds`), several allowed.
    keys: Vec<Vec<String>>,
    lookup: HashMap<String, usize>,
}

impl Keymap {
    pub fn new(settings: &crate::settings::Settings) -> Self {
        let cmds = commands();
        let profile = Profile::load(settings);
        let keys = cmds
            .iter()
            .map(|c| {
                let k = format!("key.{}", c.id);
                let stored = settings.text(&k);
                let src = if settings.has(&k) { stored } else { c.default_for(profile) };
                split(src)
            })
            .collect();
        let mut m = Self { cmds, profile, keys, lookup: HashMap::new() };
        m.rebuild();
        m
    }

    fn rebuild(&mut self) {
        self.lookup.clear();
        for (i, ks) in self.keys.iter().enumerate() {
            for k in ks {
                self.lookup.entry(k.clone()).or_insert(i);
            }
        }
    }

    pub fn find(&self, combo: &str) -> Option<&Cmd> {
        self.lookup.get(combo).map(|&i| &self.cmds[i])
    }

    /// First key of the command that runs `a`, for menus.
    /// Whether the action has a command in the keymap (with or without keys).
    pub fn knows(&self, a: &Action) -> bool {
        self.cmds.iter().any(|c| matches!(&c.target, Target::Act(x) if x == a))
    }

    /// Whether a command runs `t`, and its first key if it has one: for tooltips.
    pub fn label_target(&self, t: &Target) -> Option<Option<&str>> {
        let same = |c: &Target| match (c, t) {
            (Target::Act(x), Target::Act(y)) => x == y,
            (Target::Tool(x), Target::Tool(y)) => x == y,
            (Target::SwapColors, Target::SwapColors) | (Target::ResetColors, Target::ResetColors) => true,
            _ => false,
        };
        let i = self.cmds.iter().position(|c| same(&c.target))?;
        Some(self.keys[i].first().map(String::as_str))
    }

    pub fn label_for(&self, a: &Action) -> Option<&str> {
        let i = self.cmds.iter().position(|c| matches!(&c.target, Target::Act(x) if x == a))?;
        self.keys[i].first().map(String::as_str)
    }

    pub fn keys(&self, i: usize) -> String {
        self.keys[i].join(", ")
    }

    /// Gives command `i` exactly this key, taking it away from any other command.
    /// Returns the label of the command that lost it.
    pub fn assign(&mut self, i: usize, combo: String, settings: &mut crate::settings::Settings) -> Option<&'static str> {
        let mut lost = None;
        for j in 0..self.keys.len() {
            if j != i && self.keys[j].contains(&combo) {
                self.keys[j].retain(|k| *k != combo);
                settings.set(&format!("key.{}", self.cmds[j].id), self.keys[j].join("|"));
                lost = Some(self.cmds[j].label);
            }
        }
        self.keys[i] = vec![combo];
        settings.set(&format!("key.{}", self.cmds[i].id), self.keys[i].join("|"));
        self.rebuild();
        lost
    }

    pub fn clear(&mut self, i: usize, settings: &mut crate::settings::Settings) {
        self.keys[i].clear();
        settings.set(&format!("key.{}", self.cmds[i].id), "");
        self.rebuild();
    }

    /// Switches between the Photoshop and Krita keys; own changes are dropped.
    pub fn set_profile(&mut self, p: Profile, settings: &mut crate::settings::Settings) {
        self.profile = p;
        settings.set("key_profile", p.key());
        self.reset_all(settings);
    }

    pub fn reset_all(&mut self, settings: &mut crate::settings::Settings) {
        for (i, c) in self.cmds.iter().enumerate() {
            self.keys[i] = split(c.default_for(self.profile));
            settings.remove(&format!("key.{}", c.id));
        }
        self.rebuild();
    }
}

fn split(s: &str) -> Vec<String> {
    s.split('|').map(str::trim).filter(|k| !k.is_empty()).map(String::from).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// In both profiles: no key does two things, no key is one fude keeps for itself,
    /// and no Alt+letter hides a menu.
    #[test]
    fn defaults_have_no_clashes() {
        for p in [Profile::Photoshop, Profile::Krita] {
            let mut seen = HashMap::new();
            for c in commands() {
                for k in split(c.default_for(p)) {
                    assert!(seen.insert(k.clone(), c.id).is_none(), "{p:?}: {k} used twice");
                    assert!(!RESERVED.contains(&k.as_str()), "{p:?}: {k} is reserved");
                    let menu_letter = k.strip_prefix("Alt+").is_some_and(|r| r.len() == 1 && r.as_bytes()[0].is_ascii_alphabetic());
                    assert!(!menu_letter, "{p:?}: {k} would hide a menu");
                }
            }
        }
    }

    #[test]
    fn ids_are_unique_and_actions_appear_once() {
        let cmds = commands();
        let mut ids = HashMap::new();
        for c in &cmds {
            assert!(ids.insert(c.id, ()).is_none(), "id {} twice", c.id);
        }
        for (i, a) in cmds.iter().enumerate() {
            if let Target::Act(x) = &a.target {
                assert!(!cmds[i + 1..].iter().any(|b| matches!(&b.target, Target::Act(y) if y == x)), "{} twice", a.id);
            }
        }
    }

    /// docs/SHORTCUTS.md has a row for every command, with the keys of both sets, and no
    /// row for a command that does not exist.
    #[test]
    fn the_shortcut_list_is_right() {
        let doc = include_str!("../docs/SHORTCUTS.md");
        let mut rows: HashMap<&str, (&str, &str)> = HashMap::new();
        for l in doc.lines().filter(|l| l.starts_with("| ")) {
            let c: Vec<&str> = l.trim_matches('|').split('|').map(str::trim).collect();
            if let [name, _, _, ps, krita] = c[..] {
                if name != "Command" {
                    assert!(rows.insert(name, (ps, krita)).is_none(), "{name} is listed twice");
                }
            }
        }
        for c in commands() {
            let name = c.label.strip_prefix("Blend mode: ").unwrap_or(c.label);
            let (ps, krita) = rows.remove(name).unwrap_or_else(|| panic!("{name} is missing"));
            for (p, said) in [(Profile::Photoshop, ps), (Profile::Krita, krita)] {
                let keys = split(c.default_for(p)).join(", ");
                // A remark can follow in brackets.
                let said = said.split(" (").next().unwrap_or(said);
                assert_eq!(said, if keys.is_empty() { "-" } else { &keys }, "{name}, {p:?}");
            }
        }
        assert!(rows.is_empty(), "no such commands: {:?}", rows.keys());
    }

    #[test]
    fn krita_profile_follows_krita() {
        let k = |id: &str| commands().into_iter().find(|c| c.id == id).unwrap().default_for(Profile::Krita);
        assert_eq!(k("mirror"), "M");
        assert_eq!(k("t_picker"), "P");
        assert_eq!(k("deselect"), "Ctrl+Shift+A");
        assert_eq!(k("undo"), "Ctrl+Z");
    }

    #[test]
    fn combo_text() {
        assert_eq!(combo(true, true, false, "e"), "Ctrl+Shift+E");
        assert_eq!(combo(true, false, false, "+"), "Ctrl+Plus");
        assert_eq!(combo(false, false, true, "Delete"), "Alt+Delete");
    }
}
