//! Surface-aware procedural audio (`Design/audio/surfaces.toml`).
//!
//! A *surface audio map* lists surface types (grass, gravel, wood, metal, stone, water, snow,
//! carpet …), how the runtime detects each one (a `SurfaceType` component, the collider's
//! physics-material name, the dominant terrain layer under the point, or the object's tag) and the
//! clip variations per event (footstep, land, light / heavy impact) with volume and pitch ranges.
//!
//! This module is the studio side: parse / validate / save, the surfaces × events coverage matrix
//! (imported clips in `Assets/`, staged takes in `_Staging/`), the local-procedural and ElevenLabs
//! generation recipes for missing variations, the runtime curves the `surface-audio` starter kit
//! uses (mirrored here so they are unit-tested), the no-repeat variation picker (same xorshift as
//! the C# kit) and the reverb-zone plan built from room bounds or a levelgen layout.

use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

/// Worktree-relative path of the map.
pub const MAP_REL: &str = "Design/audio/surfaces.toml";
/// Default ScriptableObject the bridge builds.
pub const DEFAULT_ASSET: &str = "Assets/_Project/Audio/SurfaceAudioMap.asset";
/// Default folder for imported surface clips.
pub const DEFAULT_CLIPS_DIR: &str = "Assets/_Project/Audio/Surfaces";
/// Runtime kit namespace (looked up by name in the bridge).
pub const KIT_NAMESPACE: &str = "Game.Starter.SurfaceAudio";

/// Events every surface can have clips for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SurfaceEvent {
    Footstep,
    Land,
    ImpactLight,
    ImpactHeavy,
}

pub const ALL_EVENTS: [SurfaceEvent; 4] = [SurfaceEvent::Footstep, SurfaceEvent::Land, SurfaceEvent::ImpactLight, SurfaceEvent::ImpactHeavy];

impl SurfaceEvent {
    pub fn name(self) -> &'static str {
        match self {
            SurfaceEvent::Footstep => "footstep",
            SurfaceEvent::Land => "land",
            SurfaceEvent::ImpactLight => "impact_light",
            SurfaceEvent::ImpactHeavy => "impact_heavy",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            SurfaceEvent::Footstep => "Footstep",
            SurfaceEvent::Land => "Land",
            SurfaceEvent::ImpactLight => "Impact (light)",
            SurfaceEvent::ImpactHeavy => "Impact (heavy)",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        let k = s.trim().to_ascii_lowercase().replace(['-', ' '], "_");
        ALL_EVENTS.iter().copied().find(|e| e.name() == k || (k == "impact" && *e == SurfaceEvent::ImpactLight))
    }

    /// Variations wanted so repetition is not noticeable (footsteps play far more often).
    pub fn target_variations(self) -> usize {
        match self {
            SurfaceEvent::Footstep => 6,
            _ => 3,
        }
    }

