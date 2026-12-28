//! QMO0 motions: every channel is sampled once per frame, then fighter limbs get their IK solved.
use crate::{disc::*, model::Bone};
use glam::{EulerRot, Quat, Vec3};
use std::collections::HashMap;

struct Track {
    kind: u16,
    stride: usize,
    keys: usize,
    at: usize, // absolute offset of the first key
}

pub struct Motion<'a> {
    pub name: String,
    pub frames: usize, // last frame number, at `fps`
    pub fps: f32,
    b: &'a [u8],
    tracks: HashMap<String, Track>,
    rest: HashMap<String, (Vec3, Quat, Vec3)>, // translation, rotation, scale
}

/// All motions in a resource, whether a bare QMO0 or a QMC0 container of them.
pub fn parse(b: &[u8]) -> Vec<Motion<'_>> {
    let mut out = vec![];
    for q in (0..b.len().saturating_sub(0x40)).step_by(4).filter(|&q| &b[q..q + 4] == b"QMO0") {
        let mut m =
            Motion { name: String::new(), frames: 0, fps: 60.0, b, tracks: HashMap::new(), rest: HashMap::new() };
        let mut o = q + 0x40;
        for _ in 0..u32_at(b, q + 12) {
            let (kind, head, stride) = (u16_at(b, o + 16), u16_at(b, o + 18) as usize, u16_at(b, o + 20) as usize);
            let (keys, size) = (u16_at(b, o + 22) as usize, u32_at(b, o + 24) as usize);
            if size == 0 || o + size > b.len() {
                break;
            }
            let name = str_at(b, o, 16);
            let f = |i: usize| f32_at(b, o + i);
            let v = |i: usize| Vec3::new(f(i), f(i + 4), f(i + 8));
            match kind {
                0x8001 => {
                    // the block name is cut to 15 characters; the source file name often has it in full
                    let short = name.trim_end_matches("-I");
                    let long = str_at(b, o + 0x40, 32);
                    let long = long.split('.').next().unwrap_or("");
                    m.name = if long.starts_with(short) { long } else { short }.into();
                    m.frames = f(0x30).clamp(0.0, 20000.0) as usize;
                    m.fps = if f(0x38) > 0.0 { f(0x38) } else { 60.0 };
                }
                0x0400 => {
                    m.rest.insert(
                        name,
                        (v(0x50), Quat::from_xyzw(f(0x40), f(0x44), f(0x48), f(0x4c)).normalize(), v(0x30)),
                    );
                }
                _ if keys > 0 && head + keys * stride <= size && stride > 0 => {
                    m.tracks.insert(name, Track { kind, stride, keys, at: o + head });
                }
                _ => {}
            }
            o += size;
        }
        out.push(m);
    }
    out
}

fn hermite(t: f32, (t0, v0, s0): (f32, f32, f32), (t1, v1, s1): (f32, f32, f32)) -> f32 {
    let h = t1 - t0;
    if h <= 0.0 {
        return v1;
    }
    let u = (t - t0) / h;
    let (u2, u3) = (u * u, u * u * u);
    v0 * (2.0 * u3 - 3.0 * u2 + 1.0) + s0 * h * (u3 - 2.0 * u2 + u) + v1 * (3.0 * u2 - 2.0 * u3) + s1 * h * (u3 - u2)
}

