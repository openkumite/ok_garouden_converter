//! Minimal binary glTF 2.0 writer for the converted models.
use crate::{model::*, motion::Pose, tex::Tex};
use glam::{Mat4, Quat, Vec3};
use serde_json::{Value, json};
use std::collections::{BTreeMap, HashMap};

#[derive(Default)]
pub struct Glb {
    bin: Vec<u8>,
    accessors: Vec<Value>,
    nodes: Vec<Value>,
    meshes: Vec<Value>,
    skins: Vec<Value>,
    images: Vec<Value>,
    views: Vec<Value>, // images and geometry; animation data shares view 0, the whole buffer
    materials: Vec<Value>,
    animations: Vec<Value>,
    texture_ids: HashMap<(usize, String), Option<(usize, bool)>>,
    material_ids: HashMap<String, usize>,
    times: HashMap<Vec<u32>, usize>,
}

pub struct Placed {
    pub joints: Vec<usize>, // node of every bone
    pub rest: Vec<Pose>,
}

fn pose_of(m: Mat4) -> Pose {
    let (s, q, t) = m.to_scale_rotation_translation();
    // menu parts scaled to nothing have no rotation to recover
    (t, if q.is_finite() { q.normalize() } else { Quat::IDENTITY }, s)
}

impl Glb {
    pub fn node(&mut self, v: Value) -> usize {
        self.nodes.push(v);
        self.nodes.len() - 1
    }

    pub fn adopt(&mut self, parent: usize, child: usize) {
        let kids = &mut self.nodes[parent]["children"];
        match kids.as_array_mut() {
            Some(a) => a.push(json!(child)),
            None => *kids = json!([child]),
        }
    }

    fn accessor(&mut self, bytes: &[u8], count: usize, kind: &str, component: u32, extra: Value) -> usize {
        let mut a = json!({"bufferView": 0, "byteOffset": self.bin.len(), "componentType": component, "count": count, "type": kind});
        if let (Some(a), Some(e)) = (a.as_object_mut(), extra.as_object()) {
            a.extend(e.clone());
        }
        self.bin.extend_from_slice(bytes);
        self.bin.resize(self.bin.len().next_multiple_of(4), 0);
        self.accessors.push(a);
        self.accessors.len() - 1
    }

    /// Gives a geometry accessor its own buffer view, as glTF demands (34962 = vertices, 34963 = indices, 0 = other).
    fn own_view(&mut self, i: usize, target: u32) -> usize {
        let at = self.accessors[i]["byteOffset"].take();
        let mut view =
            json!({"buffer": 0, "byteLength": self.bin.len() - at.as_u64().unwrap_or(0) as usize, "byteOffset": at});
        if target > 0 {
            view["target"] = json!(target);
        }
        self.views.push(view);
        self.accessors[i]["bufferView"] = json!(self.views.len());
        self.accessors[i]["byteOffset"] = json!(0);
        i
    }

    fn floats(&mut self, v: impl Iterator<Item = f32>, count: usize, kind: &str, extra: Value) -> usize {
        let b: Vec<u8> = v.flat_map(f32::to_le_bytes).collect();
        self.accessor(&b, count, kind, 5126, extra)
    }

    /// Texture lookup: `scope` separates resource groups that reuse the same texture names.
    fn texture(
        &mut self,
        scope: usize,
        name: &str,
        blend: Blend,
        load: &dyn Fn(&str) -> Option<Tex>,
    ) -> Option<(usize, bool)> {
        let glow = matches!(blend, Blend::Add | Blend::Subtract);
        let key = if glow { format!("{name}+{}", blend as u8) } else { name.to_string() };
        if let Some(t) = self.texture_ids.get(&(scope, key.clone())) {
            return *t;
        }
        let r = load(name).and_then(|mut t| {
            if glow {
                crate::tex::glow_to_alpha(&mut t, blend == Blend::Subtract);
            }
            let png = crate::tex::png(&t).inspect_err(|e| eprintln!("texture {name}: {e}")).ok()?;
            self.views.push(json!({"buffer": 0, "byteOffset": self.bin.len(), "byteLength": png.len()}));
            self.bin.extend(png);
            self.bin.resize(self.bin.len().next_multiple_of(4), 0);
            self.images.push(json!({"name": t.name, "mimeType": "image/png", "bufferView": self.views.len()}));
            Some((self.images.len() - 1, t.rgba.chunks(4).any(|c| c[3] < 250)))
        });
        self.texture_ids.insert((scope, key), r);
        r
    }

