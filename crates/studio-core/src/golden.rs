//! Golden-image screenshot regression tests.
//!
//! `Tests/Golden/golden.toml` names scenes, camera views and resolutions; committed baselines
//! live at `Tests/Golden/<scene key>/<view>@<W>x<H>.png`. The bridge command `golden_capture`
//! renders each view deterministically (fixed seed, no MSAA/post AA/dithering, motion blur and
//! film grain off, warm-up renders; Edit Mode, or Play Mode after warm-up frames) and
//! [`studio_media::golden`] compares captures with baselines (CIE76 ΔE per pixel, SSIM, 1-px
//! anti-aliasing allowance, ignore masks, heat-map).
//!
//! **Merge gate.** When a feature's diff touches scenes, prefabs, materials, shaders, lighting or
//! render settings, the studio captures in the feature's integration worktree and compares with
//! the baselines on *your* branch. A changed view blocks the merge (or only warns —
//! `[gate] mode`) until you **Accept** it on the Golden tests tab — that commits the capture as
//! the new baseline on the feature branch and records its SHA-256, so a re-run passes — or
//! **Reject** it (a backlog bug with before/after/diff). Agents cannot slip a baseline in: a
//! baseline the feature changed itself only counts after you approved exactly that image.
//!
//! Runs (captures, baselines, heat-maps, `run.json`) are kept under `.gamedev-studio/golden/`.

use crate::engine::Studio;
use crate::events::Level;
use crate::forge::MergeReport;
use crate::unity::{CallOptions, UnityBridge};
use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::time::Duration;
pub use studio_media::golden::{CompareOptions, GoldenDiff, MaskRect};

pub const GOLDEN_DIR: &str = "Tests/Golden";
pub const CONFIG_PATH: &str = "Tests/Golden/golden.toml";
pub const RUNS_DIR: &str = ".gamedev-studio/golden";
/// Where the bridge writes captures (inside the captured project; `Library/` is never committed).
pub const CAPTURE_DIR: &str = "Library/AgentBridge/golden";
const KEEP_RUNS: usize = 30;

