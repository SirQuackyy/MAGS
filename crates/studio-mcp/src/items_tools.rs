//! Inventory, crafting & loot + common systems kits:
//! `items_design` (read / validate / edit Design/items/*.toml), `loot_simulate`, `items_build`
//! (TOML → the inventory kit's ScriptableObjects via the bridge), `items_icons` (missing icons +
//! a ready prompt for image_generate), `system_kits_list` (what each menu/inventory kit
//! provides) and `unity_system_kit_hookup` (add a kit's components to the open scene).
//! These are the same actions as the studio's Items tab and Setup → Starter kits buttons.
//!
//! Wiring (tools.rs): `list(role)` appends [`list`]; `dispatch` routes names for which
//! [`handles`] is true. Role allowlists live in `studio-core/src/roles.rs`.

use crate::Ctx;
use anyhow::{bail, Context, Result};
use serde_json::{json, Value};
use std::sync::Arc;
use studio_core::items::{self, loot, validate, EntryKind, ItemsDb};
use studio_core::system_kits;
use studio_core::Role;

pub struct ItemsTool {
    pub name: &'static str,
    pub description: &'static str,
    pub schema: fn() -> Value,
}

fn obj(props: Value, required: &[&str]) -> Value {
    json!({"type": "object", "properties": props, "required": required, "additionalProperties": false})
}

pub const TOOLS: &[ItemsTool] = &[
    ItemsTool {
        name: "items_design",
        description: "Items, crafting recipes, loot tables and vendors in Design/items/*.toml (format: docs/items.md). action=get: merged data + findings (+graph with includeGraph); validate: findings only — unobtainable recipe inputs, item-duplicating crafting loops, buy-craft-sell arbitrage, never-obtainable items, unknown references, stack/weight/rarity mistakes, nested loot-table cycles, pity rarities nothing drops; template: write the example file when Design/items is empty; set: replace one file with `toml` (validated before writing); upsert: insert or replace one entry (`kind` item|recipe|loot|vendor, `entry` as JSON) in `file`. Fix every error and warning before items_build.",
        schema: || obj(json!({
            "action": {"type":"string","enum":["get","validate","template","set","upsert"]},
            "file": {"type":"string","description":"design file name (e.g. weapons → Design/items/weapons.toml); default items"},
            "toml": {"type":"string","description":"set: the whole file"},
            "kind": {"type":"string","enum":["item","recipe","loot","vendor"]},
            "entry": {"type":"object","description":"upsert: the entry (same fields as the TOML)"},
            "includeGraph": {"type":"boolean"}
        }), &["action"]),
    },
    ItemsTool {
        name: "loot_simulate",
        description: "Seeded loot simulation with the inventory kit's LootRoller rules (guaranteed drops, rolls min..max, weighted picks with empty_weight, pity, nested tables): per item the average per kill, chance per kill, kills until the first one (p10…p90) and the share of players who never got one; rarity shares, empty kills, pity triggers and vendor value per kill. Use it to tune weights and pity, and quote the numbers in pitches/reports.",
        schema: || obj(json!({
            "table": {"type":"string"},
            "kills": {"type":"integer","minimum":1,"maximum":100000,"description":"per player (default 100)"},
            "players": {"type":"integer","minimum":1,"maximum":100000,"description":"default 500 (players × kills ≤ 2,000,000)"},
            "seed": {"type":"integer"}
        }), &["table"]),
    },
    ItemsTool {
        name: "items_build",
        description: "Build Design/items/*.toml into the inventory starter kit's assets through the Unity bridge: ItemDefinition / RecipeDefinition / LootTable under Assets/_Project/Data/Items/ and the ItemDatabase in Resources/ by default. Set databaseLocation=project for direct references to Assets/_Project/Data/Items/ItemDatabase.asset outside Resources. Dotted IDs retain their canonical values with encoded filenames (existing assets updated in place, removed entries reported as orphans, icons resolved by id from Assets/_Project/Art/Icons/Items/<id>.png and imported as Sprites). Refuses while items_design reports errors. Needs the inventory kit (unity_starter_kit_install kit=inventory, unity_compile). dryRun lists what would be created.",
        schema: || obj(json!({"databaseLocation":{"type":"string","enum":["resources","project"]}, "dryRun": {"type":"boolean"}, "force": {"type":"boolean","description":"build even with validation errors (not recommended)"}}), &[]),
    },
    ItemsTool {
        name: "items_icons",
        description: "Which items have no icon yet (or a broken icon path), with a ready-made prompt for image_generate (purpose: icon, style bible, transparent background, one <item id>.png per item). The 2D/UI agent draws them, submits for review, and accepted icons are found by id.",
        schema: || obj(json!({}), &[]),
    },
    ItemsTool {
        name: "system_kits_list",
        description: "The common game-systems starter kits — ui-kit (theme + helpers), settings-menu, save-slots-ui, pause-menu, main-menu, photo-mode, inventory — with what each provides, its dependencies, the components system_kit_hookup adds, its UI string-table key prefix, the gameplay API, and whether it is installed in this project. Prefer these over writing new menus.",
        schema: || obj(json!({}), &[]),
    },
    ItemsTool {
        name: "unity_system_kit_hookup",
        description: "Add an installed system kit to the open scene (or `scene`) through the bridge: settings-menu / save-slots-ui / pause-menu / main-menu / photo-mode go on a `Systems` GameObject, inventory (Inventory + Equipment + InventoryScreen) on the Player-tagged object; screens a kit opens (the pause menu's settings and save slots) are added when missing. Install the kit first (unity_starter_kit_install) and unity_compile.",
        schema: || obj(json!({
            "kit": {"type":"string","enum":["settings-menu","save-slots-ui","pause-menu","main-menu","photo-mode","inventory"]},
            "scene": {"type":"string","description":"Assets/…/X.unity (default: the open scene)"}
        }), &["kit"]),
    },
];

