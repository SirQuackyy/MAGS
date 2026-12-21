//! Exercise existing v1 files through the real disk reader, conditional
//! writer, backup, repair and named-preset application paths.
use super::*;
use std::fs;

fn legacy(tabs: Value) -> Value {
    json!({"version":1,"rows":[
        {"name":"Art","mode":"Studio","ratios":{"left":0.21,"right":0.23,"bottom":0.30},
         "tool":{"tabs":tabs,"leading":false,"below":true,"side_fraction":0.5,"lower_fraction":0.48},
         "wideAssets":false,"windows":[null,null,null],"previews":[null,null]},
        {"name":"Test","mode":"Playtest","ratios":{"left":0.23,"right":0.22,"bottom":0.25},
         "tool":{"tabs":[],"below":false,"side_fraction":0.5,"lower_fraction":0.48},
         "windows":[null,null,null]}
    ]})
}

#[test]
fn explicit_defaults_keep_named_order_through_reopen_backup_and_repair() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("named.json");
    let side = path.with_extension("json.bak");
    let old = serde_json::to_vec_pretty(&legacy(json!(["vfx", "lighting", "materials"]))).unwrap();
    fs::write(&path, &old).unwrap();
    let initial = Shelf::load(&path).unwrap();
    let order = [Tab::Vfx, Tab::Lighting, Tab::Materials];
    assert!(initial.rows[0].tool.tabs.iter().eq(order));
    assert!(!initial.rows[0].wide_assets);
    assert!(initial.rows[1].tool.tabs.is_empty());
    assert!(!side.exists());
    assert_eq!(fs::read(&path).unwrap(), old);
    // Changing one name preserves exact original bytes in the recovery copy.
    let mut changed = initial.clone();
    changed.rows[1].name = "Play".into();
    initial.commit(&path, &changed).unwrap();
    assert_eq!(Shelf::load(&path).unwrap().rows, changed.rows);
    let copy = fs::read(&side).unwrap();
    let envelope: Value = serde_json::from_slice(&copy).unwrap();
    assert_eq!(envelope["json"].as_str().unwrap().as_bytes(), old);
    let repaired = serde_json::to_value(&changed).unwrap();
    assert!(repaired["rows"][0].get("wideAssets").is_none());
    assert!(repaired["rows"][1]["tool"].get("tabs").is_none());

    fs::remove_file(&path).unwrap();
    let restored = Shelf::load(&path).unwrap();
    assert!(matches!(restored.source, Source::Backup(None, _)));
    assert_eq!(restored.rows, initial.rows);
    assert!(restored.commit(&path, &changed).is_err());
    assert!(!path.exists());
    storage::commit(&path, restored.source, &restored, true).unwrap();
    assert_eq!(fs::read(&side).unwrap(), copy);
    let read = Shelf::load(&path).unwrap();
    assert_eq!(read.rows, initial.rows);
    let mut presets = Layouts::default();
    presets.wide_assets = true;
    read.rows[0].apply(&mut presets);
    assert!(presets.tools[0].tabs.iter().eq(order));
    assert!(!presets.wide_assets);
    assert!(presets.tools[0].below);
}

#[test]
fn invalid_named_order_or_unknown_placement_never_uses_backup_to_downgrade() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("named.json");
    let side = path.with_extension("json.bak");
    let valid = legacy(json!(["materials", "lighting"]));
    let first: Shelf = serde_json::from_value(valid.clone()).unwrap();
    Shelf::default().commit(&path, &first).unwrap();
    let loaded = Shelf::load(&path).unwrap();
    let copy = fs::read(&side).unwrap();
    let mut invalid = vec![
        legacy(json!(["materials", "not-yet-known"])),
        legacy(json!(["materials", "lighting", "materials"])),
        legacy(json!(["materials", null, "vfx"])),
        legacy(json!(["Materials"])),
        legacy(json!(["home"])),
        legacy(json!(["lane"])),
        legacy(json!({"0":"materials","1":"lighting"})),
    ];
    for key in ["tabOrder", "wideAssets", "previews"] {
        let mut row = valid.clone();
        row["rows"][0]["tool"][key] = json!([]);
        invalid.push(row);
    }
    let mut positional = valid.clone();
    positional["rows"][0]["tool"] = json!([["vfx"], false, false, 0.5, 0.48]);
    invalid.push(positional);
    for changed in invalid {
        let bytes = serde_json::to_vec(&changed).unwrap();
        fs::write(&path, &bytes).unwrap();
        assert!(
            Shelf::load(&path).is_err(),
            "unsupported layout was silently adapted"
        );
        assert!(loaded.commit(&path, &first).is_err());
        assert_eq!(fs::read(&path).unwrap(), bytes);
        assert_eq!(fs::read(&side).unwrap(), copy);
        assert!(!path.with_extension("json.damaged").exists());
    }
}

