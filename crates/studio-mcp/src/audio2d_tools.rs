//! Surface audio + 2D animation suite tools (com.studio.agentbridge 0.10.0).
//!
//! * `surface_audio_map` — `Design/audio/surfaces.toml`: get / coverage (surfaces × events) /
//!   default / save, and `generate` missing variations (free procedural sfxr takes or paid
//!   ElevenLabs takes after a `plan`) into the audio staging folder.
//! * `surface_audio_build` — the SurfaceAudioMap asset in the Editor; `reverb_zones_build` —
//!   AudioReverbZones per room (explicit bounds or a levelgen layout).
//! * `sprite_frames_generate` — `Design/anim2d/<Name>.toml` animation sets: new / get / list /
//!   save / plan / run (paid OpenAI image edits with the base sprite as reference) / reprocess.
//! * `spritesheet_pack` / `spritesheet_import` — grid sheet + JSON into staging; slice + clips in
//!   the Editor. `rig2d_setup` — cut-out rig prefab, or the skeletal checklist.
//!
//! Wiring (tools.rs): `list(role)` appends [`list`]; `dispatch` routes names for which
//! [`handles`] is true. Role allowlists live in `studio-core/src/roles.rs`.

use crate::Ctx;
use anyhow::{bail, Context, Result};
use serde_json::{json, Value};
use std::{path::Path, sync::Arc};
use studio_core::tool_preview;
use studio_core::anim2d::{self, Anim2dSpec};
use studio_core::surface_audio::{self as sa, GenSource, SurfaceEvent};
use studio_core::Role;

pub struct Audio2dTool {
    pub name: &'static str,
    pub description: &'static str,
    pub schema: fn() -> Value,
}

fn obj(props: Value, required: &[&str]) -> Value {
    json!({"type": "object", "properties": props, "required": required, "additionalProperties": false})
}

pub const TOOLS: &[Audio2dTool] = &[
    Audio2dTool {
        name: "surface_audio_map",
        description: "Surface-aware footsteps & impacts (Design/audio/surfaces.toml, the surface-audio starter kit). get: the map (or the 8-surface default — grass, gravel, wood, metal, stone, water, snow, carpet) + validation; coverage: the surfaces × events matrix (footstep / land / impact_light / impact_heavy: imported clips in Assets/, staged takes, target variations — 6 footsteps, 3 otherwise — status missing|thin|ok, file stem SFX_<Surface>_<Event>); default: write the default map; save: validate + write `toml`; plan / generate (audio-sound): fill missing variations into _Staging/<idea>/audio/ — source procedural (free sfxr takes tuned per surface, mastered) or elevenlabs (one paid ElevenLabs sound-effect call per take: run plan first, report the count, then generate with maxClips ≥ planned). Filters: surfaces [ids], events [names], perCell. Takes are named SFX_<Surface>_<Event>_NN so coverage finds them; submit them with submit_for_review, then surface_audio_build.",
        schema: || obj(json!({
            "action": {"type":"string","enum":["get","coverage","default","save","plan","generate"]},
            "toml": {"type":"string","description":"save: the full map as TOML"},
            "source": {"type":"string","enum":["procedural","elevenlabs"]},
            "surfaces": {"type":"array","items":{"type":"string"}},
            "events": {"type":"array","items":{"type":"string","enum":["footstep","land","impact_light","impact_heavy"]}},
            "perCell": {"type":"integer","description":"takes per cell (default: whatever is missing)"},
            "maxClips": {"type":"integer","description":"elevenlabs: spending limit for this call (must cover the plan)"},
            "seed": {"type":"integer"}
        }), &["action"]),
    },
    Audio2dTool {
        name: "surface_audio_build",
        description: "Create/update the SurfaceAudioMap asset (default Assets/_Project/Audio/SurfaceAudioMap.asset) in the open Unity Editor from Design/audio/surfaces.toml: detection keys (SurfaceType component → physics material → dominant terrain layer → tag → default surface), the imported clips of every cell, volume/pitch ranges and the runtime settings (stride, walk/run speed, impact speeds, cool-down, voice limit, occlusion). Cells without imported clips stay silent and are listed. Needs the surface-audio starter kit (unity_starter_kit_install kit=surface-audio).",
        schema: || obj(json!({"force": {"type":"boolean","description":"overwrite an asset whose “Managed By Studio” is off"}}), &[]),
    },
    Audio2dTool {
        name: "reverb_zones_build",
        description: "Place AudioReverbZones in the open scene (replaces the root object `rootName`, default ReverbZones): one per room with a preset chosen from size, shape and material (Room / Bathroom / Livingroom / Stoneroom / StoneCorridor / Hallway / CarpetedHallway / Auditorium / Hangar / Arena / Concerthall / Cave / Forest / Plain / Underwater), min distance = half the narrow extent, max = half the diagonal + 2 m. Rooms: `rooms` [{name, center [x,y,z], size [x,y,z], material}] or `layout` (a levelgen layout JSON path; same grid→world mapping as unity_level_build with cellSize, roomHeight, material). plan:true returns the zones without touching the scene.",
        schema: || obj(json!({
            "rooms": {"type":"array","items":{"type":"object"}},
            "layout": {"type":"string","description":"worktree path of a level layout JSON"},
            "cellSize": {"type":"number"}, "roomHeight": {"type":"number"},
            "material": {"type":"string","description":"stone | wood | metal | carpet | tile | concrete | outdoor | cave | water"},
            "rootName": {"type":"string"},
            "plan": {"type":"boolean"}
        }), &[]),
    },
    Audio2dTool {
        name: "sprite_frames_generate",
        description: "2D frame animations (Design/anim2d/<Name>.toml). list / get: sets with frames on disk; new: create a set (name, base sprite PNG, actions from presets idle|walk|run|jump|attack|hurt|death); save: write `toml` (actions: name, frames ≤ 24, fps, loop, description, holds; pivot bottom-center|center-of-mass|center; pixel_art; palette_lock; frame_height; pack; rig); plan: the paid calls a run makes (one OpenAI image edit per action strip, or per frame with mode per-frame) — report it first; run: generate `actions` (all by default) with the base sprite as the reference image (needs OPENAI_API_KEY; maxImages must cover the plan), then split the strip, scale to the base sprite's height, align every frame on the shared pivot and lock to the base palette → Design/anim2d/<Name>/<action>/<action>_NN.png (raw results kept in _raw/); reprocess: redo alignment / palette lock from the raw images (free). Returns an onion-skin preview of the first action.",
        schema: || obj(json!({
            "action": {"type":"string","enum":["list","get","new","save","plan","run","reprocess"]},
            "name": {"type":"string"},
            "base": {"type":"string","description":"new: base sprite PNG (worktree path)"},
            "actions": {"type":"array","items":{"type":"string"}},
            "toml": {"type":"string"},
            "maxImages": {"type":"integer"},
            "quality": {"type":"string","enum":["low","medium","high"]},
            "model": {"type":"string"}
        }), &["action"]),
    },
    Audio2dTool {
        name: "spritesheet_pack",
        description: "Pack every action's frames of Design/anim2d/<Name>.toml into one grid spritesheet (uniform cells, padding / extrude / power-of-two from [pack]) + <Name>_sheet.json (frame rects with Unity's bottom-left rects, per-frame pivots, animations with fps / loop / holds expanded) in your staging folder (_Staging/<idea>/sprites or animations). Submit the PNG with submit_for_review; after it is accepted into Assets, spritesheet_import slices it and creates the clips.",
        schema: || obj(json!({"name": {"type":"string"}}), &["name"]),
    },
    Audio2dTool {
        name: "spritesheet_import",
        description: "In the open Editor: slice an imported sheet (Assets/…png) with the rects + pivots of its <Name>_sheet.json and create one AnimationClip per action (<clipsFolder>/<Name>_<action>.anim; default Assets/_Project/Art/Animations/<Name>), optionally adding each as a state of `controller` (first action = default state).",
        schema: || obj(json!({
            "name": {"type":"string","description":"anim2d set name (finds <Name>_sheet.json next to the sheet or in staging)"},
            "sheet": {"type":"string","description":"imported sheet, Assets/…/<Name>_sheet.png"},
            "json": {"type":"string","description":"sheet JSON path (default: next to the sheet)"},
            "clipsFolder": {"type":"string"},
            "controller": {"type":"string","description":"Assets/…controller (created if missing)"}
        }), &["sheet"]),
    },
    Audio2dTool {
        name: "rig2d_setup",
        description: "2D rigs for Design/anim2d/<Name>.toml. template: write the humanoid cut-out template into the set's [rig] (fill in each part's sprite, joint and position); cutout (default): build Assets/…/<Name>_Rig.prefab — one bone transform per part with a child SpriteRenderer offset so the part's joint sits on the bone (animate bone rotations); skeletal: mesh-deform rigs (SpriteSkin bones + weights) cannot be authored from code — returns the PSD Importer + Skinning Editor checklist and which packages are missing.",
        schema: || obj(json!({
            "name": {"type":"string"},
            "mode": {"type":"string","enum":["template","cutout","skeletal"]},
            "prefab": {"type":"string","description":"default Assets/_Project/Art/Characters/<Name>/<Name>_Rig.prefab"}
        }), &["name"]),
    },
];