/// Intended roles (must match `Role::tools()` in studio-core; checked in tests).
#[cfg_attr(not(test), allow(dead_code))]
pub const ROLE_TOOLS: &[(Role, &[&str])] = &[
    (Role::Orchestrator, &["items_design", "system_kits_list"]),
    (Role::IdeationGeneralist, &["items_design", "loot_simulate", "system_kits_list"]),
    (Role::UnitySystems, &["items_design", "loot_simulate", "items_build", "items_icons", "system_kits_list", "unity_system_kit_hookup"]),
    (Role::UiDesign2d, &["items_design", "items_icons", "system_kits_list"]),
    (Role::QaTelemetry, &["items_design", "loot_simulate"]),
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
        "items_design" => items_design(ctx, a).await,
        "loot_simulate" => loot_simulate(ctx, a).await,
        "items_build" => items_build(ctx, a).await,
        "items_icons" => items_icons(ctx).await,
        "system_kits_list" => Ok(json!({"kits": system_kits::list(Some(&ctx.worktree))})),
        "unity_system_kit_hookup" => system_kit_hookup(ctx, a).await,
        other => bail!("unknown items tool `{other}`"),
    }
}

async fn blocking<T: Send + 'static>(f: impl FnOnce() -> Result<T> + Send + 'static) -> Result<T> {
    tokio::task::spawn_blocking(f).await?
}

fn s<'a>(a: &'a Value, k: &str) -> Option<&'a str> {
    a.get(k).and_then(Value::as_str).filter(|s| !s.trim().is_empty())
}

fn load(ctx: &Ctx) -> Result<Option<ItemsDb>> {
    ItemsDb::load(&ctx.worktree)
}

fn findings_json(r: &validate::ItemsReport, include_graph: bool) -> Value {
    let mut v = json!({
        "errors": r.errors,
        "warnings": r.warnings,
        "clean": r.clean(),
        "findings": r.findings,
        "obtainable": r.obtainable.len(),
        "craftable": r.craftable,
    });
    if include_graph {
        v["graph"] = serde_json::to_value(&r.graph).unwrap_or(Value::Null);
    }
    v
}

