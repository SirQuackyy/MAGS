//! Character grid + traversal rules shared by every generator and the validator.
//!
//! Coordinates: `x` = column, `y` = row, row 0 is the far/top edge (the same convention as
//! `unity_blockout`: in 3D, -y is +Z). Cells use the blockout legend.

use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, VecDeque};

pub const WALL: u8 = b'#';
pub const FLOOR: u8 = b'.';
pub const EMPTY: u8 = b' ';
pub const RAMP: u8 = b'/';
pub const SPAWN: u8 = b'S';
pub const GOAL: u8 = b'G';
pub const ENEMY: u8 = b'E';
pub const PICKUP: u8 = b'P';
pub const HAZARD: u8 = b'^';
/// Door (hand-drawn sketches): walkable, built as floor + a door frame.
pub const DOOR: u8 = b'D';
/// Water (hand-drawn sketches): blocks walking, built as a sunken water volume.
pub const WATER: u8 = b'~';

/// Cells an agent can stand on (hazards hurt but do not block).
pub fn walkable(c: u8) -> bool {
    matches!(c, FLOOR | RAMP | SPAWN | GOAL | ENEMY | PICKUP | HAZARD | DOOR)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum Dir {
    #[serde(rename = "n")]
    N,
    #[serde(rename = "e")]
    E,
    #[serde(rename = "s")]
    S,
    #[serde(rename = "w")]
    W,
}

impl Dir {
    pub const ALL: [Dir; 4] = [Dir::N, Dir::E, Dir::S, Dir::W];

    pub fn delta(self) -> (i64, i64) {
        match self {
            Dir::N => (0, -1),
            Dir::E => (1, 0),
            Dir::S => (0, 1),
            Dir::W => (-1, 0),
        }
    }

    pub fn opposite(self) -> Dir {
        match self {
            Dir::N => Dir::S,
            Dir::E => Dir::W,
            Dir::S => Dir::N,
            Dir::W => Dir::E,
        }
    }

    /// Direction of a single orthogonal step `a → b`.
    pub fn between(a: (usize, usize), b: (usize, usize)) -> Option<Dir> {
        let d = (b.0 as i64 - a.0 as i64, b.1 as i64 - a.1 as i64);
        Dir::ALL.into_iter().find(|x| x.delta() == d)
    }
}

/// A ramp cell rising by one level towards `dir` (the high side); `from` is the low level.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Ramp {
    pub x: usize,
    pub y: usize,
    pub dir: Dir,
    pub from: u8,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Grid {
    pub w: usize,
    pub h: usize,
    pub cells: Vec<u8>,
}

impl Grid {
    pub fn new(w: usize, h: usize, fill: u8) -> Self {
        Self { w, h, cells: vec![fill; w * h] }
    }

    pub fn idx(&self, x: usize, y: usize) -> usize {
        y * self.w + x
    }

    pub fn get(&self, x: usize, y: usize) -> u8 {
        self.cells[self.idx(x, y)]
    }

    pub fn set(&mut self, x: usize, y: usize, c: u8) {
        let i = self.idx(x, y);
        self.cells[i] = c;
    }

    pub fn step(&self, x: usize, y: usize, d: Dir) -> Option<(usize, usize)> {
        let (dx, dy) = d.delta();
        let (nx, ny) = (x as i64 + dx, y as i64 + dy);
        (nx >= 0 && ny >= 0 && (nx as usize) < self.w && (ny as usize) < self.h).then_some((nx as usize, ny as usize))
    }

    pub fn rows(&self) -> Vec<String> {
        self.cells.chunks(self.w).map(|r| String::from_utf8_lossy(r).into_owned()).collect()
    }

    /// Parse rows (shorter rows are padded with empty cells).
    pub fn from_rows(rows: &[String]) -> Result<Self, String> {
        let h = rows.len();
        let w = rows.iter().map(|r| r.chars().count()).max().unwrap_or(0);
        if h == 0 || w == 0 {
            return Err("grid is empty".into());
        }
        let mut g = Grid::new(w, h, EMPTY);
        for (y, r) in rows.iter().enumerate() {
            for (x, ch) in r.chars().enumerate() {
                if !ch.is_ascii() {
                    return Err(format!("grid[{y}] has a non-ASCII cell {ch:?}"));
                }
                g.set(x, y, ch as u8);
            }
        }
        Ok(g)
    }

    pub fn count(&self, pred: impl Fn(u8) -> bool) -> usize {
        self.cells.iter().filter(|c| pred(**c)).count()
    }

    /// Every non-walkable cell becomes a wall when it touches a walkable cell (8-neighbourhood),
    /// otherwise empty — so solid rock far from any floor costs no geometry.
    pub fn normalize_walls(&mut self) {
        let src = self.cells.clone();
        for y in 0..self.h {
            for x in 0..self.w {
                let i = self.idx(x, y);
                if walkable(src[i]) {
                    continue;
                }
                let mut near = false;
                for dy in -1i64..=1 {
                    for dx in -1i64..=1 {
                        let (nx, ny) = (x as i64 + dx, y as i64 + dy);
                        if (dx, dy) != (0, 0) && nx >= 0 && ny >= 0 && (nx as usize) < self.w && (ny as usize) < self.h && walkable(src[ny as usize * self.w + nx as usize]) {
                            near = true;
                        }
                    }
                }
                self.cells[i] = if near { WALL } else { EMPTY };
            }
        }
    }

    /// Keep only the largest 4-connected walkable region; returns its size.
    pub fn keep_largest_region(&mut self) -> usize {
        let mut label = vec![usize::MAX; self.cells.len()];
        let mut best = (0usize, usize::MAX);
        let mut next = 0;
        for start in 0..self.cells.len() {
            if label[start] != usize::MAX || !walkable(self.cells[start]) {
                continue;
            }
            let mut q = VecDeque::from([start]);
            label[start] = next;
            let mut size = 0;
            while let Some(i) = q.pop_front() {
                size += 1;
                let (x, y) = (i % self.w, i / self.w);
                for d in Dir::ALL {
                    if let Some((nx, ny)) = self.step(x, y, d) {
                        let j = self.idx(nx, ny);
                        if label[j] == usize::MAX && walkable(self.cells[j]) {
                            label[j] = next;
                            q.push_back(j);
                        }
                    }
                }
            }
            if size > best.0 {
                best = (size, next);
            }
            next += 1;
        }
        for (i, c) in self.cells.iter_mut().enumerate() {
            if walkable(*c) && label[i] != best.1 {
                *c = WALL;
            }
        }
        best.0
    }
}

/// Traversal rules: same level (or no heights at all) or along a ramp.
pub struct Terrain<'a> {
    pub grid: &'a Grid,
    pub heights: Option<&'a [u8]>,
    pub ramps: BTreeMap<(usize, usize), Ramp>,
}

