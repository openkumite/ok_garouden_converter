//! Turns archive resources into GLB files: fighters, arenas, props and menu scenes.
use crate::{disc::*, glb::*, model, model::*, motion, motion::*, tex};
use glam::{EulerRot, Quat};
use ok_converter_common::io::Vfs;
use rayon::prelude::*;
use serde_json::{Value, json};
use std::{collections::HashMap, ops::Range};

/// Texture name -> resource ids, ascending.
pub struct Textures<'a> {
    rbb: &'a Rbb,
    ids: HashMap<String, Vec<usize>>,
}

impl<'a> Textures<'a> {
    pub fn new(rbb: &'a Rbb) -> Self {
        let mut ids: HashMap<String, Vec<usize>> = HashMap::new();
        for i in (0..rbb.len()).filter(|&i| matches!(rbb.types[i].as_str(), "qtx" | "ctx")) {
            ids.entry(str_at(&rbb.start(i, 0x80), 0x60, 32).trim_end_matches(".qtx").to_lowercase())
                .or_default()
                .push(i);
        }
        Textures { rbb, ids }
    }

    /// Names repeat between groups: prefer the model's own group, then the next one after it.
    fn load(&self, name: &str, group: &Range<usize>) -> Option<tex::Tex> {
        let v = self.ids.get(&name.to_lowercase())?;
        let id = v.iter().find(|i| group.contains(i)).or_else(|| v.iter().find(|&&i| i >= group.end)).or(v.last())?;
        tex::decode(&self.rbb.get(*id))
    }
}

fn root(glb: &mut Glb, name: &str) -> usize {
    glb.node(json!({"name": name, "scale": [0.01, 0.01, 0.01]})) // game units are centimetres
}

fn tidy(s: &str) -> String {
    s.chars().map(|c| if c.is_ascii_alphanumeric() || "-_.".contains(c) { c } else { '_' }).collect()
}

/// Fighter code -> costumes as (label, skin resource id).
fn costumes(r: &Rbb, c: usize) -> Vec<(String, usize)> {
    let mut v = vec![];
    for variant in 0..5 {
        for player in 1..=2 {
            let base = format!("c{c:02}_c{c:02}_skin_c{c:02}_v0{variant}_{player}P");
            if let (Some(a), Some(b)) = (r.find(&format!("{base}_start")), r.find(&format!("{base}_end"))) {
                v.extend((a..=b).find(|&i| r.types[i] == "skm").map(|i| (format!("costume {variant} {player}P"), i)));
            }
        }
    }
    v
}

pub fn fighters(r: &Rbb, out: &dyn Vfs, names: &HashMap<usize, (String, String)>) -> Result<Vec<Value>> {
    let textures = Textures::new(r);
    let list: Vec<usize> = (1..100).filter(|&c| !costumes(r, c).is_empty()).collect();
    let shared: Vec<_> =
        (2355..2378).filter(|&i| matches!(r.types[i].as_str(), "qmc" | "qms")).map(|i| r.get(i)).collect();
    let items = list
        .par_iter()
        .map(|&c| -> Result<Value> {
            let looks = costumes(r, c);
            let models: Vec<Model> = looks.iter().filter_map(|l| model::parse(&r.get(l.1))).collect();
            // costumes share one skeleton; bones only some of them have are appended
            let mut bones: Vec<Bone> = vec![];
            let mut joints = vec![];
            for m in &models {
                let mut map: Vec<usize> = vec![];
                for b in &m.bones {
                    let i = bones.iter().position(|x| x.name == b.name).unwrap_or_else(|| {
                        bones.push(Bone { name: b.name.clone(), parent: b.parent.map(|p| map[p]), local: b.local, inv_bind: b.inv_bind });
                        bones.len() - 1
                    });
                    map.push(i);
                }
                joints.push(map);
            }
            let (code, title) = names.get(&c).cloned().unwrap_or_default();
            let mut glb = Glb::default();
            let top = root(&mut glb, &format!("c{c:02}_{code}"));
            let sk = glb.skeleton(top, &bones);
            for ((m, map), (label, id)) in models.iter().zip(&joints).zip(&looks) {
                let nodes: Vec<usize> = map.iter().map(|&j| sk.joints[j]).collect();
                let group = *id..looks.last().map_or(*id, |l| l.1) + 80;
                glb.mesh(label, m, &nodes, top, 0, false, &|n| textures.load(n, &group));
            }
            let own = r.find(&format!("motion_c{c:02}_start")).zip(r.find(&format!("motion_c{c:02}_end")));
            let own: Vec<_> = own.map_or(vec![], |(a, b)| (a..=b).filter(|&i| r.types[i] == "qmc").map(|i| r.get(i)).collect());
            for (kind, data) in own.iter().map(|d| ("own", d)).chain(shared.iter().map(|d| ("common", d))) {
                for m in motion::parse(data) {
                    animate(&mut glb, &format!("{kind}/{}", m.name), &m, &[(&bones, &sk)]);
                }
            }
            let clips = glb.animation_count();
            let file = format!("models/fighters/c{c:02}_{}.glb", tidy(&code));
            out.write(&file, &glb.finish()?)?;
            println!("  {file}: {} costumes, {clips} animations", models.len());
            Ok(json!({"file": file, "id": format!("c{c:02}"), "name": code, "title": title, "group": "Fighters", "clips": clips, "costumes": looks.iter().map(|l| &l.0).collect::<Vec<_>>()}))
        })
        .collect::<Result<Vec<_>>>()?;
    Ok(items)
}

