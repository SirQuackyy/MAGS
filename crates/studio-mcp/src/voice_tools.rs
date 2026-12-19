//! Lip-sync & localized voice tools: `lipsync_generate`, `lipsync_map`, `lipsync_bake`
//! (viseme tracks, character blendshape mappings, AnimationClip bakes — studio-core
//! `lipsync`, studio-media `lipsync`) and `voice_dub` / `voice_dub_status` (ElevenLabs
//! dubbing or translated TTS per locale — studio-core `dubbing`, studio-media `dubbing`).
//!
//! Wiring (tools.rs): `list(role)` appends [`list`]; `dispatch` routes names for which
//! [`handles`] is true. Role allowlists live in `studio-core/src/roles.rs`.
//! Paid calls (ElevenLabs) always have a dry-run / plan form and per-call caps.

use crate::Ctx;
use anyhow::{bail, Context, Result};
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Duration;
use studio_core::dubbing::{self, DubFilter, DubMethod, DubOutcome};
use studio_core::lipsync::{self, VisemeMapping};
use studio_core::{l10n, narrative, Role};

pub struct VoiceTool {
    pub name: &'static str,
    pub description: &'static str,
    pub schema: fn() -> Value,
}

fn obj(props: Value, required: &[&str]) -> Value {
    json!({"type": "object", "properties": props, "required": required, "additionalProperties": false})
}

pub const TOOLS: &[VoiceTool] = &[
    VoiceTool {
        name: "lipsync_generate",
        description: "Build viseme tracks (<lineId>.visemes.json next to each voice clip: rest/AA/E/I/O/U/MBP/FV/L/WQ keys) for voice lines that have no track yet or whose clip changed — source lines (Assets/_Project/Audio/Voice/…) and localized dubs (Voice/<locale>/…). alignment=\"audio\" (default, free) estimates mouth shapes from the audio; alignment=\"forced\" (audio-sound only, needs ELEVENLABS_API_KEY, billed per second of audio) aligns the line's text with ElevenLabs forced alignment for exact timing. Dubs made with voice_dub method=tts already have exact tracks. dryRun=true lists what would be built.",
        schema: || obj(json!({
            "lineIds": {"type":"array","items":{"type":"string"}},
            "locales": {"type":"array","items":{"type":"string"},"description":"\"source\" for the original lines, or locale codes (fr, pt-BR); default all"},
            "alignment": {"type":"string","enum":["audio","forced"]},
            "force": {"type":"boolean","description":"rebuild tracks that are up to date"},
            "dryRun": {"type":"boolean"},
            "limit": {"type":"integer","minimum":1,"maximum":200}
        }), &[]),
    },
    VoiceTool {
        name: "lipsync_map",
        description: "Character viseme → blendshape mappings (Design/lipsync/<character>.json). action=list: characters and whether they are mapped; get: one mapping; detect: read the face's blendshapes (target = scene hierarchy path or prefab/model asset via the Unity bridge, or pass blendShapes names) and build a mapping for the naming scheme (Oculus/Meta viseme_*, ARKit 52, VRM/VRoid A I U E O, custom) plus blink shapes — save=true writes it; set: write a mapping you edited.",
        schema: || obj(json!({
            "action": {"type":"string","enum":["list","get","detect","set"]},
            "character": {"type":"string"},
            "target": {"type":"string","description":"detect: scene object path or Assets/… prefab / model"},
            "blendShapes": {"type":"array","items":{"type":"string"},"description":"detect: names instead of a Unity lookup"},
            "renderer": {"type":"string","description":"detect: renderer path (relative to target) when there are several faces"},
            "mapping": {"type":"object","description":"set: {character, scheme, renderer?, map:{viseme:[{shape, weight}]}, blink:[…]}"},
            "save": {"type":"boolean"}
        }), &["action"]),
    },
    VoiceTool {
        name: "lipsync_bake",
        description: "Bake viseme tracks to AnimationClips with blendShape curves (for Timeline cutscenes) through the Unity bridge, using the character's mapping. Clips go to Assets/_Project/Animations/LipSync/<lineId>[_<locale>].anim; existing clips are updated in place. rendererPath is the path from the animated root (the character's Animator) to the face SkinnedMeshRenderer.",
        schema: || obj(json!({
            "lineIds": {"type":"array","items":{"type":"string"}},
            "locale": {"type":"string","description":"\"\" / \"source\" for the original lines (default), or a dub locale"},
            "character": {"type":"string"},
            "rendererPath": {"type":"string"},
            "fps": {"type":"integer","minimum":10,"maximum":120}
        }), &["lineIds", "character"]),
    },
    VoiceTool {
        name: "voice_dub",
        description: "Localized voice lines per target locale ([dubbing] / [localization] in project.toml). method=tts: the line's translation from the Dialogue string table spoken in the character's ElevenLabs voice (billed per character, exact lip-sync timings); method=dub: ElevenLabs Dubbing of the source clip (keeps the performance, billed per minute of source audio). Clips are mastered to the source line's loudness, length-checked against the source (flagged when > max_growth_pct longer) and get provenance + viseme sidecars in _Staging/<idea>/audio/voice/<locale>/. action=plan|estimate first and report the cost; run spends credits within maxChars / maxMinutes. Submit each clip with submit_for_review.",
        schema: || obj(json!({
            "action": {"type":"string","enum":["plan","estimate","run"]},
            "method": {"type":"string","enum":["tts","dub"]},
            "locales": {"type":"array","items":{"type":"string"}},
            "lineIds": {"type":"array","items":{"type":"string"}},
            "speakers": {"type":"array","items":{"type":"string"}},
            "limit": {"type":"integer","minimum":1,"maximum":100,"description":"clips this call (default 25)"},
            "maxChars": {"type":"integer","minimum":1,"description":"run refuses above this many TTS characters (default 20000)"},
            "maxMinutes": {"type":"number","minimum":0.1,"description":"run refuses above this many minutes of source audio for dubbing (default 15)"}
        }), &["action"]),
    },
    VoiceTool {
        name: "voice_dub_status",
        description: "Read-only dubbing status: every voiced line × target locale with a status (missing, needs translation, no source clip, needs review, ready, too long, stale, failed), counts per status, the studio's pending review queue and the dubbing settings.",
        schema: || obj(json!({
            "locales": {"type":"array","items":{"type":"string"}},
            "lineIds": {"type":"array","items":{"type":"string"}},
            "status": {"type":"string","description":"only rows with a cell in this status (e.g. tooLong, stale, missing)"},
            "limit": {"type":"integer","minimum":1,"maximum":1000,"description":"rows returned (default 100)"}
        }), &[]),
    },
];

