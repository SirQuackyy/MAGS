//! Asset-creation accelerators: CC0 / local asset library, procedural SFX,
//! sprite operations and headless Blender recipes. Every destination is
//! resolved through `Ctx::write_path` (worktree + role allowlist).

use crate::Ctx;
use anyhow::{bail, Context, Result};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;
use studio_core::Role;
use studio_media::library::{self, AssetType, Source};

fn s<'a>(a: &'a Value, k: &str) -> Option<&'a str> {
    a.get(k).and_then(Value::as_str).filter(|s| !s.is_empty())
}

async fn blocking<T: Send + 'static>(f: impl FnOnce() -> Result<T> + Send + 'static) -> Result<T> {
    tokio::task::spawn_blocking(f).await?
}

impl Ctx {
    /// Worktree-relative forward-slash path for an absolute path inside the worktree.
    pub fn rel(&self, p: &Path) -> String {
        p.strip_prefix(&self.worktree).unwrap_or(p).to_string_lossy().replace('\\', "/")
    }

    /// This role's staging folder kind (`models`, `animations`, `sprites`, `audio`).
    pub fn staging_sub(&self) -> Option<&'static str> {
        match self.role {
            Role::Modeling3d => Some("models"),
            Role::AnimationRigging => Some("animations"),
            Role::UiDesign2d => Some("sprites"),
            Role::AudioSound => Some("audio"),
            _ => None,
        }
    }

    /// Absolute + relative path of a staging directory (`_Staging/<idea>/<sub>/<tail>`), allowlist-checked.
    pub fn staging_dir(&self, tail: &str) -> Result<(PathBuf, String)> {
        let idea = self.idea.as_deref().context("this tool needs an idea context (STUDIO_IDEA_ID)")?;
        let sub = self.staging_sub().with_context(|| format!("the {} role has no staging folder", self.role))?;
        let tail = tail.trim_matches('/');
        let rel = if tail.is_empty() { format!("_Staging/{idea}/{sub}") } else { format!("_Staging/{idea}/{sub}/{tail}") };
        let (probe, _) = self.write_path(&format!("{rel}/.probe"))?;
        Ok((probe.parent().unwrap().to_path_buf(), rel))
    }
}

fn cache_dir() -> Option<PathBuf> {
    studio_core::config::studio_data_dir().map(|d| d.join("cache").join("asset-library"))
}

// ---------------------------------------------------------------------------
// asset_library_search / asset_library_fetch
// ---------------------------------------------------------------------------

/// Which asset types each role may pull into its staging folder.
fn role_types(role: Role) -> &'static [AssetType] {
    match role {
        Role::Modeling3d => &[AssetType::Model, AssetType::Texture, AssetType::Hdri, AssetType::Package],
        Role::AnimationRigging => &[AssetType::Model, AssetType::Package],
        Role::UiDesign2d => &[AssetType::Texture],
        Role::AudioSound => &[AssetType::Audio],
        _ => &[],
    }
}

pub async fn library_search(ctx: Arc<Ctx>, a: Value) -> Result<Value> {
    let query = s(&a, "query").unwrap_or("").to_owned();
    let t = AssetType::parse(s(&a, "type").unwrap_or("any")).context("type must be model|texture|hdri|audio|package|any")?;
    let limit = a.get("limit").and_then(Value::as_u64).unwrap_or(10).clamp(1, 50) as usize;
    let sources: Vec<Source> = match s(&a, "source").unwrap_or("all") {
        "all" => vec![Source::Local, Source::Polyhaven, Source::Ambientcg],
        other => vec![Source::parse(other).context("source must be polyhaven|ambientcg|local|all")?],
    };
    let cfg = ctx.cfg.asset_library.clone();
    // the machine's shared asset library (other projects' approved assets) is searched like a local pack
    let mut folders = cfg.search_folders(&library::local::default_folders());
    folders.extend(studio_core::workspace::shared_library_dir(&ctx.cfg.workspace).filter(|d| d.is_dir()));
    blocking(move || {
        let http = library::http::Http::new(cfg.max_download_mb << 20);
        let cache = cache_dir();
        let mut results = vec![];
        let mut errors = vec![];
        let mut searched = vec![];
        for src in sources {
            match src {
                Source::Polyhaven | Source::Ambientcg if !cfg.online => {
                    errors.push(format!("{src:?}: online sources are disabled (asset_library.online = false)"));
                }
                Source::Polyhaven if matches!(t, AssetType::Any | AssetType::Model | AssetType::Texture | AssetType::Hdri) => {
                    searched.push("polyhaven");
                    match library::polyhaven::listing(&http, cache.as_deref(), t) {
                        Ok(list) => results.extend(library::polyhaven::search(&list, &query, t, limit)),
                        Err(e) => errors.push(format!("polyhaven: {e:#}")),
                    }
                }
                Source::Ambientcg if matches!(t, AssetType::Any | AssetType::Texture | AssetType::Hdri) => {
                    searched.push("ambientcg");
                    match http.get_json(&library::ambientcg::search_url(&query, t, limit)) {
                        Ok(v) => results.extend(library::ambientcg::parse_search(&v, &query, t, limit)),
                        Err(e) => errors.push(format!("ambientcg: {e:#}")),
                    }
                }
                Source::Local => {
                    searched.push("local");
                    let idx = library::local::load_or_build(cache.as_ref().map(|c| c.join("local-index.json")).as_deref(), &folders);
                    if idx.truncated {
                        errors.push("local: index truncated at 300k files — narrow asset_library.folders".into());
                    }
                    results.extend(library::local::search(&idx, &query, t, limit));
                }
                _ => {}
            }
        }
        Ok(json!({
            "query": query,
            "results": results,
            "searched": searched,
            "errors": errors,
            "localFolders": folders.iter().map(|f| json!({"path": f, "exists": f.is_dir()})).collect::<Vec<_>>(),
            "tip": "Prefer reusing a CC0/owned asset over generating one. Fetch with asset_library_fetch {source, id}; every fetch is credited in Docs/CREDITS.md.",
        }))
    })
    .await
}

