//! Persist only a correlation ID. Neither recovery nor the Editor can
//! reconstruct a command from this marker. Ordinary polling never creates one.
use super::*;
use crate::unity::BridgeResponse;
use std::{fs, path::PathBuf};

const DIRECTORY: &str = "studio-receipts";
const WAIT: &str =
    "Waiting for the original Unity receipt. Check Unity and reconnect. No action was repeated.";

fn guarded(command: &str, args: &Value) -> bool {
    match command {
        "ping" | "console" | "scene_graph" | "screenshot" | "build_preflight" | "viewport_open"
        | "viewport_close" => false,
        "lighting_snapshot" | "lighting_bake_status" => false,
        "lighting_bake_reviewed" => args["op"] != "review",
        "lighting_study" => args["op"] != "compare",
        "play_mode" => args["action"] != "status",
        "editor_objects" => match args["action"].as_str() {
            Some(
                "snapshot" | "status" | "assetUsage" | "assetPlan" | "assetVerify" | "assetLocate"
                | "reviewDelete" | "snapQuery" | "frame" | "handleMode" | "focusGame" | "select"
                | "pick",
            ) => false,
            Some("inspect") => !matches!(
                args["op"].as_str(),
                Some("list" | "read" | "catalog" | "fields" | "describe" | "search")
            ),
            _ => true,
        },
        // New interactive commands must opt in to bypassing the write barrier.
        _ => true,
    }
}

pub(crate) struct Ticket {
    file: fs::File,
    marker: PathBuf,
}
fn folder(mb: &Path) -> Result<PathBuf> {
    let dir = mb.join(DIRECTORY);
    if dir.try_exists()? {
        ensure!(
            dir.symlink_metadata()?.is_dir() && dir.canonicalize()? == dir,
            "Invalid Unity receipt folder"
        );
    }
    Ok(dir)
}
fn outstanding(dir: &Path) -> Result<Vec<PathBuf>> {
    let mut files = vec![];
    if dir.try_exists()? {
        for entry in fs::read_dir(dir)? {
            let path = entry?.path();
            if path.extension().is_some_and(|x| x == "pending") {
                ensure!(files.len() < 16, "{WAIT}");
                files.push(path);
            }
        }
    }
    Ok(files)
}