/// One clip driving every listed skeleton that owns the motion's bones.
fn animate(glb: &mut Glb, name: &str, m: &Motion, rigs: &[(&[Bone], &Placed)]) {
    let mut targets = vec![];
    for (bones, sk) in rigs {
        for (i, poses) in motion::sample(m, bones, &sk.rest).into_iter().enumerate() {
            targets.extend(poses.map(|p| (sk.joints[i], sk.rest[i], p)));
        }
    }
    glb.animation(name, m.fps, &targets);
}

/// Original scene file name stored in a model, e.g. "ben.xsi".
fn source_name(b: &[u8]) -> Option<String> {
    let low = b.to_ascii_lowercase();
    let end = low.windows(4).rposition(|w| w == b".xsi")? + 4;
    let start = low[..end].iter().rposition(|c| !(b' '..=b'~').contains(c)).map_or(0, |i| i + 1);
    Some(String::from_utf8_lossy(&low[start..end]).into())
}

/// Where fighters can stand, in metres: the outline around the middle, then what is in the way inside it. An arena has
/// four collision files (polygon count, then each one's corner count and corners in centimetres): the walls by their
/// use, and last the camera's, which is not read.
fn walls<B: AsRef<[u8]>>(files: impl Iterator<Item = B>) -> Vec<Vec<[f32; 2]>> {
    let (mut outline, mut inside) = (vec![], vec![]);
    for b in files {
        let b = b.as_ref();
        let mut at = 4;
        for _ in 0..f32_at(b, 0) as usize {
            let n = f32_at(b, at) as usize;
            let corner = |i: usize| [0, 8].map(|k| f32_at(b, at + 4 + i * 12 + k) / 100.0);
            let shape: Vec<[f32; 2]> = (0..n).map(corner).collect();
            at += 4 + n * 12;
            let turns = (0..n).filter(|&i| {
                let ([ax, az], [bx, bz]) = (shape[i], shape[(i + 1) % n]);
                (az > 0.0) != (bz > 0.0) && ax - az * (bx - ax) / (bz - az) > 0.0
            });
            if turns.count() % 2 == 1 { outline.push(shape) } else { inside.push(shape) }
        }
    }
    outline.truncate(1); // the same walls again, for another use
    let reach = outline.iter().flatten().flatten().fold(0.0f32, |m, v| m.max(v.abs()));
    inside.retain(|s| s.iter().flatten().all(|v| v.abs() <= reach)); // unused files hold a triangle far outside
    inside.dedup();
    outline.extend(inside);
    outline
}

