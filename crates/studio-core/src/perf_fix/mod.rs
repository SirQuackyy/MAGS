//! Performance auto-fixer: turns what the Editor reports about a scene (`perf_scene_audit`), a
//! detailed Play Mode capture (`perf_capture_detail`) and the project's C# (pooling candidates,
//! per-frame lookups) into ranked findings with a concrete fix plan and an *estimated* gain —
//! then applies the Editor-side fixes (`perf_fix`: static batching flags, GPU instancing on
//! materials, shadows off on tiny renderers, convex mesh colliders), journals the previous values
//! for undo, and verifies them: capture before → apply one fix group → capture after → keep it only
//! when the group's target metric improved beyond the noise threshold, otherwise revert it.
//!
//! * [`rules::audit`] — pure rule engine (bridge facts → [`PerfFinding`]s), unit-tested.
//! * [`code`] — C# scans (Instantiate/Destroy churn → pooling; per-frame lookups from code health)
//!   and the Unity Systems quick-task blueprint for code fixes.
//! * [`verify`] — the keep/revert decision and the verification loop (bridge-agnostic, tested
//!   with a fake runner).
//! * Bridge glue ([`run_audit`], [`apply_fixes`], [`revert_items`], [`verify_with_bridge`]) is shared
//!   by the studio UI (Performance → Perf fixer) and the MCP tools (`perf_audit`, `perf_fix`,
//!   `perf_verify`).
//!
//! Gains are rough, documented heuristics (e.g. ~0.02 ms CPU per saved batch on desktop): they
//! rank work, the verify loop decides what stays. Nothing here opens a socket — the Unity bridge
//! is the file mailbox.

pub mod code;
pub mod rules;
pub mod verify;

use crate::engine::Studio;
use crate::unity::{CallOptions, UnityBridge};
use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::BTreeSet;
use std::path::Path;
use std::time::Duration;

pub use rules::{audit, AuditInput};
pub use verify::{judge, FixGroup, GroupOutcome, Verdict, VerifyReport};

// ------------------------------------------------------------------ bridge facts

/// One renderer in the audited scene(s) (`perf_scene_audit`).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct RendererInfo {
    /// `GlobalObjectId` string of the GameObject — what `perf_fix` targets.
    pub id: String,
    /// Hierarchy path (display only; names are not unique).
    pub path: String,
    pub scene: String,
    /// `<mesh asset path>::<mesh name>` (empty for non-mesh renderers).
    pub mesh: String,
    pub triangles: u64,
    /// Material keys (asset path, or `instance:<name>` for non-asset materials).
    pub materials: Vec<String>,
    /// `StaticEditorFlags.BatchingStatic` is set.
    pub static_batching: bool,
    /// Something probably moves it (Rigidbody, Animator, NavMeshAgent, a script on it or a
    /// parent, a moving-platform-like name). `movingReason` says what.
    pub movable: bool,
    pub moving_reason: String,
    pub casts_shadows: bool,
    /// Largest world-space bounds extent × 2 (metres).
    pub size: f64,
    pub lod_group: bool,
    pub skinned: bool,
    pub kind: String,
}

/// One material used by the audited renderers.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct MaterialInfo {
    pub key: String,
    pub name: String,
    pub shader: String,
    /// Asset path of a project shader (`Assets/…shader`), empty for built-in / package shaders.
    pub shader_path: String,
    pub instancing: bool,
    /// Hash of shader + every property value: equal signatures = duplicate materials.
    pub signature: String,
    /// Renderers using it in the audited scenes.
    pub users: u32,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct LightInfo {
    pub id: String,
    pub path: String,
    pub kind: String,
    /// `realtime` | `mixed` | `baked`.
    pub mode: String,
    pub shadows: bool,
    pub range: f64,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct BodyInfo {
    pub id: String,
    pub path: String,
    pub kinematic: bool,
    pub colliders: u32,
    /// A non-convex MeshCollider on a non-kinematic Rigidbody (PhysX rejects / slow path).
    pub non_convex_mesh: bool,
}

/// `perf_scene_audit` result.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct SceneAudit {
    pub scenes: Vec<String>,
    /// `URP` / `HDRP` / `custom:<type>` / `builtin`.
    pub pipeline: String,
    pub srp_batcher: bool,
    pub renderers: Vec<RendererInfo>,
    pub materials: Vec<MaterialInfo>,
    pub lights: Vec<LightInfo>,
    pub bodies: Vec<BodyInfo>,
    pub truncated: bool,
}

