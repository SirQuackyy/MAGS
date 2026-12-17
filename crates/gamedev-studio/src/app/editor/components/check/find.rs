//! A separate read-only replay of the saved duplicate-target fixture.
//! The guarded Bell edit and Undo path is never entered in this mode.
use super::*;

const DATA: &str = "UnityEngine.Rendering.Universal.UniversalAdditionalCameraData";

pub(super) fn marked(root: &Path) -> bool {
    root.file_name().is_some_and(|name| name == "Lab")
        && !root.join(".git").exists()
        && std::env::var_os("MAGS_COMPONENT_WRITE").is_none()
        && [".mags-reference-find", "Assets/Editor/PierReferenceLab.cs"]
            .iter()
            .all(|name| {
                let file = root.join(name);
                file.is_file() && file.canonicalize().is_ok_and(|real| real == file)
            })
}

pub(super) fn twins(rows: &[Value], target: &str) -> bool {
    let lanterns: Vec<_> = rows
        .iter()
        .filter(|r| r["name"] == "Pier Lantern" && r["scene"] == SCENE)
        .collect();
    lanterns.len() == 2
        && lanterns.iter().all(|r| {
            r["prefab"] == true
                && r["depth"] == 1
                && r["id"]
                    .as_str()
                    .is_some_and(|id| id.starts_with("GlobalObjectId_"))
        })
        && lanterns[0]["id"] != target
        && lanterns[1]["id"] == target
}

pub(super) async fn run(test: &Replay, cx: &mut AsyncApp, target: &str) -> Result<()> {
    ensure!(marked(&test.root) && test.source_name == "Main Camera");
    let key = test.clean(cx, |c| {
        let mut rows = c.data["components"]
            .as_array()
            .ok_or_else(|| anyhow::anyhow!("missing camera components"))?
            .iter()
            .filter(|row| row["type"] == DATA);
        let entry = rows
            .next()
            .ok_or_else(|| anyhow::anyhow!("missing URP camera data"))?;
        ensure!(rows.next().is_none() && entry["key"].as_str().is_some_and(|k| !k.is_empty()));
        Ok(entry["key"].clone())
    })?;
    test.press(cx, "component-read-camera-data").await?;
    let ticket = test.clean(cx, |c| {
        let d = &c.data["detail"];
        ensure!(d["key"] == key && d["page"] == 0 && c.data["signature"].is_string());
        let props = d["properties"]
            .as_array()
            .ok_or_else(|| anyhow::anyhow!("missing fields"))?;
        let targets: Vec<_> = props
            .iter()
            .filter(|p| p["referenceStatus"] == "scene")
            .collect();
        ensure!(targets.len() == 1, "expected exactly one scene reference");
        let reference = targets[0];
        ensure!(
            reference["path"] == "m_VolumeTrigger"
                && reference["kind"] == "reference"
                && reference["editable"] == false
                && reference["targetId"] == target
                && reference["value"] == "Pier Lantern (Transform)"
                && c.field.is_none()
                && c.confirm.is_none()
                && c.catalog.is_null(),
            "wrong or editable Volume Trigger"
        );
        println!(
            "MAGS_REFERENCE_SOURCE {}",
            json!({
                "source":test.id,"target":target,"revision":test.revision,"tree":test.tree,
                "key":key,"signature":c.data["signature"],"page":d["page"],
                "path":reference["path"],"value":reference["value"],"editable":reference["editable"]
            })
        );
        Ok(c.token.clone())
    })?;
    let hold = std::env::var("MAGS_COMPONENT_HOLD_MS")
        .unwrap_or_else(|_| "0".into())
        .parse::<u64>()?;
    ensure!(hold <= 5000);
    test.clean(cx, |c| {
        ensure!(c.accepts(&ticket) && c.data["detail"]["key"] == key);
        Ok(())
    })?;
    test.click_with_hold(cx, "property-find", hold).await?;
    for _ in 0..100 {
        wait(cx, 70).await;
        if test.observe_selection(cx, Some(target), |s| {
            let e = &s.editor;
            let c = &e.components;
            ensure!(
                !c.accepts(&ticket)
                    && e.state["dirty"] == false
                    && e.state["treeRevision"] == test.tree
                    && e.tree_revision == test.tree
                    && e.state["componentEdited"] != true
                    && twins(&e.rows, target),
                "stale click, changed hierarchy or unexpected mutation"
            );
            if e.busy {
                return Ok(false);
            }
            let picked = &e.state["selection"];
            ensure!(
                picked["id"] == target
                    && picked["dirty"] == false
                    && picked["prefab"] == true
                    && picked["position"][0].as_f64().is_some_and(|x| x < 0.)
                    && e.state["revision"].as_u64() > test.revision.as_u64()
                    && e.panel == Panel::Hierarchy
                    && e.dock.tree
                    && !e.maximized
                    && !e.detached(Group::Hierarchy)
                    && e.tree.search.is_none()
                    && e.tree
                        .selected_path(Some(target))
                        .is_some_and(|p| p.ends_with("Pier Lantern  ·  2")),
                "Find did not select the second saved lantern"
            );
            Ok(!c.stamp.is_null()
                && c.origin == identity(&e.state)
                && c.data["components"].is_array())
        })? {
            // Wait for a fresh GPUI paint before reporting the visible hierarchy.
            wait(cx, 240).await;
            if hold > 0 {
                println!("MAGS_FIND_CAPTURE target");
                wait(cx, hold).await;
            }
            ensure!(cx.update_window(test.window, |_, w, _| w.is_window_active())?);
            return test.observe_selection(cx, Some(target), |s| {
                let e = &s.editor;
                ensure!(
                    !e.busy
                        && e.state["dirty"] == false
                        && e.state["selection"]["id"] == target
                        && e.state["treeRevision"] == test.tree
                        && e.panel == Panel::Hierarchy
                        && e.components.stamp == e.state["inspectorStamp"]
                        && !e.components.stamp.is_null()
                );
                e.tree.trace_groups("reference", &e.state["selection"]);
                println!(
                    "MAGS_REFERENCE_DONE {}",
                    json!({
                        "target":e.state["selection"]["id"], "revision":e.state["revision"],
                        "tree":e.state["treeRevision"], "dirty":e.state["dirty"],
                        "targetStamp":e.components.stamp, "hierarchy":true
                    })
                );
                Ok(())
            });
        }
    }
    anyhow::bail!("Find receipt unavailable, do not retry")
}
