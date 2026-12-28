//! qtx/ctx textures -> RGBA -> PNG.
use crate::disc::*;

pub struct Tex {
    pub name: String,
    pub w: usize,
    pub h: usize,
    pub rgba: Vec<u8>,
}

/// MFZQ chunk list: (type, count, offset).
pub fn chunks(b: &[u8]) -> Vec<(u16, usize, usize)> {
    let (mut o, mut v) = (0x10, vec![]);
    while o + 0x20 <= b.len() {
        let (t, size) = (u16_at(b, o), u32_at(b, o + 4) as usize);
        v.push((t, u16_at(b, o + 2) as usize, o));
        if t == 0xffff || size == 0 {
            break;
        }
        o += size;
    }
    v
}

/// glTF only knows alpha blending: light on black becomes light with alpha, a subtracted picture becomes black with alpha.
pub fn glow_to_alpha(t: &mut Tex, subtract: bool) {
    for c in t.rgba.as_chunks_mut::<4>().0 {
        let a = c[0].max(c[1]).max(c[2]);
        for v in &mut c[..3] {
            *v = if subtract || a == 0 { 0 } else { (*v as u32 * 255 / a as u32) as u8 };
        }
        c[3] = a;
    }
}

pub fn decode(b: &[u8]) -> Option<Tex> {
    let (w, h, psm) = (u32_at(b, 0x30) as usize, u32_at(b, 0x34) as usize, u32_at(b, 0x40));
    let at = |t: u16| chunks(b).iter().find(|c| c.0 == t).map(|c| u32_at(b, c.2 + 8) as usize);
    let px = b.get(at(0x401)? + 0x80..)?; // the pixel block repeats the size in its own header
    if w * h == 0 || w * h > 1 << 24 {
        return None;
    }
    let bits = match psm {
        0 => 32,
        0x13 => 8,
        0x14 => 4,
        _ => return None,
    };
    let px = px.get(..w * h * bits / 8)?;
    let linear =
        || -> Vec<u8> { if bits == 8 { px.to_vec() } else { px.iter().flat_map(|p| [p & 15, p >> 4]).collect() } };
    let rgba: Vec<u8> = if bits == 32 {
        px.to_vec()
    } else {
        let clut = b.get(at(0x402)?..)?.get(..4 << bits)?;
        // only images that fill whole GS pages were pre-swizzled by the original tools
        let swizzled = w >= 128 && h >= if bits == 8 { 64 } else { 128 };
        let idx = if swizzled { unswizzle(px, w, h, bits) } else { linear() };
        idx.iter()
            .flat_map(|&i| {
                // 256-colour palettes are stored in CSM1 order: index bits 3 and 4 swapped
                let i = if bits == 8 { i & 0xe7 | (i & 8) << 1 | (i & 16) >> 1 } else { i } as usize * 4;
                [clut[i], clut[i + 1], clut[i + 2], clut[i + 3]]
            })
            .collect()
    };
    let rgba = rgba.chunks(4).flat_map(|c| [c[0], c[1], c[2], (c[3] as u32 * 255 / 128).min(255) as u8]).collect(); // PS2 alpha: 0x80 = opaque
    Some(Tex { name: str_at(b, 0x60, 32).trim_end_matches(".qtx").into(), w, h, rgba })
}

pub fn png(t: &Tex) -> Result<Vec<u8>> {
    let mut out = vec![];
    let mut e = png::Encoder::new(&mut out, t.w as u32, t.h as u32);
    e.set_color(png::ColorType::Rgba);
    e.write_header()?.write_image_data(&t.rgba)?;
    Ok(out)
}

