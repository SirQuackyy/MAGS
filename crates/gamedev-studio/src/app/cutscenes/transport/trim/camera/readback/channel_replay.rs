//! Disconnected development fixture. Only the two read receipts and the delayed
//! callback are injected. Never request a Unity read, install a draft or save.
use super::*;
use gpui::{AnyWindowHandle, AppContext, AsyncApp, WeakEntity};
use std::time::Duration;

#[derive(Clone, Copy)]
enum Input {
    Click(usize),
    Plot(f32, f32),
    Compare,
    Obsolete,
    Mismatch,
    Observe,
}

fn graph() -> bool {
    std::env::var("MAGS_CAMERA_GRAPH").as_deref() == Ok("1")
}

fn filter_keys() -> bool {
    std::env::var("MAGS_CAMERA_KEY_FILTER").as_deref() == Ok("1")
}

fn receipt(c: &Session) -> Option<CameraValues> {
    let mut keys = c.frame.keys.clone();
    if keys.len() != 3 || c.frame.interpolation != CameraInterpolation::Linear {
        return None;
    }
    keys[0].offset[0] = 5.;
    keys[1].offset[1] = -2.;
    keys[1].t = 1.5;
    keys[2].offset[2] = 12.;
    if filter_keys() {
        // A second key on the same axis distinguishes per-key inclusion
        // from simply turning off Y for the entire shot.
        keys[2].offset[1] = 4.;
    }
    Some(CameraValues {
        epoch: "disconnected".into(),
        revision: "a".repeat(64),
        scene_path: "Offline fixture · simulated Unity reply".into(),
        plan_sha256: cutscene::plan_digest(&c.original).ok()?,
        shot: "approach".into(),
        position_curve: CameraCurveRead::Hold,
        keys,
    })
}

struct Observation {
    window: AnyWindowHandle,
    point: gpui::Point<Pixels>,
    token: Option<Arc<()>>,
    state: serde_json::Value,
    reply: Option<(Request, CameraValues)>,
}

fn observe(
    app: &StudioApp,
    step: &str,
    input: Input,
    previous: Option<&Arc<()>>,
) -> Option<Observation> {
    let (window, scene) = app.trim_lab_window()?;
    app.story_lab_window(".mags-camera-channels")?;
    let ui = &app.cutscene_ui;
    let t = &ui.transport;
    let (root, rel, plan) = t.source.as_ref()?;
    let shot = plan.shots.first()?;
    let doc = ui.revision.as_ref()?;
    if !scene
        || (graph()
            && (!filter_keys()
                || !root
                    .join(".mags-camera-graph")
                    .symlink_metadata()
                    .is_ok_and(|s| s.is_file() && s.len() == 0)))
        || app.palette_open
        || ui.busy.is_some()
        || t.mix.open
        || t.started.is_some()
        || t.dragging
        || root != &PathBuf::from(std::env::var_os("MAGS_EDITOR_LAB")?)
        || root.canonicalize().ok()?.as_path() != root
        || root.file_name()?.to_str()? != "Project"
        || [".git", "ProjectSettings", ".mags-camera-test"]
            .iter()
            .any(|m| root.join(m).symlink_metadata().is_ok())
        || [
            ".mags-disposable",
            ".mags-trim-test",
            ".mags-camera-channels",
        ]
        .iter()
        .any(|m| {
            !root
                .join(m)
                .symlink_metadata()
                .is_ok_and(|s| s.is_file() && s.len() == 0)
        })
        || rel != "Design/cutscenes/pier-lights.toml"
        || !ui.current(doc)
        || !doc.matches_disk()
        || plan.name != "pier-lights"
        || plan.shots.len() != 3
        || shot.id != "approach"
        || t.shot() != 0
    {
        return None;
    }
    let draft = t.draft.as_ref();
    let c = draft.and_then(Draft::camera);
    let review = c.and_then(|c| c.review.as_ref());
    if draft.is_some_and(|d| d.stale)
        || c.is_some() != draft.is_some()
        || c.is_some() != !matches!(step, "open" | "finish")
        || review.is_some() != !matches!(step, "open" | "seed" | "discard" | "finish")
        || c.is_some_and(|c| {
            c.index != 0
                || c.exact.is_some()
                || c.read_watch.is_some()
                || c.frame.imported.is_some()
                || c.modified(&c.frame)
                || !c.redo.is_empty()
                || !c.undo.is_empty()
        })
    {
        return None;
    }
    let point = match input {
        Input::Click(slot) => t.targets.get(slot)?.get()?.center(),
        Input::Plot(seconds, y) => {
            let b = c?.ruler.get()?;
            let width = f32::from(b.size.width);
            if !graph() || width < 140. || b.size.height != px(128.) {
                return None;
            }
            // Fixed 2.4 s fixture. Independent of the product's projection
            // and hit-test helpers, including the three axis ranges.
            let p = point(
                b.origin.x + px(6. + seconds / 2.4 * (width - 12.)),
                b.origin.y + px(y),
            );
            let mask = app.nav.sections.scroll.bounds();
            if p.x <= mask.origin.x + px(2.)
                || p.x >= mask.origin.x + mask.size.width - px(2.)
                || p.y <= mask.top() + px(2.)
                || p.y >= mask.bottom() - px(2.)
            {
                return None;
            }
            p
        }
        _ => point(px(0.), px(0.)),
    };
    let reply = match input {
        Input::Compare => Some((Request::Compare, receipt(c?)?)),
        Input::Mismatch => {
            // Only an excluded edit changes. Even the epoch and digest
            // match, so the FULL source is required to reject it.
            let mut fresh = receipt(c?)?;
            let r = review?;
            if r.frame.imported.as_deref() != Some(&fresh) || r.frame.keys[0].offset[0] != 0. {
                return None;
            }
            if filter_keys() {
                if !r.skipping_keys()
                    || r.frame.keys[1].offset[1] != -2.
                    || r.frame.keys[2].offset[1] != 2.
                {
                    return None;
                }
                fresh.keys[2].offset[1] = 6.;
            } else {
                fresh.keys[0].offset[0] = 9.;
            }
            Some((Request::Accept, fresh))
        }
        _ => None,
    };
    let mut state = serde_json::json!({
        "before":step, "scene":scene, "shot":shot.id, "plan":shot.camera.keys,
        "draft":c.map(|c|&c.frame.keys), "replaced":previous.is_some_and(|old|!t.current_camera(old)),
        "notice":t.notice, "reply":reply.as_ref().map(|(_,s)|&s.keys),
        "preview":review.map(|r|serde_json::json!({
            "keys":r.frame.keys, "clip":r.projected, "curve":r.frame.interpolation.name(),
            "raw":r.frame.imported.as_ref().map(|s|&s.keys), "partial":r.partial(),
            "changes":r.changes, "at":r.at, "selected":r.frame.selected, "cursor":r.frame.cursor,
            "sample":r.frame.sample(0.6)
        }))
    });
    if let Input::Plot(..) = input {
        let b = c?.ruler.get()?;
        state["plot"] = serde_json::json!({
            "width": f32::from(b.size.width), "height": f32::from(b.size.height),
            "x": f32::from(point.x - b.origin.x), "y": f32::from(point.y - b.origin.y)
        });
    }
    // The normal key panel reuses several slot numbers. A new panel must
    // actually paint before an input can target any of those coordinates.
    if matches!(input, Input::Compare | Input::Click(2)) {
        for cell in &t.targets {
            cell.set(None);
        }
    }
    Some(Observation {
        window,
        point,
        token: c.map(|c| c.revision.clone()),
        state,
        reply,
    })
}