fn clean(s: &str) -> String {
    s.chars().map(|c| if c.is_control() || matches!(c, '|' | '`' | '*' | '[' | ']') { ' ' } else { c }).collect::<String>().split_whitespace().collect::<Vec<_>>().join(" ")
}

/// `YYYY-MM-DD` (UTC) without a date crate.
fn today() -> String {
    let days = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs() / 86_400).unwrap_or(0) as i64;
    // Howard Hinnant's civil_from_days
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + if m <= 2 { 1 } else { 0 };
    format!("{y:04}-{m:02}-{d:02}")
}

/// Append one attribution line to the main project's `Docs/CREDITS.md` (created on first use).
pub fn append_credit(project: &Path, credit: &library::Credit, staged: &str, idea: &str) -> Result<PathBuf> {
    use std::io::Write;
    let path = project.join("Docs").join("CREDITS.md");
    std::fs::create_dir_all(path.parent().unwrap())?;
    let fresh = !path.exists();
    let mut f = std::fs::OpenOptions::new().create(true).append(true).open(&path)?;
    if fresh {
        f.write_all(b"# Credits\n\nThird-party assets used in this project. Lines are appended automatically by MAGS's asset library; keep entries for assets you ship.\n\n")?;
    }
    let authors = if credit.authors.is_empty() { "unknown author".to_owned() } else { credit.authors.iter().map(|a| clean(a)).collect::<Vec<_>>().join(", ") };
    let lic = match &credit.license_url {
        Some(u) => format!("{} ({})", clean(&credit.license), clean(u)),
        None => clean(&credit.license),
    };
    let line = format!(
        "- {} — {:?} `{}` <{}> by {} — {} — idea {}, staged as {} ({})\n",
        clean(&credit.name),
        credit.source,
        clean(&credit.source_id).replace('`', ""),
        clean(&credit.url),
        authors,
        lic,
        clean(idea),
        clean(staged),
        today()
    );
    f.write_all(line.as_bytes())?;
    Ok(path)
}

