//! Scene dressing assistant: "furnish this room" with props from the project (and the CC0
//! library), following a theme in `Design/dressing/<theme>.toml`.
//!
//! The planner is pure Rust and deterministic for a given seed:
//!
//! 1. A [`DressRoom`] describes the target area — its floor/ceiling heights, wall segments with
//!    inward normals, doors, host surfaces (tables, shelves), existing obstacles and a walkable
//!    grid sampled from the NavMesh (`dress_scene_probe` in the Unity bridge), or it is derived
//!    from a levelgen layout room ([`room_from_layout`]).
//! 2. Keep-clear zones are reserved first: a disc around every door and a corridor of
//!    `clearance` metres along the shortest walkable path between doors (BFS over the grid), so
//!    dressing never blocks the way through a room.
//! 3. Each prop set of the [`DressTheme`] (wall / corner / center / surface / ceiling / floor
//!    placement) gets a target count from the room's capacity × density × weight, and candidate
//!    spots are sampled for its mode. A spot is accepted when it stays inside the room, keeps
//!    `spacing` to other props on the same layer, misses obstacles and reserved cells, and the
//!    triangle / draw-call budget still has room.
//!
//! The bridge (`dress_scene`) instantiates the resulting [`DressPlan`] under `Dressing_<id>`
//! with Undo; nothing here touches Unity.

use crate::levelgen::rng::Rng;
use crate::levelgen::Layout;
use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeSet, VecDeque};
use std::path::{Path, PathBuf};

pub const DRESSING_DIR: &str = "Design/dressing";

/// Hard caps so a typo can't ask Unity for a million instances.
pub const MAX_PLACEMENTS: usize = 600;
pub const MAX_ATTEMPTS_PER_ITEM: usize = 40;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PlacementMode {
    /// Against a wall, facing into the room (cabinets, shelves, banners).
    Wall,
    /// In a corner, facing the room centre (barrels, plants, crates).
    Corner,
    /// Clusters near the middle (table + chairs, workbench, campfire).
    Center,
    /// On top of a host surface (bottles on tables, books on shelves).
    Surface,
    /// Hanging from the ceiling (lamps, chandeliers, cables).
    Ceiling,
    /// Scattered over free floor (debris, rugs, leaves, rocks).
    Floor,
}

impl PlacementMode {
    pub const ALL: [PlacementMode; 6] = [Self::Wall, Self::Corner, Self::Center, Self::Surface, Self::Ceiling, Self::Floor];

    pub fn title(self) -> &'static str {
        match self {
            Self::Wall => "Against walls",
            Self::Corner => "Corners",
            Self::Center => "Centre clusters",
            Self::Surface => "On surfaces",
            Self::Ceiling => "Hanging",
            Self::Floor => "Floor scatter",
        }
    }

    /// Floor-layer props block walking; surface and ceiling props do not.
    pub fn blocks_floor(self) -> bool {
        !matches!(self, Self::Surface | Self::Ceiling)
    }
}

/// One prop set of a theme.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct PropSet {
    pub name: String,
    /// An explicit prefab (`Assets/….prefab`). When empty, `match` keywords pick project prefabs.
    pub prefab: Option<String>,
    /// Keywords matched (case-insensitively) against prefab names, folders and asset labels.
    #[serde(rename = "match")]
    pub keywords: Vec<String>,
    /// Style-bible tags; candidates carrying any of them are preferred.
    pub tags: Vec<String>,
    pub mode: PlacementMode,
    /// Relative share of this set (0..10).
    pub weight: f32,
    /// Cap per room (0 = no cap beyond the theme's).
    pub max: u32,
    /// Minimum gap to other props on the same layer, metres.
    pub spacing: f32,
    /// Footprint radius override (metres); otherwise from the prefab's bounds (default 0.4).
    pub footprint: Option<f32>,
    /// Random yaw added to the mode's facing, ± degrees (wall/corner) or full range (floor).
    pub rotation_jitter: f32,
    /// Uniform scale range.
    pub scale: [f32; 2],
    /// Center mode: items per cluster (1 = single items).
    pub cluster: u32,
    /// Wall/corner mode: extra gap between the wall and the prop's footprint.
    pub wall_offset: f32,
    /// Ceiling mode: how far below the ceiling the pivot hangs.
    pub hang: f32,
    /// Surface mode: keywords of host surfaces (e.g. "table", "shelf"); empty = any surface.
    pub surfaces: Vec<String>,
}

