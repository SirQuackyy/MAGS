//! Studio-level actions for agents — the same things the app's tabs show or start, so agents
//! can use the studio themselves (docs/agent-tool-parity.md lists every app action):
//!
//! * read-only: `studio_status`, `usage_report`, `perf_history`, `playtest_list`, `gdd_sections`,
//!   `scene_merge_status`, `jam_status`, `doctor_quick`, `publish_plan` (dry run),
//!   `game_ci_preview` (nothing written);
//! * queued (the engine runs them when the autopilot or the user runs the backlog item):
//!   `backlog` add, `studio_job` (replays, golden runs, soak, builds, translations, devlogs, …),
//!   `knowledge_remember`.
//!
//! Human-only actions (publishing, merges, GitHub writes, settings, installs, accepting
//! reviews/baselines/translations) have no tool here on purpose.
//!
//! Wiring (tools.rs): `list(role)` appends [`list`]; `dispatch` routes names for which
//! [`handles`] is true. Role allowlists live in `studio-core/src/roles.rs`.

use crate::Ctx;
use anyhow::{bail, Context, Result};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use studio_core::agent_jobs::{AgentJob, JobKind};
use studio_core::db::BacklogStatus;
use studio_core::Role;

pub struct ActTool {
    pub name: &'static str,
    pub description: &'static str,
    pub schema: fn() -> Value,
}

fn obj(props: Value, required: &[&str]) -> Value {
    json!({"type": "object", "properties": props, "required": required, "additionalProperties": false})
}

fn job_kinds() -> Value {
    json!(JobKind::ALL.iter().map(|k| k.id()).collect::<Vec<_>>())
}

