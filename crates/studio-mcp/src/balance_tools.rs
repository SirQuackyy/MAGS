//! Balance & save-data tools: `balance_simulate` (Monte Carlo over a `Design/balance/*.toml`
//! model), `data_table` (ScriptableObjects ⇄ CSV through the bridge), `save_schema_snapshot`
//! and `save_migration_scaffold` (versioned SaveData + migrations + fixtures + tests).
//!
//! Wiring (tools.rs): `list(role)` appends [`list`]; `dispatch` falls through to
//! [`dispatch`]. Role allowlists live in `studio-core/src/roles.rs` (mirrored in [`ROLE_TOOLS`]).

use crate::Ctx;
use anyhow::{bail, Context, Result};
use serde_json::{json, Value};
use std::path::Path;
use std::sync::Arc;
use studio_core::balance::{self, BalanceModel, SimOptions};
use studio_core::save_schema::{self as ss, SaveSchema};
use studio_core::Role;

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
        name: "balance_simulate",
        description: "Monte Carlo balance simulation of a declarative model in Design/balance/<name>.toml: XP/level curves (xp_to_next, xp_per_minute formulas), currency sources/sinks per minute or session (chance, variance), weighted drop tables with pity timers — N players × M sessions with a seed. Returns time-to-level percentiles, level and currency percentiles per session, earned/spent totals, drop shares, pity stats and warnings (inflation, too fast/slow, near-invisible drops). Use `overrides` ({\"vars.growth\": 1.6, \"economy.sinks.0.per_minute\": \"8 + level\"}) to compare tunings before editing the file, and quote the numbers when you justify a change. Formulas: + - * / % ^, < <= > >= == !=, min max floor ceil round abs sqrt ln log10 exp clamp if; variables level, minute, session, session_minute, xp, each currency, [vars].",
        schema: || obj(json!({
            "model": {"type":"string","description":"Design/balance/<name>.toml (default: the only model there)"},
            "toml": {"type":"string","description":"inline model text instead of a file"},
            "players": {"type":"integer"}, "sessions": {"type":"integer"}, "seed": {"type":"integer"},
            "overrides": {"type":"object","description":"dotted path → number/string/bool, applied to the model before simulating"},
            "maxPoints": {"type":"integer","description":"max rows per series in the reply (default 24)"}
        }), &[]),
    },
    Tool {
        name: "data_table",
        description: "ScriptableObject data as CSV through the Unity bridge. action=types lists the project's ScriptableObject types with asset counts; export writes every asset of one type (type name, or an Assets/ folder holding one type) as CSV — guid,path, then one column per serialized number/bool/string/enum/vector/colour property path (nested structs as a.b; arrays/references skipped) — to `path` (Design/balance/tables/<Type>.csv) or inline; import applies an edited CSV back (Undo-recorded, every cell type/range-checked, errors per cell; dryRun to validate). Edit numbers in the CSV, never the .asset YAML.",
        schema: || obj(json!({
            "action": {"type":"string","enum":["types","export","import"]},
            "type": {"type":"string","description":"ScriptableObject type (short or full name) or an Assets/ folder"},
            "folder": {"type":"string","description":"limit to an Assets/ folder"},
            "path": {"type":"string","description":"CSV path (export target / import source), e.g. Design/balance/tables/WeaponData.csv"},
            "dryRun": {"type":"boolean"}
        }), &["action"]),
    },
    Tool {
        name: "save_schema_snapshot",
        description: "Record the current SaveData shape as Tests/Saves/schema_v<CurrentVersion>.json plus a deterministic sample save (save_v<N>.json), and install the EditMode save tests (migration of every old fixture, fuzzing of corrupt files) if missing. Do this when a save format ships and after every save_migration_scaffold. Refuses to overwrite a snapshot whose shape changed without a version bump. Shape comes from the live Editor (reflection) when the bridge is online, else a static read of the C# sources.",
        schema: || obj(json!({
            "type": {"type":"string","description":"save class (default SaveData)"},
            "source": {"type":"string","enum":["auto","bridge","static"]},
            "overwrite": {"type":"boolean","description":"replace an existing snapshot of the same version even if the shape differs (only before that version ships)"}
        }), &[]),
    },
    Tool {
        name: "save_migration_scaffold",
        description: "When SaveData changed since the latest Tests/Saves snapshot: bump SaveData.CurrentVersion, write an ISaveMigration stub for vN→vN+1 (added/removed/changed fields listed, likely renames and type changes marked TODO(save-migration)), register it in SaveMigrations.cs, write the old + new fixtures and schema, and install the EditMode migration/fuzz tests. dryRun shows the plan. Then fill in the TODOs, run unity_compile and unity_run_tests EditMode.",
        schema: || obj(json!({
            "type": {"type":"string"},
            "source": {"type":"string","enum":["auto","bridge","static"]},
            "dryRun": {"type":"boolean"}
        }), &[]),
    },
];