/// Roles that should get each tool (mirror this in `studio-core/src/roles.rs`).
#[cfg_attr(not(test), allow(dead_code))]
pub const ROLE_TOOLS: &[(Role, &[&str])] = &[
    (Role::AudioSound, &["surface_audio_map", "surface_audio_build", "reverb_zones_build"]),
    (Role::UnitySystems, &["surface_audio_map", "surface_audio_build", "reverb_zones_build"]),
    (Role::QaTelemetry, &["surface_audio_map"]),
    (Role::UiDesign2d, &["sprite_frames_generate", "spritesheet_pack", "spritesheet_import", "rig2d_setup"]),
    (Role::AnimationRigging, &["sprite_frames_generate", "spritesheet_pack", "spritesheet_import", "rig2d_setup"]),
    (Role::Orchestrator, &["surface_audio_map", "sprite_frames_generate"]),
];

/// Actions that only read (allowed for every role that has the tool).
fn read_only(tool: &str, action: &str) -> bool {
    matches!((tool, action), ("surface_audio_map", "get" | "coverage" | "plan") | ("sprite_frames_generate", "list" | "get" | "plan"))
}

#[cfg_attr(not(test), allow(dead_code))]
pub fn names() -> impl Iterator<Item = &'static str> {
    TOOLS.iter().map(|t| t.name)
}

pub fn list(role: Role) -> Vec<Value> {
    TOOLS.iter().filter(|t| role.may_call(t.name)).map(|t| json!({"name": t.name, "description": t.description, "inputSchema": (t.schema)()})).collect()
}

pub fn handles(name: &str) -> bool {
    TOOLS.iter().any(|t| t.name == name)
}

fn s<'a>(a: &'a Value, k: &str) -> Option<&'a str> {
    a.get(k).and_then(Value::as_str).filter(|s| !s.trim().is_empty())
}

fn strings(a: &Value, k: &str) -> Vec<String> {
    a.get(k).and_then(Value::as_array).map(|v| v.iter().filter_map(|x| x.as_str().map(str::to_owned)).collect()).unwrap_or_default()
}

async fn blocking<T: Send + 'static>(f: impl FnOnce() -> Result<T> + Send + 'static) -> Result<T> {
    tokio::task::spawn_blocking(f).await?
}

fn record(ctx: &Ctx, paths: &[String]) -> Result<()> {
    if let Some(idea) = ctx.idea.as_deref() {
        studio_core::forge::record_bridge_paths(&ctx.db, idea, ctx.role, paths)?;
    }
    Ok(())
}

fn map_or_default(ctx: &Ctx) -> Result<(sa::SurfaceAudioMap, bool)> {
    Ok(match sa::load(&ctx.worktree)? {
        Some(m) => (m, true),
        None => (sa::default_map(), false),
    })
}

fn cells_json(cells: &[sa::Cell]) -> Value {
    json!(cells.iter().map(|c| json!({"surface": c.surface, "event": c.event.name(), "stem": c.stem, "imported": c.imported.len(), "staged": c.staged.len(), "target": c.target, "missing": c.missing(), "status": c.status})).collect::<Vec<_>>())
}

fn findings_json(f: &[sa::Finding]) -> Value {
    json!(f.iter().map(|x| json!({"severity": x.severity, "subject": x.subject, "message": x.message})).collect::<Vec<_>>())
}

