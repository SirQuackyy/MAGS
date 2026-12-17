//! Guard evidence only. Zero displacement, no object commit and no Undo.
//! Exercise a real begin token delivered by the exact attached North Pier lab.
use super::*;
use std::path::Path;
use studio_core::review::sha256_file;

mod geometry;
mod increment;

const SCENE: &str = "Assets/North Pier.unity";

pub(in crate::app::editor) fn allowed(op: &Operation) -> bool {
    matches!(op, Operation::Objects(args) if matches!(args["action"].as_str(),
        Some("select" | "begin" | "cancel" | "snapshot")))
}

pub(in crate::app::editor) fn allowed_for_lab(op: &Operation) -> bool {
    if std::env::var("MAGS_SNAP_GEOMETRY").as_deref() == Ok("1") {
        geometry::allowed(op)
    } else {
        allowed(op)
    }
}

fn fixture(root: &Path) -> Result<[String; 2]> {
    ensure!(
        root.canonicalize().ok().as_deref() == Some(root),
        "noncanonical lab"
    );
    let meta = "Assets/North Pier.unity.meta";
    for item in [".mags-disposable", "Assets/Editor/PierLab.cs", SCENE, meta] {
        let file = root.join(item);
        ensure!(
            file.canonicalize().ok().as_ref() == Some(&file)
                && file.is_file()
                && file.metadata().is_ok_and(|m| m.len() <= 8 * 1024 * 1024),
            "missing, linked or oversized fixture"
        );
    }
    Ok([
        sha256_file(&root.join(SCENE))?,
        sha256_file(&root.join(meta))?,
    ])
}

impl StudioApp {
    pub(super) fn check_snap_guards(&mut self, cx: &mut Context<Self>) {
        let Some(root) = self.editor.lab.clone() else {
            return;
        };
        if self.backend.studio().is_some()
            || std::env::var_os("MAGS_DISABLE_STREAM").is_some()
            || std::env::var("MAGS_SNAP_DISPOSABLE").as_deref() != Ok("1")
            || fixture(&root).is_err()
        {
            return;
        }
        self._tasks.push(cx.spawn(async move |this, cx| {
            if replay(&this, cx, root).await.is_err() {
                // Do not expose a path or the gesture token in shared evidence.
                eprintln!("MAGS_SNAP_FAILED guard, focus, session or readback mismatch");
            }
            cx.update(|cx| cx.quit());
        }));
    }
}

fn pier(e: &Editor) -> Option<&str> {
    let mut roots = e
        .rows
        .iter()
        .filter(|r| r["name"] == "Pier" && r["scene"] == SCENE && r["depth"] == 0);
    let id = roots.next()?["id"].as_str()?;
    (id.starts_with("GlobalObjectId_") && roots.next().is_none()).then_some(id)
}

fn position(v: &Value) -> bool {
    let near = |key: &str, target: [f64; 3]| {
        target
            .into_iter()
            .enumerate()
            .all(|(i, n)| v[key][i].as_f64().is_some_and(|x| (x - n).abs() < 0.0001))
    };
    v["name"] == "Pier"
        && v["scene"] == SCENE
        && v["parent"] == ""
        && v["prefab"] == false
        && near("position", [0.; 3])
        && near("rotation", [0.; 3])
        && near("scale", [1.25, 1., 0.85])
}

struct Lab {
    root: PathBuf,
    session: EditorSession,
    project: Arc<AtomicU8>,
    stream: u64,
    id: String,
}

impl Lab {
    fn editor<'a>(&self, s: &'a StudioApp) -> Result<&'a Editor> {
        let e = &s.editor;
        ensure!(
            s.backend.studio().is_none()
                && s.editor_visible()
                && s.editor_unobstructed()
                && s.tab == Tab::Home
                && e.lab.as_ref() == Some(&self.root)
                && e.link.as_ref().is_some_and(|l| l.root == self.root)
                && Arc::ptr_eq(&self.project, &e.keys)
                && e.connected
                && e.modern
                && !e.capture
                && e.camera_drag.is_none()
                && e.still.is_none()
                && e.resizing.is_none()
                && e.state["epoch"].as_str() == self.session.epoch.as_deref()
                && e.state["activeScene"] == SCENE
                && e.state["playing"] == false
                && e.state["dirty"] == false
                && e.state["cameraFollow"]["target"] == ""
                && e.state["cameraFollow"]["ack"] == 0
                && e.state["treeRevision"] == e.tree_revision
                && pier(e) == Some(self.id.as_str())
                && e.picture
                    .as_ref()
                    .is_some_and(|p| p.stream == self.stream && p.camera_ack == Some(0)),
            "changed lab"
        );
        Ok(e)
    }
}

