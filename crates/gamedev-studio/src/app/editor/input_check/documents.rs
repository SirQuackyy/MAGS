//! Window-only K12/K13 replay. This peer has no Unity project or real assets.
use super::*;
use std::path::Path;

fn disposable(root: &Path) -> bool {
    std::env::var("MAGS_DISABLE_STREAM").as_deref() == Ok("1")
        && root.canonicalize().as_deref().ok() == Some(root)
        && !root.join("ProjectSettings").exists()
        && root.join(".mags-disposable").is_file()
        && root.join(".mags-scenes-fixture").is_file()
        && studio_core::config::studio_config_dir()
            == Some(root.join("Library/Preferences/gamedev-studio"))
}

impl StudioApp {
    pub(super) fn check_scene_documents(&mut self, cx: &mut Context<Self>) {
        let Some(root) = self.editor.lab.clone() else {
            return;
        };
        if !disposable(&root) || self.backend.studio().is_some() {
            return;
        }
        self._tasks.push(cx.spawn(async move |this, cx| {
            if let Err(error) = replay(&this, cx, &root).await {
                eprintln!("MAGS_DOCUMENTS_FAILED {error}");
            }
            cx.update(|cx| cx.quit());
        }));
    }
}

fn session(app: &StudioApp, root: &Path) -> bool {
    let e = &app.editor;
    disposable(root)
        && app.backend.studio().is_none()
        && app.editor_visible()
        && app.editor_unobstructed()
        && app.tab == Tab::Home
        && e.lab.as_deref() == Some(root)
        && e.link.as_ref().is_some_and(|l| l.root == root)
        && e.version == "Scene dialogs fixture"
        && e.modern
        && e.state["epoch"] == "scene-doc-fixture"
        && e.state["playing"] == false
        && matches!(
            e.state["activeScene"].as_str(),
            Some("Assets/North Pier.unity" | "" | "Assets/Harbour.unity")
        )
        && e.picture.is_none()
        && !e.capture
        && e.drag.is_none()
        && e.camera_drag.is_none()
}

async fn replay(
    this: &gpui::WeakEntity<StudioApp>,
    cx: &mut gpui::AsyncApp,
    root: &Path,
) -> Result<()> {
    let start = Instant::now();
    let (window, pane, prompt, link) = loop {
        cx.background_executor()
            .timer(Duration::from_millis(100))
            .await;
        ensure!(
            start.elapsed() < Duration::from_secs(12),
            "no isolated fixture session"
        );
        if let Some(setup) = this.update(cx, |s, _| {
            let e = &s.editor;
            if !session(s, root) || !e.connected || e.busy {
                return None;
            }
            Some((
                e.windows.main?,
                s.focus.clone(),
                s.prompt.clone(),
                e.keys.clone(),
            ))
        })? {
            break setup;
        }
    };
    cx.update_window(window, |_, w, cx| {
        cx.activate(true);
        w.activate_window();
        w.focus(&pane, cx);
    })?;
    let active = Instant::now();
    while !cx.update_window(window, |_, w, _| w.is_window_active())? {
        ensure!(
            active.elapsed() < Duration::from_secs(5),
            "inactive display"
        );
        cx.background_executor()
            .timer(Duration::from_millis(80))
            .await;
    }

    let legacy = std::env::var("MAGS_DOCUMENTS_LEGACY").as_deref() == Ok("1");
    let mut steps = vec![
        "ctrl-1",
        "held-new",
        "ime-open",
        "focus-field",
        "field-new",
        "field-open",
        "focus-root",
        "ctrl-o",
    ];
    if legacy {
        steps.extend(["ctrl-n", "finish"]);
    } else {
        steps.extend([
            "busy-new",
            "cmd-n",
            "busy-open",
            "ctrl-n",
            "cmd-o",
            "restart",
            "lost",
        ]);
    }
    for (i, step) in steps.into_iter().enumerate() {
        let began = Instant::now();
        let mut sample = loop {
            cx.background_executor()
                .timer(Duration::from_millis(120))
                .await;
            ensure!(
                began.elapsed() < Duration::from_secs(9),
                "timeout at {step}"
            );
            let state = this.update(cx, |s,_| -> Result<Option<Value>> {
                let e = &s.editor;
                ensure!(session(s,root) && Arc::ptr_eq(&link, &e.keys)
                    && (e.state["sceneDocuments"] == 1) != legacy, "session changed at {step}");
                if e.busy != step.starts_with("busy-") || e.connected == (step == "lost") {return Ok(None);}
                Ok(Some(json!({"i":i,"step":step,"busy":e.busy,"held":e.preview_gate.is_saving(),
                    "connected":e.connected,"panel":format!("{:?}",e.panel),"scene":e.state["activeScene"],
                    "dirty":e.state["dirty"],"revision":e.state["revision"],"tree":e.tree_revision,
                    "ticket":e.state["sceneSet"],"unconfirmed":e.message.contains("unconfirmed"),
                    "cancelled":e.message.contains("cancelled"),"unsupported":e.message.contains("scene dialog support")})))
            })??;
            if let Some(sample) = state {
                break sample;
            }
        };
        cx.update_window(window, |_, w, cx| -> Result<()> {
            let field = prompt.read(cx).focus_handle();
            let text = field.is_focused(w);
            let active = w.is_window_active();
            let root_focused = pane.is_focused(w);
            sample["field"] = json!(text);
            sample["active"] = json!(active);
            if !active || text != (4..=6).contains(&i) || root_focused == text {
                // Preserve the last verified receipt and actual focus states
                // before aborting. Do not count this as a dispatched step.
                sample["root"] = json!(root_focused);
                println!("MAGS_DOCUMENTS_GUARD {sample}");
                ensure!(active, "inactive window at {step}");
                anyhow::bail!("wrong focus at {step}");
            }
            println!("MAGS_DOCUMENTS {sample}");
            let key = match step {
                "finish" | "lost" => return Ok(()),
                "focus-field" => {
                    w.focus(&field, cx);
                    return Ok(());
                }
                "focus-root" => {
                    w.focus(&pane, cx);
                    return Ok(());
                }
                "held-new" | "busy-new" | "field-new" => "ctrl-n",
                "ime-open" | "busy-open" | "field-open" | "restart" => "ctrl-o",
                _ => step,
            };
            w.dispatch_event(
                PlatformInput::KeyDown(KeyDownEvent {
                    keystroke: Keystroke::parse(key).unwrap(),
                    is_held: step == "held-new",
                    prefer_character_input: step == "ime-open",
                }),
                cx,
            );
            Ok(())
        })??;
    }
    Ok(())
}
