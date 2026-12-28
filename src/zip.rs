//! Just enough ZIP for OpenRaster and Krita files: read entries by name (stored or
//! deflated) straight from the file, and write a new archive entry by entry.

use std::fs::File;
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::Path;

pub struct Entry {
    pub name: String,
    method: u16,
    crc: u32,
    csize: u64,
    size: u64,
    offset: u64,
}

/// A file, or bytes in memory for the tests.
pub trait Source: Read + Seek {}
impl<T: Read + Seek> Source for T {}

pub struct ZipReader {
    file: Box<dyn Source>,
    pub len: u64,
    pub entries: Vec<Entry>,
}

fn u16le(b: &[u8], i: usize) -> u16 {
    u16::from_le_bytes([b[i], b[i + 1]])
}

fn u32le(b: &[u8], i: usize) -> u32 {
    u32::from_le_bytes([b[i], b[i + 1], b[i + 2], b[i + 3]])
}

const BAD: &str = "the file is not a ZIP archive or it is damaged";

impl ZipReader {
    pub fn open(path: &Path) -> Result<Self, String> {
        Self::new(File::open(path).map_err(|e| e.to_string())?)
    }

    pub fn new(mut file: impl Source + 'static) -> Result<Self, String> {
        let len = file.seek(SeekFrom::End(0)).map_err(|e| e.to_string())?;
        // The end record sits in the last 22 bytes plus a comment of up to 64 KB.
        let tail = len.min(22 + 65535);
        file.seek(SeekFrom::Start(len - tail)).map_err(|e| e.to_string())?;
        let mut t = vec![0; tail as usize];
        file.read_exact(&mut t).map_err(|e| e.to_string())?;
        let end = (0..t.len().saturating_sub(21)).rev().find(|&i| u32le(&t, i) == 0x0605_4b50).ok_or(BAD)?;
        let count = u16le(&t, end + 10) as usize;
        let (cd_size, cd_off) = (u32le(&t, end + 12) as u64, u32le(&t, end + 16) as u64);
        if cd_off == u32::MAX as u64 || count == u16::MAX as usize {
            return Err("ZIP64 archives (over 4 GB) are not supported".into());
        }
        if cd_off + cd_size > len {
            return Err(BAD.into());
        }
        file.seek(SeekFrom::Start(cd_off)).map_err(|e| e.to_string())?;
        let mut cd = vec![0; cd_size as usize];
        file.read_exact(&mut cd).map_err(|e| e.to_string())?;
        let mut entries = Vec::with_capacity(count);
        let mut p = 0;
        while p + 46 <= cd.len() && u32le(&cd, p) == 0x0201_4b50 {
            let (nl, xl, cl) = (u16le(&cd, p + 28) as usize, u16le(&cd, p + 30) as usize, u16le(&cd, p + 32) as usize);
            let name = String::from_utf8_lossy(cd.get(p + 46..p + 46 + nl).ok_or(BAD)?).into_owned();
            entries.push(Entry {
                name,
                method: u16le(&cd, p + 10),
                crc: u32le(&cd, p + 16),
                csize: u32le(&cd, p + 20) as u64,
                size: u32le(&cd, p + 24) as u64,
                offset: u32le(&cd, p + 42) as u64,
            });
            p += 46 + nl + xl + cl;
        }
        Ok(ZipReader { file: Box::new(file), len, entries })
    }

    /// The whole entry, unpacked. `limit` guards against a size that would not fit.
    pub fn read(&mut self, name: &str, limit: u64) -> Result<Vec<u8>, String> {
        let e = self.entries.iter().find(|e| e.name == name).ok_or_else(|| format!("{name} is missing from the archive"))?;
        if e.size > limit || e.csize > limit {
            return Err(format!("{name} is too large"));
        }
        let (method, csize, size, crc) = (e.method, e.csize, e.size, e.crc);
        if csize > self.len {
            return Err(format!("{name} is damaged"));
        }
        crate::guard::room(csize + size)?;
        let mut h = [0u8; 30];
        self.file.seek(SeekFrom::Start(e.offset)).map_err(|e| e.to_string())?;
        self.file.read_exact(&mut h).map_err(|e| e.to_string())?;
        if u32le(&h, 0) != 0x0403_4b50 {
            return Err(BAD.into());
        }
        let skip = u16le(&h, 26) as i64 + u16le(&h, 28) as i64;
        self.file.seek(SeekFrom::Current(skip)).map_err(|e| e.to_string())?;
        let mut data = vec![0; csize as usize];
        self.file.read_exact(&mut data).map_err(|e| e.to_string())?;
        let data = match method {
            0 => data,
            8 => miniz_oxide::inflate::decompress_to_vec_with_limit(&data, size.max(1) as usize).map_err(|_| format!("{name} is damaged"))?,
            m => return Err(format!("{name} uses ZIP compression method {m}, which is not supported")),
        };
        if crc32fast::hash(&data) != crc {
            return Err(format!("{name} is damaged"));
        }
        Ok(data)
    }
}

