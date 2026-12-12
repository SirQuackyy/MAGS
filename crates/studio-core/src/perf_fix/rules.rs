//! The Perf fixer's rule engine: bridge facts → ranked [`PerfFinding`]s. Pure (no I/O except
//! [`lint_project_shaders`]), deterministic, and unit-tested on synthetic scenes.
//!
//! Gains are rough per-platform heuristics that only *rank* work: ~0.02 ms CPU per saved batch
//! on desktop (0.05 on mobile), ~0.004 ms per shadow caster (0.01 mobile), ~0.01 ms per 1k
//! triangles (0.04 mobile), ~0.5 µs per active `Update()`. The verify loop measures the truth.

use super::*;
use crate::code_health::{Finding as HealthFinding, Severity};
use std::collections::BTreeMap;

/// Everything the rules look at.
pub struct AuditInput<'a> {
    pub scene: &'a SceneAudit,
    pub capture: Option<&'a CaptureDetail>,
    /// Instantiate/Destroy churn sites ([`super::code::pool_candidates`]).
    pub pool: &'a [Location],
    /// Per-frame lookup / allocation findings from code health.
    pub hot: &'a [HealthFinding],
    /// Project shaders that break the SRP Batcher.
    pub shader_lints: &'a [ShaderLint],
    /// Mobile thresholds and costs.
    pub mobile: bool,
}

/// A project shader with SRP Batcher warnings, and the materials using it.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ShaderLint {
    pub path: String,
    pub warnings: Vec<String>,
    pub materials: Vec<String>,
}

/// Platform-dependent thresholds and per-unit costs.
#[derive(Debug, Clone, Copy)]
pub struct Costs {
    pub ms_per_batch: f64,
    pub ms_per_shadow_caster: f64,
    pub ms_per_ktri: f64,
    pub dense_triangles: u64,
    pub tiny_size: f64,
    pub max_shadow_lights: usize,
    pub physics_budget_ms: f64,
}

impl Costs {
    pub fn for_platform(mobile: bool) -> Self {
        if mobile {
            Costs { ms_per_batch: 0.05, ms_per_shadow_caster: 0.01, ms_per_ktri: 0.04, dense_triangles: 3_000, tiny_size: 0.75, max_shadow_lights: 1, physics_budget_ms: 2.0 }
        } else {
            Costs { ms_per_batch: 0.02, ms_per_shadow_caster: 0.004, ms_per_ktri: 0.01, dense_triangles: 10_000, tiny_size: 0.5, max_shadow_lights: 4, physics_budget_ms: 4.0 }
        }
    }
}

/// Copies of one mesh + material needed before instancing is worth it.
pub const INSTANCING_MIN: usize = 8;
/// Small shadow casters below this count are not worth a finding.
const MIN_TINY_SHADOWS: usize = 5;
/// GC allocation per frame above which a capture finding is raised (bytes).
pub const GC_BUDGET: f64 = 1024.0;
/// Active instances of one Update() type above which an update-count finding is raised.
pub const UPDATE_COUNT_MIN: u32 = 100;
const MS_PER_UPDATE: f64 = 0.0005;

/// FNV-1a over the sorted targets: stable finding ids for the same scene state.
pub fn stable_id(rule: &str, targets: &[String]) -> String {
    let mut t: Vec<&String> = targets.iter().collect();
    t.sort();
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for s in t.iter().map(|s| s.as_bytes()).chain([rule.as_bytes()]) {
        for b in s.iter().chain([&0u8]) {
            h ^= *b as u64;
            h = h.wrapping_mul(0x0100_0000_01b3);
        }
    }
    format!("{rule}:{:010x}", h & 0xff_ffff_ffff)
}

fn shown(rs: &[&RendererInfo]) -> Vec<Target> {
    rs.iter().take(MAX_TARGETS_SHOWN).map(|r| Target { id: r.id.clone(), path: r.path.clone() }).collect()
}

fn impact_by(amount: f64, high: f64, medium: f64) -> Impact {
    if amount >= high {
        Impact::High
    } else if amount >= medium {
        Impact::Medium
    } else {
        Impact::Low
    }
}

fn round(x: f64) -> f64 {
    (x * 1000.0).round() / 1000.0
}

#[allow(clippy::too_many_arguments)]
fn finding(rule: &str, impact: Impact, title: String, detail: String, targets: Vec<Target>, count: usize, fix: FixPlan, gain: Gain, safe: bool) -> PerfFinding {
    let ids: Vec<String> = match &fix {
        FixPlan::Editor { targets, .. } => targets.clone(),
        FixPlan::Code { locations, .. } => locations.iter().map(|l| format!("{}:{}", l.file, l.line)).collect(),
        FixPlan::Tool { args, .. } => vec![args.to_string()],
        FixPlan::Manual { .. } => targets.iter().map(|t| t.id.clone()).chain([title.clone()]).collect(),
    };
    PerfFinding { id: stable_id(rule, &ids), rule: rule.into(), impact, title, detail, targets, target_count: count, fix, gain: Gain { ms: round(gain.ms), amount: round(gain.amount), ..gain }, safe }
}

