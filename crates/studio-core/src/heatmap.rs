//! Playtest heatmaps: where players spend time, die and trigger events.
//!
//! The bridge's playtest recorder (`input_record`, also used by AI playtest sessions) writes
//! `positions` (the `Player`-tagged object every `positionEverySec`), `telemetry` (events from
//! the starter kit's `StudioTelemetry.Event(name, position)` — `Health` reports `death` /
//! `player_death` / `damage`) and `build` (commit, branch, app version) into
//! `Tests/Replays/<name>/log.json` (com.studio.agentbridge 0.7.0). This module loads those
//! sessions, filters them (scene, date, build, names), turns a layer into weighted world points
//! and maps them onto a top-down capture of the level (`level_topdown_capture`) with the
//! world→pixel transform the bridge returns. Rendering (gaussian splats, colour ramp, overlay)
//! is `studio_media::heatmap`.

use crate::engine::Studio;
use crate::events::Level;
use crate::playtest;
use crate::unity::{CallOptions, UnityBridge};
use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::Duration;

/// Local (git-ignored) heatmap renders and level maps.
pub const OUT_DIR: &str = ".gamedev-studio/heatmaps";
pub const MAPS_DIR: &str = ".gamedev-studio/heatmaps/maps";
/// Where "Export PNG" writes (committed, for design reviews).
pub const EXPORT_DIR: &str = "Docs/Playtests";

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct BuildInfo {
    pub commit: String,
    pub branch: String,
    pub app_version: String,
}

