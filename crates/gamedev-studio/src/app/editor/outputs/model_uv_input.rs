//! Window-local clicks for tools/editor-lab/model_uv.py. Only a hash-pinned,
//! disconnected copy is accepted. A screenshot receipt never advances input
//! without rechecking the same painted targets and preview owner.
use super::*;
use gpui::{AppContext, MouseUpEvent, PlatformInput};
use std::io::Write;

const MODEL: &str = "Assets/Lantern.glb";
const HASH: &str = "6946f3d61f5f7380afb82656309f1b211e26ece2e36a3705de0db0a699591597";

const MAP_BYTES: u64 = 78288;
const MAP_HASH: &str = "12b988764c1d5fb16f8b36133f9a11e77f96be2a9a77a146e3e5d8ed4d247fbf";

const LEVEL_HASH: &str = "fd9f00b8cdee1bb7d0d20d360f95d92a68b80512b8bb23cc425e082b9324bcac";
fn levels() -> bool {
    std::env::var("MAGS_CHECK_MODEL_LEVELS").as_deref() == Ok("1")
}

fn maps() -> bool {
    std::env::var("MAGS_CHECK_MODEL_MAPS").as_deref() == Ok("1")
}

fn pin() -> &'static str {
    if levels() { LEVEL_HASH } else if maps() { MAP_HASH } else { HASH }
}

