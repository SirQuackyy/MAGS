//! Narrative & progression tools: `dialogue_check`, `dialogue_lines`, `voice_lines_generate`
//! (ink scripts, see studio-core `narrative`) and `progression_check` (Design/progression.toml,
//! studio-core `progression`).
//!
//! Wiring (tools.rs): `list(role)` appends [`list`]; `dispatch` routes names for which
//! [`handles`] is true. Role allowlists live in `studio-core/src/roles.rs`.

use crate::Ctx;
use anyhow::{bail, Context, Result};
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::sync::Arc;
use studio_core::narrative::{self, characters, ink, lines, voice};
use studio_core::progression;
use studio_core::Role;

pub struct NarrativeTool {
    pub name: &'static str,
    pub description: &'static str,
    pub schema: fn() -> Value,
}

fn obj(props: Value, required: &[&str]) -> Value {
    json!({"type": "object", "properties": props, "required": required, "additionalProperties": false})
}

pub const TOOLS: &[NarrativeTool] = &[
    NarrativeTool {
        name: "dialogue_check",
        description: "Lint every ink story (.ink under Assets/, scripts in Assets/_Project/Narrative): unknown divert targets, unreachable knots/stitches, loose ends (flow that runs out without -> END/DONE), choices leading nowhere, duplicate line ids, unused variables/functions, missing INCLUDEs, speakers without a character bible (Design/characters). Fix all errors and warnings before finishing a narrative task.",
        schema: || obj(json!({"includeGraph": {"type":"boolean","description":"also return the knot/stitch graph (nodes + edges)"}, "maxFindings": {"type":"integer"}}), &[]),
    },
    NarrativeTool {
        name: "dialogue_lines",
        description: "List every spoken line and choice in the ink scripts with speaker (#speaker:Name tag, or a `Name:` prefix for known characters), stable line id (#id:…), text and whether it is dynamic ({…}). addIds=true adds a stable #id: to every line that lacks one (end of line, or its own line above a line that ends in a divert; existing ids are never changed). syncSubtitles=true writes all lines into the `Dialogue` string table (key = line id) through the Unity bridge.",
        schema: || obj(json!({
            "addIds": {"type":"boolean"},
            "syncSubtitles": {"type":"boolean"},
            "speaker": {"type":"string","description":"only this speaker"},
            "kind": {"type":"string","enum":["line","choice","all"]},
            "limit": {"type":"integer","description":"max lines returned (default 400)"}
        }), &[]),
    },
    NarrativeTool {
        name: "voice_lines_generate",
        description: "Voice the ink script's lines with ElevenLabs text-to-speech (needs ELEVENLABS_API_KEY; costs credits per character — call with dryRun=true first and report the plan). Speaker → voice from Design/characters/<name>.md `voiceId` (and optional `voiceModel`). Clips are mastered into _Staging/<idea>/audio/voice/<lineId>.wav with a <lineId>.provenance.json sidecar (text hash), so lines whose text, voice and model are unchanged are skipped. Dynamic lines ({…}) and lines without #id are skipped (run dialogue_lines addIds first). Submit each clip with submit_for_review.",
        schema: || obj(json!({
            "dryRun": {"type":"boolean","description":"plan only: counts, characters, missing voices (no API call)"},
            "speakers": {"type":"array","items":{"type":"string"}},
            "lineIds": {"type":"array","items":{"type":"string"}},
            "limit": {"type":"integer","minimum":1,"maximum":100,"description":"max clips this call (default 25)"},
            "model": {"type":"string","description":"default model when a character has none (default eleven_multilingual_v2)"},
            "regenerateUnknown": {"type":"boolean","description":"also redo clips that have no provenance sidecar"}
        }), &[]),
    },
    NarrativeTool {
        name: "progression_check",
        description: "Analyse the quest & progression graph in Design/progression.toml (areas, connections/gates keyed by items/abilities/flags/quests, items, abilities, quests with requires/consumes/rewards/unlocks/main): unreachable quests/areas with what blocks them, circular requirements, soft-locks (consumables used up by more gates than copies, missable items the main path needs, one-way drops into regions whose exits need things from outside), unused rewards; returns the critical path to the goal and the ability-gate order. importQuestsType pulls extra quests from ScriptableObject assets via the bridge's data_table export when available.",
        schema: || obj(json!({
            "path": {"type":"string","description":"default Design/progression.toml"},
            "importQuestsType": {"type":"string","description":"ScriptableObject quest type to merge in via data_table export (optional)"},
            "includeGraph": {"type":"boolean"},
            "template": {"type":"boolean","description":"return the starter template when the file does not exist"}
        }), &[]),
    },
];

