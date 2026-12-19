//! Texture upscaling and external model sources:
//!
//! * `texture_upscale` — Real-ESRGAN (capability `ai-upscaler`) or the built-in pixel-art /
//!   Lanczos scalers, tileable-aware, alpha-safe; writes `<stem>@<k>x.png` + provenance (and the
//!   source's licence sidecar, `derivedFrom`) and returns a before/after preview image.
//! * `extmodels_search` — Sketchfab (public search) and Poly Pizza (`POLYPIZZA_API_KEY`) with
//!   the project's licence policy applied to every hit.
//! * `extmodels_import` — model details from the source (the licence is read from the source,
//!   never trusted from the caller) → licence policy → download (Sketchfab needs
//!   `SKETCHFAB_API_TOKEN`; rate-limited) or a downloaded Fab file with a declaration → unpack into
//!   `_Staging/<idea>/models/raw/<Name>/` with a `<stem>.license.json` sidecar → Blender clean-up
//!   (`model_postprocess`) → audit + turntable → optional Tier-2 submit. Progress is a
//!   `studio_core::extimport::ImportJob`, shown in Asset Forge → External models.
//!
//! Wiring (tools.rs): `list(role)` appends [`list`]; `dispatch` routes names for which
//! [`handles`] is true. Role allowlists live in `studio-core/src/roles.rs`.

use crate::gen::{blocking, s, utc_now};
use crate::Ctx;
use anyhow::{bail, Context, Result};
use base64::Engine as _;
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use studio_core::extimport::{self, ImportJob, ImportStage};
use studio_core::{tool_preview, Role};
use studio_media::extmodels::{self, fab::FabDeclaration, polypizza::PolyPizzaClient, sketchfab::SketchfabClient, ExtLicense, ExtModel, ExtQuery, ExtSource, Verdict};
use studio_media::upscale::{self, AiUpscaler, PixelAlgo, UpscaleMode, UpscaleModel, UpscaleOptions};

pub struct Tool {
    pub name: &'static str,
    pub description: &'static str,
    pub schema: fn() -> Value,
}

fn obj(props: Value, required: &[&str]) -> Value {
    json!({"type": "object", "properties": props, "required": required, "additionalProperties": false})
}

const LICENSES: &[&str] = &["cc0", "by", "by-sa", "by-nd", "by-nc", "by-nc-sa", "by-nc-nd", "st", "free-st"];

