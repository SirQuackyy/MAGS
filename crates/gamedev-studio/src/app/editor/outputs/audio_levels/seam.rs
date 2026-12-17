//! A single marked, offline review. Every click comes from that window's
//! measured controls. There is no Play input and the level lab blocks devices.
use super::*;
use anyhow::Context as _;
use gpui::{AnyWindowHandle, AppContext, Bounds, EntityId};
use std::io::Write;

const PARENT: &str = "81caf3f23bc7a7f5e121878564a765d7c15ca0c26bfb29115653132e28480502";
const NEW: &str = "26b93c679acc8386ad8fc3c720b7a6d26cb6855dfcf994c693ad3ba4be3c6a9c";
const OLD: &str = "0ae0be018fd7771d7fb1adbf45e44e05568e144d3dc6df2d1d6af209d0980d84";

fn isolated(s: &StudioApp) -> bool {
    repeat_input::safe(s)
        && std::env::var("MAGS_CHECK_INPUT").as_deref() == Ok("outputs")
        && [
            "MAGS_CHECK_AUDIO_SEAM",
            "MAGS_CHECK_AUDIO_LEVELS",
            "MAGS_REVIEW_FIXTURE",
        ]
        .iter()
        .all(|k| std::env::var(k).as_deref() == Ok("1"))
        && s.editor.lab.as_ref().is_some_and(|root| {
            root.file_name().is_some_and(|n| n == "Project")
                && root.canonicalize().as_ref().ok() == Some(root)
                && [
                    ".git",
                    "ProjectSettings",
                    "Library/AgentBridge/heartbeat.json",
                ]
                .iter()
                .all(|name| {
                    root.join(name)
                        .symlink_metadata()
                        .is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound)
                })
                && [".mags-disposable", ".mags-listen", ".mags-audio-seam"]
                    .iter()
                    .all(|name| {
                        root.join(name)
                            .symlink_metadata()
                            .is_ok_and(|m| m.is_file() && m.len() == 0)
                    })
                && [
                    ("_Staging/pier/models/Lantern.glb", 29696, PARENT),
                    ("_Staging/pier/models/Lantern_sound.wav", 144044, NEW),
                    (
                        "Assets/_Project/Art/Models/pier/Lantern_sound.wav",
                        96044,
                        OLD,
                    ),
                ]
                .into_iter()
                .all(|(path, size, digest)| {
                    project_path(root, Path::new(path)).is_ok_and(|p| {
                        p.metadata().is_ok_and(|m| m.is_file() && m.len() == size)
                            && studio_core::review::sha256_file(&p).is_ok_and(|sha| sha == digest)
                    })
                })
        })
}

impl StudioApp {
    pub(super) fn check_seam_audio(&mut self, cx: &mut Context<Self>) {
        if !isolated(self) {
            eprintln!("MAGS_AUDIO_SEAM_ABORT isolation");
            cx.quit();
            return;
        }
        self.show_outputs(None, cx);
        self._tasks.push(cx.spawn(async move |this, cx| {
            if let Err(e) = run(this, cx).await {
                eprintln!("MAGS_AUDIO_SEAM_ABORT {e}");
            }
            cx.update(|app| app.quit());
        }));
    }
}

type Visit = (EntityId, std::sync::Weak<()>);
type Hit = Option<Bounds<Pixels>>;