async fn surface_audio_map(ctx: Arc<Ctx>, a: Value) -> Result<Value> {
    let action = s(&a, "action").context("action is required")?;
    if !read_only("surface_audio_map", action) && !matches!(ctx.role, Role::AudioSound | Role::UnitySystems) {
        bail!("{} may only read the surface audio map (get / coverage / plan)", ctx.role);
    }
    let (map, exists) = map_or_default(&ctx)?;
    let root = ctx.worktree.clone();
    let (assets, staged) = blocking(move || Ok(sa::scan(&root))).await?;
    let cells = sa::coverage(&map, &assets, &staged);
    match action {
        "get" => Ok(json!({"path": sa::MAP_REL, "exists": exists, "toml": sa::to_toml(&map)?, "findings": findings_json(&sa::validate(&map)), "summary": sa::summarize(&cells)})),
        "coverage" => Ok(json!({"summary": sa::summarize(&cells), "cells": cells_json(&cells), "exists": exists})),
        "default" | "save" => {
            let m = if action == "default" {
                if exists {
                    bail!("{} exists — edit it with action save", sa::MAP_REL);
                }
                sa::default_map()
            } else {
                sa::parse(s(&a, "toml").context("toml is required")?)?
            };
            ctx.write_path(sa::MAP_REL)?;
            let root = ctx.worktree.clone();
            let m2 = m.clone();
            let rel = blocking(move || sa::save(&root, &m2)).await?;
            Ok(json!({"saved": rel, "findings": findings_json(&sa::validate(&m)), "next": "surface_audio_map {action: coverage} shows what is missing; generate fills it"}))
        }
        "plan" | "generate" => {
            let source = GenSource::parse(s(&a, "source").unwrap_or("procedural")).context("source must be procedural|elevenlabs")?;
            let events: Vec<SurfaceEvent> = strings(&a, "events").iter().map(|e| SurfaceEvent::parse(e).with_context(|| format!("unknown event `{e}`"))).collect::<Result<_>>()?;
            let per = a.get("perCell").and_then(Value::as_u64).map(|n| n as usize);
            let jobs = sa::generation_jobs(&cells, &strings(&a, "surfaces"), &events, per);
            let total: usize = jobs.iter().map(|j| j.count).sum();
            if action == "plan" || jobs.is_empty() {
                let cost = match source {
                    GenSource::Procedural => "free (local sfxr synthesis)".to_string(),
                    GenSource::Elevenlabs => format!("{total} paid ElevenLabs sound-effect call(s) (credits per call)"),
                };
                return Ok(json!({"jobs": jobs, "takes": total, "source": source, "cost": cost, "next": if jobs.is_empty() { "nothing missing" } else { "generate with the same filters (elevenlabs: maxClips ≥ takes)" }}));
            }
            if ctx.role != Role::AudioSound {
                bail!("only the audio-sound role generates takes (they go through the Tier-2 review)");
            }
            if total > 64 {
                bail!("{total} takes in one call — filter by surfaces / events (≤ 64 per call)");
            }
            let mut all_files = assets.clone();
            all_files.extend(staged.iter().cloned());
            match source {
                GenSource::Procedural => {
                    let (raw_dir, _) = ctx.staging_dir("raw")?;
                    let (out_dir, _) = ctx.staging_dir("")?;
                    let seed = a.get("seed").and_then(Value::as_u64).unwrap_or(0);
                    let mut takes = vec![];
                    for job in &jobs {
                        let start = sa::next_index(&all_files, &job.stem);
                        let (j2, rd, od) = (job.clone(), raw_dir.clone(), out_dir.clone());
                        let reps = blocking(move || sa::generate_procedural(&j2, start, seed, &rd, &od)).await?;
                        for r in reps {
                            let rel = ctx.rel(&r.output);
                            let _ = ctx.db.meta_set(&format!("master-kind:{rel}"), "sfx");
                            let (pass, problems) = crate::gate::audio_gate(&r.after, studio_media::audio::AudioKind::Sfx);
                            all_files.push(rel.clone());
                            takes.push(json!({"surface": job.surface, "event": job.event.name(), "path": rel, "lufs": r.after.integrated_lufs, "durationS": r.after.duration_s, "gateWillPass": pass, "gateProblems": problems}));
                        }
                    }
                    Ok(json!({"source": "procedural", "takes": takes, "next": "listen/inspect, then submit_for_review each take (assetId from the blueprint); after they are accepted run surface_audio_build"}))
                }
                GenSource::Elevenlabs => {
                    let max = a.get("maxClips").and_then(Value::as_u64).context("elevenlabs spends credits: run plan, report the cost, then pass maxClips ≥ the planned takes")? as usize;
                    if max < total {
                        bail!("this run makes {total} paid calls, over maxClips={max} — filter surfaces/events or raise maxClips after reporting the cost");
                    }
                    let mut takes = vec![];
                    for job in &jobs {
                        let sf = map.surfaces.iter().find(|x| x.id == job.surface).context("surface vanished")?;
                        let (prompt, dur) = sa::eleven_prompt(sf, job.event);
                        for _ in 0..job.count {
                            let n = sa::next_index(&all_files, &job.stem);
                            let name = format!("{}_{n:02}", job.stem);
                            let r = crate::gen::dispatch(ctx.clone(), "audio_generate", json!({"kind": "sfx", "prompt": prompt, "durationSec": dur, "name": name, "masterKind": "sfx"})).await;
                            match r {
                                Ok(v) => {
                                    if let Some(p) = v["mastered"].as_str().or(v["path"].as_str()) {
                                        all_files.push(p.to_owned());
                                    } else {
                                        all_files.push(format!("_Staging/x/audio/{name}_01.wav"));
                                    }
                                    takes.push(json!({"surface": job.surface, "event": job.event.name(), "result": v}));
                                }
                                Err(e) => {
                                    let msg = format!("{e:#}");
                                    takes.push(json!({"surface": job.surface, "event": job.event.name(), "error": msg}));
                                    if msg.contains("401") || msg.contains("402") || msg.contains("quota") || msg.contains("credits") {
                                        return Ok(json!({"source": "elevenlabs", "takes": takes, "stopped": "the API refused (key/credits) — stopped spending"}));
                                    }
                                }
                            }
                        }
                    }
                    Ok(json!({"source": "elevenlabs", "takes": takes, "next": "submit_for_review each take, then surface_audio_build after acceptance"}))
                }
            }
        }
        other => bail!("unknown action `{other}` (get|coverage|default|save|plan|generate)"),
    }
}

async fn surface_audio_build(ctx: Arc<Ctx>, a: Value) -> Result<Value> {
    let (map, _) = map_or_default(&ctx)?;
    let root = ctx.worktree.clone();
    let (assets, staged) = blocking(move || Ok(sa::scan(&root))).await?;
    let cells = sa::coverage(&map, &assets, &staged);
    let plan = sa::build_plan(&map, &cells)?;
    let mut args = serde_json::to_value(&plan)?;
    if a.get("force").and_then(Value::as_bool) == Some(true) {
        args["force"] = json!(true);
    }
    let mut r = ctx.bridge().call("surface_audio_build", args, &ctx.bridge_opts(120)).await?.into_result()?;
    record(&ctx, std::slice::from_ref(&plan.asset))?;
    r["silentCells"] = json!(plan.silent);
    Ok(r)
}

