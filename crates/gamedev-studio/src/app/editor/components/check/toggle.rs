//! One changed enabled flag on the saved Bell followed by a real Ctrl+Z.
//! Never replay a write, and never undo an unacknowledged or unrelated edit.
use super::*;

const MARKER: &str = "Library/MagsInspectorToggle.json";
const ISSUED: &str = "Library/MagsInspectorToggle.issued";
const HIT: &str = "component-toggle";

pub(super) fn marked(root: &Path) -> bool {
    let file = root.join(MARKER);
    let ticket = std::env::var("MAGS_COMPONENT_TOGGLE").unwrap_or_default();
    root.file_name().is_some_and(|v|v=="Lab")
        && !root.join(".git").try_exists().unwrap_or(true)
        && std::env::var("MAGS_TOGGLE_WRITE").as_deref()==Ok("1")
        && ["MAGS_COMPONENT_KEYS","MAGS_COMPONENT_WRITE","MAGS_COMPONENT_FIND","MAGS_COMPONENT_PREFAB","MAGS_COMPONENT_NESTED","MAGS_COMPONENT_REVERT"]
            .into_iter().all(|key|std::env::var_os(key).is_none())
        && ticket.len()==32 && ticket.bytes().all(|c|c.is_ascii_hexdigit())
        && file.canonicalize().is_ok_and(|v|v==file)
        && file.symlink_metadata().is_ok_and(|m|m.is_file() && m.len()<1024)
        && std::fs::read(file).ok().and_then(|b|serde_json::from_slice::<Value>(&b).ok())
            .is_some_and(|v|v==json!({"ticket":ticket,"source":std::env::var("MAGS_COMPONENT_ID").ok(),
                "epoch":std::env::var("MAGS_COMPONENT_EPOCH").ok(),"pid":std::env::var("MAGS_COMPONENT_PID").ok()}))
}

pub(super) fn view(data: &Value, enabled: bool, epoch: &str) -> Result<()> {
    let prefix = format!("{epoch}.");
    let rows = &data["components"];
    let item = &rows[1];
    let detail = &data["detail"];
    ensure!(
        data["count"] == 2
            && data["pages"] == 1
            && data["page"] == 0
            && !epoch.is_empty()
            && rows.as_array().is_some_and(|items| items.len() == 2
                && items.iter().all(|row| row["key"]
                    .as_str()
                    .and_then(|key| key.strip_prefix(&prefix))
                    .is_some_and(|id| !id.is_empty())))
            && rows[0]["type"] == "UnityEngine.Transform"
            && rows[0]["key"] != item["key"]
            && item["type"] == "UnityEngine.BoxCollider"
            && item["prefabOrigin"] == ""
            && item["enabled"] == enabled
            && item["override"] == false
            && detail["page"] == 0
            && detail["pages"] == 1
            && super::super::toggle::valid(
                data,
                &json!({"op":"toggle","key":item["key"],"value":!enabled})
            )
            && trigger(data).is_some_and(|p| p["value"] == true)
            && data["signature"]
                .as_str()
                .is_some_and(|s| s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit())),
        "Expected the one saved Bell Box Collider on its original trigger page"
    );
    Ok(())
}

fn record(test: &Replay, step: &str, data: &Value, dirty: bool) {
    println!(
        "MAGS_TOGGLE_STATE {}",
        json!({"step":step,"revision":test.revision,"tree":test.tree,
        "source":test.id,"signature":data["signature"],"key":data["detail"]["key"],"page":data["detail"]["page"],
        "enabled":data["components"][1]["enabled"],"trigger":trigger(data).map(|p|&p["value"]),
        "slots":data["components"].as_array().unwrap().iter().map(|s|s["key"].clone()).collect::<Vec<_>>(),"dirty":dirty})
    );
}