impl Default for PropSet {
    fn default() -> Self {
        Self {
            name: "props".into(),
            prefab: None,
            keywords: vec![],
            tags: vec![],
            mode: PlacementMode::Floor,
            weight: 1.0,
            max: 0,
            spacing: 0.3,
            footprint: None,
            rotation_jitter: 10.0,
            scale: [0.95, 1.05],
            cluster: 1,
            wall_offset: 0.05,
            hang: 0.4,
            surfaces: vec![],
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct DressBudget {
    /// Triangles added per dressing run (0 = unlimited).
    pub max_triangles: u64,
    /// Renderers (≈ draw calls before batching) added per run (0 = unlimited).
    pub max_draw_calls: u32,
}

impl Default for DressBudget {
    fn default() -> Self {
        Self { max_triangles: 250_000, max_draw_calls: 400 }
    }
}

/// `Design/dressing/<theme>.toml`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct DressTheme {
    pub name: String,
    pub description: String,
    /// 0..1 — how full rooms get.
    pub density: f32,
    /// Width (m) kept walkable along paths between doors.
    pub clearance: f32,
    /// Radius (m) kept clear in front of every door.
    pub door_clearance: f32,
    /// Total props per room (all sets).
    pub max_per_room: u32,
    pub budget: DressBudget,
    #[serde(rename = "prop")]
    pub props: Vec<PropSet>,
}

impl Default for DressTheme {
    fn default() -> Self {
        Self {
            name: "Custom".into(),
            description: String::new(),
            density: 0.6,
            clearance: 0.9,
            door_clearance: 1.2,
            max_per_room: 60,
            budget: DressBudget::default(),
            props: vec![],
        }
    }
}

fn set(name: &str, mode: PlacementMode, keywords: &[&str], weight: f32, max: u32) -> PropSet {
    PropSet { name: name.into(), mode, keywords: keywords.iter().map(|s| s.to_string()).collect(), weight, max, ..Default::default() }
}

/// Built-in theme ids and titles.
pub const PRESETS: &[(&str, &str)] = &[("tavern", "Tavern"), ("sci-fi-lab", "Sci-fi lab"), ("forest-clearing", "Forest clearing"), ("dungeon", "Dungeon")];

pub fn preset(id: &str) -> Option<DressTheme> {
    use PlacementMode::*;
    let mut t = DressTheme::default();
    match id {
        "tavern" => {
            t.name = "Tavern".into();
            t.description = "Warm inn: tables with chairs in the middle, barrels and crates in corners, shelves and benches along the walls, mugs and candles on tables, lanterns overhead.".into();
            let mut tables = set("Tables & chairs", Center, &["table", "chair", "stool", "bench"], 3.0, 6);
            tables.cluster = 3;
            tables.spacing = 0.6;
            t.props = vec![
                tables,
                set("Wall furniture", Wall, &["shelf", "cabinet", "bench", "counter", "fireplace"], 2.0, 8),
                set("Corner clutter", Corner, &["barrel", "crate", "keg", "sack"], 2.0, 4),
                PropSet { surfaces: vec!["table".into(), "counter".into(), "shelf".into()], ..set("Tabletop", Surface, &["mug", "bottle", "candle", "plate", "tankard"], 3.0, 20) },
                set("Lanterns", Ceiling, &["lantern", "chandelier", "lamp"], 1.0, 4),
                PropSet { rotation_jitter: 180.0, ..set("Floor bits", Floor, &["rug", "straw", "bucket", "broom"], 1.0, 6) },
            ];
        }
        "sci-fi-lab" => {
            t.name = "Sci-fi lab".into();
            t.description = "Clean lab: consoles and server racks along walls, workbenches in the middle, crates in corners, monitors and tools on benches, light panels overhead, cables on the floor.".into();
            t.clearance = 1.1;
            let mut benches = set("Workbenches", Center, &["workbench", "desk", "table", "console"], 2.5, 4);
            benches.cluster = 1;
            benches.spacing = 0.9;
            t.props = vec![
                set("Wall tech", Wall, &["console", "server", "rack", "locker", "terminal", "panel"], 3.0, 10),
                benches,
                set("Corner storage", Corner, &["crate", "container", "canister", "drum"], 1.5, 4),
                PropSet { surfaces: vec!["desk".into(), "workbench".into(), "table".into()], ..set("Bench gear", Surface, &["monitor", "screen", "tool", "keyboard", "beaker", "datapad"], 3.0, 16) },
                set("Light panels", Ceiling, &["light", "lamp", "panel", "cable"], 1.0, 6),
                PropSet { rotation_jitter: 180.0, ..set("Floor clutter", Floor, &["cable", "box", "debris"], 0.8, 6) },
            ];
        }
        "forest-clearing" => {
            t.name = "Forest clearing".into();
            t.description = "Open glade: stumps and logs scattered, rocks and bushes at the edges, a campfire cluster in the middle, mushrooms and flowers on the ground.".into();
            t.density = 0.7;
            t.clearance = 1.2;
            t.max_per_room = 90;
            let mut camp = set("Camp", Center, &["campfire", "log", "tent", "stump"], 1.5, 2);
            camp.cluster = 4;
            camp.spacing = 0.8;
            t.props = vec![
                camp,
                PropSet { wall_offset: 0.4, rotation_jitter: 180.0, ..set("Edge bushes & rocks", Wall, &["bush", "rock", "boulder", "fern", "tree"], 3.0, 24) },
                PropSet { rotation_jitter: 180.0, ..set("Ground cover", Floor, &["mushroom", "flower", "grass", "leaves", "pebble", "stick"], 3.0, 40) },
                PropSet { rotation_jitter: 180.0, ..set("Stumps", Floor, &["stump", "log"], 1.0, 4) },
            ];
        }
        "dungeon" => {
            t.name = "Dungeon".into();
            t.description = "Grim cells: chains and torches on walls, rubble in corners, a table or altar in the middle, bones and debris on the floor.".into();
            t.density = 0.5;
            t.props = vec![
                set("Wall fixtures", Wall, &["torch", "chain", "shackle", "banner", "shelf"], 2.0, 8),
                set("Corner rubble", Corner, &["rubble", "barrel", "crate", "pile"], 2.0, 4),
                set("Centre piece", Center, &["altar", "table", "brazier", "cage"], 1.0, 1),
                PropSet { rotation_jitter: 180.0, ..set("Floor debris", Floor, &["bone", "skull", "debris", "rock"], 2.0, 14) },
            ];
        }
        _ => return None,
    }
    Some(t)
}

impl DressTheme {
    pub fn validate(&self) -> Result<()> {
        if self.name.trim().is_empty() {
            bail!("theme name is empty");
        }
        if !(0.0..=1.0).contains(&self.density) {
            bail!("density must be 0..1 (got {})", self.density);
        }
        if !(0.0..=5.0).contains(&self.clearance) || !(0.0..=5.0).contains(&self.door_clearance) {
            bail!("clearance and door_clearance must be 0..5 m");
        }
        if self.props.is_empty() {
            bail!("theme '{}' has no [[prop]] sets", self.name);
        }
        for p in &self.props {
            if p.prefab.is_none() && p.keywords.is_empty() {
                bail!("prop set '{}' needs a prefab or match keywords", p.name);
            }
            if let Some(pf) = &p.prefab {
                if !pf.starts_with("Assets/") || pf.contains("..") || !pf.to_ascii_lowercase().ends_with(".prefab") {
                    bail!("prop set '{}': prefab must be an Assets/….prefab path (got `{pf}`)", p.name);
                }
            }
            if !(0.0..=10.0).contains(&p.weight) {
                bail!("prop set '{}': weight must be 0..10", p.name);
            }
            if p.scale[0] <= 0.0 || p.scale[1] < p.scale[0] || p.scale[1] > 20.0 {
                bail!("prop set '{}': scale must be [min, max] with 0 < min ≤ max ≤ 20", p.name);
            }
            if p.spacing < 0.0 || p.spacing > 20.0 || p.footprint.is_some_and(|f| !(0.01..=20.0).contains(&f)) {
                bail!("prop set '{}': spacing/footprint out of range", p.name);
            }
            if p.cluster == 0 || p.cluster > 12 {
                bail!("prop set '{}': cluster must be 1..12", p.name);
            }
        }
        Ok(())
    }

    pub fn stem(&self) -> String {
        let s: String = self.name.to_ascii_lowercase().chars().map(|c| if c.is_ascii_alphanumeric() { c } else { '-' }).collect();
        let s = s.trim_matches('-').to_string();
        if s.is_empty() {
            "theme".into()
        } else {
            s
        }
    }

    pub fn path(&self) -> String {
        format!("{DRESSING_DIR}/{}.toml", self.stem())
    }

    pub fn to_toml(&self) -> Result<String> {
        Ok(toml::to_string_pretty(self)?)
    }

    pub fn from_toml(s: &str) -> Result<Self> {
        let t: Self = toml::from_str(s).context("dressing theme TOML")?;
        t.validate()?;
        Ok(t)
    }

    pub fn load(path: &Path) -> Result<Self> {
        Self::from_toml(&std::fs::read_to_string(path).with_context(|| format!("reading {}", path.display()))?)
    }
}

/// Saved themes in the project (`Design/dressing/*.toml`), sorted by name.
pub fn list_themes(root: &Path) -> Vec<(String, PathBuf)> {
    let mut v: Vec<(String, PathBuf)> = std::fs::read_dir(root.join(DRESSING_DIR))
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|e| e == "toml"))
        .map(|p| (p.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default(), p))
        .collect();
    v.sort();
    v
}

/// A preset id, a saved theme stem, or a path under `Design/dressing/`.
pub fn find_theme(root: &Path, name: &str) -> Result<DressTheme> {
    let key = name.trim().to_ascii_lowercase().replace(' ', "-");
    for (stem, path) in list_themes(root) {
        if stem == key {
            return DressTheme::load(&path);
        }
    }
    if let Some(p) = preset(&key) {
        return Ok(p);
    }
    bail!("unknown dressing theme `{name}` (built-in: {}; saved: {})", PRESETS.iter().map(|p| p.0).collect::<Vec<_>>().join(", "), {
        let saved: Vec<String> = list_themes(root).into_iter().map(|(s, _)| s).collect();
        if saved.is_empty() {
            "none".to_string()
        } else {
            saved.join(", ")
        }
    })
}

// ------------------------------------------------------------------------ room geometry

/// A wall segment on the XZ plane with the unit normal pointing into the room.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Wall {
    pub a: [f32; 2],
    pub b: [f32; 2],
    pub normal: [f32; 2],
}

