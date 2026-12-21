//! One-shot add/remove proof for a single saved, non-prefab North Pier Bell.
//! Every write requires the previous receipt and a fresh exact selection read.
use super::*;

const MARKER: &str = "Library/MagsInspectorStructure.json";
const PHASES: [&str; 4] = ["add", "remove", "undo-remove", "undo-add"];
const TYPE: &str = "UnityEngine.Rigidbody, UnityEngine.PhysicsModule,";

pub(super) fn marked(root: &Path) -> bool {
    let nonce = std::env::var("MAGS_COMPONENT_STRUCTURE").unwrap_or_default();
    let file = root.join(MARKER);
    root.file_name().is_some_and(|v|v=="Lab")
        && !root.join(".git").try_exists().unwrap_or(true)
        && std::env::var("MAGS_STRUCTURE_WRITE").as_deref()==Ok("1")
        && ["MAGS_COMPONENT_KEYS","MAGS_COMPONENT_WRITE","MAGS_COMPONENT_FIND","MAGS_COMPONENT_PREFAB",
            "MAGS_COMPONENT_NESTED","MAGS_COMPONENT_REVERT","MAGS_COMPONENT_TOGGLE","MAGS_TOGGLE_WRITE"]
            .into_iter().all(|key|std::env::var_os(key).is_none())
        && nonce.len()==32 && nonce.bytes().all(|c|c.is_ascii_hexdigit())
        && file.canonicalize().is_ok_and(|p|p==file)
        && file.symlink_metadata().is_ok_and(|m|m.is_file() && m.len()<1024)
        && std::fs::read(file).ok().and_then(|b|serde_json::from_slice::<Value>(&b).ok()).is_some_and(
            |v|v==json!({"ticket":nonce,"source":std::env::var("MAGS_COMPONENT_ID").ok(),
                "epoch":std::env::var("MAGS_COMPONENT_EPOCH").ok(),"pid":std::env::var("MAGS_COMPONENT_PID").ok()}))
}

fn issue(root: &Path, phase: usize) -> Result<()> {
    ensure!(marked(root) && phase < PHASES.len());
    let file = |label: &str| root.join(format!("Library/MagsInspectorStructure.{label}.issued"));
    for (i, label) in PHASES.into_iter().enumerate() {
        let p = file(label);
        if i < phase {
            let m = p.symlink_metadata()?;
            ensure!(m.is_file() && m.len() == 0, "Unconfirmed prior dispatch");
        } else {
            ensure!(!p.try_exists()?, "Structure replay was already issued");
        }
    }
    std::fs::File::create_new(file(PHASES[phase]))?;
    Ok(())
}

fn shape(data: &Value, base: &Value, key: Option<&str>) -> Result<()> {
    let rows = data["components"]
        .as_array()
        .ok_or_else(|| anyhow::anyhow!("Missing slots"))?;
    let n = if key.is_some() { 3 } else { 2 };
    ensure!(
        rows.len() == n
            && data["count"] == n
            && data["page"] == 0
            && data["pages"] == 1
            && rows[0] == base["components"][0]
            && rows[1] == base["components"][1]
            && data["signature"]
                .as_str()
                .is_some_and(|s| s.len() == 64 && s.bytes().all(|v| v.is_ascii_hexdigit())),
        "Bell slots changed"
    );
    if let Some(key) = key {
        ensure!(
            !key.is_empty()
                && rows[2]["key"] == key
                && rows[2]["type"] == "UnityEngine.Rigidbody"
                && rows[2]["missing"] == false
                && rows[2]["hidden"] == false
                && rows[2]["removable"] == true
                && rows[2]["prefabOrigin"] == ""
                && rows[2]["override"] == false
                && rows.iter().filter(|r| r["key"] == key).count() == 1
                && data["detail"]["key"] == key
                && data["detail"]["page"] == 0
                && data["detail"]["properties"]
                    .as_array()
                    .is_some_and(|p| !p.is_empty()),
            "Unexpected Rigidbody readback"
        );
    }
    Ok(())
}

fn log(test: &Replay, label: &str, data: &Value, dirty: bool) {
    println!(
        "MAGS_STRUCTURE_STATE {}",
        json!({"step":label,"source":test.id,"revision":test.revision,
        "tree":test.tree,"dirty":dirty,"signature":data["signature"],
        "keys":data["components"].as_array().unwrap().iter().map(|v|v["key"].clone()).collect::<Vec<_>>(),
        "detail":data["detail"]["key"],"focus":data["focusSlot"]})
    );
}

