//! One opt-in native field edit, one reviewed prefab revert and two guarded
//! Unity Undos. A missing receipt, changed owner or stale revision is terminal.
use super::*;

const FIELD: &str = "m_Intensity";
const MARKER: &str = "Library/MagsInspectorRevert.json";
const ISSUED: &str = "Library/MagsInspectorRevert.issued";

pub(super) fn marked(root: &Path) -> bool {
    let ticket = std::env::var("MAGS_COMPONENT_REVERT").unwrap_or_default();
    let file = root.join(MARKER);
    root.file_name().is_some_and(|n| n == "Lab")
        && !root.join(".git").exists()
        && std::env::var("MAGS_COMPONENT_WRITE").as_deref() == Ok("1")
        && [
            "MAGS_COMPONENT_KEYS",
            "MAGS_COMPONENT_PREFAB",
            "MAGS_COMPONENT_NESTED",
            "MAGS_COMPONENT_FIND",
        ]
        .iter()
        .all(|v| std::env::var_os(v).is_none())
        && ticket.len() == 32
        && ticket.bytes().all(|b| b.is_ascii_hexdigit())
        && file.canonicalize().is_ok_and(|actual| actual == file)
        && file.metadata().is_ok_and(|m| m.is_file() && m.len() < 1024)
        && std::fs::read(&file)
            .ok()
            .and_then(|v| serde_json::from_slice::<Value>(&v).ok())
            .is_some_and(|row| {
                row == json!({"ticket":ticket,
                "pid":std::env::var("MAGS_COMPONENT_PID").ok(),
                "epoch":std::env::var("MAGS_COMPONENT_EPOCH").ok(),
                "source":std::env::var("MAGS_COMPONENT_ID").ok()})
            })
}

struct Target {
    key: Value,
    page: Value,
    original: Value,
    edited: Value,
    review: Value,
}

impl Target {
    fn verify(&self, view: &Value, overridden: bool) -> Result<()> {
        let mut lights = view["components"]
            .as_array()
            .ok_or_else(|| anyhow::anyhow!("no slots"))?
            .iter()
            .filter(|r| r["type"] == "UnityEngine.Light");
        let light = lights.next().ok_or_else(|| anyhow::anyhow!("no Light"))?;
        let d = &view["detail"];
        let signature = if overridden {
            &self.edited
        } else {
            &self.original
        };
        ensure!(
            lights.next().is_none()
                && light["key"] == self.key
                && light["prefabOrigin"] == "source"
                && light["override"] == overridden
                && light["removable"] == false
                && light["missing"] == false
                && light["hidden"] == false
                && view["page"] == 0
                && d["key"] == self.key
                && d["page"] == self.page
                && d["nested"].is_null()
                && view["signature"].is_string()
                && &view["signature"] == signature,
            "Light identity, page or signature changed"
        );
        let mut fields = d["properties"]
            .as_array()
            .ok_or_else(|| anyhow::anyhow!("no fields"))?
            .iter()
            .filter(|p| p["path"] == FIELD);
        let p = fields
            .next()
            .ok_or_else(|| anyhow::anyhow!("missing intensity"))?;
        ensure!(
            fields.next().is_none()
                && p["kind"] == "float"
                && p["depth"] == 0
                && p["editable"] == true
                && p["override"] == overridden
                && p["value"].as_f64() == Some(if overridden { 3.75 } else { 3. })
                && p["prefabOrigin"] == if overridden { "override" } else { "inherited" },
            "unexpected intensity or origin"
        );
        if overridden {
            ensure!(
                p["revert"]["value"].as_f64() == Some(3.)
                    && p["revert"]["source"] == "Lantern.prefab"
                    && ui::revert_request(view, FIELD).as_ref() == Some(&self.review),
                "no exact comparison"
            );
        } else {
            ensure!(p["revert"].is_null() && ui::revert_request(view, FIELD).is_none());
        }
        Ok(())
    }

    fn log(&self, test: &Replay, step: &str, overridden: bool, dirty: bool) {
        println!(
            "MAGS_REVERT_STATE {}",
            json!({"step":step,"source":test.id,"key":self.key,
            "page":self.page,"revision":test.revision,"tree":test.tree,"dirty":dirty,
            "signature":if overridden { &self.edited } else { &self.original },
            "value":if overridden {3.75} else {3.}, "override":overridden,
            "review":if matches!(step,"review"|"review-again") {Some(&self.review)} else {None}})
        );
    }
}

