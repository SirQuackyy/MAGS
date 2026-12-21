//! Exercise production Sync once controls with a private, in-memory reply source.
use super::*;
use gpui::{AppContext, MouseDownEvent, MouseMoveEvent, MouseUpEvent, PlatformInput};

impl StudioApp {
    pub(in crate::app) fn manual_fixture_git(&self) -> Option<std::path::PathBuf> {
        if !self.manual_fixture_only() {
            return None;
        }
        Some(self.editor.lab.as_ref()?.join(".git"))
    }

    pub(in crate::app) fn manual_fixture_only(&self) -> bool {
        let Some(lab) = self.editor.lab.as_ref() else {
            return false;
        };
        let Ok(token) = std::env::var("MAGS_WORKSPACE_SYNC") else {
            return false;
        };
        let marker = lab.join(".git/mags-sync-fixture");
        token.len() == 32
            && token.bytes().all(|v| v.is_ascii_hexdigit())
            && self.backend.studio().is_none()
            && !self.editor.connected
            && self.workspace_section_key() == "Sync & devices"
            && std::env::var("MAGS_CHECK_INPUT").as_deref() == Ok("workspace-sections")
            && std::env::var("MAGS_DISABLE_STREAM").as_deref() == Ok("1")
            && lab.join(".mags-disposable").is_file()
            && !lab.join("ProjectSettings").exists()
            && marker
                .symlink_metadata()
                .is_ok_and(|m| m.is_file() && m.len() == 32)
            && std::fs::read(marker).is_ok_and(|v| v == token.as_bytes())
    }
}

