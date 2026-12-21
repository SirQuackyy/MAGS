//! A single hash-pinned disconnected animation review. Click only measured
//! controls in the active native window. No global input or Unity connection.
use super::*;
use gpui::{AppContext, MouseUpEvent, PlatformInput};
use std::io::Write;

const MODEL: &str = "Assets/Lift.glb";
const HASH: &str = "81caf3f23bc7a7f5e121878564a765d7c15ca0c26bfb29115653132e28480502";

fn isolated(s: &StudioApp) -> bool {
    repeat_input::safe(s)
        && std::env::var("MAGS_CHECK_CLIP_GRID").as_deref() == Ok("1")
        && std::env::var("MAGS_CHECK_INPUT").as_deref() == Ok("outputs")
        && [
            "MAGS_REVIEW_FIXTURE",
            "MAGS_CHECK_MODEL_UV",
            "MAGS_CHECK_MODEL_LEVELS",
            "MAGS_CHECK_MODEL_MAPS",
            "MAGS_CHECK_AUDIO_LEVELS",
            "MAGS_CHECK_MOVIE",
        ]
        .iter()
        .all(|m| std::env::var_os(m).is_none())
        && s.editor.lab.as_ref().is_some_and(|root| {
            root.canonicalize().as_ref().ok() == Some(root)
                && root.file_name().is_some_and(|n| n == "Lab")
                && [
                    ".git",
                    "ProjectSettings",
                    "Library/AgentBridge/heartbeat.json",
                ]
                .iter()
                .all(|n| {
                    root.join(n)
                        .symlink_metadata()
                        .is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound)
                })
                && [".mags-disposable", ".mags-clip-grid"].iter().all(|n| {
                    root.join(n)
                        .symlink_metadata()
                        .is_ok_and(|m| m.is_file() && m.len() == 0)
                })
                && project_path(root, Path::new(MODEL)).is_ok_and(|p| {
                    p.metadata().is_ok_and(|m| m.is_file() && m.len() == 29696)
                        && studio_core::review::sha256_file(&p).is_ok_and(|h| h == HASH)
                })
        })
}

type Owner = (
    gpui::AnyWindowHandle,
    std::sync::Weak<()>,
    Entity<AssetPreview>,
);

fn observe(s: &StudioApp, cx: &gpui::App, owner: &mut Option<Owner>) -> Option<Value> {
    let e = &s.editor;
    let b = &e.outputs;
    let file = b.chosen.as_ref()?;
    let data = b.loaded.as_ref()?;
    let viewer = b.viewer.as_ref()?;
    let render = viewer.read(cx);
    if !isolated(s)
        || !s.editor_unobstructed()
        || s.tab != Tab::Review
        || b.root != e.lab
        || Some(&file.root) != b.root.as_ref()
        || b.loading
        || b.scan
        || b.files.len() != 1
        || b.error.is_some()
        || b.confirm
        || b.pending.is_some()
        || !b.receipts.is_empty()
        || file.source != "Project"
        || file.rel != Path::new(MODEL)
        || file.review.is_some()
        || data.sha != HASH
        || data.path != file.file().ok()?
        || data.comparison.is_some()
        || render.path.as_ref() != Some(&data.path)
        || render.kind != Some(AssetKind::Model)
    {
        return None;
    }
    let sample = render.clip_observation()?;
    let handle = e.windows.main?;
    let active = Arc::downgrade(b.request.as_ref()?);
    let initial = owner.get_or_insert_with(|| (handle, active.clone(), viewer.clone()));
    (initial.0 == handle && initial.1.ptr_eq(&active) && &initial.2 == viewer).then_some(sample)
}

impl StudioApp {
    pub(super) fn check_clip_grid(&mut self, cx: &mut Context<Self>) {
        if !isolated(self) {
            eprintln!("MAGS_CLIP_ABORT isolation");
            cx.quit();
            return;
        }
        self.show_outputs(Some(MODEL.into()), cx);
        self._tasks.push(cx.spawn(async move |this, cx| {
            if let Err(e) = run(this, cx).await {
                eprintln!("MAGS_CLIP_ABORT {e}");
            }
            cx.update(|app| app.quit());
        }));
    }
}

fn click(
    sample: &Value,
    tag: &str,
    size: [f32; 2],
    w: &mut gpui::Window,
    cx: &mut gpui::App,
) -> Result<Value> {
    let [x, y, width, height]: [f32; 4] = serde_json::from_value(sample["hits"][tag].clone())?;
    ensure!(
        x >= 0.
            && y >= 0.
            && width >= 9.
            && height >= 9.
            && x + width <= size[0] + 0.5
            && y + height <= size[1] + 0.5,
        "Clipped {tag}"
    );
    let pos = |f| point(px(x + width * f), px(y + height * 0.5));
    let scrub = tag == "scrub";
    let from = pos(if scrub { 0.2 } else { 0.5 });
    let to = pos(if scrub { 0.6 } else { 0.5 });
    let button = MouseButton::Left;
    let moved = |position, pressed_button| {
        PlatformInput::MouseMove(MouseMoveEvent {
            position,
            pressed_button,
            modifiers: Default::default(),
        })
    };
    w.dispatch_event(moved(from, None), cx);
    w.dispatch_event(
        PlatformInput::MouseDown(MouseDownEvent {
            button,
            position: from,
            click_count: 1,
            first_mouse: false,
            modifiers: Default::default(),
        }),
        cx,
    );
    if scrub {
        for p in [pos(0.4), to] {
            w.dispatch_event(moved(p, Some(button)), cx);
        }
    }
    w.dispatch_event(
        PlatformInput::MouseUp(MouseUpEvent {
            button,
            position: to,
            click_count: 1,
            modifiers: Default::default(),
        }),
        cx,
    );
    let mut result = json!({"target":tag,"from":[f32::from(from.x),f32::from(from.y)],
        "to":[f32::from(to.x),f32::from(to.y)]});
    if scrub {
        // A subsequent unrelated drag crosses the timeline. It must not
        // continue the completed seek, including before the next paint.
        let outside = point(px(x + width * 0.8), px(y + height + 3.));
        ensure!(y + height + 3. < size[1], "Missing room beside scrubber");
        w.dispatch_event(moved(outside, None), cx);
        w.dispatch_event(
            PlatformInput::MouseDown(MouseDownEvent {
                button,
                position: outside,
                click_count: 1,
                first_mouse: false,
                modifiers: Default::default(),
            }),
            cx,
        );
        let cross = pos(0.8);
        w.dispatch_event(moved(cross, Some(button)), cx);
        w.dispatch_event(
            PlatformInput::MouseUp(MouseUpEvent {
                button,
                position: cross,
                click_count: 1,
                modifiers: Default::default(),
            }),
            cx,
        );
        result["crossing"] = json!([
            [f32::from(outside.x), f32::from(outside.y)],
            [f32::from(cross.x), f32::from(cross.y)]
        ]);
    }
    w.dispatch_event(moved(point(px(4.), px(4.)), None), cx);
    Ok(result)
}