impl Wall {
    pub fn length(&self) -> f32 {
        ((self.b[0] - self.a[0]).powi(2) + (self.b[1] - self.a[1]).powi(2)).sqrt()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Door {
    pub center: [f32; 2],
    #[serde(default = "door_width")]
    pub width: f32,
}

fn door_width() -> f32 {
    1.2
}

/// A host surface (table top, shelf board) props can stand on.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Surface {
    pub name: String,
    /// Centre of the top face (world).
    pub center: [f32; 3],
    /// Width (local X) and depth (local Z) of the top face.
    pub size: [f32; 2],
    #[serde(default)]
    pub yaw: f32,
}

/// An existing object's footprint on the floor (x, z, radius).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Obstacle {
    pub x: f32,
    pub z: f32,
    pub radius: f32,
}

/// Walkable cells (NavMesh samples) over the room: row-major, `'1'` walkable.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WalkGrid {
    pub origin: [f32; 2],
    pub cell: f32,
    pub cols: usize,
    pub rows: usize,
    pub cells: String,
}

impl WalkGrid {
    pub fn walkable(&self, c: usize, r: usize) -> bool {
        c < self.cols && r < self.rows && self.cells.as_bytes().get(r * self.cols + c) == Some(&b'1')
    }

    /// Cell containing a world XZ point.
    pub fn cell_of(&self, x: f32, z: f32) -> Option<(usize, usize)> {
        let c = ((x - self.origin[0]) / self.cell).floor();
        let r = ((z - self.origin[1]) / self.cell).floor();
        (c >= 0.0 && r >= 0.0 && (c as usize) < self.cols && (r as usize) < self.rows).then_some((c as usize, r as usize))
    }

    pub fn center_of(&self, c: usize, r: usize) -> [f32; 2] {
        [self.origin[0] + (c as f32 + 0.5) * self.cell, self.origin[1] + (r as f32 + 0.5) * self.cell]
    }

    pub fn validate(&self) -> Result<()> {
        if self.cell <= 0.0 || self.cols == 0 || self.rows == 0 || self.cols * self.rows > 250_000 {
            bail!("walk grid must have cell > 0 and 1..250000 cells");
        }
        if self.cells.len() != self.cols * self.rows {
            bail!("walk grid has {} cells, expected {}×{}", self.cells.len(), self.cols, self.rows);
        }
        Ok(())
    }
}

/// The area to dress (one room). World units are metres, Y up.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DressRoom {
    pub id: String,
    /// World AABB on XZ: [minX, minZ] .. [maxX, maxZ].
    pub min: [f32; 2],
    pub max: [f32; 2],
    pub floor_y: f32,
    #[serde(default)]
    pub ceiling_y: Option<f32>,
    #[serde(default)]
    pub walls: Vec<Wall>,
    #[serde(default)]
    pub doors: Vec<Door>,
    #[serde(default)]
    pub surfaces: Vec<Surface>,
    #[serde(default)]
    pub obstacles: Vec<Obstacle>,
    #[serde(default)]
    pub walkable: Option<WalkGrid>,
}

impl DressRoom {
    /// A rectangular room with four walls (no doors) — the default when nothing was probed.
    pub fn rect(id: &str, min: [f32; 2], max: [f32; 2], floor_y: f32, ceiling: Option<f32>) -> Self {
        let walls = vec![
            Wall { a: [min[0], min[1]], b: [max[0], min[1]], normal: [0.0, 1.0] },
            Wall { a: [max[0], min[1]], b: [max[0], max[1]], normal: [-1.0, 0.0] },
            Wall { a: [max[0], max[1]], b: [min[0], max[1]], normal: [0.0, -1.0] },
            Wall { a: [min[0], max[1]], b: [min[0], min[1]], normal: [1.0, 0.0] },
        ];
        Self { id: id.into(), min, max, floor_y, ceiling_y: ceiling.map(|h| floor_y + h), walls, doors: vec![], surfaces: vec![], obstacles: vec![], walkable: None }
    }

    pub fn area(&self) -> f32 {
        ((self.max[0] - self.min[0]) * (self.max[1] - self.min[1])).max(0.0)
    }

    pub fn center(&self) -> [f32; 2] {
        [(self.min[0] + self.max[0]) / 2.0, (self.min[1] + self.max[1]) / 2.0]
    }

    pub fn validate(&self) -> Result<()> {
        if !(self.max[0] > self.min[0] && self.max[1] > self.min[1]) {
            bail!("room '{}' has an empty footprint", self.id);
        }
        if self.area() > 40_000.0 {
            bail!("room '{}' is larger than 200×200 m — dress smaller areas", self.id);
        }
        if let Some(c) = self.ceiling_y {
            if c <= self.floor_y {
                bail!("room '{}': ceiling is below the floor", self.id);
            }
        }
        if let Some(g) = &self.walkable {
            g.validate()?;
        }
        Ok(())
    }

    /// Corners: shared endpoints of two walls that are not collinear (point, bisector into the room).
    pub fn corners(&self) -> Vec<([f32; 2], [f32; 2])> {
        let mut out = vec![];
        for (i, w) in self.walls.iter().enumerate() {
            for v in self.walls.iter().skip(i + 1) {
                for (p, q) in [(w.a, v.a), (w.a, v.b), (w.b, v.a), (w.b, v.b)] {
                    if dist(p, q) < 0.05 {
                        let dot = w.normal[0] * v.normal[0] + w.normal[1] * v.normal[1];
                        if dot.abs() < 0.95 {
                            let bx = w.normal[0] + v.normal[0];
                            let bz = w.normal[1] + v.normal[1];
                            let len = (bx * bx + bz * bz).sqrt().max(1e-6);
                            out.push((p, [bx / len, bz / len]));
                        }
                    }
                }
            }
        }
        out
    }
}

/// Derive a room from a levelgen layout (`Design/levels/…`, blockout cell size in metres).
pub fn room_from_layout(layout: &Layout, room_id: usize, cell_size: f32, wall_height: f32) -> Result<DressRoom> {
    let r = layout.rooms.iter().find(|r| r.id == room_id).with_context(|| format!("layout has no room {room_id}"))?;
    let cs = cell_size.max(0.1);
    // The blockout builder centres the grid rows on +Z downwards: row y → z = (rows-1-y) * cell.
    // Use the same mapping so dressing lines up with level_build output.
    let rows = layout.height as f32;
    let x0 = r.x as f32 * cs;
    let x1 = (r.x + r.w) as f32 * cs;
    let z1 = (rows - r.y as f32) * cs;
    let z0 = (rows - (r.y + r.h) as f32) * cs;
    let mut room = DressRoom::rect(&format!("room-{room_id}"), [x0, z0], [x1, z1], 0.0, Some(wall_height));
    // doors: perimeter cells whose outside neighbour is walkable (corridor) or a door glyph
    let glyph = |x: i64, y: i64| -> char {
        if x < 0 || y < 0 {
            return ' ';
        }
        layout.grid.get(y as usize).and_then(|row| row.chars().nth(x as usize)).unwrap_or(' ')
    };
    let open = |c: char| c != '#' && c != ' ';
    let (rx, ry, rw, rh) = (r.x as i64, r.y as i64, r.w as i64, r.h as i64);
    let mut doors = vec![];
    for x in rx..rx + rw {
        for (y_out, z) in [(ry - 1, z1), (ry + rh, z0)] {
            if open(glyph(x, y_out)) {
                doors.push(Door { center: [(x as f32 + 0.5) * cs, z], width: cs });
            }
        }
    }
    for y in ry..ry + rh {
        let z = (rows - y as f32 - 0.5) * cs;
        for (x_out, x) in [(rx - 1, x0), (rx + rw, x1)] {
            if open(glyph(x_out, y)) {
                doors.push(Door { center: [x, z], width: cs });
            }
        }
    }
    room.doors = doors;
    // walkable: the room's open cells, subdivided so clearance works at prop scale
    let sub = (cs / 0.5).round().max(1.0) as usize;
    let cell = cs / sub as f32;
    let cols = r.w * sub;
    let rows_n = r.h * sub;
    let mut cells = String::with_capacity(cols * rows_n);
    for rr in 0..rows_n {
        for cc in 0..cols {
            // grid row index for this sub-cell (z grows upwards, layout rows grow downwards)
            let gy = ry + rh - 1 - (rr / sub) as i64;
            let gx = rx + (cc / sub) as i64;
            cells.push(if open(glyph(gx, gy)) { '1' } else { '0' });
        }
    }
    room.walkable = Some(WalkGrid { origin: [x0, z0], cell, cols, rows: rows_n, cells });
    Ok(room)
}

