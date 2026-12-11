//! Animator generator and VFX generator tools (com.studio.agentbridge 0.8.0).
//!
//! * `animator_spec` — `Design/animation/<name>.toml` specs: list / get (+ plan summary and
//!   graph) / validate / save / template.
//! * `animator_build` / `animator_inspect` — build a controller in the Editor; export an
//!   existing one as a spec. `rig_setup` — Animation Rigging constraints from a spec's `[rig]`.
//! * `vfx_presets` — presets and `Design/vfx/<name>.toml` specs (list / get / validate / save /
//!   new from a preset) with a per-platform budget.
//! * `vfx_build` / `vfx_preview` — a Shuriken prefab in the Editor; preview frames as a contact
//!   sheet (and a GIF when ffmpeg is available).
//!
//! Wiring (tools.rs): `list(role)` appends [`list`]; `dispatch` routes names for which
//! [`handles`] is true to [`dispatch`]. Role allowlists live in `studio-core/src/roles.rs`.

use crate::Ctx;
use anyhow::{bail, Context, Result};
use serde_json::{json, Value};
use std::path::PathBuf;
use std::sync::Arc;
use studio_core::animator::{self, AnimatorSpec};
use studio_core::vfx::{self, Platform, VfxSpec};
use studio_core::Role;

pub struct AnimVfxTool {
    pub name: &'static str,
    pub description: &'static str,
    pub schema: fn() -> Value,
}

fn obj(props: Value, required: &[&str]) -> Value {
    json!({"type": "object", "properties": props, "required": required, "additionalProperties": false})
}