async fn reverb_zones_build(ctx: Arc<Ctx>, a: Value) -> Result<Value> {
    let rooms: Vec<sa::RoomBounds> = if let Some(l) = s(&a, "layout") {
        let (abs, _) = ctx.read_path(l)?;
        let text = std::fs::read_to_string(&abs).with_context(|| format!("read {l}"))?;
        let layout: studio_core::levelgen::Layout = serde_json::from_str(&text).context("not a levelgen layout JSON")?;
        let cs = a.get("cellSize").and_then(Value::as_f64).unwrap_or(2.0) as f32;
        let rh = a.get("roomHeight").and_then(Value::as_f64).unwrap_or(3.0) as f32;
        sa::rooms_from_layout(&layout, cs, rh, s(&a, "material").unwrap_or("stone"))
    } else {
        let v = a.get("rooms").filter(|v| v.is_array()).context("pass rooms [{name, center, size, material}] or layout")?;
        serde_json::from_value(v.clone()).map_err(|e| anyhow::anyhow!("rooms: {e}"))?
    };
    let zones = sa::reverb_plan(&rooms)?;
    if a.get("plan").and_then(Value::as_bool) == Some(true) {
        return Ok(json!({"zones": zones}));
    }
    let r = ctx.bridge().call("reverb_zones_build", json!({"zones": zones, "rootName": s(&a, "rootName").unwrap_or("ReverbZones")}), &ctx.bridge_opts(60)).await?.into_result()?;
    Ok(r)
}

fn spec_entry(ctx: &Ctx, name: &str) -> Result<Anim2dSpec> {
    let e = anim2d::find(&ctx.worktree, name)?;
    e.spec.with_context(|| format!("{}: {}", e.path, e.problems.join("; ")))
}

fn onion_preview(ctx: &Ctx, spec: &Anim2dSpec, action: &str) -> Option<std::path::PathBuf> {
    let files = anim2d::frames_on_disk(&ctx.worktree, &spec.name, action);
    let frames: Vec<image::RgbaImage> = files.iter().filter_map(|f| studio_media::sprite_ops::load(f).ok()).collect();
    if frames.is_empty() {
        return None;
    }
    let mid = frames.len() / 2;
    let img = studio_media::anim2d::onion_skin(&frames, mid, 1, 1, 0.45).ok()?;
    let scale = (256 / img.width().max(img.height()).max(1)).max(1);
    let big = image::imageops::resize(&img, img.width() * scale, img.height() * scale, image::imageops::FilterType::Nearest);
    let out = ctx.previews_dir("anim2d").join(format!("{}-{action}-onion.png", spec.name));
    std::fs::create_dir_all(out.parent()?).ok()?;
    big.save(&out).ok()?;
    Some(out)
}

