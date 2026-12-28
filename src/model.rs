//! MFZQ geometry (skm, shm, cmx, qmx, dma): bones, materials and VIF-packed triangle strips.
use crate::{disc::*, tex::chunks};
use glam::{Mat4, Vec3};

pub struct Bone {
    pub name: String,
    pub parent: Option<usize>,
    pub local: Mat4,
    pub inv_bind: Mat4,
}

#[derive(Clone, Copy, PartialEq)]
pub enum Blend {
    None,
    Normal,
    Add,
    Subtract,
}

pub struct Material {
    pub name: String,
    pub texture: Option<String>,
    pub blend: Blend,
}

#[derive(Clone, Default)]
pub struct Vertex {
    pub pos: Vec3,
    pub normal: Option<Vec3>,
    pub uv: [f32; 2],
    pub color: Option<[u8; 3]>, // 0x80 = neutral
    pub joints: [(usize, f32); 3],
}

pub struct Part {
    pub material: usize,
    pub verts: Vec<Vertex>,
    pub tris: Vec<[u32; 3]>,
}

pub struct Model {
    pub bones: Vec<Bone>,
    pub materials: Vec<Material>,
    pub parts: Vec<Part>,
}

fn mat4(b: &[u8], o: usize) -> Mat4 {
    // row vectors in memory order are exactly glam's column vectors
    Mat4::from_cols_array(&std::array::from_fn(|i| f32_at(b, o + i * 4)))
}

pub fn parse(b: &[u8]) -> Option<Model> {
    if b.get(..4) != Some(b"MFZQ") {
        return None;
    }
    let ch = chunks(b);
    let find = |t: u16| ch.iter().find(|c| c.0 == t).map(|c| (c.1, c.2 + 0x20));
    let (n, o) = find(2)?;
    let bones: Vec<Bone> = (0..n)
        .map(|i| o + i * 0xd0)
        .map(|p| Bone {
            name: str_at(b, p, 64),
            parent: usize::try_from(u32_at(b, p + 0x40) as i32).ok(),
            local: mat4(b, p + 0x50),
            inv_bind: mat4(b, p + 0x90),
        })
        .collect();
    let textures: Vec<String> =
        find(4).map_or(vec![], |(n, o)| (0..n).map(|i| str_at(b, o + i * 0x90 + 64, 64)).collect());
    let (n, o) = find(3)?;
    let materials = (0..n)
        .map(|i| o + i * 0x180)
        .map(|p| Material {
            name: str_at(b, p, 64),
            // shortcut: only the first of up to two texture layers is exported, add the second if reflections matter
            texture: (u32_at(b, p + 0x40) > 0).then(|| textures.get(u16_at(b, p + 0x50) as usize).cloned()).flatten(),
            blend: match (b[p + 0x46], b[p + 0x44]) {
                // GS ALPHA register
                (0, _) => Blend::None,
                (_, 0x68) => Blend::Add,
                (_, 0xa1) => Blend::Subtract,
                _ => Blend::Normal,
            },
        })
        .collect();
    let palette = find(0x408).map_or(0, |c| c.1);
    let mut parts = vec![];
    for &(_, _, c) in ch.iter().filter(|c| c.0 == 0xe) {
        let h = u32_at(b, c + 8) as usize;
        let [material, packets, start, count] = [1, 2, 7, 8].map(|i| u32_at(b, h + i * 4) as usize);
        let bone = |code: u32| -> Option<usize> {
            let i = ((code & 0x3fff).checked_sub(0x100)? / 8) as usize;
            Some(u16_at(b, palette + (start + i.min(count.saturating_sub(1))) * 2) as usize)
        };
        parts.push(geometry(b, h + 0x80, packets, material, bone));
    }
    Some(Model { bones, materials, parts })
}

