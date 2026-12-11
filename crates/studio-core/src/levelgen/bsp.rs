//! Binary space partition: split the map into leaves, put one room in each leaf, connect
//! sibling subtrees with L-shaped corridors (the room graph is a spanning tree).

use super::grid::{Grid, EMPTY, FLOOR};
use super::rng::Rng;
use super::{Base, Corridor, Rect};

const MIN_LEAF: usize = 6;

enum Node {
    Leaf(usize),
    Split(Box<Node>, Box<Node>),
}

pub(super) fn generate(w: usize, h: usize, rooms_target: usize, rng: &mut Rng) -> Result<Base, String> {
    if w < MIN_LEAF + 2 || h < MIN_LEAF + 2 {
        return Err(format!("map must be at least {}×{}", MIN_LEAF + 2, MIN_LEAF + 2));
    }
    let area = (w - 2) * (h - 2);
    let target_leaf = (area / rooms_target.max(2)).max(MIN_LEAF * MIN_LEAF);
    let mut rooms = vec![];
    let tree = split(Rect { x: 1, y: 1, w: w - 2, h: h - 2 }, target_leaf, rng, &mut rooms, 0);
    if rooms.len() < 2 {
        return Err("map too small for two rooms".into());
    }
    let mut grid = Grid::new(w, h, EMPTY);
    for r in &rooms {
        for (x, y) in r.cells() {
            grid.set(x, y, FLOOR);
        }
    }
    let mut corridors = vec![];
    connect(&tree, &rooms, &mut grid, rng, &mut corridors);
    Ok(Base { grid, heights: None, ramps: vec![], rooms, corridors, room_levels: vec![] })
}

fn split(r: Rect, target: usize, rng: &mut Rng, rooms: &mut Vec<Rect>, depth: usize) -> Node {
    let can_v = r.w >= MIN_LEAF * 2;
    let can_h = r.h >= MIN_LEAF * 2;
    if depth > 12 || r.w * r.h <= target || (!can_v && !can_h) {
        return leaf(r, rng, rooms);
    }
    // split across the longer side (vertical cut when wide)
    let vertical = if can_v && can_h { r.w as f32 / r.h as f32 > 1.15 || (r.h as f32 / r.w as f32 <= 1.15 && rng.chance(0.5)) } else { can_v };
    let len = if vertical { r.w } else { r.h };
    let lo = (len as f32 * 0.35).round() as usize;
    let hi = (len as f32 * 0.65).round() as usize;
    let cut = rng.range(lo.max(MIN_LEAF), (hi + 1).min(len - MIN_LEAF + 1)).clamp(MIN_LEAF, len - MIN_LEAF);
    let (a, b) = if vertical {
        (Rect { w: cut, ..r }, Rect { x: r.x + cut, w: r.w - cut, ..r })
    } else {
        (Rect { h: cut, ..r }, Rect { y: r.y + cut, h: r.h - cut, ..r })
    };
    let na = split(a, target, rng, rooms, depth + 1);
    let nb = split(b, target, rng, rooms, depth + 1);
    Node::Split(Box::new(na), Box::new(nb))
}

/// One room inside a leaf, leaving at least one wall cell to every leaf edge.
fn leaf(l: Rect, rng: &mut Rng, rooms: &mut Vec<Rect>) -> Node {
    let max_w = l.w - 2;
    let max_h = l.h - 2;
    let rw = rng.range((max_w / 2).max(3).min(max_w), max_w + 1);
    let rh = rng.range((max_h / 2).max(3).min(max_h), max_h + 1);
    let x = l.x + 1 + rng.range(0, max_w - rw + 1);
    let y = l.y + 1 + rng.range(0, max_h - rh + 1);
    rooms.push(Rect { x, y, w: rw, h: rh });
    Node::Leaf(rooms.len() - 1)
}

fn room_ids(n: &Node, out: &mut Vec<usize>) {
    match n {
        Node::Leaf(i) => out.push(*i),
        Node::Split(a, b) => {
            room_ids(a, out);
            room_ids(b, out);
        }
    }
}

fn connect(n: &Node, rooms: &[Rect], grid: &mut Grid, rng: &mut Rng, corridors: &mut Vec<Corridor>) {
    let Node::Split(a, b) = n else { return };
    connect(a, rooms, grid, rng, corridors);
    connect(b, rooms, grid, rng, corridors);
    let (mut ia, mut ib) = (vec![], vec![]);
    room_ids(a, &mut ia);
    room_ids(b, &mut ib);
    // the closest pair of rooms across the cut
    let mut best = (usize::MAX, ia[0], ib[0]);
    for &i in &ia {
        for &j in &ib {
            let (ci, cj) = (rooms[i].center(), rooms[j].center());
            let d = ci.0.abs_diff(cj.0) + ci.1.abs_diff(cj.1);
            if d < best.0 {
                best = (d, i, j);
            }
        }
    }
    let (_, ra, rb) = best;
    let path = l_path(rooms[ra].center(), rooms[rb].center(), rng.chance(0.5));
    for &(x, y) in &path {
        grid.set(x, y, FLOOR);
    }
    corridors.push(Corridor { a: ra, b: rb, path });
}

/// Orthogonal path `a → b` with one elbow (horizontal first when `h_first`).
pub(super) fn l_path(a: (usize, usize), b: (usize, usize), h_first: bool) -> Vec<(usize, usize)> {
    let mut out = vec![a];
    let (mut x, mut y) = a;
    let step = |v: &mut usize, t: usize| if *v < t { *v += 1 } else { *v -= 1 };
    if h_first {
        while x != b.0 {
            step(&mut x, b.0);
            out.push((x, y));
        }
        while y != b.1 {
            step(&mut y, b.1);
            out.push((x, y));
        }
    } else {
        while y != b.1 {
            step(&mut y, b.1);
            out.push((x, y));
        }
        while x != b.0 {
            step(&mut x, b.0);
            out.push((x, y));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rooms_do_not_overlap_and_stay_inside() {
        let mut rng = Rng::new(3);
        let b = generate(48, 32, 8, &mut rng).unwrap();
        assert!(b.rooms.len() >= 4, "{}", b.rooms.len());
        for (i, r) in b.rooms.iter().enumerate() {
            assert!(r.x >= 1 && r.y >= 1 && r.x + r.w < 48 && r.y + r.h < 32);
            for s in &b.rooms[i + 1..] {
                let overlap = r.x < s.x + s.w && s.x < r.x + r.w && r.y < s.y + s.h && s.y < r.y + r.h;
                assert!(!overlap);
            }
        }
        // spanning tree: n - 1 corridors
        assert_eq!(b.corridors.len(), b.rooms.len() - 1);
        assert_eq!(l_path((1, 1), (3, 2), true), vec![(1, 1), (2, 1), (3, 1), (3, 2)]);
    }
}