fn mesh_renderer(r: &RendererInfo) -> bool {
    !r.skinned && (r.kind.is_empty() || r.kind == "MeshRenderer")
}

fn static_batching(s: &SceneAudit, c: &Costs, out: &mut Vec<PerfFinding>) {
    let mut groups: BTreeMap<&str, Vec<&RendererInfo>> = BTreeMap::new();
    let mut skipped_moving = 0;
    for r in s.renderers.iter().filter(|r| mesh_renderer(r) && !r.static_batching && r.triangles > 0) {
        if r.movable {
            skipped_moving += 1;
            continue;
        }
        let key = r.materials.first().map(String::as_str).unwrap_or("");
        groups.entry(key).or_default().push(r);
    }
    let saved: usize = groups.values().filter(|g| g.len() >= 2).map(|g| g.len() - 1).sum();
    if saved < 2 {
        return;
    }
    let rs: Vec<&RendererInfo> = groups.values().filter(|g| g.len() >= 2).flatten().copied().collect();
    let mut detail = format!(
        "{} renderer(s) share {} material(s) but are not marked Batching Static, and nothing on them or their parents suggests they move (no Rigidbody, Animator, NavMeshAgent or script). Static batching combines them into ~{} fewer draw calls.",
        rs.len(),
        groups.values().filter(|g| g.len() >= 2).count(),
        saved
    );
    if skipped_moving > 0 {
        detail.push_str(&format!(" {skipped_moving} other non-static renderer(s) were skipped because they may move."));
    }
    if s.is_srp() && s.srp_batcher {
        detail.push_str(" With the SRP Batcher on, the CPU win is smaller (SetPass calls are already cheap) — verify measures it.");
    }
    let factor = if s.is_srp() && s.srp_batcher { 0.5 } else { 1.0 };
    let ms = saved as f64 * c.ms_per_batch * factor;
    out.push(finding(
        "static-batching",
        impact_by(saved as f64, 100.0, 20.0),
        format!("Mark {} non-moving renderers Batching Static", rs.len()),
        detail,
        shown(&rs),
        rs.len(),
        FixPlan::Editor { op: EditorOp::StaticBatching, targets: rs.iter().map(|r| r.id.clone()).collect() },
        Gain { metric: Metric::Batches, amount: saved as f64, ms, text: format!("~{saved} fewer batches/frame (~{ms:.2} ms)") },
        true,
    ));
}

fn gpu_instancing(s: &SceneAudit, c: &Costs, out: &mut Vec<PerfFinding>) {
    let mats: BTreeMap<&str, &MaterialInfo> = s.materials.iter().map(|m| (m.key.as_str(), m)).collect();
    let mut groups: BTreeMap<(&str, &str), Vec<&RendererInfo>> = BTreeMap::new();
    for r in s.renderers.iter().filter(|r| mesh_renderer(r) && !r.mesh.is_empty() && !r.static_batching) {
        if let Some(m) = r.materials.first() {
            groups.entry((r.mesh.as_str(), m.as_str())).or_default().push(r);
        }
    }
    let srp = s.is_srp() && s.srp_batcher;
    let mut by_material: BTreeMap<&str, (usize, Vec<&RendererInfo>)> = BTreeMap::new();
    for ((_, mat), rs) in &groups {
        let Some(m) = mats.get(mat) else { continue };
        if rs.len() < INSTANCING_MIN || m.instancing || mat.starts_with("instance:") {
            continue;
        }
        let e = by_material.entry(mat).or_insert((0, vec![]));
        e.0 += rs.len() - 1;
        e.1.extend(rs.iter().copied());
    }
    for (mat, (saved, rs)) in by_material {
        let name = mats.get(mat).map(|m| m.name.as_str()).unwrap_or(mat);
        let factor = if srp { 0.3 } else { 1.0 };
        let ms = saved as f64 * c.ms_per_batch * factor;
        let mut detail = format!("{} renderers draw the same mesh with material {name} ({mat}) without GPU instancing. Enabling instancing on the material lets Unity draw them in a few instanced batches.", rs.len());
        if srp {
            detail.push_str(" Note: with the SRP Batcher on, SRP-Batcher-compatible shaders ignore instancing — the gain may be small; the verify loop keeps it only if batches drop.");
        }
        out.push(finding(
            "gpu-instancing",
            impact_by(saved as f64 * factor, 100.0, 20.0),
            format!("Enable GPU instancing on {name} ({} copies)", rs.len()),
            detail,
            shown(&rs),
            rs.len(),
            FixPlan::Editor { op: EditorOp::EnableInstancing, targets: vec![mat.to_owned()] },
            Gain { metric: Metric::Batches, amount: saved as f64, ms, text: format!("up to ~{saved} fewer batches/frame") },
            true,
        ));
    }
}