pub async fn library_fetch(ctx: Arc<Ctx>, a: Value) -> Result<Value> {
    let source = Source::parse(s(&a, "source").context("source is required (polyhaven|ambientcg|local)")?).context("source must be polyhaven|ambientcg|local")?;
    let id = s(&a, "id").context("id is required (from asset_library_search)")?.to_owned();
    let want = AssetType::parse(s(&a, "type").unwrap_or("any")).context("type must be model|texture|hdri|audio|package|any")?;
    let allowed = role_types(ctx.role);
    if allowed.is_empty() {
        bail!("the {} role cannot stage assets", ctx.role);
    }
    if want != AssetType::Any && !allowed.contains(&want) {
        bail!("the {} role can fetch {:?}, not {want:?}", ctx.role, allowed);
    }
    let cfg = ctx.cfg.asset_library.clone();
    if source != Source::Local && !cfg.online {
        bail!("online sources are disabled (asset_library.online = false)");
    }
    // the machine's shared asset library (other projects' approved assets) is searched like a local pack
    let mut folders = cfg.search_folders(&library::local::default_folders());
    folders.extend(studio_core::workspace::shared_library_dir(&ctx.cfg.workspace).filter(|d| d.is_dir()));
    // local: check type before copying anything; online: one folder per asset (relative includes stay intact)
    let (dest_abs, dest_rel) = if source == Source::Local {
        let (_, _, kind) = library::local::resolve(&folders, &id)?;
        if !allowed.contains(&kind) {
            bail!("`{id}` is a {kind:?}; the {} role can fetch {:?}", ctx.role, allowed);
        }
        ctx.staging_dir(if kind == AssetType::Package { "packages" } else { "" })?
    } else {
        let folder = library::sanitize_component(&id).context("invalid id")?;
        ctx.staging_dir(&folder)?
    };
    let req = library::FetchRequest {
        id: id.clone(),
        asset_type: want,
        resolution: s(&a, "resolution").map(str::to_owned).unwrap_or_else(|| cfg.default_resolution.clone()),
        format: s(&a, "format").map(str::to_owned),
        maps: a.get("maps").and_then(Value::as_array).map(|m| m.iter().filter_map(Value::as_str).map(str::to_owned).collect()).unwrap_or_default(),
    };
    let max = cfg.max_download_mb << 20;
    let dest2 = dest_abs.clone();
    let res = blocking(move || {
        let http = library::http::Http::new(max);
        match source {
            Source::Polyhaven => library::polyhaven::fetch(&http, &req, &dest2),
            Source::Ambientcg => library::ambientcg::fetch(&http, &req, &dest2),
            Source::Local => library::local::fetch(&folders, &req.id, &dest2, max),
        }
    })
    .await?;
    if !allowed.contains(&res.asset_type) {
        for f in &res.files {
            let _ = std::fs::remove_file(f);
        }
        bail!("`{id}` is a {:?}; the {} role can fetch {:?}", res.asset_type, ctx.role, allowed);
    }
    let idea = ctx.idea.clone().unwrap_or_default();
    let main_rel = ctx.rel(&res.main);
    let stem = res.main.file_stem().and_then(|s| s.to_str()).unwrap_or("asset").to_owned();
    let license_path = res.main.with_file_name(format!("{stem}.license.json"));
    let asset_id = s(&a, "assetId").map(str::to_owned);
    std::fs::write(
        &license_path,
        serde_json::to_vec_pretty(&json!({
            "credit": res.credit,
            "assetId": asset_id,
            "idea": idea,
            "fetched": today(),
            "files": res.files.iter().map(|f| ctx.rel(f)).collect::<Vec<_>>(),
        }))?,
    )?;
    let credits = append_credit(&ctx.project, &res.credit, &main_rel, &idea)?;
    let _ = ctx.db.meta_set(&format!("credit:{main_rel}"), &serde_json::to_string(&res.credit)?);
    let mut next = vec![];
    match (ctx.role, res.asset_type) {
        (Role::Modeling3d | Role::AnimationRigging, AssetType::Model) => next.push(format!(
            "blender_batch {{recipe:\"unity_fbx_export\", input:\"{main_rel}\"}} → Unity-ready FBX in _Staging/{idea}/{}/ (textures copied as sidecars), then mesh_budget_and_rig_auditor and submit_for_review with assetId.",
            ctx.staging_sub().unwrap_or("models")
        )),
        (_, AssetType::Package) => {}
        _ => next.push(format!("submit_for_review {{path:\"{main_rel}\", assetId:\"…\", kind:\"{}\"}}", if ctx.role == Role::UiDesign2d { "sprite" } else if ctx.role == Role::AudioSound { "audio" } else { "model" })),
    }
    Ok(json!({
        "source": source,
        "id": id,
        "type": res.asset_type,
        "stagedDir": dest_rel,
        "main": main_rel,
        "files": res.files.iter().map(|f| ctx.rel(f)).collect::<Vec<_>>(),
        "bytes": res.bytes,
        "credit": res.credit,
        "licenseFile": ctx.rel(&license_path),
        "creditsFile": credits,
        "notes": res.notes,
        "next": next,
    }))
}

// ---------------------------------------------------------------------------
// sfx_generate
// ---------------------------------------------------------------------------

