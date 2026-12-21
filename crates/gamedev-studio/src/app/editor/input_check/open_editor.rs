//! K68 sends GPUI events to this lab window only. The normal command owns
//! activation and confirmation; the replay has no direct access to either.
use super::*;
use std::path::Path;

const SCENE: &str = "Assets/North Pier.unity";

fn disposable(root: &Path) -> bool {
    std::env::var("MAGS_DISABLE_STREAM").as_deref() == Ok("1")
        && root.canonicalize().as_deref().ok() == Some(root)
        && [".mags-disposable", SCENE, "Assets/Editor/PierLab.cs"]
            .iter()
            .all(|f| root.join(f).is_file())
}

fn pid_allowed(pid: u32) -> bool {
    pid > 0
        && pid <= i32::MAX as u32
        && std::env::var("MAGS_FOCUS_PID").ok() == Some(pid.to_string())
}

impl StudioApp {
    pub(super) fn check_open_editor(&mut self, cx: &mut Context<Self>) {
        let Some(root) = self.editor.lab.clone() else {
            return;
        };
        if self.backend.studio().is_some() || !disposable(&root) {
            eprintln!("MAGS_OPEN_UNITY_FAILED North Pier lab required with streaming disabled");
            return;
        }
        self._tasks.push(cx.spawn(async move |this, cx| {
            if let Err(err) = replay(&this, cx, &root).await {
                eprintln!("MAGS_OPEN_UNITY_FAILED {err}");
            }
            cx.update(|cx| cx.quit());
        }));
    }
}

fn ready(s: &StudioApp, root: &Path) -> bool {
    let e = &s.editor;
    s.backend.studio().is_none()
        && s.editor_visible()
        && s.editor_unobstructed()
        && s.tab == Tab::Home
        && e.lab.as_deref() == Some(root)
        && e.link.as_ref().is_some_and(|link| link.root == root)
        && e.connected
        && e.modern
        && !e.busy
        && !e.capture
        && e.drag.is_none()
        && e.camera_drag.is_none()
        && e.picture.is_none()
        && e.state["activeScene"] == SCENE
        && e.state["playing"] == false
        && e.state["dirty"] == false
}

async fn replay(
    this: &gpui::WeakEntity<StudioApp>,
    cx: &mut gpui::AsyncApp,
    root: &Path,
) -> Result<()> {
    let start = Instant::now();
    let (window, pane, prompt, owner, backend) = loop {
        cx.background_executor()
            .timer(Duration::from_millis(100))
            .await;
        ensure!(
            start.elapsed() < Duration::from_secs(15),
            "no clean North Pier session"
        );
        if let Some(setup) = this.update(cx, |s, _| {
            if !ready(s, root) {
                return None;
            }
            Some((
                s.editor.windows.main?,
                s.focus.clone(),
                s.prompt.clone(),
                s.editor.keys.clone(),
                s.backend.clone(),
            ))
        })? {
            break setup;
        }
    };
    // Authenticate the heartbeat with a read-only live ping, independent of the
    // UI's previous snapshot. Never start a player, camera or fallback Editor.
    let lab = root.to_owned();
    let session = backend
        .rt
        .spawn(async move {
            let heartbeat = studio_core::unity::UnityBridge::new(lab.clone(), None).heartbeat()?;
            if !disposable(&lab) || !pid_allowed(heartbeat.pid) {
                return None;
            }
            EditorSession::attach(&lab)
                .await
                .ok()
                .filter(|s| s.pid == heartbeat.pid)
        })
        .await?
        .ok_or_else(|| anyhow::anyhow!("unverified lab PID or ping"))?;
    let inspect = |s: &StudioApp| -> Result<_> {
        let e = &s.editor;
        ensure!(
            disposable(root)
                && ready(s, root)
                && Arc::ptr_eq(&e.keys, &owner)
                && e.windows.main == Some(window)
                && session.version == e.version
                && session
                    .epoch
                    .as_deref()
                    .is_some_and(|id| !id.is_empty() && e.state["epoch"] == id)
                && pid_allowed(session.pid)
                && session.validate().is_ok_and(|h| !h.is_playing),
            "North Pier session changed"
        );
        Ok((
            e.unity_focus_requests,
            e.opening_unity,
            e.message == "Unity is active",
        ))
    };
    ensure!(
        this.update(cx, |s, _| inspect(s))?? == (0, false, false),
        "prior request"
    );
    // Start in MAGS, and never take focus back once delivery has begun.
    cx.update_window(window, |_, w, cx| {
        cx.activate(true);
        w.activate_window();
        w.focus(&prompt.read(cx).focus_handle(), cx);
    })?;
    let start = Instant::now();
    while !cx.update_window(window, |_, w, _| w.is_window_active())? {
        ensure!(
            start.elapsed() < Duration::from_secs(4),
            "MAGS did not become active"
        );
        cx.background_executor()
            .timer(Duration::from_millis(80))
            .await;
    }
    for step in ["composer", "held", "press", "duplicate"] {
        if step == "held" {
            cx.update_window(window, |_, w, cx| w.focus(&pane, cx))?;
        }
        // No yield between the accepted press and duplicate. The second
        // discrete press must be rejected while activation is still pending.
        let duplicate = step == "duplicate";
        if !duplicate {
            cx.background_executor()
                .timer(Duration::from_millis(200))
                .await;
        }
        let before = this.update(cx, |s, _| inspect(s))??;
        ensure!(
            before == (usize::from(duplicate), duplicate, false),
            "unexpected state before {step}"
        );
        cx.update_window(window, |_, w, cx| -> Result<()> {
            let composer = prompt.read(cx).focus_handle().is_focused(w);
            ensure!(
                w.is_window_active()
                    && composer == (step == "composer")
                    && pane.is_focused(w) != composer,
                "wrong focus at {step}"
            );
            let held = step == "held";
            println!(
                "MAGS_OPEN_UNITY_INPUT {}",
                json!({"step":step,"composer":composer,"held":held,
                "requests":before.0,"opening":before.1})
            );
            w.dispatch_event(
                PlatformInput::KeyDown(KeyDownEvent {
                    keystroke: Keystroke::parse("cmd-shift-u").unwrap(),
                    is_held: held,
                    prefer_character_input: false,
                }),
                cx,
            );
            Ok(())
        })??;
        let after = this.update(cx, |s, _| inspect(s))??;
        let accepted = matches!(step, "press" | "duplicate");
        println!(
            "MAGS_OPEN_UNITY_RESULT {}",
            json!({"step":step,"requests":after.0,"opening":after.1})
        );
        ensure!(
            after == (usize::from(accepted), accepted, false),
            "unexpected request count or state at {step}"
        );
    }
    let start = Instant::now();
    loop {
        cx.background_executor()
            .timer(Duration::from_millis(100))
            .await;
        let (requests, opening, confirmed) = this.update(cx, |s, _| inspect(s))??;
        ensure!(requests == 1, "duplicate activation");
        if !opening {
            ensure!(confirmed, "Unity foreground unconfirmed");
            if !cx.update_window(window, |_, w, _| w.is_window_active())? {
                println!(
                    "MAGS_OPEN_UNITY_DONE {}",
                    json!({"requests":requests,"confirmed":true,
                    "magsActive":false,"sameSession":true})
                );
                return Ok(());
            }
        }
        ensure!(
            start.elapsed() < Duration::from_secs(12),
            "foreground transition timed out"
        );
    }
}
