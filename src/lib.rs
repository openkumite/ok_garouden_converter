//! The converter as a library: `main.rs` is its command line, ok_garouden_pak_builder builds OpenKumite's pak with it.
pub mod audio;
pub mod disc;
mod glb;
mod model;
mod motion;
pub mod scenes;
pub mod tables;
mod tex;
pub mod video;
use disc::*;
use ok_converter_common::disc::Disc as Image;

/// The game's disc, its two archives read.
pub struct Garouden {
    pub disc: Disc,
    pub res: Rbb,
    pub streams: Rbb,
}

impl Garouden {
    pub fn open(image: &Image) -> Result<Garouden> {
        let wrong = "this is not Garouden Breakblow: Fist or Twist (Japan), SLPS-25747";
        let disc = Disc::open(image)?;
        let res = Rbb::new(disc.read("RES.RBB").context(wrong)?)?.with_names(&disc.read("RES.RID")?);
        if res.find("c01_c01_skin_c01_v01_1P_start") != Some(0) || res.len() != 8572 {
            bail!(wrong); // the resource numbers in the code are this disc's
        }
        let streams = Rbb::new(disc.read("GZMVS.RBB")?)?;
        Ok(Garouden { disc, res, streams })
    }
}