    /// PascalCase token used in generated file stems (`SFX_Grass_Footstep_01.wav`).
    pub fn stem_token(self) -> &'static str {
        match self {
            SurfaceEvent::Footstep => "Footstep",
            SurfaceEvent::Land => "Land",
            SurfaceEvent::ImpactLight => "ImpactLight",
            SurfaceEvent::ImpactHeavy => "ImpactHeavy",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(default, deny_unknown_fields)]
pub struct ClipSet {
    /// Imported clips (`Assets/…`). Empty: discovered by name (`SFX_<Surface>_<Event>_NN`).
    pub clips: Vec<String>,
    /// Overrides the surface's ranges for this event.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub volume: Option<[f32; 2]>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pitch: Option<[f32; 2]>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Surface {
    pub id: String,
    pub name: String,
    /// Collider physics-material names (case-insensitive, `(Instance)` suffix ignored).
    pub physics_materials: Vec<String>,
    /// Terrain layer names (the dominant alphamap layer under the contact point).
    pub terrain_layers: Vec<String>,
    /// GameObject tags.
    pub tags: Vec<String>,
    pub volume: [f32; 2],
    pub pitch: [f32; 2],
    /// Event name → clips.
    pub events: BTreeMap<SurfaceEvent, ClipSet>,
}

impl Default for Surface {
    fn default() -> Self {
        Self { id: String::new(), name: String::new(), physics_materials: vec![], terrain_layers: vec![], tags: vec![], volume: [0.85, 1.0], pitch: [0.94, 1.06], events: BTreeMap::new() }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Settings {
    /// Distance-travelled mode: one step every `stride_m` metres.
    pub stride_m: f32,
    pub walk_speed: f32,
    pub run_speed: f32,
    /// Footstep volume multiplier at walk .. run speed.
    pub footstep_volume: [f32; 2],
    /// Collisions slower than this make no sound (m/s, relative velocity).
    pub impact_min_speed: f32,
    /// Relative speed that plays at full volume.
    pub impact_max_speed: f32,
    /// At or above this the heavy impact clips play.
    pub impact_heavy_speed: f32,
    /// Per-object cool-down between impact sounds.
    pub impact_cooldown_ms: u32,
    /// Simultaneous surface sounds (oldest is stolen).
    pub max_voices: u32,
    /// Occlusion raycasts per second per source (0 = off).
    pub occlusion_rate_hz: f32,
    /// Low-pass cutoff when the listener→source line is blocked.
    pub occlusion_cutoff_hz: f32,
    /// Volume multiplier when occluded.
    pub occlusion_volume: f32,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            stride_m: 0.75,
            walk_speed: 2.0,
            run_speed: 6.0,
            footstep_volume: [0.45, 1.0],
            impact_min_speed: 0.6,
            impact_max_speed: 12.0,
            impact_heavy_speed: 6.0,
            impact_cooldown_ms: 80,
            max_voices: 12,
            occlusion_rate_hz: 8.0,
            occlusion_cutoff_hz: 1200.0,
            occlusion_volume: 0.6,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct SurfaceAudioMap {
    pub version: u32,
    /// ScriptableObject the bridge creates/updates.
    pub asset: String,
    /// Where accepted clips are expected (`Assets/…`); also searched when discovering clips.
    pub clips_dir: String,
    /// Surface used when nothing matches.
    pub default_surface: String,
    pub settings: Settings,
    #[serde(rename = "surface")]
    pub surfaces: Vec<Surface>,
}

impl Default for SurfaceAudioMap {
    fn default() -> Self {
        Self { version: 1, asset: DEFAULT_ASSET.into(), clips_dir: DEFAULT_CLIPS_DIR.into(), default_surface: "stone".into(), settings: Settings::default(), surfaces: vec![] }
    }
}

/// The eight common surfaces with sensible detection keys (PascalCase material/layer/tag names).
pub fn default_map() -> SurfaceAudioMap {
    let mk = |id: &str, name: &str, vol: [f32; 2], pitch: [f32; 2]| Surface {
        id: id.into(),
        name: name.into(),
        physics_materials: vec![name.into()],
        terrain_layers: vec![name.into()],
        tags: vec![],
        volume: vol,
        pitch,
        events: ALL_EVENTS.iter().map(|e| (*e, ClipSet::default())).collect(),
    };
    SurfaceAudioMap {
        surfaces: vec![
            mk("grass", "Grass", [0.7, 0.9], [0.95, 1.08]),
            mk("gravel", "Gravel", [0.8, 1.0], [0.92, 1.08]),
            mk("wood", "Wood", [0.8, 1.0], [0.94, 1.06]),
            mk("metal", "Metal", [0.75, 0.95], [0.96, 1.04]),
            mk("stone", "Stone", [0.8, 1.0], [0.94, 1.06]),
            mk("water", "Water", [0.75, 1.0], [0.9, 1.1]),
            mk("snow", "Snow", [0.6, 0.85], [0.92, 1.05]),
            mk("carpet", "Carpet", [0.5, 0.7], [0.95, 1.05]),
        ],
        ..Default::default()
    }
}

pub fn parse(text: &str) -> Result<SurfaceAudioMap> {
    toml::from_str(text).map_err(|e| anyhow::anyhow!("surfaces.toml: {e}"))
}

pub fn to_toml(m: &SurfaceAudioMap) -> Result<String> {
    Ok(format!(
        "# Surface audio map — footsteps & impacts per surface (studio Surface audio tab, tool surface_audio_map).\n# Detection order at runtime: SurfaceType component → physics material → dominant terrain layer → tag → default_surface.\n{}",
        toml::to_string_pretty(m)?
    ))
}

/// Load the map (`None` when the project has none yet).
pub fn load(root: &Path) -> Result<Option<SurfaceAudioMap>> {
    let p = root.join(MAP_REL);
    if !p.is_file() {
        return Ok(None);
    }
    let text = std::fs::read_to_string(&p).with_context(|| format!("read {}", p.display()))?;
    parse(&text).map(Some)
}

/// Validate, then write the map. Refuses maps with errors.
pub fn save(root: &Path, m: &SurfaceAudioMap) -> Result<String> {
    let errs: Vec<String> = validate(m).into_iter().filter(|f| f.severity == Severity::Error).map(|f| f.message).collect();
    if !errs.is_empty() {
        bail!("not saved — {} error(s):\n- {}", errs.len(), errs.join("\n- "));
    }
    let p = root.join(MAP_REL);
    std::fs::create_dir_all(p.parent().unwrap())?;
    let tmp = p.with_extension("toml.tmp");
    std::fs::write(&tmp, to_toml(m)?)?;
    std::fs::rename(&tmp, &p)?;
    Ok(MAP_REL.into())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Severity {
    Error,
    Warning,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Finding {
    pub severity: Severity,
    pub subject: String,
    pub message: String,
}

fn valid_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= 32 && id.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_') && id.chars().next().is_some_and(|c| c.is_ascii_lowercase())
}

fn range_ok(r: [f32; 2], lo: f32, hi: f32) -> bool {
    r[0].is_finite() && r[1].is_finite() && r[0] <= r[1] && r[0] >= lo && r[1] <= hi
}

/// Normalise a physics-material / layer name the way the runtime compares them.
pub fn norm_key(s: &str) -> String {
    s.trim().trim_end_matches(" (Instance)").to_ascii_lowercase()
}

pub fn validate(m: &SurfaceAudioMap) -> Vec<Finding> {
    let mut out = vec![];
    let mut err = |subject: &str, msg: String| out.push(Finding { severity: Severity::Error, subject: subject.into(), message: msg });
    if m.surfaces.is_empty() {
        err("map", "no surfaces — start from the default map (8 common surfaces)".into());
    }
    if !m.asset.starts_with("Assets/") || !m.asset.ends_with(".asset") {
        err("asset", format!("asset must be an Assets/…/*.asset path, got `{}`", m.asset));
    }
    if !m.clips_dir.starts_with("Assets/") {
        err("clips_dir", format!("clips_dir must be under Assets/, got `{}`", m.clips_dir));
    }
    let s = &m.settings;
    if !(s.stride_m > 0.1 && s.stride_m < 5.0) {
        err("settings", "stride_m must be between 0.1 and 5 m".into());
    }
    if !(s.walk_speed > 0.0 && s.run_speed > s.walk_speed) {
        err("settings", "run_speed must be greater than walk_speed (> 0)".into());
    }
    if !range_ok(s.footstep_volume, 0.0, 1.0) {
        err("settings", "footstep_volume must be [low, high] within 0..1".into());
    }
    if !(s.impact_min_speed >= 0.0 && s.impact_max_speed > s.impact_min_speed) {
        err("settings", "impact_max_speed must be greater than impact_min_speed (≥ 0)".into());
    }
    if !(s.impact_heavy_speed >= s.impact_min_speed && s.impact_heavy_speed <= s.impact_max_speed) {
        err("settings", "impact_heavy_speed must lie between impact_min_speed and impact_max_speed".into());
    }
    if s.max_voices == 0 || s.max_voices > 64 {
        err("settings", "max_voices must be 1..64".into());
    }
    if !(0.0..=60.0).contains(&s.occlusion_rate_hz) {
        err("settings", "occlusion_rate_hz must be 0..60 (0 turns occlusion off)".into());
    }
    if !(100.0..=22000.0).contains(&s.occlusion_cutoff_hz) {
        err("settings", "occlusion_cutoff_hz must be 100..22000".into());
    }
    if !(0.0..=1.0).contains(&s.occlusion_volume) {
        err("settings", "occlusion_volume must be 0..1".into());
    }
    let mut ids = BTreeSet::new();
    let mut keys: BTreeMap<(&'static str, String), String> = BTreeMap::new();
    let mut conflicts = vec![];
    for sf in &m.surfaces {
        if !valid_id(&sf.id) {
            err(&sf.id, format!("surface id `{}` must be lower_snake_case (a-z, 0-9, _), ≤ 32 chars", sf.id));
        }
        if !ids.insert(sf.id.clone()) {
            err(&sf.id, format!("duplicate surface id `{}`", sf.id));
        }
        if !range_ok(sf.volume, 0.0, 1.0) {
            err(&sf.id, "volume must be [low, high] within 0..1".into());
        }
        if !range_ok(sf.pitch, 0.25, 3.0) {
            err(&sf.id, "pitch must be [low, high] within 0.25..3".into());
        }
        for (kind, list) in [("physics material", &sf.physics_materials), ("terrain layer", &sf.terrain_layers), ("tag", &sf.tags)] {
            for k in list {
                if k.trim().is_empty() {
                    err(&sf.id, format!("empty {kind} name"));
                    continue;
                }
                if let Some(prev) = keys.insert((kind, norm_key(k)), sf.id.clone()) {
                    if prev != sf.id {
                        conflicts.push((sf.id.clone(), format!("{kind} `{k}` is used by both `{prev}` and `{}` — the runtime would pick the first", sf.id)));
                    }
                }
            }
        }
        for (ev, set) in &sf.events {
            if let Some(v) = set.volume {
                if !range_ok(v, 0.0, 1.0) {
                    err(&sf.id, format!("{}: volume must be within 0..1", ev.name()));
                }
            }
            if let Some(p) = set.pitch {
                if !range_ok(p, 0.25, 3.0) {
                    err(&sf.id, format!("{}: pitch must be within 0.25..3", ev.name()));
                }
            }
            for c in &set.clips {
                if !c.starts_with("Assets/") {
                    err(&sf.id, format!("{}: clip `{c}` must be an imported Assets/… path (staged takes are listed by coverage, not here)", ev.name()));
                }
            }
        }
    }
    for (subject, msg) in conflicts {
        out.push(Finding { severity: Severity::Error, subject, message: msg });
    }
    if !m.surfaces.iter().any(|s| s.id == m.default_surface) {
        out.push(Finding { severity: Severity::Warning, subject: "default_surface".into(), message: format!("default_surface `{}` is not a surface id — unmatched ground plays nothing", m.default_surface) });
    }
    for sf in &m.surfaces {
        if sf.physics_materials.is_empty() && sf.terrain_layers.is_empty() && sf.tags.is_empty() {
            out.push(Finding { severity: Severity::Warning, subject: sf.id.clone(), message: "no detection keys — only a SurfaceType component or default_surface selects it".into() });
        }
    }
    out
}

// ------------------------------------------------------------------ coverage

/// File stem prefix for a cell: `SFX_Grass_Footstep`.
pub fn cell_stem(surface: &Surface, ev: SurfaceEvent) -> String {
    let name: String = if surface.name.trim().is_empty() { surface.id.clone() } else { surface.name.clone() };
    let pascal: String = name
        .split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|w| !w.is_empty())
        .map(|w| {
            let mut c = w.chars();
            match c.next() {
                Some(f) => f.to_ascii_uppercase().to_string() + &c.as_str().to_ascii_lowercase(),
                None => String::new(),
            }
        })
        .collect();
    format!("SFX_{pascal}_{}", ev.stem_token())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum CellStatus {
    Missing,
    Thin,
    Ok,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Cell {
    pub surface: String,
    pub event: SurfaceEvent,
    pub stem: String,
    /// Imported clips (explicit in the map, or discovered in Assets/ by stem).
    pub imported: Vec<String>,
    /// Takes waiting in `_Staging/` (not usable until accepted in review).
    pub staged: Vec<String>,
    pub target: usize,
    pub status: CellStatus,
}

impl Cell {
    pub fn missing(&self) -> usize {
        self.target.saturating_sub(self.imported.len() + self.staged.len())
    }
}

const AUDIO_EXT: &[&str] = &["wav", "ogg", "mp3", "aif", "aiff", "flac"];

/// Every audio file under `dir` (relative to `root`), forward slashes; capped for huge trees.
fn audio_files(root: &Path, dir: &str) -> Vec<String> {
    let base = root.join(dir);
    if !base.is_dir() {
        return vec![];
    }
    let mut out = vec![];
    for e in walkdir::WalkDir::new(&base).max_depth(8).into_iter().filter_map(|e| e.ok()) {
        if out.len() >= 20_000 {
            break;
        }
        let p = e.path();
        if !e.file_type().is_file() {
            continue;
        }
        let ext = p.extension().and_then(|x| x.to_str()).map(|x| x.to_ascii_lowercase()).unwrap_or_default();
        if !AUDIO_EXT.contains(&ext.as_str()) {
            continue;
        }
        if let Ok(rel) = p.strip_prefix(root) {
            out.push(rel.to_string_lossy().replace('\\', "/"));
        }
    }
    out.sort();
    out
}

/// `true` when `path`'s file stem is `<stem>` or `<stem>_NN` (case-insensitive).
pub fn matches_stem(path: &str, stem: &str) -> bool {
    let file = path.rsplit('/').next().unwrap_or(path);
    let s = file.rsplit_once('.').map(|(s, _)| s).unwrap_or(file).to_ascii_lowercase();
    let stem = stem.to_ascii_lowercase();
    if s == stem {
        return true;
    }
    match s.strip_prefix(&stem) {
        // `<stem>_07`, or `<stem>_07_01` (audio_generate numbers takes of a given name)
        Some(rest) => rest.strip_prefix('_').is_some_and(|n| n.split('_').all(|g| !g.is_empty() && g.chars().all(|c| c.is_ascii_digit()))),
        None => false,
    }
}

/// Next free take number for `stem` across `files` (`<stem>_NN…` → NN + 1).
pub fn next_index(files: &[String], stem: &str) -> u32 {
    let low = stem.to_ascii_lowercase();
    files
        .iter()
        .filter(|p| matches_stem(p, stem))
        .filter_map(|p| {
            let file = p.rsplit('/').next().unwrap_or(p).to_ascii_lowercase();
            let s = file.rsplit_once('.').map(|(s, _)| s.to_owned()).unwrap_or(file);
            s.strip_prefix(&low)?.strip_prefix('_')?.split('_').next()?.parse::<u32>().ok()
        })
        .max()
        .unwrap_or(0)
        + 1
}

/// Coverage for every surface × event. `assets` / `staged` are worktree-relative audio files
/// (see [`scan`]); explicit clips in the map count as imported even if discovery missed them.
pub fn coverage(m: &SurfaceAudioMap, assets: &[String], staged: &[String]) -> Vec<Cell> {
    let mut out = vec![];
    for sf in &m.surfaces {
        for ev in ALL_EVENTS {
            let stem = cell_stem(sf, ev);
            let mut imported: Vec<String> = sf.events.get(&ev).map(|c| c.clips.clone()).unwrap_or_default();
            if imported.is_empty() {
                imported = assets.iter().filter(|p| matches_stem(p, &stem)).cloned().collect();
            }
            // a staged take whose mastered copy was already imported is not "missing" twice
            let staged: Vec<String> = staged
                .iter()
                .filter(|p| matches_stem(p, &stem) && !p.contains("/raw/"))
                .filter(|p| {
                    let f = p.rsplit('/').next().unwrap_or(p);
                    !imported.iter().any(|i| i.rsplit('/').next() == Some(f))
                })
                .cloned()
                .collect();
            let target = ev.target_variations();
            let status = if imported.is_empty() && staged.is_empty() {
                CellStatus::Missing
            } else if imported.len() + staged.len() < target {
                CellStatus::Thin
            } else {
                CellStatus::Ok
            };
            out.push(Cell { surface: sf.id.clone(), event: ev, stem, imported, staged, target, status });
        }
    }
    out
}

/// Scan `Assets/` and `_Staging/` for audio files (for [`coverage`]).
pub fn scan(root: &Path) -> (Vec<String>, Vec<String>) {
    (audio_files(root, "Assets"), audio_files(root, "_Staging"))
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CoverageSummary {
    pub cells: usize,
    pub ok: usize,
    pub thin: usize,
    pub missing: usize,
    pub clips_needed: usize,
}

pub fn summarize(cells: &[Cell]) -> CoverageSummary {
    let mut s = CoverageSummary { cells: cells.len(), ..Default::default() };
    for c in cells {
        match c.status {
            CellStatus::Ok => s.ok += 1,
            CellStatus::Thin => s.thin += 1,
            CellStatus::Missing => s.missing += 1,
        }
        s.clips_needed += c.missing();
    }
    s
}

// ------------------------------------------------------------------ generation recipes

/// Local procedural (sfxr) recipe for a cell: preset, overrides, duration scale and kind.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SfxRecipe {
    pub preset: &'static str,
    pub params: serde_json::Value,
    pub duration_scale: f32,
}

/// Filter colour per surface: (lpfFreq, hpfFreq, extra overrides).
fn surface_tone(id: &str) -> (f32, f32, serde_json::Value) {
    use serde_json::json;
    match id {
        "grass" => (0.32, 0.06, json!({"envDecay": 0.22})),
        "gravel" => (0.62, 0.12, json!({"repeatSpeed": 0.45, "envDecay": 0.2})),
        "wood" => (0.48, 0.04, json!({"envPunch": 0.35, "envDecay": 0.16})),
        "metal" => (0.85, 0.18, json!({"lpfResonance": 0.65, "envDecay": 0.32})),
        "stone" => (0.5, 0.08, json!({"envDecay": 0.12})),
        "water" => (0.28, 0.02, json!({"vibStrength": 0.35, "vibSpeed": 0.6, "envDecay": 0.3})),
        "snow" => (0.22, 0.03, json!({"envAttack": 0.03, "envDecay": 0.26})),
        "carpet" => (0.14, 0.0, json!({"envDecay": 0.1, "soundVol": 0.35})),
        _ => (0.45, 0.06, json!({})),
    }
}

pub fn sfx_recipe(surface_id: &str, ev: SurfaceEvent) -> SfxRecipe {
    let (lpf, hpf, extra) = surface_tone(surface_id);
    let mut params = serde_json::json!({"lpfFreq": lpf, "hpfFreq": hpf});
    if let (Some(p), Some(e)) = (params.as_object_mut(), extra.as_object()) {
        for (k, v) in e {
            p.insert(k.clone(), v.clone());
        }
    }
    let (preset, duration_scale) = match ev {
        SurfaceEvent::Footstep => ("footstep", 1.0),
        SurfaceEvent::Land => ("footstep", 1.7),
        SurfaceEvent::ImpactLight => ("hit", 0.8),
        SurfaceEvent::ImpactHeavy => ("hit", 1.6),
    };
    if ev == SurfaceEvent::Land || ev == SurfaceEvent::ImpactHeavy {
        params["lpfFreq"] = serde_json::json!((lpf * 0.8).max(0.08));
    }
    SfxRecipe { preset, params, duration_scale }
}

/// ElevenLabs sound-effects prompt for a cell (one clip per call).
pub fn eleven_prompt(sf: &Surface, ev: SurfaceEvent) -> (String, f32) {
    let what = if sf.name.trim().is_empty() { sf.id.replace('_', " ") } else { sf.name.to_ascii_lowercase() };
    match ev {
        SurfaceEvent::Footstep => (format!("a single footstep on {what}, one step only, close microphone, dry, no reverb, no music"), 0.6),
        SurfaceEvent::Land => (format!("a person landing from a jump onto {what}, one impact, close microphone, dry, no reverb"), 0.9),
        SurfaceEvent::ImpactLight => (format!("a small object dropping onto {what}, single light impact, dry, no reverb"), 0.6),
        SurfaceEvent::ImpactHeavy => (format!("a heavy crate slamming onto {what}, single heavy impact, dry, no reverb"), 1.0),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum GenSource {
    /// Free local procedural (sfxr) synthesis.
    Procedural,
    /// ElevenLabs sound effects — one paid call per clip.
    Elevenlabs,
}

impl GenSource {
    pub fn parse(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "procedural" | "sfx" | "local" => Some(GenSource::Procedural),
            "elevenlabs" | "eleven" | "ai" => Some(GenSource::Elevenlabs),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GenJob {
    pub surface: String,
    pub event: SurfaceEvent,
    pub stem: String,
    pub count: usize,
}

/// Jobs that fill every missing variation (optionally filtered to surfaces / events).
pub fn generation_jobs(cells: &[Cell], surfaces: &[String], events: &[SurfaceEvent], per_cell: Option<usize>) -> Vec<GenJob> {
    cells
        .iter()
        .filter(|c| surfaces.is_empty() || surfaces.contains(&c.surface))
        .filter(|c| events.is_empty() || events.contains(&c.event))
        .filter_map(|c| {
            let n = per_cell.map(|n| n.min(32)).unwrap_or_else(|| c.missing());
            (n > 0).then(|| GenJob { surface: c.surface.clone(), event: c.event, stem: c.stem.clone(), count: n })
        })
        .collect()
}

/// Free local takes for a job: sfxr synthesis (`raw_dir/<stem>_NN.wav`, numbered from `start`)
/// mastered as SFX into `out_dir/<stem>_NN.wav`. Deterministic per (stem, seed, take).
pub fn generate_procedural(job: &GenJob, start: u32, seed: u64, raw_dir: &Path, out_dir: &Path) -> Result<Vec<studio_media::audio::MasterReport>> {
    use studio_media::{audio, sfx};
    let recipe = sfx_recipe(&job.surface, job.event);
    let preset = sfx::Preset::parse(recipe.preset).context("unknown sfx preset")?;
    std::fs::create_dir_all(raw_dir)?;
    std::fs::create_dir_all(out_dir)?;
    let mut h: u64 = seed ^ 0xcbf2_9ce4_8422_2325;
    for b in job.stem.bytes() {
        h = (h ^ b as u64).wrapping_mul(0x0100_0000_01b3);
    }
    let opts = sfx::GenerateOptions { preset, variations: 1, seed: h, name: job.stem.clone(), duration_scale: recipe.duration_scale, overrides: Some(recipe.params.clone()) };
    let mut out = vec![];
    for k in 0..job.count as u32 {
        let n = start + k;
        let (samples, _, _) = sfx::render(&opts, n)?;
        let raw = raw_dir.join(format!("{}_{n:02}.wav", job.stem));
        audio::write_wav(&audio::PcmBuffer { sample_rate: sfx::SAMPLE_RATE, channels: 1, samples }, &raw, 16)?;
        let mut mo = audio::MasterOptions::new(audio::AudioKind::Sfx, out_dir);
        mo.output = audio::OutputFormat::Wav;
        mo.pad_ms = 5;
        out.push(audio::master(&raw, &mo)?);
    }
    Ok(out)
}

/// An audio-sound agent task that fills the gaps with paid ElevenLabs takes, capped at
/// `max_clips` (the app confirms the cost before starting it). `None` when nothing is missing.
pub fn agent_task(cells: &[Cell], max_clips: usize) -> Option<(String, crate::blueprint::FeatureBlueprint)> {
    use crate::blueprint::{Architecture, BlueprintTask, FeatureBlueprint, ScopeEstimate, QUICK_EDIT_TASK};
    let jobs = generation_jobs(cells, &[], &[], None);
    if jobs.is_empty() {
        return None;
    }
    let total: usize = jobs.iter().map(|j| j.count).sum();
    let take = total.min(max_clips.max(1));
    let list: Vec<String> = jobs.iter().take(24).map(|j| format!("{} {} ×{}", j.surface, j.event.name(), j.count)).collect();
    let prompt = format!(
        "Fill the surface-audio gaps in {MAP_REL} with ElevenLabs sound effects (the user approved at most {take} paid takes). Missing: {}{}. Steps: surface_audio_map {{action: plan, source: elevenlabs}} for the cells you fill first (footsteps first, then land, then impacts), then generate with maxClips ≤ {take}; listen to/inspect each take, regenerate nothing beyond the budget, and submit every take with submit_for_review. Do not change code or scenes.",
        list.join(", "),
        if jobs.len() > 24 { ", …" } else { "" }
    );
    let bp = FeatureBlueprint {
        title: format!("Surface audio takes ({take})"),
        summary: prompt.clone(),
        activated_agents: vec![crate::Role::AudioSound],
        architecture: Architecture { modules: vec![], event_channels: vec![], save_data_impact: "none".into(), integration_points: vec![] },
        assets: vec![],
        test_plan: vec![],
        tasks: vec![BlueprintTask { contract: Default::default(), id: QUICK_EDIT_TASK.into(), role: crate::Role::AudioSound, title: format!("Generate {take} surface audio take(s)"), detail: prompt.clone(), deps: vec![], produces_assets: vec![], consumes_assets: vec![], persona: None }],
        risks: vec![],
        scope: ScopeEstimate { scripts: 0, models: 0, animations: 0, ui_screens: 0, sfx: take as u32 },
        critique: vec![],
        constraints: vec![format!("At most {take} paid ElevenLabs calls; audio files only")],
        alternatives: vec![],
        gdd_sections: vec![],
    };
    Some((prompt, bp))
}

// ------------------------------------------------------------------ runtime mirrors

/// Footstep volume multiplier at `speed` (m/s): linear walk→run, quieter when sneaking.
pub fn footstep_volume(speed: f32, s: &Settings) -> f32 {
    let [lo, hi] = s.footstep_volume;
    if speed <= 0.0 {
        return 0.0;
    }
    if speed < s.walk_speed {
        return lo * (speed / s.walk_speed).clamp(0.3, 1.0);
    }
    let t = ((speed - s.walk_speed) / (s.run_speed - s.walk_speed)).clamp(0.0, 1.0);
    lo + (hi - lo) * t
}

/// Impact volume (0..1), pitch multiplier and heavy flag for a relative collision speed.
/// Below `impact_min_speed` there is no sound (`None`).
pub fn impact_response(rel_speed: f32, s: &Settings) -> Option<(f32, f32, bool)> {
    if !rel_speed.is_finite() || rel_speed < s.impact_min_speed {
        return None;
    }
    let t = ((rel_speed - s.impact_min_speed) / (s.impact_max_speed - s.impact_min_speed)).clamp(0.0, 1.0);
    // perceptual: quieter hits fall off faster than a linear ramp would
    let volume = t.sqrt().clamp(0.05, 1.0);
    let pitch = 1.06 - 0.12 * t;
    Some((volume, pitch, rel_speed >= s.impact_heavy_speed))
}

/// No-repeat variation picker — the exact algorithm of the kit's `NoRepeatPicker` (xorshift32).
#[derive(Debug, Clone)]
pub struct NoRepeatPicker {
    state: u32,
    last: Option<usize>,
}

impl NoRepeatPicker {
    pub fn new(seed: u32) -> Self {
        Self { state: if seed == 0 { 0x9E37_79B9 } else { seed }, last: None }
    }

    fn next_u32(&mut self) -> u32 {
        let mut x = self.state;
        x ^= x << 13;
        x ^= x >> 17;
        x ^= x << 5;
        self.state = x;
        x
    }

    /// Index in `0..n`; never the same index twice in a row when `n > 1`.
    pub fn pick(&mut self, n: usize) -> usize {
        if n == 0 {
            return 0;
        }
        if n == 1 {
            self.last = Some(0);
            return 0;
        }
        let i = match self.last {
            Some(l) if l < n => {
                let r = (self.next_u32() % (n as u32 - 1)) as usize;
                if r >= l { r + 1 } else { r }
            }
            _ => (self.next_u32() % n as u32) as usize,
        };
        self.last = Some(i);
        i
    }
}

// ------------------------------------------------------------------ build plan

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PlanEvent {
    pub kind: String,
    pub clips: Vec<usize>,
    pub volume: [f32; 2],
    pub pitch: [f32; 2],
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PlanSurface {
    pub id: String,
    pub name: String,
    pub physics_materials: Vec<String>,
    pub terrain_layers: Vec<String>,
    pub tags: Vec<String>,
    pub events: Vec<PlanEvent>,
}

/// What the bridge's `surface_audio_build` applies (clips are referenced by index into `clips`).
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BuildPlan {
    pub asset: String,
    pub clips: Vec<String>,
    pub definition: Definition,
    /// Cells without any imported clip (they stay silent until clips are accepted).
    pub silent: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Definition {
    pub default_surface: String,
    /// The map's settings with camelCase keys (the kit's JsonUtility DTO field names).
    pub settings: serde_json::Value,
    pub surfaces: Vec<PlanSurface>,
}

/// `snake_case` object keys → `camelCase` (one level deep, which is all [`Settings`] has).
fn camel_keys(v: serde_json::Value) -> serde_json::Value {
    match v {
        serde_json::Value::Object(o) => serde_json::Value::Object(
            o.into_iter()
                .map(|(k, v)| {
                    let mut out = String::new();
                    let mut up = false;
                    for c in k.chars() {
                        if c == '_' {
                            up = true;
                        } else if up {
                            out.push(c.to_ascii_uppercase());
                            up = false;
                        } else {
                            out.push(c);
                        }
                    }
                    (out, v)
                })
                .collect(),
        ),
        other => other,
    }
}

/// Resolve the map + coverage (imported clips only) into a bridge plan.
pub fn build_plan(m: &SurfaceAudioMap, cells: &[Cell]) -> Result<BuildPlan> {
    let errs: Vec<String> = validate(m).into_iter().filter(|f| f.severity == Severity::Error).map(|f| format!("{}: {}", f.subject, f.message)).collect();
    if !errs.is_empty() {
        bail!("fix the map first:\n- {}", errs.join("\n- "));
    }
    let mut clips: Vec<String> = vec![];
    let mut index = |p: &str| -> usize {
        match clips.iter().position(|c| c == p) {
            Some(i) => i,
            None => {
                clips.push(p.to_owned());
                clips.len() - 1
            }
        }
    };
    let mut silent = vec![];
    let mut surfaces = vec![];
    for sf in &m.surfaces {
        let mut events = vec![];
        for ev in ALL_EVENTS {
            let cell = cells.iter().find(|c| c.surface == sf.id && c.event == ev);
            let imported = cell.map(|c| c.imported.clone()).unwrap_or_default();
            if imported.is_empty() {
                silent.push(format!("{}/{}", sf.id, ev.name()));
            }
            let set = sf.events.get(&ev);
            events.push(PlanEvent {
                kind: ev.name().into(),
                clips: imported.iter().map(|p| index(p)).collect(),
                volume: set.and_then(|s| s.volume).unwrap_or(sf.volume),
                pitch: set.and_then(|s| s.pitch).unwrap_or(sf.pitch),
            });
        }
        surfaces.push(PlanSurface {
            id: sf.id.clone(),
            name: sf.name.clone(),
            physics_materials: sf.physics_materials.iter().map(|k| norm_key(k)).collect(),
            terrain_layers: sf.terrain_layers.iter().map(|k| norm_key(k)).collect(),
            tags: sf.tags.clone(),
            events,
        });
    }
    Ok(BuildPlan { asset: m.asset.clone(), clips, definition: Definition { default_surface: m.default_surface.clone(), settings: camel_keys(serde_json::to_value(&m.settings)?), surfaces }, silent })
}

// ------------------------------------------------------------------ reverb zones

/// A room for reverb placement (world units, Y up).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RoomBounds {
    pub name: String,
    pub center: [f32; 3],
    pub size: [f32; 3],
    /// stone | wood | metal | carpet | tile | concrete | outdoor | cave | water
    #[serde(default)]
    pub material: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReverbZone {
    pub name: String,
    pub position: [f32; 3],
    /// UnityEngine.AudioReverbPreset name.
    pub preset: String,
    pub min_distance: f32,
    pub max_distance: f32,
}

/// Unity `AudioReverbPreset` names this module emits.
pub const REVERB_PRESETS: &[&str] = &[
    "Room", "Bathroom", "Livingroom", "Stoneroom", "Auditorium", "Concerthall", "Cave", "Arena", "Hangar", "CarpetedHallway", "Hallway", "StoneCorridor", "Alley", "Forest", "Plain", "Underwater", "Generic",
];

/// Preset for a room by its largest horizontal extent, shape and material.
pub fn reverb_preset(size: [f32; 3], material: &str) -> &'static str {
    let mat = material.trim().to_ascii_lowercase();
    let (a, b) = (size[0].max(size[2]), size[0].min(size[2]).max(0.01));
    let corridor = a / b >= 3.0 && b < 6.0;
    match mat.as_str() {
        "outdoor" | "grass" | "forest" => return if a > 60.0 { "Plain" } else { "Forest" },
        "water" | "underwater" => return "Underwater",
        "cave" => return "Cave",
        _ => {}
    }
    if corridor {
        return match mat.as_str() {
            "carpet" => "CarpetedHallway",
            "stone" | "concrete" | "tile" => "StoneCorridor",
            _ => "Hallway",
        };
    }
    match (a, mat.as_str()) {
        (x, "tile") if x < 6.0 => "Bathroom",
        (x, "carpet" | "wood") if x < 12.0 => "Livingroom",
        (x, "stone" | "concrete") if x < 12.0 => "Stoneroom",
        (x, _) if x < 6.0 => "Room",
        (x, "metal") if x < 40.0 => "Hangar",
        (x, _) if x < 30.0 => "Auditorium",
        (_, "stone" | "concrete") => "Arena",
        _ => "Concerthall",
    }
}

/// Zones for rooms: centred, min distance = half the narrow extent (full effect inside),
/// max distance = half the diagonal + 2 m (fades out past the walls).
pub fn reverb_plan(rooms: &[RoomBounds]) -> Result<Vec<ReverbZone>> {
    let mut out = vec![];
    for r in rooms {
        if r.size.iter().any(|v| !v.is_finite() || *v <= 0.0) || r.center.iter().any(|v| !v.is_finite()) {
            bail!("room `{}`: size must be positive and center finite", r.name);
        }
        let narrow = r.size[0].min(r.size[2]);
        let diag = (r.size[0] * r.size[0] + r.size[2] * r.size[2]).sqrt();
        let min_d = (narrow * 0.5).max(0.5);
        let max_d = (diag * 0.5 + 2.0).max(min_d + 1.0);
        out.push(ReverbZone { name: if r.name.is_empty() { format!("Room{}", out.len() + 1) } else { r.name.clone() }, position: r.center, preset: reverb_preset(r.size, &r.material).into(), min_distance: round2(min_d), max_distance: round2(max_d) });
    }
    Ok(out)
}

fn round2(v: f32) -> f32 {
    (v * 100.0).round() / 100.0
}

/// Room bounds from a levelgen layout, using `level_build`'s grid→world mapping
/// (cell (x, y) centre = ((x + ½)·cs, level·step, (H − 1 − y + ½)·cs)).
pub fn rooms_from_layout(layout: &crate::levelgen::Layout, cell_size: f32, room_height: f32, material: &str) -> Vec<RoomBounds> {
    let h = layout.height as f32;
    layout
        .rooms
        .iter()
        .map(|r| {
            let cx = (r.x as f32 + r.w as f32 / 2.0) * cell_size;
            let cz = (h - r.y as f32 - r.h as f32 / 2.0) * cell_size;
            let base = r.level.unwrap_or(0) as f32 * room_height;
            RoomBounds {
                name: format!("Room{}_{:?}", r.id, r.role).replace(' ', ""),
                center: [round2(cx), round2(base + room_height / 2.0), round2(cz)],
                size: [r.w as f32 * cell_size, room_height, r.h as f32 * cell_size],
                material: material.into(),
            }
        })
        .collect()
}

// ------------------------------------------------------------------ studio

fn bridge_for(s: &crate::engine::Studio) -> crate::unity::UnityBridge {
    let cfg = s.config();
    let mut b = crate::unity::UnityBridge::new(&s.paths.root, cfg.unity.editor_path.clone());
    b.eval_cli = cfg.unity.eval_cli.clone();
    b
}

fn studio_opts(secs: u64) -> crate::unity::CallOptions {
    crate::unity::CallOptions { timeout: std::time::Duration::from_secs(secs), role: "studio".into(), allow_batch: false }
}

impl crate::engine::Studio {
    /// The project's map (or the 8-surface default) with its coverage matrix.
    pub fn surface_audio_state(&self) -> (SurfaceAudioMap, bool, Vec<Cell>) {
        let root = &self.paths.root;
        let (map, exists) = match load(root) {
            Ok(Some(m)) => (m, true),
            _ => (default_map(), false),
        };
        let (assets, staged) = scan(root);
        let cells = coverage(&map, &assets, &staged);
        (map, exists, cells)
    }

    /// Create/update the SurfaceAudioMap asset in the open Editor.
    pub async fn surface_audio_build(&self) -> Result<serde_json::Value> {
        let (map, _, cells) = self.surface_audio_state();
        let plan = build_plan(&map, &cells)?;
        let b = bridge_for(self);
        if !b.is_online() {
            bail!("open the project in Unity first — the map asset is built in the Editor");
        }
        let r = b.call("surface_audio_build", serde_json::to_value(&plan)?, &studio_opts(120)).await?.into_result()?;
        self.log(crate::events::Level::Info, "surface-audio", format!("built {} ({} clips, {} silent cells)", plan.asset, plan.clips.len(), plan.silent.len()));
        Ok(r)
    }

    /// Place AudioReverbZones for `rooms` in the open scene (replaces the previous set).
    pub async fn reverb_zones_build(&self, rooms: &[RoomBounds], root_name: &str) -> Result<serde_json::Value> {
        let zones = reverb_plan(rooms)?;
        let b = bridge_for(self);
        if !b.is_online() {
            bail!("open the project in Unity first — reverb zones are placed in the open scene");
        }
        let r = b.call("reverb_zones_build", serde_json::json!({"zones": zones, "rootName": root_name}), &studio_opts(60)).await?.into_result()?;
        self.log(crate::events::Level::Info, "surface-audio", format!("placed {} reverb zone(s)", zones.len()));
        Ok(r)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_map_round_trips_and_is_valid() {
        let m = default_map();
        let errs: Vec<_> = validate(&m).into_iter().filter(|f| f.severity == Severity::Error).collect();
        assert!(errs.is_empty(), "{errs:?}");
        let t = to_toml(&m).unwrap();
        assert!(t.contains("[[surface]]") && t.contains("id = \"gravel\""));
        assert_eq!(parse(&t).unwrap(), m);
        assert!(parse("version = 1\nbogus = 2\n").is_err(), "unknown keys are rejected");
    }

    #[test]
    fn validation_catches_conflicts_and_ranges() {
        let mut m = default_map();
        m.surfaces[1].physics_materials.push("grass".into()); // same as Grass (case-insensitive)
        m.surfaces[2].volume = [0.9, 0.5];
        m.surfaces[3].id = "Metal Floor".into();
        m.settings.impact_heavy_speed = 50.0;
        m.surfaces[0].events.get_mut(&SurfaceEvent::Footstep).unwrap().clips = vec!["_Staging/i/audio/a.wav".into()];
        m.default_surface = "lava".into();
        let f = validate(&m);
        let msg = |s: &str| f.iter().any(|x| x.message.contains(s));
        assert!(msg("is used by both `grass` and `gravel`"));
        assert!(msg("volume must be [low, high]"));
        assert!(msg("lower_snake_case"));
        assert!(msg("impact_heavy_speed"));
        assert!(msg("must be an imported Assets/"));
        assert!(f.iter().any(|x| x.severity == Severity::Warning && x.subject == "default_surface"));
        let root = tempfile::tempdir().unwrap();
        assert!(save(root.path(), &m).is_err(), "maps with errors are not saved");
        assert_eq!(save(root.path(), &default_map()).unwrap(), MAP_REL);
        assert_eq!(load(root.path()).unwrap().unwrap(), default_map());
    }

    #[test]
    fn coverage_matrix_counts_imported_and_staged() {
        let m = default_map();
        let assets = vec![
            "Assets/_Project/Audio/Surfaces/SFX_Grass_Footstep_01.wav".to_string(),
            "Assets/_Project/Audio/Surfaces/SFX_Grass_Footstep_02.wav".into(),
            "Assets/_Project/Audio/Surfaces/SFX_Grass_Footstep_03.ogg".into(),
            "Assets/_Project/Audio/Surfaces/sfx_grass_footstep_04.WAV".into(), // case-insensitive
            "Assets/_Project/Audio/Surfaces/SFX_Grass_Footsteps_01.wav".into(), // different stem
            "Assets/_Project/Audio/Surfaces/SFX_Wood_Land.wav".into(),
            "Assets/_Project/Audio/Surfaces/SFX_Wood_Land_01.wav".into(),
            "Assets/_Project/Audio/Surfaces/SFX_Wood_Land_02.wav".into(),
        ];
        let staged = vec![
            "_Staging/i1/audio/SFX_Grass_Footstep_05.wav".to_string(),
            "_Staging/i1/audio/raw/SFX_Grass_Footstep_06.wav".into(), // raw takes do not count
            "_Staging/i1/audio/SFX_Grass_Footstep_01.wav".into(),     // already imported
            "_Staging/i1/audio/SFX_Metal_ImpactHeavy_01.wav".into(),
        ];
        let cells = coverage(&m, &assets, &staged);
        assert_eq!(cells.len(), 8 * 4);
        let cell = |s: &str, e: SurfaceEvent| cells.iter().find(|c| c.surface == s && c.event == e).unwrap();
        let g = cell("grass", SurfaceEvent::Footstep);
        assert_eq!((g.imported.len(), g.staged.len(), g.status, g.missing()), (4, 1, CellStatus::Thin, 1));
        assert_eq!(cell("wood", SurfaceEvent::Land).status, CellStatus::Ok);
        let mh = cell("metal", SurfaceEvent::ImpactHeavy);
        assert_eq!((mh.imported.len(), mh.staged.len(), mh.status), (0, 1, CellStatus::Thin));
        assert_eq!(cell("snow", SurfaceEvent::Land).status, CellStatus::Missing);
        let s = summarize(&cells);
        assert_eq!((s.ok, s.thin), (1, 2));
        assert_eq!(s.missing, 32 - 3);
        // grass footstep 1 + metal heavy 2 + 7 other footstep cells × 6 + 22 empty 3-take cells × 3
        assert_eq!(s.clips_needed, 1 + 2 + 7 * 6 + (8 * 3 - 2) * 3);
        // explicit clips win over discovery
        let mut m2 = m.clone();
        m2.surfaces[0].events.get_mut(&SurfaceEvent::Footstep).unwrap().clips = vec!["Assets/Custom/step.wav".into()];
        let c2 = coverage(&m2, &assets, &[]);
        assert_eq!(c2[0].imported, vec!["Assets/Custom/step.wav".to_string()]);
        // jobs fill the gaps, filtered
        let jobs = generation_jobs(&cells, &["grass".into()], &[SurfaceEvent::Footstep], None);
        assert_eq!(jobs, vec![GenJob { surface: "grass".into(), event: SurfaceEvent::Footstep, stem: "SFX_Grass_Footstep".into(), count: 1 }]);
        assert_eq!(generation_jobs(&cells, &[], &[], None).iter().map(|j| j.count).sum::<usize>(), s.clips_needed);
        assert_eq!(generation_jobs(&cells, &["wood".into()], &[], Some(2)).len(), 4);
        // the app's agent task is capped by the approved budget
        let (prompt, bp) = agent_task(&cells, 10).unwrap();
        assert!(prompt.contains("at most 10 paid takes") && prompt.contains("maxClips ≤ 10"));
        assert_eq!(bp.tasks[0].role, crate::Role::AudioSound);
        assert_eq!(bp.scope.sfx, 10);
        let full: Vec<Cell> = cells.iter().map(|c| Cell { imported: vec!["Assets/x.wav".into(); c.target], ..c.clone() }).collect();
        assert!(agent_task(&full, 10).is_none(), "nothing missing → no task");
    }

    #[test]
    fn stems_and_matching() {
        let mut s = Surface { id: "stone_floor".into(), name: "stone floor".into(), ..Default::default() };
        assert_eq!(cell_stem(&s, SurfaceEvent::ImpactLight), "SFX_StoneFloor_ImpactLight");
        s.name.clear();
        assert_eq!(cell_stem(&s, SurfaceEvent::Land), "SFX_StoneFloor_Land");
        assert!(matches_stem("a/b/SFX_X_Land_12.wav", "SFX_X_Land"));
        assert!(matches_stem("SFX_X_Land.ogg", "SFX_X_Land"));
        assert!(!matches_stem("SFX_X_Landing_01.wav", "SFX_X_Land"));
        assert!(!matches_stem("SFX_X_Land_a.wav", "SFX_X_Land"));
        assert!(matches_stem("SFX_X_Land_07_01.wav", "SFX_X_Land"));
        assert!(!matches_stem("SFX_X_Land_07_.wav", "SFX_X_Land"));
        let files = vec!["Assets/A/SFX_X_Land_03.wav".to_string(), "_Staging/i/audio/SFX_X_Land_07_01.wav".into(), "Assets/A/SFX_Y_Land_09.wav".into()];
        assert_eq!(next_index(&files, "SFX_X_Land"), 8);
        assert_eq!(next_index(&files, "SFX_Z_Land"), 1);
    }

    #[test]
    fn picker_never_repeats_and_covers_all() {
        let mut p = NoRepeatPicker::new(12345);
        let mut counts = [0usize; 6];
        let mut last = usize::MAX;
        for _ in 0..6000 {
            let i = p.pick(6);
            assert!(i < 6);
            assert_ne!(i, last, "no immediate repeats");
            counts[i] += 1;
            last = i;
        }
        for c in counts {
            assert!((800..1200).contains(&c), "roughly uniform: {counts:?}");
        }
        let mut one = NoRepeatPicker::new(1);
        assert_eq!((one.pick(1), one.pick(1), one.pick(0)), (0, 0, 0));
        // deterministic per seed (the C# kit uses the same xorshift32 + mapping)
        let a: Vec<usize> = { let mut q = NoRepeatPicker::new(7); (0..8).map(|_| q.pick(4)).collect() };
        let b: Vec<usize> = { let mut q = NoRepeatPicker::new(7); (0..8).map(|_| q.pick(4)).collect() };
        assert_eq!(a, b);
        // seed 0 is remapped (xorshift would be stuck at 0)
        let mut z = NoRepeatPicker::new(0);
        assert!((0..20).map(|_| z.pick(5)).collect::<BTreeSet<_>>().len() > 1);
    }

    #[test]
    fn curves() {
        let s = Settings::default();
        assert_eq!(footstep_volume(0.0, &s), 0.0);
        assert!((footstep_volume(s.walk_speed, &s) - s.footstep_volume[0]).abs() < 1e-6);
        assert!((footstep_volume(s.run_speed, &s) - 1.0).abs() < 1e-6);
        assert!((footstep_volume(100.0, &s) - 1.0).abs() < 1e-6, "clamped");
        assert!(footstep_volume(0.5, &s) < footstep_volume(1.5, &s));
        assert!((footstep_volume(0.1, &s) - s.footstep_volume[0] * 0.3).abs() < 1e-6, "sneaking floor");
        assert_eq!(impact_response(0.2, &s), None);
        assert_eq!(impact_response(f32::NAN, &s), None);
        let (v_lo, p_lo, h_lo) = impact_response(1.0, &s).unwrap();
        let (v_hi, p_hi, h_hi) = impact_response(12.0, &s).unwrap();
        assert!(v_lo < v_hi && (v_hi - 1.0).abs() < 1e-6 && v_lo >= 0.05);
        assert!(p_lo > p_hi, "harder hits sound lower");
        assert!(!h_lo && h_hi);
        assert!(impact_response(6.0, &s).unwrap().2, "heavy at the threshold");
        let mut prev = 0.0;
        for i in 0..50 {
            let v = impact_response(0.6 + i as f32 * 0.25, &s).unwrap().0;
            assert!(v >= prev, "monotonic");
            prev = v;
        }
    }

    #[test]
    fn procedural_takes_are_numbered_mastered_and_distinct() {
        let dir = tempfile::tempdir().unwrap();
        let job = GenJob { surface: "gravel".into(), event: SurfaceEvent::Footstep, stem: "SFX_Gravel_Footstep".into(), count: 3 };
        let reps = generate_procedural(&job, 4, 7, &dir.path().join("raw"), &dir.path().join("out")).unwrap();
        assert_eq!(reps.len(), 3);
        let names: Vec<String> = reps.iter().map(|r| r.output.file_name().unwrap().to_string_lossy().into_owned()).collect();
        assert_eq!(names, vec!["SFX_Gravel_Footstep_04.wav", "SFX_Gravel_Footstep_05.wav", "SFX_Gravel_Footstep_06.wav"]);
        for r in &reps {
            assert!(r.output.is_file() && r.after.duration_s > 0.02, "{r:?}");
        }
        let a = std::fs::read(&reps[0].output).unwrap();
        let b = std::fs::read(&reps[1].output).unwrap();
        assert_ne!(a, b, "variations differ");
        let again = generate_procedural(&GenJob { count: 1, ..job }, 4, 7, &dir.path().join("raw2"), &dir.path().join("out2")).unwrap();
        assert_eq!(std::fs::read(&again[0].output).unwrap(), a, "deterministic per seed and take");
    }

    #[test]
    fn recipes_use_known_sfx_parameters() {
        for sf in default_map().surfaces {
            for ev in ALL_EVENTS {
                let r = sfx_recipe(&sf.id, ev);
                assert!(["footstep", "hit"].contains(&r.preset));
                assert!(r.duration_scale > 0.25 && r.duration_scale < 4.0);
                for k in r.params.as_object().unwrap().keys() {
                    assert!(["lpfFreq", "hpfFreq", "envDecay", "repeatSpeed", "envPunch", "lpfResonance", "vibStrength", "vibSpeed", "envAttack", "soundVol"].contains(&k.as_str()), "{k}");
                }
                let (p, d) = eleven_prompt(&sf, ev);
                assert!(p.contains(&sf.name.to_ascii_lowercase()) && d > 0.4);
            }
        }
        assert_eq!(GenSource::parse("ElevenLabs"), Some(GenSource::Elevenlabs));
        assert_eq!(GenSource::parse("local"), Some(GenSource::Procedural));
        assert_eq!(SurfaceEvent::parse("impact-heavy"), Some(SurfaceEvent::ImpactHeavy));
    }

    #[test]
    fn build_plan_indexes_clips_and_reports_silence() {
        let m = default_map();
        let assets = vec!["Assets/A/SFX_Grass_Footstep_01.wav".to_string(), "Assets/A/SFX_Grass_Footstep_02.wav".into(), "Assets/A/SFX_Wood_Land_01.wav".into()];
        let cells = coverage(&m, &assets, &[]);
        let p = build_plan(&m, &cells).unwrap();
        assert_eq!(p.clips, assets);
        let grass = &p.definition.surfaces[0];
        assert_eq!(grass.events[0].clips, vec![0, 1]);
        assert_eq!(grass.events[0].volume, [0.7, 0.9]);
        assert_eq!(grass.physics_materials, vec!["grass".to_string()]);
        assert_eq!(p.definition.surfaces[2].events[1].clips, vec![2]);
        assert_eq!(p.silent.len(), 32 - 2);
        let v = serde_json::to_value(&p).unwrap();
        assert_eq!(v["definition"]["settings"]["impactHeavySpeed"], serde_json::json!(6.0));
        assert_eq!(v["definition"]["surfaces"][0]["physicsMaterials"][0], "grass");
        let mut bad = m.clone();
        bad.asset = "SurfaceAudio.asset".into();
        assert!(build_plan(&bad, &cells).is_err());
    }

    #[test]
    fn reverb_presets_and_plan() {
        assert_eq!(reverb_preset([4.0, 3.0, 4.0], "tile"), "Bathroom");
        assert_eq!(reverb_preset([8.0, 3.0, 6.0], "carpet"), "Livingroom");
        assert_eq!(reverb_preset([10.0, 3.0, 8.0], "stone"), "Stoneroom");
        assert_eq!(reverb_preset([20.0, 3.0, 3.0], "stone"), "StoneCorridor");
        assert_eq!(reverb_preset([20.0, 3.0, 3.0], "carpet"), "CarpetedHallway");
        assert_eq!(reverb_preset([20.0, 3.0, 3.0], ""), "Hallway");
        assert_eq!(reverb_preset([30.0, 10.0, 25.0], "metal"), "Hangar");
        assert_eq!(reverb_preset([20.0, 6.0, 18.0], "wood"), "Auditorium");
        assert_eq!(reverb_preset([50.0, 15.0, 45.0], "stone"), "Arena");
        assert_eq!(reverb_preset([50.0, 15.0, 45.0], "wood"), "Concerthall");
        assert_eq!(reverb_preset([5.0, 3.0, 5.0], "cave"), "Cave");
        assert_eq!(reverb_preset([100.0, 3.0, 100.0], "outdoor"), "Plain");
        assert_eq!(reverb_preset([4.0, 3.0, 4.0], ""), "Room");
        for s in [[4.0, 3.0, 4.0], [20.0, 3.0, 3.0], [50.0, 3.0, 40.0]] {
            for m in ["", "stone", "carpet", "metal", "tile", "wood", "outdoor", "water", "cave"] {
                assert!(REVERB_PRESETS.contains(&reverb_preset(s, m)), "{s:?} {m}");
            }
        }
        let z = reverb_plan(&[RoomBounds { name: "Hall".into(), center: [10.0, 1.5, 4.0], size: [12.0, 3.0, 8.0], material: "stone".into() }]).unwrap();
        assert_eq!(z[0].min_distance, 4.0);
        assert!((z[0].max_distance - (7.21 + 2.0)).abs() < 0.02, "{}", z[0].max_distance);
        assert!(z[0].max_distance > z[0].min_distance);
        assert!(reverb_plan(&[RoomBounds { name: "x".into(), center: [0.0; 3], size: [0.0, 1.0, 1.0], material: String::new() }]).is_err());
    }

    #[test]
    fn rooms_follow_level_build_world_mapping() {
        use crate::levelgen::{GenParams, Room, RoomRole};
        let p: GenParams = serde_json::from_value(serde_json::json!({"kind": "bsp", "width": 20, "height": 12, "seed": 1})).unwrap();
        let mut layout = crate::levelgen::generate(&p).unwrap();
        layout.rooms = vec![Room { id: 0, x: 2, y: 1, w: 4, h: 2, role: RoomRole::Start, order: Some(0), difficulty: 0.0, level: None }];
        assert_eq!((layout.width, layout.height), (20, 12));
        let r = rooms_from_layout(&layout, 2.0, 3.0, "stone");
        // x: (2 + 4/2)·2 = 8; z: (12 − 1 − 2/2)·2 = 20
        assert_eq!(r[0].center, [8.0, 1.5, 20.0]);
        assert_eq!(r[0].size, [8.0, 3.0, 4.0]);
        assert_eq!((r[0].material.as_str(), r[0].name.as_str()), ("stone", "Room0_Start"));
        let z = reverb_plan(&r).unwrap();
        assert_eq!(z[0].preset, "Stoneroom");
    }
}
