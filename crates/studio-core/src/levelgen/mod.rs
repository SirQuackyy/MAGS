//! Deterministic level generators for blockouts.
//!
//! * [`LevelKind::Bsp`] — rooms + corridors from a binary space partition.
//! * [`LevelKind::Cave`] — cellular-automata caves.
//! * [`LevelKind::Wfc`] — Wave Function Collapse learned from a tiny example grid.
//! * [`LevelKind::Graybox`] — 3D BSP rooms on several floor levels joined by ramps.
//!
//! Every generator produces the same [`Layout`] JSON: an ASCII grid in the `unity_blockout`
//! legend (`#` wall, `.` floor, `/` ramp, `S` spawn, `G` goal, `E` enemy, `P` pickup,
//! `^` hazard, ` ` empty; row 0 = far/top edge), optional per-cell floor levels, rooms with a
//! difficulty along the critical path (intro → rise → peak → cooldown) and a reachability
//! report. Same params + seed ⇒ identical layout on every machine.

mod bsp;
mod cave;
mod graybox;
pub mod grid;
pub mod rng;
pub mod wfc;

use anyhow::{bail, Result};
use grid::{walkable, Grid, Ramp, Terrain, ENEMY, FLOOR, GOAL, HAZARD, PICKUP, RAMP, SPAWN};
use rng::{derive, Rng};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::str::FromStr;

pub const SAVED_LEVEL_PREVIEW_LIMIT: u64 = 1024 * 1024;
pub const MAX_SIZE: usize = 128;
pub const MAX_WFC_SIZE: usize = 64;
pub const MAX_LEVEL: u8 = 9;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum LevelKind {
    Bsp,
    Cave,
    Wfc,
    Graybox,
    /// Hand-drawn in the Sketch level tab / `level_sketch` (never generated; not in [`LevelKind::ALL`]).
    Sketch,
}

impl LevelKind {
    pub const ALL: [LevelKind; 4] = [LevelKind::Bsp, LevelKind::Cave, LevelKind::Wfc, LevelKind::Graybox];

    pub fn as_str(self) -> &'static str {
        match self {
            LevelKind::Bsp => "bsp",
            LevelKind::Cave => "cave",
            LevelKind::Wfc => "wfc",
            LevelKind::Graybox => "graybox",
            LevelKind::Sketch => "sketch",
        }
    }

    pub fn title(self) -> &'static str {
        match self {
            LevelKind::Bsp => "Rooms + corridors (BSP)",
            LevelKind::Cave => "Caves (cellular automata)",
            LevelKind::Wfc => "Dungeon (Wave Function Collapse)",
            LevelKind::Graybox => "3D graybox (levels + ramps)",
            LevelKind::Sketch => "Hand-drawn sketch",
        }
    }
}

impl FromStr for LevelKind {
    type Err = String;
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        LevelKind::ALL.into_iter().find(|k| k.as_str().eq_ignore_ascii_case(s.trim())).ok_or_else(|| format!("unknown level kind `{s}` (bsp, cave, wfc, graybox)"))
    }
}

/// Difficulty over critical-path progress `t ∈ [0, 1]` → `[0, 1]`.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(try_from = "CurveRepr", into = "CurveRepr")]
pub enum DifficultyCurve {
    /// intro (0.1–0.2) → rise (smoothstep to 0.9) → peak (1.0) → cooldown (0.6)
    #[default]
    Standard,
    Linear,
    Flat,
    /// Evenly spaced control points, linearly interpolated.
    Custom(Vec<f32>),
}

#[derive(Serialize, Deserialize)]
#[serde(untagged)]
enum CurveRepr {
    Name(String),
    Points(Vec<f32>),
}

impl TryFrom<CurveRepr> for DifficultyCurve {
    type Error = String;
    fn try_from(r: CurveRepr) -> Result<Self, String> {
        match r {
            CurveRepr::Name(n) => match n.to_ascii_lowercase().as_str() {
                "standard" | "" => Ok(DifficultyCurve::Standard),
                "linear" => Ok(DifficultyCurve::Linear),
                "flat" => Ok(DifficultyCurve::Flat),
                other => Err(format!("unknown difficulty curve `{other}` (standard, linear, flat or [numbers])")),
            },
            CurveRepr::Points(p) if p.is_empty() || p.len() > 32 => Err("difficultyCurve needs 1..=32 points".into()),
            CurveRepr::Points(p) => Ok(DifficultyCurve::Custom(p.into_iter().map(|v| v.clamp(0.0, 1.0)).collect())),
        }
    }
}

impl From<DifficultyCurve> for CurveRepr {
    fn from(c: DifficultyCurve) -> Self {
        match c {
            DifficultyCurve::Standard => CurveRepr::Name("standard".into()),
            DifficultyCurve::Linear => CurveRepr::Name("linear".into()),
            DifficultyCurve::Flat => CurveRepr::Name("flat".into()),
            DifficultyCurve::Custom(p) => CurveRepr::Points(p),
        }
    }
}