impl SceneAudit {
    pub fn is_srp(&self) -> bool {
        !self.pipeline.is_empty() && self.pipeline != "builtin"
    }
}

/// Distribution of a per-frame value.
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Dist {
    pub avg: f64,
    pub p50: f64,
    pub p95: f64,
    pub p99: f64,
    pub max: f64,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct AvgMax {
    pub avg: f64,
    pub max: f64,
}

/// Instances of a MonoBehaviour type that implements Update/FixedUpdate/LateUpdate.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct UpdateType {
    pub type_name: String,
    pub count: u32,
}

/// `perf_capture_detail` result (Play Mode, after a warm-up).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct CaptureDetail {
    pub frames: u64,
    pub scene_path: String,
    pub frame_time_ms: Dist,
    pub render_thread_ms: Option<Dist>,
    pub batches: Option<AvgMax>,
    pub set_pass_calls: Option<AvgMax>,
    pub draw_calls: Option<AvgMax>,
    pub triangles: Option<AvgMax>,
    pub gc_alloc_bytes_per_frame: Option<AvgMax>,
    pub physics_ms: Option<AvgMax>,
    pub animation_ms: Option<AvgMax>,
    pub scripts_ms: Option<AvgMax>,
    pub update_types: Vec<UpdateType>,
    /// Profiler counters/markers that were available (others report as null).
    pub markers: Vec<String>,
}

// ------------------------------------------------------------------ findings

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Impact {
    Low,
    Medium,
    High,
}

impl Impact {
    pub fn label(self) -> &'static str {
        match self {
            Impact::Low => "low",
            Impact::Medium => "medium",
            Impact::High => "high",
        }
    }
}

/// What a fix is expected to move. Lower is better for every metric.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Metric {
    FrameMs,
    RenderMs,
    Batches,
    SetPass,
    Triangles,
    GcAlloc,
    PhysicsMs,
}

impl Metric {
    pub fn label(self) -> &'static str {
        match self {
            Metric::FrameMs => "frame time p50 (ms)",
            Metric::RenderMs => "render thread p50 (ms)",
            Metric::Batches => "batches / frame",
            Metric::SetPass => "SetPass calls / frame",
            Metric::Triangles => "triangles / frame",
            Metric::GcAlloc => "GC alloc / frame (bytes)",
            Metric::PhysicsMs => "physics (ms / frame)",
        }
    }

    /// The metric's value in a capture (None when the counter was unavailable).
    pub fn value(self, c: &CaptureDetail) -> Option<f64> {
        match self {
            Metric::FrameMs => (c.frames > 0).then_some(c.frame_time_ms.p50),
            Metric::RenderMs => c.render_thread_ms.map(|d| d.p50),
            Metric::Batches => c.batches.or(c.draw_calls).map(|a| a.avg),
            Metric::SetPass => c.set_pass_calls.map(|a| a.avg),
            Metric::Triangles => c.triangles.map(|a| a.avg),
            Metric::GcAlloc => c.gc_alloc_bytes_per_frame.map(|a| a.avg),
            Metric::PhysicsMs => c.physics_ms.map(|a| a.avg),
        }
    }

    /// Relative change below which a difference is measurement noise. Counters (batches,
    /// triangles) are deterministic for a fixed camera; timings are not.
    pub fn noise(self) -> f64 {
        match self {
            Metric::Batches | Metric::SetPass | Metric::Triangles => 0.01,
            Metric::GcAlloc => 0.05,
            Metric::FrameMs | Metric::RenderMs | Metric::PhysicsMs => 0.04,
        }
    }
}

/// Editor operations `perf_fix` can apply (Undo-able, previous values journaled).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EditorOp {
    /// Set `BatchingStatic` on renderers that never move.
    StaticBatching,
    /// `Material.enableInstancing = true` on shared materials.
    EnableInstancing,
    /// `ShadowCastingMode.Off` on tiny renderers.
    ShadowsOff,
    /// `MeshCollider.convex = true` on dynamic bodies (changes the collision shape: not "safe").
    ConvexColliders,
}