pub const TOOLS: &[Tool] = &[
    Tool {
        name: "texture_upscale",
        description: "Upscale (×2/×3/×4) or clean up (×1: removes JPEG blocks / noise) textures, sprites and concept images. mode ai = Real-ESRGAN on the GPU (needs the ai-upscaler capability; model general for photos / realistic PBR albedo, anime for painted / cel art, fast for previews); mode pixel = pixel art without AI (algo nearest | scale2x (×2, ×4) | scale3x (×3) — never use ai on pixel art); mode smooth = Lanczos (no tool). tileable:true keeps repeating textures seamless (wrap-pad, crop, seam check); transparency is kept (colour and alpha scaled separately); preservePalette maps back onto the source colours (≤ 256). Writes <stem>@<k>x.png (or <stem>_clean.png / target size) next to the input when that folder is writable, else into your staging folder; a provenance sidecar and the source's licence sidecar travel along. Returns a before/after preview image. Do not upscale normal/height/roughness maps — rebuild them from the upscaled albedo with material_from_textures.",
        schema: || obj(json!({
            "input": {"type":"string","description":"image in the worktree (PNG/JPG/TGA/BMP)"},
            "inputs": {"type":"array","items":{"type":"string"},"description":"several images (batch)"},
            "folder": {"type":"string","description":"every image in this folder (batch; existing @2x/_clean results are skipped)"},
            "output": {"type":"string","description":"single input only: output .png path"},
            "mode": {"type":"string","enum":["ai","pixel","smooth"]},
            "model": {"type":"string","enum":["general","anime","fast"]},
            "algo": {"type":"string","enum":["nearest","scale2x","scale3x"]},
            "scale": {"type":"integer","minimum":1,"maximum":4,"description":"1 = clean up at the same size (ai only); default 2"},
            "target": {"type":"array","items":{"type":"integer"},"minItems":2,"maxItems":2,"description":"exact output [width, height]"},
            "tileable": {"type":"boolean"},
            "preservePalette": {"type":"boolean"},
            "aiAlpha": {"type":"boolean","description":"scale the alpha channel with the AI model too (default Lanczos)"},
            "timeoutSec": {"type":"integer"}
        }), &[]),
    },
    Tool {
        name: "extmodels_search",
        description: "Search third-party 3D model sources: Sketchfab (downloadable models, public search) and Poly Pizza (low-poly CC0 / CC-BY; needs POLYPIZZA_API_KEY). Every hit carries its licence, the project's licence verdict (non-commercial licences are blocked in a commercial project, no-derivatives ones when the model will be cleaned up, editorial / unknown ones always), the attribution line, triangle count and thumbnail URL. Prefer asset_library_search (CC0, no credit needed) first; use this when nothing there fits. Import a hit with extmodels_import.",
        schema: || obj(json!({
            "source": {"type":"string","enum":["sketchfab","polypizza"]},
            "query": {"type":"string"},
            "licenses": {"type":"array","items":{"type":"string","enum": LICENSES},"description":"default: licences the project policy allows (cc0, by, by-sa, Sketchfab standard; + NC when the game is not commercial)"},
            "maxTriangles": {"type":"integer"},
            "animated": {"type":"boolean"},
            "limit": {"type":"integer","minimum":1,"maximum":24},
            "cursor": {"type":"string","description":"next page (from a previous result)"}
        }), &["query"]),
    },
    Tool {
        name: "extmodels_import",
        description: "Import a third-party 3D model into your staging folder with licence tracking: reads the model and its licence from the source (Sketchfab uid / Poly Pizza ID) — or a Fab file the developer downloaded (source fab: file under the project's .gamedev-studio/refs/ or the worktree + listingUrl/title/author/license) — runs the licence policy (blocked licences stop here; only the developer can approve an exception in Asset Forge → External models), downloads (Sketchfab needs SKETCHFAB_API_TOKEN; ≤ 20 downloads/hour per source), unpacks into _Staging/<idea>/models/raw/<Name>/, writes <stem>.license.json (source, author, licence, attribution — the licence audit and credits pick it up), cleans it up in Blender (model_postprocess: scale, pivot, triangle budget, LODs → SM_<Name>.fbx), audits it and renders a turntable. submit:true sends it to Tier-2 review. Progress shows in Asset Forge → External models.",
        schema: || obj(json!({
            "source": {"type":"string","enum":["sketchfab","polypizza","fab"]},
            "id": {"type":"string","description":"Sketchfab model uid / Poly Pizza ID (from extmodels_search)"},
            "name": {"type":"string","description":"asset name (→ SM_<Name>); default from the model title"},
            "kind": {"type":"string","enum":["prop","character","hero","environment"]},
            "triBudget": {"type":"integer","minimum":200,"maximum":200000},
            "targetHeight": {"type":"number","description":"metres after clean-up"},
            "lods": {"type":"boolean"},
            "postprocess": {"type":"boolean","description":"Blender clean-up (default true)"},
            "submit": {"type":"boolean"},
            "assetId": {"type":"string"},
            "file": {"type":"string","description":"fab: the downloaded .glb/.gltf/.fbx/.obj or .zip"},
            "listingUrl": {"type":"string","description":"fab: https://www.fab.com/listings/…"},
            "title": {"type":"string","description":"fab: listing title"},
            "author": {"type":"string","description":"fab: seller / author"},
            "license": {"type":"string","description":"fab: Fab Standard License | CC-BY | CC0 | other"}
        }), &["source"]),
    },
];

#[cfg_attr(not(test), allow(dead_code))]
pub const ROLE_TOOLS: &[(Role, &[&str])] = &[
    (Role::Modeling3d, &["texture_upscale", "extmodels_search", "extmodels_import"]),
    (Role::UiDesign2d, &["texture_upscale"]),
    (Role::IdeationGeneralist, &["extmodels_search"]),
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
        "texture_upscale" => texture_upscale(ctx, a).await,
        "extmodels_search" => extmodels_search(ctx, a).await,
        "extmodels_import" => extmodels_import(ctx, a).await,
        other => bail!("unknown external-source tool `{other}`"),
    }
}

// ------------------------------------------------------------------- upscaling

/// The `ai-upscaler` install (whether or not it is there), with the project's tile size.
pub fn ai_upscaler(project: &Path) -> Option<AiUpscaler> {
    let dir = studio_core::capabilities::bundle_dir(&studio_core::capabilities::REALESRGAN)?;
    let mut ai = AiUpscaler::in_dir(&dir);
    let tile = studio_core::capabilities::ProjectCapabilities::load(project).ok().and_then(|c| c.settings("ai-upscaler").int_opt("tile_size")).unwrap_or(0);
    ai.tile = (tile >= 32).then_some(tile as u32);
    Some(ai)
}

