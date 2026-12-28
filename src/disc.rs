//! The disc's files and the RBB archives in them.
pub use anyhow::{Context, Result, bail, ensure};
use ok_converter_common::disc::{Iso, Track};
use rayon::prelude::*;
use std::{collections::HashMap, io::Read, sync::Mutex};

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

    pub fn archive(&self, name: &str) -> Result<Rbb> {
        let &(_, lba, size) =
            self.files.iter().find(|f| f.0 == name).with_context(|| format!("{name} is not on this disc"))?;
        let part = Part { track: self.track.clone(), lba, idle: Mutex::default() };
        let last = part.read(size.saturating_sub(1) as usize, 1)?;
        ensure!(last.len() == 1, "the disc image is cut short in {name}");
        Rbb::new(part, size as usize)
    }
}

/// A file read a piece at a time: the big archive does not fit the memory OpenKumite gives a pak builder.
struct Part {
    track: Track,
    lba: u32,
    idle: Mutex<Vec<Iso>>, // one for each thread that reads
}

impl Part {
    fn read(&self, at: usize, size: usize) -> Result<Vec<u8>> {
        let idle = || self.idle.lock().unwrap_or_else(|e| e.into_inner());
        let kept = idle().pop();
        let mut iso = kept.map_or_else(|| Iso::open(&self.track), Ok)?;
        let skip = at % 2048;
        let mut data = iso.read_file(self.lba + (at / 2048) as u32, (skip + size) as u32)?;
        idle().push(iso);
        data.drain(..skip.min(data.len()));
        Ok(data)
    }
}

/// Opus "siff" resource archive.
pub struct Rbb {
    file: Part,
    base: usize,
    entries: Vec<(usize, u32)>,
    pub types: Vec<String>,
    names: HashMap<u32, usize>,
}

impl Rbb {
    fn new(file: Part, size: usize) -> Result<Rbb> {
        let head = file.read(0, size.min(1 << 20))?; // the lists before the data are some 100 KB
        let mut r = Rbb { file, base: 0, entries: vec![], types: vec![], names: HashMap::new() };
        if head.get(..4) != Some(b"siff") {
            bail!("not an RBB archive");
        }
        let mut o = 0x80;
        while r.base == 0 {
            let tag = head.get(o..o + 4).context("RBB archive has no data chunk")?;
            let (len, d) = (u32_at(&head, o + 4) as usize, o + 8);
            match tag {
                b"RIDX" => {
                    r.entries = (0..len / 8)
                        .map(|i| (u32_at(&head, d + i * 8) as usize, u32_at(&head, d + i * 8 + 4)))
                        .collect()
                }
                b"TYPE" => {
                    r.types = (0..len / 4)
                        .map(|i| String::from_utf8_lossy(&head[d + i * 4..d + i * 4 + 3]).into_owned())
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

    /// A resource. Panics if the image is damaged there: a file made without it would be wrong, and `archive` has
    /// refused images that are cut short.
    pub fn get(&self, id: usize) -> Vec<u8> {
        self.start(id, usize::MAX)
    }

    /// No more than its first `most` bytes.
    pub fn start(&self, id: usize, most: usize) -> Vec<u8> {
        let (off, size) = self.entries[id]; // top bit of size = zlib
        let (packed, size) = (size >> 31 == 1, (size & 0x7fff_ffff) as usize);
        let part = if packed { size.min(most.saturating_add(4096)) } else { size.min(most) };
        let raw = self.file.read(self.base + off, part).unwrap_or_else(|e| panic!("resource {id}: {e:#}"));
        assert_eq!(raw.len(), part, "resource {id}: the disc image is cut short");
        if !packed {
            return raw;
        }
        let mut out = vec![];
        if let Err(e) = flate2::read::ZlibDecoder::new(&raw[..]).take(most as u64).read_to_end(&mut out) {
            eprintln!("resource {id}: damaged zlib data ({e}), {} bytes recovered", out.len());
        }
        out
    }
}
