//! Native clicks only against an isolated in-memory peer, never a Unity project.
use super::*;
use gpui::{
    AppContext, AsyncApp, MouseDownEvent, MouseMoveEvent, MouseUpEvent, PlatformInput, WeakEntity,
};
use std::{io::Write, path::Path};

const SCENE: &str = "Assets/View Fixture.unity";
const ID: &str = "GlobalObjectId_V1-2-94f4b94b4a93e66373ce9263d38f27b4-111-0";
const TWIN: &str = "GlobalObjectId_V1-2-94f4b94b4a93e66373ce9263d38f27b4-222-0";

fn isolated(root: &Path, nonce: &str) -> bool {
    root.canonicalize().ok().as_deref() == Some(root)
        && root
            .file_name()
            .is_some_and(|n| n == "Hierarchy View Fixture")
        && nonce.len() == 32
        && nonce.bytes().all(|b| b.is_ascii_hexdigit())
        && [".mags-disposable", ".mags-hierarchy-view"]
            .iter()
            .all(|name| root.join(name).is_file() && !root.join(name).is_symlink())
        && std::fs::read_to_string(root.join(".mags-hierarchy-view"))
            .as_deref()
            .ok()
            == Some(nonce)
        && !root.join("ProjectSettings").exists()
        && !root.join(".git").exists()
        && !root.join("Assets").is_symlink()
        && root
            .join("Assets")
            .read_dir()
            .is_ok_and(|mut files| files.next().is_none())
        && root
            .join("Library/AgentBridge")
            .canonicalize()
            .ok()
            .as_ref()
            == Some(&root.join("Library/AgentBridge"))
        && std::env::var("MAGS_DISABLE_STREAM").as_deref() == Ok("1")
        && studio_core::config::studio_config_dir()
            == Some(root.join("Library/Preferences/gamedev-studio"))
}

impl StudioApp {
    pub(in crate::app::editor) fn check_hierarchy_view(&mut self, cx: &mut Context<Self>) {
        let (Some(root), Ok(nonce)) = (self.editor.lab.clone(), std::env::var("MAGS_VIEW_NONCE"))
        else {
            return;
        };
        if self.backend.studio().is_some() || !isolated(&root, &nonce) {
            return;
        }
        self._tasks.push(cx.spawn(async move |this, cx| {
            if let Err(error) = replay(&this, cx, &root, &nonce).await {
                println!("MAGS_VIEW_FAILED {error}");
            }
            cx.update(|cx| cx.quit());
        }));
    }
}

fn valid(s: &StudioApp, root: &Path, nonce: &str) -> bool {
    let e = &s.editor;
    s.backend.studio().is_none()
        && s.tab == Tab::Home
        && s.editor_unobstructed()
        && e.lab.as_deref() == Some(root)
        && isolated(root, nonce)
        && e.link
            .as_ref()
            .is_some_and(|l| l.root == root && !l.send.is_closed())
        && e.connected
        && e.modern
        && e.version == "Hierarchy view fixture"
        && e.state["fixtureNonce"] == nonce
        && e.state["epoch"] == nonce
        && e.state["selection"]["id"] == ID
        && e.state["activeScene"] == SCENE
        && e.state["dirty"] == false
        && e.rows.len() == 2
        && e.rows[0]["id"] == ID
        && e.rows[1]["id"] == TWIN
        && e.rows
            .iter()
            .all(|r| r["name"] == "Pier Lantern" && r["scene"] == SCENE)
        && e.drag.is_none()
        && !e.capture
        && e.picture.is_none()
}

async fn wait(cx: &AsyncApp, ms: u64) {
    cx.background_executor()
        .timer(Duration::from_millis(ms))
        .await;
}

