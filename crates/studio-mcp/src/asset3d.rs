//! Image → 3D and PBR material tools:
//!
//! * `model_from_image` — Tripo 3D (paid, `TRIPO_API_KEY`) → Blender clean-up
//!   (`model_postprocess` recipe) → budget audit + style check → turntable → optional
//!   `submit_for_review`. Progress is a `studio_core::img3d::Job` in db meta, so the
//!   Asset Forge panel shows each stage live.
//! * `model_postprocess` — the same clean-up for any mesh in the worktree.
//! * `material_generate` — AI albedo (OpenAI Images, tileable) → derived PBR set + lit-sphere preview.
//! * `material_from_textures` — the same set from existing maps / a photo.
//! * `material_library` — list / search / duplicates (project + generated + CC0), and with the
//!   Editor: create a Unity material from a set, apply a material to renderers (Undo-able).
//!
//! Wiring (tools.rs): `list(role)` appends [`list`]; `dispatch` routes names for which
//! [`handles`] is true. Role allowlists live in `studio-core/src/roles.rs`.

use crate::blender_batch as bb;
use crate::gen::{blocking, clean_stem, s, utc_now, write_provenance};
use crate::Ctx;
use anyhow::{bail, Context, Result};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use studio_core::img3d::{self, Job, Stage};
use studio_core::materials::{self, MaterialSource, MaterialSpec};
use studio_core::Role;
use studio_media::pbr::{self, MaterialType, PbrParams};
use studio_media::tripo::{self, ImageToModel, TaskStatus, TripoClient};

pub struct Tool {
    pub name: &'static str,
    pub description: &'static str,
    pub schema: fn() -> Value,
}

fn obj(props: Value, required: &[&str]) -> Value {
    json!({"type": "object", "properties": props, "required": required, "additionalProperties": false})
}

pub const TOOLS: &[Tool] = &[
    Tool {
        name: "model_from_image",
        description: "Image → 3D model with the Tripo 3D API (needs TRIPO_API_KEY; each new generation costs Tripo credits — reported in the result, capped per month by [generation] tripo_monthly_usd_cap in .gamedev-agent/project.toml). Uploads the concept image (worktree path or a studio reference image under .gamedev-studio/refs/), generates a PBR model, downloads it to _Staging/<idea>/models/raw/, then cleans it up in headless Blender (scale to targetHeight metres, bottom-centre pivot, decimate to the triangle budget, UV + texture checks, SM_<Name>/M_<Name>_NN names, optional LODs) into _Staging/<idea>/models/SM_<Name>.fbx with a provenance sidecar, runs the mesh budget audit + style check and renders a turntable (returned as an image). submit=true also sends it to Tier-2 review (assetId required when the blueprint lists assets). Progress shows in Asset Forge → Image → 3D.",
        schema: || obj(json!({
            "image": {"type":"string","description":"PNG/JPEG/WebP concept or photo (worktree-relative, or an absolute path under the project's .gamedev-studio/refs/)"},
            "name": {"type":"string","description":"asset name, e.g. RustyLantern → SM_RustyLantern"},
            "kind": {"type":"string","enum":["prop","character","hero","environment"],"description":"sets the triangle budget + audit tier (default prop: 3k tris)"},
            "triBudget": {"type":"integer","minimum":200,"maximum":200000},
            "targetHeight": {"type":"number","description":"metres (bottom to top) after clean-up; omit to keep Tripo's auto-size"},
            "style": {"type":"string","enum":["realistic","stylized","lowpoly"],"description":"lowpoly uses Tripo smart_low_poly (clean hand-made-style topology; may fail on complex inputs)"},
            "textureQuality": {"type":"string","enum":["fast","standard","detailed","extreme"]},
            "geometryQuality": {"type":"string","enum":["standard","detailed"]},
            "pbr": {"type":"boolean","description":"PBR maps (default true)"},
            "lods": {"type":"boolean","description":"add _LOD1/_LOD2 (50 %, 25 %) — default true for environment pieces"},
            "seed": {"type":"integer"},
            "autofix": {"type":"boolean","description":"let Tripo enhance a low-quality image first"},
            "submit": {"type":"boolean","description":"send the cleaned model to Tier-2 review when done (default false: look at the turntable first)"},
            "assetId": {"type":"string","description":"blueprint asset id this model fulfils (for submit)"},
            "resumeJob": {"type":"string","description":"Local job ID for an already generated model whose download failed. Reuse the original image, name and options. Never uploads or creates a new task."},
            "timeoutSec": {"type":"integer","description":"max wait for Tripo (default 900)"}
        }), &["image"]),
    },
    Tool {
        name: "model_postprocess",
        description: "Headless Blender clean-up of any mesh in the worktree (fbx/glb/gltf/obj/blend): bake transforms, scale to targetHeight metres, bottom-centre pivot, decimate to triBudget, add UVs where missing, report UV overlap / stretch / out-of-0..1 %, texture sizes over maxTexture, rename to SM_<Name> / M_<Name>_NN, optional LODs; exports to _Staging/<idea>/models/SM_<Name>.fbx (textures as sidecars), then audits it and renders a turntable.",
        schema: || obj(json!({
            "input": {"type":"string"},
            "output": {"type":"string","description":"default _Staging/<idea>/models/SM_<Name>.fbx"},
            "name": {"type":"string"},
            "kind": {"type":"string","enum":["prop","character","hero","environment"]},
            "triBudget": {"type":"integer","minimum":0,"maximum":200000},
            "targetHeight": {"type":"number"},
            "lods": {"type":"boolean"},
            "maxTexture": {"type":"integer","description":"px (default from kind: 1024 prop, 2048 character/environment, 4096 hero)"},
            "timeoutSec": {"type":"integer"}
        }), &["input"]),
    },
    Tool {
        name: "material_generate",
        description: "Text → tileable PBR material set: an AI albedo (OpenAI Images, needs OPENAI_API_KEY; one image per call) built from your prompt + the material preset + the style bible, seam-checked (auto-blended when it does not tile), then height / normal (OpenGL, Unity +Y) / roughness / AO / metallic derived locally and packed for URP Lit & Standard (MetallicSmoothness: R metal, A smoothness). Writes T_<Name>.png + T_<Name>_Normal/_MetallicSmoothness/_AO/_Height/_Roughness.png + T_<Name>.material.json into your staging folder (…/materials/<Name>/) and returns a lit-sphere preview. Submit T_<Name>.png for review — the other maps travel with it.",
        schema: || obj(json!({
            "prompt": {"type":"string","description":"surface, e.g. 'mossy cobblestone path'"},
            "name": {"type":"string","description":"PascalCase, e.g. MossyCobble"},
            "preset": {"type":"string","enum":["stone","wood","metal","fabric","ground","plastic"]},
            "size": {"type":"string","description":"1024x1024 (default) or 1536x1536"},
            "quality": {"type":"string","enum":["low","medium","high"]},
            "tiling": {"type":"array","items":{"type":"number"},"minItems":2,"maxItems":2},
            "params": {"type":"object","description":"override derivation: normalStrength, roughness, roughnessRange, metallic, metallicMaskColor, metallicMaskTolerance, aoStrength, aoRadius, heightBlur, invertHeight"},
            "styleBible": {"type":"boolean"}
        }), &["prompt", "name"]),
    },
    Tool {
        name: "material_from_textures",
        description: "Build the same PBR set from existing images in the worktree (a photo/scan or a CC0 download): albedo required; normal / roughness / metallic / ao / height used when given, the rest derived. Output like material_generate (staging …/materials/<Name>/, lit-sphere preview).",
        schema: || obj(json!({
            "name": {"type":"string"},
            "albedo": {"type":"string"},
            "normal": {"type":"string"}, "roughness": {"type":"string"}, "metallic": {"type":"string"}, "ao": {"type":"string"}, "height": {"type":"string"},
            "preset": {"type":"string","enum":["stone","wood","metal","fabric","ground","plastic"]},
            "tiling": {"type":"array","items":{"type":"number"},"minItems":2,"maxItems":2},
            "params": {"type":"object"},
            "makeTileable": {"type":"boolean","description":"blend the albedo borders first when it does not tile (default true)"}
        }), &["name", "albedo"]),
    },
    Tool {
        name: "material_library",
        description: "The project's material library. action=list|search: project materials (via the Unity bridge, with thumbnails when the Editor is open), studio-generated sets (T_<Name>.material.json) and, with includeLibrary, free CC0 matches; filter by query / tag / source. action=duplicates: materials with the same shader and texture set. Editor actions (modeling/UI roles): create — make the Unity material for a generated set whose maps are already in Assets/ (importers configured: normal map type, linear data maps); apply — assign a material to renderers (paths, or the current Selection) with Undo.",
        schema: || obj(json!({
            "action": {"type":"string","enum":["list","search","duplicates","create","apply"]},
            "query": {"type":"string"},
            "tag": {"type":"string"},
            "source": {"type":"string","enum":["project","generated","library"]},
            "includeLibrary": {"type":"boolean"},
            "spec": {"type":"string","description":"create: path of a T_<Name>.material.json under Assets/"},
            "materialPath": {"type":"string","description":"create: output .mat (default next to the spec, M_<Name>.mat); apply: the material"},
            "targets": {"type":"array","items":{"type":"string"},"description":"apply: GameObject hierarchy paths (omit for the Editor selection)"},
            "slot": {"type":"integer","description":"apply: material slot (default all slots)"},
            "limit": {"type":"integer"}
        }), &["action"]),
    },
];

