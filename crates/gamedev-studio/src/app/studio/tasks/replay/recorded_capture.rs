//! Native output review from a saved managed capture in a disposable project.
use super::*;
use studio_core::{timeline::Recorder, tool_preview, workspace::BackgroundPolicy};

const EFFECT: &str = "SavedEmbers";
const PREFAB: &str = "Assets/SavedEmbers.prefab";

pub(super) use crate::app::editor::routes::recorded_capture_enabled as enabled;

fn kind() -> tool_preview::Kind {
    match std::env::var("MAGS_WORKFLOW_RECORDED_CAPTURE").as_deref() {
        Ok("cutscene") => tool_preview::Kind::Cutscene,
        Ok("upscale") => tool_preview::Kind::TextureUpscale,
        Ok("terrain") => tool_preview::Kind::TerrainGenerate,
        Ok("motion") => tool_preview::Kind::MotionContactSheets,
        Ok("golden") => tool_preview::Kind::GoldenCompare,
        Ok("accessibility") => tool_preview::Kind::AccessibilityAudit,
        Ok("sketch") => tool_preview::Kind::LevelSketch,
        Ok("ui-screen") => tool_preview::Kind::UiScreenPreview,
        Ok("ui-matrix") => tool_preview::Kind::UiResolutionMatrix,
        Ok("shader") => tool_preview::Kind::ShaderPreview,
        _ => tool_preview::Kind::Vfx,
    }
}

pub(super) fn role() -> Role {
    match kind() {
        tool_preview::Kind::GoldenCompare | tool_preview::Kind::AccessibilityAudit
        | tool_preview::Kind::UiResolutionMatrix => Role::QaTelemetry,
        tool_preview::Kind::UiScreenPreview => Role::UiDesign2d,
        tool_preview::Kind::Cutscene | tool_preview::Kind::MotionContactSheets => Role::AnimationRigging,
        _ => Role::Modeling3d,
    }
}

