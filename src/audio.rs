//! PS2 SPU ADPCM: streamed music and voices (GZMVS.RBB) and in-memory sound banks (RES.RBB "gzl").
use crate::disc::*;
use ok_converter_common::io::{StdFs, Vfs};
use rayon::prelude::*;
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet},
    io::Write,
    process::{Command, Stdio},
};

/// Decodes 16-byte blocks until the end flag.
fn adpcm(blocks: impl Iterator<Item = impl AsRef<[u8]>>) -> Vec<i16> {
    const F: [(i32, i32); 5] = [(0, 0), (60, 0), (115, -52), (98, -55), (122, -60)];
    let (mut a, mut b, mut out) = (0i32, 0i32, vec![]);
    for blk in blocks {
        let blk = blk.as_ref();
        if blk.len() < 16 || blk[1] == 7 {
            break;
        }
        let (shift, f) = ((blk[0] & 15).min(12), F[(blk[0] >> 4).min(4) as usize]);
        for n in blk[2..16].iter().flat_map(|c| [c & 15, c >> 4]) {
            let s = (((n as i32) << 28 >> 16) >> shift) + ((a * f.0 + b * f.1 + 32) >> 6);
            (a, b) = (s.clamp(-32768, 32767), a);
            out.push(a as i16);
        }
        if blk[1] & 1 != 0 {
            break;
        }
    }
    out
}

pub fn wav(channels: &[Vec<i16>], rate: u32) -> Vec<u8> {
    let n = channels.iter().map(Vec::len).max().unwrap_or(0);
    let (ch, bytes) = (channels.len() as u32, (n * channels.len() * 2) as u32);
    let mut w = b"RIFF".to_vec();
    w.extend((36 + bytes).to_le_bytes());
    w.extend(b"WAVEfmt \x10\0\0\0\x01\0");
    w.extend((ch as u16).to_le_bytes());
    w.extend(rate.to_le_bytes());
    w.extend((rate * ch * 2).to_le_bytes());
    w.extend((ch as u16 * 2).to_le_bytes());
    w.extend(b"\x10\0data");
    w.extend(bytes.to_le_bytes());
    for i in 0..n {
        channels.iter().for_each(|c| w.extend(c.get(i).copied().unwrap_or(0).to_le_bytes()));
    }
    w
}

/// Stream list text -> (name, stereo) in archive order.
pub fn stream_names(list: &[u8]) -> Vec<(String, bool)> {
    String::from_utf8_lossy(list)
        .lines()
        .filter_map(|l| {
            let (n, ch) = l.trim().split_once(".ads ")?;
            Some((n.into(), ch.trim() == "2"))
        })
        .collect()
}

/// Music as Ogg Opus through ffmpeg: the file it wrote.
pub fn opus(out: &StdFs, name: &str, pcm: &[Vec<i16>]) -> Result<String> {
    let file = format!("music/{name}.ogg");
    std::fs::create_dir_all(out.path("music"))?;
    let mut p = Command::new("ffmpeg")
        .args(["-v", "error", "-y", "-i", "-", "-c:a", "libopus", "-b:a", "160k"])
        .arg(out.path(&file))
        .stdin(Stdio::piped())
        .spawn()
        .context("cannot run ffmpeg")?;
    p.stdin.take().context("no pipe to ffmpeg")?.write_all(&wav(pcm, RATE))?;
    if !p.wait()?.success() {
        bail!("ffmpeg failed on {name}");
    }
    Ok(file)
}

pub const RATE: u32 = 48000; // the game starts every stream at SPU pitch 0x1000

/// Writes a song (its name, its two channels) and returns the file.
pub type Song<'a> = &'a (dyn Fn(&str, &[Vec<i16>]) -> Result<String> + Sync);

/// Returns (music manifest, voice manifest).
pub fn streams(r: &Rbb, out: &dyn Vfs, song: Song) -> Result<(Value, Vec<Value>)> {
    let names = stream_names(&r.get(0));
    if names.len() + 1 != r.len() {
        bail!("stream list does not match the archive");
    }
    let items = names
        .par_iter()
        .enumerate()
        .map(|(i, (name, stereo))| -> Result<Value> {
            let b = r.get(i + 1);
            let half = 0x2000; // left and right alternate every 8 KiB
            let pcm: Vec<Vec<i16>> = if *stereo {
                (0..2).map(|c| adpcm(b.chunks(half).skip(c).step_by(2).flat_map(|k| k.chunks(16)))).collect()
            } else {
                vec![adpcm(b.chunks(16))]
            };
            let secs = pcm[0].len() as f32 / RATE as f32;
            let file = if *stereo {
                song(name, &pcm)?
            } else {
                let file = format!("sfx/voices/{name}.wav");
                out.write(&file, &wav(&pcm, RATE))?;
                file
            };
            Ok(json!({"file": file, "name": name, "secs": secs, "stereo": stereo}))
        })
        .collect::<Result<Vec<_>>>()?;
    let (music, mut voices): (Vec<_>, Vec<_>) = items.into_iter().partition(|v| v["stereo"] == true);
    voices.iter_mut().for_each(|v| {
        v["group"] = if v["name"].as_str().is_some_and(|n| n.starts_with("sys")) {
            "Announcer / system voice"
        } else {
            "Fighter voice"
        }
        .into()
    });
    Ok((json!(music), voices))
}

