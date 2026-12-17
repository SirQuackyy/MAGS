//! Native GPUI hit tests for two same-named prefab instances. No OS input,
//! batch fallback, retry or automatic activation. The optional Light edit
//! requires its own one-use authorization in a disposable clone.
mod edit;
use super::*;
use crate::app::editor::components::LabDrain;
use gpui::{
    AppContext, AsyncApp, EntityInputHandler, Modifiers, MouseDownEvent, MouseMoveEvent,
    MouseUpEvent, PlatformInput, WeakEntity,
};
use std::path::Path;

const SCENE: &str = "Assets/North Pier.unity";
const QUERY: &str = "Pier Lantern";

fn marked(root: &Path) -> bool {
    root.file_name().is_some_and(|name| name == "Lab")
        && root.canonicalize().ok().as_deref() == Some(root)
        && !root.join(".git").exists()
        && std::env::var("MAGS_CHECK_INPUT").as_deref() == Ok("hierarchy-selection")
        && std::env::var("MAGS_GROUP_FIXTURE").as_deref() == Ok("pier-twins-v1")
        && std::env::var("MAGS_DISABLE_STREAM").as_deref() == Ok("1")
        && [
            ".mags-disposable",
            SCENE,
            "Assets/Lantern.prefab",
            "Assets/Editor/PierLab.cs",
            "Library/AgentBridge/heartbeat.json",
        ]
        .iter()
        .all(|name| {
            let path = root.join(name);
            path.is_file() && path.canonicalize().ok().as_ref() == Some(&path)
        })
}

impl StudioApp {
    pub(in crate::app::editor) fn check_group_selection(&mut self, cx: &mut Context<Self>) {
        let Some(root) = self.editor.lab.clone() else {
            return;
        };
        if self.backend.studio().is_some() || !marked(&root) {
            return;
        }
        self._tasks.push(cx.spawn(async move |this, cx| {
            let mut worker = None;
            let result = run(&this, cx, root, &mut worker).await;
            // "restored" only establishes a paint. An ordinary componentOverview
            // poll may still be awaiting its own response in the mailbox.
            // Ask the verified worker to finish even if a later gesture failed.
            let stopped = match worker {
                Some(owner) => owner.finish_for(&this, cx, marked).await,
                None => Err(anyhow::anyhow!("group worker was never verified")),
            };
            match (result, stopped) {
                (Ok((lab, revision, timeout)), Ok(ms)) => {
                    let clean = this.update(cx, |s, _| {
                        lab.valid(s)
                            && !s.editor.busy
                            && (timeout.is_none() || s.editor.tree.search.is_none())
                            && restored(&s.editor.state, &lab.second, revision, lab.tree)
                    });
                    if !matches!(clean, Ok(true)) {
                        eprintln!("MAGS_GROUP_FAILED selection changed during shutdown");
                    } else if let Some(paint) = timeout {
                        // This receipt permits a separate read-only closure check.
                        // It must never be interpreted as a successful comparison.
                        println!(
                            "MAGS_GROUP_ANCHOR_DRAIN {}",
                            json!({"workerClosed":true,"updatesEmpty":true,"waitMs":ms,
                                "revision":revision,"tree":lab.tree,"gestures":0,
                                "mutations":0,"readOnly":true,"anchorPaint":paint})
                        );
                        println!("MAGS_GROUP_FAILED no active fresh paint at anchor");
                    } else {
                        println!(
                            "MAGS_GROUP_DRAIN {}",
                            json!({"workerClosed":true,"updatesEmpty":true,"waitMs":ms,
                                "revision":revision,"tree":lab.tree})
                        );
                        println!("MAGS_GROUP_DONE");
                    }
                }
                (result, stopped) => {
                    if let Err(error) = result {
                        eprintln!("MAGS_GROUP_FAILED {error}");
                    }
                    if let Err(error) = stopped {
                        eprintln!("MAGS_GROUP_FAILED shutdown: {error}");
                    }
                }
            }
            cx.update(|cx| cx.quit());
        }));
    }
}