/// Intended roles (must match `Role::tools()` in studio-core; checked in tests).
#[cfg_attr(not(test), allow(dead_code))]
pub const ROLE_TOOLS: &[(Role, &[&str])] = &[
    (Role::AudioSound, &["lipsync_generate", "lipsync_map", "lipsync_bake", "voice_dub", "voice_dub_status"]),
    (Role::AnimationRigging, &["lipsync_generate", "lipsync_map", "lipsync_bake"]),
    (Role::QaTelemetry, &["voice_dub_status"]),
    (Role::Orchestrator, &["voice_dub_status"]),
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
        "lipsync_generate" => lipsync_generate(ctx, a).await,
        "lipsync_map" => lipsync_map(ctx, a).await,
        "lipsync_bake" => lipsync_bake(ctx, a).await,
        "voice_dub" => voice_dub(ctx, a).await,
        "voice_dub_status" => voice_dub_status(ctx, a).await,
        other => bail!("unknown voice tool `{other}`"),
    }
}

async fn blocking<T: Send + 'static>(f: impl FnOnce() -> Result<T> + Send + 'static) -> Result<T> {
    tokio::task::spawn_blocking(f).await?
}

fn s<'a>(a: &'a Value, k: &str) -> Option<&'a str> {
    a.get(k).and_then(Value::as_str).filter(|s| !s.trim().is_empty())
}

fn strings(a: &Value, k: &str) -> Vec<String> {
    a.get(k).and_then(Value::as_array).map(|v| v.iter().filter_map(Value::as_str).map(str::to_owned).collect()).unwrap_or_default()
}

/// `"source"` / `""` → `""`; locale codes are validated.
fn locale_arg(l: &str) -> Result<String> {
    let l = l.trim();
    if l.is_empty() || l.eq_ignore_ascii_case("source") {
        return Ok(String::new());
    }
    if !l10n::valid_locale(l) {
        bail!("`{l}` is not a locale code (fr, de, pt-BR …) or \"source\"");
    }
    Ok(l.to_owned())
}

fn stop_spending(msg: &str) -> bool {
    msg.contains("401") || msg.contains("402") || msg.contains("quota") || msg.contains("is not set")
}

// ------------------------------------------------------------------ lipsync_generate