/// Upscale options from tool arguments.
pub fn upscale_options(a: &Value) -> Result<UpscaleOptions> {
    let mode = match s(a, "mode").unwrap_or("ai") {
        "ai" => UpscaleMode::Ai { model: s(a, "model").map(|m| UpscaleModel::parse(m).context("model must be general | anime | fast")).transpose()?.unwrap_or(UpscaleModel::General) },
        "pixel" => UpscaleMode::Pixel { algo: s(a, "algo").map(|m| PixelAlgo::parse(m).context("algo must be nearest | scale2x | scale3x")).transpose()?.unwrap_or(PixelAlgo::Scale2x) },
        "smooth" => UpscaleMode::Smooth,
        other => bail!("mode must be ai | pixel | smooth (got `{other}`)"),
    };
    let target = a.get("target").and_then(Value::as_array).map(|t| -> Result<(u32, u32)> {
        match t.as_slice() {
            [w, h] => Ok((w.as_u64().context("target width")? as u32, h.as_u64().context("target height")? as u32)),
            _ => bail!("target must be [width, height]"),
        }
    });
    let o = UpscaleOptions {
        mode,
        scale: a.get("scale").and_then(Value::as_u64).unwrap_or(2) as u32,
        target: target.transpose()?,
        tileable: a.get("tileable").and_then(Value::as_bool).unwrap_or(false),
        preserve_palette: a.get("preservePalette").and_then(Value::as_bool).unwrap_or(false),
        ai_alpha: a.get("aiAlpha").and_then(Value::as_bool).unwrap_or(false),
    };
    o.validate()?;
    Ok(o)
}

async fn texture_upscale(ctx: Arc<Ctx>, a: Value) -> Result<Value> {
    let opts = upscale_options(&a)?;
    let mut inputs: Vec<(PathBuf, String)> = vec![];
    if let Some(p) = s(&a, "input") {
        inputs.push(ctx.read_path(p)?);
    }
    for p in a.get("inputs").and_then(Value::as_array).into_iter().flatten().filter_map(Value::as_str) {
        inputs.push(ctx.read_path(p)?);
    }
    if let Some(f) = s(&a, "folder") {
        let (dir, _) = ctx.read_path(f)?;
        for p in upscale::batch_inputs(&dir) {
            let rel = ctx.rel(&p);
            inputs.push(ctx.read_path(&rel)?);
        }
    }
    if inputs.is_empty() {
        bail!("give input, inputs or folder");
    }
    if inputs.len() > 64 {
        bail!("at most 64 images per call ({} given)", inputs.len());
    }
    if s(&a, "output").is_some() && inputs.len() != 1 {
        bail!("output only works with a single input");
    }
    for (abs, rel) in &inputs {
        if !abs.is_file() {
            bail!("`{rel}` does not exist");
        }
    }
    let ai = if opts.mode.needs_tool() {
        let ai = ai_upscaler(&ctx.project).context(upscale::NOT_INSTALLED)?;
        if !ai.is_installed() {
            bail!("{}", upscale::NOT_INSTALLED);
        }
        Some(ai)
    } else {
        None
    };
    let secs = a.get("timeoutSec").and_then(Value::as_u64).unwrap_or(600).clamp(30, 3600);
    let mut results = vec![];
    let staging = ctx.idea.as_ref().and_then(|_| {
        tempfile::tempdir().inspect_err(|error| {
            tracing::warn!(%error, "Could not allocate comparison previews");
        }).ok()
    });
    let mut comparisons = Vec::new();
    let mut inline = None;
    for (index, (abs, rel)) in inputs.into_iter().enumerate() {
        let out = match s(&a, "output") {
            Some(o) => ctx.write_path(o)?,
            None => {
                let next_to = upscale::default_output(&abs, &opts);
                match ctx.write_path(&ctx.rel(&next_to)) {
                    Ok(v) => v,
                    Err(_) => {
                        let (dir, _) = ctx.staging_dir("upscaled")?;
                        ctx.write_path(&ctx.rel(&dir.join(next_to.file_name().unwrap_or_default())))?
                    }
                }
            }
        };
        let (out_abs, out_rel) = out;
        let work = ctx.previews_dir("upscale/work");
        let stem = out_abs.file_stem().and_then(|s| s.to_str()).unwrap_or("upscaled");
        let stem: String = stem.chars().take(32).collect();
        let name = format!("{:02}-{stem}-before-after.png", index + 1);
        let directory = staging.as_ref().map(|dir| dir.path().to_owned());
        let include_inline = inline.is_none();
        let (o2, ai2) = (opts.clone(), ai.clone());
        let r = blocking(move || {
            let mut preview = None;
            let mut saved = false;
            let rep = upscale::upscale_file_with_preview(
                &abs, &out_abs, &o2, ai2.as_ref(), &work, Duration::from_secs(secs),
                |source, result| {
                    if !include_inline && directory.is_none() {
                        return;
                    }
                    let comparison = upscale::before_after(source, result, 320);
                    let mut bytes = std::io::Cursor::new(Vec::new());
                    if let Err(error) = comparison.write_to(&mut bytes, image::ImageFormat::Png) {
                        tracing::warn!(%error, "Could not encode upscale comparison");
                        return;
                    }
                    let bytes = bytes.into_inner();
                    if let Some(directory) = directory {
                        match std::fs::write(directory.join(&name), &bytes) {
                            Ok(()) => saved = true,
                            Err(error) => tracing::warn!(%error, "Could not save upscale comparison"),
                        }
                    }
                    if include_inline {
                        preview = Some(base64::engine::general_purpose::STANDARD.encode(bytes));
                    }
                },
            )?;
            Ok((rep, saved.then_some(name), preview))
        }).await;
        match r {
            Ok((rep, saved, preview)) => {
                comparisons.extend(saved);
                if preview.is_some() {
                    inline = preview;
                }
                results.push(json!({
                    "input": rel,
                    "output": out_rel,
                    "inputSize": rep.outcome.input_size,
                    "outputSize": rep.outcome.output_size,
                    "mode": rep.outcome.mode,
                    "seam": rep.outcome.seam,
                    "paletteColors": rep.outcome.palette_colors,
                    "notes": rep.outcome.notes,
                    "license": rep.license.as_deref().map(|p| ctx.rel(p)),
                    "ms": rep.millis,
                }));
            }
            Err(e) => results.push(json!({"input": rel, "error": format!("{e:#}")})),
        }
    }
    let failed = results.iter().filter(|r| r.get("error").is_some()).count();
    let mut out = json!({
        "results": results,
        "failed": failed,
        "next": "Look at the preview; submit the @Nx files for review (submit_for_review). For PBR sets rebuild normal/roughness/AO from the upscaled albedo with material_from_textures.",
    });
    if let Some(data) = inline {
        out["__image_inline"] = json!({"data": data, "mimeType": "image/png"});
    }
    if let (Some(staging), Some(idea)) = (staging, ctx.idea.clone()) {
        let count = comparisons.len();
        if count > 0 {
            let owner = ctx.clone();
            let receipt = blocking(move || {
                let paths: Vec<_> = comparisons.iter().map(String::as_str).collect();
                tool_preview::write_upscale_comparisons(
                    &owner.project, &owner.worktree, &idea, owner.role, staging.path(), &paths,
                )
            }).await;
            match receipt {
                Ok(receipt) => {
                    out["previewReceipt"] = json!(receipt);
                    out["comparisonCount"] = json!(count);
                }
                Err(error) => tracing::warn!(%error, "Could not publish upscale comparisons"),
            }
        }
    }
    if ctx.idea.is_some() && out["comparisonCount"].as_u64().unwrap_or(0) as usize + failed
        != out["results"].as_array().map_or(0, Vec::len)
    {
        out["previewStatus"] = json!("Some successful images do not have a saved comparison.");
    }
    if failed > 0 && failed == out["results"].as_array().map(|v| v.len()).unwrap_or(0) {
        bail!("{}", out["results"][0]["error"].as_str().unwrap_or("upscale failed"));
    }
    Ok(out)
}