pub async fn sfx_generate(ctx: Arc<Ctx>, a: Value) -> Result<Value> {
    use studio_media::sfx;
    let preset = sfx::Preset::parse(s(&a, "preset").context("preset is required")?)
        .with_context(|| format!("unknown preset; use one of {}", sfx::ALL_PRESETS.iter().map(|p| p.name()).collect::<Vec<_>>().join(", ")))?;
    let variations = a.get("variations").and_then(Value::as_u64).unwrap_or(4).clamp(1, 32) as u32;
    let name = s(&a, "name").unwrap_or(preset.name()).to_owned();
    // default seed: stable per (idea, name) so re-running reproduces the same takes
    let seed = a.get("seed").and_then(Value::as_u64)
        .unwrap_or_else(|| sfx::default_seed(&name, ctx.idea.as_deref()));
    let opts = sfx::GenerateOptions {
        preset,
        variations,
        seed,
        name,
        duration_scale: a.get("durationScale").and_then(Value::as_f64).unwrap_or(1.0).clamp(0.25, 4.0) as f32,
        overrides: a.get("params").filter(|v| v.is_object()).cloned(),
    };
    let kind_name = s(&a, "kind").unwrap_or(preset.audio_kind()).to_owned();
    let kind = studio_media::audio::AudioKind::parse(&kind_name).context("kind must be sfx|ui")?;
    let master = a.get("master").and_then(Value::as_bool).unwrap_or(true);
    let (raw_dir, _) = ctx.staging_dir("raw")?;
    let (out_dir, _) = ctx.staging_dir("")?;
    let idea = ctx.idea.clone().context("This tool needs an idea context")?;
    blocking(move || {
        std::fs::create_dir_all(&raw_dir)?;
        // Master and archive this invocation's WAVs before publishing to the
        // existing staged filenames, which another invocation can overwrite.
        let scratch = tempfile::Builder::new().prefix(".sfx-").tempdir_in(&out_dir)?;
        let files = sfx::generate_batch(&opts, &scratch.path().join("raw"))?;
        let mastered = if master {
            let mo = studio_media::audio::MasterOptions::generated_wav(kind, scratch.path().join("mastered"));
            let inputs: Vec<PathBuf> = files.iter().map(|f| f.path.clone()).collect();
            studio_media::audio::master_batch(&inputs, &mo)
        } else {
            Vec::new()
        };
        let mut takes = Vec::with_capacity(files.len());
        let mut preview_paths = Vec::with_capacity(files.len());
        let mut publish = Vec::with_capacity(files.len() + mastered.len());
        for (i, f) in files.iter().enumerate() {
            let raw = raw_dir.join(f.path.file_name().context("Missing raw sound name")?);
            let (raw, raw_rel) = ctx.write_path(&ctx.rel(&raw))?;
            publish.push((&f.path, raw));
            let mut preview_path = (ctx.rel(&f.path), false);
            let mut take = json!({ "raw": raw_rel, "durationS": f.duration_s, "variation": f.variation, "params": f.params });
            if let Some(report) = mastered.get(i) {
                match report {
                    Ok(rep) => {
                        let destination = out_dir.join(rep.output.file_name().context("Missing mastered sound name")?);
                        let (destination, rel) = ctx.write_path(&ctx.rel(&destination))?;
                        publish.push((&rep.output, destination));
                        let (pass, problems) = crate::gate::audio_gate(&rep.after, kind);
                        take["mastered"] = json!(rel);
                        preview_path = (ctx.rel(&rep.output), true);
                        take["lufs"] = json!(rep.after.integrated_lufs);
                        take["truePeakDbtp"] = json!(rep.after.true_peak_dbtp);
                        take["gateWillPass"] = json!(pass);
                        take["gateProblems"] = json!(problems);
                        take["warnings"] = json!(rep.warnings);
                    }
                    Err(error) => take["masterError"] = json!(error.replace(&scratch.path().display().to_string(), &out_dir.display().to_string())),
                }
            }
            preview_paths.push(preview_path);
            takes.push(take);
        }
        let previews: Vec<_> = preview_paths.iter().map(|(path, mastered)| (path.as_str(), *mastered)).collect();
        let preview = studio_core::tool_preview::write_sfx_takes(&ctx.project, &ctx.worktree, &idea, ctx.role, &previews);
        for (source, destination) in publish {
            std::fs::rename(source, &destination)
                .with_context(|| format!("Stage generated sound {}", ctx.rel(&destination)))?;
        }
        for take in &takes {
            if let Some(rel) = take.get("mastered").and_then(Value::as_str) {
                let _ = ctx.db.meta_set(&format!("master-kind:{rel}"), &kind_name);
            }
        }
        let mut result = json!({
            "preset": preset,
            "seed": seed,
            "kind": kind_name,
            "takes": takes,
            "note": "Audition the takes. Use gateWillPass to check eligibility before submitting a mastered file with its assetId.",
        });
        match preview {
            Ok(receipt) => result["previewReceipt"] = json!(receipt),
            Err(error) => {
                tracing::warn!(%error, "Could not archive generated sound previews");
                result["previewStatus"] = json!("Exact saved preview unavailable. The sound takes were generated.");
            }
        }
        Ok(result)
    })
    .await
}

// ---------------------------------------------------------------------------
// sprite_tool
// ---------------------------------------------------------------------------

