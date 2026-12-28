//! Shift-JIS CSV tables: fighter names and particle effect definitions.
use crate::{disc::*, tex};
use ok_converter_common::io::{StdFs, Vfs};
use serde_json::{Map, Value, json};
use std::collections::HashMap;

const CARDS: usize = 7062;
const EFFECTS: usize = 7068;

fn rows(b: &[u8]) -> Vec<Vec<String>> {
    let text = encoding_rs::SHIFT_JIS.decode(b).0;
    text.lines()
        .map(|line| {
            let (mut cells, mut quoted) = (vec![String::new()], false);
            for c in line.chars() {
                match c {
                    '"' => quoted = !quoted,
                    ',' if !quoted => cells.push(String::new()),
                    _ => cells.last_mut().into_iter().for_each(|s| s.push(c)),
                }
            }
            cells
        })
        .collect()
}

/// Fighter number -> (romaji code from the voice files, Japanese name).
pub fn fighter_names(r: &Rbb, streams: &[(String, bool)]) -> HashMap<usize, (String, String)> {
    let mut m: HashMap<usize, (String, String)> = HashMap::new();
    // not named anywhere on the disc: recognised by their textures (t_b_* = Tanba, ume_* = Umekawa)
    for (n, code) in [(90, "tan_alt"), (91, "ume_alt1"), (92, "ume_alt2"), (93, "ume_alt3")] {
        m.insert(n, (code.into(), String::new()));
    }
    for (s, _) in streams {
        if let Some((n, code)) = s
            .strip_prefix('c')
            .and_then(|s| s.split_once("_str"))
            .and_then(|(h, _)| Some((h.get(..2)?.parse().ok()?, h.get(2..)?)))
        {
            m.entry(n).or_default().0 = code.to_lowercase();
        }
    }
    for row in rows(&r.get(CARDS)).iter().filter(|r| r[0] == "data" && r.len() > 2) {
        if let Ok(n) = row[1].parse::<usize>() {
            m.entry(n).or_default().1 = row[2].clone();
        }
    }
    m
}

fn numbers(s: &str) -> Vec<f32> {
    s.split(',').map(|v| v.trim().parse().unwrap_or(0.0)).collect()
}

fn push(list: &mut Value, v: Value) {
    if let Value::Array(a) = list {
        a.push(v);
    }
}

pub fn effects(r: &Rbb, out: &StdFs) -> Result<Value> {
    let mut textures = Map::new();
    for t in (7064..r.len()).filter(|&i| r.types[i] == "qtx").filter_map(|i| tex::decode(&r.get(i))) {
        out.write(&format!("vfx/{}.png", t.name), &tex::png(&t)?)?;
        textures.insert(t.name.clone(), json!({"file": format!("vfx/{}.png", t.name), "w": t.w, "h": t.h}));
    }
    let (mut list, mut note): (Vec<Value>, String) = (vec![], String::new());
    for row in rows(&r.get(EFFECTS)) {
        let cell = |i: usize| row.get(i).map_or("", |s| s.trim());
        match cell(0) {
            "//" if cell(2) != "Light,NoAnima,RandAngle" => note = [cell(1), cell(2)].join(" ").trim().into(),
            "data" | "Data" => {
                list.push(json!({"name": cell(1), "note": std::mem::take(&mut note), "links": [], "emitters": []}));
            }
            "Link" => {
                if let Some(e) = list.last_mut() {
                    push(
                        &mut e["links"],
                        json!({"effect": cell(1), "time": numbers(cell(2))[0], "position": numbers(cell(3)), "direction": numbers(cell(4))}),
                    );
                }
            }
            kind @ ("Particle" | "Line") => {
                if let Some(e) = list.last_mut() {
                    let mut v = json!({"kind": kind.to_lowercase(), "texture": cell(1), "flags": cell(2).split(',').map(str::trim).collect::<Vec<_>>()});
                    for (i, k) in ["time", "generation", "timeLimit", "geneLimit"].iter().enumerate() {
                        v[*k] = json!(numbers(cell(3 + i))[0]);
                    }
                    for (i, k) in [
                        "position", "posRand", "gravity", "size", "color", "blink", "life", "vector", "vecRand",
                        "wind", "length",
                    ]
                    .iter()
                    .enumerate()
                    {
                        v[*k] = json!(numbers(cell(7 + i)));
                    }
                    push(&mut e["emitters"], v);
                }
            }
            _ => {}
        }
    }
    out.write(
        "vfx/effects.json",
        &serde_json::to_vec_pretty(&json!({"unit": "cm, 60 frames per second", "effects": list}))?,
    )?;
    println!("  {} effects, {} textures", list.len(), textures.len());
    Ok(json!({"textures": textures, "effects": list}))
}
