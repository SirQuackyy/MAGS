//! Interactive calls never enter the batch recovery path. A session is a
//! capability snapshot for one canonical worktree and one running Editor.
use crate::unity::{CallOptions, Heartbeat, UnityBridge, HEARTBEAT_FRESH_MS, PROTOCOL};
use anyhow::{bail, ensure, Context, Result};
use serde_json::{json, Value};
use std::{
    collections::BTreeSet,
    path::Path,
    time::{Duration, Instant},
};

mod document;
pub mod diagnostics;
mod outline;
mod snap;
pub use outline::SelectionOutline;

const SAVE_DIALOG_SECONDS: u64 = 120;
const SAVE_RECOVERY_SECONDS: u64 = 12;

#[derive(Clone, Debug)]
pub struct EditorSession {
    bridge: UnityBridge,
    pub pid: u32,
    pub epoch: Option<String>,
    pub version: String,
    commands: BTreeSet<String>,
    stream_owner: String,
}

pub struct ShaderCapture {
    pub asset: crate::tool_preview::Asset,
    pub diagnostics: Option<Value>,
    pub scene_mesh: Option<Value>,
}

fn check(root: &Path, h: &Heartbeat, now: i64) -> Result<()> {
    check_heartbeat(root, h, now, false)
}

fn check_heartbeat(root: &Path, h: &Heartbeat, now: i64, bake_progress: bool) -> Result<()> {
    ensure!(
        h.protocol == PROTOCOL && h.pid != 0,
        "Incompatible Editor heartbeat"
    );
    ensure!(
        (-1000..HEARTBEAT_FRESH_MS).contains(&now.saturating_sub(h.utc_ms)),
        "Stale Editor heartbeat"
    );
    ensure!(
        Path::new(&h.project_path).is_absolute()
            && Path::new(&h.project_path).canonicalize()? == root,
        "Wrong Unity project"
    );
    ensure!(
        !h.is_compiling
            && !h.is_updating
            && (!bake_progress || !h.is_playing)
            && (h.busy_job_id.is_none() || bake_progress),
        "Unity busy"
    );
    Ok(())
}

impl EditorSession {
    pub async fn attach(project: &Path) -> Result<Self> {
        let root = project.canonicalize()?;
        let bridge = UnityBridge::new(root.clone(), None);
        let h = bridge.heartbeat().context("Unity offline")?;
        diagnostics::note("Heartbeat read");
        check(&root, &h, crate::db::now_ms())?;
        diagnostics::note("Project and heartbeat verified");
        let opts = CallOptions {
            timeout: Duration::from_secs(4),
            allow_batch: false,
            ..Default::default()
        };
        let ping = bridge
            .call_live("ping", json!({}), &opts)
            .await?
            .into_result()?;
        let path = Path::new(ping["projectPath"].as_str().context("Missing project")?);
        ensure!(
            path.is_absolute()
                && path.canonicalize()? == root
                && ping["unityVersion"] == h.unity_version,
            "Editor identity changed"
        );
        if let Some(pid) = ping["pid"].as_u64() {
            ensure!(pid == h.pid as u64, "Editor restarted");
        }
        let session = Self {
            bridge,
            pid: h.pid,
            epoch: ping["epoch"].as_str().map(str::to_owned),
            version: h.unity_version,
            stream_owner: uuid::Uuid::new_v4().simple().to_string(),
            commands: serde_json::from_value(ping["commands"].clone())?,
        };
        session.validate()?;
        diagnostics::note("Editor identity verified");
        if diagnostics::active() { diagnostics::receipt::reconcile(&session.bridge.mailbox())?; }
        Ok(session)
    }
    pub fn supports(&self, name: &str) -> bool {
        self.commands.contains(name)
    }
    pub fn validate(&self) -> Result<Heartbeat> {
        self.validate_for("", &Value::Null)
    }

    /// Reconcile original receipts after attaching to the matching Editor.
    /// A direct tool can use this before preparing inputs for a new write.
    pub fn reconcile_pending_writes(&self) -> Result<()> {
        self.validate()?;
        diagnostics::receipt::reconcile(&self.bridge.mailbox())
    }

    pub fn write_outcome_unconfirmed(error: &anyhow::Error) -> bool {
        error.downcast_ref::<diagnostics::receipt::Unconfirmed>().is_some()
    }

    fn validate_for(&self, name: &str, args: &Value) -> Result<Heartbeat> {
        let h = self.bridge.heartbeat().context("Unity offline")?;
        // The exclusive bake itself occupies the Editor. Only a read of
        // this ticket may poll during it. The Editor verifies the owner.
        let progress = name == "lighting_bake_status"
            && self.supports("lighting_bake_status")
            && self.supports("lighting_bake_reviewed")
            && self.epoch.as_ref().is_some_and(|e| !e.is_empty())
            && args["ticket"].as_str().is_some_and(|s| {
                s.len() == 32 && s.bytes().all(|c| c.is_ascii_hexdigit())
            });
        check_heartbeat(&self.bridge.project, &h, crate::db::now_ms(), progress)?;
        ensure!(
            h.pid == self.pid && h.unity_version == self.version,
            "Editor restarted"
        );
        Ok(h)
    }

    /// Ordinary Save carries the displayed epoch only when Unity will open
    /// the destination chooser for an untitled scene.
    pub fn save_dialog(args: &Value) -> bool {
        args["action"] == "saveAs"
            || (args["action"] == "save" && args.get("expectedEpoch").is_some())
    }