#[test]
fn legacy_splitter_repair_retains_tab_order_and_explicit_defaults() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("presets.json");
    let mut doc = serde_json::to_value(Layouts::default()).unwrap();
    doc["presetRevision"] = json!(1);
    doc["wideAssets"] = json!(false);
    doc["previews"] = json!([[null, null], [null, null], [null, null]]);
    doc["tools"][0]["tabs"] = json!(["vfx", "materials", "lighting"]);
    doc["tools"][0]["leading"] = json!(true);
    doc["tools"][0]["below"] = json!(true);
    doc["tools"][0]["side_fraction"] = json!(0.19);
    doc["tools"][0]["lower_fraction"] = json!(0.35);
    doc["tools"][1]["tabs"] = json!([]);
    doc["tools"][1]["leading"] = json!(false);
    doc["tools"][1]["lower_fraction"] = json!(0.91);
    doc["tools"][1]["side_fraction"] = json!(0.58);
    let old = serde_json::to_vec(&doc).unwrap();
    fs::write(&path, &old).unwrap();
    let mut read = Layouts::load(&path);
    assert!(matches!(read.source, Source::Current(..)));
    assert_eq!(fs::read(&path).unwrap(), old);
    let [studio, play, _] = read.tools;
    assert!(studio.leading && studio.below);
    assert!(studio
        .tabs
        .iter()
        .eq([Tab::Vfx, Tab::Materials, Tab::Lighting]));
    assert_eq!(
        studio.side_fraction,
        tool_dock::Placement::default().side_fraction
    );
    assert_eq!(studio.lower_fraction, 0.35);
    assert_eq!(play.side_fraction, 0.58);
    assert_eq!(
        play.lower_fraction,
        tool_dock::Placement::default().lower_fraction
    );
    read.wide_assets = true;
    read.write(&path, false).unwrap();
    assert_eq!(Layouts::load(&path), read);
    let copy: Value =
        serde_json::from_slice(&fs::read(path.with_extension("json.bak")).unwrap()).unwrap();
    assert_eq!(copy["json"].as_str().unwrap().as_bytes(), old);
}

#[test]
fn named_cross_dock_layout_reopens_and_applies_only_its_preset() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("editor-named-layouts.json");
    let mut prefs = Layouts::default();
    prefs.tools[0].tabs.set(Tab::Materials, true);
    prefs.tools[0].context_tabs.set(Tab::Lighting, true);
    prefs.tools[1].tabs.set(Tab::Vfx, true);
    let old = Shelf::default();
    let mut changed = old.clone();
    changed.rows.push(Snapshot::new("Cross dock".into(), prefs));
    old.commit(&path, &changed).unwrap();
    let mut live = Layouts::default();
    live.tools[1] = prefs.tools[1];
    let saved = Shelf::load(&path).unwrap();
    saved.rows[0].apply(&mut live);
    assert_eq!(live, prefs);
    let mut duplicate = changed;
    duplicate.rows[0].tool.tabs.set(Tab::Lighting, true);
    assert!(duplicate.validate().is_err());
}

