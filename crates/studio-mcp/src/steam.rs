//! `steam_achievements`: read and edit `Design/steam/achievements.toml` (Steam achievements +
//! stats) in the agent's worktree and regenerate the kit's `SteamIds.g.cs`.
//!
//! Wiring: `unity_extra::{list, dispatch, names}` chain to this module. Role allowlists live in
//! `studio-core/src/roles.rs`; writes go through `Ctx::write_path` (UnitySystems may write
//! `Design/steam/**` and the kit's scripts; QA can only list/validate).

use crate::unity_extra::ExtraTool;
use crate::Ctx;
use anyhow::{bail, Context, Result};
use serde_json::{json, Value};
use std::sync::Arc;
use studio_core::steam::{self, AchievementDef, StatDef, SteamDefinitions};

fn obj(props: Value, required: &[&str]) -> Value {
    json!({"type": "object", "properties": props, "required": required, "additionalProperties": false})
}

pub const TOOLS: &[ExtraTool] = &[ExtraTool {
    name: "steam_achievements",
    description: "Steam achievements & stats for this game (Design/steam/achievements.toml). list: definitions + validation; validate: Steam-rule check (API names, display names, progress stats/thresholds, permissions, icon sizes, the 100-achievement starting limit); upsert_stat / upsert_achievement: add or replace by API name (achievements with stat+threshold unlock themselves when Stats reaches the threshold); remove_achievement / remove_stat; set_app_id; generate: rewrite Assets/_Project/Scripts/Starter/Steam/Generated/SteamIds.g.cs (also done after every edit when the steam starter kit is installed). Game code then uses Achievements.Unlock(SteamIds.Achievement.X) / Stats.Add(SteamIds.Stat.y, 1). Icons: Design/steam/icons/<API_NAME>.png (256x256) are picked up by name. Uploading the definitions to Steamworks is a manual step for the developer (Ship → Steamworks → Export).",
    schema: || {
        obj(
            json!({
                "action": {"type":"string","enum":["list","validate","upsert_stat","upsert_achievement","remove_achievement","remove_stat","set_app_id","generate"]},
                "id": {"type":"string","description":"API name for remove_*"},
                "appId": {"type":"integer","description":"set_app_id (480 = Spacewar test app)"},
                "achievement": {"type":"object","description":"upsert_achievement","properties":{
                    "id":{"type":"string"},"name":{"type":"string"},"description":{"type":"string"},"hidden":{"type":"boolean"},
                    "icon":{"type":"string"},"icon_locked":{"type":"string"},"stat":{"type":"string"},"threshold":{"type":"number"},
                    "set_by":{"type":"string","enum":["client","game_server","official_game_server"]},
                    "localized":{"type":"object","description":"language -> {name, description} (Steam language API names: french, german, schinese …)"}
                },"required":["id","name"]},
                "stat": {"type":"object","description":"upsert_stat","properties":{
                    "id":{"type":"string"},"kind":{"type":"string","enum":["int","float","avgrate"]},"display":{"type":"string"},
                    "default":{"type":"number"},"min":{"type":"number"},"max":{"type":"number"},"increment_only":{"type":"boolean"},
                    "max_change":{"type":"number"},"aggregated":{"type":"boolean"},"window":{"type":"number"},
                    "set_by":{"type":"string","enum":["client","game_server","official_game_server"]}
                },"required":["id"]}
            }),
            &["action"],
        )
    },
}];

pub fn contains(name: &str) -> bool {
    TOOLS.iter().any(|t| t.name == name)
}

fn summary(root: &std::path::Path, d: &SteamDefinitions) -> Value {
    let issues = steam::validate(d, Some(root));
    json!({
        "file": steam::DEFINITIONS,
        "appId": d.app_id,
        "stats": d.stats,
        "achievements": d.achievements.iter().map(|a| {
            let (icon, _) = steam::effective_icons(Some(root), a);
            json!({"id": a.id, "name": a.name, "description": a.description, "hidden": a.hidden, "stat": a.stat, "threshold": a.threshold, "icon": icon})
        }).collect::<Vec<_>>(),
        "errors": issues.iter().filter(|i| i.error).map(|i| i.message.clone()).collect::<Vec<_>>(),
        "warnings": issues.iter().filter(|i| !i.error).map(|i| i.message.clone()).collect::<Vec<_>>(),
        "kitInstalled": root.join(steam::KIT_ASMDEF).is_file(),
    })
}