impl Motion<'_> {
    fn key(&self, tr: &Track, i: usize, field: usize) -> f32 {
        f32_at(self.b, tr.at + i.min(tr.keys - 1) * tr.stride + field * 4)
    }

    /// Timed key pair around `t`, clamped at both ends.
    fn span(&self, tr: &Track, t: f32) -> (usize, usize) {
        let next = (0..tr.keys).position(|i| self.key(tr, i, 0) > t).unwrap_or(tr.keys);
        (next.saturating_sub(1), next.min(tr.keys - 1))
    }

    fn scalar(&self, name: &str, t: f32) -> Option<f32> {
        let tr = self.tracks.get(name)?;
        Some(self.component(
            tr,
            t,
            match tr.kind {
                0xc000 => (0, 0, 0),
                0xc003 => (1, 2, 3),
                0xc004 => (1, 2, 2),
                0xc001 => (1, 0, 0),
                _ => return None,
            },
        ))
    }

    /// `(value, in-slope, out-slope)` field numbers; slope field 0 = linear, value field 0 = one key per frame.
    fn component(&self, tr: &Track, t: f32, (v, sin, sout): (usize, usize, usize)) -> f32 {
        if v == 0 {
            return self.key(tr, t as usize, 0);
        }
        let (a, b) = self.span(tr, t);
        let k = |i, f| self.key(tr, i, f);
        if a == b {
            return k(a, v);
        }
        if sin == 0 {
            return k(a, v) + (k(b, v) - k(a, v)) * ((t - k(a, 0)) / (k(b, 0) - k(a, 0))).clamp(0.0, 1.0);
        }
        hermite(t.max(k(a, 0)), (k(a, 0), k(a, v), k(a, sout)), (k(b, 0), k(b, v), k(b, sin)))
    }

    fn vector(&self, name: &str, t: f32, rest: Vec3) -> Option<Vec3> {
        if let Some(tr) = self.tracks.get(name) {
            let c = |i: usize| match tr.kind {
                0xa000 => Some(self.key(tr, t as usize, i)),
                0xa002 => Some(self.component(tr, t, (1 + i * 3, 2 + i * 3, 3 + i * 3))),
                0xa003 => Some(self.component(tr, t, (1 + i * 2, 2 + i * 2, 2 + i * 2))),
                _ => None,
            };
            return Some(Vec3::new(c(0)?, c(1)?, c(2)?));
        }
        let axis = ["X", "Y", "Z"].map(|a| self.scalar(&format!("{name}{a}"), t));
        axis.iter().any(Option::is_some).then(|| Vec3::from_array(std::array::from_fn(|i| axis[i].unwrap_or(rest[i]))))
    }

    fn rotation(&self, bone: &str, t: f32) -> Option<Quat> {
        let name = format!("{bone}-R");
        if let Some(tr) = self.tracks.get(&name).filter(|t| matches!(t.kind, 0x9002 | 0x9003)) {
            let timed = (tr.kind == 0x9003) as usize;
            let q = |i| Quat::from_array(std::array::from_fn(|k| self.key(tr, i, k + timed))).normalize();
            if timed == 0 {
                return Some(q(t as usize));
            }
            let (a, b) = self.span(tr, t);
            let (ta, tb) = (self.key(tr, a, 0), self.key(tr, b, 0));
            return Some(if a == b { q(a) } else { q(a).slerp(q(b), ((t - ta) / (tb - ta)).clamp(0.0, 1.0)) });
        }
        let e = self.vector(&name, t, Vec3::ZERO)?;
        Some(Quat::from_euler(EulerRot::YZX, e.y, e.z, e.x))
    }

    /// Whether any channel of this motion belongs to `bone`.
    pub fn moves(&self, bone: &str) -> bool {
        self.rest.contains_key(bone)
            || self
                .tracks
                .keys()
                .any(|k| k.rsplit_once('-').is_some_and(|(n, c)| n == bone && c.starts_with(['T', 'R', 'S'])))
    }

    fn animates(&self, bone: &str) -> bool {
        self.rest.contains_key(bone)
            || ["-T", "-TX", "-TY", "-TZ"].iter().any(|s| self.tracks.contains_key(&format!("{bone}{s}")))
    }
}

pub type Pose = (Vec3, Quat, Vec3); // translation, rotation, scale

/// Per-bone poses for every frame; `None` for bones this motion never touches.
pub fn sample(m: &Motion, bones: &[Bone], rest: &[Pose]) -> Vec<Option<Vec<Pose>>> {
    let n = m.frames + 1;
    let mut touched: Vec<bool> = bones.iter().map(|b| m.moves(&b.name)).collect();
    let mut poses: Vec<Vec<Pose>> = bones
        .iter()
        .zip(rest)
        .zip(&touched)
        .map(|((b, r), &on)| {
            let base = *m.rest.get(&b.name).unwrap_or(r);
            (0..n)
                .map(|f| f as f32)
                .map(|t| {
                    if !on {
                        base
                    } else {
                        (
                            m.vector(&format!("{}-T", b.name), t, base.0).unwrap_or(base.0),
                            m.rotation(&b.name, t).unwrap_or(base.1),
                            m.vector(&format!("{}-S", b.name), t, base.2).unwrap_or(base.2),
                        )
                    }
                })
                .collect()
        })
        .collect();
    let find = |s: &str| bones.iter().position(|b| b.name == s);
    // The torso is a sibling of the hip and motions never place it: the engine keeps both at the same point.
    if let (Some(hip), Some(waist)) = (find("BB_HIP"), find("BB_KOSI"))
        && touched[hip]
        && bones[hip].parent == bones[waist].parent
    {
        for f in 0..n {
            poses[waist][f].0 = poses[hip][f].0;
        }
        touched[waist] = true;
    }
    for (a, b, c, limb) in [("BB_ASHI1", "BB_ASHI2", "BB_ASHI3", "ASHI"), ("BB_UDE1", "BB_UDE2", "BB_HAND", "UDE")] {
        for side in ["R", "L"] {
            let chain = [
                format!("{a}_{side}"),
                format!("{b}_{side}"),
                format!("{c}_{side}"),
                format!("IKC_{limb}_{side}"),
                format!("IKV_{limb}_{side}"),
            ];
            let Some(ids) = chain.iter().map(|s| find(s)).collect::<Option<Vec<_>>>() else { continue };
            if !m.animates(&chain[3]) || !m.animates(&chain[4]) {
                continue;
            }
            for f in 0..n {
                let pose: Vec<Pose> = poses.iter().map(|p| p[f]).collect();
                let (q1, q2) = solve_ik(bones, rest, &pose, ids[0], ids[1], ids[2], ids[3], ids[4]);
                poses[ids[0]][f].1 = q1;
                poses[ids[1]][f].1 = q2;
            }
            touched[ids[0]] = true;
            touched[ids[1]] = true;
        }
    }
    poses.into_iter().zip(touched).map(|(p, on)| on.then_some(p)).collect()
}