fn palette_arg(ctx: &Ctx, p: &Value) -> Result<Option<Vec<[u8; 3]>>> {
    match p.get("palette") {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(s)) if s == "style-bible" => {
            let bible = studio_media::style::load_bible(&ctx.worktree.join(".gamedev-agent/style-bible"))?;
            if bible.palette.is_empty() {
                bail!("the style bible has no palette hex colours");
            }
            Ok(Some(bible.palette))
        }
        Some(Value::Array(a)) => Ok(Some(
            a.iter()
                .map(|c| {
                    let c = studio_media::sprite_ops::parse_color(c.as_str().context("palette entries are hex strings")?)?;
                    Ok([c[0], c[1], c[2]])
                })
                .collect::<Result<Vec<_>>>()?,
        )),
        _ => bail!("palette must be an array of hex colours or \"style-bible\""),
    }
}

fn png_out(ctx: &Ctx, explicit: Option<&str>, input_rel: &str, suffix: &str) -> Result<(PathBuf, String)> {
    let rel = match explicit {
        Some(o) => o.to_owned(),
        None => {
            let (dir, file) = input_rel.rsplit_once('/').unwrap_or(("", input_rel));
            let stem = file.rsplit_once('.').map(|(s, _)| s).unwrap_or(file);
            if dir.is_empty() { format!("{stem}_{suffix}.png") } else { format!("{dir}/{stem}_{suffix}.png") }
        }
    };
    if !rel.to_ascii_lowercase().ends_with(".png") {
        bail!("output must be a .png");
    }
    ctx.write_path(&rel)
}

