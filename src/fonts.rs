//! The fonts installed on this machine: which there are, and the ones in use. Font files
//! are mapped, not read: only the pages that something is drawn from come into memory.
//! The list is made on a thread of its own when the text tool is first used.

use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};

use harfrust::font::name::NameId;
use harfrust::font::attribute::Style as Slant;
use harfrust::Font;

#[cfg(windows)]
mod mapped {
    use std::os::windows::ffi::OsStrExt;
    use std::path::Path;

    use windows_sys::Win32::Foundation::{CloseHandle, GENERIC_READ, INVALID_HANDLE_VALUE};
    use windows_sys::Win32::Storage::FileSystem::{CreateFileW, FILE_SHARE_DELETE, FILE_SHARE_READ, GetFileSizeEx, OPEN_EXISTING};
    use windows_sys::Win32::System::Memory::{CreateFileMappingW, FILE_MAP_READ, MEMORY_MAPPED_VIEW_ADDRESS, MapViewOfFile, PAGE_READONLY, UnmapViewOfFile};

    /// A file as memory, as long as this lives.
    pub struct Mapped {
        at: MEMORY_MAPPED_VIEW_ADDRESS,
        len: usize,
    }

    // Read only, and nothing else holds the address.
    unsafe impl Send for Mapped {}
    unsafe impl Sync for Mapped {}

    impl Mapped {
        pub fn open(p: &Path) -> Option<Self> {
            let name: Vec<u16> = p.as_os_str().encode_wide().chain([0]).collect();
            unsafe {
                let f = CreateFileW(name.as_ptr(), GENERIC_READ, FILE_SHARE_READ | FILE_SHARE_DELETE, std::ptr::null(), OPEN_EXISTING, 0, std::ptr::null_mut());
                if f == INVALID_HANDLE_VALUE {
                    return None;
                }
                let mut len = 0i64;
                let ok = GetFileSizeEx(f, &mut len) != 0 && len > 0;
                let m = if ok { CreateFileMappingW(f, std::ptr::null(), PAGE_READONLY, 0, 0, std::ptr::null()) } else { std::ptr::null_mut() };
                CloseHandle(f);
                if m.is_null() {
                    return None;
                }
                let at = MapViewOfFile(m, FILE_MAP_READ, 0, 0, 0);
                CloseHandle(m);
                (!at.Value.is_null()).then_some(Self { at, len: len as usize })
            }
        }
    }

    impl AsRef<[u8]> for Mapped {
        fn as_ref(&self) -> &[u8] {
            unsafe { std::slice::from_raw_parts(self.at.Value as *const u8, self.len) }
        }
    }

    impl Drop for Mapped {
        fn drop(&mut self) {
            unsafe { UnmapViewOfFile(self.at) };
        }
    }
}

#[cfg(not(windows))]
mod mapped {
    pub struct Mapped(Vec<u8>);

    impl Mapped {
        pub fn open(p: &std::path::Path) -> Option<Self> {
            std::fs::read(p).ok().map(Self)
        }
    }

    impl AsRef<[u8]> for Mapped {
        fn as_ref(&self) -> &[u8] {
            &self.0
        }
    }
}

use mapped::Mapped;

/// One style of a family: where it is and how it looks.
#[derive(Clone, Debug, PartialEq)]
pub struct Face {
    pub file: Arc<Path>,
    pub index: u32,
    /// A named place of a variable font.
    pub instance: Option<u32>,
    pub style: String,
    pub weight: u16,
    pub italic: bool,
    /// 100 is the normal width.
    pub width: u16,
}

#[derive(Clone, Debug)]
pub struct Family {
    pub name: String,
    /// Its name in its own language when that is another one (for the search).
    pub local: String,
    pub faces: Vec<Face>,
}

impl Family {
    /// The face of that style name, or the one that comes nearest to it.
    pub fn face(&self, style: &str) -> &Face {
        self.faces.iter().find(|f| f.style.eq_ignore_ascii_case(style)).unwrap_or_else(|| self.near(guess(style)))
    }

    /// The face nearest to a weight, upright or italic.
    pub fn near(&self, (weight, italic): (u16, bool)) -> &Face {
        let far = |f: &Face| (f.italic != italic) as u32 * 2000 + f.weight.abs_diff(weight) as u32 + f.width.abs_diff(100) as u32 * 4;
        self.faces.iter().min_by_key(|f| far(f)).unwrap_or(&self.faces[0])
    }
}