// ----------------------------------------------------------- external models

fn parse_licenses(a: &Value) -> Vec<ExtLicense> {
    a.get("licenses").and_then(Value::as_array).into_iter().flatten().filter_map(Value::as_str).map(ExtLicense::from_sketchfab_slug).filter(|l| *l != ExtLicense::Other).collect()
}

/// Licences worth searching by default for this project.
pub fn default_licenses(commercial: bool) -> Vec<ExtLicense> {
    let mut v = vec![ExtLicense::Cc0, ExtLicense::CcBy, ExtLicense::CcBySa];
    if !commercial {
        v.extend([ExtLicense::CcByNc, ExtLicense::CcByNcSa]);
    }
    v
}

fn commercial(project: &Path) -> bool {
    studio_core::licenses::LicenseSettings::load(project).commercial
}

/// A hit as returned to agents / the UI: the model, its verdict and attribution.
pub fn hit_json(m: &ExtModel, commercial: bool) -> Value {
    let verdict = extmodels::check(m.license, commercial, true);
    json!({
        "source": m.source,
        "id": m.id,
        "name": m.name,
        "author": m.author,
        "page": m.page_url,
        "license": m.license.spdx(),
        "licenseLabel": m.license_label,
        "verdict": verdict,
        "attribution": m.attribution(),
        "triangles": m.triangles,
        "formats": m.formats,
        "downloadMB": m.download_bytes.map(|b| (b as f64 / 1_048_576.0 * 10.0).round() / 10.0),
        "animated": m.animated,
        "thumbnail": m.thumbnail,
        "tags": m.tags,
    })
}

async fn extmodels_search(ctx: Arc<Ctx>, a: Value) -> Result<Value> {
    let source = ExtSource::parse(s(&a, "source").unwrap_or("sketchfab")).context("source must be sketchfab | polypizza")?;
    let commercial = commercial(&ctx.project);
    let mut licenses = parse_licenses(&a);
    if licenses.is_empty() {
        licenses = default_licenses(commercial);
    }
    let q = ExtQuery {
        text: s(&a, "query").context("query is required")?.to_owned(),
        licenses,
        max_triangles: a.get("maxTriangles").and_then(Value::as_u64),
        animated: a.get("animated").and_then(Value::as_bool),
        limit: a.get("limit").and_then(Value::as_u64).unwrap_or(12) as u32,
        cursor: s(&a, "cursor").map(str::to_owned),
    };
    let page = blocking(move || match source {
        ExtSource::Sketchfab => SketchfabClient::new(4 << 20).search(&q),
        ExtSource::Polypizza => PolyPizzaClient::new(4 << 20).search(&q, &studio_media::genapi::api_key(extmodels::polypizza::KEY_ENV)?),
        ExtSource::Fab => bail!("Fab has no public search API — download on fab.com and import with source fab"),
    })
    .await?;
    Ok(json!({
        "source": source,
        "commercialProject": commercial,
        "models": page.models.iter().map(|m| hit_json(m, commercial)).collect::<Vec<_>>(),
        "nextCursor": page.next_cursor,
        "next": "Import with extmodels_import {source, id, name, kind}; models whose verdict is blocked cannot be imported by agents.",
    }))
}