#[test]
fn cross_dock_repair_preserves_backup_bytes_and_refuses_stale_writes() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("editor-layouts.json");
    let backup = path.with_extension("json.bak");
    let mut active = Layouts::load(&path);
    active.tools[0].tabs.set(Tab::Materials, true);
    active.tools[0].context_tabs.set(Tab::Lighting, true);
    active.write(&path, false).unwrap();
    let mut saved = serde_json::to_value(active).unwrap();
    saved["tools"][1]["contextTabs"] = json!([]);
    let bytes = serde_json::to_vec_pretty(&saved).unwrap();
    fs::write(&path, &bytes).unwrap();
    let mut stale = active;
    stale.tools[0].tabs.set(Tab::Vfx, true);
    assert!(stale.write(&path, false).is_err());
    assert_eq!(fs::read(&path).unwrap(), bytes);
    let loaded = Layouts::load(&path);
    assert!(loaded.tools[0].context_tabs.has(Tab::Lighting));
    assert!(loaded.tools[1].context_tabs.is_empty());
    assert!(matches!(loaded.source, Source::Current(..)));
    let saved_backup = fs::read(&backup).unwrap();
    fs::write(&path, b"{ truncated").unwrap();
    let mut recovery = Layouts::load(&path);
    assert!(matches!(recovery.source, Source::Backup(..)));
    assert_eq!(recovery.tools[0], active.tools[0]);
    assert!(recovery.write(&path, false).is_err());
    recovery.write(&path, true).unwrap();
    assert_eq!(fs::read(&backup).unwrap(), saved_backup);
    assert_eq!(fs::read(path.with_extension("json.damaged")).unwrap(), b"{ truncated");
    let reopened = Layouts::load(&path);
    assert_eq!(reopened.tools, active.tools);
}


#[test]
fn named_layout_restores_only_an_active_tool_in_its_own_docks() {
    let mut prefs = Layouts::default();
    let panel = &mut prefs.tools[Mode::Studio as usize];
    assert!(panel.tabs.set(Tab::Lighting, true));
    assert!(panel.context_tabs.set(Tab::Materials, true));
    let snapshot = Snapshot::new("Art desk".into(), prefs).with_active_tool(Tab::Materials);
    assert_eq!(snapshot.active_tool(), Some(Tab::Materials));
    let mut json = serde_json::to_value(snapshot).unwrap();
    assert_eq!(json["activeTool"], "materials");
    for unusable in [Some("setup"), Some("removed-tool"), None] {
        match unusable {
            Some(id) => json["activeTool"] = serde_json::json!(id),
            None => { json.as_object_mut().unwrap().remove("activeTool"); }
        }
        let recovered: Snapshot = serde_json::from_value(json.clone()).unwrap();
        assert_eq!(recovered.active_tool(), None);
        assert!(recovered.tool.has_tab(Tab::Materials));
    }
    let unpinned = Snapshot::new("Art desk".into(), prefs).with_active_tool(Tab::Ship);
    assert_eq!(unpinned.active_tool(), None);
}

#[test]
fn named_layout_restores_each_dock_front_without_inheriting_later_choices() {
    use tool_dock::tabs::TabGroup;

    let mut prefs = Layouts::default();
    let panel = &mut prefs.tools[Mode::Studio as usize];
    for tab in [Tab::Lighting, Tab::Materials] {
        assert!(panel.tabs.set(tab, true));
    }
    for tab in [Tab::Music, Tab::Vfx] {
        assert!(panel.context_tabs.set(tab, true));
    }
    let placement = *panel;
    let mut dock = tool_dock::Dock::default();
    dock.remember_page(Mode::Studio, placement, Tab::Materials);
    dock.remember_page(Mode::Studio, placement, Tab::Vfx);
    dock.remember_page(Mode::Playtest, placement, Tab::Materials);
    let saved = Snapshot::new("Art review".into(), prefs).with_dock_pages(&dock);
    let mut json = serde_json::to_value(saved).unwrap();
    let restored: Snapshot = serde_json::from_value(json.clone()).unwrap();

    dock.remember_page(Mode::Studio, placement, Tab::Lighting);
    dock.remember_page(Mode::Studio, placement, Tab::Music);
    let leave = std::sync::Arc::downgrade(&dock.visit_token);
    restored.restore_dock_pages(&mut dock);
    assert!(leave.upgrade().is_none());
    assert_eq!(dock.remembered_pages(Mode::Studio, placement)[TabGroup::Tool.index()], Some(Tab::Materials));
    assert_eq!(dock.remembered_pages(Mode::Studio, placement)[TabGroup::Context.index()], Some(Tab::Vfx));
    assert_eq!(dock.remembered_pages(Mode::Playtest, placement)[TabGroup::Tool.index()], Some(Tab::Materials));

    json["frontTabs"][TabGroup::Tool.index()] = "music".into();
    json["frontTabs"][TabGroup::Context.index()] = "removed-tool".into();
    let outdated: Snapshot = serde_json::from_value(json.clone()).unwrap();
    outdated.restore_dock_pages(&mut dock);
    assert_eq!(dock.remembered_pages(Mode::Studio, placement), [None; TabGroup::ALL.len()]);
    json.as_object_mut().unwrap().remove("frontTabs");
    let old: Snapshot = serde_json::from_value(json).unwrap();
    old.restore_dock_pages(&mut dock);
    assert_eq!(dock.remembered_pages(Mode::Studio, placement), [None; TabGroup::ALL.len()]);
}