/// Roles that should get each tool (mirror of `studio-core/src/roles.rs`).
#[cfg_attr(not(test), allow(dead_code))]
pub const ROLE_TOOLS: &[(Role, &[&str])] = &[
    (Role::UnitySystems, &["balance_simulate", "data_table", "save_schema_snapshot", "save_migration_scaffold"]),
    (Role::IdeationGeneralist, &["balance_simulate", "data_table"]),
    (Role::QaTelemetry, &["save_schema_snapshot", "save_migration_scaffold"]),
];

#[cfg_attr(not(test), allow(dead_code))]
pub fn names() -> impl Iterator<Item = &'static str> {
    TOOLS.iter().map(|t| t.name)
}

pub fn list(role: Role) -> Vec<Value> {
    TOOLS
        .iter()
        .filter(|t| role.may_call(t.name))
        .map(|t| json!({"name": t.name, "description": t.description, "inputSchema": (t.schema)()}))
        .collect()
}

fn s<'a>(a: &'a Value, k: &str) -> Option<&'a str> {
    a.get(k).and_then(Value::as_str).filter(|s| !s.is_empty())
}

/// `None` when `name` is not one of these tools.
pub async fn dispatch(ctx: Arc<Ctx>, name: &str, a: Value) -> Option<Result<Value>> {
    if !TOOLS.iter().any(|t| t.name == name) {
        return None;
    }
    Some(run(ctx, name, a).await)
}

async fn blocking<T: Send + 'static>(f: impl FnOnce() -> Result<T> + Send + 'static) -> Result<T> {
    tokio::task::spawn_blocking(f).await?
}

async fn run(ctx: Arc<Ctx>, name: &str, a: Value) -> Result<Value> {
    match name {
        "balance_simulate" => simulate(&ctx, &a).await,
        "data_table" => data_table(&ctx, &a).await,
        "save_schema_snapshot" => snapshot(&ctx, &a).await,
        "save_migration_scaffold" => scaffold(&ctx, &a).await,
        other => bail!("unknown tool `{other}`"),
    }
}

// ------------------------------------------------------------------------------ balance_simulate

const MAX_MODEL_BYTES: u64 = 512 * 1024;

fn model_text(ctx: &Ctx, a: &Value) -> Result<(String, String)> {
    if let Some(t) = s(a, "toml") {
        if t.len() as u64 > MAX_MODEL_BYTES {
            bail!("inline model is larger than {MAX_MODEL_BYTES} bytes");
        }
        return Ok(("(inline)".into(), t.to_owned()));
    }
    let rel = match s(a, "model") {
        Some(m) => m.to_owned(),
        None => {
            let models = balance::list_models(&ctx.worktree);
            match models.as_slice() {
                [one] => one.strip_prefix(&ctx.worktree).unwrap_or(one).to_string_lossy().replace('\\', "/"),
                [] => bail!("no models in {}/ — write one (see the tool description) or pass toml", balance::MODELS_DIR),
                many => bail!(
                    "several models — pass model: {}",
                    many.iter().map(|p| p.file_name().unwrap_or_default().to_string_lossy().into_owned()).collect::<Vec<_>>().join(", ")
                ),
            }
        }
    };
    let (abs, rel) = ctx.read_path(&rel)?;
    if !rel.to_ascii_lowercase().ends_with(".toml") {
        bail!("`{rel}` is not a .toml model");
    }
    let meta = std::fs::metadata(&abs).with_context(|| format!("`{rel}` not found"))?;
    if meta.len() > MAX_MODEL_BYTES {
        bail!("`{rel}` is larger than {MAX_MODEL_BYTES} bytes");
    }
    Ok((rel, std::fs::read_to_string(&abs)?))
}