fn focused(w: &Window, pane: &gpui::FocusHandle) -> Result<()> {
    if !w.is_window_active() || !pane.is_focused(w) {
        eprintln!(
            "MAGS_SNAP_FAILED active={} focused={}",
            w.is_window_active(),
            pane.is_focused(w)
        );
        anyhow::bail!("inactive Scene");
    }
    Ok(())
}

async fn replay(
    this: &gpui::WeakEntity<StudioApp>,
    cx: &mut gpui::AsyncApp,
    root: PathBuf,
) -> Result<()> {
    let increments = std::env::var("MAGS_SNAP_INCREMENT").as_deref() == Ok("1");
    ensure!(!increments || std::env::var("MAGS_SNAP_GEOMETRY").as_deref() != Ok("1"));
    let expected = std::env::var("MAGS_SNAP_PID")?.parse::<u32>()?;
    ensure!(expected > 0);
    let files = fixture(&root)?;
    for (key, command) in [
        ("ctrl-1", Some(Command::Panel(Panel::Scene))),
        ("w", Some(Command::Tool(1))),
        ("v", None),
        ("shift-v", None),
    ] {
        ensure!(
            profile::resolve(&Keystroke::parse(key).unwrap()) == command,
            "different profile"
        );
    }
    let backend = this.update(cx, |s, _| s.backend.clone())?;
    let copy = root.clone();
    let session = backend
        .rt
        .spawn(async move { EditorSession::attach(&copy).await })
        .await??;
    ensure!(
        session.pid == expected
            && session.epoch.as_ref().is_some_and(|s| !s.is_empty())
            && !session.validate()?.is_playing
    );
    println!("MAGS_SNAP_SESSION verified");
    let start = Instant::now();
    let (window, pane, project, stream, id) = loop {
        cx.background_executor()
            .timer(Duration::from_millis(80))
            .await;
        ensure!(start.elapsed() < Duration::from_secs(16), "no live lab");
        if let Some(v) = this.update(cx, |s, _| {
            let e = &s.editor;
            let p = e.picture.as_ref()?;
            if e.busy
                || !e.navigable(p.stream)
                || e.state["cameraFollow"]["ack"] != 0
                || e.state["handleModes"]["version"] != 1
            {
                return None;
            }
            Some((
                e.windows.main?,
                s.focus.clone(),
                e.keys.clone(),
                p.stream,
                pier(e)?.to_owned(),
            ))
        })? {
            break v;
        }
    };
    let lab = Lab {
        root,
        session,
        project,
        stream,
        id,
    };
    this.update(cx, |s, _| lab.editor(s).map(|_| ()))??;
    cx.update_window(window, |_, w, cx| {
        cx.activate(true);
        w.activate_window();
        w.focus(&pane, cx);
    })?;
    let began = Instant::now();
    while !cx.update_window(window, |_, w, _| w.is_window_active())? {
        ensure!(began.elapsed() < Duration::from_secs(4), "inactive");
        cx.background_executor()
            .timer(Duration::from_millis(60))
            .await;
    }
    cx.update_window(window, |_, w, cx| -> Result<()> {
        focused(w, &pane)?;
        w.dispatch_keystroke(Keystroke::parse("ctrl-1").unwrap(), cx);
        w.dispatch_keystroke(Keystroke::parse("w").unwrap(), cx);
        Ok(())
    })??;
    this.update(cx, |s, _| -> Result<()> {
        let e = lab.editor(s)?;
        ensure!(
            !e.busy && e.drag.is_none() && e.panel == Panel::Scene && e.tool == 1 && !e.vertex_held
        );
        s.editor.object("select", json!({"id":lab.id}));
        Ok(())
    })??;
    if std::env::var("MAGS_SNAP_GEOMETRY").as_deref() == Ok("1") {
        return geometry::run(this, cx, &lab, window, &pane, files).await;
    }
    let mut original: Option<Value> = None;
    let mut last = 0;
    for step in ["v", "shift-v", "ctrl-shift", "cmd-shift"] {
        ensure!(!lab.session.validate()?.is_playing && fixture(&lab.root)? == files);
        if increments {
            increment::click(this, cx, &lab, window, &pane, step).await?;
        }
        let started = Instant::now();
        let (at, seq, baseline) = loop {
            cx.background_executor()
                .timer(Duration::from_millis(65))
                .await;
            ensure!(started.elapsed() < Duration::from_secs(7), "missing handle");
            let data = this.update(cx,|s,_|->Result<_>{
                let e=lab.editor(s)?;
                ensure!(e.drag.is_none() && e.panel==Panel::Scene && e.tool==1 && !e.vertex_held);
                if e.busy || e.align_request(now()).is_err() {return Ok(None);}
                let p=e.picture.as_ref().unwrap();
                if p.seq<=last {return Ok(None);}
                let obj=&e.state["selection"];
                ensure!(obj["id"]==lab.id && position(obj) && e.state["handleModes"]["target"]==lab.id);
                let Some(bounds)=e.camera_bounds.get() else {return Ok(None);};
                let Some(g)=e.gizmo(p) else {return Ok(None);};
                let Some(([x,y],_))=g.test_handle(bounds,0) else {return Ok(None);};
                let at=gpui::point(px(x),px(y));
                ensure!(shell::pick_point(bounds,at).is_some() && g.hit(bounds,at).is_some_and(|h|h.axis==0 && h.field=="position"));
                let baseline=json!({"pose":obj,"revision":e.state["revision"],"tree":e.tree_revision,
                    "projection":g.revision(),"session":e.state["cameraFollow"]["session"]});
                Ok(Some((at,p.seq,baseline)))
            })??;
            if let Some(data) = data {
                break data;
            }
        };
        if let Some(first) = &original {
            ensure!(first == &baseline);
        } else {
            original = Some(baseline.clone());
        }
        println!(
            "MAGS_SNAP_START {}",
            json!({"step":step,"seq":seq,"stream":lab.stream,"sha":files,
            "revision":baseline["revision"],"projection":baseline["projection"],"tree":baseline["tree"]})
        );
        cx.update_window(window, |_, w, cx| -> Result<()> {
            focused(w, &pane)?;
            w.dispatch_event(
                PlatformInput::MouseMove(MouseMoveEvent {
                    position: at,
                    pressed_button: None,
                    modifiers: Default::default(),
                }),
                cx,
            );
            w.dispatch_event(
                PlatformInput::MouseDown(MouseDownEvent {
                    button: MouseButton::Left,
                    position: at,
                    click_count: 1,
                    first_mouse: false,
                    modifiers: Default::default(),
                }),
                cx,
            );
            Ok(())
        })??;
        let check = |s: &StudioApp| -> Result<()> {
            let e = lab.editor(s)?;
            ensure!(
                e.panel == Panel::Scene
                    && e.tool == 1
                    && e.state["selection"] == baseline["pose"]
                    && e.state["revision"] == baseline["revision"]
                    && e.tree_revision == baseline["tree"]
                    && e.state["cameraFollow"]["session"] == baseline["session"]
                    && e.state["handleModes"]["projection"] == baseline["projection"]
            );
            Ok(())
        };
        let wait = Instant::now();
        loop {
            ensure!(wait.elapsed() < Duration::from_secs(3));
            let ready = this.update(cx, |s, _| -> Result<bool> {
                check(s)?;
                let e = &s.editor;
                let Some(d) = e.drag.as_ref() else {
                    anyhow::bail!("missing Move");
                };
                ensure!(
                    d.handle.is_some()
                        && d.field == "position"
                        && d.axis == 0
                        && d.initial == d.value
                        && d.value == 0.
                        && d.finish.is_none()
                        && d.preview_since.is_none()
                );
                Ok(!e.busy
                    && d.token.as_deref().is_some_and(|t| {
                        t.len() == 32
                            && t.bytes().all(|b| b.is_ascii_hexdigit())
                            && e.state["gesture"] == t
                    }))
            })??;
            if ready {
                break;
            }
            cx.background_executor()
                .timer(Duration::from_millis(25))
                .await;
        }
        if increments {
            this.update(cx, |s, _| increment::grip(lab.editor(s)?, step))??;
        }
        println!("MAGS_SNAP_TOKEN {step}");
        let vertex = step.ends_with('v');
        let key = Keystroke::parse(if step == "shift-v" { "shift-v" } else { "v" }).unwrap();
        cx.update_window(window, |_, w, cx| -> Result<()> {
            focused(w, &pane)?;
            let input = if vertex {
                PlatformInput::KeyDown(KeyDownEvent {
                    keystroke: key.clone(),
                    is_held: false,
                    prefer_character_input: false,
                })
            } else {
                PlatformInput::ModifiersChanged(gpui::ModifiersChangedEvent {
                    modifiers: gpui::Modifiers {
                        shift: true,
                        control: step == "ctrl-shift",
                        platform: step == "cmd-shift",
                        ..Default::default()
                    },
                    ..Default::default()
                })
            };
            w.dispatch_event(input, cx);
            Ok(())
        })??;
        // Do not release the mouse to obtain a trivial no-op cancellation.
        this.update(cx, |s, _| -> Result<()> {
            check(s)?;
            let e = &s.editor;
            ensure!(
                e.busy
                    && e.drag.is_none()
                    && e.vertex_held == vertex
                    && e.message.starts_with(if vertex {
                        "Vertex snap"
                    } else {
                        "Surface snap"
                    })
            );
            Ok(())
        })??;
        println!(
            "MAGS_SNAP_BLOCK {}",
            json!({"step":step,"zeroDelta":true,"beforeRelease":true,"focused":true})
        );
        cx.update_window(window, |_, w, cx| -> Result<()> {
            focused(w, &pane)?;
            if vertex {
                w.dispatch_event(
                    PlatformInput::KeyUp(gpui::KeyUpEvent { keystroke: key }),
                    cx,
                );
            } else {
                w.dispatch_event(PlatformInput::ModifiersChanged(Default::default()), cx);
            }
            w.dispatch_event(
                PlatformInput::MouseUp(MouseUpEvent {
                    button: MouseButton::Left,
                    position: at,
                    click_count: 1,
                    modifiers: Default::default(),
                }),
                cx,
            );
            Ok(())
        })??;
        for snapshot in [false, true] {
            let start = Instant::now();
            loop {
                ensure!(start.elapsed() < Duration::from_secs(5));
                cx.background_executor()
                    .timer(Duration::from_millis(55))
                    .await;
                let readback = this.update(cx, |s, _| -> Result<_> {
                    check(s)?;
                    let e = &s.editor;
                    ensure!(e.drag.is_none() && !e.vertex_held);
                    if e.busy {
                        return Ok(None);
                    }
                    ensure!(e.state.get("gesture").is_none());
                    if !snapshot {
                        s.editor.object("snapshot", json!({}));
                        return Ok(Some(0));
                    }
                    let frame = e.picture.as_ref().unwrap();
                    Ok((frame.seq > seq && e.align_request(now()).is_ok()).then_some(frame.seq))
                })??;
                if let Some(value) = readback {
                    last = value;
                    break;
                }
            }
        }
        cx.update_window(window, |_, w, _| focused(w, &pane))??;
        ensure!(!lab.session.validate()?.is_playing && fixture(&lab.root)? == files);
        println!(
            "MAGS_SNAP_READ {}",
            json!({"step":step,"seq":last,"stream":lab.stream,"sha":files,
            "revision":baseline["revision"],"tree":baseline["tree"],"projection":baseline["projection"],
            "dirty":false,"samePose":true,"held":false})
        );
    }
    println!("MAGS_SNAP_DONE guard-only");
    Ok(())
}

#[test]
fn snap_guard_driver_refuses_commit_and_unrelated_actions() {
    for action in ["begin", "cancel", "snapshot", "select"] {
        assert!(allowed(&Operation::Objects(json!({"action":action}))));
    }
    for action in [
        "commit",
        "save",
        "saveAs",
        "undo",
        "redo",
        "alignToView",
        "pick",
        "frame",
        "inspect",
        "duplicate",
        "deleteObject",
    ] {
        assert!(!allowed(&Operation::Objects(json!({"action":action}))));
    }
    assert!(!allowed(&Operation::Play("enter")));
    assert!(!allowed(&Operation::Tests));
    assert!(!allowed(&Operation::Still));
}