async fn wait(cx: &AsyncApp, ms: u64) {
    cx.background_executor()
        .timer(Duration::from_millis(ms))
        .await;
}

struct Lab {
    root: PathBuf,
    session: EditorSession,
    first: String,
    second: String,
    tree: u64,
}

impl Lab {
    fn valid(&self, s: &StudioApp) -> bool {
        self.valid_state(s, false)
    }
    fn valid_state(&self, s: &StudioApp, dirty: bool) -> bool {
        let e = &s.editor;
        let mut twins = e.rows.iter().filter(|r| {
            r["name"] == QUERY && r["scene"] == SCENE && r["depth"] == 1 && r["prefab"] == true
        });
        s.backend.studio().is_none()
            && s.tab == Tab::Home
            && s.editor_unobstructed()
            && e.lab.as_ref() == Some(&self.root)
            && e.link.as_ref().is_some_and(|l| l.root == self.root)
            && e.connected
            && e.modern
            && !e.capture
            && e.drag.is_none()
            && e.picture.is_none()
            && e.state["epoch"].as_str() == self.session.epoch.as_deref()
            && e.state["activeScene"] == SCENE
            && e.state["playing"] == false
            && e.state["dirty"] == dirty
            && e.state["groupSelection"] == 1
            && !e.tree.limited
            && e.tree_revision == self.tree
            && e.state["treeRevision"] == self.tree
            && twins.next().is_some_and(|r| r["id"] == self.first)
            && twins.next().is_some_and(|r| r["id"] == self.second)
            && twins.next().is_none()
            && marked(&self.root)
            && self.session.validate().is_ok_and(|h| !h.is_playing)
    }
}

fn restored(state: &Value, second: &str, revision: u64, tree: u64) -> bool {
    state["selection"]["id"] == second
        && state["selectionGroup"].is_null()
        && state["revision"] == revision
        && state["treeRevision"] == tree
        && state["dirty"] == false
}

// Count each reason separately. Never record paths, selection IDs or the
// contents of focused text controls in a failed startup diagnostic.
#[derive(Default)]
struct AnchorPaint {
    busy: u64,
    inactive: u64,
    draws: u64,
    missing_title: u64,
    missing_search: u64,
    lost_focus: u64,
}

impl AnchorPaint {
    fn evidence(&self, initial: u64, elapsed: Duration) -> Value {
        json!({"initialRevision":initial,"elapsedMs":elapsed.as_millis() as u64,
            "busy":self.busy,"inactive":self.inactive,"draws":self.draws,
            "missingTitle":self.missing_title,"missingSearch":self.missing_search,
            "lostFocus":self.lost_focus})
    }
}

fn untouched_anchor(
    state: &Value,
    second: &str,
    tree: u64,
    initial: u64,
    write: bool,
) -> Option<u64> {
    let revision = initial.checked_add(1)?;
    (!write && restored(state, second, revision, tree)).then_some(revision)
}