impl EditorOp {
    pub fn as_str(self) -> &'static str {
        match self {
            EditorOp::StaticBatching => "static_batching",
            EditorOp::EnableInstancing => "enable_instancing",
            EditorOp::ShadowsOff => "shadows_off",
            EditorOp::ConvexColliders => "convex_colliders",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        Some(match s {
            "static_batching" => EditorOp::StaticBatching,
            "enable_instancing" => EditorOp::EnableInstancing,
            "shadows_off" => EditorOp::ShadowsOff,
            "convex_colliders" => EditorOp::ConvexColliders,
            _ => return None,
        })
    }

    /// The metric the verify loop judges this kind of fix by.
    pub fn metric(self) -> Metric {
        match self {
            EditorOp::StaticBatching | EditorOp::EnableInstancing => Metric::Batches,
            EditorOp::ShadowsOff => Metric::FrameMs,
            EditorOp::ConvexColliders => Metric::PhysicsMs,
        }
    }

    /// Material ops target material asset paths; the others GameObject ids.
    pub fn targets_materials(self) -> bool {
        matches!(self, EditorOp::EnableInstancing)
    }
}

/// A code location for a code fix.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Location {
    pub file: String,
    pub line: usize,
    pub symbol: String,
    pub note: String,
}

/// How a finding gets fixed.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum FixPlan {
    /// Applied by `perf_fix` in the Editor (targets = GameObject ids, or material paths).
    Editor { op: EditorOp, targets: Vec<String> },
    /// A C# change: done by a Unity Systems agent (quick task, or the calling agent itself).
    Code { locations: Vec<Location>, instructions: String },
    /// Another studio tool does it (e.g. `lod_group_create`, `blender_batch decimate_lods`).
    Tool { tool: String, args: Value, note: String },
    /// Needs a human / design decision (bake lighting, merge materials…).
    Manual { steps: String },
}

impl FixPlan {
    pub fn kind(&self) -> &'static str {
        match self {
            FixPlan::Editor { .. } => "editor",
            FixPlan::Code { .. } => "code",
            FixPlan::Tool { .. } => "tool",
            FixPlan::Manual { .. } => "manual",
        }
    }
}

/// Estimated effect of a fix (heuristic — the verify loop measures the real one).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Gain {
    pub metric: Metric,
    /// In the metric's unit (batches saved, triangles saved…).
    pub amount: f64,
    /// Rough CPU/GPU milliseconds per frame saved (the ranking key).
    pub ms: f64,
    pub text: String,
}

/// A target shown in the UI (id for fixes, path for humans).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Target {
    pub id: String,
    pub path: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PerfFinding {
    /// Stable id: `<rule>:<hash of targets>` (same scene state → same id).
    pub id: String,
    pub rule: String,
    pub impact: Impact,
    pub title: String,
    pub detail: String,
    /// Display targets (capped at [`MAX_TARGETS_SHOWN`]); `fix` carries all ids.
    pub targets: Vec<Target>,
    pub target_count: usize,
    pub fix: FixPlan,
    pub gain: Gain,
    /// Editor fix that cannot change gameplay behaviour (eligible for "Apply all safe").
    pub safe: bool,
}

pub const MAX_TARGETS_SHOWN: usize = 25;

/// Rules and what they look for (for the UI legend and the MCP answer).
pub const RULES: &[(&str, &str)] = &[
    ("static-batching", "renderers that never move but are not marked Batching Static"),
    ("gpu-instancing", "many copies of one mesh + material drawn without GPU instancing"),
    ("duplicate-materials", "materials with identical shader and properties that split batches"),
    ("srp-batcher", "project shaders that break the SRP Batcher (UnityPerMaterial CBUFFER)"),
    ("missing-lod", "dense meshes without a LODGroup"),
    ("tiny-shadow-casters", "small renderers that still cast shadows"),
    ("realtime-lights", "many realtime shadow-casting lights"),
    ("physics-colliders", "non-convex mesh colliders on dynamic bodies / bodies without colliders"),
    ("object-pooling", "Instantiate/Destroy in per-frame, physics or spawn methods"),
    ("hot-path-code", "per-frame lookups and allocations (from code health)"),
    ("gc-pressure", "high GC allocation per frame in the capture"),
    ("physics-cost", "high physics time per frame in the capture"),
    ("update-count", "many active MonoBehaviours with Update()"),
];