impl<'a> Terrain<'a> {
    pub fn new(grid: &'a Grid, heights: Option<&'a [u8]>, ramps: &[Ramp]) -> Self {
        Self { grid, heights, ramps: ramps.iter().map(|r| ((r.x, r.y), *r)).collect() }
    }

    fn level(&self, c: (usize, usize)) -> u8 {
        self.heights.map(|h| h[self.grid.idx(c.0, c.1)]).unwrap_or(0)
    }

    pub fn can_step(&self, a: (usize, usize), b: (usize, usize), d: Dir) -> bool {
        if !walkable(self.grid.get(b.0, b.1)) {
            return false;
        }
        if self.heights.is_none() {
            return true;
        }
        let (ra, rb) = (self.ramps.get(&a), self.ramps.get(&b));
        match (ra, rb) {
            (None, None) => self.level(a) == self.level(b),
            // leaving a ramp: up its high side or down its low side, never sideways
            (Some(r), None) => {
                (d == r.dir && self.level(b) == r.from + 1) || (d == r.dir.opposite() && self.level(b) == r.from)
            }
            // entering a ramp from its low or high side
            (None, Some(r)) => {
                (d == r.dir && self.level(a) == r.from) || (d == r.dir.opposite() && self.level(a) == r.from + 1)
            }
            // stacked ramps (a staircase over several levels)
            (Some(r1), Some(r2)) => {
                r1.dir == r2.dir && ((d == r1.dir && r2.from == r1.from + 1) || (d == r1.dir.opposite() && r1.from == r2.from + 1))
            }
        }
    }