pub const TOOLS: &[AnimVfxTool] = &[
    AnimVfxTool {
        name: "animator_spec",
        description: "Animator Controller specs in Design/animation/<name>.toml. list: every spec with problems; get: one spec + its plan summary and state graph per layer; validate/save: check (and write) a spec given as `toml` text or a `spec` object; template: a starter humanoid spec (locomotion blend tree, jump/fall/land, upper-body attack layer with a generated avatar mask, foot IK + look-at rig). Spec keys: name, controller?, [[parameter]] {name, type: float|int|bool|trigger, default?}, [[layer]] {name, weight?, blending?: override|additive, mask? (Assets/….mask) | mask_parts? [Body, Head, LeftArm, RightArm, LeftFingers, RightFingers, LeftLeg, RightLeg, Root, *IK], ik_pass?, default_state?, [[layer.state]] {name, machine? (\"Combat/Combo\" sub-state machines), clip? (Assets/…/Clip.anim or Model.fbx#ClipName), blend? {type: 1d|2d-simple|2d-freeform|2d-cartesian|direct, param, param_y?, children: [{clip, threshold (1d) | position [x,y] (2d) | param (direct), speed?}]}, speed?, speed_param?, tag?}, [[layer.transition]] {from: state|Any|Entry, to: state|Exit, when: [\"Speed > 0.1\", \"Grounded\", \"!Grounded\", \"Combo == 2\", \"Jump\" (trigger)], exit_time?, duration? (s), fixed_duration?, can_transition_to_self? (Any)}}, [rig] {target, presets: [feet_ik, hands_ik, look_at], [[rig.constraint]] {type: two_bone_ik {root, mid, tip, hint?} | multi_aim {constrained, aim_axis, up_axis, min_limit, max_limit} | damped {bones, damp_position, damp_rotation}, name, weight}} — bones are @HumanBodyBones (e.g. @LeftFoot) or paths under the target. Validation flags unreachable states, unknown parameters in conditions, wrong parameter types, unordered 1d thresholds, duplicate 2d positions, transitions with neither a condition nor exit time.",
        schema: || obj(json!({
            "action": {"type":"string","enum":["list","get","validate","save","template"]},
            "name": {"type":"string","description":"get/template: spec name"},
            "toml": {"type":"string","description":"validate/save: TOML text"},
            "spec": {"type":"object","description":"validate/save: the spec as JSON (same keys as the TOML)"}
        }), &["action"]),
    },
    AnimVfxTool {
        name: "animator_build",
        description: "Build (or update in place, keeping its GUID) the Animator Controller of Design/animation/<name>.toml in the Unity Editor: parameters, layers, generated avatar masks, sub-state machines, blend trees, transitions, states laid out from the transition graph. Missing clips are reported (states stay empty) — import/fetch the clips and rebuild. Inspect the result with animator_inspect.",
        schema: || obj(json!({"name": {"type":"string"}}), &["name"]),
    },
    AnimVfxTool {
        name: "animator_inspect",
        description: "Export an existing Animator Controller (Assets/….controller) as an animator spec (TOML + JSON) — round-trips with animator_build. save:true writes it to Design/animation/<name>.toml (refused if it has errors). Nested blend trees and transitions to sub-state machines are listed in notes and skipped.",
        schema: || obj(json!({"path": {"type":"string","description":"Assets/….controller"}, "name": {"type":"string","description":"spec name (default: the controller's file name)"}, "save": {"type":"boolean"}}), &["path"]),
    },
    AnimVfxTool {
        name: "rig_setup",
        description: "Add Animation Rigging constraints to a character in the open scene (hierarchy path) or a prefab (Assets/….prefab, saved): a Rig under the Animator object, a RigBuilder layer, TwoBoneIK (feet/hands, with generated targets and hints), MultiAim look-at towards a LookAtTarget, DampedTransform chains (tails, hair). Uses the [rig] table of Design/animation/<name>.toml, or a `rig` object {target, presets, constraint: [...]}. Needs com.unity.animation.rigging (add it with unity_package_add). Re-running replaces the rig.",
        schema: || obj(json!({
            "name": {"type":"string","description":"animator spec whose [rig] to use"},
            "rig": {"type":"object","description":"inline rig {target, rig_name?, weight?, presets?, constraint?: [...]}"},
            "target": {"type":"string","description":"override the rig target"}
        }), &[]),
    },
    AnimVfxTool {
        name: "vfx_presets",
        description: "Particle effects. presets: the preset kinds (explosion, muzzle_flash, hit_spark, smoke, fire, magic_burst, trail, dust_puff, heal_aura, rain, snow) with their resolved plans' key values; list: Design/vfx/<name>.toml specs with problems; get: one spec + resolved plan + mobile/desktop budget; new: write a spec from a preset (name, preset); validate/save: a spec as `toml` text — `name`, `preset`, `prefab?` (default Assets/_Project/VFX/<name>.prefab), module overrides in the plan's shape ([main] lifetime/speed/size/rotation [min,max], color [\"#hex\",\"#hex\"], gravity, max_particles, looping, duration, simulation_space; [emission] rate, rate_over_distance, bursts [{time, count [min,max], cycles, interval}]; [shape] kind sphere|hemisphere|cone|box|circle|edge|point, radius, angle, box_size, rotation; color_over_life [{t, color, alpha}] (≤8); size_over_life [[t, mult]]; rotation_speed; [velocity] drag, orbital_y, radial, linear; [noise] strength, frequency; [renderer] mode billboard|stretched|horizontal|vertical, blend additive|alpha, length_scale, texture soft_circle|spark|smoke|ring|flare|Assets/….png; [trail]; [collision]) and [[sub_emitter]] {on birth|death|collision, preset, scale, inherit_color, overrides}. Budgets: peak particles, overdraw (screens at 8 m), texture size and sub-emitters vs mobile (300 / 1.5 / 256 / 1) and desktop (2000 / 4 / 1024 / 3) limits. Shuriken only (VFX Graph is not authored); with the Effekseer capability on, Effekseer .efk effects are the alternative.",
        schema: || obj(json!({
            "action": {"type":"string","enum":["presets","list","get","new","validate","save"]},
            "name": {"type":"string"},
            "preset": {"type":"string","description":"new: the preset to start from"},
            "toml": {"type":"string","description":"validate/save: TOML text"},
            "platform": {"type":"string","enum":["mobile","desktop","both"]}
        }), &["action"]),
    },
    AnimVfxTool {
        name: "vfx_build",
        description: "Build the effect of Design/vfx/<name>.toml as a Shuriken ParticleSystem prefab in the Unity Editor (all modules from the resolved plan, sub-emitters as child systems, shared particle materials for the render pipeline, procedural textures written to Assets/_Project/VFX/Textures/). Returns the prefab, materials and the per-platform budget. Check it with vfx_preview.",
        schema: || obj(json!({"name": {"type":"string"}, "platform": {"type":"string","enum":["mobile","desktop","both"]}}), &["name"]),
    },
    AnimVfxTool {
        name: "vfx_preview",
        description: "Simulate a built effect (vfx_build first) at evenly spaced times and render the frames into a contact sheet PNG (plus an animated GIF with gif:true when ffmpeg is installed). Returns the image paths, particle counts per frame and the budget with the real texture sizes.",
        schema: || obj(json!({
            "name": {"type":"string"},
            "frames": {"type":"integer","description":"2..48 (default 8)"},
            "size": {"type":"integer","description":"frame size in px, 64..1024 (default 320)"},
            "gif": {"type":"boolean"}
        }), &["name"]),
    },
];