    fn material(&mut self, scope: usize, m: &Material, unlit: bool, load: &dyn Fn(&str) -> Option<Tex>) -> usize {
        let tex = m.texture.as_ref().and_then(|t| self.texture(scope, t, m.blend, load));
        let mut v = json!({"name": m.name, "doubleSided": true, "pbrMetallicRoughness": {"metallicFactor": 0, "roughnessFactor": 0.85}});
        if let Some((i, alpha)) = tex {
            v["pbrMetallicRoughness"]["baseColorTexture"] = json!({"index": i});
            if m.blend != Blend::None {
                v["alphaMode"] = json!("BLEND");
            } else if alpha {
                v["alphaMode"] = json!("MASK");
            }
        }
        if unlit {
            v["extensions"] = json!({"KHR_materials_unlit": {}});
        }
        *self.material_ids.entry(v.to_string()).or_insert_with(|| {
            self.materials.push(v);
            self.materials.len() - 1
        })
    }

    /// Adds the bones as nodes under `parent`.
    pub fn skeleton(&mut self, parent: usize, bones: &[Bone]) -> Placed {
        let rest: Vec<Pose> = bones.iter().map(|b| pose_of(b.local)).collect();
        let first = self.nodes.len();
        for (b, (t, q, s)) in bones.iter().zip(&rest) {
            self.node(
                json!({"name": b.name, "translation": t.to_array(), "rotation": q.to_array(), "scale": s.to_array()}),
            );
        }
        for (i, b) in bones.iter().enumerate() {
            self.adopt(b.parent.map_or(parent, |p| first + p), first + i);
        }
        Placed { joints: (first..first + bones.len()).collect(), rest }
    }

    /// Adds a model's geometry: one mesh per bone if every triangle is rigid, otherwise one skinned mesh.
    /// `joints` maps the model's bones to nodes.
    #[allow(clippy::too_many_arguments)]
    pub fn mesh(
        &mut self,
        name: &str,
        model: &Model,
        joints: &[usize],
        skin_parent: usize,
        scope: usize,
        unlit: bool,
        load: &dyn Fn(&str) -> Option<Tex>,
    ) {
        let lead = |v: &Vertex| v.joints.iter().find(|j| j.1 > 0.995).map(|j| j.0);
        let rigid = model.parts.iter().all(|p| {
            p.tris.iter().all(|t| {
                let [a, b, c] = t.map(|i| lead(&p.verts[i as usize]));
                a.is_some() && a == b && b == c
            })
        });
        let mut groups: BTreeMap<Option<usize>, BTreeMap<usize, Vec<Vertex>>> = BTreeMap::new();
        for p in &model.parts {
            for v in p.tris.iter().flatten().map(|&i| &p.verts[i as usize]) {
                let bone = if rigid { lead(v) } else { None };
                groups.entry(bone).or_default().entry(p.material).or_default().push(v.clone());
            }
        }
        for (bone, mats) in groups {
            let to_local = bone.map(|b| model.bones[b].inv_bind);
            let prims: Vec<Value> = mats
                .into_iter()
                .map(|(m, verts)| {
                    let mut p = self.primitive(verts, to_local, bone.is_none(), model.bones.len());
                    let prelit = unlit || p["attributes"].get("NORMAL").is_none();
                    if let Some(m) = model.materials.get(m) {
                        p["material"] = json!(self.material(scope, m, prelit, load));
                    }
                    p
                })
                .collect();
            self.meshes.push(json!({"name": name, "primitives": prims}));
            let mesh = self.meshes.len() - 1;
            match bone {
                Some(b) => {
                    let n = self.node(json!({"name": format!("{name}_{}", model.bones[b].name), "mesh": mesh}));
                    self.adopt(joints[b], n);
                }
                None => {
                    let ibm = self.floats(
                        model.bones.iter().flat_map(|b| {
                            let mut m = b.inv_bind.to_cols_array();
                            (m[3], m[7], m[11], m[15]) = (0.0, 0.0, 0.0, 1.0); // glTF requires an exact affine row
                            m
                        }),
                        model.bones.len(),
                        "MAT4",
                        json!({}),
                    );
                    let ibm = self.own_view(ibm, 0);
                    self.skins.push(json!({"joints": joints, "inverseBindMatrices": ibm}));
                    let n = self.node(json!({"name": name, "mesh": mesh, "skin": self.skins.len() - 1}));
                    self.adopt(skin_parent, n);
                }
            }
        }
    }