/// Sound banks exist once per fighter pairing, so the same samples repeat hundreds of times: write each once.
pub fn banks(r: &Rbb, out: &dyn Vfs) -> Result<Vec<Value>> {
    type Use = (Vec<(usize, usize)>, usize, u32); // pairings, slot, rate
    let mut pairs = vec![];
    for a in 0..100 {
        for b in 0..100 {
            pairs.extend(r.find(&format!("gzsnd_{a:02}_{b:02}_se_gzl")).map(|id| (a, b, id)));
        }
    }
    type Found = (Vec<u8>, (usize, usize), usize, u32); // sample, pairing, slot, rate
    let found: Vec<Vec<Found>> = pairs
        .par_iter()
        .map(|&(a, b, id)| {
            let d = r.get(id);
            let [body, size, head] = [0x2c, 0x30, 0x34].map(|o| u32_at(&d, o) as usize);
            let (body, head) = (body + 0x80, head + 0x80);
            let Some(vagi) = (head..d.len().min(head + 0x400)).step_by(16).find(|&o| d[o..].starts_with(b"IECSigaV"))
            else {
                return vec![];
            };
            (0..=u32_at(&d, vagi + 12) as usize)
                .filter_map(|slot| {
                    let p = u32_at(&d, vagi + 16 + slot * 4) as usize;
                    let v = vagi + p;
                    let data = d.get(body + u32_at(&d, v) as usize..body + size).filter(|_| p != 0xffff_ffff)?;
                    let end = data
                        .chunks(16)
                        .position(|c| c.len() < 16 || c[1] & 1 != 0)
                        .map_or(data.len(), |i| (i + 1) * 16)
                        .min(data.len());
                    Some((data[..end].to_vec(), (a, b), slot, u16_at(&d, v + 4) as u32))
                })
                .collect()
        })
        .collect();
    let mut uses: BTreeMap<(Vec<u8>, u32), Use> = BTreeMap::new(); // ordered, so names are the same every run
    for (data, pair, slot, rate) in found.into_iter().flatten() {
        uses.entry((data, rate)).or_insert((vec![], slot, rate)).0.push(pair);
    }
    let mut named: BTreeMap<String, (Vec<u8>, u32, String)> = BTreeMap::new();
    for ((data, _), (pairs, slot, rate)) in uses {
        // a sample in every bank of one fighter, and only there, belongs to that fighter
        let owners = pairs.iter().map(|&(a, b)| BTreeSet::from([a, b])).reduce(|x, y| &x & &y).unwrap_or_default();
        let (tag, group) = match owners.first() {
            _ if pairs.contains(&(0, 0)) => ("system".into(), "System".into()),
            Some(c) => (format!("c{c:02}"), format!("Fighter c{c:02}")),
            None => ("common".into(), "Common hits and moves".to_string()),
        };
        let mut name = format!("{tag}_{slot:03}");
        while named.contains_key(&name) {
            name.push('b');
        }
        named.insert(name, (data, rate, group));
    }
    println!("  {} banks, {} unique sounds", pairs.len(), named.len());
    named
        .par_iter()
        .map(|(name, (data, rate, group))| -> Result<Value> {
            let pcm = adpcm(data.chunks(16));
            let file = format!("sfx/effects/{name}.wav");
            let secs = pcm.len() as f32 / *rate as f32;
            out.write(&file, &wav(&[pcm], *rate))?;
            Ok(json!({"file": file, "name": name, "group": group, "secs": secs}))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    #[test]
    fn adpcm_decodes_shift_and_filter() {
        let mut b = [0u8; 16];
        b[0] = 0x0c; // filter 0, shift 12: nibbles are the samples
        b[2] = 0xf1;
        assert_eq!(super::adpcm([b].iter())[..3], [1, -1, 0]);
        b[0] = 0x10; // filter 1, shift 0: full scale then 60/64 decay
        b[2] = 0x07;
        assert_eq!(super::adpcm([b].iter())[..3], [28672, 26880, 25200]);
    }
}