// ------------------------------------------------------------------ audit result

/// Everything the Perf fixer shows.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PerfAudit {
    pub ts_ms: i64,
    pub scenes: Vec<String>,
    pub pipeline: String,
    pub renderers: usize,
    pub materials: usize,
    pub capture: Option<CaptureDetail>,
    pub findings: Vec<PerfFinding>,
    pub notes: Vec<String>,
}

impl PerfAudit {
    pub fn safe_findings(&self) -> impl Iterator<Item = &PerfFinding> {
        self.findings.iter().filter(|f| f.safe && matches!(f.fix, FixPlan::Editor { .. }))
    }

    pub fn find(&self, id: &str) -> Option<&PerfFinding> {
        self.findings.iter().find(|f| f.id == id)
    }
}

/// Editor fixes of the chosen findings grouped per op (one `perf_fix` call / verify step each).
pub fn group_fixes<'a>(findings: impl IntoIterator<Item = &'a PerfFinding>) -> Vec<FixGroup> {
    let mut groups: Vec<FixGroup> = vec![];
    for f in findings {
        if let FixPlan::Editor { op, targets } = &f.fix {
            match groups.iter_mut().find(|g| g.op == *op) {
                Some(g) => {
                    for t in targets {
                        if !g.targets.contains(t) {
                            g.targets.push(t.clone());
                        }
                    }
                    g.findings.push(f.id.clone());
                }
                None => groups.push(FixGroup { op: *op, targets: targets.clone(), findings: vec![f.id.clone()] }),
            }
        }
    }
    groups.sort_by_key(|g| g.op);
    groups
}

/// `perf_fix` request for groups (`dryRun` validates targets without changing anything).
pub fn fix_request(groups: &[FixGroup], dry_run: bool) -> Value {
    let ops: Vec<Value> = groups
        .iter()
        .map(|g| {
            if g.op.targets_materials() {
                json!({"op": g.op.as_str(), "materials": g.targets})
            } else {
                json!({"op": g.op.as_str(), "targets": g.targets})
            }
        })
        .collect();
    json!({"ops": ops, "dryRun": dry_run})
}

/// `perf_fix` revert request: the previous values the bridge returned in `applied`.
pub fn revert_request(items: &[Value]) -> Value {
    json!({"revert": items})
}

// ------------------------------------------------------------------ journal

const JOURNAL: &str = ".gamedev-studio/perf-fixes.jsonl";

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct JournalEntry {
    pub ts_ms: i64,
    pub label: String,
    /// `applied` items from `perf_fix` (each carries its previous value).
    pub items: Vec<Value>,
}

pub fn journal_append(root: &Path, e: &JournalEntry) -> Result<()> {
    use std::io::Write;
    let p = root.join(JOURNAL);
    if let Some(d) = p.parent() {
        std::fs::create_dir_all(d)?;
    }
    let mut f = std::fs::OpenOptions::new().create(true).append(true).open(&p).with_context(|| format!("opening {}", p.display()))?;
    writeln!(f, "{}", serde_json::to_string(e)?)?;
    Ok(())
}

pub fn journal_entries(root: &Path) -> Vec<JournalEntry> {
    std::fs::read_to_string(root.join(JOURNAL)).map(|s| s.lines().filter_map(|l| serde_json::from_str(l).ok()).collect()).unwrap_or_default()
}

/// Remove the newest entry (after it was undone).
pub fn journal_pop(root: &Path) -> Result<Option<JournalEntry>> {
    let mut all = journal_entries(root);
    let last = all.pop();
    let text: String = all.iter().filter_map(|e| serde_json::to_string(e).ok()).map(|l| l + "\n").collect();
    crate::unity::atomic_write(&root.join(JOURNAL), text.as_bytes())?;
    Ok(last)
}

