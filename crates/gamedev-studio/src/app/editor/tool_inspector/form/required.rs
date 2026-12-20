//! Conditional inputs enforced by the installed Studio MCP handlers.
//! These supplement the advertised schema. Runtime preflight, grants and
//! approval are still checked separately. Each group needs one of its fields.
use serde_json::{Map, Value};

pub(super) type Groups = &'static [&'static [&'static str]];

fn action_groups(tool: &str, action: &str) -> Groups {
    match (tool, action) {
        (
            "ability_design"
            | "animator_spec"
            | "camera_rig"
            | "cutscene_script"
            | "lighting_presets"
            | "vfx_presets"
            | "sprite_frames_generate",
            "get",
        )
        | ("difficulty_profile", "get" | "new" | "apply")
        | ("level_sketch", "get" | "new" | "export")
        | ("sprite_frames_generate", "plan" | "reprocess") => &[&["name"]],
        ("ability_design" | "camera_rig", "validate" | "save") => &[&["toml", "set"]],
        ("ability_balance", _) => &[&["name", "toml"]],
        ("animator_spec", "validate" | "save") => &[&["toml", "spec"]],
        ("shader_preview", _) => &[&["material", "shader"]],
        ("rig_setup", _) => &[&["name", "rig"]],
        ("backlog", "add") => &[&["prompt"]],
        ("camera_rig", "from_preset") => &[&["preset"]],
        ("camera_rig", "keep_live") => &[&["name"], &["rig"], &["field"], &["value"]],
        ("camera_rig_live", "set") => &[&["rig"], &["field"], &["value"]],
        ("camera_rig_live", "state") => &[&["rig"]],
        ("cutscene_script", "validate" | "save") => &[&["toml", "script"]],
        ("data_table", "import") => &[&["path"]],
        ("difficulty_profile", "set") => &[&["name"], &["profile"]],
        ("difficulty_profile", "validate") => &[&["profile"]],
        ("dressing_apply", "remove") => &[&["id"]],
        ("dressing_apply", "" | "apply") => &[&["id", "plan"]],
        ("environment_live", "set_time") => &[&["hour"]],
        ("environment_live", "set_weather") => &[&["weather"]],
        ("environment_spec", "get" | "validate" | "save" | "preview" | "timeline" | "events") => {
            &[&["name", "preset", "spec", "toml"]]
        }
        ("feel_profile", "derive" | "save" | "apply") => &[&["design", "preset", "name"]],
        ("items_design", "set")
        | ("vfx_presets", "validate" | "save")
        | ("music_project" | "surface_audio_map" | "sprite_frames_generate", "save") => {
            &[&["toml"]]
        }
        ("items_design", "upsert") => &[&["kind"], &["entry"]],
        ("level_sketch", "set") => &[&["name"], &["rows"]],
        ("level_sketch", "paint") => &[&["name"], &["ops"]],
        ("level_sketch", "import_image") => &[&["name"], &["image"]],
        ("lipsync_map", "get") => &[&["character"]],
        ("lipsync_map", "detect") => &[&["target", "blendShapes"]],
        ("lipsync_map", "set") => &[&["mapping"]],
        ("material_library", "create") => &[&["spec"]],
        ("material_library", "apply") => &[&["materialPath"]],
        ("sprite_frames_generate", "new") => &[&["name"], &["base"]],
        ("sprite_frames_generate", "run") => &[&["name"], &["maxImages"]],
        ("steam_achievements", "upsert_stat") => &[&["stat"]],
        ("steam_achievements", "upsert_achievement") => &[&["achievement"]],
        ("steam_achievements", "remove_stat" | "remove_achievement") => &[&["id"]],
        ("steam_achievements", "set_app_id") => &[&["appId"]],
        ("ui_flow", "set") => &[&["flow"]],
        ("ui_flow", "set_screen" | "remove_screen") => &[&["screen"]],
        ("ui_flow", "add_edge") => &[&["from"], &["to"], &["trigger"]],
        ("ui_flow", "remove_edge") => &[&["from"], &["to"]],
        ("unity_localization_tables", "import") => &[&["data"]],
        ("vehicle_profile", "get" | "estimate" | "save") => &[&["name", "preset", "profile"]],
        ("vfx_presets", "new") => &[&["name"], &["preset"]],
        _ => &[],
    }
}

pub(super) fn selector(tool: &str, field: &str) -> bool {
    matches!(
        (tool, field),
        ("ai_tree_check", "catalog")
            | ("blender_queue_lock", "listTools")
            | ("dressing_plan", "probe")
            | ("golden_compare", "run")
    )
}

pub(super) fn groups(tool: &str, value: impl Fn(&str) -> Option<Value>) -> Groups {
    let enabled = |key| value(key).as_ref().and_then(Value::as_bool) == Some(true);
    match tool {
        "ai_tree_check" if !enabled("catalog") => &[&["path", "tree"]],
        "blender_queue_lock" if !enabled("listTools") => &[&["tool"]],
        "cloth_setup" | "ragdoll_build" => &[&["prefab", "target"]],
        "dressing_plan" if !enabled("probe") => &[&["bounds", "layout", "room", "target"]],
        "dressing_probe" => &[&["bounds", "target"]],
        "extmodels_import" => match value("source").as_ref().and_then(Value::as_str) {
            Some("fab") => &[&["listingUrl"], &["title"], &["author"], &["file"]],
            Some("sketchfab" | "polypizza") => &[&["id"]],
            _ => &[],
        },
        "golden_compare" if value("run").as_ref().and_then(Value::as_str).is_none() => {
            &[&["baseline"], &["capture"]]
        }
        "unity_level_build" => &[&["layout", "layoutPath"]],
        "reverb_zones_build" => &[&["layout", "rooms"]],
        "sprite_tool" => &[&["input", "inputs"]],
        "unity_sprite_animation" => &[&["path", "sprites"]],
        "unity_sprite_slice" => &[&["grid", "rects"]],
        _ => action_groups(
            tool,
            value("action")
                .as_ref()
                .and_then(Value::as_str)
                .unwrap_or(""),
        ),
    }
}

fn provided(tool: &str, field: &str, value: &Value) -> bool {
    match (tool, field) {
        ("unity_sprite_animation", "sprites") | ("sprite_tool", "inputs") => {
            value.as_array().is_some_and(|items| !items.is_empty())
        }
        _ => !value.is_null(),
    }
}

pub(super) fn check(tool: &str, args: &Map<String, Value>) -> Result<(), String> {
    let action = args.get("action").and_then(Value::as_str).unwrap_or("");
    for group in groups(tool, |field| args.get(field).cloned()) {
        if !group.iter().any(|key| {
            args.get(*key)
                .is_some_and(|value| provided(tool, key, value))
        }) {
            return Err(format!("Provide {}", group.join(" or ")));
        }
    }
    let field = |key: &str| args.get(key).unwrap_or(&Value::Null);
    match (tool, action) {
        ("environment_live", "set_time")
            if !field("hour")
                .as_f64()
                .is_some_and(|hour| (0.0..24.0).contains(&hour)) =>
        {
            Err("Use an hour from 0 up to, but below, 24".into())
        }
        ("ui_flow", "remove_screen")
            if !field("screen")
                .as_str()
                .is_some_and(|id| !id.trim().is_empty()) =>
        {
            Err("Enter the screen ID as a quoted JSON string".into())
        }
        ("ui_flow", "set_screen") if !field("screen").is_object() => {
            Err("Enter the screen definition as a JSON object".into())
        }
        ("unity_localization_tables", "import") if !field("data")["collections"].is_array() => {
            Err("Include a collections array in data".into())
        }
        ("steam_achievements", "set_app_id")
            if !field("appId")
                .as_u64()
                .is_some_and(|id| (1..=u32::MAX as u64).contains(&id)) =>
        {
            Err("Enter an app ID from 1 to 4294967295".into())
        }
        _ => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn check_draft(tool: &str, args: Value) -> Result<(), String> {
        check(tool, args.as_object().unwrap())
    }

    #[test]
    fn action_change_invalidates_a_previous_preview_and_keeps_alternatives() {
        assert!(check_draft("ability_design", json!({"action":"template"})).is_ok());
        assert_eq!(
            check_draft("ability_design", json!({"action":"save"})).unwrap_err(),
            "Provide toml or set"
        );
        for args in [
            json!({"action":"save","toml":"draft"}),
            json!({"action":"save","set":{}}),
        ] {
            assert!(check_draft("ability_design", args).is_ok());
        }
        assert!(check_draft("ability_design", json!({"action":"get","toml":"held"})).is_err());
        assert!(check_draft("dressing_apply", json!({})).is_err());
        assert!(check_draft("dressing_apply", json!({"action":"list"})).is_ok());
        assert!(check_draft(
            "camera_rig_live",
            json!({"action":"set","rig":"a","field":"fov","value":null})
        )
        .is_err());
        assert!(check_draft("camera_rig_live", json!({"action":"state","rig":"a"})).is_ok());
        assert!(check_draft("sprite_frames_generate", json!({"action":"run","name":"a"})).is_err());
        assert!(check_draft(
            "sprite_frames_generate",
            json!({"action":"plan","name":"a"})
        )
        .is_ok());
    }

    #[test]
    fn conditional_types_ranges_and_optional_defaults_match_handlers() {
        for (tool, invalid, valid) in [
            (
                "environment_live",
                json!({"action":"set_time","hour":24}),
                json!({"action":"set_time","hour":0}),
            ),
            (
                "steam_achievements",
                json!({"action":"set_app_id","appId":4294967296_u64}),
                json!({"action":"set_app_id","appId":4294967295_u64}),
            ),
            (
                "unity_localization_tables",
                json!({"action":"import","data":{}}),
                json!({"action":"import","data":{"collections":[]}}),
            ),
            (
                "ui_flow",
                json!({"action":"remove_screen","screen":{}}),
                json!({"action":"remove_screen","screen":"hud"}),
            ),
            (
                "ui_flow",
                json!({"action":"set_screen","screen":"hud"}),
                json!({"action":"set_screen","screen":{"id":"hud"}}),
            ),
            (
                "ui_flow",
                json!({"action":"add_edge","from":"a","to":"b"}),
                json!({"action":"remove_edge","from":"a","to":"b"}),
            ),
            (
                "material_library",
                json!({"action":"apply"}),
                json!({"action":"apply","materialPath":"Assets/A.mat"}),
            ),
            (
                "level_sketch",
                json!({"action":"paint","name":"Lab"}),
                json!({"action":"paint","name":"Lab","ops":[]}),
            ),
            (
                "music_project",
                json!({"action":"save"}),
                json!({"action":"get"}),
            ),
        ] {
            assert!(check_draft(tool, invalid).is_err(), "{tool}");
            assert!(check_draft(tool, valid).is_ok(), "{tool}");
        }
    }

    #[test]
    fn non_action_selectors_match_installed_forms_and_preserve_existing_options() {
        let forms: Value = serde_json::from_str(include_str!("../forms.json")).unwrap();
        for (tool, absent, error, present) in [
            (
                "ai_tree_check",
                json!({"catalog":false}),
                "Provide path or tree",
                json!({"catalog":true}),
            ),
            (
                "ai_tree_check",
                json!({}),
                "Provide path or tree",
                json!({"tree":{"name":"Sentry"}}),
            ),
            (
                "blender_queue_lock",
                json!({"listTools":false}),
                "Provide tool",
                json!({"listTools":true}),
            ),
            (
                "cloth_setup",
                json!({"preset":"cape"}),
                "Provide prefab or target",
                json!({"preset":"cape","prefab":"Assets/Cape.prefab"}),
            ),
            (
                "ragdoll_build",
                json!({}),
                "Provide prefab or target",
                json!({"target":"Actor"}),
            ),
            (
                "dressing_plan",
                json!({"theme":"lab","probe":false}),
                "Provide bounds or layout or room or target",
                json!({"theme":"lab","probe":true}),
            ),
            (
                "dressing_probe",
                json!({}),
                "Provide bounds or target",
                json!({"target":"Beacon Room"}),
            ),
            (
                "extmodels_import",
                json!({"source":"fab","id":"wrong-source","title":"Lantern"}),
                "Provide listingUrl",
                json!({"source":"fab","listingUrl":"https://fab.com/listings/fixture",
                    "title":"Lantern","author":"Artist","file":"Downloads/Lantern.glb"}),
            ),
            (
                "extmodels_import",
                json!({"source":"polypizza","file":"Model.glb"}),
                "Provide id",
                json!({"source":"polypizza","id":"catalog-id"}),
            ),
            (
                "extmodels_import",
                json!({"source":"sketchfab"}),
                "Provide id",
                json!({"source":"sketchfab","id":"catalog-id"}),
            ),
            (
                "golden_compare",
                json!({"baseline":"Base.png"}),
                "Provide capture",
                json!({"baseline":"Base.png","capture":"Take.png"}),
            ),
            (
                "golden_compare",
                json!({"capture":"Take.png"}),
                "Provide baseline",
                json!({"run":"capture-42"}),
            ),
            (
                "unity_level_build",
                json!({}),
                "Provide layout or layoutPath",
                json!({"layoutPath":"Design/map.json"}),
            ),
            (
                "reverb_zones_build",
                json!({"plan":true}),
                "Provide layout or rooms",
                json!({"plan":true,"layout":"Design/map.json"}),
            ),
            (
                "sprite_tool",
                json!({"op":"trim","inputs":[]}),
                "Provide input or inputs",
                json!({"op":"trim","inputs":[],"input":"Assets/Hero.png"}),
            ),
            (
                "unity_sprite_animation",
                json!({"sprites":[]}),
                "Provide path or sprites",
                json!({"sprites":["Assets/Hero.png#Idle"]}),
            ),
            (
                "unity_sprite_slice",
                json!({"path":"Assets/Hero.png"}),
                "Provide grid or rects",
                json!({"path":"Assets/Hero.png","grid":{"cellWidth":32,"cellHeight":32}}),
            ),
        ] {
            let props = &forms[tool]["properties"];
            for input in [&absent, &present] {
                let active = groups(tool, |field| input.get(field).cloned());
                for field in active.iter().flat_map(|group| group.iter()) {
                    assert!(props.get(*field).is_some(), "missing field {tool}.{field}");
                }
            }
            assert_eq!(check_draft(tool, absent).unwrap_err(), error, "{tool}");
            assert!(check_draft(tool, present).is_ok(), "{tool}");
        }
        for (tool, switch) in [
            ("ai_tree_check", "catalog"),
            ("blender_queue_lock", "listTools"),
            ("dressing_plan", "probe"),
            ("golden_compare", "run"),
        ] {
            assert!(forms[tool]["properties"].get(switch).is_some());
            assert!(selector(tool, switch));
            assert!(!selector("unity_console", switch));
        }
    }

    #[test]
    fn conditional_controls_reference_real_schema_fields_and_every_group_is_necessary() {
        let forms: Value = serde_json::from_str(include_str!("../forms.json")).unwrap();
        let mut count = 0;
        let mut tools = 0;
        for (tool, form) in forms.as_object().unwrap() {
            let props = &form["properties"];
            let mut covered = false;
            let mut actions: Vec<_> = props["action"]["enum"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
                .collect();
            if !form["required"]
                .as_array()
                .unwrap()
                .contains(&json!("action"))
            {
                actions.push("");
            }
            for action in actions {
                let fields = action_groups(tool, action);
                if fields.is_empty() {
                    continue;
                }
                covered = true;
                count += 1;
                let mut keys = std::collections::HashSet::new();
                for group in fields {
                    assert!(!group.is_empty());
                    for &field in *group {
                        assert!(
                            keys.insert(field)
                                && field != "pageToken"
                                && props.get(field).is_some(),
                            "{tool} {action} {field}"
                        );
                    }
                }
                for missing in fields {
                    let mut args = json!({"action":action});
                    for group in fields {
                        if group != missing {
                            args[group[0]] = json!(true);
                        }
                    }
                    assert_eq!(
                        check_draft(tool, args).unwrap_err(),
                        format!("Provide {}", missing.join(" or ")),
                        "{tool} {action}"
                    );
                }
            }
            tools += usize::from(covered);
        }
        println!("Conditional input coverage {tools} tools and {count} selectors");
        assert_eq!((tools, count), (28, 80));
    }
}
