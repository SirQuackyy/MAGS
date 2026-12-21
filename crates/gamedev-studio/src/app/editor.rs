//! Opt-in desktop editor. Reuses StudioApp, its prompt, scheduler and runtime.
//! One connection worker per active view. Dropping a view closes its channels.
use super::*;
use anyhow::{ensure, Result};
use gpui::{img, KeyDownEvent, MouseButton, RenderImage};
use serde_json::{json, Value};
use std::path::Path;
use std::sync::atomic::{AtomicU8, Ordering};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use studio_core::editor_session::{EditorSession, Frame, PreviewGate, PreviewSize, HEIGHT, WIDTH};
mod activity;
mod connection_history;
pub(in crate::app) mod draft_context;
use studio_core::editor_session::diagnostics::History;
mod align;
mod mesh_snap;
pub(in crate::app) mod build_profile;
mod camera;
mod cached_still;
mod components;
mod dock_id;
mod floating;
mod game_status;
mod gizmo;
mod hierarchy;
mod inspector_pin;
mod rename;
#[cfg(debug_assertions)]
mod input_check;
#[cfg(debug_assertions)]
mod favorite_check;
#[cfg(debug_assertions)]
mod recheck_check;
#[cfg(debug_assertions)]
mod story_scrub;
#[cfg(debug_assertions)]
mod sweep_check;
use floating::Group;
mod layout;
mod lower;
#[cfg(target_os = "macos")]
mod motion_lease;
pub(in crate::app) mod outputs;
mod scratch_import;
pub(in crate::app) use outputs::{project_path, MotionNotes, OutputScope};
mod open_unity;
mod playtest;
pub(in crate::app) mod prefab_thumbnail;
mod profile;
mod project;
mod repository;
pub(in crate::app) mod result_report;
mod review_notes;
pub(in crate::app) mod routes;
mod scene_dispatch;
mod shell;
pub mod shortcuts;
mod tool_dock;
pub(in crate::app) use tool_dock::panel::PreviewScope;
#[cfg(debug_assertions)]
mod tool_drag_check;
mod tool_inspector;
mod tool_list;
use shortcuts::Command;

pub(crate) fn enabled() -> bool {
    std::env::var_os("MAGS_EDITOR").as_deref() == Some(std::ffi::OsStr::new("1"))
}
pub(crate) fn lab() -> Option<PathBuf> {
    let path = std::env::var_os("MAGS_EDITOR_LAB").map(PathBuf::from)?;
    (enabled() && path.join(".mags-disposable").is_file()).then_some(path)
}

struct Picture {
    size: PreviewSize,
    image: Arc<RenderImage>,
    input: bool,
    camera_ack: Option<u64>,
    transform_preview: bool,
    axes: Option<studio_core::editor_session::SelectionAxes>,
    stream: u64,
    seq: u64,
    capture: u64,
    drops: u64,
}
fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}

fn convert(frame: Frame, stream: u64) -> Picture {
    let (width, height) = frame.size.dimensions();
    let stride = width * 4;
    let mut pixels = frame.pixels;
    // Metal camera requests are bottom-up. The end-of-frame blit already
    // has the top-down order expected by GPUI.
    if !frame.game {
        // One scanline of scratch space keeps the socket worker on bulk
        // copies even in development builds. Never allocate a second frame.
        let mut scratch = [0u8; WIDTH * 4];
        let row = &mut scratch[..stride];
        let (upper, lower) = pixels.split_at_mut(stride * (height / 2));
        for (a, b) in upper
            .chunks_exact_mut(stride)
            .zip(lower.chunks_exact_mut(stride).rev())
        {
            row.copy_from_slice(a);
            a.copy_from_slice(b);
            b.copy_from_slice(row);
        }
    }
    let image =
        image::RgbaImage::from_raw(width as u32, height as u32, pixels).expect("validated frame");
    Picture {
        size: frame.size,
        input: frame.input,
        camera_ack: frame.camera_ack,
        transform_preview: frame.transform_preview,
        axes: frame.axes,
        stream,
        image: Arc::new(RenderImage::new(vec![image::Frame::new(image)])),
        seq: frame.sequence,
        capture: frame.captured_ms,
        drops: frame.dropped,
    }
}

#[test]
fn camera_rows_flip_once_and_final_game_rows_stay_top_down() {
    for size in [PreviewSize::Full, PreviewSize::Compact] {
        let (width, height) = size.dimensions();
        let stride = width * 4;
        let mut bytes = vec![0; stride * height];
        for (y, row) in bytes.chunks_exact_mut(stride).enumerate() {
            for (x, pixel) in row.chunks_exact_mut(4).enumerate() {
                pixel.copy_from_slice(&[x as u8, y as u8, (y >> 8) as u8, 255]);
            }
        }
        for game in [false, true] {
            let picture = convert(Frame {
                game, size, input: false, camera_ack: Some(97), transform_preview: true, axes: None,
                sequence: 31, captured_ms: 42, dropped: 3, pixels: bytes.clone(),
            }, 4);
            assert_eq!((picture.stream, picture.seq, picture.capture, picture.drops), (4, 31, 42, 3));
            assert_eq!(picture.size, size);
            assert_eq!(picture.camera_ack, Some(97));
            let data = picture.image.as_bytes(0).unwrap();
            assert_eq!(data.len(), bytes.len());
            for (y, row) in data.chunks_exact(stride).enumerate() {
                let source = if game { y } else { height - 1 - y };
                assert_eq!(row, &bytes[source * stride..(source + 1) * stride]);
            }
        }
    }
}

#[derive(Clone, Debug)]
enum Operation {
    Objects(Value),
    BuildOrder(build_profile::Order),
    Play(&'static str),
    Console,
    Tests,
    Still,
}

const SAVE_UNCONFIRMED: &str = "Save As unconfirmed. Check the scene in Unity before saving again.";

/// Capabilities belong to the exact, validated handshake, independently of
/// hierarchy and stream support. A legacy peer can still provide screenshots.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Peer {
    project: PathBuf,
    version: String,
    pid: u32,
    epoch: Option<String>,
    screenshot: bool,
    shader_preview: bool,
    shader_scene_mesh: bool,
}

enum Reply {
    Connected(Peer),
    Snapshot(Value),
    Poll(Value),
    Result(Operation, Result<Value>, Instant),
    Measured(Operation, Result<Value>, Instant, studio_core::gitops::inspection::PlaytestRevision),
    SceneAborted,
    SceneReady {
        action: &'static str,
        preview: PreviewGate,
        snapshot: Value,
        message: &'static str,
        changed: bool,
        start: Instant,
    },
    SaveReceipt {
        action: &'static str,
        message: &'static str,
        saved: bool,
        start: Instant,
    },
    SaveReady {
        preview: PreviewGate,
        state: Value,
        message: &'static str,
        saved: bool,
    },
    Lost(String),
    Warning(String),
    Legacy(Value, Value),
}

pub(super) struct CapturePreviewOrigin {
    session: std::sync::Weak<AtomicU8>,
    pid: u32,
}

struct Connection {
    root: PathBuf,
    send: async_channel::Sender<(Operation, Instant)>,
    updates: async_channel::Receiver<Reply>,
    frames: async_channel::Receiver<Picture>,
    game: async_channel::Receiver<Picture>,
}