    /// BFS distances (in steps) from `start`; `u32::MAX` = unreachable. Also returns parents.
    pub fn bfs(&self, start: (usize, usize)) -> (Vec<u32>, Vec<usize>) {
        let g = self.grid;
        let mut dist = vec![u32::MAX; g.cells.len()];
        let mut parent = vec![usize::MAX; g.cells.len()];
        if !walkable(g.get(start.0, start.1)) {
            return (dist, parent);
        }
        let s = g.idx(start.0, start.1);
        dist[s] = 0;
        let mut q = VecDeque::from([start]);
        while let Some(a) = q.pop_front() {
            let da = dist[g.idx(a.0, a.1)];
            for d in Dir::ALL {
                let Some(b) = g.step(a.0, a.1, d) else { continue };
                let j = g.idx(b.0, b.1);
                if dist[j] == u32::MAX && self.can_step(a, b, d) {
                    dist[j] = da + 1;
                    parent[j] = g.idx(a.0, a.1);
                    q.push_back(b);
                }
            }
        }
        (dist, parent)
    }

    /// Shortest path `from → to` (inclusive), if any.
    pub fn path(&self, from: (usize, usize), to: (usize, usize)) -> Option<Vec<(usize, usize)>> {
        let (dist, parent) = self.bfs(from);
        let g = self.grid;
        let mut i = g.idx(to.0, to.1);
        if dist[i] == u32::MAX {
            return None;
        }
        let mut out = vec![(to.0, to.1)];
        while parent[i] != usize::MAX {
            i = parent[i];
            out.push((i % g.w, i / g.w));
        }
        out.reverse();
        Some(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rows(r: &[&str]) -> Vec<String> {
        r.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn flat_bfs_and_path() {
        let g = Grid::from_rows(&rows(&["#####", "#S..#", "##.##", "#..G#", "#####"])).unwrap();
        let t = Terrain::new(&g, None, &[]);
        let p = t.path((1, 1), (3, 3)).unwrap();
        assert_eq!(p.first(), Some(&(1, 1)));
        assert_eq!(p.last(), Some(&(3, 3)));
        assert_eq!(p.len(), 5);
        assert!(t.path((1, 1), (0, 0)).is_none());
    }

    #[test]
    fn ramps_connect_levels_only_along_their_axis() {
        // row 1: level 0 | ramp rising east | level 1
        let g = Grid::from_rows(&rows(&["#####", "#./.#", "#...#", "#####"])).unwrap();
        let mut h = vec![0u8; g.cells.len()];
        h[g.idx(3, 1)] = 1;
        h[g.idx(3, 2)] = 1;
        let ramps = [Ramp { x: 2, y: 1, dir: Dir::E, from: 0 }];
        let t = Terrain::new(&g, Some(&h), &ramps);
        assert!(t.path((1, 1), (3, 1)).is_some(), "up the ramp");
        // without the ramp the 1-level step is impassable
        let t2 = Terrain::new(&g, Some(&h), &[]);
        let (dist, _) = t2.bfs((1, 1));
        assert_eq!(dist[g.idx(3, 1)], u32::MAX);
        // sideways off a ramp is not allowed: (2,1) -> (2,2) south
        assert!(!t.can_step((2, 1), (2, 2), Dir::S));
    }

    #[test]
    fn normalize_and_largest_region() {
        let mut g = Grid::from_rows(&rows(&["#######", "#..#..#", "#..#.##", "#######"])).unwrap();
        assert_eq!(g.keep_largest_region(), 4);
        g.normalize_walls();
        assert_eq!(g.count(|c| c == FLOOR), 4);
        assert_eq!(g.get(6, 3), EMPTY, "rock far from floors is empty");
        assert_eq!(g.get(0, 0), WALL);
    }
}