pub(super) async fn run(test: &mut Replay, cx: &mut AsyncApp) -> Result<()> {
    ensure!(
        marked(&test.root) && test.source_name == "Bell" && !test.root.join(ISSUED).try_exists()?
    );
    let epoch = test.session.epoch.clone().unwrap_or_default();
    test.press(cx, "component-read-box").await?;
    let (base, ticket) = test.clean(cx, |c| {
        view(&c.data, true, &epoch)?;
        Ok((c.data.clone(), c.token.clone()))
    })?;
    test.visible_control(cx, HIT, 0, false).await?;
    record(test, "original", &base, false);
    let hold = std::env::var("MAGS_TOGGLE_HOLD_MS")
        .unwrap_or_else(|_| "0".into())
        .parse::<u64>()?;
    ensure!(hold <= 5000);
    if hold > 0 {
        println!("MAGS_TOGGLE_CAPTURE before");
        wait(cx, hold).await;
    }
    test.clean(cx, |c| {
        ensure!(
            c.accepts(&ticket)
                && c.data == base
                && !c.pending
                && c.confirm.is_none()
                && c.field.is_none()
                && c.catalog.is_null()
        );
        Ok(())
    })?;
    // Exclusive issuance happens before mouse-down. A partial click is terminal.
    std::fs::File::create_new(test.root.join(ISSUED))?;
    test.click(cx, HIT).await?;
    let edited = revert::acknowledgement(test, cx, "toggle").await?;
    let disabled = &edited["inspector"];
    view(disabled, false, &epoch)?;
    let mut expected = base["components"].clone();
    expected[1]["enabled"] = json!(false);
    ensure!(
        disabled["components"] == expected && disabled["signature"] != base["signature"],
        "Unexpected component changes. No Undo dispatched."
    );
    record(test, "disabled", disabled, true);
    let pane = test.observe(cx, |s| {
        let e = &s.editor;
        ensure!(
            !e.busy
                && e.panel == Panel::Inspector
                && e.state["revision"] == test.revision
                && e.state["treeRevision"] == test.tree
                && e.state["dirty"] == true
                && e.components.data == *disabled
                && !e.components.accepts(&ticket)
                && e.components.stamp == test.stamp
                && e.components.confirm.is_none()
                && e.components.field.is_none()
                && !e.components.pending
                && s.editor_unobstructed(),
            "Editor changed before Undo"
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
        println!("MAGS_TOGGLE_INPUT ctrl-z");
        w.dispatch_keystroke(Keystroke::parse("ctrl-z").unwrap(), cx);
        Ok(())
    })??;
    let undone = revert::acknowledgement(test, cx, "undo").await?;
    let read = json!({"action":"inspect","op":"read","id":test.id,"revision":test.revision,
        "key":base["detail"]["key"],"page":0,"propertyPage":0});
    let session = test.session.clone();
    let checked = test
        .app
        .update(cx, |s, _| {
            s.backend
                .rt
                .spawn(async move { session.request("editor_objects", read).await })
        })?
        .await??;
    test.observe(cx, |s| {
        ensure!(
            s.editor.state["revision"] == test.revision
                && checked["revision"] == test.revision
                && checked["epoch"] == undone["epoch"]
                && checked["selection"] == undone["selection"]
                && checked["treeRevision"] == test.tree
                && checked["activeScene"] == SCENE
                && checked["playing"] == false
                && checked["dirty"] == false
                && undone["dirty"] == false,
            "Selection or scene was not cleanly restored"
        );
        let restored = &checked["inspector"];
        view(restored, true, &epoch)?;
        ensure!(
            restored["signature"] == base["signature"]
                && restored["components"] == base["components"]
                && restored["detail"] == base["detail"],
            "Serialized fields were not restored"
        );
        record(test, "restored", restored, false);
        Ok(())
    })?;
    println!("MAGS_TOGGLE_DONE");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bell() -> Value {
        json!({"count":2, "page":0, "pages":1, "signature":"a".repeat(64),
            "components":[{"type":"UnityEngine.Transform","key":"abc.1"},
                {"type":"UnityEngine.BoxCollider","key":"abc.2","missing":false,"hidden":false,
                 "toggleable":true, "toggleReason":"", "enabled":true, "prefabOrigin":"", "override":false}],
            "detail":{"key":"abc.2","page":0,"pages":1,
                "properties":[{"path":"m_IsTrigger","kind":"bool","value":true}]}})
    }

    #[test]
    fn requires_the_same_editor_and_exact_bell_slots() {
        let base = bell();
        assert!(view(&base, true, "abc").is_ok());
        assert!(view(&base, true, "other").is_err());
        for (pointer, value) in [
            ("/signature", json!("short")),
            ("/components/0/key", json!("abc.2")),
            ("/components/0/key", json!("other.1")),
            ("/components/1/type", json!("UnityEngine.MeshCollider")),
            ("/components/1/override", json!(true)),
            ("/components/1/prefabOrigin", json!("inherited")),
            ("/detail/page", json!(1)),
            ("/detail/properties/0/value", json!(false)),
        ] {
            let mut changed = base.clone();
            *changed.pointer_mut(pointer).unwrap() = value;
            assert!(view(&changed, true, "abc").is_err(), "{pointer}");
        }
    }

    #[test]
    fn disabled_read_requires_trigger_preserved_and_enabled_bit_changed() {
        let mut edited = bell();
        assert!(view(&edited, false, "abc").is_err());
        edited["components"][1]["enabled"] = json!(false);
        assert!(view(&edited, false, "abc").is_ok());
        edited["detail"]["properties"][0]["value"] = json!(false);
        assert!(view(&edited, false, "abc").is_err());
    }
}