async fn work(
    root: PathBuf,
    expected_pid: Option<u32>,
    rx: async_channel::Receiver<(Operation, Instant)>,
    tx: async_channel::Sender<Reply>,
    pixels: async_channel::Sender<Picture>,
    game: async_channel::Sender<Picture>,
    ready: async_channel::Sender<()>,
    keys: Arc<AtomicU8>,
    activity: Arc<activity::Activity>,
    preview_size: PreviewSize,
    scene_focus: scene_dispatch::SceneFocus,
    history: History,
    polls: crate::backend::editor_polls::EditorPolls,
    save_origin: impl Fn(&std::path::Path) -> bool + Send + Sync,
) -> Result<()> {
    #[cfg(debug_assertions)]
    if lab().as_ref() == Some(&root) && (playtest::qa::replay::enabled() || input_check::music_navigation() || input_check::bake_review()) {
        // This offline replay must not even attempt a heartbeat or attach.
        return Ok(());
    }
    let project = root.canonicalize()?;
    let editor = history.observe("Connect", Instant::now(), async {
        if let Some(pid) = expected_pid {
            let bridge = studio_core::unity::UnityBridge::new(&project, None);
            ensure!(bridge.heartbeat().is_some_and(|h| h.pid == pid && !h.is_playing),
                "The original Unity Editor is no longer in Edit Mode");
        }
        let editor = EditorSession::attach(&project).await?;
        if let Some(pid) = expected_pid {
            ensure!(editor.pid == pid && !editor.validate()?.is_playing,
                "The original Unity Editor is no longer in Edit Mode. Select Retry to connect.");
        }
        Ok(editor)
    }).await?;
    tx.send(Reply::Connected(Peer {
        project,
        version: editor.version.clone(),
        pid: editor.pid,
        epoch: editor.epoch.clone(),
        screenshot: editor.supports("screenshot"),
        shader_preview: editor.supports("shader_preview"),
        shader_scene_mesh: editor.supports("shader_scene_mesh_preview"),
    })).await?;
    let modern = editor.supports("editor_objects") && editor.epoch.is_some();
    if modern {
        tx.send(Reply::Snapshot(
            history.observe("Hierarchy",Instant::now(),
                editor.request("editor_objects",json!({"action":"snapshot"}))).await?,
        ))
        .await?;
    } else {
        tx.send(Reply::Legacy(
            history.observe("Legacy hierarchy",Instant::now(),
                editor.request("scene_graph",json!({"includeComponents":false}))).await?,
            editor
                .request("play_mode", json!({"action":"status"}))
                .await
                .unwrap_or(Value::Null),
        ))
        .await?;
    }
    let (camera_tx, camera_rx) = tokio::sync::watch::channel((0u64, editor.clone()));
    #[cfg(unix)]
    let (preview_tx, preview_rx) = tokio::sync::watch::channel(PreviewGate::default());
    #[cfg(unix)]
    if editor.supports("viewport_open") && std::env::var_os("MAGS_DISABLE_STREAM").is_none() {
        let trace =
            lab().as_ref() == Some(&root) && std::env::var_os("MAGS_TRACE_STREAM").is_some();
        let tx = tx.clone();
        tokio::spawn(async move {
            use studio_core::editor_session::PreviewEnd;
            let mut attempts = 0u64;
            let mut started = Instant::now();
            loop {
                if camera_tx.is_closed() || tx.is_closed() || pixels.is_closed() {
                    break;
                }
                let (stream, camera) = camera_tx.borrow().clone();
                let first = std::sync::atomic::AtomicBool::new(true);
                let outcome = camera
                    .camera_stream_with_gate(
                        preview_size,
                        preview_rx.clone(),
                        |supports_idle| activity.packet(&keys, supports_idle),
                        Some(|| {
                            let delta = activity.motion.take(stream, now())?;
                            #[cfg(debug_assertions)]
                            if trace && delta.fly != 0 && (delta.x != 0. || delta.y != 0.) {
                                println!("MAGS_FLY_PACKET {stream} {} {:?} {} {} {}",delta.sent_ms,delta.gesture,delta.fly,delta.x,delta.y);
                            }
                            Some(delta)
                        }),
                        || {
                            let (origin, sample) = activity.proposal.lock().ok()?.take()?;
                            (origin == stream && now().checked_sub(sample.sent_ms)? <= 200)
                                .then_some(sample)
                        },
                        |frame| {
                            if first.swap(false, Ordering::Relaxed) {
                                if trace {
                                    println!("MAGS_CAMERA stream={stream} connected");
                                    let (width, height) = frame.size.dimensions();
                                    println!("MAGS_RESOLUTION {stream} {width} {height}");
                                }
                                if frame.size != preview_size {
                                    let _ = tx.try_send(Reply::Warning(
                                        "Bridge uses 720p · compact preview unavailable".into(),
                                    ));
                                } else if stream > 0 {
                                    let _ = tx.try_send(Reply::Warning(
                                        "Camera reconnected · check framing".into(),
                                    ));
                                }
                            }
                            let surface = if frame.game { "game" } else { "scene" };
                            let sink = if frame.game { &game } else { &pixels };
                            let received = trace.then(now);
                            let start = Instant::now();
                            if trace && frame.camera_ack.is_some() && !frame.game {
                                // A small fingerprint of the received BGRA data for the
                                // disposable navigation test, never a saved project image.
                                let sample = frame.pixels.chunks_exact(1028).fold(0u64, |v, p| {
                                    v.wrapping_mul(31)
                                        ^ u32::from_le_bytes(p[0..4].try_into().unwrap()) as u64
                                });
                                println!(
                                    "MAGS_PIXELS {stream} {} {} {sample}",
                                    frame.sequence,
                                    frame.camera_ack.unwrap()
                                );
                            }
                            let picture = convert(frame, stream);
                            if let Some(at) = received {
                                println!(
                                    "MAGS_RX {surface} {} {} {at} {} {}",
                                    picture.seq,
                                    picture.capture,
                                    start.elapsed().as_micros(),
                                    picture.drops
                                );
                            }
                            if camera_tx.is_closed() || sink.force_send(picture).is_err() {
                                return false;
                            }
                            // One outstanding notification covers both latest-frame slots.
                            // Never block the socket reader on a hidden window.
                            let _ = ready.try_send(());
                            true
                        },
                    )
                    .await;
                keys.fetch_and(64, Ordering::AcqRel);
                match outcome {
                    Ok(PreviewEnd::Finished) => break,
                    Ok(PreviewEnd::Interrupted(reason)) => {
                        if started.elapsed() >= Duration::from_secs(60) {
                            attempts = 0;
                        }
                        if trace {
                            println!("MAGS_CAMERA stream={stream} interruption={reason}");
                        }
                        if attempts < 3 && !camera_tx.is_closed() && !tx.is_closed() {
                            attempts += 1;
                            let _ = tx.try_send(Reply::Warning(format!(
                                "Camera disconnected · reconnecting {attempts}/3"
                            )));
                            tokio::time::sleep(Duration::from_millis(400 << (attempts - 1))).await;
                            if camera_tx.is_closed() || tx.is_closed() {
                                break;
                            }
                            if !preview_rx.borrow().is_saving()
                                && camera.validate().is_ok()
                                && camera_tx
                                    .send((stream + 1, camera.fresh_viewport()))
                                    .is_ok()
                            {
                                started = Instant::now();
                                continue;
                            }
                        }
                    }
                    Err(error) => {
                        if trace {
                            // Log only fixed classifications, never an arbitrary
                            // bridge response, private path or session owner.
                            let reason = match error.to_string().as_str() {
                                "Out-of-order frame" => "order",
                                "Invalid frame format" | "Invalid frame source" => "format",
                                "Invalid preview owner" => "owner",
                                "Unsupported camera stream format" => "unsupported",
                                _ if error.is::<std::io::Error>() => "transport",
                                _ => "session",
                            };
                            println!("MAGS_CAMERA stream={stream} unavailable reason={reason}");
                        }
                    }
                }
                let _ = tx
                    .send(Reply::Warning(
                        "Camera unavailable · use Still or Retry".into(),
                    ))
                    .await;
                break;
            }
        });
    } else {
        // A closed Game receiver distinguishes an unsupported/disabled
        // preview from a running producer waiting on Unity's Game view.
        drop(game);
    }
    #[cfg(not(unix))]
    drop(game);
    let mut interval = tokio::time::interval(Duration::from_millis(500));
    interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    loop {
        tokio::select! {
            op=rx.recv()=>{
                let Ok((op,start))=op else {break};
                if rx.is_closed(){break}
                if scene_dispatch::scoped(&op) {
                    ensure!(save_origin(&root), "Project changed. Reconnect before using Scene controls.");
                }
                if let Operation::Objects(args) = &op {
                    if EditorSession::scene_dialog(args) {
                        ensure!(save_origin(&root), "Project changed. Reconnect before changing scenes.");
                        if !scene_focus.take_document(start) {
                            tx.send(Reply::SceneAborted).await?;
                            continue;
                        }
                        #[cfg(unix)]
                        preview_tx.send_replace(PreviewGate::saving());
                        let result = history.observe(op.title(),start,editor.change_scene(args.clone())).await;
                        if rx.is_closed() { break; }
                        ensure!(save_origin(&root), "Project changed. Check the scene in Unity.");
                        let (snapshot, message, changed) = result.map_err(|_| anyhow::anyhow!(
                            "Scene change unconfirmed. Check Unity and reconnect before continuing."
                        ))?;
                        let preview = PreviewGate::resumed(now());
                        let action = if args["action"] == "newScene" { "newScene" } else { "openScene" };
                        tx.send(Reply::SceneReady { action, preview, snapshot, message, changed, start }).await?;
                        #[cfg(unix)]
                        preview_tx.send_replace(preview);
                        interval.reset();
                        continue;
                    }
                    if EditorSession::save_dialog(args) {
                        ensure!(save_origin(&root), "Project changed. Reconnect before saving.");
                        let action = if args["action"] == "save" { "save" } else { "saveAs" };
                        let mut payload = args.clone();
                        if scene_dispatch::scoped_save_as(args) {
                            if !scene_focus.take_document(start) {
                                tx.send(Reply::SceneAborted).await?;
                                continue;
                            }
                            payload["issuedMs"] = json!(now());
                        }
                        #[cfg(unix)]
                        preview_tx.send_replace(PreviewGate::saving());
                        let receipt = history.observe(op.title(),start,editor.request("editor_objects", payload)).await;
                        let saved = receipt.is_ok();
                        let pending_receipt = receipt.as_ref().err().is_some_and(EditorSession::write_outcome_unconfirmed);
                        let message = match &receipt {
                            Ok(_) => "Scene saved",
                            Err(e) if e.to_string().lines().next() == Some("unity bridge error: Save cancelled") => "Save cancelled",
                            Err(e) if scene_dispatch::scoped_save_as(args) =>
                                scene_dispatch::save_as_rejection(e).unwrap_or(SAVE_UNCONFIRMED),
                            Err(_) => SAVE_UNCONFIRMED,
                        };
                        tx.send(Reply::SaveReceipt { action, message, saved, start }).await?;
                        if rx.is_closed() { break; }
                        let minimum = receipt.as_ref().ok().and_then(|v| v["revision"].as_u64())
                            .or_else(|| args["revision"].as_u64()).unwrap_or_default();
                        let status = history.observe("Check saved scene",Instant::now(),async {
                            let state = editor.status_after_save(minimum).await?;
                            if pending_receipt {
                                editor.reconcile_pending_writes()?;
                            }
                            Ok(state)
                        }).await;
                        match status {
                            Ok(state) if save_origin(&root) => {
                                let preview = PreviewGate::resumed(now());
                                tx.send(Reply::SaveReady { preview, state, message, saved }).await?;
                                #[cfg(unix)]
                                preview_tx.send_replace(preview);
                                interval.reset();
                            }
                            other => {
                                let reason = other.err().map(|e|e.to_string()).unwrap_or_else(||"Project changed. Reconnect.".into());
                                tx.send(Reply::Lost(format!("{message} · {reason}"))).await?;
                                break;
                            }
                        }
                        continue;
                    }
                }
                let measured = playtest::qa::measured(&op);
                let before = if matches!(op, Operation::Tests | Operation::Play("enter")) {
                    let revision = playtest::qa::sample(&root).await;
                    if rx.is_closed() { break; }
                    ensure!(save_origin(&root), "Project changed. Reconnect before Play or EditMode.");
                    revision
                } else { Default::default() };
                let result=history.observe(op.title(),start,async {match &op {
                    Operation::Objects(args) if scene_dispatch::snap_request(args) || matches!(args["action"].as_str(),Some("pick"|"frame"|"begin"|"handleMode"|"alignToView"))=>{
                        let (generation,camera)=camera_rx.borrow().clone();
                        let mut payload=args.clone();
                        if let Err(error)=validate_camera_target(&mut payload,generation)
                            .and_then(|()| scene_focus.validate(args, start)) {Err(error)}
                        else {camera.request("editor_objects",payload).await}
                    }
                    Operation::Objects(args) if matches!(args["action"].as_str(), Some("hierarchyView" | "hierarchyMove"))=>{
                        if scene_focus.take_document(start) {
                            editor.request("editor_objects",args.clone()).await
                        } else {
                            Err(anyhow::anyhow!("Window focus changed. Check the Hierarchy selection."))
                        }
                    }
                    Operation::Objects(args) if args["action"]=="editGroupBoolean" && args["stage"]=="apply"=>{
                        if scene_focus.take_document(start) {
                            editor.request("editor_objects",args.clone()).await
                        } else {
                            Err(anyhow::anyhow!("Window focus changed. Review the components again."))
                        }
                    }
                    Operation::Objects(args) if args["action"]=="editGroupLights" && args["stage"]=="apply"=>{
                        if scene_focus.take_document(start) {
                            editor.request("editor_objects",args.clone()).await
                        } else {
                            Err(anyhow::anyhow!("Window focus changed. Review the Lights again."))
                        }
                    }
                    Operation::Objects(args) if args["action"]=="deleteObject"=>{
                        match scene_focus.validate(args,start) {
                            Ok(())=>editor.request("editor_objects",args.clone()).await,
                            Err(error)=>Err(error),
                        }
                    }
                    Operation::Objects(args)=>editor.request("editor_objects",args.clone()).await,
                    Operation::BuildOrder(order)=>order.apply(&editor,start).await,
                    Operation::Play(action)=>editor.request("play_mode",json!({"action":action})).await,
                    Operation::Console=>editor.request("console",json!({"limit":lower::CONSOLE_LIMIT})).await,
                    Operation::Tests=>editor.request("run_tests",json!({"mode":"EditMode"})).await,
                    Operation::Still=>async {
                        let result=editor.request("screenshot",json!({"view":"camera","width":1280,"height":720})).await?;
                        let path=PathBuf::from(result["path"].as_str().unwrap_or_default()).canonicalize()?;
                        ensure!(path.starts_with(root.canonicalize()?.join("Library/AgentBridge/shots")) && path.extension().is_some_and(|s|s=="png"),"Invalid camera still");
                        Ok(json!({"path":path}))
                    }.await,
                }}).await;
                if scene_dispatch::scoped(&op) {
                    ensure!(save_origin(&root), "Project changed. Reconnect to refresh the selection.");
                }
                let unconfirmed = result.as_ref().err()
                    .filter(|error| EditorSession::write_outcome_unconfirmed(error))
                    .map(ToString::to_string);
                let transition=matches!(op,Operation::Play("enter"|"exit")|Operation::Tests) && result.is_ok();
                let reply = if measured {
                    let pin = match &op {
                        Operation::Tests => playtest::qa::bracket(before, playtest::qa::sample(&root).await),
                        Operation::Play("exit") => playtest::qa::sample(&root).await,
                        _ => before,
                    };
                    if rx.is_closed() { break; }
                    ensure!(save_origin(&root), "Project changed. Check Unity before retrying.");
                    Reply::Measured(op, result, start, pin)
                } else { Reply::Result(op, result, start) };
                tx.send(reply).await?;
                if let Some(message) = unconfirmed {
                    tx.send(Reply::Lost(message)).await?;
                    break;
                }
                if transition { break; }
            },
            _=interval.tick()=>{
                if rx.is_closed(){break}
                // Only the periodic read is retired on quit. Never interrupt
                // explicit commands, Save/Undo receipts or follow-up reads.
                let Some(state)=polls.monitor(history.monitor(async {
                    if modern {
                        let state=editor.request("editor_objects",json!({"action":"status","componentOverview":true})).await?;
                        ensure!(state["epoch"].as_str()==editor.epoch.as_deref(),"Editor session reloaded");
                        return Ok(Some(state));
                    }
                    let heartbeat=editor.validate()?;
                    if editor.supports("play_mode") {
                        let mode=editor.request("play_mode",json!({"action":"status"})).await?;
                        return Ok(Some(json!({"playing":heartbeat.is_playing,"paused":mode["isPaused"]})));
                    }
                    Ok(None)
                })).await else { break };
                if let Some(state)=state? { tx.send(Reply::Poll(state)).await?; }
            }
        }
    }
    Ok(())
}