    fn primitive(&mut self, soup: Vec<Vertex>, to_local: Option<Mat4>, skinned: bool, bones: usize) -> Value {
        let (mut seen, mut idx, mut verts) = (HashMap::new(), Vec::<u32>::new(), Vec::<Vertex>::new());
        for v in soup {
            let key = (
                v.pos.to_array().map(f32::to_bits),
                v.normal.map(|n| n.to_array().map(f32::to_bits)),
                v.uv.map(f32::to_bits),
                v.color,
                v.joints.map(|j| (j.0, j.1.to_bits())),
            );
            idx.push(*seen.entry(key).or_insert_with(|| {
                verts.push(v);
                verts.len() as u32 - 1
            }));
        }
        let n = verts.len();
        let m = to_local.unwrap_or(Mat4::IDENTITY);
        let pos: Vec<Vec3> = verts.iter().map(|v| m.transform_point3(v.pos)).collect();
        let (lo, hi) = pos.iter().fold((Vec3::INFINITY, Vec3::NEG_INFINITY), |(l, h), p| (l.min(*p), h.max(*p)));
        let a = self.floats(
            pos.iter().flat_map(|p| p.to_array()),
            n,
            "VEC3",
            json!({"min": lo.to_array(), "max": hi.to_array()}),
        );
        let mut at = json!({"POSITION": self.own_view(a, 34962)});
        if verts.iter().any(|v| v.normal.is_some()) {
            let normal = |v: &Vertex| m.transform_vector3(v.normal.unwrap_or(Vec3::Y)).normalize_or(Vec3::Y).to_array();
            let a = self.floats(verts.iter().flat_map(normal), n, "VEC3", json!({}));
            at["NORMAL"] = json!(self.own_view(a, 34962));
        }
        let a = self.floats(verts.iter().flat_map(|v| v.uv), n, "VEC2", json!({}));
        at["TEXCOORD_0"] = json!(self.own_view(a, 34962));
        if verts.iter().any(|v| v.color.is_some()) {
            // shortcut: PS2 colours above 0x80 brighten the texture, glTF cannot, so they clamp to neutral
            let linear = |c: u8| ((c as f32 / 128.0).min(1.0).powf(2.2) * 65535.0) as u16;
            let b: Vec<u8> = verts
                .iter()
                .flat_map(|v| {
                    let [r, g, b] = v.color.unwrap_or([128; 3]).map(linear);
                    [r, g, b, 65535]
                })
                .flat_map(u16::to_le_bytes)
                .collect();
            let a = self.accessor(&b, n, "VEC4", 5123, json!({"normalized": true}));
            at["COLOR_0"] = json!(self.own_view(a, 34962));
        }
        if skinned {
            let b: Vec<u8> = verts
                .iter()
                .flat_map(|v| {
                    [0, 1, 2, 3]
                        .map(|i| v.joints.get(i).map_or(0, |j| if j.1 > 0.0 { j.0.min(bones - 1) as u16 } else { 0 }))
                })
                .flat_map(u16::to_le_bytes)
                .collect();
            let a = self.accessor(&b, n, "VEC4", 5123, json!({}));
            at["JOINTS_0"] = json!(self.own_view(a, 34962));
            let a = self.floats(
                verts.iter().flat_map(|v| [v.joints[0].1, v.joints[1].1, v.joints[2].1, 0.0]),
                n,
                "VEC4",
                json!({}),
            );
            at["WEIGHTS_0"] = json!(self.own_view(a, 34962));
        }
        let b: Vec<u8> = idx.iter().flat_map(|i| i.to_le_bytes()).collect();
        let idx = self.accessor(&b, idx.len(), "SCALAR", 5125, json!({}));
        json!({"attributes": at, "indices": self.own_view(idx, 34963)})
    }

