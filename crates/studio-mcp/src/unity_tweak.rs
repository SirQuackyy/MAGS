//! Live tweak + game-feel tools (com.studio.agentbridge 0.7.0) for Unity Systems:
//! `tweak_list`, `tweak_set` and `feel_apply`. See `studio_core::tweak`.
//!
//! * `tweak_set` coerces values against a fresh `tweak_list` (same clamping as the bridge and the
//!   studio's Tweak panel), so the agent gets precise errors and the user sees the change live.
//!   Play-mode changes are offered to the user to keep when Play Mode ends — never persisted silently.
//! * `feel_apply` validates the target/events, then records every file the bridge wrote outside
//!   the role allowlist (preset asset, particle material, the edited prefab/scene) so the
//!   post-turn sweep and the merge gate keep them.
//!
//! Wiring: `unity_extra::{list, dispatch, names}` chain to this module.

use crate::unity_extra::ExtraTool;
use crate::Ctx;
use anyhow::{bail, Context, Result};
use serde_json::{json, Value};
use std::sync::Arc;
use studio_core::tweak::{self, Change, TweakList, TweakTarget};
use studio_core::Role;

fn obj(props: Value, required: &[&str]) -> Value {
    json!({"type": "object", "properties": props, "required": required, "additionalProperties": false})
}

pub const TOOLS: &[ExtraTool] = &[
    ExtraTool {
        name: "tweak_list",
        description: "List [Tweakable(min, max, step, group)] fields in the open Editor with current values, ranges and their target key: live objects while in Play Mode, open scenes + ScriptableObject assets (and optionally prefabs) in Edit Mode. Mark new gameplay numbers [Tweakable] (using Studio.Tweaks;) so the developer can tune them live in the studio's Tweak panel.",
        schema: || obj(json!({
            "filter": {"type": "string", "description": "substring of an object/asset label, key or group"},
            "includePrefabs": {"type": "boolean", "description": "Edit Mode: also scan prefabs (slower)"}
        }), &[]),
    },
    ExtraTool {
        name: "tweak_set",
        description: "Set [Tweakable] fields: {target: <key from tweak_list>, field, value} or {changes: [...]}. Values are clamped to the field's range and snapped to its step (numbers, ints, bools, enum names, [r,g,b,a] or \"#RRGGBB\" colours, [x,y,z] vectors). Play Mode: applied live — when Play Mode ends the developer chooses which changes to keep. Edit Mode: applied with Undo; the scene/asset is marked dirty (save: true saves assets and scenes without other unsaved edits).",
        schema: || obj(json!({
            "target": {"type": "string", "description": "target key from tweak_list"},
            "field": {"type": "string"},
            "value": {"description": "new value"},
            "changes": {"type": "array", "items": {"type": "object", "properties": {"target": {"type": "string"}, "field": {"type": "string"}, "value": {}}, "required": ["target", "field", "value"]}},
            "save": {"type": "boolean", "description": "Edit Mode only: save the changed assets/scenes"}
        }), &[]),
    },
    ExtraTool {
        name: "feel_apply",
        description: "Add game feel (\"juice\") to a prefab or scene object with the feel starter kit (install it first: unity_starter_kit_install kit=feel, then unity_compile): FeelPlayer + a FeelPreset asset, SquashStretch, ImpactFlash, ParticleBurst (pipeline-matching particle material), CameraShake on the scene camera, and wires matching UnityEvents (onDamaged/onHit→hit, onJump, onLand, onPickup/onCollect, onDied/onDeath) to FeelPlayer.PlayHit/…; jump/land on IsGrounded controllers get FeelMotionEvents; C# events get a generated hook script (add it after compiling). Every feel value is [Tweakable].",
        schema: || obj(json!({
            "target": {"type": "string", "description": "Assets/…/X.prefab, Assets/…/X.prefab:Child/Path or Assets/…/Level.unity:Root/Object"},
            "events": {"type": "array", "items": {"type": "string", "enum": ["hit", "jump", "land", "pickup", "death"]}, "description": "default: all five"},
            "intensity": {"type": "number", "description": "0–3 master intensity (1 default, 0.5 subtle, 2 arcade)"},
            "presetPath": {"type": "string", "description": "Assets/…/<Name>.asset (default Assets/_Project/Settings/Feel/<Object>Feel.asset)"},
            "writeHooks": {"type": "boolean", "description": "generate a hook script for C# events (default true)"}
        }), &["target"]),
    },
];

/// Roles that should get each tool (mirror this in `studio-core/src/roles.rs`).
#[cfg_attr(not(test), allow(dead_code))]
pub const ROLE_TOOLS: &[(Role, &[&str])] = &[(Role::UnitySystems, &["tweak_list", "tweak_set", "feel_apply"])];

pub fn contains(name: &str) -> bool {
    TOOLS.iter().any(|t| t.name == name)
}

fn s<'a>(a: &'a Value, k: &str) -> Option<&'a str> {
    a.get(k).and_then(Value::as_str).filter(|s| !s.is_empty())
}