#[cfg_attr(not(test), allow(dead_code))]
pub const ROLE_TOOLS: &[(Role, &[&str])] = &[
    (Role::Modeling3d, &["model_from_image", "model_postprocess", "material_generate", "material_from_textures", "material_library"]),
    (Role::AnimationRigging, &["model_postprocess"]),
    (Role::UiDesign2d, &["material_generate", "material_from_textures", "material_library"]),
    (Role::IdeationGeneralist, &["material_library"]),
];

#[cfg_attr(not(test), allow(dead_code))]
pub fn names() -> impl Iterator<Item = &'static str> {
    TOOLS.iter().map(|t| t.name)
}

pub fn handles(name: &str) -> bool {
    TOOLS.iter().any(|t| t.name == name)
}

pub fn list(role: Role) -> Vec<Value> {
    TOOLS
        .iter()
        .filter(|t| role.may_call(t.name))
        .map(|t| json!({"name": t.name, "description": t.description, "inputSchema": (t.schema)()}))
        .collect()
}

pub async fn dispatch(ctx: Arc<Ctx>, name: &str, a: Value) -> Result<Value> {
    match name {
        "model_from_image" => model_from_image(ctx, a).await,
        "model_postprocess" => model_postprocess(ctx, a).await,
        "material_generate" => material_generate(ctx, a).await,
        "material_from_textures" => material_from_textures(ctx, a).await,
        "material_library" => material_library(ctx, a).await,
        other => bail!("unknown asset tool `{other}`"),
    }
}

// --------------------------------------------------------------------- helpers

fn now_ms() -> i64 {
    studio_core::db::now_ms()
}

pub(crate) fn blender() -> Result<PathBuf> {
    bb::resolve_blender(studio_core::config::studio_config_dir().map(|d| d.join("toolchain.toml")).as_deref(), &bb::default_program_files())
        .context("Blender not found — install it from the Setup tab or set [paths] blender in the studio's toolchain.toml")
}

/// A source image: inside the worktree, or a read-only studio reference image
/// (`<project>/.gamedev-studio/refs/**`, where dropped/attached images are copied).
pub fn resolve_image(ctx: &Ctx, p: &str) -> Result<(PathBuf, String)> {
    let ok_ext = |path: &Path| matches!(studio_media::library::ext_lower(path).as_str(), "png" | "jpg" | "jpeg" | "webp");
    let refs = studio_core::guard::dunce_canonical(&ctx.project.join(".gamedev-studio").join("refs"));
    let candidate = Path::new(p);
    if candidate.is_absolute() {
        let abs = studio_core::guard::dunce_canonical(candidate);
        if abs.starts_with(&refs) && abs.is_file() {
            if !ok_ext(&abs) {
                bail!("`{p}` must be a PNG, JPEG or WebP image");
            }
            return Ok((abs.clone(), abs.to_string_lossy().into_owned()));
        }
    }
    let (abs, rel) = ctx.read_path(p)?;
    if !abs.is_file() {
        bail!("`{rel}` does not exist");
    }
    if !ok_ext(&abs) {
        bail!("`{rel}` must be a PNG, JPEG or WebP image");
    }
    Ok((abs, rel))
}

/// Triangle budget, audit tier and texture budget for a `kind`.
pub fn kind_budget(kind: &str, tri_override: Option<u64>) -> (u64, &'static str, u32) {
    let (tier, tex) = match kind {
        "character" => ("character", 2048),
        "hero" => ("hero", 4096),
        "environment" | "env" => ("environment", 2048),
        _ => ("prop", 1024),
    };
    (tri_override.unwrap_or_else(|| img3d::tri_budget(tier)), tier, tex)
}