/// `(lineId, locale, clip, text)` for every voice clip (source + dubs), studio queue excluded.
fn all_clips(root: &std::path::Path, lines: &[narrative::lines::DialogueLine]) -> Vec<(String, String, String, Option<String>)> {
    let mut clips = lipsync::source_clips(root, lines);
    for ((id, loc), d) in dubbing::index_dubs(root) {
        if d.path.starts_with(dubbing::STAGE_DIR) {
            continue;
        }
        clips.push((id, loc, d.path, d.text));
    }
    clips
}

async fn lipsync_generate(ctx: Arc<Ctx>, a: Value) -> Result<Value> {
    let dry = a.get("dryRun").and_then(Value::as_bool).unwrap_or(false);
    let force = a.get("force").and_then(Value::as_bool).unwrap_or(false);
    let forced = match s(&a, "alignment").unwrap_or("audio") {
        "audio" => false,
        "forced" => true,
        other => bail!("alignment must be audio or forced (got `{other}`)"),
    };
    let limit = a.get("limit").and_then(Value::as_u64).unwrap_or(50).clamp(1, 200) as usize;
    let ids = strings(&a, "lineIds");
    let locales: Vec<String> = strings(&a, "locales").iter().map(|l| locale_arg(l)).collect::<Result<_>>()?;
    let root = ctx.worktree.clone();
    let plan = blocking(move || {
        let r = narrative::analyze(&root);
        let mut clips = all_clips(&root, &r.lines);
        if !locales.is_empty() {
            clips.retain(|c| locales.contains(&c.1));
        }
        Ok(lipsync::plan(&root, &clips, &r.lines, force, &ids))
    })
    .await?;
    let forced_seconds: Option<f64> = if forced {
        let root = ctx.worktree.clone();
        let jobs = plan.jobs.clone();
        Some(blocking(move || Ok(jobs.iter().filter(|j| j.text.is_some()).filter_map(|j| studio_media::audio::analyze(&root.join(&j.clip)).ok()).map(|s| s.duration_s).sum())).await?)
    } else {
        None
    };
    if dry || plan.jobs.is_empty() {
        return Ok(json!({
            "dryRun": dry,
            "plan": plan,
            "forcedAlignmentSeconds": forced_seconds,
            "note": if forced { "forced alignment is billed per second of audio by ElevenLabs" } else { "audio estimate: free, offline" },
        }));
    }
    let key = if forced { Some(studio_media::genapi::api_key(studio_media::audiogen::KEY_ENV)?) } else { None };
    let mut built = vec![];
    let mut failed = vec![];
    let mut skipped = vec![];
    for job in plan.jobs.iter().take(limit) {
        let (track_abs, track_rel) = match ctx.write_path(&job.track) {
            Ok(p) => p,
            Err(e) => {
                skipped.push(json!({"lineId": job.line_id, "locale": job.locale, "reason": format!("{e:#}")}));
                continue;
            }
        };
        let clip_abs = ctx.read_path(&job.clip)?.0;
        let (j, k) = (job.clone(), key.clone());
        let res = blocking(move || {
            let alignment = match (&k, &j.text) {
                (Some(k), Some(t)) => Some(studio_media::dubbing::forced_alignment(&clip_abs, t, k)?.chars),
                _ => None,
            };
            let track = studio_media::lipsync::build_track(&j.line_id, &j.locale, &clip_abs, &j.clip_hash, alignment.as_ref())?;
            std::fs::write(&track_abs, serde_json::to_vec_pretty(&track)?)?;
            Ok(track)
        })
        .await;
        match res {
            Ok(t) => built.push(json!({"lineId": job.line_id, "locale": job.locale, "track": track_rel, "source": t.source, "keys": t.keys.len(), "durationS": t.duration_s})),
            Err(e) => {
                let msg = match &key {
                    Some(k) => studio_media::genapi::redact(&format!("{e:#}"), k),
                    None => format!("{e:#}"),
                };
                let stop = stop_spending(&msg);
                failed.push(json!({"lineId": job.line_id, "locale": job.locale, "error": msg}));
                if stop {
                    break;
                }
            }
        }
    }
    Ok(json!({
        "built": built,
        "failed": failed,
        "skipped": skipped,
        "deferred": plan.jobs.len().saturating_sub(limit),
        "unmappedSpeakers": plan.unmapped_speakers,
        "next": if plan.unmapped_speakers.is_empty() { Value::Null } else { json!("Map these characters' faces with lipsync_map action=detect so LipSyncPlayer / lipsync_bake know their blendshapes.") },
    }))
}

// ------------------------------------------------------------------ lipsync_map