    /// The write already has its own receipt. Wait for a post-dialog update
    /// and re-read this session only. No caller-supplied action can be replayed.
    pub async fn status_after_save(&self, minimum_revision: u64) -> Result<Value> {
        ensure!(self.supports("editor_objects"), "Editor status unavailable");
        let epoch = self
            .epoch
            .as_deref()
            .filter(|s| !s.is_empty())
            .context("Missing Editor session")?;
        let deadline = Instant::now() + Duration::from_secs(SAVE_RECOVERY_SECONDS);
        let mut after = crate::db::now_ms();
        while Instant::now() < deadline {
            if let Some(h) = self.bridge.heartbeat() {
                ensure!(
                    h.protocol == PROTOCOL
                        && h.pid == self.pid
                        && h.unity_version == self.version
                        && Path::new(&h.project_path).is_absolute()
                        && Path::new(&h.project_path).canonicalize().ok().as_ref()
                            == Some(&self.bridge.project),
                    "Unity session changed. Reconnect."
                );
                // A still-fresh heartbeat from before a short dialog is insufficient.
                if h.utc_ms > after && check(&self.bridge.project, &h, crate::db::now_ms()).is_ok()
                {
                    after = h.utc_ms;
                    let opts = CallOptions {
                        timeout: deadline
                            .saturating_duration_since(Instant::now())
                            .min(Duration::from_secs(2)),
                        allow_batch: false,
                        ..Default::default()
                    };
                    let status = json!({"action":"status","editorEpoch":epoch});
                    if let Ok(reply) = self.bridge.call_live("editor_objects", status, &opts).await
                    {
                        if !reply.ok && reply.error.as_deref() == Some("Editor changed or busy") {
                            // A compile can start between the heartbeat and the read.
                            continue;
                        }
                        let state = reply
                            .into_result()
                            .context("Unity session changed or unavailable. Reconnect.")?;
                        ensure!(
                            state["epoch"] == epoch
                                && state["revision"]
                                    .as_u64()
                                    .is_some_and(|r| r >= minimum_revision),
                            "Unity session changed. Reconnect."
                        );
                        if self.validate().is_ok() {
                            return Ok(state);
                        }
                    }
                }
            }
            tokio::time::sleep(Duration::from_millis(80)).await;
        }
        bail!("Unity is not ready. Reconnect to refresh.")
    }

    /// Render once on the Editor displayed by Materials, with no batch fallback.
    pub async fn render_shader_preview(
        project: &Path,
        pid: u32,
        epoch: &str,
        mut args: Value,
    ) -> Result<ShaderCapture> {
        let session = Self::attach(project).await?;
        ensure!(!epoch.is_empty() && session.pid == pid && session.epoch.as_deref() == Some(epoch),
            "Unity connection changed. Refresh before rendering.");
        ensure!(!session.validate()?.is_playing, "Stop Play Mode before rendering.");
        ensure!(args.is_object(), "Invalid shader preview inputs");
        let target = args.get("sceneMesh").cloned();
        let command = if target.is_some() { "shader_scene_mesh_preview" } else { "shader_preview" };
        ensure!(session.supports(command), "Shader rendering requires a newer AgentBridge.");
        let source = match args["useCurrent"].as_bool() {
            Some(true) => "current",
            _ => "candidate",
        };
        args["editorEpoch"] = json!(epoch);
        let options = CallOptions {
            timeout: Duration::from_secs(45),
            allow_batch: false,
            ..Default::default()
        };
        let reply = session.bridge.call_interactive(command, args, &options).await?;
        let id = reply.id.clone();
        let result = reply.into_result()?;
        let scene_mesh = if let Some(target) = target {
            let receipt = &result["sceneMesh"];
            ensure!(
                target["id"].is_string() && target["scene"].is_string()
                    && target["revision"].as_u64().is_some_and(|n| n > 0)
                    && ["id", "scene", "revision"].iter().all(|field| target[*field] == receipt[*field])
                    && receipt["source"] == source
                    && receipt["fingerprint"].as_str().is_some_and(|hash| {
                        hash.len() == 32 && hash.bytes().all(|c| c.is_ascii_hexdigit())
                    }),
                "Unity did not verify the selected Scene mesh"
            );
            Some(receipt.clone())
        } else {
            None
        };
        let shot = Path::new(result["path"].as_str().context("Unity returned no shader image")?);
        let asset = crate::tool_preview::direct_shader_preview(&session.bridge.project, &id, shot)?;
        Ok(ShaderCapture {
            asset,
            diagnostics: result.get("shaderStatus").filter(|status| status.is_object()).cloned(),
            scene_mesh,
        })
    }