/// Intended roles (must match `Role::tools()` in studio-core; checked in tests).
#[cfg_attr(not(test), allow(dead_code))]
pub const ROLE_TOOLS: &[(Role, &[&str])] = &[
    (Role::UiDesign2d, &["dialogue_check", "dialogue_lines"]),
    (Role::IdeationGeneralist, &["dialogue_check", "progression_check"]),
    (Role::QaTelemetry, &["dialogue_check", "progression_check"]),
    (Role::UnitySystems, &["progression_check"]),
    (Role::AudioSound, &["voice_lines_generate"]),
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
        "dialogue_check" => dialogue_check(ctx, a).await,
        "dialogue_lines" => dialogue_lines(ctx, a).await,
        "voice_lines_generate" => voice_lines_generate(ctx, a).await,
        "progression_check" => progression_check(ctx, a).await,
        other => bail!("unknown narrative tool `{other}`"),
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

async fn dialogue_check(ctx: Arc<Ctx>, a: Value) -> Result<Value> {
    let root = ctx.worktree.clone();
    let r = blocking(move || Ok(narrative::analyze(&root))).await?;
    if r.stories.is_empty() {
        return Ok(json!({"stories": [], "findings": [], "note": format!("no .ink files under Assets/ — write scripts under {}/ (main.ink + one file per scene)", narrative::NARRATIVE_DIR)}));
    }
    let max = a.get("maxFindings").and_then(Value::as_u64).unwrap_or(200) as usize;
    let errors = r.errors();
    let warnings = r.findings.iter().filter(|f| f.severity == narrative::graph::Severity::Warning).count();
    let mut out = json!({
        "stories": r.stories,
        "errors": errors,
        "warnings": warnings,
        "findings": r.findings.iter().take(max).collect::<Vec<_>>(),
        "truncated": r.findings.len() > max,
        "characters": r.characters.iter().map(|c| json!({"name": c.name, "path": c.path, "voiceId": c.voice_id})).collect::<Vec<_>>(),
        "unknownSpeakers": r.unknown_speakers,
        "linesWithoutId": r.lines.iter().filter(|l| l.kind == lines::LineKind::Line && l.id.is_none()).count(),
        "clean": errors == 0 && warnings == 0,
    });
    if a.get("includeGraph").and_then(Value::as_bool).unwrap_or(false) {
        out["graphs"] = json!(r.graphs);
    }
    Ok(out)
}

async fn dialogue_lines(ctx: Arc<Ctx>, a: Value) -> Result<Value> {
    let add = a.get("addIds").and_then(Value::as_bool).unwrap_or(false);
    let mut inserted = vec![];
    let mut manual = vec![];
    if add {
        let c2 = ctx.clone();
        let edit = blocking(move || {
            let files = narrative::ink_files(&c2.worktree);
            let stories = ink::parse_stories(&files);
            let known = characters::known_names(&characters::load(&c2.worktree));
            let sources: BTreeMap<String, String> = files.into_iter().collect();
            let edit = lines::add_missing_ids(&stories, &sources, &known);
            // every changed file must be writable by this role (Assets/_Project/Narrative/** for 2D / UI)
            let mut targets = vec![];
            for (rel, text) in &edit.files {
                let (abs, _) = c2.write_path(rel)?;
                targets.push((abs, text.clone()));
            }
            for (abs, text) in targets {
                std::fs::write(&abs, text).with_context(|| format!("writing {}", abs.display()))?;
            }
            Ok(edit)
        })
        .await?;
        inserted = edit.inserted;
        manual = edit.manual;
    }
    let root = ctx.worktree.clone();
    let r = blocking(move || Ok(narrative::analyze(&root))).await?;
    let mut synced = None;
    if a.get("syncSubtitles").and_then(Value::as_bool).unwrap_or(false) {
        let source = studio_core::l10n::L10nSettings::load(&ctx.worktree).source;
        let (payload, n) = narrative::subtitle_payload(&r.lines, &source);
        if n == 0 {
            bail!("no lines with #id: tags — call dialogue_lines with addIds=true first");
        }
        let res = ctx
            .bridge()
            .call("localization_tables", json!({"action": "import", "data": payload, "createLocales": true, "createCollections": true}), &ctx.bridge_opts(600))
            .await?
            .into_result()?;
        synced = Some(json!({"table": narrative::SUBTITLE_TABLE, "lines": n, "result": res}));
    }
    let speaker = s(&a, "speaker").map(str::to_owned);
    let kind = s(&a, "kind").unwrap_or("all");
    let limit = a.get("limit").and_then(Value::as_u64).unwrap_or(400) as usize;
    let filtered: Vec<&lines::DialogueLine> = r
        .lines
        .iter()
        .filter(|l| speaker.as_deref().is_none_or(|sp| l.speaker.as_deref().is_some_and(|x| x.eq_ignore_ascii_case(sp))))
        .filter(|l| match kind {
            "line" => l.kind == lines::LineKind::Line,
            "choice" => l.kind == lines::LineKind::Choice,
            _ => true,
        })
        .collect();
    Ok(json!({
        "total": filtered.len(),
        "lines": filtered.iter().take(limit).collect::<Vec<_>>(),
        "truncated": filtered.len() > limit,
        "idsInserted": inserted,
        "needManualId": manual.iter().map(|(f, l, t)| json!({"file": f, "line": l, "text": t})).collect::<Vec<_>>(),
        "subtitles": synced,
        "next": if manual.is_empty() { Value::Null } else { json!("Some lines need an id by hand (choices / gathers with diverts): add `#id:<unique>` on a line of its own right above them.") },
    }))
}

async fn voice_lines_generate(ctx: Arc<Ctx>, a: Value) -> Result<Value> {
    let dry = a.get("dryRun").and_then(Value::as_bool).unwrap_or(false);
    let limit = a.get("limit").and_then(Value::as_u64).unwrap_or(25).clamp(1, 100) as usize;
    let filter = voice::VoiceFilter {
        speakers: strings(&a, "speakers"),
        line_ids: strings(&a, "lineIds"),
        limit: Some(limit),
        default_model: s(&a, "model").unwrap_or(studio_media::audiogen::DEFAULT_TTS_MODEL).to_owned(),
        regenerate_unknown: a.get("regenerateUnknown").and_then(Value::as_bool).unwrap_or(false),
    };
    let root = ctx.worktree.clone();
    let plan = blocking(move || {
        let r = narrative::analyze(&root);
        let existing = voice::index_clips(&root);
        Ok(voice::plan(&r.lines, &r.characters, &existing, &filter))
    })
    .await?;
    let summary = voice::summary(&plan);
    if dry || plan.jobs.is_empty() {
        return Ok(json!({"dryRun": dry, "plan": plan, "summary": summary}));
    }
    let key = studio_media::genapi::api_key(studio_media::audiogen::KEY_ENV)?;
    let (out_dir, out_rel) = ctx.staging_dir("voice")?;
    let (raw_dir, _) = ctx.staging_dir("raw/voice")?;
    let mut done = vec![];
    let mut failed = vec![];
    for job in &plan.jobs {
        let (j, k, od, rd) = (job.clone(), key.clone(), out_dir.clone(), raw_dir.clone());
        let res = blocking(move || studio_media::voice_batch::generate(&j.line_id, &j.text, &j.voice_id, Some(&j.model), &rd, &od, &k)).await;
        match res {
            Ok(clip) => {
                let rel = ctx.rel(&clip.wav);
                let prov = voice::provenance(job, &crate::gen::utc_now(), clip.request_id.as_deref(), ctx.role.dir());
                let stem = clip.wav.file_stem().and_then(|x| x.to_str()).unwrap_or(&job.line_id).to_owned();
                std::fs::write(clip.wav.with_file_name(format!("{stem}.provenance.json")), serde_json::to_vec_pretty(&prov)?)?;
                let _ = ctx.db.meta_set(&format!("master-kind:{rel}"), "sfx");
                let (pass, problems) = crate::gate::audio_gate(&clip.report.after, studio_media::audio::AudioKind::Sfx);
                done.push(json!({"lineId": job.line_id, "speaker": job.speaker, "path": rel, "durationS": clip.report.after.duration_s, "lufs": clip.report.after.integrated_lufs, "gateWillPass": pass, "gateProblems": problems}));
            }
            Err(e) => {
                let msg = studio_media::genapi::redact(&format!("{e:#}"), &key);
                failed.push(json!({"lineId": job.line_id, "error": msg}));
                // an auth / quota problem fails every line the same way — stop spending calls
                if msg.contains("401") || msg.contains("quota") || msg.contains("402") {
                    break;
                }
            }
        }
    }
    Ok(json!({
        "generated": done,
        "failed": failed,
        "folder": out_rel,
        "summary": summary,
        "deferred": plan.deferred,
        "next": "Submit each clip with submit_for_review {path, assetId, kind:\"audio\", audioKind:\"sfx\"}. Accepted clips land in Assets/_Project/Audio/<idea>/voice/ with their provenance sidecar, so the next run skips unchanged lines.",
    }))
}

/// `data_table` export result → CSV text (accepts `csv`, a `path` in the worktree, or `rows`).
fn export_to_csv(ctx: &Ctx, v: &Value) -> Result<String> {
    if let Some(c) = v["csv"].as_str() {
        return Ok(c.to_owned());
    }
    if let Some(p) = v["path"].as_str() {
        let (abs, _) = ctx.read_path(p)?;
        return std::fs::read_to_string(&abs).with_context(|| format!("reading {p}"));
    }
    if let Some(rows) = v["rows"].as_array() {
        let mut cols: Vec<String> = vec![];
        for r in rows {
            if let Some(o) = r.as_object() {
                for k in o.keys() {
                    if !cols.contains(k) {
                        cols.push(k.clone());
                    }
                }
            }
        }
        let cell = |x: &Value| -> String {
            let s = match x {
                Value::String(s) => s.clone(),
                Value::Array(a) => a.iter().map(|y| y.as_str().map(str::to_owned).unwrap_or_else(|| y.to_string())).collect::<Vec<_>>().join(";"),
                Value::Null => String::new(),
                other => other.to_string(),
            };
            format!("\"{}\"", s.replace('"', "\"\""))
        };
        let mut out = cols.join(",") + "\n";
        for r in rows {
            out.push_str(&cols.iter().map(|c| cell(&r[c])).collect::<Vec<_>>().join(","));
            out.push('\n');
        }
        return Ok(out);
    }
    bail!("data_table export returned neither csv, path nor rows")
}

async fn progression_check(ctx: Arc<Ctx>, a: Value) -> Result<Value> {
    let rel = s(&a, "path").unwrap_or(progression::MODEL_FILE).to_owned();
    let (abs, rel) = ctx.read_path(&rel)?;
    if !abs.is_file() {
        let mut out = json!({"exists": false, "path": rel, "note": format!("{rel} does not exist yet — create it (areas, connections/gates, items, abilities, flags, quests); see the template")});
        if a.get("template").and_then(Value::as_bool).unwrap_or(true) {
            out["template"] = json!(progression::TEMPLATE);
        }
        return Ok(out);
    }
    let text = std::fs::read_to_string(&abs).with_context(|| format!("reading {rel}"))?;
    let mut model = progression::Model::parse(&text)?;
    let mut imported = None;
    if let Some(ty) = s(&a, "importQuestsType") {
        match ctx.bridge().call("data_table", json!({"action": "export", "type": ty}), &ctx.bridge_opts(300)).await.and_then(|r| r.into_result()) {
            Ok(v) => {
                let csv = export_to_csv(&ctx, &v)?;
                imported = Some(json!({"type": ty, "quests": progression::merge_quest_csv(&mut model, &csv)?}));
            }
            Err(e) => imported = Some(json!({"type": ty, "error": format!("data_table export unavailable: {e:#}")})),
        }
    }
    let r = blocking(move || Ok(progression::analyze(&model))).await?;
    let errors = r.findings.iter().filter(|f| f.severity == narrative::graph::Severity::Error).count();
    let mut out = json!({
        "path": rel,
        "goal": r.goal,
        "goalReachable": r.goal_reachable,
        "errors": errors,
        "findings": r.findings,
        "criticalPath": r.critical_path,
        "abilityOrder": r.ability_order,
        "imported": imported,
        "clean": errors == 0 && !r.findings.iter().any(|f| f.severity == narrative::graph::Severity::Warning),
    });
    if a.get("includeGraph").and_then(Value::as_bool).unwrap_or(false) {
        out["graph"] = json!(r.graph);
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn ctx(root: &std::path::Path, role: Role) -> Arc<Ctx> {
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
    async fn check_lines_and_ids_on_a_real_tree() {
        let d = tempfile::tempdir().unwrap();
        let n = d.path().join(narrative::NARRATIVE_DIR);
        std::fs::create_dir_all(&n).unwrap();
        std::fs::write(n.join("main.ink"), "-> a\n=== a ===\nHi. #speaker:Ann\nBye. -> nowhere\n").unwrap();
        let c = ctx(d.path(), Role::UiDesign2d);
        let r = dialogue_check(c.clone(), json!({})).await.unwrap();
        assert_eq!(r["errors"], 1, "{r:#}");
        assert_eq!(r["linesWithoutId"], 2);
        let l = dialogue_lines(c.clone(), json!({"addIds": true, "kind": "line"})).await.unwrap();
        assert_eq!(l["idsInserted"].as_array().unwrap().len(), 2, "{l:#}");
        assert!(l["lines"].as_array().unwrap().iter().all(|x| x["id"].is_string()));
        let text = std::fs::read_to_string(n.join("main.ink")).unwrap();
        assert!(text.contains("#id:a_"), "{text}");
        // the audio role can plan voices (no key needed for a dry run) but may not edit scripts
        let audio = ctx(d.path(), Role::AudioSound);
        let p = voice_lines_generate(audio.clone(), json!({"dryRun": true})).await.unwrap();
        assert_eq!(p["plan"]["missingVoice"]["Ann"], 1, "{p:#}");
        std::fs::write(n.join("main.ink"), "Hey. #speaker:Ann\n-> END\n").unwrap();
        assert!(dialogue_lines(audio, json!({"addIds": true})).await.is_err(), "audio-sound can't write ink files");
    }

    #[tokio::test]
    async fn progression_check_reads_the_model() {
        let d = tempfile::tempdir().unwrap();
        let c = ctx(d.path(), Role::UnitySystems);
        let r = progression_check(c.clone(), json!({})).await.unwrap();
        assert_eq!(r["exists"], false);
        assert!(r["template"].as_str().unwrap().contains("[[quests]]"));
        assert!(progression::create_template(d.path()).unwrap());
        let r = progression_check(c, json!({"includeGraph": true})).await.unwrap();
        assert_eq!(r["goalReachable"], true, "{r:#}");
        assert_eq!(r["clean"], true);
        assert!(r["graph"]["nodes"].as_array().unwrap().len() > 3);
    }

    #[test]
    fn data_table_rows_become_csv() {
        let d = tempfile::tempdir().unwrap();
        let c = ctx(d.path(), Role::UnitySystems);
        let csv = export_to_csv(&c, &json!({"rows": [{"id": "q1", "requires": ["quest:q0", "item:key"], "main": true}]})).unwrap();
        let mut m = progression::Model::default();
        assert_eq!(progression::merge_quest_csv(&mut m, &csv).unwrap(), 1);
        assert_eq!(m.quests[0].requires, vec!["quest:q0", "item:key"]);
        assert!(m.quests[0].main);
        assert!(export_to_csv(&c, &json!({})).is_err());
    }
}
