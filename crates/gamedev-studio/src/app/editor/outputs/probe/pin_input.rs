//! Debug-only input for the three synthetic PNGs made by pinned_rgba.py.
//! All pointer events are dispatched to this GPUI window. The late
//! callbacks are injected separately, after their source image was replaced.
use super::*;
use gpui::{AppContext, ImageId, Modifiers, MouseUpEvent, PlatformInput};

const FILES: [&str; 3] = ["Assets/01 A.png", "Assets/02 B.png", "Assets/03 C.png"];
const STEPS: [&str; 16] = [
    "pin-a",
    "next-b",
    "pixels",
    "shift-left",
    "copy-a",
    "copy-b",
    "pan",
    "shift-right",
    "unpin",
    "repin",
    "next-c",
    "capture-c",
    "guard",
    "copy-c",
    "clear-a",
    "finish",
];

fn isolated(s: &StudioApp) -> bool {
    repeat_input::safe(s)
        && std::env::var("MAGS_CHECK_PINNED_RGBA").as_deref() == Ok("1")
        && std::env::var("MAGS_CHECK_INPUT").as_deref() == Ok("repeat")
        && std::env::var_os("MAGS_REVIEW_FIXTURE").is_none()
        && s.editor.lab.as_ref().is_some_and(|root| {
            let regular = |file: &str| {
                root.join(file)
                    .symlink_metadata()
                    .is_ok_and(|m| m.is_file() && m.len() <= 32768)
            };
            root.join("Assets")
                .symlink_metadata()
                .is_ok_and(|m| m.is_dir())
                && regular(".mags-pinned-rgba")
                && FILES.into_iter().all(regular)
        })
}

// Any request for this lab disables system clipboard writes, even when
// isolation later fails. The verifier requires exactly three ordered receipts.
pub(super) fn intercept(s: &StudioApp, value: &str) -> bool {
    if std::env::var_os("MAGS_CHECK_PINNED_RGBA").is_none() {
        return false;
    }
    if isolated(s) && selected(s).is_some() {
        println!("MAGS_PIN_SINK {value}");
    } else {
        eprintln!("MAGS_PIN_BLOCKED clipboard-isolation");
    }
    true
}

fn selected(s: &StudioApp) -> Option<usize> {
    let b = &s.editor.outputs;
    if s.tab != Tab::Review
        || !s.editor_unobstructed()
        || b.confirm
        || b.pending.is_some()
        || b.loading
        || b.scan
        || b.files.len() != FILES.len()
        || b.root != s.editor.lab
    {
        return None;
    }
    let item = b.chosen.as_ref()?;
    if item.source != "Project" || item.review.is_some() {
        return None;
    }
    FILES.iter().position(|name| item.rel == Path::new(name))
}

struct Late {
    images: (ImageId, Option<ImageId>),
    ticket: Arc<()>,
}

fn guard(b: &mut Browser, old: &Late, area: (f32, f32)) -> Option<()> {
    let current = b.picked.as_ref()?.ticket.clone();
    let different = b.pick_sources()? != old.images;
    let (x, y) = b.origin.get();
    b.pick_pixel(old.images, area, (x + area.0 * 0.25, y + area.1 * 0.5));
    let ignored = Arc::ptr_eq(&current, &b.picked.as_ref()?.ticket);
    let copy = b.pick_action(&old.ticket, Some(0)).is_none();
    let _ = b.pick_action(&old.ticket, None);
    let clear = Arc::ptr_eq(&current, &b.picked.as_ref()?.ticket);
    println!(
        "MAGS_PIN_GUARDS {}",
        json!({
            "changed":different, "clickIgnored":ignored, "copyIgnored":copy, "clearIgnored":clear
        })
    );
    Some(())
}

struct Hit {
    window: gpui::AnyWindowHandle,
    point: gpui::Point<Pixels>,
    shift: bool,
}