    pub async fn request(&self, name: &str, mut args: Value) -> Result<Value> {
        ensure!(
            name != "editor_objects" || !Self::scene_dialog(&args),
            "Use the guarded scene dialog."
        );
        self.validate_for(name, &args)?;
        diagnostics::note("Heartbeat verified");
        ensure!(self.supports(name), "Unsupported by attached AgentBridge");
        if let Some(epoch) = &self.epoch {
            args["editorEpoch"] = json!(epoch);
        } else if !matches!(
            name,
            "scene_graph" | "console" | "screenshot" | "play_mode" | "run_tests" | "ping"
        ) {
            bail!("Editor upgrade required")
        }
        if name == "editor_objects"
            && matches!(args["action"].as_str(), Some("frame" | "pick" | "begin" | "handleMode" | "alignToView" | "snapQuery" | "snapCommit"))
        {
            args["owner"] = json!(self.stream_owner);
        }
        let probe = if name == "editor_objects" && matches!(args["action"].as_str(), Some("snapQuery" | "snapCommit")) {
            Some(snap::Query::checked(&args)?)
        } else {
            None
        };
        let alignment = (name == "editor_objects" && args["action"] == "alignToView").then(|| {
            // Keep only the identity and gesture fields. Never resend a write.
            (args["id"].clone(), args["scene"].clone(), args["revision"].clone(), args["sequence"].clone())
        });
        let dialog = name == "editor_objects" && Self::save_dialog(&args);
        let original_revision = if dialog {
            ensure!(
                self.epoch
                    .as_deref()
                    .is_some_and(|epoch| !epoch.is_empty() && args["expectedEpoch"] == epoch),
                "Editor changed. Refresh before using Save As."
            );
            Some(
                args["revision"]
                    .as_u64()
                    .context("Refresh the scene before using Save As.")?,
            )
        } else {
            None
        };
        let scene_scope = (dialog && args["action"] == "saveAs" && args["saveAsScope"] == 1)
            .then(|| (args["sceneSet"].clone(), args["documentScene"].clone()));
        let opts = CallOptions {
            timeout: Duration::from_secs(match name {
                // Unity's modal destination chooser waits for the user on the main thread.
                "editor_objects" if dialog => SAVE_DIALOG_SECONDS,
                "run_tests" | "level_build" | "vehicle_track_build_new" => 120,
                "feel_profile_apply" | "vehicle_profile_apply" => 30,
                "lighting_study" if args["op"] == "compare" => 40,
                "lighting_bake_reviewed" if args["op"] == "start" => 3600,
                "lighting_bake_reviewed" => 30,
                "lighting_probes" => 300,
                "lighting_snapshot" | "lighting_apply_reviewed" | "lighting_restore_reviewed" => 180,
                "import_fix" => 900,
                "lod_group_create_reviewed" => 300,
                "data_table_reviewed" => 300,
                "sprite_sheet_install_role_reviewed" => 90,
                "play_mode" => 45,
                _ => 6,
            }),
            allow_batch: false,
            ..Default::default()
        };
        let start = Instant::now();
        let reply = self.bridge.call_interactive(name, args, &opts).await?;
        tracing::info!(id=%reply.id,command=name,editor_ms=reply.duration_ms,elapsed_ms=start.elapsed().as_millis() as u64,ok=reply.ok,"Interactive Unity reply");
        let value = reply.into_result()?;
        if let Some(probe) = probe {
            probe.verify(&value)?;
        }
        if let Some((id, scene, revision, sequence)) = alignment {
            ensure!(
                value["epoch"].as_str() == self.epoch.as_deref()
                    && value["selection"]["id"] == id && id.is_string()
                    && value["selection"]["scene"] == scene && scene.is_string()
                    && value["alignedSequence"] == sequence && sequence.is_u64()
                    && value["revision"].as_u64().zip(revision.as_u64()).is_some_and(|(now, then)| now > then),
                "Alignment unconfirmed. Check the selected object in Unity."
            );
        }
        if let Some(before) = original_revision {
            ensure!(
                value["epoch"].as_str() == self.epoch.as_deref()
                    && value["revision"].as_u64().is_some_and(|revision| revision > before),
                "Save As unconfirmed. Check the scene in Unity before saving again."
            );
        }
        if let Some((scope, source)) = scene_scope {
            let destination = value["savedDocument"].as_str();
            ensure!(
                scope.is_string() && value["sourceSceneSet"] == scope && source.is_string()
                    && destination.is_some_and(|path| path.starts_with("Assets/")
                        && path.ends_with(".unity") && source.as_str() != Some(path))
                    && (value["documentScene"].as_str() == destination
                        || value["activeScene"].as_str() == destination),
                "Save As unconfirmed. Check the scene in Unity before saving again."
            );
        }
        Ok(value)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_explicit_or_untitled_saves_wait_for_a_dialog() {
        assert!(EditorSession::save_dialog(&json!({"action":"saveAs"})));
        assert!(EditorSession::save_dialog(
            &json!({"action":"save","expectedEpoch":"shown"})
        ));
        assert!(!EditorSession::save_dialog(&json!({"action":"save"})));
        assert!(!EditorSession::save_dialog(
            &json!({"action":"rename","expectedEpoch":"shown"})
        ));
    }

    #[test]
    fn only_reviewed_bake_progress_can_poll_a_busy_editor() {
        let dir = tempfile::tempdir().unwrap();
        let project = dir.path().canonicalize().unwrap();
        let mut session = EditorSession {
            bridge: UnityBridge::new(project.clone(), None),
            pid: 71,
            epoch: Some("shown".into()),
            version: "fixture".into(),
            commands: BTreeSet::from(["lighting_bake_status".into(), "lighting_bake_reviewed".into()]),
            stream_owner: String::new(),
        };
        let mailbox = session.bridge.mailbox();
        std::fs::create_dir_all(&mailbox).unwrap();
        let live = json!({"protocol":PROTOCOL, "pid":71, "unityVersion":"fixture",
            "projectPath":project, "utcMs":crate::db::now_ms(), "busyJobId":"bake"});
        let pulse = |h: &Value| {
            std::fs::write(mailbox.join("heartbeat.json"), h.to_string()).unwrap();
        };
        let ticket = json!({"ticket":"a".repeat(32)});
        let status = "lighting_bake_status";
        pulse(&live);
        assert!(session.validate_for(status, &ticket).is_ok());
        assert!(session.validate().is_err());
        for (name, args) in [
            (status, json!({})),
            (status, json!({"ticket":"!".repeat(32)})),
            ("lighting_bake_reviewed", json!({"op":"start"})),
            ("editor_objects", ticket.clone()),
        ] {
            assert!(session.validate_for(name, &args).is_err());
        }
        for (field, bad) in [
            ("projectPath", json!(mailbox)),
            ("pid", json!(72)),
            ("unityVersion", json!("other")),
            ("utcMs", json!(0)),
            ("isPlaying", json!(true)),
            ("isCompiling", json!(true)),
            ("isUpdating", json!(true)),
        ] {
            let mut changed = live.clone();
            changed[field] = bad;
            pulse(&changed);
            assert!(session.validate_for(status, &ticket).is_err(), "{field}");
        }
        pulse(&live);
        session.commands.remove("lighting_bake_reviewed");
        assert!(session.validate_for(status, &ticket).is_err());
        assert!(!mailbox.join("inbox").exists());
    }

    // Use a real disposable mailbox, with no process or editor behind it.
    #[tokio::test]
    async fn after_save_waits_for_progress_and_never_replays_the_write() {
        for (epoch, revision, accepted) in [
            ("shown", 8, true),
            ("reloaded", 9, false),
            ("shown", 7, false),
        ] {
            let dir = tempfile::tempdir().unwrap();
            let session = EditorSession {
                bridge: UnityBridge::new(dir.path().canonicalize().unwrap(), None),
                pid: 71,
                epoch: Some("shown".into()),
                version: "fixture".into(),
                commands: BTreeSet::from(["editor_objects".into()]),
                stream_owner: String::new(),
            };
            let mailbox = session.bridge.mailbox();
            let inbox = mailbox.join("inbox");
            std::fs::create_dir_all(&mailbox).unwrap();
            let pulse = |age, busy| {
                let h = json!({"protocol":PROTOCOL, "pid":71, "unityVersion":"fixture",
                    "projectPath":dir.path(), "utcMs":crate::db::now_ms() - age, "isCompiling":busy});
                std::fs::write(mailbox.join("heartbeat.json"), h.to_string()).unwrap();
            };
            pulse(1500_i64, false);
            let peer = async {
                for busy in [true, false] {
                    tokio::time::sleep(Duration::from_millis(125)).await;
                    assert!(
                        !inbox.exists(),
                        "pre-dialog or busy heartbeat dispatched a request"
                    );
                    pulse(0, busy);
                }
                loop {
                    tokio::time::sleep(Duration::from_millis(10)).await;
                    let Some(path) = std::fs::read_dir(&inbox)
                        .ok()
                        .and_then(|mut items| items.next())
                    else {
                        continue;
                    };
                    let path = path.unwrap().path();
                    let req: Value =
                        serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
                    assert_eq!(req["command"], "editor_objects");
                    assert_eq!(
                        req["args"],
                        json!({"action":"status","editorEpoch":"shown"})
                    );
                    assert!(req["timeoutMs"].as_u64().unwrap() <= 2000);
                    std::fs::remove_file(&path).unwrap();
                    let reply = json!({"protocol":PROTOCOL,"id":req["id"],"ok":true,
                        "result":{"epoch":epoch, "revision":revision}});
                    std::fs::write(
                        mailbox.join("outbox").join(path.file_name().unwrap()),
                        reply.to_string(),
                    )
                    .unwrap();
                    break;
                }
            };
            let (result, ()) = tokio::time::timeout(Duration::from_secs(4), async {
                tokio::join!(session.status_after_save(8), peer)
            })
            .await
            .unwrap();
            assert_eq!(result.is_ok(), accepted);
            assert_eq!(std::fs::read_dir(&inbox).unwrap().count(), 0);
        }
    }

    #[tokio::test]
    async fn rejects_invalid_session_before_dispatch() {
        let dir = tempfile::tempdir().unwrap();
        let other = tempfile::tempdir().unwrap();
        let bridge = UnityBridge::new(dir.path(), None);
        std::fs::create_dir_all(bridge.mailbox()).unwrap();
        assert!(EditorSession::attach(dir.path()).await.is_err());
        let now = crate::db::now_ms();
        let mut h = json!({"protocol":1,"pid":71,"projectPath":dir.path(),"utcMs":now});
        for (key, value) in [
            ("isCompiling", json!(true)),
            ("isUpdating", json!(true)),
            ("busyJobId", json!("import")),
            ("projectPath", json!(other.path())),
            ("utcMs", json!(now - 6000)),
            ("utcMs", json!(now + 5000)),
            ("pid", json!(0)),
            ("protocol", json!(2)),
        ] {
            let old = h[key].take();
            h[key] = value;
            std::fs::write(bridge.mailbox().join("heartbeat.json"), h.to_string()).unwrap();
            assert!(EditorSession::attach(dir.path()).await.is_err());
            assert!(!bridge.mailbox().join("inbox").exists());
            h[key] = old;
        }
    }
}

/// Deltas are normalized to the visible image, not the containing pane.
#[repr(u8)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CameraGesture {
    Orbit = 1,
    Pan = 2,
    Zoom = 3,
    Reset = 4,
    Look = 5,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CameraDelta {
    pub gesture: CameraGesture,
    pub x: f32,
    pub y: f32,
    pub sent_ms: u64,
    pub fly: u8,
    pub speed: u8,
}

#[cfg(unix)]
impl CameraDelta {
    fn packet(self) -> [u8; 16] {
        let mut bytes = [0; 16];
        bytes[0] = 16;
        bytes[1] = self.gesture as u8;
        for (slot, n) in bytes[2..6].chunks_exact_mut(2).zip([self.x, self.y]) {
            slot.copy_from_slice(&((n.clamp(-1., 1.) * 16384.).round() as i16).to_le_bytes());
        }
        bytes[6..14].copy_from_slice(&self.sent_ms.to_le_bytes());
        if self.gesture == CameraGesture::Look {
            bytes[14] = self.fly & 127;
            bytes[15] = self.speed;
        }
        bytes
    }
}

#[test]
#[cfg(unix)]
fn camera_controls_are_compact_bounded_and_distinct_from_game_input() {
    let b = CameraDelta {
        gesture: CameraGesture::Pan,
        x: -2.,
        y: 0.5,
        sent_ms: 513,
        fly: 1,
        speed: 100,
    }
    .packet();
    assert_eq!(b, [16, 2, 0, 192, 0, 32, 1, 2, 0, 0, 0, 0, 0, 0, 0, 0]);
}

/// A render proposal never commits a write. Only editor_objects.commit
/// consumes a gesture and records the real Transform on Unity's Undo stack.
#[derive(Clone, Copy)]
pub struct TransformSample {
    pub gesture: [u8; 32],
    pub revision: u64,
    pub sent_ms: u64,
    pub field: u8,
    pub axis: u8,
    pub value: f32,
}
#[cfg(unix)]
impl TransformSample {
    fn packet(self) -> Option<[u8; 55]> {
        if !(1..=3).contains(&self.field)
            || self.axis >= 3
            || !self.value.is_finite()
            || self.value.abs() > 100000.
            || !self.gesture.iter().all(u8::is_ascii_hexdigit)
        {
            return None;
        }
        let mut bytes = [0; 55];
        bytes[0] = 17;
        bytes[1..33].copy_from_slice(&self.gesture);
        bytes[33..41].copy_from_slice(&self.revision.to_le_bytes());
        bytes[41..49].copy_from_slice(&self.sent_ms.to_le_bytes());
        bytes[49] = self.field;
        bytes[50] = self.axis;
        bytes[51..].copy_from_slice(&self.value.to_le_bytes());
        Some(bytes)
    }
}
#[cfg(unix)]
#[test]
fn transform_packets_are_finite_and_gesture_bound() {
    let sample = TransformSample {
        gesture: [b'a'; 32],
        revision: 9,
        sent_ms: 11,
        field: 2,
        axis: 1,
        value: 32.,
    };
    let bytes = sample.packet().unwrap();
    assert_eq!(
        (bytes[0], bytes[33], bytes[41], bytes[49], bytes[50]),
        (17, 9, 11, 2, 1)
    );
    assert_eq!(&bytes[51..], &32f32.to_le_bytes());
    assert!(TransformSample {
        value: f32::NAN,
        ..sample
    }
    .packet()
    .is_none());
    assert!(TransformSample {
        gesture: [b'g'; 32],
        ..sample
    }
    .packet()
    .is_none());
    assert!(TransformSample { axis: 3, ..sample }.packet().is_none());
}

/// Normalized top-down projection of the selected Transform, captured with
/// the image. With handleModes v1, revision is an opaque projection stamp
/// and position contains the requested Move basis. Older peers send the
/// object revision and parent-space derivatives. Local axes are always present.
#[derive(Debug, Clone, Copy)]
pub struct SelectionAxes {
    pub revision: u64,
    pub pivot: [f32; 2],
    pub position: [[f32; 3]; 3],
    pub local: [[f32; 2]; 3],
    /// Optional display-only silhouette, bound to the same captured projection.
    pub outline: Option<SelectionOutline>,
}

#[cfg(unix)]
impl SelectionAxes {
    fn decode(bytes: [u8; 76]) -> Option<Self> {
        let revision = u64::from_le_bytes(bytes[..8].try_into().ok()?);
        if revision == 0 {
            return None;
        }
        let mut values = [0.; 17];
        for (slot, bytes) in values.iter_mut().zip(bytes[8..].chunks_exact(4)) {
            *slot = f32::from_le_bytes(bytes.try_into().ok()?);
            if !slot.is_finite() || slot.abs() > 1e6 {
                return None;
            }
        }
        let [x, y, a, b, c, d, e, f, g, h, i, j, k, l, m, n, o] = values;
        ((0.0..=1.0).contains(&x) && (0.0..=1.0).contains(&y)).then_some(Self {
            revision,
            pivot: [x, y],
            position: [[a, b, c], [d, e, f], [g, h, i]],
            local: [[j, k], [l, m], [n, o]],
            outline: None,
        })
    }
}

#[cfg(unix)]
fn projection_bytes(v3: bool, hello: &Value) -> Result<usize> {
    let axes = v3 && hello["selectionAxes"] == 1;
    let outline = &hello["selectionOutline"];
    ensure!(
        outline.is_null() || outline == 0 || (axes && outline == 1),
        "Unsupported Scene outline extension"
    );
    Ok(if outline == 1 {
        76 + outline::PACKET
    } else if axes {
        76
    } else {
        0
    })
}

#[cfg(unix)]
fn projected_selection(metadata: &[u8], game: bool) -> Option<SelectionAxes> {
    if game {
        return None;
    }
    let mut axes = SelectionAxes::decode(metadata.get(..76)?.try_into().ok()?)?;
    if !metadata[76..].is_empty() {
        axes.outline = SelectionOutline::decode(metadata[76..].try_into().ok()?, axes.revision);
    }
    Some(axes)
}

#[cfg(unix)]
#[test]
fn selection_outline_keeps_old_frame_offsets_and_rejects_wrong_projection() {
    assert_eq!(projection_bytes(false, &json!({"wire":2})).unwrap(), 0);
    assert_eq!(projection_bytes(true, &json!({"wire":3})).unwrap(), 0);
    assert_eq!(
        projection_bytes(true, &json!({"selectionAxes":1})).unwrap(),
        76
    );
    assert_eq!(
        projection_bytes(true, &json!({"selectionAxes":1,"selectionOutline":0})).unwrap(),
        76
    );
    let current = json!({"selectionAxes":1,"selectionOutline":1});
    assert_eq!(projection_bytes(true, &current).unwrap(), 1240);
    assert!(projection_bytes(false, &current).is_err());
    assert!(projection_bytes(true, &json!({"selectionOutline":1})).is_err());
    assert!(projection_bytes(true, &json!({"selectionAxes":1,"selectionOutline":2})).is_err());
    let mut meta = [0u8; 76 + outline::PACKET];
    meta[0] = 7;
    meta[76] = 7;
    meta[84] = 1;
    meta[92] = 20;
    meta[98] = 20;
    assert!(projected_selection(&meta[..76], false)
        .unwrap()
        .outline
        .is_none());
    assert!(projected_selection(&meta, true).is_none());
    assert_eq!(
        projected_selection(&meta, false)
            .unwrap()
            .outline
            .unwrap()
            .segments()
            .count(),
        3
    );
    meta[76] = 8;
    let axes = projected_selection(&meta, false).unwrap();
    assert_eq!(axes.revision, 7);
    assert!(axes.outline.is_none());
    meta[0] = 0;
    assert!(projected_selection(&meta, false).is_none());
}

#[cfg(unix)]
#[test]
fn invalid_projection_does_not_attach_to_scene() {
    let mut bytes = [0; 76];
    assert!(SelectionAxes::decode(bytes).is_none());
    bytes[0] = 7;
    bytes[72..].copy_from_slice(&0.6f32.to_le_bytes());
    let axes = SelectionAxes::decode(bytes).unwrap();
    assert_eq!(axes.revision, 7);
    assert_eq!(axes.local[2][1], 0.6);
    bytes[12..16].copy_from_slice(&1.5f32.to_le_bytes());
    assert!(SelectionAxes::decode(bytes).is_none());
    bytes[12..16].copy_from_slice(&f32::NAN.to_le_bytes());
    assert!(SelectionAxes::decode(bytes).is_none());
}

/// Wire format v2 is fixed-size, little-endian BGRA8. On Metal the camera is bottom-up and Game is top-down.
/// Never allocate from dimensions reported by the peer.
#[derive(Debug)]
pub struct Frame {
    pub size: PreviewSize,
    pub game: bool,
    pub input: bool,
    /// Some only on a negotiated navigation stream. Zero means no motion yet.
    pub camera_ack: Option<u64>,
    pub transform_preview: bool,
    pub axes: Option<SelectionAxes>,
    pub sequence: u64,
    pub captured_ms: u64,
    pub dropped: u64,
    pub pixels: Vec<u8>,
}

pub const WIDTH: usize = 1280;
pub const HEIGHT: usize = 720;
/// The receiver allocates only known, locally bounded frame sizes. Older
/// bridges ignore the optional previewSize field and stay at full resolution.
#[derive(Clone, Copy, Default, Debug, PartialEq, Eq)]
pub enum PreviewSize {
    #[default]
    Full,
    Compact,
}

impl PreviewSize {
    pub fn dimensions(self) -> (usize, usize) {
        match self {
            Self::Full => (WIDTH, HEIGHT),
            Self::Compact => (960, 540),
        }
    }

