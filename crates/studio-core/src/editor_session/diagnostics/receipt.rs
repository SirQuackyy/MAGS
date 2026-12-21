//! Persist only a correlation ID. Neither recovery nor the Editor can
//! reconstruct a command from this marker. Ordinary polling never creates one.
use super::*;
use crate::unity::BridgeResponse;
use std::{fs, path::PathBuf};

const DIRECTORY: &str = "studio-receipts";
pub(crate) const CONFLICT: &str =
    "Unity returned conflicting receipts. Check the original action in Unity. Editing stays paused.";
const WAIT: &str =
    "Waiting for the original Unity receipt. Check Unity and reconnect. No action was repeated.";

/// A write reached the mailbox or is blocked behind an unresolved write. The
/// caller needs the original outcome before it can enable editing again.
#[derive(Debug)]
pub(crate) struct Unconfirmed(pub(crate) &'static str);

impl std::fmt::Display for Unconfirmed {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.0)
    }
}

impl std::error::Error for Unconfirmed {}

impl Unconfirmed {
    pub(crate) fn waiting() -> Self {
        Self(WAIT)
    }
}

fn guarded(command: &str, args: &Value) -> bool {
    match command {
        "ping" | "console" | "scene_graph" | "screenshot" | "build_preflight" | "viewport_open"
        | "viewport_close" | "animation_clip_read" | "animation_pose_read"
        | "animation_source_clips" | "animation_source_clip_keys" | "animation_source_clip_pose" => false,
        "lighting_snapshot" | "lighting_bake_status" => false,
        "lighting_bake_reviewed" | "sprite_sheet_install_reviewed"
        | "sprite_sheet_install_role_reviewed" => args["op"] != "review",
        "lighting_study" => args["op"] != "compare",
        "data_table_reviewed" => args["op"] != "validate",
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
    locked: bool,
}

impl Drop for Ticket {
    fn drop(&mut self) {
        if self.locked {
            // A concurrent Unix child can inherit the open file description
            // until exec. Release the lock now, even if a duplicate stays open.
            let _ = self.file.unlock();
        }
    }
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
        ensure!(folder(mb)? == dir, "Invalid Unity receipt folder");
        if !outstanding(&dir)?.is_empty() {
            return Err(Unconfirmed::waiting().into());
        }
        let marker = dir.join(format!("{id}.pending"));
        let file = fs::OpenOptions::new()
            .create_new(true)
            .write(true)
            .read(true)
            .open(&marker)?;
        let locked = file.try_lock().is_ok();
        let ticket = Self { file, marker, locked };
        if !locked || outstanding(&dir)?.len() != 1 {
            ticket.finish()?;
            return Err(Unconfirmed::waiting().into());
        }
        Ok(Some(ticket))
    }
    /// New Editors write a minimal status before publishing the full reply.
    /// Never let either one silently overrule the other. Older Editors can
    /// still complete with only the original protocol-1 outbox response.
    pub(crate) fn confirm(self, response: &BridgeResponse) -> Result<()> {
        let backup = self.marker.with_extension("json");
        let id = self
            .marker
            .file_stem()
            .and_then(|p| p.to_str())
            .context(WAIT)?;
        ensure!(response.id == id && response.protocol == PROTOCOL, "{WAIT}");
        terminal(response)?;
        if let Some(status) = optional(&backup, id)? {
            agree(&status, response)?;
        }
        self.finish()
    }

    pub(crate) fn finish(self) -> Result<()> {
        fs::remove_file(&self.marker).context(WAIT)?;
        let _ = fs::remove_file(self.marker.with_extension("json"));
        Ok(())
    }
}
fn terminal(response: &BridgeResponse) -> Result<()> {
    ensure!(!interrupted(response), "{WAIT}");
    ensure!(
        !response.ok || response.error.as_deref().is_none_or(str::is_empty),
        "{CONFLICT}"
    );
    Ok(())
}

fn agree(status: &BridgeResponse, full: &BridgeResponse) -> Result<()> {
    // The backup intentionally omits result, duration, logs and error details.
    ensure!(status.ok == full.ok, "{CONFLICT}");
    Ok(())
}

