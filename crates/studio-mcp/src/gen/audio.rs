//! `audio_generate` / `voice_list` (ElevenLabs) → mastering → loop-seam check.

use super::{blocking, clean_stem, next_free, s, stem_from, utc_now, write_provenance};
use crate::Ctx;
use anyhow::{Context, Result};
use serde_json::{json, Value};
use std::sync::Arc;
use studio_media::audio::{AudioKind, MasterOptions, OutputFormat};
use studio_media::audiogen::{self, AudioRequest, GenKind};

/// Mastering kind for a generation (`masterKind` overrides).
pub fn master_kind(kind: GenKind, explicit: Option<&str>) -> Result<AudioKind> {
    if let Some(k) = explicit {
        return AudioKind::parse(k).context("masterKind must be sfx|ui|music|ambience");
    }
    Ok(match kind {
        GenKind::Music => AudioKind::Music,
        // dialogue sits with SFX at -18 LUFS integrated
        GenKind::Sfx | GenKind::Voice => AudioKind::Sfx,
    })
}

/// Loop handling: explicit `loop`, else ambience loops by default.
pub fn wants_loop(explicit: Option<bool>, mk: AudioKind) -> bool {
    explicit.unwrap_or(mk == AudioKind::Ambience)
}

pub fn crossfade_ms(mk: AudioKind) -> u32 {
    match mk {
        AudioKind::Music | AudioKind::Ambience => 1000,
        _ => 120,
    }
}

pub async fn audio_generate(ctx: Arc<Ctx>, a: Value) -> Result<Value> {
    let kind = GenKind::parse(s(&a, "kind").context("kind is required (sfx|music|voice)")?).context("kind must be sfx|music|voice")?;
    let text = match kind {
        GenKind::Voice => s(&a, "text").or_else(|| s(&a, "prompt")),
        _ => s(&a, "prompt").or_else(|| s(&a, "text")),
    }
    .context(if kind == GenKind::Voice { "text is required for kind=voice" } else { "prompt is required" })?
    .to_owned();
    let mk = master_kind(kind, s(&a, "masterKind"))?;
    let looped = wants_loop(a.get("loop").and_then(Value::as_bool), mk);
    let req = AudioRequest {
        text: text.clone(),
        duration_s: a.get("durationSec").and_then(Value::as_f64),
        voice_id: s(&a, "voiceId").map(str::to_owned),
        looped,
        seed: a.get("seed").and_then(Value::as_u64),
        model_id: s(&a, "modelId").map(str::to_owned),
        prompt_influence: a.get("promptInfluence").and_then(Value::as_f64),
        instrumental: a.get("instrumental").and_then(Value::as_bool).unwrap_or(false),
    };
    let (url, body) = audiogen::build(kind, &req)?; // validate before spending credits
    let stem = match s(&a, "name") {
        Some(n) => clean_stem(n)?,
        None => format!("{}_{}", match kind { GenKind::Sfx => "sfx", GenKind::Music => "mus", GenKind::Voice => "vo" }, stem_from(&text, 4)),
    };
    let (raw_dir, raw_rel_dir) = ctx.staging_dir("raw")?;
    let (out_dir, _) = ctx.staging_dir("")?;
    std::fs::create_dir_all(&raw_dir)?;
    // one name for raw + master so the provenance and the review sidecars line up
    let (name, _) = {
        let (n1, i1) = next_free(&raw_dir, &stem, "mp3");
        let (n2, i2) = next_free(&out_dir, &stem, "wav");
        let (n3, i3) = next_free(&out_dir, &stem, "ogg");
        [(n1, i1), (n2, i2), (n3, i3)].into_iter().max_by_key(|x| x.1).unwrap()
    };
    let (raw_abs, raw_rel) = ctx.write_path(&format!("{raw_rel_dir}/{name}.mp3"))?;
    let key = studio_media::genapi::api_key(audiogen::KEY_ENV)?;
    let req2 = req.clone();
    let intent=ctx.db.reserve_effect(ctx.idea.as_deref(),ctx.role.dir(),&ctx.worktree,"elevenlabs",&json!([url,body]),1)?;
    let generated = blocking(move || audiogen::generate(kind, &req2, &key)).await?;
    std::fs::write(&raw_abs, &generated.bytes)?;
    ctx.db.confirm_effect(intent,&ctx.worktree,std::slice::from_ref(&raw_abs),generated.request_id.as_deref())?;
    let prov = json!({
        "generator": "elevenlabs",
        "endpoint": url.split('?').next().unwrap_or(&url),
        "kind": kind,
        "model": body["model_id"],
        "prompt": body.get("prompt").or_else(|| body.get("text")),
        "voiceId": req.voice_id,
        "durationSec": req.duration_s,
        "loop": looped,
        "seed": body.get("seed"),
        "outputFormat": audiogen::OUTPUT_FORMAT,
        "date": utc_now(),
        "requestId": generated.request_id,
        "role": ctx.role.dir(),
        "idea": ctx.idea,
        "license": "AI-generated with the ElevenLabs API under the account holder's ElevenLabs plan terms (commercial use depends on the plan)",
    });
    write_provenance(&raw_abs, &prov)?;
    let raw2 = raw_abs.clone();
    let out2 = out_dir.clone();
    let check_loop = looped || matches!(mk, AudioKind::Music | AudioKind::Ambience);
    let (seam_raw, report, seam_after) = blocking(move || {
        let seam_raw = if check_loop { studio_media::loop_seam::check(&raw2).ok() } else { None };
        let mut mo = MasterOptions::new(mk, &out2);
        mo.output = if matches!(mk, AudioKind::Music | AudioKind::Ambience) { OutputFormat::Auto } else { OutputFormat::Wav };
        mo.trim_silence = !looped;
        mo.pad_ms = 5;
        mo.make_loop = looped && seam_raw.as_ref().map(|s| !s.seamless).unwrap_or(false);
        mo.crossfade_ms = crossfade_ms(mk);
        let rep = studio_media::audio::master(&raw2, &mo)?;
        let after = if check_loop { studio_media::loop_seam::check(&rep.output).ok() } else { None };
        Ok((seam_raw, rep, after))
    })
    .await?;
    let master_rel = ctx.rel(&report.output);
    let _ = ctx.db.meta_set(&format!("master-kind:{master_rel}"), &format!("{mk:?}").to_ascii_lowercase());
    let mut mprov = prov.clone();
    mprov["derivedFrom"] = json!(raw_rel);
    mprov["mastered"] = json!({"kind": mk, "targetLufs": report.target_lufs, "loopCrossfade": report.loop_applied});
    let master_prov = write_provenance(&report.output, &mprov)?;
    let (pass, problems) = crate::gate::audio_gate(&report.after, mk);
    let mut next = vec![];
    if !pass {
        next.push("The gate would reject this take — read gateProblems; regenerate or re-master with audio_batch_master.".to_string());
    }
    if let Some(sa) = &seam_after {
        if !sa.seamless {
            next.push("The loop point is still audible: regenerate with loop=true / a steadier prompt, or re-master with a longer crossfade.".into());
        }
    }
    next.push("Submit the mastered file with submit_for_review + the blueprint assetId (the master kind is recorded for the gate).".into());
    Ok(json!({
        "kind": kind,
        "raw": raw_rel,
        "mastered": master_rel,
        "provenance": ctx.rel(&master_prov),
        "masterKind": mk,
        "durationS": report.after.duration_s,
        "lufs": report.after.integrated_lufs,
        "truePeakDbtp": report.after.true_peak_dbtp,
        "encoder": report.encoder,
        "loopCrossfadeApplied": report.loop_applied,
        "loopSeamRaw": seam_raw,
        "loopSeam": seam_after,
        "gateWillPass": pass,
        "gateProblems": problems,
        "warnings": report.warnings,
        "next": next,
    }))
}