    fn bytes(self) -> usize {
        let (width, height) = self.dimensions();
        width * height * 4
    }

    fn negotiate(self, peer: &Value) -> Result<Self> {
        let matches = |size: Self| {
            let (width, height) = size.dimensions();
            peer["width"] == width && peer["height"] == height
        };
        if matches(Self::Full) {
            Ok(Self::Full)
        } else if self == Self::Compact && matches(self) {
            Ok(self)
        } else {
            anyhow::bail!("Unsupported camera stream resolution")
        }
    }
}

fn header(bytes: &[u8; 48], previous: u64, size: PreviewSize) -> Result<(u64, u64, u64)> {
    let (width, height) = size.dimensions();
    let field = |i: usize| u64::from_le_bytes(bytes[i * 8..i * 8 + 8].try_into().unwrap());
    ensure!(
        field(3) == width as u64 && field(4) == height as u64 && field(5) == size.bytes() as u64,
        "Invalid frame format"
    );
    ensure!(field(0) > previous, "Out-of-order frame");
    Ok((field(0), field(1), field(2)))
}

/// One connection's interactive Save gate. A hold never renews itself on
/// packet progress. Only validated post-dialog status can reopen the preview.
#[derive(Clone, Copy, Debug, Default)]
pub struct PreviewGate {
    until: Option<tokio::time::Instant>,
    after_ms: u64,
}

impl PreviewGate {
    pub fn saving() -> Self {
        Self {
            until: Some(
                tokio::time::Instant::now()
                    + Duration::from_secs(SAVE_DIALOG_SECONDS + SAVE_RECOVERY_SECONDS),
            ),
            after_ms: 0,
        }
    }