fn duplicate_materials(s: &SceneAudit, c: &Costs, out: &mut Vec<PerfFinding>) {
    let mut by_sig: BTreeMap<&str, Vec<&MaterialInfo>> = BTreeMap::new();
    for m in s.materials.iter().filter(|m| !m.signature.is_empty() && m.users > 0) {
        by_sig.entry(m.signature.as_str()).or_default().push(m);
    }
    for ms in by_sig.values().filter(|v| v.len() >= 2) {
        let keep = ms.iter().max_by_key(|m| m.users).map(|m| m.key.clone()).unwrap_or_default();
        let others: Vec<String> = ms.iter().map(|m| m.key.clone()).filter(|k| *k != keep).collect();
        let saved = others.len();
        let users: u32 = ms.iter().map(|m| m.users).sum();
        out.push(finding(
            "duplicate-materials",
            impact_by(saved as f64, 10.0, 3.0),
            format!("{} identical materials ({})", ms.len(), ms[0].shader),
            format!(
                "{} use the same shader and property values but are separate materials, so their {users} renderer(s) can't batch together. Reassign them to {keep} and delete the copies (instance materials usually come from scripts touching `renderer.material` — use `sharedMaterial` or MaterialPropertyBlocks).",
                ms.iter().map(|m| m.key.as_str()).collect::<Vec<_>>().join(", ")
            ),
            ms.iter().map(|m| Target { id: m.key.clone(), path: m.name.clone() }).collect(),
            ms.len(),
            FixPlan::Manual { steps: format!("Select the renderers using {} and assign {keep}; then delete the duplicates.", others.join(", ")) },
            Gain { metric: Metric::SetPass, amount: saved as f64, ms: saved as f64 * c.ms_per_batch, text: format!("~{saved} fewer material switches") },
            false,
        ));
    }
}

fn srp_batcher(s: &SceneAudit, lints: &[ShaderLint], c: &Costs, out: &mut Vec<PerfFinding>) {
    if !s.is_srp() {
        return;
    }
    let users: BTreeMap<&str, u32> = s.materials.iter().map(|m| (m.key.as_str(), m.users)).collect();
    for l in lints.iter().filter(|l| !l.warnings.is_empty()) {
        let n: u32 = l.materials.iter().map(|m| users.get(m.as_str()).copied().unwrap_or(0)).sum();
        if n == 0 {
            continue;
        }
        let mut detail = format!("{} is not SRP Batcher compatible, so the {n} renderer(s) using it fall back to the slow path: {}", l.path, l.warnings.join("; "));
        if !s.srp_batcher {
            detail.push_str(" (the SRP Batcher is currently off in the pipeline asset — turn it on too).");
        }
        out.push(finding(
            "srp-batcher",
            impact_by(n as f64, 100.0, 20.0),
            format!("Make {} SRP Batcher compatible", l.path.rsplit('/').next().unwrap_or(&l.path)),
            detail,
            l.materials.iter().map(|m| Target { id: m.clone(), path: m.clone() }).collect(),
            l.materials.len(),
            FixPlan::Tool { tool: "shader_check".into(), args: json!({"path": l.path}), note: "Declare every material property once in CBUFFER_START(UnityPerMaterial) … CBUFFER_END (HLSLINCLUDE), then shader_check — the 3D Modeling agent's shader tools do this.".into() },
            Gain { metric: Metric::SetPass, amount: n as f64, ms: n as f64 * c.ms_per_batch * 0.5, text: format!("{n} renderer(s) back on the SRP Batcher") },
            false,
        ));
    }
}

fn missing_lod(s: &SceneAudit, c: &Costs, out: &mut Vec<PerfFinding>) {
    let mut by_mesh: BTreeMap<&str, Vec<&RendererInfo>> = BTreeMap::new();
    for r in s.renderers.iter().filter(|r| !r.skinned && !r.lod_group && r.triangles >= c.dense_triangles && !r.mesh.is_empty()) {
        by_mesh.entry(r.mesh.as_str()).or_default().push(r);
    }
    let mut meshes: Vec<(&str, Vec<&RendererInfo>, u64)> = by_mesh.into_iter().map(|(m, rs)| (m, rs.clone(), rs.iter().map(|r| r.triangles).sum::<u64>())).collect();
    meshes.sort_by(|a, b| b.2.cmp(&a.2).then(a.0.cmp(b.0)));
    for (mesh, rs, total) in meshes.into_iter().take(10) {
        let asset = mesh.split("::").next().unwrap_or(mesh).to_owned();
        let saved = total as f64 * 0.5;
        let ms = saved / 1000.0 * c.ms_per_ktri;
        let glb = asset.ends_with(".glb") || asset.ends_with(".gltf");
        out.push(finding(
            "missing-lod",
            impact_by(total as f64, 500_000.0, 100_000.0),
            format!("Add LODs to {} ({} tris × {})", asset.rsplit('/').next().unwrap_or(&asset), rs[0].triangles, rs.len()),
            format!("{} renderer(s) of {mesh} draw {} triangles in total with no LODGroup. LOD1/LOD2 at ~50%/25% usually halve the triangles drawn at mid/far distance.", rs.len(), total),
            shown(&rs),
            rs.len(),
            FixPlan::Tool {
                tool: if glb { "lod_group_create".into() } else { "blender_batch".into() },
                args: if glb { json!({"model": asset}) } else { json!({"recipe": "decimate_lods", "input": asset}) },
                note: if glb { "Performance → Size → Generate LODs (meshoptimizer) builds the simplified meshes, then lod_group_create makes the LODGroup prefab.".into() } else { "blender_batch decimate_lods writes LOD1/LOD2 next to the model; then lod_group_create builds the LODGroup prefab.".into() },
            },
            Gain { metric: Metric::Triangles, amount: saved, ms, text: format!("~{:.0}k fewer triangles/frame at distance", saved / 1000.0) },
            false,
        ));
    }
}

