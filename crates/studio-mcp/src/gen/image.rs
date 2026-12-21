//! `image_generate` (OpenAI Images API) and `texture_tileable`.

use super::{blocking, clean_stem, next_free, s, stem_from, utc_now, write_provenance};
use crate::Ctx;
use anyhow::{bail, Context, Result};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use studio_core::Role;
use studio_media::imagegen::{self, ImageRequest, Purpose};
use studio_media::tile::{self, TileMethod};

/// Worktree-relative folder for a purpose, per role.
pub fn dest_rel(role: Role, idea: Option<&str>, purpose: Purpose) -> Result<String> {
    if role == Role::IdeationGeneralist {
        if purpose != Purpose::Concept {
            bail!("the ideation role generates concept art only (purpose=concept)");
        }
        return Ok(format!("Docs/Pitches/Concepts/{}", idea.unwrap_or("adhoc")));
    }
    let idea = idea.context("image_generate needs an idea context (STUDIO_IDEA_ID)")?;
    let tail = match (role, purpose) {
        (Role::Modeling3d, Purpose::Concept) => "models/concept",
        (Role::Modeling3d, Purpose::Texture) => "models/textures",
        (Role::Modeling3d, _) => bail!("3d-modeling generates concept art and textures; sprites, icons and UI belong to 2d-ui-design"),
        (Role::UiDesign2d, Purpose::Concept) => "sprites/concept",
        (Role::UiDesign2d, Purpose::Texture) => "sprites/textures",
        (Role::UiDesign2d, Purpose::Sprite) => "sprites",
        (Role::UiDesign2d, Purpose::Icon) => "ui/icons",
        (Role::UiDesign2d, Purpose::Ui) => "ui",
        (r, _) => bail!("the {r} role has no image staging folder"),
    };
    Ok(format!("_Staging/{idea}/{tail}"))
}

fn checks(ctx: &Ctx, abs: &Path, rel: &str, tileable: bool) -> Value {
    let mut out = json!({});
    let style_dir = ctx.worktree.join(".gamedev-agent/style-bible");
    if style_dir.is_dir() {
        let previews = ctx.previews_dir("style");
        out["style"] = match crate::gate::style_check(abs, &style_dir, &previews, 0.55) {
            Ok(v) => v,
            Err(e) => json!({"error": format!("{e:#}")}),
        };
    }
    out["sprite"] = match studio_media::sprite::inspect(abs) {
        Ok(r) => {
            let mut v = serde_json::to_value(r).unwrap_or_default();
            v["path"] = json!(rel);
            v
        }
        Err(e) => json!({"error": format!("{e:#}")}),
    };
    if tileable {
        out["seam"] = match tile::check(abs) {
            Ok(r) => serde_json::to_value(r).unwrap_or_default(),
            Err(e) => json!({"error": format!("{e:#}")}),
        };
    }
    out
}

