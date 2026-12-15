//! Adaptive music tools (see `studio_core::music`):
//!
//! | tool | roles | what it does |
//! |---|---|---|
//! | `music_project` | audio-sound (write), unity-systems (read) | list / get / validate / save / template a `Design/music/<name>.toml` |
//! | `music_analyze` | audio-sound | tempo, beat offset, length vs the cue, loudness, loop seam per stem + fix suggestions |
//! | `music_fix` | audio-sound | apply a file fix to a stem (fit to the cue length, de-click the loop) |
//! | `music_build` | audio-sound | the bridge's `music_build`: MusicSet + MusicCue assets for the `adaptive-music` kit |
//! | `music_hooks` | unity-systems | what gameplay calls: states, stingers, parameters, a C# snippet |
//!
//! Stems are made with `audio_generate` (kind music, one prompt per layer — `music_project
//! get` returns ready prompts with tempo/key/exact length) and mastered with `audio_batch_master`.

use crate::Ctx;
use anyhow::{bail, Context, Result};
use serde_json::{json, Value};
use std::path::PathBuf;
use std::sync::Arc;
use studio_core::music::{self, hooks, MusicProject};
use studio_core::Role;
use studio_media::music as media;

pub struct MusicTool {
    pub name: &'static str,
    pub description: &'static str,
    pub schema: fn() -> Value,
}

fn obj(props: Value, required: &[&str]) -> Value {
    json!({"type": "object", "properties": props, "required": required, "additionalProperties": false})
}

pub const TOOLS: &[MusicTool] = &[
    MusicTool {
        name: "music_project",
        description: "Adaptive music project Design/music/<name>.toml: action list | get (TOML, issues and a ready generation prompt per stem with tempo/key/exact length) | validate (issues with fix hints) | save {toml} (validated, errors refused) | template {kind: action|ambient|blank} (TOML to start from, not saved) | relink (after Accept & Import moved staged stems into Assets/, find them again by file name and save). Cues = loops of N bars made of stem layers, each audible over an intensity range; states pick a cue; transitions say when (immediate/next_beat/next_bar/end_of_phrase) and how (crossfade_s, via_stinger, via_segment). Stem files must be under Assets/ to be built (accepted review items land in Assets/_Project/Audio/<idea>/).",
        schema: || obj(json!({
            "action": {"type": "string", "enum": ["list", "get", "validate", "save", "template", "relink"]},
            "name": {"type": "string", "description": "project name (file name without .toml)"},
            "toml": {"type": "string", "description": "save: the whole project TOML"},
            "kind": {"type": "string", "enum": ["action", "ambient", "blank"]}
        }), &["action"]),
    },
    MusicTool {
        name: "music_analyze",
        description: "Analyze a music project's stems: detected tempo + confidence, first-beat offset, duration vs the cue's bars at its BPM, integrated loudness/true peak, loop seam; returns alignment notes with fixes (fit_length → music_fix, use_tempo / use_bars → edit the cue). Run after generating or importing stems — layers only stay in sync when every stem is exactly the cue length.",
        schema: || obj(json!({
            "name": {"type": "string"},
            "cue": {"type": "string", "description": "only this cue (default: all)"}
        }), &["name"]),
    },
    MusicTool {
        name: "music_fix",
        description: "Fix a music stem with fit_length (trim or pad to the cue) or declick (short fades at the loop point). Staged WAVs are updated in place. Staged MP3/OGG inputs get a WAV beside them and a project path update. For imported game audio a new 24-bit WAV is staged for review and the existing file and project stay unchanged.",
        schema: || obj(json!({
            "name": {"type": "string"},
            "cue": {"type": "string"},
            "layer": {"type": "string"},
            "fix": {"type": "string", "enum": ["fit_length", "declick"]}
        }), &["name", "cue", "layer", "fix"]),
    },
    MusicTool {
        name: "music_build",
        description: "Build the project into Unity (needs the open Editor and the adaptive-music starter kit — unity_starter_kit_install kit=adaptive-music, then unity_compile): one MusicCue asset per cue + the MusicSet under Assets/_Project/Audio/Music/<name>/. Errors in the project block the build. Assets edited by hand in Unity are reported (needsForce) and only overwritten with force:true — ask the developer first.",
        schema: || obj(json!({
            "name": {"type": "string"},
            "force": {"type": "boolean"}
        }), &["name"]),
    },
    MusicTool {
        name: "music_hooks",
        description: "What gameplay code calls to drive the adaptive music: MusicDirector.Instance.SetState/SetIntensity/SetParameter/TriggerStinger, OnBeat/OnBar/OnStateChanged, the MusicZone trigger — with this project's real state, stinger and parameter names and a C# snippet.",
        schema: || obj(json!({"name": {"type": "string", "description": "default: the only project"}}), &[]),
    },
];

