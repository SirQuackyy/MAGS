//! Sketch-to-level: a hand-painted tile grid (with optional floor levels) that converts into
//! the same [`Layout`] JSON the level generator produces, so the levelgen validator
//! (reachability, path length) and the bridge's `level_build` (blockout / ProBuilder / Tilemap)
//! work unchanged.
//!
//! Files live in `Design/levels/<name>.sketch.json`. Tiles are stored as glyph rows:
//!
//! | glyph | tile | layout glyph |
//! |---|---|---|
//! | ` ` | empty (outside the level) | ` ` |
//! | `#` | wall | `#` |
//! | `.` | floor | `.` |
//! | `D` | door (walkable) | `D` |
//! | `~` | water (blocks walking) | `~` |
//! | `O` | pit (a hole in the floor) | ` ` |
//! | `/` | ramp — paint it at its **low** level; it rises toward the neighbour one level higher | `/` |
//! | `S` `G` `E` `P` `^` | spawn, goal, enemy, pickup, hazard | same |
//!
//! Editing goes through [`SketchEditor`] (brushes, rectangles, lines, flood fill, floor-level
//! painting, undo/redo). Imported drawings are colour-clustered by `studio_media::color_cluster`
//! and mapped onto tiles with [`from_clusters`].

use crate::levelgen::grid::{walkable, Dir, Grid, Ramp, Terrain};
use crate::levelgen::{legend, DifficultyCurve, LevelKind, Layout, Marker, MarkerKind, Validation, MAX_LEVEL};
use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};
use std::collections::VecDeque;
use std::path::{Path, PathBuf};

pub const MAX_W: usize = 96;
pub const MAX_H: usize = 96;
pub const MIN_SIZE: usize = 4;
pub const SKETCH_DIR: &str = "Design/levels";
const MAX_UNDO: usize = 100;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Tile {
    Empty,
    Wall,
    Floor,
    Door,
    Water,
    Pit,
    Ramp,
    Spawn,
    Goal,
    Enemy,
    Pickup,
    Hazard,
}

impl Tile {
    pub const ALL: [Tile; 12] =
        [Tile::Floor, Tile::Wall, Tile::Door, Tile::Water, Tile::Pit, Tile::Ramp, Tile::Spawn, Tile::Goal, Tile::Enemy, Tile::Pickup, Tile::Hazard, Tile::Empty];

    pub fn glyph(self) -> u8 {
        match self {
            Tile::Empty => b' ',
            Tile::Wall => b'#',
            Tile::Floor => b'.',
            Tile::Door => b'D',
            Tile::Water => b'~',
            Tile::Pit => b'O',
            Tile::Ramp => b'/',
            Tile::Spawn => b'S',
            Tile::Goal => b'G',
            Tile::Enemy => b'E',
            Tile::Pickup => b'P',
            Tile::Hazard => b'^',
        }
    }

    pub fn from_glyph(c: u8) -> Option<Tile> {
        Tile::ALL.into_iter().find(|t| t.glyph() == c).or(match c {
            b'_' => Some(Tile::Floor),
            b'X' => Some(Tile::Goal),
            b'C' => Some(Tile::Pickup),
            b'H' => Some(Tile::Hazard),
            _ => None,
        })
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Tile::Empty => "empty",
            Tile::Wall => "wall",
            Tile::Floor => "floor",
            Tile::Door => "door",
            Tile::Water => "water",
            Tile::Pit => "pit",
            Tile::Ramp => "ramp",
            Tile::Spawn => "spawn",
            Tile::Goal => "goal",
            Tile::Enemy => "enemy",
            Tile::Pickup => "pickup",
            Tile::Hazard => "hazard",
        }
    }

    pub fn parse(s: &str) -> Result<Tile> {
        let t = s.trim().to_ascii_lowercase();
        if t.chars().count() == 1 {
            if let Some(x) = Tile::from_glyph(t.as_bytes()[0]).or_else(|| Tile::from_glyph(s.trim().as_bytes()[0])) {
                return Ok(x);
            }
        }
        Tile::ALL
            .into_iter()
            .find(|x| x.as_str() == t || (t == "eraser" && *x == Tile::Empty))
            .with_context(|| format!("unknown tile `{s}` (floor, wall, door, water, pit, ramp, spawn, goal, enemy, pickup, hazard, empty)"))
    }

    /// One-line hint for the brush palette.
    pub fn hint(self) -> &'static str {
        match self {
            Tile::Empty => "Outside the level (eraser)",
            Tile::Wall => "Solid wall",
            Tile::Floor => "Walkable floor",
            Tile::Door => "Doorway: walkable, gets a door frame",
            Tile::Water => "Water: blocks walking",
            Tile::Pit => "Hole in the floor: blocks walking",
            Tile::Ramp => "Ramp: paint it at the low level; rises toward the neighbour one level higher",
            Tile::Spawn => "Player spawn (exactly one)",
            Tile::Goal => "Level goal (exactly one)",
            Tile::Enemy => "Enemy spawn",
            Tile::Pickup => "Pickup / reward",
            Tile::Hazard => "Walkable hazard (spikes, lava)",
        }
    }

    /// Preview colour (RGB) used by the studio canvas.
    pub fn color(self) -> u32 {
        match self {
            Tile::Empty => 0x14161b,
            Tile::Wall => 0x5A6270,
            Tile::Floor => 0x8F9399,
            Tile::Door => 0xA0522D,
            Tile::Water => 0x3B7DD8,
            Tile::Pit => 0x0B0C0F,
            Tile::Ramp => 0xB48A4F,
            Tile::Spawn => 0x3CB371,
            Tile::Goal => 0x4A90E2,
            Tile::Enemy => 0xD9534F,
            Tile::Pickup => 0xF2C230,
            Tile::Hazard => 0xE8590C,
        }
    }

    pub fn is_marker(self) -> bool {
        matches!(self, Tile::Spawn | Tile::Goal | Tile::Enemy | Tile::Pickup | Tile::Hazard)
    }

    /// Glyph in the levelgen layout (pits become holes).
    pub fn layout_glyph(self) -> u8 {
        match self {
            Tile::Pit => b' ',
            t => t.glyph(),
        }
    }
}