async fn items_design(ctx: Arc<Ctx>, a: Value) -> Result<Value> {
    let action = s(&a, "action").unwrap_or("get").to_owned();
    match action.as_str() {
        "get" | "validate" => {
            let c = ctx.clone();
            let graph = a.get("includeGraph").and_then(Value::as_bool).unwrap_or(false);
            blocking(move || {
                let Some(db) = load(&c)? else {
                    return Ok(json!({"exists": false, "hint": "no Design/items/*.toml yet — items_design action=template writes an example", "template": items::TEMPLATE}));
                };
                let r = validate::analyze(&db);
                let mut v = findings_json(&r, graph);
                v["exists"] = json!(true);
                v["counts"] = db.counts();
                if action == "get" {
                    v["settings"] = serde_json::to_value(&db.settings)?;
                    v["items"] = serde_json::to_value(&db.items)?;
                    v["recipes"] = serde_json::to_value(&db.recipes)?;
                    v["loot"] = serde_json::to_value(&db.loot)?;
                    v["vendors"] = serde_json::to_value(&db.vendors)?;
                }
                Ok(v)
            })
            .await
        }
        "template" => {
            let rel = items::file_rel("items")?;
            ctx.write_path(&rel)?;
            let root = ctx.worktree.clone();
            let written = blocking(move || items::create_template(&root)).await?;
            Ok(json!({"written": written, "path": rel, "note": if written { "edit the example items, recipes and loot tables, then items_design action=validate" } else { "Design/items already has files — nothing written" }}))
        }
        "set" => {
            let rel = items::file_rel(s(&a, "file").unwrap_or("items"))?;
            let (abs, rel) = ctx.write_path(&rel)?;
            let text = s(&a, "toml").context("set needs `toml` (the whole file)")?.to_owned();
            items::ItemsFile::parse(&text)?;
            write_and_check(&ctx, abs, rel, text).await
        }
        "upsert" => {
            let rel = items::file_rel(s(&a, "file").unwrap_or("items"))?;
            let (abs, rel) = ctx.write_path(&rel)?;
            let kind = EntryKind::parse(s(&a, "kind").context("upsert needs `kind` (item, recipe, loot, vendor)")?)?;
            let entry = a.get("entry").cloned().context("upsert needs `entry`")?;
            let old = std::fs::read_to_string(&abs).ok();
            let text = items::upsert(old.as_deref(), kind, &entry)?;
            write_and_check(&ctx, abs, rel, text).await
        }
        other => bail!("unknown action `{other}` (get, validate, template, set, upsert)"),
    }
}

async fn write_and_check(ctx: &Arc<Ctx>, abs: std::path::PathBuf, rel: String, text: String) -> Result<Value> {
    if let Some(dir) = abs.parent() {
        std::fs::create_dir_all(dir)?;
    }
    std::fs::write(&abs, &text).with_context(|| format!("writing {rel}"))?;
    let c = ctx.clone();
    let r = blocking(move || Ok(load(&c)?.map(|db| validate::analyze(&db)))).await?;
    let mut v = json!({"written": rel});
    if let Some(r) = r {
        v["check"] = findings_json(&r, false);
    }
    Ok(v)
}

async fn loot_simulate(ctx: Arc<Ctx>, a: Value) -> Result<Value> {
    let table = s(&a, "table").context("table is required")?.to_owned();
    let mut o = loot::LootOptions::new(&table);
    if let Some(k) = a.get("kills").and_then(Value::as_u64) {
        o.kills = k.min(u32::MAX as u64) as u32;
    }
    if let Some(p) = a.get("players").and_then(Value::as_u64) {
        o.players = p.min(u32::MAX as u64) as u32;
    }
    if let Some(sd) = a.get("seed").and_then(Value::as_u64) {
        o.seed = sd;
    }
    let c = ctx.clone();
    blocking(move || {
        let db = load(&c)?.context("no Design/items/*.toml yet")?;
        Ok(serde_json::to_value(loot::simulate(&db, &o)?)?)
    })
    .await
}

async fn items_icons(ctx: Arc<Ctx>) -> Result<Value> {
    let c = ctx.clone();
    blocking(move || {
        let db = load(&c)?.context("no Design/items/*.toml yet")?;
        let icons = items::icon_status(&c.worktree, &db);
        let missing: Vec<_> = icons.iter().filter(|s| s.path.is_none()).cloned().collect();
        Ok(json!({
            "missing": missing,
            "broken": icons.iter().filter(|s| s.broken).map(|s| s.item.clone()).collect::<Vec<_>>(),
            "withIcon": icons.len() - missing.len(),
            "iconsDir": items::ICONS_DIR,
            "prompt": items::icon_task_prompt(&db, &icons),
        }))
    })
    .await
}

const PROJECT_DATABASE: &str = "Assets/_Project/Data/Items/ItemDatabase.asset";