async fn lipsync_map(ctx: Arc<Ctx>, a: Value) -> Result<Value> {
    let root = ctx.worktree.clone();
    match s(&a, "action").unwrap_or("list") {
        "list" => {
            let chars = narrative::characters::load(&root);
            let maps = lipsync::load_mappings(&root);
            Ok(json!({
                "characters": chars.iter().map(|c| {
                    let m = maps.iter().find(|m| m.character.eq_ignore_ascii_case(&c.name));
                    json!({"name": c.name, "mapped": m.is_some(), "scheme": m.map(|m| m.scheme.clone()), "unmapped": m.map(|m| m.unmapped.clone())})
                }).collect::<Vec<_>>(),
                "mappings": maps.len(),
                "visemes": lipsync::VISEMES,
            }))
        }
        "get" => {
            let c = s(&a, "character").context("character is required")?;
            Ok(json!({"mapping": lipsync::load_mapping(&root, c)?, "path": lipsync::mapping_rel(c)?}))
        }
        "detect" => {
            let mut names = strings(&a, "blendShapes");
            let mut renderers = Value::Null;
            let mut renderer = s(&a, "renderer").map(str::to_owned);
            if names.is_empty() {
                let target = s(&a, "target").context("pass target (scene path or prefab) or blendShapes")?;
                let r = ctx.bridge().call("lipsync_blendshapes", json!({"target": target}), &ctx.bridge_opts(120)).await?.into_result()?;
                let list = r["renderers"].as_array().cloned().unwrap_or_default();
                let pick = match &renderer {
                    Some(want) => list.iter().find(|x| x["path"].as_str() == Some(want.as_str())),
                    None => list.iter().max_by_key(|x| x["blendShapes"].as_array().map(Vec::len).unwrap_or(0)),
                };
                if let Some(p) = pick {
                    names = p["blendShapes"].as_array().map(|v| v.iter().filter_map(Value::as_str).map(str::to_owned).collect()).unwrap_or_default();
                    renderer = p["path"].as_str().map(str::to_owned);
                }
                renderers = json!(list.iter().map(|x| json!({"path": x["path"], "mesh": x["mesh"], "blendShapes": x["blendShapes"].as_array().map(Vec::len)})).collect::<Vec<_>>());
                if names.is_empty() {
                    bail!("no blendshapes found under {target}");
                }
            }
            let mut m = lipsync::detect(&names);
            m.renderer = renderer;
            if let Some(c) = s(&a, "character") {
                m.character = c.to_owned();
            }
            let mut saved = None;
            if a.get("save").and_then(Value::as_bool).unwrap_or(false) {
                saved = Some(save(&ctx, &m)?);
            }
            Ok(json!({"mapping": m, "blendShapes": names.len(), "renderers": renderers, "saved": saved}))
        }
        "set" => {
            let m: VisemeMapping = serde_json::from_value(a.get("mapping").cloned().context("mapping is required")?).context("mapping: {character, scheme, map:{viseme:[{shape, weight}]}, blink}")?;
            Ok(json!({"saved": save(&ctx, &m)?}))
        }
        other => bail!("unknown action `{other}` (list, get, detect, set)"),
    }
}

fn save(ctx: &Ctx, m: &VisemeMapping) -> Result<String> {
    let rel = lipsync::mapping_rel(&m.character)?;
    ctx.write_path(&rel)?;
    lipsync::save_mapping(&ctx.worktree, m)
}

// ------------------------------------------------------------------ lipsync_bake

async fn lipsync_bake(ctx: Arc<Ctx>, a: Value) -> Result<Value> {
    let ids = strings(&a, "lineIds");
    if ids.is_empty() || ids.len() > 200 {
        bail!("lineIds: 1-200 line ids");
    }
    let character = s(&a, "character").context("character is required")?;
    let locale = locale_arg(s(&a, "locale").unwrap_or(""))?;
    let m = lipsync::load_mapping(&ctx.worktree, character)?.with_context(|| format!("no lip-sync mapping for {character} — run lipsync_map action=detect save=true first"))?;
    let root = ctx.worktree.clone();
    let clips = blocking(move || {
        let r = narrative::analyze(&root);
        Ok(all_clips(&root, &r.lines))
    })
    .await?;
    let mut tracks = vec![];
    let mut missing = vec![];
    for id in &ids {
        studio_media::voice_batch::line_id_ok(id)?;
        let Some((_, _, clip, _)) = clips.iter().find(|c| &c.0 == id && c.1 == locale) else {
            missing.push(json!({"lineId": id, "reason": "no clip"}));
            continue;
        };
        let track = lipsync::track_rel(clip);
        if !ctx.worktree.join(&track).is_file() {
            missing.push(json!({"lineId": id, "reason": "no viseme track — run lipsync_generate first"}));
            continue;
        }
        let suffix = if locale.is_empty() { String::new() } else { format!("_{locale}") };
        tracks.push(json!({"track": track, "out": format!("{}/{id}{suffix}.anim", lipsync::BAKE_DIR)}));
    }
    if tracks.is_empty() {
        return Ok(json!({"clips": [], "missing": missing}));
    }
    let fps = a.get("fps").and_then(Value::as_u64).unwrap_or(30).clamp(10, 120);
    let args = json!({
        "tracks": tracks,
        "map": m.map,
        "rendererPath": s(&a, "rendererPath").map(str::to_owned).or(m.renderer.clone()).unwrap_or_default(),
        "fps": fps,
        "blend": studio_media::lipsync::BLEND_S,
        "lead": studio_media::lipsync::LEAD_S,
    });
    let r = ctx.bridge().call("lipsync_bake", args, &ctx.bridge_opts(600)).await?.into_result()?;
    Ok(json!({"result": r, "missing": missing}))
}