/// Writes a ZIP archive entry by entry; `finish` adds the central directory.
pub struct ZipWriter<W: Write> {
    out: W,
    pos: u64,
    dir: Vec<u8>,
    count: u16,
}

impl<W: Write> ZipWriter<W> {
    pub fn new(out: W) -> Self {
        ZipWriter { out, pos: 0, dir: Vec::new(), count: 0 }
    }

    /// Adds an entry. `deflate` packs it (for text); data that is already compressed (PNG)
    /// and anything that must stay readable as is (an OpenRaster mimetype) is stored.
    pub fn add(&mut self, name: &str, data: &[u8], deflate: bool) -> std::io::Result<()> {
        let crc = {
            let mut h = crc32fast::Hasher::new();
            h.update(data);
            h.finalize()
        };
        let packed;
        let (method, body) = if deflate {
            packed = miniz_oxide::deflate::compress_to_vec(data, 6);
            (8u16, &packed[..])
        } else {
            (0u16, data)
        };
        if self.pos > u32::MAX as u64 || body.len() as u64 > u32::MAX as u64 || self.count == u16::MAX {
            return Err(std::io::Error::other("the file would be larger than 4 GB, which this ZIP writer does not support"));
        }
        let n = name.as_bytes();
        let mut h = Vec::with_capacity(30 + n.len());
        h.extend_from_slice(&0x0403_4b50u32.to_le_bytes());
        h.extend_from_slice(&20u16.to_le_bytes());
        h.extend_from_slice(&0x0800u16.to_le_bytes()); // names are UTF-8
        h.extend_from_slice(&method.to_le_bytes());
        h.extend_from_slice(&[0, 0, 0x21, 0]); // time and date: 1980-01-01
        h.extend_from_slice(&crc.to_le_bytes());
        h.extend_from_slice(&(body.len() as u32).to_le_bytes());
        h.extend_from_slice(&(data.len() as u32).to_le_bytes());
        h.extend_from_slice(&(n.len() as u16).to_le_bytes());
        h.extend_from_slice(&0u16.to_le_bytes());
        h.extend_from_slice(n);
        // The central directory record repeats the local header with a few more fields.
        let d = &mut self.dir;
        d.extend_from_slice(&0x0201_4b50u32.to_le_bytes());
        d.extend_from_slice(&20u16.to_le_bytes());
        d.extend_from_slice(&h[4..30]);
        d.extend_from_slice(&[0; 6]); // comment length, disk, internal attributes
        d.extend_from_slice(&0u32.to_le_bytes());
        d.extend_from_slice(&(self.pos as u32).to_le_bytes());
        d.extend_from_slice(n);
        self.out.write_all(&h)?;
        self.out.write_all(body)?;
        self.pos += (h.len() + body.len()) as u64;
        self.count += 1;
        Ok(())
    }

    pub fn finish(mut self) -> std::io::Result<W> {
        if self.pos > u32::MAX as u64 {
            return Err(std::io::Error::other("the file would be larger than 4 GB, which this ZIP writer does not support"));
        }
        self.out.write_all(&self.dir)?;
        let mut e = Vec::with_capacity(22);
        e.extend_from_slice(&0x0605_4b50u32.to_le_bytes());
        e.extend_from_slice(&[0; 4]);
        e.extend_from_slice(&self.count.to_le_bytes());
        e.extend_from_slice(&self.count.to_le_bytes());
        e.extend_from_slice(&(self.dir.len() as u32).to_le_bytes());
        e.extend_from_slice(&(self.pos as u32).to_le_bytes());
        e.extend_from_slice(&0u16.to_le_bytes());
        self.out.write_all(&e)?;
        Ok(self.out)
    }
}

/// A tiny XML reader for stack.xml and maindoc.xml: elements and attributes, no text.
pub struct Node {
    pub name: String,
    pub attrs: Vec<(String, String)>,
    pub children: Vec<Node>,
}

impl Node {
    pub fn attr(&self, k: &str) -> Option<&str> {
        self.attrs.iter().find(|(a, _)| a == k).map(|(_, v)| v.as_str())
    }

    pub fn child(&self, name: &str) -> Option<&Node> {
        self.children.iter().find(|c| c.name == name)
    }

    /// The first element of that name anywhere below, depth first.
    pub fn find(&self, name: &str) -> Option<&Node> {
        self.children.iter().find_map(|c| if c.name == name { Some(c) } else { c.find(name) })
    }
}