/// Roles that should get each tool (mirror this in `studio-core/src/roles.rs`).
#[cfg_attr(not(test), allow(dead_code))]
pub const ROLE_TOOLS: &[(Role, &[&str])] = &[
    (Role::AnimationRigging, &["animator_spec", "animator_build", "animator_inspect", "rig_setup"]),
    (Role::UnitySystems, &["animator_spec", "animator_build", "animator_inspect", "rig_setup"]),
    (Role::UiDesign2d, &["vfx_presets", "vfx_build", "vfx_preview"]),
    (Role::Modeling3d, &["vfx_presets", "vfx_build", "vfx_preview"]),
];

#[cfg_attr(not(test), allow(dead_code))]
pub fn names() -> impl Iterator<Item = &'static str> {
    TOOLS.iter().map(|t| t.name)
}

pub fn list(role: Role) -> Vec<Value> {
    TOOLS
        .iter()
        .filter(|t| role.may_call(t.name))
        .map(|t| json!({"name": t.name, "description": t.description, "inputSchema": (t.schema)()}))
        .collect()
}

pub fn handles(name: &str) -> bool {
    TOOLS.iter().any(|t| t.name == name)
}

fn s<'a>(a: &'a Value, k: &str) -> Option<&'a str> {
    a.get(k).and_then(Value::as_str).filter(|s| !s.is_empty())
}

fn platforms(a: &Value) -> Vec<Platform> {
    match s(a, "platform") {
        Some("mobile") => vec![Platform::Mobile],
        Some("desktop") => vec![Platform::Desktop],
        _ => vec![Platform::Mobile, Platform::Desktop],
    }
}

fn spec_arg(a: &Value) -> Result<AnimatorSpec> {
    if let Some(t) = s(a, "toml") {
        return animator::parse(t);
    }
    let v = a.get("spec").filter(|v| v.is_object()).context("pass `toml` (text) or `spec` (object)")?;
    serde_json::from_value(v.clone()).map_err(|e| anyhow::anyhow!("spec: {e}"))
}

fn plan_summary(p: &animator::AnimatorPlan) -> Value {
    json!({
        "controller": p.controller_path,
        "parameters": p.parameters.iter().map(|x| json!({"name": x.name, "type": x.kind.name()})).collect::<Vec<_>>(),
        "layers": p.layers.iter().map(|l| json!({
            "name": l.name, "weight": l.weight, "blending": l.blending, "defaultState": l.default_state,
            "mask": l.mask.as_ref().map(|m| json!({"path": m.path, "parts": m.parts})),
            "machines": l.machines,
            "states": l.states.iter().map(|s| json!({"name": s.name, "machine": s.machine, "motion": match &s.motion {
                animator::MotionPlan::None => json!("none"),
                animator::MotionPlan::Clip(c) => json!(if c.clip.is_empty() { c.path.clone() } else { format!("{}#{}", c.path, c.clip) }),
                animator::MotionPlan::Blend { blend_type, param, children, .. } => json!(format!("{blend_type} by {param} ({} clips)", children.len())),
            }})).collect::<Vec<_>>(),
            "transitions": l.transitions.iter().map(|t| json!({"from": t.from, "to": t.to, "when": t.conditions.iter().map(animator::condition_text).collect::<Vec<_>>(), "exitTime": t.has_exit_time.then_some(t.exit_time), "duration": t.duration})).collect::<Vec<_>>(),
        })).collect::<Vec<_>>(),
        "clips": p.clips,
    })
}