impl DifficultyCurve {
    pub fn eval(&self, t: f32) -> f32 {
        let t = t.clamp(0.0, 1.0);
        let v = match self {
            DifficultyCurve::Standard => {
                if t < 0.15 {
                    0.1 + t / 0.15 * 0.1
                } else if t < 0.75 {
                    let u = (t - 0.15) / 0.6;
                    0.2 + 0.7 * u * u * (3.0 - 2.0 * u)
                } else if t < 0.9 {
                    0.9 + (t - 0.75) / 0.15 * 0.1
                } else {
                    1.0 - (t - 0.9) / 0.1 * 0.4
                }
            }
            DifficultyCurve::Linear => 0.1 + 0.9 * t,
            DifficultyCurve::Flat => 0.5,
            DifficultyCurve::Custom(p) => match p.len() {
                0 => 0.5,
                1 => p[0],
                n => {
                    let x = t * (n - 1) as f32;
                    let i = (x.floor() as usize).min(n - 2);
                    let f = x - i as f32;
                    p[i] + (p[i + 1] - p[i]) * f
                }
            },
        };
        v.clamp(0.0, 1.0)
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GenParams {
    pub kind: LevelKind,
    pub width: usize,
    pub height: usize,
    #[serde(default)]
    pub seed: u64,
    /// Target room count (BSP/graybox) or pacing zones (cave/WFC).
    #[serde(default)]
    pub rooms: Option<usize>,
    #[serde(default)]
    pub difficulty_curve: DifficultyCurve,
    /// Enemy density multiplier (default 1.0, 0 = no enemies).
    #[serde(default)]
    pub enemy_density: Option<f32>,
    #[serde(default)]
    pub min_path: Option<usize>,
    #[serde(default)]
    pub max_path: Option<usize>,
    /// Highest floor level (graybox, default 3).
    #[serde(default)]
    pub max_level: Option<u8>,
    #[serde(default)]
    pub max_attempts: Option<u32>,
    /// Free-text design brief, kept in the layout for the agent that builds it.
    #[serde(default)]
    pub brief: String,
}

impl GenParams {
    pub fn new(kind: LevelKind, width: usize, height: usize, seed: u64) -> Self {
        Self {
            kind,
            width,
            height,
            seed,
            rooms: None,
            difficulty_curve: DifficultyCurve::Standard,
            enemy_density: None,
            min_path: None,
            max_path: None,
            max_level: None,
            max_attempts: None,
            brief: String::new(),
        }
    }

    fn path_range(&self) -> (usize, usize) {
        let min = self.min_path.unwrap_or(self.width.max(self.height) / 2);
        let max = self.max_path.unwrap_or(self.width * self.height).max(min);
        (min, max)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum RoomRole {
    Start,
    Goal,
    Path,
    Side,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Room {
    pub id: usize,
    pub x: usize,
    pub y: usize,
    pub w: usize,
    pub h: usize,
    pub role: RoomRole,
    /// Index on the critical path (spawn room = 0).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub order: Option<usize>,
    pub difficulty: f32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub level: Option<u8>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum MarkerKind {
    Spawn,
    Goal,
    Enemy,
    Pickup,
    Hazard,
}

impl MarkerKind {
    pub fn glyph(self) -> u8 {
        match self {
            MarkerKind::Spawn => SPAWN,
            MarkerKind::Goal => GOAL,
            MarkerKind::Enemy => ENEMY,
            MarkerKind::Pickup => PICKUP,
            MarkerKind::Hazard => HAZARD,
        }
    }

    pub fn from_glyph(c: u8) -> Option<Self> {
        Some(match c {
            SPAWN => MarkerKind::Spawn,
            GOAL => MarkerKind::Goal,
            ENEMY => MarkerKind::Enemy,
            PICKUP => MarkerKind::Pickup,
            HAZARD => MarkerKind::Hazard,
            _ => return None,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Marker {
    pub kind: MarkerKind,
    pub x: usize,
    pub y: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub room: Option<usize>,
    #[serde(default)]
    pub difficulty: f32,
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Validation {
    pub ok: bool,
    pub goal_reachable: bool,
    /// Steps on the shortest spawn → goal path.
    pub path_length: Option<usize>,
    pub path_range: [usize; 2],
    /// Markers that cannot be reached from the spawn.
    pub unreachable: Vec<Marker>,
    pub issues: Vec<String>,
    pub floor_cells: usize,
    /// Generation attempts used (1 = first seed worked).
    #[serde(default)]
    pub attempts: u32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Layout {
    pub version: u32,
    pub kind: LevelKind,
    pub seed: u64,
    /// The seed that produced this layout after retries (equals `seed` on the first attempt).
    pub used_seed: u64,
    pub width: usize,
    pub height: usize,
    pub grid: Vec<String>,
    /// Floor level per cell as digit strings (graybox only).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub heights: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub ramps: Vec<Ramp>,
    pub rooms: Vec<Room>,
    pub markers: Vec<Marker>,
    /// Room ids from spawn to goal.
    pub critical_path: Vec<usize>,
    pub difficulty_curve: DifficultyCurve,
    pub validation: Validation,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub brief: String,
    pub legend: BTreeMap<String, String>,
}

pub fn legend() -> BTreeMap<String, String> {
    [("#", "wall"), (".", "floor"), (" ", "empty"), ("/", "ramp"), ("S", "spawn"), ("G", "goal"), ("E", "enemy"), ("P", "pickup"), ("^", "hazard"), ("D", "door"), ("~", "water")]
        .into_iter()
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .collect()
}

impl Layout {
    pub fn ascii(&self) -> String {
        self.grid.join("\n")
    }

    pub fn summary(&self) -> String {
        let count = |k: MarkerKind| self.markers.iter().filter(|m| m.kind == k).count();
        format!(
            "{} {}×{} seed {}: {} rooms/zones, path {} steps, {} enemies, {} pickups, {} hazards{}{}",
            self.kind.as_str(),
            self.width,
            self.height,
            self.used_seed,
            self.rooms.len(),
            self.validation.path_length.map(|l| l.to_string()).unwrap_or_else(|| "—".into()),
            count(MarkerKind::Enemy),
            count(MarkerKind::Pickup),
            count(MarkerKind::Hazard),
            if self.ramps.is_empty() { String::new() } else { format!(", {} ramps", self.ramps.len()) },
            if self.validation.ok { String::new() } else { format!(" — NOT VALID: {}", self.validation.issues.join("; ")) },
        )
    }

    /// The grid as cells (markers included).
    pub fn to_grid(&self) -> Result<Grid> {
        let g = Grid::from_rows(&self.grid).map_err(anyhow::Error::msg)?;
        if g.w != self.width || g.h != self.height {
            bail!("grid is {}×{} but width/height say {}×{}", g.w, g.h, self.width, self.height);
        }
        Ok(g)
    }

    pub fn height_cells(&self) -> Result<Option<Vec<u8>>> {
        if self.heights.is_empty() {
            return Ok(None);
        }
        if self.heights.len() != self.height {
            bail!("heights has {} rows, expected {}", self.heights.len(), self.height);
        }
        let mut out = Vec::with_capacity(self.width * self.height);
        for (y, row) in self.heights.iter().enumerate() {
            if row.len() != self.width {
                bail!("heights[{y}] has {} cells, expected {}", row.len(), self.width);
            }
            for c in row.bytes() {
                if !c.is_ascii_digit() {
                    bail!("heights[{y}] must contain digits 0-9");
                }
                out.push(c - b'0');
            }
        }
        Ok(Some(out))
    }
}

// ------------------------------------------------------------------ generator internals

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Rect {
    pub x: usize,
    pub y: usize,
    pub w: usize,
    pub h: usize,
}

impl Rect {
    pub fn center(&self) -> (usize, usize) {
        (self.x + self.w / 2, self.y + self.h / 2)
    }

    pub fn contains(&self, x: usize, y: usize) -> bool {
        x >= self.x && y >= self.y && x < self.x + self.w && y < self.y + self.h
    }

    pub fn cells(&self) -> impl Iterator<Item = (usize, usize)> + '_ {
        (self.y..self.y + self.h).flat_map(move |y| (self.x..self.x + self.w).map(move |x| (x, y)))
    }
}

#[derive(Debug, Clone)]
pub(crate) struct Corridor {
    pub a: usize,
    pub b: usize,
    pub path: Vec<(usize, usize)>,
}

/// Raw generator output before pacing.
pub(crate) struct Base {
    pub grid: Grid,
    pub heights: Option<Vec<u8>>,
    pub ramps: Vec<Ramp>,
    /// Empty for cave/WFC (zones are derived from distances instead).
    pub rooms: Vec<Rect>,
    pub corridors: Vec<Corridor>,
    pub room_levels: Vec<u8>,
}

/// Generate a validated layout, retrying derived seeds (bounded) until it validates. If no
/// attempt validates, the last generated layout is returned with `validation.ok == false`.
pub fn generate(p: &GenParams) -> Result<Layout> {
    check_params(p)?;
    // Graybox corridors can reject several elevation assignments in a row.
    // Keep the same seed sequence and only extend the default for this mode.
    let default_attempts = if p.kind == LevelKind::Graybox { 32 } else { 12 };
    let attempts = p.max_attempts.unwrap_or(default_attempts).clamp(1, 64);
    let mut last: Option<Layout> = None;
    let mut last_err = String::new();
    for a in 0..attempts {
        let seed = derive(p.seed, a);
        match generate_once(p, seed) {
            Ok(mut l) => {
                l.validation.attempts = a + 1;
                if l.validation.ok {
                    return Ok(l);
                }
                last = Some(l);
            }
            Err(e) => last_err = e,
        }
    }
    match last {
        Some(l) => Ok(l),
        None => bail!("no usable {} layout after {attempts} attempt(s): {last_err}", p.kind.as_str()),
    }
}

fn check_params(p: &GenParams) -> Result<()> {
    let max = if p.kind == LevelKind::Wfc { MAX_WFC_SIZE } else { MAX_SIZE };
    if !(12..=max).contains(&p.width) || !(12..=max).contains(&p.height) {
        bail!("width and height must be 12..={max} for {}", p.kind.as_str());
    }
    if let Some(r) = p.rooms {
        if !(2..=40).contains(&r) {
            bail!("rooms must be 2..=40");
        }
    }
    if let Some(d) = p.enemy_density {
        if !(0.0..=4.0).contains(&d) {
            bail!("enemyDensity must be 0..=4");
        }
    }
    if p.max_level.is_some_and(|l| l > MAX_LEVEL) {
        bail!("maxLevel must be ≤ {MAX_LEVEL}");
    }
    Ok(())
}

fn generate_once(p: &GenParams, seed: u64) -> Result<Layout, String> {
    let mut rng = Rng::new(seed);
    let rooms_target = p.rooms.unwrap_or(((p.width * p.height) / 160).clamp(4, 16));
    let mut base = match p.kind {
        LevelKind::Bsp => bsp::generate(p.width, p.height, rooms_target, &mut rng)?,
        LevelKind::Cave => cave::generate(p.width, p.height, &mut rng)?,
        LevelKind::Wfc => {
            let (mut grid, _) = wfc::run(wfc::DUNGEON_EXAMPLE, p.width, p.height, 3, rng.next_u64(), 4).map_err(|e| e.to_string())?;
            let floor = grid.keep_largest_region();
            if (floor as f32) < ((p.width - 2) * (p.height - 2)) as f32 * 0.2 {
                return Err(format!("WFC region too small ({floor} cells)"));
            }
            Base { grid, heights: None, ramps: vec![], rooms: vec![], corridors: vec![], room_levels: vec![] }
        }
        LevelKind::Graybox => graybox::generate(p.width, p.height, rooms_target, p.max_level.unwrap_or(3).max(1), &mut rng)?,
        LevelKind::Sketch => return Err("sketch layouts are drawn (Sketch level tab / level_sketch), not generated".into()),
    };
    let (rooms, markers, critical_path) = if base.rooms.is_empty() { populate_zones(&mut base, p, &mut rng)? } else { populate_rooms(&mut base, p, &mut rng)? };
    base.grid.normalize_walls();
    let heights: Vec<String> = base
        .heights
        .as_ref()
        .map(|h| h.chunks(p.width).map(|r| r.iter().map(|l| (b'0' + l) as char).collect()).collect())
        .unwrap_or_default();
    let mut layout = Layout {
        version: 1,
        kind: p.kind,
        seed: p.seed,
        used_seed: seed,
        width: p.width,
        height: p.height,
        grid: base.grid.rows(),
        heights,
        ramps: base.ramps.clone(),
        rooms,
        markers,
        critical_path,
        difficulty_curve: p.difficulty_curve.clone(),
        validation: Validation::default(),
        brief: p.brief.clone(),
        legend: legend(),
    };
    let (min, max) = p.path_range();
    layout.validation = validate(&layout, min, max);
    Ok(layout)
}

fn free_cells(g: &Grid, cells: impl Iterator<Item = (usize, usize)>) -> Vec<(usize, usize)> {
    cells.filter(|&(x, y)| g.get(x, y) == FLOOR).collect()
}

/// Cells whose 8 neighbours are all walkable (hazards there never block a doorway).
fn open_cell(g: &Grid, x: usize, y: usize) -> bool {
    (-1i64..=1).all(|dy| {
        (-1i64..=1).all(|dx| {
            let (nx, ny) = (x as i64 + dx, y as i64 + dy);
            nx >= 0 && ny >= 0 && (nx as usize) < g.w && (ny as usize) < g.h && walkable(g.get(nx as usize, ny as usize)) && g.get(nx as usize, ny as usize) != RAMP
        })
    })
}

fn nearest_free(g: &Grid, cells: &[(usize, usize)], target: (usize, usize)) -> Option<(usize, usize)> {
    cells.iter().copied().filter(|&(x, y)| g.get(x, y) == FLOOR).min_by_key(|&(x, y)| (x.abs_diff(target.0) + y.abs_diff(target.1), y, x))
}

fn place(g: &mut Grid, markers: &mut Vec<Marker>, kind: MarkerKind, at: (usize, usize), room: Option<usize>, difficulty: f32) {
    g.set(at.0, at.1, kind.glyph());
    markers.push(Marker { kind, x: at.0, y: at.1, room, difficulty: (difficulty * 100.0).round() / 100.0 });
}

/// What [`scatter`] places: `n` markers of `kind` tagged with room + difficulty.
struct Batch {
    kind: MarkerKind,
    n: usize,
    room: Option<usize>,
    d: f32,
    /// only cells whose 8 neighbours are walkable (keeps doorways free)
    open_only: bool,
}

fn scatter(g: &mut Grid, markers: &mut Vec<Marker>, rng: &mut Rng, cells: &[(usize, usize)], keep_away: (usize, usize), b: Batch) {
    let mut pool: Vec<(usize, usize)> = cells
        .iter()
        .copied()
        .filter(|&(x, y)| g.get(x, y) == FLOOR && x.abs_diff(keep_away.0) + y.abs_diff(keep_away.1) > 2 && (!b.open_only || open_cell(g, x, y)))
        .collect();
    rng.shuffle(&mut pool);
    for at in pool.into_iter().take(b.n) {
        place(g, markers, b.kind, at, b.room, b.d);
    }
}

type Populated = (Vec<Room>, Vec<Marker>, Vec<usize>);

fn populate_rooms(base: &mut Base, p: &GenParams, rng: &mut Rng) -> Result<Populated, String> {
    let n = base.rooms.len();
    let mut adj = vec![BTreeSet::new(); n];
    for c in &base.corridors {
        adj[c.a].insert(c.b);
        adj[c.b].insert(c.a);
    }
    let start = rng.range(0, n);
    let (dist, parent) = graph_bfs(&adj, &[start]);
    if dist.contains(&usize::MAX) {
        return Err("room graph is disconnected".into());
    }
    let goal = (0..n).max_by_key(|&i| (dist[i], std::cmp::Reverse(i))).unwrap_or(0);
    let mut path = vec![goal];
    while let Some(&last) = path.last() {
        if parent[last] == usize::MAX {
            break;
        }
        path.push(parent[last]);
    }
    path.reverse();
    let order: BTreeMap<usize, usize> = path.iter().enumerate().map(|(i, r)| (*r, i)).collect();
    let span = (path.len().max(2) - 1) as f32;
    let mut difficulty = vec![0.0f32; n];
    for (i, r) in path.iter().enumerate() {
        difficulty[*r] = p.difficulty_curve.eval(i as f32 / span);
    }
    // side rooms: 85% of the nearest path room (risk/reward detours)
    let (_, side_parent) = graph_bfs(&adj, &path);
    for r in 0..n {
        if !order.contains_key(&r) {
            let mut a = r;
            while !order.contains_key(&a) && side_parent[a] != usize::MAX {
                a = side_parent[a];
            }
            difficulty[r] = difficulty[a] * 0.85;
        }
    }
    let peak = path.iter().copied().max_by(|a, b| difficulty[*a].total_cmp(&difficulty[*b])).unwrap_or(goal);
    let density = p.enemy_density.unwrap_or(1.0);
    let g = &mut base.grid;
    let mut markers = vec![];
    let cells: Vec<Vec<(usize, usize)>> = base.rooms.iter().map(|r| r.cells().collect()).collect();
    let spawn = nearest_free(g, &cells[start], base.rooms[start].center()).ok_or("spawn room has no floor")?;
    place(g, &mut markers, MarkerKind::Spawn, spawn, Some(start), difficulty[start]);
    let goal_at = nearest_free(g, &cells[goal], base.rooms[goal].center()).ok_or("goal room has no floor")?;
    place(g, &mut markers, MarkerKind::Goal, goal_at, Some(goal), difficulty[goal]);
    for r in 0..n {
        let d = difficulty[r];
        let area = base.rooms[r].w * base.rooms[r].h;
        let room_cells = free_cells(g, cells[r].iter().copied());
        if r != start {
            let cap = (area / 14).clamp(1, 6) as f32;
            let enemies = (d * cap * density).round() as usize;
            scatter(g, &mut markers, rng, &room_cells, spawn, Batch { kind: MarkerKind::Enemy, n: enemies, room: Some(r), d, open_only: false });
        }
        let on_path = order.get(&r).copied();
        let before_peak = on_path.is_some_and(|i| path.get(i + 1) == Some(&peak));
        let after_peak = on_path.is_some_and(|i| order.get(&peak).is_some_and(|pk| i > *pk) && r != goal);
        let pickups = if on_path.is_none() { 1 + usize::from(area > 40) } else { usize::from(before_peak || after_peak) };
        scatter(g, &mut markers, rng, &room_cells, spawn, Batch { kind: MarkerKind::Pickup, n: pickups, room: Some(r), d, open_only: false });
        if d >= 0.6 && r != start {
            scatter(g, &mut markers, rng, &room_cells, spawn, Batch { kind: MarkerKind::Hazard, n: 1 + usize::from(d >= 0.85), room: Some(r), d, open_only: true });
        }
    }
    let rooms = base
        .rooms
        .iter()
        .enumerate()
        .map(|(i, r)| Room {
            id: i,
            x: r.x,
            y: r.y,
            w: r.w,
            h: r.h,
            role: if i == start {
                RoomRole::Start
            } else if i == goal {
                RoomRole::Goal
            } else if order.contains_key(&i) {
                RoomRole::Path
            } else {
                RoomRole::Side
            },
            order: order.get(&i).copied(),
            difficulty: (difficulty[i] * 100.0).round() / 100.0,
            level: base.room_levels.get(i).copied(),
        })
        .collect();
    Ok((rooms, markers, path))
}

fn graph_bfs(adj: &[BTreeSet<usize>], starts: &[usize]) -> (Vec<usize>, Vec<usize>) {
    let mut dist = vec![usize::MAX; adj.len()];
    let mut parent = vec![usize::MAX; adj.len()];
    let mut q = VecDeque::new();
    for &s in starts {
        dist[s] = 0;
        q.push_back(s);
    }
    while let Some(r) = q.pop_front() {
        for &s in &adj[r] {
            if dist[s] == usize::MAX {
                dist[s] = dist[r] + 1;
                parent[s] = r;
                q.push_back(s);
            }
        }
    }
    (dist, parent)
}

/// Caves/WFC: pacing zones are distance bands from the spawn along the walkable area.
fn populate_zones(base: &mut Base, p: &GenParams, rng: &mut Rng) -> Result<Populated, String> {
    let w = base.grid.w;
    let floors: Vec<(usize, usize)> = {
        let g = &base.grid;
        (0..g.h).flat_map(|y| (0..g.w).map(move |x| (x, y))).filter(|&(x, y)| g.get(x, y) == FLOOR).collect()
    };
    let probe = *rng.pick(&floors).ok_or("no floor cells")?;
    let far = |g: &Grid, from: (usize, usize)| {
        let (dist, _) = Terrain::new(g, None, &[]).bfs(from);
        floors.iter().copied().filter(|c| dist[c.1 * w + c.0] != u32::MAX).max_by_key(|c| (dist[c.1 * w + c.0], std::cmp::Reverse((c.1, c.0)))).map(|c| (c, dist))
    };
    let (spawn, _) = far(&base.grid, probe).ok_or("no reachable floor")?;
    let (goal, dist) = far(&base.grid, spawn).ok_or("no reachable floor")?;
    let d_at = |c: (usize, usize)| dist[c.1 * w + c.0];
    let maxd = d_at(goal).max(1) as usize;
    let zones = p.rooms.unwrap_or((maxd / 8).clamp(3, 8)).clamp(2, 40);
    let zone_of = |c: (usize, usize)| (d_at(c) as usize * zones / (maxd + 1)).min(zones - 1);
    let mut zone_cells: Vec<Vec<(usize, usize)>> = vec![vec![]; zones];
    for &c in &floors {
        if d_at(c) != u32::MAX {
            zone_cells[zone_of(c)].push(c);
        }
    }
    let span = (zones - 1).max(1) as f32;
    let difficulty: Vec<f32> = (0..zones).map(|z| p.difficulty_curve.eval(z as f32 / span)).collect();
    let density = p.enemy_density.unwrap_or(1.0);
    let goal_zone = zone_of(goal);
    let g = &mut base.grid;
    let mut markers = vec![];
    place(g, &mut markers, MarkerKind::Spawn, spawn, Some(0), difficulty[0]);
    place(g, &mut markers, MarkerKind::Goal, goal, Some(goal_zone), difficulty[goal_zone]);
    for z in 0..zones {
        let d = difficulty[z];
        if z > 0 {
            let cap = (zone_cells[z].len() / 35).clamp(1, 8) as f32;
            let n = (d * cap * density).round() as usize;
            scatter(g, &mut markers, rng, &zone_cells[z], spawn, Batch { kind: MarkerKind::Enemy, n, room: Some(z), d, open_only: false });
        }
        if d >= 0.6 {
            scatter(g, &mut markers, rng, &zone_cells[z], spawn, Batch { kind: MarkerKind::Hazard, n: 1 + usize::from(d >= 0.85), room: Some(z), d, open_only: true });
        }
    }
    // pickups reward exploration: the deepest dead ends first
    let mut dead_ends: Vec<(usize, usize)> = floors
        .iter()
        .copied()
        .filter(|&(x, y)| g.get(x, y) == FLOOR && grid::Dir::ALL.iter().filter(|d| g.step(x, y, **d).is_some_and(|(nx, ny)| walkable(g.get(nx, ny)))).count() == 1)
        .collect();
    dead_ends.sort_by_key(|c| (std::cmp::Reverse(d_at(*c)), c.1, c.0));
    let mut placed = 0;
    for c in dead_ends.into_iter().take(zones) {
        let z = zone_of(c);
        place(g, &mut markers, MarkerKind::Pickup, c, Some(z), difficulty[z]);
        placed += 1;
    }
    // open caves have few dead ends: fall back to the deepest free cell of the later zones
    let want = (zones / 2).max(2);
    for z in (1..zones).rev() {
        if placed >= want {
            break;
        }
        let deepest = zone_cells[z].iter().copied().filter(|&(x, y)| g.get(x, y) == FLOOR).max_by_key(|c| (d_at(*c), std::cmp::Reverse((c.1, c.0))));
        if let Some(c) = deepest {
            place(g, &mut markers, MarkerKind::Pickup, c, Some(z), difficulty[z]);
            placed += 1;
        }
    }
    let rooms = (0..zones)
        .filter(|z| !zone_cells[*z].is_empty())
        .map(|z| {
            let cs = &zone_cells[z];
            let (x0, x1) = (cs.iter().map(|c| c.0).min().unwrap_or(0), cs.iter().map(|c| c.0).max().unwrap_or(0));
            let (y0, y1) = (cs.iter().map(|c| c.1).min().unwrap_or(0), cs.iter().map(|c| c.1).max().unwrap_or(0));
            Room {
                id: z,
                x: x0,
                y: y0,
                w: x1 - x0 + 1,
                h: y1 - y0 + 1,
                role: if z == 0 {
                    RoomRole::Start
                } else if z == goal_zone {
                    RoomRole::Goal
                } else {
                    RoomRole::Path
                },
                order: Some(z),
                difficulty: (difficulty[z] * 100.0).round() / 100.0,
                level: None,
            }
        })
        .collect();
    Ok((rooms, markers, (0..zones).collect()))
}

/// Reachability check: exactly one spawn and goal, goal reachable, every enemy/pickup
/// reachable from the spawn, and the shortest path length within `[min_path, max_path]`.
/// Works on hand-edited layouts too (heights/ramps respected).
pub fn validate(layout: &Layout, min_path: usize, max_path: usize) -> Validation {
    let mut v = Validation { path_range: [min_path, max_path], ..Validation::default() };
    let grid = match layout.to_grid() {
        Ok(g) => g,
        Err(e) => {
            v.issues.push(format!("{e:#}"));
            return v;
        }
    };
    let heights = match layout.height_cells() {
        Ok(h) => h,
        Err(e) => {
            v.issues.push(format!("{e:#}"));
            return v;
        }
    };
    v.floor_cells = grid.count(walkable);
    for r in &layout.ramps {
        if r.x >= grid.w || r.y >= grid.h || grid.get(r.x, r.y) != RAMP {
            v.issues.push(format!("ramp at ({}, {}) is not on a '/' cell", r.x, r.y));
        }
    }
    let find = |k: MarkerKind| layout.markers.iter().filter(|m| m.kind == k).collect::<Vec<_>>();
    let (spawns, goals) = (find(MarkerKind::Spawn), find(MarkerKind::Goal));
    if spawns.len() != 1 || goals.len() != 1 {
        v.issues.push(format!("need exactly one spawn and one goal (found {} / {})", spawns.len(), goals.len()));
        return v;
    }
    for m in &layout.markers {
        if m.x >= grid.w || m.y >= grid.h || grid.get(m.x, m.y) != m.kind.glyph() {
            v.issues.push(format!("{:?} marker at ({}, {}) does not match the grid", m.kind, m.x, m.y));
        }
    }
    let terrain = Terrain::new(&grid, heights.as_deref(), &layout.ramps);
    let (spawn, goal) = ((spawns[0].x, spawns[0].y), (goals[0].x, goals[0].y));
    if spawn.0 >= grid.w || spawn.1 >= grid.h {
        return v;
    }
    let (dist, _) = terrain.bfs(spawn);
    let reach = |x: usize, y: usize| x < grid.w && y < grid.h && dist[grid.idx(x, y)] != u32::MAX;
    v.goal_reachable = reach(goal.0, goal.1);
    if v.goal_reachable {
        let len = dist[grid.idx(goal.0, goal.1)] as usize;
        v.path_length = Some(len);
        if len < min_path {
            v.issues.push(format!("critical path {len} steps is shorter than {min_path}"));
        }
        if len > max_path {
            v.issues.push(format!("critical path {len} steps is longer than {max_path}"));
        }
    } else {
        v.issues.push("goal is not reachable from the spawn".into());
    }
    v.unreachable = layout.markers.iter().filter(|m| matches!(m.kind, MarkerKind::Enemy | MarkerKind::Pickup) && !reach(m.x, m.y)).cloned().collect();
    if !v.unreachable.is_empty() {
        v.issues.push(format!("{} marker(s) unreachable from the spawn", v.unreachable.len()));
    }
    v.ok = v.issues.is_empty();
    v
}

#[cfg(test)]
mod tests {
    use super::*;

    fn params(kind: LevelKind, seed: u64) -> GenParams {
        GenParams::new(kind, 48, 32, seed)
    }

    /// `cargo test -p studio-core levelgen::tests::print_samples -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn print_samples() {
        for kind in LevelKind::ALL {
            let (w, h) = if kind == LevelKind::Wfc { (40, 24) } else { (56, 30) };
            let l = generate(&GenParams::new(kind, w, h, 7)).unwrap();
            println!("{}\n{}\n{}\n", l.summary(), l.ascii(), l.heights.join("\n"));
        }
    }

    #[test]
    fn every_generator_is_deterministic_and_valid() {
        for kind in LevelKind::ALL {
            let mut p = params(kind, 1234);
            if kind == LevelKind::Wfc {
                p.width = 32;
                p.height = 24;
            }
            let a = generate(&p).unwrap();
            let b = generate(&p).unwrap();
            assert_eq!(a, b, "{kind:?} must be deterministic");
            assert!(a.validation.ok, "{kind:?}: {:?}\n{}", a.validation, a.ascii());
            assert_eq!(a.grid.len(), p.height);
            assert!(a.grid.iter().all(|r| r.len() == p.width));
            assert_eq!(a.markers.iter().filter(|m| m.kind == MarkerKind::Spawn).count(), 1);
            assert!(!a.rooms.is_empty() && !a.critical_path.is_empty());
            // a different seed gives a different level
            let c = generate(&GenParams { seed: 999, ..p.clone() }).unwrap();
            assert_ne!(a.grid, c.grid, "{kind:?}");
            // JSON round-trip
            let j = serde_json::to_string(&a).unwrap();
            assert_eq!(serde_json::from_str::<Layout>(&j).unwrap(), a);
        }
    }

    #[test]
    fn graybox_recovers_after_repeated_ramp_rejections() {
        let mut p = GenParams::new(LevelKind::Graybox, 68, 40, 1_704_009_461);
        p.enemy_density = Some(1.2);
        let layout = generate(&p).unwrap();
        assert!(layout.validation.ok && layout.validation.goal_reachable);
        assert_eq!(layout.validation.path_length, Some(116));
        assert_eq!(layout.validation.attempts, 13);
        assert_eq!(layout.seed, p.seed);
        assert_eq!(layout.used_seed, derive(p.seed, 12));
        p.max_attempts = Some(12);
        assert!(generate(&p).is_err(), "an explicit attempt limit must still apply");
        p.max_attempts = Some(13);
        assert_eq!(generate(&p).unwrap(), layout);
    }

    #[test]
    fn graybox_has_levels_and_ramps() {
        let mut found = false;
        for seed in 0..8 {
            let l = generate(&GenParams { max_level: Some(2), ..params(LevelKind::Graybox, seed) }).unwrap();
            assert!(l.validation.ok, "{:?}", l.validation);
            let h = l.height_cells().unwrap().unwrap();
            assert!(h.iter().all(|v| *v <= 2));
            if !l.ramps.is_empty() {
                found = true;
                for r in &l.ramps {
                    assert_eq!(l.grid[r.y].as_bytes()[r.x], b'/');
                }
            }
        }
        assert!(found, "some seed must produce multi-level rooms with ramps");
    }

    #[test]
    fn pacing_follows_the_curve() {
        let c = DifficultyCurve::Standard;
        assert!(c.eval(0.0) < 0.25, "intro");
        assert!(c.eval(0.5) > c.eval(0.2), "rise");
        assert!((c.eval(0.85) - 0.97).abs() < 0.05, "peak");
        assert!(c.eval(1.0) < c.eval(0.85), "cooldown");
        assert_eq!(DifficultyCurve::Custom(vec![0.0, 1.0]).eval(0.25), 0.25);
        let l = generate(&params(LevelKind::Bsp, 5)).unwrap();
        let path: Vec<f32> = l.critical_path.iter().map(|r| l.rooms[*r].difficulty).collect();
        assert!(path.first().unwrap() < path.iter().copied().reduce(f32::max).as_ref().unwrap());
        let start = l.rooms.iter().find(|r| r.role == RoomRole::Start).unwrap();
        assert!(!l.markers.iter().any(|m| m.kind == MarkerKind::Enemy && m.room == Some(start.id)), "no enemies in the spawn room");
        // curves parse from names or point lists
        assert_eq!(serde_json::from_str::<DifficultyCurve>("\"linear\"").unwrap(), DifficultyCurve::Linear);
        assert_eq!(serde_json::from_str::<DifficultyCurve>("[0.2, 0.8]").unwrap(), DifficultyCurve::Custom(vec![0.2, 0.8]));
        assert!(serde_json::from_str::<DifficultyCurve>("\"spiky\"").is_err());
        let z = generate(&GenParams { enemy_density: Some(0.0), ..params(LevelKind::Cave, 2) }).unwrap();
        assert!(!z.markers.iter().any(|m| m.kind == MarkerKind::Enemy));
    }

    fn hand(grid: &[&str], markers: &[(MarkerKind, usize, usize)]) -> Layout {
        let mut l = generate(&params(LevelKind::Bsp, 1)).unwrap();
        l.grid = grid.iter().map(|s| s.to_string()).collect();
        l.width = grid[0].len();
        l.height = grid.len();
        l.heights.clear();
        l.ramps.clear();
        l.markers = markers.iter().map(|&(kind, x, y)| Marker { kind, x, y, room: None, difficulty: 0.0 }).collect();
        l
    }

    #[test]
    fn validator_reports_unreachable_and_path_bounds() {
        let ok = hand(&["#######", "#S..P.#", "#.###.#", "#....G#", "#######"], &[(MarkerKind::Spawn, 1, 1), (MarkerKind::Pickup, 4, 1), (MarkerKind::Goal, 5, 3)]);
        let v = validate(&ok, 2, 50);
        assert!(v.ok, "{v:?}");
        assert_eq!(v.path_length, Some(6));
        // walled-off pickup and goal
        let bad = hand(&["#######", "#S.#P.#", "####.##", "#...#G#", "#######"], &[(MarkerKind::Spawn, 1, 1), (MarkerKind::Pickup, 4, 1), (MarkerKind::Goal, 5, 3)]);
        let v = validate(&bad, 2, 50);
        assert!(!v.ok && !v.goal_reachable);
        assert_eq!(v.unreachable.len(), 1);
        assert!(v.issues.iter().any(|i| i.contains("not reachable")));
        // path length bound
        let v = validate(&ok, 10, 50);
        assert!(!v.ok && v.issues.iter().any(|i| i.contains("shorter")));
        // marker/grid mismatch and missing goal
        let mut m = ok.clone();
        m.markers.retain(|k| k.kind != MarkerKind::Goal);
        assert!(validate(&m, 0, 50).issues.iter().any(|i| i.contains("exactly one")));
    }

    #[test]
    fn rejects_bad_params() {
        assert!(generate(&GenParams::new(LevelKind::Bsp, 4, 40, 0)).is_err());
        assert!(generate(&GenParams::new(LevelKind::Wfc, 100, 40, 0)).is_err());
        assert!(generate(&GenParams { rooms: Some(99), ..params(LevelKind::Bsp, 0) }).is_err());
        assert_eq!("WFC".parse::<LevelKind>().unwrap(), LevelKind::Wfc);
    }
}