impl BuildInfo {
    pub fn label(&self) -> String {
        let c = &self.commit[..self.commit.len().min(8)];
        match (c.is_empty(), self.app_version.is_empty()) {
            (false, false) => format!("{} ({c})", self.app_version),
            (false, true) => c.to_owned(),
            (true, false) => self.app_version.clone(),
            (true, true) => String::new(),
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct TelemetryEvent {
    pub t: f64,
    pub name: String,
    /// World position (`None` when the event had none).
    pub p: Option<[f64; 3]>,
    pub data: String,
}

#[derive(Deserialize, Default)]
#[serde(default, rename_all = "camelCase")]
struct RawLog {
    scene: String,
    started_utc_ms: i64,
    duration_s: f64,
    /// `[t, x, y, z]` rows.
    positions: Vec<Vec<f64>>,
    position_every_sec: f64,
    tracked: String,
    telemetry: Vec<TelemetryEvent>,
    build: BuildInfo,
}

/// One recording with heatmap data.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HeatSession {
    pub name: String,
    pub rel_dir: String,
    pub scene: String,
    pub started_utc_ms: i64,
    pub duration_s: f64,
    pub build: BuildInfo,
    /// What the positions follow (e.g. `tag:Player` or a hierarchy path).
    pub tracked: String,
    pub positions: Vec<[f64; 4]>,
    /// Sampling interval (from the log, else the median sample spacing).
    pub interval: f64,
    pub events: Vec<TelemetryEvent>,
}

fn median_dt(p: &[[f64; 4]]) -> f64 {
    let mut d: Vec<f64> = p.windows(2).map(|w| w[1][0] - w[0][0]).filter(|d| *d > 0.0).collect();
    if d.is_empty() {
        return 0.25;
    }
    d.sort_by(f64::total_cmp);
    d[d.len() / 2]
}

/// Parse one `log.json` (other playtest fields are ignored).
pub fn parse_session(name: &str, rel_dir: &str, log_json: &str) -> Result<HeatSession> {
    let raw: RawLog = serde_json::from_str(log_json).context("log.json")?;
    let positions: Vec<[f64; 4]> = raw.positions.iter().filter(|r| r.len() >= 4 && r.iter().all(|v| v.is_finite())).map(|r| [r[0], r[1], r[2], r[3]]).collect();
    let interval = if raw.position_every_sec > 0.0 { raw.position_every_sec } else { median_dt(&positions) };
    Ok(HeatSession {
        name: name.to_owned(),
        rel_dir: rel_dir.to_owned(),
        scene: raw.scene,
        started_utc_ms: raw.started_utc_ms,
        duration_s: raw.duration_s,
        build: raw.build,
        tracked: raw.tracked,
        positions,
        interval,
        events: raw.telemetry.into_iter().filter(|e| !e.name.is_empty()).collect(),
    })
}

/// Every recording under `Tests/Replays/` that has a `log.json`, newest first.
pub fn sessions(root: &Path) -> Vec<HeatSession> {
    playtest::list(root)
        .into_iter()
        .filter(|p| p.log.is_some())
        .filter_map(|p| {
            let text = std::fs::read_to_string(root.join(&p.rel_dir).join("log.json")).ok()?;
            parse_session(&p.name, &p.rel_dir, &text).ok()
        })
        .collect()
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct HeatFilter {
    /// Scene path (exact) — positions from other scenes don't belong on this map.
    pub scene: Option<String>,
    pub since_ms: Option<i64>,
    pub until_ms: Option<i64>,
    /// Commit prefix, branch or app version.
    pub build: Option<String>,
    /// Only these sessions (empty = all).
    pub sessions: Vec<String>,
}

impl HeatFilter {
    pub fn matches(&self, s: &HeatSession) -> bool {
        if self.scene.as_deref().is_some_and(|sc| !sc.is_empty() && sc != s.scene) {
            return false;
        }
        if self.since_ms.is_some_and(|t| s.started_utc_ms < t) || self.until_ms.is_some_and(|t| s.started_utc_ms > t) {
            return false;
        }
        if let Some(b) = self.build.as_deref().map(str::trim).filter(|b| !b.is_empty()) {
            let hit = (!s.build.commit.is_empty() && s.build.commit.starts_with(b)) || s.build.branch == b || s.build.app_version == b;
            if !hit {
                return false;
            }
        }
        self.sessions.is_empty() || self.sessions.contains(&s.name)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", tag = "kind", content = "name")]
pub enum HeatLayer {
    /// Time spent (seconds per sample).
    Positions,
    /// Every death-like telemetry event (`death`, `player_death`, `died`, `killed`, …).
    Deaths,
    /// One telemetry event name.
    Event(String),
}

impl HeatLayer {
    /// `positions` | `deaths` | `event:<name>` | `<name>`.
    pub fn parse(s: &str) -> Result<Self> {
        let t = s.trim();
        Ok(match t {
            "" | "positions" | "time" | "time-spent" => HeatLayer::Positions,
            "deaths" | "death" => HeatLayer::Deaths,
            _ => {
                let n = t.strip_prefix("event:").unwrap_or(t).trim();
                if n.is_empty() || n.len() > 64 {
                    bail!("event name must be 1–64 characters");
                }
                HeatLayer::Event(n.to_owned())
            }
        })
    }

    pub fn label(&self) -> String {
        match self {
            HeatLayer::Positions => "time spent".into(),
            HeatLayer::Deaths => "deaths".into(),
            HeatLayer::Event(n) => format!("event {n}"),
        }
    }

    pub fn slug(&self) -> String {
        match self {
            HeatLayer::Positions => "positions".into(),
            HeatLayer::Deaths => "deaths".into(),
            HeatLayer::Event(n) => format!("event-{}", sanitize(n)),
        }
    }
}

pub fn is_death(name: &str) -> bool {
    let n = name.to_ascii_lowercase();
    n.contains("death") || n.contains("died") || n.contains("killed") || n == "die" || n.ends_with("_die") || n == "game_over"
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WorldPoint {
    pub pos: [f64; 3],
    pub weight: f64,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Collected {
    pub points: Vec<WorldPoint>,
    pub sessions: Vec<String>,
    /// Sum of weights (seconds for positions, count for events).
    pub total: f64,
    /// Sessions that matched the filter but had no data for this layer.
    pub empty_sessions: Vec<String>,
}

/// Weighted world points of `layer` across the sessions `filter` keeps.
pub fn collect(all: &[HeatSession], filter: &HeatFilter, layer: &HeatLayer) -> Collected {
    let mut out = Collected::default();
    for s in all.iter().filter(|s| filter.matches(s)) {
        let before = out.points.len();
        match layer {
            HeatLayer::Positions => {
                // each sample stands for the time until the next one; long gaps (pauses,
                // teleports, the tracked object missing) count at most 3 sampling intervals
                let cap = (s.interval * 3.0).max(1e-3);
                for (i, r) in s.positions.iter().enumerate() {
                    let dt = s.positions.get(i + 1).map(|n| n[0] - r[0]).unwrap_or(s.interval).clamp(0.0, cap);
                    if dt > 0.0 {
                        out.points.push(WorldPoint { pos: [r[1], r[2], r[3]], weight: dt });
                    }
                }
            }
            HeatLayer::Deaths => out.points.extend(s.events.iter().filter(|e| is_death(&e.name)).filter_map(|e| e.p).map(|p| WorldPoint { pos: p, weight: 1.0 })),
            HeatLayer::Event(n) => out.points.extend(s.events.iter().filter(|e| e.name == *n).filter_map(|e| e.p).map(|p| WorldPoint { pos: p, weight: 1.0 })),
        }
        if out.points.len() > before {
            out.sessions.push(s.name.clone());
        } else {
            out.empty_sessions.push(s.name.clone());
        }
    }
    out.total = out.points.iter().map(|p| p.weight).sum();
    out
}

/// Telemetry event names (with counts) across the sessions `filter` keeps — for layer pickers.
pub fn event_names(all: &[HeatSession], filter: &HeatFilter) -> BTreeMap<String, usize> {
    let mut m = BTreeMap::new();
    for s in all.iter().filter(|s| filter.matches(s)) {
        for e in &s.events {
            *m.entry(e.name.clone()).or_insert(0) += 1;
        }
    }
    m
}

/// The scene with the most position samples (default map for the panel).
pub fn busiest_scene(all: &[HeatSession]) -> Option<String> {
    let mut m: BTreeMap<&str, usize> = BTreeMap::new();
    for s in all.iter().filter(|s| !s.scene.is_empty()) {
        *m.entry(&s.scene).or_insert(0) += s.positions.len() + s.events.len();
    }
    m.into_iter().max_by_key(|(_, n)| *n).map(|(s, _)| s.to_owned())
}

// ------------------------------------------------------------------ map transform

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum Plane {
    /// 3D: top-down (world X right, world Z up in the image).
    #[default]
    Xz,
    /// 2D: front view (world X right, world Y up).
    Xy,
}

/// Plane for data without a level capture: 2D games keep z constant while y varies.
pub fn guess_plane(points: &[WorldPoint]) -> Plane {
    let range = |i: usize| {
        let (lo, hi) = points.iter().fold((f64::INFINITY, f64::NEG_INFINITY), |(lo, hi), p| (lo.min(p.pos[i]), hi.max(p.pos[i])));
        if lo.is_finite() { hi - lo } else { 0.0 }
    };
    if range(2) < 1e-3 && range(1) > 1e-3 { Plane::Xy } else { Plane::Xz }
}

/// Orthographic top-down capture: `min`/`max` are the plane coordinates at the image's
/// bottom-left / top-right corners.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MapTransform {
    pub plane: Plane,
    pub min: [f64; 2],
    pub max: [f64; 2],
    pub width: u32,
    pub height: u32,
}

impl MapTransform {
    fn plane_coords(&self, p: [f64; 3]) -> [f64; 2] {
        match self.plane {
            Plane::Xz => [p[0], p[2]],
            Plane::Xy => [p[0], p[1]],
        }
    }

    /// Pixel position (x right, y down) of a world point; `None` outside the image.
    pub fn world_to_pixel(&self, p: [f64; 3]) -> Option<[f64; 2]> {
        let [a, b] = self.plane_coords(p);
        let (sx, sy) = (self.max[0] - self.min[0], self.max[1] - self.min[1]);
        if sx <= 0.0 || sy <= 0.0 || !a.is_finite() || !b.is_finite() {
            return None;
        }
        let x = (a - self.min[0]) / sx * self.width as f64;
        let y = (self.max[1] - b) / sy * self.height as f64;
        (x >= 0.0 && y >= 0.0 && x <= self.width as f64 && y <= self.height as f64).then_some([x, y])
    }

    /// Plane coordinates (`[x, z]` or `[x, y]`) at a pixel centre.
    pub fn pixel_to_world(&self, x: f64, y: f64) -> [f64; 2] {
        [
            self.min[0] + x / self.width as f64 * (self.max[0] - self.min[0]),
            self.max[1] - y / self.height as f64 * (self.max[1] - self.min[1]),
        ]
    }

    /// World units per pixel (horizontal).
    pub fn units_per_pixel(&self) -> f64 {
        (self.max[0] - self.min[0]) / self.width.max(1) as f64
    }

    /// A transform that frames `points` (when no level capture exists): `pad` fraction margin,
    /// the longer side gets `max_dim` pixels, the shorter one keeps the aspect.
    pub fn fit(points: &[WorldPoint], plane: Plane, max_dim: u32, pad: f64) -> Option<Self> {
        let probe = MapTransform { plane, min: [0.0; 2], max: [1.0; 2], width: 1, height: 1 };
        let mut lo = [f64::INFINITY; 2];
        let mut hi = [f64::NEG_INFINITY; 2];
        for p in points {
            let c = probe.plane_coords(p.pos);
            for i in 0..2 {
                lo[i] = lo[i].min(c[i]);
                hi[i] = hi[i].max(c[i]);
            }
        }
        if !lo[0].is_finite() {
            return None;
        }
        let span = [(hi[0] - lo[0]).max(1.0), (hi[1] - lo[1]).max(1.0)];
        let m = span[0].max(span[1]) * pad.max(0.0);
        let (min, max) = ([lo[0] - m, lo[1] - m], [lo[0] + span[0] + m, lo[1] + span[1] + m]);
        let (w, h) = (max[0] - min[0], max[1] - min[1]);
        let max_dim = max_dim.clamp(16, 8192) as f64;
        let (width, height) = if w >= h { (max_dim, (max_dim * h / w).round().max(16.0)) } else { ((max_dim * w / h).round().max(16.0), max_dim) };
        Some(MapTransform { plane, min, max, width: width as u32, height: height as u32 })
    }

    /// From the bridge's `level_topdown_capture` result.
    pub fn from_capture(v: &Value) -> Result<Self> {
        let t: MapTransform = serde_json::from_value(v.get("transform").cloned().unwrap_or(Value::Null)).context("capture result has no transform")?;
        if t.width == 0 || t.height == 0 || t.max[0] <= t.min[0] || t.max[1] <= t.min[1] {
            bail!("capture transform is degenerate");
        }
        Ok(t)
    }
}

// ------------------------------------------------------------------ level maps

pub fn sanitize(s: &str) -> String {
    let mut out: String = s.chars().map(|c| if c.is_ascii_alphanumeric() || c == '-' || c == '_' { c } else { '_' }).collect();
    out.truncate(80);
    out.trim_matches('_').to_owned()
}

/// File key of a scene's map (`Assets/_Project/Scenes/Level1.unity` → `Level1-<hash8>`).
pub fn map_key(scene: &str) -> String {
    use sha2::{Digest, Sha256};
    let stem = Path::new(scene).file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_else(|| "scene".into());
    let h = Sha256::digest(scene.as_bytes());
    format!("{}-{:02x}{:02x}{:02x}{:02x}", sanitize(&stem), h[0], h[1], h[2], h[3])
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MapInfo {
    pub scene: String,
    pub image: PathBuf,
    pub transform: MapTransform,
    pub captured_ms: i64,
}

pub fn load_map(root: &Path, scene: &str) -> Option<MapInfo> {
    let dir = root.join(MAPS_DIR);
    let key = map_key(scene);
    let info: MapInfo = serde_json::from_str(&std::fs::read_to_string(dir.join(format!("{key}.json"))).ok()?).ok()?;
    info.image.is_file().then_some(info)
}

/// Copy a capture into the local map store.
pub fn save_map(root: &Path, scene: &str, png: &Path, t: MapTransform) -> Result<MapInfo> {
    let dir = root.join(MAPS_DIR);
    std::fs::create_dir_all(&dir)?;
    let key = map_key(scene);
    let image = dir.join(format!("{key}.png"));
    std::fs::copy(png, &image).with_context(|| format!("copying {}", png.display()))?;
    let info = MapInfo { scene: scene.to_owned(), image, transform: t, captured_ms: crate::db::now_ms() };
    std::fs::write(dir.join(format!("{key}.json")), serde_json::to_string_pretty(&info)?)?;
    Ok(info)
}

/// Default render path for a scene + layer.
pub fn render_path(root: &Path, scene: &str, layer: &HeatLayer) -> PathBuf {
    root.join(OUT_DIR).join(format!("{}-{}.png", map_key(scene), layer.slug()))
}

/// `Docs/Playtests/heatmap-<scene>-<layer>-<yyyymmdd-hhmm>.png`.
pub fn export_rel(scene: &str, layer: &HeatLayer, stamp: &str) -> String {
    let stem = Path::new(scene).file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_else(|| "level".into());
    format!("{EXPORT_DIR}/heatmap-{}-{}-{}.png", sanitize(&stem), layer.slug(), sanitize(stamp))
}

/// Pixel points (`x`, `y`, weight) for the renderer; points off the map are dropped.
pub fn to_pixels(points: &[WorldPoint], t: &MapTransform) -> (Vec<(f64, f64, f32)>, usize) {
    let mut out = Vec::with_capacity(points.len());
    let mut off = 0;
    for p in points {
        match t.world_to_pixel(p.pos) {
            Some([x, y]) => out.push((x, y, p.weight as f32)),
            None => off += 1,
        }
    }
    (out, off)
}

fn bridge_for(s: &Studio) -> UnityBridge {
    let cfg = s.config();
    let mut b = UnityBridge::new(&s.paths.root, cfg.unity.editor_path.clone());
    b.eval_cli = cfg.unity.eval_cli.clone();
    b
}

/// Arguments for `level_topdown_capture`.
pub fn capture_args(scene: &str, resolution: u32, plane: Option<Plane>) -> Value {
    let mut a = json!({ "scene": scene, "resolution": resolution.clamp(128, 4096) });
    if let Some(p) = plane {
        a["plane"] = json!(match p {
            Plane::Xz => "xz",
            Plane::Xy => "xy",
        });
    }
    a
}

impl Studio {
    pub fn heat_sessions(&self) -> Vec<HeatSession> {
        sessions(&self.paths.root)
    }

    /// Render a top-down map of `scene` in your project's open Editor and keep it under
    /// [`MAPS_DIR`].
    pub async fn heatmap_capture_map(&self, scene: &str, resolution: u32) -> Result<MapInfo> {
        if !scene.starts_with("Assets/") || !scene.ends_with(".unity") {
            bail!("pick a scene (Assets/….unity) — the recordings name the scene they were played in");
        }
        let bridge = bridge_for(self);
        if !bridge.is_online() {
            bail!("open the project in Unity first — the level map is rendered in the Editor");
        }
        let opts = CallOptions { timeout: Duration::from_secs(120), role: "studio".into(), allow_batch: false };
        let r = bridge.call("level_topdown_capture", capture_args(scene, resolution, None), &opts).await?.into_result()?;
        let t = MapTransform::from_capture(&r)?;
        let png = PathBuf::from(r["path"].as_str().context("capture result has no path")?);
        let info = save_map(&self.paths.root, scene, &png, t)?;
        self.log(Level::Info, "heatmap", format!("captured {} ({}×{} px, {:.2} units/px)", scene, t.width, t.height, t.units_per_pixel()));
        Ok(info)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn log(scene: &str, started: i64, commit: &str, positions: &[[f64; 4]], events: &[(&str, [f64; 3])]) -> String {
        json!({
            "version": 1, "name": "x", "scene": scene, "startedUtcMs": started, "durationS": 10.0,
            "positionEverySec": 0.5, "tracked": "tag:Player",
            "positions": positions,
            "telemetry": events.iter().enumerate().map(|(i, (n, p))| json!({"t": i as f64, "name": n, "p": p})).collect::<Vec<_>>(),
            "build": {"commit": commit, "branch": "main", "appVersion": "0.3.1"},
            "errors": [], "shots": [],
        })
        .to_string()
    }

    fn sample() -> Vec<HeatSession> {
        let a = parse_session(
            "a",
            "Tests/Replays/a",
            &log("Assets/L1.unity", 1_000, "abc123ff", &[[0.0, 0.0, 0.0, 0.0], [0.5, 1.0, 0.0, 0.0], [1.0, 2.0, 0.0, 0.0], [9.0, 3.0, 0.0, 0.0]], &[("player_death", [2.0, 0.0, 1.0]), ("coin", [1.0, 0.0, 1.0])]),
        )
        .unwrap();
        let b = parse_session("b", "Tests/Replays/b", &log("Assets/L1.unity", 5_000, "def456aa", &[[0.0, 5.0, 0.0, 5.0], [0.5, 5.0, 0.0, 5.0]], &[("death", [5.0, 0.0, 5.0])])).unwrap();
        let c = parse_session("c", "Tests/Replays/c", &log("Assets/L2.unity", 9_000, "abc999", &[[0.0, 1.0, 1.0, 1.0]], &[])).unwrap();
        vec![a, b, c]
    }

    #[test]
    fn parses_recorder_fields_and_tolerates_old_logs() {
        let s = sample();
        assert_eq!(s[0].positions.len(), 4);
        assert_eq!(s[0].interval, 0.5);
        assert_eq!(s[0].build.commit, "abc123ff");
        assert_eq!(s[0].build.label(), "0.3.1 (abc123ff)");
        assert_eq!(s[0].events[0].p, Some([2.0, 0.0, 1.0]));
        // 0.5/0.6 recordings have none of the new fields
        let old = parse_session("old", "Tests/Replays/old", r#"{"version":1,"scene":"Assets/L1.unity","errors":[],"shots":[]}"#).unwrap();
        assert!(old.positions.is_empty() && old.events.is_empty());
        assert_eq!(old.interval, 0.25);
        // malformed rows are skipped, spacing falls back to the median
        let m = parse_session("m", "d", r#"{"positions":[[0,1,2,3],[1,2],[0.2,1,2,3],[0.4,1,2,3]]}"#).unwrap();
        assert_eq!(m.positions.len(), 3);
        assert!((m.interval - 0.2).abs() < 1e-9);
    }

    #[test]
    fn filters_by_scene_date_build_and_name() {
        let s = sample();
        let names = |f: &HeatFilter| s.iter().filter(|x| f.matches(x)).map(|x| x.name.as_str()).collect::<Vec<_>>();
        assert_eq!(names(&HeatFilter::default()), vec!["a", "b", "c"]);
        assert_eq!(names(&HeatFilter { scene: Some("Assets/L1.unity".into()), ..Default::default() }), vec!["a", "b"]);
        assert_eq!(names(&HeatFilter { since_ms: Some(2_000), until_ms: Some(6_000), ..Default::default() }), vec!["b"]);
        assert_eq!(names(&HeatFilter { build: Some("abc".into()), ..Default::default() }), vec!["a", "c"]);
        assert_eq!(names(&HeatFilter { build: Some("0.3.1".into()), ..Default::default() }), vec!["a", "b", "c"]);
        assert_eq!(names(&HeatFilter { build: Some("nope".into()), ..Default::default() }), Vec::<&str>::new());
        assert_eq!(names(&HeatFilter { sessions: vec!["b".into(), "c".into()], ..Default::default() }), vec!["b", "c"]);
    }

    #[test]
    fn layers_weight_time_and_count_events() {
        let s = sample();
        let l1 = HeatFilter { scene: Some("Assets/L1.unity".into()), ..Default::default() };
        let pos = collect(&s, &l1, &HeatLayer::Positions);
        // a: 0.5 + 0.5 + gap 8 s capped at 3×0.5 + last sample 0.5; b: 0.5 + 0.5
        assert_eq!(pos.points.len(), 6);
        assert!((pos.total - (0.5 + 0.5 + 1.5 + 0.5 + 0.5 + 0.5)).abs() < 1e-9, "{}", pos.total);
        assert_eq!(pos.sessions, vec!["a", "b"]);
        let deaths = collect(&s, &l1, &HeatLayer::Deaths);
        assert_eq!(deaths.points.iter().map(|p| p.pos).collect::<Vec<_>>(), vec![[2.0, 0.0, 1.0], [5.0, 0.0, 5.0]]);
        let coins = collect(&s, &HeatFilter::default(), &HeatLayer::parse("event:coin").unwrap());
        assert_eq!(coins.points.len(), 1);
        assert_eq!(coins.sessions, vec!["a"]);
        assert_eq!(coins.empty_sessions, vec!["b", "c"]);
        assert_eq!(event_names(&s, &HeatFilter::default()).into_iter().collect::<Vec<_>>(), vec![("coin".to_string(), 1), ("death".to_string(), 1), ("player_death".to_string(), 1)]);
        assert_eq!(busiest_scene(&s).as_deref(), Some("Assets/L1.unity"));
        assert_eq!(HeatLayer::parse("").unwrap(), HeatLayer::Positions);
        assert_eq!(HeatLayer::parse("deaths").unwrap(), HeatLayer::Deaths);
        assert_eq!(HeatLayer::parse("jump").unwrap(), HeatLayer::Event("jump".into()));
        assert!(HeatLayer::parse("event:").is_err());
        assert!(is_death("Enemy_Killed") && is_death("player_death") && !is_death("damage"));
    }

    #[test]
    fn world_to_pixel_round_trips() {
        // 3D: x ∈ [-10, 30], z ∈ [0, 20] onto 400×200 — +z is up in the image
        let t = MapTransform { plane: Plane::Xz, min: [-10.0, 0.0], max: [30.0, 20.0], width: 400, height: 200 };
        assert_eq!(t.world_to_pixel([-10.0, 99.0, 0.0]), Some([0.0, 200.0]), "bottom-left; height is ignored");
        assert_eq!(t.world_to_pixel([30.0, 0.0, 20.0]), Some([400.0, 0.0]), "top-right");
        assert_eq!(t.world_to_pixel([10.0, 0.0, 10.0]), Some([200.0, 100.0]));
        assert_eq!(t.world_to_pixel([31.0, 0.0, 10.0]), None);
        assert_eq!(t.pixel_to_world(200.0, 100.0), [10.0, 10.0]);
        assert!((t.units_per_pixel() - 0.1).abs() < 1e-12);
        // 2D: world Y is up
        let t2 = MapTransform { plane: Plane::Xy, min: [0.0, 0.0], max: [10.0, 10.0], width: 100, height: 100 };
        assert_eq!(t2.world_to_pixel([2.0, 8.0, -5.0]), Some([20.0, 20.0]));
        // fit frames the points with a margin and keeps the aspect
        let pts = [WorldPoint { pos: [0.0, 0.0, 0.0], weight: 1.0 }, WorldPoint { pos: [40.0, 0.0, 20.0], weight: 1.0 }];
        let f = MapTransform::fit(&pts, Plane::Xz, 800, 0.05).unwrap();
        // span 40×20 + 2 units margin each side → 44×24 → 800×436
        assert_eq!((f.width, f.height), (800, 436));
        assert_eq!((f.min, f.max), ([-2.0, -2.0], [42.0, 22.0]));
        for p in &pts {
            let [x, y] = f.world_to_pixel(p.pos).unwrap();
            assert!(x > 0.0 && x < 800.0 && y > 0.0 && y < 436.0);
        }
        assert!(MapTransform::fit(&[], Plane::Xz, 800, 0.05).is_none());
        assert_eq!(guess_plane(&pts), Plane::Xz);
        let flat = [WorldPoint { pos: [0.0, 0.0, 0.0], weight: 1.0 }, WorldPoint { pos: [5.0, 3.0, 0.0], weight: 1.0 }];
        assert_eq!(guess_plane(&flat), Plane::Xy, "2D: z constant, y varies");
        assert_eq!(guess_plane(&[]), Plane::Xz);
        let (px, off) = to_pixels(&[pts[0], WorldPoint { pos: [999.0, 0.0, 0.0], weight: 2.0 }], &t);
        assert_eq!((px, off), (vec![(100.0, 200.0, 1.0)], 1));
        // capture JSON from the bridge
        let v = json!({"path": "/x.png", "transform": {"plane": "xz", "min": [-10.0, 0.0], "max": [30.0, 20.0], "width": 400, "height": 200}});
        assert_eq!(MapTransform::from_capture(&v).unwrap(), t);
        assert!(MapTransform::from_capture(&json!({"transform": {"plane":"xz","min":[0,0],"max":[0,0],"width":1,"height":1}})).is_err());
    }

    #[test]
    fn maps_are_stored_per_scene() {
        let d = tempfile::tempdir().unwrap();
        let png = d.path().join("cap.png");
        std::fs::write(&png, b"\x89PNG fake").unwrap();
        let t = MapTransform { plane: Plane::Xz, min: [0.0, 0.0], max: [1.0, 1.0], width: 2, height: 2 };
        assert!(load_map(d.path(), "Assets/L1.unity").is_none());
        let info = save_map(d.path(), "Assets/L1.unity", &png, t).unwrap();
        assert_eq!(load_map(d.path(), "Assets/L1.unity").unwrap(), info);
        assert!(load_map(d.path(), "Assets/L2.unity").is_none());
        assert_ne!(map_key("Assets/A/L1.unity"), map_key("Assets/B/L1.unity"));
        assert!(map_key("Assets/A/L1.unity").starts_with("L1-"));
        assert_eq!(export_rel("Assets/Scenes/Level 1.unity", &HeatLayer::Deaths, "20261211-1200"), "Docs/Playtests/heatmap-Level_1-deaths-20261211-1200.png");
        assert_eq!(capture_args("Assets/L1.unity", 99999, Some(Plane::Xy)), json!({"scene": "Assets/L1.unity", "resolution": 4096, "plane": "xy"}));
    }

    #[test]
    fn sessions_come_from_replay_folders() {
        let d = tempfile::tempdir().unwrap();
        let dir = d.path().join("Tests/Replays/run1");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("replay.json"), r#"{"version":1,"duration":2,"events":[{"t":0.1,"device":"Keyboard","control":"space","value":1}]}"#).unwrap();
        std::fs::write(dir.join("log.json"), log("Assets/L1.unity", 1, "abc", &[[0.0, 1.0, 2.0, 3.0]], &[("death", [1.0, 2.0, 3.0])])).unwrap();
        let s = sessions(d.path());
        assert_eq!(s.len(), 1);
        assert_eq!(s[0].name, "run1");
        assert_eq!(s[0].rel_dir, "Tests/Replays/run1");
        assert_eq!(collect(&s, &HeatFilter::default(), &HeatLayer::Deaths).points.len(), 1);
    }
}