/// Tripo options from the tool arguments.
pub fn tripo_options(a: &Value, budget: u64) -> Result<ImageToModel> {
    let style = s(a, "style").unwrap_or("realistic");
    let lowpoly = style == "lowpoly";
    let o = ImageToModel {
        face_limit: Some(img3d::provider_face_limit(budget, lowpoly)),
        smart_low_poly: lowpoly,
        pbr: a.get("pbr").and_then(Value::as_bool).unwrap_or(true),
        texture: true,
        texture_quality: s(a, "textureQuality").unwrap_or("standard").to_owned(),
        geometry_quality: s(a, "geometryQuality").unwrap_or("standard").to_owned(),
        auto_size: true,
        enable_image_autofix: a.get("autofix").and_then(Value::as_bool).unwrap_or(false),
        model_seed: a.get("seed").and_then(Value::as_i64),
        texture_seed: a.get("seed").and_then(Value::as_i64),
        ..Default::default()
    };
    o.validate()?;
    Ok(o)
}

/// Arguments for the `model_postprocess` Blender recipe.
pub fn postprocess_args(input: &Path, output: &Path, name: &str, target_height: Option<f64>, budget: u64, lods: bool, max_texture: u32) -> Value {
    json!({
        "input": input,
        "output": output,
        "name": name,
        "targetHeight": target_height,
        "triBudget": budget,
        "lods": if lods { json!([1.0, 0.5, 0.25]) } else { json!([]) },
        "autoUv": true,
        "maxTexture": max_texture,
        "copyTextures": true,
        "pivot": "bottom-center",
    })
}

fn models_dir(ctx: &Ctx) -> Result<String> {
    let idea = ctx.idea.as_deref().context("this tool needs an idea context (STUDIO_IDEA_ID)")?;
    Ok(format!("_Staging/{idea}/models"))
}

pub(crate) async fn audit_model(path: PathBuf, tier: &'static str, budget: u64, max_tex: u32) -> Value {
    blocking(move || {
        let b = crate::gate::budget(Some(tier), Some(&json!({"maxTris": budget, "maxTexturePx": max_tex})))?;
        Ok(serde_json::to_value(studio_mesh::audit::audit(&path, &b)?)?)
    })
    .await
    .unwrap_or_else(|e| json!({"error": format!("{e:#}")}))
}

pub(crate) async fn turntable(model: PathBuf, out_dir: PathBuf) -> Result<Vec<PathBuf>> {
    blocking(move || {
        std::fs::create_dir_all(&out_dir)?;
        let opts = studio_mesh::contact_sheet::ContactSheetOptions::default();
        let r = studio_mesh::contact_sheet::render_contact_sheets(&model, &out_dir, &opts)?;
        Ok(r.sheets.into_iter().map(|s| s.png_path).collect())
    })
    .await
}

fn save_job(ctx: &Ctx, job: &Job) {
    let _ = img3d::save(&ctx.db, job);
}

fn progress(ctx: &Ctx, job: &Job) {
    let _ = ctx.db.report_progress(ctx.role, ctx.idea.as_deref(), &job.summary(), Some((job.progress() * 100.0).round() as i64));
}

// ------------------------------------------------------------- model_from_image

fn resume_download(mut job: Job, idea: &str, image: &str, name: &str, options: &Value, digest: &str) -> Result<Job> {
    if job.idea != idea || job.image != image || job.name != name || job.task_id.as_deref().unwrap_or("").is_empty()
        || !matches!(job.failed(), Some((Stage::Download, _))) || job.review_id.is_some()
        || job.state(Stage::Generate) != &img3d::StageState::Done {
        bail!("No matching failed Tripo download. No new generation requested.");
    }
    let mut original = job.options.clone();
    if let Some(hash) = original.as_object_mut().and_then(|o| o.remove("_sourceSha256")) {
        if hash.as_str() != Some(digest) { bail!("The original Tripo input changed"); }
    }
    if &original != options { bail!("Pass the original generation options unchanged"); }
    let r = job.stages.iter_mut().find(|r| r.stage == Stage::Download).context("No download record")?;
    r.state = img3d::StageState::Pending;
    r.ended_ms = None;
    r.detail = None;
    Ok(job)
}