pub(super) fn seed(studio: &Studio, idea: &str, home: &Path) -> Result<()> {
    use studio_media::frame_capture::{Capture, Request};

    let root = &studio.paths.root;
    let shots = root.join("Library/AgentBridge/shots");
    std::fs::create_dir_all(&shots)?;
    let still = home.join("saved-scene.png");
    ensure!(still.canonicalize()? == still && still.metadata()?.len() < 16 * 1024 * 1024);
    std::fs::copy(still, shots.join("saved.png"))?;
    if kind() == tool_preview::Kind::TextureUpscale {
        let filenames = ["Beacon-before-after.png", "Lantern-before-after.png"];
        let directory = tempfile::tempdir()?;
        for (i, name) in filenames.iter().enumerate() {
            let source = image::open(home.join(format!("sample-{i}.png")))?.to_rgba8();
            let output = image::imageops::resize(&source, 640, 640, image::imageops::FilterType::Triangle);
            studio_media::upscale::before_after(&source, &output, 320).save(directory.path().join(name))?;
        }
        let receipt = tool_preview::write_upscale_comparisons(root, root, idea, role(), directory.path(), &filenames)?;
        return record(studio, "texture-upscale-fixture", "Fixture textures", kind(), json!({"previewReceipt":receipt}));
    }
    if kind() == tool_preview::Kind::MotionContactSheets {
        let filenames = ["Walk_A.png", "Walk_B.png"];
        let directory = tempfile::tempdir()?;
        for (i, name) in filenames.iter().enumerate() {
            let source = home.join(format!("sample-{i}.png"));
            ensure!(source.canonicalize()? == source && source.metadata()?.len() < 8 * 1024 * 1024);
            std::fs::copy(source, directory.path().join(name))?;
        }
        let layouts = match std::fs::read(home.join("motion-layouts.json")) {
            Ok(data) => serde_json::from_slice::<Vec<tool_preview::MotionLayout>>(&data)?,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Vec::new(),
            Err(error) => return Err(error.into()),
        };
        let glb_sha256 = match std::fs::read_to_string(home.join("motion-source.sha256")) {
            Ok(sha) => Some(sha),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
            Err(error) => return Err(error.into()),
        };
        let motion = tool_preview::RecordedMotion { layouts, glb_sha256 };
        let receipt = tool_preview::write_motion_contact_sheets(
            root, root, idea, role(), directory.path(), &filenames, &motion,
        )?;
        return record(studio, "motion-contact-fixture", "Fixture motion", kind(), json!({"previewReceipt":receipt}));
    }
    if kind() == tool_preview::Kind::GoldenCompare {
        let sample = |index| -> Result<_> {
            let path = home.join(format!("sample-{index}.png"));
            ensure!(path.canonicalize()? == path && path.metadata()?.len() < 1024 * 1024);
            Ok(image::open(path)?.to_rgba8())
        };
        let expected = sample(0)?;
        let actual = sample(1)?;
        let comparison = studio_media::golden::compare(&expected, &actual, &Default::default());
        ensure!(!comparison.diff.pass, "Golden fixture images must differ");
        let receipt = tool_preview::write_golden_comparison(
            root, root, idea, role(), [&expected, &actual, &comparison.heatmap],
        )?;
        return record(studio, "golden-compare-fixture", "Fixture Golden comparison", kind(),
            json!({"previewReceipt": receipt, "pass": false, "diff": comparison.diff}));
    }
    if kind() == tool_preview::Kind::ShaderPreview {
        let source = home.join("sample-0.png");
        ensure!(source.canonicalize()? == source && source.metadata()?.len() < 1024 * 1024);
        let path = shots.join("fixture-shader.png");
        std::fs::copy(source, &path)?;
        let receipt = tool_preview::write_shader_preview(root, root, idea, role(), "fixture-shader", &path)?;
        return record(studio, "shader-preview-fixture", "Fixture shader", kind(), json!({"previewReceipt":receipt}));
    }
    if kind() == tool_preview::Kind::TerrainGenerate {
        let source = home.join("sample-0.png");
        ensure!(source.canonicalize()? == source && source.metadata()?.len() < 1024 * 1024);
        let receipt = tool_preview::write_terrain_preview(root, root, idea, role(), &std::fs::read(source)?)?;
        return record(studio, "terrain-preview-fixture", "Fixture terrain", kind(), json!({"previewReceipt":receipt}));
    }
    if kind() == tool_preview::Kind::AccessibilityAudit {
        let source = home.join("sample-0.png");
        ensure!(source.canonicalize()? == source && source.metadata()?.len() < 8 * 1024 * 1024);
        let receipt = tool_preview::write_accessibility_preview(root, root, idea, role(), &std::fs::read(source)?)?;
        return record(studio, "accessibility-preview-fixture", "Fixture accessibility", kind(), json!({"previewReceipt":receipt}));
    }
    if kind() == tool_preview::Kind::LevelSketch {
        let source = home.join("sample-0.png");
        ensure!(source.canonicalize()? == source && source.metadata()?.len() < 4 * 1024 * 1024);
        let receipt = tool_preview::write_level_sketch_preview(root, root, idea, role(), &std::fs::read(source)?)?;
        return record(studio, "level-sketch-preview-fixture", "Fixture level sketch", kind(), json!({"previewReceipt":receipt}));
    }
    if matches!(kind(), tool_preview::Kind::UiResolutionMatrix | tool_preview::Kind::UiScreenPreview) {
        let filenames = ["Menu__1080p-16-9.png", "Menu__4k-16-9.png", "Menu__ultrawide-21-9.png", "Menu__16-10.png"];
        let directory = tempfile::tempdir()?;
        for (index, name) in filenames.iter().enumerate() {
            let source = home.join(format!("sample-{index}.png"));
            ensure!(source.canonicalize()? == source && source.metadata()?.len() < 4 * 1024 * 1024);
            std::fs::copy(source, directory.path().join(name))?;
        }
        let receipt = tool_preview::write_ui_wireframes(kind(), root, root, idea, role(), directory.path(), &filenames)?;
        let (id, title) = if kind() == tool_preview::Kind::UiScreenPreview {
            ("ui-screen-preview-fixture", "Fixture proposed UI screen")
        } else {
            ("ui-resolution-matrix-fixture", "Fixture UI resolution matrix")
        };
        return record(studio, id, title, kind(), json!({"previewReceipt": receipt}));
    }
    let times = if kind() == tool_preview::Kind::Vfx { [0.5, 1.000125] } else { [0.5, 1.0] };
    let frames = times
        .iter()
        .enumerate()
        .map(|(i, t)| -> Result<_> {
            let path = shots.join(format!("recorded_{i:02}.png"));
            let fixture = home.join(format!("sample-{i}.png"));
            ensure!(fixture.canonicalize()? == fixture && fixture.metadata()?.len() < 1024 * 1024);
            std::fs::copy(fixture, &path)?;
            Ok(json!({"path": path, "t":t, "particles": 20 + i, "shot":format!("pier-{i}")}))
        })
        .collect::<Result<Vec<_>>>()?;
    let kind = kind();
    let role = role();
    let (name, event, folder_name) = if kind == tool_preview::Kind::Cutscene {
        ("PierPreview", "cutscene-capture-fixture", "cutscenes")
    } else {
        (EFFECT, "vfx-capture-fixture", "vfx")
    };
    let folder = PathBuf::from(".gamedev-studio/previews")
        .join(idea)
        .join(folder_name)
        .join(name);
    let capture = if kind == tool_preview::Kind::Cutscene {
        let (width, height) = image::image_dimensions(shots.join("recorded_00.png"))?;
        let reply = json!({"frames":frames, "width":width, "height":height,
            "scene":"Assets/North Pier.unity","timeline":"Assets/_Project/Cutscenes/PierPreview.playable"});
        Capture::compose_cutscene(root, root, &folder, width, height, reply)?
    } else {
        let reply = json!({"frames":frames, "size":320, "prefab":PREFAB});
        Capture::compose(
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
        )?
    };
    let receipt = tool_preview::write(&capture, kind, name, idea, role, root)?;
    let mut result = capture.publish()?;
    result["previewReceipt"] = serde_json::to_value(receipt)?;
    record(studio, event, name, kind, result)
}

