//! 3D graybox: BSP rooms on several floor levels. Neighbouring rooms differ by at most one
//! level; corridors climb with a ramp cell just before entering a higher (or after leaving a
//! lower) room. Layouts whose corridors cannot be ramped cleanly are rejected (the caller
//! retries with a derived seed).

use super::grid::{Dir, Ramp, RAMP};
use super::rng::Rng;
use super::{bsp, Base};
use std::collections::{BTreeMap, VecDeque};

pub(super) fn generate(w: usize, h: usize, rooms_target: usize, max_level: u8, rng: &mut Rng) -> Result<Base, String> {
    let mut base = bsp::generate(w, h, rooms_target, rng)?;
    let n = base.rooms.len();
    // room levels: BFS over the corridor tree, ±1 / 0 per edge
    let mut adj = vec![vec![]; n];
    for c in &base.corridors {
        adj[c.a].push(c.b);
        adj[c.b].push(c.a);
    }
    let mut level: Vec<Option<u8>> = vec![None; n];
    level[0] = Some(0);
    let mut q = VecDeque::from([0usize]);
    while let Some(r) = q.pop_front() {
        let lr = level[r].unwrap_or(0) as i32;
        for &s in &adj[r] {
            if level[s].is_none() {
                let delta = [-1i32, 0, 1, 1][rng.range(0, 4)];
                level[s] = Some((lr + delta).clamp(0, max_level as i32) as u8);
                q.push_back(s);
            }
        }
    }
    let level: Vec<u8> = level.into_iter().map(|l| l.unwrap_or(0)).collect();

    let g = &mut base.grid;
    let mut heights = vec![0u8; g.cells.len()];
    let room_of = |x: usize, y: usize| base.rooms.iter().position(|r| r.contains(x, y));
    for (i, r) in base.rooms.iter().enumerate() {
        for (x, y) in r.cells() {
            heights[y * w + x] = level[i];
        }
    }
    let mut corridor_level: BTreeMap<(usize, usize), u8> = BTreeMap::new();
    let mut ramps: BTreeMap<(usize, usize), Ramp> = BTreeMap::new();
    for c in &base.corridors {
        let mut cur = level[c.a];
        for i in 1..c.path.len() {
            let (x, y) = c.path[i];
            match room_of(x, y) {
                Some(r) => {
                    let lr = level[r];
                    if lr == cur {
                        continue;
                    }
                    if lr.abs_diff(cur) != 1 {
                        return Err("corridor would need a step of more than one level".into());
                    }
                    let prev = c.path[i - 1];
                    if i < 2 || room_of(prev.0, prev.1).is_some() {
                        return Err("no corridor cell left for a ramp".into());
                    }
                    let d = Dir::between(prev, (x, y)).ok_or("corridor is not orthogonal")?;
                    // the ramp axis must be straight: the cell before the ramp lies opposite `d`
                    if Dir::between(c.path[i - 2], prev) != Some(d) {
                        return Err("ramp would sit on a corridor corner".into());
                    }
                    let ramp = if lr > cur { Ramp { x: prev.0, y: prev.1, dir: d, from: cur } } else { Ramp { x: prev.0, y: prev.1, dir: d.opposite(), from: lr } };
                    if let Some(existing) = ramps.get(&prev) {
                        if *existing != ramp {
                            return Err("two corridors need different ramps on one cell".into());
                        }
                    }
                    ramps.insert(prev, ramp);
                    heights[prev.1 * w + prev.0] = ramp.from;
                    cur = lr;
                }
                None => match corridor_level.get(&(x, y)) {
                    Some(&l) if l != cur && !ramps.contains_key(&(x, y)) => return Err("crossing corridors on different levels".into()),
                    _ => {
                        corridor_level.insert((x, y), cur);
                        if !ramps.contains_key(&(x, y)) {
                            heights[y * w + x] = cur;
                        }
                    }
                },
            }
        }
    }
    for r in ramps.values() {
        g.set(r.x, r.y, RAMP);
    }
    base.heights = Some(heights);
    base.ramps = ramps.into_values().collect();
    base.room_levels = level;
    Ok(base)
}