fn graphs(spec: &AnimatorSpec, findings: &[animator::Finding]) -> Value {
    json!((0..spec.layers.len())
        .map(|i| {
            let g = animator::layer_graph(spec, i, findings);
            json!({"layer": spec.layers[i].name, "nodes": g.nodes.iter().map(|n| json!({"id": n.id, "label": n.label, "kind": n.kind, "severity": n.severity.map(|x| x.label())})).collect::<Vec<_>>(), "edges": g.edges.iter().map(|e| json!({"from": e.from, "to": e.to, "label": e.label})).collect::<Vec<_>>()})
        })
        .collect::<Vec<_>>())
}

fn findings_json(f: &[animator::Finding]) -> Value {
    json!(f.iter().map(|x| json!({"severity": x.severity.label(), "layer": x.layer, "subject": x.subject, "message": x.message})).collect::<Vec<_>>())
}

fn record(ctx: &Ctx, paths: &[String]) -> Result<()> {
    if let Some(idea) = ctx.idea.as_deref() {
        studio_core::forge::record_bridge_paths(&ctx.db, idea, ctx.role, paths)?;
    }
    Ok(())
}

fn vfx_spec_entry(ctx: &Ctx, name: &str) -> Result<(VfxSpec, vfx::VfxPlan)> {
    let e = vfx::find(&ctx.worktree, name)?;
    let spec = e.spec.with_context(|| format!("{}: {}", e.path, e.problems.join("; ")))?;
    let plan = vfx::plan(&spec)?;
    Ok((spec, plan))
}

fn budgets(p: &vfx::VfxPlan, which: &[Platform], tex: Option<u32>) -> Value {
    json!(which.iter().map(|pl| vfx::budget(p, *pl, tex)).collect::<Vec<_>>())
}

fn plan_brief(p: &vfx::VfxPlan) -> Value {
    json!({
        "kind": p.kind, "prefab": p.prefab_path, "looping": p.main.looping, "duration": p.main.duration,
        "lifetime": p.main.lifetime, "speed": p.main.speed, "size": p.main.size, "color": p.main.color,
        "maxParticles": p.main.max_particles, "rate": p.emission.rate, "bursts": p.emission.bursts.iter().map(|b| json!({"time": b.time, "count": b.count})).collect::<Vec<_>>(),
        "shape": p.shape.kind, "renderer": {"mode": p.renderer.mode, "blend": p.renderer.blend, "texture": p.renderer.texture},
        "trail": p.trail.enabled, "collision": p.collision.enabled,
        "subEmitters": p.sub_emitters.iter().map(|s| json!({"on": s.on, "kind": s.plan.kind})).collect::<Vec<_>>(),
    })
}

fn effekseer_enabled(ctx: &Ctx) -> bool {
    studio_core::capabilities::ProjectCapabilities::load(&ctx.project).map(|c| c.is_enabled("effekseer")).unwrap_or(false)
}

