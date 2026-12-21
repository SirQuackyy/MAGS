use super::*;

fn ticket(value: &Value) -> bool {
    value
        .as_str()
        .is_some_and(|s| s.len() == 32 && s.bytes().all(|b| b.is_ascii_hexdigit()))
}

fn project_scene(path: &str) -> bool {
    path.len() <= 768
        && path.starts_with("Assets/")
        && path.ends_with(".unity")
        && !path
            .chars()
            .any(|c| c.is_control() || "\\:*?\"<>|".contains(c))
        && path
            .split('/')
            .all(|p| !p.is_empty() && !p.starts_with('.') && !p.ends_with('.') && p.trim() == p)
}

fn check_request(args: &Value, epoch: &str) -> Result<()> {
    ensure!(
        EditorSession::scene_dialog(args)
            && args["sceneDocuments"] == 1
            && ticket(&args["sceneSet"])
            && !epoch.is_empty()
            && args["expectedEpoch"] == epoch
            && args["revision"].as_u64().is_some_and(|n| n > 0)
            && args["treeRevision"].as_u64().is_some_and(|n| n > 0)
            && args["activeScene"].is_string()
            && (args["id"].is_null() || args["id"].is_string())
            && args.as_object().is_some_and(|o| o.keys().all(|k| matches!(
                k.as_str(),
                "action"
                    | "sceneDocuments"
                    | "expectedEpoch"
                    | "sceneSet"
                    | "activeScene"
                    | "revision"
                    | "treeRevision"
                    | "id"
            ))),
        "Refresh the scene before changing documents."
    );
    Ok(())
}

fn verified_outcome(
    args: &Value,
    receipt: &Value,
    status: &Value,
    snapshot: &Value,
) -> Result<(&'static str, bool)> {
    let action = args["action"].as_str().context("Missing scene command")?;
    ensure!(
        receipt["documentAction"] == action
            && receipt["sourceSceneSet"] == args["sceneSet"]
            && receipt["sceneSet"] != args["sceneSet"]
            && ticket(&receipt["sceneSet"]),
        "Missing scene dialog receipt."
    );
    let active = receipt["activeScene"]
        .as_str()
        .context("Missing active scene")?;
    let (mut revision, mut tree) = (
        args["revision"].as_u64().context("Missing revision")?,
        args["treeRevision"]
            .as_u64()
            .context("Missing hierarchy revision")?,
    );
    for state in [receipt, status, snapshot] {
        ensure!(
            state["epoch"] == args["expectedEpoch"]
                && state["sceneDocuments"] == 1
                && state["playing"] == false
                && state["activeScene"] == active
                && state["sceneSet"] == receipt["sceneSet"]
                && state["revision"].as_u64().is_some_and(|n| n >= revision)
                && state["treeRevision"].as_u64().is_some_and(|n| n >= tree),
            "Unity scene changed during recovery."
        );
        revision = state["revision"].as_u64().unwrap();
        tree = state["treeRevision"].as_u64().unwrap();
    }
    ensure!(
        snapshot["rows"].as_array().is_some_and(|r| r.len() <= 2048)
            && snapshot["limited"].is_boolean(),
        "Missing hierarchy after scene dialog."
    );
    let (message, changed) = match (action, receipt["documentOutcome"].as_str()) {
        ("newScene", Some("created")) if active.is_empty() => ("New scene · unsaved", true),
        ("openScene", Some("opened")) if project_scene(active) => ("Scene opened in Unity", true),
        ("openScene", Some("invalid")) => (
            "Choose an imported .unity scene under this project’s Assets folder.",
            false,
        ),
        ("openScene", Some("cancelled")) => ("Open Scene cancelled", false),
        ("newScene", Some("cancelled")) => ("New Scene cancelled", false),
        (_, Some("stale")) => (
            "Scene or selection changed · check Unity before continuing.",
            false,
        ),
        _ => bail!("Unverified scene change."),
    };
    if changed {
        ensure!(
            receipt["revision"].as_u64() > args["revision"].as_u64()
                && receipt["treeRevision"].as_u64() > args["treeRevision"].as_u64(),
            "Scene hierarchy was not replaced."
        );
    }
    Ok((message, changed))
}

impl EditorSession {
    pub fn scene_dialog(args: &Value) -> bool {
        matches!(args["action"].as_str(), Some("newScene" | "openScene"))
    }

    /// One desktop-owned dialog followed only by independent, read-only recovery.
    /// The selected file never crosses the wire as an instruction to open a path.
    pub async fn change_scene(&self, args: Value) -> Result<(Value, &'static str, bool)> {
        let epoch = self.epoch.as_deref().context("Missing Editor session")?;
        check_request(&args, epoch)?;
        ensure!(
            self.supports("editor_objects") && !self.validate()?.is_playing,
            "Open Unity in Edit Mode."
        );
        let mut request = args.clone();
        request["issuedMs"] = json!(crate::db::now_ms());
        request["editorEpoch"] = json!(epoch);
        let opts = CallOptions {
            timeout: Duration::from_secs(SAVE_DIALOG_SECONDS),
            allow_batch: false,
            ..Default::default()
        };
        let receipt = self
            .bridge
            .call_interactive("editor_objects", request, &opts)
            .await
            .and_then(|reply| reply.into_result());
        // Even if the reply is lost, seek fresh status. Never infer success from it.
        let min = receipt
            .as_ref()
            .ok()
            .and_then(|v| v["revision"].as_u64())
            .or_else(|| args["revision"].as_u64())
            .unwrap_or_default();
        let status = self.status_after_save(min).await?;
        let receipt = receipt?;
        let snapshot = self
            .request("editor_objects", json!({"action":"snapshot"}))
            .await?;
        let (message, changed) = verified_outcome(&args, &receipt, &status, &snapshot)?;
        Ok((snapshot, message, changed))
    }
}

#[cfg(test)]
mod tests;