async fn run(
    app: &WeakEntity<StudioApp>,
    cx: &mut AsyncApp,
    root: PathBuf,
    worker: &mut Option<LabDrain>,
) -> Result<(Lab, u64, Option<Value>)> {
    let first = std::env::var("MAGS_GROUP_FIRST")?;
    let second = std::env::var("MAGS_GROUP_SECOND")?;
    let epoch = std::env::var("MAGS_GROUP_EPOCH")?;
    let pid = std::env::var("MAGS_GROUP_PID")?.parse::<u32>()?;
    let tree = std::env::var("MAGS_GROUP_TREE")?.parse::<u64>()?;
    let hold = std::env::var("MAGS_GROUP_HOLD_MS")?.parse::<u64>()?;
    ensure!(
        first != second
            && first.starts_with("GlobalObjectId_")
            && second.starts_with("GlobalObjectId_")
            && pid > 0
            && tree > 0
            && !epoch.is_empty()
            && hold <= 5000
    );
    let path = root.clone();
    let session = app
        .update(cx, |s, _| {
            s.backend
                .rt
                .spawn(async move { EditorSession::attach(&path).await.ok() })
        })?
        .await?
        .ok_or_else(|| anyhow::anyhow!("missing attached Unity lab"))?;
    ensure!(
        session.pid == pid
            && session.epoch.as_deref() == Some(epoch.as_str())
            && session.version == "6000.5.10f1"
            && session.supports("editor_objects")
    );
    let lab = Lab {
        root,
        session,
        first,
        second,
        tree,
    };
    let write = edit::enabled(&lab)?;
    let start = Instant::now();
    let (window, owner, initial) = loop {
        wait(cx, 130).await;
        ensure!(
            start.elapsed() < Duration::from_secs(20),
            "no clean, attached North Pier Hierarchy"
        );
        if let Some(result) = app.update(cx, |s, _| {
            if !lab.valid(s) {
                return None;
            }
            worker.get_or_insert_with(|| {
                LabDrain::new(lab.root.clone(), s.editor.keys.clone(), pid, epoch.clone())
            });
            if s.editor.busy || s.editor.tree.search.is_some() {
                return None;
            }
            let e = &mut s.editor;
            let handle = e.windows.main?;
            let initial = e.state["revision"].as_u64()?;
            e.object("select", json!({"id":lab.second}));
            Some((handle, e.keys.clone(), initial))
        })? {
            break result;
        }
    };
    let mut revision = 0;
    let mut original = Value::Null;
    let mut steps = vec![
        ("anchor", "search-tree", false, Modifiers::default()),
        ("find", "", false, Modifiers::default()),
        (
            "filtered",
            "tree-first",
            false,
            Modifiers {
                shift: true,
                ..Default::default()
            },
        ),
        (
            "range",
            "tree-first",
            true,
            Modifiers {
                control: true,
                ..Default::default()
            },
        ),
        (
            "removed",
            "tree-first",
            false,
            Modifiers {
                platform: true,
                ..Default::default()
            },
        ),
        (
            "added",
            if write {
                "group-lights-off"
            } else {
                "inspector-second"
            },
            true,
            Modifiers::default(),
        ),
    ];
    if write {
        steps.extend([
            ("review", "group-lights-cancel", true, Modifiers::default()),
            ("cancelled", "group-lights-off", true, Modifiers::default()),
            (
                "review-again",
                "group-lights-apply",
                true,
                Modifiers::default(),
            ),
            ("disabled", "", true, Modifiers::default()),
            ("undone", "inspector-second", true, Modifiers::default()),
        ]);
    }
    steps.push(("restored", "", false, Modifiers::default()));
    let mut paint = AnchorPaint::default();
    let mut selected_revision = None;
    for (step, target, group, modifiers) in steps {
        let start = Instant::now();
        loop {
            if step == "anchor" && start.elapsed() >= Duration::from_secs(10) {
                let evidence = paint.evidence(initial, start.elapsed());
                // The first input is below. Only this exact pre-gesture failure
                // can prove an unmodified selection and qualify for closure.
                let observed = app.update(cx, |s, _| {
                    let e = &s.editor;
                    if !lab.valid(s)
                        || e.busy
                        || e.tree.search.is_some()
                        || e.windows.main != Some(window)
                        || !Arc::ptr_eq(&e.keys, &owner)
                    {
                        return None;
                    }
                    untouched_anchor(&e.state, &lab.second, lab.tree, initial, write)
                })?;
                if let Some(revision) = observed {
                    return Ok((lab, revision, Some(evidence)));
                }
                anyhow::bail!("unconfirmed anchor timeout {evidence}");
            }
            ensure!(
                start.elapsed() < Duration::from_secs(10),
                "missing paint or response at {step}"
            );
            // The last busy paint can land after the previous click but before
            // the Unity receipt. Start a fresh paint only after that receipt,
            // and never mix bounds from two different selection revisions.
            let painted = app.update(cx, |s, cx| {
                let e = &s.editor;
                if e.busy {
                    return None;
                }
                e.lab_targets.borrow_mut().clear();
                cx.notify();
                e.state["revision"].as_u64()
            })?;
            let Some(painted) = painted else {
                paint.busy += 1;
                wait(cx, 35).await;
                continue;
            };
            if step == "anchor" {
                ensure!(
                    *selected_revision.get_or_insert(painted) == painted,
                    "anchor revision changed"
                );
                // Do not wait for the display link to schedule the first frame.
                // Bind a single fresh draw to the acknowledged selection and
                // inspect its bounds in this turn, without another Unity call.
                app.update(cx, |s, _| -> Result<()> {
                    let e = &s.editor;
                    ensure!(
                        lab.valid(s)
                            && !e.busy
                            && e.windows.main == Some(window)
                            && Arc::ptr_eq(&e.keys, &owner)
                            && e.tree.search.is_none()
                            && restored(&e.state, &lab.second, painted, lab.tree),
                        "owner or selection changed before anchor paint"
                    );
                    Ok(())
                })??;
                let active = cx.update_window(window, |_, w, app| -> Result<bool> {
                    if !w.is_window_active() || app.active_window() != Some(window) {
                        return Ok(false);
                    }
                    ensure!(
                        w.pending_input().is_none() && !w.modifiers().modified(),
                        "pending input at anchor"
                    );
                    w.refresh();
                    w.draw(app).clear(app);
                    Ok(true)
                })??;
                if !active {
                    paint.inactive += 1;
                    wait(cx, 75).await;
                    continue;
                }
                paint.draws += 1;
            } else {
                wait(cx, 160).await;
            }
            let ready=app.update(cx,|s,cx|->Result<_>{
                let e=&s.editor;
                if e.busy{ensure!(step!="anchor","editor became busy during anchor paint");return Ok(None);}
                ensure!(lab.valid_state(s,step=="disabled") && e.windows.main==Some(window) &&
                    Arc::ptr_eq(&e.keys,&owner),"lab changed at {step}");
                let field=e.tree.search.clone();
                let query=field.as_ref().map(|f|f.read(cx).text.as_str());
                let expected=match step {"anchor"=>None,"find"=>Some(""),_=>Some(QUERY)};
                ensure!(query==expected,"filter changed at {step}");
                let rows=members(&e.state);
                let selected=&e.state["selection"];
                ensure!(if group {
                    rows.len()==2 && contains(&e.state,&lab.first) && contains(&e.state,&lab.second) &&
                    selected.is_null() && e.state["inspector"].is_null()
                } else {
                    e.state["selectionGroup"].is_null() && selected["id"]==lab.second
                },"unexpected selection at {step}");
                let current=e.state["revision"].as_u64().ok_or_else(||anyhow::anyhow!("missing revision"))?;
                ensure!(if matches!(step,"find"|"filtered"|"review"|"cancelled"|"review-again"){current==revision}else{current>revision},"unexpected revision at {step}");
                ensure!(current==painted,"selection changed during paint at {step}");
                if write && group && step!="range" {
                    if step=="added" && original.is_null() {original=e.state["selectionGroup"].clone();}
                    edit::verify(e,&lab,step,&original)?;
                }
                let hits=e.lab_targets.borrow();
                let summary=hits.get("group-summary").is_some_and(|b|b.size.width>px(30.) && b.size.height>px(5.));
                let single=hits.get("single-object-title").is_some_and(|b|b.size.width>px(30.) && b.size.height>px(5.));
                if !group && (!single || summary || hits.contains_key("group-object-title")
                    || hits.contains_key("inspector-first") || hits.contains_key("inspector-second")) {
                    if step=="anchor" {paint.missing_title+=1;}
                    e.components.scroll.scroll_to_top_of_item(0);
                    cx.notify();
                    return Ok(None);
                }
                if group && single {return Ok(None);}
                if step=="range" && !summary {e.components.scroll.scroll_to_top_of_item(0);cx.notify();return Ok(None);}
                let hit=hits.get(target).copied();
                if !target.is_empty() && hit.is_none() {
                    if step=="anchor" {paint.missing_search+=1;}
                    if target=="inspector-second" {e.components.scroll.scroll_to_bottom();cx.notify();}
                    if target.starts_with("group-lights-") {e.components.scroll.scroll_to_top_of_item(0);cx.notify();}
                    return Ok(None);
                }
                if let Some(hit)=hit {
                    if target.starts_with("tree-") {
                        ensure!(e.tree.scroll.bounds().contains(&hit.center()),"Hierarchy target outside pane");
                    } else if (target.starts_with("inspector-") || target.starts_with("group-lights-")) && !e.components.scroll.bounds().contains(&hit.center()) {
                        if hit.center().y<e.components.scroll.bounds().origin.y {e.components.scroll.scroll_to_top_of_item(0);}
                        else {e.components.scroll.scroll_to_bottom();}
                        cx.notify();
                        return Ok(None);
                    }
                }
                let comparison=light_values::read(rows).map(|values|values.observation(
                    hits.get("group-light-comparison").is_some_and(|b|
                        b.size.width>=px(145.) && b.size.height>=px(16.) && e.components.scroll.bounds().contains(&b.center()))));
                let report=json!({"step":step,"lightComparison":comparison,"revision":current,"tree":lab.tree,"query":query,
                    "dirty":e.state["dirty"],"selection":selected,"group":e.state["selectionGroup"],"summary":summary,"single":single,"paintRevision":painted,
                    "position":group.then(||(0..3).map(|i|number(rows,"position",Some(i))).collect::<Vec<_>>()),
                    "review":e.tree.light_review.as_ref().is_some_and(|r|r.current(e)),
                    "light":group.then(||number(rows,"light",None))});
                Ok(Some((current,report,hit,field)))
            })??;
            let Some((current, mut report, hit, field)) = ready else {
                if step == "anchor" {
                    wait(cx, 55).await;
                }
                continue;
            };
            if !cx.update_window(window, |_, w, cx| {
                w.is_window_active() && cx.active_window() == Some(window)
            })? {
                ensure!(step == "anchor", "window inactive at {step}");
                paint.lost_focus += 1;
                wait(cx, 75).await;
                continue;
            }
            if step == "anchor" {
                report["anchorPaint"] = paint.evidence(initial, start.elapsed());
            }
            if matches!(step, "range" | "review-again" | "undone") && hold > 0 {
                if step == "range" {
                    println!("MAGS_GROUP_PREVIEW {hold}");
                } else if step == "undone" {
                    println!("MAGS_GROUP_LIGHT_RESTORED {hold}");
                } else {
                    println!("MAGS_GROUP_LIGHT_PREVIEW {hold}");
                }
                wait(cx, hold).await;
                app.update(cx, |s, cx| -> Result<()> {
                    ensure_ready(s, &lab, window, &owner, current)?;
                    let e = &s.editor;
                    if matches!(step, "review-again" | "undone") {
                        edit::verify(e, &lab, step, &original)?;
                    }
                    ensure!(
                        e.tree
                            .search
                            .as_ref()
                            .is_some_and(|f| f.read(cx).text == QUERY)
                            && e.lab_targets.borrow().get(target).copied() == hit,
                        "layout or filter changed during preview"
                    );
                    Ok(())
                })??;
            }
            println!("MAGS_GROUP_STATE {report}");
            revision = current;
            if step == "restored" {
                break;
            }
            cx.update_window(window, |_, w, cx| -> Result<()> {
                let active = |w: &Window, cx: &gpui::App| {
                    w.is_window_active() && cx.active_window() == Some(window)
                };
                ensure!(
                    active(w, cx) && w.pending_input().is_none(),
                    "inactive window or pending input at {step}"
                );
                if step == "find" {
                    let field = field.ok_or_else(|| anyhow::anyhow!("missing filter"))?;
                    ensure!(
                        field.read(cx).focus_handle().is_focused(w)
                            && !field.read(cx).composition_pending()
                    );
                    field.update(cx, |f, cx| f.replace_text_in_range(None, QUERY, w, cx));
                    ensure!(field.read(cx).text == QUERY && !field.read(cx).composition_pending());
                    println!("MAGS_GROUP_TEXT filter");
                    return Ok(());
                }
                if step == "disabled" {
                    let source = app.upgrade().ok_or_else(|| anyhow::anyhow!("lost app"))?;
                    let s = source.read(cx);
                    ensure!(
                        s.editor.panel == Panel::Inspector
                            && s.focus.is_focused(w)
                            && !w.modifiers().modified()
                            && !s.editor.busy
                            && s.editor.state["revision"] == current
                            && s.editor_unobstructed()
                    );
                    edit::verify(&s.editor, &lab, step, &original)?;
                    println!("MAGS_GROUP_LIGHT_KEY ctrl-z");
                    w.dispatch_keystroke(gpui::Keystroke::parse("ctrl-z").unwrap(), cx);
                    return Ok(());
                }
                let hit = hit.ok_or_else(|| anyhow::anyhow!("missing click target"))?;
                let at = hit.center();
                let size = w.viewport_size();
                ensure!(
                    at.x > px(1.)
                        && at.y > px(1.)
                        && at.x < size.width
                        && at.y < size.height
                        && hit.size.height >= px(8.)
                );
                if target == "group-lights-apply" {
                    edit::issue(&lab)?;
                }
                println!(
                    "MAGS_GROUP_CLICK {target} shift={} ctrl={} cmd={}",
                    modifiers.shift, modifiers.control, modifiers.platform
                );
                w.dispatch_event(
                    PlatformInput::MouseMove(MouseMoveEvent {
                        position: at,
                        pressed_button: None,
                        modifiers,
                    }),
                    cx,
                );
                ensure!(active(w, cx));
                w.dispatch_event(
                    PlatformInput::MouseDown(MouseDownEvent {
                        position: at,
                        button: MouseButton::Left,
                        click_count: 1,
                        modifiers,
                        first_mouse: false,
                    }),
                    cx,
                );
                ensure!(active(w, cx));
                w.dispatch_event(
                    PlatformInput::MouseUp(MouseUpEvent {
                        position: at,
                        button: MouseButton::Left,
                        click_count: 1,
                        modifiers,
                    }),
                    cx,
                );
                ensure!(active(w, cx));
                Ok(())
            })??;
            break;
        }
    }
    Ok((lab, revision, None))
}

