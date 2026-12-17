//! Read-only GPUI input replay for the two PNGs from tools/editor-lab/outputs.py.
//! Run with MAGS_CHECK_INPUT=repeat; verify using tools/editor-lab/check_repeat.py.
use super::*;
mod json_report;
use gpui::{AppContext, MouseUpEvent, PlatformInput};

pub(super) fn measure(
    name: &'static str,
    button: gpui::Stateful<Div>,
    cx: &mut Context<StudioApp>,
) -> gpui::Stateful<Div> {
    let owner = cx.entity().downgrade();
    button.relative().child(
        canvas(
            |_, _, _| {},
            move |bounds, _, _, cx| {
                if let Some(entity) = owner.upgrade() {
                    let app = entity.read(cx);
                    if app.editor.lab.is_some() && app.backend.studio().is_none() {
                        app.editor.lab_targets.borrow_mut().insert(name, bounds);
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

pub(super) fn safe(app: &StudioApp) -> bool {
    app.backend.studio().is_none()
        && !app.editor.connected
        && std::env::var("MAGS_DISABLE_STREAM").as_deref() == Ok("1")
        && app.editor.lab.as_ref().is_some_and(|lab| {
            lab.join(".mags-disposable").is_file() && !lab.join("ProjectSettings").exists()
        })
}

const A: &str = "Assets/01  Pier before.png";
const B: &str = "Assets/02  Beacon lit.png";

fn target(app: &StudioApp, step: &str) -> Option<(gpui::AnyWindowHandle, gpui::Point<Pixels>)> {
    let e = &app.editor;
    let b = &e.outputs;
    if !safe(app) || app.tab != Tab::Review || b.loading || b.scan {
        return None;
    }
    let want_a = matches!(step, "pin" | "open-b");
    let it = b.chosen.as_ref()?;
    if it.source != "Project"
        || it.rel != Path::new(if want_a { A } else { B })
        || it.review.is_some()
    {
        return None;
    }
    let loaded = b.loaded.as_ref()?;
    let p = loaded.photo.as_ref()?;
    let hits = e.lab_targets.borrow();
    let stage = *hits.get("repeat-canvas")?;
    let area = (f32::from(stage.size.width), f32::from(stage.size.height));
    let count = b.repeat_for(p).count();
    let position = match step {
        "pin" | "clear" => hits.get("repeat-pin")?.center(),
        "repeat-1" | "repeat-2" | "repeat-3" => hits
            .get(step)
            .or_else(|| hits.get("repeat-cycle"))?
            .center(),
        "actual" => hits.get("repeat-actual")?.center(),
        "fit" | "fit-pair" => hits.get("repeat-fit")?.center(),
        "seam-a-x" | "seam-b-y" | "seam-a-y" | "seam-b-x" => hits.get(step)?.center(),
        "hover-ax-" | "hover-ax+" | "hover-by-" | "hover-by+" | "hover-ay-" | "hover-ay+"
        | "hover-bx-" | "hover-bx+" => {
            // Probe a single screen pixel either side of the visible seam.
            // This deliberately does not use the implementation's lookup or pan.
            let half = if step.starts_with("hover-a") {
                -0.25
            } else {
                0.25
            };
            let d = if step.ends_with('+') { 1. } else { -1. };
            let (x, y) = if step.contains('x') { (d, 0.) } else { (0., d) };
            stage.center() + point(px(area.0 * half + x), px(y))
        }
        "hover-a" | "hover-b" => {
            // Independently address a matching UV in opposite bottom corners.
            // Stay clear of integral source texel boundaries and the wipe handle.
            let n = count as f32;
            let fit = (area.0 / p.width as f32).min(area.1 / p.height as f32);
            let col = if step == "hover-a" { 0. } else { n - 1. };
            stage.center()
                + point(
                    px(((col + 0.312341) / n - 0.5) * fit * p.width as f32),
                    px(((n - 1. + 0.431137) / n - 0.5) * fit * p.height as f32),
                )
        }
        "open-b" | "finish" => stage.center(),
        _ => return None,
    };
    let (scale, _) = b.image_scale(p, area);
    let size = p.image.size(0);
    println!(
        "MAGS_REPEAT {}",
        serde_json::json!({
            "before": step, "count":count, "pinned":b.reference.is_some(),
            "wipe": b.reference_photo(p).is_some(), "split":b.split, "zoom":b.zoom,
            "ratio":scale*b.zoom, "crisp": b.crisp, "offset": b.offset, "pixel":b.pixel(area).map(|v|v.label()),
            "sha":loaded.sha, "decoded":[size.width.0, size.height.0], "compact":hits.contains_key("repeat-cycle")
        })
    );
    Some((e.windows.main?, position))
}

impl StudioApp {
    pub(in crate::app::editor) fn check_repeat(&mut self, cx: &mut Context<Self>) {
        if std::env::var_os("MAGS_CHECK_JSON_REPORT").is_some() {
            self.check_json_report(cx);
            return;
        }
        if texture_impact::input::enabled() {
            self.check_texture_impact(cx);
            return;
        }
        if std::env::var_os("MAGS_CHECK_REVIEW_SCENE").is_some() {
            self.check_review_scene(cx);
            return;
        }
        if std::env::var_os("MAGS_CHECK_FILE_REPORT").is_some() {
            self.check_file_report(cx);
            return;
        }
        if std::env::var_os("MAGS_CHECK_PINNED_RGBA").is_some() {
            self.check_pinned_rgba(cx);
            return;
        }
        if !safe(self) {
            eprintln!("MAGS_REPEAT_BLOCKED isolation");
            return;
        }
        self.show_outputs(Some(A.into()), cx);
        self._tasks.push(cx.spawn(async move |this, cx| {
            let edges = std::env::var("MAGS_SEAM_CHECK").as_deref() == Ok("1");
            let mut steps = vec!["pin", "open-b", "repeat-2"];
            if edges {
                steps.extend([
                    "seam-a-x",
                    "hover-ax-",
                    "hover-ax+",
                    "seam-b-y",
                    "hover-by-",
                    "hover-by+",
                    "fit-pair",
                ]);
            }
            steps.extend(["hover-a", "hover-b", "repeat-3"]);
            if edges {
                steps.extend([
                    "seam-a-y",
                    "hover-ay-",
                    "hover-ay+",
                    "seam-b-x",
                    "hover-bx-",
                    "hover-bx+",
                    "fit-pair",
                ]);
            }
            steps.extend([
                "hover-a", "hover-b", "actual", "fit", "repeat-1", "clear", "finish",
            ]);
            for step in steps {
                if edges && step == "fit-pair" {
                    println!("MAGS_SEAM_CAPTURE {step}");
                    cx.background_executor()
                        .timer(Duration::from_millis(1300))
                        .await;
                }
                let mut ready = None;
                for i in 0..80 {
                    cx.background_executor()
                        .timer(Duration::from_millis(if i == 0 { 360 } else { 55 }))
                        .await;
                    ready = this.update(cx, |s, _| target(s, step)).ok().flatten();
                    if ready.is_some() {
                        break;
                    }
                }
                let Some((handle, position)) = ready else {
                    eprintln!("MAGS_REPEAT_BLOCKED {step}");
                    break;
                };
                if step == "finish" {
                    break;
                }
                let _ = this.update(cx, |s, cx| {
                    s.editor.lab_targets.borrow_mut().clear();
                    if step == "open-b" && safe(s) {
                        if let Some(item) = s
                            .editor
                            .outputs
                            .files
                            .iter()
                            .find(|f| {
                                f.source == "Project" && f.rel == Path::new(B) && f.review.is_none()
                            })
                            .cloned()
                        {
                            s.select_output(item, cx);
                        }
                    }
                });
                if step == "open-b" {
                    continue;
                }
                if cx
                    .update_window(handle, |_, w, cx| {
                        if edges
                            && (!w.is_window_active()
                                || cx.active_window() != Some(w.window_handle())
                                || w.pending_input().is_some())
                        {
                            eprintln!("MAGS_REPEAT_BLOCKED focus at {step}");
                            return false;
                        }
                        w.dispatch_event(
                            PlatformInput::MouseMove(MouseMoveEvent {
                                position,
                                pressed_button: None,
                                modifiers: Default::default(),
                            }),
                            cx,
                        );
                        if !step.starts_with("hover-") {
                            let button = MouseButton::Left;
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
                        true
                    })
                    .ok()
                    != Some(true)
                {
                    break;
                }
            }
            cx.update(|app| app.quit());
        }));
    }
}