pub const TOOLS: &[ActTool] = &[
    ActTool {
        name: "studio_status",
        description: "What the studio is doing right now (read-only): features in flight with their gate state and task counts, the backlog (counts + next queued items), pending Tier-2 reviews, today's token use and the Codex rate-limit windows, recent performance/build-size regression alerts, scene-merge conflicts waiting for the user and the active game jam. Call it before planning so you don't duplicate queued work.",
        schema: || obj(json!({"sections": {"type":"array","items":{"type":"string","enum":["ideas","backlog","review","usage","limits","perf","merges","jam"]}, "description":"default: all"}}), &[]),
    },
    ActTool {
        name: "usage_report",
        description: "Token usage per feature, per agent role and the most expensive tasks (read-only, same data as the Usage tab) for the last 24 h, 7 days or all time.",
        schema: || obj(json!({"window": {"type":"string","enum":["24h","7d","all"]}, "top": {"type":"integer","minimum":1,"maximum":50}}), &[]),
    },
    ActTool {
        name: "perf_history",
        description: "Performance history (read-only, Performance tab): profiler-gate runs per scene (p50/p95/p99 frame ms, GC alloc, draw calls, pass/fail) and player builds per target (size, duration, ok), newest first, plus recent regression alerts (> 10 % worse than the median of the last 5 runs).",
        schema: || obj(json!({"limit": {"type":"integer","minimum":1,"maximum":50,"description":"runs per scene/target (default 10)"}}), &[]),
    },
    ActTool {
        name: "backlog",
        description: "The studio backlog (Backlog tab). action=list: items with status, labels and priority. action=add: queue a new item — kind `feature` (full blueprint flow, the user approves it), `quick` (Quick Edit: one small code change, reviewed as a diff) or `bug` (feature flow, labelled bug). Items run when the autopilot or the user starts them; they never bypass the human gates. Use it for work outside your current task instead of doing it now. For studio jobs use studio_job; for tests use tests_generate.",
        schema: || obj(json!({
            "action": {"type":"string","enum":["list","add"]},
            "kind": {"type":"string","enum":["feature","quick","bug"]},
            "prompt": {"type":"string","description":"what to do, written for the agent that will do it (≤ 4000 chars)"},
            "labels": {"type":"array","items":{"type":"string"},"maxItems":5},
            "priority": {"type":"integer","minimum":1,"maximum":9,"description":"1 = most important (default 5)"},
            "status": {"type":"string","enum":["queued","running","done","failed","skipped"],"description":"list filter"},
            "limit": {"type":"integer","minimum":1,"maximum":100}
        }), &["action"]),
    },
    ActTool {
        name: "studio_job",
        description: "Queue a studio job — the same work the app's buttons start — as a backlog item the studio runs when the autopilot or the user starts it: playtest-replay-all, playtest-regression {name}, ai-playtest {goal}, l10n-translate, l10n-pseudo, golden-run, soak {mode random|idle|replay|ai, minutes ≤ 60, replay?, scene?}, devlog-draft {tone casual|technical|patch-notes, audience players|developers, length short|medium|long, focus?, quick?}, gdd-check, conventions-distill, build {target windows64|macos|linux64|android|ios|webgl, development}, tutorial-test-ai. Results land where the matching tab shows them (bugs in the backlog, reviews in the queue, drafts in Docs/). Each job lists which roles may queue it; an identical queued job is not added twice. Human-only actions (publishing, accepting baselines/translations) are never jobs.",
        schema: || obj(json!({
            "kind": {"type":"string","enum": job_kinds()},
            "args": {"type":"object","description":"job arguments (see description)"},
            "note": {"type":"string","description":"why — shown to the user with the item"},
            "priority": {"type":"integer","minimum":1,"maximum":9}
        }), &["kind"]),
    },
    ActTool {
        name: "knowledge_remember",
        description: "Record a project decision in the decision log (Docs/decisions/NNNN-*.md, Knowledge tab) — queued as a `remember:` backlog item the studio writes and commits when it runs. Use it for choices future agents must respect (\"enemies never respawn in cleared rooms\"); use memory_append for your own role's conventions.",
        schema: || obj(json!({"text": {"type":"string","description":"the decision in one or two sentences (≤ 800 chars)"}}), &["text"]),
    },
    ActTool {
        name: "playtest_list",
        description: "Recorded playtests under Tests/Replays (read-only, Playtests tab): name, duration, scene, errors seen, screenshots, whether an expect.json exists. Use the names with unity_input_replay, studio_job playtest-regression / soak {mode replay}.",
        schema: || obj(json!({"limit": {"type":"integer","minimum":1,"maximum":200}}), &[]),
    },
    ActTool {
        name: "gdd_sections",
        description: "Docs/GDD.md sections (read-only, Design doc tab): id, title, which features/backlog items link to it and whether it is marked possibly stale. With `id`: that section's full text. Name the sections a blueprint implements in its gddSections.",
        schema: || obj(json!({"id": {"type":"string"}, "maxChars": {"type":"integer","minimum":200,"maximum":20000}}), &[]),
    },
    ActTool {
        name: "scene_merge_status",
        description: "Unity scene/prefab merges waiting for the user's conflict choices (read-only): branch, files, age and whether the session went stale. You cannot resolve them — tell the user to open the scene-merge banner; do not edit the conflicting files meanwhile.",
        schema: || obj(json!({}), &[]),
    },
    ActTool {
        name: "jam_status",
        description: "The active game jam (read-only, Jam tab): theme, constraints, platforms, time left, milestone schedule with the current milestone. Plan jam work by the next milestone's deadline.",
        schema: || obj(json!({}), &[]),
    },
    ActTool {
        name: "doctor_quick",
        description: "Offline health checks (a subset of the Doctor): project initialized + bundle committed, Unity bridge installed/online/version match (ping when online), git + git-lfs, free disk space. PASS/WARN/FAIL each with a fix hint. Use it when tools fail mysteriously before retrying.",
        schema: || obj(json!({}), &[]),
    },
    ActTool {
        name: "publish_plan",
        description: "Dry run of a release (Ship tab, network-free, nothing uploaded or written): which build folders would go to which itch.io channels / Steam depots, file counts and sizes, the commands, warnings, and draft release notes from the features merged since the last publish. Publishing itself is human-only — report the plan and let the user publish.",
        schema: || obj(json!({
            "targets": {"type":"array","items":{"type":"string","enum":["windows64","macos","linux64","android","ios","webgl"]},"description":"default: every target that has a build"},
            "itch": {"type":"boolean"}, "steam": {"type":"boolean"},
            "version": {"type":"string"}
        }), &[]),
    },
    ActTool {
        name: "game_ci_preview",
        description: "Preview the GameCI GitHub Actions workflows the Game CI tab would write (read-only): file paths and contents, which differ from the repo, required GitHub secrets (names only) and warnings. Committing workflows and setting secrets are human-only.",
        schema: || obj(json!({"maxChars": {"type":"integer","minimum":500,"maximum":40000,"description":"per-file content cap (default 6000)"}}), &[]),
    },
];