pub async fn image_generate(ctx: Arc<Ctx>, a: Value) -> Result<Value> {
    let user_prompt = s(&a, "prompt").context("prompt is required")?.to_owned();
    let purpose = Purpose::parse(s(&a, "purpose").unwrap_or("concept")).context("purpose must be concept|texture|sprite|icon|ui")?;
    let rel_dir = dest_rel(ctx.role, ctx.idea.as_deref(), purpose)?;
    let (probe, _) = ctx.write_path(&format!("{rel_dir}/.probe"))?;
    let dir = probe.parent().context("bad destination")?.to_path_buf();
    let tileable = a.get("tileable").and_then(Value::as_bool).unwrap_or(purpose == Purpose::Texture);
    let transparent = a.get("transparentBackground").and_then(Value::as_bool).unwrap_or(matches!(purpose, Purpose::Sprite | Purpose::Icon));
    if transparent && tileable {
        bail!("a tileable texture cannot have a transparent background");
    }
    let fix = match s(&a, "fixSeams").unwrap_or("none") {
        "none" => None,
        m => Some(TileMethod::parse(m).context("fixSeams must be none|blend|mirror")?),
    };
    let count = a.get("count").and_then(Value::as_u64).unwrap_or(1).clamp(1, imagegen::MAX_COUNT as u64) as u32;
    let size = s(&a, "size").unwrap_or(purpose.default_size()).to_owned();
    imagegen::validate_size(&size)?;
    let use_bible = a.get("styleBible").and_then(Value::as_bool).unwrap_or(true);
    let stem = match s(&a, "name") {
        Some(n) => clean_stem(n)?,
        None => format!("{}_{}", purpose.name(), stem_from(&user_prompt, 4)),
    };
    let hints = if use_bible { imagegen::load_hints(&ctx.worktree.join(".gamedev-agent/style-bible"))? } else { None };
    let prompt = imagegen::build_prompt(purpose, &user_prompt, hints.as_ref(), transparent, tileable);
    let req = ImageRequest {
        model: s(&a, "model").unwrap_or(imagegen::DEFAULT_MODEL).to_owned(),
        prompt: prompt.clone(),
        size: size.clone(),
        count,
        quality: s(&a, "quality").unwrap_or("medium").to_owned(),
        transparent,
    };
    let body=imagegen::request_body(&req)?; // validate before spending a request
    let key = studio_media::genapi::api_key(imagegen::KEY_ENV)?;
    let req2 = req.clone();
    let intent=ctx.db.reserve_effect(ctx.idea.as_deref(),ctx.role.dir(),&ctx.worktree,"openai-images",&body,count as usize)?;
    let mut raw_outputs=vec![];
    let images = blocking(move || imagegen::generate(&req2, &key)).await?;
    std::fs::create_dir_all(&dir)?;
    let date = utc_now();
    let mut files = vec![];
    let mut first: Option<PathBuf> = None;
    for (i, png) in images.png.iter().enumerate() {
        let (name, _) = next_free(&dir, &stem, "png");
        let file_rel = format!("{rel_dir}/{name}.png");
        let (abs, rel) = ctx.write_path(&file_rel)?;
        std::fs::write(&abs, png)?;
        raw_outputs.push(abs.clone());
        let prov = json!({
            "generator": "openai-images",
            "endpoint": imagegen::ENDPOINT,
            "model": images.model.clone().unwrap_or_else(|| req.model.clone()),
            "requestedModel": req.model,
            "prompt": prompt,
            "userPrompt": user_prompt,
            "purpose": purpose,
            "size": images.size.clone().unwrap_or_else(|| size.clone()),
            "quality": images.quality.clone().unwrap_or_else(|| req.quality.clone()),
            "background": if transparent { "transparent" } else { "opaque" },
            "styleBible": hints.is_some(),
            "tileable": tileable,
            "date": date,
            "created": images.created,
            "index": i,
            "role": ctx.role.dir(),
            "idea": ctx.idea,
            "license": "AI-generated with the OpenAI Images API under the account holder's OpenAI terms; no third-party asset license",
        });
        let prov_path = write_provenance(&abs, &prov)?;
        let (c2, abs2, rel2) = (ctx.clone(), abs.clone(), rel.clone());
        let mut entry = blocking(move || Ok(checks(&c2, &abs2, &rel2, tileable))).await?;
        entry["path"] = json!(rel);
        entry["provenance"] = json!(ctx.rel(&prov_path));
        let seamless = entry["seam"]["tileable"].as_bool().unwrap_or(true);
        if let (Some(m), false) = (fix, seamless) {
            let (fixed_name, _) = next_free(&dir, &format!("{stem}_tileable"), "png");
            let (fabs, frel) = ctx.write_path(&format!("{rel_dir}/{fixed_name}.png"))?;
            let (src, dst) = (abs.clone(), fabs.clone());
            let r = blocking(move || tile::fix_file(&src, &dst, m, 0.125)).await?;
            let mut fp = prov.clone();
            fp["derivedFrom"] = json!(rel);
            fp["postProcess"] = json!(format!("studio tile fix: {m:?}").to_lowercase());
            write_provenance(&fabs, &fp)?;
            entry["tileableFix"] = json!({"path": frel, "method": m, "after": r.after});
        }
        if first.is_none() {
            first = Some(abs.clone());
        }
        files.push(entry);
    }
    ctx.db.confirm_effect(intent,&ctx.worktree,&raw_outputs,None)?;
    let mut next = vec!["Look at the image(s); regenerate with a sharper prompt rather than accepting off-style art.".to_string()];
    match purpose {
        Purpose::Concept => next.push("Concept art is reference, not a game asset: link it from the pitch/blueprint or use it to brief modeling/sprites.".into()),
        Purpose::Texture => next.push("Name maps T_<Asset>_BaseColor; if a seam check fails, texture_tileable {method:\"blend\"} or regenerate. Submit with submit_for_review + assetId.".into()),
        _ => next.push("Trim/pad/quantize with sprite_tool if needed (sprite inspect issues above), then submit_for_review with the blueprint assetId.".into()),
    }
    let mut out = json!({
        "model": images.model.unwrap_or(req.model),
        "purpose": purpose,
        "size": size,
        "count": files.len(),
        "styleBible": hints.is_some(),
        "prompt": prompt,
        "usage": images.usage,
        "files": files,
        "next": next,
    });
    if let Some(p) = first {
        out["__image"] = json!(p);
    }
    if let Some(idea) = ctx.idea.clone() {
        let ctx = ctx.clone();
        let preview = blocking(move || {
            studio_core::tool_preview::write_generated_images(
                &ctx.project, &ctx.worktree, &idea, ctx.role, &images.png,
            )
        }).await;
        match preview {
            Ok(receipt) => out["previewReceipt"] = json!(receipt),
            Err(_) => out["previewNote"] = json!("The generated files are saved. A recorded variant preview is unavailable."),
        }
    }
    Ok(out)
}

