//! Photoshop descriptors: the tree of named values that newer blocks of a PSD file
//! (layer styles, fill layers) are made of. Writing and reading, as far as fude needs it.

/// Builds a descriptor's bytes.
#[derive(Default)]
pub struct W(pub Vec<u8>);

impl W {
    pub fn u32(&mut self, v: u32) {
        self.0.extend_from_slice(&v.to_be_bytes());
    }
    /// A key: four character codes are written with length 0.
    pub fn key(&mut self, k: &str) {
        self.u32(if k.len() == 4 { 0 } else { k.len() as u32 });
        self.0.extend_from_slice(k.as_bytes());
    }
    pub fn head(&mut self, class: &str, items: u32) {
        // An empty name: one zero character.
        self.u32(1);
        self.0.extend_from_slice(&[0, 0]);
        self.key(class);
        self.u32(items);
    }
    pub fn item(&mut self, k: &str, ty: &[u8; 4]) {
        self.key(k);
        self.0.extend_from_slice(ty);
    }
    pub fn flag(&mut self, k: &str, v: bool) {
        self.item(k, b"bool");
        self.0.push(v as u8);
    }
    pub fn unit(&mut self, k: &str, unit: &[u8; 4], v: f32) {
        self.item(k, b"UntF");
        self.0.extend_from_slice(unit);
        self.0.extend_from_slice(&(v as f64).to_be_bytes());
    }
    pub fn choice(&mut self, k: &str, ty: &str, v: &str) {
        self.item(k, b"enum");
        self.key(ty);
        self.key(v);
    }
    pub fn text(&mut self, k: &str, v: &str) {
        self.item(k, b"TEXT");
        self.u32(v.encode_utf16().count() as u32 + 1);
        v.encode_utf16().chain([0]).for_each(|c| self.0.extend_from_slice(&c.to_be_bytes()));
    }
    pub fn long(&mut self, k: &str, v: i32) {
        self.item(k, b"long");
        self.u32(v as u32);
    }
    /// The bytes as a tagged block of a layer record.
    pub fn block(mut self, key: &[u8; 4]) -> Vec<u8> {
        self.0.resize(self.0.len().next_multiple_of(4), 0);
        let mut out = b"8BIM".to_vec();
        out.extend_from_slice(key);
        out.extend_from_slice(&(self.0.len() as u32).to_be_bytes());
        out.append(&mut self.0);
        out
    }
    pub fn number(&mut self, k: &str, v: f64) {
        self.item(k, b"doub");
        self.0.extend_from_slice(&v.to_be_bytes());
    }
    pub fn color(&mut self, c: [f32; 3]) {
        self.color_as("Clr ", c);
    }
    pub fn color_as(&mut self, key: &str, c: [f32; 3]) {
        self.item(key, b"Objc");
        self.rgb(c);
    }
    /// The object that a colour is.
    pub fn rgb(&mut self, c: [f32; 3]) {
        self.head("RGBC", 3);
        for (k, v) in ["Rd  ", "Grn ", "Bl  "].iter().zip(c) {
            self.number(k, (v * 255.0).round() as f64);
        }
    }
    /// The straight contour every shadow and glow carries.
    pub fn contour(&mut self) {
        self.contour_as("TrnS");
    }
    pub fn contour_as(&mut self, key: &str) {
        self.item(key, b"Objc");
        self.head("ShpC", 2);
        self.text("Nm  ", "Linear");
        self.item("Crv ", b"VlLs");
        self.u32(2);
        for v in [0.0, 255.0] {
            self.0.extend_from_slice(b"Objc");
            self.head("CrPt", 2);
            self.number("Hrzn", v);
            self.number("Vrtc", v);
        }
    }
}

/// A value in a descriptor, as far as fude needs it.
#[derive(Debug)]
pub enum Val {
    Obj(Vec<(String, Val)>),
    List(Vec<Val>),
    Num(f64),
    Flag(bool),
    Choice(String),
    Text(String),
    /// Data of its own kind, such as the text engine's.
    Raw(Vec<u8>),
    Other,
}

impl Val {
    pub fn get(&self, k: &str) -> Option<&Val> {
        match self {
            Val::Obj(v) => v.iter().find(|(n, _)| n == k).map(|(_, v)| v),
            _ => None,
        }
    }
    pub fn num(&self, k: &str) -> Option<f32> {
        match self.get(k)? {
            Val::Num(v) if v.is_finite() => Some(*v as f32),
            _ => None,
        }
    }
    pub fn flag(&self, k: &str) -> Option<bool> {
        match self.get(k)? {
            Val::Flag(v) => Some(*v),
            _ => None,
        }
    }
    pub fn text(&self, k: &str) -> Option<&str> {
        match self.get(k)? {
            Val::Text(v) => Some(v),
            _ => None,
        }
    }
    pub fn choice(&self, k: &str) -> Option<&str> {
        match self.get(k)? {
            Val::Choice(v) => Some(v),
            _ => None,
        }
    }
}