/// Intended roles (must match `Role::tools()` in studio-core; checked in tests).
#[cfg_attr(not(test), allow(dead_code))]
pub const ROLE_TOOLS: &[(Role, &[&str])] = &[
    (Role::Orchestrator, &["studio_status", "usage_report", "backlog", "studio_job", "jam_status", "doctor_quick", "scene_merge_status", "playtest_list", "gdd_sections", "knowledge_remember", "perf_history", "publish_plan", "game_ci_preview"]),
    (Role::IdeationGeneralist, &["studio_status", "backlog", "studio_job", "jam_status", "playtest_list", "gdd_sections", "knowledge_remember"]),
    (Role::UnitySystems, &["studio_status", "backlog", "studio_job", "doctor_quick", "scene_merge_status", "playtest_list", "gdd_sections", "perf_history", "game_ci_preview"]),
    (Role::Modeling3d, &["perf_history"]),
    (Role::UiDesign2d, &["studio_job", "gdd_sections"]),
    (Role::QaTelemetry, &["studio_status", "usage_report", "backlog", "studio_job", "doctor_quick", "playtest_list", "gdd_sections", "perf_history", "publish_plan", "game_ci_preview"]),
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
        "studio_status" => studio_status(&ctx, &a).await,
        "usage_report" => usage_report(&ctx, &a),
        "perf_history" => perf_history(&ctx, &a),
        "backlog" => backlog(&ctx, &a),
        "studio_job" => studio_job(&ctx, &a),
        "knowledge_remember" => knowledge_remember(&ctx, &a),
        "playtest_list" => playtest_list(&ctx, &a),
        "gdd_sections" => gdd_sections(&ctx, &a),
        "scene_merge_status" => scene_merge_status(&ctx),
        "jam_status" => jam_status(&ctx),
        "doctor_quick" => doctor_quick(&ctx).await,
        "publish_plan" => tokio::task::spawn_blocking(move || publish_plan(&ctx, &a)).await?,
        "game_ci_preview" => game_ci_preview(&ctx, &a),
        other => bail!("unknown studio action `{other}`"),
    }
}

fn s<'a>(a: &'a Value, k: &str) -> Option<&'a str> {
    a.get(k).and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty())
}

fn first_line(p: &str) -> String {
    p.lines().find(|l| !l.trim().is_empty()).unwrap_or_default().chars().take(140).collect()
}

fn status_label(s: BacklogStatus) -> &'static str {
    match s {
        BacklogStatus::Queued => "queued",
        BacklogStatus::Running => "running",
        BacklogStatus::Done => "done",
        BacklogStatus::Failed => "failed",
        BacklogStatus::Skipped => "skipped",
    }
}

// ------------------------------------------------------------------ read-only

async fn studio_status(ctx: &Ctx, a: &Value) -> Result<Value> {
    let want: Vec<String> = a.get("sections").and_then(Value::as_array).map(|v| v.iter().filter_map(|x| x.as_str().map(str::to_owned)).collect()).unwrap_or_default();
    let on = |k: &str| want.is_empty() || want.iter().any(|w| w == k);
    let mut out = json!({});
    if on("ideas") {
        let mut ideas = ctx.db.ideas()?;
        ideas.sort_by_key(|i| std::cmp::Reverse(i.created_ms));
        let mut v = vec![];
        for i in ideas.iter().take(12) {
            let tasks = ctx.db.tasks(&i.id).unwrap_or_default();
            let mut counts = std::collections::BTreeMap::<String, usize>::new();
            for (t, _, _) in &tasks {
                *counts.entry(serde_json::to_value(t.status).ok().and_then(|x| x.as_str().map(str::to_owned)).unwrap_or_default()).or_default() += 1;
            }
            let title = i.blueprint.as_ref().map(|b| b.title.clone()).unwrap_or_else(|| i.title.clone());
            v.push(json!({"id": i.id, "title": title, "kind": i.kind, "gate": i.gate, "tasks": counts}));
        }
        out["ideas"] = json!(v);
    }
    if on("backlog") {
        let items = ctx.db.backlog_items()?;
        let mut counts = std::collections::BTreeMap::<&str, usize>::new();
        for i in &items {
            *counts.entry(status_label(i.status)).or_default() += 1;
        }
        let next: Vec<Value> = items.iter().filter(|i| i.status == BacklogStatus::Queued).take(8).map(|i| json!({"id": i.id, "item": first_line(&i.prompt), "labels": i.labels, "priority": i.priority})).collect();
        out["backlog"] = json!({"counts": counts, "next": next});
    }
    if on("review") {
        let pending = ctx.db.review_items(Some(studio_core::db::ReviewStatus::Pending))?;
        let mut by_kind = std::collections::BTreeMap::<String, usize>::new();
        for r in &pending {
            *by_kind.entry(serde_json::to_value(r.kind).ok().and_then(|x| x.as_str().map(str::to_owned)).unwrap_or_default()).or_default() += 1;
        }
        out["review"] = json!({"pending": pending.len(), "byKind": by_kind});
    }
    if on("usage") {
        let day = now_ms() - 24 * 3600 * 1000;
        let u = studio_core::usage::summary(&ctx.db, Some(day), 3)?;
        out["usage24h"] = json!({"overall": u.overall, "threads": u.threads, "topFeatures": u.by_feature.iter().take(3).collect::<Vec<_>>()});
    }
    if on("limits") {
        out["rateLimits"] = match studio_core::usage::load_rate_limits(&ctx.db) {
            Some(r) => json!(studio_core::usage::windows(&r.snapshot, now_ms() / 1000).into_iter().map(|(w, pct, reset)| json!({"window": w, "usedPercent": pct, "resets": reset})).collect::<Vec<_>>()),
            None => json!([]),
        };
    }
    if on("perf") {
        out["perfAlerts"] = json!(studio_core::perf::recent_alerts(&ctx.db, 5).unwrap_or_default().into_iter().map(|(at, msg)| json!({"atMs": at, "alert": msg})).collect::<Vec<_>>());
    }
    if on("merges") {
        out["sceneMerges"] = json!(studio_core::yaml_merge::git::list_sessions(&ctx.project).unwrap_or_default().len());
    }
    if on("jam") {
        out["jam"] = jam_summary(ctx).unwrap_or(Value::Null);
    }
    Ok(out)
}

