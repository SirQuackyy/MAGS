//! Exercise the review panel against an in-memory pending sprite. Nothing may
//! be dispatched to a Studio, Unity, a provider, or an external application.
use super::*;
use gpui::{AppContext, MouseUpEvent, PlatformInput};
const STAGED: &str = "_Staging/pier/sprites/Harbor.png";
const CURRENT: &str = "Assets/_Project/Art/Sprites/pier/Harbor.png";

pub(in crate::app::editor::outputs) fn enabled() -> bool {
    [
        "MAGS_TEXTURE_CHECK",
        "MAGS_REVIEW_FIXTURE",
        "MAGS_DISABLE_STREAM",
    ]
    .into_iter()
    .all(|k| std::env::var(k).as_deref() == Ok("1"))
        && std::env::var("MAGS_CHECK_INPUT").as_deref() == Ok("repeat")
}
fn marked(p: &Path) -> bool {
    enabled()
        && p.is_absolute()
        && !p.join("ProjectSettings").exists()
        && [".mags-disposable", ".mags-texture-review"]
            .into_iter()
            .all(|k| {
                p.join(k)
                    .symlink_metadata()
                    .is_ok_and(|m| m.is_file() && m.len() == 0)
            })
}
pub(in crate::app::editor::outputs) fn fixture(root: &Path) -> Result<ReviewItem> {
    use studio_core::db::Db;
    ensure!(marked(root), "Wrong texture fixture");
    for rel in [STAGED, CURRENT] {
        let item = Item {
            source: "Review",
            root: root.to_owned(),
            rel: rel.into(),
            review: None,
            expected_sha: None,
        };
        ensure!(
            item.file()?.symlink_metadata()?.len() <= 131072,
            "Unexpected texture size"
        );
    }
    let db = Db::open_in_memory()?;
    let id = db.insert_review_item(
        "pier",
        Some("harbor"),
        AssetKind::Sprite,
        Role::UiDesign2d,
        root,
        STAGED,
        &json!({}),
        true,
        "",
        &[],
        &studio_core::review::sha256_file(&root.join(STAGED))?,
    )?;
    db.review_item(id)?.context("Missing texture row")
}
fn safe(s: &StudioApp) -> bool {
    repeat_input::safe(s) && s.editor.lab.as_deref().is_some_and(marked)
}
fn target(
    s: &StudioApp,
    step: &str,
) -> Option<(
    gpui::AnyWindowHandle,
    gpui::Point<Pixels>,
    serde_json::Value,
)> {
    let b = &s.editor.outputs;
    if !safe(s) || s.tab != Tab::Review || b.scan || b.loading || b.drag.is_some() {
        return None;
    }
    let item = b.chosen.as_ref()?;
    if item.source != "Review"
        || item.rel != Path::new(STAGED)
        || item.review.as_ref()?.status != ReviewStatus::Pending
    {
        return None;
    }
    let loaded = b.loaded.as_ref()?;
    let c = loaded.comparison.as_ref()?;
    if c.selected().destination != CURRENT {
        return None;
    }
    let report = c.texture?;
    let hits = s.editor.lab_targets.borrow();
    let canvas = hits.get("repeat-canvas")?;
    let w = f32::from(canvas.size.width);
    let h = f32::from(canvas.size.height);
    let at = match step {
        "frame" => hits.get("texture-frame")?.center(),
        "fit" => hits.get("repeat-fit")?.center(),
        "before" => canvas.center() + point(px(-2.), px(0.)),
        "after" => canvas.center() + point(px(2.), px(0.)),
        "finish" => canvas.center(),
        _ => return None,
    };
    let d = report.changes?;
    Some((
        s.editor.windows.main?,
        at,
        json!({"step":step,"size":[w,h],"bounds":d.bounds,"pixels":d.pixels,
        "alpha":d.opacity,"base":report.cost(false),"mips":report.cost(true),"zoom":b.zoom,"pan":b.offset,
        "split":b.split,"proposed":loaded.sha,"current":c.selected().current.as_ref()?.sha256,
        "pixel":b.pixel((w,h)).map(|v|v.label()),"at":[f32::from(at.x),f32::from(at.y)]}),
    ))
}

impl StudioApp {
    pub(in crate::app::editor::outputs) fn check_texture_impact(&mut self, cx: &mut Context<Self>) {
        if !safe(self) {
            eprintln!("MAGS_TEXTURE_BLOCKED isolation");
            return;
        }
        self.editor.outputs.close(cx);
        self.show_outputs(None, cx);
        self._tasks.push(cx.spawn(async move |this, cx| {
            for step in ["frame", "before", "after", "fit", "finish"] {
                let mut ready = None;
                for attempt in 0..80 {
                    cx.background_executor()
                        .timer(Duration::from_millis(if attempt == 0 { 500 } else { 70 }))
                        .await;
                    ready = this.read_with(cx, |s, _| target(s, step)).ok().flatten();
                    if ready.is_some() {
                        break;
                    }
                }
                let Some((handle, position, state)) = ready else {
                    eprintln!("MAGS_TEXTURE_BLOCKED {step}");
                    break;
                };
                println!("MAGS_TEXTURE {state}");
                if step == "finish" {
                    break;
                }
                if step == "fit" {
                    cx.background_executor()
                        .timer(Duration::from_millis(3000))
                        .await;
                }
                let click = matches!(step, "frame" | "fit");
                if !this
                    .read_with(cx, |s, _| {
                        target(s, step).is_some_and(|(h, at, _)| h == handle && at == position)
                    })
                    .unwrap_or(false)
                {
                    break;
                }
                let sent = cx.update_window(handle, |_, w, cx| {
                    if !w.is_window_active()
                        || cx.active_window() != Some(handle)
                        || w.pending_input().is_some()
                        || w.modifiers().modified()
                        || position.x < px(1.)
                        || position.y < px(1.)
                        || position.x >= w.viewport_size().width
                        || position.y >= w.viewport_size().height
                    {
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
                    if click {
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
                });
                if sent.ok() != Some(true) {
                    eprintln!("MAGS_TEXTURE_BLOCKED focus");
                    break;
                }
            }
            cx.update(|app| app.quit());
        }));
    }
}