/// Roles that get each tool (mirror of `studio-core/src/roles.rs`).
#[cfg_attr(not(test), allow(dead_code))]
pub const ROLE_TOOLS: &[(Role, &[&str])] = &[
    (Role::AudioSound, &["music_project", "music_analyze", "music_fix", "music_build"]),
    (Role::UnitySystems, &["music_project", "music_hooks"]),
];

#[cfg_attr(not(test), allow(dead_code))]
pub fn names() -> impl Iterator<Item = &'static str> {
    TOOLS.iter().map(|t| t.name)
}

pub fn handles(name: &str) -> bool {
    TOOLS.iter().any(|t| t.name == name)
}

pub fn list(role: Role) -> Vec<Value> {
    TOOLS.iter().filter(|t| role.may_call(t.name)).map(|t| json!({"name": t.name, "description": t.description, "inputSchema": (t.schema)()})).collect()
}

pub async fn dispatch(ctx: Arc<Ctx>, name: &str, a: Value) -> Result<Value> {
    match name {
        "music_project" => project(ctx, a).await,
        "music_analyze" => analyze(ctx, a).await,
        "music_fix" => fix(ctx, a).await,
        "music_build" => build(ctx, a).await,
        "music_hooks" => hooks_tool(ctx, a).await,
        other => bail!("unknown music tool `{other}`"),
    }
}

async fn blocking<T: Send + 'static>(f: impl FnOnce() -> Result<T> + Send + 'static) -> Result<T> {
    tokio::task::spawn_blocking(f).await?
}

fn s<'a>(a: &'a Value, k: &str) -> Option<&'a str> {
    a.get(k).and_then(Value::as_str).filter(|s| !s.is_empty())
}

fn name_arg(ctx: &Ctx, a: &Value) -> Result<String> {
    if let Some(n) = s(a, "name") {
        return music::sanitize_name(n);
    }
    let all = music::list_projects(&ctx.worktree);
    match all.as_slice() {
        [only] => Ok(only.clone()),
        [] => bail!("no music project yet — start one with music_project action=template, then save it"),
        _ => bail!("name is required (projects: {})", all.join(", ")),
    }
}

fn issues_json(p: &MusicProject, ctx: &Ctx) -> Value {
    let issues = music::validate(p, Some(&ctx.worktree));
    json!({ "errors": music::errors(&issues), "issues": issues })
}