/// Keep at most `max` rows of a series (first and last always kept) and number them.
fn downsample(v: &mut Value, key_name: &str, max: usize) {
    let Some(arr) = v.as_array_mut() else { return };
    let n = arr.len();
    for (i, row) in arr.iter_mut().enumerate() {
        if let Some(o) = row.as_object_mut() {
            if !o.contains_key(key_name) {
                o.insert(key_name.into(), json!(i + 1));
            }
        }
    }
    if n <= max || max < 2 {
        return;
    }
    let keep: std::collections::BTreeSet<usize> = (0..max).map(|k| (k * (n - 1)) / (max - 1)).collect();
    let mut i = 0;
    arr.retain(|_| {
        let k = keep.contains(&i);
        i += 1;
        k
    });
}

pub fn compact_report(r: &balance::SimReport, max: usize) -> Value {
    let mut v = serde_json::to_value(r).unwrap_or_default();
    downsample(&mut v["level_by_session"], "session", max);
    downsample(&mut v["levels"], "level", max);
    if let Some(cs) = v["currencies"].as_array_mut() {
        for c in cs {
            downsample(&mut c["by_session"], "session", max);
        }
    }
    v
}

async fn simulate(ctx: &Arc<Ctx>, a: &Value) -> Result<Value> {
    let (source, text) = model_text(ctx, a)?;
    let overrides = a.get("overrides").and_then(Value::as_object).cloned().unwrap_or_default();
    let opts = SimOptions {
        players: a.get("players").and_then(Value::as_u64).map(|n| n.min(u64::from(u32::MAX)) as u32),
        sessions: a.get("sessions").and_then(Value::as_u64).map(|n| n.min(u64::from(u32::MAX)) as u32),
        seed: a.get("seed").and_then(Value::as_u64),
    };
    let max = a.get("maxPoints").and_then(Value::as_u64).unwrap_or(24).clamp(2, 200) as usize;
    let report = blocking(move || {
        let model = BalanceModel::parse_with(&text, &overrides)?;
        balance::simulate(&model, &opts)
    })
    .await
    .with_context(|| format!("model {source}"))?;
    Ok(json!({
        "model": source,
        "overrides": a.get("overrides").cloned().unwrap_or(json!({})),
        "report": compact_report(&report, max),
        "note": "percentiles are p10/p25/p50/p75/p90 over simulated players; minutes are play time. Re-run with the same seed to compare tunings fairly."
    }))
}

// ------------------------------------------------------------------------------ data_table

const MAX_INLINE_CSV: usize = 60_000;