fn tiny_shadows(s: &SceneAudit, c: &Costs, out: &mut Vec<PerfFinding>) {
    let rs: Vec<&RendererInfo> = s.renderers.iter().filter(|r| r.casts_shadows && !r.skinned && r.size > 0.0 && r.size < c.tiny_size).collect();
    if rs.len() < MIN_TINY_SHADOWS {
        return;
    }
    let ms = rs.len() as f64 * c.ms_per_shadow_caster;
    out.push(finding(
        "tiny-shadow-casters",
        impact_by(rs.len() as f64, 300.0, 50.0),
        format!("Turn off shadow casting on {} tiny renderers", rs.len()),
        format!("{} renderer(s) smaller than {:.2} m cast shadows; their shadows are a few pixels but each one is drawn again into every shadow cascade.", rs.len(), c.tiny_size),
        shown(&rs),
        rs.len(),
        FixPlan::Editor { op: EditorOp::ShadowsOff, targets: rs.iter().map(|r| r.id.clone()).collect() },
        Gain { metric: Metric::FrameMs, amount: rs.len() as f64, ms, text: format!("{} fewer shadow casters (~{ms:.2} ms)", rs.len()) },
        true,
    ));
}

fn realtime_lights(s: &SceneAudit, c: &Costs, out: &mut Vec<PerfFinding>) {
    let ls: Vec<&LightInfo> = s.lights.iter().filter(|l| l.mode == "realtime" && l.shadows && l.kind != "Directional").collect();
    if ls.len() <= c.max_shadow_lights {
        return;
    }
    let extra = ls.len() - c.max_shadow_lights;
    let ms = extra as f64 * 0.3;
    out.push(finding(
        "realtime-lights",
        if ls.len() > 2 * c.max_shadow_lights { Impact::High } else { Impact::Medium },
        format!("{} realtime shadow-casting lights", ls.len()),
        format!("Every realtime point/spot light with shadows renders the scene again into its shadow map. Budget: {} on this platform.", c.max_shadow_lights),
        ls.iter().take(MAX_TARGETS_SHOWN).map(|l| Target { id: l.id.clone(), path: l.path.clone() }).collect(),
        ls.len(),
        FixPlan::Manual { steps: "Switch fill / static lights to Mixed or Baked and bake (Lighting window, or the lighting assistant's bake), and turn shadows off on lights that don't need them.".into() },
        Gain { metric: Metric::RenderMs, amount: extra as f64, ms, text: format!("{extra} shadow map render(s) less") },
        false,
    ));
}

fn physics_colliders(s: &SceneAudit, out: &mut Vec<PerfFinding>) {
    let bad: Vec<&BodyInfo> = s.bodies.iter().filter(|b| b.non_convex_mesh && !b.kinematic).collect();
    if !bad.is_empty() {
        out.push(finding(
            "physics-colliders",
            Impact::Medium,
            format!("{} dynamic bodies with non-convex mesh colliders", bad.len()),
            "PhysX needs convex mesh colliders on non-kinematic Rigidbodies (non-convex ones are rejected or forced kinematic, and are expensive). Making them convex changes the collision shape slightly — check gameplay after.".into(),
            bad.iter().take(MAX_TARGETS_SHOWN).map(|b| Target { id: b.id.clone(), path: b.path.clone() }).collect(),
            bad.len(),
            FixPlan::Editor { op: EditorOp::ConvexColliders, targets: bad.iter().map(|b| b.id.clone()).collect() },
            Gain { metric: Metric::PhysicsMs, amount: bad.len() as f64, ms: bad.len() as f64 * 0.05, text: format!("{} cheaper collision shapes", bad.len()) },
            false,
        ));
    }
    let empty: Vec<&BodyInfo> = s.bodies.iter().filter(|b| b.colliders == 0).collect();
    if !empty.is_empty() {
        out.push(finding(
            "physics-colliders",
            Impact::Low,
            format!("{} Rigidbodies without colliders", empty.len()),
            "These bodies are simulated (gravity, integration) but can never collide — add a collider, or remove the Rigidbody if it only moves by script.".into(),
            empty.iter().take(MAX_TARGETS_SHOWN).map(|b| Target { id: b.id.clone(), path: b.path.clone() }).collect(),
            empty.len(),
            FixPlan::Manual { steps: "Add a collider or remove the Rigidbody on each listed object.".into() },
            Gain { metric: Metric::PhysicsMs, amount: empty.len() as f64, ms: empty.len() as f64 * 0.01, text: "less pointless simulation".into() },
            false,
        ));
    }
}