fn optional(path: &Path, id: &str) -> Result<Option<BridgeResponse>> {
    let meta = match path.symlink_metadata() {
        Ok(meta) => meta,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e).context(WAIT),
    };
    ensure!(meta.is_file() && meta.len() <= 16 * 1024 * 1024, "{WAIT}");
    let response: BridgeResponse = serde_json::from_slice(&fs::read(path)?).context(WAIT)?;
    ensure!(response.id == id && response.protocol == PROTOCOL, "{WAIT}");
    terminal(&response)?;
    Ok(Some(response))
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
        let ticket = Ticket {
            file,
            marker,
            locked: true,
        };
        let backup = ticket.marker.with_extension("json");
        let original = mb.join("outbox").join(format!("{id}.json"));
        let value = match (optional(&backup, &id)?, optional(&original, &id)?) {
            (Some(status), Some(full)) => {
                agree(&status, &full)?;
                status
            }
            (Some(one), None) | (None, Some(one)) => one,
            (None, None) => bail!("{WAIT}"),
        };
        note(if value.ok {
            "Original request completed"
        } else {
            "Original request returned an error"
        });
        ticket.finish()?;
        // The usual mailbox janitor owns any leftover outbox file.
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(unix)]
    #[test]
    fn a_duplicate_descriptor_does_not_hold_the_lock_after_the_writer_drops() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let mb = tmp.path().canonicalize()?;
        let id = uuid::Uuid::now_v7().to_string();
        let ticket = Ticket::begin(&mb, "editor_objects", &json!({"action":"commit"}), &id)?
            .context("expected a guarded write ticket")?;
        let duplicate = ticket.file.try_clone()?;
        let receipt = ticket.marker.with_extension("json");
        fs::write(&receipt, json!({"protocol":1,"id":id,"ok":true}).to_string())?;
        assert!(reconcile(&mb).is_err(), "an active writer must keep its lock");
        drop(ticket);
        reconcile(&mb)?;
        assert!(outstanding(&folder(&mb)?)?.is_empty());
        drop(duplicate);
        Ok(())
    }

    #[test]
    fn contradictory_outcomes_keep_the_write_barrier_until_consistent() -> Result<()> {
        for success in [true, false] {
            let tmp = tempfile::tempdir()?;
            let mb = tmp.path().canonicalize()?;
            fs::create_dir(mb.join("outbox"))?;
            let id = uuid::Uuid::now_v7().to_string();
            let args = json!({"action":"saveAs"});
            let t = Ticket::begin(&mb, "editor_objects", &args, &id)?.unwrap();
            let marker = t.marker.clone();
            let status = marker.with_extension("json");
            let out = mb.join("outbox").join(format!("{id}.json"));
            let reply = json!({"protocol":1,"id":id,"ok":success,"durationMs":6,
                "result":{"value":1},"logs":["private detail"]});
            fs::write(&out, reply.to_string())?;
            fs::write(
                &status,
                json!({"protocol":1,"id":id,"ok":!success}).to_string(),
            )?;
            let err = t
                .confirm(&serde_json::from_value(reply.clone())?)
                .unwrap_err();
            assert_eq!(err.to_string(), CONFLICT);
            assert_eq!(reconcile(&mb).unwrap_err().to_string(), CONFLICT);
            assert!(marker.exists() && status.exists() && out.exists());
            assert!(Ticket::begin(
                &mb,
                "play_mode",
                &json!({"action":"step"}),
                &uuid::Uuid::now_v7().to_string()
            )
            .is_err());
            for bad in [
                json!({"protocol":1,"id":id,"ok":false,"error":"interrupted: reload"}),
                json!({"protocol":1,"id":id,"ok":true,"error":"failure"}),
                json!({"protocol":1,"id":"different","ok":!success}),
            ] {
                fs::write(&out, bad.to_string())?;
                assert!(reconcile(&mb).is_err());
                assert!(marker.exists() && status.exists());
            }
            fs::write(&out, reply.to_string())?;
            fs::write(
                &status,
                json!({"protocol":1,"id":id,"ok":success}).to_string(),
            )?;
            reconcile(&mb)?;
            assert!(!marker.exists() && !status.exists() && out.exists());
            assert!(!mb.join("inbox").exists());
        }
        Ok(())
    }

    #[test]
    fn live_receipt_matches_minimal_status_or_legacy_outbox_only() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let mb = tmp.path().canonicalize()?;
        for legacy in [true, false] {
            let id = uuid::Uuid::now_v7().to_string();
            let t = Ticket::begin(&mb, "play_mode", &json!({"action":"stop"}), &id)?.unwrap();
            if !legacy {
                fs::write(
                    t.marker.with_extension("json"),
                    json!({"protocol":1,"id":id,"ok":true}).to_string(),
                )?;
            }
            let response = serde_json::from_value(
                json!({"protocol":1,"id":id,"ok":true,"result":{"playing":false}}),
            )?;
            t.confirm(&response)?;
            assert!(outstanding(&folder(&mb)?)?.is_empty());
        }
        Ok(())
    }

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
            commands: [
                "editor_objects",
                "lighting_study",
                "build_scene_order",
                "feel_profile_apply",
                "vehicle_profile_apply",
                "level_build",
            ]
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
            ("feel_profile_apply", json!({})),
            ("vehicle_profile_apply", json!({})),
            ("level_build", json!({})),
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
            for command in [
                "animation_clip_read",
                "animation_pose_read",
                "animation_source_clips",
                "animation_source_clip_keys",
                "animation_source_clip_pose",
            ] {
                assert!(Ticket::begin(
                    &mb,
                    command,
                    &json!({}),
                    &uuid::Uuid::now_v7().to_string(),
                )?.is_none());
            }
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