/// `Design/levels/<name>.sketch.json`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Sketch {
    pub version: u32,
    pub name: String,
    pub width: usize,
    pub height: usize,
    /// Tile glyph rows (row 0 = far/top edge).
    pub rows: Vec<String>,
    /// Floor level per cell as digit rows (empty = everything at level 0).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub heights: Vec<String>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub brief: String,
}

impl Sketch {
    /// A walled room of `w × h` with an empty floor.
    pub fn new(name: &str, w: usize, h: usize) -> Result<Sketch> {
        check_size(w, h)?;
        let mut cells = vec![Tile::Floor; w * h];
        for y in 0..h {
            for x in 0..w {
                if x == 0 || y == 0 || x == w - 1 || y == h - 1 {
                    cells[y * w + x] = Tile::Wall;
                }
            }
        }
        let mut s = Sketch { version: 1, name: name.into(), width: w, height: h, rows: vec![], heights: vec![], brief: String::new() };
        s.set_cells(&cells, &vec![0; w * h]);
        Ok(s)
    }

    pub fn cells(&self) -> Result<Vec<Tile>> {
        if self.rows.len() != self.height {
            bail!("rows has {} rows, expected {}", self.rows.len(), self.height);
        }
        let mut out = Vec::with_capacity(self.width * self.height);
        for (y, r) in self.rows.iter().enumerate() {
            let b = r.as_bytes();
            if r.chars().count() > self.width {
                bail!("rows[{y}] is longer than width {}", self.width);
            }
            for x in 0..self.width {
                let c = b.get(x).copied().unwrap_or(b' ');
                out.push(Tile::from_glyph(c).with_context(|| format!("rows[{y}][{x}]: unknown tile {:?} (use {})", c as char, glyph_list()))?);
            }
        }
        Ok(out)
    }

    pub fn levels(&self) -> Result<Vec<u8>> {
        if self.heights.is_empty() {
            return Ok(vec![0; self.width * self.height]);
        }
        if self.heights.len() != self.height {
            bail!("heights has {} rows, expected {}", self.heights.len(), self.height);
        }
        let mut out = Vec::with_capacity(self.width * self.height);
        for (y, r) in self.heights.iter().enumerate() {
            if r.len() != self.width {
                bail!("heights[{y}] has {} cells, expected {}", r.len(), self.width);
            }
            for c in r.bytes() {
                if !c.is_ascii_digit() || c - b'0' > MAX_LEVEL {
                    bail!("heights[{y}] must contain digits 0-{MAX_LEVEL}");
                }
                out.push(c - b'0');
            }
        }
        Ok(out)
    }

    fn set_cells(&mut self, cells: &[Tile], levels: &[u8]) {
        let w = self.width;
        self.rows = cells.chunks(w).map(|r| r.iter().map(|t| t.glyph() as char).collect()).collect();
        self.heights = if levels.iter().any(|&l| l > 0) { levels.chunks(w).map(|r| r.iter().map(|l| (b'0' + l) as char).collect()).collect() } else { vec![] };
    }

    pub fn validate_shape(&self) -> Result<()> {
        check_size(self.width, self.height)?;
        self.cells()?;
        self.levels()?;
        Ok(())
    }

    pub fn ascii(&self) -> String {
        self.rows.join("\n")
    }
}

fn glyph_list() -> String {
    Tile::ALL.iter().map(|t| format!("'{}' {}", t.glyph() as char, t.as_str())).collect::<Vec<_>>().join(", ")
}

fn check_size(w: usize, h: usize) -> Result<()> {
    if !(MIN_SIZE..=MAX_W).contains(&w) || !(MIN_SIZE..=MAX_H).contains(&h) {
        bail!("sketch size must be {MIN_SIZE}..={MAX_W} × {MIN_SIZE}..={MAX_H} cells (got {w}×{h})");
    }
    Ok(())
}

/// File stem for a sketch name (`Crypt level 2` → `CryptLevel2`).
pub fn stem(name: &str) -> String {
    let s = crate::shader::file_stem(name.trim());
    if s.is_empty() {
        "Sketch".into()
    } else {
        s
    }
}

pub fn rel_path(name: &str) -> String {
    format!("{SKETCH_DIR}/{}.sketch.json", stem(name))
}

pub fn load(root: &Path, name: &str) -> Result<Sketch> {
    let p = root.join(rel_path(name));
    let text = std::fs::read_to_string(&p).with_context(|| format!("no sketch `{}` ({})", name, p.display()))?;
    let s: Sketch = serde_json::from_str(&text).with_context(|| format!("{} is not a sketch file", p.display()))?;
    s.validate_shape()?;
    Ok(s)
}

pub fn save(root: &Path, s: &Sketch) -> Result<PathBuf> {
    s.validate_shape()?;
    let p = root.join(rel_path(&s.name));
    if let Some(d) = p.parent() {
        std::fs::create_dir_all(d)?;
    }
    std::fs::write(&p, serde_json::to_string_pretty(s)? + "\n")?;
    Ok(p)
}

/// Sketch names in `Design/levels/`.
pub fn list(root: &Path) -> Vec<String> {
    let mut out: Vec<String> = std::fs::read_dir(root.join(SKETCH_DIR))
        .map(|rd| {
            rd.flatten()
                .filter_map(|e| e.file_name().to_str().and_then(|n| n.strip_suffix(".sketch.json")).map(String::from))
                .collect()
        })
        .unwrap_or_default();
    out.sort();
    out
}

// ------------------------------------------------------------------ editing

#[derive(Debug, Clone, PartialEq)]
struct Snapshot {
    cells: Vec<Tile>,
    levels: Vec<u8>,
    w: usize,
    h: usize,
}