pub(super) async fn acknowledgement(
    test: &mut Replay,
    cx: &mut AsyncApp,
    op: &str,
) -> Result<Value> {
    test.observe(cx, |s| {
        ensure!(
            s.editor.busy && s.editor.components.pending == (op != "undo"),
            "{op} was not dispatched"
        );
        Ok(())
    })?;
    for _ in 0..650 {
        wait(cx, 10).await;
        if let Some((state, stamp)) = test.observe(cx, |s| {
            let e = &s.editor;
            if e.busy {
                return Ok(None);
            }
            let c = &e.components;
            let v = &e.state;
            ensure!(
                v["revision"]
                    .as_u64()
                    .zip(test.revision.as_u64())
                    .is_some_and(|(now, before)| now > before)
                    && v["treeRevision"] == test.tree
                    && e.panel == Panel::Inspector
                    && match test.source_name {
                        "Pier Lantern" => v["selection"]["prefab"] == true,
                        "Bell" =>
                            toggle::marked(&test.root)
                                && matches!(op, "toggle" | "undo")
                                && v["selection"]["prefab"] == false,
                        _ => false,
                    }
                    && v["selection"]["dirty"] == v["dirty"]
                    && !c.pending
                    && c.confirm.is_none()
                    && c.field.is_none()
                    && c.catalog.is_null(),
                "{op} receipt identity or revision changed"
            );
            if op != "undo" {
                ensure!(
                    v["componentEdited"] == true
                        && v["dirty"] == true
                        && c.data == v["inspector"]
                        && c.stamp == v["inspectorStamp"]
                        && !c.stamp.is_null()
                        && c.notice
                            == if matches!(op, "set" | "toggle") {
                                "Applied in Unity · Undo available"
                            } else {
                                "Reverted to prefab · Undo in Unity"
                            },
                    "missing {op} receipt"
                );
            }
            Ok(Some((v.clone(), c.stamp.clone())))
        })? {
            test.revision = state["revision"].clone();
            test.stamp = stamp;
            return Ok(state);
        }
    }
    anyhow::bail!("no confirmed {op}, stopped without retry")
}

// After Ctrl+Z do one fresh, read-only lookup of the exact same property.
// Do not infer success from the Undo response or the previously painted card.
async fn undo(test: &mut Replay, cx: &mut AsyncApp, target: &Target, first: bool) -> Result<()> {
    let pane = test.observe(cx, |s| {
        let e = &s.editor;
        ensure!(
            !e.busy
                && e.panel == Panel::Inspector
                && e.state["revision"] == test.revision
                && e.state["treeRevision"] == test.tree
                && e.components.field.is_none()
                && e.components.confirm.is_none()
                && !e.components.pending
                && s.editor_unobstructed(),
            "owner changed before Undo"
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
            "focus changed before Undo"
        );
        println!("MAGS_REVERT_INPUT ctrl-z");
        w.dispatch_keystroke(Keystroke::parse("ctrl-z").unwrap(), cx);
        Ok(())
    })??;
    let state = acknowledgement(test, cx, "undo").await?;
    let request = json!({"action":"inspect","op":"read","id":test.id,"revision":test.revision,
        "key":target.key,"page":0,"propertyPage":target.page});
    let session = test.session.clone();
    let checked = test
        .app
        .update(cx, |s, _| {
            s.backend
                .rt
                .spawn(async move { session.request("editor_objects", request).await })
        })?
        .await??;
    test.observe(cx, |s| {
        ensure!(
            s.editor.state["revision"] == test.revision
                && checked["revision"] == test.revision
                && checked["epoch"] == state["epoch"]
                && checked["selection"] == state["selection"]
                && checked["dirty"] == state["dirty"]
                && checked["playing"] == false
                && checked["treeRevision"] == test.tree
                && checked["activeScene"] == SCENE,
            "changed session or selection after Undo"
        );
        target.verify(&checked["inspector"], first)
    })?;
    target.log(
        test,
        if first { "undo-revert" } else { "restored" },
        first,
        checked["dirty"]
            .as_bool()
            .ok_or_else(|| anyhow::anyhow!("missing scene state"))?,
    );
    Ok(())
}