async fn sprite_frames_generate(ctx: Arc<Ctx>, a: Value) -> Result<Value> {
    let action = s(&a, "action").context("action is required")?;
    if !read_only("sprite_frames_generate", action) && !matches!(ctx.role, Role::UiDesign2d | Role::AnimationRigging) {
        bail!("{} may only list / get / plan 2D animation sets", ctx.role);
    }
    match action {
        "list" => {
            let root = ctx.worktree.clone();
            let l = blocking(move || Ok(anim2d::list(&root))).await?;
            Ok(json!({"sets": l.iter().map(|e| json!({"name": e.name, "path": e.path, "frames": e.frames, "problems": e.problems})).collect::<Vec<_>>(), "presets": anim2d::ACTION_PRESETS.iter().map(|p| p.0).collect::<Vec<_>>()}))
        }
        "get" => {
            let n = s(&a, "name").context("name is required")?;
            let e = anim2d::find(&ctx.worktree, n)?;
            let Some(spec) = e.spec else { return Ok(json!({"path": e.path, "problems": e.problems})) };
            Ok(json!({"path": e.path, "toml": anim2d::to_toml(&spec)?, "problems": anim2d::validate(&spec), "frames": e.frames}))
        }
        "new" => {
            let n = s(&a, "name").context("name is required")?;
            let base = s(&a, "base").context("base (the base sprite PNG) is required")?;
            let (babs, brel) = ctx.read_path(base)?;
            if !babs.is_file() {
                bail!("`{brel}` does not exist");
            }
            let acts: Vec<String> = strings(&a, "actions");
            let acts: Vec<&str> = if acts.is_empty() { vec!["idle", "walk"] } else { acts.iter().map(String::as_str).collect() };
            for x in &acts {
                if anim2d::action_preset(x).is_none() {
                    bail!("unknown action preset `{x}` (presets: {}) — add custom actions with save", anim2d::ACTION_PRESETS.iter().map(|p| p.0).collect::<Vec<_>>().join(", "));
                }
            }
            let spec = anim2d::new_spec(n, &brel, &acts);
            ctx.write_path(&anim2d::spec_rel(n))?;
            if ctx.worktree.join(anim2d::spec_rel(n)).exists() {
                bail!("{} exists — edit it with save", anim2d::spec_rel(n));
            }
            let root = ctx.worktree.clone();
            let s2 = spec.clone();
            let rel = blocking(move || anim2d::save(&root, &s2)).await?;
            Ok(json!({"saved": rel, "plan": anim2d::gen_plan(&spec, &[])?, "next": "review the plan (paid images), then sprite_frames_generate {action: run, name, maxImages}"}))
        }
        "save" => {
            let spec = anim2d::parse(s(&a, "toml").context("toml is required")?)?;
            ctx.write_path(&anim2d::spec_rel(&spec.name))?;
            let root = ctx.worktree.clone();
            let s2 = spec.clone();
            let rel = blocking(move || anim2d::save(&root, &s2)).await?;
            Ok(json!({"saved": rel, "problems": anim2d::validate(&spec)}))
        }
        "plan" => {
            let spec = spec_entry(&ctx, s(&a, "name").context("name is required")?)?;
            Ok(json!(anim2d::gen_plan(&spec, &strings(&a, "actions"))?))
        }
        "run" | "reprocess" => {
            let spec = spec_entry(&ctx, s(&a, "name").context("name is required")?)?;
            let problems = anim2d::validate(&spec);
            if !problems.is_empty() {
                bail!("fix the set first:\n- {}", problems.join("\n- "));
            }
            let wanted = strings(&a, "actions");
            let plan = anim2d::gen_plan(&spec, &wanted)?;
            let actions: Vec<String> = {
                let mut v: Vec<String> = plan.calls.iter().map(|c| c.action.clone()).collect();
                v.dedup();
                v
            };
            for act in &actions {
                ctx.write_path(&format!("{}/.probe", anim2d::frames_dir_rel(&spec.name, act)))?;
            }
            ctx.write_path(&anim2d::raw_rel(&spec.name, "probe", 0))?;
            let frame_count: usize = spec.actions.iter().filter(|action| actions.contains(&action.name))
                .map(|action| action.frames as usize).sum();
            let snapshot = (frame_count <= tool_preview::MAX_ANIMATION_PREVIEW_FRAMES && ctx.idea.is_some())
                .then(|| tempfile::Builder::new().prefix("mags-animation-frames-").tempdir())
                .transpose()
                .unwrap_or_else(|error| {
                    tracing::warn!(%error, "Could not prepare the animation frame preview");
                    None
                });
            let snapshot_path = snapshot.as_ref().map(|dir| dir.path().to_owned());
            let mut reports = vec![];
            if action == "run" {
                let max = a.get("maxImages").and_then(Value::as_u64).context("run spends money: call plan, report the image count, then pass maxImages ≥ plan.images")? as usize;
                if max < plan.images {
                    bail!("this run makes {} paid image generations, over maxImages={max}", plan.images);
                }
                let key = studio_media::genapi::api_key(studio_media::imagegen::KEY_ENV)?;
                let hints = studio_media::imagegen::load_hints(&ctx.worktree.join(".gamedev-agent/style-bible"))?;
                let model = s(&a, "model").unwrap_or(studio_media::imagegen::DEFAULT_MODEL).to_owned();
                let quality = s(&a, "quality").unwrap_or("medium").to_owned();
                for act in &actions {
                    let (root, sp, act2, k, m, q, h) = (ctx.worktree.clone(), spec.clone(), act.clone(), key.clone(), model.clone(), quality.clone(), hints.clone());
                    let snapshot = snapshot_path.clone();
                    reports.push(blocking(move || {
                        anim2d::generate_action(&root, &sp, &act2, &k, &m, &q, h.as_ref(), snapshot.as_deref())
                    }).await?);
                }
            } else {
                for act in &actions {
                    let (root, sp, act2) = (ctx.worktree.clone(), spec.clone(), act.clone());
                    let snapshot = snapshot_path.clone();
                    reports.push(blocking(move || {
                        anim2d::reprocess(&root, &sp, &act2, snapshot.as_deref())
                    }).await?);
                }
            }
            let preview = match (snapshot, ctx.idea.as_deref()) {
                (Some(snapshot), Some(idea)) if reports.iter().all(|report| report.snapshot_ready) => {
                    let idea = idea.to_owned();
                    let project = ctx.project.clone();
                    let worktree = ctx.worktree.clone();
                    let role = ctx.role;
                    let paths: Vec<String> = reports.iter().flat_map(|report| &report.frames)
                        .filter_map(|frame| Path::new(frame).file_name()?.to_str().map(str::to_owned)).collect();
                    blocking(move || {
                        let paths: Vec<_> = paths.iter().map(String::as_str).collect();
                        tool_preview::write_animation_frames(&project, &worktree, &idea, role, snapshot.path(), &paths)
                    }).await.map_err(|error| {
                        tracing::warn!(%error, "Could not save the animation frame preview");
                    }).ok()
                }
                _ => None,
            };
            let mut out = json!({"reports": reports, "next": "Inspect the processed frames, then pack a sheet for review."});
            if let Some(preview) = preview {
                out["previewReceipt"] = json!(preview);
            } else {
                let reason = if ctx.idea.is_none() {
                    "Open a managed workflow to save an interactive preview."
                } else if frame_count > tool_preview::MAX_ANIMATION_PREVIEW_FRAMES {
                    "A saved preview supports up to 64 frames. Select fewer actions to inspect."
                } else {
                    "The interactive preview could not be saved."
                };
                out["previewStatus"] = json!(format!("Processed frames are on disk. {reason}"));
            }
            if let Some(p) = actions.first().and_then(|act| onion_preview(&ctx, &spec, act)) {
                out["__image"] = json!(p);
            }
            Ok(out)
        }
        other => bail!("unknown action `{other}` (list|get|new|save|plan|run|reprocess)"),
    }
}

async fn spritesheet_pack(ctx: Arc<Ctx>, a: Value) -> Result<Value> {
    let spec = spec_entry(&ctx, s(&a, "name").context("name is required")?)?;
    anyhow::ensure!(anim2d::valid_name(&spec.name), "Invalid animation sheet name");
    let (staging, rel) = ctx.staging_dir("")?;
    blocking(move || {
        let (sheet, _) = ctx.write_path(&format!("{rel}/{}_sheet.png", spec.name))?;
        let (manifest, _) = ctx.write_path(&format!("{rel}/{}_sheet.json", spec.name))?;
        std::fs::create_dir_all(&staging)?;
        let scratch = tempfile::Builder::new().prefix(".pack-").tempdir_in(staging)?;
        let (rep, doc) = anim2d::pack_sheet_to(&ctx.worktree, &spec, scratch.path(), &rel)?;
        let receipt = studio_core::tool_preview::write_animation_sheet(
            &ctx.project, &ctx.worktree, ctx.idea.as_deref().context("Missing workflow")?,
            ctx.role, scratch.path(), &rep.sheet,
        );
        std::fs::rename(scratch.path().join(&rep.sheet), &sheet)?;
        std::fs::rename(scratch.path().join(&rep.json), &manifest)?;
        let mut result = json!({
            "report": rep,
            "animations": doc.animations.iter().map(|clip| json!({
                "name": clip.name, "frames": clip.frames.len(), "fps": clip.fps, "loop": clip.looping,
            })).collect::<Vec<_>>(),
            "next": "Review the packed animation. Submit the sheet PNG with its JSON beside it, then use spritesheet_import after approval.",
        });
        match receipt {
            Ok(receipt) => result["previewReceipt"] = json!(receipt),
            Err(error) => {
                tracing::warn!(%error, "Could not record animation sheet preview");
                result["previewStatus"] = json!("Exact saved preview unavailable. The sheet was packed.");
            }
        }
        Ok(result)
    }).await
}