// ------------------------------------------------------------------------ candidates

/// A prefab the planner may place (from the bridge probe or a project scan).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PropCandidate {
    pub path: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub labels: Vec<String>,
    /// Bounds size (x, y, z) in metres.
    #[serde(default)]
    pub size: Option<[f32; 3]>,
    #[serde(default)]
    pub triangles: u64,
    /// Renderer count (≈ draw calls before batching).
    #[serde(default = "one")]
    pub renderers: u32,
}

fn one() -> u32 {
    1
}

impl PropCandidate {
    pub fn radius(&self) -> f32 {
        self.size.map(|s| (s[0].max(s[2]) / 2.0).max(0.05)).unwrap_or(0.4)
    }

    fn haystack(&self) -> String {
        let name = if self.name.is_empty() { self.path.rsplit('/').next().unwrap_or("").trim_end_matches(".prefab").to_string() } else { self.name.clone() };
        format!("{} {} {}", name, self.path, self.labels.join(" ")).to_ascii_lowercase()
    }
}

/// Candidates for one prop set, best first (deterministic): explicit prefab, else keyword
/// matches ranked by how many keywords hit and whether a style tag matches.
pub fn candidates_for<'a>(set: &PropSet, catalog: &'a [PropCandidate]) -> Vec<&'a PropCandidate> {
    if let Some(p) = &set.prefab {
        return catalog.iter().filter(|c| &c.path == p).collect();
    }
    let kws: Vec<String> = set.keywords.iter().map(|k| k.to_ascii_lowercase()).filter(|k| !k.is_empty()).collect();
    let tags: Vec<String> = set.tags.iter().map(|k| k.to_ascii_lowercase()).collect();
    let mut scored: Vec<(i32, &PropCandidate)> = catalog
        .iter()
        .filter_map(|c| {
            let h = c.haystack();
            let hits = kws.iter().filter(|k| h.contains(k.as_str())).count() as i32;
            if hits == 0 {
                return None;
            }
            let tag = tags.iter().any(|t| c.labels.iter().any(|l| l.eq_ignore_ascii_case(t)) || h.contains(t.as_str()));
            Some((hits * 10 + if tag { 5 } else { 0 }, c))
        })
        .collect();
    scored.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.path.cmp(&b.1.path)));
    scored.into_iter().map(|(_, c)| c).collect()
}