// The last control can be below the dock's clip edge, especially after a
// warning. Only scroll before dispatch. Never retry a click or assume that an
// earlier paint's coordinates are still on screen.
fn target(t: &Transport, input: Input) -> Option<&Cell<Option<Bounds<Pixels>>>> {
    match input {
        Input::Click(slot) => Some(t.targets.get(slot)?.as_ref()),
        Input::Plot(..) => Some(t.draft.as_ref()?.camera()?.ruler.as_ref()),
        _ => None,
    }
}

async fn reveal(this: &WeakEntity<StudioApp>, cx: &mut AsyncApp, input: Input) -> Option<()> {
    for attempt in 0..12 {
        this.update(cx, |app, cx| {
            app.trim_lab_window()?;
            app.story_lab_window(".mags-camera-channels")?;
            target(&app.cutscene_ui.transport, input)?.set(None);
            cx.notify();
            Some(())
        })
        .ok()??;
        cx.background_executor()
            .timer(Duration::from_millis(125))
            .await;
        let (hit, scroll) = this
            .update(cx, |app, _| {
                (
                    target(&app.cutscene_ui.transport, input).and_then(Cell::get),
                    app.nav.sections.scroll.clone(),
                )
            })
            .ok()?;
        let mask = scroll.bounds();
        if mask.size.width <= px(110.) || mask.size.height <= px(48.) {
            return None;
        }
        if let Some(bounds) = hit {
            let p = bounds.center();
            if bounds.size.width > px(8.)
                && bounds.size.height > px(8.)
                && p.x > mask.origin.x + px(4.)
                && p.x < mask.origin.x + mask.size.width - px(4.)
                && bounds.top() > mask.top()
                && bounds.bottom() < mask.bottom()
            {
                return Some(());
            }
        }
        let offset = scroll.offset();
        let y = if let Some(bounds) = hit {
            offset.y + mask.center().y - bounds.center().y
        } else if attempt == 0 {
            px(0.)
        } else {
            offset.y - mask.size.height * 0.55
        };
        scroll.set_offset(point(
            offset.x,
            px(f32::from(y).clamp(-f32::from(scroll.max_offset().y), 0.)),
        ));
    }
    None
}