    pub fn resumed(after_ms: u64) -> Self {
        Self {
            until: None,
            after_ms,
        }
    }

    pub fn is_saving(self) -> bool {
        self.until.is_some()
    }

    pub fn accepts(self, captured_ms: u64) -> bool {
        self.until.is_none() && (self.after_ms == 0 || captured_ms > self.after_ms)
    }
}

/// read_exact and read_u64_le can consume a prefix before yielding. Change
/// only the deadline when a dialog opens or closes, never the read future.
#[cfg(unix)]
async fn preview_read<T>(
    read: impl std::future::Future<Output = std::io::Result<T>>,
    idle: Duration,
    delivered: bool,
    gate: &mut tokio::sync::watch::Receiver<PreviewGate>,
) -> Result<T> {
    use tokio::time::{timeout, timeout_at, Instant};
    if !delivered {
        return Ok(timeout(idle, read).await??);
    }
    tokio::pin!(read);
    loop {
        let held = gate.borrow_and_update().until;
        let deadline = held.unwrap_or_else(|| Instant::now() + idle);
        if held.is_some() && deadline <= Instant::now() {
            bail!("Save dialog preview hold expired");
        }
        tokio::select! {
            biased;
            changed = gate.changed() => changed.context("Preview session ended")?,
            result = timeout_at(deadline, &mut read) => {
                if held.is_some() && result.is_err() {
                    bail!("Save dialog preview hold expired");
                }
                return Ok(result??);
            }
        }
    }
}

#[cfg(all(test, unix))]
mod dialog_camera_tests {
    use super::*;
    use tokio::io::{duplex, AsyncReadExt, AsyncWriteExt};
    use tokio::sync::watch;