fn record(studio: &Studio, event: &str, name: &str, kind: tool_preview::Kind, result: serde_json::Value) -> Result<()> {
    use studio_core::codex::protocol::method;
    Recorder::new(studio.db.clone()).on_notification(method::ITEM_COMPLETED, &json!({
        "threadId":"light-thread", "turnId":"read-only-fixture",
        "item":{"type":"mcpToolCall", "id":event,
            "server":studio_core::codex::agent::STUDIO_MCP_SERVER,"tool":kind.tool(),
            "status":"completed","arguments":{"name":name},"result":{"structuredContent":result}}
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
        .resolve(&root, &root, &lab.f.id, role())?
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
        if lab.app.update(cx, |s, _| {
            s.lab_tool_set(&paths, 0, kind().source()).is_some()
        })? {
            break;
        }
        wait(cx, 100).await;
    }
    println!("MAGS_FLOW_CAPTURE opened");
    let selected = if kind() == tool_preview::Kind::Vfx {
        verify_vfx_playback(lab, cx, &paths, hold).await?;
        lab.click(cx, "saved-vfx-sample").await?;
        let start = Instant::now();
        loop {
            ensure!(start.elapsed() < Duration::from_secs(8), "Recorded VFX sample did not load");
            if lab.app.update(cx, |s, _| {
                s.lab_saved_vfx_sample() == Some((2, 1.000125))
                    && s.lab_tool_set(&paths, 2, kind().source()).is_some()
            })? {
                break;
            }
            wait(cx, 100).await;
        }
        println!("MAGS_FLOW_CAPTURE timed-sample");
        2
    } else if kind() == tool_preview::Kind::GoldenCompare {
        for (index, target) in [(1, "saved-golden-actual"), (2, "saved-golden-difference")] {
            lab.click(cx, target).await?;
            let start = Instant::now();
            loop {
                ensure!(start.elapsed() < Duration::from_secs(8), "Golden comparison image did not load");
                if lab.app.update(cx, |s, _| s.lab_tool_set(&paths, index, kind().source()).is_some())? {
                    break;
                }
                wait(cx, 100).await;
            }
        }
        println!("MAGS_FLOW_CAPTURE golden-difference");
        2
    } else if matches!(kind(), tool_preview::Kind::UiResolutionMatrix | tool_preview::Kind::UiScreenPreview) {
        for (index, target) in [(1, "saved-ui-matrix-4k"), (2, "saved-ui-matrix-ultrawide"), (3, "saved-ui-matrix-tall")] {
            lab.click(cx, target).await?;
            let start = Instant::now();
            loop {
                ensure!(start.elapsed() < Duration::from_secs(8), "Recorded UI wireframe did not load");
                if lab.app.update(cx, |s, _| s.lab_tool_set(&paths, index, kind().source()).is_some())? {
                    break;
                }
                wait(cx, 100).await;
            }
        }
        println!("MAGS_FLOW_CAPTURE ui-matrix-last");
        3
    } else if matches!(kind(), tool_preview::Kind::TextureUpscale | tool_preview::Kind::MotionContactSheets) {
        let target = if kind() == tool_preview::Kind::TextureUpscale {
            "saved-upscale-comparison"
        } else {
            "saved-motion-sheet"
        };
        lab.click(cx, target).await?;
        let start = Instant::now();
        loop {
            ensure!(start.elapsed() < Duration::from_secs(8), "Second saved output did not load");
            if lab.app.update(cx, |s, _| {
                s.lab_tool_set(&paths, 1, kind().source()).is_some()
            })? {
                break;
            }
            wait(cx, 100).await;
        }
        println!("MAGS_FLOW_CAPTURE second-comparison");
        1
    } else {
        0
    };
    if kind() == tool_preview::Kind::MotionContactSheets
        && lab.hub.parent().is_some_and(|home| home.join("motion-layouts.json").is_file())
    {
        lab.click(cx, "motion-angle-second").await?;
        ensure!(lab.app.update(cx, |s, _| s.lab_motion_cell())? == Some([0, 280, 256, 256]));
        lab.click(cx, "motion-sample-fourth").await?;
        ensure!(lab.app.update(cx, |s, _| s.lab_motion_cell())? == Some([768, 280, 256, 256]));
        println!("MAGS_FLOW_CAPTURE motion-pose");
        wait(cx, hold).await;
        lab.click(cx, "motion-loop").await?;
        ensure!(lab.app.update(cx, |s, _| {
            s.lab_motion_start() == Some([0, 280, 256, 256])
                && s.lab_motion_cell() == Some([1024, 280, 256, 256])
        })?, "Loop comparison must use opposite ends of the side row");
        let recorded = receipt.recorded_motion(&root, &root, &lab.f.id, role())?;
        if recorded.layouts.get(selected).and_then(|layout| layout.loop_seam).is_some() {
            wait(cx, 175).await;
            ensure!(
                lab.app.update(cx, |s, _| s.editor.lab_targets.borrow()
                    .get("motion-loop-seam")
                    .is_some_and(|bounds| bounds.size.width > px(0.) && bounds.size.height > px(0.)))?,
                "No loop seam measurement was painted for the selected clip"
            );
        }
        println!("MAGS_FLOW_CAPTURE motion-loop");
        wait(cx, hold).await;
        lab.click(cx, "motion-sample-fourth").await?;
        ensure!(lab.app.update(cx, |s, _| {
            s.lab_motion_start() == Some([0, 280, 256, 256])
                && s.lab_motion_cell() == Some([768, 280, 256, 256])
        })?, "Only the right pose should have changed");
        lab.click(cx, "motion-loop").await?;
        ensure!(lab.app.update(cx, |s, _| {
            s.lab_motion_start().is_none() && s.lab_motion_cell() == Some([768, 280, 256, 256])
        })?, "Returning to a single pose lost the selected sample");
        lab.click(cx, "motion-full-sheet").await?;
        ensure!(lab.app.update(cx, |s, _| {
            s.lab_motion_cell().is_none() && s.lab_tool_set(&paths, 1, kind().source()).is_some()
        })?);
        println!("MAGS_FLOW_CAPTURE motion-sheet-restored");
        let sheet_point = |x: f32, y: f32| move |bounds: gpui::Bounds<gpui::Pixels>| {
            let scale = (f32::from(bounds.size.width) / 1280.)
                .min(f32::from(bounds.size.height) / 792.);
            bounds.center() + point(px((x - 640.) * scale), px((y - 396.) * scale))
        };
        lab.click_at(cx, "motion-sheet-canvas", sheet_point(400., 12.)).await?;
        ensure!(lab.app.update(cx, |s, _| s.lab_motion_cell())?.is_none(),
            "Clicked the sheet header, not a pose");
        lab.click_at(cx, "motion-sheet-canvas", sheet_point(400., 400.)).await?;
        ensure!(lab.app.update(cx, |s, _| s.lab_motion_cell())? == Some([256, 280, 256, 256]),
            "Clicked the wrong angle or sample");
        println!("MAGS_FLOW_CAPTURE motion-clicked-pose");
        wait(cx, hold).await;
        lab.click_at(cx, "motion-time-ruler", |bounds| bounds.center()).await?;
        ensure!(lab.app.update(cx, |s, _| s.lab_motion_cell())? == Some([512, 280, 256, 256]));
        cx.update_window(lab.window, |_, window, cx| -> Result<()> {
            ensure!(window.is_window_active() && cx.active_window() == Some(lab.window));
            let app = lab.app.upgrade().context("Capture view closed before scrubbing")?;
            lab.check(app.read(cx))?;
            let bounds = app.read(cx).editor.lab_targets.borrow().get("motion-time-ruler")
                .copied().context("No motion ruler after selecting a sample")?;
            let start = bounds.center();
            let next = start + point(bounds.size.width / 4., px(0.));
            window.blur(cx);
            ensure!(!app.read(cx).focus.is_focused(window));
            window.dispatch_event(PlatformInput::MouseDown(MouseDownEvent {
                position: start,
                button: MouseButton::Left,
                click_count: 1,
                first_mouse: false,
                modifiers: Default::default(),
            }), cx);
            window.dispatch_event(PlatformInput::MouseMove(MouseMoveEvent {
                position: next,
                pressed_button: Some(MouseButton::Left),
                modifiers: Default::default(),
            }), cx);
            ensure!(app.read(cx).focus.is_focused(window), "The ruler did not give Review keyboard focus");
            let held = app.read(cx).lab_motion_cell();
            window.dispatch_event(PlatformInput::MouseUp(MouseUpEvent {
                position: next,
                button: MouseButton::Left,
                click_count: 1,
                modifiers: Default::default(),
            }), cx);
            ensure!(held == Some([768, 280, 256, 256]), "Scrubbing did not update the side pose while held");
            ensure!(app.read(cx).lab_motion_cell() == held);
            window.dispatch_event(PlatformInput::MouseMove(MouseMoveEvent {
                position: start,
                pressed_button: None,
                modifiers: Default::default(),
            }), cx);
            ensure!(app.read(cx).lab_motion_cell() == held, "Hover changed the released pose");
            Ok(())
        })??;
        println!("MAGS_FLOW_CAPTURE motion-scrubbed-pose");
        wait(cx, hold).await;
        const FOOTFALL: &str = "Left foot slides at contact";
        let cold = std::env::var_os("MAGS_WORKFLOW_MOTION_REOPEN").as_deref()
            == Some(std::ffi::OsStr::new("1"));
        if cold {
            ensure!(lab.app.update(cx, |app, cx| app.lab_motion_note()
                .is_some_and(|input| input.read(cx).text == FOOTFALL))?,
                "The new application process did not hydrate the exact pose note");
            println!("MAGS_FLOW_CAPTURE motion-note-cold-reopen");
        } else {
            lab.click(cx, "mark-motion-note").await?;
            cx.update_window(lab.window, |_, window, cx| -> Result<()> {
                use gpui::EntityInputHandler;
                let app = lab.app.upgrade().context("Capture view closed before typing")?;
                let input = app.read(cx).lab_motion_note().context("Motion note missing")?;
                ensure!(window.is_window_active() && input.read(cx).focus_handle().is_focused(window));
                input.update(cx, |field, cx| field.replace_text_in_range(None, FOOTFALL, window, cx));
                Ok(())
            })??;
        }
        let save_local = std::env::var_os("MAGS_WORKFLOW_MOTION_SAVE").as_deref() == Some(std::ffi::OsStr::new("1"));
        if save_local {
            lab.click(cx, "save-motion-note").await?;
            let start = Instant::now();
            while !lab.app.update(cx, |s, _| s.lab_motion_note_saved())? {
                ensure!(start.elapsed() < Duration::from_secs(5), "Pose note save did not complete");
                wait(cx, 60).await;
            }
            println!("MAGS_FLOW_CAPTURE motion-note-saved");
        }
        lab.click(cx, "motion-full-sheet").await?;
        ensure!(lab.app.update(cx, |app, _| app.lab_motion_cell())?.is_none());
        lab.click(cx, "jump-motion-note").await?;
        ensure!(lab.app.update(cx, |app, _| app.lab_motion_cell())? == Some([768, 280, 256, 256]),
            "The note did not restore the exact side pose");
        ensure!(lab.app.update(cx, |app, cx| app.lab_motion_note()
            .is_some_and(|input| input.read(cx).text == FOOTFALL))?,
            "The original pose feedback was lost");
        println!("MAGS_FLOW_CAPTURE motion-note-restored");
        wait(cx, hold).await;
        cx.update_window(lab.window, |_, window, cx| -> Result<()> {
            ensure!(window.is_window_active() && cx.active_window() == Some(lab.window));
            window.dispatch_keystroke(Keystroke::parse("escape").unwrap(), cx);
            Ok(())
        })??;
        wait(cx, 200).await;
        ensure!(lab.app.update(cx, |s, _| s.tab == Tab::Blueprint
            && s.timeline_ui.shows_recorded_fixture(id) && s.lab_motion_cell().is_none())?,
            "Review did not return to the selected event");
        println!("MAGS_FLOW_CAPTURE motion-note-left");
        if save_local {
            ensure!(lab.app.update(cx, |s, _| s.lab_reset_motion_event_notes())?,
                "Could not discard in-memory note state before verification");
        }
        lab.click(cx, "recorded-open-capture").await?;
        for index in 0..=1 {
            if index == 1 {
                lab.click(cx, "saved-motion-sheet").await?;
            }
            let start = Instant::now();
            while !lab.app.update(cx, |s, _| s.lab_tool_set(&paths, index, kind().source()).is_some())? {
                ensure!(start.elapsed() < Duration::from_secs(8), "Reopened sheet did not verify");
                wait(cx, 100).await;
            }
            ensure!(lab.app.update(cx, |s, _| s.lab_motion_cell().is_none())?);
            if index == 0 {
                lab.click(cx, "motion-angle-second").await?;
                lab.click(cx, "motion-sample-fourth").await?;
                ensure!(lab.app.update(cx, |s, _| s.lab_motion_note().is_none())?,
                    "A note leaked into the other sheet");
            }
        }
        lab.click(cx, "jump-motion-note").await?;
        ensure!(lab.app.update(cx, |s, cx| s.lab_motion_cell() == Some([768, 280, 256, 256])
            && s.lab_motion_note().is_some_and(|input| input.read(cx).text == FOOTFALL))?,
            "The note or pose was lost after switching tabs");
        let from_receipt = receipt.recorded_motion(&root, &root, &lab.f.id, role())?.glb_sha256;
        let expected_glb = from_receipt.as_ref().map(|sha| format!("GLB SHA-256 {sha}"));
        let text = lab.app.update(cx, |s, cx| s.lab_motion_note_text(cx))?
            .context("Reopened note reference missing")?;
        ensure!(text.lines().find(|line| line.starts_with("GLB SHA-256 ")) == expected_glb.as_deref(),
            "Reopened note did not identify the recorded GLB");
        println!("MAGS_FLOW_CAPTURE motion-note-reopened");
        wait(cx, hold).await;
        lab.click(cx, "motion-full-sheet").await?;
    }
    wait(cx, hold).await;
    // Simulate an externally replaced selected image in the disposable cache.
    let replacement = if matches!(kind(), tool_preview::Kind::ShaderPreview | tool_preview::Kind::TerrainGenerate | tool_preview::Kind::AccessibilityAudit | tool_preview::Kind::LevelSketch) {
        lab.hub.parent().context("Missing fixture parent")?.join("sample-1.png")
    } else {
        paths[usize::from(selected == 0)].clone()
    };
    std::fs::copy(replacement, &paths[selected])?;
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

async fn verify_vfx_playback(lab: &Lab<'_>, cx: &mut AsyncApp, paths: &[PathBuf], hold: u64) -> Result<()> {
    use sha2::{Digest, Sha256};
    let original = std::fs::read(&paths[2])?;
    std::fs::copy(&paths[1], &paths[2])?;
    lab.click(cx, "play-vfx-samples").await?;
    let start = Instant::now();
    while !lab.app.update(cx, |app, _| app.lab_vfx_playback_rejected())? {
        ensure!(start.elapsed() < Duration::from_secs(8), "Altered sample played");
        wait(cx, 80).await;
    }
    std::fs::write(&paths[2], original)?;
    println!("MAGS_FLOW_CAPTURE playback-blocked");

    lab.click(cx, "play-vfx-samples").await?;
    let start = Instant::now();
    loop {
        if let Some((1, 1.000125, 1.0, true, _)) = lab.app.update(cx, |app, _| app.lab_vfx_playback())? {
            break;
        }
        ensure!(start.elapsed() < Duration::from_secs(8), "Timed sample never played");
        wait(cx, 60).await;
    }
    println!("MAGS_FLOW_CAPTURE playing");
    lab.click(cx, "vfx-sample-rate").await?;
    ensure!(lab.app.update(cx, |app, _| app.lab_vfx_playback()
        .is_some_and(|(_, _, rate, playing, _)| rate == 2. && playing))?);
    lab.click(cx, "play-animation").await?;
    ensure!(lab.app.update(cx, |app, _| app.lab_vfx_playback()
        .is_some_and(|(_, _, _, playing, _)| !playing))?);
    // Forward selects the other sample regardless of the paused playhead.
    let paused = lab.app.update(cx, |app, _| app.lab_vfx_playback())?.context("Playback disappeared")?;
    lab.click(cx, "next-animation").await?;
    let stepped = lab.app.update(cx, |app, _| app.lab_vfx_playback())?.context("Step disappeared")?;
    ensure!(stepped.0 == (paused.0 + 1) % 2 && !stepped.3);
    let frame = if stepped.0 == 1 { &stepped } else { &paused };
    let mut expected = image::open(&paths[2])?.into_rgba8();
    for pixel in expected.pixels_mut() {
        pixel.0.swap(0, 2);
    }
    let expected_hash: [u8; 32] = Sha256::digest(expected.as_raw()).into();
    ensure!(*frame == (1, 1.000125, 2., false, expected_hash));
    wait(cx, 550).await;
    ensure!(lab.app.update(cx, |app, _| app.lab_vfx_playback())?.as_ref() == Some(&stepped));
    ensure!(lab.app.update(cx, |app, _| app.lab_tool_set(paths, 0, kind().source()).is_some())?);
    println!("MAGS_FLOW_CAPTURE playback-paused");
    wait(cx, hold).await;
    lab.click(cx, "vfx-sample-sheet").await?;
    let start = Instant::now();
    loop {
        if lab.app.update(cx, |app, _| app.lab_vfx_playback().is_none()
            && app.lab_tool_set(paths, 0, kind().source()).is_some())? {
            break;
        }
        ensure!(start.elapsed() < Duration::from_secs(8), "Contact sheet did not return");
        wait(cx, 60).await;
    }
    println!("MAGS_FLOW_CAPTURE sheet-returned");
    Ok(())
}
