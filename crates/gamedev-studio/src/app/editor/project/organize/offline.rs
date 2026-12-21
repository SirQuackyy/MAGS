//! Recreate a delayed mouse-up on a replacement Move review. Only the
//! explicitly marked synthetic protocol peer may receive these inputs.
use super::*;
use anyhow::Context as _;
use gpui::{
    AppContext, EntityInputHandler, Keystroke, MouseDownEvent, MouseMoveEvent, MouseUpEvent,
    Pixels, PlatformInput, Point, Stateful,
};

const SOURCE: &str = "Assets/01 Amber.png";
const TAKEN: &str = "02 Occupied.png";
const DRAFT: &str = "03 Signal.png";
const FINAL: &str = "04 Glow.png";
const EPOCH: &str = "project-move-offline";
const VERSION: &str = "Project move fixture";
type Position = Point<Pixels>;
pub(super) type Hit = std::rc::Rc<std::cell::Cell<Option<(MoveControls, Position)>>>;

fn isolated(root: &Path, nonce: &str) -> bool {
    root.canonicalize().ok().as_deref() == Some(root)
        && root
            .file_name()
            .is_some_and(|v| v == "Project Move Fixture")
        && root.join(".mags-disposable").is_file()
        && !root.join("ProjectSettings").exists()
        && !root.join(".git").exists()
        && nonce.len() == 32
        && nonce.bytes().all(|b| b.is_ascii_hexdigit())
        && std::fs::read_to_string(root.join(".mags-offline-move"))
            .as_deref()
            .ok()
            == Some(nonce)
        && std::env::var("MAGS_DISABLE_STREAM").as_deref() == Ok("1")
        && studio_core::config::studio_config_dir()
            == Some(root.join("Library/Preferences/gamedev-studio"))
}

impl MoveForm {
    pub(super) fn measure_offline_move(&self, button: Stateful<Div>) -> Stateful<Div> {
        if self.origin.lab.is_none()
            || self.review.is_none()
            || std::env::var("MAGS_CHECK_INPUT").as_deref() != Ok("asset-move-offline")
        {
            return button;
        }
        let hit = self.offline_hit.clone();
        let controls = self.controls;
        button.relative().child(
            gpui::canvas(
                |_, _, _| {},
                move |bounds, _, _, _| {
                    hit.set(Some((controls, bounds.center())));
                },
            )
            .absolute()
            .left_0()
            .top_0()
            .size_full(),
        )
    }
}

impl StudioApp {
    pub(in crate::app::editor) fn check_offline_move(&mut self, cx: &mut Context<Self>) {
        let (Some(root), Ok(nonce)) = (self.editor.lab.clone(), std::env::var("MAGS_MOVE_NONCE"))
        else {
            return;
        };
        if self.backend.studio().is_some() || !isolated(&root, &nonce) {
            return;
        }
        self._tasks.push(cx.spawn(async move |this, cx| {
            if let Err(error) = replay(&this, cx, &root, &nonce).await {
                println!("MAGS_MOVE_OFFLINE_FAILED {error}");
            }
            cx.update(|cx| cx.quit());
        }));
    }
}

fn session(s: &StudioApp, root: &Path, nonce: &str) -> bool {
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
        && e.version == VERSION
        && e.state["fixtureNonce"] == nonce
        && e.asset_epoch().as_deref() == Some(EPOCH)
        && e.state["dirty"] == false
        && e.drag.is_none()
        && !e.capture
        && e.camera_drag.is_none()
}