fn isolated(s: &StudioApp) -> bool {
    repeat_input::safe(s)
        && std::env::var("MAGS_CHECK_MODEL_UV").as_deref() == Ok("1")
        && std::env::var("MAGS_CHECK_INPUT").as_deref() == Ok("outputs")
        && std::env::var_os("MAGS_REVIEW_FIXTURE").is_none()
        && (std::env::var_os("MAGS_CHECK_MODEL_MAPS").is_none() || maps())
        && (std::env::var_os("MAGS_CHECK_MODEL_LEVELS").is_none() || (levels() && !maps()))
        && s.editor.lab.as_ref().is_some_and(|root| {
            root.canonicalize().as_ref().ok() == Some(root)
                && !root.join(".git").exists()
                && !root.join("Library/AgentBridge/heartbeat.json").exists()
                && [".mags-disposable", ".mags-model-uv"].iter().all(|marker| {
                    root.join(marker)
                        .symlink_metadata()
                        .is_ok_and(|m| m.is_file() && m.len() == 0)
                })
                && (!levels() || root.join(".mags-model-levels").symlink_metadata()
                    .is_ok_and(|m| m.is_file() && m.len() == 0))
                && (!maps()
                    || root
                        .join(".mags-model-maps")
                        .symlink_metadata()
                        .is_ok_and(|m| m.is_file() && m.len() == 0))
                && project_path(root, Path::new(MODEL)).is_ok_and(|path| {
                    path.metadata()
                        .is_ok_and(|m| m.len() == if levels() { 27004 } else if maps() { MAP_BYTES } else { 26320 })
                        && studio_core::review::sha256_file(&path).is_ok_and(|h| h == pin())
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
        || data.sha != pin()
        || data.path != file.file().ok()?
        || data.comparison.is_some()
        || render.path.as_ref() != Some(&data.path)
        || render.kind != Some(AssetKind::Model)
    {
        return None;
    }
    let report = render.uv_lab_sample()?;
    let handle = e.windows.main?;
    let active = Arc::downgrade(b.request.as_ref()?);
    let expected = owner.get_or_insert_with(|| (handle, active.clone(), viewer.clone()));
    (expected.0 == handle && expected.1.ptr_eq(&active) && &expected.2 == viewer).then_some(report)
}

impl StudioApp {
    pub(super) fn check_model_uv(&mut self, cx: &mut Context<Self>) {
        if !isolated(self) {
            eprintln!("MAGS_UV_BLOCKED isolation");
            cx.quit();
            return;
        }
        self.show_outputs(Some(MODEL.into()), cx);
        self._tasks.push(cx.spawn(async move |this, cx| {
            if let Err(error) = run(this, cx).await {
                eprintln!("MAGS_UV_BLOCKED {error}");
            }
            cx.update(|app| app.quit());
        }));
    }
}

async fn run(this: gpui::WeakEntity<StudioApp>, cx: &mut gpui::AsyncApp) -> Result<()> {
    let mut owner = None;
    let root = this
        .read_with(cx, |s, _| s.editor.lab.clone())?
        .context("Missing UV lab")?;
    let plan: &[(&str, &str, &str, &str)] = if levels() {
        &[
            ("orbit", "model", "canvas", ""),
            ("first", "model", "lod-next", ""),
            ("second", "model", "lod-next", "fine"),
            ("all", "model", "lod-next", "coarse"),
            ("finish", "model", "", "all"),
        ]
    } else if maps() {
        &[
            ("orbit", "model", "canvas", ""),
            ("maps", "model", "material-maps", ""),
            ("metal", "normal0", "map-metallic", "normal"),
            ("rough", "metallic0", "map-roughness", "metallic"),
            ("next", "roughness0", "material-next", "roughness"),
            ("prev", "roughness1", "material-prev", "second"),
            ("occlusion", "roughness0", "map-occlusion", ""),
            ("restore", "occlusion0", "map-roughness", "occlusion"),
            ("uv", "roughness0", "uv1", ""),
            ("back", "uv1", "material-maps", "uv1"),
            ("return", "roughness0", "model", ""),
            ("finish", "model", "", "model"),
        ]
    } else {
        &[
            ("orbit", "model", "canvas", ""),
            ("uv0", "model", "uv0", ""),
            ("flag", "uv0", "flagged", "uv0"),
            ("unflag", "uv0", "flagged", "flagged"),
            ("uv1", "uv0", "uv1", ""),
            ("return", "uv1", "model", "uv1"),
            ("finish", "model", "", "model"),
        ]
    };
    for &(step, mode, target, frame) in plan {
        let started = Instant::now();
        let sample = loop {
            ensure!(
                started.elapsed() < Duration::from_secs(12),
                "Missing painted control at {step}"
            );
            cx.background_executor()
                .timer(Duration::from_millis(180))
                .await;
            let Some(sample) = this.read_with(cx, |s, cx| observe(s, cx, &mut owner))? else {
                continue;
            };
            let expected = match step {
                "second" => json!(0),
                "all" => json!(1),
                _ => Value::Null,
            };
            if (!levels() || sample["level"] == expected) && sample["mode"] == mode
                && sample["flagged"] == (step == "unflag")
                && (target.is_empty() || sample["hits"][target].is_array())
            {
                break sample;
            }
        };
        let window = owner.as_ref().context("Missing window")?.0;
        if !frame.is_empty() {
            let ack = root.join(format!(".captured-{frame}"));
            ensure!(!ack.exists(), "Old capture receipt");
            println!("MAGS_UV_CAPTURE {frame}");
            std::io::stdout().flush()?;
            let start = Instant::now();
            while !ack
                .symlink_metadata()
                .is_ok_and(|m| m.is_file() && m.len() == 0)
            {
                ensure!(
                    start.elapsed() < Duration::from_secs(9),
                    "Missing capture at {frame}"
                );
                cx.background_executor()
                    .timer(Duration::from_millis(60))
                    .await;
            }
            ensure!(
                this.read_with(cx, |s, cx| observe(s, cx, &mut owner))?
                    .as_ref()
                    == Some(&sample),
                "Preview changed during capture at {frame}"
            );
        }
        cx.update_window(window, |_, w, cx| -> Result<()> {
            ensure!(
                w.is_window_active()
                    && cx.active_window() == Some(window)
                    && !w.modifiers().modified()
                    && w.pending_input().is_none(),
                "Wrong window or held input at {step}"
            );
            let viewport = w.viewport_size();
            let size = [f32::from(viewport.width), f32::from(viewport.height)];
            println!(
                "MAGS_UV {}",
                json!({"before":step,"sha":pin(),"sameLoad":true,"window":size,"sample":sample})
            );
            if target.is_empty() {
                return Ok(());
            }
            let [x, y, width, height]: [f32; 4] =
                serde_json::from_value(sample["hits"][target].clone())?;
            ensure!(
                x >= 0.
                    && y >= 0.
                    && width >= 10.
                    && height >= 10.
                    && x + width <= size[0] + 1.
                    && y + height <= size[1] + 1.,
                "Clipped {target}"
            );
            let position = point(px(x + width / 2.), px(y + height / 2.));
            let button = MouseButton::Left;
            let mov = |position, pressed_button| {
                PlatformInput::MouseMove(MouseMoveEvent {
                    position,
                    pressed_button,
                    modifiers: Default::default(),
                })
            };
            w.dispatch_event(mov(position, None), cx);
            w.dispatch_event(
                PlatformInput::MouseDown(MouseDownEvent {
                    button,
                    position,
                    click_count: 1,
                    first_mouse: false,
                    modifiers: Default::default(),
                }),
                cx,
            );
            let end = if step == "orbit" {
                ensure!(width >= 128. && height >= 80., "Clipped model");
                let end = position + point(px(48.), px(20.));
                w.dispatch_event(mov(end, Some(button)), cx);
                end
            } else {
                position
            };
            w.dispatch_event(
                PlatformInput::MouseUp(MouseUpEvent {
                    button,
                    position: end,
                    click_count: 1,
                    modifiers: Default::default(),
                }),
                cx,
            );
            w.dispatch_event(mov(point(px(4.), px(4.)), None), cx);
            Ok(())
        })??;
    }
    println!("MAGS_UV_DONE");
    Ok(())
}
