//! The two calls must refer to the same scene and generated probe set. Old
//! bridges reject the new action names before any destructive operation.
use super::{probe_plan, Bounds3};
use crate::{
    editor_session::EditorSession,
    unity::{CallOptions, UnityBridge},
};
use anyhow::{ensure, Context, Result};
use serde_json::{json, Value};
use std::path::Path;

enum Endpoint<'a> {
    Desktop(&'a EditorSession),
    Role(&'a UnityBridge, &'a CallOptions),
}

impl Endpoint<'_> {
    async fn request(&self, args: Value) -> Result<Value> {
        match self {
            Self::Desktop(session) => session.request("lighting_probes", args).await,
            Self::Role(bridge, opts) => bridge
                .call("lighting_probes", args, opts)
                .await?
                .into_result(),
        }
    }
}

fn validate_review(review: &Value, base: &Value, place: bool, desktop: bool) -> Result<()> {
    let hex = |field: &str, len: usize| {
        review[field]
            .as_str()
            .is_some_and(|v| v.len() == len && v.bytes().all(|b| b.is_ascii_hexdigit()))
    };
    let path = review["scene"]
        .as_str()
        .context("Refresh AgentBridge for guarded probes.")?;
    ensure!(
        path.starts_with("Assets/")
            && path.ends_with(".unity")
            && !path.contains([':', '\\'])
            && path.split('/').all(|p| !matches!(p, "" | "." | ".."))
            && base
                .get("scenePath")
                .is_none_or(|requested| requested == path)
            && review["op"] == if place { "place" } else { "clear" }
            && review["save"] == base["save"]
            && review["save"].is_boolean()
            && hex("guid", 32)
            && hex("dependency", 32)
            && hex("file", 64)
            && (hex("owned", 64) || (place && review["owned"] == ""))
            && ((hex("scope", 32) && hex("ticket", 32))
                || (!desktop
                    && base["scenePath"] == path
                    && review["scope"] == "batch"
                    && review["ticket"] == "batch")),
        "Cannot verify the target scene or generated probes. Inspect Unity before continuing."
    );
    Ok(())
}

fn validate_result(result: &Value, review: &Value) -> Result<()> {
    ensure!(
        result["review"] == *review
            && result["saved"] == review["save"]
            && if review["op"] == "clear" {
                result["removed"]
                    .as_u64()
                    .is_some_and(|n| (1..=2).contains(&n))
            } else {
                result["lightProbes"]
                    .as_u64()
                    .is_some_and(|n| (1..=10000).contains(&n))
                    && result["reflectionProbes"].as_u64().is_some_and(|n| n <= 64)
            },
        "Probe changes unconfirmed. Inspect Unity before continuing. No automatic retry."
    );
    Ok(())
}

async fn run(
    endpoint: Endpoint<'_>,
    base: Value,
    grid: Option<(f32, &[f32], usize, f32)>,
) -> Result<Value> {
    let mut query = base.clone();
    query["action"] = json!(if grid.is_some() {
        "reviewPlace"
    } else {
        "reviewClear"
    });
    let info = endpoint.request(query).await?;
    let review = &info["review"];
    validate_review(
        review,
        &base,
        grid.is_some(),
        matches!(&endpoint, Endpoint::Desktop(_)),
    )?;
    let mut args = base;
    args["review"] = review.clone();
    if let Some((spacing, heights, max_probes, reflection_cell)) = grid {
        ensure!(
            info["scene"] == review["scene"],
            "Probe bounds came from another scene."
        );
        let bounds: Bounds3 = serde_json::from_value(info["bounds"].clone())
            .context("The Editor returned no scene bounds.")?;
        let rooms: Vec<Bounds3> = serde_json::from_value(info["rooms"].clone())?;
        let mut plan = probe_plan(
            &bounds,
            spacing,
            heights,
            max_probes,
            &rooms,
            reflection_cell,
        )?;
        plan.reflection.truncate(super::MAX_REFLECTION_PROBES);
        args["action"] = json!("placeReviewed");
        args["plan"] = serde_json::to_value(&plan)?;
        let mut result = endpoint.request(args).await?;
        validate_result(&result, review)?;
        result["spacing"] = json!(plan.spacing);
        result["columns"] = json!(plan.columns.len());
        result["rooms"] = json!(rooms.len());
        Ok(result)
    } else {
        args["action"] = json!("clearReviewed");
        let result = endpoint.request(args).await?;
        validate_result(&result, review)?;
        Ok(result)
    }
}

pub async fn place_probes(
    bridge: &UnityBridge,
    opts: &CallOptions,
    base: Value,
    spacing: f32,
    heights: &[f32],
    max_probes: usize,
    reflection_cell: f32,
) -> Result<Value> {
    run(
        Endpoint::Role(bridge, opts),
        base,
        Some((spacing, heights, max_probes, reflection_cell)),
    )
    .await
}

pub async fn clear_probes(bridge: &UnityBridge, opts: &CallOptions, base: Value) -> Result<Value> {
    run(Endpoint::Role(bridge, opts), base, None).await
}

pub async fn edit_attached_probes(root: &Path, spacing: Option<f32>) -> Result<Value> {
    let session = EditorSession::attach(root).await?;
    let heights = [1.0, 3.0];
    run(
        Endpoint::Desktop(&session),
        json!({"save":true}),
        spacing.map(|s| (s, &heights[..], 3000, 30.0)),
    )
    .await
}

#[cfg(test)]
mod tests {
    use super::*;

    fn review() -> Value {
        json!({"scene":"Assets/Pier.unity","op":"place","guid":"1".repeat(32),
            "scope":"2".repeat(32),"dependency":"3".repeat(32),"file":"4".repeat(64),"ticket":"5".repeat(32),"owned":"","save":true})
    }

    #[test]
    fn no_old_bridge_scene_switch_or_implicit_batch_fallback() {
        let base = json!({"scenePath":"Assets/Pier.unity","save":true});
        let v = review();
        validate_review(&v, &base, true, true).unwrap();
        assert!(validate_review(&Value::Null, &base, true, true).is_err());
        for (key, value) in [
            ("scene", json!("Assets/Other.unity")),
            ("scope", json!("batch")),
            ("op", json!("clear")),
            ("save", json!(false)),
            ("dependency", Value::Null),
            ("guid", json!("bad")),
        ] {
            let mut changed = v.clone();
            changed[key] = value;
            assert!(validate_review(&changed, &base, true, true).is_err());
        }
        let mut batch = v;
        batch["scope"] = json!("batch");
        batch["ticket"] = json!("batch");
        validate_review(&batch, &base, true, false).unwrap();
        assert!(validate_review(&batch, &json!({"save":true}), true, false).is_err());
    }

    #[test]
    fn clear_requires_owned_targets_and_identical_save_receipt() {
        let base = json!({"save":true});
        let mut v = review();
        v["op"] = json!("clear");
        assert!(validate_review(&v, &base, false, true).is_err());
        v["owned"] = json!("f".repeat(64));
        validate_review(&v, &base, false, true).unwrap();
        let mut response = json!({"review":v,"removed":2,"saved":true});
        validate_result(&response, &v).unwrap();
        response["saved"] = json!(false);
        assert!(validate_result(&response, &v).is_err());
        response["saved"] = json!(true);
        response["review"]["owned"] = json!("e".repeat(64));
        assert!(validate_result(&response, &v).is_err());
    }
}