fn now_ms() -> i64 {
    studio_core::db::now_ms()
}

fn usage_report(ctx: &Ctx, a: &Value) -> Result<Value> {
    let since = match s(a, "window").unwrap_or("7d") {
        "24h" => Some(now_ms() - 24 * 3600 * 1000),
        "7d" => Some(now_ms() - 7 * 24 * 3600 * 1000),
        _ => None,
    };
    let top = a.get("top").and_then(Value::as_u64).unwrap_or(10).clamp(1, 50) as usize;
    Ok(serde_json::to_value(studio_core::usage::summary(&ctx.db, since, top)?)?)
}

fn perf_history(ctx: &Ctx, a: &Value) -> Result<Value> {
    let limit = a.get("limit").and_then(Value::as_u64).unwrap_or(10).clamp(1, 50) as usize;
    let runs = studio_core::perf::perf_history(&ctx.db, limit)?;
    let builds = studio_core::perf::build_history(&ctx.db, limit)?;
    Ok(json!({
        "profilerRuns": runs.into_iter().map(|(scene, r)| json!({"scene": scene, "runs": r})).collect::<Vec<_>>(),
        "builds": builds.into_iter().map(|(target, r)| json!({"target": target, "builds": r})).collect::<Vec<_>>(),
        "alerts": studio_core::perf::recent_alerts(&ctx.db, 10).unwrap_or_default().into_iter().map(|(at, msg)| json!({"atMs": at, "alert": msg})).collect::<Vec<_>>(),
    }))
}

fn playtest_list(ctx: &Ctx, a: &Value) -> Result<Value> {
    let limit = a.get("limit").and_then(Value::as_u64).unwrap_or(50).clamp(1, 200) as usize;
    let list = studio_core::playtest::list(&ctx.project);
    let n = list.len();
    Ok(json!({"count": n, "playtests": list.into_iter().take(limit).collect::<Vec<_>>()}))
}

fn gdd_sections(ctx: &Ctx, a: &Value) -> Result<Value> {
    use studio_core::gdd;
    let doc = gdd::load(&ctx.project);
    let max = a.get("maxChars").and_then(Value::as_u64).unwrap_or(6000).clamp(200, 20000) as usize;
    if let Some(id) = s(a, "id") {
        let text = doc.full_text(&gdd::normalize_id(id)).with_context(|| format!("no GDD section `{id}` (gdd_sections without id lists them)"))?;
        let clipped: String = text.chars().take(max).collect();
        return Ok(json!({"id": id, "text": clipped, "truncated": clipped.len() < text.len()}));
    }
    let stale = gdd::stale(&ctx.db).unwrap_or_default();
    let links = gdd::links(&ctx.db).unwrap_or_default();
    let ids = doc.ids();
    let sections: Vec<Value> = ids
        .iter()
        .filter_map(|id| doc.section(id).map(|sec| (id, sec)))
        .map(|(id, sec)| {
            let linked: Vec<Value> = links.iter().filter(|l| &l.section_id == id).map(|l| json!({"kind": l.kind, "target": l.target})).collect();
            json!({"id": id, "title": sec.title, "stale": stale.get(id).map(|(_, why)| why.clone()), "links": linked})
        })
        .collect();
    let exists = gdd::gdd_path(&ctx.project).is_file();
    Ok(json!({"exists": exists, "sections": sections}))
}

fn scene_merge_status(ctx: &Ctx) -> Result<Value> {
    let sessions = studio_core::yaml_merge::git::list_sessions(&ctx.project).unwrap_or_default();
    let v: Vec<Value> = sessions
        .iter()
        .map(|x| json!({"id": x.id, "branch": x.branch, "files": x.files.iter().map(|f| f.path.clone()).collect::<Vec<_>>(), "createdMs": x.created_ms, "stale": studio_core::yaml_merge::git::is_stale(x)}))
        .collect();
    Ok(json!({"waitingForUser": v.len(), "sessions": v, "note": "Only the user resolves these (scene-merge banner in the studio)."}))
}