pub(super) async fn run(test: &mut Replay, cx: &mut AsyncApp) -> Result<()> {
    ensure!(
        marked(&test.root)
            && test.source_name == "Pier Lantern"
            && !test.root.join(ISSUED).exists()
    );
    let hold = std::env::var("MAGS_COMPONENT_HOLD_MS")?.parse::<u64>()?;
    ensure!(hold <= 5000);
    prefab::verify_source(test, cx)?;
    test.press(cx, "component-read-light").await?;
    let mut page = 0;
    let mut target = loop {
        if let Some(t) = test.clean(cx, |c| {
            let view = &c.data;
            let d = &view["detail"];
            ensure!(d["page"] == page && page < 80, "unexpected property page");
            let fields = d["properties"]
                .as_array()
                .ok_or_else(|| anyhow::anyhow!("no Light fields"))?;
            if !fields.iter().any(|p| p["path"] == FIELD) {
                ensure!(d["nextPage"].as_u64().is_some_and(|n| n < 80));
                return Ok(None);
            }
            let t = Target {
                key: d["key"].clone(),
                page: d["page"].clone(),
                original: view["signature"].clone(),
                edited: Value::Null,
                review: Value::Null,
            };
            t.verify(view, false)?;
            Ok(Some(t))
        })? {
            break t;
        }
        test.press(cx, "property-next").await?;
        page += 1;
    };
    target.log(test, "original", false, false);
    test.press(cx, "property-intensity").await?;
    wait(cx, 180).await;
    prefab::verify_source(test, cx)?;
    let input = test.clean(cx, |c| {
        target.verify(&c.data, false)?;
        let field = c
            .field
            .as_ref()
            .ok_or_else(|| anyhow::anyhow!("missing intensity input"))?;
        let q = &field.command;
        ensure!(
            c.accepts(&field.ticket)
                && q["op"] == "edit"
                && q["key"] == target.key
                && q["kind"] == "float"
                && q["path"] == FIELD
                && q["value"].as_f64() == Some(3.)
        );
        Ok(field.input.clone())
    })?;
    cx.update_window(test.window, |_, w, cx| -> Result<()> {
        let f = input.read(cx);
        ensure!(
            w.is_window_active()
                && cx.active_window() == Some(test.window)
                && f.focus_handle().is_focused(w)
                && !f.composition_pending()
                && !w.modifiers().modified()
                && w.pending_input().is_none()
                && f.text.parse::<f32>()? == 3.,
            "invalid intensity focus"
        );
        let len = f.text.encode_utf16().count();
        input.update(cx, |f, cx| {
            f.replace_text_in_range(Some(0..len), "3.75", w, cx)
        });
        ensure!(
            input.read(cx).text == "3.75"
                && !input.read(cx).composition_pending()
                && marked(&test.root)
        );
        std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(test.root.join(ISSUED))?;
        println!("MAGS_REVERT_INPUT enter");
        w.dispatch_keystroke(Keystroke::parse("enter").unwrap(), cx);
        Ok(())
    })??;
    let updated = acknowledgement(test, cx, "set").await?;
    test.reviewing_override = true;
    let view = &updated["inspector"];
    target.edited = view["signature"].clone();
    target.review = ui::revert_request(view, FIELD)
        .ok_or_else(|| anyhow::anyhow!("missing verified override"))?;
    ensure!(target.edited != target.original && target.review["before"] == "3.75");
    target.verify(view, true)?;
    target.log(test, "edited", true, true);
    for first in [true, false] {
        test.click(cx, "property-revert-intensity").await?;
        test.visible_control(cx, "component-confirm", 0, false)
            .await?;
        let ticket = test.clean(cx, |c| {
            target.verify(&c.data, true)?;
            ensure!(
                c.confirm.as_ref() == Some(&target.review)
                    && c.confirmed(target.review.clone()).is_ok()
            );
            Ok(c.token.clone())
        })?;
        target.log(
            test,
            if first { "review" } else { "review-again" },
            true,
            true,
        );
        if first && hold != 0 {
            println!("MAGS_REVERT_CAPTURE review");
            wait(cx, hold).await;
        }
        test.clean(cx, |c| {
            ensure!(c.accepts(&ticket) && c.confirm.as_ref() == Some(&target.review));
            target.verify(&c.data, true)
        })?;
        if first {
            test.click(cx, "component-cancel").await?;
            test.clean(cx, |c| {
                ensure!(!c.accepts(&ticket) && c.confirm.is_none() && !c.pending);
                target.verify(&c.data, true)
            })?;
            target.log(test, "cancelled", true, true);
        } else {
            test.click(cx, "component-confirm").await?;
        }
    }
    let reverted = acknowledgement(test, cx, "revert").await?;
    target.verify(&reverted["inspector"], false)?;
    target.log(test, "reverted", false, true);
    test.visible_control(cx, "property-intensity", 0, false)
        .await?;
    if hold != 0 {
        println!("MAGS_REVERT_CAPTURE reverted");
        wait(cx, hold).await;
    }
    test.clean(cx, |c| target.verify(&c.data, false))?;
    undo(test, cx, &target, true).await?;
    undo(test, cx, &target, false).await?;
    println!("MAGS_REVERT_DONE");
    Ok(())
}
