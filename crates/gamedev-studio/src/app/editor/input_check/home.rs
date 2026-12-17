//! Native, window-local context pin and Projects replay. Accept only the
//! offline peer with one disposable file. Never log the draft or Console.
use super::*;
use gpui::{AsyncApp, Div, EntityInputHandler, Stateful, WeakEntity};
use std::{io::Write, path::Path};
use studio_core::golden::sha256_hex;

const SCENE: &str = "Assets/Fixture.unity";
const ID: &str = "GlobalObjectId_V1-2-0123456789abcdef0123456789abcdef-671-0";
const ASSET: &str = "Assets/PierWalk.cs";
const GUID: &str = "76c39d89a86a74f5096e3a6f7ecd97fa";
const SEED: &str = "Review the lantern.";
const EPOCH: &str = "home-offline";
const ORIGINAL: &str = "1566e33679f1e478948204698257601265ab79b26aeb242ce482d02e86b94c14";
const REPLACED: &str = "2addc6e4ae6ba23431ebc95fd152482638977b30f970888c1bc2c680b199644f";

fn isolated(root: &Path, nonce: &str) -> bool {
    root.canonicalize().ok().as_deref() == Some(root)
        && root
            .file_name()
            .is_some_and(|name| name == "Home Pin Fixture")
        && nonce.len() == 32
        && nonce.bytes().all(|b| b.is_ascii_hexdigit())
        && [
            ".mags-disposable",
            ".mags-home-fixture",
            "Assets/PierWalk.cs",
            "Assets/PierWalk.cs.meta",
            "Library/AgentBridge",
            "ProjectSettings/ProjectVersion.txt",
        ]
        .iter()
        .all(|name| {
            let path = root.join(name);
            path.canonicalize().ok().as_ref() == Some(&path)
        })
        && std::fs::read_to_string(root.join(".mags-home-fixture"))
            .ok()
            .as_deref()
            == Some(nonce)
        && root
            .join(".mags-disposable")
            .metadata()
            .is_ok_and(|m| m.is_file() && m.len() == 0)
        && root.join("Assets").read_dir().is_ok_and(|d| d.count() == 2)
        && root
            .join(ASSET)
            .metadata()
            .is_ok_and(|m| m.is_file() && m.len() == 1711)
        && root
            .join("Assets/PierWalk.cs.meta")
            .metadata()
            .is_ok_and(|m| m.is_file() && m.len() == 59)
        && root.join("ProjectSettings").read_dir().is_ok_and(|d| d.count() == 1)
        && root.join("ProjectSettings/ProjectVersion.txt").metadata()
            .is_ok_and(|m| m.is_file() && m.len() == 34)
        && std::fs::read(root.join("ProjectSettings/ProjectVersion.txt")).is_ok_and(|v| v == b"m_EditorVersion: Home pin fixture\n")
        && !root.join("Packages").exists()
        && !root.join(".git").exists()
        && std::env::var("MAGS_DISABLE_STREAM").as_deref() == Ok("1")
        && studio_core::config::studio_config_dir()
            == Some(root.join("Library/Preferences/gamedev-studio"))
}

impl StudioApp {
    pub(in crate::app) fn home_lab_target(
        name: &'static str,
        view: Stateful<Div>,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let mode = std::env::var("MAGS_CHECK_INPUT");
        if mode.as_deref() != Ok("context-pins")
            && !(mode.as_deref() == Ok("asset-move-offline")
                && std::env::var("MAGS_MOVE_PIVOT").as_deref() == Ok("1"))
            && !(mode.as_deref() == Ok("thread-switch")
                && std::env::var("MAGS_PROJECTS_CHECK").as_deref() == Ok("1")) {
            return view;
        }
        let owner = cx.weak_entity();
        view.relative().child(
            gpui::canvas(
                |_, _, _| {},
                move |bounds, _, w, cx| {
                    if bounds.size.width > px(4.)
                        && bounds.size.height > px(4.)
                        && w.content_mask().bounds.contains(&bounds.center())
                    {
                        if let Some(app) = owner.upgrade() {
                            app.read(cx)
                                .editor
                                .lab_targets
                                .borrow_mut()
                                .insert(name, bounds);
                        }
                    }
                },
            )
            .absolute()
            .top_0()
            .left_0()
            .size_full(),
        )
    }