// ------------------------------------------------------------------ voice_dub

async fn translations(ctx: &Ctx) -> (dubbing::Translations, Option<String>) {
    let src = l10n::L10nSettings::load(&ctx.worktree).source;
    let r = ctx.bridge().call("localization_tables", json!({"action": "export"}), &ctx.bridge_opts(300)).await.and_then(|r| r.into_result());
    match r.and_then(|v| Ok(serde_json::from_value::<l10n::Tables>(v)?)) {
        Ok(t) if t.available => (dubbing::translations_from_tables(&t, &src), None),
        other => {
            let csv = ctx.worktree.join(l10n::csv_rel(narrative::SUBTITLE_TABLE));
            match std::fs::read_to_string(&csv).map_err(anyhow::Error::from).and_then(|t| dubbing::translations_from_csv(&t, &src)) {
                Ok(t) => (t, Some("string tables unavailable — used Docs/Localization/Dialogue.csv".into())),
                Err(_) => (BTreeMap::new(), Some(format!("no translations available ({}) — TTS dubs need the Dialogue table translated", other.err().map(|e| format!("{e:#}")).unwrap_or_else(|| "com.unity.localization not installed".into())))),
            }
        }
    }
}

fn durations(root: &std::path::Path, sources: &BTreeMap<String, narrative::voice::ExistingClip>) -> BTreeMap<String, f64> {
    sources.iter().filter_map(|(id, c)| studio_media::audio::analyze(&root.join(&c.path)).ok().map(|s| (id.clone(), s.duration_s))).collect()
}