    /// `targets`: (node, rest pose, per-frame poses).
    pub fn animation(&mut self, name: &str, fps: f32, targets: &[(usize, Pose, Vec<Pose>)]) {
        let (mut samplers, mut channels) = (vec![], vec![]);
        for (node, rest, poses) in targets {
            let vecs = |g: fn(&Pose) -> Vec3| -> Vec<Vec3> { poses.iter().map(g).collect() };
            let mut add = |glb: &mut Glb, path: &str, keys: Vec<usize>, output: usize| {
                let bits: Vec<u32> = keys.iter().map(|&k| (k as f32 / fps).to_bits()).collect();
                let input = glb.times.get(&bits).copied().unwrap_or_else(|| {
                    let t: Vec<f32> = bits.iter().map(|b| f32::from_bits(*b)).collect();
                    let i = glb.floats(
                        t.iter().copied(),
                        t.len(),
                        "SCALAR",
                        json!({"min": [t[0]], "max": [t[t.len() - 1]]}),
                    );
                    glb.times.insert(bits, i);
                    i
                });
                samplers.push(json!({"input": input, "output": output}));
                channels.push(json!({"sampler": samplers.len() - 1, "target": {"node": node, "path": path}}));
            };
            for (path, v, still, tol) in
                [("translation", vecs(|p| p.0), rest.0, 0.02), ("scale", vecs(|p| p.2), rest.2, 0.002)]
            {
                let keys = reduce(&v, |a, b, u| a.lerp(b, u), |a, b| a.distance(b) < tol);
                if keys.len() == 1 && v[0].distance(still) < tol {
                    continue;
                }
                let out = self.floats(keys.iter().flat_map(|&k| v[k].to_array()), keys.len(), "VEC3", json!({}));
                add(self, path, keys, out);
            }
            let mut q: Vec<Quat> = poses.iter().map(|p| p.1).collect();
            for i in 1..q.len() {
                if q[i].dot(q[i - 1]) < 0.0 {
                    q[i] = -q[i]; // shortest path between neighbours
                }
            }
            let near = |a: Quat, b: Quat| a.dot(b).abs() > 0.999_999; // about 0.16 degrees
            let keys = reduce(&q, |a, b, u| a.lerp(b, u), near);
            if keys.len() == 1 && near(q[0], rest.1) {
                continue;
            }
            let b: Vec<u8> = keys
                .iter()
                .flat_map(|&k| q[k].to_array())
                .flat_map(|c| ((c * 32767.0).round() as i16).to_le_bytes())
                .collect();
            let out = self.accessor(&b, keys.len(), "VEC4", 5122, json!({"normalized": true}));
            add(self, "rotation", keys, out);
        }
        if !channels.is_empty() {
            self.animations.push(json!({"name": name, "samplers": samplers, "channels": channels}));
        }
    }

    pub fn animation_count(&self) -> usize {
        self.animations.len()
    }

    /// Serialises the file; node 0 is the scene root.
    pub fn finish(mut self) -> anyhow::Result<Vec<u8>> {
        let mut views = vec![json!({"buffer": 0, "byteOffset": 0, "byteLength": self.bin.len()})];
        views.append(&mut self.views);
        let mut j = json!({
            "asset": {"version": "2.0", "generator": "garouden-convert"},
            "scene": 0, "scenes": [{"nodes": [0]}],
            "nodes": self.nodes, "accessors": self.accessors, "bufferViews": views, "buffers": [{"byteLength": self.bin.len()}],
        });
        if !self.images.is_empty() {
            j["textures"] = (0..self.images.len()).map(|i| json!({"source": i})).collect();
        }
        for (k, v) in
            [("meshes", self.meshes), ("skins", self.skins), ("images", self.images), ("animations", self.animations)]
        {
            if !v.is_empty() {
                j[k] = json!(v);
            }
        }
        if self.materials.iter().any(|m| m.get("extensions").is_some()) {
            j["extensionsUsed"] = json!(["KHR_materials_unlit"]);
        }
        if !self.materials.is_empty() {
            j["materials"] = json!(self.materials);
        }
        let mut js = serde_json::to_vec(&j)?;
        js.resize(js.len().next_multiple_of(4), b' ');
        let mut out = b"glTF\x02\0\0\0".to_vec();
        out.extend((28 + js.len() as u32 + self.bin.len() as u32).to_le_bytes());
        out.extend((js.len() as u32).to_le_bytes());
        out.extend(b"JSON");
        out.extend(js);
        out.extend((self.bin.len() as u32).to_le_bytes());
        out.extend(b"BIN\0");
        out.extend(self.bin);
        Ok(out)
    }
}

/// Keeps the fewest frames whose linear interpolation stays within tolerance of every dropped one.
fn reduce<T: Copy>(v: &[T], lerp: impl Fn(T, T, f32) -> T, near: impl Fn(T, T) -> bool) -> Vec<usize> {
    if v.iter().all(|&x| near(x, v[0])) {
        return vec![0];
    }
    let (mut keys, mut a) = (vec![0], 0);
    while a < v.len() - 1 {
        let mut b = a + 1;
        while b + 1 < v.len()
            && (a + 1..=b).all(|i| near(lerp(v[a], v[b + 1], (i - a) as f32 / (b + 1 - a) as f32), v[i]))
        {
            b += 1;
        }
        keys.push(b);
        a = b;
    }
    keys
}

#[cfg(test)]
mod tests {
    #[test]
    fn reduce_keeps_corners_only() {
        let v = [0.0f32, 1.0, 2.0, 3.0, 2.0, 1.0, 1.0];
        assert_eq!(super::reduce(&v, |a, b, u| a + (b - a) * u, |a, b| (a - b).abs() < 1e-4), [0, 3, 5, 6]);
        assert_eq!(super::reduce(&[5.0f32; 9], |a, _, _| a, |a, b| a == b), [0]);
    }
}