fn jam_summary(ctx: &Ctx) -> Option<Value> {
    let raw = ctx.db.meta_get("jam:current").ok().flatten()?;
    let st: studio_core::jam::JamState = serde_json::from_str(&raw).ok()?;
    let now = now_ms();
    let sched = studio_core::jam::schedule(&st, now);
    let cur = studio_core::jam::current_milestone(&sched);
    let end = st.deadline(100);
    Some(json!({
        "theme": st.settings.theme,
        "constraints": st.settings.constraints,
        "platforms": st.settings.platforms,
        "hoursLeft": ((end - now).max(0) as f64 / 3_600_000.0 * 10.0).round() / 10.0,
        "milestones": sched.iter().map(|m| json!({"name": m.name, "deadlineMs": m.deadline_ms, "passed": m.passed})).collect::<Vec<_>>(),
        "current": sched.get(cur).map(|m| m.name.clone()),
    }))
}

fn jam_status(ctx: &Ctx) -> Result<Value> {
    Ok(jam_summary(ctx).map(|j| json!({"active": true, "jam": j})).unwrap_or_else(|| json!({"active": false})))
}

async fn doctor_quick(ctx: &Ctx) -> Result<Value> {
    use studio_core::doctor;
    let root = ctx.project.clone();
    let project = doctor::check_project(Some(&root));
    let bridge = doctor::check_unity_bridge(Some(root.clone()), None).await;
    let git = doctor::check_git(None).await;
    let disk = doctor::check_disk(root).await;
    let checks = [("project", project), ("unity bridge", bridge), ("git", git), ("disk", disk)];
    Ok(json!({"checks": checks.iter().map(|(name, o)| json!({"check": name, "status": o.status, "detail": o.detail, "fix": o.fix})).collect::<Vec<_>>()}))
}

fn build_root(ctx: &Ctx) -> PathBuf {
    let dir = ctx.project.join(&ctx.cfg.unity.build_output_dir);
    use studio_core::build_targets::BuildTarget;
    match dir.file_name().map(|n| n.to_string_lossy().into_owned()) {
        Some(n) if BuildTarget::ALL.iter().any(|t| t.folder_name().eq_ignore_ascii_case(&n)) => dir.parent().map(Path::to_path_buf).unwrap_or(dir),
        _ => dir,
    }
}

fn publish_plan(ctx: &Ctx, a: &Value) -> Result<Value> {
    use studio_core::build_targets::BuildTarget;
    use studio_core::publish::{self, MergedFeature, PublishRequest};
    let ship = studio_core::project_settings::ShipSettings::load(&ctx.project)?;
    let root = build_root(ctx);
    let targets: Vec<BuildTarget> = match a.get("targets").and_then(Value::as_array) {
        Some(v) => v.iter().filter_map(|x| x.as_str().and_then(BuildTarget::parse)).collect(),
        None => BuildTarget::ALL.into_iter().filter(|t| root.join(t.folder_name()).is_dir()).collect(),
    };
    let version = s(a, "version").map(str::to_owned).or_else(|| Some(ship.publish.version.trim().to_owned()).filter(|v| !v.is_empty())).or_else(|| publish::player_version(&ctx.project)).unwrap_or_else(|| "0.1.0".into());
    let since = ctx.db.meta_get("publish-last").ok().flatten().and_then(|v| serde_json::from_str::<Value>(&v).ok()).and_then(|v| v["at"].as_i64()).unwrap_or(0);
    let mut feats = vec![];
    for (k, v) in ctx.db.meta_prefixed("main-merge:")? {
        let v: Value = serde_json::from_str(&v).unwrap_or_default();
        let at = v["at"].as_i64().unwrap_or(0);
        if at > since {
            let idea = k.trim_start_matches("main-merge:").to_owned();
            let title = v["title"].as_str().map(str::to_owned).unwrap_or_else(|| idea.clone());
            feats.push(MergedFeature { idea, title, commit: v["commit"].as_str().unwrap_or_default().to_owned(), at_ms: at });
        }
    }
    feats.sort_by_key(|f| f.at_ms);
    let date = jiff::Timestamp::now().to_zoned_datetime(jiff::tz::TimeZone::system()).strftime("%Y-%m-%d").to_string();
    let notes = publish::release_notes(&version, &date, &feats);
    let itch = a.get("itch").and_then(Value::as_bool).unwrap_or(true);
    let steam = a.get("steam").and_then(Value::as_bool).unwrap_or(false);
    // Steam build scripts are rendered into a throwaway folder: a dry run writes nothing in the project.
    let staging = tempfile::tempdir()?;
    let req = PublishRequest { itch, steam, targets, version, notes };
    let plan = publish::make_plan(&ship.publish, &root, staging.path(), &req, None)?;
    let mut v = serde_json::to_value(&plan)?;
    v["humanOnly"] = json!("This is a dry run. Publishing needs the user's explicit confirmation in the Ship tab.");
    Ok(v)
}