async fn spritesheet_import(ctx: Arc<Ctx>, a: Value) -> Result<Value> {
    let (sabs, sheet) = ctx.read_path(s(&a, "sheet").context("sheet is required")?)?;
    let json_path = match s(&a, "json") {
        Some(j) => ctx.read_path(j)?.0,
        None => sabs.with_extension("json"),
    };
    let text = std::fs::read_to_string(&json_path).with_context(|| format!("no sheet JSON at {} — pass json", ctx.rel(&json_path)))?;
    let doc: anim2d::SheetDoc = serde_json::from_str(&text).context("not a studio sheet JSON")?;
    let name = s(&a, "name").unwrap_or(&doc.name).to_owned();
    let clips = s(&a, "clipsFolder").map(String::from).unwrap_or_else(|| format!("Assets/_Project/Art/Animations/{name}"));
    let plan = anim2d::import_plan(&doc, &sheet, &clips, s(&a, "controller"))?;
    let r = ctx.bridge().call("spritesheet_import", plan, &ctx.bridge_opts(180)).await?.into_result()?;
    let mut paths: Vec<String> = r["clips"].as_array().map(|c| c.iter().filter_map(|x| x["clip"].as_str().map(String::from)).collect()).unwrap_or_default();
    if let Some(c) = s(&a, "controller") {
        paths.push(c.to_owned());
    }
    paths.push(sheet);
    record(&ctx, &paths)?;
    Ok(r)
}

async fn rig2d_setup(ctx: Arc<Ctx>, a: Value) -> Result<Value> {
    let name = s(&a, "name").context("name is required")?;
    let mut spec = spec_entry(&ctx, name)?;
    match s(&a, "mode").unwrap_or("cutout") {
        "template" => {
            if spec.rig.as_ref().is_some_and(|r| !r.parts.is_empty()) {
                bail!("{} already has a [rig] — edit it with sprite_frames_generate save", anim2d::spec_rel(name));
            }
            spec.rig = Some(anim2d::humanoid_template());
            ctx.write_path(&anim2d::spec_rel(name))?;
            let root = ctx.worktree.clone();
            let s2 = spec.clone();
            let rel = blocking(move || anim2d::save(&root, &s2)).await?;
            Ok(json!({"saved": rel, "parts": spec.rig.as_ref().map(|r| r.parts.len()), "next": "set each [[rig.part]] sprite (Assets/… after import), joint (0..1 in the part sprite) and position (pixels from the parent joint), then rig2d_setup {mode: cutout}"}))
        }
        "skeletal" => {
            let psd = spec.rig.as_ref().map(|r| r.psd.clone()).unwrap_or_default();
            Ok(json!({
                "automatic": false,
                "why": "com.unity.2d.animation authors SpriteSkin weights only through its Skinning Editor (the weight generator is internal), so mesh-deform rigs are set up by hand",
                "checklist": anim2d::skeletal_checklist(&psd, anim2d::has_package(&ctx.worktree, "com.unity.2d.animation"), anim2d::has_package(&ctx.worktree, "com.unity.2d.psdimporter")),
            }))
        }
        "cutout" => {
            let rig = spec.rig.clone().context("no [rig] in the set — run rig2d_setup {mode: template} first")?;
            let prefab = s(&a, "prefab").map(String::from).unwrap_or_else(|| format!("Assets/_Project/Art/Characters/{name}/{name}_Rig.prefab"));
            let plan = anim2d::rig_plan(&spec, &rig, &prefab)?;
            let r = ctx.bridge().call("rig2d_setup", plan, &ctx.bridge_opts(120)).await?.into_result()?;
            record(&ctx, std::slice::from_ref(&prefab))?;
            Ok(r)
        }
        other => bail!("unknown mode `{other}` (template|cutout|skeletal)"),
    }
}

