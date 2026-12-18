//! Native output review from a saved managed VFX event in a disposable project.
use super::*;
use studio_core::{timeline::Recorder, tool_preview, workspace::BackgroundPolicy};

const EFFECT: &str = "SavedEmbers";
const SOURCE: &str = "Recorded VFX capture";
const PREFAB: &str = "Assets/SavedEmbers.prefab";

pub(super) fn enabled() -> bool {
    std::env::var("MAGS_WORKFLOW_RECORDED_CAPTURE").as_deref() == Ok("1")
}

pub(super) fn seed(studio: &Studio, idea: &str, home: &Path) -> Result<()> {
    use studio_core::codex::protocol::method;
    use studio_media::vfx_capture::{Capture, Request};

    let root = &studio.paths.root;
    let shots = root.join("Library/AgentBridge/shots");
    std::fs::create_dir_all(&shots)?;
    let still = home.join("saved-scene.png");
    ensure!(still.canonicalize()? == still && still.metadata()?.len() < 16 * 1024 * 1024);
    std::fs::copy(still, shots.join("saved.png"))?;
    let times = [0.5, 1.0];
    let frames = times
        .iter()
        .enumerate()
        .map(|(i, t)| -> Result<_> {
            let path = shots.join(format!("recorded_{i:02}.png"));
            let fixture = home.join(format!("sample-{i}.png"));
            ensure!(fixture.canonicalize()? == fixture && fixture.metadata()?.len() < 1024 * 1024);
            std::fs::copy(fixture, &path)?;
            Ok(json!({"path": path, "t":t, "particles": 20 + i}))
        })
        .collect::<Result<Vec<_>>>()?;
    let role = Role::Modeling3d;
    let folder = PathBuf::from(".gamedev-studio/previews")
        .join(idea)
        .join("vfx")
        .join(EFFECT);
    let reply = json!({"frames":frames, "size":320, "prefab":PREFAB});
    let capture = Capture::compose(
        root,
        root,
        &folder,
        Request {
            prefab: PREFAB,
            size: 320,
            times: &times,
            bridge_id: Some("recorded"),
            gif: false,
        },
        reply,
    )?;
    let receipt = tool_preview::write(&capture, EFFECT, idea, role, root)?;
    let mut result = capture.publish()?;
    result["previewReceipt"] = serde_json::to_value(receipt)?;
    Recorder::new(studio.db.clone()).on_notification(method::ITEM_COMPLETED, &json!({
        "threadId":"light-thread", "turnId":"read-only-fixture",
        "item":{"type":"mcpToolCall", "id":"vfx-capture-fixture",
            "server":studio_core::codex::agent::STUDIO_MCP_SERVER,"tool":"vfx_preview",
            "status":"completed","arguments":{"name":EFFECT},"result":{"structuredContent":result}}
    }));
    ensure!(studio.timeline_events("light-thread")?.len() == 1);
    Ok(())
}

pub(super) async fn run(lab: &Lab<'_>, cx: &mut AsyncApp, hold: u64) -> Result<()> {
    let backend = lab.app.update(cx, |s, _| s.backend.clone())?;
    let owner = lab.f.studio.clone();
    let root = owner.paths.root.clone();
    ensure!(lab.hub == root && backend.engines.loaded().is_empty());
    let slot = backend.clone();
    let owner_path = root.clone();
    backend
        .rt
        .spawn(async move {
            slot.engines
                .activate(
                    &owner_path,
                    BackgroundPolicy::KeepRunning,
                    1,
                    |_| async move { Ok(owner) },
                )
                .await
        })
        .await??;

    lab.click(cx, "row-light").await?;
    lab.click(cx, "timeline").await?;
    let id = lab.app.update(cx, |s, cx| -> Result<i64> {
        lab.check(s)?;
        let id = s
            .timeline_ui
            .select_recorded_fixture()
            .context("Missing capture event")?;
        s.editor_command(Command::Still, cx);
        cx.notify();
        Ok(id)
    })??;
    let original = lab.f.studio.timeline_events("light-thread")?;
    let receipt =
        tool_preview::Reference::in_event(&original[0].body).context("Missing saved receipt")?;
    let paths = receipt
        .resolve(&root, &root, &lab.f.id, Role::Modeling3d)?
        .into_iter()
        .map(|asset| root.join(asset.relative))
        .collect::<Vec<_>>();
    lab.click(cx, "recorded-open-capture").await?;
    let start = Instant::now();
    loop {
        ensure!(
            start.elapsed() < Duration::from_secs(8),
            "Saved capture or Scene did not load"
        );
        if lab
            .app
            .update(cx, |s, _| s.lab_tool_set(&paths, 0, SOURCE).is_some())?
        {
            break;
        }
        wait(cx, 100).await;
    }
    println!("MAGS_FLOW_CAPTURE opened");
    wait(cx, hold).await;
    // Simulate an externally replaced contact sheet in the disposable cache.
    std::fs::copy(&paths[1], &paths[0])?;
    lab.click(cx, "refresh-output").await?;
    let start = Instant::now();
    loop {
        ensure!(
            start.elapsed() < Duration::from_secs(8),
            "Replaced frame was not rejected"
        );
        if lab.app.update(cx, |s, _| s.lab_rejected_capture())? {
            break;
        }
        wait(cx, 100).await;
    }
    println!("MAGS_FLOW_CAPTURE rejected");
    cx.update_window(lab.window, |_, window, cx| -> Result<()> {
        ensure!(window.is_window_active() && cx.active_window() == Some(lab.window));
        window.dispatch_keystroke(Keystroke::parse("escape").unwrap(), cx);
        Ok(())
    })??;
    wait(cx, 200).await;
    lab.app.update(cx, |s, _| -> Result<()> {
        lab.check(s)?;
        ensure!(s.tab == Tab::Blueprint && s.timeline_ui.shows_recorded_fixture(id));
        Ok(())
    })??;
    ensure!(lab.f.studio.timeline_events("light-thread")? == original);
    fixture::check(&root, false)?;
    println!("MAGS_FLOW_CAPTURE returned");
    Ok(())
}