fn geometry(b: &[u8], mut p: usize, packets: usize, material: usize, bone: impl Fn(u32) -> Option<usize>) -> Part {
    let mut part = Part { material, verts: vec![], tris: vec![] };
    let (mut done, mut count) = (0, 0);
    while done < packets && p < b.len() {
        let w = u32_at(b, p);
        let (cmd, num) = (
            w >> 24 & 0x7f,
            match w >> 16 & 0xff {
                0 => 256,
                n => n as usize,
            },
        );
        p += 4;
        match cmd {
            0x20 => p += 4,         // STMASK
            0x30 | 0x31 => p += 16, // STROW, STCOL
            0x60.. => {
                match w & 0x3ff {
                    1 => count = (u32_at(b, p) & 0x7fff) as usize,
                    2 if count > 0 => {
                        strip(b, p, count, num / count, &bone, &mut part);
                        done += 1;
                    }
                    _ => {}
                }
                p += ((32 >> (cmd & 3)) * ((cmd as usize >> 2 & 3) + 1) * num).div_ceil(32) * 4;
            }
            _ => {}
        }
    }
    part
}

/// One vertex packet = one triangle strip, 2 to 4 quadwords per vertex.
fn strip(b: &[u8], p: usize, count: usize, quads: usize, bone: &impl Fn(u32) -> Option<usize>, part: &mut Part) {
    let first = part.verts.len() as u32;
    for i in 0..count {
        let q = |quad: usize, k: usize| p + (i * quads + quad) * 16 + k * 4;
        let f = |quad: usize, k: usize| f32_at(b, q(quad, k));
        let v3 = |quad: usize| Vec3::new(f(quad, 0), f(quad, 1), f(quad, 2));
        let root = bone(0x100).unwrap_or(0);
        let mut v = Vertex { joints: [(root, 1.0), (0, 0.0), (0, 0.0)], ..Default::default() };
        // bit 7: no triangle ends here, bit 6: reversed winding
        let flags = if quads == 2 {
            // static: colour bytes hide in the low mantissa bits, position in the spare slots
            v.pos = Vec3::new(f(0, 3), f(1, 2), f(1, 3));
            v.uv = [f(1, 0), f(1, 1)];
            v.color = Some([b[q(0, 0)], b[q(0, 1)], b[q(0, 2)]]);
            b[q(1, 1)]
        } else {
            let base = quads - 3;
            let code = u32_at(b, q(base + 2, 3));
            v.pos = v3(base + 2);
            v.uv = [f(base, 0), f(base, 1)];
            let unit = |c: f32| (c * 128.0).round().clamp(0.0, 255.0) as u8;
            if code >> 16 == 0x4000 {
                v.color = Some([0, 1, 2].map(|k| unit(f(base + 1, k)))); // prelit: colour instead of normal
            } else {
                v.normal = Some(v3(base + 1).normalize_or_zero());
            }
            v.joints[0] = (bone(code).unwrap_or(root), f(base, 3));
            if let Some(j) = bone(u32_at(b, q(base, 2))) {
                v.joints[1] = (j, f(base + 1, 3));
            }
            if quads == 4 && f(0, 3) == 0.5 {
                v.color = Some([0, 1, 2].map(|k| unit(f(0, k) * 2.0)));
            } else if quads == 4 {
                v.joints[2] = (bone(u32_at(b, q(0, 0))).unwrap_or(0), f(0, 1));
            }
            v.joints.iter_mut().for_each(|j| j.1 = if j.1.is_finite() { j.1.clamp(0.0, 1.0) } else { 0.0 });
            let sum: f32 = v.joints.iter().map(|j| j.1).sum();
            if sum < 0.01 {
                v.joints[0].1 = 1.0;
            } else {
                v.joints.iter_mut().for_each(|j| j.1 /= sum);
            }
            (code >> 8) as u8
        };
        part.verts.push(v);
        if i < 2 || flags & 0x80 != 0 {
            continue;
        }
        let mut t = [2, 1, 0].map(|k| first + i as u32 - k);
        let c = t.map(|k| &part.verts[k as usize]);
        let face = (c[1].pos - c[0].pos).cross(c[2].pos - c[0].pos);
        if face.length_squared() == 0.0 {
            continue;
        }
        let shade: Vec3 = c.iter().filter_map(|v| v.normal).sum();
        let facing = face.dot(shade);
        if if facing == 0.0 { flags & 0x40 == 0 } else { facing < 0.0 } {
            t.swap(1, 2);
        }
        part.tris.push(t);
    }
}