// ------------------------------------------------------------------ bridge glue

/// What to audit.
#[derive(Debug, Clone, Default)]
pub struct AuditRequest {
    /// Scene asset path; empty = the open scene(s).
    pub scene: Option<String>,
    /// Also run a Play Mode capture (seconds; 0 = no capture).
    pub capture_seconds: f64,
    /// Scan the project's C# for pooling / per-frame lookup fixes.
    pub code: bool,
    /// Mobile thresholds (dense meshes, lights).
    pub mobile: bool,
}

pub async fn scene_audit(bridge: &UnityBridge, opts: &CallOptions, scene: Option<&str>) -> Result<SceneAudit> {
    let mut args = json!({"limit": 20000});
    if let Some(s) = scene.filter(|s| !s.trim().is_empty()) {
        args["scenePath"] = json!(s.trim());
    }
    let v = bridge.call("perf_scene_audit", args, opts).await?.into_result()?;
    serde_json::from_value(v).context("unexpected perf_scene_audit result")
}

pub async fn capture(bridge: &UnityBridge, role: &str, scene: Option<&str>, seconds: f64, allow_batch: bool) -> Result<CaptureDetail> {
    if !(0.5..=120.0).contains(&seconds) {
        bail!("capture seconds must be in [0.5, 120]");
    }
    let mut args = json!({"seconds": seconds, "warmupSeconds": 1.5});
    if let Some(s) = scene.filter(|s| !s.trim().is_empty()) {
        args["scenePath"] = json!(s.trim());
    }
    let opts = CallOptions { timeout: Duration::from_secs(seconds as u64 + 180), role: role.into(), allow_batch };
    let v = bridge.call("perf_capture_detail", args, &opts).await?.into_result()?;
    serde_json::from_value(v).context("unexpected perf_capture_detail result")
}

/// Audit the scene (+ optional capture + C# scan) and rank the findings.
pub async fn run_audit(bridge: &UnityBridge, opts: &CallOptions, root: &Path, req: &AuditRequest) -> Result<PerfAudit> {
    let scene = scene_audit(bridge, opts, req.scene.as_deref()).await?;
    let mut notes = vec![];
    let cap = if req.capture_seconds > 0.0 {
        match capture(bridge, &opts.role, req.scene.as_deref(), req.capture_seconds, opts.allow_batch).await {
            Ok(c) => Some(c),
            Err(e) => {
                notes.push(format!("capture failed ({e:#}) — findings are from the static scene audit only"));
                None
            }
        }
    } else {
        None
    };
    let root2 = root.to_path_buf();
    let want_code = req.code;
    let (pool, hot) = tokio::task::spawn_blocking(move || {
        if want_code {
            (code::pool_candidates(&root2), code::hot_path_findings(&root2))
        } else {
            (vec![], vec![])
        }
    })
    .await?;
    let shader_lints = rules::lint_project_shaders(root, &scene);
    let input = AuditInput { scene: &scene, capture: cap.as_ref(), pool: &pool, hot: &hot, shader_lints: &shader_lints, mobile: req.mobile };
    let findings = audit(&input);
    if scene.truncated {
        notes.push("the scene audit hit its object limit — large scenes are partially covered".into());
    }
    Ok(PerfAudit {
        ts_ms: crate::db::now_ms(),
        scenes: scene.scenes.clone(),
        pipeline: scene.pipeline.clone(),
        renderers: scene.renderers.len(),
        materials: scene.materials.len(),
        capture: cap,
        findings,
        notes,
    })
}

/// Result of applying fixes.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ApplyResult {
    pub applied: Vec<Value>,
    pub errors: Vec<String>,
    /// Scenes / assets the bridge saved (record them so the merge gate keeps the changes).
    pub saved: Vec<String>,
}

fn parse_apply(r: &Value) -> ApplyResult {
    ApplyResult {
        applied: r["applied"].as_array().cloned().unwrap_or_default(),
        errors: r["errors"].as_array().map(|a| a.iter().map(|e| format!("{}: {}", e["target"].as_str().unwrap_or("?"), e["error"].as_str().unwrap_or(""))).collect()).unwrap_or_default(),
        saved: r["saved"].as_array().map(|a| a.iter().filter_map(|s| s.as_str().map(str::to_owned)).collect()).unwrap_or_default(),
    }
}