pub async fn model_from_image(ctx: Arc<Ctx>, a: Value) -> Result<Value> {
    let (img_abs, img_rel) = resolve_image(&ctx, s(&a, "image").context("image is required")?)?;
    let raw_name = s(&a, "name").map(str::to_owned).unwrap_or_else(|| img_abs.file_stem().and_then(|s| s.to_str()).unwrap_or("Generated").to_owned());
    let name = img3d::mesh_asset_name(&raw_name);
    clean_stem(&name)?;
    let kind = s(&a, "kind").unwrap_or("prop").to_owned();
    let (budget, tier, max_tex) = kind_budget(&kind, a.get("triBudget").and_then(Value::as_u64));
    let opts = tripo_options(&a, budget)?;
    let target_h = a.get("targetHeight").and_then(Value::as_f64);
    if let Some(h) = target_h {
        img3d::scale_to_height(1.0, h)?;
    }
    let lods = a.get("lods").and_then(Value::as_bool).unwrap_or(kind == "environment");
    let submit = a.get("submit").and_then(Value::as_bool).unwrap_or(false);
    let asset_id = s(&a, "assetId").map(str::to_owned);
    let dir = models_dir(&ctx)?;
    // paths first (role write guard), then spend
    let (raw_abs, raw_rel) = ctx.write_path(&format!("{dir}/raw/{name}_tripo.{}", opts.output_ext()))?;
    let (prev_abs, prev_rel) = ctx.write_path(&format!("{dir}/raw/{name}_tripo_preview.png"))?;
    let (out_abs, _) = ctx.write_path(&format!("{dir}/{name}.fbx"))?;
    let settings: img3d::GenerationSettings = studio_core::capabilities::ProjectCapabilities::feature(&ctx.project, "generation");
    let key = studio_media::genapi::api_key(tripo::KEY_ENV)?;
    let idea = ctx.idea.clone().unwrap_or_default();
    let digest = studio_core::review::sha256_file(&img_abs)?;
    let mut original = a.clone();
    let resume = original.as_object_mut().context("Expected model arguments")?.remove("resumeJob");
    let stored = if let Some(local) = resume {
        let local = local.as_str().filter(|s| !s.is_empty()).context("Invalid resumeJob")?;
        let previous = img3d::load_all(&ctx.db)?.into_iter().find(|j| j.id == local && j.idea == idea)
            .context("No matching local Tripo job. No generation started.")?;
        if raw_abs.exists() || out_abs.exists() { bail!("Review existing model files before resuming"); }
        resume_download(previous, &idea, &img_rel, &name, &original, &digest)?
    } else {
        img3d::check_cap(settings.tripo_monthly_usd_cap, img3d::month_spend(&ctx.db, "tripo", now_ms()))?;
        if let Some(previous) = img3d::load_all(&ctx.db)?.iter().find(|j| j.idea == idea && j.name == name && j.image == img_rel
            && j.task_id.is_some() && matches!(j.failed(), Some((Stage::Download, _)))) {
            bail!("An existing Tripo result needs download. Retry with resumeJob={} and the original arguments. No new task created.", previous.id);
        }
        let job_id = format!("{}-{}", name, now_ms());
        original["_sourceSha256"] = json!(digest);
        Job::new(&job_id, &idea, &name, &img_rel, original, submit, now_ms())
    };
    let existing = stored.task_id.clone();
    let job_id = stored.id.clone();
    let job = Arc::new(Mutex::new(stored));
    let snapshot = |j: &Arc<Mutex<Job>>| j.lock().map(|g| g.clone()).unwrap_or_else(|e| e.into_inner().clone());
    macro_rules! stage {
        ($s:expr, $body:expr) => {{
            {
                let mut g = job.lock().unwrap();
                g.start($s, now_ms())?;
                save_job(&ctx, &g);
                progress(&ctx, &g);
            }
            let r = $body;
            match r {
                Ok(v) => {
                    let mut g = job.lock().unwrap();
                    g.finish($s, None, now_ms())?;
                    save_job(&ctx, &g);
                    v
                }
                Err(e) => {
                    let msg = format!("{e:#}");
                    let mut g = job.lock().unwrap();
                    g.fail($s, &msg, now_ms());
                    save_job(&ctx, &g);
                    progress(&ctx, &g);
                    if $s == Stage::Download {
                        return Err(e).context(format!("Download failed. Reuse resumeJob={job_id} with the original arguments to avoid a new generation"));
                    }
                    return Err(e);
                }
            }
        }};
    }
    let client = Arc::new(TripoClient::new(key));
    // A retry fetches a fresh signed URL for the existing task. The provider
    // receives a GET only. Never turn an expired result into a new charge.
    let task = if let Some(id) = existing {
        let c = client.clone();
        let t = blocking(move || c.task(&id)).await?;
        if t.status != TaskStatus::Success || Some(&t.task_id) != snapshot(&job).task_id.as_ref() {
            bail!("Stored task has no completed result. No new generation started.");
        }
        t
    } else {
        // 1. upload
        let token = {
            let (c, p) = (client.clone(), img_abs.clone());
            stage!(Stage::Upload, blocking(move || c.upload_image(&p)).await)
        };
        // 2. generate + poll
        let timeout = Duration::from_secs(a.get("timeoutSec").and_then(Value::as_u64).unwrap_or(900).clamp(60, 3600));
        let task = {
            let (c, o, j, db, role, idea2) = (client.clone(), opts.clone(), job.clone(), ctx.db.clone(), ctx.role, ctx.idea.clone());
            stage!(Stage::Generate, blocking(move || {
                let id = c.create_image_to_model(&token, &o)?;
                {
                    let mut g = j.lock().unwrap();
                    g.task_id = Some(id.clone());
                    let _ = img3d::save(&db, &g);
                }
                let t = c.wait(&id, timeout, Duration::from_secs(4), |t| {
                    if let Ok(mut g) = j.lock() {
                        g.provider_progress = t.progress;
                        let _ = img3d::save(&db, &g);
                        let _ = db.report_progress(role, idea2.as_deref(), &g.summary(), Some((g.progress() * 100.0).round() as i64));
                    }
                })?;
                if t.status != TaskStatus::Success {
                    bail!("Tripo task {} ended {:?}{}{}", t.task_id, t.status, t.error_code.map(|c| format!(" (error {c})")).unwrap_or_default(), t.error_message.as_deref().map(|m| format!(": {m}")).unwrap_or_default());
                }
                Ok(t)
            })
            .await)
        };
        let cost = task.cost_usd();
        if let Some(c) = cost {
            let _ = img3d::add_spend(&ctx.db, "tripo", c, now_ms());
            job.lock().unwrap().cost_usd = Some(c);
        }
        task
    };
    let cost = task.cost_usd();
    // 3. download (+ the provider's preview render)
    {
        let (c, url, dest) = (client.clone(), task.model_url.clone(), raw_abs.clone());
        let prev = task.rendered_image_url.clone();
        let pdest = prev_abs.clone();
        stage!(Stage::Download, blocking(move || {
            c.download(&url.context("Tripo returned no model_url")?, &dest)?;
            if let Some(p) = prev {
                let _ = c.download(&p, &pdest);
            }
            Ok(())
        })
        .await);
    }
    let provenance = json!({
        "generator": "tripo3d",
        "endpoint": format!("{}/generation/image-to-model", tripo::BASE),
        "model": opts.model,
        "taskId": task.task_id,
        "image": img_rel,
        "imageSha256": snapshot(&job).options.get("_sourceSha256").and_then(Value::as_str),
        "options": opts,
        "costUsd": cost,
        "date": utc_now(),
        "role": ctx.role.dir(),
        "idea": ctx.idea,
        "terms": tripo::TERMS_URL,
        "license": "AI-generated with the Tripo 3D API under the account holder's Tripo terms; check the terms for commercial use",
    });
    write_provenance(&raw_abs, &provenance)?;
    {
        let mut g = job.lock().unwrap();
        g.outputs.raw = Some(raw_rel.clone());
        if prev_abs.is_file() {
            g.outputs.preview_image = Some(prev_rel.clone());
        }
    }
    // 4. Blender clean-up (skipped with a warning when Blender is missing)
    let mut warnings: Vec<String> = vec![];
    let mut cleaned: Option<Value> = None;
    match blender() {
        Ok(b) => {
            if let Some(d) = out_abs.parent() {
                std::fs::create_dir_all(d)?;
            }
            let args = postprocess_args(&raw_abs, &out_abs, &name, target_h, budget, lods, max_tex);
            let r = stage!(Stage::PostProcess, bb::run(&b, "model_postprocess", &args, Duration::from_secs(1200)).await);
            cleaned = Some(r);
        }
        Err(e) => {
            warnings.push(format!("{e:#} — the raw Tripo model was kept; run model_postprocess once Blender is installed"));
            job.lock().unwrap().skip(Stage::PostProcess, "Blender not found");
        }
    }
    let final_abs = if out_abs.is_file() { out_abs.clone() } else { raw_abs.clone() };
    let final_rel = ctx.rel(&final_abs);
    if out_abs.is_file() {
        let mut p = provenance.clone();
        p["derivedFrom"] = json!(raw_rel);
        p["postProcess"] = json!("studio model_postprocess (Blender)");
        write_provenance(&out_abs, &p)?;
    }
    // 5. audit + style
    let report = {
        let fa = final_abs.clone();
        let style_src = if prev_abs.is_file() { prev_abs.clone() } else { final_abs.clone() };
        let style_dir = ctx.worktree.join(".gamedev-agent/style-bible");
        let previews = ctx.previews_dir(&format!("img3d/{job_id}"));
        stage!(Stage::Audit, {
            let audit = audit_model(fa, tier, budget, max_tex).await;
            let style = if style_dir.is_dir() { blocking(move || crate::gate::style_check(&style_src, &style_dir, &previews, 0.55)).await.unwrap_or_else(|e| json!({"error": format!("{e:#}")})) } else { Value::Null };
            Ok::<_, anyhow::Error>(json!({"audit": audit, "style": style, "postprocess": cleaned}))
        })
    };
    // 6. turntable
    let thumbs = {
        let dir = ctx.previews_dir(&format!("img3d/{job_id}/turntable"));
        match turntable(final_abs.clone(), dir).await {
            Ok(v) => {
                let mut g = job.lock().unwrap();
                g.start(Stage::Thumbnails, now_ms())?;
                g.finish(Stage::Thumbnails, None, now_ms())?;
                v
            }
            Err(e) => {
                warnings.push(format!("turntable render failed: {e:#}"));
                job.lock().unwrap().skip(Stage::Thumbnails, "render failed");
                vec![]
            }
        }
    };
    {
        let mut g = job.lock().unwrap();
        g.outputs.model = Some(final_rel.clone());
        g.outputs.report = Some(report.clone());
        g.outputs.thumbnails = thumbs.iter().map(|p| p.to_string_lossy().into_owned()).collect();
        g.outputs.provenance = Some(ctx.rel(&final_abs.with_file_name(format!("{}.provenance.json", final_abs.file_stem().and_then(|s| s.to_str()).unwrap_or("model")))));
        save_job(&ctx, &g);
    }
    // 7. optional review submission
    let mut review = Value::Null;
    if submit {
        let mut sub = json!({"path": final_rel, "tier": tier});
        if let Some(id) = &asset_id {
            sub["assetId"] = json!(id);
        }
        review = stage!(Stage::Submit, crate::gate::submit(ctx.clone(), sub).await);
        if let Some(id) = review.get("reviewItemId").and_then(Value::as_i64) {
            job.lock().unwrap().review_id = Some(id);
        }
    }
    let final_job = snapshot(&job);
    save_job(&ctx, &final_job);
    progress(&ctx, &final_job);
    let mut out = json!({
        "job": final_job.id,
        "model": final_rel,
        "raw": raw_rel,
        "previewImage": final_job.outputs.preview_image,
        "taskId": task.task_id,
        "costUsd": cost,
        "triBudget": budget,
        "report": report,
        "turntable": final_job.outputs.thumbnails,
        "review": review,
        "warnings": warnings,
        "next": if submit {
            vec!["Submitted for Tier-2 review; wait for the human decision.".to_string()]
        } else {
            vec![
                "Look at the turntable and the audit; if it is off, regenerate with a cleaner image (plain background, one subject) or adjust triBudget/targetHeight.".to_string(),
                format!("When it is right: submit_for_review {{path: \"{final_rel}\", assetId}} (the SM_ textures and provenance travel with it)."),
            ]
        },
    });
    if let Some(t) = thumbs.first() {
        out["__image"] = json!(t);
    } else if prev_abs.is_file() {
        out["__image"] = json!(prev_abs);
    }
    Ok(out)
}