fn game_ci_preview(ctx: &Ctx, a: &Value) -> Result<Value> {
    use studio_core::game_ci::{self, GameCiSettings, GenInput};
    let max = a.get("maxChars").and_then(Value::as_u64).unwrap_or(6000).clamp(500, 40000) as usize;
    let settings = GameCiSettings::load(&ctx.project);
    let ship = studio_core::project_settings::ShipSettings::load(&ctx.project).unwrap_or_default();
    if settings.build_targets().is_empty() {
        return Ok(json!({"configured": false, "message": "Game CI is not set up yet: the user picks the build targets in the Game CI tab. Suggest it if the project needs CI."}));
    }
    let facts = game_ci::detect(&ctx.project, &settings.project_path);
    let g = game_ci::generate(&GenInput { settings: &settings, facts: &facts, itch: &ship.publish.itch, android_app_bundle: ship.build.android.app_bundle, butler: None })?;
    let changed = game_ci::changed_files(&ctx.project, &g);
    let files: Vec<Value> = g
        .files
        .iter()
        .map(|f| {
            let c: String = f.content.chars().take(max).collect();
            json!({"path": f.path, "changed": changed.contains(&f.path), "content": c, "truncated": c.len() < f.content.len()})
        })
        .collect();
    Ok(json!({"files": files, "secrets": g.secrets, "warnings": g.warnings, "targets": g.targets, "humanOnly": "Writing/committing workflows and setting GitHub secrets are done by the user in the Game CI tab."}))
}

// ------------------------------------------------------------------ queued

/// Most open items one role may have queued (keeps a looping agent from flooding the backlog).
const MAX_QUEUED_PER_ROLE: usize = 15;

fn role_label(r: Role) -> String {
    format!("from:{}", r.dir())
}

fn queued_by(ctx: &Ctx) -> Result<usize> {
    let me = role_label(ctx.role);
    Ok(ctx.db.backlog_items()?.iter().filter(|i| i.status == BacklogStatus::Queued && i.labels.contains(&me)).count())
}

fn check_quota(ctx: &Ctx) -> Result<()> {
    if queued_by(ctx)? >= MAX_QUEUED_PER_ROLE {
        bail!("the {} role already has {MAX_QUEUED_PER_ROLE} queued backlog items — wait for some to run (studio_status shows them)", ctx.role);
    }
    Ok(())
}

fn clean_labels(a: &Value) -> Vec<String> {
    a.get("labels")
        .and_then(Value::as_array)
        .map(|v| {
            v.iter()
                .filter_map(Value::as_str)
                .map(|l| l.trim().to_ascii_lowercase())
                .filter(|l| !l.is_empty() && l.len() <= 32 && l.chars().all(|c| c.is_ascii_alphanumeric() || "-_:.".contains(c)))
                .filter(|l| !l.starts_with("from:") && l != "agent" && l != "studio-job")
                .take(5)
                .collect()
        })
        .unwrap_or_default()
}

/// First-line markers the engine treats specially — agents use the dedicated tools for them.
const RESERVED_PREFIXES: &[&str] = &["studio-job:", "tests-generate:", "deps-update:", "remember:", "/remember", "quick:"];