async fn project(ctx: Arc<Ctx>, a: Value) -> Result<Value> {
    let action = s(&a, "action").context("action is required")?;
    match action {
        "list" => Ok(json!({ "projects": music::list_projects(&ctx.worktree), "dir": music::MUSIC_DIR })),
        "template" => {
            let kind = match s(&a, "kind").unwrap_or("action") {
                "action" => music::Template::Action,
                "ambient" => music::Template::Ambient,
                "blank" => music::Template::Blank,
                k => bail!("kind must be action, ambient or blank (got {k})"),
            };
            let name = s(&a, "name").map(music::sanitize_name).transpose()?.unwrap_or_else(|| "Main".into());
            let p = music::template(kind, &name);
            Ok(json!({ "toml": music::to_toml(&p)?, "next": "edit it, then music_project action=save with the toml" }))
        }
        "get" | "validate" => {
            let name = name_arg(&ctx, &a)?;
            let p = music::load(&ctx.worktree, &name)?;
            let mut r = issues_json(&p, &ctx);
            if action == "get" {
                r["toml"] = json!(music::to_toml(&p)?);
                let pr = &p;
                r["stems"] = json!(p
                    .cues
                    .iter()
                    .flat_map(|c| c.layers.iter().map(move |l| json!({
                        "cue": c.id, "layer": l.id, "file": l.file, "lengthS": (c.length_s() * 100.0).round() / 100.0,
                        "suggestedPath": pr.stem_path(&c.id, &l.id, "wav"),
                        "prompt": music::layer_prompt(c, l, &l.prompt),
                    })))
                    .collect::<Vec<_>>());
                r["hint"] = json!("generate each missing stem with audio_generate {kind:\"music\", prompt, durationSec: lengthS, instrumental:true}, master with audio_batch_master, then music_analyze");
            }
            Ok(r)
        }
        "save" => {
            let text = s(&a, "toml").context("toml is required for save")?;
            let p = music::from_toml(text)?;
            let rel = format!("{}/{}.toml", music::MUSIC_DIR, music::sanitize_name(&p.name)?);
            ctx.write_path(&rel)?;
            let issues = music::validate(&p, Some(&ctx.worktree));
            let errs: Vec<&music::Issue> = issues.iter().filter(|i| i.level == music::Level::Error).collect();
            // a project can't be built with errors, but missing/outside files are expected mid-work
            let blocking_errs: Vec<&&music::Issue> = errs.iter().filter(|i| !i.message.ends_with("is missing") && !i.message.contains("outside Assets/")).collect();
            if !blocking_errs.is_empty() {
                let list: Vec<String> = blocking_errs.iter().map(|i| format!("{} — {}", i.message, i.hint)).collect();
                bail!("not saved — fix these first:\n{}", list.join("\n"));
            }
            let path = music::save(&ctx.worktree, &p)?;
            Ok(json!({ "saved": rel, "path": path, "errors": errs.len(), "issues": issues }))
        }
        "relink" => {
            let name = name_arg(&ctx, &a)?;
            let mut p = music::load(&ctx.worktree, &name)?;
            ctx.write_path(&format!("{}/{name}.toml", music::MUSIC_DIR))?;
            let changes = music::relink(&ctx.worktree, &mut p);
            if !changes.is_empty() {
                music::save(&ctx.worktree, &p)?;
            }
            let mut r = issues_json(&p, &ctx);
            r["relinked"] = json!(changes.iter().map(|(a, b)| json!({"from": a, "to": b})).collect::<Vec<_>>());
            Ok(r)
        }
        other => bail!("action must be list, get, validate, save, template or relink (got {other})"),
    }
}