async fn review(
    test: &Replay,
    cx: &mut AsyncApp,
    phase: usize,
    card: &Value,
    key: &str,
) -> Result<()> {
    let label = PHASES[phase];
    let control = if phase == 0 {
        "component-add-rigidbody"
    } else {
        "component-remove"
    };
    let mut prior = None;
    for accept in [false, true] {
        test.press(cx, control).await?;
        let (token, request) = test.clean(cx, |c| {
            let q = c
                .confirm
                .clone()
                .ok_or_else(|| anyhow::anyhow!("Missing {label} review"))?;
            ensure!(
                c.data == *card
                    && q["op"] == label
                    && q["key"] == key
                    && c.confirmed(q.clone())? == q
            );
            if phase == 0 {
                ensure!(
                    q["type"].as_str().is_some_and(|v| v.starts_with(TYPE))
                        && q["signature"] == card["signature"]
                        && c.catalog["items"][0]["type"] == q["type"]
                );
            } else {
                ensure!(
                    q["signature"] == card["signature"] && q["page"] == 0 && q["propertyPage"] == 0
                );
            }
            Ok((c.token.clone(), q))
        })?;
        test.visible_control(cx, "component-confirm", 0, false)
            .await?;
        if !accept {
            test.press(cx, "component-cancel").await?;
            test.clean(cx, |c| {
                ensure!(c.confirm.is_none() && !c.accepts(&token) && c.data == *card);
                Ok(())
            })?;
            prior = Some(request);
            continue;
        }
        ensure!(prior.as_ref() == Some(&request), "Reopened review changed");
        let hold = std::env::var("MAGS_STRUCTURE_HOLD_MS")
            .unwrap_or_default()
            .parse::<u64>()?;
        ensure!(hold <= 5000);
        if hold > 0 {
            println!("MAGS_STRUCTURE_CAPTURE {label}");
            wait(cx, hold).await;
        }
        test.clean(cx, |c| {
            ensure!(
                c.accepts(&token)
                    && c.data == *card
                    && c.confirm.as_ref() == Some(&request)
                    && c.confirmed(request.clone())? == request
            );
            Ok(())
        })?;
        issue(&test.root, phase)?;
        test.click(cx, "component-confirm").await?;
    }
    Ok(())
}

async fn read(test: &Replay, cx: &mut AsyncApp, request: Value) -> Result<Value> {
    let session = test.session.clone();
    test.app
        .update(cx, |s, _| {
            s.backend
                .rt
                .spawn(async move { session.request("editor_objects", request).await })
        })?
        .await?
}

async fn received(
    test: &mut Replay,
    cx: &mut AsyncApp,
    phase: usize,
    rows: &[Value],
) -> Result<Value> {
    let label = PHASES[phase];
    let write = phase < 2;
    let dirty = phase < 3;
    test.observe(cx, |s| {
        ensure!(
            s.editor.busy && s.editor.components.pending == write,
            "No {label} dispatch"
        );
        Ok(())
    })?;
    for _ in 0..160 {
        wait(cx, 50).await;
        let Some(confirmed) = test.observe(cx, |s| {
            let e = &s.editor;
            if e.busy {
                return Ok(None);
            }
            let c = &e.components;
            let state = &e.state;
            ensure!(
                e.panel == Panel::Inspector
                    && !c.pending
                    && c.confirm.is_none()
                    && c.field.is_none()
                    && c.catalog.is_null()
                    && state["dirty"] == dirty
                    && state["selection"]["dirty"] == dirty
                    && state["selection"]["prefab"] == false
                    && state["selectionGroup"].is_null()
                    && state["revision"]
                        .as_u64()
                        .zip(test.revision.as_u64())
                        .is_some_and(|(a, b)| a > b),
                "Invalid {label} receipt"
            );
            if write {
                ensure!(
                    state["componentEdited"] == true
                        && state["inspector"] == c.data
                        && state["inspectorStamp"] == c.stamp
                        && !c.stamp.is_null()
                        && state["inspectorError"].is_null()
                        && c.notice
                            == if phase == 0 {
                                "Added component #3 · Undo available"
                            } else {
                                "Applied in Unity · Undo available"
                            },
                    "Unverified {label} readback"
                );
            }
            Ok(Some(state.clone()))
        })?
        else {
            continue;
        };
        // HierarchyChanged can arrive after adding/removing a component.
        // Never adopt another revision or owner. Verify the entire ordered
        // hierarchy at the current generation before proceeding.
        wait(cx, 340).await;
        let snapshot = read(test, cx, json!({"action":"snapshot"})).await?;
        let (stamp, tree) = test.observe(cx, |s| {
            let e = &s.editor;
            ensure!(
                !e.busy
                    && e.rows == rows
                    && snapshot["rows"].as_array().is_some_and(|v| v == rows)
                    && snapshot["limited"] == false
                    && snapshot["epoch"] == confirmed["epoch"]
                    && snapshot["selection"] == confirmed["selection"]
                    && snapshot["revision"] == confirmed["revision"]
                    && snapshot["dirty"] == dirty
                    && snapshot["activeScene"] == SCENE
                    && snapshot["playing"] == false
                    && e.state["revision"] == snapshot["revision"]
                    && e.state["selection"] == snapshot["selection"]
                    && e.state["treeRevision"] == snapshot["treeRevision"]
                    && snapshot["treeRevision"]
                        .as_u64()
                        .zip(test.tree.as_u64())
                        .is_some_and(|(a, b)| a >= b && a - b <= 1),
                "Hierarchy or revision changed after {label}"
            );
            Ok((e.components.stamp.clone(), snapshot["treeRevision"].clone()))
        })?;
        test.stamp = stamp;
        test.tree = tree;
        test.revision = confirmed["revision"].clone();
        test.reviewing_structure = dirty;
        return Ok(confirmed);
    }
    anyhow::bail!("No {label} acknowledgement. Stopped without retry.")
}