// ------------------------------------------------------------- model_postprocess

pub async fn model_postprocess(ctx: Arc<Ctx>, a: Value) -> Result<Value> {
    let (in_abs, in_rel) = ctx.read_path(s(&a, "input").context("input is required")?)?;
    if !in_abs.is_file() || !bb::MODEL_INPUTS.contains(&studio_media::library::ext_lower(&in_abs).as_str()) {
        bail!("`{in_rel}` must be an existing {:?} file", bb::MODEL_INPUTS);
    }
    let name = img3d::mesh_asset_name(s(&a, "name").unwrap_or_else(|| in_abs.file_stem().and_then(|s| s.to_str()).unwrap_or("Generated")));
    let kind = s(&a, "kind").unwrap_or("prop");
    let (budget, tier, tex_default) = kind_budget(kind, a.get("triBudget").and_then(Value::as_u64));
    let max_tex = a.get("maxTexture").and_then(Value::as_u64).map(|v| v as u32).unwrap_or(tex_default);
    let out_rel = match s(&a, "output") {
        Some(o) => o.to_owned(),
        None => format!("{}/{name}.fbx", models_dir(&ctx)?),
    };
    let lower = out_rel.to_ascii_lowercase();
    if !(lower.ends_with(".fbx") || lower.ends_with(".glb")) {
        bail!("output must be .fbx or .glb");
    }
    let (out_abs, out_rel) = ctx.write_path(&out_rel)?;
    if let Some(d) = out_abs.parent() {
        std::fs::create_dir_all(d)?;
    }
    let lods = a.get("lods").and_then(Value::as_bool).unwrap_or(kind == "environment");
    let args = postprocess_args(&in_abs, &out_abs, &name, a.get("targetHeight").and_then(Value::as_f64), budget, lods, max_tex);
    let secs = a.get("timeoutSec").and_then(Value::as_u64).unwrap_or(900).clamp(60, 3600);
    let r = bb::run(&blender()?, "model_postprocess", &args, Duration::from_secs(secs)).await?;
    let audit = audit_model(out_abs.clone(), tier, budget, max_tex).await;
    let thumbs = turntable(out_abs.clone(), ctx.previews_dir(&format!("postprocess/{name}"))).await.unwrap_or_default();
    let mut out = json!({"input": in_rel, "output": out_rel, "blender": r, "audit": audit, "turntable": thumbs});
    if let Some(t) = thumbs.first() {
        out["__image"] = json!(t);
    }
    Ok(out)
}

// -------------------------------------------------------------- materials

/// Staging folder for a material set, per role (`models/` for 3D, `sprites/` for 2D/UI).
pub fn material_dest(role: Role, idea: Option<&str>, name: &str) -> Result<String> {
    let idea = idea.context("material tools need an idea context (STUDIO_IDEA_ID)")?;
    match role {
        Role::Modeling3d => Ok(materials::staging_material_dir(idea, name)),
        Role::UiDesign2d => Ok(format!("_Staging/{idea}/sprites/materials/{name}")),
        r => bail!("the {r} role does not create materials"),
    }
}