fn pooling(pool: &[Location], out: &mut Vec<PerfFinding>) {
    if pool.is_empty() {
        return;
    }
    let hot = pool.iter().filter(|l| l.note.contains("per-frame")).count();
    out.push(finding(
        "object-pooling",
        if hot > 0 { Impact::High } else { Impact::Medium },
        format!("Pool objects created/destroyed at {} call site(s)", pool.len()),
        "Instantiate/Destroy in per-frame, physics-callback or spawn methods allocate and fragment memory and cause GC spikes and hitches. Reuse instances from a pool instead.".into(),
        pool.iter().take(MAX_TARGETS_SHOWN).map(|l| Target { id: format!("{}:{}", l.file, l.line), path: format!("{} ({})", l.symbol, l.note) }).collect(),
        pool.len(),
        FixPlan::Code { locations: pool.to_vec(), instructions: super::code::POOLING_INSTRUCTIONS.into() },
        Gain { metric: Metric::GcAlloc, amount: pool.len() as f64, ms: pool.len() as f64 * 0.05, text: "fewer allocations and GC spikes".into() },
        false,
    ));
}

fn hot_path(hot: &[HealthFinding], out: &mut Vec<PerfFinding>) {
    if hot.is_empty() {
        return;
    }
    let max = hot.iter().map(|f| f.severity).max().unwrap_or(Severity::Low);
    let ms: f64 = hot
        .iter()
        .map(|f| match f.rule.as_str() {
            "hot-lookup" => 0.05,
            "hot-get-component" | "hot-alloc" | "hot-linq" | "hot-closure" | "hot-string" => 0.01,
            _ => 0.003,
        })
        .sum();
    let locations: Vec<Location> = hot.iter().take(100).map(|f| Location { file: f.file.clone(), line: f.line, symbol: f.symbol.clone(), note: format!("{}: {}", f.rule, f.message) }).collect();
    out.push(finding(
        "hot-path-code",
        match max {
            Severity::High => Impact::High,
            Severity::Medium => Impact::Medium,
            Severity::Low => Impact::Low,
        },
        format!("Fix {} per-frame lookup/allocation site(s)", hot.len()),
        "Code that runs every frame looks objects up (Find*, GetComponent, Camera.main) or allocates (new collections, strings, LINQ, closures). Cache references in Awake/Start and reuse buffers.".into(),
        locations.iter().take(MAX_TARGETS_SHOWN).map(|l| Target { id: format!("{}:{}", l.file, l.line), path: format!("{} — {}", l.symbol, l.note) }).collect(),
        hot.len(),
        FixPlan::Code { locations, instructions: super::code::HOT_PATH_INSTRUCTIONS.into() },
        Gain { metric: Metric::FrameMs, amount: hot.len() as f64, ms, text: format!("~{ms:.2} ms and less GC") },
        false,
    ));
}

fn capture_findings(cap: &CaptureDetail, c: &Costs, pool: &[Location], hot: &[HealthFinding], out: &mut Vec<PerfFinding>) {
    if let Some(gc) = cap.gc_alloc_bytes_per_frame.filter(|g| g.avg > GC_BUDGET) {
        let kb = gc.avg / 1024.0;
        let has_code = !pool.is_empty() || !hot.is_empty();
        out.push(finding(
            "gc-pressure",
            impact_by(kb, 32.0, 4.0),
            format!("{kb:.1} KB allocated per frame"),
            format!(
                "The capture allocated {kb:.1} KB/frame on average (peak {:.1} KB). At 60 fps that fills the heap fast and triggers GC spikes. {}",
                gc.max / 1024.0,
                if has_code { "The pooling / per-frame findings above are the likely sources." } else { "Use the Profiler's GC Alloc column (Deep Profile) to find the source." }
            ),
            vec![],
            0,
            FixPlan::Manual { steps: "Fix the object-pooling and per-frame allocation findings, then re-run the audit with a capture.".into() },
            Gain { metric: Metric::GcAlloc, amount: gc.avg, ms: gc.avg / 10240.0 * 0.1, text: format!("{kb:.1} KB/frame less garbage") },
            false,
        ));
    }
    if let Some(p) = cap.physics_ms.filter(|p| p.avg > c.physics_budget_ms) {
        out.push(finding(
            "physics-cost",
            impact_by(p.avg / c.physics_budget_ms, 2.0, 1.0),
            format!("Physics takes {:.1} ms/frame", p.avg),
            format!("Budget on this platform: {:.1} ms. Common causes: a small Fixed Timestep (many physics steps per frame), mesh colliders, many active Rigidbodies, every layer colliding with every layer.", c.physics_budget_ms),
            vec![],
            0,
            FixPlan::Manual { steps: "Raise Time.fixedDeltaTime if gameplay allows (0.02 → 0.0333), prefer primitive colliders, prune the layer collision matrix, set sleeping thresholds, disable Rigidbody interpolation where it isn't visible.".into() },
            Gain { metric: Metric::PhysicsMs, amount: p.avg - c.physics_budget_ms, ms: p.avg - c.physics_budget_ms, text: format!("back under {:.1} ms", c.physics_budget_ms) },
            false,
        ));
    }
    for u in cap.update_types.iter().filter(|u| u.count >= UPDATE_COUNT_MIN).take(5) {
        let ms = u.count as f64 * MS_PER_UPDATE;
        out.push(finding(
            "update-count",
            impact_by(u.count as f64, 1000.0, 300.0),
            format!("{} active {} with Update()", u.count, u.type_name),
            format!("Unity calls each Update() separately (native → managed). {} instances of {} could be driven by one manager loop, or disabled when far away / off-screen.", u.count, u.type_name),
            vec![],
            0,
            FixPlan::Code {
                locations: vec![Location { file: String::new(), line: 0, symbol: u.type_name.clone(), note: format!("{} instances", u.count) }],
                instructions: super::code::UPDATE_MANAGER_INSTRUCTIONS.into(),
            },
            Gain { metric: Metric::FrameMs, amount: u.count as f64, ms, text: format!("~{ms:.2} ms of call overhead") },
            false,
        ));
    }
}