    #[tokio::test]
    async fn a_dialog_keeps_the_partial_read_and_resumes_with_a_fresh_deadline() {
        let (tx, mut gate) = watch::channel(PreviewGate::default());
        let (mut reader, mut writer) = duplex(8);
        writer.write_all(&[1, 2]).await.unwrap();
        let mut header = [0; 4];
        let idle = Duration::from_millis(10);
        {
            let read = preview_read(reader.read_exact(&mut header), idle, true, &mut gate);
            tokio::pin!(read);
            assert!(futures::poll!(&mut read).is_pending());
            tx.send(PreviewGate::saving()).unwrap();
            assert!(futures::poll!(&mut read).is_pending());
            tokio::time::sleep(idle * 3).await;
            assert!(futures::poll!(&mut read).is_pending());
            tx.send(PreviewGate::resumed(50)).unwrap();
            assert!(futures::poll!(&mut read).is_pending());
            writer.write_all(&[3, 4, 5]).await.unwrap();
            assert_eq!(read.await.unwrap(), 4);
        }
        assert_eq!(header, [1, 2, 3, 4]);
        assert_eq!(reader.read_u8().await.unwrap(), 5);
        assert!(!gate.borrow().accepts(50));
        assert!(gate.borrow().accepts(51));
    }

    #[tokio::test]
    async fn a_save_cannot_extend_startup_or_the_absolute_hold_limit() {
        let (mut reader, _writer) = duplex(8);
        let (tx, mut gate) = watch::channel(PreviewGate::saving());
        let short = Duration::from_millis(5);
        let startup = preview_read(reader.read_u8(), short, false, &mut gate)
            .await
            .unwrap_err();
        assert!(startup.is::<tokio::time::error::Elapsed>());
        tx.send(PreviewGate {
            until: Some(tokio::time::Instant::now() + short),
            after_ms: 0,
        })
        .unwrap();
        let expired = preview_read(reader.read_u8(), Duration::from_secs(1), true, &mut gate)
            .await
            .unwrap_err();
        assert_eq!(expired.to_string(), "Save dialog preview hold expired");
        tx.send(PreviewGate::resumed(1)).unwrap();
        let normal = preview_read(reader.read_u8(), short, true, &mut gate)
            .await
            .unwrap_err();
        assert!(normal.is::<tokio::time::error::Elapsed>());
    }