async fn voice_dub(ctx: Arc<Ctx>, a: Value) -> Result<Value> {
    let action = s(&a, "action").unwrap_or("plan").to_owned();
    if !["plan", "estimate", "run"].contains(&action.as_str()) {
        bail!("action must be plan, estimate or run");
    }
    let method = s(&a, "method").map(|m| DubMethod::parse(m).with_context(|| format!("method must be tts or dub (got `{m}`)"))).transpose()?;
    let locales: Vec<String> = strings(&a, "locales").iter().map(|l| locale_arg(l)).collect::<Result<Vec<_>>>()?.into_iter().filter(|l| !l.is_empty()).collect();
    let limit = a.get("limit").and_then(Value::as_u64).unwrap_or(25).clamp(1, 100) as usize;
    let max_chars = a.get("maxChars").and_then(Value::as_u64).unwrap_or(20_000) as usize;
    let max_minutes = a.get("maxMinutes").and_then(Value::as_f64).unwrap_or(15.0);
    let (tr, tr_note) = translations(&ctx).await;
    let root = ctx.worktree.clone();
    let filter = DubFilter { locales, line_ids: strings(&a, "lineIds"), speakers: strings(&a, "speakers"), limit: Some(limit), method };
    let (plan, settings) = blocking(move || {
        let snap = dubbing::Snapshot::load(&root);
        let durs = durations(&root, &snap.sources);
        let p = dubbing::plan(&snap.inputs(&tr, &durs), &filter);
        Ok((p, snap.settings.clone()))
    })
    .await?;
    let estimate = dubbing::estimate(&plan);
    if action != "run" || plan.jobs.is_empty() {
        let mut out = json!({"action": action, "estimate": estimate, "translations": tr_note, "locales": plan.locales, "skipped": plan.skipped, "upToDate": plan.up_to_date, "chars": plan.chars, "dubMinutes": plan.dub_seconds / 60.0, "deferred": plan.deferred});
        if action == "plan" {
            out["jobs"] = json!(plan.jobs.iter().take(60).map(|j| json!({"lineId": j.line_id, "locale": j.locale, "speaker": j.speaker, "method": j.method, "text": j.text, "replaces": j.replaces})).collect::<Vec<_>>());
        }
        return Ok(out);
    }
    if plan.chars > max_chars {
        bail!("this run needs ≈ {} TTS characters, over maxChars={max_chars} — lower limit / filter locales, or raise maxChars after reporting the cost", plan.chars);
    }
    if plan.dub_seconds / 60.0 > max_minutes {
        bail!("this run dubs ≈ {:.1} min of audio, over maxMinutes={max_minutes} — lower limit / filter locales, or raise maxMinutes after reporting the cost", plan.dub_seconds / 60.0);
    }
    let key = studio_media::genapi::api_key(studio_media::audiogen::KEY_ENV)?;
    let src_locale = l10n::L10nSettings::load(&ctx.worktree).source;
    let mut done = vec![];
    let mut failed = vec![];
    let mut folders = std::collections::BTreeSet::new();
    for job in &plan.jobs {
        let (out_dir, out_rel) = ctx.staging_dir(&format!("voice/{}", job.locale))?;
        let (raw_dir, _) = ctx.staging_dir(&format!("raw/dub/{}", job.locale))?;
        folders.insert(out_rel);
        let spec = studio_media::dubbing::DubLineSpec {
            line_id: job.line_id.clone(),
            locale: job.locale.clone(),
            method: match job.method {
                DubMethod::Tts => studio_media::dubbing::Method::Tts,
                DubMethod::Dub => studio_media::dubbing::Method::Dub,
            },
            text: job.text.clone(),
            voice_id: job.voice_id.clone(),
            model: Some(job.model.clone()),
            source_clip: ctx.read_path(&job.source_clip)?.0,
            source_locale: src_locale.clone(),
            out_dir: out_dir.clone(),
            raw_dir,
            poll: Duration::from_secs(settings.poll_s.clamp(2, 60)),
            timeout: Duration::from_secs(settings.timeout_s.clamp(30, 3600)),
        };
        let (k, j, growth) = (key.clone(), job.clone(), settings.max_growth_pct);
        let role = ctx.role.dir().to_owned();
        let res = blocking(move || {
            let r = studio_media::dubbing::dub_line(&spec, &k, &|| false)?;
            let outcome = DubOutcome { duration_s: r.duration_s, source_duration_s: r.source_duration_s, lufs: r.lufs, source_lufs: r.source_lufs, request_id: r.request_id.clone(), dubbing_id: r.dubbing_id.clone() };
            let prov = dubbing::provenance(&j, &outcome, &crate::gen::utc_now(), &role, growth);
            std::fs::write(r.wav.with_file_name(format!("{}.provenance.json", j.line_id)), serde_json::to_vec_pretty(&prov)?)?;
            let hash = lipsync::clip_hash_file(&r.wav)?;
            let track = studio_media::lipsync::build_track(&j.line_id, &j.locale, &r.wav, &hash, r.timings.as_ref())?;
            std::fs::write(r.wav.with_file_name(format!("{}.visemes.json", j.line_id)), serde_json::to_vec_pretty(&track)?)?;
            Ok((r, prov, track.source))
        })
        .await;
        match res {
            Ok((r, prov, track_source)) => {
                let rel = ctx.rel(&r.wav);
                let _ = ctx.db.meta_set(&format!("master-kind:{rel}"), "sfx");
                let (pass, problems) = crate::gate::audio_gate(&r.report.after, studio_media::audio::AudioKind::Sfx);
                done.push(json!({"lineId": job.line_id, "locale": job.locale, "path": rel, "durationS": r.duration_s, "sourceDurationS": r.source_duration_s, "ratio": prov["ratio"], "flags": prov["flags"], "lipsync": track_source, "gateWillPass": pass, "gateProblems": problems}));
            }
            Err(e) => {
                let msg = studio_media::genapi::redact(&format!("{e:#}"), &key);
                let stop = stop_spending(&msg);
                failed.push(json!({"lineId": job.line_id, "locale": job.locale, "error": msg}));
                if stop {
                    break;
                }
            }
        }
    }
    Ok(json!({
        "generated": done,
        "failed": failed,
        "folders": folders,
        "estimate": estimate,
        "deferred": plan.deferred,
        "next": "Submit each clip with submit_for_review {path, assetId, kind:\"audio\", audioKind:\"sfx\"}; mention clips flagged too long in the notes (the reviewer compares with the source line). Accepted clips land in Assets/_Project/Audio/<idea>/voice/<locale>/ with their provenance and viseme sidecars.",
    }))
}