/// Apply Editor fix groups; journals the previous values under `label` (unless `dry_run`).
pub async fn apply_fixes(bridge: &UnityBridge, opts: &CallOptions, root: &Path, groups: &[FixGroup], label: &str, dry_run: bool) -> Result<ApplyResult> {
    if groups.is_empty() {
        return Ok(ApplyResult::default());
    }
    let n: usize = groups.iter().map(|g| g.targets.len()).sum();
    if n > 5000 {
        bail!("{n} targets — apply at most 5000 per call");
    }
    let r = bridge.call("perf_fix", fix_request(groups, dry_run), opts).await?.into_result()?;
    let res = parse_apply(&r);
    if !dry_run && !res.applied.is_empty() {
        journal_append(root, &JournalEntry { ts_ms: crate::db::now_ms(), label: label.into(), items: res.applied.clone() })?;
    }
    Ok(res)
}

/// Restore previous values.
pub async fn revert_items(bridge: &UnityBridge, opts: &CallOptions, items: &[Value]) -> Result<ApplyResult> {
    if items.is_empty() {
        return Ok(ApplyResult::default());
    }
    let r = bridge.call("perf_fix", revert_request(items), opts).await?.into_result()?;
    Ok(parse_apply(&r))
}

/// Undo the newest journal entry.
pub async fn undo_last(bridge: &UnityBridge, opts: &CallOptions, root: &Path) -> Result<Option<(String, ApplyResult)>> {
    let Some(e) = journal_entries(root).pop() else { return Ok(None) };
    let r = revert_items(bridge, opts, &e.items).await?;
    journal_pop(root)?;
    Ok(Some((e.label, r)))
}

/// The real runner for [`verify::verify_loop`]: Play Mode captures + `perf_fix` through the bridge.
pub struct BridgeRunner<'a> {
    pub bridge: &'a UnityBridge,
    pub opts: &'a CallOptions,
    pub scene: Option<String>,
    pub seconds: f64,
}

impl verify::Runner for BridgeRunner<'_> {
    fn capture(&mut self) -> verify::BoxFut<'_, Result<CaptureDetail>> {
        Box::pin(async move { capture(self.bridge, &self.opts.role, self.scene.as_deref(), self.seconds, self.opts.allow_batch).await })
    }

    fn apply(&mut self, g: &FixGroup) -> verify::BoxFut<'_, Result<Vec<Value>>> {
        let req = fix_request(std::slice::from_ref(g), false);
        Box::pin(async move {
            let r = self.bridge.call("perf_fix", req, self.opts).await?.into_result()?;
            let res = parse_apply(&r);
            if res.applied.is_empty() && !res.errors.is_empty() {
                bail!("perf_fix applied nothing: {}", res.errors.join("; "));
            }
            Ok(res.applied)
        })
    }

    fn revert(&mut self, items: &[Value]) -> verify::BoxFut<'_, Result<()>> {
        let req = revert_request(items);
        Box::pin(async move {
            self.bridge.call("perf_fix", req, self.opts).await?.into_result()?;
            Ok(())
        })
    }
}

/// Verify chosen Editor fixes: keep groups that improve their metric, revert the rest. Kept
/// groups are journaled (so "Undo last" still works afterwards).
pub async fn verify_with_bridge(bridge: &UnityBridge, opts: &CallOptions, root: &Path, findings: &[&PerfFinding], scene: Option<String>, seconds: f64) -> Result<VerifyReport> {
    let groups = group_fixes(findings.iter().copied());
    if groups.is_empty() {
        bail!("none of the chosen findings has an Editor fix — code / tool / manual fixes are verified with a normal profiler capture after they land");
    }
    let mut runner = BridgeRunner { bridge, opts, scene, seconds };
    let report = verify::verify_loop(&mut runner, &groups).await?;
    for g in report.groups.iter().filter(|g| g.kept && !g.items.is_empty()) {
        journal_append(root, &JournalEntry { ts_ms: crate::db::now_ms(), label: format!("verified {}", g.op.as_str()), items: g.items.clone() })?;
    }
    Ok(report)
}