/// Brush operations (also the `level_sketch {action:"paint"}` op list).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "lowercase")]
pub enum Op {
    /// Square brush of `size` (1..=9) centred on (x, y).
    Paint { x: usize, y: usize, tile: String, #[serde(default)] size: Option<usize> },
    Erase { x: usize, y: usize, #[serde(default)] size: Option<usize> },
    Rect { x: usize, y: usize, x2: usize, y2: usize, tile: String, #[serde(default)] filled: Option<bool> },
    Line { x: usize, y: usize, x2: usize, y2: usize, tile: String },
    Fill { x: usize, y: usize, tile: String },
    /// Floor level `level` (0-9) for a square brush, or a rectangle when x2/y2 are given.
    Height { x: usize, y: usize, level: u8, #[serde(default)] x2: Option<usize>, #[serde(default)] y2: Option<usize>, #[serde(default)] size: Option<usize> },
}

/// Mutable sketch with undo/redo. Every public edit is one undo step; a drag stroke is
/// wrapped in [`SketchEditor::begin_stroke`] so it undoes as one step too.
#[derive(Debug, Clone)]
pub struct SketchEditor {
    pub name: String,
    pub brief: String,
    w: usize,
    h: usize,
    cells: Vec<Tile>,
    levels: Vec<u8>,
    undo: Vec<Snapshot>,
    redo: Vec<Snapshot>,
    in_stroke: bool,
    pub dirty: bool,
}

impl SketchEditor {
    pub fn new(s: &Sketch) -> Result<Self> {
        s.validate_shape()?;
        Ok(Self {
            name: s.name.clone(),
            brief: s.brief.clone(),
            w: s.width,
            h: s.height,
            cells: s.cells()?,
            levels: s.levels()?,
            undo: vec![],
            redo: vec![],
            in_stroke: false,
            dirty: false,
        })
    }

    pub fn width(&self) -> usize {
        self.w
    }

    pub fn height(&self) -> usize {
        self.h
    }

    pub fn tile(&self, x: usize, y: usize) -> Tile {
        self.cells[y * self.w + x]
    }

    pub fn level(&self, x: usize, y: usize) -> u8 {
        self.levels[y * self.w + x]
    }

    pub fn can_undo(&self) -> bool {
        !self.undo.is_empty()
    }

    pub fn can_redo(&self) -> bool {
        !self.redo.is_empty()
    }

    fn snapshot(&self) -> Snapshot {
        Snapshot { cells: self.cells.clone(), levels: self.levels.clone(), w: self.w, h: self.h }
    }

    fn restore(&mut self, s: Snapshot) {
        self.cells = s.cells;
        self.levels = s.levels;
        self.w = s.w;
        self.h = s.h;
        self.dirty = true;
    }

    fn checkpoint(&mut self) {
        if self.in_stroke {
            return;
        }
        self.undo.push(self.snapshot());
        if self.undo.len() > MAX_UNDO {
            self.undo.remove(0);
        }
        self.redo.clear();
        self.dirty = true;
    }

    /// Start a drag stroke: one undo step for everything until [`Self::end_stroke`].
    pub fn begin_stroke(&mut self) {
        if !self.in_stroke {
            self.checkpoint();
            self.in_stroke = true;
        }
    }

    pub fn end_stroke(&mut self) {
        self.in_stroke = false;
    }

    pub fn undo(&mut self) -> bool {
        self.in_stroke = false;
        match self.undo.pop() {
            Some(s) => {
                self.redo.push(self.snapshot());
                self.restore(s);
                true
            }
            None => false,
        }
    }

    pub fn redo(&mut self) -> bool {
        self.in_stroke = false;
        match self.redo.pop() {
            Some(s) => {
                self.undo.push(self.snapshot());
                self.restore(s);
                true
            }
            None => false,
        }
    }

    fn set(&mut self, x: usize, y: usize, t: Tile) -> bool {
        if x >= self.w || y >= self.h {
            return false;
        }
        let i = y * self.w + x;
        if self.cells[i] == t {
            return false;
        }
        self.cells[i] = t;
        true
    }

    fn square(&self, x: usize, y: usize, size: usize) -> Vec<(usize, usize)> {
        let size = size.clamp(1, 9);
        let r = (size as i64 - 1) / 2;
        let mut out = vec![];
        for dy in -r..=(size as i64 - 1 - r) {
            for dx in -r..=(size as i64 - 1 - r) {
                let (nx, ny) = (x as i64 + dx, y as i64 + dy);
                if nx >= 0 && ny >= 0 && (nx as usize) < self.w && (ny as usize) < self.h {
                    out.push((nx as usize, ny as usize));
                }
            }
        }
        out
    }

    pub fn paint(&mut self, x: usize, y: usize, t: Tile, size: usize) {
        self.checkpoint();
        for (cx, cy) in self.square(x, y, size) {
            self.set(cx, cy, t);
        }
    }

    pub fn rect(&mut self, x0: usize, y0: usize, x1: usize, y1: usize, t: Tile, filled: bool) {
        self.checkpoint();
        let (ax, bx) = (x0.min(x1), x0.max(x1).min(self.w.saturating_sub(1)));
        let (ay, by) = (y0.min(y1), y0.max(y1).min(self.h.saturating_sub(1)));
        for y in ay..=by {
            for x in ax..=bx {
                if filled || x == ax || x == bx || y == ay || y == by {
                    self.set(x, y, t);
                }
            }
        }
    }

    /// Bresenham line, both ends included.
    pub fn line(&mut self, x0: usize, y0: usize, x1: usize, y1: usize, t: Tile) {
        self.checkpoint();
        for (x, y) in line_cells((x0 as i64, y0 as i64), (x1 as i64, y1 as i64)) {
            if x >= 0 && y >= 0 {
                self.set(x as usize, y as usize, t);
            }
        }
    }

    /// 4-connected flood fill of the region of the same tile (and level) as (x, y).
    pub fn fill(&mut self, x: usize, y: usize, t: Tile) -> usize {
        if x >= self.w || y >= self.h {
            return 0;
        }
        let (target, lvl) = (self.tile(x, y), self.level(x, y));
        if target == t {
            return 0;
        }
        self.checkpoint();
        let mut q = VecDeque::from([(x, y)]);
        let mut n = 0;
        while let Some((cx, cy)) = q.pop_front() {
            if self.tile(cx, cy) != target || self.level(cx, cy) != lvl {
                continue;
            }
            self.set(cx, cy, t);
            n += 1;
            for d in Dir::ALL {
                let (dx, dy) = d.delta();
                let (nx, ny) = (cx as i64 + dx, cy as i64 + dy);
                if nx >= 0 && ny >= 0 && (nx as usize) < self.w && (ny as usize) < self.h {
                    q.push_back((nx as usize, ny as usize));
                }
            }
        }
        n
    }

    pub fn set_level(&mut self, x: usize, y: usize, level: u8, size: usize) {
        self.checkpoint();
        let level = level.min(MAX_LEVEL);
        for (cx, cy) in self.square(x, y, size) {
            self.levels[cy * self.w + cx] = level;
        }
    }

    pub fn level_rect(&mut self, x0: usize, y0: usize, x1: usize, y1: usize, level: u8) {
        self.checkpoint();
        let level = level.min(MAX_LEVEL);
        for y in y0.min(y1)..=y0.max(y1).min(self.h.saturating_sub(1)) {
            for x in x0.min(x1)..=x0.max(x1).min(self.w.saturating_sub(1)) {
                self.levels[y * self.w + x] = level;
            }
        }
    }

    /// Resize, keeping the top-left content (new cells are empty at level 0).
    pub fn resize(&mut self, w: usize, h: usize) -> Result<()> {
        check_size(w, h)?;
        self.checkpoint();
        let mut cells = vec![Tile::Empty; w * h];
        let mut levels = vec![0; w * h];
        for y in 0..h.min(self.h) {
            for x in 0..w.min(self.w) {
                cells[y * w + x] = self.cells[y * self.w + x];
                levels[y * w + x] = self.levels[y * self.w + x];
            }
        }
        self.cells = cells;
        self.levels = levels;
        self.w = w;
        self.h = h;
        Ok(())
    }

    /// Replace everything (cleanup results, imports) as one undo step.
    pub fn replace(&mut self, s: &Sketch) -> Result<()> {
        s.validate_shape()?;
        self.checkpoint();
        self.cells = s.cells()?;
        self.levels = s.levels()?;
        self.w = s.width;
        self.h = s.height;
        Ok(())
    }

    pub fn apply(&mut self, op: &Op) -> Result<()> {
        let inside = |x: usize, y: usize| -> Result<()> {
            if x >= self.w || y >= self.h {
                bail!("({x}, {y}) is outside the {}×{} sketch", self.w, self.h);
            }
            Ok(())
        };
        match op {
            Op::Paint { x, y, tile, size } => {
                inside(*x, *y)?;
                self.paint(*x, *y, Tile::parse(tile)?, size.unwrap_or(1));
            }
            Op::Erase { x, y, size } => {
                inside(*x, *y)?;
                self.paint(*x, *y, Tile::Empty, size.unwrap_or(1));
            }
            Op::Rect { x, y, x2, y2, tile, filled } => {
                inside(*x, *y)?;
                self.rect(*x, *y, *x2, *y2, Tile::parse(tile)?, filled.unwrap_or(true));
            }
            Op::Line { x, y, x2, y2, tile } => {
                inside(*x, *y)?;
                self.line(*x, *y, *x2, *y2, Tile::parse(tile)?);
            }
            Op::Fill { x, y, tile } => {
                inside(*x, *y)?;
                self.fill(*x, *y, Tile::parse(tile)?);
            }
            Op::Height { x, y, level, x2, y2, size } => {
                inside(*x, *y)?;
                if *level > MAX_LEVEL {
                    bail!("level must be 0..={MAX_LEVEL}");
                }
                match (x2, y2) {
                    (Some(x2), Some(y2)) => self.level_rect(*x, *y, *x2, *y2, *level),
                    _ => self.set_level(*x, *y, *level, size.unwrap_or(1)),
                }
            }
        }
        Ok(())
    }

    pub fn to_sketch(&self) -> Sketch {
        let mut s = Sketch { version: 1, name: self.name.clone(), width: self.w, height: self.h, rows: vec![], heights: vec![], brief: self.brief.clone() };
        s.set_cells(&self.cells, &self.levels);
        s
    }
}

/// Cells on the Bresenham line from `a` to `b` (both included).
pub fn line_cells(a: (i64, i64), b: (i64, i64)) -> Vec<(i64, i64)> {
    let (mut x0, mut y0) = a;
    let (x1, y1) = b;
    let dx = (x1 - x0).abs();
    let dy = -(y1 - y0).abs();
    let (sx, sy) = (if x0 < x1 { 1 } else { -1 }, if y0 < y1 { 1 } else { -1 });
    let mut err = dx + dy;
    let mut out = vec![];
    loop {
        out.push((x0, y0));
        if x0 == x1 && y0 == y1 {
            break;
        }
        let e2 = 2 * err;
        if e2 >= dy {
            err += dy;
            x0 += sx;
        }
        if e2 <= dx {
            err += dx;
            y0 += sy;
        }
    }
    out
}

// ------------------------------------------------------------------ image import

/// Default tile for a cluster colour: dark → wall, bright/grey → floor, blue → water,
/// red → hazard, green → spawn, yellow → pickup, purple/magenta → enemy, cyan → goal.
pub fn suggest_tile(rgb: [u8; 3]) -> Tile {
    let (r, g, b) = (rgb[0] as f32 / 255.0, rgb[1] as f32 / 255.0, rgb[2] as f32 / 255.0);
    let max = r.max(g).max(b);
    let min = r.min(g).min(b);
    let l = (max + min) / 2.0;
    let sat = if max <= 0.0 { 0.0 } else { (max - min) / max };
    if l < 0.22 {
        return Tile::Wall;
    }
    if sat < 0.25 {
        return if l < 0.45 { Tile::Wall } else { Tile::Floor };
    }
    let h = hue(r, g, b);
    match h {
        h if !(20.0..340.0).contains(&h) => Tile::Hazard,
        h if h < 70.0 => Tile::Pickup,
        h if h < 160.0 => Tile::Spawn,
        h if h < 195.0 => Tile::Goal,
        h if h < 260.0 => Tile::Water,
        _ => Tile::Enemy,
    }
}

fn hue(r: f32, g: f32, b: f32) -> f32 {
    let max = r.max(g).max(b);
    let min = r.min(g).min(b);
    let d = max - min;
    if d <= 1e-6 {
        return 0.0;
    }
    let h = if max == r {
        60.0 * (((g - b) / d) % 6.0)
    } else if max == g {
        60.0 * ((b - r) / d + 2.0)
    } else {
        60.0 * ((r - g) / d + 4.0)
    };
    if h < 0.0 {
        h + 360.0
    } else {
        h
    }
}

/// Build a sketch from per-cell cluster indices (`cells[y * w + x]`) and a cluster → tile
/// mapping. Marker tiles (spawn, goal, enemy, pickup) drawn as blobs collapse to one marker per
/// connected blob (at its centre cell; the rest become floor), so a green circle is one spawn.
pub fn from_clusters(name: &str, w: usize, h: usize, cells: &[u8], mapping: &[Tile]) -> Result<Sketch> {
    check_size(w, h)?;
    if cells.len() != w * h {
        bail!("cluster grid has {} cells, expected {}", cells.len(), w * h);
    }
    let mut tiles: Vec<Tile> = cells
        .iter()
        .map(|&c| mapping.get(c as usize).copied().with_context(|| format!("no tile mapped for colour #{c}")))
        .collect::<Result<_>>()?;
    let mut seen = vec![false; w * h];
    for start in 0..w * h {
        let t = tiles[start];
        if seen[start] || !matches!(t, Tile::Spawn | Tile::Goal | Tile::Enemy | Tile::Pickup) {
            continue;
        }
        let mut blob = vec![];
        let mut q = VecDeque::from([start]);
        seen[start] = true;
        while let Some(i) = q.pop_front() {
            blob.push(i);
            let (x, y) = (i % w, i / w);
            for d in Dir::ALL {
                let (dx, dy) = d.delta();
                let (nx, ny) = (x as i64 + dx, y as i64 + dy);
                if nx >= 0 && ny >= 0 && (nx as usize) < w && (ny as usize) < h {
                    let j = ny as usize * w + nx as usize;
                    if !seen[j] && tiles[j] == t {
                        seen[j] = true;
                        q.push_back(j);
                    }
                }
            }
        }
        let (sx, sy) = blob.iter().fold((0usize, 0usize), |(a, b), &i| (a + i % w, b + i / w));
        let (cx, cy) = (sx as f32 / blob.len() as f32, sy as f32 / blob.len() as f32);
        let centre = *blob
            .iter()
            .min_by(|&&a, &&b| {
                let da = ((a % w) as f32 - cx).powi(2) + ((a / w) as f32 - cy).powi(2);
                let db = ((b % w) as f32 - cx).powi(2) + ((b / w) as f32 - cy).powi(2);
                da.total_cmp(&db).then(a.cmp(&b))
            })
            .unwrap();
        for &i in &blob {
            if i != centre {
                tiles[i] = Tile::Floor;
            }
        }
    }
    let mut s = Sketch { version: 1, name: name.into(), width: w, height: h, rows: vec![], heights: vec![], brief: String::new() };
    s.set_cells(&tiles, &vec![0; w * h]);
    Ok(s)
}

// ------------------------------------------------------------------ export

/// Enemies / pickups / hazards per fifth of the spawn → goal distance (the hand-drawn pacing).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Pacing {
    pub enemies: [usize; 5],
    pub pickups: [usize; 5],
    pub hazards: [usize; 5],
    /// Farthest reachable distance from the spawn (steps).
    pub max_distance: u32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Export {
    pub layout: Layout,
    pub pacing: Pacing,
    /// Conversion notes (ramp direction problems, …) — the validator's issues are in `layout.validation`.
    pub warnings: Vec<String>,
}

/// Convert to the levelgen layout and validate it (reachability; `min_path`/`max_path` bound the
/// spawn → goal path, 0/`usize::MAX` = no bound).
pub fn to_layout(s: &Sketch, min_path: usize, max_path: usize) -> Result<Export> {
    let (w, h) = (s.width, s.height);
    let tiles = s.cells()?;
    let mut levels = s.levels()?;
    let mut warnings = vec![];
    let mut grid = Grid::new(w, h, b' ');
    for (i, t) in tiles.iter().enumerate() {
        grid.cells[i] = t.layout_glyph();
    }
    let has_levels = levels.iter().any(|&l| l > 0);
    // ramps rise toward the 4-neighbour painted exactly one level higher
    let mut ramps = vec![];
    for y in 0..h {
        for x in 0..w {
            if tiles[y * w + x] != Tile::Ramp {
                continue;
            }
            let from = levels[y * w + x];
            let up = Dir::ALL.into_iter().find(|&d| {
                grid.step(x, y, d).is_some_and(|(nx, ny)| walkable(grid.get(nx, ny)) && levels[ny * w + nx] == from + 1)
            });
            match up {
                Some(dir) => ramps.push(Ramp { x, y, dir, from }),
                None => {
                    warnings.push(format!(
                        "ramp at ({x}, {y}) has no walkable neighbour at level {} — paint ramps at the lower floor's level (it is built as floor)",
                        from + 1
                    ));
                    grid.set(x, y, b'.');
                }
            }
        }
    }
    if !has_levels && !ramps.is_empty() {
        warnings.push("ramps without floor levels are flat — paint levels with the height brush".into());
    }
    if !has_levels {
        levels.clear();
    }
    let heights: Vec<String> = if has_levels { levels.chunks(w).map(|r| r.iter().map(|l| (b'0' + l) as char).collect()).collect() } else { vec![] };
    let mut markers: Vec<Marker> = vec![];
    for y in 0..h {
        for x in 0..w {
            if let Some(kind) = MarkerKind::from_glyph(grid.get(x, y)) {
                markers.push(Marker { kind, x, y, room: None, difficulty: 0.0 });
            }
        }
    }
    let mut layout = Layout {
        version: 1,
        kind: LevelKind::Sketch,
        seed: 0,
        used_seed: 0,
        width: w,
        height: h,
        grid: grid.rows(),
        heights,
        ramps,
        rooms: vec![],
        markers,
        critical_path: vec![],
        difficulty_curve: DifficultyCurve::Standard,
        validation: Validation::default(),
        brief: s.brief.clone(),
        legend: legend(),
    };
    layout.validation = crate::levelgen::validate(&layout, min_path, max_path);
    // difficulty = distance along the walk from the spawn, 0..1
    let mut pacing = Pacing::default();
    let spawn = layout.markers.iter().find(|m| m.kind == MarkerKind::Spawn).map(|m| (m.x, m.y));
    if let Some(sp) = spawn {
        let lv = if layout.heights.is_empty() { None } else { Some(levels.as_slice()) };
        let terrain = Terrain::new(&grid, lv, &layout.ramps);
        let (dist, _) = terrain.bfs(sp);
        let max = dist.iter().copied().filter(|&d| d != u32::MAX).max().unwrap_or(0);
        pacing.max_distance = max;
        for m in &mut layout.markers {
            let d = dist[grid.idx(m.x, m.y)];
            if d == u32::MAX || max == 0 {
                continue;
            }
            let f = d as f32 / max as f32;
            m.difficulty = (f * 100.0).round() / 100.0;
            let bucket = ((f * 5.0) as usize).min(4);
            match m.kind {
                MarkerKind::Enemy => pacing.enemies[bucket] += 1,
                MarkerKind::Pickup => pacing.pickups[bucket] += 1,
                MarkerKind::Hazard => pacing.hazards[bucket] += 1,
                _ => {}
            }
        }
    }
    Ok(Export { layout, pacing, warnings })
}

/// Short one-line status for UIs and tool results.
pub fn summary(e: &Export) -> String {
    let v = &e.layout.validation;
    let count = |k: MarkerKind| e.layout.markers.iter().filter(|m| m.kind == k).count();
    let mut s = format!(
        "{}×{}: {} enemies, {} pickups, {} hazards, {} ramps",
        e.layout.width,
        e.layout.height,
        count(MarkerKind::Enemy),
        count(MarkerKind::Pickup),
        count(MarkerKind::Hazard),
        e.layout.ramps.len()
    );
    if v.ok {
        s += &format!(" — ✓ goal reachable in {} steps", v.path_length.unwrap_or(0));
    } else {
        s += &format!(" — ✗ {}", v.issues.join("; "));
    }
    s
}

/// The cleanup agent's answer must keep the size and use sketch glyphs.
pub fn parse_cleanup(base: &Sketch, v: &serde_json::Value) -> Result<Sketch> {
    let rows: Vec<String> = v["rows"]
        .as_array()
        .context("cleanup result has no rows")?
        .iter()
        .map(|r| r.as_str().map(|s| s.to_string()).context("rows must be strings"))
        .collect::<Result<_>>()?;
    if rows.len() != base.height {
        bail!("cleanup returned {} rows, expected {}", rows.len(), base.height);
    }
    let rows: Vec<String> = rows.into_iter().map(|r| format!("{:<w$}", r, w = base.width).chars().take(base.width).collect()).collect();
    let mut s = base.clone();
    s.rows = rows;
    s.validate_shape()?;
    Ok(s)
}

pub fn cleanup_schema() -> serde_json::Value {
    crate::blueprint::strict_object(serde_json::json!({
        "rows": {"type": "array", "items": {"type": "string"}},
        "notes": {"type": "string"}
    }))
}

pub fn cleanup_prompt(s: &Sketch, issues: &[String]) -> String {
    format!(
        "Clean up this hand-drawn level sketch ({w}×{h} cells). Keep the designer's intent and overall shape; fix stray single cells, \
         close gaps in walls that make rooms leak into the void, make corridors at least 2 cells wide where doors/enemies need room, \
         keep exactly one spawn S and one goal G, and make sure the goal and every E/P is reachable from S. Do not add new rooms.\n\
         Glyphs: {glyphs}. Return exactly {h} rows of exactly {w} characters.\n\nIssues found by the validator:\n{issues}\n\nSketch:\n{ascii}",
        w = s.width,
        h = s.height,
        glyphs = glyph_list(),
        issues = if issues.is_empty() { "(none)".to_string() } else { issues.iter().map(|i| format!("- {i}")).collect::<Vec<_>>().join("\n") },
        ascii = s.rows.iter().map(|r| format!("|{r}|")).collect::<Vec<_>>().join("\n"),
    )
}

/// One-task blueprint for "Send to agent: decorate this level".
pub fn decorate_blueprint(name: &str, layout_rel: &str, summary: &str, role: crate::Role) -> crate::blueprint::FeatureBlueprint {
    use crate::blueprint::*;
    let stem = stem(name);
    let detail = if role == crate::Role::Modeling3d {
        format!(
            "Model a modular blockout-replacement kit for the hand-drawn level `{stem}` (layout: {layout_rel}; {summary}).\n\
             1. Read the layout JSON: legend # wall . floor D door ~ water / ramp ^ hazard; 1 cell = 2 m.\n\
             2. Make grid-sized pieces: Wall_2m, Floor_2m, DoorFrame_2m, Ramp_2m (1 m rise), Water_2m plane, Hazard_2m — pivots at the cell centre, metres, Unity axes.\n\
             3. Budget with mesh_budget_and_rig_auditor, check the style bible, submit_for_review each piece.\n\
             4. Report the staged paths so Unity Systems can pass them as unity_level_build tileMap prefabs."
        )
    } else {
        format!(
            "Build and decorate the hand-drawn level `{stem}` (layout: {layout_rel}; {summary}).\n\
             1. unity_level_build {{layoutPath: \"{layout_rel}\", mode: \"blockout\", scenePath: \"Assets/_Project/Scenes/Levels/{stem}.unity\"}} unless that scene already exists.\n\
             2. Decorate without changing walkable space: lighting, props from asset_library_search/fetch (CC0) or existing prefabs, \
                enemy/pickup prefabs on the markers, door/water/hazard visuals. Keep every marker reachable (re-run unity_level_build's NavMesh check or play it).\n\
             3. unity_screenshot the result; summarise what you placed."
        )
    };
    FeatureBlueprint {
        title: format!("Decorate level {stem}"),
        summary: detail.clone(),
        activated_agents: vec![role],
        architecture: Architecture { modules: vec![], event_channels: vec![], save_data_impact: "none".into(), integration_points: vec![] },
        assets: vec![],
        test_plan: vec![],
        tasks: vec![BlueprintTask { contract: Default::default(),
            id: QUICK_EDIT_TASK.into(),
            role,
            title: format!("Decorate level {stem}"),
            detail,
            deps: vec![],
            produces_assets: vec![],
            consumes_assets: vec![],
            persona: None,
        }],
        risks: vec![],
        scope: ScopeEstimate { scripts: 0, models: if role == crate::Role::Modeling3d { 6 } else { 0 }, animations: 0, ui_screens: 0, sfx: 0 },
        critique: vec![],
        constraints: vec!["Keep the hand-drawn layout: no new walls or rooms, every marker stays reachable".into()],
        gdd_sections: vec![],
        alternatives: vec![],
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn room() -> Sketch {
        let mut s = Sketch::new("Test room", 12, 8).unwrap();
        let mut e = SketchEditor::new(&s).unwrap();
        e.paint(2, 2, Tile::Spawn, 1);
        e.paint(9, 5, Tile::Goal, 1);
        s = e.to_sketch();
        s
    }

    #[test]
    fn tiles_roundtrip_and_parse() {
        for t in Tile::ALL {
            assert_eq!(Tile::from_glyph(t.glyph()), Some(t));
            assert_eq!(Tile::parse(t.as_str()).unwrap(), t);
        }
        assert_eq!(Tile::parse("#").unwrap(), Tile::Wall);
        assert_eq!(Tile::parse("eraser").unwrap(), Tile::Empty);
        assert!(Tile::parse("lava").is_err());
        assert_eq!(Tile::Pit.layout_glyph(), b' ');
    }

    #[test]
    fn brushes_rect_line_fill() {
        let s = Sketch::new("b", 10, 10).unwrap();
        let mut e = SketchEditor::new(&s).unwrap();
        e.paint(5, 5, Tile::Water, 3);
        for (x, y) in [(4, 4), (5, 5), (6, 6)] {
            assert_eq!(e.tile(x, y), Tile::Water);
        }
        assert_eq!(e.tile(3, 3), Tile::Floor);
        e.rect(1, 1, 3, 2, Tile::Hazard, false);
        assert_eq!(e.tile(1, 1), Tile::Hazard);
        e.line(1, 8, 8, 8, Tile::Wall);
        assert!((1..=8).all(|x| e.tile(x, 8) == Tile::Wall));
        let cells = line_cells((0, 0), (3, 1));
        assert_eq!(cells.first(), Some(&(0, 0)));
        assert_eq!(cells.last(), Some(&(3, 1)));
        assert_eq!(cells.len(), 4);
        // fill replaces the connected floor region only
        let mut f = SketchEditor::new(&Sketch::new("f", 8, 6).unwrap()).unwrap();
        f.line(4, 0, 4, 5, Tile::Wall);
        let n = f.fill(1, 1, Tile::Water);
        assert_eq!(n, 3 * 4, "left half interior (x 1..=3, y 1..=4)");
        assert_eq!(f.tile(5, 2), Tile::Floor, "right side untouched");
        assert_eq!(f.fill(1, 1, Tile::Water), 0, "filling with the same tile is a no-op");
    }

    #[test]
    fn undo_redo_and_strokes() {
        let mut e = SketchEditor::new(&Sketch::new("u", 8, 8).unwrap()).unwrap();
        assert!(!e.can_undo());
        e.begin_stroke();
        e.paint(2, 2, Tile::Wall, 1);
        e.paint(3, 2, Tile::Wall, 1);
        e.paint(4, 2, Tile::Wall, 1);
        e.end_stroke();
        e.paint(5, 5, Tile::Enemy, 1);
        assert!(e.undo());
        assert_eq!(e.tile(5, 5), Tile::Floor);
        assert_eq!(e.tile(3, 2), Tile::Wall, "the stroke is still there");
        assert!(e.undo(), "the whole stroke undoes as one step");
        assert_eq!(e.tile(3, 2), Tile::Floor);
        assert!(!e.undo());
        assert!(e.redo());
        assert_eq!(e.tile(4, 2), Tile::Wall);
        e.paint(1, 1, Tile::Pit, 1);
        assert!(!e.can_redo(), "a new edit clears redo");
        e.resize(12, 6).unwrap();
        assert_eq!((e.width(), e.height()), (12, 6));
        assert_eq!(e.tile(11, 0), Tile::Empty);
        assert!(e.undo());
        assert_eq!((e.width(), e.height()), (8, 8));
    }

    #[test]
    fn grid_to_layout_validates_and_paces() {
        let s = room();
        let ex = to_layout(&s, 0, usize::MAX).unwrap();
        assert_eq!(ex.layout.kind, LevelKind::Sketch);
        assert!(ex.layout.validation.ok, "{:?}", ex.layout.validation.issues);
        assert_eq!(ex.layout.validation.path_length, Some(7 + 3));
        assert_eq!(ex.layout.markers.len(), 2);
        // the json round-trips through the levelgen Layout type
        let json = serde_json::to_string(&ex.layout).unwrap();
        let back: Layout = serde_json::from_str(&json).unwrap();
        assert_eq!(back, ex.layout);

        // a water moat blocks the goal; a door in a wall does not
        let mut e = SketchEditor::new(&s).unwrap();
        e.line(6, 1, 6, 6, Tile::Water);
        let blocked = to_layout(&e.to_sketch(), 0, usize::MAX).unwrap();
        assert!(!blocked.layout.validation.goal_reachable);
        e.line(6, 1, 6, 6, Tile::Wall);
        e.paint(6, 3, Tile::Door, 1);
        e.paint(4, 4, Tile::Enemy, 1);
        e.paint(8, 2, Tile::Pickup, 1);
        let ok = to_layout(&e.to_sketch(), 0, usize::MAX).unwrap();
        assert!(ok.layout.validation.ok, "{:?}", ok.layout.validation.issues);
        assert_eq!(ok.layout.grid[3].as_bytes()[6], b'D');
        assert_eq!(ok.pacing.enemies.iter().sum::<usize>(), 1);
        assert_eq!(ok.pacing.pickups.iter().sum::<usize>(), 1);
        let enemy = ok.layout.markers.iter().find(|m| m.kind == MarkerKind::Enemy).unwrap();
        assert!(enemy.difficulty > 0.0 && enemy.difficulty < 1.0);
        // pits are holes in the layout
        e.paint(2, 5, Tile::Pit, 1);
        assert_eq!(to_layout(&e.to_sketch(), 0, usize::MAX).unwrap().layout.grid[5].as_bytes()[2], b' ');
        // path bounds are enforced
        assert!(!to_layout(&s, 50, usize::MAX).unwrap().layout.validation.ok);
    }

    #[test]
    fn ramps_rise_toward_the_higher_neighbour() {
        let mut e = SketchEditor::new(&Sketch::new("r", 10, 5).unwrap()).unwrap();
        e.paint(1, 2, Tile::Spawn, 1);
        e.paint(8, 2, Tile::Goal, 1);
        e.level_rect(6, 1, 8, 3, 1);
        e.paint(5, 2, Tile::Ramp, 1); // level 0, east neighbour is level 1
        e.line(5, 1, 5, 1, Tile::Wall);
        e.line(5, 3, 5, 3, Tile::Wall);
        let ex = to_layout(&e.to_sketch(), 0, usize::MAX).unwrap();
        assert_eq!(ex.layout.ramps.len(), 1);
        assert_eq!(ex.layout.ramps[0].dir, Dir::E);
        assert_eq!(ex.layout.ramps[0].from, 0);
        assert!(ex.layout.validation.goal_reachable, "{:?}", ex.layout.validation.issues);
        assert!(ex.warnings.is_empty(), "{:?}", ex.warnings);
        // without the ramp the raised goal is unreachable
        e.paint(5, 2, Tile::Wall, 1);
        assert!(!to_layout(&e.to_sketch(), 0, usize::MAX).unwrap().layout.validation.goal_reachable);
        // a ramp with no higher neighbour is reported and built flat
        e.paint(5, 2, Tile::Floor, 1);
        e.paint(2, 2, Tile::Ramp, 1);
        let flat = to_layout(&e.to_sketch(), 0, usize::MAX).unwrap();
        assert!(flat.warnings.iter().any(|w| w.contains("ramp at (2, 2)")));
        assert_eq!(flat.layout.grid[2].as_bytes()[2], b'.');
    }

    #[test]
    fn clusters_map_to_tiles_and_marker_blobs_collapse() {
        // 6×4: cluster 0 = wall border, 1 = floor, 2 = a 2×2 green spawn blob, 3 = one red cell
        let (w, h) = (6, 4);
        let mut cells = vec![1u8; w * h];
        for y in 0..h {
            for x in 0..w {
                if x == 0 || y == 0 || x == w - 1 || y == h - 1 {
                    cells[y * w + x] = 0;
                }
            }
        }
        cells[w + 1] = 2;
        cells[w + 2] = 2;
        cells[2 * w + 1] = 2;
        cells[2 * w + 2] = 2;
        cells[2 * w + 4] = 3;
        let s = from_clusters("img", w, h, &cells, &[Tile::Wall, Tile::Floor, Tile::Spawn, Tile::Hazard]).unwrap();
        let spawns: usize = s.rows.iter().map(|r| r.matches('S').count()).sum();
        assert_eq!(spawns, 1, "{:?}", s.rows);
        assert_eq!(s.rows[2].as_bytes()[4], b'^', "hazards are area tiles, not collapsed");
        assert!(from_clusters("bad", w, h, &cells, &[Tile::Wall]).is_err(), "unmapped colour");
        assert_eq!(suggest_tile([10, 10, 12]), Tile::Wall);
        assert_eq!(suggest_tile([230, 230, 225]), Tile::Floor);
        assert_eq!(suggest_tile([40, 90, 220]), Tile::Water);
        assert_eq!(suggest_tile([220, 30, 30]), Tile::Hazard);
        assert_eq!(suggest_tile([30, 200, 60]), Tile::Spawn);
    }

    #[test]
    fn files_and_cleanup_parsing() {
        let tmp = tempfile::tempdir().unwrap();
        let s = room();
        let p = save(tmp.path(), &s).unwrap();
        assert!(p.ends_with("Design/levels/TestRoom.sketch.json"));
        assert_eq!(load(tmp.path(), "Test room").unwrap(), s);
        assert_eq!(list(tmp.path()), vec!["TestRoom".to_string()]);
        let mut bad = s.clone();
        bad.rows[1] = "#....X?....#".into();
        assert!(save(tmp.path(), &bad).is_err(), "unknown glyph");
        let v = serde_json::json!({"rows": s.rows.iter().map(|r| r.trim_end().to_string()).collect::<Vec<_>>(), "notes": ""});
        assert_eq!(parse_cleanup(&s, &v).unwrap().rows, s.rows, "short rows are padded");
        assert!(parse_cleanup(&s, &serde_json::json!({"rows": ["#"]})).is_err());
        assert!(cleanup_prompt(&s, &["goal is not reachable".into()]).contains("goal is not reachable"));
        let bp = decorate_blueprint("Test room", "Assets/_Project/Levels/TestRoom.level.json", "ok", crate::Role::UnitySystems);
        assert!(bp.tasks[0].detail.contains("unity_level_build"));
    }
}
