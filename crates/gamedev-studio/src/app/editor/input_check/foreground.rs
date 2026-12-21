//! One active-window rotation through a painted local Y ring. The external
//! observer checks Unity's actual history and explicitly releases Ctrl+S.
use super::*;
use gpui::{point, AnyWindowHandle, FocusHandle, Point};
use std::cell::Cell;
use std::path::Path;

const SCENE: &str = "Assets/North Pier.unity";
const TARGET: &str =
    "GlobalObjectId_V1-2-b22afe56fe4e24e77b2f0ea0dac1bf46-8276777273954396562-664965552";
const OTHER: &str =
    "GlobalObjectId_V1-2-b22afe56fe4e24e77b2f0ea0dac1bf46-8276777273954396562-237581290";
const PIER: &str = "GlobalObjectId_V1-2-b22afe56fe4e24e77b2f0ea0dac1bf46-533015516-0";

// Only the synchronous control dispatch below can issue a single mutation.
thread_local! { static PERMIT: Cell<Option<(&'static str,u64)>> = const { Cell::new(None) }; }

pub(in crate::app::editor) fn allowed(op: &Operation) -> bool {
    let Operation::Objects(a) = op else {
        return false;
    };
    let action = a["action"].as_str().unwrap_or("");
    match action {
        "snapshot" | "status" | "cancel" => return true,
        "inspect" => return matches!(a["op"].as_str(), Some("read" | "findAttached")),
        _ => {}
    }
    let Some((name, revision)) = PERMIT.take() else {
        return false;
    };
    name == action
        && a["revision"] == revision
        && a["id"] == TARGET
        && match name {
            "begin" => {
                a["tool"] == 2 && a["axis"] == 1 && a["projection"].is_u64() && a["stream"].is_u64()
            }
            "commit" => {
                a["field"] == "rotation"
                    && a["axis"] == 1
                    && a["value"].as_f64().is_some_and(|v| (v - 25.).abs() < 0.001)
            }
            "save" => true,
            _ => false,
        }
}

fn baseline(root: &Path) -> Result<()> {
    ensure!(root.canonicalize()? == root && !root.join(".git").try_exists()?);
    for (rel, sha) in [
        (".mags-disposable", ""),
        (".mags-foreground-menu", ""),
        (
            "Assets/Editor/ReviewEvidence.cs",
            "e5357fe99460ad1f605da4bcba189ba881bda940e0e09a73f6c2f7b7031a7a99",
        ),
        (
            SCENE,
            "e6e384f3e86a0ab5cf4ba704d3be15450aa3b65d886747ca0a236fce9c9fffad",
        ),
        (
            "Assets/North Pier.unity.meta",
            "e9cf00b5fc078bed3dea318e9dc1fae9c47212014c9a38b91acd6ca91d2c72ed",
        ),
        (
            "Assets/Lantern.prefab",
            "03f434fda0399a35bdb603b15fb75042b224a3caf9a27dfa8874fec7b59d17fb",
        ),
    ] {
        let path = root.join(rel);
        ensure!(
            path.canonicalize()? == path && path.is_file() && path.metadata()?.len() <= 1024 * 1024
        );
        ensure!(if sha.is_empty() {
            path.metadata()?.len() == 0
        } else {
            studio_core::review::sha256_file(&path)? == sha
        });
    }
    Ok(())
}

// The viewport acknowledges camera navigation and mesh previews in the same
// field. Only accept timestamps produced synchronously by our own Y grip.
thread_local! { static SAMPLE: Cell<Option<u64>> = const { Cell::new(None) }; }

pub(in crate::app::editor) fn observe_proposal(field: u8, axis: usize, stamp: u64) {
    let expected = SAMPLE.take() == Some(0) && field == 2 && axis == 1 && stamp != 0;
    SAMPLE.set(expected.then_some(stamp));
}

#[derive(Default)]
struct PreviewTrace {
    sent: Vec<u64>,
    last: u64,
}

impl PreviewTrace {
    fn record(&mut self, stamp: u64) -> Result<()> {
        ensure!(
            stamp > self.sent.last().copied().unwrap_or(0) && self.sent.len() < 50,
            "missing, duplicate or reversed proposal"
        );
        self.sent.push(stamp);
        Ok(())
    }

    fn confirm(&mut self, ack: Option<u64>) -> Result<()> {
        let stamp = ack.ok_or_else(|| anyhow::anyhow!("missing viewport acknowledgement"))?;
        ensure!(
            stamp >= self.last && (stamp == 0 || self.sent.binary_search(&stamp).is_ok()),
            "unowned or regressing viewport acknowledgement"
        );
        self.last = stamp;
        Ok(())
    }
}

/// Session status alone can advance before the frame containing the new pose.
/// This fixed target is visible in all five stages and must keep its Y grip.
#[derive(Clone, Copy, Debug, Default)]
struct Paint {
    sequence: u64,
    projection: u64,
    age: u64,
}

impl Paint {
    fn follows(self, prior: Self) -> bool {
        self.sequence > prior.sequence && self.projection > prior.projection && self.age <= 250
    }

    // Unity PreviewHandles.Sync retains the projection for an unchanged
    // selection and revision. Refreshing the already verified Redo pose
    // must advance the actual frame, never the object's projection.
    fn refreshes(self, verified: Self) -> bool {
        verified.projection != 0
            && verified.sequence != 0
            && self.sequence > verified.sequence
            && self.projection == verified.projection
            && self.age <= 250
    }

    fn current(e: &Editor, stream: u64) -> Option<Self> {
        let p = e.picture.as_ref()?;
        let view = e.align_paint.get()?;
        let gizmo = e.gizmo(p)?;
        if p.stream != stream
            || view.stream != stream
            || view.sequence != p.seq
            || view.captured != p.capture
            || view.projection != gizmo.revision()
            || Some(view.ack) != p.camera_ack
        {
            return None;
        }
        Some(Self {
            sequence: p.seq,
            projection: view.projection,
            age: now().checked_sub(view.captured)?,
        })
    }
}

struct Lab {
    root: PathBuf,
    session: EditorSession,
    window: AnyWindowHandle,
    pane: FocusHandle,
    owner: Arc<AtomicU8>,
    stream: u64,
    preview: std::cell::RefCell<PreviewTrace>,
}

impl Lab {
    fn editor<'a>(&self, s: &'a StudioApp) -> Result<&'a Editor> {
        let e = &s.editor;
        let state = &e.state;
        let o = &state["selection"];
        let near = |k: &str, want: [f64; 3]| {
            want.into_iter()
                .enumerate()
                .all(|(i, n)| o[k][i].as_f64().is_some_and(|v| (v - n).abs() < 0.001))
        };
        ensure!(
            s.backend.studio().is_none()
                && s.editor_visible()
                && s.editor_unobstructed()
                && s.tab == Tab::Home
                && e.windows.main == Some(self.window)
                && Arc::ptr_eq(&e.keys, &self.owner)
                && e.lab.as_ref() == Some(&self.root)
                && e.link.as_ref().is_some_and(|c| c.root == self.root)
                && e.connected
                && e.modern
                && !e.capture
                && e.camera_drag.is_none()
                && !e.showing_reference()
                && !e.vertex_held
                && e.snap_steps(2).is_none()
                && e.panel == Panel::Scene
                && e.tool == 2
                && e.picture.as_ref().is_some_and(
                    |p| p.stream == self.stream && now().saturating_sub(p.capture) < 500
                ),
            "lost live Scene"
        );
        self.preview
            .borrow_mut()
            .confirm(e.picture.as_ref().and_then(|p| p.camera_ack))?;
        ensure!(
            state["epoch"].as_str() == self.session.epoch.as_deref()
                && state["activeScene"] == SCENE
                && state["playing"] == false
                && state["paused"] == false
                && state["selectionGroup"].is_null()
                && state["handleModes"]["global"] == false
                && state["handleModes"]["center"] == false
                && e.rows.len() == 47
                && e.rows[3]["id"] == TARGET
                && e.rows[11]["id"] == OTHER
                && o["id"] == TARGET
                && o["parent"] == PIER
                && o["prefab"] == true
                && o["scene"] == SCENE
                && o["name"] == "Pier Lantern"
                && o["dirty"] == state["dirty"]
                && o.get("hierarchyIssue").is_none()
                && near("position", [1.4, 1.6, 0.9])
                && near("scale", [0.7, 1., 0.45]),
            "selection, session or pose changed"
        );
        Ok(e)
    }

    fn dispatch(
        &self,
        cx: &mut gpui::AsyncApp,
        permit: Option<(&'static str, u64)>,
        f: impl FnOnce(&mut Window, &mut gpui::App),
    ) -> Result<()> {
        cx.update_window(self.window, |_, w, cx| -> Result<()> {
            ensure!(
                w.is_window_active() && self.pane.is_focused(w),
                "lost foreground"
            );
            PERMIT.set(permit);
            f(w, cx);
            ensure!(
                PERMIT.take().is_none(),
                "input did not reach intended operation"
            );
            Ok(())
        })??;
        Ok(())
    }

    async fn authorize(&self, cx: &mut gpui::AsyncApp, step: &str, revision: u64) -> Result<()> {
        let id = std::env::var("MAGS_FOREGROUND_RUN")?;
        ensure!(id.len() == 32 && id.bytes().all(|b| b.is_ascii_hexdigit()));
        let path = self.root.join(format!("Library/foreground-{id}-{step}"));
        let start = Instant::now();
        while !path.try_exists()? {
            ensure!(
                start.elapsed() < Duration::from_secs(12),
                "observer withheld approval"
            );
            cx.background_executor()
                .timer(Duration::from_millis(45))
                .await;
        }
        ensure!(
            path.canonicalize()? == path
                && path.is_file()
                && path.metadata()?.len() < 24
                && std::fs::read_to_string(path)? == revision.to_string()
        );
        ensure!(!self.session.validate()?.is_playing);
        baseline(&self.root)
    }
}

impl StudioApp {
    pub(super) fn check_foreground_menu(&mut self, cx: &mut Context<Self>) {
        let Some(root) = self.editor.lab.clone() else {
            return;
        };
        if self.backend.studio().is_some()
            || std::env::var_os("MAGS_DISABLE_STREAM").is_some()
            || std::env::var("MAGS_FOREGROUND_SAVE").as_deref() != Ok("1")
            || baseline(&root).is_err()
        {
            eprintln!("MAGS_FOREGROUND_FAILED fixture");
            cx.quit();
            return;
        }
        self._tasks.push(cx.spawn(async move |this, cx| {
            if let Err(error) = replay(&this, cx, root).await {
                // Keep paths, opaque tokens and backend errors out of the log.
                let code = error.to_string();
                eprintln!(
                    "MAGS_FOREGROUND_FAILED {}",
                    if code.len() < 92 && !code.contains(['/', '\\']) {
                        &code
                    } else {
                        "guard"
                    }
                );
            }
            cx.update(|cx| cx.quit());
        }));
    }
}

fn angle(e: &Editor, expected: f64, dirty: bool) -> bool {
    let v = &e.state["selection"]["rotation"];
    e.state["dirty"] == dirty
        && [0., expected, 0.]
            .into_iter()
            .enumerate()
            .all(|(i, n)| v[i].as_f64().is_some_and(|x| (x - n).abs() < 0.003))
}

async fn replay(
    this: &gpui::WeakEntity<StudioApp>,
    cx: &mut gpui::AsyncApp,
    root: PathBuf,
) -> Result<()> {
    for (key, cmd) in [
        ("ctrl-1", Command::Panel(Panel::Scene)),
        ("e", Command::Tool(2)),
        ("ctrl-s", Command::Save),
    ] {
        ensure!(
            profile::resolve(&Keystroke::parse(key).unwrap()) == Some(cmd),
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
        session.pid == std::env::var("MAGS_FOREGROUND_PID")?.parse::<u32>()?
            && session.epoch.as_deref() == Some(std::env::var("MAGS_FOREGROUND_EPOCH")?.as_str())
            && session.version == "6000.5.10f1"
            && !session.validate()?.is_playing
    );
    let initial = std::env::var("MAGS_FOREGROUND_REVISION")?.parse::<u64>()?;
    let start = Instant::now();
    let (window, pane, owner, stream) = loop {
        ensure!(
            start.elapsed() < Duration::from_secs(20),
            "missing first frame"
        );
        cx.background_executor()
            .timer(Duration::from_millis(80))
            .await;
        if let Some(v) = this.update(cx, |s, _| {
            let e = &s.editor;
            let p = e.picture.as_ref()?;
            if !e.navigable(p.stream)
                || e.busy
                || e.rows.len() != 47
                || e.state["selection"]["id"] != TARGET
                || e.gizmo(p).is_none()
            {
                return None;
            }
            Some((e.windows.main?, s.focus.clone(), e.keys.clone(), p.stream))
        })? {
            break v;
        }
    };
    cx.update_window(window, |_, w, cx| {
        cx.activate(true);
        w.activate_window();
        w.focus(&pane, cx);
    })?;
    let lab = Lab {
        root,
        session,
        window,
        pane,
        owner,
        stream,
        preview: Default::default(),
    };
    let start = Instant::now();
    while !cx.update_window(window, |_, w, _| {
        w.is_window_active() && lab.pane.is_focused(w)
    })? {
        ensure!(start.elapsed() < Duration::from_secs(4), "not active");
        cx.background_executor()
            .timer(Duration::from_millis(50))
            .await;
    }
    lab.dispatch(cx, None, |w, cx| {
        w.dispatch_keystroke(Keystroke::parse("ctrl-1").unwrap(), cx);
        w.dispatch_keystroke(Keystroke::parse("e").unwrap(), cx);
    })?;
    let mut previous = 0;
    let mut previous_paint = Paint::default();
    for (step, degrees, dirty) in [
        ("ready", 0., false),
        ("committed", 25., true),
        ("undone", 0., false),
        ("redone", 25., true),
        ("saved", 25., false),
    ] {
        let start = Instant::now();
        let (revision, mut paint) = loop {
            ensure!(
                start.elapsed() < Duration::from_secs(14),
                "state timeout {step}"
            );
            cx.background_executor()
                .timer(Duration::from_millis(70))
                .await;
            let r = this.update(cx, |s, _| -> Result<Option<(u64, Paint)>> {
                let e = &s.editor;
                let Some(rev) = e.state["revision"].as_u64() else {
                    return Ok(None);
                };
                if e.busy
                    || e.drag.is_some()
                    || rev <= previous
                    || !angle(e, degrees, dirty)
                    || e.handle_projection().is_none()
                    || e.state["treeRevision"] != e.tree_revision
                {
                    return Ok(None);
                }
                let Some(paint) = Paint::current(e, stream).filter(|p| p.follows(previous_paint))
                else {
                    return Ok(None);
                };
                lab.editor(s)?;
                Ok(Some((rev, paint)))
            })??;
            if let Some(r) = r {
                break r;
            }
        };
        lab.dispatch(cx, None, |_, _| {})?;
        ensure!(step != "ready" || revision == initial, "preflight changed");
        println!(
            "MAGS_FOREGROUND {}",
            json!({"step":step,"active":true,"revision":revision,"id":TARGET,"angle":degrees,"dirty":dirty,
                "stream":stream,"seq":paint.sequence,"projection":paint.projection,"age":paint.age})
        );
        match step {
            "ready" => {
                lab.authorize(cx, "press", revision).await?;
                drag(this, cx, &lab, revision).await?;
            }
            "redone" => {
                lab.authorize(cx, "save", revision).await?;
                // The observer checks the exact scene and captures the window
                // before authorizing Save. The last paint can age during that
                // read. Wait for a new one on this stream, never repeat input.
                let start = Instant::now();
                loop {
                    ensure!(
                        start.elapsed() < Duration::from_secs(6),
                        "no fresh Redo paint before Save"
                    );
                    lab.dispatch(cx, None, |_, _| {})?;
                    let fresh = this.update(cx, |s, _| -> Result<Option<Paint>> {
                        let e = &s.editor;
                        ensure!(
                            e.connected
                                && e.state["revision"] == revision
                                && e.handle_projection() == Some(paint.projection)
                                && e.drag.is_none()
                                && angle(e, 25., true)
                                && e.state["treeRevision"] == e.tree_revision
                                && e.picture.as_ref().is_some_and(|p| p.stream == lab.stream),
                            "Redo state or stream changed before Save"
                        );
                        let Some(current) = Paint::current(e, stream)
                            .filter(|current| !e.busy && current.refreshes(paint))
                        else {
                            return Ok(None);
                        };
                        lab.editor(s)?;
                        Ok(Some(current))
                    })??;
                    if let Some(current) = fresh {
                        // The post-Save paint must also follow this last pre-Save frame.
                        paint = current;
                        println!(
                            "MAGS_FOREGROUND_REFRESH {}",
                            json!({
                                "revision":revision, "stream":stream, "seq":paint.sequence,
                                "projection":paint.projection, "age":paint.age
                            })
                        );
                        break;
                    }
                    cx.background_executor()
                        .timer(Duration::from_millis(33))
                        .await;
                }
                lab.dispatch(cx, Some(("save", revision)), |w, cx| {
                    w.dispatch_keystroke(Keystroke::parse("ctrl-s").unwrap(), cx);
                })?;
            }
            _ => {}
        }
        previous = revision;
        previous_paint = paint;
    }
    Ok(())
}

fn motion(p: Point<Pixels>, held: bool) -> PlatformInput {
    PlatformInput::MouseMove(MouseMoveEvent {
        position: p,
        pressed_button: held.then_some(MouseButton::Left),
        modifiers: Default::default(),
    })
}

async fn drag(
    this: &gpui::WeakEntity<StudioApp>,
    cx: &mut gpui::AsyncApp,
    lab: &Lab,
    revision: u64,
) -> Result<()> {
    let started = Instant::now();
    let (at, dir, projection) = loop {
        ensure!(
            started.elapsed() < Duration::from_secs(6),
            "missing fresh painted ring"
        );
        cx.background_executor()
            .timer(Duration::from_millis(31))
            .await;
        let hit=this.update(cx,|s,_|->Result<_>{
            let e=&s.editor;
            ensure!(e.connected && angle(e,0.,false) && e.state["revision"]==revision && e.drag.is_none()
                && e.picture.as_ref().is_some_and(|p| p.stream==lab.stream));
            if !Paint::current(e,lab.stream).is_some_and(|p|p.age<=250) {return Ok(None)}
            let e=lab.editor(s)?;
            if e.busy {return Ok(None)}
            let p=e.picture.as_ref().unwrap();
            let (Some(view),Some(bounds),Some(g))=(e.align_paint.get(),e.camera_bounds.get(),e.gizmo(p)) else {return Ok(None)};
            // Align-to-view itself is deliberately blocked under this non-uniform
            // parent. Its completed paint record is still a precise frame stamp.
            if view.stream!=lab.stream || view.sequence!=p.seq || view.captured!=p.capture || view.ack!=0 || view.projection!=g.revision() || now().saturating_sub(p.capture)>250 {return Ok(None)}
            let Some(([x,y],unit))=g.test_handle(bounds,1) else {return Ok(None)};
            let at=point(px(x),px(y));
            ensure!(shell::pick_point(bounds,at).is_some() && g.hit(bounds,at).is_some_and(|h|h.axis==1 && h.field=="rotation" && h.increment.is_none()));
            println!("MAGS_FOREGROUND_RING {}",json!({"seq":p.seq,"age":now().saturating_sub(p.capture),"projection":g.revision(),"stream":lab.stream,"axis":1,"x":x,"y":y}));
            Ok(Some((at,unit,g.revision())))
        })??;
        if let Some(v) = hit {
            break v;
        }
    };
    lab.dispatch(cx, Some(("begin", revision)), |w, cx| {
        w.dispatch_event(motion(at, false), cx);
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
    })?;
    let offset = |factor: f32| point(at.x + px(factor * dir[0]), at.y + px(factor * dir[1]));
    let grip = |s: &StudioApp| -> Result<(bool, f64, bool, f32)> {
        let e = lab.editor(s)?;
        ensure!(
            angle(e, 0., false)
                && e.state["revision"] == revision
                && e.handle_projection() == Some(projection),
            "target moved"
        );
        let Some(d) = &e.drag else {
            anyhow::bail!("lost rotation")
        };
        ensure!(d.field == "rotation" && d.axis == 1 && d.initial == 0. && d.finish.is_none());
        let h = d
            .handle
            .ok_or_else(|| anyhow::anyhow!("not a Scene grip"))?;
        let rate = h.delta(offset(10.)) / 10.;
        ensure!(rate.is_finite() && rate > 0.1 && rate <= 2.001);
        let ready = !e.busy
            && d.token
                .as_ref()
                .is_some_and(|t| t.len() == 32 && t.bytes().all(|b| b.is_ascii_hexdigit()));
        let full = offset((25. / rate) as f32);
        ensure!(shell::pick_point(
            e.camera_bounds
                .get()
                .ok_or_else(|| anyhow::anyhow!("missing bounds"))?,
            full
        )
        .is_some());
        Ok((
            ready,
            d.value,
            d.preview_since.is_some(),
            (25. / rate) as f32,
        ))
    };
    let started = Instant::now();
    let length = loop {
        ensure!(started.elapsed() < Duration::from_secs(4), "begin timeout");
        cx.background_executor()
            .timer(Duration::from_millis(30))
            .await;
        let (ready, value, _, length) = this.update(cx, |s, _| grip(s))??;
        ensure!(value == 0.);
        if ready {
            break length;
        }
    };
    for i in 1..=50 {
        let p = offset(length * i as f32 / 50.);
        let mut proposal = None;
        lab.dispatch(cx, None, |w, cx| {
            SAMPLE.set(Some(0));
            w.dispatch_event(motion(p, true), cx);
            proposal = SAMPLE.take();
        })?;
        lab.preview
            .borrow_mut()
            .record(proposal.ok_or_else(|| anyhow::anyhow!("unowned transform sample"))?)?;
        let (ready, value, _, _) = this.update(cx, |s, _| grip(s))??;
        ensure!(
            ready && (value - i as f64 / 2.).abs() < 0.001,
            "unexpected rotation delta"
        );
        cx.background_executor()
            .timer(Duration::from_millis(12))
            .await;
    }
    let (ready, value, preview, _) = this.update(cx, |s, _| grip(s))??;
    ensure!(ready && preview && (value - 25.).abs() < 0.001 && !lab.session.validate()?.is_playing);
    // The newest received frame can lead the last actual paint. Require
    // one of our own rendered proposals, without requiring all 50 to render.
    let ack = this.update(cx, |s, _| s.editor.last_camera_ack.get())?;
    {
        let trace = lab.preview.borrow();
        ensure!(
            ack != 0
                && ack <= trace.last
                && trace.sent.len() == 50
                && trace.sent.binary_search(&ack).is_ok(),
            "no painted Unity preview receipt"
        );
    }
    baseline(&lab.root)?;
    lab.dispatch(cx, Some(("commit", revision)), |w, cx| {
        w.dispatch_event(
            PlatformInput::MouseUp(MouseUpEvent {
                button: MouseButton::Left,
                position: offset(length),
                click_count: 1,
                modifiers: Default::default(),
            }),
            cx,
        );
    })?;
    println!(
        "MAGS_FOREGROUND_RELEASE {}",
        json!({"active":true,"moves":50,"axis":1,"value":value,"preview":preview,"revision":revision,"previewAck":ack})
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn foreground_pose_waits_for_a_fresh_new_projection_and_sequence() {
        let prior = Paint {
            sequence: 32,
            projection: 74,
            age: 50,
        };
        let next = Paint {
            sequence: 42,
            projection: 78,
            age: 250,
        };
        assert!(prior.follows(Paint::default()));
        assert!(next.follows(prior));
        assert!(!Paint {
            sequence: 32,
            ..next
        }
        .follows(prior));
        assert!(!Paint {
            projection: 74,
            ..next
        }
        .follows(prior));
        assert!(!Paint { age: 251, ..next }.follows(prior));
    }

    #[test]
    fn foreground_refresh_requires_a_new_frame_of_the_same_verified_redo_pose() {
        let frame = |sequence, projection, age| Paint {
            sequence,
            projection,
            age,
        };
        let undo = frame(197, 3, 24);
        let redo = frame(263, 4, 70);
        let refreshed = frame(267, 4, 250);
        let saved = frame(270, 5, 50);
        assert!(redo.follows(undo));
        assert!(!refreshed.follows(redo));
        assert!(refreshed.refreshes(redo));
        assert!(saved.follows(refreshed));
        assert!(!frame(266, 5, 50).follows(refreshed));
        for bad in [
            redo,
            frame(262, 4, 70),
            frame(267, 3, 70),
            saved,
            frame(267, 4, 251),
        ] {
            assert!(!bad.refreshes(redo));
        }
        assert!(!refreshed.refreshes(frame(0, 4, 70)));
        assert!(!frame(267, 0, 70).refreshes(frame(263, 0, 70)));
    }

    #[test]
    fn preview_ack_must_be_a_monotonic_subset_of_this_grip() {
        let mut trace = PreviewTrace::default();
        assert!(trace.confirm(None).is_err());
        assert!(trace.confirm(Some(15)).is_err());
        trace.confirm(Some(0)).unwrap();
        for stamp in [10, 20, 30] {
            trace.record(stamp).unwrap();
        }
        assert!(trace.record(30).is_err());
        assert!(trace.record(29).is_err());
        trace.confirm(Some(20)).unwrap();
        trace.confirm(Some(20)).unwrap();
        for stamp in [0, 10, 21, 31] {
            assert!(trace.confirm(Some(stamp)).is_err());
        }
        trace.confirm(Some(30)).unwrap();
    }

    #[test]
    fn preview_observer_requires_one_synchronous_y_rotation() {
        observe_proposal(2, 1, 100);
        assert_eq!(SAMPLE.take(), None);
        for (field, axis) in [(1, 1), (2, 2), (3, 1)] {
            SAMPLE.set(Some(0));
            observe_proposal(field, axis, 100);
            assert_eq!(SAMPLE.take(), None);
        }
        SAMPLE.set(Some(0));
        observe_proposal(2, 1, 100);
        assert_eq!(SAMPLE.get(), Some(100));
        observe_proposal(2, 1, 101);
        assert_eq!(SAMPLE.take(), None);
    }
}