// ------------------------------------------------------------------ voice_dub_status

async fn voice_dub_status(ctx: Arc<Ctx>, a: Value) -> Result<Value> {
    let (tr, tr_note) = translations(&ctx).await;
    let root = ctx.worktree.clone();
    let locales: Vec<String> = strings(&a, "locales");
    let ids = strings(&a, "lineIds");
    let want = s(&a, "status").map(str::to_owned);
    let limit = a.get("limit").and_then(Value::as_u64).unwrap_or(100).clamp(1, 1000) as usize;
    blocking(move || {
        let snap = dubbing::Snapshot::load(&root);
        let none = dubbing::empty_durations();
        let mut m = dubbing::matrix(&snap.inputs(&tr, &none));
        if !locales.is_empty() {
            for r in &mut m.rows {
                r.cells.retain(|c| locales.contains(&c.locale));
            }
        }
        let rows: Vec<&dubbing::Row> = m
            .rows
            .iter()
            .filter(|r| ids.is_empty() || ids.contains(&r.line_id))
            .filter(|r| want.as_deref().is_none_or(|w| r.cells.iter().any(|c| serde_json::to_value(c.status).ok().and_then(|v| v.as_str().map(|s| s.eq_ignore_ascii_case(w))).unwrap_or(false))))
            .collect();
        Ok(json!({
            "locales": m.locales,
            "counts": m.counts.iter().map(|(k, v)| (serde_json::to_value(k).unwrap().as_str().unwrap_or("").to_owned(), *v)).collect::<BTreeMap<_, _>>(),
            "rows": rows.iter().take(limit).collect::<Vec<_>>(),
            "truncated": rows.len() > limit,
            "pendingReview": snap.pending.by_locale(),
            "settings": snap.settings,
            "translations": tr_note,
        }))
    })
    .await
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn ctx(root: &std::path::Path, role: Role) -> Arc<Ctx> {
        std::fs::create_dir_all(root.join(".gamedev-studio")).unwrap();
        let args = crate::Args { project: root.to_path_buf(), worktree: Some(PathBuf::from(root)), role: role.dir().into(), idea: Some("idea-0001-x".into()), persona: None };
        let mut ctx = Ctx::new(&args).unwrap();
        // These tests exercise local fixtures and must never start an Editor.
        ctx.cfg.unity.allow_batch = false;
        Arc::new(ctx)
    }

    #[test]
    fn roles_match_allowlists_and_viseme_lists_agree() {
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
        let media: Vec<&str> = studio_media::lipsync::ALL.iter().map(|v| v.name()).collect();
        assert_eq!(media, lipsync::VISEMES, "studio-core and studio-media viseme lists must match");
        assert_eq!(locale_arg("source").unwrap(), "");
        assert!(locale_arg("x y").is_err());
    }

    fn sine_wav(path: &std::path::Path, secs: f64) {
        let sr = 16000u32;
        let samples: Vec<f32> = (0..(sr as f64 * secs) as usize).map(|i| 0.5 * (2.0 * std::f64::consts::PI * 500.0 * i as f64 / sr as f64).sin() as f32).collect();
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        studio_media::audio::write_wav(&studio_media::audio::PcmBuffer { sample_rate: sr, channels: 1, samples }, path, 16).unwrap();
    }

    #[tokio::test]
    async fn lipsync_tracks_and_mappings_on_a_real_tree() {
        let d = tempfile::tempdir().unwrap();
        let root = d.path();
        let n = root.join(narrative::NARRATIVE_DIR);
        std::fs::create_dir_all(&n).unwrap();
        std::fs::write(n.join("main.ink"), "Hello there. #speaker:Ann #id:main_1\n-> END\n").unwrap();
        narrative::characters::create(root, "Ann").unwrap();
        let clip = root.join("Assets/_Project/Audio/Voice/main_1.wav");
        sine_wav(&clip, 0.6);
        std::fs::write(clip.with_file_name("main_1.provenance.json"), r#"{"kind":"voice","lineId":"main_1","textHash":"x"}"#).unwrap();
        let c = ctx(root, Role::AudioSound);
        let p = lipsync_generate(c.clone(), json!({"dryRun": true})).await.unwrap();
        assert_eq!(p["plan"]["jobs"][0]["reason"], "missing", "{p:#}");
        assert_eq!(p["plan"]["unmappedSpeakers"][0], "Ann");
        let r = lipsync_generate(c.clone(), json!({})).await.unwrap();
        assert_eq!(r["built"][0]["source"], "audio", "{r:#}");
        let track = root.join("Assets/_Project/Audio/Voice/main_1.visemes.json");
        let t: studio_media::lipsync::VisemeTrack = serde_json::from_str(&std::fs::read_to_string(&track).unwrap()).unwrap();
        assert!(t.keys.len() >= 2 && (t.duration_s - 0.6).abs() < 0.02);
        // second run: up to date
        let again = lipsync_generate(c.clone(), json!({"dryRun": true})).await.unwrap();
        assert_eq!(again["plan"]["upToDate"], 1);
        // mapping from names, saved where the audio role may write
        let m = lipsync_map(c.clone(), json!({"action": "detect", "character": "Ann", "blendShapes": ["viseme_aa", "viseme_E", "viseme_I", "viseme_O", "viseme_U", "viseme_PP", "eyeBlinkLeft"], "save": true})).await.unwrap();
        assert_eq!(m["mapping"]["scheme"], "oculus");
        assert_eq!(m["saved"], "Design/lipsync/ann.json");
        let l = lipsync_map(c.clone(), json!({"action": "list"})).await.unwrap();
        assert_eq!(l["characters"][0]["mapped"], true);
        // QA can't write tracks or mappings
        let qa = ctx(root, Role::QaTelemetry);
        assert!(save(&qa, &lipsync::load_mapping(root, "Ann").unwrap().unwrap()).is_err());
        // bake needs the bridge; missing clips are reported before any call
        let b = lipsync_bake(c.clone(), json!({"lineIds": ["nope_1"], "character": "Ann"})).await.unwrap();
        assert_eq!(b["missing"][0]["reason"], "no clip");
        assert!(lipsync_bake(c, json!({"lineIds": ["main_1"], "character": "Bob"})).await.is_err(), "no mapping");
    }

    #[tokio::test]
    async fn dub_plan_and_status_without_network() {
        let d = tempfile::tempdir().unwrap();
        let root = d.path();
        let n = root.join(narrative::NARRATIVE_DIR);
        std::fs::create_dir_all(&n).unwrap();
        std::fs::write(n.join("main.ink"), "Hello there. #speaker:Ann #id:main_1\n-> END\n").unwrap();
        std::fs::create_dir_all(root.join("Design/characters")).unwrap();
        std::fs::write(root.join("Design/characters/ann.md"), "---\nname: Ann\nvoiceId: JBFqnCBsd6RMkjVDRZzb\n---\n").unwrap();
        sine_wav(&root.join("Assets/_Project/Audio/Voice/main_1.wav"), 1.0);
        std::fs::write(root.join("Assets/_Project/Audio/Voice/main_1.provenance.json"), r#"{"kind":"voice","lineId":"main_1","textHash":"x"}"#).unwrap();
        l10n::L10nSettings { source: "en".into(), locales: vec!["fr".into(), "de".into()], ..Default::default() }.save(root).unwrap();
        std::fs::create_dir_all(root.join("Docs/Localization")).unwrap();
        std::fs::write(root.join("Docs/Localization/Dialogue.csv"), "Key,en,fr\nmain_1,\"Ann: Hello there.\",\"Ann: Bonjour.\"\n").unwrap();
        let c = ctx(root, Role::AudioSound);
        let p = voice_dub(c.clone(), json!({"action": "plan"})).await.unwrap();
        assert_eq!(p["jobs"].as_array().unwrap().len(), 1, "{p:#}");
        assert_eq!(p["jobs"][0]["text"], "Bonjour.");
        assert_eq!(p["skipped"]["needsTranslation"], 1);
        assert!(p["translations"].as_str().unwrap().contains("Dialogue.csv"));
        let dubp = voice_dub(c.clone(), json!({"action": "estimate", "method": "dub"})).await.unwrap();
        assert!((dubp["dubMinutes"].as_f64().unwrap() - 2.0 / 60.0).abs() < 0.01, "{dubp:#}");
        assert!(voice_dub(c.clone(), json!({"action": "run", "maxChars": 1})).await.unwrap_err().to_string().contains("maxChars"));
        let st = voice_dub_status(ctx(root, Role::QaTelemetry), json!({})).await.unwrap();
        assert_eq!(st["counts"]["missing"], 1, "{st:#}");
        assert_eq!(st["counts"]["needsTranslation"], 1);
        let only = voice_dub_status(c, json!({"status": "needsTranslation"})).await.unwrap();
        assert_eq!(only["rows"].as_array().unwrap().len(), 1);
    }
}