async fn data_table(ctx: &Arc<Ctx>, a: &Value) -> Result<Value> {
    let action = s(a, "action").unwrap_or("export");
    let mut args = json!({ "action": action });
    for k in ["type", "folder"] {
        if let Some(v) = s(a, k) {
            if v.contains("..") {
                bail!("{k} must not contain `..`");
            }
            args[k] = json!(v);
        }
    }
    if let Some(f) = s(a, "folder") {
        if !f.starts_with("Assets") {
            bail!("folder must be an Assets/ folder");
        }
    }
    let path_rel = match (action, s(a, "path")) {
        ("types", _) => None,
        ("export", Some(p)) => {
            let (_, rel) = ctx.write_path(p)?;
            Some(rel)
        }
        ("export", None) => None,
        ("import", Some(p)) => {
            if ctx.role != Role::UnitySystems {
                bail!("only the unity-systems agent imports data tables (it owns the assets); export the CSV and hand over the edits");
            }
            let (abs, rel) = ctx.read_path(p)?;
            if !abs.is_file() {
                bail!("`{rel}` not found");
            }
            Some(rel)
        }
        ("import", None) => bail!("import needs path (the edited CSV)"),
        (other, _) => bail!("unknown action `{other}` (types, export, import)"),
    };
    if let Some(rel) = &path_rel {
        if !rel.to_ascii_lowercase().ends_with(".csv") {
            bail!("`{rel}` must be a .csv file");
        }
        args["path"] = json!(rel);
    }
    if a.get("dryRun").and_then(Value::as_bool) == Some(true) {
        args["dryRun"] = json!(true);
    }
    let mut r = ctx.bridge().call("data_table", args, &ctx.bridge_opts(180)).await?.into_result()?;
    if action == "import" && r["dryRun"] != json!(true) {
        let changed: Vec<String> = r["changedAssets"].as_array().map(|v| v.iter().filter_map(|x| x.as_str().map(String::from)).collect()).unwrap_or_default();
        if let (Some(idea), false) = (ctx.idea.as_deref(), changed.is_empty()) {
            // bridge-written .asset files: keep them through the post-turn sweep and the merge gate
            studio_core::forge::record_bridge_paths(&ctx.db, idea, ctx.role, &changed)?;
        }
    }
    if let Some(csv) = r.get("csv").and_then(Value::as_str).filter(|c| c.len() > MAX_INLINE_CSV).map(str::to_owned) {
        let cut: String = csv.lines().take(200).collect::<Vec<_>>().join("\n");
        r["csv"] = json!(cut);
        r["truncated"] = json!(format!("showing the first 200 lines of {} bytes — pass path to export the whole table", csv.len()));
    }
    Ok(r)
}

// ------------------------------------------------------------------------------ save tools

/// The save type's current shape: bridge (reflection) when online or asked for, else static.
/// The static read's fingerprint is always attached when it succeeds (the merge gate's yardstick).
async fn current_schema(ctx: &Arc<Ctx>, a: &Value, notes: &mut Vec<String>) -> Result<SaveSchema> {
    let ty = s(a, "type").unwrap_or(ss::DEFAULT_TYPE).to_owned();
    let source = s(a, "source").unwrap_or("auto");
    let root = ctx.worktree.clone();
    let t2 = ty.clone();
    let stat = blocking(move || ss::static_schema(&root, &t2)).await;
    let bridge = ctx.bridge();
    let use_bridge = match source {
        "bridge" => true,
        "static" => false,
        _ => bridge.is_online(),
    };
    if use_bridge {
        let r = bridge.call("save_schema", json!({ "type": ty }), &ctx.bridge_opts(60)).await?.into_result()?;
        let mut schema: SaveSchema = serde_json::from_value(r["schema"].clone()).context("bridge save_schema reply")?;
        match &stat {
            Ok(st) => {
                schema.static_fingerprint = st.static_fingerprint.clone();
                schema.file = st.file.clone();
                let d = ss::diff(&st.fields, &schema.fields);
                if !d.is_empty() {
                    notes.push(format!("the static read differs from the Editor's ({}) — the merge gate uses the static read; recompile if the Editor is stale", d.summary()));
                }
            }
            Err(e) => notes.push(format!("static read failed ({e:#}); the merge gate will compare field lists instead of fingerprints")),
        }
        Ok(schema)
    } else {
        if source == "auto" {
            notes.push("Unity bridge offline: shape read statically from the C# sources".into());
        }
        let mut st = stat?;
        if st.assembly.is_none() {
            if let Some(f) = st.file.clone() {
                st.assembly = Some(ss::assembly_for(&ctx.worktree, &f));
            }
        }
        Ok(st)
    }
}

fn write_rel(ctx: &Ctx, rel: &str, contents: &str) -> Result<()> {
    let (abs, _) = ctx.write_path(rel)?;
    if let Some(p) = abs.parent() {
        std::fs::create_dir_all(p)?;
    }
    let tmp = abs.with_extension("studio-tmp");
    std::fs::write(&tmp, contents)?;
    std::fs::rename(&tmp, &abs).or_else(|_| {
        let r = std::fs::write(&abs, contents);
        let _ = std::fs::remove_file(&tmp);
        r
    })?;
    Ok(())
}