    #[tokio::test]
    async fn session_cancellation_and_socket_loss_interrupt_a_hold() {
        for lost_socket in [false, true] {
            let (mut reader, writer) = duplex(8);
            let (tx, mut gate) = watch::channel(PreviewGate::saving());
            assert!(!gate.borrow().accepts(u64::MAX));
            let read = preview_read(reader.read_u8(), Duration::from_secs(1), true, &mut gate);
            tokio::pin!(read);
            assert!(futures::poll!(&mut read).is_pending());
            if lost_socket {
                drop(writer);
            } else {
                drop(tx);
            }
            let result = futures::poll!(&mut read);
            let std::task::Poll::Ready(Err(error)) = result else {
                panic!("camera remained held on disconnect");
            };
            if lost_socket {
                assert!(error.is::<std::io::Error>());
            } else {
                assert_eq!(error.to_string(), "Preview session ended");
            }
        }
    }
}

/// Only a transport interruption after an authenticated frame and a confirmed
/// close can be recovered without a user decision. Protocol errors fail closed.
#[cfg(unix)]
#[derive(Debug, PartialEq)]
pub enum PreviewEnd {
    Finished,
    Interrupted(&'static str),
}
#[cfg(unix)]
fn classify_end(outcome: Result<()>, delivered: bool, closed: bool) -> Result<PreviewEnd> {
    match outcome {
        Ok(()) => Ok(PreviewEnd::Finished),
        Err(error) if delivered && closed => {
            if error.is::<tokio::time::error::Elapsed>() {
                return Ok(PreviewEnd::Interrupted("timeout"));
            }
            if let Some(io) = error.downcast_ref::<std::io::Error>() {
                use std::io::ErrorKind::*;
                if matches!(
                    io.kind(),
                    UnexpectedEof | BrokenPipe | ConnectionReset | ConnectionAborted | TimedOut
                ) {
                    return Ok(PreviewEnd::Interrupted("disconnected"));
                }
            }
            Err(error)
        }
        Err(error) => Err(error),
    }
}

#[test]
#[cfg(unix)]
fn camera_recovery_requires_a_proven_connection_and_release() {
    let disconnected = || Err(std::io::Error::from(std::io::ErrorKind::UnexpectedEof).into());
    assert_eq!(
        classify_end(disconnected(), true, true).unwrap(),
        PreviewEnd::Interrupted("disconnected")
    );
    assert!(classify_end(disconnected(), true, false).is_err());
    assert!(classify_end(disconnected(), false, true).is_err());
    assert!(classify_end(Err(anyhow::anyhow!("Invalid frame format")), true, true).is_err());
    assert_eq!(
        classify_end(Ok(()), true, false).unwrap(),
        PreviewEnd::Finished
    );
}

#[cfg(unix)]
impl EditorSession {
    pub async fn frames(
        &self,
        keys: std::sync::Arc<std::sync::atomic::AtomicU8>,
        sink: impl Fn(Frame) -> bool,
    ) -> Result<()> {
        self.frames_with_control(
            move |_| keys.load(std::sync::atomic::Ordering::Acquire),
            sink,
        )
        .await
    }
    /// The control producer runs on the socket task even when GPUI cannot
    /// paint. Only an explicitly capable peer may receive the idle bit.
    pub async fn frames_with_control(
        &self,
        packet: impl Fn(bool) -> u8,
        sink: impl Fn(Frame) -> bool,
    ) -> Result<()> {
        match self.monitored_frames(packet, sink).await? {
            PreviewEnd::Finished => Ok(()),
            PreviewEnd::Interrupted(reason) => bail!("Camera interrupted ({reason})"),
        }
    }

    /// Reuse the verified Editor identity, never the socket or its owner token.
    /// In particular, a pick from an earlier stream must not bind to a reused sequence.
    pub fn fresh_viewport(&self) -> Self {
        Self {
            stream_owner: uuid::Uuid::new_v4().simple().to_string(),
            ..self.clone()
        }
    }

    pub async fn monitored_frames(
        &self,
        packet: impl Fn(bool) -> u8,
        sink: impl Fn(Frame) -> bool,
    ) -> Result<PreviewEnd> {
        self.camera_stream(packet, None::<fn() -> Option<CameraDelta>>, || None, sink)
            .await
    }

    /// An old peer continues to receive exactly one state byte per interval.
    /// V3 appends a camera input receipt after the source field on each frame.
    pub async fn camera_stream(
        &self,
        packet: impl Fn(bool) -> u8,
        navigation: Option<impl Fn() -> Option<CameraDelta>>,
        transform: impl Fn() -> Option<TransformSample>,
        sink: impl Fn(Frame) -> bool,
    ) -> Result<PreviewEnd> {
        self.camera_stream_at(PreviewSize::Full, packet, navigation, transform, sink)
            .await
    }

    pub async fn camera_stream_at(
        &self,
        requested: PreviewSize,
        packet: impl Fn(bool) -> u8,
        navigation: Option<impl Fn() -> Option<CameraDelta>>,
        transform: impl Fn() -> Option<TransformSample>,
        sink: impl Fn(Frame) -> bool,
    ) -> Result<PreviewEnd> {
        let (_session, gate) = tokio::sync::watch::channel(PreviewGate::default());
        self.camera_stream_with_gate(requested, gate, packet, navigation, transform, sink)
            .await
    }