/// Save (refused when there are validation errors) and regenerate the C# ids when the kit is in.
fn save(ctx: &Ctx, d: &SteamDefinitions) -> Result<Value> {
    ctx.write_path(steam::DEFINITIONS)?;
    let root = &ctx.worktree;
    d.save(root)?;
    let generated = if root.join(steam::KIT_ASMDEF).is_file() {
        ctx.write_path(steam::GENERATED_CS)?;
        Some(steam::write_generated(root, d)?)
    } else {
        None
    };
    let mut v = summary(root, d);
    v["saved"] = json!(true);
    v["generated"] = json!(generated.map(|_| steam::GENERATED_CS));
    if v["kitInstalled"] == json!(false) {
        v["hint"] = json!("install the steam starter kit (unity_starter_kit_install kit=steam), then call generate");
    }
    Ok(v)
}

pub async fn run(ctx: Arc<Ctx>, name: &str, a: Value) -> Result<Value> {
    if name != "steam_achievements" {
        bail!("unknown tool {name}");
    }
    let action = a.get("action").and_then(Value::as_str).context("action is required")?;
    let root = ctx.worktree.clone();
    let mut d = SteamDefinitions::load(&root)?;
    match action {
        "list" | "validate" => Ok(summary(&root, &d)),
        "upsert_stat" => {
            let s: StatDef = serde_json::from_value(a.get("stat").cloned().context("stat is required")?).context("stat")?;
            d.upsert_stat(s);
            save(&ctx, &d)
        }
        "upsert_achievement" => {
            let x: AchievementDef = serde_json::from_value(a.get("achievement").cloned().context("achievement is required")?).context("achievement")?;
            d.upsert_achievement(x);
            save(&ctx, &d)
        }
        "remove_achievement" => {
            let id = a.get("id").and_then(Value::as_str).context("id is required")?;
            if !d.remove_achievement(id) {
                bail!("no achievement `{id}`");
            }
            save(&ctx, &d)
        }
        "remove_stat" => {
            let id = a.get("id").and_then(Value::as_str).context("id is required")?;
            if !d.remove_stat(id)? {
                bail!("no stat `{id}`");
            }
            save(&ctx, &d)
        }
        "set_app_id" => {
            let id = a.get("appId").and_then(Value::as_u64).filter(|v| *v > 0 && *v <= u32::MAX as u64).context("appId must be a positive integer")?;
            d.app_id = id as u32;
            save(&ctx, &d)
        }
        "generate" => {
            ctx.write_path(steam::GENERATED_CS)?;
            let p = steam::write_generated(&root, &d)?;
            Ok(json!({"generated": p.strip_prefix(&root).unwrap_or(&p).to_string_lossy().replace('\\', "/")}))
        }
        other => bail!("unknown action `{other}`"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn schema_is_an_object_and_roles_are_wired() {
        let t = &TOOLS[0];
        assert_eq!((t.schema)()["type"], "object");
        assert!(studio_core::Role::UnitySystems.may_call("steam_achievements"));
        assert!(studio_core::Role::QaTelemetry.may_call("steam_achievements"));
        assert!(!studio_core::Role::AudioSound.may_call("steam_achievements"));
        assert!(contains("steam_achievements") && !contains("nope"));
    }

    #[test]
    fn tool_shaped_json_deserializes_into_definitions() {
        let a: AchievementDef = serde_json::from_value(json!({"id":"WIN_10","name":"Veteran","stat":"wins","threshold":10,"set_by":"client","localized":{"french":{"name":"Vétéran"}}})).unwrap();
        assert_eq!(a.threshold, Some(10.0));
        assert_eq!(a.localized["french"].name, "Vétéran");
        let s: StatDef = serde_json::from_value(json!({"id":"wins","kind":"int","max":1000})).unwrap();
        assert_eq!(s.kind, steam::StatKind::Int);
        assert!(serde_json::from_value::<StatDef>(json!({"id":"x","kind":"double"})).is_err());
    }
}
