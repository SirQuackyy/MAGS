//! One authenticated North Pier lab. Only selection and the hidden camera change.
//! Every input is sent once, then the driver waits for the actual bridge state.
use super::*;
use crate::app::palette::Cmd;
use gpui::EntityInputHandler;

const SCENE: &str = "Assets/North Pier.unity";

impl StudioApp {
    pub(super) fn check_follow(&mut self, cx: &mut Context<Self>) {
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
                eprintln!("MAGS_FOLLOW_FAILED {err}");
            }
            cx.update(|app| app.quit());
        }));
    }
}

fn twins(e: &Editor) -> Option<[String; 2]> {
    if !e.connected
        || !e.modern
        || e.busy
        || e.drag.is_some()
        || e.capture
        || e.state["activeScene"] != SCENE
        || e.state["dirty"] != false
        || e.state["playing"] != false
        || e.lab.as_ref()? != &e.link.as_ref()?.root
        || !e.navigable(e.picture.as_ref()?.stream)
    {
        return None;
    }
    let ids = e
        .rows
        .iter()
        .filter(|r| r["name"] == "Pier Lantern" && r["scene"] == SCENE && r["prefab"] == true)
        .filter_map(|r| {
            r["id"]
                .as_str()
                .filter(|id| id.starts_with("GlobalObjectId_"))
                .map(str::to_owned)
        })
        .collect::<Vec<_>>();
    (ids.len() == 2 && ids[0] != ids[1]).then(|| [ids[0].clone(), ids[1].clone()])
}

fn menu(cx: &gpui::App) -> Option<Box<dyn gpui::Action>> {
    cx.get_menus()?
        .into_iter()
        .flat_map(|m| m.items)
        .find_map(|item| {
            let gpui::OwnedMenuItem::Action {
                name,
                action,
                disabled: false,
                ..
            } = item
            else {
                return None;
            };
            let command = action.as_any().downcast_ref::<shortcuts::EditorAction>()?.0;
            (command == Command::Follow && name == shortcuts::label(command)).then_some(action)
        })
}

async fn replay(this: &gpui::WeakEntity<StudioApp>, cx: &mut gpui::AsyncApp) -> Result<()> {
    let start = Instant::now();
    let (ids, session, epoch) = loop {
        cx.background_executor()
            .timer(Duration::from_millis(120))
            .await;
        ensure!(
            start.elapsed() < Duration::from_secs(18),
            "Expected two saved lanterns and a compatible live camera"
        );
        if let Some(setup) = this.update(cx, |s, _| {
            if s.backend.studio().is_some() {
                return None;
            }
            let e = &mut s.editor;
            let ids = twins(e)?;
            let session = e.state["cameraFollow"]["session"].as_str()?.to_owned();
            let epoch = e.state["epoch"].as_str()?.to_owned();
            e.object("select", json!({"id":ids[0]}));
            Some((ids, session, epoch))
        })? {
            break setup;
        }
    };
    // Each bool is the required state *before* this action.
    for (step, locked) in [
        ("ctrl-1", false),
        ("follow", false),
        ("held", true),
        ("ctrl-3", true),
        ("inspector", true),
        ("ctrl-1", true),
        ("prompt", true),
        ("composer", true),
        ("pane", true),
        ("unlock", true),
        ("menu", false),
        ("f", true),
        ("ctrl-k", false),
        ("query", false),
        ("enter", false),
        ("reset", true),
        ("again", false),
        ("other", true),
        ("finish", false),
    ] {
        let mut ready = None;
        for _ in 0..100 {
            cx.background_executor()
                .timer(Duration::from_millis(80))
                .await;
            ready = this.update(cx, |s, cx| {
                let e = &s.editor;
                let index = usize::from(step == "finish");
                if s.backend.studio().is_some()
                    || s.tab != Tab::Home
                    || twins(e)? != ids
                    || e.follow_state() != Some(locked)
                    || e.state["cameraFollow"]["session"] != session
                    || e.state["epoch"] != epoch
                    || e.state["selection"]["id"] != ids[index]
                    || (step == "enter" && !s.palette_matches(cx).first()
                        .is_some_and(|hit| hit.item.cmd == Cmd::Editor(Command::Follow)))
                {
                    return None;
                }
                let frame = e.picture.as_ref()?;
                let trace = json!({
                    "step":step, "locked":e.follow_state(), "panel":format!("{:?}",e.panel),
                    "twin":index, "seq":frame.seq, "stream":frame.stream,
                    "ack":frame.camera_ack, "revision":e.state["revision"], "dirty":e.state["dirty"],
                });
                Some((e.windows.main?, s.focus.clone(), s.prompt.clone(), s.palette_input.clone(), trace))
            })?;
            if ready.is_some() {
                break;
            }
        }
        let Some((handle, pane, prompt, search, mut trace)) = ready else {
            anyhow::bail!("Unconfirmed step {step}");
        };
        cx.update_window(handle, |_, w, cx| -> Result<()> {
            let field = prompt.read(cx).focus_handle().is_focused(w);
            let palette = search.read(cx).focus_handle().is_focused(w);
            trace["composer"] = json!(field);
            trace["query"] = json!(palette);
            trace["pane"] = json!(pane.is_focused(w));
            println!("MAGS_FOLLOW {trace}");
            match step {
                "prompt" => w.focus(&prompt.read(cx).focus_handle(), cx),
                "pane" => w.focus(&pane, cx),
                "menu" => w.dispatch_action(
                    menu(cx).ok_or_else(|| anyhow::anyhow!("Follow menu absent"))?,
                    cx,
                ),
                "query" => {
                    ensure!(palette);
                    search.update(cx, |q, cx| {
                        q.replace_text_in_range(None, "Follow selection in Scene", w, cx)
                    });
                }
                "other" | "reset" | "finish" => {}
                "follow" | "unlock" | "again" | "held" | "inspector" | "composer" => {
                    ensure!(field == (step == "composer"));
                    w.dispatch_event(
                        PlatformInput::KeyDown(KeyDownEvent {
                            keystroke: Keystroke::parse("shift-f").unwrap(),
                            is_held: step == "held",
                            prefer_character_input: false,
                        }),
                        cx,
                    );
                }
                _ => {
                    w.dispatch_keystroke(Keystroke::parse(step).unwrap(), cx);
                }
            }
            Ok(())
        })??;
        if matches!(step, "other" | "reset") {
            this.update(cx, |s, _| -> Result<()> {
                let e = &mut s.editor;
                ensure!(twins(e).as_ref() == Some(&ids) && e.follow_state() == Some(true));
                if step == "other" {
                    e.object("select", json!({"id":ids[1]}))
                } else {
                    e.reset_camera()
                }
                Ok(())
            })??;
        }
        cx.background_executor()
            .timer(Duration::from_millis(240))
            .await;
    }
    Ok(())
}