    pub async fn camera_stream_with_gate(
        &self,
        requested: PreviewSize,
        mut gate: tokio::sync::watch::Receiver<PreviewGate>,
        packet: impl Fn(bool) -> u8,
        navigation: Option<impl Fn() -> Option<CameraDelta>>,
        transform: impl Fn() -> Option<TransformSample>,
        sink: impl Fn(Frame) -> bool,
    ) -> Result<PreviewEnd> {
        use std::os::unix::fs::DirBuilderExt;
        use tokio::{
            io::{AsyncReadExt, AsyncWriteExt},
            net::UnixListener,
            time::timeout,
        };
        struct Endpoint(std::path::PathBuf);
        impl Drop for Endpoint {
            fn drop(&mut self) {
                let _ = std::fs::remove_file(self.0.join("frames"));
                let _ = std::fs::remove_dir(&self.0);
            }
        }

        let owner = self.stream_owner.clone();
        let path = std::path::PathBuf::from(format!("/tmp/mags-{owner}"));
        std::fs::DirBuilder::new().mode(0o700).create(&path)?;
        let endpoint = Endpoint(path);
        let listener = UnixListener::bind(endpoint.0.join("frames"))?;
        let mut open = json!({"owner":owner});
        if navigation.is_some() {
            open["cameraNavigation"] = json!(1);
            open["selectionAxes"] = json!(1);
            open["handleModes"] = json!(1);
            open["selectionOutline"] = json!(1);
        }
        if requested == PreviewSize::Compact {
            open["previewSize"] = json!("960x540");
        }
        let handshake = self.request("viewport_open", open).await?;
        let v3 =
            navigation.is_some() && handshake["wire"] == 3 && handshake["cameraNavigation"] == 1;
        let mut delivered = false;
        let outcome = async {
            ensure!(
                (handshake["wire"] == 2 || v3) && handshake["format"] == "BGRA8",
                "Unsupported camera stream format"
            );
            let size = requested.negotiate(&handshake)?;
            let projection_size = projection_bytes(v3, &handshake)?;
            let wait = Duration::from_secs(4);
            let (mut stream, _) = timeout(wait, listener.accept()).await??;
            drop(listener);
            drop(endpoint);
            let mut token = [0; 32];
            timeout(wait, stream.read_exact(&mut token)).await??;
            ensure!(token == owner.as_bytes(), "Invalid preview owner");
            let (mut stream, mut control) = stream.split();
            let transform_preview = v3 && handshake["transformPreview"] == 1;
            let supports_idle = handshake["idleThrottle"] == true;
            let controls = gate.clone();
            let send = async {
                loop {
                    let held = controls.borrow().until.is_some();
                    let state = if held { 0 } else { packet(supports_idle) };
                    if v3 && !held && state == 0 {
                        let edit = transform_preview
                            .then(&transform)
                            .flatten()
                            .and_then(TransformSample::packet);
                        if let Some(bytes) = edit {
                            control.write_all(&bytes).await?;
                        } else if let Some(delta) = navigation.as_ref().and_then(|take| take()) {
                            control.write_all(&delta.packet()).await?;
                        } else {
                            control.write_all(&[state]).await?;
                        }
                    } else {
                        control.write_all(&[state]).await?;
                    }
                    tokio::time::sleep(Duration::from_millis(if v3 { 10 } else { 20 })).await;
                }
                #[allow(unreachable_code)]
                Ok::<(), anyhow::Error>(())
            };
            let receive = async {
                let mut last = 0;
                let mut projection = vec![0; projection_size];
                loop {
                    let mut meta = [0; 48];
                    preview_read(stream.read_exact(&mut meta), wait, delivered, &mut gate).await?;
                    let (sequence, captured_ms, dropped) = header(&meta, last, size)?;
                    let source =
                        preview_read(stream.read_u64_le(), wait, delivered, &mut gate).await?;
                    ensure!(source <= 1, "Invalid frame source");
                    let camera_ack = if v3 {
                        Some(preview_read(stream.read_u64_le(), wait, delivered, &mut gate).await?)
                    } else {
                        None
                    };
                    if !projection.is_empty() {
                        preview_read(
                            stream.read_exact(&mut projection),
                            wait,
                            delivered,
                            &mut gate,
                        )
                        .await?;
                    }
                    let axes = projected_selection(&projection, source == 1);
                    let mut pixels = vec![0; size.bytes()];
                    preview_read(stream.read_exact(&mut pixels), wait, delivered, &mut gate)
                        .await?;
                    last = sequence;
                    if !gate.borrow().accepts(captured_ms) {
                        continue;
                    }
                    delivered = true;
                    if !sink(Frame {
                        size,
                        game: source == 1,
                        camera_ack,
                        transform_preview,
                        axes,
                        input: handshake["input"] == true,
                        sequence,
                        captured_ms,
                        dropped,
                        pixels,
                    }) {
                        break;
                    }
                }
                Ok(())
            };
            tokio::select! {r=receive=>r,r=send=>r}
        }
        .await;
        // A broken socket while a save is unresolved is not permission to
        // open another camera. Still attempt to release this owner only.
        let recoverable = delivered && gate.borrow().until.is_none() && gate.has_changed().is_ok();
        let closed = self
            .request("viewport_close", json!({"owner":owner}))
            .await
            .is_ok_and(|reply| reply["closed"] == true);
        classify_end(outcome, recoverable, closed)
    }
}

#[test]
fn frame_limits() {
    for size in [PreviewSize::Full, PreviewSize::Compact] {
        let (w, h) = size.dimensions();
        let mut bytes = [0; 48];
        for (i, n) in [2, 3, 0, w as u64, h as u64, size.bytes() as u64]
            .into_iter()
            .enumerate()
        {
            bytes[i * 8..i * 8 + 8].copy_from_slice(&n.to_le_bytes());
        }
        assert!(header(&bytes, 1, size).is_ok());
        assert!(header(&bytes, 2, size).is_err());
        for other in [PreviewSize::Full, PreviewSize::Compact] {
            assert_eq!(header(&bytes, 1, other).is_ok(), other == size);
        }
        bytes[47] = 255;
        assert!(header(&bytes, 1, size).is_err());
    }
}

#[test]
fn only_opted_in_peers_can_reduce_the_camera_resolution() {
    use PreviewSize::*;
    let legacy = json!({"width":1280, "height":720});
    let compact = json!({"width":960, "height":540});
    assert_eq!(Full.negotiate(&legacy).unwrap(), Full);
    assert_eq!(Compact.negotiate(&legacy).unwrap(), Full);
    assert_eq!(Compact.negotiate(&compact).unwrap(), Compact);
    assert!(Full.negotiate(&compact).is_err());
    for invalid in [
        json!({}),
        json!({"width":960,"height":720}),
        json!({"width":-1,"height":540}),
        json!({"width":8192,"height":8192}),
    ] {
        assert!(Compact.negotiate(&invalid).is_err());
    }
}