pub fn arenas(r: &Rbb, out: &dyn Vfs) -> Result<Value> {
    let textures = Textures::new(r);
    // every arena group begins with its collision files
    let starts: Vec<usize> = (3018..5209).filter(|&i| r.types[i] == "cll" && r.types[i - 1] != "cll").collect();
    let items = (0..starts.len())
        .into_par_iter()
        .map(|k| -> Result<Option<Value>> {
            let group = starts[k]..starts.get(k + 1).copied().unwrap_or(5209);
            let ids = |t: &str| group.clone().filter(|&i| r.types[i] == t).collect::<Vec<_>>();
            let ring = (0..60).find(|n| r.find(&format!("ring{n:02}_ring{n:02}_skin_start")).is_some_and(|i| group.contains(&i)));
            let (Some(ring), Some(&soh)) = (ring, ids("soh").first()) else {
                eprintln!("  resources {group:?}: not a complete arena, skipped");
                return Ok(None);
            };
            let mut glb = Glb::default();
            let top = root(&mut glb, &format!("ring{ring:02}"));
            let load = |n: &str| textures.load(n, &group);
            let objects: Vec<(String, Model)> = ids("qmx").iter().filter_map(|&i| {
                let b = r.get(i);
                Some((if i > soh { source_name(&b)? } else { String::new() }, model::parse(&b)?))
            }).collect();
            let mut rigs: Vec<(&Model, Placed)> = vec![];
            let ground: Vec<Model> = ids("shm").iter().filter_map(|&i| model::parse(&r.get(i))).collect();
            for (i, m) in ground.iter().chain(objects.iter().filter(|o| o.0.is_empty()).map(|o| &o.1)).enumerate() {
                let sk = glb.skeleton(top, &m.bones);
                glb.mesh(&format!("arena{i}"), m, &sk.joints, top, 0, true, &load);
                rigs.push((m, sk));
            }
            let list = r.get(soh);
            for p in (0..u32_at(&list, 0) as usize).map(|i| 16 + i * 84) {
                let name = str_at(&list, p, 16).to_lowercase();
                let Some((_, m)) = objects.iter().find(|o| !name.is_empty() && o.0.starts_with(&name)) else {
                    eprintln!("  ring{ring:02}: object {name} has no model");
                    continue;
                };
                let v: [f32; 6] = std::array::from_fn(|i| u32_at(&list, p + 16 + i * 4) as i32 as f32);
                let q = Quat::from_euler(EulerRot::YXZ, v[4].to_radians(), v[3].to_radians(), v[5].to_radians());
                let place = glb.node(json!({"name": name.trim_end_matches(".xsi"), "translation": v[..3], "rotation": q.to_array()}));
                glb.adopt(top, place);
                let sk = glb.skeleton(place, &m.bones);
                glb.mesh(&name, m, &sk.joints, place, 0, true, &load);
                rigs.push((m, sk));
            }
            for id in ids("qmd") {
                for m in motion::parse(&r.get(id)) {
                    let score = |x: &Model| x.bones.iter().filter(|b| m.moves(&b.name)).count();
                    let best = rigs.iter().map(|g| score(g.0)).max().unwrap_or(0);
                    let on: Vec<(&[Bone], &Placed)> = rigs.iter().filter(|g| best > 0 && score(g.0) == best).map(|g| (&g.0.bones[..], &g.1)).collect();
                    animate(&mut glb, &m.name, &m, &on);
                }
            }
            let walls = walls(ids("cll").iter().take(3).map(|&i| r.get(i)));
            let clips = glb.animation_count();
            let file = format!("models/arenas/ring{ring:02}.glb");
            out.write(&file, &glb.finish()?)?;
            println!("  {file}: {} parts, {clips} animations", rigs.len());
            let shot = textures.ids.get(&format!("ss_ring{ring:02}")).map(|v| v[0]);
            Ok(Some(json!({"file": file, "id": format!("ring{ring:02}"), "name": format!("Ring {ring:02}"), "clips": clips, "shot": shot, "walls": walls})))
        })
        .collect::<Result<Vec<_>>>()?;
    Ok(items.into_iter().flatten().collect())
}

