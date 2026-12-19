//! Automated pre-review gate run by `submit_for_review`: only assets that
//! pass their budget checks enter the human Tier-2 review queue.

use crate::Ctx;
use anyhow::{bail, Context, Result};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use studio_core::blueprint::AssetKind;

pub fn tier(s: Option<&str>) -> studio_mesh::audit::AssetTier {
    use studio_mesh::audit::AssetTier::*;
    match s.unwrap_or("prop").to_ascii_lowercase().as_str() {
        "character" => Character,
        "hero" => Hero,
        "environment" | "env" | "modular" => Environment,
        "animation" | "anim" => Animation,
        _ => Prop,
    }
}

pub fn budget(t: Option<&str>, overrides: Option<&Value>) -> Result<studio_mesh::audit::AuditBudget> {
    let t = tier(t);
    Ok(match overrides {
        Some(o) if o.is_object() => studio_mesh::audit::AuditBudget::from_tier_with_overrides(t, o)?,
        _ => studio_mesh::audit::AuditBudget::for_tier(t),
    })
}

fn is_model(p: &Path) -> bool {
    matches!(p.extension().and_then(|e| e.to_str()).map(|e| e.to_ascii_lowercase()).as_deref(), Some("glb" | "gltf" | "fbx"))
}

/// Style check for images directly, or for models via a rendered turntable frame.
pub fn style_check(path: &Path, style_dir: &Path, previews: &Path, threshold: f32) -> Result<Value> {
    let bible = studio_media::style::load_bible(style_dir)?;
    let image = if is_model(path) {
        std::fs::create_dir_all(previews)?;
        let scene = studio_mesh::scene::load_scene(path)?;
        let mut pv = studio_mesh::render::Previewer::new(true);
        let params = studio_mesh::render::RenderParams { show_grid: false, ..Default::default() };
        let img = pv.render(&scene, &params)?;
        let out = previews.join(format!("{}.style.png", path.file_stem().and_then(|s| s.to_str()).unwrap_or("model")));
        img.save(&out)?;
        out
    } else {
        path.to_path_buf()
    };
    Ok(serde_json::to_value(studio_media::style::check(&image, &bible, threshold)?)?)
}

fn is_texture(p: &Path) -> bool {
    matches!(
        p.extension().and_then(|e| e.to_str()).map(|e| e.to_ascii_lowercase()).as_deref(),
        Some("png" | "jpg" | "jpeg" | "tga" | "tif" | "tiff" | "psd" | "exr" | "hdr")
    )
}

/// Texture / HDRI sanity: real image header, size limits, power-of-two advice.
pub fn texture_check(p: &Path) -> Result<Value> {
    let ext = p.extension().and_then(|e| e.to_str()).unwrap_or("").to_ascii_lowercase();
    let bytes = std::fs::metadata(p)?.len();
    let mut problems = vec![];
    let mut warnings = vec![];
    let mut dims = None;
    match ext.as_str() {
        "hdr" | "exr" => {
            let mut head = [0u8; 16];
            use std::io::Read;
            let n = std::fs::File::open(p)?.read(&mut head)?;
            let ok = if ext == "hdr" { head[..n].starts_with(b"#?RADIANCE") || head[..n].starts_with(b"#?RGBE") } else { head[..n].starts_with(&[0x76, 0x2f, 0x31, 0x01]) };
            if !ok {
                problems.push(format!("not a valid .{ext} file"));
            }
            if bytes > 256 << 20 {
                problems.push("HDRI over 256 MB — use a 1k-4k version".into());
            }
        }
        "psd" | "tif" | "tiff" => warnings.push("layered/TIFF source: Unity imports it, but ship a PNG/TGA if you can".into()),
        _ => match image::image_dimensions(p) {
            Ok((w, h)) => {
                dims = Some((w, h));
                if w > 4096 || h > 4096 {
                    problems.push(format!("{w}×{h} exceeds 4096² — use a smaller resolution"));
                }
                if !w.is_power_of_two() || !h.is_power_of_two() {
                    warnings.push(format!("{w}×{h} is not power-of-two (compression/mipmaps are less efficient)"));
                }
            }
            Err(e) => problems.push(format!("unreadable image: {e}")),
        },
    }
    Ok(json!({ "pass": problems.is_empty(), "problems": problems, "warnings": warnings, "dimensions": dims, "bytes": bytes }))
}