fn backlog(ctx: &Ctx, a: &Value) -> Result<Value> {
    match s(a, "action").unwrap_or("list") {
        "list" => {
            let filter = s(a, "status");
            let limit = a.get("limit").and_then(Value::as_u64).unwrap_or(30).clamp(1, 100) as usize;
            let items: Vec<Value> = ctx
                .db
                .backlog_items()?
                .into_iter()
                .filter(|i| filter.is_none_or(|f| status_label(i.status) == f))
                .take(limit)
                .map(|i| json!({"id": i.id, "status": status_label(i.status), "item": first_line(&i.prompt), "labels": i.labels, "priority": i.priority, "idea": i.idea_id, "note": i.note}))
                .collect();
            Ok(json!({"items": items}))
        }
        "add" => {
            let prompt = s(a, "prompt").context("`prompt` is required")?;
            if prompt.chars().count() > 4000 {
                bail!("`prompt` is limited to 4000 characters");
            }
            let lower = prompt.to_ascii_lowercase();
            if RESERVED_PREFIXES.iter().any(|p| lower.starts_with(p)) {
                bail!("use kind `quick`, studio_job, tests_generate or knowledge_remember instead of writing the marker yourself");
            }
            check_quota(ctx)?;
            let kind = s(a, "kind").unwrap_or("feature");
            let mut labels = vec!["agent".to_string(), role_label(ctx.role)];
            let text = match kind {
                "feature" => prompt.to_owned(),
                "quick" => format!("quick: {prompt}"),
                "bug" => {
                    labels.push("bug".into());
                    prompt.to_owned()
                }
                other => bail!("unknown kind `{other}` (feature | quick | bug)"),
            };
            labels.extend(clean_labels(a));
            labels.dedup();
            let priority = a.get("priority").and_then(Value::as_i64).unwrap_or(5).clamp(1, 9);
            let id = ctx.db.backlog_add(&text, &labels, &[], priority)?;
            Ok(json!({"queued": true, "backlogId": id, "kind": kind, "message": "Queued. It runs when the autopilot or the user starts it, through the normal gates."}))
        }
        other => bail!("unknown action `{other}` (list | add)"),
    }
}

fn studio_job(ctx: &Ctx, a: &Value) -> Result<Value> {
    let kind_s = s(a, "kind").context("`kind` is required")?;
    let kind = JobKind::parse(kind_s).with_context(|| format!("unknown job `{kind_s}` — one of {}", job_kinds()))?;
    if !kind.roles().contains(&ctx.role) {
        let who: Vec<&str> = kind.roles().iter().map(|r| r.dir()).collect();
        bail!("the {} role may not queue `{}` (roles: {})", ctx.role, kind.id(), who.join(", "));
    }
    let job = AgentJob::new(kind, a.get("args").cloned().unwrap_or(Value::Null))?;
    let marker = job.marker();
    if let Some(existing) = ctx.db.backlog_items()?.into_iter().find(|i| !i.status.is_terminal() && i.prompt.lines().next() == Some(marker.as_str())) {
        return Ok(json!({"queued": false, "backlogId": existing.id, "message": "An identical job is already queued or running."}));
    }
    check_quota(ctx)?;
    let prompt = job.backlog_prompt(ctx.role, s(a, "note"));
    let priority = a.get("priority").and_then(Value::as_i64).unwrap_or(5).clamp(1, 9);
    let id = ctx.db.backlog_add(&prompt, &["studio-job".to_string(), "agent".to_string(), role_label(ctx.role)], &[], priority)?;
    Ok(json!({"queued": true, "backlogId": id, "job": kind.id(), "what": kind.describe(), "message": "Queued; the studio runs it when the autopilot or the user starts the backlog item."}))
}