/// Weight and slant that the name of a style stands for.
fn guess(style: &str) -> (u16, bool) {
    let s = style.to_ascii_lowercase();
    let has = |n: &str| s.contains(n);
    let weight = if has("thin") || has("hairline") {
        100
    } else if has("extralight") || has("ultralight") || has("extra light") {
        200
    } else if has("semilight") || has("demilight") {
        350
    } else if has("light") {
        300
    } else if has("medium") {
        500
    } else if has("semibold") || has("demi") {
        600
    } else if has("extrabold") || has("ultrabold") || has("heavy") {
        800
    } else if has("black") {
        900
    } else if has("bold") {
        700
    } else {
        400
    };
    (weight, has("italic") || has("oblique"))
}

pub fn dirs() -> Vec<PathBuf> {
    let win = std::env::var_os("WINDIR").map(PathBuf::from).unwrap_or_else(|| PathBuf::from("C:\\Windows"));
    let mut v = vec![win.join("Fonts")];
    v.extend(std::env::var_os("LOCALAPPDATA").map(|d| PathBuf::from(d).join("Microsoft\\Windows\\Fonts")));
    v
}

/// The names `ids` stand for, the first of them the font has: in English, and in another
/// language when there is one.
fn names(f: &Font, ids: &[NameId]) -> Option<(String, String)> {
    let n = ids.iter().find_map(|&id| f.names().get(id))?;
    let text = |l: harfrust::font::name::Localized| l.name().chars().collect::<String>().trim().to_string();
    let main = text(n.english_or_first()?);
    let local = n.iter().map(text).find(|t| *t != main && !t.is_ascii()).unwrap_or_default();
    (!main.is_empty()).then_some((main, local))
}

/// The faces in one file with the names of their families.
fn faces(file: &Path, out: &mut Vec<(String, String, Face)>) {
    let Some(map) = Mapped::open(file) else { return };
    let map: Arc<dyn AsRef<[u8]> + Send + Sync> = Arc::new(map);
    let file: Arc<Path> = file.into();
    for index in 0..64 {
        let Some(f) = Font::new(map.clone(), index) else { break };
        let Some((family, local)) = names(&f, &[NameId::TYPOGRAPHIC_FAMILY_NAME, NameId::FAMILY_NAME]) else { continue };
        let a = f.default_attributes();
        let style = names(&f, &[NameId::TYPOGRAPHIC_SUBFAMILY_NAME, NameId::SUBFAMILY_NAME]).map_or("Regular".into(), |n| n.0);
        let face = Face { file: file.clone(), index, instance: None, style, weight: a.weight.value() as u16, italic: a.style != Slant::Normal, width: a.width.percentage().round() as u16 };
        let mut any = false;
        for i in f.named_instances().iter() {
            let Some((style, _)) = names(&f, &[i.subfamily_name()]) else { continue };
            let a = harfrust::font::attribute::Attributes::from_variations(&f, i.variations());
            any = true;
            let face = Face { instance: Some(i.index()), style, weight: a.weight.value() as u16, italic: a.style != Slant::Normal, width: a.width.percentage().round() as u16, ..face.clone() };
            out.push((family.clone(), local.clone(), face));
        }
        if !any {
            out.push((family, local, face));
        }
    }
}

fn scan() -> Vec<Family> {
    let mut all = Vec::new();
    for d in dirs() {
        let Ok(files) = std::fs::read_dir(d) else { continue };
        for f in files.flatten() {
            let p = f.path();
            if p.extension().is_some_and(|e| ["ttf", "ttc", "otf", "otc"].iter().any(|x| e.eq_ignore_ascii_case(x))) {
                faces(&p, &mut all);
            }
        }
    }
    all.sort_by_cached_key(|(n, _, f)| (n.to_lowercase(), f.width != 100, f.width, f.weight, f.italic));
    let mut out: Vec<Family> = Vec::new();
    for (name, local, face) in all {
        match out.last_mut().filter(|f| f.name.eq_ignore_ascii_case(&name)) {
            Some(f) if f.faces.iter().any(|o| o.style == face.style) => {}
            Some(f) => f.faces.push(face),
            None => out.push(Family { name, local, faces: vec![face] }),
        }
    }
    out
}

static LIST: OnceLock<Vec<Family>> = OnceLock::new();

/// Every family, sorted by name. The first call looks through all fonts.
pub fn list() -> &'static [Family] {
    LIST.get_or_init(scan)
}

/// The list when it is there already.
pub fn ready() -> Option<&'static [Family]> {
    LIST.get().map(|v| &v[..])
}