/// Preset defaults + caller overrides (camelCase keys of `PbrParams`).
pub fn material_params(preset: Option<&str>, overrides: Option<&Value>) -> Result<PbrParams> {
    let m = match preset {
        Some(p) => MaterialType::parse(p).with_context(|| format!("unknown preset `{p}`"))?,
        None => MaterialType::Stone,
    };
    let mut v = serde_json::to_value(PbrParams::for_material(m))?;
    if let (Some(base), Some(Value::Object(o))) = (v.as_object_mut(), overrides) {
        for (k, val) in o {
            if !base.contains_key(k) {
                bail!("unknown material param `{k}`");
            }
            base.insert(k.clone(), val.clone());
        }
    }
    let p: PbrParams = serde_json::from_value(v)?;
    p.validate()?;
    Ok(p)
}

fn tiling(a: &Value) -> Result<[f32; 2]> {
    match a.get("tiling").and_then(Value::as_array) {
        Some(t) if t.len() == 2 => {
            let x = t[0].as_f64().unwrap_or(1.0) as f32;
            let y = t[1].as_f64().unwrap_or(1.0) as f32;
            if !(0.01..=100.0).contains(&x) || !(0.01..=100.0).contains(&y) {
                bail!("tiling must be 0.01..100");
            }
            Ok([x, y])
        }
        Some(_) => bail!("tiling must be [x, y]"),
        None => Ok([1.0, 1.0]),
    }
}

#[allow(clippy::too_many_arguments)]
fn spec_for(ctx: &Ctx, name: &str, preset: Option<&str>, prompt: Option<&str>, p: &PbrParams, built: &pbr::BuiltSet, tiling: [f32; 2], origin: &str) -> MaterialSpec {
    MaterialSpec {
        version: 1,
        name: name.into(),
        preset: preset.map(str::to_owned).or_else(|| Some(p.material.name().into())),
        prompt: prompt.map(str::to_owned),
        params: serde_json::to_value(p).unwrap_or(Value::Null),
        maps: built.files.iter().map(|(slot, f)| (slot.clone(), ctx.rel(f))).collect(),
        tiling,
        origin: origin.into(),
        created: utc_now(),
        material_path: None,
    }
}

pub async fn material_generate(ctx: Arc<Ctx>, a: Value) -> Result<Value> {
    use studio_media::imagegen::{self, ImageRequest, Purpose};
    let prompt = s(&a, "prompt").context("prompt is required")?.to_owned();
    let name = clean_stem(s(&a, "name").context("name is required")?)?;
    let preset = s(&a, "preset").map(str::to_owned);
    let params = material_params(preset.as_deref(), a.get("params"))?;
    let tiling = tiling(&a)?;
    let dir_rel = material_dest(ctx.role, ctx.idea.as_deref(), &name)?;
    let (probe, _) = ctx.write_path(&format!("{dir_rel}/T_{name}.png"))?;
    let dir = probe.parent().context("bad destination")?.to_path_buf();
    let size = s(&a, "size").unwrap_or("1024x1024").to_owned();
    imagegen::validate_size(&size)?;
    let hints = if a.get("styleBible").and_then(Value::as_bool).unwrap_or(true) { imagegen::load_hints(&ctx.worktree.join(".gamedev-agent/style-bible"))? } else { None };
    let full = format!("{prompt}. {}", params.material.prompt_hint());
    let final_prompt = imagegen::build_prompt(Purpose::Texture, &full, hints.as_ref(), false, true);
    let req = ImageRequest { model: imagegen::DEFAULT_MODEL.into(), prompt: final_prompt.clone(), size: size.clone(), count: 1, quality: s(&a, "quality").unwrap_or("medium").to_owned(), transparent: false };
    imagegen::request_body(&req)?;
    let key = studio_media::genapi::api_key(imagegen::KEY_ENV)?;
    let req2 = req.clone();
    let images = blocking(move || imagegen::generate(&req2, &key)).await?;
    let png = images.png.first().context("the image API returned no image")?.clone();
    let (n2, p2, d2) = (name.clone(), params.clone(), dir.clone());
    let (built, seam) = blocking(move || {
        let img = image::load_from_memory(&png)?.to_rgba8();
        let seam = studio_media::tile::check_image(&img)?;
        let albedo = if seam.tileable { img } else { studio_media::tile::make_tileable(&img, studio_media::tile::TileMethod::Blend, 0.125) };
        let built = pbr::build_set(&d2, &n2, &albedo, &[], &p2, tiling)?;
        Ok((built, seam))
    })
    .await?;
    let spec = spec_for(&ctx, &name, preset.as_deref(), Some(&prompt), &params, &built, tiling, "generated");
    let spec_path = materials::write_spec(&dir, &spec)?;
    let base = dir.join(format!("T_{name}.png"));
    write_provenance(&base, &json!({
        "generator": "openai-images + studio pbr derivation",
        "model": images.model.unwrap_or(req.model),
        "prompt": final_prompt,
        "userPrompt": prompt,
        "preset": spec.preset,
        "seamFixed": !seam.tileable,
        "date": utc_now(),
        "role": ctx.role.dir(),
        "idea": ctx.idea,
        "license": "AI-generated albedo (OpenAI Images, account holder's terms); maps derived locally",
    }))?;
    Ok(material_result(&ctx, &name, &built, &spec_path, json!({"seamWasFixed": !seam.tileable})))
}

fn material_result(ctx: &Ctx, name: &str, built: &pbr::BuiltSet, spec_path: &Path, extra: Value) -> Value {
    let base_rel = built.files.first().map(|(_, f)| ctx.rel(f)).unwrap_or_default();
    let mut out = json!({
        "name": name,
        "maps": built.files.iter().map(|(slot, f)| json!({"slot": slot, "path": ctx.rel(f)})).collect::<Vec<_>>(),
        "derived": built.derived,
        "spec": ctx.rel(spec_path),
        "preview": ctx.rel(&built.preview),
        "next": [
            "Look at the lit-sphere preview; adjust params (normalStrength, roughness…) and run again if needed.".to_string(),
            format!("submit_for_review {{path: \"{base_rel}\", assetId}} — the other maps and the spec travel with it. After it is imported, material_library {{action:\"create\"}} makes the Unity material."),
        ],
        "__image": built.preview,
    });
    if let (Some(o), Value::Object(e)) = (out.as_object_mut(), extra) {
        o.extend(e);
    }
    out
}