// ------------------------------------------------------------------ config

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum CaptureMode {
    #[default]
    Edit,
    Play,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum GateMode {
    #[default]
    Block,
    Warn,
    Off,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Defaults {
    /// `"1280x720"` strings.
    pub resolutions: Vec<String>,
    pub mode: CaptureMode,
    pub warmup_frames: u32,
    pub seed: i32,
    /// Quality level name (`""` = the current one).
    pub quality: String,
    /// Volume override types switched off during captures.
    pub disable_effects: Vec<String>,
    /// MSAA / URP post anti-aliasing (off by default for stable edges).
    pub antialiasing: bool,
    pub post_processing: bool,
    pub delta_e: f32,
    pub max_changed_pct: f32,
    pub min_ssim: f32,
    pub aa_tolerance: bool,
    pub alpha_tolerance: u8,
}

impl Default for Defaults {
    fn default() -> Self {
        let c = CompareOptions::default();
        Self {
            resolutions: vec!["1280x720".into()],
            mode: CaptureMode::Edit,
            warmup_frames: 3,
            seed: 1234,
            quality: String::new(),
            disable_effects: vec!["MotionBlur".into(), "FilmGrain".into()],
            antialiasing: false,
            post_processing: true,
            delta_e: c.delta_e,
            max_changed_pct: c.max_changed_pct,
            min_ssim: c.min_ssim,
            aa_tolerance: c.aa_tolerance,
            alpha_tolerance: c.alpha_tolerance,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct GateConfig {
    pub mode: GateMode,
    /// A capture that could not run (Unity unavailable) also blocks.
    pub require_capture: bool,
    /// Extra globs (project-relative) that trigger the gate, e.g. `Assets/_Project/Art/**`.
    pub extra_paths: Vec<String>,
    /// Capture timeout per scene (minutes; batch mode includes the asset import).
    pub timeout_min: u32,
}

impl Default for GateConfig {
    fn default() -> Self {
        Self { mode: GateMode::Block, require_capture: false, extra_paths: vec![], timeout_min: 20 }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(deny_unknown_fields)]
pub struct ViewSpec {
    pub name: String,
    /// Hierarchy path of a scene camera to copy (settings + transform).
    #[serde(default)]
    pub camera: Option<String>,
    #[serde(default)]
    pub position: Option<[f32; 3]>,
    /// Euler angles in degrees.
    #[serde(default)]
    pub rotation: Option<[f32; 3]>,
    #[serde(default)]
    pub fov: Option<f32>,
    #[serde(default)]
    pub orthographic_size: Option<f32>,
    /// Ignore masks `[x, y, w, h]` as fractions of the image (top-left origin).
    #[serde(default)]
    pub ignore: Vec<MaskRect>,
    #[serde(default)]
    pub resolutions: Option<Vec<String>>,
    #[serde(default)]
    pub delta_e: Option<f32>,
    #[serde(default)]
    pub max_changed_pct: Option<f32>,
    #[serde(default)]
    pub min_ssim: Option<f32>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(deny_unknown_fields)]
pub struct SceneSpec {
    pub path: String,
    /// Folder name under `Tests/Golden/` (default: the scene file name).
    #[serde(default)]
    pub key: Option<String>,
    #[serde(default)]
    pub resolutions: Option<Vec<String>>,
    #[serde(default)]
    pub mode: Option<CaptureMode>,
    #[serde(default)]
    pub warmup_frames: Option<u32>,
    #[serde(default)]
    pub delta_e: Option<f32>,
    #[serde(default)]
    pub max_changed_pct: Option<f32>,
    #[serde(default)]
    pub min_ssim: Option<f32>,
    #[serde(default, rename = "view")]
    pub views: Vec<ViewSpec>,
}

impl SceneSpec {
    pub fn scene_key(&self) -> String {
        self.key.clone().unwrap_or_else(|| Path::new(&self.path).file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_else(|| "scene".into()))
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(deny_unknown_fields)]
pub struct GoldenConfig {
    #[serde(default)]
    pub defaults: Defaults,
    #[serde(default)]
    pub gate: GateConfig,
    #[serde(default, rename = "scene")]
    pub scenes: Vec<SceneSpec>,
}

/// One capture: a view of a scene at one resolution.
#[derive(Debug, Clone, PartialEq)]
pub struct PlannedView {
    /// `<scene key>/<view>@<W>x<H>`.
    pub key: String,
    pub scene: String,
    pub scene_key: String,
    pub view: String,
    pub width: u32,
    pub height: u32,
    pub compare: CompareOptions,
}

impl PlannedView {
    pub fn baseline_rel(&self) -> String {
        format!("{GOLDEN_DIR}/{}/{}@{}x{}.png", self.scene_key, self.view, self.width, self.height)
    }

    /// File name for run folders.
    pub fn file_name(&self) -> String {
        file_name(&self.key)
    }
}

fn file_name(key: &str) -> String {
    format!("{}.png", key.replace('/', "__"))
}

fn safe_name(s: &str) -> bool {
    !s.is_empty() && s.len() <= 64 && s.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
}

/// `"1920x1080"` → `(1920, 1080)` (16..=8192 each).
pub fn parse_resolution(s: &str) -> Result<(u32, u32)> {
    let (w, h) = s.trim().split_once(['x', 'X', '×']).with_context(|| format!("resolution `{s}` must look like 1280x720"))?;
    let (w, h): (u32, u32) = (w.trim().parse().with_context(|| format!("resolution `{s}`"))?, h.trim().parse().with_context(|| format!("resolution `{s}`"))?);
    if !(16..=8192).contains(&w) || !(16..=8192).contains(&h) {
        bail!("resolution `{s}` out of range (16..8192)");
    }
    Ok((w, h))
}

impl GoldenConfig {
    pub fn parse(text: &str) -> Result<Self> {
        let c: Self = toml::from_str(text).context("Tests/Golden/golden.toml")?;
        c.plan()?;
        Ok(c)
    }

    /// `None` when the project has no golden tests.
    pub fn load(root: &Path) -> Result<Option<Self>> {
        match std::fs::read_to_string(root.join(CONFIG_PATH)) {
            Ok(t) => Self::parse(&t).map(Some),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(e).context(CONFIG_PATH),
        }
    }

    /// Every capture, validated.
    pub fn plan(&self) -> Result<Vec<PlannedView>> {
        let d = &self.defaults;
        let mut out = vec![];
        let mut keys = BTreeSet::new();
        for s in &self.scenes {
            if !(s.path.starts_with("Assets/") && s.path.ends_with(".unity")) || s.path.contains("..") {
                bail!("scene path `{}` must be an Assets/….unity file", s.path);
            }
            let sk = s.scene_key();
            if !safe_name(&sk) {
                bail!("scene key `{sk}` (from {}) may only use letters, digits, - and _ — set `key`", s.path);
            }
            if !keys.insert(sk.clone()) {
                bail!("two scenes use the key `{sk}` — give one of them `key = \"…\"`");
            }
            if s.views.is_empty() {
                bail!("scene {} has no [[scene.view]]", s.path);
            }
            let mut names = BTreeSet::new();
            for v in &s.views {
                if !safe_name(&v.name) {
                    bail!("view name `{}` may only use letters, digits, - and _ (≤ 64)", v.name);
                }
                if !names.insert(v.name.clone()) {
                    bail!("scene {} has two views named `{}`", s.path, v.name);
                }
                if v.camera.as_deref().is_none_or(str::is_empty) && v.position.is_none() {
                    bail!("view `{}` in {} needs `camera` (hierarchy path) or `position`", v.name, s.path);
                }
                for m in &v.ignore {
                    if m.iter().any(|x| !x.is_finite() || *x < 0.0 || *x > 1.0) || m[2] <= 0.0 || m[3] <= 0.0 {
                        bail!("view `{}`: ignore rects are [x, y, w, h] fractions in 0..1", v.name);
                    }
                }
                let res = v.resolutions.as_ref().or(s.resolutions.as_ref()).unwrap_or(&d.resolutions);
                if res.is_empty() {
                    bail!("view `{}` has no resolutions", v.name);
                }
                for r in res {
                    let (w, h) = parse_resolution(r)?;
                    let compare = CompareOptions {
                        delta_e: v.delta_e.or(s.delta_e).unwrap_or(d.delta_e),
                        alpha_tolerance: d.alpha_tolerance,
                        max_changed_pct: v.max_changed_pct.or(s.max_changed_pct).unwrap_or(d.max_changed_pct),
                        min_ssim: v.min_ssim.or(s.min_ssim).unwrap_or(d.min_ssim),
                        aa_tolerance: d.aa_tolerance,
                        masks: v.ignore.clone(),
                    };
                    out.push(PlannedView { key: format!("{sk}/{}@{w}x{h}", v.name), scene: s.path.clone(), scene_key: sk.clone(), view: v.name.clone(), width: w, height: h, compare });
                }
            }
        }
        Ok(out)
    }

    /// One `golden_capture` request per scene (`out_rel`: project-relative capture folder).
    pub fn capture_requests(&self, out_rel: &str) -> Result<Vec<CaptureRequest>> {
        let d = &self.defaults;
        let mut out = vec![];
        for s in &self.scenes {
            let sk = s.scene_key();
            let mut res: BTreeSet<(u32, u32)> = BTreeSet::new();
            let mut views = vec![];
            for v in &s.views {
                for r in v.resolutions.as_ref().or(s.resolutions.as_ref()).unwrap_or(&d.resolutions) {
                    res.insert(parse_resolution(r)?);
                }
                let mut o = json!({ "name": v.name });
                if let Some(c) = v.camera.as_deref().filter(|c| !c.is_empty()) {
                    o["camera"] = json!(c);
                }
                if let Some(p) = v.position {
                    o["position"] = json!(p);
                }
                if let Some(r) = v.rotation {
                    o["rotation"] = json!(r);
                }
                if let Some(f) = v.fov {
                    o["fov"] = json!(f);
                }
                if let Some(z) = v.orthographic_size {
                    o["orthographicSize"] = json!(z);
                }
                views.push(o);
            }
            let mode = s.mode.unwrap_or(d.mode);
            let warmup = s.warmup_frames.unwrap_or(match mode {
                CaptureMode::Play if s.warmup_frames.is_none() && d.warmup_frames < 10 => 30,
                _ => d.warmup_frames,
            });
            let args = json!({
                "scene": s.path,
                "mode": if mode == CaptureMode::Play { "play" } else { "edit" },
                "views": views,
                "resolutions": res.iter().map(|(w, h)| json!([w, h])).collect::<Vec<_>>(),
                "out": format!("{out_rel}/{sk}"),
                "settings": {
                    "seed": d.seed,
                    "warmupFrames": warmup,
                    "quality": d.quality,
                    "disableEffects": d.disable_effects,
                    "antialiasing": d.antialiasing,
                    "postProcessing": d.post_processing,
                },
            });
            out.push(CaptureRequest { scene: s.path.clone(), scene_key: sk, args });
        }
        Ok(out)
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct CaptureRequest {
    pub scene: String,
    pub scene_key: String,
    pub args: Value,
}

/// Key of a capture entry in a `golden_capture` result.
pub fn capture_key(scene_key: &str, c: &Value) -> Option<(String, PathBuf)> {
    let (view, w, h, path) = (c["view"].as_str()?, c["width"].as_u64()?, c["height"].as_u64()?, c["path"].as_str()?);
    Some((format!("{scene_key}/{view}@{w}x{h}"), PathBuf::from(path)))
}

/// A starter `golden.toml`; `scenes`: enabled Build Settings scenes (the first gets a view on its
/// main camera, the rest are listed as comments).
pub fn template(scenes: &[String]) -> String {
    let mut s = String::from(
        "# Golden-image screenshot regression tests — MAGS (Golden tests tab).\n\
         # Baselines: Tests/Golden/<scene key>/<view>@<width>x<height>.png — commit them.\n\
         [defaults]\n\
         resolutions = [\"1280x720\"]\n\
         mode = \"edit\"            # edit | play (enter Play Mode, wait warmup_frames at 60 fps, capture)\n\
         warmup_frames = 3\n\
         seed = 1234              # Random.InitState before every capture\n\
         quality = \"\"             # quality level name (\"\" = current)\n\
         disable_effects = [\"MotionBlur\", \"FilmGrain\"]\n\
         antialiasing = false     # MSAA / post AA off for stable edges\n\
         post_processing = true\n\
         delta_e = 3.0            # per-pixel perceptual threshold (CIE76 ΔE; 2.3 ≈ just noticeable)\n\
         max_changed_pct = 0.2    # fail above this % of changed pixels\n\
         min_ssim = 0.985         # fail below this structural similarity\n\
         aa_tolerance = true      # forgive 1-px edge jitter\n\
         \n\
         [gate]\n\
         mode = \"block\"           # block | warn | off — for features touching scenes, prefabs, materials, shaders, lighting\n\
         require_capture = false  # true: a capture that could not run (Unity unavailable) blocks too\n\
         extra_paths = []         # more trigger globs, e.g. \"Assets/_Project/Art/**\"\n\
         timeout_min = 20\n",
    );
    for (i, sc) in scenes.iter().enumerate() {
        if i == 0 {
            s += &format!(
                "\n[[scene]]\npath = \"{sc}\"\n  [[scene.view]]\n  name = \"main\"\n  camera = \"Main Camera\"   # copy a scene camera (hierarchy path) …\n  # ignore = [[0.85, 0.0, 0.15, 0.08]]   # x, y, w, h fractions (top-left): FPS counter, clock …\n  # [[scene.view]]\n  # name = \"overview\"\n  # position = [0, 12, -12]   # … or a pose\n  # rotation = [45, 0, 0]\n  # fov = 60\n"
            );
        } else {
            s += &format!("\n# [[scene]]\n# path = \"{sc}\"\n#   [[scene.view]]\n#   name = \"main\"\n#   camera = \"Main Camera\"\n");
        }
    }
    if scenes.is_empty() {
        s += "\n# [[scene]]\n# path = \"Assets/_Project/Scenes/Main.unity\"\n#   [[scene.view]]\n#   name = \"main\"\n#   camera = \"Main Camera\"\n";
    }
    s
}

/// Enabled scenes from `ProjectSettings/EditorBuildSettings.asset`.
pub fn build_settings_scenes(root: &Path) -> Vec<String> {
    let Ok(t) = std::fs::read_to_string(root.join("ProjectSettings/EditorBuildSettings.asset")) else { return vec![] };
    let mut out = vec![];
    let mut enabled = false;
    for line in t.lines() {
        let l = line.trim().trim_start_matches("- ");
        if let Some(v) = l.strip_prefix("enabled:") {
            enabled = v.trim() == "1";
        } else if let Some(p) = l.strip_prefix("path:") {
            let p = p.trim();
            if enabled && p.ends_with(".unity") {
                out.push(p.to_owned());
            }
            enabled = false;
        }
    }
    out
}

// ------------------------------------------------------------------ gate trigger

const VISUAL_EXTS: &[&str] = &["unity", "prefab", "mat", "shader", "shadergraph", "shadersubgraph", "hlsl", "cginc", "compute", "lighting", "vfx", "rendertexture", "cubemap"];
const VISUAL_WORDS: &[&str] = &["volume", "postprocess", "lighting", "renderpipeline", "universalrp", "urp", "renderer", "skybox"];

/// Does a feature that changed `changed` (project-relative paths) need golden captures?
pub fn affects_visuals(changed: &[String], extra_globs: &[String]) -> bool {
    let globs: Vec<globset::GlobMatcher> = extra_globs.iter().filter_map(|g| globset::Glob::new(g).ok()).map(|g| g.compile_matcher()).collect();
    changed.iter().any(|p| {
        let p = p.replace('\\', "/");
        if p.starts_with(GOLDEN_DIR) {
            return true; // baselines or golden.toml changed
        }
        if globs.iter().any(|g| g.is_match(&p)) {
            return true;
        }
        let lower = p.to_ascii_lowercase();
        let ext = lower.rsplit_once('.').map(|(_, e)| e).unwrap_or("");
        if VISUAL_EXTS.contains(&ext) {
            return true;
        }
        if lower == "projectsettings/qualitysettings.asset" || lower == "projectsettings/graphicssettings.asset" {
            return true;
        }
        ext == "asset" && lower.starts_with("assets/") && VISUAL_WORDS.iter().any(|w| lower.rsplit('/').next().unwrap_or("").contains(w))
    })
}

// ------------------------------------------------------------------ runs

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ViewStatus {
    Pass,
    /// Differs from the baseline.
    Fail,
    /// No baseline yet (Accept to create one).
    New,
    /// The feature changed or added this baseline itself; it counts only once you approve it.
    NeedsApproval,
    /// Differs from the old baseline, but matches the new baseline you approved.
    Approved,
    /// The view was not captured.
    Missing,
    Rejected,
}

impl ViewStatus {
    pub fn label(self) -> &'static str {
        match self {
            Self::Pass => "pass",
            Self::Fail => "changed",
            Self::New => "new",
            Self::NeedsApproval => "needs approval",
            Self::Approved => "approved",
            Self::Missing => "missing",
            Self::Rejected => "rejected",
        }
    }

    /// Does this view keep a feature from merging (in `block` mode)?
    pub fn blocks(self, require_capture: bool) -> bool {
        matches!(self, Self::Fail | Self::NeedsApproval | Self::Rejected) || (require_capture && self == Self::Missing)
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ViewResult {
    pub key: String,
    pub scene: String,
    pub view: String,
    pub width: u32,
    pub height: u32,
    pub baseline_rel: String,
    pub status: ViewStatus,
    /// Files inside the run folder.
    #[serde(default)]
    pub capture: Option<String>,
    #[serde(default)]
    pub baseline: Option<String>,
    #[serde(default)]
    pub heatmap: Option<String>,
    #[serde(default)]
    pub diff: Option<GoldenDiff>,
    #[serde(default)]
    pub capture_sha: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub baseline_sha: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub heatmap_sha: Option<String>,
    #[serde(default)]
    pub note: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GoldenRun {
    pub id: String,
    /// Feature runs (merge gate); `None` = a run on your own project.
    #[serde(default)]
    pub idea: Option<String>,
    pub started_ms: i64,
    #[serde(default)]
    pub finished_ms: Option<i64>,
    /// Branch the baselines came from (feature runs).
    #[serde(default)]
    pub base: Option<String>,
    pub gate_mode: GateMode,
    #[serde(default)]
    pub require_capture: bool,
    pub views: Vec<ViewResult>,
    #[serde(default)]
    pub warnings: Vec<String>,
    #[serde(default)]
    pub capture_error: Option<String>,
}

impl GoldenRun {
    pub fn count(&self, s: ViewStatus) -> usize {
        self.views.iter().filter(|v| v.status == s).count()
    }

    pub fn blocking(&self) -> Vec<&ViewResult> {
        self.views.iter().filter(|v| v.status.blocks(self.require_capture)).collect()
    }

    pub fn summary(&self) -> String {
        let mut parts = vec![format!("{} view(s)", self.views.len())];
        for s in [ViewStatus::Pass, ViewStatus::Approved, ViewStatus::Fail, ViewStatus::NeedsApproval, ViewStatus::New, ViewStatus::Missing, ViewStatus::Rejected] {
            let n = self.count(s);
            if n > 0 {
                parts.push(format!("{n} {}", s.label()));
            }
        }
        if let Some(e) = &self.capture_error {
            parts.push(format!("capture failed: {e}"));
        }
        parts.join(" · ")
    }

    /// Absolute path of a run file.
    pub fn file(&self, root: &Path, rel: &str) -> PathBuf {
        run_dir(root, &self.id).join(rel)
    }
}

pub fn run_dir(root: &Path, id: &str) -> PathBuf {
    root.join(RUNS_DIR).join(id)
}

pub fn save_run(root: &Path, run: &GoldenRun) -> Result<()> {
    let d = run_dir(root, &run.id);
    std::fs::create_dir_all(&d)?;
    std::fs::write(d.join("run.json"), serde_json::to_vec_pretty(run)?)?;
    Ok(())
}

pub fn load_run(root: &Path, id: &str) -> Option<GoldenRun> {
    if !id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_') {
        return None;
    }
    serde_json::from_slice(&std::fs::read(run_dir(root, id).join("run.json")).ok()?).ok()
}

/// Newest first.
pub fn list_runs(root: &Path) -> Vec<GoldenRun> {
    let mut runs: Vec<GoldenRun> = std::fs::read_dir(root.join(RUNS_DIR))
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| load_run(root, &e.file_name().to_string_lossy()))
        .collect();
    runs.sort_by(|a, b| b.started_ms.cmp(&a.started_ms).then(b.id.cmp(&a.id)));
    runs
}

/// Keep the newest [`KEEP_RUNS`] runs.
pub fn prune_runs(root: &Path) {
    for r in list_runs(root).into_iter().skip(KEEP_RUNS) {
        let _ = std::fs::remove_dir_all(run_dir(root, &r.id));
    }
}

pub fn new_run_id(now_ms: i64, idea: Option<&str>) -> String {
    let tag: String = idea.unwrap_or("project").chars().filter(|c| c.is_ascii_alphanumeric() || *c == '-').take(40).collect();
    format!("{now_ms}-{tag}")
}

pub fn sha256_hex(bytes: &[u8]) -> String {
    use sha2::{Digest, Sha256};
    Sha256::digest(bytes).iter().map(|b| format!("{b:02x}")).collect()
}

/// Compare captures with baselines.
/// * `base_of`: the baseline everything is compared with (your branch / working tree);
/// * `proposed_of`: a baseline the feature itself changed or added (feature runs only);
/// * `approvals`: key → SHA-256 of the image you accepted as the new baseline.
pub fn evaluate(
    plan: &[PlannedView],
    captures: &BTreeMap<String, PathBuf>,
    base_of: &dyn Fn(&PlannedView) -> Option<Vec<u8>>,
    proposed_of: &dyn Fn(&PlannedView) -> Option<Vec<u8>>,
    approvals: &BTreeMap<String, String>,
    run_dir: &Path,
) -> Vec<ViewResult> {
    let mut out = vec![];
    for v in plan {
        let mut r = ViewResult {
            key: v.key.clone(),
            scene: v.scene.clone(),
            view: v.view.clone(),
            width: v.width,
            height: v.height,
            baseline_rel: v.baseline_rel(),
            status: ViewStatus::Missing,
            capture: None,
            baseline: None,
            heatmap: None,
            diff: None,
            capture_sha: None,
            baseline_sha: None,
            heatmap_sha: None,
            note: None,
        };
        let name = v.file_name();
        let Some(src) = captures.get(&v.key) else {
            r.note = Some("not captured".into());
            out.push(r);
            continue;
        };
        let cap_rel = format!("capture/{name}");
        let cap = run_dir.join(&cap_rel);
        let copied = cap.parent().map(std::fs::create_dir_all).transpose().and_then(|_| if src != &cap { std::fs::copy(src, &cap).map(|_| ()) } else { Ok(()) });
        let cap_bytes = match copied.and_then(|_| std::fs::read(&cap)) {
            Ok(b) => b,
            Err(e) => {
                r.note = Some(format!("capture unreadable: {e}"));
                out.push(r);
                continue;
            }
        };
        r.capture = Some(cap_rel);
        r.capture_sha = Some(sha256_hex(&cap_bytes));
        let capture = studio_media::image_diff::decode(&cap_bytes);
        let compare = |base: &[u8]| -> Result<studio_media::golden::GoldenComparison> {
            let baseline = studio_media::image_diff::decode(base)?;
            let capture = capture.as_ref().map_err(|e| anyhow::anyhow!("decoding capture: {e:#}"))?;
            Ok(studio_media::golden::compare(&baseline, capture, &v.compare))
        };
        let write_evidence = |folder: &str, bytes: &[u8]| -> Result<(String, String)> {
            let relative = format!("{folder}/{name}");
            let parent = run_dir.join(folder);
            std::fs::create_dir_all(&parent)?;
            let mut pending = tempfile::NamedTempFile::new_in(parent)?;
            std::io::Write::write_all(&mut pending, bytes)?;
            pending.persist(run_dir.join(&relative))?;
            Ok((relative, sha256_hex(bytes)))
        };
        let mut archive_warnings = Vec::new();
        let mut archive_baseline = |result: &mut ViewResult, bytes| match write_evidence("baseline", bytes) {
            Ok((file, digest)) => {
                result.baseline = Some(file);
                result.baseline_sha = Some(digest);
            }
            Err(e) => archive_warnings.push(format!("baseline preview unavailable: {e:#}")),
        };
        let base = base_of(v);
        let proposed = proposed_of(v).filter(|p| base.as_deref() != Some(p.as_slice()));
        let approved_proposal = proposed.as_ref().filter(|p| approvals.get(&v.key).is_some_and(|sha| *sha == sha256_hex(p)));
        if let Some(b) = &base {
            archive_baseline(&mut r, b);
            match compare(b) {
                Ok(comparison) => {
                    let mut png = std::io::Cursor::new(Vec::new());
                    let heatmap = comparison.heatmap.write_to(&mut png, image::ImageFormat::Png)
                        .map_err(anyhow::Error::from)
                        .and_then(|()| write_evidence("diff", &png.into_inner()));
                    match heatmap {
                        Ok((file, digest)) => {
                            r.heatmap = Some(file);
                            r.heatmap_sha = Some(digest);
                        }
                        Err(e) => archive_warnings.push(format!("difference preview unavailable: {e:#}")),
                    }
                    let d = comparison.diff;
                    let pass = d.pass;
                    r.note = (!pass).then(|| d.reasons.join("; "));
                    r.diff = Some(d);
                    r.status = if pass {
                        ViewStatus::Pass
                    } else if let Some(p) = approved_proposal {
                        match compare(p) {
                            Ok(next) if next.diff.pass => {
                                r.note = Some("matches the new baseline you approved".into());
                                ViewStatus::Approved
                            }
                            _ => ViewStatus::Fail,
                        }
                    } else {
                        if proposed.is_some() {
                            r.note = Some(format!("{} — the feature also changed this baseline; approve it on the Golden tests tab", r.note.clone().unwrap_or_default()));
                        }
                        ViewStatus::Fail
                    };
                }
                Err(e) => {
                    r.note = Some(format!("compare failed: {e:#}"));
                    r.status = ViewStatus::Fail;
                }
            }
        } else if let Some(p) = &proposed {
            r.status = match approved_proposal.map(|ap| compare(ap)) {
                Some(Ok(next)) if next.diff.pass => ViewStatus::Approved,
                _ => {
                    r.note = Some("new baseline added by the feature — approve it to accept".into());
                    ViewStatus::NeedsApproval
                }
            };
            archive_baseline(&mut r, p);
        } else {
            r.status = ViewStatus::New;
            r.note = Some("no baseline yet — Accept to create it".into());
        }
        if !archive_warnings.is_empty() {
            archive_warnings.splice(0..0, r.note.take());
            r.note = Some(archive_warnings.join("; "));
        }
        out.push(r);
    }
    out
}

/// Bytes of `rel` at `rev` (LFS pointers resolved from the local store).
pub fn file_at(root: &Path, rev: &str, rel: &str) -> Option<Vec<u8>> {
    let oid = crate::worktree::git(root, &["rev-parse", "--verify", "--quiet", &format!("{rev}:{rel}")]).ok()?;
    crate::review_diff::blob_bytes(root, oid.trim()).ok().flatten()
}

fn approvals_key(idea: &str) -> String {
    format!("golden-approved:{idea}")
}

/// Meta key holding the latest gate run id of an idea.
pub fn gate_run_key(idea: &str) -> String {
    format!("golden:{idea}")
}

// ------------------------------------------------------------------ studio

impl Studio {
    fn golden_bridge(&self, root: &Path) -> UnityBridge {
        let cfg = self.config();
        let mut b = UnityBridge::new(root, cfg.unity.editor_path.clone());
        b.eval_cli = cfg.unity.eval_cli.clone();
        b
    }

    /// Golden settings of your project (`None`: no `Tests/Golden/golden.toml` yet).
    pub fn golden_config(&self) -> Result<Option<GoldenConfig>> {
        GoldenConfig::load(&self.paths.root)
    }

    /// Write a starter `Tests/Golden/golden.toml` (never overwrites).
    pub fn golden_init(&self) -> Result<PathBuf> {
        let p = self.paths.root.join(CONFIG_PATH);
        if p.exists() {
            bail!("{CONFIG_PATH} already exists");
        }
        std::fs::create_dir_all(p.parent().context("path")?)?;
        std::fs::write(&p, template(&build_settings_scenes(&self.paths.root)))?;
        Ok(p)
    }

    pub fn golden_runs(&self) -> Vec<GoldenRun> {
        list_runs(&self.paths.root)
    }

    pub fn golden_run(&self, id: &str) -> Option<GoldenRun> {
        load_run(&self.paths.root, id)
    }

    /// Latest merge-gate run of a feature.
    pub fn golden_gate_run(&self, idea: &str) -> Option<GoldenRun> {
        let id = self.db.meta_get(&gate_run_key(idea)).ok().flatten()?;
        self.golden_run(&id)
    }

    /// Capture every scene of `cfg` in the project at `root` (live Editor, else batch mode with
    /// a graphics device when allowed). Returns key → capture file, warnings and a capture error.
    pub async fn golden_capture_in(&self, root: &Path, cfg: &GoldenConfig, run_id: &str) -> (BTreeMap<String, PathBuf>, Vec<String>, Option<String>) {
        let bridge = self.golden_bridge(root);
        let allow_batch = self.config().unity.allow_batch;
        let timeout = Duration::from_secs(cfg.gate.timeout_min.clamp(1, 240) as u64 * 60);
        let opts = CallOptions { timeout, role: "studio".into(), allow_batch };
        let requests = match cfg.capture_requests(&format!("{CAPTURE_DIR}/{run_id}")) {
            Ok(r) => r,
            Err(e) => return (BTreeMap::new(), vec![], Some(format!("{e:#}"))),
        };
        let (mut caps, mut warnings) = (BTreeMap::new(), vec![]);
        for req in requests {
            let r = if bridge.is_online() || bridge.is_busy() {
                bridge.call("golden_capture", req.args.clone(), &opts).await
            } else if allow_batch {
                bridge.call_batch_graphics("golden_capture", req.args.clone(), &opts).await
            } else {
                return (caps, warnings, Some(format!("Unity is not open for {} and batch mode is off (Settings → Unity)", root.display())));
            };
            match r.and_then(|r| r.into_result()) {
                Ok(v) => {
                    for c in v["captures"].as_array().into_iter().flatten() {
                        if let Some(e) = c["error"].as_str() {
                            warnings.push(format!("{}: {e}", req.scene));
                        } else if let Some((k, p)) = capture_key(&req.scene_key, c) {
                            caps.insert(k, p);
                        }
                    }
                    warnings.extend(v["warnings"].as_array().into_iter().flatten().filter_map(|w| w.as_str().map(|w| format!("{}: {w}", req.scene))));
                }
                Err(e) => return (caps, warnings, Some(format!("{}: {e:#}", req.scene))),
            }
        }
        (caps, warnings, None)
    }

    /// Run the golden tests on your own project (baselines from the working tree).
    pub async fn golden_run_project(&self) -> Result<GoldenRun> {
        let root = self.paths.root.clone();
        let cfg = GoldenConfig::load(&root)?.with_context(|| format!("no {CONFIG_PATH} yet — create it on the Golden tests tab"))?;
        let plan = cfg.plan()?;
        let now = crate::db::now_ms();
        let id = new_run_id(now, None);
        let dir = run_dir(&root, &id);
        let (caps, warnings, err) = self.golden_capture_in(&root, &cfg, &id).await;
        let base_of = |v: &PlannedView| std::fs::read(root.join(v.baseline_rel())).ok();
        let views = evaluate(&plan, &caps, &base_of, &|_| None, &BTreeMap::new(), &dir);
        let run = GoldenRun { id, idea: None, started_ms: now, finished_ms: Some(crate::db::now_ms()), base: None, gate_mode: cfg.gate.mode, require_capture: cfg.gate.require_capture, views, warnings, capture_error: err };
        save_run(&root, &run)?;
        prune_runs(&root);
        let _ = std::fs::remove_dir_all(root.join(CAPTURE_DIR).join(&run.id));
        self.log(Level::Info, "golden", format!("golden tests: {}", run.summary()));
        Ok(run)
    }

    /// Merge gate (called from the merge queue after the role branches are merged).
    pub(crate) async fn golden_gate(&self, idea: &str, base: &str, report: &mut MergeReport, integ:&crate::worktree::WorktreeInfo) -> Option<usize> {
        let cfg = match GoldenConfig::load(&integ.path) {
            Ok(Some(c)) => c,
            Ok(None) => return None,
            Err(e) => {
                self.log(Level::Warn, "golden", format!("{idea}: {e:#}"));
                report.gate_violations.push(format!("golden: {CONFIG_PATH} is invalid: {e:#}"));
                return None;
            }
        };
        if cfg.gate.mode == GateMode::Off {
            return None;
        }
        let changed = match crate::worktree::changed_files(&integ.path,base) {
            Ok(v)=>v, Err(e)=>{report.gate_violations.push(format!("golden: change audit unavailable: {e:#}")); return None;}
        };
        if !affects_visuals(&changed, &cfg.gate.extra_paths) {
            return None;
        }
        let plan = match cfg.plan() {
            Ok(p) => p,
            Err(e) => {
                report.gate_violations.push(format!("golden: {e:#}"));
                return None;
            }
        };
        self.log(Level::Info, "golden", format!("{idea}: visual files changed — capturing {} golden view(s) in the feature worktree", plan.len()));
        let now = crate::db::now_ms();
        let id = new_run_id(now, Some(idea));
        let dir = run_dir(&self.paths.root, &id);
        let (caps, warnings, err) = self.golden_capture_in(&integ.path, &cfg, &id).await;
        let approvals: BTreeMap<String, String> = self.db.meta_get(&approvals_key(idea)).ok().flatten().and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default();
        let root = self.paths.root.clone();
        let base_of = |v: &PlannedView| file_at(&root, base, &v.baseline_rel());
        let proposed_of = |v: &PlannedView| std::fs::read(integ.path.join(v.baseline_rel())).ok();
        let views = evaluate(&plan, &caps, &base_of, &proposed_of, &approvals, &dir);
        let run = GoldenRun { id: id.clone(), idea: Some(idea.into()), started_ms: now, finished_ms: Some(crate::db::now_ms()), base: Some(base.into()), gate_mode: cfg.gate.mode, require_capture: cfg.gate.require_capture, views, warnings, capture_error: err.clone() };
        if let Err(e) = save_run(&self.paths.root, &run) {
            self.log(Level::Warn, "golden", format!("{idea}: saving the run failed: {e:#}"));
        }
        prune_runs(&self.paths.root);
        let _ = std::fs::remove_dir_all(integ.path.join(CAPTURE_DIR).join(&id));
        let _ = self.db.meta_set(&gate_run_key(idea), &id);
        let blocking = run.blocking();
        let mut lines: Vec<String> = blocking.iter().map(|v| format!("golden {} {}: {}", v.key, v.status.label(), v.note.clone().unwrap_or_default())).collect();
        if let (Some(e), true) = (&err, cfg.gate.require_capture) {
            lines.push(format!("golden capture failed: {e}"));
        }
        if lines.is_empty() {
            self.log(Level::Info, "golden", format!("{idea}: {}", run.summary()));
            return err.is_none().then_some(0);
        }
        let findings = lines.len();
        match cfg.gate.mode {
            GateMode::Block => {
                self.log(Level::Warn, "golden", format!("{idea}: {} — review on the Golden tests tab (Accept new baseline / Reject)", run.summary()));
                self.toast("Visual changes need review", &format!("{idea}: {} golden view(s) changed — Golden tests tab", blocking.len()));
                report.gate_violations.extend(lines);
            }
            _ => self.log(Level::Warn, "golden", format!("{idea}: {} (warn-only)", run.summary())),
        }
        Some(findings)
    }

    /// Accept captures of a run as the new baselines. Feature runs: committed on the feature's
    /// integration branch and approved by SHA-256 (re-run the merge queue afterwards); project
    /// runs: written into your working tree (commit them yourself).
    pub fn golden_accept(&self, run_id: &str, keys: &[String]) -> Result<String> {
        let root = &self.paths.root;
        let mut run = load_run(root, run_id).context("golden run not found")?;
        if keys.is_empty() {
            bail!("pick the views to accept");
        }
        let target = match &run.idea {
            Some(idea) => self.worktrees.ensure_integration(idea)?.path,
            None => root.clone(),
        };
        let mut approvals: BTreeMap<String, String> = match &run.idea {
            Some(idea) => self.db.meta_get(&approvals_key(idea))?.and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default(),
            None => BTreeMap::new(),
        };
        let capture_dir = run_dir(root, &run.id);
        let read_capture = |view: &ViewResult| -> Result<Vec<u8>> {
            let file = view.capture.as_ref().context("missing Golden capture")?;
            let recorded = view.capture_sha.as_deref().with_context(|| {
                format!("Capture for {} has no recorded digest. Re-run Golden tests.", view.key)
            })?;
            let bytes = std::fs::read(capture_dir.join(file))?;
            if sha256_hex(&bytes) != recorded {
                bail!("Capture for {} changed since this run. Re-run Golden tests.", view.key);
            }
            Ok(bytes)
        };
        let selected = |view: &ViewResult| keys.contains(&view.key) && view.capture.is_some();
        // Check the entire selection before writing the first baseline. Check again
        // on each read so a concurrent replacement cannot become approved bytes.
        for view in run.views.iter().filter(|view| selected(view)) {
            read_capture(view)?;
        }
        let mut written = vec![];
        for v in run.views.iter_mut().filter(|view| selected(view)) {
            let bytes = read_capture(v)?;
            let dst = target.join(&v.baseline_rel);
            std::fs::create_dir_all(dst.parent().context("path")?)?;
            std::fs::write(&dst, &bytes)?;
            approvals.insert(v.key.clone(), sha256_hex(&bytes));
            v.status = ViewStatus::Approved;
            v.note = Some("accepted as the new baseline".into());
            written.push(v.baseline_rel.clone());
        }
        if written.is_empty() {
            bail!("none of the selected views has a capture");
        }
        let msg = match &run.idea {
            Some(idea) => {
                let paths: Vec<&str> = written.iter().map(String::as_str).collect();
                crate::gitops::commit_paths(&target, &paths, &format!("Golden: accept {} new baseline(s)", written.len()))?;
                self.db.meta_set(&approvals_key(idea), &serde_json::to_string(&approvals)?)?;
                format!("{} baseline(s) committed on the feature branch — re-run the merge queue", written.len())
            }
            None => format!("{} baseline(s) written to {GOLDEN_DIR} — commit them with a save point", written.len()),
        };
        save_run(root, &run)?;
        self.log(Level::Info, "golden", format!("{run_id}: {msg}"));
        Ok(msg)
    }

    /// Reject changed views: they stay blocking and a backlog bug (before/after/diff attached)
    /// asks for the fix.
    pub fn golden_reject(&self, run_id: &str, keys: &[String], note: &str) -> Result<Option<i64>> {
        let root = &self.paths.root;
        let mut run = load_run(root, run_id).context("golden run not found")?;
        let dir = run_dir(root, &run.id);
        let (mut refs, mut lines) = (vec![], vec![]);
        for v in run.views.iter_mut().filter(|v| keys.contains(&v.key)) {
            v.status = ViewStatus::Rejected;
            for f in [&v.baseline, &v.capture, &v.heatmap].into_iter().flatten() {
                refs.push(dir.join(f));
            }
            lines.push(format!("- {} ({}×{}): {}", v.key, v.width, v.height, v.diff.as_ref().map(|d| d.describe()).unwrap_or_else(|| v.note.clone().unwrap_or_default())));
        }
        if lines.is_empty() {
            bail!("pick the views to reject");
        }
        save_run(root, &run)?;
        let whose = run.idea.as_deref().map(|i| format!("the feature `{i}`")).unwrap_or_else(|| "a recent change".into());
        let prompt = format!(
            "Fix the visual regression {whose} introduced (golden-image tests, Tests/Golden):\n{}\n{}\nThe baseline, the new capture and the diff heat-map are attached. Do not update the baselines — the golden tests must pass against the existing ones.",
            lines.join("\n"),
            if note.trim().is_empty() { String::new() } else { format!("Reviewer note: {}\n", note.trim()) }
        );
        let id = self.db.backlog_add(&prompt, &["bug".into(), "golden".into(), "visual-regression".into()], &refs, 2)?;
        self.log(Level::Info, "golden", format!("{run_id}: rejected {} view(s) → backlog #{id}", lines.len()));
        Ok(Some(id))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::{Rgba, RgbaImage};

    const CFG: &str = r#"
[defaults]
resolutions = ["320x180"]
min_ssim = 0.9

[gate]
mode = "block"
extra_paths = ["Assets/_Project/Art/**"]

[[scene]]
path = "Assets/_Project/Scenes/Main.unity"
  [[scene.view]]
  name = "main"
  camera = "Main Camera"
  ignore = [[0.8, 0.0, 0.2, 0.1]]
  [[scene.view]]
  name = "top"
  position = [0, 10, 0]
  rotation = [90, 0, 0]
  orthographic_size = 12
  resolutions = ["640x360", "320x180"]

[[scene]]
path = "Assets/_Project/Scenes/Menu.unity"
key = "menu"
mode = "play"
  [[scene.view]]
  name = "title"
  camera = "UI Camera"
"#;

    #[test]
    fn config_parses_and_plans_keys() {
        let c = GoldenConfig::parse(CFG).unwrap();
        let plan = c.plan().unwrap();
        let keys: Vec<&str> = plan.iter().map(|p| p.key.as_str()).collect();
        assert_eq!(keys, ["Main/main@320x180", "Main/top@640x360", "Main/top@320x180", "menu/title@320x180"]);
        assert_eq!(plan[0].baseline_rel(), "Tests/Golden/Main/main@320x180.png");
        assert_eq!(plan[0].compare.masks, vec![[0.8, 0.0, 0.2, 0.1]]);
        assert!((plan[0].compare.min_ssim - 0.9).abs() < 1e-6);
        assert_eq!(plan[1].file_name(), "Main__top@640x360.png");
        let reqs = c.capture_requests("Library/AgentBridge/golden/r1").unwrap();
        assert_eq!(reqs.len(), 2);
        assert_eq!(reqs[0].args["resolutions"], json!([[320, 180], [640, 360]]));
        assert_eq!(reqs[0].args["views"][1]["orthographicSize"], json!(12.0));
        assert_eq!(reqs[0].args["out"], "Library/AgentBridge/golden/r1/Main");
        assert_eq!(reqs[0].args["settings"]["disableEffects"], json!(["MotionBlur", "FilmGrain"]));
        assert_eq!(reqs[1].args["mode"], "play");
        assert_eq!(reqs[1].args["settings"]["warmupFrames"], 30, "play mode warms up longer by default");
        let (k, p) = capture_key("Main", &json!({"view": "main", "width": 320, "height": 180, "path": "/x/main@320x180.png"})).unwrap();
        assert_eq!((k.as_str(), p), ("Main/main@320x180", PathBuf::from("/x/main@320x180.png")));
    }

    #[test]
    fn config_validation() {
        let bad = |t: &str| GoldenConfig::parse(t).unwrap_err().to_string() + &format!("{:#}", GoldenConfig::parse(t).unwrap_err());
        assert!(bad("[[scene]]\npath = \"Assets/A.unity\"\n").contains("no [[scene.view]]"));
        assert!(bad("[[scene]]\npath = \"Assets/A.unity\"\n[[scene.view]]\nname = \"v\"\n").contains("needs `camera`"));
        assert!(bad("[[scene]]\npath = \"Assets/A.unity\"\n[[scene.view]]\nname = \"v\"\ncamera = \"C\"\n[[scene.view]]\nname = \"v\"\ncamera = \"D\"\n").contains("two views"));
        assert!(bad("[defaults]\nresolutions = [\"big\"]\n[[scene]]\npath = \"Assets/A.unity\"\n[[scene.view]]\nname = \"v\"\ncamera = \"C\"\n").contains("1280x720"));
        assert!(bad("[[scene]]\npath = \"A.unity\"\n[[scene.view]]\nname = \"v\"\ncamera = \"C\"\n").contains("Assets/"));
        assert!(bad("[defaults]\nnope = 1\n").contains("nope"));
        assert!(bad("[[scene]]\npath = \"Assets/A.unity\"\n[[scene.view]]\nname = \"v\"\ncamera = \"C\"\nignore = [[0.5, 0.5, 2.0, 0.1]]\n").contains("fractions"));
        assert!(bad("[[scene]]\npath = \"Assets/X/A.unity\"\n[[scene.view]]\nname = \"v\"\ncamera = \"C\"\n[[scene]]\npath = \"Assets/Y/A.unity\"\n[[scene.view]]\nname = \"v\"\ncamera = \"C\"\n").contains("key"));
        assert_eq!(parse_resolution("1920 x 1080").unwrap(), (1920, 1080));
        assert!(parse_resolution("8x8").is_err());
        // the template parses (with and without scenes)
        GoldenConfig::parse(&template(&["Assets/_Project/Scenes/Main.unity".into(), "Assets/B.unity".into()])).unwrap();
        assert!(GoldenConfig::parse(&template(&[])).unwrap().scenes.is_empty());
    }

    #[test]
    fn build_settings_scenes_are_read() {
        let t = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(t.path().join("ProjectSettings")).unwrap();
        std::fs::write(
            t.path().join("ProjectSettings/EditorBuildSettings.asset"),
            "EditorBuildSettings:\n  m_Scenes:\n  - enabled: 1\n    path: Assets/_Project/Scenes/Main.unity\n    guid: 1\n  - enabled: 0\n    path: Assets/Old.unity\n    guid: 2\n  - enabled: 1\n    path: Assets/B.unity\n",
        )
        .unwrap();
        assert_eq!(build_settings_scenes(t.path()), ["Assets/_Project/Scenes/Main.unity", "Assets/B.unity"]);
        assert!(build_settings_scenes(&t.path().join("missing")).is_empty());
    }

    #[test]
    fn visual_changes_trigger_the_gate() {
        let t = |paths: &[&str]| affects_visuals(&paths.iter().map(|s| s.to_string()).collect::<Vec<_>>(), &["Assets/_Project/Art/**".into()]);
        assert!(t(&["Assets/_Project/Scenes/Main.unity"]));
        assert!(t(&["Assets/_Project/Prefabs/Enemy.prefab"]));
        assert!(t(&["Assets/_Project/Shaders/Toon.shader", "README.md"]));
        assert!(t(&["Assets/_Project/Settings/GlobalVolume.asset"]));
        assert!(t(&["Assets/Settings/URP-HighFidelity-Renderer.asset"]));
        assert!(t(&["ProjectSettings/QualitySettings.asset"]));
        assert!(t(&["Assets/_Project/Art/Hero.png"]));
        assert!(t(&["Tests/Golden/golden.toml"]));
        assert!(!t(&["Assets/_Project/Scripts/Player.cs", "Assets/_Project/Data/Items.asset", "Docs/GDD.md"]));
        assert!(!t(&[]));
    }

    fn png(dir: &Path, name: &str, img: &RgbaImage) -> PathBuf {
        let p = dir.join(name);
        img.save(&p).unwrap();
        p
    }

    fn bytes(img: &RgbaImage) -> Vec<u8> {
        let mut c = std::io::Cursor::new(vec![]);
        img.write_to(&mut c, image::ImageFormat::Png).unwrap();
        c.into_inner()
    }

    fn plan() -> Vec<PlannedView> {
        let opts = CompareOptions { min_ssim: 0.9, ..Default::default() };
        ["a", "b", "c", "d", "e", "f"]
            .iter()
            .map(|v| PlannedView { key: format!("Main/{v}@32x16"), scene: "Assets/Main.unity".into(), scene_key: "Main".into(), view: v.to_string(), width: 32, height: 16, compare: opts.clone() })
            .collect()
    }

    #[test]
    fn evaluate_covers_every_status() {
        let t = tempfile::tempdir().unwrap();
        let grey = RgbaImage::from_pixel(32, 16, Rgba([128, 128, 128, 255]));
        let mut red = grey.clone();
        for x in 0..16 {
            for y in 0..16 {
                red.put_pixel(x, y, Rgba([220, 40, 40, 255]));
            }
        }
        let caps_dir = t.path().join("caps");
        std::fs::create_dir_all(&caps_dir).unwrap();
        let mut caps = BTreeMap::new();
        caps.insert("Main/a@32x16".to_string(), png(&caps_dir, "a.png", &grey)); // pass
        caps.insert("Main/b@32x16".to_string(), png(&caps_dir, "b.png", &red)); // fail
        caps.insert("Main/c@32x16".to_string(), png(&caps_dir, "c.png", &grey)); // new
        caps.insert("Main/d@32x16".to_string(), png(&caps_dir, "d.png", &red)); // proposed, not approved
        caps.insert("Main/e@32x16".to_string(), png(&caps_dir, "e.png", &red)); // proposed + approved
        // f: not captured
        let base_of = |v: &PlannedView| match v.view.as_str() {
            "a" | "b" | "d" | "e" | "f" => Some(bytes(&grey)),
            _ => None,
        };
        let proposed_of = |v: &PlannedView| match v.view.as_str() {
            "d" | "e" => Some(bytes(&red)),
            _ => base_of(v),
        };
        let mut approvals = BTreeMap::new();
        approvals.insert("Main/e@32x16".to_string(), sha256_hex(&bytes(&red)));
        let run_dir = t.path().join("run");
        let r = evaluate(&plan(), &caps, &base_of, &proposed_of, &approvals, &run_dir);
        let st: Vec<ViewStatus> = r.iter().map(|v| v.status).collect();
        assert_eq!(st, [ViewStatus::Pass, ViewStatus::Fail, ViewStatus::New, ViewStatus::Fail, ViewStatus::Approved, ViewStatus::Missing]);
        for (path, digest) in [
            (&r[1].baseline, &r[1].baseline_sha),
            (&r[1].capture, &r[1].capture_sha),
            (&r[1].heatmap, &r[1].heatmap_sha),
        ] {
            let recorded = std::fs::read(run_dir.join(path.as_ref().unwrap())).unwrap();
            assert_eq!(digest.as_deref(), Some(sha256_hex(&recorded).as_str()));
        }
        assert!(r[1].diff.as_ref().is_some_and(|d| !d.pass && d.changed_pct > 40.0));
        assert!(r[3].note.as_deref().unwrap_or("").contains("approve it"), "{:?}", r[3].note);
        assert!(r[0].capture.as_ref().is_some_and(|c| run_dir.join(c).is_file()));
        assert_eq!(r[4].capture_sha.as_deref(), Some(sha256_hex(&bytes(&red)).as_str()));
        // a brand-new view the feature added a baseline for needs approval, then passes once approved
        let only_new = |v: &PlannedView| (v.view == "c").then(|| bytes(&grey));
        let r2 = evaluate(&plan()[2..3], &caps, &|_| None, &only_new, &BTreeMap::new(), &run_dir);
        assert_eq!(r2[0].status, ViewStatus::NeedsApproval);
        let mut ok = BTreeMap::new();
        ok.insert("Main/c@32x16".to_string(), sha256_hex(&bytes(&grey)));
        assert_eq!(evaluate(&plan()[2..3], &caps, &|_| None, &only_new, &ok, &run_dir)[0].status, ViewStatus::Approved);
        assert!(ViewStatus::Fail.blocks(false) && ViewStatus::NeedsApproval.blocks(false) && !ViewStatus::New.blocks(false));
        assert!(!ViewStatus::Missing.blocks(false) && ViewStatus::Missing.blocks(true));
    }

    #[test]
    fn archive_failure_reports_missing_preview_without_changing_the_comparison() {
        let t = tempfile::tempdir().unwrap();
        let grey = RgbaImage::from_pixel(32, 16, Rgba([128, 128, 128, 255]));
        let source = png(t.path(), "original.png", &grey);
        let run = t.path().join("run");
        std::fs::create_dir(&run).unwrap();
        std::fs::write(run.join("baseline"), b"blocked").unwrap();
        std::fs::write(run.join("diff"), b"blocked").unwrap();
        let plan = plan();
        let captures = BTreeMap::from([(plan[0].key.clone(), source)]);
        let results = evaluate(&plan[..1], &captures, &|_| Some(bytes(&grey)), &|_| None, &BTreeMap::new(), &run);
        let result = &results[0];
        assert_eq!(result.status, ViewStatus::Pass);
        assert!(result.baseline.is_none() && result.baseline_sha.is_none());
        assert!(result.heatmap.is_none() && result.heatmap_sha.is_none());
        let note = result.note.as_deref().unwrap();
        assert!(note.contains("baseline preview unavailable"));
        assert!(note.contains("difference preview unavailable"));
    }

    #[test]
    fn runs_round_trip_list_and_prune() {
        let t = tempfile::tempdir().unwrap();
        for i in 0..(KEEP_RUNS + 3) {
            let run = GoldenRun {
                id: new_run_id(1000 + i as i64, Some("idea-0001-x")),
                idea: Some("idea-0001-x".into()),
                started_ms: 1000 + i as i64,
                finished_ms: None,
                base: Some("main".into()),
                gate_mode: GateMode::Block,
                require_capture: false,
                views: vec![],
                warnings: vec![],
                capture_error: None,
            };
            save_run(t.path(), &run).unwrap();
        }
        let runs = list_runs(t.path());
        assert_eq!(runs.len(), KEEP_RUNS + 3);
        assert_eq!(runs[0].started_ms, 1000 + KEEP_RUNS as i64 + 2, "newest first");
        prune_runs(t.path());
        assert_eq!(list_runs(t.path()).len(), KEEP_RUNS);
        assert!(load_run(t.path(), "../etc").is_none());
        assert_eq!(new_run_id(5, None), "5-project");
    }

    /// Answers `golden_capture` like the bridge: one PNG per view × resolution, filled with `rgb`.
    fn fake_capture_editor(project: PathBuf, rgb: std::sync::Arc<parking_lot::Mutex<[u8; 3]>>) -> tokio::task::JoinHandle<()> {
        let mb = project.join("Library/AgentBridge");
        std::fs::create_dir_all(mb.join("inbox")).unwrap();
        std::fs::create_dir_all(mb.join("outbox")).unwrap();
        tokio::spawn(async move {
            loop {
                let hb = json!({"protocol":1,"unityVersion":"6000.7.0f1","projectPath":"x","pid":1,"isPlaying":false,"isCompiling":false,"utcMs": crate::db::now_ms()});
                crate::unity::atomic_write(&mb.join("heartbeat.json"), hb.to_string().as_bytes()).unwrap();
                for e in std::fs::read_dir(mb.join("inbox")).unwrap().flatten() {
                    let p = e.path();
                    if p.extension().and_then(|x| x.to_str()) != Some("json") {
                        continue;
                    }
                    let req: Value = serde_json::from_str(&std::fs::read_to_string(&p).unwrap()).unwrap();
                    std::fs::remove_file(&p).unwrap();
                    let id = req["id"].as_str().unwrap().to_owned();
                    let a = &req["args"];
                    let out = project.join(a["out"].as_str().unwrap());
                    std::fs::create_dir_all(&out).unwrap();
                    let c = *rgb.lock();
                    let mut caps = vec![];
                    for v in a["views"].as_array().unwrap() {
                        for r in a["resolutions"].as_array().unwrap() {
                            let (w, h) = (r[0].as_u64().unwrap() as u32, r[1].as_u64().unwrap() as u32);
                            let f = out.join(format!("{}@{w}x{h}.png", v["name"].as_str().unwrap()));
                            RgbaImage::from_pixel(w, h, Rgba([c[0], c[1], c[2], 255])).save(&f).unwrap();
                            caps.push(json!({"view": v["name"], "width": w, "height": h, "path": f.to_string_lossy()}));
                        }
                    }
                    let resp = json!({"protocol":1,"id":id,"ok":true,"result":{"captures": caps, "warnings": []},"logs":[],"durationMs":1});
                    crate::unity::atomic_write(&mb.join("outbox").join(format!("{id}.json")), resp.to_string().as_bytes()).unwrap();
                }
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
    }

    #[tokio::test]
    async fn merge_gate_blocks_until_the_new_baseline_is_accepted() {
        let repo = crate::worktree::tests::init_repo();
        let root = repo.path().to_path_buf();
        std::fs::write(root.join(".git/info/exclude"), "/.gamedev-studio/\n").unwrap();
        std::fs::create_dir_all(root.join("Tests/Golden/Main")).unwrap();
        std::fs::write(
            root.join(CONFIG_PATH),
            "[defaults]\nresolutions = [\"32x16\"]\n[[scene]]\npath = \"Assets/_Project/Scenes/Main.unity\"\n[[scene.view]]\nname = \"main\"\ncamera = \"Main Camera\"\n",
        )
        .unwrap();
        RgbaImage::from_pixel(32, 16, Rgba([128, 128, 128, 255])).save(root.join("Tests/Golden/Main/main@32x16.png")).unwrap();
        crate::gitops::commit_paths(&root, &["Tests"], "golden baselines").unwrap();
        let (tx, _rx) = crate::events::channel();
        let s = Studio::open(&root, crate::config::StudioConfig::default(), tx).await.unwrap();
        let idea = s.db.create_idea("Red sky", "make the sky red", "feature", None).unwrap();
        let integ = s.worktrees.ensure_integration(&idea).unwrap();
        // the feature changes a scene → the gate runs
        std::fs::create_dir_all(integ.path.join("Assets/_Project/Scenes")).unwrap();
        std::fs::write(integ.path.join("Assets/_Project/Scenes/Main.unity"), "%YAML 1.1\n").unwrap();
        crate::gitops::commit_paths(&integ.path, &["Assets"], "scene").unwrap();
        let colour = std::sync::Arc::new(parking_lot::Mutex::new([220u8, 40, 40]));
        let ed = fake_capture_editor(integ.path.clone(), colour.clone());
        tokio::time::sleep(Duration::from_millis(30)).await;
        let report = || MergeReport { integration_branch: "x".into(), merged: vec![], conflicts: vec![], gate_violations: vec![] };

        let mut r = report();
        s.golden_gate(&idea, "main", &mut r, &s.worktrees.ensure_integration(&idea).unwrap()).await;
        assert_eq!(r.gate_violations.len(), 1, "{:?}", r.gate_violations);
        assert!(r.gate_violations[0].contains("Main/main@32x16"));
        let run = s.golden_gate_run(&idea).unwrap();
        assert_eq!(run.views[0].status, ViewStatus::Fail);
        assert!(run.views[0].heatmap.as_ref().is_some_and(|h| run.file(&root, h).is_file()));

        let capture = run.file(&root, run.views[0].capture.as_deref().unwrap());
        let baseline = integ.path.join(&run.views[0].baseline_rel);
        let original_capture = std::fs::read(&capture).unwrap();
        let original_baseline = std::fs::read(&baseline).unwrap();
        let prior_head = crate::worktree::git(&integ.path, &["rev-parse", "HEAD"]).unwrap();
        std::fs::write(&capture, &original_baseline).unwrap();
        let err = s.golden_accept(&run.id, &[run.views[0].key.clone()]).unwrap_err();
        assert!(err.to_string().contains("changed since this run"));
        assert_eq!(std::fs::read(&baseline).unwrap(), original_baseline);
        assert_eq!(crate::worktree::git(&integ.path, &["rev-parse", "HEAD"]).unwrap(), prior_head);
        assert_eq!(s.golden_run(&run.id).unwrap().views, run.views);
        std::fs::write(&capture, original_capture).unwrap();

        // accept → committed on the feature branch + approved → the next gate run passes
        let msg = s.golden_accept(&run.id, &["Main/main@32x16".into()]).unwrap();
        assert!(msg.contains("committed"), "{msg}");
        assert!(crate::worktree::git(&integ.path, &["log", "-1", "--format=%s"]).unwrap().contains("Golden: accept"));
        let mut r = report();
        s.golden_gate(&idea, "main", &mut r, &s.worktrees.ensure_integration(&idea).unwrap()).await;
        assert!(r.gate_violations.is_empty(), "{:?}", r.gate_violations);
        assert_eq!(s.golden_gate_run(&idea).unwrap().views[0].status, ViewStatus::Approved);

        // a later, different change fails again; reject files a bug with the images attached
        *colour.lock() = [20, 200, 20];
        let mut r = report();
        s.golden_gate(&idea, "main", &mut r, &s.worktrees.ensure_integration(&idea).unwrap()).await;
        assert_eq!(r.gate_violations.len(), 1);
        let run = s.golden_gate_run(&idea).unwrap();
        let bug = s.golden_reject(&run.id, &["Main/main@32x16".into()], "sky must stay grey").unwrap().unwrap();
        let item = s.db.backlog_item(bug).unwrap().unwrap();
        assert!(item.prompt.contains("visual regression") && item.prompt.contains("sky must stay grey"));
        assert_eq!(item.refs.len(), 3);
        assert_eq!(s.golden_run(&run.id).unwrap().views[0].status, ViewStatus::Rejected);

        // non-visual features are not captured
        let idea2 = s.db.create_idea("Docs", "docs", "feature", None).unwrap();
        let i2 = s.worktrees.ensure_integration(&idea2).unwrap();
        std::fs::write(i2.path.join("NOTES.md"), "x").unwrap();
        crate::gitops::commit_paths(&i2.path, &["NOTES.md"], "notes").unwrap();
        let mut r = report();
        s.golden_gate(&idea2, "main", &mut r, &s.worktrees.ensure_integration(&idea2).unwrap()).await;
        assert!(r.gate_violations.is_empty() && s.golden_gate_run(&idea2).is_none());
        ed.abort();
        s.shutdown().await;
    }

    #[test]
    fn file_at_reads_a_committed_baseline() {
        let repo = crate::worktree::tests::init_repo();
        let root = repo.path();
        std::fs::create_dir_all(root.join("Tests/Golden/Main")).unwrap();
        let img = bytes(&RgbaImage::from_pixel(4, 4, Rgba([1, 2, 3, 255])));
        std::fs::write(root.join("Tests/Golden/Main/main@4x4.png"), &img).unwrap();
        crate::gitops::commit_paths(root, &["Tests/Golden"], "baseline").unwrap();
        assert_eq!(file_at(root, "main", "Tests/Golden/Main/main@4x4.png"), Some(img));
        assert_eq!(file_at(root, "main", "Tests/Golden/Main/missing.png"), None);
    }
}