/// Makes the list on a thread of its own and calls `then`.
pub fn prepare(then: impl FnOnce() + Send + 'static) {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        let _ = std::thread::Builder::new().name("fonts".into()).spawn(|| {
            list();
            then();
        });
    });
}

pub fn family(name: &str) -> Option<&'static Family> {
    let l = list();
    let key = name.to_lowercase();
    l.binary_search_by(|f| f.name.to_lowercase().cmp(&key)).ok().map(|k| &l[k])
}

/// Files tried, in order, for characters the chosen font does not have.
const FALLBACK: [&str; 9] = ["YuGothR.ttc", "msgothic.ttc", "msyh.ttc", "malgun.ttf", "segoeui.ttf", "seguisym.ttf", "seguiemj.ttf", "arial.ttf", "Nirmala.ttc"];

fn open(file: &Path, index: u32, instance: Option<u32>) -> Option<Font> {
    let map: Arc<dyn AsRef<[u8]> + Send + Sync> = Arc::new(Mapped::open(file)?);
    let f = Font::new(map, index)?;
    Some(match instance {
        Some(k) => f.instance_builder().named_instance(k).build(),
        None => f,
    })
}

/// The fonts a text needs, opened as it asks for them.
#[derive(Default)]
pub struct Open {
    /// The face it is (None: a fallback file) and the font.
    pub fonts: Vec<(Option<Face>, Font)>,
    /// Which font a family and style came to.
    known: Vec<(Arc<str>, Arc<str>, Option<usize>)>,
    tried: usize,
    /// Which of `fonts` are fallbacks, in their order.
    spare: Vec<usize>,
}

impl Open {
    /// The font for a family and style, None when the family is not installed.
    pub fn get(&mut self, name: &Arc<str>, style: &Arc<str>) -> Option<usize> {
        if let Some(k) = self.known.iter().find(|k| k.0 == *name && k.1 == *style) {
            return k.2;
        }
        let face = family(name).map(|f| f.face(style));
        let k = face.and_then(|face| {
            if let Some(k) = self.fonts.iter().position(|f| f.0.as_ref() == Some(face)) {
                return Some(k);
            }
            self.fonts.push((Some(face.clone()), open(&face.file, face.index, face.instance)?));
            Some(self.fonts.len() - 1)
        });
        self.known.push((name.clone(), style.clone(), k));
        k
    }

    /// A font that has `c`, from the ones for when the chosen one does not.
    pub fn spare(&mut self, c: char) -> Option<usize> {
        let has = |f: &Font| f.charmap().map_unicode(c as u32).is_some_and(|g| g.to_u32() != 0);
        if let Some(&k) = self.spare.iter().find(|&&k| has(&self.fonts[k].1)) {
            return Some(k);
        }
        while let Some(file) = FALLBACK.get(self.tried) {
            self.tried += 1;
            let Some(f) = open(&dirs()[0].join(file), 0, None) else { continue };
            let good = has(&f);
            self.fonts.push((None, f));
            self.spare.push(self.fonts.len() - 1);
            if good {
                return self.spare.last().copied();
            }
        }
        None
    }

    /// Any font at all, for text whose own is missing.
    pub fn any(&mut self) -> Option<usize> {
        self.get(&DEFAULT.into(), &"Regular".into()).or_else(|| self.spare('A'))
    }
}

/// The font new text starts with.
pub const DEFAULT: &str = "Segoe UI";

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_the_fonts_of_this_machine() {
        let t = std::time::Instant::now();
        let l = list();
        eprintln!("{} families, {} faces in {:?}", l.len(), l.iter().map(|f| f.faces.len()).sum::<usize>(), t.elapsed());
        assert!(l.windows(2).all(|w| w[0].name.to_lowercase() < w[1].name.to_lowercase()));
        assert!(l.iter().all(|f| !f.faces.is_empty()));
        let Some(a) = family("arial") else { return };
        assert_eq!((a.face("Bold").weight, a.face("Bold Italic").italic), (700, true));
        // A style it does not have: the nearest there is.
        assert_eq!(a.face("Semibold").weight, 700);
        assert!(!a.face("Regular").italic && a.face("nothing like it").weight == 400);
        assert!(family("no such font").is_none());
    }

    #[test]
    fn styles_by_name() {
        for (n, w) in [("Regular", (400, false)), ("SemiBold Italic", (600, true)), ("Extra Light", (200, false)), ("Black Oblique", (900, true)), ("Semilight", (350, false))] {
            assert_eq!(guess(n), w, "{n}");
        }
    }
}
