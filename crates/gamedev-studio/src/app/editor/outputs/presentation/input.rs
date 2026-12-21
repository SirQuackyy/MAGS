//! Window-local GPUI events for review_scene.py. A saved Scene is a
//! separate offline PNG. This lab never asks Unity for an image or a write.
use super::*;
use gpui::{AppContext, Keystroke, Modifiers, MouseUpEvent, PlatformInput};
use std::sync::Weak;

const IMAGE: &str = "Assets/Beacon.png";

fn safe(s: &StudioApp) -> bool {
    std::env::var("MAGS_CHECK_REVIEW_SCENE").as_deref() == Ok("1")
        && std::env::var_os("MAGS_REVIEW_FIXTURE").is_none()
        && std::env::var_os("MAGS_CHECK_PINNED_RGBA").is_none()
        && repeat_input::safe(s)
        && s.editor.lab.as_ref().is_some_and(|root| {
            root.join(".mags-review-scene")
                .symlink_metadata()
                .is_ok_and(|m| m.is_file() && m.len() == 0)
                && project_path(root, Path::new(IMAGE)).is_ok()
                && project_path(root, Path::new("Library/AgentBridge/shots/scene.png")).is_ok()
        })
}

fn rect(b: &Bounds<Pixels>) -> [f32; 4] {
    [
        b.origin.x.into(),
        b.origin.y.into(),
        b.size.width.into(),
        b.size.height.into(),
    ]
}

impl StudioApp {
    pub(in crate::app::editor::outputs) fn check_review_scene(&mut self, cx: &mut Context<Self>) {
        if !safe(self) {
            eprintln!("MAGS_REVIEW_PANE_BLOCKED isolation");
            return;
        }
        let placement = self.editor.layouts.tools[self.editor.mode as usize];
        self.show_outputs(Some(IMAGE.into()), cx);
        self._tasks
            .push(cx.spawn(async move |this, cx| run(this, cx, placement).await));
    }
}

type Source = (gpui::ImageId, Weak<()>);
type Hit = (gpui::AnyWindowHandle, gpui::Point<Pixels>, Value);

fn observe(
    s: &StudioApp,
    source: &mut Option<Source>,
    placement: tool_dock::Placement,
    i: usize,
    step: &str,
) -> Option<Hit> {
    let e = &s.editor;
    let b = &e.outputs;
    let entry = b.chosen.as_ref()?;
    if !safe(s)
        || !s.editor_unobstructed()
        || s.tab != Tab::Review
        || b.root != e.lab
        || b.scan
        || b.loading
        || entry.rel != Path::new(IMAGE)
        || entry.source != "Project"
        || entry.review.is_some()
        || !e.can_resize_review()
        || Some(&e.link.as_ref()?.root) != e.lab.as_ref()
    {
        return None;
    }
    let data = b.loaded.as_ref()?;
    let pic = data.photo.as_ref()?;
    let hits = e.lab_targets.borrow();
    let stage = hits.get("repeat-canvas")?;
    let docked = e.review_with_scene();
    let button = hits.get(if docked { "review-full" } else { "review-dock" })?;
    let scene = hits.get("review-saved-scene").map(rect);
    if i >= 3 && (e.cached.is_none() || (docked && scene.is_none())) {
        return None;
    }
    let expected = source.get_or_insert((pic.image.id, Arc::downgrade(b.request.as_ref()?)));
    let row = json!({"before":step,"docked":docked,"cached":e.cached.is_some(),
        "scene":scene,"canvas":rect(stage),"asset":data.sha,
        "sameImage":expected.0==pic.image.id,"sameLoad":expected.1.ptr_eq(&Arc::downgrade(b.request.as_ref()?)),
        "layout":placement==e.layouts.tools[e.mode as usize],"pinned":b.picked.is_some(),
        "sceneFocus":e.dock.scene_focus,"zoom":b.zoom,"pan":b.offset});
    Some((
        e.windows.main?,
        if i == 0 {
            stage.center()
        } else {
            button.center()
        },
        row,
    ))
}

async fn run(
    this: gpui::WeakEntity<StudioApp>,
    cx: &mut gpui::AsyncApp,
    placement: tool_dock::Placement,
) {
    let mut owner = None;
    for (i, step) in [
        "sample",
        "dock",
        "saved",
        "expand",
        "dock-key",
        "expand-key",
        "restore",
        "finish",
    ]
    .into_iter()
    .enumerate()
    {
        let mut target = None;
        for attempt in 0..60 {
            cx.background_executor()
                .timer(Duration::from_millis(if attempt == 0 { 415 } else { 65 }))
                .await;
            target = this
                .read_with(cx, |s, _| observe(s, &mut owner, placement, i, step))
                .ok()
                .flatten();
            if target.is_some() {
                break;
            }
        }
        let Some((handle, position, row)) = target else {
            eprintln!("MAGS_REVIEW_PANE_BLOCKED {step}");
            break;
        };
        println!("MAGS_REVIEW_PANE {row}");
        if step == "finish" {
            let hold = std::env::var("MAGS_REVIEW_SCENE_HOLD_MS")
                .ok()
                .and_then(|s| s.parse::<u64>().ok())
                .unwrap_or(0)
                .min(15000);
            let _ = std::io::Write::flush(&mut std::io::stdout());
            cx.background_executor()
                .timer(Duration::from_millis(hold))
                .await;
            break;
        }
        let _ = this.update(cx, |s, cx| {
            s.editor.lab_targets.borrow_mut().clear();
            if step == "saved" && safe(s) {
                s.editor.show_cached(cx);
                cx.notify();
            }
        });
        if step == "saved" {
            continue;
        }
        if cx
            .update_window(handle, |_, w, cx| {
                if step.ends_with("-key") {
                    w.dispatch_keystroke(Keystroke::parse("shift-space").unwrap(), cx);
                    return;
                }
                let button = MouseButton::Left;
                let modifiers = if step == "sample" {
                    Modifiers::shift()
                } else {
                    Modifiers::default()
                };
                w.dispatch_event(
                    PlatformInput::MouseMove(MouseMoveEvent {
                        position,
                        pressed_button: None,
                        modifiers,
                    }),
                    cx,
                );
                w.dispatch_event(
                    PlatformInput::MouseDown(MouseDownEvent {
                        position,
                        button,
                        click_count: 1,
                        first_mouse: false,
                        modifiers,
                    }),
                    cx,
                );
                w.dispatch_event(
                    PlatformInput::MouseUp(MouseUpEvent {
                        position,
                        button,
                        click_count: 1,
                        modifiers,
                    }),
                    cx,
                );
            })
            .is_err()
        {
            eprintln!("MAGS_REVIEW_PANE_BLOCKED window");
            break;
        }
    }
    cx.update(|app| app.quit());
}