async fn analyze(ctx: Arc<Ctx>, a: Value) -> Result<Value> {
    let name = name_arg(&ctx, &a)?;
    let p = music::load(&ctx.worktree, &name)?;
    let only = s(&a, "cue").map(str::to_owned);
    let root = ctx.worktree.clone();
    blocking(move || {
        let mut out = vec![];
        for c in p.cues.iter().filter(|c| only.as_deref().is_none_or(|o| o == c.id)) {
            let mut stems = vec![];
            let mut layers = vec![];
            let mut failures = vec![];
            for l in c.layers.iter().filter(|l| !l.file.is_empty()) {
                match media::analyze_file(&root.join(&l.file)) {
                    Ok(an) => {
                        layers.push(l.id.clone());
                        stems.push(an);
                    }
                    Err(e) => failures.push(json!({"layer": l.id, "file": l.file, "error": format!("{e:#}")})),
                }
            }
            let grid = media::CueGrid { bpm: c.bpm, beats_per_bar: c.beats_per_bar, bars: c.bars, looped: c.looped };
            let notes = media::alignment(grid, &stems);
            out.push(json!({
                "cue": c.id,
                "expectedLengthS": (c.length_s() * 1000.0).round() / 1000.0,
                "stems": stems.iter().zip(&layers).map(|(s, l)| json!({
                    "layer": l, "durationS": (s.duration_s * 1000.0).round() / 1000.0, "bpm": s.bpm, "bpmConfidence": s.bpm_confidence,
                    "beatOffsetS": s.beat_offset_s, "lufs": s.integrated_lufs, "truePeakDbtp": s.true_peak_dbtp,
                    "seamless": s.loop_seam.as_ref().map(|l| l.seamless),
                })).collect::<Vec<_>>(),
                "notes": notes.iter().map(|n| json!({"layer": layers.get(n.stem), "level": n.level, "message": n.message, "fix": n.fix})).collect::<Vec<_>>(),
                "unreadable": failures,
            }));
        }
        Ok(json!({ "project": p.name, "cues": out }))
    })
    .await
}

async fn fix(ctx: Arc<Ctx>, a: Value) -> Result<Value> {
    let name = name_arg(&ctx, &a)?;
    let mut p = music::load(&ctx.worktree, &name)?;
    let (cue_id, layer_id) = (s(&a, "cue").context("cue is required")?.to_owned(), s(&a, "layer").context("layer is required")?.to_owned());
    let cue = p.cue(&cue_id).with_context(|| format!("no cue `{cue_id}`"))?.clone();
    let layer = cue.layers.iter().find(|l| l.id == layer_id).with_context(|| format!("no layer `{layer_id}` in `{cue_id}`"))?.clone();
    if layer.file.is_empty() {
        bail!("layer `{layer_id}` has no file yet");
    }
    let fix = match s(&a, "fix").context("fix is required")? {
        "fit_length" => media::Fix::FitLength { target_s: cue.length_s() },
        "declick" => media::Fix::Declick,
        f => bail!("fix must be fit_length or declick (got {f})"),
    };
    let (input, rel) = ctx.read_path(&layer.file)?;
    if rel.starts_with("Assets/_Project/Audio/") {
        // Accepted stems belong to the game. Fix a new reviewable copy and preserve
        // the music project, even when two requests target the same cue.
        let idea = ctx.idea.as_deref().context("open a workflow before staging a repaired game stem")?;
        if rel != layer.file || !music::id_ok(&cue_id) || !music::id_ok(&layer_id)
            || !matches!(input.extension().and_then(|s| s.to_str()).unwrap_or_default().to_ascii_lowercase().as_str(), "wav" | "ogg" | "mp3")
        {
            bail!("use a project audio file and valid cue and layer ids");
        }
        let dir = format!("_Staging/{idea}/audio/music/{name}");
        let (probe, _) = ctx.write_path(&format!("{dir}/stem.wav"))?;
        let parent = probe.parent().context("invalid staging directory")?;
        std::fs::create_dir_all(parent)?;
        let staged = tempfile::Builder::new().prefix(&format!("{cue_id}_{layer_id}-")).suffix(".wav").tempfile_in(parent)?;
        let (out, out_rel) = ctx.write_path(staged.path().to_str().context("invalid staging path")?)?;
        let f2 = fix.clone();
        blocking(move || media::apply_fix(&input, &out, &f2)).await?;
        let _ = staged.keep()?;
        return Ok(json!({
            "fixed": out_rel, "fix": fix, "staged": true, "original": rel, "projectUpdated": false,
            "next": "Preview the repaired WAV and import it when ready. Select the imported file for this layer in the music project."
        }));
    }
    let out_rel = if layer.file.to_ascii_lowercase().ends_with(".wav") { layer.file.clone() } else { format!("{}.wav", layer.file.rsplit_once('.').map(|x| x.0).unwrap_or(&layer.file)) };
    let (out, _) = ctx.write_path(&out_rel)?;
    let toml_rel = format!("{}/{}.toml", music::MUSIC_DIR, p.name);
    if out_rel != layer.file {
        ctx.write_path(&toml_rel)?;
    }
    let f2 = fix.clone();
    let (i2, o2): (PathBuf, PathBuf) = (input.clone(), out.clone());
    blocking(move || media::apply_fix(&i2, &o2, &f2)).await?;
    if out_rel != layer.file {
        if let Some(l) = p.cue_mut(&cue_id).and_then(|c| c.layers.iter_mut().find(|l| l.id == layer_id)) {
            l.file = out_rel.clone();
        }
        music::save(&ctx.worktree, &p)?;
    }
    Ok(json!({ "fixed": out_rel, "fix": fix, "projectUpdated": out_rel != layer.file }))
}