pub async fn sprite_tool(ctx: Arc<Ctx>, a: Value) -> Result<Value> {
    use studio_media::sprite_ops as ops;
    let op = s(&a, "op").context("op is required")?.to_owned();
    let p = a.get("params").cloned().unwrap_or(json!({}));
    let mut inputs: Vec<(PathBuf, String)> = vec![];
    for v in a.get("inputs").and_then(Value::as_array).cloned().unwrap_or_default().iter().chain(a.get("input")) {
        let path = v.as_str().context("inputs must be strings")?;
        inputs.push(ctx.read_path(path)?);
    }
    if inputs.is_empty() {
        bail!("pass `inputs` (array) or `input`");
    }
    if inputs.len() > 1024 {
        bail!("at most 1024 inputs");
    }
    let output = s(&a, "output").map(str::to_owned);
    if output.is_some() && inputs.len() > 1 && op != "pack_atlas" {
        bail!("`output` only applies to a single input (or pack_atlas)");
    }
    let palette = palette_arg(&ctx, &p)?;
    let u = |k: &str, d: u64| p.get(k).and_then(Value::as_u64).unwrap_or(d);
    let b = |k: &str, d: bool| p.get(k).and_then(Value::as_bool).unwrap_or(d);
    let mut result = match op.as_str() {
        "pack_atlas" => {
            let out = output.context("pack_atlas needs `output` (…/Name.png; Name.json is written next to it)")?;
            let (out_abs, out_rel) = png_out(&ctx, Some(&out), "", "")?;
            let sidecar = Path::new(&out_rel).with_extension("json");
            let (allowed, rel) = ctx.write_path(sidecar.to_str().context("Invalid atlas manifest path")?)?;
            anyhow::ensure!(
                Path::new(&rel) == sidecar && allowed == out_abs.with_extension("json"),
                "Invalid atlas manifest path"
            );
            for path in [&out_abs, &allowed] {
                match path.symlink_metadata() {
                    Ok(meta) => anyhow::ensure!(meta.is_file(), "Atlas output is redirected"),
                    Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                    Err(error) => return Err(error.into()),
                }
                let parent = path.parent().context("Invalid atlas output directory")?;
                anyhow::ensure!(
                    studio_core::guard::dunce_canonical(parent) == parent,
                    "Atlas output directory is redirected"
                );
            }
            let opts = ops::AtlasOptions {
                padding: u("padding", 2) as u32,
                power_of_two: b("powerOfTwo", true),
                max_size: u("maxSize", 4096).clamp(64, 16384) as u32,
                trim: b("trim", true),
                extrude: u("extrude", 0).min(8) as u32,
            };
            let files: Vec<PathBuf> = inputs.iter().map(|i| i.0.clone()).collect();
            let rep = blocking(move || ops::pack_files(&files, &out_abs, &opts)).await?;
            json!({ "op": op, "atlas": ctx.rel(&rep.atlas), "json": ctx.rel(&rep.json), "width": rep.width, "height": rep.height, "occupancy": rep.occupancy, "frames": rep.frames,
                       "note": "frames[].unityRect is bottom-left origin for Unity sprite slicing." })
        }
        "slice_grid" => {
            let mut results = vec![];
            for (abs, rel) in inputs {
                let (dir, file) = rel.rsplit_once('/').unwrap_or(("", rel.as_str()));
                let stem = file.rsplit_once('.').map(|(s, _)| s).unwrap_or(file);
                let out_rel = s(&p, "outputDir").map(str::to_owned).unwrap_or_else(|| format!("{dir}/{stem}_frames"));
                let (probe, _) = ctx.write_path(&format!("{}/.probe", out_rel.trim_end_matches('/')))?;
                let out_dir = probe.parent().unwrap().to_path_buf();
                let cell = match (p.get("cellWidth").and_then(Value::as_u64), p.get("cellHeight").and_then(Value::as_u64)) {
                    (Some(w), Some(h)) => Some((w as u32, h as u32)),
                    _ => None,
                };
                let grid = match (p.get("columns").and_then(Value::as_u64), p.get("rows").and_then(Value::as_u64)) {
                    (Some(c), Some(r)) => Some((c as u32, r as u32)),
                    _ => None,
                };
                let (margin, spacing, skip) = (u("margin", 0) as u32, u("spacing", 0) as u32, b("skipEmpty", true));
                let cells = blocking(move || {
                    let (w, h) = image::image_dimensions(&abs)?;
                    let cells = ops::grid_cells(w, h, cell, grid, margin, spacing)?;
                    ops::slice_file(&abs, &out_dir, &cells, skip)
                })
                .await?;
                results.push(json!({ "input": rel, "frames": cells.iter().map(|(c, p)| json!({"path": ctx.rel(p), "cell": c})).collect::<Vec<_>>() }));
            }
            json!({ "op": op, "results": results })
        }
        "pixelate" | "quantize_palette" | "outline" | "trim" | "pad" | "palette_swap" => {
            let mut results = vec![];
            for (abs, rel) in inputs {
                let suffix = match op.as_str() {
                    "pixelate" => "px",
                    "quantize_palette" => "q",
                    "outline" => "outline",
                    "trim" => "trim",
                    "pad" => "pad",
                    _ => "swap",
                };
                let (out_abs, out_rel) = png_out(&ctx, output.as_deref(), &rel, suffix)?;
                let op2 = op.clone();
                let p2 = p.clone();
                let pal = palette.clone();
                let style_dir = ctx.worktree.join(".gamedev-agent/style-bible");
                let extra = blocking(move || -> Result<Value> {
                    let img = ops::load(&abs)?;
                    let u = |k: &str, d: u64| p2.get(k).and_then(Value::as_u64).unwrap_or(d);
                    let (out, extra) = match op2.as_str() {
                        "pixelate" => (ops::pixelate(&img, u("factor", 4) as u32, p2.get("hardAlpha").and_then(Value::as_bool).unwrap_or(true), pal.as_deref(), p2.get("upscale").and_then(Value::as_bool).unwrap_or(false))?, json!({})),
                        "quantize_palette" => {
                            let pal = match pal {
                                Some(p) => p,
                                None => studio_media::style::load_bible(&style_dir)?.palette,
                            };
                            (ops::quantize(&img, &pal, p2.get("dither").and_then(Value::as_bool).unwrap_or(false))?, json!({"paletteSize": pal.len()}))
                        }
                        "outline" => {
                            let c = ops::parse_color(p2.get("color").and_then(Value::as_str).unwrap_or("#000000"))?;
                            (ops::outline(&img, c, u("thickness", 1) as u32, u("alphaThreshold", 0).min(254) as u8)?, json!({}))
                        }
                        "trim" => {
                            let (o, info) = ops::trim(&img, u("alphaThreshold", 0).min(254) as u8)?;
                            (o, serde_json::to_value(info)?)
                        }
                        "pad" => (ops::pad(&img, u("pixels", 0).min(1024) as u32, p2.get("powerOfTwo").and_then(Value::as_bool).unwrap_or(false)), json!({})),
                        _ => {
                            let map: Vec<([u8; 3], [u8; 3])> = p2
                                .get("map")
                                .and_then(Value::as_object)
                                .context("palette_swap needs params.map {\"#from\": \"#to\"}")?
                                .iter()
                                .map(|(f, t)| {
                                    let f = ops::parse_color(f)?;
                                    let t = ops::parse_color(t.as_str().context("map values are hex strings")?)?;
                                    Ok(([f[0], f[1], f[2]], [t[0], t[1], t[2]]))
                                })
                                .collect::<Result<_>>()?;
                            let (o, n) = ops::palette_swap(&img, &map, p2.get("tolerance").and_then(Value::as_f64).unwrap_or(2.0) as f32);
                            (o, json!({"pixelsChanged": n}))
                        }
                    };
                    let bytes = ops::save_png(&out, &out_abs)?;
                    Ok(json!({"width": out.width(), "height": out.height(), "bytes": bytes, "colors": ops::unique_colors(&out), "info": extra}))
                })
                .await?;
                results.push(json!({ "input": rel, "output": out_rel, "result": extra }));
            }
            json!({ "op": op, "results": results })
        }
        other => bail!("unknown op `{other}` (pack_atlas, slice_grid, pixelate, quantize_palette, outline, trim, pad, palette_swap)"),
    };
    if ctx.idea.is_some() {
        let publication = blocking(move || {
            publish_sprite_preview(&ctx, &mut result);
            Ok(result)
        })
        .await?;
        return Ok(publication);
    }
    Ok(result)
}