fn knowledge_remember(ctx: &Ctx, a: &Value) -> Result<Value> {
    let text = s(a, "text").context("`text` is required")?;
    if text.chars().count() > 800 {
        bail!("keep decisions short (≤ 800 characters)");
    }
    check_quota(ctx)?;
    let one_line = text.replace(['\r', '\n'], " ");
    let id = ctx.db.backlog_add(&format!("remember: {one_line}"), &["decision".to_string(), "agent".to_string(), role_label(ctx.role)], &[], 3)?;
    Ok(json!({"queued": true, "backlogId": id, "message": "Queued for the decision log (Docs/decisions); it is written when the item runs."}))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ctx(root: &Path, role: Role) -> Arc<Ctx> {
        std::fs::create_dir_all(root.join(".gamedev-studio")).unwrap();
        let args = crate::Args { project: root.to_path_buf(), worktree: Some(PathBuf::from(root)), role: role.dir().into(), idea: None, persona: None };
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
        for t in TOOLS {
            assert_eq!((t.schema)()["type"], "object", "{}", t.name);
            assert!(ROLE_TOOLS.iter().any(|(_, v)| v.contains(&t.name)), "{} has no role", t.name);
        }
    }

    #[tokio::test]
    async fn backlog_jobs_and_quota() {
        let tmp = tempfile::tempdir().unwrap();
        let qa = ctx(tmp.path(), Role::QaTelemetry);
        let r = dispatch(qa.clone(), "studio_job", json!({"kind": "soak", "args": {"mode": "random", "minutes": 20}, "note": "leak?"})).await.unwrap();
        assert_eq!(r["queued"], true);
        let again = dispatch(qa.clone(), "studio_job", json!({"kind": "soak", "args": {"mode": "random", "minutes": 20}})).await.unwrap();
        assert_eq!(again["queued"], false, "identical job not queued twice");
        let item = qa.db.backlog_items().unwrap().into_iter().next().unwrap();
        assert!(studio_core::agent_jobs::parse_marker(&item.prompt).unwrap().is_ok());
        assert!(item.labels.contains(&"from:qa-telemetry".to_string()));
        // per-kind role check + bounded arguments
        assert!(dispatch(qa.clone(), "studio_job", json!({"kind": "conventions-distill"})).await.is_err());
        assert!(dispatch(qa.clone(), "studio_job", json!({"kind": "soak", "args": {"minutes": 500}})).await.is_err());
        assert!(dispatch(qa.clone(), "studio_job", json!({"kind": "publish"})).await.is_err());
        // backlog add: kinds, reserved markers, labels
        let b = dispatch(qa.clone(), "backlog", json!({"action": "add", "kind": "bug", "prompt": "Player falls through the bridge in level 2", "labels": ["Level2", "from:orchestrator", "bad label!"]})).await.unwrap();
        assert_eq!(b["queued"], true);
        let bug = qa.db.backlog_item(b["backlogId"].as_i64().unwrap()).unwrap().unwrap();
        assert!(bug.labels.contains(&"bug".to_string()) && bug.labels.contains(&"level2".to_string()));
        assert!(!bug.labels.contains(&"from:orchestrator".to_string()), "agents cannot impersonate another role");
        assert!(dispatch(qa.clone(), "backlog", json!({"action": "add", "prompt": "studio-job: golden-run"})).await.is_err());
        let q = dispatch(qa.clone(), "backlog", json!({"action": "add", "kind": "quick", "prompt": "raise jump height to 7"})).await.unwrap();
        let quick = qa.db.backlog_item(q["backlogId"].as_i64().unwrap()).unwrap().unwrap();
        assert!(quick.prompt.starts_with("quick: "));
        let listed = dispatch(qa.clone(), "backlog", json!({"action": "list", "status": "queued"})).await.unwrap();
        assert_eq!(listed["items"].as_array().unwrap().len(), 3);
        for i in 0..20 {
            let _ = dispatch(qa.clone(), "backlog", json!({"action": "add", "prompt": format!("item {i}")})).await;
        }
        assert_eq!(queued_by(&qa).unwrap(), MAX_QUEUED_PER_ROLE, "quota caps a looping agent");
        let orc = ctx(tmp.path(), Role::Orchestrator);
        let k = dispatch(orc.clone(), "knowledge_remember", json!({"text": "Enemies never respawn in cleared rooms."})).await.unwrap();
        let rem = orc.db.backlog_item(k["backlogId"].as_i64().unwrap()).unwrap().unwrap();
        assert!(rem.prompt.starts_with("remember: Enemies"));
    }

    #[tokio::test]
    async fn read_only_views_work_on_an_empty_project() {
        let tmp = tempfile::tempdir().unwrap();
        let orc = ctx(tmp.path(), Role::Orchestrator);
        let st = dispatch(orc.clone(), "studio_status", json!({})).await.unwrap();
        assert!(st["backlog"]["counts"].is_object() && st["ideas"].is_array() && st["jam"].is_null());
        assert_eq!(dispatch(orc.clone(), "jam_status", json!({})).await.unwrap()["active"], false);
        assert_eq!(dispatch(orc.clone(), "scene_merge_status", json!({})).await.unwrap()["waitingForUser"], 0);
        assert_eq!(dispatch(orc.clone(), "playtest_list", json!({})).await.unwrap()["count"], 0);
        assert!(dispatch(orc.clone(), "usage_report", json!({"window": "24h"})).await.is_ok());
        assert!(dispatch(orc.clone(), "perf_history", json!({})).await.unwrap()["builds"].is_array());
        std::fs::create_dir_all(tmp.path().join("Docs")).unwrap();
        std::fs::write(tmp.path().join("Docs/GDD.md"), "# Game\n\n## Combat {#combat}\nSwords only.\n").unwrap();
        let g = dispatch(orc.clone(), "gdd_sections", json!({})).await.unwrap();
        assert!(g["sections"].as_array().unwrap().iter().any(|s| s["id"] == "combat"));
        let one = dispatch(orc.clone(), "gdd_sections", json!({"id": "combat"})).await.unwrap();
        assert!(one["text"].as_str().unwrap().contains("Swords only."));
        let d = dispatch(orc.clone(), "doctor_quick", json!({})).await.unwrap();
        assert_eq!(d["checks"].as_array().unwrap().len(), 4);
        assert_eq!(dispatch(orc.clone(), "game_ci_preview", json!({})).await.unwrap()["configured"], false);
        // no builds yet: the plan says so instead of uploading anything
        let p = dispatch(orc.clone(), "publish_plan", json!({"itch": true})).await;
        if let Ok(v) = p {
            assert!(v["humanOnly"].is_string());
        }
    }
}
