//! `garouden_convert DISC OUT [PARTS]` (README.md).
use anyhow::{Result, bail};
use ok_converter_common::disc::Disc as Image;
use ok_converter_common::io::{StdFs, Vfs, print_line};
use ok_garouden_converter::{Garouden, audio, scenes, tables, video};
use std::path::Path;

const PARTS: [&str; 6] = ["models", "arenas", "images", "vfx", "audio", "video"];

fn main() -> Result<()> {
    let args: Vec<String> = std::env::args().collect();
    let [_, image, out, parts @ ..] = &args[..] else {
        bail!("usage: garouden_convert <disc image> <output folder> [{}]", PARTS.join(" "));
    };
    if let Some(p) = parts.iter().find(|p| !PARTS.contains(&p.as_str())) {
        bail!("unknown part {p}; there are {}", PARTS.join(", "));
    }
    let want = |p: &str| parts.is_empty() || parts.iter().any(|x| x == p);
    std::fs::create_dir_all(out)?;
    let Garouden { disc, res, streams } =
        Garouden::open(&Image::open_path_in(image.as_ref(), Path::new(out), &print_line)?)?;
    let out = &StdFs(out.into());
    let save = |name: &str, v: serde_json::Value| out.write(&format!("{name}.json"), v.to_string().as_bytes());
    let names = tables::fighter_names(&res, &audio::stream_names(&streams.get(0)));
    if want("models") {
        println!("models");
        let mut v = scenes::fighters(&res, out, &names)?;
        v.extend(scenes::others(&res, out)?);
        save("models", v.into())?;
    }
    if want("arenas") {
        println!("arenas");
        save("arenas", scenes::arenas(&res, out)?)?;
    }
    if want("images") {
        println!("images");
        save("images", scenes::images(&res, out, 0..res.len())?)?;
    }
    if want("vfx") {
        println!("vfx");
        save("vfx", tables::effects(&res, out)?)?;
    }
    if want("audio") {
        println!("audio");
        let (music, mut sfx) = audio::streams(&streams, out, &|name, pcm| audio::opus(out, name, pcm))?;
        sfx.extend(audio::banks(&res, out)?);
        save("music", music)?;
        save("sfx", sfx.into())?;
    }
    if want("video") {
        println!("video");
        save("video", video::convert(&disc, out)?)?;
    }
    Ok(())
}