// ------------------------------------------------------------------------ plan

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Placement {
    pub set: String,
    pub prefab: String,
    pub mode: PlacementMode,
    /// World position of the prefab pivot.
    pub position: [f32; 3],
    /// Degrees around +Y; 0 faces +Z.
    pub yaw: f32,
    pub scale: f32,
    pub radius: f32,
    pub room: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub host: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BudgetUse {
    pub triangles: u64,
    pub draw_calls: u32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SetReport {
    pub set: String,
    pub mode: PlacementMode,
    pub wanted: u32,
    pub placed: u32,
    pub candidates: usize,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DressPlan {
    pub id: String,
    pub theme: String,
    pub seed: u64,
    pub placements: Vec<Placement>,
    pub sets: Vec<SetReport>,
    pub budget: BudgetUse,
    /// Reserved (keep-clear) walk-grid cells per room — for previews and tests.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub reserved: Vec<(String, Vec<(usize, usize)>)>,
    pub notes: Vec<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct PlanOptions {
    pub seed: u64,
    /// Overrides the theme's density.
    pub density: Option<f32>,
    /// Plan id (`Dressing_<id>` in Unity); default from the theme + seed.
    pub id: Option<String>,
}

impl Default for PlanOptions {
    fn default() -> Self {
        Self { seed: 1, density: None, id: None }
    }
}

fn dist(a: [f32; 2], b: [f32; 2]) -> f32 {
    ((a[0] - b[0]).powi(2) + (a[1] - b[1]).powi(2)).sqrt()
}

/// Yaw (degrees) that turns +Z towards the direction `d` on the XZ plane.
pub fn yaw_towards(d: [f32; 2]) -> f32 {
    let y = d[0].atan2(d[1]).to_degrees();
    if y.abs() < 1e-4 {
        0.0
    } else {
        y
    }
}

/// Spot against a wall: `t` (0..1) along it, pushed into the room by `offset + radius`,
/// facing along the wall's inward normal.
pub fn wall_spot(w: &Wall, t: f32, radius: f32, offset: f32) -> ([f32; 2], f32) {
    let p = [w.a[0] + (w.b[0] - w.a[0]) * t, w.a[1] + (w.b[1] - w.a[1]) * t];
    let d = offset + radius;
    ([p[0] + w.normal[0] * d, p[1] + w.normal[1] * d], yaw_towards(w.normal))
}

/// Spot in a corner: along the bisector so the footprint touches both walls (+ offset),
/// facing out of the corner.
pub fn corner_spot(corner: [f32; 2], bisector: [f32; 2], radius: f32, offset: f32) -> ([f32; 2], f32) {
    // a disc touching two perpendicular walls has its centre at r·√2 along the bisector
    let d = (radius + offset) * std::f32::consts::SQRT_2;
    ([corner[0] + bisector[0] * d, corner[1] + bisector[1] * d], yaw_towards(bisector))
}

/// Walk-grid cells kept clear: discs around doors and a corridor along BFS paths between
/// doors (or from the only door to the room centre).
pub fn reserved_cells(room: &DressRoom, clearance: f32, door_clearance: f32) -> BTreeSet<(usize, usize)> {
    let mut out = BTreeSet::new();
    let Some(g) = &room.walkable else { return out };
    let mark_disc = |cx: f32, cz: f32, r: f32, out: &mut BTreeSet<(usize, usize)>| {
        let span = (r / g.cell).ceil() as i64 + 1;
        if let Some((c0, r0)) = g.cell_of(cx.clamp(room.min[0], room.max[0] - 1e-3), cz.clamp(room.min[1], room.max[1] - 1e-3)) {
            for dr in -span..=span {
                for dc in -span..=span {
                    let (c, rr) = (c0 as i64 + dc, r0 as i64 + dr);
                    if c < 0 || rr < 0 || c as usize >= g.cols || rr as usize >= g.rows {
                        continue;
                    }
                    let ctr = g.center_of(c as usize, rr as usize);
                    if dist(ctr, [cx, cz]) <= r + g.cell * 0.5 {
                        out.insert((c as usize, rr as usize));
                    }
                }
            }
        }
    };
    for d in &room.doors {
        mark_disc(d.center[0], d.center[1], door_clearance.max(d.width / 2.0), &mut out);
    }
    // corridors
    let door_cells: Vec<(usize, usize)> = room.doors.iter().filter_map(|d| nearest_walkable(g, room, d.center)).collect();
    let mut pairs = vec![];
    if door_cells.len() >= 2 {
        for i in 0..door_cells.len() {
            for j in i + 1..door_cells.len() {
                pairs.push((door_cells[i], door_cells[j]));
            }
        }
    } else if let (Some(d), Some(c)) = (door_cells.first(), nearest_walkable(g, room, room.center())) {
        pairs.push((*d, c));
    }
    let half = clearance / 2.0;
    for (a, b) in pairs {
        if let Some(path) = bfs(g, a, b) {
            for (c, r) in path {
                let p = g.center_of(c, r);
                mark_disc(p[0], p[1], half, &mut out);
            }
        }
    }
    out
}

fn nearest_walkable(g: &WalkGrid, room: &DressRoom, p: [f32; 2]) -> Option<(usize, usize)> {
    let p = [p[0].clamp(room.min[0], room.max[0] - 1e-3), p[1].clamp(room.min[1], room.max[1] - 1e-3)];
    let (c0, r0) = g.cell_of(p[0], p[1])?;
    let mut best: Option<((usize, usize), f32)> = None;
    let span = 4i64;
    for dr in -span..=span {
        for dc in -span..=span {
            let (c, r) = (c0 as i64 + dc, r0 as i64 + dr);
            if c < 0 || r < 0 || !g.walkable(c as usize, r as usize) {
                continue;
            }
            let d = dist(g.center_of(c as usize, r as usize), p);
            if best.is_none_or(|b| d < b.1) {
                best = Some(((c as usize, r as usize), d));
            }
        }
    }
    best.map(|b| b.0)
}

/// 4-connected shortest path over walkable cells (deterministic neighbour order).
pub fn bfs(g: &WalkGrid, from: (usize, usize), to: (usize, usize)) -> Option<Vec<(usize, usize)>> {
    if !g.walkable(from.0, from.1) || !g.walkable(to.0, to.1) {
        return None;
    }
    let n = g.cols * g.rows;
    let mut prev = vec![usize::MAX; n];
    let idx = |c: usize, r: usize| r * g.cols + c;
    let mut q = VecDeque::new();
    q.push_back(from);
    prev[idx(from.0, from.1)] = idx(from.0, from.1);
    while let Some((c, r)) = q.pop_front() {
        if (c, r) == to {
            let mut path = vec![to];
            let mut cur = idx(c, r);
            while cur != idx(from.0, from.1) {
                cur = prev[cur];
                path.push((cur % g.cols, cur / g.cols));
            }
            path.reverse();
            return Some(path);
        }
        let ns = [(c as i64 + 1, r as i64), (c as i64 - 1, r as i64), (c as i64, r as i64 + 1), (c as i64, r as i64 - 1)];
        for (nc, nr) in ns {
            if nc < 0 || nr < 0 || !g.walkable(nc as usize, nr as usize) {
                continue;
            }
            let i = idx(nc as usize, nr as usize);
            if prev[i] == usize::MAX {
                prev[i] = idx(c, r);
                q.push_back((nc as usize, nr as usize));
            }
        }
    }
    None
}

/// True when a footprint disc touches a reserved or non-walkable cell.
fn blocks(room: &DressRoom, reserved: &BTreeSet<(usize, usize)>, p: [f32; 2], radius: f32) -> bool {
    let Some(g) = &room.walkable else { return false };
    let span = (radius / g.cell).ceil() as i64 + 1;
    let Some((c0, r0)) = g.cell_of(p[0], p[1]) else { return true };
    for dr in -span..=span {
        for dc in -span..=span {
            let (c, r) = (c0 as i64 + dc, r0 as i64 + dr);
            if c < 0 || r < 0 || c as usize >= g.cols || r as usize >= g.rows {
                continue;
            }
            let (c, r) = (c as usize, r as usize);
            let ctr = g.center_of(c, r);
            // the disc overlaps the cell when the centre is within radius + half a cell
            if dist(ctr, p) <= radius + g.cell * 0.5 && (reserved.contains(&(c, r))) {
                return true;
            }
        }
    }
    false
}

fn floor_walkable(room: &DressRoom, p: [f32; 2]) -> bool {
    match &room.walkable {
        Some(g) => g.cell_of(p[0], p[1]).is_some_and(|(c, r)| g.walkable(c, r)),
        None => true,
    }
}

fn inside(room: &DressRoom, p: [f32; 2], inset: f32) -> bool {
    p[0] >= room.min[0] + inset - 1e-4 && p[0] <= room.max[0] - inset + 1e-4 && p[1] >= room.min[1] + inset - 1e-4 && p[1] <= room.max[1] - inset + 1e-4
}

/// How many items of a set a room can hold at density 1.
fn capacity(room: &DressRoom, set: &PropSet, radius: f32) -> f32 {
    let step = 2.0 * radius + set.spacing;
    match set.mode {
        PlacementMode::Wall => room.walls.iter().map(|w| w.length()).sum::<f32>() / step.max(0.1) * 0.6,
        PlacementMode::Corner => room.corners().len() as f32,
        PlacementMode::Center => (room.area() / 30.0).clamp(1.0, 8.0) * set.cluster as f32,
        PlacementMode::Surface => room.surfaces.iter().filter(|s| host_matches(set, s)).map(|s| (s.size[0] * s.size[1] / (step * step).max(0.01)).clamp(1.0, 6.0)).sum(),
        PlacementMode::Ceiling => {
            if room.ceiling_y.is_some() {
                (room.area() / 12.0).clamp(1.0, 12.0)
            } else {
                0.0
            }
        }
        PlacementMode::Floor => room.area() / (step * step).max(0.01) * 0.08,
    }
}

fn host_matches(set: &PropSet, s: &Surface) -> bool {
    set.surfaces.is_empty() || set.surfaces.iter().any(|k| s.name.to_ascii_lowercase().contains(&k.to_ascii_lowercase()))
}

struct Placed {
    p: [f32; 2],
    r: f32,
    floor: bool,
}

/// Plan the dressing of `rooms` with `theme`, choosing prefabs from `catalog`.
pub fn plan(theme: &DressTheme, rooms: &[DressRoom], catalog: &[PropCandidate], opts: &PlanOptions) -> Result<DressPlan> {
    theme.validate()?;
    if rooms.is_empty() {
        bail!("nothing to dress: no rooms");
    }
    for r in rooms {
        r.validate()?;
    }
    let density = opts.density.unwrap_or(theme.density).clamp(0.0, 1.0);
    let mut rng = Rng::new(opts.seed);
    let mut placements = vec![];
    let mut reports: Vec<SetReport> = vec![];
    let mut notes = vec![];
    let mut used = BudgetUse::default();
    let mut budget_hit = false;
    let mut reserved_out = vec![];
    let total_weight: f32 = theme.props.iter().map(|p| p.weight).sum::<f32>().max(1e-3);

    for room in rooms {
        let reserved = reserved_cells(room, theme.clearance, theme.door_clearance);
        reserved_out.push((room.id.clone(), reserved.iter().copied().collect()));
        let mut placed: Vec<Placed> = room.obstacles.iter().map(|o| Placed { p: [o.x, o.z], r: o.radius, floor: true }).collect();
        let mut room_count = 0u32;
        // Deterministic order: by mode (big furniture first), then theme order.
        let mut order: Vec<usize> = (0..theme.props.len()).collect();
        order.sort_by_key(|&i| (theme.props[i].mode, i));
        for i in order {
            let set = &theme.props[i];
            let cands = candidates_for(set, catalog);
            let mut report = SetReport { set: set.name.clone(), mode: set.mode, wanted: 0, placed: 0, candidates: cands.len() };
            if cands.is_empty() {
                notes.push(format!(
                    "'{}' has no matching prefabs ({}) — add prefabs with those names/labels, set prefab = \"Assets/….prefab\", or fetch CC0 props (asset_library_search)",
                    set.name,
                    if set.keywords.is_empty() { set.prefab.clone().unwrap_or_default() } else { set.keywords.join(", ") }
                ));
                reports.push(report);
                continue;
            }
            let base_radius = set.footprint.unwrap_or_else(|| cands[0].radius());
            let share = set.weight / total_weight * theme.props.len() as f32;
            let mut wanted = (capacity(room, set, base_radius) * density * share.clamp(0.2, 3.0)).round() as u32;
            if set.max > 0 {
                wanted = wanted.min(set.max);
            }
            if density > 0.0 && wanted == 0 && set.weight > 0.0 && capacity(room, set, base_radius) >= 1.0 {
                wanted = 1;
            }
            report.wanted = wanted;
            let corners = room.corners();
            let hosts: Vec<&Surface> = room.surfaces.iter().filter(|s| host_matches(set, s)).collect();
            let mut cluster_center: Option<[f32; 2]> = None;
            let mut in_cluster = 0u32;
            let mut cluster_fails = 0u32;
            let mut corner_order: Vec<usize> = (0..corners.len()).collect();
            rng.shuffle(&mut corner_order);
            let mut corner_ix = 0usize;
            let mut made = 0u32;
            let mut attempts = 0usize;
            while made < wanted && attempts < MAX_ATTEMPTS_PER_ITEM * wanted.max(1) as usize {
                attempts += 1;
                if room_count >= theme.max_per_room || placements.len() >= MAX_PLACEMENTS {
                    break;
                }
                let cand = cands[rng.range(0, cands.len().min(4))];
                let scale = (set.scale[0] + (set.scale[1] - set.scale[0]) * rng.f32()).max(0.01);
                let radius = set.footprint.unwrap_or_else(|| cand.radius()) * scale;
                let jitter = (rng.f32() * 2.0 - 1.0) * set.rotation_jitter;
                let (xz, mut yaw, y, host) = match set.mode {
                    PlacementMode::Wall => {
                        if room.walls.is_empty() {
                            break;
                        }
                        let w = &room.walls[rng.range(0, room.walls.len())];
                        if w.length() < 2.0 * radius {
                            continue;
                        }
                        let margin = (radius / w.length()).min(0.5);
                        let t = margin + (1.0 - 2.0 * margin) * rng.f32();
                        let (p, yaw) = wall_spot(w, t, radius, set.wall_offset);
                        (p, yaw, room.floor_y, None)
                    }
                    PlacementMode::Corner => {
                        if corner_ix >= corner_order.len() {
                            break;
                        }
                        let (c, bis) = corners[corner_order[corner_ix]];
                        corner_ix += 1;
                        let (p, yaw) = corner_spot(c, bis, radius, set.wall_offset);
                        (p, yaw, room.floor_y, None)
                    }
                    PlacementMode::Center => {
                        if cluster_center.is_none() || in_cluster >= set.cluster {
                            let c = room.center();
                            let hw = (room.max[0] - room.min[0]) * 0.3;
                            let hd = (room.max[1] - room.min[1]) * 0.3;
                            cluster_center = Some([c[0] + (rng.f32() * 2.0 - 1.0) * hw, c[1] + (rng.f32() * 2.0 - 1.0) * hd]);
                            in_cluster = 0;
                        }
                        let cc = cluster_center.unwrap_or(room.center());
                        let p = if in_cluster == 0 {
                            cc
                        } else {
                            let a = std::f32::consts::TAU * (in_cluster as f32 / set.cluster.max(2) as f32) + rng.f32() * 0.4;
                            let d = radius * 2.0 + set.spacing;
                            [cc[0] + a.sin() * d, cc[1] + a.cos() * d]
                        };
                        let face = [cc[0] - p[0], cc[1] - p[1]];
                        let yaw = if in_cluster == 0 { rng.f32() * 360.0 - 180.0 } else { yaw_towards(face) };
                        (p, yaw, room.floor_y, None)
                    }
                    PlacementMode::Surface => {
                        if hosts.is_empty() {
                            break;
                        }
                        let h = hosts[rng.range(0, hosts.len())];
                        let hw = (h.size[0] / 2.0 - radius).max(0.0);
                        let hd = (h.size[1] / 2.0 - radius).max(0.0);
                        let (lx, lz) = ((rng.f32() * 2.0 - 1.0) * hw, (rng.f32() * 2.0 - 1.0) * hd);
                        let (s, c) = h.yaw.to_radians().sin_cos();
                        let p = [h.center[0] + lx * c + lz * s, h.center[2] - lx * s + lz * c];
                        (p, rng.f32() * 360.0 - 180.0, h.center[1], Some(h.name.clone()))
                    }
                    PlacementMode::Ceiling => {
                        let Some(ceil) = room.ceiling_y else { break };
                        let p = [
                            room.min[0] + radius + (room.max[0] - room.min[0] - 2.0 * radius).max(0.0) * rng.f32(),
                            room.min[1] + radius + (room.max[1] - room.min[1] - 2.0 * radius).max(0.0) * rng.f32(),
                        ];
                        (p, rng.f32() * 360.0 - 180.0, ceil - set.hang, None)
                    }
                    PlacementMode::Floor => {
                        let p = [
                            room.min[0] + radius + (room.max[0] - room.min[0] - 2.0 * radius).max(0.0) * rng.f32(),
                            room.min[1] + radius + (room.max[1] - room.min[1] - 2.0 * radius).max(0.0) * rng.f32(),
                        ];
                        (p, 0.0, room.floor_y, None)
                    }
                };
                yaw += jitter;
                let floor = set.mode.blocks_floor();
                let fits = inside(room, xz, if floor { radius } else { 0.0 }) // floor props fully inside; surface/ceiling: the pivot
                    && !(floor && (!floor_walkable(room, xz) || blocks(room, &reserved, xz, radius)))
                    && !placed.iter().any(|o| o.floor == floor && dist(o.p, xz) < o.r + radius + set.spacing);
                if !fits {
                    // a centre cluster whose anchor spot is blocked (or that keeps failing) moves
                    if set.mode == PlacementMode::Center {
                        cluster_fails += 1;
                        if in_cluster == 0 || cluster_fails > 8 {
                            cluster_center = None;
                            in_cluster = 0;
                            cluster_fails = 0;
                        }
                    }
                    continue;
                }
                // budget
                let tris = cand.triangles;
                let dcs = cand.renderers.max(1);
                if (theme.budget.max_triangles > 0 && used.triangles + tris > theme.budget.max_triangles) || (theme.budget.max_draw_calls > 0 && used.draw_calls + dcs > theme.budget.max_draw_calls) {
                    budget_hit = true;
                    break;
                }
                used.triangles += tris;
                used.draw_calls += dcs;
                placed.push(Placed { p: xz, r: radius, floor });
                placements.push(Placement {
                    set: set.name.clone(),
                    prefab: cand.path.clone(),
                    mode: set.mode,
                    position: [round3(xz[0]), round3(y), round3(xz[1])],
                    yaw: round3(normalize_yaw(yaw)),
                    scale: round3(scale),
                    radius: round3(radius),
                    room: room.id.clone(),
                    host,
                });
                made += 1;
                room_count += 1;
                if set.mode == PlacementMode::Center {
                    in_cluster += 1;
                    cluster_fails = 0;
                }
            }
            report.placed = made;
            if made < wanted && !budget_hit {
                notes.push(format!("'{}' in {}: placed {made} of {wanted} (no more free spots — lower spacing/clearance or dress a bigger area)", set.name, room.id));
            }
            reports.push(report);
            if budget_hit {
                break;
            }
        }
        if budget_hit {
            break;
        }
    }
    if budget_hit {
        notes.push(format!(
            "stopped at the budget: {} triangles / {} draw calls (theme budget {} / {}) — raise [budget] or use lighter props",
            used.triangles, used.draw_calls, theme.budget.max_triangles, theme.budget.max_draw_calls
        ));
    }
    let id = opts.id.clone().unwrap_or_else(|| format!("{}-{}", theme.stem(), opts.seed));
    Ok(DressPlan { id: sanitize_id(&id), theme: theme.name.clone(), seed: opts.seed, placements, sets: reports, budget: used, reserved: reserved_out, notes })
}

fn round3(v: f32) -> f32 {
    (v * 1000.0).round() / 1000.0
}

fn normalize_yaw(y: f32) -> f32 {
    let mut y = y % 360.0;
    if y > 180.0 {
        y -= 360.0;
    }
    if y <= -180.0 {
        y += 360.0;
    }
    y
}

/// `Dressing_<id>` must be a safe single object name.
pub fn sanitize_id(id: &str) -> String {
    let s: String = id.chars().filter(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_').take(48).collect();
    if s.is_empty() {
        "dressing".into()
    } else {
        s
    }
}

/// Bridge arguments for `dress_scene` (instantiate under `Dressing_<id>`).
pub fn apply_args(plan: &DressPlan, scene: Option<&str>) -> serde_json::Value {
    let items: Vec<serde_json::Value> = plan
        .placements
        .iter()
        .map(|p| serde_json::json!({"prefab": p.prefab, "position": p.position, "yaw": p.yaw, "scale": p.scale, "set": p.set, "mode": p.mode}))
        .collect();
    let mut v = serde_json::json!({"action": "apply", "id": plan.id, "items": items});
    if let Some(s) = scene {
        v["scenePath"] = serde_json::json!(s);
    }
    v
}

#[cfg(test)]
mod tests {
    use super::*;

    fn catalog() -> Vec<PropCandidate> {
        let c = |path: &str, size: f32, tris: u64| PropCandidate { path: path.into(), name: String::new(), labels: vec![], size: Some([size, size, size]), triangles: tris, renderers: 1 };
        vec![
            c("Assets/Props/Table_Wood.prefab", 1.2, 800),
            c("Assets/Props/Chair.prefab", 0.5, 400),
            c("Assets/Props/Shelf.prefab", 1.0, 600),
            c("Assets/Props/Barrel.prefab", 0.6, 500),
            c("Assets/Props/Crate.prefab", 0.6, 120),
            c("Assets/Props/Mug.prefab", 0.1, 60),
            c("Assets/Props/Lantern.prefab", 0.3, 200),
            c("Assets/Props/Rug.prefab", 1.0, 20),
            c("Assets/Props/Bucket.prefab", 0.4, 90),
        ]
    }

    fn tavern_room() -> DressRoom {
        let mut r = DressRoom::rect("hall", [0.0, 0.0], [10.0, 8.0], 0.0, Some(3.0));
        r.doors = vec![Door { center: [0.0, 4.0], width: 1.2 }, Door { center: [10.0, 4.0], width: 1.2 }];
        r.surfaces = vec![Surface { name: "Bar_Counter".into(), center: [5.0, 1.0, 7.4], size: [3.0, 0.6], yaw: 0.0 }];
        let cols = 20;
        let rows = 16;
        r.walkable = Some(WalkGrid { origin: [0.0, 0.0], cell: 0.5, cols, rows, cells: "1".repeat(cols * rows) });
        r
    }

    #[test]
    fn presets_are_valid_and_round_trip() {
        for (id, _) in PRESETS {
            let t = preset(id).unwrap();
            t.validate().unwrap();
            let back = DressTheme::from_toml(&t.to_toml().unwrap()).unwrap();
            assert_eq!(back, t, "{id}");
        }
        assert!(preset("nope").is_none());
        let bad = "name = \"x\"\n[[prop]]\nname = \"a\"\nmode = \"floor\"\n";
        assert!(DressTheme::from_toml(bad).unwrap_err().to_string().contains("needs a prefab or match"));
        assert!(DressTheme::from_toml("name = \"x\"\nbogus = 1\n").is_err(), "unknown keys rejected");
    }

    #[test]
    fn planner_is_deterministic_and_seed_sensitive() {
        let t = preset("tavern").unwrap();
        let rooms = vec![tavern_room()];
        let cat = catalog();
        let a = plan(&t, &rooms, &cat, &PlanOptions { seed: 7, ..Default::default() }).unwrap();
        let b = plan(&t, &rooms, &cat, &PlanOptions { seed: 7, ..Default::default() }).unwrap();
        assert_eq!(a, b);
        assert!(a.placements.len() >= 8, "{:#?}", a.sets);
        let c = plan(&t, &rooms, &cat, &PlanOptions { seed: 8, ..Default::default() }).unwrap();
        assert_ne!(a.placements, c.placements);
        // every mode with candidates got something
        for m in [PlacementMode::Wall, PlacementMode::Corner, PlacementMode::Center, PlacementMode::Surface, PlacementMode::Ceiling] {
            assert!(a.placements.iter().any(|p| p.mode == m), "{m:?} placed: {:#?}", a.sets);
        }
        // surface items sit on the host's top
        for p in a.placements.iter().filter(|p| p.mode == PlacementMode::Surface) {
            assert_eq!(p.host.as_deref(), Some("Bar_Counter"));
            assert!((p.position[1] - 1.0).abs() < 1e-3);
            assert!((p.position[0] - 5.0).abs() <= 1.5 + 1e-3 && (p.position[2] - 7.4).abs() <= 0.3 + 1e-3);
        }
        // ceiling items hang below the ceiling
        for p in a.placements.iter().filter(|p| p.mode == PlacementMode::Ceiling) {
            assert!((p.position[1] - (3.0 - 0.4)).abs() < 1e-3);
        }
        // floor-layer footprints never overlap
        let floor: Vec<&Placement> = a.placements.iter().filter(|p| p.mode.blocks_floor()).collect();
        for (i, x) in floor.iter().enumerate() {
            for y in &floor[i + 1..] {
                let d = dist([x.position[0], x.position[2]], [y.position[0], y.position[2]]);
                assert!(d + 1e-3 >= x.radius + y.radius, "{x:?} overlaps {y:?}");
            }
            assert!(x.position[0] - x.radius >= -1e-3 && x.position[0] + x.radius <= 10.0 + 1e-3);
        }
        // missing candidates are reported, not fatal
        let mut t2 = t.clone();
        t2.props.push(set("Ghosts", PlacementMode::Floor, &["ghost"], 1.0, 2));
        let p = plan(&t2, &rooms, &cat, &PlanOptions::default()).unwrap();
        assert!(p.notes.iter().any(|n| n.contains("'Ghosts' has no matching prefabs")));
    }

    #[test]
    fn plan_preview_uses_the_minimum_scale_unity_applies() {
        let mut theme = preset("tavern").unwrap();
        theme.props.retain(|prop| prop.mode == PlacementMode::Ceiling);
        for prop in &mut theme.props {
            prop.scale = [0.003, 0.005];
        }
        let plan = plan(&theme, &[tavern_room()], &catalog(), &PlanOptions::default()).unwrap();
        assert!(!plan.placements.is_empty());
        assert!(plan.placements.iter().all(|placement| placement.scale == 0.01));
    }

    #[test]
    fn wall_and_corner_math() {
        let w = Wall { a: [0.0, 0.0], b: [4.0, 0.0], normal: [0.0, 1.0] };
        let (p, yaw) = wall_spot(&w, 0.5, 0.5, 0.1);
        assert!((p[0] - 2.0).abs() < 1e-5 && (p[1] - 0.6).abs() < 1e-5);
        assert!(yaw.abs() < 1e-4, "faces +Z into the room");
        let e = Wall { a: [4.0, 0.0], b: [4.0, 4.0], normal: [-1.0, 0.0] };
        let (p, yaw) = wall_spot(&e, 0.25, 0.3, 0.0);
        assert!((p[0] - 3.7).abs() < 1e-5 && (p[1] - 1.0).abs() < 1e-5);
        assert!((yaw + 90.0).abs() < 1e-3, "faces -X: {yaw}");
        assert!((yaw_towards([1.0, 0.0]) - 90.0).abs() < 1e-3 && (yaw_towards([0.0, -1.0]).abs() - 180.0).abs() < 1e-3);

        let room = DressRoom::rect("r", [0.0, 0.0], [4.0, 4.0], 0.0, None);
        let corners = room.corners();
        assert_eq!(corners.len(), 4);
        let (c, bis) = corners.iter().find(|(c, _)| c[0] == 0.0 && c[1] == 0.0).unwrap();
        assert!((bis[0] - std::f32::consts::FRAC_1_SQRT_2).abs() < 1e-4 && (bis[1] - std::f32::consts::FRAC_1_SQRT_2).abs() < 1e-4);
        let (p, yaw) = corner_spot(*c, *bis, 0.5, 0.0);
        // the disc touches both walls: centre at (r, r)
        assert!((p[0] - 0.5).abs() < 1e-4 && (p[1] - 0.5).abs() < 1e-4);
        assert!((yaw - 45.0).abs() < 1e-3);
    }

    #[test]
    fn clearance_keeps_the_door_path_walkable() {
        let room = tavern_room();
        let reserved = reserved_cells(&room, 1.0, 1.0);
        let g = room.walkable.as_ref().unwrap();
        // the straight line between the doors (z = 4 m) is reserved
        for x in [1.0f32, 3.0, 5.0, 7.0, 9.0] {
            let cell = g.cell_of(x, 4.0).unwrap();
            let near = (-1i64..=1).any(|dr| reserved.contains(&(cell.0, (cell.1 as i64 + dr) as usize)));
            assert!(near, "path near x={x} reserved");
        }
        // a dense floor theme never puts a floor-layer footprint on a reserved cell
        let mut t = preset("tavern").unwrap();
        t.density = 1.0;
        t.clearance = 1.0;
        t.door_clearance = 1.0;
        t.props.iter_mut().for_each(|p| p.max = 0);
        t.props.push(PropSet { rotation_jitter: 180.0, spacing: 0.0, ..set("Buckets", PlacementMode::Floor, &["bucket"], 5.0, 0) });
        let p = plan(&t, std::slice::from_ref(&room), &catalog(), &PlanOptions { seed: 3, ..Default::default() }).unwrap();
        assert!(p.placements.len() > 15);
        for pl in p.placements.iter().filter(|p| p.mode.blocks_floor()) {
            assert!(!blocks(&room, &reserved, [pl.position[0], pl.position[2]], pl.radius), "{pl:?} blocks the path");
        }
        // the corridor still connects the doors once the props are counted as obstacles
        let mut cells: Vec<u8> = g.cells.bytes().collect();
        for pl in p.placements.iter().filter(|p| p.mode.blocks_floor()) {
            for r in 0..g.rows {
                for c in 0..g.cols {
                    if dist(g.center_of(c, r), [pl.position[0], pl.position[2]]) < pl.radius {
                        cells[r * g.cols + c] = b'0';
                    }
                }
            }
        }
        let blocked = WalkGrid { cells: String::from_utf8(cells).unwrap(), ..g.clone() };
        let a = blocked.cell_of(0.25, 4.0).unwrap();
        let b = blocked.cell_of(9.75, 4.0).unwrap();
        assert!(bfs(&blocked, a, b).is_some(), "doors still connected");
    }

    #[test]
    fn budget_limits_placements() {
        let mut t = preset("tavern").unwrap();
        t.budget = DressBudget { max_triangles: 2000, max_draw_calls: 0 };
        let p = plan(&t, &[tavern_room()], &catalog(), &PlanOptions { seed: 5, ..Default::default() }).unwrap();
        assert!(p.budget.triangles <= 2000, "{:?}", p.budget);
        assert!(p.notes.iter().any(|n| n.contains("budget")), "{:?}", p.notes);
        let mut t = preset("tavern").unwrap();
        t.budget = DressBudget { max_triangles: 0, max_draw_calls: 3 };
        let p = plan(&t, &[tavern_room()], &catalog(), &PlanOptions { seed: 5, ..Default::default() }).unwrap();
        assert!(p.placements.len() <= 3 && p.budget.draw_calls <= 3);
    }

    #[test]
    fn candidates_rank_keywords_and_tags() {
        let mut cat = catalog();
        cat.push(PropCandidate { path: "Assets/Medieval/Barrel_Old.prefab".into(), name: "Barrel_Old".into(), labels: vec!["medieval".into()], size: None, triangles: 10, renderers: 1 });
        let s = PropSet { keywords: vec!["barrel".into()], tags: vec!["medieval".into()], ..Default::default() };
        let c = candidates_for(&s, &cat);
        assert_eq!(c[0].path, "Assets/Medieval/Barrel_Old.prefab");
        assert_eq!(c.len(), 2);
        let s = PropSet { prefab: Some("Assets/Props/Rug.prefab".into()), ..Default::default() };
        assert_eq!(candidates_for(&s, &cat).len(), 1);
        assert!((cat.last().unwrap().radius() - 0.4).abs() < 1e-6, "default footprint");
    }

    #[test]
    fn room_from_a_levelgen_layout() {
        let layout = crate::levelgen::generate(&crate::levelgen::GenParams::new(crate::levelgen::LevelKind::Bsp, 40, 30, 4)).unwrap();
        let room = &layout.rooms[0];
        let r = room_from_layout(&layout, room.id, 2.0, 3.0).unwrap();
        r.validate().unwrap();
        assert!((r.max[0] - r.min[0] - room.w as f32 * 2.0).abs() < 1e-4);
        assert_eq!(r.ceiling_y, Some(3.0));
        assert!(!r.doors.is_empty(), "rooms connect to corridors");
        let g = r.walkable.as_ref().unwrap();
        assert_eq!(g.cols, room.w * 4);
        assert!(g.cells.contains('1'));
        let p = plan(&preset("dungeon").unwrap(), &[r], &[PropCandidate { path: "Assets/P/Rock.prefab".into(), name: "rock".into(), labels: vec![], size: Some([0.5, 0.5, 0.5]), triangles: 10, renderers: 1 }], &PlanOptions::default()).unwrap();
        assert!(!p.placements.is_empty());
        let a = apply_args(&p, Some("Assets/Scenes/L.unity"));
        assert_eq!(a["items"].as_array().unwrap().len(), p.placements.len());
        assert_eq!(a["scenePath"], "Assets/Scenes/L.unity");
    }

    #[test]
    fn ids_are_sanitized() {
        assert_eq!(sanitize_id("tavern 7/../x"), "tavern7x");
        assert_eq!(sanitize_id("///"), "dressing");
    }
}
