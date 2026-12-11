//! Tools added with com.studio.agentbridge 0.5.0: playtest recording (`input_record`) and the
//! localization autopilot's string-table exchange (`localization_tables`).
//!
//! Wiring: `unity_extra::{list, dispatch, names}` chain to this module, so `tools.rs` needs no
//! changes. Role allowlists live in `studio-core/src/roles.rs` (checked in `tools::call`).

use crate::unity_extra::ExtraTool;
use crate::Ctx;
use anyhow::{bail, Context, Result};
use serde_json::{json, Value};
use std::sync::Arc;
use studio_core::Role;

fn obj(props: Value, required: &[&str]) -> Value {
    json!({"type": "object", "properties": props, "required": required, "additionalProperties": false})
}

pub const TOOLS: &[ExtraTool] = &[
    ExtraTool {
        name: "unity_input_record",
        description: "Record a playtest in the open Editor: start enters Play Mode and records Keyboard/Mouse/Gamepad input (replay format v1), console errors with timestamps and a Game-view screenshot every screenshotEverySec into Tests/Replays/<name>/ (replay.json, log.json, shots/). stop saves it (also saved when Play Mode ends); status shows progress; list returns the recordings in this worktree. Replay a recording with unity_input_replay.",
        schema: || obj(json!({
            "action": {"type":"string","enum":["start","stop","status","list"]},
            "name": {"type":"string","description":"folder name under Tests/Replays/ (default playtest-<date>)"},
            "screenshotEverySec": {"type":"number","description":"game seconds between screenshots (0 = none, default 5)"},
            "enterPlayMode": {"type":"boolean","description":"start: enter Play Mode now (default true)"},
            "exitPlayMode": {"type":"boolean","description":"stop: also exit Play Mode"},
            "description": {"type":"string"}
        }), &["action"]),
    },
    ExtraTool {
        name: "unity_localization_tables",
        description: "Unity Localization string tables as JSON. export: every String Table Collection with each locale's value per key ({collections:[{name, locales, entries:[{key, id, smart, values:{code: text}}]}]}); import: write translations ({collections:[{name, entries:[{key, values:{code: text}}]}]}), creating missing locales/tables under Assets/_Project/Localization. Keep placeholders, Smart String selectors and rich-text tags intact.",
        schema: || obj(json!({
            "action": {"type":"string","enum":["export","import"]},
            "collection": {"type":"string","description":"export: only this collection"},
            "data": {"type":"object","description":"import payload"},
            "createLocales": {"type":"boolean"},
            "createCollections": {"type":"boolean"}
        }), &["action"]),
    },
];

/// Roles that should get each tool (mirror this in `studio-core/src/roles.rs`).
#[cfg_attr(not(test), allow(dead_code))]
pub const ROLE_TOOLS: &[(Role, &[&str])] = &[
    (Role::QaTelemetry, &["unity_input_record", "unity_localization_tables"]),
    (Role::UnitySystems, &["unity_localization_tables"]),
    (Role::UiDesign2d, &["unity_localization_tables"]),
];

pub fn contains(name: &str) -> bool {
    TOOLS.iter().any(|t| t.name == name)
}

fn s<'a>(a: &'a Value, k: &str) -> Option<&'a str> {
    a.get(k).and_then(Value::as_str).filter(|s| !s.is_empty())
}

pub async fn run(ctx: Arc<Ctx>, name: &str, a: Value) -> Result<Value> {
    match name {
        "unity_input_record" => {
            let action = s(&a, "action").context("action is required")?;
            match action {
                "list" => {
                    let root = ctx.worktree.clone();
                    let list = tokio::task::spawn_blocking(move || studio_core::playtest::list(&root)).await?;
                    Ok(json!({ "playtests": list.iter().map(|p| json!({
                        "name": p.name, "replayPath": p.replay, "durationS": p.duration_s, "events": p.events,
                        "errors": p.errors().len(), "shots": p.shots().len(), "scene": p.scene(),
                        "expect": p.expect.is_some().then(|| studio_core::playtest::expect_rel(p)),
                    })).collect::<Vec<_>>() }))
                }
                "start" | "stop" | "status" => {
                    if action == "start" {
                        if let Some(n) = s(&a, "name") {
                            if n.contains(['/', '\\']) || n.contains("..") {
                                bail!("name is a folder name under Tests/Replays/, not a path");
                            }
                        }
                        // recordings land in Tests/Replays/<name>/
                        ctx.write_path("Tests/Replays/recording/replay.json")?;
                    }
                    let mut args = json!({ "action": action });
                    for k in ["name", "description"] {
                        if let Some(v) = s(&a, k) {
                            args[k] = json!(v);
                        }
                    }
                    for k in ["enterPlayMode", "exitPlayMode"] {
                        if let Some(v) = a.get(k).and_then(Value::as_bool) {
                            args[k] = json!(v);
                        }
                    }
                    if let Some(v) = a.get("screenshotEverySec").and_then(Value::as_f64) {
                        args["screenshotEverySec"] = json!(v.clamp(0.0, 600.0));
                    }
                    let mut opts = ctx.bridge_opts(30);
                    opts.allow_batch = false; // recording needs a live Editor in Play Mode
                    ctx.bridge().call("input_record", args, &opts).await?.into_result()
                }
                other => bail!("unknown action `{other}` (start|stop|status|list)"),
            }
        }
        "unity_localization_tables" => {
            let action = s(&a, "action").context("action is required")?;
            let mut args = json!({ "action": action });
            match action {
                "export" => {
                    if let Some(c) = s(&a, "collection") {
                        args["collection"] = json!(c);
                    }
                }
                "import" => {
                    ctx.write_path("Assets/_Project/Localization/Tables.asset")?;
                    let data = a.get("data").filter(|d| d.get("collections").is_some_and(Value::is_array)).context("data {collections:[…]} is required for import")?;
                    args["data"] = data.clone();
                    args["assetDirectory"] = json!("Assets/_Project/Localization");
                    for k in ["createLocales", "createCollections"] {
                        if let Some(v) = a.get(k).and_then(Value::as_bool) {
                            args[k] = json!(v);
                        }
                    }
                }
                other => bail!("unknown action `{other}` (export|import)"),
            }
            ctx.bridge().call("localization_tables", args, &ctx.bridge_opts(300)).await?.into_result()
        }
        other => bail!("unknown tool `{other}`"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tools_are_registered_for_their_roles() {
        for t in TOOLS {
            assert_eq!((t.schema)()["type"], "object");
            assert!(crate::unity_extra::names().any(|n| n == t.name), "{} chained into unity_extra", t.name);
        }
        for (role, tools) in ROLE_TOOLS {
            for t in *tools {
                assert!(contains(t), "{t}");
                assert!(role.may_call(t), "{role} should be allowed {t}");
                assert!(crate::unity_extra::list(*role).iter().any(|v| v["name"] == *t), "{t} listed for {role}");
            }
        }
        assert!(!Role::Modeling3d.may_call("unity_input_record"));
        assert!(!Role::AudioSound.may_call("unity_localization_tables"));
    }
}
