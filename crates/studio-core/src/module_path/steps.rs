//! A request can narrow the execution contract, never expand an agent's authority.
use crate::{blueprint::FeatureBlueprint, capability_catalog, roles::ALL_ROLES};
use anyhow::{ensure, Context, Result};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use uuid::Uuid;

pub const MANIFEST: &str = "\nMAGS step manifest v1 ";
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum Intent {
    PreferredMethod,
    RequiredMethod,
    RequiredOutput,
    ManualReview,
}
impl Intent {
    pub fn label(self) -> &'static str {
        match self {
            Self::PreferredMethod => "Preferred method",
            Self::RequiredMethod => "Required method",
            Self::RequiredOutput => "Required output",
            Self::ManualReview => "Manual review",
        }
    }
}
#[derive(Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Step {
    pub id: Uuid,
    pub module: String,
    pub tools: Vec<String>,
    pub intent: Intent,
    pub after: Option<Uuid>,
}
pub fn parse(request: &str) -> Result<Vec<Step>> {
    if !request.starts_with(super::PREFIX) {
        return Ok(vec![]);
    }
    let Some((_, body)) = request.rsplit_once(super::STEPS) else {
        return Ok(vec![]);
    };
    let Some((_, payload)) = body.split_once(MANIFEST) else {
        return Ok(vec![]);
    };
    let line = payload
        .lines()
        .next()
        .context("Missing workflow step contracts")?;
    ensure!(
        line.len() <= 128 * 1024,
        "Split this workflow into smaller drafts"
    );
    let steps: Vec<Step> = serde_json::from_str(line).context("Invalid workflow step contracts")?;
    ensure!(
        !steps.is_empty() && steps.len() <= 128,
        "Use between one and 128 steps"
    );
    let mut seen = BTreeSet::new();
    for s in &steps {
        if let Some(after) = s.after {
            ensure!(
                seen.contains(&after),
                "Step {} references a missing or later predecessor",
                s.id
            )
        }
        ensure!(
            !s.id.is_nil() && seen.insert(s.id),
            "Each workflow step needs a distinct ID"
        );
        ensure!(
            !s.module.is_empty()
                && s.module.len() <= 128
                && !s.module.chars().any(char::is_control),
            "Invalid module id"
        );
        ensure!(
            s.intent == Intent::ManualReview || !s.tools.is_empty(),
            "Step {} has no registered method",
            s.id
        );
        ensure!(
            s.tools.len() <= 32
                && s.tools
                    .iter()
                    .all(|tool| capability_catalog::tools().any(|t| t == tool)),
            "Unsupported tool requested for {}",
            s.module
        );
    }
    Ok(steps)
}
pub fn validate_steps(request: &str, bp: &FeatureBlueprint) -> Result<()> {
    let steps = parse(request)?;
    let mut mapped = BTreeMap::new();
    for t in &bp.tasks {
        let required = steps
            .iter()
            .filter(|s| s.intent == Intent::RequiredMethod && t.contract.steps.contains(&s.id))
            .collect::<Vec<_>>();
        ensure!(required.len()==t.contract.methods.len() && required.iter().all(|step|
            step.tools.len()==1 && t.contract.methods.contains(&step.tools[0]) && t.role.may_call(&step.tools[0])),
            "Each required method needs a separate role-authorized receipt on task {}. Do not invent required methods.",t.id);
        for id in &t.contract.steps {
            ensure!(
                steps.iter().any(|s| s.id == *id),
                "Task {} refers to an unknown workflow step {id}",
                t.id
            );
            ensure!(
                mapped.insert(*id, t).is_none(),
                "Assign step {id} to one task. Link other consumers by their inputs."
            );
        }
    }
    for step in &steps {
        let t = mapped.get(&step.id).with_context(|| {
            format!("Missing {} step {} in contract.steps", step.module, step.id)
        })?;
        match step.intent {
            Intent::RequiredMethod => ensure!(
                step.tools.len() == 1 && t.contract.methods.contains(&step.tools[0]),
                "Missing required tool binding for {}",
                step.module
            ),
            Intent::RequiredOutput => {
                // The step id names the exact deliverable, so two requested
                // generations cannot be satisfied by the same opaque file.
                ensure!(t.contract.outputs.iter().any(|v|v.id==step.id.to_string()) ||
                    t.produces_assets.iter().any(|v|v==&step.id.to_string()),
                    "Step {} on {} requires a typed file output or an asset with the same id. A module label alone is insufficient.",step.id,t.id);
            }
            Intent::PreferredMethod => {
                // This is advisory. An authorized alternative may be used if
                // it supplies a verifiable output or a real verification gate.
                ensure!(step.tools.iter().any(|name|t.role.may_call(name)) || !t.contract.outputs.is_empty()
                    || !t.produces_assets.is_empty() || !t.contract.checks.is_empty(),
                    "Task {} has no role-authorized method for {}. Assign a permitted role or declare a verifiable alternative.",t.id,step.module);
            }
            Intent::ManualReview => ensure!(
                t.contract.checks.iter().any(|c| c == "owner-review"),
                "Step {} must retain the owner-review gate for the exact candidate",
                step.id
            ),
        }
        if let Some(after) = step.after {
            let prior = mapped
                .get(&after)
                .context("Missing required predecessor step")?;
            ensure!(
                prior.id != t.id && t.deps.contains(&prior.id),
                "Step {} on {} must directly depend on requested step {after} on {}",
                step.id,
                t.id,
                prior.id
            );
        }
    }
    Ok(())
}