/// Menu and overlay scenes, the bone-break cut-in and loose props.
pub fn others(r: &Rbb, out: &dyn Vfs) -> Result<Vec<Value>> {
    let textures = Textures::new(r);
    // (group label, model id, resources that belong to it)
    let mut jobs: Vec<(&str, usize, Range<usize>)> = vec![("Props", 2367, 2355..2378), ("Props", 2368, 2355..2378)];
    jobs.extend((3018..5209).find(|&i| r.types[i] == "cmx").map(|i| ("Bone-break cut-in", i, i - 15..i + 38)));
    let cuts: Vec<usize> = (5209..7062).filter(|&i| r.types[i] == "csv").chain([7062]).collect();
    for i in (5209..7062).filter(|&i| r.types[i] == "qmx") {
        let start = cuts.iter().rev().find(|&&c| c < i).copied().unwrap_or(5209);
        jobs.push(("Menu scenes", i, start..cuts.iter().find(|&&c| c > i).copied().unwrap_or(7062)));
    }
    let items = jobs
        .par_iter()
        .map(|(kind, id, group)| -> Result<Option<Value>> {
            let data = r.get(*id);
            let Some(m) = model::parse(&data) else { return Ok(None) };
            let name = format!("{id:04}_{}", tidy(&m.bones[0].name));
            let mut glb = Glb::default();
            let top = root(&mut glb, &name);
            let sk = glb.skeleton(top, &m.bones);
            glb.mesh(&name, &m, &sk.joints, top, 0, true, &|n| textures.load(n, group));
            for i in group.clone().filter(|&i| matches!(r.types[i].as_str(), "qmo" | "cmo")) {
                let b = r.get(i);
                // "_col" clips animate material colours, which glTF has no channel for
                for a in motion::parse(&b).iter().filter(|a| !a.name.ends_with("_col")) {
                    animate(&mut glb, &a.name, a, &[(&m.bones, &sk)]);
                }
            }
            let clips = glb.animation_count();
            let file = format!("models/other/{name}.glb");
            out.write(&file, &glb.finish()?)?;
            Ok(Some(
                json!({"file": file, "id": id.to_string(), "name": m.bones[0].name, "group": kind, "clips": clips}),
            ))
        })
        .collect::<Result<Vec<_>>>()?;
    Ok(items.into_iter().flatten().collect())
}

/// Every texture among the resources `ids` as PNG; identical pictures are written once.
pub fn images(r: &Rbb, out: &dyn Vfs, ids: Range<usize>) -> Result<Value> {
    let group = |i: usize| match i {
        0..2355 => "Fighters",
        2355..3018 => "Common",
        3018..5209 => "Arenas",
        5209..7062 => "Menus and story",
        _ => "Effects",
    };
    let all: Vec<_> = ids
        .into_par_iter()
        .filter(|&i| matches!(r.types[i].as_str(), "qtx" | "ctx"))
        .filter_map(|i| tex::decode(&r.get(i)).map(|t| (i, t)))
        .collect();
    let mut seen = std::collections::HashSet::new();
    let unique: Vec<_> = all.iter().filter(|(_, t)| seen.insert((t.w, &t.rgba))).collect();
    println!("  {} textures, {} unique", all.len(), unique.len());
    let items = unique
        .par_iter()
        .map(|(i, t)| -> Result<Value> {
            let file = format!("images/{}/{i:04}_{}.png", tidy(group(*i)).to_lowercase(), tidy(&t.name));
            out.write(&file, &tex::png(t)?)?;
            Ok(json!({"file": file, "id": i, "name": t.name, "group": group(*i), "w": t.w, "h": t.h}))
        })
        .collect::<Result<Vec<_>>>()?;
    Ok(json!(items))
}

#[cfg(test)]
mod tests {
    #[test]
    fn walls_are_the_outline_then_the_obstacles() {
        let file = |shapes: &[&[[f32; 2]]]| -> Vec<u8> {
            let corners = |s: &[[f32; 2]]| s.iter().flat_map(|c| [c[0], 0.0, c[1]]).collect::<Vec<_>>();
            let body = shapes.iter().flat_map(|s| [vec![s.len() as f32], corners(s)].concat());
            std::iter::once(shapes.len() as f32).chain(body).flat_map(f32::to_le_bytes).collect()
        };
        let room: &[[f32; 2]] = &[[-500.0, -400.0], [-500.0, 400.0], [500.0, 400.0], [500.0, -400.0]];
        let (post, unused): (&[[f32; 2]], &[[f32; 2]]) = (
            &[[300.0, 300.0], [350.0, 300.0], [300.0, 350.0]],
            &[[-9000.0, -9001.0], [-9001.0, -9000.0], [-9000.0, -9000.0]],
        );
        let walls = super::walls([file(&[unused]), file(&[room]), file(&[post, room])].iter());
        assert_eq!(walls.len(), 2);
        assert_eq!((walls[0][2], walls[1][1]), ([5.0, 4.0], [3.5, 3.0]));
    }
}
