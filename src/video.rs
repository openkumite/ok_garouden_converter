//! PSS movies (MPEG-2 program stream with Sony "SShd" audio) -> H.264 MP4 through ffmpeg.
use crate::{audio, disc::*};
use ok_converter_common::io::StdFs;
use rayon::prelude::*;
use serde_json::{Value, json};
use std::process::Command;

/// Collects the private-stream audio, which ffmpeg does not recognise.
fn sound(b: &[u8]) -> Result<Vec<u8>> {
    let (mut o, mut a) = (0, vec![]);
    while o + 14 < b.len() && b[o..o + 3] == [0, 0, 1] {
        match b[o + 3] {
            0xba => o += 14 + (b[o + 13] & 7) as usize,
            0xb9 => break,
            id => {
                let end = o + 6 + u16::from_be_bytes([b[o + 4], b[o + 5]]) as usize;
                if id == 0xbd {
                    let start = o + 9 + b[o + 8] as usize + 4; // PES header, then a 4-byte substream tag
                    a.extend_from_slice(b.get(start..end).context("movie file is cut short")?);
                }
                o = end;
            }
        }
    }
    if !a.starts_with(b"SShd") || u32_at(&a, 8) != 1 {
        bail!("movie audio is not 16-bit PCM");
    }
    let [rate, channels, block] = [12, 16, 20].map(|i| u32_at(&a, i) as usize);
    let body = &a[u32_at(&a, 4) as usize + 16..];
    let pcm: Vec<Vec<i16>> = (0..channels)
        .map(|c| {
            body.chunks(block)
                .skip(c)
                .step_by(channels)
                .flat_map(|k| k.as_chunks::<2>().0.iter().map(|s| i16::from_le_bytes(*s)))
                .collect()
        })
        .collect();
    Ok(audio::wav(&pcm, rate as u32))
}

pub fn convert(disc: &Disc, out: &StdFs) -> Result<Value> {
    let dir = out.path("video");
    std::fs::create_dir_all(&dir)?;
    let list = [("ROSI_OP", "Opening movie"), ("EDMV", "Ending movie"), ("EDMV_01", "Ending movie, alternate")];
    let items = list
        .par_iter()
        .map(|(name, title)| -> Result<Value> {
            let data = disc.read(&format!("{name}.PSS"))?;
            let (pss, wav) = (dir.join(format!("{name}.pss.tmp")), dir.join(format!("{name}.wav.tmp")));
            std::fs::write(&wav, sound(&data)?)?;
            std::fs::write(&pss, data)?;
            let done = Command::new("ffmpeg")
                .args(["-v", "error", "-nostdin", "-y", "-f", "mpeg", "-i"])
                .arg(&pss)
                .args(["-f", "wav", "-i"])
                .arg(&wav)
                .args([
                    "-map",
                    "0:v",
                    "-map",
                    "1:a",
                    "-c:v",
                    "libx264",
                    "-crf",
                    "19",
                    "-preset",
                    "medium",
                    "-pix_fmt",
                    "yuv420p",
                    "-c:a",
                    "aac",
                    "-b:a",
                    "192k",
                    "-movflags",
                    "+faststart",
                ])
                .arg(dir.join(format!("{name}.mp4")))
                .status()
                .context("cannot run ffmpeg");
            std::fs::remove_file(&pss)?;
            std::fs::remove_file(&wav)?;
            if !done?.success() {
                bail!("ffmpeg failed on {name}");
            }
            println!("  video/{name}.mp4");
            Ok(json!({"file": format!("video/{name}.mp4"), "name": title}))
        })
        .collect::<Result<Vec<_>>>()?;
    Ok(json!(items))
}