fn mouse(w: &mut Window, cx: &mut gpui::App, position: Position, down: bool, up: bool) {
    let button = MouseButton::Left;
    if down {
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
    }
    if up {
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
}

fn moving(w: &mut Window, cx: &mut gpui::App, position: Position) {
    w.dispatch_event(
        PlatformInput::MouseMove(MouseMoveEvent {
            position,
            pressed_button: Some(MouseButton::Left),
            modifiers: Default::default(),
        }),
        cx,
    );
}

async fn pivot_replay(
    this: &gpui::WeakEntity<StudioApp>,
    cx: &mut gpui::AsyncApp,
    root: &Path,
    nonce: &str,
    window: gpui::AnyWindowHandle,
) -> Result<()> {
    let steps = [
        ("project-pivot", None),
        ("pivot-image", Some([0.5, 0.5])),
        ("pivot-feet", Some([0.25, 0.75])),
        ("pivot-center", Some([0.5, 0.])),
        ("pivot-done", Some([0.5, 0.5])),
        ("closed", None),
    ];
    for (name, expected) in steps {
        this.update(cx, |s, cx| {
            s.editor.lab_targets.borrow_mut().clear();
            cx.notify();
        })?;
        cx.background_executor()
            .timer(Duration::from_millis(300))
            .await;
        let point = this.update(cx, |s, _| -> Result<Option<Position>> {
            let e = &s.editor;
            ensure!(
                session(s, root, nonce)
                    && e.project_focused()
                    && !e.busy
                    && e.project.form.is_none()
                    && e.project.moving.is_none()
                    && e.project.selected() == Some(Path::new(SOURCE)),
                "changed pivot owner"
            );
            let p = e.project.peek.as_ref().context("no pivot preview")?;
            let actual = p.pivot_sample();
            ensure!(
                match (actual, expected) {
                    (None, None) => true,
                    (Some([x, y]), Some([a, b])) => (x - a).abs() < 0.001 && (y - b).abs() < 0.001,
                    _ => false,
                },
                "wrong draft at {name}"
            );
            println!("MAGS_PIVOT {}", json!({"step":name,"value":actual}));
            if name == "closed" {
                return Ok(None);
            }
            let b = e
                .lab_targets
                .borrow()
                .get(name)
                .copied()
                .context("missing painted pivot control")?;
            let at = if name == "pivot-image" {
                gpui::point(
                    b.origin.x + b.size.width * 0.25,
                    b.origin.y + b.size.height * 0.25,
                )
            } else {
                b.center()
            };
            Ok(Some(at))
        })??;
        if name == "pivot-feet" {
            cx.background_executor()
                .timer(Duration::from_millis(2700))
                .await;
        }
        if let Some(point) = point {
            ensure!(
                this.update(cx, |s, _| session(s, root, nonce)
                    && s.editor.project_focused())?,
                "pivot session changed"
            );
            cx.update_window(window, |_, w, cx| -> Result<()> {
                let sz = w.viewport_size();
                ensure!(
                    w.is_window_active()
                        && point.x > px(0.)
                        && point.y > px(0.)
                        && point.x < sz.width
                        && point.y < sz.height,
                    "pivot control clipped"
                );
                mouse(w, cx, point, true, true);
                Ok(())
            })??;
        }
    }
    Ok(())
}

async fn drop_on_folder(
    this: &gpui::WeakEntity<StudioApp>,
    cx: &mut gpui::AsyncApp,
    root: &Path,
    nonce: &str,
    window: gpui::AnyWindowHandle,
) -> Result<()> {
    let (source, target) = this.update(cx, |s, _| -> Result<_> {
        let e = &s.editor;
        ensure!(
            session(s, root, nonce) && e.project.form.is_none() && e.project_focused(),
            "drop scope changed"
        );
        Ok((
            e.asset_replay_point(SOURCE).context("missing source")?,
            e.project.drop_hit.get().context("missing folder target")?,
        ))
    })??;
    ensure!(source != target, "overlapping drop targets");
    for phase in 0..5 {
        ensure!(
            this.update(cx, |s, _| session(s, root, nonce))?,
            "lost drop session"
        );
        cx.update_window(window, |_, w, cx| -> Result<()> {
            ensure!(w.is_window_active(), "lost drop focus");
            match phase {
                0 => mouse(w, cx, source, true, false),
                1 => moving(w, cx, gpui::point(source.x + px(12.), source.y)),
                2 | 3 => moving(w, cx, target),
                _ => mouse(w, cx, target, false, true),
            }
            Ok(())
        })??;
        cx.background_executor()
            .timer(Duration::from_millis(140))
            .await;
    }
    let field = this.update(cx, |s, cx| -> Result<_> {
        let e = &s.editor;
        let f = e
            .project
            .form
            .as_ref()
            .context("drop did not open move form")?;
        ensure!(
            session(s, root, nonce)
                && f.window == window
                && f.source == Path::new(SOURCE)
                && f.field.read(cx).text == "Props/01 Amber.png"
                && !f.checking
                && !f.committing
                && f.review.is_none(),
            "incorrect or committed drop draft"
        );
        Ok(f.field.clone())
    })??;
    println!("MAGS_FOLDER_DROP draft Props/01 Amber.png");
    cx.background_executor()
        .timer(Duration::from_millis(2200))
        .await;
    ensure!(
        this.update(cx, |s, _| session(s, root, nonce))?,
        "project changed before cancellation"
    );
    cx.update_window(window, |_, w, cx| -> Result<()> {
        ensure!(
            w.is_window_active() && field.read(cx).focus_handle().is_focused(w),
            "lost draft focus"
        );
        w.dispatch_keystroke(Keystroke::parse("escape").unwrap(), cx);
        Ok(())
    })??;
    cx.background_executor()
        .timer(Duration::from_millis(300))
        .await;
    ensure!(
        this.update(cx, |s, _| session(s, root, nonce)
            && s.editor.project.form.is_none()
            && s.editor.project.selected() == Some(Path::new(SOURCE))
            && s.editor.project.moving.is_none())?,
        "drop cancellation failed"
    );
    println!("MAGS_FOLDER_DROP cancelled");
    Ok(())
}

async fn replay(
    this: &gpui::WeakEntity<StudioApp>,
    cx: &mut gpui::AsyncApp,
    root: &Path,
    nonce: &str,
) -> Result<()> {
    let start = Instant::now();
    let folder = std::env::var("MAGS_MOVE_DROP").as_deref() == Ok("1");
    let (window, pane, prompt, channel) = loop {
        cx.background_executor()
            .timer(Duration::from_millis(100))
            .await;
        ensure!(
            start.elapsed() < Duration::from_secs(12),
            "no isolated move fixture"
        );
        if let Some(setup) = this.update(cx, |s, _| {
            let e = &s.editor;
            if !session(s, root, nonce)
                || e.project.refreshing.is_some()
                || e.files.len() != if folder { 3 } else { 2 }
                || e.busy
            {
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
    let activation = Instant::now();
    while !cx.update_window(window, |_, w, _| w.is_window_active() && pane.is_focused(w))? {
        ensure!(
            activation.elapsed() < Duration::from_secs(5),
            "inactive window"
        );
        cx.background_executor()
            .timer(Duration::from_millis(80))
            .await;
    }
    let mut held = None;
    let steps = [
        "ctrl-5",
        "select",
        "focus-field",
        "wrong-f2",
        "focus-pane",
        "f2",
        "collision-path",
        "collision-review",
        "edited-path",
        "draft-review",
        "hold-old",
        "escape",
        "new-form",
        "final-path",
        "final-review",
        "release-old",
        "guard",
        "accept",
        "receipt",
        "finish",
    ];
    for (i, step) in steps.into_iter().enumerate() {
        let start = Instant::now();
        let (input, point, mut row) = loop {
            cx.background_executor()
                .timer(Duration::from_millis(190))
                .await;
            ensure!(
                start.elapsed() < Duration::from_secs(7),
                "timeout before {step}"
            );
            let result=this.update(cx,|s,cx| -> Result<Option<_>> {
                let e=&s.editor;
                ensure!(session(s,root,nonce) && channel.upgrade().is_some_and(|tx| e.link.as_ref().is_some_and(|l|tx.same_channel(&l.send))),"session changed before {step}");
                let b=&e.project;
                let form=b.form.as_ref();
                let busy=e.busy || b.moving.is_some() || b.refreshing.is_some() || form.is_some_and(|f|f.committing||f.checking);
                if busy { return Ok(None) }
                if i>0 { ensure!(e.project_focused(),"wrong panel at {step}") }
                let selected=b.selected().map(wire);
                let ready=b.peek.as_ref().is_some_and(|p|p.sample(cx).0=="image" && p.can_rename());
                if (2..=17).contains(&i) && !ready {return Ok(None)}
                if (2..=17).contains(&i) {ensure!(selected.as_deref()==Some(SOURCE),"unexpected selection before {step}")}
                let review=form.and_then(|f|f.review.as_ref()).and_then(|r|r["plan"]["destination"].as_str());
                let collision=form.is_some_and(|f|f.notice.contains("occupied"));
                let confirmed=e.message=="Moved to Assets/04 Glow.png";
                let unconfirmed=e.message.contains("Move unconfirmed");
                if i>=18 && !(confirmed && ready || unconfirmed) {return Ok(None)}
                if i==8 && !collision {return Ok(None)}
                if (10..=11).contains(&i) && review!=Some("Assets/03 Signal.png") {return Ok(None)}
                if (15..=17).contains(&i) && review!=Some("Assets/04 Glow.png") {return Ok(None)}
                let point=if step=="select" {e.asset_replay_point(SOURCE)} else {
                    form.and_then(|f|f.offline_hit.get().filter(|(id,_)|*id==f.controls).map(|(_,p)|p))
                };
                if matches!(step,"select"|"hold-old"|"release-old"|"accept") && point.is_none(){return Ok(None)}
                let field=form.map(|f|f.field.clone());
                let row=json!({"i":i,"step":step,"busy":busy,"dirty":e.state["dirty"],"selected":selected,
                    "form":form.is_some(),"field":field.as_ref().map(|f|f.entity_id().as_u64()),
                    "generation":form.map(|f|f.controls.0),"review":review,"collision":collision,
                    "confirmed":confirmed,"unconfirmed":unconfirmed,
                    "hit":point.map(|p|[f32::from(p.x),f32::from(p.y)])});
                Ok(Some((field,point,row)))
            })??;
            if let Some(result) = result {
                break result;
            }
        };
        if i == 2 && std::env::var("MAGS_MOVE_PIVOT").as_deref() == Ok("1") {
            return pivot_replay(this, cx, root, nonce, window).await;
        }
        if folder && i == 2 {
            return drop_on_folder(this, cx, root, nonce, window).await;
        }
        cx.update_window(window, |_, w, cx| -> Result<()> {
            let prompt_focus = prompt.read(cx).focus_handle();
            let focus = if pane.is_focused(w) {
                "pane"
            } else if prompt_focus.is_focused(w) {
                "prompt"
            } else if input
                .as_ref()
                .is_some_and(|f| f.read(cx).focus_handle().is_focused(w))
            {
                "edit"
            } else {
                "other"
            };
            let expected = match i {
                3 | 4 => "prompt",
                6..=9 | 13 | 14 => "edit",
                _ => "pane",
            };
            ensure!(
                w.is_window_active() && focus == expected,
                "wrong focus before {step}: {focus}"
            );
            row["active"] = w.is_window_active().into();
            row["focus"] = focus.into();
            println!("MAGS_MOVE_OFFLINE {row}");
            match step {
                "focus-field" => w.focus(&prompt_focus, cx),
                "focus-pane" => w.focus(&pane, cx),
                "select" | "accept" => mouse(w, cx, point.unwrap(), true, true),
                "hold-old" => {
                    held = point;
                    mouse(w, cx, point.unwrap(), true, false)
                }
                "release-old" => {
                    ensure!(held.is_some() && held == point, "replacement control moved");
                    mouse(w, cx, held.take().unwrap(), false, true);
                }
                "collision-path" | "edited-path" | "final-path" => {
                    let Some(field) = input.as_ref() else {
                        anyhow::bail!("no move field")
                    };
                    let text = match step {
                        "collision-path" => TAKEN,
                        "edited-path" => DRAFT,
                        _ => FINAL,
                    };
                    field.update(cx, |f, cx| {
                        f.replace_text_in_range(
                            Some(0..f.text.encode_utf16().count()),
                            text,
                            w,
                            cx,
                        );
                    })
                }
                "guard" | "receipt" | "finish" => (),
                other => {
                    let key = match other {
                        "new-form" | "wrong-f2" => "f2",
                        "collision-review" | "draft-review" | "final-review" => "enter",
                        _ => other,
                    };
                    w.dispatch_keystroke(Keystroke::parse(key).unwrap(), cx);
                }
            }
            Ok(())
        })??;
    }
    Ok(())
}