/// Global position and rotation (fighter skeletons carry no scale).
fn global(bones: &[Bone], pose: &[Pose], i: usize) -> (Vec3, Quat) {
    let (t, q, _) = pose[i];
    match bones[i].parent {
        Some(p) => {
            let (pt, pq) = global(bones, pose, p);
            (pt + pq * t, pq * q)
        }
        None => (t, q),
    }
}

/// Two-bone IK as the engine does it: bend from the bind pose, swing onto the target, twist to the pole.
#[allow(clippy::too_many_arguments)]
fn solve_ik(
    bones: &[Bone],
    rest: &[Pose],
    pose: &[Pose],
    a: usize,
    b: usize,
    c: usize,
    target: usize,
    pole: usize,
) -> (Quat, Quat) {
    let (root, goal, pole) = (global(bones, pose, a).0, global(bones, pose, target).0, global(bones, pose, pole).0);
    let parent = bones[a].parent.map_or(Quat::IDENTITY, |p| global(bones, pose, p).1);
    let (r1, r2) = (global(bones, rest, a).1, global(bones, rest, b).1);
    let (w1, w2) = (r1 * pose[b].0, r2 * pose[c].0);
    let axis = w1.cross(w2).normalize_or(Vec3::X);
    let (l1, l2) = (w1.length(), w2.length());
    let reach = root.distance(goal).clamp((l1 - l2).abs() + 1e-3, l1 + l2 - 1e-3);
    let bend = ((reach * reach - l1 * l1 - l2 * l2) / (2.0 * l1 * l2)).clamp(-1.0, 1.0).acos() - w1.angle_between(w2);
    let knee = Quat::from_axis_angle(axis, bend);
    let dir = (goal - root).normalize_or(Vec3::NEG_Y);
    let swing = Quat::from_rotation_arc((w1 + knee * w2).normalize(), dir);
    let flat = |v: Vec3| v.reject_from_normalized(dir).normalize_or_zero();
    let (mid, want) = (flat(swing * w1), flat(pole - root));
    let twist = Quat::from_axis_angle(dir, mid.cross(want).dot(dir).atan2(mid.dot(want)));
    let g1 = (twist * swing * r1).normalize();
    let g2 = (twist * swing * knee * r2).normalize();
    ((parent.inverse() * g1).normalize(), (g1.inverse() * g2).normalize())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hermite_hits_keys_and_slopes() {
        let (a, b) = ((2.0, 10.0, 0.5), (6.0, 20.0, 3.0));
        assert_eq!((hermite(2.0, a, b), hermite(6.0, a, b)), (10.0, 20.0));
        assert!(((hermite(2.01, a, b) - 10.0) / 0.01 - 0.5).abs() < 0.05);
    }

    #[test]
    fn torso_follows_hip() {
        let bone = |name: &str| Bone {
            name: name.into(),
            parent: None,
            local: glam::Mat4::IDENTITY,
            inv_bind: glam::Mat4::IDENTITY,
        };
        let (low, id) = (Vec3::new(0.0, 11.5, 3.0), (Vec3::Y * 122.0, Quat::IDENTITY, Vec3::ONE));
        let m = Motion {
            name: String::new(),
            frames: 1,
            fps: 60.0,
            b: &[],
            tracks: HashMap::new(),
            rest: HashMap::from([("BB_HIP".into(), (low, id.1, id.2))]),
        };
        let poses = sample(&m, &[bone("BB_HIP"), bone("BB_KOSI")], &[id, id]);
        assert_eq!(poses[1].as_ref().map(|p| p[1].0), Some(low));
    }

    /// The solved chain must land on its target with the knee in the pole plane.
    #[test]
    fn ik_reaches_target_towards_pole() {
        let bone = |name: &str, parent, t: Vec3| {
            (
                Bone {
                    name: name.into(),
                    parent,
                    local: glam::Mat4::from_translation(t),
                    inv_bind: glam::Mat4::IDENTITY,
                },
                (t, Quat::IDENTITY, Vec3::ONE),
            )
        };
        let (bones, rest): (Vec<_>, Vec<_>) = [
            bone("a", None, Vec3::new(0.0, 90.0, 0.0)),
            bone("b", Some(0), Vec3::new(0.0, -40.0, 2.0)),
            bone("c", Some(1), Vec3::new(0.0, -42.0, -3.0)),
            bone("t", None, Vec3::new(20.0, 30.0, 25.0)),
            bone("p", None, Vec3::new(30.0, 60.0, 90.0)),
        ]
        .into_iter()
        .unzip();
        let mut pose = rest.clone();
        (pose[0].1, pose[1].1) = solve_ik(&bones, &rest, &rest, 0, 1, 2, 3, 4);
        assert!(global(&bones, &pose, 2).0.distance(rest[3].0) < 0.01);
        let (dir, knee) = ((rest[3].0 - rest[0].0).normalize(), global(&bones, &pose, 1).0 - rest[0].0);
        let side = |v: Vec3| v.reject_from_normalized(dir).normalize();
        assert!(side(knee).dot(side(rest[4].0 - rest[0].0)) > 0.999);
    }
}