pub async fn voice_list(_ctx: Arc<Ctx>, a: Value) -> Result<Value> {
    let search = s(&a, "search").map(str::to_owned);
    let token = s(&a, "pageToken").map(str::to_owned);
    let size = a.get("pageSize").and_then(Value::as_u64).unwrap_or(30).clamp(1, 100) as u32;
    let key = studio_media::genapi::api_key(audiogen::KEY_ENV)?;
    let page = blocking(move || audiogen::list_voices(search.as_deref(), size, token.as_deref(), &key)).await?;
    Ok(json!({
        "voices": page.voices,
        "hasMore": page.has_more,
        "nextPageToken": page.next_page_token,
        "note": "Pass voiceId to audio_generate {kind:\"voice\"}. Keep one voice per character and note it in your MEMORY.md.",
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn kinds_and_loops() {
        assert_eq!(master_kind(GenKind::Music, None).unwrap(), AudioKind::Music);
        assert_eq!(master_kind(GenKind::Voice, None).unwrap(), AudioKind::Sfx);
        assert_eq!(master_kind(GenKind::Sfx, Some("ambience")).unwrap(), AudioKind::Ambience);
        assert!(master_kind(GenKind::Sfx, Some("loud")).is_err());
        assert!(wants_loop(None, AudioKind::Ambience) && !wants_loop(None, AudioKind::Music) && wants_loop(Some(true), AudioKind::Sfx));
        assert_eq!(crossfade_ms(AudioKind::Music), 1000);
    }
}