fn publish_sprite_preview(ctx: &Ctx, result: &mut Value) {
    let Some(idea) = ctx.idea.as_deref() else { return };
    let Some(operation) = s(result, "op") else { return };
    let outputs = match operation {
        "pack_atlas" => s(result, "atlas").into_iter().collect(),
        "slice_grid" => result["results"].as_array().into_iter().flatten()
            .flat_map(|entry| entry["frames"].as_array().into_iter().flatten())
            .filter_map(|frame| s(frame, "path")).collect::<Vec<_>>(),
        _ => result["results"].as_array().into_iter().flatten()
            .filter_map(|entry| s(entry, "output")).collect(),
    };
    if outputs.is_empty() {
        return;
    }
    match studio_core::tool_preview::write_sprites(
        &ctx.project, &ctx.worktree, idea, ctx.role, operation, &outputs,
    ) {
        Ok(receipt) => result["previewReceipt"] = json!(receipt),
        Err(error) => {
            tracing::warn!(%error, "Could not record sprite preview");
            result["previewStatus"] = json!("Exact saved preview unavailable. The sprite operation finished.");
        }
    }
}

// ---------------------------------------------------------------------------
// blender_batch
// ---------------------------------------------------------------------------

/// `ArmChair_01_1k` → `ArmChair_01` (drop Poly Haven-style resolution suffixes).
fn clean_stem(stem: &str) -> String {
    let low = stem.to_ascii_lowercase();
    for r in ["_1k", "_2k", "_4k", "_8k", "_16k"] {
        if low.ends_with(r) {
            return stem[..stem.len() - r.len()].to_owned();
        }
    }
    stem.to_owned()
}

pub fn default_output(recipe: &str, input_rel: &str, staging_root: Option<&str>, animation_role: bool) -> String {
    let (dir, file) = input_rel.rsplit_once('/').unwrap_or(("", input_rel));
    let stem = clean_stem(file.rsplit_once('.').map(|(s, _)| s).unwrap_or(file));
    let base = stem.trim_start_matches("SM_").trim_start_matches("SK_");
    let root = staging_root.filter(|r| input_rel.starts_with(&format!("{r}/"))).unwrap_or(dir);
    let name = match recipe {
        "unity_fbx_export" | "glb_to_fbx" => format!("{}{base}.fbx", if animation_role { "SK_" } else { "SM_" }),
        "decimate_lods" => format!("{stem}_LODs.fbx"),
        "auto_uv" => format!("{stem}_uv.fbx"),
        "apply_transforms" => format!("{stem}_applied.fbx"),
        _ => format!("{stem}.png"),
    };
    if root.is_empty() { name } else { format!("{root}/{name}") }
}

