//! Disposable North Pier only. No object edits, saves or undo commands.
//! Each key is dispatched once. Wait for Unity's status and matching pixels.
use super::*;

const SCENE: &str = "Assets/North Pier.unity";
impl StudioApp {
    pub(super) fn check_handles(&mut self, cx: &mut Context<Self>) {
        let Some(root) = self.editor.lab.as_ref() else {
            return;
        };
        if self.backend.studio().is_some()
            || !root.join(".mags-disposable").is_file()
            || !root.join(SCENE).is_file()
            || !root.join("Assets/Editor/PierLab.cs").is_file()
            || std::env::var_os("MAGS_DISABLE_STREAM").is_some()
        {
            return;
        }
        self._tasks.push(cx.spawn(async move |this, cx| {
            if let Err(err) = replay(&this, cx).await {
                eprintln!("MAGS_HANDLES_FAILED {err}");
            }
            cx.update(|app| app.quit());
        }));
    }
}

fn scene(s: &StudioApp) -> Option<&Editor> {
    let e = &s.editor;
    (s.backend.studio().is_none()
        && s.tab == Tab::Home
        && e.connected
        && e.modern
        && !e.busy
        && e.state["activeScene"] == SCENE
        && e.state["dirty"] == false
        && e.state["playing"] == false
        && e.lab.as_ref()? == &e.link.as_ref()?.root
        && e.state["handleModes"]["version"] == 1
        && e.navigable(e.picture.as_ref()?.stream))
    .then_some(e)
}

async fn replay(this: &gpui::WeakEntity<StudioApp>, cx: &mut gpui::AsyncApp) -> Result<()> {
    let start = Instant::now();
    let (ids, epoch, stream) = loop {
        cx.background_executor()
            .timer(Duration::from_millis(100))
            .await;
        ensure!(
            start.elapsed() < Duration::from_secs(18),
            "Need clean North Pier with live handles"
        );
        if let Some(setup) = this.update(cx, |s, _| {
            let e = scene(s)?;
            let rows = |name: &str, depth: u64| {
                e.rows
                    .iter()
                    .filter(|r| r["name"] == name && r["scene"] == SCENE && r["depth"] == depth)
                    .filter_map(|r| {
                        r["id"]
                            .as_str()
                            .filter(|id| id.starts_with("GlobalObjectId_"))
                            .map(str::to_owned)
                    })
                    .collect::<Vec<_>>()
            };
            let root = rows("Pier", 0);
            let lights = rows("Pier Lantern", 1);
            if root.len() != 1 || lights.len() != 2 || lights[0] == lights[1] {
                return None;
            }
            let ids = [root[0].clone(), lights[0].clone()];
            let epoch = e.state["epoch"].as_str()?.to_owned();
            let stream = e.picture.as_ref()?.stream;
            s.editor.object("select", json!({"id":ids[0]}));
            Some((ids, epoch, stream))
        })? {
            break setup;
        }
    };
    let mut seq = 0;
    let mut selected = 0;
    for (step, tool, center, global) in [
        ("ctrl-1", 0, false, false),
        ("w", 0, false, false),
        ("z", 1, false, false),
        ("x", 1, true, false),
        ("held-z", 1, true, true),
        ("ctrl-3", 1, true, true),
        ("inspector-z", 1, true, true),
        ("inspector-x", 1, true, true),
        ("ctrl-1", 1, true, true),
        ("e", 1, true, true),
        ("r", 2, true, true),
        ("scale-x", 3, true, true),
        ("w", 3, true, true),
        ("x", 1, true, true),
        ("z", 1, true, false),
        ("other", 1, false, false),
        ("e", 1, false, false),
        ("shear-x", 2, false, false),
        ("w", 2, false, false),
        ("x", 1, false, false),
        ("e", 1, false, true),
        ("recover-x", 2, false, true),
        ("finish", 2, false, false),
    ] {
        let mut ready = None;
        for _ in 0..100 {
            cx.background_executor()
                .timer(Duration::from_millis(80))
                .await;
            ready = this.update(cx, |s, _| {
                let e = scene(s)?;
                let frame = e.picture.as_ref()?;
                let axes = frame.axes?;
                let m = &e.state["handleModes"];
                if e.state["epoch"] != epoch
                    || frame.stream != stream
                    || frame.seq <= seq
                    || e.state["selection"]["id"] != ids[selected]
                    || m["target"] != ids[selected]
                    || m["projection"] != axes.revision
                    || m["center"] != center
                    || m["global"] != global
                    || (tool != 0 && e.tool != tool)
                {
                    return None;
                }
                let trace = json!({
                    "step":step, "panel":format!("{:?}",e.panel), "selection":selected,
                    "stream":stream, "seq":frame.seq, "revision":e.state["revision"],
                    "dirty":e.state["dirty"], "projection":axes.revision, "pivot":axes.pivot,
                    "center":m["center"], "global":m["global"], "tool":e.tool,
                    "globalShown":e.handle_active(Command::HandleGlobal),
                    "globalDisabled":e.handle_issue(Command::HandleGlobal).is_some(),
                    "rotationIssue":m["rotationIssue"], "gizmo":e.gizmo(frame).is_some(),
                });
                Some((e.windows.main?, s.focus.clone(), frame.seq, trace))
            })?;
            if ready.is_some() {
                break;
            }
        }
        let Some((window, pane, current, trace)) = ready else {
            anyhow::bail!("No matching status and projected image for {step}");
        };
        seq = current;
        cx.update_window(window, |_, w, cx| -> Result<()> {
            ensure!(pane.is_focused(w), "Unexpected field focus for {step}");
            println!("MAGS_HANDLES {trace}");
            match step {
                "other" | "finish" => {}
                "held-z" => {
                    w.dispatch_event(
                        PlatformInput::KeyDown(KeyDownEvent {
                            keystroke: Keystroke::parse("z").unwrap(),
                            is_held: true,
                            prefer_character_input: false,
                        }),
                        cx,
                    );
                }
                _ => {
                    let key = step
                        .strip_prefix("inspector-")
                        .or_else(|| step.strip_prefix("scale-"))
                        .or_else(|| step.strip_prefix("shear-"))
                        .or_else(|| step.strip_prefix("recover-"))
                        .unwrap_or(step);
                    w.dispatch_keystroke(Keystroke::parse(key).unwrap(), cx);
                }
            }
            Ok(())
        })??;
        if step == "other" {
            selected = 1;
            this.update(cx, |s, _| -> Result<()> {
                ensure!(scene(s).is_some_and(
                    |e| e.state["epoch"] == epoch && e.state["selection"]["id"] == ids[0]
                ));
                s.editor.object("select", json!({"id":ids[1]}));
                Ok(())
            })??;
        }
        cx.background_executor()
            .timer(Duration::from_millis(200))
            .await;
    }
    Ok(())
}
