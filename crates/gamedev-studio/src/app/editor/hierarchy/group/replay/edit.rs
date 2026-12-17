//! Optional write lane. Never arm it from the ordinary selection replay.
use super::*;

fn marker(lab: &Lab) -> Result<()> {
    let ticket = std::env::var("MAGS_GROUP_WRITE")?;
    let path = lab.root.join("Library/MagsGroupLights.json");
    ensure!(
        ticket.len() == 32
            && ticket.bytes().all(|v| v.is_ascii_hexdigit())
            && path.canonicalize().is_ok_and(|p| p == path)
            && path.metadata().is_ok_and(|m| m.is_file() && m.len() < 1024)
    );
    let data: Value = serde_json::from_slice(&std::fs::read(path)?)?;
    ensure!(
        data == json!({"ticket":ticket,"pid":lab.session.pid,"epoch":lab.session.epoch,
        "first":lab.first,"second":lab.second,"tree":lab.tree})
    );
    Ok(())
}

pub(super) fn enabled(lab: &Lab) -> Result<bool> {
    if std::env::var_os("MAGS_GROUP_WRITE").is_none() {
        return Ok(false);
    }
    marker(lab)?;
    ensure!(
        lab.root
            .join("Library/MagsGroupLights.issued")
            .symlink_metadata()
            .is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound),
        "already issued"
    );
    Ok(true)
}

pub(super) fn issue(lab: &Lab) -> Result<()> {
    marker(lab)?;
    std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(lab.root.join("Library/MagsGroupLights.issued"))?;
    Ok(())
}

pub(super) fn verify(e: &Editor, lab: &Lab, step: &str, initial: &Value) -> Result<()> {
    let rows = members(&e.state);
    let current = &e.state["selectionGroup"];
    ensure!(
        e.state["editGroupLights"] == 1
            && current["primary"] == initial["primary"]
            && rows.len() == 2
            && e.state["selection"].is_null()
            && e.state["inspector"].is_null()
    );
    for (i, m) in rows.iter().enumerate() {
        let shown = &initial["members"][i];
        ensure!(
            m["id"] == shown["id"]
                && (m["id"] == lab.first || m["id"] == lab.second)
                && m["name"] == QUERY
                && m["scene"] == SCENE
                && m["activeSelf"] == true
                && m["prefab"] == true
                && m["parent"] == shown["parent"]
                && m["position"] == shown["position"]
                && m["rotation"] == shown["rotation"]
                && m["scale"] == shown["scale"]
                && m["light"] == shown["light"]
                && shown["lightEnabled"] == true
                && m["lightEnabled"] == (step != "disabled")
                && m["dirty"] == (step == "disabled")
                && m["lightKey"].is_string()
                && m["lightKey"] == shown["lightKey"]
                && m["lightIssue"].is_null(),
            "member changed at {step}"
        );
        if step == "disabled" {
            ensure!(m["overrides"] == true);
        } else {
            ensure!(m["overrides"] == shown["overrides"]);
        }
    }
    if !matches!(step, "disabled" | "undone") {
        ensure!(current == initial, "group changed before commit");
    }
    let review = e.tree.light_review.as_ref().is_some_and(|r| r.current(e));
    ensure!(
        review == matches!(step, "review" | "review-again"),
        "review state at {step}"
    );
    if step == "cancelled" {
        ensure!(e.message == "Light change cancelled.");
    }
    if step == "disabled" {
        ensure!(
            e.message.starts_with("2 Light components updated"),
            "missing applied receipt"
        );
    }
    Ok(())
}