/// Install the generic EditMode save tests when missing (returns written paths).
fn ensure_tests(ctx: &Ctx, assembly: Option<&str>, written: &mut Vec<String>, notes: &mut Vec<String>) {
    let asm = assembly.unwrap_or("Game.Starter.Core");
    if asm.starts_with("Assembly-CSharp") {
        notes.push("SaveData compiles into Assembly-CSharp, which test assemblies cannot reference — move it into an .asmdef to get the generated tests".into());
        return;
    }
    for (name, text) in ss::test_templates() {
        let rel = format!("{}/{name}", ss::TESTS_DIR);
        if ctx.worktree.join(&rel).exists() {
            continue;
        }
        match write_rel(ctx, &rel, &text.replace("{{SAVE_ASSEMBLY}}", asm)) {
            Ok(()) => written.push(rel),
            Err(e) => notes.push(format!("could not write {rel}: {e:#}")),
        }
    }
}

async fn snapshot(ctx: &Arc<Ctx>, a: &Value) -> Result<Value> {
    let mut notes = vec![];
    let schema = current_schema(ctx, a, &mut notes).await?;
    let overwrite = a.get("overwrite").and_then(Value::as_bool).unwrap_or(false);
    let snaps = ss::list_snapshots(&ctx.worktree);
    if let Some((latest, _)) = snaps.last() {
        if *latest > schema.version {
            bail!("Tests/Saves already has v{latest} but SaveData.CurrentVersion is {} — versions only go up", schema.version);
        }
        if schema.version > latest + 1 {
            bail!("SaveData.CurrentVersion is {} but the latest snapshot is v{latest}: snapshot every version in order (lower CurrentVersion to {})", schema.version, latest + 1);
        }
    }
    let schema_rel = ss::schema_rel(schema.version);
    let mut written = vec![];
    let existing = ctx.worktree.join(&schema_rel);
    if existing.is_file() {
        let old = ss::read_snapshot(&existing)?;
        let d = ss::diff(&old.fields, &schema.fields);
        if !d.is_empty() && !overwrite {
            bail!(
                "{} changed since the v{} snapshot ({}) but CurrentVersion is still {} — run save_migration_scaffold (bumps the version and writes the migration), or pass overwrite:true if v{} never shipped",
                schema.type_name,
                schema.version,
                d.summary(),
                schema.version,
                schema.version
            );
        }
        if d.is_empty() && !overwrite {
            notes.push(format!("{schema_rel} is already up to date"));
            let fixture = ss::fixture_rel(schema.version);
            if !ctx.worktree.join(&fixture).exists() {
                write_rel(ctx, &fixture, &ss::pretty(&ss::sample_save(&old)))?;
                written.push(fixture);
            }
            ensure_tests(ctx, schema.assembly.as_deref(), &mut written, &mut notes);
            return Ok(json!({"version": schema.version, "written": written, "notes": notes, "source": schema.source}));
        }
    }
    for (rel, contents) in ss::snapshot_files(&schema) {
        write_rel(ctx, &rel, &contents)?;
        written.push(rel);
    }
    ensure_tests(ctx, schema.assembly.as_deref(), &mut written, &mut notes);
    Ok(json!({
        "version": schema.version,
        "type": schema.type_name,
        "fields": ss::flatten(&schema.fields).len(),
        "source": schema.source,
        "written": written,
        "notes": notes,
        "next": "Commit Tests/Saves with the feature. Run unity_run_tests EditMode (Game.Tests.Saves) to check every fixture loads."
    }))
}

fn today() -> String {
    jiff_date().unwrap_or_else(|| "today".into())
}

fn jiff_date() -> Option<String> {
    let secs = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).ok()?.as_secs() as i64;
    // civil-from-days (Howard Hinnant), UTC
    let z = secs.div_euclid(86_400) + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    Some(format!("{:04}-{m:02}-{d:02}", if m <= 2 { y + 1 } else { y }))
}