/// Finding ids → findings (unknown ids are an error so agents notice stale ids).
pub fn select<'a>(audit: &'a PerfAudit, ids: &[String]) -> Result<Vec<&'a PerfFinding>> {
    let mut out = vec![];
    let mut seen = BTreeSet::new();
    for id in ids {
        let f = audit.find(id).with_context(|| format!("unknown finding `{id}` — run the audit again (ids change when the scene changes)"))?;
        if seen.insert(id) {
            out.push(f);
        }
    }
    Ok(out)
}

// ------------------------------------------------------------------ last audit cache

const LAST_AUDIT: &str = ".gamedev-studio/perf-audit.json";

/// The newest audit is cached so `perf_fix {findings:[ids]}` can resolve ids without re-auditing.
pub fn save_last(root: &Path, a: &PerfAudit) -> Result<()> {
    { let p = root.join(LAST_AUDIT); if let Some(d) = p.parent() { std::fs::create_dir_all(d)?; } crate::unity::atomic_write(&p, serde_json::to_vec(a)?.as_slice()) }
}

pub fn load_last(root: &Path) -> Option<PerfAudit> {
    serde_json::from_slice(&std::fs::read(root.join(LAST_AUDIT)).ok()?).ok()
}

// ------------------------------------------------------------------ studio (UI)

fn studio_opts(secs: u64) -> CallOptions {
    CallOptions { timeout: Duration::from_secs(secs), role: "studio".into(), allow_batch: false }
}

impl Studio {
    fn perf_bridge(&self) -> Result<UnityBridge> {
        let cfg = self.config();
        let mut b = UnityBridge::new(&self.paths.root, cfg.unity.editor_path.clone());
        b.eval_cli = cfg.unity.eval_cli.clone();
        if !b.is_online() {
            bail!("open the project in Unity — the Perf fixer reads and changes the open scenes in the running Editor");
        }
        Ok(b)
    }

    /// Performance → Perf fixer → Audit.
    pub async fn perf_audit(&self, req: AuditRequest) -> Result<PerfAudit> {
        let b = self.perf_bridge()?;
        let a = run_audit(&b, &studio_opts(300), &self.paths.root, &req).await?;
        let _ = save_last(&self.paths.root, &a);
        Ok(a)
    }

    /// Apply the Editor fixes of `findings` (journaled; "Undo last" reverts them).
    pub async fn perf_apply(&self, findings: &[PerfFinding], label: &str) -> Result<ApplyResult> {
        let b = self.perf_bridge()?;
        let groups = group_fixes(findings.iter());
        let r = apply_fixes(&b, &studio_opts(600), &self.paths.root, &groups, label, false).await?;
        self.log(crate::events::Level::Info, "perf", format!("perf fixer: applied {} change(s){}", r.applied.len(), if r.errors.is_empty() { String::new() } else { format!(", {} error(s)", r.errors.len()) }));
        Ok(r)
    }

    pub async fn perf_undo_last(&self) -> Result<Option<(String, ApplyResult)>> {
        let b = self.perf_bridge()?;
        undo_last(&b, &studio_opts(600), &self.paths.root).await
    }

    /// Capture → apply each fix group → capture → keep or revert.
    pub async fn perf_verify(&self, findings: &[PerfFinding], scene: Option<String>, seconds: f64) -> Result<VerifyReport> {
        let b = self.perf_bridge()?;
        let refs: Vec<&PerfFinding> = findings.iter().collect();
        let r = verify_with_bridge(&b, &studio_opts(900), &self.paths.root, &refs, scene, seconds).await?;
        self.log(crate::events::Level::Info, "perf", r.summary());
        Ok(r)
    }

