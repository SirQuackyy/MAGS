//! `tutorial_mechanics` (Ideation & Generalist, 2D/UI Design): the project's Input System
//! actions, their bindings per device, the gameplay code that reads them and an inferred verb,
//! in teaching order — the input for designing onboarding. Read-only; see
//! `studio_core::tutorial::mechanics`.
//!
//! Wiring: `unity_extra::{list, dispatch, names}` chain to this module.

use crate::unity_extra::ExtraTool;
use crate::Ctx;
use anyhow::Result;
use serde_json::{json, Value};
use std::sync::Arc;

fn obj(props: Value, required: &[&str]) -> Value {
    json!({"type": "object", "properties": props, "required": required, "additionalProperties": false})
}

pub const TOOLS: &[ExtraTool] = &[ExtraTool {
    name: "tutorial_mechanics",
    description: "List the game's teachable mechanics for tutorial/onboarding design: every Input System action (.inputactions assets and actions created in code) with its bindings per device (keyboard/mouse/gamepad…), the gameplay methods that read it and what they call, an inferred verb (move, look, jump, attack, …) and the teaching order (essential before secondary; menu/UI actions are `meta`). Use the exact action names as {ActionName} placeholders in tutorial prompts. Also returns the current plan in Design/tutorial/plan.json if there is one.",
    schema: || obj(json!({
        "includeMeta": {"type": "boolean", "description": "also list menu/UI actions (default false)"},
        "includeHandlers": {"type": "boolean", "description": "include the code locations that read each action (default true)"}
    }), &[]),
}];

pub fn contains(name: &str) -> bool {
    TOOLS.iter().any(|t| t.name == name)
}

pub async fn run(ctx: Arc<Ctx>, _name: &str, a: Value) -> Result<Value> {
    let root = ctx.worktree.clone();
    let include_meta = a.get("includeMeta").and_then(Value::as_bool).unwrap_or(false);
    let include_handlers = a.get("includeHandlers").and_then(Value::as_bool).unwrap_or(true);
    let (report, plan) = tokio::task::spawn_blocking(move || {
        let r = studio_core::tutorial::mechanics::discover(&root);
        (r, studio_core::tutorial::plan::TutorialPlan::load(&root))
    })
    .await?;
    Ok(shape(report?, plan, include_meta, include_handlers))
}

fn shape(mut report: studio_core::tutorial::mechanics::MechanicsReport, plan: Option<studio_core::tutorial::plan::TutorialPlan>, include_meta: bool, include_handlers: bool) -> Value {
    if !include_meta {
        report.mechanics.retain(|m| m.importance != "meta");
    }
    if !include_handlers {
        for m in &mut report.mechanics {
            m.handlers.clear();
        }
    }
    let mut v = serde_json::to_value(&report).unwrap_or(Value::Null);
    v["plan"] = plan.map(|p| json!({ "path": studio_core::tutorial::plan::PLAN_FILE, "title": p.title, "steps": p.steps })).unwrap_or(Value::Null);
    v
}

#[cfg(test)]
mod tests {
    use super::*;
    use studio_core::tutorial::mechanics::{Mechanic, MechanicsReport};

    fn mech(action: &str, importance: &str) -> Mechanic {
        Mechanic {
            action: action.into(),
            map: "Player".into(),
            verb: "jump".into(),
            importance: importance.into(),
            bindings: Default::default(),
            handlers: vec![studio_core::tutorial::mechanics::Handler {
                action: action.into(),
                file: "a.cs".into(),
                line: 1,
                class: "P".into(),
                method: "Update".into(),
                how: "WasPressedThisFrame".into(),
                effects: vec![],
            }],
            gdd_mentions: 0,
            order: 0,
            sources: vec![],
        }
    }

    #[test]
    fn shapes_the_report() {
        let r = MechanicsReport { mechanics: vec![mech("Jump", "essential"), mech("Pause", "meta")], ..Default::default() };
        let v = shape(r.clone(), None, false, true);
        assert_eq!(v["mechanics"].as_array().unwrap().len(), 1);
        assert_eq!(v["mechanics"][0]["handlers"][0]["how"], "WasPressedThisFrame");
        assert!(v["plan"].is_null());
        let v = shape(r, Some(Default::default()), true, false);
        assert_eq!(v["mechanics"].as_array().unwrap().len(), 2);
        assert!(v["mechanics"][0]["handlers"].as_array().unwrap().is_empty());
        assert_eq!(v["plan"]["path"], "Design/tutorial/plan.json");
        assert!(contains("tutorial_mechanics") && !contains("x"));
        assert_eq!((TOOLS[0].schema)()["type"], "object");
    }
}