fn validate_camera_target(args: &mut Value, stream: u64) -> Result<()> {
    // Follow also carries a bridge generation. Never deliver an old keypress
    // to a new camera, even if the selection and its revision are unchanged.
    if args["action"] == "frame" && args.get("follow").is_some() {
        ensure!(
            args["follow"].is_boolean() && args["stream"] == stream,
            "Preview reconnected. Follow again on a fresh image."
        );
    }
    if scene_dispatch::snap_request(args)
        || matches!(args["action"].as_str(), Some("pick" | "handleMode" | "alignToView"))
        || (args["action"] == "begin" && (args.get("stream").is_some() || args.get("projection").is_some()))
        || (args["action"] == "frame" && args.get("follow").is_none() && args.get("stream").is_some())
    {
        ensure!(
            args["stream"] == stream,
            "Preview reconnected. Try again on a fresh image."
        );
        if let Some(fields) = args.as_object_mut() {
            fields.remove("stream");
        }
    }
    Ok(())
}

#[test]
fn handle_modes_and_handle_begins_require_the_current_camera() {
    for action in ["handleMode", "begin", "alignToView", "snapQuery", "snapCommit"] {
        let mut args = json!({"action":action,"projection":91});
        assert!(validate_camera_target(&mut args, 3).is_err());
        args["stream"] = json!(3);
        assert!(validate_camera_target(&mut args, 4).is_err());
        validate_camera_target(&mut args, 3).unwrap();
        assert_eq!(args, json!({"action":action,"projection":91}));
    }
    assert!(validate_camera_target(&mut json!({"action":"begin", "snapProbe":1}), 0).is_err());
    let mut free_vertex = json!({"action":"begin","snapEdit":1,"snapFree":1,"projection":91,"stream":7});
    assert!(validate_camera_target(&mut free_vertex, 8).is_err());
    assert!(validate_camera_target(&mut free_vertex, 7).is_ok());
    // An Inspector edit does not need a camera.
    assert!(validate_camera_target(&mut json!({"action":"begin"}), 0).is_ok());
}

#[test]
fn a_reused_frame_number_after_reconnect_never_redirects_a_pick() {
    let mut args = json!({"action":"pick","sequence":10,"stream":1});
    assert!(validate_camera_target(&mut args, 2).is_err());
    assert!(validate_camera_target(&mut args, 1).is_ok());
    assert!(args.get("stream").is_none());
    assert!(validate_camera_target(&mut args, 0).is_err());
    assert!(validate_camera_target(&mut json!({"action":"frame"}), 2).is_ok());
    let mut follow = json!({"action":"frame","follow":true,"stream":1});
    assert!(validate_camera_target(&mut follow, 2).is_err());
    assert!(validate_camera_target(&mut follow, 1).is_ok());
    assert_eq!(follow["stream"], 1);
    assert!(validate_camera_target(&mut json!({"action":"frame","follow":false}), 0).is_err());
}

fn legacy_rows(roots: &Value) -> Vec<Value> {
    fn visit(nodes: &Value, depth: u32, rows: &mut Vec<Value>) {
        if depth > 64 {
            return;
        }
        for node in nodes.as_array().into_iter().flatten() {
            if rows.len() >= 2048 {
                break;
            }
            rows.push(json!({"name":node["name"],"depth":depth}));
            visit(&node["children"], depth + 1, rows);
        }
    }
    let mut rows = Vec::new();
    visit(roots, 0, &mut rows);
    rows
}

struct Drag {
    field: &'static str,
    axis: usize,
    origin: f32,
    handle: Option<gizmo::Grip>,
    initial: f64,
    value: f64,
    token: Option<String>,
    preview_since: Option<u64>,
    finish: Option<bool>,
}