/// Expose the live MCP configuration schema by reference. The manifest also
/// describes the upper bound on the caller's authority. The normal tool guards,
/// project license inventory, effect ledger and approvals remain mandatory.
pub fn tool_manifest(tool: &str, schema: &serde_json::Value) -> Option<serde_json::Value> {
    use sha2::{Digest, Sha256};
    let (area, _, _) = capability_catalog::AREAS
        .iter()
        .find(|(_, _, names)| names.contains(&tool))?;
    let roles = ALL_ROLES
        .into_iter()
        .filter(|r| r.may_call(tool))
        .map(|r| r.dir())
        .collect::<Vec<_>>();
    let schema_hash = Sha256::digest(serde_json::to_vec(schema).ok()?)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect::<String>();
    let (engine, platform) = if tool.starts_with("unity_") {
        ("unity-editor", "licensed-editor")
    } else if tool.starts_with("blender_") {
        ("blender", "installed-blender")
    } else {
        ("studio", "check-worker-capability")
    };
    let (output, policy) = match tool {
        "model_from_image" | "model_from_text" => ("model", "provider-receipt"),
        "image_generate" | "material_generate" | "sprite_frames_generate" => {
            ("image", "provider-receipt")
        }
        "audio_generate" | "sfx_generate" | "voice_dub" | "voice_lines_generate" => {
            ("audio", "provider-receipt")
        }
        "submit_for_review" => ("review-item", "accepted-artifact-hash"),
        "unity_run_tests" | "unity_compile" => ("test-evidence", "structured-check"),
        _ => ("tool-result", "validate-declared-output"),
    };
    Some(
        serde_json::json!({"version":1,"id":tool,"area":area,"roles":roles,"runtime":engine,
        "requires":platform,"license":"project-and-worker-policy","schema":"#/inputSchema",
        "schemaSha256":schema_hash,"reads":"project-sandbox","writes":"role-scope-intersect-approved-targets",
        "input":"mcp-arguments","output":output,"verification":policy,
        "cost":"enforce-provider-and-budget-policy","resume":"reconcile-existing-receipt-before-retry"}),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    fn fixture() -> (String, FeatureBlueprint) {
        let mut b = crate::blueprint::quick_edit_blueprint("layout");
        b.tasks[0].id = "layout".into();
        let mut other = b.tasks[0].clone();
        other.id = "dress".into();
        let step = Step {
            id: Uuid::new_v4(),
            module: "levels".into(),
            tools: vec!["level_generate".into()],
            intent: Intent::RequiredOutput,
            after: None,
        };
        let review = Step {
            id: Uuid::new_v4(),
            module: "review".into(),
            tools: vec![],
            intent: Intent::ManualReview,
            after: Some(step.id),
        };
        let path = "Assets/Map.json".to_string();
        b.tasks[0]
            .contract
            .outputs
            .push(crate::blueprint::contracts::Output {
                id: step.id.to_string(),
                path: path.clone(),
                media: "json".into(),
                version: 1,
            });
        b.tasks[0].contract.required_files.push(path);
        b.tasks[0].contract.steps.push(step.id);
        other.contract.steps.push(review.id);
        other.contract.checks.push("owner-review".into());
        other.deps.push("layout".into());
        b.tasks.push(other);
        (
            format!(
                "{}goal{}1. Levels — generate\n2. Review — user step: decide{}{}",
                super::super::PREFIX,
                super::super::STEPS,
                MANIFEST,
                serde_json::to_string(&[step, review]).unwrap()
            ),
            b,
        )
    }
    #[test]
    fn labels_cannot_replace_missing_outputs_or_manual_approval() {
        let (request, b) = fixture();
        b.to_dag().unwrap();
        validate_steps(&request, &b).unwrap();
        for mode in 0..4 {
            let mut broken = b.clone();
            match mode {
                0 => broken.tasks[0].contract.outputs.clear(),
                1 => broken.tasks[1].contract.checks.clear(),
                2 => broken.tasks[1].deps.clear(),
                _ => broken.tasks[0].contract.steps.clear(),
            }
            assert!(validate_steps(&request, &broken).is_err());
        }
    }
    #[test]
    fn tool_registry_is_versioned_and_never_grants_an_unknown_role() {
        for name in capability_catalog::tools() {
            let v = tool_manifest(name, &serde_json::json!({"type":"object"})).unwrap();
            assert_eq!(v["version"], 1);
            assert_eq!(v["schemaSha256"].as_str().unwrap().len(), 64);
            for r in ALL_ROLES {
                assert_eq!(
                    v["roles"].as_array().unwrap().iter().any(|n| n == r.dir()),
                    r.may_call(name)
                );
            }
        }
        assert!(tool_manifest("unknown", &serde_json::json!({})).is_none());
    }
}