pub async fn material_from_textures(ctx: Arc<Ctx>, a: Value) -> Result<Value> {
    let name = clean_stem(s(&a, "name").context("name is required")?)?;
    let (albedo_abs, albedo_rel) = resolve_image(&ctx, s(&a, "albedo").context("albedo is required")?)?;
    let preset = s(&a, "preset").map(str::to_owned);
    let params = material_params(preset.as_deref(), a.get("params"))?;
    let tiling = tiling(&a)?;
    let mut supplied = vec![];
    for (arg, slot) in [("normal", "normalMap"), ("roughness", "roughness"), ("metallic", "metallic"), ("ao", "occlusionMap"), ("height", "heightMap")] {
        if let Some(p) = s(&a, arg) {
            supplied.push((slot.to_string(), resolve_image(&ctx, p)?.0));
        }
    }
    let dir_rel = material_dest(ctx.role, ctx.idea.as_deref(), &name)?;
    let (probe, _) = ctx.write_path(&format!("{dir_rel}/T_{name}.png"))?;
    let dir = probe.parent().context("bad destination")?.to_path_buf();
    let make_tileable = a.get("makeTileable").and_then(Value::as_bool).unwrap_or(true);
    let (n2, p2, d2) = (name.clone(), params.clone(), dir.clone());
    let (built, fixed) = blocking(move || {
        let img = pbr::load_albedo(&albedo_abs)?;
        let mut fixed = false;
        let albedo = if make_tileable && p2.tileable && !studio_media::tile::check_image(&img)?.tileable {
            fixed = true;
            studio_media::tile::make_tileable(&img, studio_media::tile::TileMethod::Blend, 0.125)
        } else {
            img
        };
        Ok((pbr::build_set(&d2, &n2, &albedo, &supplied, &p2, tiling)?, fixed))
    })
    .await?;
    let spec = spec_for(&ctx, &name, preset.as_deref(), None, &params, &built, tiling, "textures");
    let spec_path = materials::write_spec(&dir, &spec)?;
    write_provenance(&dir.join(format!("T_{name}.png")), &json!({"generator": "studio pbr derivation", "albedo": albedo_rel, "derived": built.derived, "seamFixed": fixed, "date": utc_now(), "role": ctx.role.dir(), "idea": ctx.idea}))?;
    Ok(material_result(&ctx, &name, &built, &spec_path, json!({"seamWasFixed": fixed})))
}