fn read_file_rel(root: &Path, rel: &str) -> Option<(String, String)> {
    std::fs::read_to_string(root.join(rel)).ok().map(|t| (rel.to_owned(), t))
}

async fn scaffold(ctx: &Arc<Ctx>, a: &Value) -> Result<Value> {
    let mut notes = vec![];
    let old = ss::latest_snapshot(&ctx.worktree)?.with_context(|| {
        format!("no snapshot in {}/ yet — run save_schema_snapshot to record the shipped shape first (there is nothing to migrate from)", ss::SAVES_DIR)
    })?;
    let new = current_schema(ctx, a, &mut notes).await?;
    let root = ctx.worktree.clone();
    let save_file = new.file.clone();
    let assembly = new.assembly.clone().or_else(|| save_file.as_deref().map(|f| ss::assembly_for(&root, f)));
    let r2 = root.clone();
    let (registry, save_type_file) = blocking(move || {
        let sources = ss::csharp_sources(&r2);
        Ok((ss::find_registry(&sources), save_file.as_deref().and_then(|f| read_file_rel(&r2, f))))
    })
    .await?;
    let exists = |p: &str| root.join(p).exists();
    let plan = ss::scaffold(&ss::ScaffoldInput {
        old: &old,
        new: &new,
        save_type_file,
        registry,
        assembly,
        exists: &exists,
        date: today(),
        test_templates: ss::test_templates(),
    })?;
    notes.extend(plan.notes.iter().cloned());
    let dry = a.get("dryRun").and_then(Value::as_bool).unwrap_or(false);
    let mut written = vec![];
    let mut skipped = vec![];
    if !dry {
        for w in &plan.writes {
            match ctx.write_path(&w.path) {
                Ok(_) => {
                    write_rel(ctx, &w.path, &w.contents)?;
                    written.push(json!({"path": w.path, "kind": w.kind}));
                }
                Err(e) => skipped.push(json!({"path": w.path, "reason": format!("{e:#}")})),
            }
        }
        if !skipped.is_empty() {
            notes.push(format!("{} file(s) are outside the {} role's folders — hand them to unity-systems (re-run this tool there)", skipped.len(), ctx.role));
        }
    }
    let stub = plan.writes.iter().find(|w| w.path.contains("/Migrations/")).map(|w| w.contents.clone());
    Ok(json!({
        "from": plan.from,
        "to": plan.to,
        "diff": plan.diff,
        "dryRun": dry,
        "planned": plan.writes.iter().map(|w| json!({"path": w.path, "kind": w.kind})).collect::<Vec<_>>(),
        "written": written,
        "skipped": skipped,
        "migrationStub": stub,
        "notes": notes,
        "next": if plan.writes.is_empty() { "nothing to do" } else { "Resolve the TODO(save-migration) lines in the stub, run unity_compile, then unity_run_tests EditMode (Game.Tests.Saves)." },
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn schemas_and_role_mirror() {
        let mut seen = std::collections::HashSet::new();
        for t in TOOLS {
            assert!(seen.insert(t.name));
            assert_eq!((t.schema)()["type"], "object");
        }
        for (role, tools) in ROLE_TOOLS {
            for t in *tools {
                assert!(seen.contains(t), "{t}");
                assert!(role.may_call(t), "{role} should be allowed {t}");
            }
        }
        assert!(!Role::Modeling3d.may_call("data_table"));
    }

    #[test]
    fn downsampling_keeps_ends_and_numbers_rows() {
        let mut v = json!((0..100).map(|i| json!({"p50": i})).collect::<Vec<_>>());
        downsample(&mut v, "session", 10);
        let a = v.as_array().unwrap();
        assert_eq!(a.len(), 10);
        assert_eq!(a[0]["session"], 1);
        assert_eq!(a[9]["session"], 100);
        let mut short = json!([{"p50": 1}, {"p50": 2}]);
        downsample(&mut short, "session", 10);
        assert_eq!(short[1]["session"], 2);
    }

    #[test]
    fn date_is_iso() {
        let d = today();
        assert_eq!(d.len(), 10, "{d}");
        assert!(d.starts_with("20"));
    }
}