pub fn unescape(s: &str) -> String {
    if !s.contains('&') {
        return s.to_string();
    }
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(i) = rest.find('&') {
        out.push_str(&rest[..i]);
        rest = &rest[i..];
        let Some(j) = rest.find(';') else { break };
        let ent = &rest[1..j];
        let c = match ent {
            "amp" => Some('&'),
            "lt" => Some('<'),
            "gt" => Some('>'),
            "quot" => Some('"'),
            "apos" => Some('\''),
            _ if ent.starts_with("#x") => u32::from_str_radix(&ent[2..], 16).ok().and_then(char::from_u32),
            _ if ent.starts_with('#') => ent[1..].parse().ok().and_then(char::from_u32),
            _ => None,
        };
        match c {
            Some(c) => out.push(c),
            None => out.push_str(&rest[..=j]),
        }
        rest = &rest[j + 1..];
    }
    out.push_str(rest);
    out
}

pub fn escape(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
}

/// Parses a document into its root element.
pub fn parse_xml(s: &str) -> Result<Node, String> {
    let mut stack: Vec<Node> = vec![Node { name: String::new(), attrs: Vec::new(), children: Vec::new() }];
    let mut rest = s;
    while let Some(i) = rest.find('<') {
        rest = &rest[i + 1..];
        if let Some(r) = rest.strip_prefix("!--") {
            rest = &r[r.find("-->").ok_or("unclosed comment")? + 3..];
            continue;
        }
        if let Some(r) = rest.strip_prefix("![CDATA[") {
            rest = &r[r.find("]]>").ok_or("unclosed CDATA")? + 3..];
            continue;
        }
        if rest.starts_with('?') || rest.starts_with('!') {
            rest = &rest[rest.find('>').ok_or("unclosed declaration")? + 1..];
            continue;
        }
        if let Some(r) = rest.strip_prefix('/') {
            rest = &r[r.find('>').ok_or("unclosed end tag")? + 1..];
            if stack.len() < 2 {
                return Err("unbalanced end tag".into());
            }
            let n = stack.pop().unwrap();
            stack.last_mut().unwrap().children.push(n);
            continue;
        }
        // A start tag: name, then attributes up to > or />, quotes respected.
        let mut end = None;
        let mut quote = None;
        for (k, c) in rest.char_indices() {
            match (quote, c) {
                (Some(q), c) if c == q => quote = None,
                (Some(_), _) => {}
                (None, '"' | '\'') => quote = Some(c),
                (None, '>') => {
                    end = Some(k);
                    break;
                }
                _ => {}
            }
        }
        let end = end.ok_or("unclosed tag")?;
        let mut tag = &rest[..end];
        rest = &rest[end + 1..];
        let empty = tag.ends_with('/');
        if empty {
            tag = &tag[..tag.len() - 1];
        }
        let name_end = tag.find(|c: char| c.is_whitespace()).unwrap_or(tag.len());
        let mut node = Node { name: tag[..name_end].to_string(), attrs: Vec::new(), children: Vec::new() };
        let mut a = tag[name_end..].trim_start();
        while let Some(eq) = a.find('=') {
            let key = a[..eq].trim().to_string();
            let v = a[eq + 1..].trim_start();
            let Some(q) = v.chars().next().filter(|c| *c == '"' || *c == '\'') else { break };
            let Some(close) = v[1..].find(q) else { break };
            node.attrs.push((key, unescape(&v[1..1 + close])));
            a = v[close + 2..].trim_start();
        }
        if empty {
            stack.last_mut().unwrap().children.push(node);
        } else {
            stack.push(node);
        }
        if stack.len() > 256 {
            return Err("nested too deep".into());
        }
    }
    while stack.len() > 1 {
        let n = stack.pop().unwrap();
        stack.last_mut().unwrap().children.push(n);
    }
    stack.pop().unwrap().children.into_iter().next().ok_or_else(|| "no XML element".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn zip_round_trip_and_xml() {
        let path = std::env::temp_dir().join(format!("fude-zip-{}.zip", std::process::id()));
        let mut w = ZipWriter::new(std::fs::File::create(&path).unwrap());
        w.add("mimetype", b"image/openraster", false).unwrap();
        let xml = "<?xml version='1.0'?><!-- c --><image w=\"3\"><stack><layer name=\"a &amp; b\" x='1'/><stack name=\"g\"></stack></stack></image>";
        w.add("stack.xml", xml.repeat(1).as_bytes(), true).unwrap();
        w.finish().unwrap();
        let mut r = ZipReader::open(&path).unwrap();
        assert_eq!(r.entries[0].name, "mimetype");
        assert_eq!(r.read("mimetype", 100).unwrap(), b"image/openraster");
        let back = String::from_utf8(r.read("stack.xml", 1000).unwrap()).unwrap();
        drop(r);
        let _ = std::fs::remove_file(&path);
        assert_eq!(back, xml);
        let root = parse_xml(&back).unwrap();
        assert_eq!(root.name, "image");
        let st = root.child("stack").unwrap();
        assert_eq!(st.children[0].attr("name"), Some("a & b"));
        assert_eq!(st.children[0].attr("x"), Some("1"));
        assert_eq!(st.children[1].name, "stack");
    }
}