async fn undo(
    test: &mut Replay,
    cx: &mut AsyncApp,
    phase: usize,
    rows: &[Value],
    key: &str,
) -> Result<Value> {
    let pane = test.observe(cx, |s| {
        let e = &s.editor;
        ensure!(
            !e.busy
                && e.panel == Panel::Inspector
                && e.state["revision"] == test.revision
                && e.state["treeRevision"] == test.tree
                && e.state["dirty"] == true
                && e.rows == rows
                && e.components.confirm.is_none()
                && e.components.field.is_none()
                && !e.components.pending
                && s.editor_unobstructed()
                && phase >= 2
                && phase < 4
        );
        Ok(s.focus.clone())
    })?;
    cx.update_window(test.window, |_, w, cx| -> Result<()> {
        ensure!(
            w.is_window_active()
                && cx.active_window() == Some(test.window)
                && pane.is_focused(w)
                && !w.modifiers().modified()
                && w.pending_input().is_none(),
            "Lost Undo focus"
        );
        issue(&test.root, phase)?;
        println!("MAGS_STRUCTURE_INPUT ctrl-z {}", PHASES[phase]);
        w.dispatch_keystroke(Keystroke::parse("ctrl-z").unwrap(), cx);
        Ok(())
    })??;
    let state = received(test, cx, phase, rows).await?;
    let checked = read(
        test,
        cx,
        json!({"action":"inspect","op":"read","id":test.id,
        "revision":test.revision,"key":key,"page":0,"propertyPage":0}),
    )
    .await?;
    test.observe(cx, |s| {
        ensure!(
            s.editor.state["revision"] == test.revision
                && checked["selection"] == state["selection"]
                && checked["epoch"] == state["epoch"]
                && checked["revision"] == test.revision
                && checked["treeRevision"] == test.tree
                && checked["dirty"] == state["dirty"]
                && checked["activeScene"] == SCENE
                && checked["playing"] == false
        );
        Ok(checked["inspector"].clone())
    })
}

pub(super) async fn run(test: &mut Replay, cx: &mut AsyncApp) -> Result<()> {
    ensure!(marked(&test.root) && test.source_name == "Bell");
    let rows = test.observe(cx, |s| {
        ensure!(s.editor.rows.len() == 47);
        Ok(s.editor.rows.clone())
    })?;
    let epoch = test.session.epoch.clone().unwrap_or_default();
    test.press(cx, "component-read-box").await?;
    let original = test.clean(cx, |c| {
        toggle::view(&c.data, true, &epoch)?;
        Ok(c.data.clone())
    })?;
    log(test, "original", &original, false);
    test.press(cx, "component-fold").await?;
    let base = test.clean(cx, |c| {
        shape(&c.data, &original, None)?;
        ensure!(c.data["detail"].is_null());
        Ok(c.data.clone())
    })?;
    log(test, "membership", &base, false);
    test.search(cx, Some("Rigidbody")).await?;
    review(test, cx, 0, &base, "").await?;
    let added = received(test, cx, 0, &rows).await?["inspector"].clone();
    let body = added["added"]["key"]
        .as_str()
        .ok_or_else(|| anyhow::anyhow!("Missing added identity"))?;
    ensure!(
        added["added"]["type"]
            .as_str()
            .is_some_and(|v| v.starts_with(TYPE))
            && added["focusSlot"] == 3
            && added["added"]["slot"] == 3
    );
    shape(&added, &base, Some(body))?;
    log(test, "added", &added, true);
    review(test, cx, 1, &added, body).await?;
    let removed = received(test, cx, 1, &rows).await?["inspector"].clone();
    ensure!(removed == base, "Removal did not restore exact membership");
    log(test, "removed", &removed, true);
    let readded = undo(test, cx, 2, &rows, body).await?;
    shape(&readded, &base, Some(body))?;
    ensure!(
        readded["components"] == added["components"]
            && readded["signature"] == added["signature"]
            && readded["detail"] == added["detail"],
        "Undo restored a different Rigidbody"
    );
    log(test, "undo-remove", &readded, true);
    let restored = undo(
        test,
        cx,
        3,
        &rows,
        original["detail"]["key"].as_str().unwrap(),
    )
    .await?;
    ensure!(
        restored == original,
        "Undo did not restore the original Bell"
    );
    log(test, "restored", &restored, false);
    println!("MAGS_STRUCTURE_DONE");
    Ok(())
}