pub async fn texture_tileable(ctx: Arc<Ctx>, a: Value) -> Result<Value> {
    let (abs, rel) = ctx.read_path(s(&a, "path").context("path is required")?)?;
    if !abs.is_file() {
        bail!("`{rel}` does not exist");
    }
    let method = s(&a, "method").unwrap_or("check");
    if method == "check" {
        let r = blocking(move || tile::check(&abs)).await?;
        return Ok(json!({"path": rel, "seam": r}));
    }
    let m = TileMethod::parse(method).context("method must be check|blend|mirror")?;
    let out_rel = match s(&a, "output") {
        Some(o) => o.to_owned(),
        None => {
            let (dir, file) = rel.rsplit_once('/').unwrap_or(("", rel.as_str()));
            let stem = file.rsplit_once('.').map(|(s, _)| s).unwrap_or(file);
            if dir.is_empty() { format!("{stem}_tileable.png") } else { format!("{dir}/{stem}_tileable.png") }
        }
    };
    if !out_rel.to_ascii_lowercase().ends_with(".png") {
        bail!("output must be a .png");
    }
    let (out_abs, out_rel) = ctx.write_path(&out_rel)?;
    let band = a.get("bandPct").and_then(Value::as_f64).unwrap_or(0.125) as f32;
    let (r, preview) = blocking(move || {
        let mut preview = None;
        let report = tile::fix_file_with_preview(&abs, &out_abs, m, band, |source, repaired| {
            if let Some(idea) = ctx.idea.as_deref() {
                preview = Some(tile::repeat_comparison(source, repaired).and_then(|png| {
                    studio_core::tool_preview::write_texture_seam_preview(
                        &ctx.project, &ctx.worktree, idea, ctx.role, &png,
                    )
                }));
            }
        })?;
        Ok((report, preview))
    }).await?;
    let mut result = json!({"path": rel, "output": out_rel, "method": r.method, "before": r.before, "after": r.after});
    match preview {
        Some(Ok(receipt)) => result["previewReceipt"] = json!(receipt),
        Some(Err(_)) => result["previewNote"] = json!("The texture repair is saved. Its recorded comparison is unavailable."),
        None => {}
    }
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn destinations_follow_role_allowlists() {
        assert_eq!(dest_rel(Role::Modeling3d, Some("i"), Purpose::Texture).unwrap(), "_Staging/i/models/textures");
        assert_eq!(dest_rel(Role::UiDesign2d, Some("i"), Purpose::Icon).unwrap(), "_Staging/i/ui/icons");
        assert_eq!(dest_rel(Role::UiDesign2d, Some("i"), Purpose::Sprite).unwrap(), "_Staging/i/sprites");
        assert_eq!(dest_rel(Role::IdeationGeneralist, None, Purpose::Concept).unwrap(), "Docs/Pitches/Concepts/adhoc");
        assert!(dest_rel(Role::IdeationGeneralist, Some("i"), Purpose::Texture).is_err());
        assert!(dest_rel(Role::Modeling3d, Some("i"), Purpose::Sprite).is_err());
        assert!(dest_rel(Role::UiDesign2d, None, Purpose::Ui).is_err());
        // every destination is writable for that role under the studio's write guard
        for (role, purposes) in [
            (Role::Modeling3d, &[Purpose::Concept, Purpose::Texture][..]),
            (Role::UiDesign2d, &[Purpose::Concept, Purpose::Texture, Purpose::Sprite, Purpose::Icon, Purpose::Ui][..]),
            (Role::IdeationGeneralist, &[Purpose::Concept][..]),
        ] {
            for p in purposes {
                let rel = dest_rel(role, Some("idea-1"), *p).unwrap();
                let g = studio_core::guard::WriteGuard::new(role, Some("idea-1"));
                assert!(matches!(g.check_rel(&format!("{rel}/x_01.png")), studio_core::guard::Verdict::Allowed), "{role} {rel}");
            }
        }
    }
}
