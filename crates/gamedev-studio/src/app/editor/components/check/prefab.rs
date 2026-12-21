//! Observe a saved instance without changing the component, transform or
//! prefab. Only ordinary card expansion and property paging may be clicked.
use super::*;

pub(super) fn marked(root: &Path) -> bool {
    root.file_name().is_some_and(|name| name == "Lab")
        && !root.join(".git").exists()
        && std::env::var("MAGS_COMPONENT_PREFAB").as_deref() == Ok("pier-lantern-v1")
        && [
            "MAGS_COMPONENT_FIND",
            "MAGS_COMPONENT_KEYS",
            "MAGS_COMPONENT_WRITE",
            "MAGS_COMPONENT_NESTED",
        ]
        .iter()
        .all(|name| std::env::var_os(name).is_none())
        && [
            "Assets/Amber.mat",
            "Assets/Lantern.prefab",
            "Assets/Editor/PierLab.cs",
        ]
        .iter()
        .all(|name| {
            let f = root.join(name);
            f.is_file() && f.canonicalize().is_ok_and(|p| p == f)
        })
}

pub(super) fn verify_source(test: &Replay, cx: &mut AsyncApp) -> Result<()> {
    test.observe(cx, |s| {
        let e = &s.editor;
        let selection = &e.state["selection"];
        let mut parents = e
            .rows
            .iter()
            .filter(|r| r["scene"] == SCENE && r["name"] == "Pier" && r["depth"] == 0);
        ensure!(
            find::twins(&e.rows, &test.id)
                && parents
                    .next()
                    .is_some_and(|r| r["id"] == selection["parent"])
                && parents.next().is_none()
                && selection["prefab"] == true
                && selection["position"][0].as_f64().is_some_and(|x| x < 0.)
                && selection["dirty"] == false
                && e.state["componentEdited"] != true
                && e.state["treeRevision"] == test.tree
                && e.state["revision"] == test.revision,
            "wrong or changed lantern instance"
        );
        Ok(())
    })
}

fn card<'a>(c: &'a Components, ty: &str) -> Result<&'a Value> {
    let mut rows = c.data["components"]
        .as_array()
        .ok_or_else(|| anyhow::anyhow!("missing components"))?
        .iter()
        .filter(|r| r["type"] == ty);
    let item = rows.next().ok_or_else(|| anyhow::anyhow!("missing {ty}"))?;
    ensure!(
        rows.next().is_none()
            && item["prefabOrigin"] == "source"
            && item["override"] == false
            && item["removable"] == false
            && item["hidden"] == false
            && item["missing"] == false
            && item["key"].as_str().is_some_and(|key| !key.is_empty()),
        "not one inherited {ty} component"
    );
    Ok(item)
}

async fn verify_card(test: &Replay, cx: &mut AsyncApp, light: bool, hold: u64) -> Result<()> {
    let (ty, tag, path, origin, targets) = if light {
        (
            "UnityEngine.Light",
            "component-read-light",
            "m_Intensity",
            "inherited",
            [
                "prefab-light-card",
                "prefab-light-remove",
                "prefab-intensity-origin",
                "property-intensity",
            ]
            .as_slice(),
        )
    } else {
        (
            "UnityEngine.Transform",
            "component-transform",
            "m_LocalPosition",
            "default",
            [
                "prefab-transform-card",
                "prefab-position-disabled",
                "prefab-position-origin",
            ]
            .as_slice(),
        )
    };
    let key = test.clean(cx, |c| Ok(card(c, ty)?["key"].clone()))?;
    test.press(cx, tag).await?;
    let mut page = 0;
    let (signature, field, ticket) = loop {
        let found = test.clean(cx, |c| {
            let item = card(c, ty)?;
            let detail = &c.data["detail"];
            ensure!(
                item["key"] == key
                    && detail["key"] == key
                    && detail["page"] == page
                    && detail["nested"].is_null()
                    && c.field.is_none()
                    && c.confirm.is_none()
                    && c.catalog.is_null()
            );
            if light {
                ensure!(
                    item["removeReason"] == "Remove inherited prefab components in Unity."
                        && item["toggleable"] == true
                        && item["toggleReason"] == ""
                );
            }
            let fields = detail["properties"]
                .as_array()
                .ok_or_else(|| anyhow::anyhow!("missing field page"))?;
            if let Some(p) = fields.iter().find(|p| p["path"] == path) {
                ensure!(
                    p["prefabOrigin"] == origin
                        && p["editable"] == light
                        && c.data["signature"].is_string(),
                    "wrong prefab origin or mutability for {path}"
                );
                if light {
                    ensure!(
                        p["override"] == false
                            && p["kind"] == "float"
                            && p["value"].as_f64() == Some(3.)
                    );
                } else {
                    ensure!(
                        p["defaultOverride"] == true
                            && p["override"] == true
                            && p["kind"] == "vector3"
                            && p["reason"] == "Use the Transform controls."
                    );
                }
                Ok(Some((
                    c.data["signature"].clone(),
                    p.clone(),
                    c.token.clone(),
                )))
            } else {
                ensure!(
                    detail["nextPage"] == page + 1 && page < 79,
                    "required property is absent"
                );
                Ok(None)
            }
        })?;
        if let Some(result) = found {
            break result;
        }
        test.press(cx, "property-next").await?;
        page += 1;
    };
    for &target in targets {
        test.visible_control(cx, target, 0, false).await?;
    }
    if hold > 0 {
        println!("MAGS_PREFAB_CAPTURE {path}");
        wait(cx, hold).await;
    }
    verify_source(test, cx)?;
    test.clean(cx, |c| {
        ensure!(
            c.accepts(&ticket)
                && c.data["signature"] == signature
                && c.data["detail"]["key"] == key
                && c.data["detail"]["page"] == page
                && c.field.is_none()
                && c.confirm.is_none()
                && c.catalog.is_null()
        );
        println!(
            "MAGS_PREFAB_CARD {}",
            json!({"source":test.id,"key":key,"signature":signature,
            "revision":test.revision,"tree":test.tree,"page":page,"type":ty,
            "path":path,"origin":origin,"editable":field["editable"],"value":field["value"]})
        );
        Ok(())
    })
}

pub(super) async fn run(test: &Replay, cx: &mut AsyncApp) -> Result<()> {
    ensure!(marked(&test.root) && test.source_name == "Pier Lantern");
    let hold = std::env::var("MAGS_COMPONENT_HOLD_MS")
        .unwrap_or_else(|_| "0".to_owned())
        .parse::<u64>()?;
    ensure!(hold <= 5000);
    verify_source(test, cx)?;
    verify_card(test, cx, false, hold).await?;
    verify_card(test, cx, true, hold).await?;
    println!(
        "MAGS_PREFAB_DONE {}",
        json!({"source":test.id,"revision":test.revision,
        "tree":test.tree,"dirty":false,"write":false})
    );
    Ok(())
}