    /// Code findings → a Unity Systems quick task (review the diff after, as with any Quick Edit).
    pub fn perf_code_fix(self: &std::sync::Arc<Self>, findings: &[PerfFinding]) -> Result<String> {
        let code: Vec<&PerfFinding> = findings.iter().filter(|f| matches!(f.fix, FixPlan::Code { .. })).collect();
        if code.is_empty() {
            bail!("choose findings with a code fix (object pooling, per-frame lookups)");
        }
        let bp = code::code_fix_blueprint(&code);
        let prompt = bp.summary.clone();
        self.start_quick_task(bp, &prompt, Some("perf-fixer".into()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn finding(id: &str, op: EditorOp, targets: &[&str]) -> PerfFinding {
        PerfFinding {
            id: id.into(),
            rule: "r".into(),
            impact: Impact::Medium,
            title: id.into(),
            detail: String::new(),
            targets: vec![],
            target_count: targets.len(),
            fix: FixPlan::Editor { op, targets: targets.iter().map(|s| s.to_string()).collect() },
            gain: Gain { metric: op.metric(), amount: 1.0, ms: 0.1, text: String::new() },
            safe: true,
        }
    }

    #[test]
    fn grouping_merges_targets_per_op() {
        let a = finding("a", EditorOp::StaticBatching, &["g1", "g2"]);
        let b = finding("b", EditorOp::StaticBatching, &["g2", "g3"]);
        let c = finding("c", EditorOp::EnableInstancing, &["Assets/M.mat"]);
        let groups = group_fixes([&a, &b, &c]);
        assert_eq!(groups.len(), 2);
        assert_eq!(groups[0].op, EditorOp::StaticBatching);
        assert_eq!(groups[0].targets, vec!["g1", "g2", "g3"]);
        assert_eq!(groups[0].findings, vec!["a", "b"]);
        let req = fix_request(&groups, true);
        assert_eq!(req["dryRun"], true);
        assert_eq!(req["ops"][0]["op"], "static_batching");
        assert_eq!(req["ops"][1]["materials"][0], "Assets/M.mat");
        assert!(req["ops"][1].get("targets").is_none());
        assert_eq!(revert_request(&[json!({"op": "shadows_off"})])["revert"][0]["op"], "shadows_off");
    }

    #[test]
    fn op_names_round_trip() {
        for op in [EditorOp::StaticBatching, EditorOp::EnableInstancing, EditorOp::ShadowsOff, EditorOp::ConvexColliders] {
            assert_eq!(EditorOp::parse(op.as_str()), Some(op));
            assert_eq!(serde_json::to_value(op).unwrap(), json!(op.as_str()));
        }
        assert_eq!(EditorOp::parse("nope"), None);
    }

    #[test]
    fn journal_round_trip_and_pop() {
        let t = tempfile::tempdir().unwrap();
        assert!(journal_entries(t.path()).is_empty());
        journal_append(t.path(), &JournalEntry { ts_ms: 1, label: "one".into(), items: vec![json!({"a": 1})] }).unwrap();
        journal_append(t.path(), &JournalEntry { ts_ms: 2, label: "two".into(), items: vec![] }).unwrap();
        assert_eq!(journal_entries(t.path()).len(), 2);
        assert_eq!(journal_pop(t.path()).unwrap().unwrap().label, "two");
        assert_eq!(journal_entries(t.path())[0].label, "one");
    }

    #[test]
    fn capture_and_audit_parse_bridge_shapes() {
        let c: CaptureDetail = serde_json::from_value(json!({
            "frames": 290, "scenePath": "Assets/S.unity",
            "frameTimeMs": {"avg": 9.1, "p50": 8.8, "p95": 12.0, "p99": 15.0, "max": 30.0},
            "renderThreadMs": null, "batches": {"avg": 420.0, "max": 460.0}, "setPassCalls": {"avg": 80.0, "max": 90.0},
            "gcAllocBytesPerFrame": {"avg": 2048.0, "max": 9000.0},
            "updateTypes": [{"typeName": "Enemy", "count": 120}], "markers": ["Main Thread", "Batches Count"]
        }))
        .unwrap();
        assert_eq!(Metric::Batches.value(&c), Some(420.0));
        assert_eq!(Metric::RenderMs.value(&c), None);
        assert_eq!(Metric::FrameMs.value(&c), Some(8.8));
        let a: SceneAudit = serde_json::from_value(json!({"scenes": ["Assets/S.unity"], "pipeline": "URP", "renderers": [{"id": "G1", "path": "Rock", "triangles": 12000}]})).unwrap();
        assert!(a.is_srp());
        assert_eq!(a.renderers[0].triangles, 12000);
    }
}