/// Reads descriptors; every step gives None at the end of the data.
pub struct R<'a>(pub &'a [u8]);

impl<'a> R<'a> {
    pub fn take(&mut self, n: usize) -> Option<&'a [u8]> {
        let (a, b) = self.0.split_at_checked(n)?;
        self.0 = b;
        Some(a)
    }
    pub fn u8(&mut self) -> Option<u8> {
        Some(self.take(1)?[0])
    }
    pub fn u16(&mut self) -> Option<u16> {
        Some(u16::from_be_bytes(self.take(2)?.try_into().ok()?))
    }
    pub fn u32(&mut self) -> Option<u32> {
        Some(u32::from_be_bytes(self.take(4)?.try_into().ok()?))
    }
    pub fn f64(&mut self) -> Option<f64> {
        Some(f64::from_be_bytes(self.take(8)?.try_into().ok()?))
    }
    pub fn key(&mut self) -> Option<String> {
        let n = self.u32()? as usize;
        Some(self.take(if n == 0 { 4 } else { n })?.iter().map(|&b| b as char).collect())
    }
    pub fn text(&mut self) -> Option<()> {
        self.string().map(|_| ())
    }
    pub fn string(&mut self) -> Option<String> {
        let n = self.u32()? as usize;
        let b = self.take(n.checked_mul(2)?)?;
        let s = char::decode_utf16(b.chunks_exact(2).map(|c| u16::from_be_bytes([c[0], c[1]])));
        Some(s.map_while(|c| c.ok().filter(|&c| c != '\0')).collect())
    }
    pub fn object(&mut self, depth: u8) -> Option<Val> {
        self.text()?;
        self.key()?;
        let n = self.u32()?;
        let mut v = Vec::new();
        for _ in 0..n {
            let k = self.key()?;
            v.push((k, self.value(depth)?));
        }
        Some(Val::Obj(v))
    }
    pub fn value(&mut self, depth: u8) -> Option<Val> {
        if depth > 16 {
            return None;
        }
        Some(match self.take(4)? {
            b"Objc" | b"GlbO" => self.object(depth + 1)?,
            b"VlLs" => {
                let n = self.u32()?;
                let mut v = Vec::new();
                for _ in 0..n {
                    v.push(self.value(depth + 1)?);
                }
                Val::List(v)
            }
            b"doub" => Val::Num(self.f64()?),
            b"UntF" => {
                self.take(4)?;
                Val::Num(self.f64()?)
            }
            b"long" => Val::Num(self.u32()? as i32 as f64),
            // Many numbers of one kind, and an object made of such.
            b"UnFl" => {
                self.take(4)?;
                let n = self.u32()?;
                let mut v = Vec::new();
                for _ in 0..n {
                    v.push(Val::Num(self.f64()?));
                }
                Val::List(v)
            }
            b"ObAr" => {
                self.u32()?;
                self.object(depth + 1)?
            }
            b"comp" => {
                self.take(8)?;
                Val::Other
            }
            b"bool" => Val::Flag(self.u8()? != 0),
            b"enum" => {
                self.key()?;
                Val::Choice(self.key()?)
            }
            b"TEXT" => Val::Text(self.string()?),
            b"type" | b"GlbC" => {
                self.text()?;
                self.key()?;
                Val::Other
            }
            b"tdta" => {
                let n = self.u32()? as usize;
                Val::Raw(self.take(n)?.to_vec())
            }
            b"alis" => {
                let n = self.u32()? as usize;
                self.take(n)?;
                Val::Other
            }
            _ => return None,
        })
    }
}

/// The "Clr " item as RGB, 0..1.
pub fn color(v: &Val) -> Option<[f32; 3]> {
    color_of(v, "Clr ")
}

pub fn color_of(v: &Val, key: &str) -> Option<[f32; 3]> {
    rgb(v.get(key)?)
}

/// A colour object as RGB, 0..1.
pub fn rgb(c: &Val) -> Option<[f32; 3]> {
    Some([c.num("Rd  ")?, c.num("Grn ")?, c.num("Bl  ")?].map(|v| (v / 255.0).clamp(0.0, 1.0)))
}