/// Run every rule and rank by estimated ms saved (then impact, then id).
pub fn audit(input: &AuditInput<'_>) -> Vec<PerfFinding> {
    let c = Costs::for_platform(input.mobile);
    let s = input.scene;
    let mut out = vec![];
    static_batching(s, &c, &mut out);
    gpu_instancing(s, &c, &mut out);
    duplicate_materials(s, &c, &mut out);
    srp_batcher(s, input.shader_lints, &c, &mut out);
    missing_lod(s, &c, &mut out);
    tiny_shadows(s, &c, &mut out);
    realtime_lights(s, &c, &mut out);
    physics_colliders(s, &mut out);
    pooling(input.pool, &mut out);
    hot_path(input.hot, &mut out);
    if let Some(cap) = input.capture {
        capture_findings(cap, &c, input.pool, input.hot, &mut out);
    }
    out.sort_by(|a, b| b.gain.ms.partial_cmp(&a.gain.ms).unwrap_or(std::cmp::Ordering::Equal).then(b.impact.cmp(&a.impact)).then(a.id.cmp(&b.id)));
    out
}

/// SRP Batcher lint of every project shader the audited materials use.
pub fn lint_project_shaders(root: &Path, s: &SceneAudit) -> Vec<ShaderLint> {
    let mut by_shader: BTreeMap<&str, Vec<String>> = BTreeMap::new();
    for m in s.materials.iter().filter(|m| m.shader_path.starts_with("Assets/") && m.shader_path.ends_with(".shader")) {
        by_shader.entry(m.shader_path.as_str()).or_default().push(m.key.clone());
    }
    let mut out = vec![];
    for (path, materials) in by_shader {
        let Ok(src) = std::fs::read_to_string(root.join(path)) else { continue };
        let lint = crate::shader::lint(&src);
        let warnings: Vec<String> = lint.warnings.into_iter().filter(|w| w.contains("SRP Batcher") || w.contains("UnityPerMaterial")).collect();
        if !warnings.is_empty() {
            out.push(ShaderLint { path: path.to_owned(), warnings, materials });
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn r(id: &str, mesh: &str, mat: &str) -> RendererInfo {
        RendererInfo { id: id.into(), path: format!("World/{id}"), mesh: mesh.into(), triangles: 500, materials: vec![mat.into()], casts_shadows: true, size: 2.0, kind: "MeshRenderer".into(), ..Default::default() }
    }

    fn mat(key: &str, sig: &str, users: u32) -> MaterialInfo {
        MaterialInfo { key: key.into(), name: key.rsplit('/').next().unwrap().into(), shader: "Universal Render Pipeline/Lit".into(), signature: sig.into(), users, ..Default::default() }
    }

    fn run(s: &SceneAudit) -> Vec<PerfFinding> {
        audit(&AuditInput { scene: s, capture: None, pool: &[], hot: &[], shader_lints: &[], mobile: false })
    }

    #[test]
    fn static_batching_skips_movers_and_single_renderers() {
        let mut s = SceneAudit { pipeline: "builtin".into(), ..Default::default() };
        for i in 0..30 {
            s.renderers.push(r(&format!("rock{i}"), "Assets/Rock.fbx::Rock", "Assets/Rock.mat"));
        }
        let mut mover = r("door", "Assets/Door.fbx::Door", "Assets/Rock.mat");
        mover.movable = true;
        mover.moving_reason = "Animator".into();
        s.renderers.push(mover);
        s.renderers.push(r("lonely", "Assets/L.fbx::L", "Assets/Unique.mat"));
        let mut already = r("static", "Assets/S.fbx::S", "Assets/Rock.mat");
        already.static_batching = true;
        s.renderers.push(already);
        let f = run(&s);
        let sb = f.iter().find(|f| f.rule == "static-batching").expect("finding");
        let FixPlan::Editor { op, targets } = &sb.fix else { panic!() };
        assert_eq!(*op, EditorOp::StaticBatching);
        assert_eq!(targets.len(), 30, "only the shared non-moving group");
        assert!(!targets.contains(&"door".to_string()) && !targets.contains(&"lonely".to_string()));
        assert_eq!(sb.gain.amount, 29.0);
        assert!(sb.safe && sb.detail.contains("skipped"));
        assert_eq!(sb.targets.len(), MAX_TARGETS_SHOWN);
        // stable ids
        assert_eq!(run(&s).iter().find(|f| f.rule == "static-batching").unwrap().id, sb.id);
    }

    #[test]
    fn instancing_needs_many_copies_and_a_non_instanced_asset_material() {
        let mut s = SceneAudit { pipeline: "builtin".into(), ..Default::default() };
        for i in 0..12 {
            let mut x = r(&format!("tree{i}"), "Assets/Tree.fbx::Tree", "Assets/Tree.mat");
            x.movable = true; // swaying trees: not static-batchable, instancing still works
            s.renderers.push(x);
        }
        for i in 0..5 {
            let mut x = r(&format!("bush{i}"), "Assets/Bush.fbx::Bush", "Assets/Bush.mat");
            x.movable = true;
            s.renderers.push(x);
        }
        s.materials = vec![mat("Assets/Tree.mat", "a", 12), mat("Assets/Bush.mat", "b", 5)];
        let f = run(&s);
        let gi: Vec<_> = f.iter().filter(|f| f.rule == "gpu-instancing").collect();
        assert_eq!(gi.len(), 1, "bushes are below the threshold");
        assert!(matches!(&gi[0].fix, FixPlan::Editor { op: EditorOp::EnableInstancing, targets } if targets == &vec!["Assets/Tree.mat".to_string()]));
        s.materials[0].instancing = true;
        assert!(run(&s).iter().all(|f| f.rule != "gpu-instancing"));
        // SRP Batcher on: still reported, lower estimate
        s.materials[0].instancing = false;
        s.pipeline = "URP".into();
        s.srp_batcher = true;
        let srp = run(&s);
        let g = srp.iter().find(|f| f.rule == "gpu-instancing").unwrap();
        assert!(g.gain.ms < gi[0].gain.ms && g.detail.contains("SRP Batcher"));
    }

    #[test]
    fn duplicates_lod_shadows_lights_and_bodies() {
        let mut s = SceneAudit { pipeline: "builtin".into(), ..Default::default() };
        s.materials = vec![mat("Assets/A.mat", "same", 10), mat("Assets/A 1.mat", "same", 3), mat("Assets/B.mat", "other", 4)];
        let mut big = r("statue", "Assets/Statue.fbx::Statue", "Assets/B.mat");
        big.triangles = 80_000;
        s.renderers.push(big);
        let mut skinned = r("hero", "Assets/Hero.fbx::Hero", "Assets/B.mat");
        skinned.triangles = 90_000;
        skinned.skinned = true;
        s.renderers.push(skinned);
        for i in 0..8 {
            let mut p = r(&format!("pebble{i}"), "Assets/P.fbx::P", &format!("Assets/P{i}.mat"));
            p.size = 0.2;
            s.renderers.push(p);
        }
        for i in 0..6 {
            s.lights.push(LightInfo { id: format!("L{i}"), path: format!("Lights/L{i}"), kind: "Point".into(), mode: "realtime".into(), shadows: true, range: 10.0 });
        }
        s.lights.push(LightInfo { id: "Sun".into(), kind: "Directional".into(), mode: "realtime".into(), shadows: true, ..Default::default() });
        s.bodies = vec![BodyInfo { id: "crate".into(), path: "Crate".into(), colliders: 1, non_convex_mesh: true, ..Default::default() }, BodyInfo { id: "ghost".into(), path: "Ghost".into(), ..Default::default() }];
        let f = run(&s);
        let rules: Vec<&str> = f.iter().map(|f| f.rule.as_str()).collect();
        for want in ["duplicate-materials", "missing-lod", "tiny-shadow-casters", "realtime-lights", "physics-colliders"] {
            assert!(rules.contains(&want), "{want} in {rules:?}");
        }
        let dup = f.iter().find(|f| f.rule == "duplicate-materials").unwrap();
        assert!(matches!(&dup.fix, FixPlan::Manual { steps } if steps.contains("Assets/A 1.mat") && steps.contains("assign Assets/A.mat")));
        let lod = f.iter().find(|f| f.rule == "missing-lod").unwrap();
        assert_eq!(lod.target_count, 1, "skinned meshes are skipped");
        assert!(matches!(&lod.fix, FixPlan::Tool { tool, .. } if tool == "blender_batch"));
        let lights = f.iter().find(|f| f.rule == "realtime-lights").unwrap();
        assert_eq!(lights.target_count, 6, "directional sun not counted");
        assert_eq!(lights.impact, Impact::Medium);
        let convex = f.iter().find(|f| f.rule == "physics-colliders" && matches!(f.fix, FixPlan::Editor { .. })).unwrap();
        assert!(!convex.safe, "changes the collision shape");
        // mobile: lower dense threshold, stricter light budget
        let mut m = SceneAudit { pipeline: "builtin".into(), ..Default::default() };
        let mut mid = r("rock", "Assets/R.fbx::R", "Assets/R.mat");
        mid.triangles = 5_000;
        m.renderers.push(mid);
        assert!(audit(&AuditInput { scene: &m, capture: None, pool: &[], hot: &[], shader_lints: &[], mobile: true }).iter().any(|f| f.rule == "missing-lod"));
        assert!(run(&m).iter().all(|f| f.rule != "missing-lod"));
    }

    #[test]
    fn code_and_capture_findings_rank_by_gain() {
        let s = SceneAudit::default();
        let pool = vec![Location { file: "Assets/Gun.cs".into(), line: 12, symbol: "Gun.Update".into(), note: "Instantiate in per-frame method".into() }];
        let hot = vec![HealthFinding::new("hot-lookup", "Assets/Enemy.cs", 20, "Enemy.Update", "GameObject.Find in Update".into(), "cache it")];
        let cap = CaptureDetail {
            frames: 300,
            gc_alloc_bytes_per_frame: Some(AvgMax { avg: 40_000.0, max: 90_000.0 }),
            physics_ms: Some(AvgMax { avg: 9.0, max: 12.0 }),
            update_types: vec![UpdateType { type_name: "Enemy".into(), count: 1500 }, UpdateType { type_name: "Coin".into(), count: 20 }],
            ..Default::default()
        };
        let f = audit(&AuditInput { scene: &s, capture: Some(&cap), pool: &pool, hot: &hot, shader_lints: &[], mobile: false });
        let rules: Vec<&str> = f.iter().map(|f| f.rule.as_str()).collect();
        assert!(rules.contains(&"object-pooling") && rules.contains(&"hot-path-code") && rules.contains(&"gc-pressure") && rules.contains(&"physics-cost"));
        assert_eq!(f.iter().filter(|f| f.rule == "update-count").count(), 1, "Coin is below the threshold");
        assert_eq!(f[0].rule, "physics-cost", "largest estimated ms first: {rules:?}");
        for w in f.windows(2) {
            assert!(w[0].gain.ms >= w[1].gain.ms);
        }
        let pool_f = f.iter().find(|f| f.rule == "object-pooling").unwrap();
        assert_eq!(pool_f.impact, Impact::High, "per-frame site");
        assert!(matches!(&pool_f.fix, FixPlan::Code { locations, .. } if locations[0].line == 12));
        let gc = f.iter().find(|f| f.rule == "gc-pressure").unwrap();
        assert!(gc.detail.contains("likely sources"));
    }

    #[test]
    fn srp_batcher_finding_from_shader_lint() {
        let t = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(t.path().join("Assets/Shaders")).unwrap();
        // URP shader whose _Color is not in UnityPerMaterial
        std::fs::write(
            t.path().join("Assets/Shaders/Bad.shader"),
            "Shader \"Custom/Bad\" { Properties { _Color (\"Color\", Color) = (1,1,1,1) } SubShader { Tags { \"RenderPipeline\" = \"UniversalPipeline\" } Pass { HLSLPROGRAM\n#pragma vertex vert\n#pragma fragment frag\n#include \"Packages/com.unity.render-pipelines.universal/ShaderLibrary/Core.hlsl\"\nhalf4 _Color;\nfloat4 vert(float4 p : POSITION) : SV_POSITION { return TransformObjectToHClip(p.xyz); }\nhalf4 frag() : SV_Target { return _Color; }\nENDHLSL } } }",
        )
        .unwrap();
        let mut s = SceneAudit { pipeline: "URP".into(), srp_batcher: true, ..Default::default() };
        s.materials = vec![MaterialInfo { key: "Assets/Bad.mat".into(), shader_path: "Assets/Shaders/Bad.shader".into(), users: 40, ..Default::default() }];
        let lints = lint_project_shaders(t.path(), &s);
        assert_eq!(lints.len(), 1, "{lints:?}");
        let f = audit(&AuditInput { scene: &s, capture: None, pool: &[], hot: &[], shader_lints: &lints, mobile: false });
        let srp = f.iter().find(|f| f.rule == "srp-batcher").expect("finding");
        assert!(matches!(&srp.fix, FixPlan::Tool { tool, .. } if tool == "shader_check"));
        assert_eq!(srp.impact, Impact::Medium);
        // built-in pipeline: the SRP Batcher doesn't apply
        s.pipeline = "builtin".into();
        assert!(audit(&AuditInput { scene: &s, capture: None, pool: &[], hot: &[], shader_lints: &lints, mobile: false }).iter().all(|f| f.rule != "srp-batcher"));
    }

    #[test]
    fn stable_ids_ignore_target_order() {
        assert_eq!(stable_id("x", &["b".into(), "a".into()]), stable_id("x", &["a".into(), "b".into()]));
        assert_ne!(stable_id("x", &["a".into()]), stable_id("y", &["a".into()]));
        assert!(stable_id("static-batching", &[]).starts_with("static-batching:"));
    }
}