pub async fn blender_batch(ctx: Arc<Ctx>, a: Value) -> Result<Value> {
    use crate::blender_batch as bb;
    let recipe = s(&a, "recipe").context("recipe is required")?.to_owned();
    let (_, out_ext) = bb::recipe(&recipe).with_context(|| format!("unknown recipe; use one of {}", bb::RECIPES.iter().map(|r| r.0).collect::<Vec<_>>().join(", ")))?;
    let (in_abs, in_rel) = ctx.read_path(s(&a, "input").context("input is required")?)?;
    let in_ext = studio_media::library::ext_lower(&in_abs);
    if !bb::MODEL_INPUTS.contains(&in_ext.as_str()) {
        bail!("input must be one of {:?}", bb::MODEL_INPUTS);
    }
    if !in_abs.is_file() {
        bail!("`{in_rel}` does not exist");
    }
    let staging_root = ctx.idea.as_deref().zip(ctx.staging_sub()).map(|(i, s)| format!("_Staging/{i}/{s}"));
    let (out_abs, out_rel, preview) = match (s(&a, "output"), recipe.as_str()) {
        (None, "render_thumbnail") => {
            let dir = ctx.previews_dir("thumbnails");
            std::fs::create_dir_all(&dir)?;
            let p = dir.join(format!("{}.png", in_abs.file_stem().and_then(|s| s.to_str()).unwrap_or("model")));
            (p.clone(), p.display().to_string(), true)
        }
        (o, _) => {
            let rel = o.map(str::to_owned).unwrap_or_else(|| default_output(&recipe, &in_rel, staging_root.as_deref(), ctx.role == Role::AnimationRigging));
            let ext = rel.rsplit_once('.').map(|(_, e)| e.to_ascii_lowercase()).unwrap_or_default();
            let ok = match recipe.as_str() {
                "render_thumbnail" => ext == "png",
                "auto_uv" | "apply_transforms" => matches!(ext.as_str(), "fbx" | "glb" | "blend"),
                _ => ext == out_ext,
            };
            if !ok {
                bail!("output for `{recipe}` must end in .{out_ext}");
            }
            let (abs, rel) = ctx.write_path(&rel)?;
            (abs, rel, recipe == "render_thumbnail")
        }
    };
    let blender = bb::resolve_blender(studio_core::config::studio_config_dir().map(|d| d.join("toolchain.toml")).as_deref(), &bb::default_program_files())
        .context("Blender not found — install it from the Setup tab (winget BlenderFoundation.Blender) or set [paths] blender in %APPDATA%\\gamedev-studio\\toolchain.toml")?;
    let mut args = a.get("params").filter(|p| p.is_object()).cloned().unwrap_or(json!({}));
    args["input"] = json!(in_abs);
    args["output"] = json!(out_abs);
    if recipe == "glb_to_fbx" {
        args["requireGltf"] = json!(true);
    }
    let secs = a.get("timeoutSec").and_then(Value::as_u64).unwrap_or(600).clamp(30, 1800);
    let mut r = bb::run(&blender, &recipe, &args, Duration::from_secs(secs)).await?;
    r["output"] = json!(out_rel);
    if preview {
        r["__image"] = json!(out_abs);
    } else if out_abs.extension().and_then(|e| e.to_str()).map(|e| e.eq_ignore_ascii_case("fbx")).unwrap_or(false) && out_abs.is_file() {
        let tier = s(&a, "tier").map(str::to_owned);
        let p = out_abs.clone();
        if let Ok(audit) = blocking(move || Ok(serde_json::to_value(studio_mesh::audit::audit(&p, &crate::gate::budget(tier.as_deref(), None)?)?)?)).await {
            r["audit"] = audit;
        }
    }
    Ok(r)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_outputs() {
        assert_eq!(default_output("unity_fbx_export", "_Staging/i/models/ArmChair_01/ArmChair_01_1k.fbx", Some("_Staging/i/models"), false), "_Staging/i/models/SM_ArmChair_01.fbx");
        assert_eq!(default_output("glb_to_fbx", "_Staging/i/animations/Hero.glb", Some("_Staging/i/animations"), true), "_Staging/i/animations/SK_Hero.fbx");
        assert_eq!(default_output("decimate_lods", "_Staging/i/models/SM_Crate.fbx", Some("_Staging/i/models"), false), "_Staging/i/models/SM_Crate_LODs.fbx");
        assert_eq!(default_output("auto_uv", "x/rock.obj", None, false), "x/rock_uv.fbx");
        assert_eq!(clean_stem("Rock_2K"), "Rock");
    }

    #[test]
    fn credits_file() {
        let d = tempfile::tempdir().unwrap();
        let c = library::Credit {
            name: "Arm Chair 01\n| injected".into(),
            source: Source::Polyhaven,
            source_id: "ArmChair_01".into(),
            url: "https://polyhaven.com/a/ArmChair_01".into(),
            authors: vec!["Kirill Sannikov".into()],
            license: "CC0 1.0".into(),
            license_url: Some("https://creativecommons.org/publicdomain/zero/1.0/".into()),
        };
        append_credit(d.path(), &c, "_Staging/i/models/ArmChair_01/ArmChair_01_1k.fbx", "i").unwrap();
        append_credit(d.path(), &c, "_Staging/i/models/x.fbx", "i").unwrap();
        let text = std::fs::read_to_string(d.path().join("Docs/CREDITS.md")).unwrap();
        assert!(text.starts_with("# Credits"));
        assert_eq!(text.lines().filter(|l| l.starts_with("- ")).count(), 2);
        assert!(text.contains("Arm Chair 01 injected") && text.contains("Kirill Sannikov") && text.contains("CC0 1.0"));
        assert_eq!(today().len(), 10);
    }
}