fn ensure_ready(
    s: &StudioApp,
    lab: &Lab,
    window: gpui::AnyWindowHandle,
    owner: &Arc<AtomicU8>,
    revision: u64,
) -> Result<()> {
    let e = &s.editor;
    ensure!(
        lab.valid(s)
            && !e.busy
            && e.windows.main == Some(window)
            && Arc::ptr_eq(&e.keys, owner)
            && e.state["revision"] == revision
            && contains(&e.state, &lab.first)
            && contains(&e.state, &lab.second)
    );
    Ok(())
}

#[cfg(test)]
#[test]
fn comparison_drain_rechecks_the_exact_clean_single_selection() {
    let state = json!({"selection":{"id":"second","name":QUERY},"selectionGroup":null,
        "revision":17,"treeRevision":3,"dirty":false});
    assert!(restored(&state, "second", 17, 3));
    assert_eq!(untouched_anchor(&state, "second", 3, 16, false), Some(17));
    for (initial, write) in [(16, true), (17, false), (15, false), (u64::MAX, false)] {
        assert_eq!(untouched_anchor(&state, "second", 3, initial, write), None);
    }
    for (path, value) in [
        ("/selection/id", json!("first")),
        ("/selectionGroup", json!({"count":2})),
        ("/revision", json!(18)),
        ("/treeRevision", json!(4)),
        ("/dirty", json!(true)),
    ] {
        let mut changed = state.clone();
        *changed.pointer_mut(path).unwrap() = value;
        assert!(!restored(&changed, "second", 17, 3), "{path}");
        assert_eq!(untouched_anchor(&changed, "second", 3, 16, false), None);
    }
}