fn observe(
    s: &StudioApp,
    cx: &gpui::App,
    step: &str,
    action: Option<&str>,
    owner: &mut Option<Visit>,
) -> Result<Option<(Value, Hit)>> {
    let b = &s.editor.outputs;
    ensure!(
        isolated(s)
            && s.tab == Tab::Review
            && s.editor_unobstructed()
            && !s.editor.capture
            && b.pending.is_none()
            && !b.confirm
            && b.error.is_none()
            && b.root == s.editor.lab,
        "Unowned review"
    );
    if b.scan || b.loading {
        return Ok(None);
    }
    let Some((file, l)) = b.chosen.as_ref().zip(b.loaded.as_ref()) else {
        return Ok(None);
    };
    let c = l.comparison.as_ref().context("No staged comparison")?;
    ensure!(
        Some(&file.root) == b.root.as_ref()
            && c.plan.files.len() == 3
            && c.selected().proposed.sha256 == l.sha,
        "Unexpected review identity"
    );
    if step == "sound" {
        ensure!(
            file.name() == "Lantern.glb" && l.sha == PARENT && !b.media_current,
            "Unexpected parent"
        );
        let (rows, _) = c.companions(&l.included).context("Missing companions")?;
        ensure!(
            rows.get(1)
                .is_some_and(|r| r.proposed.name == "Lantern_sound.wav"
                    && r.proposed.sha256 == NEW
                    && r.current.as_ref().is_some_and(|v| v.sha256 == OLD)),
            "Wrong sound row"
        );
        let Some(hit) = b.order_hits.sound() else {
            return Ok(None);
        };
        return Ok(Some((json!({"step":step,"sha":l.sha}), Some(hit))));
    }
    let item = c.selected();
    let pair = c.pair.as_ref().context("Missing review audio")?;
    let viewer = b.viewer.as_ref().context("Missing preview")?;
    let view = viewer.read(cx);
    ensure!(
        file.parent_submission().is_some()
            && file.decision_target().is_none()
            && file.name() == "Lantern_sound.wav"
            && item.proposed.sha256 == NEW
            && item.current.as_ref().is_some_and(|v| v.sha256 == OLD)
            && pair.kind == AssetKind::Audio
            && view.path.as_deref() == Some(pair.path(b.media_current)),
        "Unverified sound"
    );
    let id = viewer.entity_id();
    let visit = Arc::downgrade(&b.decision_visit);
    let (v, token) = owner.get_or_insert_with(|| (id, visit.clone()));
    ensure!(*v == id && token.ptr_eq(&visit), "Review replaced");
    let Some((sample, controls)) = view.seam_observation() else {
        return Ok(None);
    };
    ensure!(
        b.media_current == matches!(step, "old" | "reference")
            && sample["matched"] == matches!(step, "matched" | "old" | "reference" | "restored")
            && sample["seam"]
                == matches!(step, "preview" | "match" | "matched" | "reference" | "full"),
        "Unexpected audition state before {step}"
    );
    let hit = match action {
        Some("original") => Some(controls[0]),
        Some("match") => Some(controls[1]),
        Some("seam") => Some(controls[2]),
        _ => None,
    };
    Ok(Some((
        json!({"step":step,"action":action,"current":b.media_current,
        "sha":if b.media_current {OLD}else{NEW},"sample":sample,
        "decision":file.decision_target().is_some()}),
        hit,
    )))
}

async fn run(this: gpui::WeakEntity<StudioApp>, cx: &mut gpui::AsyncApp) -> Result<()> {
    let mut owner = None;
    let mut handle: Option<AnyWindowHandle> = None;
    for (step, action) in [
        ("sound", Some("sound")),
        ("inspect", Some("seam")),
        ("preview", None),
        ("match", Some("match")),
        ("matched", Some("left")),
        ("old", Some("seam")),
        ("reference", Some("right")),
        ("restored", Some("original")),
        ("again", Some("seam")),
        ("full", Some("seam")),
        ("finish", None),
    ] {
        let start = Instant::now();
        loop {
            ensure!(
                start.elapsed() < Duration::from_secs(10),
                "Missing paint at {step}"
            );
            cx.background_executor()
                .timer(Duration::from_millis(240))
                .await;
            let Some(window) = this.read_with(cx, |app, _| app.editor.windows.main)? else {
                continue;
            };
            ensure!(handle.is_none_or(|h| h == window), "Window replaced");
            let ready = cx.update_window(window, |_, w, cx| -> Result<bool> {
                if !w.is_window_active()
                    || cx.active_window() != Some(window)
                    || w.pending_input().is_some()
                    || w.modifiers().modified()
                {
                    ensure!(handle.is_none(), "Window lost focus at {step}");
                    return Ok(false);
                }
                let Some((mut row, hit)) =
                    this.read_with(cx, |app, cx| observe(app, cx, step, action, &mut owner))??
                else {
                    return Ok(false);
                };
                handle = Some(window);
                row["active"] = Value::Bool(true);
                if let Some(b) = hit {
                    ensure!(
                        b.origin.x >= px(0.)
                            && b.origin.y >= px(0.)
                            && b.size.width >= px(9.)
                            && b.size.height >= px(9.)
                            && b.right() <= w.viewport_size().width
                            && b.bottom() <= w.viewport_size().height,
                        "Clipped {step}"
                    );
                }
                row["hit"] = json!(hit.map(|b| [
                    f32::from(b.origin.x),
                    f32::from(b.origin.y),
                    f32::from(b.size.width),
                    f32::from(b.size.height)
                ]));
                println!("MAGS_AUDIO_SEAM {row}");
                if let Some(b) = hit {
                    let position = b.center();
                    let button = MouseButton::Left;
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
                    w.dispatch_event(
                        PlatformInput::MouseUp(MouseUpEvent {
                            position,
                            button,
                            click_count: 1,
                            modifiers: Default::default(),
                        }),
                        cx,
                    );
                } else if let Some(key @ ("left" | "right")) = action {
                    w.dispatch_keystroke(Keystroke::parse(key).unwrap(), cx);
                } else {
                    ensure!(action.is_none(), "Missing measured button");
                }
                Ok(true)
            })??;
            if ready {
                break;
            }
        }
        if step == "preview" {
            println!("MAGS_AUDIO_SEAM_CAPTURE preview");
            std::io::stdout().flush()?;
            cx.background_executor()
                .timer(Duration::from_millis(4500))
                .await;
        }
    }
    println!("MAGS_AUDIO_SEAM_DONE");
    Ok(())
}