/// Index textures are uploaded to the GS as PSMCT32, one 8 KiB page after another,
/// so their bytes sit in the file in that layout.
/// Rebuilds GS memory from it and reads it back as PSMT8/PSMT4 (one index per output byte).
fn unswizzle(px: &[u8], w: usize, h: usize, bits: usize) -> Vec<u8> {
    const BLOCK32: [[usize; 8]; 4] = [
        [0, 1, 4, 5, 16, 17, 20, 21],
        [2, 3, 6, 7, 18, 19, 22, 23],
        [8, 9, 12, 13, 24, 25, 28, 29],
        [10, 11, 14, 15, 26, 27, 30, 31],
    ];
    const BLOCK4: [[usize; 4]; 8] = [
        [0, 2, 8, 10],
        [1, 3, 9, 11],
        [4, 6, 12, 14],
        [5, 7, 13, 15],
        [16, 18, 24, 26],
        [17, 19, 25, 27],
        [20, 22, 28, 30],
        [21, 23, 29, 31],
    ];
    let pages = (w / 128).max(1); // both views of a page are 128 indices wide
    let mut mem = vec![0u8; px.len().next_multiple_of(8192)];
    for (i, c) in px.as_chunks::<4>().0.iter().enumerate() {
        let (x, y) = (i % 64, i % 2048 / 64);
        let word = (y % 8 / 2) * 16 + (x % 8 / 2) * 4 + (y % 2) * 2 + x % 2;
        let a = i / 2048 * 8192 + BLOCK32[y / 8][x / 8] * 256 + word * 4;
        mem[a..a + 4].copy_from_slice(c);
    }
    (0..w * h)
        .map(|i| {
            let (x, y) = (i % w, i / w);
            // columns are 4 rows high; halves of a row swap in rows 2-3, and again in odd columns
            let (col, row) = (y % 16 / 4, y % 4);
            let low = row / 2;
            let k = (x % 8) ^ if (low == 1) != (col % 2 == 1) { 4 } else { 0 };
            if bits == 8 {
                let block = (y / 64 * pages + x / 128) * 8192 + BLOCK32[y % 64 / 16][x % 128 / 16] * 256;
                mem[block + col * 64 + row % 2 * 8 + low + k % 2 * 4 + k / 2 % 2 * 16 + k / 4 * 32 + x % 16 / 8 * 2]
            } else {
                let block = (y / 128 * pages + x / 128) * 8192 + BLOCK4[y % 128 / 16][x % 128 / 32] * 256;
                let n = col * 128 + row % 2 * 16 + low + k % 2 * 8 + k / 2 % 2 * 32 + k / 4 * 64 + x % 32 / 8 * 2;
                mem[block + n / 2] >> (n % 2 * 4) & 15
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    /// Known GS column tables (first two columns' rows) pin the arithmetic above.
    #[test]
    fn glow_over_background_adds_light() {
        let mut t = super::Tex { name: String::new(), w: 2, h: 1, rgba: vec![100, 50, 0, 255, 0, 0, 0, 255] };
        super::glow_to_alpha(&mut t, false);
        assert_eq!(t.rgba, [255, 127, 0, 100, 0, 0, 0, 0]);
    }

    #[test]
    fn unswizzle_matches_gs_tables() {
        // identity upload: each index' value reveals its GS address inside block 0
        let mut px = vec![0u8; 128 * 64];
        for y in 0..8 {
            for x in 0..8 {
                let word = (y / 2) * 16 + (x / 2) * 4 + (y % 2) * 2 + x % 2;
                for b in 0..4 {
                    px[(y * 64 + x) * 4 + b] = (word * 4 + b) as u8;
                }
            }
        }
        let o = super::unswizzle(&px, 128, 64, 8);
        let row = |y: usize| o[y * 128..y * 128 + 16].to_vec();
        assert_eq!(row(0), [0, 4, 16, 20, 32, 36, 48, 52, 2, 6, 18, 22, 34, 38, 50, 54]);
        assert_eq!(row(1), [8, 12, 24, 28, 40, 44, 56, 60, 10, 14, 26, 30, 42, 46, 58, 62]);
        assert_eq!(row(2), [33, 37, 49, 53, 1, 5, 17, 21, 35, 39, 51, 55, 3, 7, 19, 23]);
        assert_eq!(row(3), [41, 45, 57, 61, 9, 13, 25, 29, 43, 47, 59, 63, 11, 15, 27, 31]);
        assert_eq!(row(4), [96, 100, 112, 116, 64, 68, 80, 84, 98, 102, 114, 118, 66, 70, 82, 86]);
        assert_eq!(row(6), [65, 69, 81, 85, 97, 101, 113, 117, 67, 71, 83, 87, 99, 103, 115, 119]);
        assert_eq!(row(8)[..2], [128, 132]);
    }
}