pub async fn dispatch(ctx: Arc<Ctx>, name: &str, a: Value) -> Result<Value> {
    match name {
        "surface_audio_map" => surface_audio_map(ctx, a).await,
        "surface_audio_build" => surface_audio_build(ctx, a).await,
        "reverb_zones_build" => reverb_zones_build(ctx, a).await,
        "sprite_frames_generate" => sprite_frames_generate(ctx, a).await,
        "spritesheet_pack" => spritesheet_pack(ctx, a).await,
        "spritesheet_import" => spritesheet_import(ctx, a).await,
        "rig2d_setup" => rig2d_setup(ctx, a).await,
        other => bail!("unknown tool `{other}`"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ctx(root: &std::path::Path, role: Role, idea: Option<&str>) -> Arc<Ctx> {
        let args = crate::Args { project: root.to_path_buf(), worktree: Some(root.to_path_buf()), role: role.dir().into(), idea: idea.map(String::from), persona: None };
        Arc::new(Ctx::new(&args).unwrap())
    }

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
        assert!(!Role::Modeling3d.may_call("surface_audio_build"));
        let g = |r: Role| studio_core::guard::WriteGuard::new(r, Some("i1"));
        assert!(g(Role::AudioSound).check_rel(sa::MAP_REL).is_allowed());
        assert!(g(Role::UnitySystems).check_rel(sa::MAP_REL).is_allowed());
        assert!(g(Role::UiDesign2d).check_rel("Design/anim2d/Hero.toml").is_allowed());
        assert!(g(Role::AnimationRigging).check_rel("Design/anim2d/Hero/walk/walk_01.png").is_allowed());
        assert!(!g(Role::QaTelemetry).check_rel(sa::MAP_REL).is_allowed());
        assert!(read_only("surface_audio_map", "coverage") && !read_only("surface_audio_map", "generate"));
    }

    #[tokio::test]
    async fn surface_map_flow_without_unity() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let qa = ctx(root, Role::QaTelemetry, Some("i1"));
        let cov = surface_audio_map(qa.clone(), json!({"action": "coverage"})).await.unwrap();
        assert_eq!(cov["summary"]["cells"], 32);
        assert_eq!(cov["exists"], false);
        assert!(surface_audio_map(qa.clone(), json!({"action": "default"})).await.unwrap_err().to_string().contains("may only read"));
        let audio = ctx(root, Role::AudioSound, Some("i1"));
        let saved = surface_audio_map(audio.clone(), json!({"action": "default"})).await.unwrap();
        assert_eq!(saved["saved"], sa::MAP_REL);
        let plan = surface_audio_map(audio.clone(), json!({"action": "plan", "surfaces": ["grass"], "events": ["footstep"], "source": "elevenlabs"})).await.unwrap();
        assert_eq!(plan["takes"], 6);
        assert!(plan["cost"].as_str().unwrap().contains("6 paid"));
        // paid generation needs a limit
        let err = surface_audio_map(audio.clone(), json!({"action": "generate", "surfaces": ["grass"], "events": ["footstep"], "source": "elevenlabs"})).await.unwrap_err();
        assert!(err.to_string().contains("maxClips"));
        let err = surface_audio_map(audio.clone(), json!({"action": "generate", "surfaces": ["grass"], "events": ["footstep"], "source": "elevenlabs", "maxClips": 2})).await.unwrap_err();
        assert!(err.to_string().contains("over maxClips"));
        // free procedural takes land in staging and are counted
        let g = surface_audio_map(audio.clone(), json!({"action": "generate", "surfaces": ["wood"], "events": ["land"], "perCell": 2})).await.unwrap();
        let takes = g["takes"].as_array().unwrap();
        assert_eq!(takes.len(), 2);
        assert_eq!(takes[0]["path"], "_Staging/i1/audio/SFX_Wood_Land_01.wav");
        assert_eq!(takes[1]["path"], "_Staging/i1/audio/SFX_Wood_Land_02.wav");
        let cov = surface_audio_map(qa, json!({"action": "coverage"})).await.unwrap();
        let cell = cov["cells"].as_array().unwrap().iter().find(|c| c["surface"] == "wood" && c["event"] == "land").unwrap().clone();
        assert_eq!((cell["staged"].clone(), cell["status"].clone()), (json!(2), json!("thin")));
        // numbering continues after existing takes
        let g2 = surface_audio_map(audio.clone(), json!({"action": "generate", "surfaces": ["wood"], "events": ["land"], "perCell": 1})).await.unwrap();
        assert_eq!(g2["takes"][0]["path"], "_Staging/i1/audio/SFX_Wood_Land_03.wav");
        // unity-systems may edit the map but not generate takes
        let us = ctx(root, Role::UnitySystems, Some("i1"));
        assert!(surface_audio_map(us, json!({"action": "generate", "surfaces": ["wood"]})).await.unwrap_err().to_string().contains("only the audio-sound role"));
        // reverb plan without Unity
        let z = reverb_zones_build(audio, json!({"rooms": [{"name": "Hall", "center": [0, 1.5, 0], "size": [20, 3, 3], "material": "stone"}], "plan": true})).await.unwrap();
        assert_eq!(z["zones"][0]["preset"], "StoneCorridor");
    }

    #[tokio::test]
    async fn anim2d_set_flow_without_network() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let git = |args: &[&str]| studio_core::worktree::git(root, args).unwrap();
        git(&["init", "-q", "-b", "main"]);
        git(&["-c", "user.name=Fixture", "-c", "user.email=fixture@example.invalid",
            "commit", "--allow-empty", "-qm", "Baseline"]);
        let baseline = git(&["rev-parse", "HEAD"]);
        std::fs::create_dir_all(root.join("_Staging/i1/sprites")).unwrap();
        let mut base = image::RgbaImage::new(16, 16);
        for y in 3..13 {
            for x in 5..11 {
                base.put_pixel(x, y, image::Rgba([200, 80, 40, 255]));
            }
        }
        base.save(root.join("_Staging/i1/sprites/Fox.png")).unwrap();
        let ui = ctx(root, Role::UiDesign2d, Some("i1"));
        let made = sprite_frames_generate(ui.clone(), json!({"action": "new", "name": "Fox", "base": "_Staging/i1/sprites/Fox.png", "actions": ["walk"]})).await.unwrap();
        assert_eq!(made["saved"], "Design/anim2d/Fox.toml");
        assert_eq!(made["plan"]["images"], 1);
        assert!(sprite_frames_generate(ui.clone(), json!({"action": "run", "name": "Fox"})).await.unwrap_err().to_string().contains("maxImages"));
        assert!(sprite_frames_generate(ui.clone(), json!({"action": "run", "name": "Fox", "maxImages": 0})).await.unwrap_err().to_string().contains("over maxImages"));
        // a "raw" strip as if generated: reprocess is free
        let mut strip = image::RgbaImage::new(64, 32);
        for i in 0..8u32 {
            for y in 6..26 {
                for x in (i * 8 + 1)..(i * 8 + 6) {
                    strip.put_pixel(x, y, image::Rgba([198, 82, 41, 255]));
                }
            }
        }
        std::fs::create_dir_all(root.join("Design/anim2d/Fox/_raw")).unwrap();
        strip.save(root.join("Design/anim2d/Fox/_raw/walk.png")).unwrap();
        let rep = sprite_frames_generate(ui.clone(), json!({"action": "reprocess", "name": "Fox"})).await.unwrap();
        assert_eq!(rep["reports"][0]["frames"].as_array().unwrap().len(), 8);
        assert!(rep.get("__image").is_some(), "onion-skin preview attached");
        let preview = tool_preview::Reference::parse(rep["previewReceipt"].clone()).unwrap();
        assert_eq!(preview.kind(), tool_preview::Kind::AnimationFrames);
        assert_eq!(preview.kind().submission_kind(Role::UiDesign2d), None);
        let assets = preview.resolve(root, root, "i1", Role::UiDesign2d).unwrap();
        let frames = rep["reports"][0]["frames"].as_array().unwrap();
        assert_eq!(assets.len(), frames.len());
        for (asset, path) in assets.iter().zip(frames) {
            let source = root.join(path.as_str().unwrap());
            let saved = root.join(&asset.relative);
            assert_eq!(std::fs::read(&saved).unwrap(), std::fs::read(&source).unwrap());
            assert_eq!(studio_core::review::sha256_file(&saved).unwrap(), asset.sha256);
        }
        assert!(preview.resolve(root, root, "i1", Role::AnimationRigging).is_err());
        let first = root.join(frames[0].as_str().unwrap());
        let bytes = std::fs::read(&first).unwrap();
        std::fs::write(&first, b"replaced working image").unwrap();
        assert_eq!(std::fs::read(root.join(&assets[0].relative)).unwrap(), bytes);
        std::fs::write(&first, bytes).unwrap();
        let packed = spritesheet_pack(ui.clone(), json!({"name": "Fox"})).await.unwrap();
        assert_eq!(packed["report"]["sheet"], "_Staging/i1/sprites/Fox_sheet.png");
        let staged = std::fs::read(root.join("_Staging/i1/sprites/Fox_sheet.json")).unwrap();
        let receipt: studio_core::tool_preview::Reference =
            serde_json::from_value(packed["previewReceipt"].clone()).unwrap();
        let capture = packed["previewReceipt"]["capture"].as_str().unwrap();
        let cached = root.join(".gamedev-studio/previews/i1/animation-sheets/pack")
            .join(capture).join("atlas-layout.json");
        let verified = receipt.atlas_layout(root, root, "i1", Role::UiDesign2d)
            .unwrap().unwrap().animation_sheet.unwrap();
        assert_eq!(verified.frames.len(), 8);
        assert_eq!(verified.animations[0].fps, 12.0);
        assert_eq!(std::fs::read(&cached).unwrap(), staged);
        assert!(receipt.atlas_layout(root, root, "i1", Role::AnimationRigging).is_err());
        let mut changed = staged.clone();
        changed[0] = b' ';
        std::fs::write(&cached, changed).unwrap();
        assert!(receipt.atlas_layout(root, root, "i1", Role::UiDesign2d).is_err());
        assert_eq!(std::fs::read(root.join("_Staging/i1/sprites/Fox_sheet.json")).unwrap(), staged);
        let idea = ui.db.create_idea("Review Fox", "Fixture", "feature", None).unwrap();
        let roles = [
            (Role::UiDesign2d, "sprite", "fox-sprite"),
            (Role::AnimationRigging, "animation", "fox-animation"),
        ];
        let assets = roles.map(|(_, kind, id)| json!({
            "id":id, "kind":kind, "name":id, "description":"Fox", "budget":"", "clips":["walk"],
        }));
        let tasks = roles.map(|(role, _, id)| json!({
            "id":id, "role":role, "title":id, "detail":"Pack sheet", "deps":[],
            "consumesAssets":[], "producesAssets":[id],
        }));
        let bp = serde_json::from_value(json!({
            "title":"Review Fox", "summary":"Fixture", "activatedAgents":[Role::UiDesign2d, Role::AnimationRigging],
            "architecture":{"modules":[],"eventChannels":[],"saveDataImpact":"","integrationPoints":[]},
            "assets":assets, "tasks":tasks, "testPlan":[], "risks":[],
            "scope":{"scripts":0,"models":0,"animations":1,"uiScreens":0,"sfx":0},
        })).unwrap();
        ui.db.set_blueprint(&idea, &bp).unwrap();
        ui.db.set_gate(&idea, studio_core::blueprint::GateState::Approved).unwrap();
        for (role, kind, asset) in roles {
            let producer = ctx(root, role, Some(&idea));
            let output = spritesheet_pack(producer.clone(), json!({"name":"Fox"})).await.unwrap();
            let sheet_path = output["report"]["sheet"].as_str().unwrap();
            let staged_json = root.join(sheet_path).with_extension("json");
            let original = std::fs::read(&staged_json).unwrap();
            let args = json!({"path":sheet_path,"kind":kind,"assetId":asset,
                "spritePreview":{"receipt":output["previewReceipt"],"index":0}});
            let mut stale = original.clone();
            stale[0] = b' ';
            std::fs::write(&staged_json, stale).unwrap();
            assert!(crate::gate::submit(producer.clone(), args.clone()).await.unwrap_err()
                .to_string().contains("Recorded atlas manifest changed"));
            std::fs::write(&staged_json, original).unwrap();
            let submitted = crate::gate::submit(producer.clone(), args.clone()).await.unwrap();
            assert_eq!(submitted["queued"], true, "{submitted}");
            let id = submitted["reviewItemId"].as_i64().unwrap();
            let row = producer.db.review_item(id).unwrap().unwrap();
            assert_eq!(row.status, studio_core::db::ReviewStatus::Pending);
            assert_eq!(row.role, role);
            assert_eq!(studio_core::review::included_files(&row).unwrap()[0].name, "Fox_sheet.json");
            let layout = studio_core::tool_preview::review_atlas(root, &row).unwrap().unwrap();
            assert_eq!(layout.animation_sheet.unwrap().animations[0].frames.len(), 8);
            let retry = crate::gate::submit(producer.clone(), args).await.unwrap();
            assert_eq!(retry["reviewItemId"], id);
            let inputs = |revision, controller| {
                studio_core::review::forge::reviewed_role_sheet_inputs(root, &producer.db, id, revision, controller)
            };
            assert!(inputs(row.revision, false).unwrap_err().to_string().contains("Accept the sheet"));
            let (approved, destination) = studio_core::review::accept(&producer.db, id).unwrap();
            assert!(inputs(approved.revision + 1, false).is_err());
            let plan = inputs(approved.revision, true).unwrap();
            assert_eq!(plan["sheet"], destination);
            assert_eq!(plan["sheetSha256"], approved.sha256);
            assert_eq!(plan["controller"], true);
            let manifest = root.join(plan["manifest"].as_str().unwrap());
            let exact = std::fs::read(&manifest).unwrap();
            assert_eq!(plan["manifestSha256"], studio_core::review::forge::digest(&exact));
            let mut changed = exact.clone();
            changed[0] = b' ';
            std::fs::write(&manifest, changed).unwrap();
            assert!(inputs(approved.revision, false).unwrap_err().to_string().contains("sheet files changed"));
            std::fs::write(&manifest, exact).unwrap();
            git(&["switch", "-qc", &format!("split-{id}"), baseline.trim()]);
            assert!(inputs(approved.revision, false).unwrap_err().to_string().contains("Integrate the exact role approval commit"));
            git(&["switch", "-q", "main"]);
            assert!(inputs(approved.revision, false).is_ok());
        }
        assert_eq!(ui.db.review_items(None).unwrap().len(), 2);
        // other roles only read
        let orch = ctx(root, Role::Orchestrator, None);
        assert!(sprite_frames_generate(orch.clone(), json!({"action": "list"})).await.is_ok());
        assert!(sprite_frames_generate(orch, json!({"action": "reprocess", "name": "Fox"})).await.unwrap_err().to_string().contains("may only"));
        // rigs: template, skeletal checklist
        let t = rig2d_setup(ui.clone(), json!({"name": "Fox", "mode": "template"})).await.unwrap();
        assert_eq!(t["parts"], 10);
        let sk = rig2d_setup(ui.clone(), json!({"name": "Fox", "mode": "skeletal"})).await.unwrap();
        assert_eq!(sk["automatic"], false);
        assert!(sk["checklist"].as_array().unwrap().len() >= 6);
        assert!(rig2d_setup(ui, json!({"name": "Fox", "mode": "cutout"})).await.unwrap_err().to_string().contains("sprite is missing"));
    }
}