#[derive(Default)]
pub(super) struct Editor {
    enabled: bool,
    legacy: bool,
    lab: Option<PathBuf>,
    opening_unity: bool,
    diagnostics: connection_history::Panel,
    components: components::Components,
    inspector_pin: Option<inspector_pin::Pin>,
    #[cfg(debug_assertions)]
    unity_focus_requests: usize,
    #[cfg(debug_assertions)]
    pub(super) patch_sample: bool,
    lab_target: Option<studio_core::build_targets::BuildTarget>,
    profile_check: build_profile::Profile,
    #[cfg(debug_assertions)]
    pub(super) lab_targets: std::rc::Rc<std::cell::RefCell<std::collections::HashMap<&'static str, gpui::Bounds<gpui::Pixels>>>>,
    link: Option<Connection>,
    connected: bool,
    peer: Option<Peer>,
    modern: bool,
    busy: bool,
    rows: Vec<Value>,
    keyboard: Option<Box<profile::Panel>>,
    tree: hierarchy::Hierarchy,
    rename: Option<Box<rename::Draft>>,
    delete_review: Option<Box<rename::delete::Review>>,
    tree_revision: Value,
    follow_motion: Option<(u64, u64)>,
    align_paint: std::rc::Rc<std::cell::Cell<Option<align::PaintedView>>>,
    mesh_snap: mesh_snap::MeshSnap,
    last_scene_motion: Option<(u64, u64)>,
    #[cfg(debug_assertions)]
    lab_align_revision: Option<u64>,
    #[cfg(debug_assertions)]
    lab_probe_reply: Option<(String,Value)>,
    scene_focus: scene_dispatch::SceneFocus,
    scene_watch: Option<[gpui::Subscription; 2]>,
    document_watch: Option<[gpui::Subscription; 2]>,
    group_boolean_window: Option<gpui::AnyWindowHandle>,
    reference: Option<Value>,
    state: Value,
    version: String,
    branch: String,
    repo: Option<studio_core::gitops::inspection::RepositoryStatus>,
    repo_checked: Option<Instant>,
    repo_pending: bool,
    repo_resample: bool,
    repo_browsed: bool,
    repo_browser: repository::Browser,
    files: Vec<PathBuf>,
    files_limited: bool,
    project: project::Browser,
    variants: project::variants::Variants,
    cached: Option<cached_still::Capture>,
    missing_capture: bool,
    cache_request: Option<Arc<()>>,
    search: lower::Search,
    message: String,
    console: Vec<String>,
    console_sources: Vec<Option<lower::source::Location>>,
    console_sample: Option<draft_context::Diagnostics>,
    picture: Option<Picture>,
    preview_gate: PreviewGate,
    save_unconfirmed: bool,
    preview_size: PreviewSize,
    paint_rate: std::rc::Rc<std::cell::RefCell<activity::PaintRate>>,
    #[cfg(target_os = "macos")]
    motion_lease: motion_lease::MotionLease,
    camera_drag: Option<camera::Drag>,
    last_camera_ack: std::rc::Rc<std::cell::Cell<u64>>,
    #[cfg(debug_assertions)]
    lab_pixels: std::rc::Rc<std::cell::RefCell<Option<(u64, u64, Arc<RenderImage>)>>>,
    camera_bounds: std::rc::Rc<std::cell::Cell<Option<gpui::Bounds<gpui::Pixels>>>>,
    game_bounds: std::rc::Rc<std::cell::Cell<Option<gpui::Bounds<gpui::Pixels>>>>,
    game: Option<Picture>,
    game_after_ms: u64,
    keys: Arc<AtomicU8>,
    activity: Arc<activity::Activity>,
    capture: bool,
    journal: playtest::Journal,
    still: Option<PathBuf>,
    drag: Option<Drag>,
    vertex_held: bool,
    panel: Panel,
    mode: Mode,
    tool: usize,
    split: f32,
    right: f32,
    layouts: layout::Layouts,
    layout_root: Option<PathBuf>,
    library: layout::library::Library,
    windows: floating::Windows,
    lower: Panel,
    outputs: outputs::Browser,
    dock: tool_dock::Dock,
    open_family: Option<(Tab, &'static str)>,
    tool_list: tool_list::Tools,
    tool_form: Option<tool_inspector::form::Form>,
    shader_pending: bool,
    tool_detail: Option<(Tab, &'static str)>,
    maximized: bool,
    bottom: f32,
    resizing: Option<usize>,
    last_refresh: Option<Instant>,
    retry_at: Option<Instant>,
    retry_pid: Option<u32>,
    missed: u64,
    last_tests: Option<String>,
}
#[derive(Clone, Copy, PartialEq, Default, Debug, serde::Serialize, serde::Deserialize)]
pub enum Mode {
    #[default]
    Studio,
    Playtest,
    Review,
}
#[derive(Clone, Copy, PartialEq, Default, Debug)]
pub enum Panel {
    #[default]
    Scene,
    Game,
    Inspector,
    Hierarchy,
    Project,
    Console,
}

impl Editor {
    pub(super) fn in_lab(&self) -> bool {
        self.lab.is_some()
    }

    fn release(&mut self) {
        let captured = std::mem::take(&mut self.capture);
        self.keys.store(
            if self.mode == Mode::Playtest { 64 } else { 0 },
            Ordering::Release,
        );
        if captured {
            self.record_play(playtest::Event::Capture(false));
        }
    }
    fn game_ready(&self) -> bool {
        self.game_ready_at(now())
    }
    fn game_ready_at(&self, stamp: u64) -> bool {
        self.connected
            && self.state["playing"] == true
            && self.state["paused"] == false
            && self.mode == Mode::Playtest
            && self
                .game
                .as_ref()
                .is_some_and(|p| p.input && stamp.saturating_sub(p.capture) < 1000)
    }

    pub(super) fn new() -> Self {
        let layouts = if enabled() {
            layout::Layouts::read()
        } else {
            layout::Layouts::default()
        };
        let ratios = layouts.current();
        let mut dock = tool_dock::Dock::default();
        layouts.restore_dock_pages(&mut dock);
        Self {
            dock,
            enabled: enabled(),
            lab: lab(),
            preview_size: if lab().is_some() && std::env::var("MAGS_PREVIEW_SIZE").as_deref() == Ok("960x540") {
                PreviewSize::Compact
            } else {
                PreviewSize::Full
            },
            split: ratios.left,
            bottom: ratios.bottom,
            right: ratios.right,
            mode: layouts.active,
            layouts,
            tool_list: if enabled() { tool_list::Tools::read() } else { Default::default() },
            tool: 2,
            lower: layouts.lower_panel(),
            branch: "Checking Git…".into(),
            ..Default::default()
        }
    }
    fn send(&mut self, op: Operation) {
        #[cfg(debug_assertions)]
        if self.lab.is_some() && (playtest::qa::replay::enabled() || input_check::music_navigation() || input_check::bake_review()) {
            eprintln!("MAGS_QA_FORBIDDEN command attempted");
            return;
        }
        #[cfg(debug_assertions)]
        if self.lab.is_some()
            && std::env::var("MAGS_CHECK_INPUT").as_deref() == Ok("foreground-menu")
            && !input_check::foreground::allowed(&op)
        {
            eprintln!("MAGS_FOREGROUND_FAILED unexpected operation");
            return;
        }
        #[cfg(debug_assertions)]
        if self.lab.is_some()
            && std::env::var("MAGS_CHECK_INPUT").as_deref() == Ok("snap-guards")
            && !input_check::snap_guards::allowed_for_lab(&op)
        {
            eprintln!("MAGS_SNAP_FAILED blocked unexpected operation");
            return;
        }
        if self.busy || !self.connected {
            return;
        }
        if self.mesh_snap.owns_input() && !matches!(&op, Operation::Objects(args)
            if scene_dispatch::snap_request(args) || args["action"] == "cancel")
        {
            self.message = "Apply or cancel the mesh snap first.".into();
            return;
        }
        if matches!(op, Operation::Still) && !self.can_capture_still() {
            return;
        }
        if self.showing_reference() && matches!(&op, Operation::Objects(args)
            if scene_dispatch::snap_request(args)
                || matches!(args["action"].as_str(), Some("pick" | "frame" | "handleMode" | "alignToView"))
                || (args["action"] == "begin" && (args.get("stream").is_some()
                    || args.get("projection").is_some())))
        {
            self.message = "Hide the still before using the live Scene.".into();
            return;
        }
        let scene_dialog = matches!(&op, Operation::Objects(args) if EditorSession::scene_dialog(args));
        let dialog = scene_dialog || matches!(&op, Operation::Objects(args) if EditorSession::save_dialog(args));
        if dialog && self.drag.is_some() {
            self.message = "Finish the transform before saving.".into();
            return;
        }
        if matches!(&op, Operation::Objects(args) if args["action"] == "pick")
            && self
                .picture
                .as_ref()
                .is_some_and(|p| !self.preview_gate.accepts(p.capture))
        {
            return;
        }
        if let Some(link) = &self.link {
            let entering = matches!(op, Operation::Play("enter"));
            let tests = matches!(op, Operation::Tests);
            #[cfg(target_os = "macos")]
            let interaction = matches!(&op, Operation::Objects(args) if matches!(
                args["action"].as_str(), Some("begin" | "commit" | "cancel" | "undo" | "redo")
            ));
            if link.send.try_send((op, Instant::now())).is_ok() {
                if entering {
                    self.record_play(playtest::Event::Sent);
                } else if tests {
                    self.qa_request();
                }
                // Keep the bounded precision lease through release and the
                // first acknowledgement frames, including keyboard Undo.
                #[cfg(target_os = "macos")]
                if interaction {
                    self.motion_lease.sample();
                }
                self.busy = true;
                // Dispatch of another command says nothing about an unresolved save.
                if dialog {
                    self.hold_preview();
                    self.message = if scene_dialog {
                        "Waiting for Unity’s scene dialog…"
                    } else if self.picture.is_some() {
                        "Camera paused · waiting for Unity’s save dialog…"
                    } else {
                        "Waiting for Unity’s save dialog…"
                    }
                    .into();
                } else if !self.save_unconfirmed {
                    self.message = "Awaiting Unity…".into();
                }
            }
        }
    }
    fn hold_preview(&mut self) {
        self.preview_gate = PreviewGate::saving();
        self.release();
        self.cancel_camera();
        if let Ok(mut slot) = self.activity.proposal.lock() {
            *slot = None;
        }
        // Keep the last image visible. Strip its interaction capabilities
        // until a newly captured frame arrives after verified status.
        if let Some(frame) = &mut self.picture {
            frame.camera_ack = None;
            frame.axes = None;
            frame.transform_preview = false;
        }
        if let Some(frame) = &mut self.game {
            frame.input = false;
        }
    }

    fn untitled_scene(state: &Value) -> bool {
        state["selection"]["scene"]
            .as_str()
            .or_else(|| state["activeScene"].as_str())
            == Some("")
    }

    fn object(&mut self, action: &str, mut args: Value) {
        if !self.modern {
            return;
        }
        args["action"] = json!(action);
        if action == "frame" && args.get("follow").is_none() {
            if let Some(picture) = &self.picture {
                args["stream"] = json!(picture.stream);
            }
        }
        if action == "save" && Self::untitled_scene(&self.state) {
            args["expectedEpoch"] = self.state["epoch"].clone();
        }
        args["revision"] = self.state["revision"].clone();
        if args.get("id").is_none() {
            args["id"] = self.state["selection"]["id"].clone();
        }
        self.send(Operation::Objects(args))
    }
    fn preview_transform(&mut self) {
        #[cfg(debug_assertions)]
        if self.lab.is_some() && std::env::var("MAGS_CHECK_INPUT").as_deref() == Ok("snap-guards") {
            eprintln!("MAGS_SNAP_FAILED unexpected displacement");
            return;
        }
        if self.showing_reference() {
            return;
        }
        let (Some(d), Some(frame)) = (&mut self.drag, &self.picture) else {
            return;
        };
        if !frame.transform_preview
            || d.finish.is_some()
            || self.state["playing"] != false
            || !self.connected
        {
            return;
        }
        let Some(token) = d.token.as_ref() else {
            return;
        };
        let (Ok(gesture), Some(revision)) =
            (token.as_bytes().try_into(), self.state["revision"].as_u64())
        else {
            return;
        };
        let field = match d.field {
            "position" => 1,
            "rotation" => 2,
            "scale" => 3,
            _ => return,
        };
        let sent_ms = now();
        #[cfg(target_os = "macos")]
        self.motion_lease.sample();
        let edit = studio_core::editor_session::TransformSample {
            gesture,
            revision,
            sent_ms,
            field,
            axis: d.axis as u8,
            value: d.value as f32,
        };
        if let Ok(mut slot) = self.activity.proposal.lock() {
            *slot = Some((frame.stream, edit));
            d.preview_since.get_or_insert(sent_ms);
            #[cfg(debug_assertions)]
            if self.lab.is_some() {
                input_check::foreground::observe_proposal(field, d.axis, sent_ms);
            }
        }
        if self.lab.is_some() {
            println!("MAGS_PROPOSAL {field} {} {sent_ms}", d.axis);
        }
    }
    fn finish(&mut self, apply: bool) {
        let Some(d) = self.drag.as_mut() else { return };
        if d.token.is_none() {
            d.finish = Some(apply && d.finish != Some(false));
            return;
        }
        let d = self.drag.take().unwrap();
        if let Ok(mut slot) = self.activity.proposal.lock() {
            *slot = None;
        }
        self.object(
            if apply && d.value != d.initial {
                "commit"
            } else {
                "cancel"
            },
            json!({"field":d.field,"axis":d.axis,"value":d.value,"gesture":d.token}),
        );
    }
    fn with_save_notice(&self, message: String) -> String {
        if self.save_unconfirmed && !message.contains(SAVE_UNCONFIRMED) {
            format!("{SAVE_UNCONFIRMED} · {message}")
        } else {
            message
        }
    }

    fn received(&mut self, update: Reply) {
        self.diagnostics.received(&update);
        let was_stopped = self.state["playing"] == false;
        let was_paused = self.state["paused"] == true;
        match update {
            Reply::Connected(peer) => {
                self.journal.connected(now());
                self.version = peer.version.clone();
                self.peer = Some(peer);
                self.message = "Loading hierarchy…".into();
            }
            Reply::Snapshot(v) => {
                self.rows = v["rows"].as_array().cloned().unwrap_or_default();
                self.tree.rebuild(&self.rows, v["limited"] == true);
                self.tree_revision = v["treeRevision"].clone();
                self.state = v;
                self.modern = true;
                self.connected = true;
                self.message = self.last_tests.clone().unwrap_or_else(|| "Ready".into());
            }
            Reply::Legacy(v, mode) => {
                self.modern = false;
                self.state = json!({"playing":mode["isPlaying"],"paused":mode["isPaused"]});
                self.rows = legacy_rows(&v["roots"]);
                self.tree.rebuild(&self.rows, self.rows.len() >= 2048);
                if let Some(scene) = v["scenes"]
                    .as_array()
                    .and_then(|scenes| scenes.iter().find(|s| s["isActive"] == true))
                {
                    self.state["activeScene"] = scene["path"].clone();
                    self.state["dirty"] = scene["isDirty"].clone();
                }
                self.connected = true;
                self.message = "Legacy bridge · read-only hierarchy".into();
            }
            Reply::Poll(v) => {
                if self.drag.is_none() && !self.busy {
                    let stale = self.modern && self.tree_revision != v["treeRevision"];
                    if self.modern {
                        self.state = v;
                        self.refresh_mesh_snap();
                    } else {
                        self.state["playing"] = v["playing"].clone();
                        self.state["paused"] = v["paused"].clone();
                    }
                    if stale {
                        self.object("snapshot", json!({}));
                    }
                }
            }
            Reply::SceneAborted => {
                self.document_watch = None;
                self.preview_gate = PreviewGate::resumed(now());
                self.busy = false;
                self.message = "Scene request expired or focus changed. No dialog was opened.".into();
            }
            Reply::SceneReady { action, preview, snapshot, message, changed, start } => {
                if self.lab.is_some() {
                    println!("MAGS_RECEIPT {action:?} ok={changed} ms={}", start.elapsed().as_millis());
                }
                self.document_watch = None;
                self.busy = false;
                self.preview_gate = preview;
                self.tree.clear_requests();
                if changed || snapshot["activeScene"] != self.state["activeScene"] {
                    self.reference = None;
                    self.components = Default::default();
                    self.tree = Default::default();
                    self.still = None;
                    self.follow_motion = None;
                    self.align_paint.set(None);
                    self.last_scene_motion = None;
                }
                self.received(Reply::Snapshot(snapshot));
                self.message = message.into();
            }
            Reply::SaveReceipt {
                action,
                message,
                saved,
                start,
            } => {
                if self.lab.is_some() {
                    println!(
                        "MAGS_RECEIPT {action:?} ok={saved} ms={}",
                        start.elapsed().as_millis()
                    );
                }
                // Keep the submit guard until the original session is ready.
                self.save_unconfirmed = message == SAVE_UNCONFIRMED;
                self.message = format!("{message} · waiting for Unity…");
            }
            Reply::SaveReady {
                preview,
                state,
                message,
                saved,
            } => {
                self.document_watch = None;
                self.busy = false;
                self.preview_gate = preview;
                self.state = state;
                if saved || self.state["treeRevision"] != self.tree_revision {
                    self.object("snapshot", json!({}));
                }
                self.message = message.into();
            }
            Reply::Warning(s) => {
                if !self.preview_gate.is_saving() {
                    self.message = self.with_save_notice(s);
                }
            }
            Reply::Lost(s) => {
                self.journal.clear_context();
                self.still = None;
                self.peer = None;
                self.document_watch = None;
                self.tree.clear_requests();
                self.connected = false;
                self.busy = false;
                self.drag = None;
                self.mesh_snap = Default::default();
                self.message = self.with_save_notice(s);
            }
            Reply::Measured(op, result, start, revision) => {
                self.qa_receipt(&op, result.as_ref().ok(), revision);
                // Preserve ordinary diagnostics, reconnection and error handling.
                self.received(Reply::Result(op, result, start));
                return;
            }
            Reply::Result(op, result, start) => {
                // Validate once before either the Inspector or the shared
                // Editor state can install a read reply from a retired card.
                let Some(result) = self.checked_inspector_reply(&op, result) else {
                    return;
                };
                self.busy = false;
                if let Operation::Objects(args) = &op {
                    if args["action"] == "inspectPinned" {
                        self.pinned_inspector_receipt(args, result);
                        return;
                    }
                }
                let ms = start.elapsed().as_millis();
                if let Operation::Play(action) = &op {
                    self.record_play(playtest::Event::Reply(action, result.is_ok(), ms));
                }
                if self.lab.is_some() {
                    println!(
                        "MAGS_RECEIPT {:?} ok={} ms={ms}",
                        match &op {
                            Operation::Objects(v) => v["action"].as_str().unwrap_or("objects"),
                            Operation::Play(a) => a,
                            Operation::BuildOrder(_) => "build_scene_order",
                            Operation::Console => "console",
                            Operation::Tests => "EditMode",
                            Operation::Still => "still",
                        },
                        result.is_ok()
                    );
                }
                if let Operation::Objects(args) = &op {
                    #[cfg(debug_assertions)]
                    if self.lab.is_some() && result.is_err() {
                        Self::report_group_failure(args, &result);
                    }
                    if matches!(args["action"].as_str(), Some("hierarchyView" | "hierarchyMove"))
                        || (matches!(args["action"].as_str(), Some("editGroupLights" | "editGroupBoolean")) && args["stage"] == "apply") {
                        self.document_watch = None;
                    }
                    if args["action"] == "reviewDelete" {
                        self.delete_receipt(args, &result);
                    }
                    if args["action"] == "inspect" {
                        self.components.receipt(args, &result);
                        if result.is_err() {
                            // The next tick must not rehydrate a rejected card
                            // from our pre-request poll while waiting for Unity.
                            if let Some(state) = self.state.as_object_mut() {
                                state.remove("inspector");
                                state.remove("catalog");
                                state.remove("inspectorStamp");
                            }
                        }
                    }
                }
                if let Operation::BuildOrder(order)=&op {
                    self.finish_order(order,result);
                    return;
                }
                self.message = self.with_save_notice(format!("Unity replied in {ms} ms"));
                let v = match result {
                    Ok(v) => v,
                    Err(e) => {
                        self.tree.clear_requests();
                        let reason = e
                            .to_string()
                            .lines()
                            .next()
                            .unwrap_or("Unknown outcome · refresh")
                            .chars()
                            .take(105)
                            .collect();
                        self.message = self.with_save_notice(reason);
                        self.drag = None;
                        if self.message.contains("timed out") {
                            self.connected = false;
                            self.mesh_snap = Default::default();
                        } else if let Operation::Objects(args) = &op {
                            self.mesh_snap_receipt(args, None);
                            self.refresh_console_after_mesh_snap();
                        }
                        return;
                    }
                };
                match op {
                    Operation::BuildOrder(_) => unreachable!("handled by the profile receipt"),
                    Operation::Objects(args) => {
                        self.mesh_snap_receipt(&args, Some(&v));
                        if args["action"] == "snapshot" {
                            self.rows = v["rows"].as_array().cloned().unwrap_or_default();
                            self.tree.rebuild(&self.rows, v["limited"] == true);
                            self.tree_revision = v["treeRevision"].clone();
                        }
                        #[cfg(debug_assertions)]
                        if self.lab.is_some()
                            && std::env::var("MAGS_CHECK_INPUT").as_deref() == Ok("snap-guards")
                            && std::env::var("MAGS_SNAP_GEOMETRY").as_deref() == Ok("1")
                        {
                            self.lab_probe_reply = Some((args["action"].as_str().unwrap_or("").to_owned(), v.clone()));
                        }
                        self.state = v;
                        if args["action"] == "deleteObject" {
                            self.message = if self.state["objectDeleted"] == true {
                                "GameObject deleted · Undo in Unity or MAGS".into()
                            } else {
                                "Deletion unconfirmed. Check Unity before acting again.".into()
                            };
                        }
                        if args["action"] == "alignToView" {
                            self.align_paint.set(None);
                            self.message = "Aligned to Scene view · Undo in Unity or MAGS".into();
                            #[cfg(debug_assertions)]
                            if self.lab.is_some() {
                                self.lab_align_revision = self.state["revision"].as_u64();
                                println!("MAGS_ALIGN_CONFIRMED {}", json!({
                                    "revision": self.lab_align_revision,
                                    "sequence": self.state["alignedSequence"],
                                    "age": args["issuedMs"].as_u64().zip(args["capturedMs"].as_u64())
                                        .and_then(|(a,b)| a.checked_sub(b)),
                                }));
                            }
                        }
                        if args["action"] == "hierarchyView" {
                            self.hierarchy_view_receipt(&args);
                        }
                        if args["action"] == "hierarchyMove" {
                            self.hierarchy_move_receipt(&args);
                        }
                        if args["action"] == "editGroupLights" {
                            self.group_light_receipt(&args);
                        }
                        if args["action"] == "editGroupBoolean" {
                            self.group_boolean_receipt(&args);
                        }
                        if args["action"] == "select" {
                            self.selection_receipt(&args);
                        }
                        if args["action"] == "begin" {
                            if let Some(d) = self.drag.as_mut() {
                                d.token = self.state["gesture"].as_str().map(str::to_owned);
                                if let Some(commit) = d.finish {
                                    self.finish(commit);
                                } else if d.value != d.initial {
                                    self.preview_transform();
                                }
                            }
                        }
                        if matches!(
                            args["action"].as_str(),
                            Some(
                                "save"
                                    | "saveAs"
                                    | "rename"
                                    | "deleteObject"
                                    | "duplicate"
                                    | "paste"
                                    | "createChild"
                                    | "undo"
                                    | "redo"
                            )
                        ) {
                            self.object("snapshot", json!({}));
                        }
                        self.refresh_console_after_mesh_snap();
                    }
                    Operation::Console => {
                        self.search.fresh_console();
                        (self.console, self.console_sources) = v["entries"]
                            .as_array()
                            .into_iter()
                            .flatten()
                            .rev()
                            .map(|r| {
                                let level = r["level"].as_str().unwrap_or("log");
                                let message = r["message"].as_str().unwrap_or("");
                                let stack = r["stack"].as_str().unwrap_or("");
                                let text = format!("{level}   {message}\n{stack}")
                                    .chars()
                                    .take(16000)
                                    .collect();
                                let source = r["utcMs"].as_u64().and_then(|utc_ms|
                                    lower::source::Location::from_console(message, stack, utc_ms));
                                (text, source)
                            })
                            .unzip();
                        self.console_sample = draft_context::Diagnostics::snapshot(&self.state["epoch"], &self.console);
                    }
                    Operation::Tests => {
                        self.message = match &self.last_tests {
                            Some(summary) => format!("{summary}   {ms} ms"),
                            None => "EditMode result unconfirmed · check Unity Test Runner".into(),
                        };
                        self.last_tests = Some(self.message.clone());
                        self.connected = false;
                        self.retry_at = Some(Instant::now() + Duration::from_millis(1500));
                    }
                    Operation::Still => {
                        self.still = v["path"].as_str().map(PathBuf::from);
                    }
                    Operation::Play(action) => {
                        if matches!(action, "enter" | "exit") {
                            self.connected = false;
                            self.retry_at = Some(Instant::now() + Duration::from_millis(900));
                        } else {
                            self.state["paused"] = v["isPaused"].clone();
                        }
                    }
                }
            }
        }
        if self.connected {
            self.observe_play_origin(now());
        }
        if self.state["playing"] == true && was_stopped {
            self.journal.clear_context();
        }
        // Play can also change in Unity, without a new MAGS connection.
        // Do not advertise an in-flight frame from the previous run or
        // a held Pause image as the result of Resume.
        if self.state["playing"] == true
            && (was_stopped || (was_paused && self.state["paused"] == false))
        {
            self.game_after_ms = now();
        }
    }
}

#[test]
fn dialog_freezes_the_last_picture_and_keeps_an_uncertain_save_visible() {
    let (send, ops) = async_channel::bounded(1);
    let mut e = Editor {
        connected: true,
        modern: true,
        state: json!({"playing":false, "epoch":"test", "revision":7}),
        link: Some(Connection {
            root: PathBuf::new(),
            send,
            updates: async_channel::bounded(1).1,
            frames: async_channel::bounded(1).1,
            game: async_channel::bounded(1).1,
        }),
        picture: Some(Picture {
            size: PreviewSize::Compact,
            image: Arc::new(RenderImage::new(vec![image::Frame::new(
                image::RgbaImage::new(1, 1),
            )])),
            input: false,
            camera_ack: Some(5),
            transform_preview: true,
            axes: None,
            stream: 1,
            seq: 12,
            capture: now(),
            drops: 0,
        }),
        ..Default::default()
    };
    e.keys.store(129, Ordering::Release);
    e.object("saveAs", json!({"expectedEpoch":"test"}));
    let (_, start) = ops.try_recv().unwrap();
    assert!(e.busy && e.preview_gate.is_saving());
    assert_eq!(e.keys.load(Ordering::Acquire), 0);
    assert!(!e.navigable(1));
    assert!(!e.picture.as_ref().unwrap().transform_preview);
    e.received(Reply::SaveReceipt {
        action: "saveAs",
        message: SAVE_UNCONFIRMED,
        saved: false,
        start,
    });
    e.received(Reply::Warning("Camera unavailable".into()));
    assert!(e.busy && e.message.contains(SAVE_UNCONFIRMED));
    e.received(Reply::SaveReady {
        preview: PreviewGate::resumed(now()),
        state: json!({"playing":false, "treeRevision":8}),
        message: SAVE_UNCONFIRMED,
        saved: false,
    });
    let (op, start) = ops.try_recv().unwrap();
    assert!(matches!(&op, Operation::Objects(args) if args["action"] == "snapshot"));
    e.received(Reply::Result(
        op,
        Ok(json!({"treeRevision":8, "rows":[]})),
        start,
    ));
    assert!(!e.busy && e.message.contains(SAVE_UNCONFIRMED));
    e.received(Reply::Warning("Camera unavailable".into()));
    assert!(e.message.contains(SAVE_UNCONFIRMED) && e.message.contains("Camera unavailable"));
    e.object("pick", json!({"stream":1, "sequence":12}));
    assert!(ops.try_recv().is_err());
    e.send(Operation::Console);
    let (op, start) = ops.try_recv().unwrap();
    assert!(e.save_unconfirmed);
    e.received(Reply::Result(op, Ok(json!({"entries":[]})), start));
    assert!(e.save_unconfirmed && e.message.contains(SAVE_UNCONFIRMED));
}

#[test]
fn completed_preview_capture_recovers_only_its_original_link() {
    let root = PathBuf::from("disposable");
    let (send, pending) = async_channel::bounded(1);
    let mut editor = Editor {
        connected: true,
        state: json!({"playing": false}),
        peer: Some(Peer {
            project: root.clone(),
            version: "fixture".into(),
            pid: 42,
            epoch: Some("before-capture".into()),
            screenshot: true,
            shader_preview: false,
            shader_scene_mesh: false,
        }),
        link: Some(Connection {
            root: root.clone(),
            send,
            updates: async_channel::bounded(1).1,
            frames: async_channel::bounded(1).1,
            game: async_channel::bounded(1).1,
        }),
        ..Default::default()
    };
    assert!(editor.capture_preview_origin(Path::new("another-project")).is_none());
    let retired = editor.capture_preview_origin(&root).unwrap();
    editor.keys = Arc::new(AtomicU8::new(0));
    editor.recover_after_capture(retired);
    assert!(editor.retry_at.is_none());

    let pending_save = editor.capture_preview_origin(&root).unwrap();
    editor.save_unconfirmed = true;
    editor.recover_after_capture(pending_save);
    assert!(editor.retry_at.is_none());

    editor.save_unconfirmed = false;
    let origin = editor.capture_preview_origin(&root).unwrap();
    editor.received(Reply::Lost("Test capture restarted the bridge".into()));
    editor.recover_after_capture(origin);
    assert!(!editor.connected);
    assert_eq!(editor.retry_pid, Some(42));
    assert!(editor.retry_at.is_some());
    assert!(matches!(pending.try_recv(), Err(async_channel::TryRecvError::Empty)));
}

#[test]
fn rejected_inspector_action_cannot_restore_the_previous_payload_on_tick() {
    let mut e = Editor {
        connected: true,
        modern: true,
        state: json!({"selection":{"id":"go"}, "componentInspector":1,
            "inspector":{"components":[]}, "catalog":{"items":[]}, "inspectorStamp":"old"}),
        ..Default::default()
    };
    e.components.update(&e.state, true);
    e.received(Reply::Result(
        Operation::Objects(json!({"id":"go","action":"inspect","op":"set"})),
        Err(anyhow::anyhow!("stale component")),
        Instant::now(),
    ));
    e.components.update(&e.state, true);
    assert_eq!(e.state["selection"]["id"], "go");
    for key in ["inspector", "catalog", "inspectorStamp"] {
        assert!(e.state.get(key).is_none());
    }
}

#[test]
fn save_uses_the_selected_scene_before_the_active_scene() {
    assert!(Editor::untitled_scene(
        &json!({"activeScene": "", "selection": null})
    ));
    assert!(Editor::untitled_scene(
        &json!({"activeScene": "Assets/Main.unity", "selection": {"scene": ""}})
    ));
    assert!(!Editor::untitled_scene(
        &json!({"activeScene": "", "selection": {"scene": "Assets/Other.unity"}})
    ));
    assert!(!Editor::untitled_scene(
        &json!({"activeScene": "Assets/Main.unity"})
    ));
}

impl Editor {
    pub(super) fn capture_preview_origin(&self, root: &Path) -> Option<CapturePreviewOrigin> {
        let peer = self.peer.as_ref()?;
        (self.connected && !self.legacy && !self.busy && !self.save_unconfirmed
            && self.state["playing"] == false
            && self.link.as_ref().is_some_and(|link| link.root == root))
            .then(|| CapturePreviewOrigin { session: Arc::downgrade(&self.keys), pid: peer.pid })
    }

    pub(super) fn recover_after_capture(&mut self, origin: CapturePreviewOrigin) {
        if !origin.session.ptr_eq(&Arc::downgrade(&self.keys))
            || self.legacy || self.busy || self.save_unconfirmed || self.retry_at.is_some()
            || self.drag.is_some() || self.camera_drag.is_some()
        {
            return;
        }
        self.release();
        self.connected = false;
        self.retry_pid = Some(origin.pid);
        self.retry_at = Some(Instant::now() + Duration::from_millis(900));
    }
}

impl StudioApp {
    pub(super) fn dressing_room_selection(&self, root: &Path) -> Option<(String, String)> {
        let e = &self.editor;
        let selected = &e.state["selection"];
        if !e.connected || !e.modern || e.busy || e.state["playing"] != false
            || e.link.as_ref().is_none_or(|link| link.root != root)
            || selected["scene"] != e.state["activeScene"]
        {
            return None;
        }
        let id = selected["id"].as_str()?.to_owned();
        let name = selected["name"].as_str()?.to_owned();
        id.starts_with("GlobalObjectId_V1-").then_some((name, id))
    }

    pub(super) fn start_editor(&mut self, cx: &mut Context<Self>) {
        if !self.editor.enabled {
            return;
        }
        #[cfg(debug_assertions)]
        self.check_inputs(cx);
        if self.editor.lab.is_some() {
            match std::env::var("MAGS_EDITOR_START").as_deref() {
                #[cfg(debug_assertions)]
                Ok("project") if self.backend.studio().is_none()
                    && self.editor.lab.as_ref().is_some_and(|path| !path.join("ProjectSettings").exists())
                    && std::env::var("MAGS_DISABLE_STREAM").as_deref() == Ok("1") =>
                {
                    self.editor.project.start_sample = true;
                }
                #[cfg(debug_assertions)]
                Ok("merge-preview") if self.backend.studio().is_none()
                    && self.editor.lab.as_ref().is_some_and(|path| !path.join("ProjectSettings").exists())
                    && std::env::var("MAGS_DISABLE_STREAM").as_deref() == Ok("1") =>
                {
                    self.editor.patch_sample = true;
                    self.tab = Tab::Workflows;
                }
                Ok("lighting") => self.tab = Tab::Lighting,
                Ok("review") => self.tab = Tab::Review,
                Ok("materials") => self.tab = Tab::Materials,
                Ok("storyboard") => self.tab = Tab::Cutscenes,
                #[cfg(debug_assertions)]
                Ok("dressing") => {
                    if let Some(root) = self.editor.lab.as_ref().filter(|root| {
                        !root.join(".git").exists()
                            && std::fs::read_to_string(root.join(".mags-dressing-lab"))
                                .is_ok_and(|marker| marker.trim() == "p192-dressing")
                    }) {
                        let root = root.clone();
                        let backend = self.backend.clone();
                        self.tab = Tab::SceneDressing;
                        self.backend.rt.spawn(async move {
                            use studio_core::workspace::BackgroundPolicy;
                            let engine_root = root.clone();
                            let config = backend.config();
                            let events = backend.tx.clone();
                            match backend.engines.activate(
                                &root, BackgroundPolicy::KeepRunning, 1,
                                |_| async move { studio_core::engine::Studio::open(&engine_root, config, events).await },
                            ).await {
                                Ok((studio, _)) => {
                                    *backend.studio.lock().unwrap() = Some(studio);
                                    let _ = backend.tx.try_send(studio_core::events::StudioEvent::SetupChanged);
                                }
                                Err(error) => eprintln!("MAGS_DRESSING_LAB_ENGINE_ERROR {error:#}"),
                            }
                        });
                    }
                }
                #[cfg(debug_assertions)]
                Ok("narrative") if std::env::var("MAGS_CHECK_DIALOGUE_BRANCHES").as_deref() == Ok("1")
                    && std::env::var("MAGS_DISABLE_STREAM").as_deref() == Ok("1") =>
                {
                    if let Some(root) = self.editor.lab.as_ref().filter(|root| {
                        root.join(".mags-disposable").is_file() && root.join(".mags-dialogue-branches").is_file()
                    }) {
                        self.backend.open_project(root);
                        self.tab = Tab::Narrative;
                    }
                }
                _ => {}
            }
        }
        self._tasks.push(cx.spawn(async move |this, cx| loop {
            cx.background_executor()
                .timer(Duration::from_millis(16))
                .await;
            if this.update(cx, |app, cx| app.editor_tick(cx)).is_err() {
                break;
            }
        }));
    }
    #[cfg(debug_assertions)]
    pub(super) fn dialogue_replay_scene(
        &mut self,
        cx: &mut Context<Self>,
    ) -> Option<(gpui::AnyWindowHandle, bool)> {
        let window = self.editor.windows.main?;
        if self.editor.connected || self.editor.link.is_none() {
            return Some((window, false));
        }
        if self.editor.cached.is_some() {
            return Some((window, true));
        }
        if self.editor.cache_request.is_none() {
            self.editor.show_cached(cx);
        }
        Some((window, false))
    }

    fn present_frames(&mut self, cx: &mut Context<Self>) {
        let e = &mut self.editor;
        // Hidden windows may not paint for minutes. Retire superseded frames
        // here, never in Render. GPUI retains any currently painted atlas entry
        // until it is safe to reap, and ignores images that never made it there.
        if let Some(next) = e
            .link
            .as_ref()
            .unwrap()
            .game
            .try_recv()
            .ok()
            .filter(|p| e.preview_gate.accepts(p.capture))
        {
            if let Some(old) = e.game.replace(next) {
                cx.drop_image(old.image, None);
            }
            cx.notify();
        }
        if let Some(next) = e
            .link
            .as_ref()
            .unwrap()
            .frames
            .try_recv()
            .ok()
            .filter(|p| e.preview_gate.accepts(p.capture))
        {
            if let Some(old) = e.picture.replace(next) {
                if e.picture.as_ref().is_some_and(|p| p.stream != old.stream) {
                    // A fresh camera cannot acknowledge a gesture begun by
                    // the previous owner. Keep a late begin on the cancel path.
                    e.cancel_camera();
                    if e.drag.as_ref().is_some_and(|d| d.token.is_none()) {
                        e.finish(false);
                    } else {
                        e.drag = None;
                    }
                    if let Ok(mut slot) = e.activity.proposal.lock() {
                        *slot = None;
                    }
                    e.missed = 0;
                } else if e.mode != Mode::Playtest {
                    e.missed += e.picture.as_ref().unwrap().seq.saturating_sub(old.seq + 1);
                }
                cx.drop_image(old.image, None);
            }
            cx.notify();
        }
    }
    fn project_layout_root(editor: &Editor, studio: Option<&Arc<studio_core::engine::Studio>>) -> Option<PathBuf> {
        if editor.lab.is_none() {
            return studio.map(|s| s.paths.root.clone());
        }
        #[cfg(debug_assertions)]
        if let Some(lab) = editor.lab.as_ref().filter(|lab| {
            std::env::var("MAGS_CHECK_INPUT").as_deref() == Ok("layout-library")
                && lab.join(".mags-layout-scope").is_file()
                && lab.join(".mags-disposable").is_file()
                && !lab.join("ProjectSettings").exists()
                && studio.is_none()
        }) {
            return Some(lab.clone());
        }
        None
    }

    fn editor_tick(&mut self, cx: &mut Context<Self>) {
        let e = &mut self.editor;
        let studio = self.backend.studio();
        let root = e.lab.clone().or_else(|| studio.as_ref().map(|s| s.paths.root.clone()));
        let visible = !e.legacy && root.is_some();
        self.tick_storyboard(
            visible && self.tab == Tab::Cutscenes && !self.palette_open,
            cx,
        );
        if visible && self.tab==Tab::Forge { self.observe_forge(cx); }
        let e = &mut self.editor;
        // A hidden editor can retain a journal even after releasing its link.
        let owner_changed = !e.journal.belongs_to(e.lab.as_deref(), studio.as_ref());
        let initial_layout_bind = visible && e.link.is_none() && e.layout_root.is_none()
            && Self::project_layout_root(e, studio.as_ref()).is_some();
        let reset = initial_layout_bind || owner_changed || e
            .link
            .as_ref()
            .is_some_and(|l| Some(&l.root) != root.as_ref())
            || e.retry_at.is_some_and(|at| Instant::now() >= at);
        if reset || (!visible && e.link.is_some()) {
            e.dismiss_cached(cx);
            e.variants.close(cx);
            e.project.clear(cx);
            e.project.close_preview(cx);
            let mut next = Editor::new();
            #[cfg(debug_assertions)]
            let lab_ready = input_check::journal_root::restore(
                &mut next.lab, e.lab.as_deref(),
                studio.as_ref().filter(|s| self.workspace_ui.owns_draft(s))
                    .map(|s| s.paths.root.as_path()),
            );
            if !owner_changed && e.link
                .as_ref()
                .is_some_and(|l| Some(&l.root) == root.as_ref())
            {
                next.preview_size = e.preview_size;
                if visible {
                    next.retry_pid = e.retry_pid.take();
                }
                next.diagnostics = e.diagnostics.reconnect();
                next.last_tests = e.last_tests.take();
                e.release();
                next.journal = std::mem::take(&mut e.journal);
                next.panel = e.panel;
                if visible {
                    next.tool_detail = e.tool_detail;
                    next.tool_form = e.tool_form.take().map(|form| form.reconnect(cx));
                }
            }
            next.legacy = e.legacy;
            next.layout_root = Self::project_layout_root(&next, studio.as_ref())
                .map(|root| root.canonicalize().unwrap_or(root));
            let same_layout_owner = next.layout_root == e.layout_root;
            next.windows = std::mem::take(&mut e.windows);
            if same_layout_owner {
                next.mode = e.mode;
                next.release();
                next.split = e.split;
                next.right = e.right;
                next.layouts = e.layouts;
                if !owner_changed {
                    next.dock.recover_front_tabs(&e.dock, next.layouts.tools);
                } else {
                    next.layouts.restore_dock_pages(&mut next.dock);
                }
                next.maximized = e.maximized;
                next.bottom = e.bottom;
                next.lower = e.lower;
            } else {
                next.windows.change_layout_owner(cx);
                next.restore_project_layout();
            }
            if visible && root == e.outputs.root {
                next.outputs = std::mem::take(&mut e.outputs)
            } else {
                e.outputs.close(cx);
            }
            if let Some(p) = e.picture.take() {
                cx.drop_image(p.image, None)
            }
            if let Some(p) = e.game.take() {
                cx.drop_image(p.image, None);
            }
            e.keys.store(0, Ordering::Release);
            e.journal.drop_frames(cx);
            *e = next;
            cx.notify();
            #[cfg(debug_assertions)]
            if !lab_ready {
                // Retire the prior link but never start a worker from an unverified path.
                return;
            }
        }
        if visible && !std::mem::replace(&mut e.windows.restored_tool_route, true)
            && self.tab == Tab::Home && !self.palette_open
        {
            if let Some(tab) = e.layouts.tools[e.mode as usize].restored_floating_tab() {
                self.tab = tab;
                cx.notify();
            }
        }
        e.journal.frame_tick(cx);
        if e.lower!=Panel::Project || (e.mode==Mode::Playtest && !e.journal.browsing && !e.maximized) || (!e.detached(Group::Assets) && (self.tab!=Tab::Home || e.maximized && e.panel!=Panel::Project)) {
            e.project.suspend(cx);
        } else if visible {
            e.project.animate(cx);
        }
        if self.tab != Tab::Forge
            && !(self.tab == Tab::Review && e.outputs.inspecting_forge())
            && e.variants.active()
        {
            e.variants.close(cx);
        }
        if self.tab != Tab::Review && e.outputs.root.is_some() {
            e.outputs.return_view(&mut e.project, cx);
            e.outputs.close(cx);
        }
        if visible && self.tab == Tab::Review {
            let motion_window = (!e.dock.scene_focus
                && !e.tool_row_focused(self.tab)
                && self.editor_unobstructed())
                .then(|| cx.active_window())
                .flatten();
            self.editor.outputs.animate(motion_window, cx);
        }
        let e = &mut self.editor;
        #[cfg(target_os = "macos")]
        e.motion_lease.update(
            visible
                && e.connected
                && !e.showing_reference()
                && e.state["playing"] == false,
            Instant::now(),
        );
        e.reconcile(visible, cx);
        if visible { e.observe_project_assets(cx); }
        if !visible {
            e.cancel_camera();
            return;
        }
        e.fly_tick();
        if e.link.is_none() {
            let root = root.unwrap();
            let (send, rx) = async_channel::bounded(1);
            let (tx, updates) = async_channel::bounded(8);
            let (pixels, frames) = async_channel::bounded(1);
            let (game_tx, game) = async_channel::bounded(1);
            let (ready, wake) = async_channel::bounded(1);
            let session = e.keys.clone();
            cx.spawn(async move |this, cx| {
                while wake.recv().await.is_ok() {
                    let current = this.update(cx, |app, cx| {
                        if !Arc::ptr_eq(&session, &app.editor.keys) || app.editor.link.is_none() {
                            return false;
                        }
                        app.present_frames(cx);
                        true
                    });
                    if !matches!(current, Ok(true)) {
                        break;
                    }
                }
            })
            .detach();
            let keys = e.keys.clone();
            let expected_pid = e.retry_pid.take();
            let activity = e.activity.clone();
            let preview_size = e.preview_size;
            e.journal.bind_project(&root, studio.as_ref().filter(|_| e.lab.is_none()));
            e.link = Some(Connection {
                root: root.clone(),
                send,
                updates,
                frames,
                game,
            });
            // Project browsing is local and remains available with Unity offline.
            #[cfg(debug_assertions)]
            if (e.patch_sample || ((self.tab == Tab::Cutscenes
                || (self.tab == Tab::Music && root.join(".mags-music-sources").is_file()
                    && std::env::var("MAGS_CHECK_INPUT").as_deref() == Ok("music-sources")))
                && e.lab.is_some()
                && !root.join("ProjectSettings").exists()
                && std::env::var("MAGS_DISABLE_STREAM").as_deref()==Ok("1")))
                && e.cached.is_none() && e.cache_request.is_none() {
                e.show_cached(cx);
            }
            e.project.configure(&root);
            e.refresh_project(cx);
            e.message = "Connecting to Unity…".into();
            let backend = Arc::downgrade(&self.backend);
            let owner = studio.as_ref().map(Arc::downgrade);
            let lab = e.lab.clone();
            let scene_focus = e.scene_focus.clone();
            let history = e.diagnostics.history.clone();
            let polls = self.backend.editor_polls.clone();
            let save_origin = move |path: &std::path::Path| {
                let Some(backend) = backend.upgrade() else {
                    return false;
                };
                let active = backend.studio();
                scene_dispatch::same_project(
                    path,
                    lab.as_deref(),
                    owner.as_ref(),
                    active.as_ref().map(|s| (s.paths.root.as_path(), s)),
                )
            };
            self.backend.rt.spawn(async move {
                if let Err(error) = work(
                    root,
                    expected_pid,
                    rx,
                    tx.clone(),
                    pixels,
                    game_tx,
                    ready,
                    keys,
                    activity,
                    preview_size,
                    scene_focus,
                    history,
                    polls,
                    save_origin,
                )
                .await
                {
                    let _ = tx.send(Reply::Lost(error.to_string())).await;
                }
            });
            cx.notify();
        }
        if e.capture && e.keys.load(Ordering::Acquire) & 128 == 0 {
            e.release();
            e.message = "Game input released · click a fresh Game frame to resume".into();
            cx.notify();
        }
        let browse = self.tab == Tab::Workspace;
        if !e.repo_pending
            && ((browse && !e.repo_browsed)
                || e.repo_checked
                    .is_none_or(|t| t.elapsed() >= Duration::from_secs(15)))
        {
            let root = e.link.as_ref().unwrap().root.clone();
            let ticket = e.keys.clone();
            e.repo_pending = true;
            cx.spawn(async move |this, cx| {
                let result = cx
                    .background_executor()
                    .spawn(async move {
                        use studio_core::gitops::inspection;
                        if browse {
                            inspection::inspect_workspace_checked(&root)
                        } else {
                            inspection::inspect(&root).ok_or(inspection::WorkspaceIssue::Unavailable)
                        }
                    })
                    .await;
                let _ = this.update(cx, move |app, cx| {
                    let e = &mut app.editor;
                    if !Arc::ptr_eq(&e.keys, &ticket) {
                        return;
                    }
                    e.repo_pending = false;
                    e.repo_checked = Some(Instant::now());
                    e.repo_resample = matches!(&result, Err(studio_core::gitops::inspection::WorkspaceIssue::Changed));
                    let status = result.ok();
                    e.branch = match status.as_ref() {
                        None if e.repo_resample => "Git changed".into(),
                        None => "Git unavailable".into(),
                        Some(repo) if repo.detached => "Detached HEAD".into(),
                        Some(repo) => repo.branch.clone().unwrap_or_else(|| "No branch".into()),
                    };
                    e.repo_browsed = browse;
                    if e.repo != status {
                        e.repo_browser.refresh(status.as_ref());
                    }
                    e.repo = status;
                    cx.notify();
                });
            })
            .detach();
        }
        let mut received = false;
        while let Ok(update) = e.link.as_ref().unwrap().updates.try_recv() {
            received = true;
            if matches!(&update, Reply::SceneReady { changed, snapshot, .. }
                if *changed || snapshot["activeScene"] != e.state["activeScene"])
            {
                // The first frame from a new scene must replace an empty view.
                // Retire old atlas entries explicitly even when hidden.
                e.dismiss_cached(cx);
                for picture in [e.picture.take(), e.game.take()].into_iter().flatten() {
                    cx.drop_image(picture.image, None);
                }
            }
            let was_connected = e.connected;
            let scene = (e.showing_reference() || e.missing_capture)
                .then(|| e.state["activeScene"].clone());
            e.received(update);
            if e.connected != was_connected || scene.is_some_and(|s| e.state["activeScene"] != s) {
                e.dismiss_cached(cx);
                e.still = None;
            }
            e.components.update(&e.state, e.connected);
            cx.notify();
        }
        if e.last_refresh
            .is_none_or(|at| at.elapsed() > Duration::from_millis(500))
        {
            e.last_refresh = Some(Instant::now());
            cx.notify();
        }
        if received { self.remember_editor_scene(); }
    }
}
