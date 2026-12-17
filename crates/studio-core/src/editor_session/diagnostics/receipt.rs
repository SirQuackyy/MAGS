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
        "run_tests" | "build_scene_order" => true,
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
        _ => false,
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
        if !active() || !guarded(command, args) {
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