impl Ticket {
    pub(crate) fn begin(mb: &Path, command: &str, args: &Value, id: &str) -> Result<Option<Self>> {
        if !guarded(command, args) {
            return Ok(None);
        }
        let dir = folder(mb)?;
        fs::create_dir_all(&dir)?;
        ensure!(
            folder(mb)? == dir && outstanding(&dir)?.is_empty(),
            "{WAIT}"
        );
        let marker = dir.join(format!("{id}.pending"));
        let file = fs::OpenOptions::new()
            .create_new(true)
            .write(true)
            .read(true)
            .open(&marker)?;
        let ticket = Self { file, marker };
        if ticket.file.try_lock().is_err() || outstanding(&dir)?.len() != 1 {
            ticket.finish()?;
            bail!("{WAIT}");
        }
        Ok(Some(ticket))
    }
    pub(crate) fn finish(self) -> Result<()> {
        fs::remove_file(&self.marker).context(WAIT)?;
        let _ = fs::remove_file(self.marker.with_extension("json"));
        Ok(())
    }
}
fn read(path: &Path, id: &str) -> Result<BridgeResponse> {
    let meta = path.symlink_metadata()?;
    ensure!(meta.is_file() && meta.len() <= 16 * 1024 * 1024, "{WAIT}");
    let response: BridgeResponse = serde_json::from_slice(&fs::read(path)?).context(WAIT)?;
    ensure!(
        response.id == id && response.protocol == PROTOCOL && !interrupted(&response),
        "{WAIT}"
    );
    Ok(response)
}
pub(crate) fn interrupted(response: &BridgeResponse) -> bool {
    !response.ok
        && response.error.as_deref().is_some_and(|s| {
            s.starts_with("interrupted:") || s.starts_with("failed to serialise result:")
        })
}
/// Only check after the matching heartbeat and ping. The caller will load a
/// new snapshot before any Scene editing controls become available.
pub(crate) fn reconcile(mb: &Path) -> Result<()> {
    for marker in outstanding(&folder(mb)?)? {
        let id = marker
            .file_stem()
            .and_then(|p| p.to_str())
            .context(WAIT)?
            .to_owned();
        ensure!(
            uuid::Uuid::parse_str(&id).is_ok_and(|v| v.to_string() == id)
                && marker.symlink_metadata()?.is_file(),
            "{WAIT}"
        );
        let file = fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open(&marker)?;
        file.try_lock().map_err(|_| anyhow::anyhow!(WAIT))?;
        let backup = marker.with_extension("json");
        let original = mb.join("outbox").join(format!("{id}.json"));
        let value = if backup.try_exists()? {
            read(&backup, &id)?
        } else {
            read(&original, &id).context(WAIT)?
        };
        note(if value.ok {
            "Original request completed"
        } else {
            "Original request returned an error"
        });
        Ticket { file, marker }.finish()?;
        // The usual mailbox janitor owns any leftover outbox file.
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn scope_covers_new_writes_while_diagnostic_reads_stay_available() {
        for (name, args) in [
            ("lighting_study", json!({"op":"compare"})),
            ("lighting_bake_reviewed", json!({"op":"review"})),
            ("lighting_bake_status", json!({"ticket":"reviewed"})),
            ("editor_objects", json!({"action":"assetPlan"})),
            ("editor_objects", json!({"action":"inspect","op":"fields"})),
            ("play_mode", json!({"action":"status"})),
            ("viewport_open", json!({})),
            ("build_preflight", json!({})),
            ("console", json!({})),
        ] {
            assert!(!guarded(name, &args), "{name} {args}");
        }
        for (name, args) in [
            ("future_mutation", json!({})),
            ("lighting_bake_reviewed", json!({"op":"start"})),
            ("lighting_bake_reviewed", json!({})),
            ("lighting_study", json!({"op":"restore"})),
            ("editor_objects", json!({"action":"inspect","op":"remove"})),
            ("editor_objects", json!({"action":"openScene"})),
            ("editor_objects", json!({"action":"saveAs"})),
            ("play_mode", json!({"action":"step"})),
            ("run_tests", json!({})),
        ] {
            assert!(guarded(name, &args), "{name} {args}");
        }
    }

    #[tokio::test]
    async fn an_unobserved_panel_cannot_publish_over_an_unconfirmed_scene_write() {
        let root = tempfile::tempdir().unwrap();
        let project = root.path().canonicalize().unwrap();
        let session = EditorSession {
            bridge: UnityBridge::new(&project, None),
            pid: 71,
            epoch: Some("shown".into()),
            version: "fixture".into(),
            commands: ["editor_objects", "lighting_study", "build_scene_order"]
                .map(String::from)
                .into_iter()
                .collect(),
            stream_owner: String::new(),
        };
        let mb = session.bridge.mailbox();
        fs::create_dir_all(&mb).unwrap();
        let pulse = json!({"protocol":PROTOCOL,"pid":71,"unityVersion":"fixture",
            "projectPath":project, "utcMs":crate::db::now_ms()});
        fs::write(mb.join("heartbeat.json"), pulse.to_string()).unwrap();
        let id = uuid::Uuid::now_v7().to_string();
        assert!(!active());
        let original = Ticket::begin(&mb, "editor_objects", &json!({"action":"commit"}), &id)
            .unwrap()
            .unwrap();
        drop(original);
        for (name, args) in [
            ("editor_objects", json!({"action":"assetMove"})),
            ("lighting_study", json!({"op":"apply"})),
            ("build_scene_order", json!({})),
        ] {
            let failure = session.request(name, args).await.unwrap_err();
            assert_eq!(failure.to_string(), WAIT);
            assert_eq!(fs::read_dir(mb.join("inbox")).unwrap().count(), 0);
            assert_eq!(outstanding(&folder(&mb).unwrap()).unwrap().len(), 1);
        }
    }

    #[tokio::test]
    async fn reconnect_requires_a_matching_terminal_receipt_and_never_republishes() {
        let root = tempfile::tempdir().unwrap();
        let mb = root.path().canonicalize().unwrap();
        let log = History::default();
        let id = uuid::Uuid::now_v7().to_string();
        log.observe("Edit", Instant::now(), async {
            let args = json!({"action":"commit"});
            let t = Ticket::begin(&mb, "editor_objects", &args, &id)?.unwrap();
            let receipt = t.marker.with_extension("json");
            assert!(Ticket::begin(
                &mb,
                "editor_objects",
                &args,
                &uuid::Uuid::now_v7().to_string()
            )
            .is_err());
            assert!(
                Ticket::begin(&mb, "editor_objects", &json!({"action":"status"}), &id)?.is_none()
            );
            assert!(reconcile(&mb).is_err());
            drop(t);
            assert!(reconcile(&mb).is_err());
            for item in [
                json!({"protocol":1,"id":"different","ok":true}),
                json!({"protocol":2,"id":id,"ok":true}),
                json!({"protocol":1,"id":id,"ok":false,"error":"interrupted: reload"}),
            ] {
                fs::write(&receipt, item.to_string())?;
                assert!(reconcile(&mb).is_err());
            }
            fs::write(
                &receipt,
                json!({"protocol":1,"id":id,"ok":true}).to_string(),
            )?;
            reconcile(&mb)?;
            assert!(!receipt.exists() && !mb.join("inbox").exists());
            let t = Ticket::begin(&mb, "editor_objects", &args, &id)?.unwrap();
            drop(t);
            fs::create_dir(mb.join("outbox"))?;
            fs::write(
                mb.join("outbox").join(format!("{id}.json")),
                json!({"protocol":1,"id":id,"ok":false,"error":"rejected"}).to_string(),
            )?;
            reconcile(&mb)?;
            assert!(outstanding(&folder(&mb)?)?.is_empty());
            Ok(())
        })
        .await
        .unwrap();
    }
}