pub async fn dispatch(ctx: Arc<Ctx>, name: &str, a: Value) -> Result<Value> {
    match name {
        "animator_spec" => {
            let action = s(&a, "action").context("action is required")?;
            match action {
                "list" => {
                    let root = ctx.worktree.clone();
                    let l = tokio::task::spawn_blocking(move || animator::list(&root)).await?;
                    Ok(json!({"specs": l.iter().map(|e| json!({"name": e.name, "path": e.path, "layers": e.spec.as_ref().map(|s| s.layers.len()), "errors": e.errors, "warnings": e.warnings, "problems": e.problems})).collect::<Vec<_>>(), "dir": animator::SPECS_DIR}))
                }
                "get" => {
                    let n = s(&a, "name").context("name is required")?;
                    let e = animator::find(&ctx.worktree, n)?;
                    let Some(spec) = e.spec else { return Ok(json!({"path": e.path, "problems": e.problems})) };
                    let f = animator::validate(&spec);
                    let plan = animator::plan(&spec);
                    Ok(json!({
                        "path": e.path,
                        "toml": animator::to_toml(&spec)?,
                        "findings": findings_json(&f),
                        "plan": match plan { Ok(p) => plan_summary(&p), Err(err) => json!({"error": format!("{err:#}")}) },
                        "graphs": graphs(&spec, &f),
                        "rig": spec.rig.as_ref().map(|r| json!({"target": r.target, "constraints": animator::expand_rig(r).iter().map(|c| json!({"name": c.name(), "type": c.kind()})).collect::<Vec<_>>(), "problems": animator::validate_rig(r)})),
                    }))
                }
                "template" => {
                    let n = s(&a, "name").unwrap_or("Hero");
                    if !animator::valid_name(n) {
                        bail!("`{n}` is not a valid spec name");
                    }
                    Ok(json!({"toml": animator::TEMPLATE.replace("NAME", n), "next": "Replace the clip paths with your character's clips, then animator_spec {action: save, toml}."}))
                }
                "validate" | "save" => {
                    let spec = spec_arg(&a)?;
                    let f = animator::validate(&spec);
                    let errs = animator::errors(&f);
                    if action == "validate" || !errs.is_empty() {
                        if action == "save" {
                            bail!("not saved — {} error(s):\n- {}", errs.len(), errs.join("\n- "));
                        }
                        return Ok(json!({"ok": errs.is_empty(), "findings": findings_json(&f), "plan": animator::plan(&spec).ok().map(|p| plan_summary(&p)), "graphs": graphs(&spec, &f)}));
                    }
                    ctx.write_path(&animator::spec_rel(&spec.name))?;
                    let root = ctx.worktree.clone();
                    let sp = spec.clone();
                    let rel = tokio::task::spawn_blocking(move || animator::save(&root, &sp)).await??;
                    Ok(json!({"saved": rel, "findings": findings_json(&f), "next": "animator_build {name} builds it in the Editor; rig_setup {name} adds the [rig]."}))
                }
                other => bail!("unknown action `{other}` (list|get|validate|save|template)"),
            }
        }
        "animator_build" => {
            let n = s(&a, "name").context("name is required")?;
            let e = animator::find(&ctx.worktree, n)?;
            let spec = e.spec.with_context(|| format!("{}: {}", e.path, e.problems.join("; ")))?;
            let plan = animator::plan(&spec)?;
            let r = ctx.bridge().call("animator_build", json!({"plan": plan}), &ctx.bridge_opts(180)).await?.into_result()?;
            let mut paths = animator::written_paths(&plan);
            if let Some(m) = r["masks"].as_array() {
                paths.extend(m.iter().filter_map(|v| v.as_str().map(String::from)));
            }
            record(&ctx, &paths)?;
            Ok(r)
        }
        "animator_inspect" => {
            let (_, rel) = ctx.read_path(s(&a, "path").context("path is required")?)?;
            if !rel.ends_with(".controller") {
                bail!("path must be an Assets/….controller");
            }
            let stem = std::path::Path::new(&rel).file_stem().map(|x| x.to_string_lossy().replace([' ', '.'], "_")).unwrap_or_default();
            let n = s(&a, "name").map(String::from).unwrap_or(stem);
            let r = ctx.bridge().call("animator_inspect", json!({"path": rel, "name": n}), &ctx.bridge_opts(120)).await?.into_result()?;
            let p: animator::AnimatorPlan = serde_json::from_value(r["plan"].clone()).context("animator_inspect returned an unexpected plan")?;
            let spec = animator::spec_from_plan(&p);
            let f = animator::validate(&spec);
            let mut out = json!({"toml": animator::to_toml(&spec)?, "findings": findings_json(&f), "notes": r["notes"], "graphs": graphs(&spec, &f)});
            if a.get("save").and_then(Value::as_bool) == Some(true) {
                ctx.write_path(&animator::spec_rel(&spec.name))?;
                let root = ctx.worktree.clone();
                let sp = spec.clone();
                out["saved"] = json!(tokio::task::spawn_blocking(move || animator::save(&root, &sp)).await??);
            }
            Ok(out)
        }
        "rig_setup" => {
            let mut rig = match (s(&a, "name"), a.get("rig").filter(|v| v.is_object())) {
                (_, Some(r)) => serde_json::from_value::<animator::RigSpec>(r.clone()).map_err(|e| anyhow::anyhow!("rig: {e}"))?,
                (Some(n), None) => {
                    let e = animator::find(&ctx.worktree, n)?;
                    e.spec.and_then(|s| s.rig).with_context(|| format!("{} has no [rig] table", e.path))?
                }
                (None, None) => bail!("pass name (a spec with [rig]) or rig {{target, presets, constraint}}"),
            };
            if let Some(t) = s(&a, "target") {
                rig.target = t.to_owned();
            }
            let plan = animator::rig_plan(&rig)?;
            let r = ctx.bridge().call("rig_setup", json!({"plan": plan}), &ctx.bridge_opts(120)).await?.into_result()?;
            if plan.target.starts_with("Assets/") {
                record(&ctx, std::slice::from_ref(&plan.target))?;
            }
            Ok(r)
        }
        "vfx_presets" => {
            let action = s(&a, "action").context("action is required")?;
            let which = platforms(&a);
            match action {
                "presets" => Ok(json!({
                    "presets": vfx::PRESETS.iter().map(|(k, d)| {
                        let p = vfx::plan(&vfx::spec_from_preset("Preview", k)).ok();
                        json!({"preset": k, "description": d, "plan": p.as_ref().map(plan_brief), "budget": p.as_ref().map(|p| budgets(p, &which, None))})
                    }).collect::<Vec<_>>(),
                    "textures": vfx::PROCEDURAL_TEXTURES.iter().map(|(n, d)| json!({"name": n, "use": d})).collect::<Vec<_>>(),
                    "effekseer": effekseer_enabled(&ctx),
                    "note": "Shuriken only — VFX Graph assets are not generated. With the Effekseer capability on, Effekseer effects (.efk) are the alternative path (see the effekseer skill).",
                })),
                "list" => {
                    let root = ctx.worktree.clone();
                    let l = tokio::task::spawn_blocking(move || vfx::list(&root)).await?;
                    Ok(json!({"effects": l.iter().map(|e| json!({"name": e.name, "path": e.path, "preset": e.preset, "problems": e.problems})).collect::<Vec<_>>(), "dir": vfx::SPECS_DIR}))
                }
                "get" => {
                    let n = s(&a, "name").context("name is required")?;
                    let e = vfx::find(&ctx.worktree, n)?;
                    let spec = e.spec.as_ref().with_context(|| e.problems.join("; "))?;
                    let plan = vfx::plan(spec);
                    Ok(json!({
                        "path": e.path, "toml": vfx::to_toml(spec)?, "problems": e.problems,
                        "plan": plan.as_ref().ok(), "budget": plan.as_ref().ok().map(|p| budgets(p, &which, None)),
                    }))
                }
                "new" => {
                    let n = s(&a, "name").context("name is required")?;
                    let preset = s(&a, "preset").context("preset is required")?;
                    let spec = vfx::spec_from_preset(n, preset);
                    let plan = vfx::plan(&spec)?;
                    ctx.write_path(&vfx::spec_rel(n))?;
                    if ctx.worktree.join(vfx::spec_rel(n)).exists() {
                        bail!("{} exists — edit it with vfx_presets {{action: save, toml}}", vfx::spec_rel(n));
                    }
                    let root = ctx.worktree.clone();
                    let rel = tokio::task::spawn_blocking(move || vfx::save(&root, &spec)).await??;
                    Ok(json!({"saved": rel, "plan": plan_brief(&plan), "budget": budgets(&plan, &which, None), "next": "tune it (vfx_presets save with overrides), then vfx_build and vfx_preview"}))
                }
                "validate" | "save" => {
                    let t = s(&a, "toml").context("toml is required")?;
                    let spec = vfx::parse(t)?;
                    let plan = vfx::resolve(&spec);
                    let problems = match &plan {
                        Ok(p) => vfx::validate_plan(p),
                        Err(e) => vec![format!("{e:#}")],
                    };
                    if action == "validate" || !problems.is_empty() {
                        if action == "save" {
                            bail!("not saved — {} problem(s):\n- {}", problems.len(), problems.join("\n- "));
                        }
                        return Ok(json!({"ok": problems.is_empty(), "problems": problems, "plan": plan.as_ref().ok().map(plan_brief), "budget": plan.as_ref().ok().filter(|_| problems.is_empty()).map(|p| budgets(p, &which, None))}));
                    }
                    let plan = plan?;
                    ctx.write_path(&vfx::spec_rel(&spec.name))?;
                    let root = ctx.worktree.clone();
                    let rel = tokio::task::spawn_blocking(move || vfx::save(&root, &spec)).await??;
                    Ok(json!({"saved": rel, "plan": plan_brief(&plan), "budget": budgets(&plan, &which, None)}))
                }
                other => bail!("unknown action `{other}` (presets|list|get|new|validate|save)"),
            }
        }
        "vfx_build" => {
            let n = s(&a, "name").context("name is required")?;
            let (_, plan) = vfx_spec_entry(&ctx, n)?;
            let root = ctx.worktree.clone();
            let tex = vfx::procedural_textures(&plan);
            let written = tokio::task::spawn_blocking(move || studio_media::vfx_textures::ensure(&root, &tex)).await??;
            let mut r = ctx.bridge().call("vfx_build", json!({"plan": plan}), &ctx.bridge_opts(120)).await?.into_result()?;
            let mut paths = vfx::written_paths(&plan);
            paths.extend(written);
            if let Some(m) = r["materials"].as_array() {
                paths.extend(m.iter().filter_map(|v| v.as_str().map(String::from)));
            }
            paths.sort();
            paths.dedup();
            record(&ctx, &paths)?;
            r["budget"] = budgets(&plan, &platforms(&a), None);
            Ok(r)
        }
        "vfx_preview" => {
            let n = s(&a, "name").context("name is required")?;
            let (_, plan) = vfx_spec_entry(&ctx, n)?;
            let frames = a.get("frames").and_then(Value::as_u64).unwrap_or(8) as usize;
            let size = a.get("size").and_then(Value::as_u64).unwrap_or(320).clamp(64, 1024);
            let times = vfx::preview_times(&plan, frames);
            let mut r = ctx.bridge().call("vfx_preview", json!({"prefab": plan.prefab_path, "times": times, "size": size}), &ctx.bridge_opts(180)).await?.into_result()?;
            let paths: Vec<PathBuf> = r["frames"].as_array().map(|f| f.iter().filter_map(|x| x["path"].as_str().map(PathBuf::from)).collect()).unwrap_or_default();
            if paths.is_empty() {
                bail!("no frames were rendered: {}", r["frames"]);
            }
            let dir = ctx.previews_dir("vfx").join(&plan.name);
            let sheet = dir.join("contact-sheet.png");
            let (p2, s2) = (paths.clone(), sheet.clone());
            tokio::task::spawn_blocking(move || studio_media::contact_sheet::compose(&p2, 4, 1600, &s2)).await??;
            r["sheet"] = json!(sheet.to_string_lossy().replace('\\', "/"));
            if a.get("gif").and_then(Value::as_bool) == Some(true) {
                r["gif"] = match make_gif(&paths, &dir).await {
                    Ok(g) => json!(g.to_string_lossy().replace('\\', "/")),
                    Err(e) => json!({"error": format!("{e:#}")}),
                };
            }
            let tex = r["textures"].as_array().and_then(|t| t.iter().filter_map(|x| x["width"].as_u64().max(x["height"].as_u64())).max()).map(|v| v as u32);
            r["budget"] = budgets(&plan, &[Platform::Mobile, Platform::Desktop], tex);
            Ok(r)
        }
        other => bail!("unknown tool `{other}`"),
    }
}