    pub(super) fn check_home_pins(&mut self, cx: &mut Context<Self>) {
        let (Some(root), Ok(nonce)) = (self.editor.lab.clone(), std::env::var("MAGS_HOME_NONCE"))
        else {
            return;
        };
        if !self.home_lab_empty() || !isolated(&root, &nonce) {
            return;
        }
        self._tasks.push(cx.spawn(async move |this, cx| {
            if let Err(err) = run(&this, cx, &root, &nonce).await {
                eprintln!("MAGS_HOME_FAILED {err}");
            }
            cx.update(|cx| cx.quit());
        }));
    }
}

fn session(s: &StudioApp, root: &Path, nonce: &str) -> bool {
    let e = &s.editor;
    s.home_lab_empty()
        && s.editor_visible()
        && s.editor_unobstructed()
        && isolated(root, nonce)
        && e.lab.as_deref() == Some(root)
        && e.version == "Home pin fixture"
        && e.link
            .as_ref()
            .is_some_and(|l| l.root == root && !l.send.is_closed())
        && e.peer.as_ref().is_some_and(|p| {
            p.project == root
                && p.epoch.as_deref() == Some(EPOCH)
                && p.pid > 0
                && std::env::var("MAGS_HOME_PID").ok() == Some(p.pid.to_string())
        })
        && e.connected
        && e.modern
        && e.state["epoch"] == EPOCH
        && e.state["fixtureNonce"] == nonce
        && e.state["activeScene"] == SCENE
        && e.state["selection"]["scene"] == SCENE
        && e.state["selection"]["id"] == ID
        && e.state["revision"] == 21
        && e.tree_revision == 4
        && e.state["treeRevision"] == 4
        && e.state["assetRevision"] == 7
        && e.state["playing"] == false
        && e.state["dirty"] == false
        && !e.capture
        && e.drag.is_none()
        && e.camera_drag.is_none()
        && e.picture.is_none()
        && e.files.len() == 1
        && e.files[0] == Path::new(ASSET)
}

// The workspace enables serde_json's preserve_order. Scene pins append an
// optional object last, while a verifier may construct it earlier. Compare
// exact JSON values and require a compact round trip for every original line
// so duplicate keys, extraneous text and empty lines still fail.
fn matches_draft(text: &str, expected: &[Value]) -> bool {
    let mut lines = text.split('\n');
    lines.next() == Some(SEED)
        && expected.iter().all(|wanted| {
            let Some(raw) = lines
                .next()
                .and_then(|s| s.strip_prefix("MAGS snapshot · "))
            else {
                return false;
            };
            serde_json::from_str::<Value>(raw)
                .is_ok_and(|observed| observed == *wanted && observed.to_string() == raw)
        })
        && lines.next().is_none()
}

async fn wait(cx: &AsyncApp, ms: u64) {
    cx.background_executor()
        .timer(Duration::from_millis(ms))
        .await;
}