async fn run(this: gpui::WeakEntity<StudioApp>, cx: &mut gpui::AsyncApp) -> Result<()> {
    let root = this
        .read_with(cx, |s, _| s.editor.lab.clone())?
        .context("Missing lab")?;
    let mut owner = None;
    let mut prior: Option<Value> = None;
    // Each action reads the result of the previous action after a real paint.
    // The two stale inputs deliberately use controls from the prior display list.
    let steps = [
        ("start-boundary", "prev", ""),
        ("first", "next", ""),
        ("second", "next", ""),
        ("partial", "next", ""),
        ("end-boundary", "next", "lift-end"),
        ("back", "prev", ""),
        ("between", "scrub", ""),
        ("forward", "next", "scrubbed"),
        ("again", "scrub", ""),
        ("back-between", "prev", ""),
        ("switch-stale", "settle", ""),
        ("play", "play", ""),
        ("pause-by-step", "next", ""),
        ("held", "", ""),
        ("quarter", "quarter", ""),
        ("fallback-back", "prev", "settle"),
        ("resume", "play", ""),
        ("switch-running", "lift", ""),
        ("move", "next", ""),
        ("reload-stale", "next", ""),
        ("fresh-step", "next", ""),
        ("finish", "", ""),
    ];
    for (step, tag, capture) in steps {
        let running = matches!(step, "pause-by-step" | "switch-running");
        let start = Instant::now();
        let sample = loop {
            ensure!(
                start.elapsed() < Duration::from_secs(12),
                "Missing paint at {step}"
            );
            cx.background_executor()
                .timer(Duration::from_millis(190))
                .await;
            let Some(sample) = this.read_with(cx, |app, cx| observe(app, cx, &mut owner))? else {
                continue;
            };
            let clock = &sample["clock"];
            if running {
                if clock["playing"] != true
                    || clock["ticking"] != true
                    || !clock["time"]
                        .as_f64()
                        .is_some_and(|n| (0.04..1.9).contains(&n))
                {
                    continue;
                }
            } else if let Some(expected) = &prior {
                if clock != expected {
                    continue;
                }
            }
            break sample;
        };
        let (window, _, viewer) = owner.as_ref().context("Missing preview")?.clone();
        if !capture.is_empty() {
            let marker = root.join(format!(".captured-{capture}"));
            ensure!(
                marker
                    .symlink_metadata()
                    .is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound),
                "Old capture"
            );
            println!("MAGS_CLIP_CAPTURE {capture}");
            std::io::stdout().flush()?;
            let start = Instant::now();
            while !marker
                .symlink_metadata()
                .is_ok_and(|m| m.is_file() && m.len() == 0)
            {
                ensure!(
                    start.elapsed() < Duration::from_secs(10),
                    "Missing capture at {step}"
                );
                cx.background_executor()
                    .timer(Duration::from_millis(60))
                    .await;
            }
            ensure!(
                this.read_with(cx, |app, cx| observe(app, cx, &mut owner))?
                    .as_ref()
                    == Some(&sample),
                "Source, clock or visible window changed at {step}"
            );
        }
        let post=cx.update_window(window,|_,w,cx|->Result<Value>{
            ensure!(w.is_window_active() && cx.active_window()==Some(window) && !w.modifiers().modified()
                && w.pending_input().is_none(),"Wrong window or held input at {step}");
            let vp=w.viewport_size();
            let size=[f32::from(vp.width),f32::from(vp.height)];
            ensure!(viewer.read(cx).clip_clock().as_ref()==Some(&sample["clock"]),"Changed before dispatch at {step}");
            let mut actions=vec![];
            if step=="reload-stale"{
                // Reopen the exact immutable mesh through the Project→Review code.
                // The next pointer pair still targets the original generation.
                let v=viewer.read(cx).model_view().context("Model view lost")?;
                viewer.update(cx,|preview,cx|preview.open_model(root.join(MODEL),v,cx));
            }
            if !tag.is_empty(){actions.push(click(&sample,tag,size,w,cx)?);}
            if step=="switch-stale"{actions.push(click(&sample,"next",size,w,cx)?);}
            let post=viewer.read(cx).clip_clock().context("Lost clip clock")?;
            println!("MAGS_CLIP {}",json!({"before":step,"sha":HASH,"window":size,"sample":sample,"actions":actions,"after":post}));
            Ok(post)
        })??;
        prior = Some(post);
    }
    println!("MAGS_CLIP_DONE");
    Ok(())
}