// Namespace separators belong to the item identity, never the path grammar.
// Use a reversible, reserved spelling so a plain ID cannot alias a dotted one.
fn prepare_item_plan(ctx: &Ctx, plan: &mut Value, args: &Value) -> Result<Vec<String>> {
    let location = match args.get("databaseLocation") {
        None => "resources",
        Some(v) => v.as_str().context("invalid databaseLocation")?,
    };
    let database = match location {
        "resources" => items::DATABASE_ASSET,
        "project" => PROJECT_DATABASE,
        _ => bail!("databaseLocation must be resources or project"),
    };
    plan["database"] = json!(database);
    for (group, kind) in [("items","item"),("recipes","recipe"),("tables","table")] {
        for entry in plan[group].as_array_mut().context("invalid catalogue plan")? {
            let id=entry["id"].as_str().context("missing item ID")?;
            if id.to_ascii_lowercase().starts_with("__mags_id_") ||
               !id.split('.').all(|part| !part.is_empty() && part.bytes().all(|b|b.is_ascii_alphanumeric() || matches!(b,b'-'|b'_'))) {
                bail!("invalid or reserved inventory ID");
            }
            if id.contains('.') {
                if id.len()>108 {bail!("namespaced inventory ID too long");}
                let old=items::asset_path(kind,id);
                // A preexisting hand-authored asset must be moved by Unity
                // with its identity intact, never duplicated or overwritten.
                if ctx.worktree.join(&old).try_exists()? || ctx.worktree.join(format!("{old}.meta")).try_exists()? {
                    bail!("move the existing dotted asset with Unity before rebuilding: {old}");
                }
                let encoded=id.bytes().map(|b|format!("{b:02x}")).collect::<String>();
                entry["asset"]=json!(items::asset_path(kind,&format!("__mags_id_{encoded}")));
            }
        }
    }
    let mut paths=items::plan_paths(plan);
    // The shared planner appends the default database. Validate the actual
    // selected destination instead, including symlink and duplicate checks.
    if paths.pop().as_deref()!=Some(items::DATABASE_ASSET) {bail!("invalid inventory plan");}
    paths.push(database.to_owned());
    validate_item_outputs(ctx,&paths)?;
    Ok(paths)
}

/// Only the typed ItemsBuild command can create these ScriptableObjects. Never grant
/// agents permission to write serialized Unity files directly, even with force=true.
fn validate_item_outputs(ctx: &Ctx, paths: &[String]) -> Result<()> {
    if ctx.role != Role::UnitySystems {
        bail!("only Unity Systems can build inventory assets");
    }
    let mut seen = std::collections::HashSet::new();
    for path in paths {
        let (_, rel) = ctx.read_path(path)?;
        let valid_asset = rel.strip_prefix(items::DATA_DIR)
            .and_then(|tail| tail.strip_prefix('/'))
            .and_then(|tail| tail.split_once('/'))
            .is_some_and(|(folder, name)| {
                matches!(folder, "Items" | "Recipes" | "Loot")
                    && name.strip_suffix(".asset").is_some_and(|id| {
                        !id.is_empty() && id.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
                    })
            });
        if &rel != path || !(valid_asset || rel == items::DATABASE_ASSET || rel == PROJECT_DATABASE) || !seen.insert(rel.to_ascii_lowercase()) {
            bail!("unsafe or conflicting inventory asset path: {path}");
        }
        // An in-project symlink can also redirect an allowed path to an unrelated asset.
        let mut component = ctx.worktree.clone();
        for part in rel.split('/') {
            component.push(part);
            match std::fs::symlink_metadata(&component) {
                Ok(m) if m.file_type().is_symlink() => bail!("inventory output uses a symlink: {path}"),
                Ok(_) => (),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => break,
                Err(e) => return Err(e.into()),
            }
        }
    }
    Ok(())
}