/// LUFS targets per audio kind (±1 LU tolerance), true peak ≤ -1 dBTP.
pub(crate) fn audio_gate(stats: &studio_media::audio::AudioStats, kind: studio_media::audio::AudioKind) -> (bool, Vec<String>) {
    let target = kind.default_target_lufs() as f64;
    let mut problems = vec![];
    match stats.integrated_lufs {
        Some(l) if (l - target).abs() > 1.0 => problems.push(format!("integrated loudness {l:.1} LUFS, target {target} LUFS (run audio_batch_master)")),
        None => problems.push("silent file".into()),
        _ => {}
    }
    if let Some(tp) = stats.true_peak_dbtp {
        if tp > -0.9 {
            problems.push(format!("true peak {tp:.2} dBTP exceeds -1 dBTP"));
        }
    }
    if stats.leading_silence_s > 0.05 {
        problems.push(format!("{:.2}s leading silence", stats.leading_silence_s));
    }
    (problems.is_empty(), problems)
}

pub async fn submit(ctx: Arc<Ctx>, a: Value) -> Result<Value> {
    let idea = ctx.idea.clone().context("submit_for_review needs an idea context (STUDIO_IDEA_ID)")?;
    let path = a.get("path").and_then(Value::as_str).context("path is required")?;
    let (abs, rel) = ctx.write_path(path)?;
    if !abs.is_file() {
        bail!("`{rel}` does not exist");
    }
    let prefix = format!("_Staging/{idea}/");
    if !rel.starts_with(&prefix) {
        bail!("assets must be staged under `{prefix}<kind>/` before review (got `{rel}`)");
    }
    // Wiring tasks wait for blueprint asset ids, so every submission must name one.
    let workflow = ctx.db.idea(&idea)?;
    let blueprint = workflow.as_ref().and_then(|row| row.blueprint.as_ref());
    let manifest: Vec<(String, AssetKind)> = blueprint
        .map(|bp| bp.assets.iter().map(|a| (a.id.clone(), a.kind)).collect())
        .unwrap_or_default();
    let asset_id = a.get("assetId").and_then(Value::as_str).filter(|s| !s.is_empty()).map(str::to_owned);
    if !manifest.is_empty() {
        match &asset_id {
            Some(id) if manifest.iter().any(|(m, _)| m == id) => {}
            Some(id) => bail!("assetId `{id}` is not in the approved blueprint; valid ids: {}", manifest.iter().map(|(m, k)| format!("{m} ({k:?})")).collect::<Vec<_>>().join(", ")),
            None => bail!("assetId is required — use the blueprint manifest id this file fulfils: {}", manifest.iter().map(|(m, k)| format!("{m} ({k:?})")).collect::<Vec<_>>().join(", ")),
        }
    }
    let selection: Option<studio_core::tool_preview::SpriteSelection> = a.get("spritePreview")
        .cloned().map(serde_json::from_value).transpose()?;
    let receipt_kind = selection.as_ref().map(|selected| selected.receipt.kind());
    let recorded_asset_kind = receipt_kind.and_then(|kind| kind.submission_kind(ctx.role));
    let kind = match a.get("kind").and_then(Value::as_str) {
        Some(k) => serde_json::from_value::<AssetKind>(json!(k)).map_err(|_| anyhow::anyhow!("unknown kind `{k}`"))?,
        None => recorded_asset_kind.or_else(|| AssetKind::from_path(&rel)).context("cannot infer asset kind; pass `kind`")?,
    };
    let expected = format!("{prefix}{}/", kind.staging_dir());
    if !rel.starts_with(&expected) {
        bail!("{kind:?} assets belong under `{expected}`");
    }
    let animation_sheet = receipt_kind == Some(studio_core::tool_preview::Kind::AnimationSheet);
    let verify_selection = |selection: &studio_core::tool_preview::SpriteSelection| {
        selection.verify(&ctx.project, &ctx.worktree, &idea, ctx.role, &rel)
    };
    let recorded = if let Some(selection) = &selection {
        anyhow::ensure!(recorded_asset_kind == Some(kind), "The role and asset kind must match the recorded output");
        anyhow::ensure!(workflow.as_ref().is_some_and(|row| row.gate == studio_core::blueprint::GateState::Approved),
            "Approve the workflow before submitting a recorded sprite");
        anyhow::ensure!((!animation_sheet && manifest.is_empty()) || manifest.iter().any(|(id, assigned)| {
            Some(id) == asset_id.as_ref() && *assigned == kind
        }), "The blueprint assignment must match the recorded output kind");
        if let (Some(bp), Some(asset)) = (blueprint, asset_id.as_ref()) {
            let assigned = || bp.tasks.iter().filter(|task| task.produces_assets.contains(asset));
            anyhow::ensure!((!animation_sheet || assigned().next().is_some())
                && assigned().all(|task| task.role == ctx.role), "The output belongs to another producing role");
        }
        Some(verify_selection(selection)?)
    } else {
        None
    };
    let audited_sprite = recorded.as_ref().map(|asset| ctx.project.join(&asset.image.relative));
    let style_dir = ctx.worktree.join(".gamedev-agent/style-bible");
    let previews_root = ctx.previews_dir(&format!("review/{}", studio_core::db::slugify(&rel, 80)));
    let tier_s = a.get("tier").and_then(Value::as_str).map(str::to_owned);
    let recorded_kind = a
        .get("audioKind")
        .and_then(Value::as_str)
        .map(str::to_owned)
        .or_else(|| ctx.db.meta_get(&format!("master-kind:{rel}")).ok().flatten());
    let abs2 = abs.clone();
    let rel2 = rel.clone();
    let (mut report, pass, previews) = tokio::task::spawn_blocking(move || -> Result<(Value, bool, Vec<PathBuf>)> {
        std::fs::create_dir_all(&previews_root)?;
        let mut previews = vec![];
        let mut report = json!({ "kind": kind, "path": rel2 });
        let mut pass = true;
        match (kind, animation_sheet) {
            // textures / HDRIs staged with a model (CC0 PBR sets, skyboxes): file sanity, no mesh audit
            (AssetKind::Model, _) if is_texture(&abs2) => {
                let t = texture_check(&abs2)?;
                pass &= t["pass"] == json!(true);
                if matches!(abs2.extension().and_then(|e| e.to_str()).map(|e| e.to_ascii_lowercase()).as_deref(), Some("png" | "jpg" | "jpeg")) {
                    previews.push(abs2.clone());
                }
                report["texture"] = t;
            }
            (AssetKind::Sprite, _) | (AssetKind::Animation, true) => {
                let audited = audited_sprite.as_deref().unwrap_or(&abs2);
                let sp = studio_media::sprite::inspect(audited)?;
                report["sprite"] = serde_json::to_value(&sp)?;
                let errors = report["sprite"]["issues"].as_array().map(|v| v.iter().any(|i| i["severity"] == "error")).unwrap_or(false);
                pass &= !errors;
                if style_dir.is_dir() {
                    report["style"] = style_check(audited, &style_dir, &previews_root, 0.5)?;
                }
                previews.push(abs2.clone());
            }
            (AssetKind::Model, _) | (AssetKind::Animation, false) => {
                studio_core::review::resources::submission_siblings(&abs2)?;
                let t = if kind == AssetKind::Animation { Some("animation".to_owned()) } else { tier_s };
                let audit = studio_mesh::audit::audit(&abs2, &budget(t.as_deref(), None)?)?;
                pass &= audit.pass;
                report["audit"] = serde_json::to_value(&audit)?;
                if kind == AssetKind::Animation {
                    let cs = studio_mesh::contact_sheet::render_contact_sheets(&abs2, &previews_root, &Default::default())?;
                    previews.extend(cs.sheets.iter().map(|s| s.png_path.clone()));
                    report["contactSheets"] = serde_json::to_value(&cs)?;
                } else {
                    let scene = studio_mesh::scene::load_scene(&abs2)?;
                    let mut pv = studio_mesh::render::Previewer::new(true);
                    for (i, yaw) in [30.0f32, 120.0, 210.0, 300.0].iter().enumerate() {
                        let img = pv.render(&scene, &studio_mesh::render::RenderParams { yaw_deg: *yaw, ..Default::default() })?;
                        let p = previews_root.join(format!("turntable_{i}.png"));
                        img.save(&p)?;
                        previews.push(p);
                    }
                    if style_dir.is_dir() {
                        let st = style_check(&abs2, &style_dir, &previews_root, 0.5)?;
                        report["style"] = st; // advisory: style never blocks, the human decides
                    }
                }
            }
            (AssetKind::Ui, _) => {
                if abs2.extension().and_then(|e| e.to_str()) == Some("uxml") {
                    let opts = studio_media::uxml::MatrixOptions { out_dir: Some(previews_root.clone()), ..Default::default() };
                    let m = studio_media::uxml::render_matrix(&abs2, &opts)?;
                    pass &= m.pass;
                    previews.extend(m.per_resolution.iter().filter_map(|r| r.png_path.clone()));
                    report["uiMatrix"] = serde_json::to_value(&m)?;
                    let loc = studio_media::localization::extract(abs2.parent().unwrap(), std::slice::from_ref(&abs2))?;
                    report["hardcodedStrings"] = json!(loc.entries.len());
                } else {
                    report["note"] = json!("stylesheet: reviewed together with its .uxml");
                }
            }
            (AssetKind::Vfx, _) => {
                // Effekseer effect (+ textures). The reviewable evidence is the review filmstrip the
                // effekseer-vfx / vfx-review skills render next to it.
                let size = std::fs::metadata(&abs2)?.len();
                let ext = abs2.extension().and_then(|e| e.to_str()).map(|e| e.to_ascii_lowercase()).unwrap_or_default();
                let mut issues = vec![];
                if size == 0 {
                    issues.push("empty file".to_string());
                }
                if size > 64 << 20 {
                    issues.push(format!("{} MB is larger than the 64 MB VFX budget", size >> 20));
                }
                if matches!(ext.as_str(), "png" | "tga") {
                    let sp = studio_media::sprite::inspect(&abs2)?;
                    if sp.issues.iter().any(|i| i.severity == "error") {
                        issues.push("texture has errors (see sprite report)".into());
                    }
                    report["sprite"] = serde_json::to_value(&sp)?;
                    previews.push(abs2.clone());
                } else if let Some(dir) = abs2.parent() {
                    let stem = abs2.file_stem().and_then(|s| s.to_str()).unwrap_or_default().to_ascii_lowercase();
                    let mut strips: Vec<PathBuf> = std::fs::read_dir(dir)
                        .into_iter()
                        .flatten()
                        .flatten()
                        .map(|e| e.path())
                        .filter(|p| p.extension().and_then(|e| e.to_str()).is_some_and(|e| e.eq_ignore_ascii_case("png")))
                        .filter(|p| p.file_name().and_then(|n| n.to_str()).is_some_and(|n| n.to_ascii_lowercase().contains(&stem) || n.to_ascii_lowercase().contains("strip")))
                        .collect();
                    strips.sort();
                    if strips.is_empty() {
                        issues.push("no review filmstrip (<name>*strip*.png) next to the effect — run the vfx-review loop first".into());
                    }
                    previews.extend(strips.into_iter().take(4));
                }
                pass &= issues.is_empty();
                report["vfx"] = json!({ "bytes": size, "issues": issues });
            }
            (AssetKind::Audio, _) => {
                let stats = studio_media::audio::analyze(&abs2)?;
                // gate against the kind the file was mastered as (recorded by audio_batch_master)
                let k = recorded_kind
                    .as_deref()
                    .and_then(studio_media::audio::AudioKind::parse)
                    .unwrap_or(if rel2.contains("/music/") || rel2.contains("/ambience/") || stats.duration_s > 10.0 {
                        studio_media::audio::AudioKind::Music
                    } else {
                        studio_media::audio::AudioKind::Sfx
                    });
                let (ok, problems) = audio_gate(&stats, k);
                pass &= ok;
                report["audio"] = serde_json::to_value(&stats)?;
                report["audioProblems"] = json!(problems);
                if let Ok(w) = studio_media::audio::waveform(&abs2, 600) {
                    report["waveformBuckets"] = json!(w.len());
                }
            }
        }
        Ok((report, pass, previews))
    })
    .await??;

    if !pass {
        return Ok(json!({
            "queued": false,
            "reason": "automated gate failed — fix the issues below and resubmit",
            "report": report,
        }));
    }
    let sha = if let Some(selection) = selection {
        let candidate = verify_selection(&selection)?;
        report["recordedSprite"] = json!(selection);
        if let Some(atlas) = candidate.atlas {
            report["recordedSpriteAtlas"] = json!(atlas);
        }
        candidate.image.sha256
    } else {
        studio_core::review::sha256_file(&abs)?
    };
    let notes = a.get("notes").and_then(Value::as_str).unwrap_or_default();
    let id = ctx.db.insert_review_item(&idea, asset_id.as_deref(), kind, ctx.role, &ctx.worktree, &rel, &report, true, notes, &previews, &sha)?;
    let mut result = json!({ "queued": true, "reviewItemId": id, "path": rel, "previews": previews, "report": report });
    // A readback failure must not make an already committed queue write look retryable.
    if let Ok(Some(item)) = ctx.db.review_item(id) {
        result["submissionReceipt"] = json!(studio_core::review::submission::SubmissionLink::from_item(&item));
    }
    Ok(result)
}