async fn build(ctx: Arc<Ctx>, a: Value) -> Result<Value> {
    let name = name_arg(&ctx, &a)?;
    let p = music::load(&ctx.worktree, &name)?;
    let force = a.get("force").and_then(Value::as_bool).unwrap_or(false);
    let req = music::studio::checked_build_request(&ctx.worktree, &p, force)?;
    let mut r = ctx.bridge().call("music_build", req, &ctx.bridge_opts(180)).await?.into_result()?;
    let written: Vec<String> = ["created", "updated"].iter().flat_map(|k| r[*k].as_array().cloned().unwrap_or_default()).filter_map(|v| v.as_str().map(str::to_owned)).collect();
    if let Some(idea) = ctx.idea.as_deref() {
        let mut all = written.clone();
        all.extend(written.iter().map(|w| format!("{w}.meta")));
        studio_core::forge::record_bridge_paths(&ctx.db, idea, ctx.role, &all)?;
    }
    if r["needsForce"].as_bool() == Some(true) {
        r["next"] = json!("ask the developer whether to overwrite these hand edits; only then call music_build with force:true");
    }
    Ok(r)
}

async fn hooks_tool(ctx: Arc<Ctx>, a: Value) -> Result<Value> {
    let name = name_arg(&ctx, &a)?;
    let p = music::load(&ctx.worktree, &name)?;
    Ok(hooks::hooks_json(&p))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    fn ctx(root: &Path, role: Role) -> Arc<Ctx> {
        std::fs::create_dir_all(root.join(".gamedev-studio")).unwrap();
        let args = crate::Args { project: root.to_path_buf(), worktree: Some(PathBuf::from(root)), role: role.dir().into(), idea: Some("idea-0001-x".into()), persona: None };
        Arc::new(Ctx::new(&args).unwrap())
    }

    #[test]
    fn roles_match_allowlists() {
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

    #[tokio::test]
    async fn fixing_imported_audio_preserves_original_and_stages_distinct_copies() {
        let d = tempfile::tempdir().unwrap();
        let audio = ctx(d.path(), Role::AudioSound);
        let rel = "Assets/_Project/Audio/Music/Orchard/pads.wav";
        let song = d.path().join(rel);
        std::fs::create_dir_all(song.parent().unwrap()).unwrap();
        studio_media::audio::write_wav(&media::click_track(120.0, 1, 24_000, 4), &song, 16).unwrap();
        let original = std::fs::read(&song).unwrap();
        let design = d.path().join("Design/music/Orchard.toml");
        std::fs::create_dir_all(design.parent().unwrap()).unwrap();
        let text = format!("name = \"Orchard\"\ndefault_state = \"explore\"\n[[cue]]\nid = \"explore\"\nbpm = 120\nbars = 1\n[[cue.layer]]\nid = \"pads\"\nfile = \"{rel}\"\n[[state]]\nid = \"explore\"\ncue = \"explore\"\n");
        std::fs::write(&design, &text).unwrap();
        let mut seen = std::collections::HashSet::new();
        for kind in ["fit_length", "declick", "fit_length"] {
            let got = fix(audio.clone(), json!({"name":"Orchard","cue":"explore","layer":"pads","fix":kind})).await.unwrap();
            assert_eq!(got["projectUpdated"], false);
            assert_eq!(got["original"], rel);
            let path = got["fixed"].as_str().unwrap();
            assert!(path.starts_with("_Staging/idea-0001-x/audio/music/Orchard/explore_pads-"));
            assert!(d.path().join(path).is_file() && seen.insert(path.to_owned()));
        }
        assert_eq!(std::fs::read(&song).unwrap(), original);
        assert_eq!(std::fs::read_to_string(&design).unwrap(), text);
    }

    #[tokio::test]
    async fn template_save_get_hooks_and_fix() {
        let d = tempfile::tempdir().unwrap();
        let audio = ctx(d.path(), Role::AudioSound);
        let t = project(audio.clone(), json!({"action": "template", "kind": "action", "name": "Main"})).await.unwrap();
        let mut text = t["toml"].as_str().unwrap().to_owned();
        // point one layer at a real (too short) stem
        let stem_rel = "_Staging/idea-0001-x/audio/explore_pads.wav";
        let stem = d.path().join(stem_rel);
        std::fs::create_dir_all(stem.parent().unwrap()).unwrap();
        let pcm = media::click_track(100.0, 60, 44_100, 4); // 36 s, cue needs 38.4 s
        studio_media::audio::write_wav(&pcm, &stem, 16).unwrap();
        text = text.replacen("id = \"pads\"\nrole = \"pads\"\nfile = \"\"", &format!("id = \"pads\"\nrole = \"pads\"\nfile = \"{stem_rel}\""), 1);
        assert!(text.contains(stem_rel), "{text}");
        let saved = project(audio.clone(), json!({"action": "save", "toml": text})).await.unwrap();
        assert_eq!(saved["errors"], 1, "a staged stem is allowed while working, flagged for the build: {saved:#}");
        assert!(d.path().join("Design/music/Main.toml").is_file());
        let got = project(audio.clone(), json!({"action": "get"})).await.unwrap();
        assert!(got["stems"][0]["prompt"].as_str().unwrap().contains("100 BPM"));

        let an = analyze(audio.clone(), json!({"name": "Main", "cue": "explore"})).await.unwrap();
        let notes = an["cues"][0]["notes"].as_array().unwrap();
        assert!(notes.iter().any(|n| n["fix"]["kind"] == "fitLength"), "{an:#}");
        assert!((an["cues"][0]["stems"][0]["bpm"].as_f64().unwrap() - 100.0).abs() <= 1.0, "{an:#}");
        fix(audio.clone(), json!({"name": "Main", "cue": "explore", "layer": "pads", "fix": "fit_length"})).await.unwrap();
        let after = studio_media::audio::decode(&stem).unwrap();
        assert!((after.duration_s() - 38.4).abs() < 0.001, "{}", after.duration_s());

        let unity = ctx(d.path(), Role::UnitySystems);
        let h = hooks_tool(unity.clone(), json!({})).await.unwrap();
        assert!(h["snippet"].as_str().unwrap().contains("SetState(\"combat\")"));
        // unity-systems reads but may not write music projects
        assert!(project(unity, json!({"action": "save", "toml": text})).await.is_err());
        // bad projects are refused with readable reasons
        let bad = text.replacen("bpm = 100.0", "bpm = 0.0", 1);
        let e = project(audio, json!({"action": "save", "toml": bad})).await.unwrap_err().to_string();
        assert!(e.contains("tempo of 0 BPM"), "{e}");
    }
}