async fn items_build(ctx: Arc<Ctx>, a: Value) -> Result<Value> {
    let dry = a.get("dryRun").and_then(Value::as_bool).unwrap_or(false);
    let force = a.get("force").and_then(Value::as_bool).unwrap_or(false);
    let c = ctx.clone();
    let (mut plan, report) = blocking(move || {
        let db = load(&c)?.context("no Design/items/*.toml yet — items_design action=template")?;
        let r = validate::analyze(&db);
        Ok((items::build_plan(&c.worktree, &db), r))
    })
    .await?;
    if report.errors > 0 && !force {
        bail!(
            "Design/items has {} error(s) — fix them first (items_design action=validate): {}",
            report.errors,
            report.findings.iter().filter(|f| f.severity == studio_core::narrative::graph::Severity::Error).take(5).map(|f| f.message.clone()).collect::<Vec<_>>().join("; ")
        );
    }
    prepare_item_plan(&ctx, &mut plan, &a)?;
    let r = ctx.bridge().call("items_build", json!({"plan": plan, "dryRun": dry}), &ctx.bridge_opts(300)).await?.into_result()?;
    if !dry {
        if let Some(idea) = ctx.idea.as_deref() {
            // bridge-written .asset files: keep them through the post-turn sweep and the merge gate
            let mut changed: Vec<String> = ["created", "updated"].iter().flat_map(|k| r[*k].as_array().cloned().unwrap_or_default()).filter_map(|x| x.as_str().map(str::to_owned)).collect();
            changed.extend(r["iconImportsFixed"].as_array().cloned().unwrap_or_default().iter().filter_map(|x| x.as_str().map(|p| format!("{p}.meta"))));
            studio_core::forge::record_bridge_paths(&ctx.db, idea, ctx.role, &changed)?;
        }
    }
    let mut v = r;
    v["warningsInDesign"] = json!(report.warnings);
    Ok(v)
}