/// `{target, field, value}` / `{changes:[...]}` → coerced changes against the listed fields.
pub fn build_changes(list: &TweakList, a: &Value) -> Result<Vec<Change>> {
    let items: Vec<&Value> = match a.get("changes").and_then(Value::as_array) {
        Some(list) if !list.is_empty() => list.iter().collect(),
        Some(_) => bail!("changes is empty"),
        None => vec![a],
    };
    if items.len() > tweak::MAX_CHANGES {
        bail!("at most {} changes per call", tweak::MAX_CHANGES);
    }
    items
        .into_iter()
        .map(|c| {
            let target = c.get("target").context("each change needs target (the key from tweak_list)")?;
            let key = match target {
                Value::String(k) => k.clone(),
                Value::Object(_) => serde_json::from_value::<TweakTarget>(target.clone()).context("bad target object")?.key(),
                _ => bail!("target must be the key string from tweak_list"),
            };
            let field = s(c, "field").context("each change needs field")?;
            let value = c.get("value").context("each change needs value")?;
            list.change(&key, field, value)
        })
        .collect()
}

pub async fn run(ctx: Arc<Ctx>, name: &str, a: Value) -> Result<Value> {
    let mut opts = ctx.bridge_opts(30);
    opts.allow_batch = false; // live Editor only (Play Mode values, open scenes)
    match name {
        "tweak_list" => {
            let mut args = json!({ "includePrefabs": a.get("includePrefabs").and_then(Value::as_bool).unwrap_or(false) });
            if let Some(f) = s(&a, "filter") {
                args["filter"] = json!(f);
            }
            let mut r = ctx.bridge().call("tweak_list", args, &opts).await?.into_result()?;
            if r["targets"].as_array().is_some_and(Vec::is_empty) {
                r["note"] = json!("nothing is [Tweakable] yet — add `using Studio.Tweaks;` and [Tweakable(min, max, step, \"Group\")] to serialized fields, then unity_compile");
            }
            Ok(r)
        }
        "tweak_set" => {
            let list: TweakList = serde_json::from_value(ctx.bridge().call("tweak_list", json!({}), &opts).await?.into_result()?).context("unexpected tweak_list result")?;
            let changes = build_changes(&list, &a)?;
            let mut args = tweak::set_request(&changes)?;
            if a.get("save").and_then(Value::as_bool) == Some(true) {
                args["save"] = json!(true);
            }
            let mut r = ctx.bridge().call("tweak_set", args, &opts).await?.into_result()?;
            r["note"] = json!(if list.playing {
                "applied live; when Play Mode ends the developer decides which changes to keep (Tweak panel)"
            } else {
                "applied with Undo; the scene/asset is dirty until saved"
            });
            Ok(r)
        }
        "feel_apply" => {
            let (target, args) = tweak::feel_apply_args(&a)?;
            ctx.read_path(target.asset_path())?;
            if let Some(p) = args["presetPath"].as_str() {
                ctx.read_path(p)?;
            }
            let mut r = ctx.bridge().call("feel_apply", args, &ctx.bridge_opts(180)).await?.into_result()?;
            let written: Vec<String> = r["written"].as_array().map(|w| w.iter().filter_map(|v| v.as_str().map(String::from)).collect()).unwrap_or_default();
            if let Some(idea) = ctx.idea.as_deref() {
                studio_core::forge::record_bridge_paths(&ctx.db, idea, ctx.role, &written)?;
            }
            let dotween = ctx.worktree.join("Assets/Plugins/Demigiant/DOTween").is_dir();
            if dotween {
                r["dotween"] = json!("DOTween is in this project — use it for bespoke tweens if you prefer; the feel kit itself does not depend on it");
            }
            r["next"] = json!("unity_compile, then play: tune the values live in the studio's Tweak panel (Feel section) or with tweak_set");
            Ok(r)
        }
        other => bail!("unknown tool `{other}`"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn list() -> TweakList {
        serde_json::from_value(json!({
            "playing": false,
            "targets": [{
                "target": {"kind": "prefab", "path": "Assets/_Project/Prefabs/Player.prefab", "object": "", "component": "Game.PlayerController", "index": 0, "occurrence": 0},
                "key": "prefab|Assets/_Project/Prefabs/Player.prefab||Game.PlayerController|0|0",
                "label": "Player (PlayerController, prefab)", "type": "PlayerController",
                "fields": [
                    {"field": "jumpHeight", "label": "Jump Height", "group": "Jump", "kind": "float", "value": 3.2, "min": 0.0, "max": 20.0, "step": 0.1},
                    {"field": "glide", "label": "Glide", "kind": "bool", "value": false}
                ]
            }]
        }))
        .unwrap()
    }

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
        assert!(!Role::QaTelemetry.may_call("tweak_set"));
    }

    #[test]
    fn changes_are_coerced_against_the_listed_fields() {
        let l = list();
        let key = l.targets[0].key.clone();
        let one = build_changes(&l, &json!({"target": key, "field": "jumpHeight", "value": 99})).unwrap();
        assert_eq!(one.len(), 1);
        assert_eq!(one[0].value, json!(20.0));
        let many = build_changes(&l, &json!({"changes": [
            {"target": key, "field": "jumpHeight", "value": "4.44"},
            {"target": l.targets[0].target, "field": "glide", "value": 1}
        ]}))
        .unwrap();
        assert_eq!(many.iter().map(|c| c.value.clone()).collect::<Vec<_>>(), vec![json!(4.4), json!(true)]);
        assert!(build_changes(&l, &json!({"target": key, "field": "speed", "value": 1})).is_err());
        assert!(build_changes(&l, &json!({"target": key, "field": "jumpHeight"})).is_err());
        assert!(build_changes(&l, &json!({"field": "jumpHeight", "value": 1})).is_err());
        assert!(build_changes(&l, &json!({"changes": []})).is_err());
        assert!(build_changes(&l, &json!({"target": 5, "field": "jumpHeight", "value": 1})).is_err());
    }
}