/// A Fab file: inside the worktree, or under the project's `.gamedev-studio/refs/` (dropped files).
fn resolve_fab_file(ctx: &Ctx, p: &str) -> Result<PathBuf> {
    let refs = studio_core::guard::dunce_canonical(&ctx.project.join(".gamedev-studio").join("refs"));
    let cand = Path::new(p);
    let abs = if cand.is_absolute() {
        let abs = studio_core::guard::dunce_canonical(cand);
        if !abs.starts_with(&refs) {
            bail!("`{p}` must be in the worktree or under the project's .gamedev-studio/refs/ (drop the file onto the studio window)");
        }
        abs
    } else {
        ctx.read_path(p)?.0
    };
    if !abs.is_file() || !extmodels::fab::importable_file(&abs) {
        bail!("`{p}` must be an existing .glb/.gltf/.fbx/.obj/.blend file or a .zip of one");
    }
    Ok(abs)
}

async fn extmodels_import(ctx: Arc<Ctx>, a: Value) -> Result<Value> {
    if ctx.role != Role::Modeling3d {
        bail!("extmodels_import is for the 3D Modeling role");
    }
    let idea = ctx.idea.clone().context("this tool needs an idea context (STUDIO_IDEA_ID)")?;
    let source = ExtSource::parse(s(&a, "source").context("source is required")?).context("source must be sketchfab | polypizza | fab")?;
    let postprocess = a.get("postprocess").and_then(Value::as_bool).unwrap_or(true);
    let submit = a.get("submit").and_then(Value::as_bool).unwrap_or(false);
    let source_id = match source {
        ExtSource::Fab => s(&a, "listingUrl").unwrap_or("").to_owned(),
        _ => s(&a, "id").context("id is required (from extmodels_search)")?.to_owned(),
    };
    let job_id = format!("x{}", studio_core::db::now_ms());
    let src_name = serde_json::to_value(source)?.as_str().unwrap_or("").to_owned();
    let job = Arc::new(Mutex::new(ImportJob::new(&job_id, &idea, &src_name, &source_id, s(&a, "name").unwrap_or("model"), postprocess, submit, studio_core::db::now_ms())));
    let save = |ctx: &Ctx, j: &Arc<Mutex<ImportJob>>| {
        let g = j.lock().unwrap();
        let _ = extimport::save(&ctx.db, &g);
        let _ = ctx.db.report_progress(ctx.role, ctx.idea.as_deref(), &g.summary(), Some((g.progress() * 100.0).round() as i64));
    };
    macro_rules! stage {
        ($st:expr, $body:expr) => {{
            job.lock().unwrap().start($st)?;
            save(&ctx, &job);
            match $body {
                Ok(v) => {
                    job.lock().unwrap().finish($st, None);
                    save(&ctx, &job);
                    v
                }
                Err(e) => {
                    let msg = format!("{e:#}");
                    job.lock().unwrap().fail($st, &msg);
                    save(&ctx, &job);
                    return Err(e);
                }
            }
        }};
    }
    // 1. model details — from the source, never from the caller
    let model: ExtModel = stage!(ImportStage::Resolve, async {
        match source {
            ExtSource::Sketchfab => {
                let id = source_id.clone();
                blocking(move || SketchfabClient::new(4 << 20).model(&id)).await
            }
            ExtSource::Polypizza => {
                let id = source_id.clone();
                blocking(move || PolyPizzaClient::new(4 << 20).model(&id, &studio_media::genapi::api_key(extmodels::polypizza::KEY_ENV)?)).await
            }
            ExtSource::Fab => {
                let d = FabDeclaration {
                    listing_url: source_id.clone(),
                    title: s(&a, "title").unwrap_or("").to_owned(),
                    author: s(&a, "author").unwrap_or("").to_owned(),
                    license: ExtLicense::parse(s(&a, "license").unwrap_or("")),
                };
                d.validate()?;
                Ok(d.to_model())
            }
        }
    }
    .await);
    let name = studio_core::img3d::mesh_asset_name(s(&a, "name").unwrap_or(&model.name));
    {
        let mut g = job.lock().unwrap();
        g.name = name.clone();
        g.license = model.license.spdx().to_owned();
        g.outputs.attribution = Some(model.attribution());
    }
    // 2. licence policy
    let override_reason: Option<String> = stage!(ImportStage::License, {
        let verdict = extmodels::check(model.license, commercial(&ctx.project), postprocess);
        match verdict {
            Verdict::Allowed { notes } => {
                job.lock().unwrap().warnings.extend(notes);
                Ok::<_, anyhow::Error>(None)
            }
            Verdict::Blocked { reason, overridable } => {
                let approved = extimport::approved_override(&ctx.db, &src_name, &model.id).filter(|_| overridable);
                match approved {
                    Some(why) => {
                        job.lock().unwrap().warnings.push(format!("licence exception approved by the developer: {why} ({reason})"));
                        Ok(Some(why))
                    }
                    None => Err(anyhow::anyhow!(
                        "{reason}. {}",
                        if overridable { "Only the developer can approve an exception (Asset Forge → External models → Import anyway); pick another model or ask." } else { "This licence cannot be used in a game." }
                    )),
                }
            }
        }
    });
    job.lock().unwrap().license_override = override_reason.clone();
    if !model.downloadable && source != ExtSource::Fab {
        let msg = "the author has not made this model downloadable";
        job.lock().unwrap().fail(ImportStage::Download, msg);
        save(&ctx, &job);
        bail!("{msg}");
    }
    // 3. download (or read the Fab file)
    let slug = extmodels::slug(&name);
    let (raw_dir, raw_rel_dir) = ctx.staging_dir(&format!("raw/{slug}"))?;
    let fab_file: Option<PathBuf> = match source {
        ExtSource::Fab => Some(resolve_fab_file(&ctx, s(&a, "file").context("file is required for source fab")?)?),
        _ => None,
    };
    let bytes: Vec<u8> = stage!(ImportStage::Download, async {
        match source {
            // read and staged in the next step
            ExtSource::Fab => Ok::<_, anyhow::Error>(vec![]),
            ExtSource::Sketchfab => {
                extimport::take_download_slot(&ctx.db, "sketchfab", studio_core::db::now_ms())?;
                let id = model.id.clone();
                blocking(move || {
                    let token = studio_media::genapi::api_key(extmodels::sketchfab::TOKEN_ENV)?;
                    let c = SketchfabClient::new(extmodels::MAX_ARCHIVE_BYTES);
                    let links = c.download_links(&id, &token)?;
                    let (_, link) = links.pick().context("no glb/gltf archive")?;
                    c.fetch(link)
                })
                .await
            }
            ExtSource::Polypizza => {
                extimport::take_download_slot(&ctx.db, "polypizza", studio_core::db::now_ms())?;
                let url = model.direct_download.clone().context("Poly Pizza gave no download link")?;
                blocking(move || PolyPizzaClient::new(extmodels::MAX_ARCHIVE_BYTES).fetch(&url)).await
            }
        }
    }
    .await);
    // 4. unpack + licence sidecar
    let (main_abs, files) = stage!(ImportStage::Unpack, {
        let _ = std::fs::remove_dir_all(&raw_dir);
        match &fab_file {
            Some(f) => extmodels::stage_local_file(f, &raw_dir, &slug),
            None => extmodels::unpack_model(&bytes, &raw_dir, &slug),
        }
    });
    let main_rel = ctx.rel(&main_abs);
    let file_rels: Vec<String> = files.iter().map(|f| ctx.rel(f)).collect();
    let date = utc_now();
    let sidecar_json = extmodels::license_sidecar(&model, &file_rels, &idea, &date, override_reason.as_deref());
    let write_sidecar = |asset: &Path| -> Result<PathBuf> {
        let stem = asset.file_stem().and_then(|s| s.to_str()).unwrap_or("model");
        let p = asset.with_file_name(format!("{stem}.license.json"));
        std::fs::write(&p, serde_json::to_vec_pretty(&sidecar_json)?)?;
        Ok(p)
    };
    let raw_sidecar = write_sidecar(&main_abs)?;
    {
        let mut g = job.lock().unwrap();
        g.outputs.raw = Some(main_rel.clone());
        g.outputs.license_sidecar = Some(ctx.rel(&raw_sidecar));
    }
    // 5. clean-up (Blender), 6. audit + turntable
    let kind = s(&a, "kind").unwrap_or("prop").to_owned();
    let (budget, tier, max_tex) = crate::asset3d::kind_budget(&kind, a.get("triBudget").and_then(Value::as_u64));
    let mut final_rel = main_rel.clone();
    let mut report = Value::Null;
    let mut thumbs: Vec<String> = vec![];
    if postprocess {
        match crate::asset3d::blender() {
            Ok(_) => {
                let mut pp = json!({"input": main_rel, "name": name, "kind": kind, "triBudget": budget});
                if let Some(h) = a.get("targetHeight") {
                    pp["targetHeight"] = h.clone();
                }
                if let Some(l) = a.get("lods") {
                    pp["lods"] = l.clone();
                }
                let r = stage!(ImportStage::PostProcess, crate::asset3d::model_postprocess(ctx.clone(), pp).await);
                if let Some(o) = r.get("output").and_then(Value::as_str) {
                    final_rel = o.to_owned();
                    let (fa, _) = ctx.read_path(o)?;
                    let side = write_sidecar(&fa)?;
                    job.lock().unwrap().outputs.license_sidecar = Some(ctx.rel(&side));
                }
                thumbs = r.get("turntable").and_then(Value::as_array).map(|t| t.iter().filter_map(|x| x.as_str().map(str::to_owned)).collect()).unwrap_or_default();
                report = json!({"blender": r.get("blender"), "audit": r.get("audit")});
                let mut g = job.lock().unwrap();
                g.start(ImportStage::Audit)?;
                g.finish(ImportStage::Audit, Some("audit + turntable ran with the clean-up".into()));
            }
            Err(e) => {
                let mut g = job.lock().unwrap();
                g.skip(ImportStage::PostProcess, "Blender not found");
                g.warnings.push(format!("{e:#} — the raw model was kept; run model_postprocess once Blender is installed"));
            }
        }
    }
    if matches!(job.lock().unwrap().state(ImportStage::Audit), extimport::ImportState::Pending) {
        let (fa, _) = ctx.read_path(&final_rel)?;
        let audit = stage!(ImportStage::Audit, async {
            let audit = crate::asset3d::audit_model(fa.clone(), tier, budget, max_tex).await;
            let t = crate::asset3d::turntable(fa.clone(), ctx.previews_dir(&format!("extmodels/{job_id}"))).await.unwrap_or_default();
            Ok::<_, anyhow::Error>((audit, t))
        }
        .await);
        report = json!({"audit": audit.0});
        thumbs = audit.1.iter().map(|p| p.to_string_lossy().into_owned()).collect();
    }
    {
        let mut g = job.lock().unwrap();
        g.outputs.model = Some(final_rel.clone());
        g.outputs.report = Some(report.clone());
        g.outputs.thumbnails = thumbs.clone();
    }
    save(&ctx, &job);
    // 7. review
    let mut review = Value::Null;
    if submit {
        let mut sub = json!({"path": final_rel, "tier": tier});
        if let Some(id) = s(&a, "assetId") {
            sub["assetId"] = json!(id);
        }
        review = stage!(ImportStage::Submit, crate::gate::submit(ctx.clone(), sub).await);
        job.lock().unwrap().outputs.review_id = review.get("reviewItemId").and_then(Value::as_i64);
    }
    save(&ctx, &job);
    let g = job.lock().unwrap().clone();
    let mut out = json!({
        "job": g.id,
        "source": source,
        "model": final_rel,
        "raw": main_rel,
        "rawDir": raw_rel_dir,
        "license": model.license.spdx(),
        "licenseOverride": g.license_override,
        "attribution": g.outputs.attribution,
        "licenseSidecar": g.outputs.license_sidecar,
        "report": report,
        "turntable": thumbs,
        "review": review,
        "warnings": g.warnings,
        "next": if submit { "Submitted for Tier-2 review; wait for the human decision." } else { "Look at the turntable and the audit; then submit_for_review {path: model, assetId} (the licence sidecar travels with it)." },
    });
    if let Some(t) = g.outputs.thumbnails.first() {
        out["__image"] = json!(t);
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn role_allowlists_match_roles_rs() {
        for (role, tools) in ROLE_TOOLS {
            for t in *tools {
                assert!(role.may_call(t), "{role:?} should call {t}");
            }
        }
        assert!(!Role::IdeationGeneralist.may_call("extmodels_import"), "ideation searches only");
        assert!(!Role::UiDesign2d.may_call("extmodels_import"));
        assert!(!Role::AudioSound.may_call("texture_upscale"));
        assert_eq!(list(Role::Modeling3d).len(), 3);
        assert_eq!(list(Role::IdeationGeneralist).len(), 1);
    }

    #[test]
    fn options_from_arguments() {
        let o = upscale_options(&json!({"mode": "pixel", "algo": "scale3x", "scale": 3, "tileable": true})).unwrap();
        assert_eq!(o.mode, UpscaleMode::Pixel { algo: PixelAlgo::Scale3x });
        assert!(o.tileable && o.scale == 3);
        let d = upscale_options(&json!({})).unwrap();
        assert_eq!((d.mode, d.scale), (UpscaleMode::Ai { model: UpscaleModel::General }, 2));
        assert!(upscale_options(&json!({"mode": "pixel", "algo": "scale2x", "scale": 3})).is_err());
        assert!(upscale_options(&json!({"mode": "magic"})).is_err());
        assert!(upscale_options(&json!({"model": "nope"})).is_err());
        let t = upscale_options(&json!({"mode": "smooth", "target": [512, 256]})).unwrap();
        assert_eq!(t.target, Some((512, 256)));
    }

    #[tokio::test]
    async fn batch_upscale_retains_each_successful_comparison() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let project = dir.path();
        let worktree = project.join("role");
        let files = ["_Staging/i1/sprites/left/Beacon.png", "_Staging/i1/sprites/broken.png",
            "_Staging/i1/sprites/right/Beacon.png"];
        for (name, color) in [(files[0], [200, 70, 40, 255]), (files[2], [50, 170, 80, 255])] {
            let path = worktree.join(name);
            std::fs::create_dir_all(path.parent().unwrap())?;
            image::RgbaImage::from_pixel(4, 4, image::Rgba(color)).save(path)?;
        }
        std::fs::write(worktree.join(files[1]), b"broken input")?;
        let role = Role::UiDesign2d;
        let ctx = Arc::new(Ctx::new(&crate::Args {
            project: project.to_owned(), worktree: Some(worktree.clone()), role: role.dir().to_owned(),
            idea: Some("i1".to_owned()), persona: None,
        })?);
        let reply = crate::tools::call(ctx.clone(), "texture_upscale", json!({
            "mode":"pixel", "algo":"nearest", "inputs":files,
        })).await;
        let output: Value = serde_json::from_str(reply["content"][0]["text"].as_str().unwrap())?;
        assert_eq!(output["failed"], 1);
        assert_eq!(output["comparisonCount"], 2);
        assert!(reply["content"].as_array().unwrap().iter().any(|entry| entry["type"] == "image"));
        let receipt = tool_preview::Reference::parse(output["previewReceipt"].clone())
            .context("Missing comparison receipt")?;
        assert_eq!(receipt.kind(), tool_preview::Kind::TextureUpscale);
        assert_eq!(receipt.kind().submission_kind(role), None);
        studio_core::timeline::Recorder::new(ctx.db.clone()).on_notification(
            studio_core::codex::protocol::method::ITEM_COMPLETED,
            &json!({
                "threadId":"texture-thread", "turnId":"test-turn",
                "item":{"type":"mcpToolCall", "id":"upscale", "status":"completed",
                    "server":studio_core::codex::agent::STUDIO_MCP_SERVER, "tool":"texture_upscale",
                    "result":reply}
            }),
        );
        let events = studio_core::timeline::events(&ctx.db, "texture-thread")?;
        assert_eq!(events.len(), 1);
        assert_eq!(tool_preview::Reference::in_event(&events[0].body), Some(receipt.clone()));
        let assets = receipt.resolve(project, &worktree, "i1", role)?;
        assert_eq!(assets.len(), 2);
        for (asset, color) in assets.iter().zip([[200, 70, 40, 255], [50, 170, 80, 255]]) {
            let file = project.join(&asset.relative);
            let pixels = image::open(&file)?.to_rgba8();
            assert_eq!(pixels.dimensions(), (22, 8));
            assert_eq!(pixels.get_pixel(0, 0).0, color);
            assert_eq!(pixels.get_pixel(14, 0).0, color);
            assert_eq!(studio_core::review::sha256_file(&file)?, asset.sha256);
        }
        assert!(receipt.resolve(project, project, "i1", role).is_err());
        assert!(receipt.resolve(project, &worktree, "i2", role).is_err());
        assert!(receipt.resolve(project, &worktree, "i1", Role::Modeling3d).is_err());
        Ok(())
    }

    #[test]
    fn licence_defaults_follow_the_project() {
        assert!(!default_licenses(true).contains(&ExtLicense::CcByNc));
        assert!(default_licenses(false).contains(&ExtLicense::CcByNc));
        assert_eq!(parse_licenses(&json!({"licenses": ["cc0", "by", "nope"]})), vec![ExtLicense::Cc0, ExtLicense::CcBy]);
    }

    #[test]
    fn hits_carry_verdict_and_attribution() {
        let m = ExtModel {
            source: ExtSource::Sketchfab,
            id: "a9f7dd1d84864736a9786d8e2878eaa8".into(),
            name: "Barrel".into(),
            author: "Jane".into(),
            author_url: None,
            page_url: "https://sketchfab.com/3d-models/a".into(),
            license: ExtLicense::CcByNc,
            license_label: "CC Attribution-NonCommercial".into(),
            license_url: String::new(),
            thumbnail: None,
            triangles: Some(900),
            vertices: None,
            formats: vec!["glb".into()],
            download_bytes: Some(3 << 20),
            animated: false,
            downloadable: true,
            tags: vec![],
            direct_download: None,
        };
        let h = hit_json(&m, true);
        assert_eq!(h["verdict"]["verdict"], "blocked");
        assert_eq!(h["downloadMB"], 3.0);
        assert!(h["attribution"].as_str().unwrap().contains("by Jane"));
        assert_eq!(hit_json(&m, false)["verdict"]["verdict"], "allowed");
    }
}
