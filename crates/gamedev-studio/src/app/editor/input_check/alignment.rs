//! Explicit, marked North Pier opt-in. One Align, then one Undo only after the
//! matching bridge receipt, revision, saved target and expected world pose.
//! Never save, retry a gesture or consume an unrelated entry from Unity.
use super::*;

const SCENE: &str = "Assets/North Pier.unity";

impl StudioApp {
    pub(super) fn check_alignment(&mut self, cx: &mut Context<Self>) {
        let Some(root) = self.editor.lab.as_ref() else {
            return;
        };
        if self.backend.studio().is_some()
            || std::env::var("MAGS_ALIGN_DISPOSABLE").as_deref() != Ok("1")
            || !root.join(".mags-disposable").is_file()
            || !root.join(SCENE).is_file()
            || !root.join("Assets/Editor/PierLab.cs").is_file()
            || std::env::var_os("MAGS_DISABLE_STREAM").is_some()
        {
            return;
        }
        self._tasks.push(cx.spawn(async move |this, cx| {
            if let Err(err) = replay(&this, cx).await {
                eprintln!("MAGS_ALIGN_FAILED {err}");
            }
            cx.update(|app| app.quit());
        }));
    }
}

fn lab(s: &StudioApp) -> Option<&Editor> {
    let e = &s.editor;
    (s.backend.studio().is_none()
        && s.tab == Tab::Home
        && s.editor_unobstructed()
        && e.lab.as_ref()? == &e.link.as_ref()?.root
        && e.connected
        && e.modern
        && !e.busy
        && e.camera_drag.is_none()
        && e.state["activeScene"] == SCENE
        && e.state["playing"] == false
        && e.state["handleModes"]["alignToView"] == 1
        && e.navigable(e.picture.as_ref()?.stream)
        && e.picture.as_ref()?.camera_ack == Some(0))
    .then_some(e)
}

fn pose(v: &Value, aligned: bool) -> bool {
    let near = |key: &str, target: [f64; 3]| {
        target
            .into_iter()
            .enumerate()
            .all(|(i, n)| v[key][i].as_f64().is_some_and(|x| (x - n).abs() < 0.002))
    };
    v["name"] == "Pier"
        && v["scene"] == SCENE
        && v["parent"] == ""
        && v["prefab"] == false
        && near("scale", [1.25, 1., 0.85])
        && near("position", if aligned { [4., 3., -7.] } else { [0.; 3] })
        && near(
            "rotation",
            if aligned {
                [12.60438, 333.43495, 0.]
            } else {
                [0.; 3]
            },
        )
}

async fn replay(this: &gpui::WeakEntity<StudioApp>, cx: &mut gpui::AsyncApp) -> Result<()> {
    let chord =
        if cfg!(target_os = "macos") && std::env::var("MAGS_ALIGN_CMD").as_deref() == Ok("1") {
            "cmd-shift-f"
        } else {
            "ctrl-shift-f"
        };
    for (key, command) in [
        ("ctrl-1", Command::Panel(Panel::Scene)),
        ("ctrl-3", Command::Panel(Panel::Inspector)),
        (chord, Command::AlignSelection),
        ("ctrl-z", Command::Undo),
    ] {
        ensure!(
            super::super::profile::resolve(&Keystroke::parse(key).unwrap()) == Some(command),
            "Lab shortcut differs from the expected action"
        );
    }
    let start = Instant::now();
    let (id, epoch, stream) = loop {
        cx.background_executor()
            .timer(Duration::from_millis(100))
            .await;
        ensure!(
            start.elapsed() < Duration::from_secs(18),
            "Expected a clean connected North Pier lab"
        );
        if let Some(setup) = this.update(cx, |s, _| {
            let e = lab(s)?;
            if e.state["dirty"] != false || e.lab_align_revision.is_some() {
                return None;
            }
            let mut roots = e
                .rows
                .iter()
                .filter(|r| r["name"] == "Pier" && r["scene"] == SCENE && r["depth"] == 0);
            let id = roots.next()?["id"].as_str()?.to_owned();
            if !id.starts_with("GlobalObjectId_") || roots.next().is_some() {
                return None;
            }
            let epoch = e.state["epoch"].as_str()?.to_owned();
            let stream = e.picture.as_ref()?.stream;
            s.editor.object("select", json!({"id":id}));
            Some((id, epoch, stream))
        })? {
            break setup;
        }
    };
    for step in [
        "ctrl-1",
        "ctrl-3",
        "inspector",
        "ctrl-1",
        "held",
        "ime",
        "align",
        "undo",
        "finish",
    ] {
        let mut ready = None;
        for _ in 0..80 {
            cx.background_executor()
                .timer(Duration::from_millis(65))
                .await;
            ready = this.update(cx, |s, _| {
                let e = lab(s)?;
                let selected = &e.state["selection"];
                let frame = e.picture.as_ref()?;
                let revision = e.state["revision"].as_u64()?;
                if e.state["epoch"] != epoch || frame.stream != stream || selected["id"] != id
                    || !pose(selected, step == "undo") { return None; }
                match step {
                    "undo" if e.lab_align_revision != Some(revision) || e.state["dirty"] != true => return None,
                    "finish" if !e.lab_align_revision.is_some_and(|r| revision > r) => return None,
                    "undo" | "finish" => {}
                    _ if e.state["dirty"] != false || e.lab_align_revision.is_some() => return None,
                    _ => {}
                }
                if matches!(step,"align" | "held" | "ime") && e.align_request(now()).is_err() { return None; }
                if step=="undo" && e.panel!=Panel::Scene { return None; }
                if step=="inspector" && e.panel!=Panel::Inspector { return None; }
                let trace=json!({"step":step, "chord":chord, "panel":format!("{:?}",e.panel),
                    "stream":stream,"sequence":frame.seq,"revision":revision,"dirty":e.state["dirty"],
                    "position":selected["position"], "rotation":selected["rotation"],"scale":selected["scale"]});
                Some((e.windows.main?, s.focus.clone(), trace))
            })?;
            if ready.is_some() {
                break;
            }
        }
        let Some((window, pane, trace)) = ready else {
            anyhow::bail!("No verified lab pose for {step}");
        };
        cx.update_window(window, |_, w, cx| -> Result<()> {
            ensure!(
                pane.is_focused(w) && w.is_window_active(),
                "Focus changed before {step}"
            );
            println!("MAGS_ALIGN {trace}");
            match step {
                "finish" => {}
                "held" | "ime" => {
                    w.dispatch_event(
                        PlatformInput::KeyDown(KeyDownEvent {
                            keystroke: Keystroke::parse(chord).unwrap(),
                            is_held: step == "held",
                            prefer_character_input: step == "ime",
                        }),
                        cx,
                    );
                }
                _ => {
                    let key = match step {
                        "align" | "inspector" => chord,
                        "undo" => "ctrl-z",
                        _ => step,
                    };
                    w.dispatch_keystroke(Keystroke::parse(key).unwrap(), cx);
                }
            }
            Ok(())
        })??;
        cx.background_executor()
            .timer(Duration::from_millis(185))
            .await;
    }
    Ok(())
}