#[test]
fn named_layout_restores_selected_lower_tab_without_changing_other_modes() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("named.json");
    let mut legacy_doc = legacy(json!([]));
    legacy_doc["rows"][0]["consoleFront"] = json!(false);
    fs::write(&path, serde_json::to_vec(&legacy_doc).unwrap()).unwrap();
    let original = Shelf::load(&path).unwrap();
    assert!(original.rows.iter().all(|row| !row.console_front));

    let mut next = original.clone();
    next.rows.push(
        Snapshot::new("Diagnostics".into(), Layouts::default())
            .with_lower_panel(Panel::Console),
    );
    original.commit(&path, &next).unwrap();
    let disk: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    assert!(disk["rows"][0].get("consoleFront").is_none());
    assert_eq!(disk["rows"][2]["consoleFront"], true);

    let loaded = Shelf::load(&path).unwrap();
    let mut editor = Editor::default();
    editor.layouts.remember_lower_panel(Mode::Playtest, Panel::Console);
    loaded.rows[2].apply(&mut editor.layouts);
    editor.install_layout(Mode::Studio);
    assert!(editor.lower == Panel::Console);
    editor.panel = Panel::Console;
    loaded.rows[0].apply(&mut editor.layouts);
    editor.install_layout(Mode::Studio);
    assert!(editor.lower == Panel::Project && editor.panel == Panel::Project);
    editor.install_layout(Mode::Playtest);
    assert!(editor.lower == Panel::Console);
}

#[test]
fn large_presets_and_named_copies_reopen_with_the_last_dock_front() {
    use tool_dock::{splits::{Edge, Pane}, tabs::TabGroup};

    let mut prefs = Layouts::default();
    let mut placement = tool_dock::Placement::default();
    let mut routes = crate::app::nav::ALL.iter().copied().filter(|&tab| tab != Tab::Home);
    let alternate = routes.next().unwrap();
    for tab in std::iter::once(alternate).chain(routes) {
        placement = placement.split_tab(tab, Pane::Tool, Edge::Below, 0.25, false).unwrap();
    }
    let last = *TabGroup::EXTRA.last().unwrap();
    placement = placement.place_tab(alternate, last, None).unwrap();
    assert_eq!(placement.tab_list(last).iter().last(), Some(alternate));
    prefs.tools.fill(placement);

    let mut dock = tool_dock::Dock::default();
    dock.remember_page(Mode::Studio, placement, alternate);
    prefs.capture_dock_pages(&dock, None);
    let directory = tempfile::tempdir().unwrap();
    let active = directory.path().join("layouts.json");
    prefs.write(&active, false).unwrap();
    assert!(fs::metadata(&active).unwrap().len() > 16_384);
    let reopened = Layouts::load(&active);
    assert_eq!(reopened.tools, prefs.tools);
    let mut cold_dock = tool_dock::Dock::default();
    reopened.restore_dock_pages(&mut cold_dock);
    assert_eq!(cold_dock.remembered_pages(Mode::Studio, placement)[last.index()], Some(alternate));

    let saved = directory.path().join("named.json");
    let empty = Shelf::load(&saved).unwrap();
    let mut shelf = empty.clone();
    for i in 0..MAX_SAVES {
        shelf.rows.push(Snapshot::new(format!("Layout {}", i + 1), prefs).with_dock_pages(&dock));
    }
    empty.commit(&saved, &shelf).unwrap();
    assert!(fs::metadata(&saved).unwrap().len() > 65_536);
    let reopened = Shelf::load(&saved).unwrap();
    assert_eq!(reopened.rows, shelf.rows);
    let mut cold_dock = tool_dock::Dock::default();
    for row in reopened.rows {
        row.restore_dock_pages(&mut cold_dock);
        assert_eq!(cold_dock.remembered_pages(Mode::Studio, placement)[last.index()], Some(alternate));
    }
}