pub(in crate::app::cutscenes::transport::trim) async fn run(
    this: WeakEntity<StudioApp>,
    cx: &mut AsyncApp,
) {
    use Input::*;
    let hold = std::env::var("MAGS_CAMERA_PREVIEW_SECONDS")
        .ok()
        .and_then(|n| n.parse::<u64>().ok())
        .unwrap_or(3)
        .clamp(1, 15);
    let mut previous = None;
    let steps: &[(&str, Input)] = if graph() {
        &[
            ("open", Click(8)),
            ("seed", Compare),
            ("omit-curve", Click(13)),
            ("omit-time", Click(12)),
            ("unity-end", Plot(2.4, 99.)),
            ("script-middle", Plot(1.2, 63.)),
            ("only-middle", Click(16)),
            ("obsolete-key", Obsolete),
            ("skipped-end", Plot(2.4, 99.)),
            ("unity-middle", Plot(1.5, 85.)),
            ("miss", Plot(0.6, 74.)),
            ("script-first", Plot(0., 49.)),
            ("draft-middle", Plot(1.2, 85.)),
            ("graph-preview", Observe),
            ("next", Plot(0., 27.)),
            ("mismatch", Mismatch),
            ("blocked", Plot(2.4, 99.)),
            ("back", Click(2)),
            ("discard", Click(20)),
            ("finish", Observe),
        ]
    } else if filter_keys() {
        &[
            ("open", Click(8)),
            ("seed", Compare),
            ("omit-curve", Click(13)),
            ("skip-key", Click(15)),
            ("obsolete-key", Obsolete),
            ("next-key", Click(3)),
            ("only-key", Click(16)),
            ("last-key", Click(15)),
            ("omit-time", Click(12)),
            ("key-preview", Observe),
            ("next", Click(3)),
            ("include-again", Click(15)),
            ("all-keys", Click(17)),
            ("all-keys-disabled", Click(17)),
            ("prev-key", Click(1)),
            ("keep-middle", Click(16)),
            ("mismatch", Mismatch),
            ("blocked", Click(17)),
            ("back", Click(2)),
            ("discard", Click(20)),
            ("finish", Observe),
        ]
    } else {
        &[
            ("open", Click(8)),
            ("seed", Compare),
            ("omit-x", Click(9)),
            ("obsolete", Obsolete),
            ("omit-y", Click(10)),
            ("omit-z", Click(11)),
            ("curve-only", Click(12)),
            ("none-disabled", Click(13)),
            ("all", Click(14)),
            ("all-disabled", Click(14)),
            ("keep-script-curve", Click(13)),
            ("keep-script-time", Click(12)),
            ("keep-script-x", Click(9)),
            ("partial-preview", Observe),
            ("next", Click(3)),
            ("mismatch", Mismatch),
            ("blocked", Click(9)),
            ("back", Click(2)),
            ("discard", Click(20)),
            ("finish", Observe),
        ]
    };
    for &(step, input) in steps {
        cx.background_executor()
            .timer(Duration::from_millis(match step {
                "open" => 2450,
                "next" => hold * 1000,
                _ => 630,
            }))
            .await;
        if matches!(input, Click(_) | Plot(..)) {
            if reveal(&this, cx, input).await.is_none() {
                eprintln!("MAGS_CAMERA_CHANNELS_ABORT {step} clipped");
                return;
            }
        }
        let Ok(Some(o)) = this.update(cx, |app, _| observe(app, step, input, previous.as_ref()))
        else {
            eprintln!("MAGS_CAMERA_CHANNELS_ABORT {step} state");
            return;
        };
        let action = cx.update_window(o.window, |_, w, cx| {
            if !w.is_window_active() {
                return None;
            }
            match input {
                Click(_) | Plot(..) => super::super::super::check::click(o.point, w, cx),
                Observe => {}
                Obsolete => {
                    let old = previous.as_ref()?;
                    if Arc::ptr_eq(old, o.token.as_ref()?) {
                        return None;
                    }
                    this.update(cx, |app, cx| {
                        let delayed = if filter_keys() {
                            Act::CameraKeys(KeyPick::All)
                        } else {
                            Act::CameraChannel(Some(3))
                        };
                        app.timeline_read_click(old, delayed, w, cx)
                    })
                    .ok()?;
                }
                Compare | Mismatch => {
                    let (request, reply) = o.reply?;
                    this.update(cx, |app, cx| app.finish_camera_read(request, Ok(reply), cx))
                        .ok()?;
                }
            }
            Some(())
        });
        if !matches!(action, Ok(Some(()))) {
            eprintln!("MAGS_CAMERA_CHANNELS_ABORT {step} input");
            return;
        }
        previous = o.token;
        println!("MAGS_CAMERA_CHANNELS {}", o.state);
    }
    println!("MAGS_CAMERA_CHANNELS_DONE");
}