async fn replay(
    this: &WeakEntity<StudioApp>,
    cx: &mut AsyncApp,
    root: &Path,
    nonce: &str,
) -> Result<()> {
    let hold = std::env::var("MAGS_VIEW_HOLD_MS")?.parse::<u64>()?;
    ensure!(hold <= 3500);
    let start = Instant::now();
    let (window, pane, channel, owner) = loop {
        wait(cx, 100).await;
        ensure!(
            start.elapsed() < Duration::from_secs(15),
            "No focused synthetic Hierarchy"
        );
        if let Some(v) = this.update(cx, |s, _| {
            let e = &s.editor;
            if !valid(s, root, nonce) || e.busy || e.state["revision"] != 1 {
                return None;
            }
            Some((
                e.windows.main?,
                s.focus.clone(),
                e.link.as_ref()?.send.downgrade(),
                e.keys.clone(),
            ))
        })? {
            if cx.update_window(v.0, |_, w, cx| {
                w.is_window_active() && cx.active_window() == Some(v.0) && v.1.is_focused(w)
            })? {
                break v;
            }
        }
    };
    // The final synthetic receipt claims success with unchanged flags.
    // The UI must report uncertainty and must never retry it.
    for (i, (step, field, hidden, blocked, notice)) in [
        ("hide", "hidden", false, false, ""),
        (
            "block",
            "pickingDisabled",
            true,
            false,
            "Hidden in Unity Scene · Use Show to restore",
        ),
        (
            "show",
            "hidden",
            true,
            true,
            "Scene picking disabled · Use Allow picks to restore",
        ),
        (
            "allow",
            "pickingDisabled",
            false,
            true,
            "Shown in Unity Scene",
        ),
        (
            "contradiction",
            "hidden",
            false,
            false,
            "Scene picking enabled",
        ),
        ("unconfirmed", "", false, false, UNCONFIRMED),
    ]
    .into_iter()
    .enumerate()
    {
        let start = Instant::now();
        let (row, hit) = loop {
            ensure!(
                start.elapsed() < Duration::from_secs(5),
                "No fresh paint for {step}"
            );
            this.update(cx, |s, cx| {
                s.editor.lab_targets.borrow_mut().clear();
                cx.notify();
            })?;
            wait(cx, 145).await;
            let ready=this.update(cx,|s,_|->Result<Option<_>>{
                let e=&s.editor;
                ensure!(valid(s,root,nonce) && e.windows.main==Some(window) && Arc::ptr_eq(&owner,&e.keys) &&
                    channel.upgrade().is_some_and(|tx|e.link.as_ref().is_some_and(|l|tx.same_channel(&l.send))),"Hierarchy owner changed before {step}");
                if e.busy { return Ok(None); }
                let view=&e.state[OP];
                ensure!(e.state["revision"] == i+1 && view["generation"] == i+11 &&
                         view["hidden"]==hidden && view["pickingDisabled"]==blocked &&
                         request(e,"hidden").is_some() && request(e,"pickingDisabled").is_some(),
                         "Unexpected flags or revision at {step}");
                ensure!(i==0 || (e.panel==Panel::Hierarchy && e.message==notice),"Wrong notice or panel at {step}: {}",e.message);
                let hits=e.lab_targets.borrow();
                if !hits.contains_key("hidden") || !hits.contains_key("pickingDisabled") {return Ok(None);}
                let hit=hits.get(field).copied();
                ensure!(hit.is_some() == !field.is_empty());
                Ok(Some((json!({"step":step,"revision":e.state["revision"],"view":view,"dirty":e.state["dirty"],
                    "selection":e.state["selection"]["id"],"click":field,"notice":if i==0 {""} else {e.message.as_str()}}),hit)))
            })??;
            if let Some(ready) = ready {
                break ready;
            }
        };
        cx.update_window(window, |_, w, cx| -> Result<()> {
            let active = |w: &Window, cx: &gpui::App| {
                w.is_window_active() && cx.active_window() == Some(window)
            };
            ensure!(
                active(w, cx)
                    && pane.is_focused(w)
                    && w.pending_input().is_none()
                    && !w.modifiers().modified(),
                "Lost active Hierarchy before {step}"
            );
            println!("MAGS_VIEW {row}");
            std::io::stdout().flush()?;
            if let Some(hit) = hit {
                let size = w.viewport_size();
                let position = hit.center();
                ensure!(
                    hit.size.height >= px(8.)
                        && hit.size.width >= px(12.)
                        && position.x > px(1.)
                        && position.y > px(1.)
                        && position.x < size.width
                        && position.y < size.height
                );
                w.dispatch_event(
                    PlatformInput::MouseMove(MouseMoveEvent {
                        position,
                        pressed_button: None,
                        modifiers: Default::default(),
                    }),
                    cx,
                );
                ensure!(active(w, cx));
                w.dispatch_event(
                    PlatformInput::MouseDown(MouseDownEvent {
                        button: MouseButton::Left,
                        position,
                        click_count: 1,
                        modifiers: Default::default(),
                        first_mouse: false,
                    }),
                    cx,
                );
                ensure!(active(w, cx));
                w.dispatch_event(
                    PlatformInput::MouseUp(MouseUpEvent {
                        button: MouseButton::Left,
                        position,
                        click_count: 1,
                        modifiers: Default::default(),
                    }),
                    cx,
                );
                ensure!(active(w, cx));
            }
            Ok(())
        })??;
        if step == "block" && hold > 0 {
            wait(cx, hold).await;
        }
    }
    wait(cx, 600).await;
    this.update(cx, |s, _| -> Result<()> {
        let e = &s.editor;
        ensure!(
            valid(s, root, nonce)
                && !e.busy
                && e.message == UNCONFIRMED
                && e.state["revision"] == 6
                && e.state[OP]["hidden"] == false
                && e.state[OP]["pickingDisabled"] == false,
            "Unexpected retry or state loss"
        );
        Ok(())
    })??;
    println!("MAGS_VIEW_DONE");
    Ok(())
}