pub(super) async fn run(
    this: &gpui::WeakEntity<StudioApp>,
    cx: &mut gpui::AsyncApp,
    window: gpui::AnyWindowHandle,
    owner: &Arc<AtomicU8>,
    returning: bool,
) -> Result<()> {
    let peer = std::env::var("MAGS_SYNC_PEER").as_deref() == Ok("1");
    let details = std::env::var("MAGS_SYNC_DETAILS").as_deref() == Ok("1");
    let impact = std::env::var("MAGS_SYNC_IMPACT").as_deref() == Ok("1");
    let changed_bytes = std::env::var("MAGS_SYNC_IMPACT_BYTES").as_deref() == Ok("1");
    let pages=std::env::var("MAGS_SYNC_PAGES").as_deref()==Ok("1");
    ensure!(!pages || (impact && !changed_bytes),"Wrong sync page fixture");
    ensure!(!changed_bytes || impact, "Missing manual impact fixture");
    ensure!((peer as u8) + (details as u8) + (impact as u8) <= 1, "Ambiguous manual sync fixture");
    if (peer || details) && !returning {
        ensure!(
            this.update(cx, |app, _| app.lab_sync_seed_watch())?,
            "Cannot initialize the disconnected watch fixture"
        );
    }
    // Require a new paint after navigating back from another section, even if
    // the same receipt is still current.
    this.update(cx, |app, cx| {
        let _ = app.lab_sync_observation();
        cx.notify();
    })?;
    let steps: &[&str] = if returning {
        &["return"]
    } else if pages {
        &["review","risk","last","first","cancel","review","risk","move","confirm","blocked","restored"]
    } else if impact {
        &["review", "cancel", "review", "move", "confirm", "blocked", "restored"]
    } else if details {
        &["click", "repeat", "checkpoint", "inspect", "advance", "hide", "inspect-again", "show"]
    } else if peer {
        &[
            "click",
            "repeat",
            "wrong-route",
            "click",
            "repeat",
            "regression",
            "show",
        ]
    } else {
        &[
            "click",
            "repeat",
            "no-ack",
            "click",
            "not-started",
            "click",
            "conflict",
            "click",
            "restricted",
            "click",
            "confirmed",
            "show",
        ]
    };
    for step in steps.iter().copied() {
        // Only this offline transition waits on a PID-scoped capture (8 s)
        // followed by the helper's same-commit ref or same-status bytes check. Keep the usual
        // four-second bound for all other steps and non-capture runs.
        let waiting_for_preview = impact && step == "confirm"
            && std::env::var("MAGS_WORKSPACE_CAPTURE").as_deref() == Ok("1");
        let deadline = Duration::from_secs(if waiting_for_preview { 12 } else { 4 });
        let start = Instant::now();
        loop {
            cx.background_executor()
                .timer(Duration::from_millis(140))
                .await;
            ensure!(
                start.elapsed() < deadline,
                "Manual sync fixture lost focus or bounds before {step}"
            );
            let observed = cx.update_window(window, |_, w, cx| -> Result<_> {
                if !w.is_window_active() {
                    return Ok(false);
                }
                let sample = this.update(cx, |app, _| -> Result<_> {
                    ensure!(
                        app.manual_fixture_only()
                            && app.editor.windows.main == Some(window)
                            && window == w.window_handle()
                            && Arc::ptr_eq(owner, &app.editor.keys)
                            && app.editor_unobstructed()
                            && app.focus.is_focused(w)
                            && !app.editor.dock.scene_focus
                            && !app.editor.capture
                            && app.editor.drag.is_none(),
                        "Wrong Workspace input context for {step}"
                    );
                    if matches!(step, "wrong-route" | "regression")
                        && app.lab_sync_peer_reply(step).is_none()
                    {
                        return Ok(None);
                    }
                    // The outside peer owns all fixture changes. A content
                    // test keeps the exact branch through all eight steps.
                    if impact && (changed_bytes || matches!(step, "confirm" | "restored")) {
                        let branch = if !changed_bytes && step == "confirm" {
                            b"ref: refs/heads/art/other\n".as_slice()
                        } else {
                            b"ref: refs/heads/art/harbour\n".as_slice()
                        };
                        if !app.manual_fixture_git().is_some_and(|git| {
                            let same = |path: &std::path::Path, wanted: &[u8]| {
                                path.symlink_metadata().is_ok_and(|m| m.is_file() && m.len() == wanted.len() as u64)
                                    && std::fs::read(path).is_ok_and(|v| v == wanted)
                            };
                            if !same(&git.join("HEAD"), branch) { return false; }
                            if !changed_bytes { return true; }
                            let Some(root) = git.parent() else { return false; };
                            let assets = root.join("Assets");
                            let expected = if matches!(step, "confirm" | "blocked") {
                                b"morning\n"
                            } else {
                                b"evening\n"
                            };
                            assets.symlink_metadata().is_ok_and(|m| m.is_dir())
                                && same(&assets.join("Lighting.txt"), expected)
                        }) { return Ok(None); }
                    }
                    Ok(app.lab_sync_observation())
                })??;
                let Some((bounds, state)) = sample else {
                    return Ok(false);
                };
                let position = bounds.center();
                let size = w.viewport_size();
                ensure!(
                    position.x > gpui::px(0.)
                        && position.x < size.width
                        && position.y > gpui::px(0.)
                        && position.y < size.height,
                    "Clipped sync control"
                );
                let mut trace = json!({"step":step,"observed":state,
                    "mainFocus":true,"online":false,"source":"simulation"});
                if changed_bytes {
                    trace["drift"] = "working-bytes".into();
                }
                println!("MAGS_WORKSPACE_SYNC {trace}");
                if peer || impact {
                    use std::io::Write;
                    std::io::stdout().flush()?;
                }
                match step {
                    "click" | "repeat" | "inspect" | "hide" | "inspect-again" | "review" | "cancel" | "confirm" | "risk" | "last" | "first" => {
                        let button = MouseButton::Left;
                        w.dispatch_event(
                            PlatformInput::MouseMove(MouseMoveEvent {
                                position,
                                pressed_button: None,
                                modifiers: Default::default(),
                            }),
                            cx,
                        );
                        w.dispatch_event(
                            PlatformInput::MouseDown(MouseDownEvent {
                                position,
                                button,
                                click_count: 1,
                                first_mouse: false,
                                modifiers: Default::default(),
                            }),
                            cx,
                        );
                        w.dispatch_event(
                            PlatformInput::MouseUp(MouseUpEvent {
                                position,
                                button,
                                click_count: 1,
                                modifiers: Default::default(),
                            }),
                            cx,
                        );
                    }
                    "show" | "return" | "move" | "blocked" | "restored" => {}
                    "advance" => ensure!(
                        this.update(cx, |app, cx| app.lab_sync_advance_watch(cx))?,
                        "Watch moved before inspection"
                    ),
                    _ => ensure!(
                        this.update(cx, |app, cx| app.lab_sync_reply(step, cx))?,
                        "Missing manual attempt at {step}"
                    ),
                }
                if peer || details || impact {
                    // A disabled control need not invalidate itself. Require
                    // a newly visible paint before reading the peer reply.
                    this.update(cx, |_, cx| cx.notify())?;
                }
                Ok(true)
            })??;
            if observed {
                break;
            }
        }
    }
    Ok(())
}