async fn run(
    this: &WeakEntity<StudioApp>,
    cx: &mut AsyncApp,
    root: &Path,
    nonce: &str,
) -> Result<()> {
    let hold = std::env::var("MAGS_HOME_HOLD_MS")?.parse::<u64>()?;
    ensure!(hold <= 3500);
    let start = Instant::now();
    let (window, pane, prompt, channel) = loop {
        wait(cx, 100).await;
        ensure!(
            start.elapsed() < Duration::from_secs(15),
            "No isolated project or session"
        );
        if let Some(setup) = this.update(cx, |s, _| {
            let e = &s.editor;
            if !session(s, root, nonce) || e.busy || s.tab != Tab::Home {
                return None;
            }
            Some((
                e.windows.main?,
                s.focus.clone(),
                s.prompt.clone(),
                e.link.as_ref()?.send.downgrade(),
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
    let start = Instant::now();
    while !cx.update_window(window, |_, w, cx| {
        w.is_window_active() && cx.active_window() == Some(window)
    })? {
        ensure!(start.elapsed() < Duration::from_secs(5), "Inactive fixture");
        wait(cx, 100).await;
    }
    // Each observation precedes its single input and checks the previous result.
    for (i, (step, target, count, field)) in [
        ("seed", None, 0, false),
        ("wrong-focus", None, 0, true),
        ("scene", Some("pin-draft-scene"), 0, true),
        ("duplicate", Some("pin-draft-scene"), 1, true),
        ("undo-scene", None, 1, true),
        ("redo-scene", None, 0, true),
        ("no-asset", Some("pin-draft-asset"), 1, true),
        ("choose", Some("home-asset"), 1, true),
        ("asset", Some("pin-draft-asset"), 1, false),
        ("undo-asset", None, 2, true),
        ("replace", None, 1, true),
        ("stale", Some("pin-draft-asset"), 1, true),
        ("redo-asset", None, 1, true),
        ("no-log", Some("pin-draft-check"), 2, true),
        ("console", Some("console"), 2, true),
        ("log", Some("pin-draft-check"), 2, false),
        ("undo-log", None, 3, true),
        ("redo-log", None, 2, true),
        ("project", Some("project"), 3, true),
        ("projects", Some("editor-home"), 3, false),
        ("return", Some("resume-scene"), 3, false),
        ("finish", None, 3, false),
    ]
    .into_iter()
    .enumerate()
    {
        let start = Instant::now();
        let (hit, mut row) = loop {
            ensure!(
                start.elapsed() < Duration::from_secs(6),
                "No fresh paint or reply at {step}"
            );
            this.update(cx, |s, cx| {
                s.editor.lab_targets.borrow_mut().clear();
                cx.notify();
            })?;
            wait(cx, 180).await;
            let ready=this.update(cx,|s,cx|->Result<Option<_>>{
                let e=&s.editor;
                ensure!(session(s,root,nonce) && e.windows.main==Some(window) && s.prompt==prompt
                    && channel.upgrade().is_some_and(|tx|e.link.as_ref().is_some_and(|l|tx.same_channel(&l.send))),
                    "Session or draft owner changed before {step}");
                if e.busy {return Ok(None)}
                let section=s.workspace_section_key();
                ensure!(if step=="return" {s.tab==Tab::Workspace && section=="Projects"}
                    else {s.tab==Tab::Home && section.is_empty()}, "Unexpected page before {step}");
                ensure!(if (15..=18).contains(&i) {e.lower==Panel::Console && e.console.len()==2}
                    else {e.lower==Panel::Project && (i>18 || e.console.is_empty())},"Unexpected lower panel before {step}");
                if step=="finish" {ensure!(e.panel==Panel::Scene,"Scene did not resume");}
                let stamp=sha256_hex(&std::fs::read(root.join("Assets/PierWalk.cs.meta"))?);
                if step=="stale" && stamp==ORIGINAL {return Ok(None)}
                ensure!(stamp==if i<11 {ORIGINAL}else{REPLACED},"Unexpected metadata at {step}");
                if step=="asset" && e.project.draft_asset(root,EPOCH,7)!=Some((Path::new(ASSET),GUID)) {return Ok(None)}
                if step=="stale" {
                    ensure!(e.project.shown_asset()==Some((Path::new(ASSET),GUID))
                        && e.project.draft_asset(root,EPOCH,7).is_none(),"Replaced import identity accepted");
                }
                let refused=match step {
                    "choose"|"redo-asset"=>Some("Preview one imported asset"),
                    "console"=>Some("Open Console and refresh"),
                    "undo-scene"=>Some("Start a request first"),
                    _=>None,
                };
                if let Some(prefix)=refused {ensure!(e.message.starts_with(prefix),"Missing refusal before {step}");}
                let mut expected=vec![json!({"scene":SCENE,"object":ID,"revision":21,"tree":4}),
                    json!({"asset":ASSET,"guid":GUID,"importRevision":7})];
                if count==3 {
                    expected.push(e.shown_reference(Command::PinDiagnostics).ok_or_else(||anyhow::anyhow!("Missing Console sample"))?);
                }
                expected.truncate(count);
                let draft=&prompt.read(cx).text;
                ensure!(if i==0 {draft.is_empty()} else {matches_draft(draft, &expected)},
                    "Unexpected draft contents before {step}");
                let hit=if let Some(name)=target {
                    let Some(bounds)=e.lab_targets.borrow().get(name).copied() else {return Ok(None)};
                    Some(bounds.center())
                } else {None};
                Ok(Some((hit,json!({"i":i,"step":step,"target":target,"section":section,
                    "pins":expected,"refused":refused.is_some(),"projects":0,"stale":stamp==REPLACED}))))
            })??;
            if let Some(ready) = ready {
                break ready;
            }
        };
        cx.update_window(window, |_, w, cx| -> Result<()> {
            let input = prompt.read(cx).focus_handle();
            ensure!(
                w.is_window_active()
                    && cx.active_window() == Some(window)
                    && input.is_focused(w) == field
                    && pane.is_focused(w) != field
                    && !prompt.read(cx).composition_pending()
                    && w.pending_input().is_none()
                    && !w.modifiers().modified(),
                "Unexpected focus before {step}"
            );
            row["focus"] = json!(if field { "prompt" } else { "pane" });
            println!("MAGS_HOME {row}");
            std::io::stdout().flush()?;
            if let Some(position) = hit {
                let size = w.viewport_size();
                ensure!(
                    position.x > px(0.)
                        && position.y > px(0.)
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
                w.dispatch_event(
                    PlatformInput::MouseUp(MouseUpEvent {
                        button: MouseButton::Left,
                        position,
                        click_count: 1,
                        modifiers: Default::default(),
                    }),
                    cx,
                );
            } else {
                match step {
                    "seed" => {
                        w.focus(&input, cx);
                        prompt.update(cx, |f, cx| f.replace_text_in_range(None, SEED, w, cx));
                    }
                    "wrong-focus" => {
                        w.dispatch_action(Box::new(shortcuts::EditorAction(Command::PinScene)), cx)
                    }
                    "replace" | "finish" => {}
                    _ => {
                        let key = if step.starts_with("undo-") {
                            "ctrl-z"
                        } else {
                            "ctrl-shift-z"
                        };
                        w.dispatch_keystroke(Keystroke::parse(key).unwrap(), cx);
                    }
                }
            }
            Ok(())
        })??;
        if hold > 0 && matches!(step, "projects" | "return") {
            wait(cx, hold).await;
        }
    }
    println!("MAGS_HOME_DONE");
    Ok(())
}

#[test]
fn snapshot_wire_requires_exact_fields_but_accepts_scene_object_appended_last() {
    let expected = [json!({"scene":SCENE, "object":ID, "revision":21, "tree":4})];
    let mut product = json!({"scene":SCENE, "revision":21, "tree":4});
    product["object"] = json!(ID);
    let text = format!("{SEED}\nMAGS snapshot · {product}");
    assert!(matches_draft(&text, &expected));
    assert!(matches_draft(SEED, &[]));
    for extra in ["\n", " ", "\nextra", "\nMAGS snapshot · {}"] {
        assert!(!matches_draft(&format!("{text}{extra}"), &expected));
    }
    assert!(!matches_draft(&text.replace("21", "22"), &expected));
    for member in [r#""tree":4,"#, r#""message":"private","#] {
        assert!(!matches_draft(
            &text.replace('{', &format!("{{{member}")),
            &expected
        ));
    }
}