fn target(s: &mut StudioApp, step: &str, late: &mut Option<Late>) -> Option<Hit> {
    if !isolated(s) {
        return None;
    }
    let file = selected(s)?;
    let expected = match step {
        "pin-a" | "next-b" => 0,
        "capture-c" | "guard" | "copy-c" | "clear-a" | "finish" => 2,
        _ => 1,
    };
    if file != expected {
        return None;
    }
    let e = &mut s.editor;
    let window = e.windows.main?;
    let b = &mut e.outputs;
    let loaded = b.loaded.as_ref()?;
    let photo = loaded.photo.as_ref()?;
    let hits = e.lab_targets.borrow();
    let stage = *hits.get("repeat-canvas")?;
    let area = (f32::from(stage.size.width), f32::from(stage.size.height));
    if area.0 < 410. || area.1 < 112. {
        return None;
    }
    let shift = matches!(step, "shift-left" | "shift-right" | "repin" | "capture-c");
    let pos = match step {
        "pin-a" | "clear-a" => hits.get("repeat-pin")?.center(),
        "next-b" | "next-c" => hits.get("next-out")?.center(),
        "pixels" => hits.get("crisp-output")?.center(),
        "copy-a" | "copy-c" => hits.get("pixel-visible")?.center(),
        "copy-b" => hits.get("pixel-paired")?.center(),
        "unpin" => hits.get("pixel-clear")?.center(),
        "pan" => stage.center() + point(px(65.), px(11.)),
        "guard" | "finish" => stage.center(),
        _ if shift => {
            // Source-independent points inside a fitted 2:1 image. Never
            // derive these from Grid, the picker or the observed pan.
            let width = area.0.min(area.1 * 2.);
            let right = matches!(step, "shift-right" | "capture-c");
            let (u, v) = if right {
                (0.765625, 0.59375)
            } else {
                (0.203125, 0.40625)
            };
            let (dx, dy) = if matches!(step, "shift-right" | "repin") {
                (18., -11.)
            } else {
                (0., 0.)
            };
            stage.center() + point(px(width * (u - 0.5) + dx), px(width * 0.5 * (v - 0.5) + dy))
        }
        _ => return None,
    };
    if step == "next-c" {
        *late = Some(Late {
            images: b.pick_sources()?,
            ticket: b.picked.as_ref()?.ticket.clone(),
        });
    }
    if std::env::var("MAGS_CHECK_TEXELS").as_deref() == Ok("1") {
        println!(
            "MAGS_PIN_TEXELS {}",
            json!({
                "before":step, "enabled":b.crisp, "painted":b.cell_counts.get(), "area":area
            })
        );
        if step == "pixels" {
            drop(hits);
            e.lab_targets.borrow_mut().clear();
            return Some(Hit {
                window,
                point: pos,
                shift: false,
            });
        }
    }
    let receipt = json!({
        "before":step, "file":file, "sha":loaded.sha, "dimensions":[photo.width,photo.height],
        "reference":b.reference.is_some(), "wipe":b.reference_photo(photo).is_some(),
        "split":b.split, "zoom":b.zoom, "pan":b.offset, "drag":b.drag.is_some(),
        "colors":b.picked.as_ref().map(|p| p.samples.map(|v| v.map(Sample::label))),
        "copied":b.picked.as_ref().and_then(|p|p.copied)
    });
    drop(hits);
    if step == "guard" {
        guard(b, late.as_ref()?, area)?;
    }
    println!("MAGS_PIN_RGBA {receipt}");
    e.lab_targets.borrow_mut().clear();
    Some(Hit {
        window,
        point: pos,
        shift,
    })
}

impl StudioApp {
    pub(in crate::app::editor::outputs) fn check_pinned_rgba(&mut self, cx: &mut Context<Self>) {
        if !isolated(self) {
            eprintln!("MAGS_PIN_BLOCKED isolation");
            return;
        }
        self.show_outputs(Some(FILES[0].into()), cx);
        self._tasks.push(cx.spawn(async move |this, cx| {
            let mut late = None;
            let pixels = std::env::var("MAGS_CHECK_TEXELS").as_deref() == Ok("1");
            for step in STEPS {
                if step == "pixels" && !pixels {
                    continue;
                }
                let mut hit = None;
                for attempt in 0..60 {
                    cx.background_executor()
                        .timer(Duration::from_millis(if attempt == 0 { 320 } else { 55 }))
                        .await;
                    hit = this
                        .update(cx, |s, cx| {
                            let hit = target(s, step, &mut late);
                            if hit.is_some() {
                                cx.notify();
                            }
                            hit
                        })
                        .ok()
                        .flatten();
                    if hit.is_some() {
                        break;
                    }
                }
                let Some(hit) = hit else {
                    eprintln!("MAGS_PIN_BLOCKED {step}");
                    break;
                };
                if matches!(step, "guard" | "finish") {
                    continue;
                }
                if cx
                    .update_window(hit.window, |_, w, cx| {
                        let button = MouseButton::Left;
                        let modifiers = if hit.shift {
                            Modifiers::shift()
                        } else {
                            Modifiers::default()
                        };
                        let mut position = hit.point;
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
                        if step == "pan" {
                            position += point(px(18.), px(-11.));
                            w.dispatch_event(
                                PlatformInput::MouseMove(MouseMoveEvent {
                                    position,
                                    pressed_button: Some(button),
                                    modifiers,
                                }),
                                cx,
                            );
                        }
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
                    eprintln!("MAGS_PIN_BLOCKED window");
                    break;
                }
            }
            cx.update(|app| app.quit());
        }));
    }
}