pub async fn material_library(ctx: Arc<Ctx>, a: Value) -> Result<Value> {
    let action = s(&a, "action").unwrap_or("list");
    let editor_action = matches!(action, "create" | "apply");
    if editor_action && !matches!(ctx.role, Role::Modeling3d | Role::UiDesign2d) {
        bail!("the {} role may only list, search and find duplicates", ctx.role);
    }
    match action {
        "list" | "search" | "duplicates" => {
            let bridge = ctx.bridge();
            let project = if bridge.is_online() {
                match bridge.call("material_list", json!({"thumbnails": false, "limit": 2000}), &ctx.bridge_opts(120)).await.and_then(|r| r.into_result()) {
                    Ok(v) => materials::from_bridge_list(&v),
                    Err(_) => vec![],
                }
            } else {
                vec![]
            };
            let specs = materials::scan_specs(&ctx.worktree);
            let mut library = vec![];
            if a.get("includeLibrary").and_then(Value::as_bool).unwrap_or(false) && action != "duplicates" {
                let q = s(&a, "query").unwrap_or("").to_owned();
                if let Ok(v) = crate::assets::library_search(ctx.clone(), json!({"query": q, "type": "texture", "limit": 10})).await {
                    library = materials::from_library_hits(&v);
                }
            }
            let all = materials::merge(project, materials::from_specs(&specs), library);
            if action == "duplicates" {
                return Ok(json!({"duplicates": materials::duplicates(&all), "editorOnline": bridge.is_online()}));
            }
            let source = match s(&a, "source") {
                Some("project") => Some(MaterialSource::Project),
                Some("generated") => Some(MaterialSource::Generated),
                Some("library") => Some(MaterialSource::Library),
                Some(o) => bail!("unknown source `{o}`"),
                None => None,
            };
            let limit = a.get("limit").and_then(Value::as_u64).unwrap_or(50).clamp(1, 500) as usize;
            let hits = materials::search(&all, s(&a, "query").unwrap_or(""), source, s(&a, "tag"));
            Ok(json!({
                "count": hits.len(),
                "materials": hits.into_iter().take(limit).collect::<Vec<_>>(),
                "tags": materials::tag_counts(&all).into_iter().take(30).collect::<Vec<_>>(),
                "editorOnline": bridge.is_online(),
            }))
        }
        "create" => {
            let (spec_abs, spec_rel) = ctx.read_path(s(&a, "spec").context("spec (T_<Name>.material.json under Assets/) is required")?)?;
            let spec: MaterialSpec = serde_json::from_slice(&std::fs::read(&spec_abs).with_context(|| format!("reading {spec_rel}"))?)?;
            let mat = match s(&a, "materialPath") {
                Some(m) => m.to_owned(),
                None => {
                    let dir = spec_rel.rsplit_once('/').map(|(d, _)| d).unwrap_or("");
                    format!("{dir}/{}.mat", materials::material_asset_name(&spec.name))
                }
            };
            // maps are recorded relative to where the set was made; resolve them next to the spec
            let mut spec2 = spec.clone();
            let dir = spec_rel.rsplit_once('/').map(|(d, _)| d.to_owned()).unwrap_or_default();
            for p in spec2.maps.values_mut() {
                let file = p.rsplit('/').next().unwrap_or(p).to_owned();
                *p = format!("{dir}/{file}");
            }
            let args = materials::create_args(&spec2, &mat)?;
            let r = ctx.bridge().call("material_pbr_create", args, &ctx.bridge_opts(180)).await?.into_result()?;
            Ok(json!({"material": mat, "result": r}))
        }
        "apply" => {
            let mat = s(&a, "materialPath").context("materialPath is required")?;
            let mut args = json!({"material": mat});
            if let Some(t) = a.get("targets").and_then(Value::as_array) {
                args["targets"] = json!(t);
            } else {
                args["selection"] = json!(true);
            }
            if let Some(slot) = a.get("slot").and_then(Value::as_i64) {
                args["slot"] = json!(slot);
            }
            let r = ctx.bridge().call("material_apply", args, &ctx.bridge_opts(60)).await?.into_result()?;
            Ok(r)
        }
        other => bail!("unknown action `{other}` (list, search, duplicates, create, apply)"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paid_download_recovery_is_bound_to_the_failed_job() {
        let options = json!({"image":"block.png","name":"Block"});
        let mut job = Job::new("one", "idea", "Block", "block.png", options.clone(), false, 1);
        job.options["_sourceSha256"] = json!("original");
        job.task_id = Some("existing-task".into());
        job.cost_usd = Some(0.30);
        let resume = |j: Job, hash: &str, opts: &Value| resume_download(j, "idea", "block.png", "Block", opts, hash);
        assert!(resume(job.clone(), "original", &options).is_err());
        for stage in [Stage::Upload, Stage::Generate] {
            job.start(stage, 2).unwrap();
            job.finish(stage, None, 3).unwrap();
        }
        job.start(Stage::Download, 4).unwrap();
        job.fail(Stage::Download, "network", 5);
        assert!(resume(job.clone(), "changed", &options).is_err());
        assert!(resume(job.clone(), "original", &json!({})).is_err());
        assert!(resume_download(job.clone(), "other", "block.png", "Block", &options, "original").is_err());
        let mut restored = resume(job.clone(), "original", &options).unwrap();
        assert_eq!(restored.task_id, job.task_id);
        assert_eq!(restored.cost_usd, job.cost_usd);
        assert!(restored.start(Stage::Generate, 6).is_err());
        restored.start(Stage::Download, 7).unwrap();
        job.task_id = None;
        assert!(resume(job, "original", &options).is_err());
    }

    #[test]
    fn roles_match_allowlists_and_schemas() {
        for (role, tools) in ROLE_TOOLS {
            for t in *tools {
                assert!(role.may_call(t), "{role} should be allowed {t}");
                assert!(handles(t));
            }
        }
        for r in studio_core::roles::ALL_ROLES {
            for t in names() {
                let intended = ROLE_TOOLS.iter().any(|(role, ts)| *role == r && ts.contains(&t));
                assert_eq!(r.may_call(t), intended, "{r} / {t}");
            }
        }
        for t in TOOLS {
            assert_eq!((t.schema)()["type"], "object", "{}", t.name);
        }
    }

    #[test]
    fn budgets_options_and_recipe_args() {
        assert_eq!(kind_budget("prop", None), (3_000, "prop", 1024));
        assert_eq!(kind_budget("character", None), (20_000, "character", 2048));
        assert_eq!(kind_budget("hero", Some(80_000)), (80_000, "hero", 4096));
        let o = tripo_options(&json!({"style": "lowpoly", "seed": 7}), 3_000).unwrap();
        assert!(o.smart_low_poly && o.face_limit == Some(3_000) && o.model_seed == Some(7));
        let o = tripo_options(&json!({}), 20_000).unwrap();
        assert_eq!(o.face_limit, Some(80_000), "headroom before the Blender decimate");
        assert!(tripo_options(&json!({"textureQuality": "ultra"}), 3_000).is_err());
        let a = postprocess_args(Path::new("/w/raw.glb"), Path::new("/w/SM_A.fbx"), "SM_A", Some(1.5), 3_000, true, 1024);
        assert_eq!(a["triBudget"], 3_000);
        assert_eq!(a["targetHeight"], 1.5);
        assert_eq!(a["lods"], json!([1.0, 0.5, 0.25]));
        assert_eq!(postprocess_args(Path::new("a"), Path::new("b"), "SM_B", None, 0, false, 0)["targetHeight"], Value::Null);
        // the recipe is registered and is valid Python on the host
        let (src, ext) = bb::recipe("model_postprocess").unwrap();
        assert_eq!(ext, "fbx");
        assert!(src.contains("def uv_report") && src.trim_end().ends_with("run(main)"));
    }

    #[test]
    fn material_params_and_destinations() {
        let p = material_params(Some("metal"), Some(&json!({"normalStrength": 2.5}))).unwrap();
        assert_eq!(p.material, MaterialType::Metal);
        assert_eq!(p.normal_strength, 2.5);
        assert_eq!(p.metallic, 1.0);
        assert!(material_params(Some("lava"), None).is_err());
        assert!(material_params(None, Some(&json!({"bogus": 1}))).is_err());
        assert!(material_params(None, Some(&json!({"roughness": 3.0}))).is_err());
        assert_eq!(material_dest(Role::Modeling3d, Some("i"), "Moss").unwrap(), "_Staging/i/models/materials/Moss");
        assert_eq!(material_dest(Role::UiDesign2d, Some("i"), "Moss").unwrap(), "_Staging/i/sprites/materials/Moss");
        assert!(material_dest(Role::IdeationGeneralist, Some("i"), "Moss").is_err());
        assert!(material_dest(Role::Modeling3d, None, "Moss").is_err());
        // staging destinations are writable for those roles
        for (role, rel) in [(Role::Modeling3d, "_Staging/idea-1/models/materials/Moss/T_Moss.png"), (Role::UiDesign2d, "_Staging/idea-1/sprites/materials/Moss/T_Moss.png"), (Role::Modeling3d, "_Staging/idea-1/models/raw/SM_A_tripo.glb")] {
            let g = studio_core::guard::WriteGuard::new(role, Some("idea-1"));
            assert!(matches!(g.check_rel(rel), studio_core::guard::Verdict::Allowed), "{role} {rel}");
        }
        assert_eq!(tiling(&json!({"tiling": [2, 3]})).unwrap(), [2.0, 3.0]);
        assert!(tiling(&json!({"tiling": [0, 1]})).is_err());
    }

    /// Each role's AGENT.md (bundled into new projects) and the layout doc describe its tools.
    #[test]
    fn docs_mention_the_tools() {
        let docs: &[(Role, &str)] = &[
            (Role::Modeling3d, include_str!("../../studio-templates/bundle/.gamedev-agent/3d-modeling/AGENT.md")),
            (Role::UiDesign2d, include_str!("../../studio-templates/bundle/.gamedev-agent/2d-ui-design/AGENT.md")),
            (Role::AnimationRigging, include_str!("../../studio-templates/bundle/.gamedev-agent/animation-rigging/AGENT.md")),
            (Role::IdeationGeneralist, include_str!("../../studio-templates/bundle/.gamedev-agent/ideation-generalist/AGENT.md")),
        ];
        let layout = include_str!("../../../docs/project-layout.md");
        for (role, text) in docs {
            for (r, tools) in ROLE_TOOLS {
                if r == role {
                    for t in *tools {
                        assert!(text.contains(t), "{role}/AGENT.md does not mention {t}");
                        assert!(layout.contains(&format!("`{t}`")), "docs/project-layout.md lacks {t}");
                    }
                }
            }
        }
    }
}
