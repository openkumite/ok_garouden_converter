//! The disc's files and the RBB archives in them.
pub use anyhow::{Context, Result, bail, ensure};
use ok_converter_common::disc::{Iso, Track};
use rayon::prelude::*;
use std::{borrow::Cow, collections::HashMap, io::Read};

pub fn u32_at(b: &[u8], o: usize) -> u32 {
    b.get(o..o + 4).map_or(0, |s| u32::from_le_bytes([s[0], s[1], s[2], s[3]]))
}
pub fn u16_at(b: &[u8], o: usize) -> u16 {
    b.get(o..o + 2).map_or(0, |s| u16::from_le_bytes([s[0], s[1]]))
}
pub fn f32_at(b: &[u8], o: usize) -> f32 {
    f32::from_bits(u32_at(b, o))
}
/// NUL-terminated string inside a fixed field.
pub fn str_at(b: &[u8], o: usize, max: usize) -> String {
    let s = &b[o.min(b.len())..(o + max).min(b.len())];
    encoding_rs::SHIFT_JIS.decode(&s[..s.iter().position(|&c| c == 0).unwrap_or(s.len())]).0.into_owned()
}

/// The game's files, read through the common crate's disc formats.
pub struct Disc {
    track: Track,
    files: Vec<(String, u32, u32)>, // name, first sector, size
}

impl Disc {
    pub fn open(image: &ok_converter_common::disc::Disc) -> Result<Disc> {
        let track = image.data()?.clone();
        Ok(Disc { files: Iso::open(&track)?.files, track })
    }

    pub fn read(&self, name: &str) -> Result<Vec<u8>> {
        const PART: u32 = 16 << 20;
        let &(_, lba, size) =
            self.files.iter().find(|f| f.0 == name).with_context(|| format!("{name} is not on this disc"))?;
        // the image unpacks on one core per reader, so parts of a file are read side by side
        let parts = (0..size.div_ceil(PART))
            .into_par_iter()
            .map(|i| Iso::open(&self.track)?.read_file(lba + i * (PART / 2048), PART.min(size - i * PART)));
        let data = parts.collect::<Result<Vec<_>>>()?.concat();
        ensure!(data.len() == size as usize, "the disc image is cut short in {name}");
        Ok(data)
    }
}

/// Opus "siff" resource archive.
pub struct Rbb {
    data: Vec<u8>,
    base: usize,
    entries: Vec<(usize, u32)>,
    pub types: Vec<String>,
    names: HashMap<u32, usize>,
}

impl Rbb {
    pub fn new(data: Vec<u8>) -> Result<Rbb> {
        let mut r = Rbb { data, base: 0, entries: vec![], types: vec![], names: HashMap::new() };
        if r.data.get(..4) != Some(b"siff") {
            bail!("not an RBB archive");
        }
        let mut o = 0x80;
        while r.base == 0 {
            let tag = r.data.get(o..o + 4).context("RBB archive has no data chunk")?;
            let (len, d) = (u32_at(&r.data, o + 4) as usize, o + 8);
            match tag {
                b"RIDX" => {
                    r.entries = (0..len / 8)
                        .map(|i| (u32_at(&r.data, d + i * 8) as usize, u32_at(&r.data, d + i * 8 + 4)))
                        .collect()
                }
                b"TYPE" => {
                    r.types = (0..len / 4)
                        .map(|i| String::from_utf8_lossy(&r.data[d + i * 4..d + i * 4 + 3]).into_owned())
                        .collect()
                }
                b"RBB0" => r.base = d,
                _ => {}
            }
            o = d + len;
        }
        Ok(r)
    }

    /// Attach the RES.RID name index (sorted CRC32 -> resource id).
    pub fn with_names(mut self, rid: &[u8]) -> Rbb {
        self.names = rid[0x1140..].as_chunks::<8>().0.iter().map(|c| (u32_at(c, 0), u32_at(c, 4) as usize)).collect();
        self
    }

    pub fn find(&self, name: &str) -> Option<usize> {
        let mut c = flate2::Crc::new();
        c.update(name.as_bytes());
        self.names.get(&c.sum()).copied()
    }

    #[expect(clippy::len_without_is_empty)] // none is
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn get(&self, id: usize) -> Cow<'_, [u8]> {
        let (off, size) = self.entries[id]; // top bit of size = zlib
        let raw = &self.data[self.base + off..self.base + off + (size & 0x7fff_ffff) as usize];
        if size >> 31 == 0 {
            return raw.into();
        }
        let mut out = vec![];
        if let Err(e) = flate2::read::ZlibDecoder::new(raw).read_to_end(&mut out) {
            eprintln!("resource {id}: damaged zlib data ({e}), {} bytes recovered", out.len());
        }
        out.into()
    }
}