async fn system_kit_hookup(ctx: Arc<Ctx>, a: Value) -> Result<Value> {
    let kit = s(&a, "kit").context("kit is required")?;
    let starter = studio_core::unity_requests::starter_kit(kit).with_context(|| format!("unknown kit `{kit}`"))?;
    if !ctx.worktree.join(starter.install_dir()).is_dir() {
        bail!("the {kit} kit is not installed — unity_starter_kit_install kit={kit}, unity_compile, then hook it up");
    }
    let mut args = system_kits::hookup_args(kit, s(&a, "scene"))?;
    if let Some(scene) = s(&a, "scene") {
        let (_, rel) = ctx.write_path(scene)?;
        args["scene"] = json!(rel);
    }
    let r = ctx.bridge().call("system_kit_hookup", args, &ctx.bridge_opts(120)).await?.into_result()?;
    if let (Some(idea), Some(scene)) = (ctx.idea.as_deref(), r["scene"].as_str().filter(|s| !s.is_empty())) {
        studio_core::forge::record_bridge_paths(&ctx.db, idea, ctx.role, &[scene.to_owned()])?;
    }
    Ok(r)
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

    #[test]
    fn namespaced_inventory_roundtrip_preserves_identity_and_scope() {
        let dir=tempfile::tempdir().unwrap();
        let c=ctx(dir.path(), Role::UnitySystems);
        let id="heartjack.relic.reinforced_lining";
        let original=json!({"items":[{"id":id,"asset":items::asset_path("item",id)}],"recipes":[],"tables":[]});
        let args=json!({"databaseLocation":"project"});
        let mut plan=original.clone();
        let paths=prepare_item_plan(&c,&mut plan,&args).unwrap();
        assert_eq!(plan["items"][0]["id"],id);
        assert_eq!(plan["database"],PROJECT_DATABASE);
        assert_eq!(paths[1],PROJECT_DATABASE);
        assert!(paths[0].starts_with("Assets/_Project/Data/Items/Items/__mags_id_"));
        assert_eq!(prepare_item_plan(&c,&mut plan,&args).unwrap(),paths);
        assert!(paths.iter().all(|p|c.write_path(p).is_err()));
        assert_eq!(prepare_item_plan(&c,&mut original.clone(),&json!({})).unwrap()[1],items::DATABASE_ASSET);
        for bad in ["a..b",".a","a.","../x","a/b","__MAGS_ID_123",""] {
            let mut p=original.clone();
            p["items"][0]["id"]=json!(bad);
            assert!(prepare_item_plan(&c,&mut p,&args).is_err());
        }
        assert!(prepare_item_plan(&c,&mut plan,&json!({"databaseLocation":"../x","force":true})).is_err());
        let existing=dir.path().join(items::asset_path("item",id));
        std::fs::create_dir_all(existing.parent().unwrap()).unwrap();
        std::fs::write(existing,b"retained").unwrap();
        assert!(prepare_item_plan(&c,&mut plan,&args).is_err());
    }

    #[test]
    fn typed_item_outputs_only() {
        let d = tempfile::tempdir().unwrap();
        let c = ctx(d.path(), Role::UnitySystems);
        let allowed = [items::asset_path("item", "wood"), items::asset_path("recipe", "ingot-1"),
            items::asset_path("table", "level_2"), items::DATABASE_ASSET.to_owned()];
        validate_item_outputs(&c, &allowed).unwrap();
        assert!(allowed.iter().all(|p| c.write_path(p).is_err()));
        assert!(validate_item_outputs(&ctx(d.path(), Role::IdeationGeneralist), &allowed).is_err());
        for bad in ["../Other", "/file", "wood/../../file", "x\\y", "a.b", ""] {
            assert!(validate_item_outputs(&c, &[items::asset_path("item", bad)]).is_err(), "{bad}");
        }
        assert!(validate_item_outputs(&c, &[allowed[0].clone(), items::asset_path("item", "WOOD")]).is_err());
        assert!(validate_item_outputs(&c, &["Assets/_Project/Other.asset".into()]).is_err());
        #[cfg(unix)]
        {
            let root = d.path().join(items::DATA_DIR);
            std::fs::create_dir_all(&root).unwrap();
            std::os::unix::fs::symlink(d.path(), root.join("Items")).unwrap();
            assert!(validate_item_outputs(&c, &allowed).is_err());
        }
    }

    #[tokio::test]
    async fn design_template_upsert_validate_and_simulate() {
        let d = tempfile::tempdir().unwrap();
        let unity = ctx(d.path(), Role::UnitySystems);
        let r = items_design(unity.clone(), json!({"action": "get"})).await.unwrap();
        assert_eq!(r["exists"], false);
        // ideation may read but not write
        let idea = ctx(d.path(), Role::IdeationGeneralist);
        assert!(items_design(idea.clone(), json!({"action": "template"})).await.is_err());
        let w = items_design(unity.clone(), json!({"action": "template"})).await.unwrap();
        assert_eq!(w["written"], true);
        let v = items_design(idea.clone(), json!({"action": "validate"})).await.unwrap();
        assert_eq!(v["clean"], true, "{v:#}");
        // a duplicating loop added through upsert is caught right away
        let u = items_design(unity.clone(), json!({"action": "upsert", "file": "loops", "kind": "recipe", "entry": {"id": "dupe", "inputs": [{"item": "iron_bar"}], "outputs": [{"item": "iron_bar", "count": 2}]}})).await.unwrap();
        assert_eq!(u["written"], "Design/items/loops.toml");
        assert!(u["check"]["findings"].as_array().unwrap().iter().any(|f| f["kind"] == "duplication"), "{u:#}");
        let bad = items_design(unity.clone(), json!({"action": "set", "file": "loops", "toml": "[[items]]\nnope = 1\n"})).await;
        assert!(bad.is_err(), "unparseable TOML is rejected before writing");
        let sim = loot_simulate(idea.clone(), json!({"table": "goblin", "kills": 20, "players": 50, "seed": 3})).await.unwrap();
        assert!(sim["items"].as_array().unwrap().len() >= 3, "{sim:#}");
        assert!(loot_simulate(idea, json!({"table": "dragon"})).await.is_err());
        let icons = items_icons(ctx(d.path(), Role::UiDesign2d)).await.unwrap();
        assert_eq!(icons["withIcon"], 0);
        assert!(icons["prompt"].as_str().unwrap().contains("image_generate"));
        // the build refuses with errors (the dupe loop is single-input → error) before calling Unity
        let e = items_build(unity, json!({})).await.unwrap_err();
        assert!(format!("{e:#}").contains("error"), "{e:#}");
    }

    #[test]
    fn kits_list_and_hookup_needs_install() {
        let d = tempfile::tempdir().unwrap();
        let c = ctx(d.path(), Role::UnitySystems);
        let rt = tokio::runtime::Runtime::new().unwrap();
        let v = rt.block_on(dispatch(c.clone(), "system_kits_list", json!({}))).unwrap();
        assert!(v["kits"].as_array().unwrap().iter().any(|k| k["id"] == "photo-mode" && k["installed"] == false));
        let e = rt.block_on(system_kit_hookup(c, json!({"kit": "pause-menu"}))).unwrap_err();
        assert!(format!("{e:#}").contains("not installed"), "{e:#}");
    }
}