/// Frames → `frame_NNN.png` in a fresh folder → GIF (ffmpeg palettegen/paletteuse).
async fn make_gif(frames: &[PathBuf], dir: &std::path::Path) -> Result<PathBuf> {
    let ff = studio_media::trailer::Ffmpeg::resolve(None).context("ffmpeg not found — install it (Toolchain) for GIFs; the contact sheet is still written")?;
    let seq = dir.join("frames");
    let _ = std::fs::remove_dir_all(&seq);
    std::fs::create_dir_all(&seq)?;
    for (i, f) in frames.iter().enumerate() {
        std::fs::copy(f, seq.join(format!("frame_{i:03}.png")))?;
    }
    let out = dir.join("preview.gif");
    let args = studio_media::vfx_textures::gif_from_frames_args(&seq, 10, &out);
    tokio::task::spawn_blocking(move || ff.run(&args, std::time::Duration::from_secs(60))).await??;
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tools_are_registered_for_their_roles() {
        for t in TOOLS {
            assert_eq!((t.schema)()["type"], "object");
        }
        for (role, tools) in ROLE_TOOLS {
            for t in *tools {
                assert!(handles(t), "{t}");
                assert!(role.may_call(t), "{role} should be allowed {t}");
                assert!(list(*role).iter().any(|v| v["name"] == *t), "{t} listed for {role}");
            }
        }
        assert!(!Role::QaTelemetry.may_call("vfx_build"));
        assert!(!Role::AudioSound.may_call("animator_build"));
        let g = |r: Role| studio_core::guard::WriteGuard::new(r, Some("i1"));
        assert!(g(Role::AnimationRigging).check_rel("Design/animation/Hero.toml").is_allowed());
        assert!(g(Role::UnitySystems).check_rel("Design/animation/Hero.toml").is_allowed());
        assert!(g(Role::UiDesign2d).check_rel("Design/vfx/Boom.toml").is_allowed());
        assert!(g(Role::Modeling3d).check_rel("Design/vfx/Boom.toml").is_allowed());
        assert!(!g(Role::AudioSound).check_rel("Design/vfx/Boom.toml").is_allowed());
    }

    #[test]
    fn spec_args_accept_toml_or_json() {
        let t = json!({"toml": animator::TEMPLATE.replace("NAME", "Fox")});
        let s1 = spec_arg(&t).unwrap();
        assert_eq!(s1.name, "Fox");
        let j = json!({"spec": serde_json::to_value(&s1).unwrap()});
        assert_eq!(spec_arg(&j).unwrap(), s1);
        assert!(spec_arg(&json!({})).is_err());
        let p = animator::plan(&s1).unwrap();
        let v = plan_summary(&p);
        assert_eq!(v["layers"][0]["states"][0]["motion"], "Simple1D by Speed (3 clips)");
        assert_eq!(v["layers"][0]["transitions"][0]["when"][0], "Jump");
        let g = graphs(&s1, &animator::validate(&s1));
        assert_eq!(g[0]["nodes"][0]["kind"], "entry");
        assert_eq!(platforms(&json!({"platform": "mobile"})), vec![Platform::Mobile]);
        assert_eq!(platforms(&json!({})).len(), 2);
        let b = budgets(&vfx::plan(&vfx::spec_from_preset("A", "fire")).unwrap(), &[Platform::Mobile], Some(1024));
        assert_eq!(b[0]["platform"], "mobile");
        assert_eq!(b[0]["lines"][2]["status"], "over");
    }
}
