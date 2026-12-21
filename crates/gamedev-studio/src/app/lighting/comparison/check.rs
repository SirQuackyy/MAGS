//! Offline playback of four previously verified captures. No Studio, project
//! assets, heartbeat, command mailbox or Restore ticket exists for this lab.
use super::*;
use anyhow::{ensure, Context as _};
use gpui::{
    point, AnyWindowHandle, AppContext, AsyncApp, MouseButton, MouseDownEvent, MouseMoveEvent,
    MouseUpEvent, PlatformInput, WeakEntity,
};
use std::{env, fs};
use studio_core::golden::sha256_hex;

fn guard(root: &Path) -> Result<Value> {
    let home = root.parent().context("No lab home")?;
    let marker = root.join(".mags-comparison");
    ensure!(
        env::var("MAGS_PRESET_REPLAY")? == "1"
            && env::var("MAGS_CHECK_INPUT")? == "lighting-trial"
            && env::var("MAGS_DISABLE_STREAM")? == "1"
            && env::var("MAGS_EDITOR_START")? == "lighting"
            && env::var("GIT_ALLOW_PROTOCOL")? == ""
            && studio_core::config::studio_config_dir() == Some(home.join("prefs/gamedev-studio"))
            && studio_core::config::studio_data_dir() == Some(home.join("data/gamedev-studio"))
            && root.canonicalize()? == root
            && root.file_name().is_some_and(|n| n == "Lab")
            && home == Path::new(&env::var("HOME")?)
            && root
                .join(".mags-disposable")
                .symlink_metadata()
                .is_ok_and(|m| m.is_file() && m.len() == 0)
            && marker
                .symlink_metadata()
                .is_ok_and(|m| m.is_file() && m.len() < 8192)
            && [
                ".git",
                "Assets",
                "Packages",
                "ProjectSettings",
                "Design",
                ".gamedev-studio",
                "Library/AgentBridge/heartbeat.json",
                "Library/AgentBridge/inbox",
                "Library/AgentBridge/outbox"
            ]
            .iter()
            .all(|n| root
                .join(n)
                .symlink_metadata()
                .is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound))
    );
    let bytes = fs::read(marker)?;
    ensure!(sha256_hex(&bytes) == env::var("MAGS_PRESET_MANIFEST")?);
    let v: Value = serde_json::from_slice(&bytes)?;
    ensure!(
        v["scene"] == "Assets/North Pier.unity"
            && v["selectedCamera"] == true
            && study::hex(v["projection"].as_str().unwrap_or(""), 64)
            && study::hex(v["camera"].as_str().unwrap_or(""), 64)
    );
    Ok(v)
}

fn load(root: &Path) -> Result<Comparison> {
    let v = guard(root)?;
    let read = |side: &str| {
        study::verified_png(
            root,
            v["nonce"].as_str().unwrap_or(""),
            side,
            v[side].as_str().unwrap_or(""),
        )
    };
    Ok(Comparison::new(
        (read("before")?, read("after")?),
        Some(review::Matched {
            frames: (read("fixed-before")?, read("fixed-after")?),
            view: "Main Camera".into(),
            selected: true,
            source_post: [false, true],
            // The historical manifest attests the frames and camera flags only.
            renderer_post: [review::RendererPost::Unknown; 2],
        }),
    ))
}

pub(super) fn offline(s: &StudioApp) -> bool {
    s.backend.studio().is_none()
        && s.tab == Tab::Lighting
        && !s.palette_open
        && s.lighting.outcome.is_none()
        && s.lighting.busy.is_none()
        && !s.lighting.baking
        && s.lighting.study.is_none()
        && s.lighting.bake_proposal.is_none()
        && s.output_root()
            .is_some_and(|r| s.offline_lab_window(&r).is_some() && guard(&r).is_ok())
}

impl StudioApp {
    pub(in crate::app) fn check_lighting_comparison(&mut self, cx: &mut Context<Self>) {
        let Some(root) = self
            .output_root()
            .filter(|_| self.backend.studio().is_none())
        else {
            eprintln!("MAGS_PRESET_ABORT initial");
            cx.quit();
            return;
        };
        let task = self.backend.rt.spawn_blocking(move || load(&root));
        self._tasks.push(cx.spawn(async move |s, cx| {
            match task.await {
                Ok(Ok(sample)) => {
                    if replay(&s, cx, sample).await.is_ok() {
                        println!("MAGS_PRESET_DONE");
                    } else {
                        eprintln!("MAGS_PRESET_ABORT replay");
                    }
                }
                _ => eprintln!("MAGS_PRESET_ABORT source"),
            }
            cx.update(|app| app.quit());
        }));
    }
}

async fn wait(cx: &AsyncApp, ms: u64) {
    cx.background_executor()
        .timer(Duration::from_millis(ms))
        .await;
}

async fn replay(app: &WeakEntity<StudioApp>, cx: &mut AsyncApp, sample: Comparison) -> Result<()> {
    let hold = env::var("MAGS_PRESET_HOLD")?.parse::<u64>()?;
    ensure!(hold <= 15);
    let mut window = None;
    for _ in 0..70 {
        wait(cx, 125).await;
        window = app.update(cx, |s, _| s.offline_lab_window(&s.output_root()?))?;
        if window.is_some() {
            break;
        }
    }
    let window = window.context("Missing window")?;
    let focus = app.update(cx, |s, cx| -> Result<_> {
        ensure!(offline(s) && s.lighting.comparison_sample.is_none());
        s.lighting_reload(cx);
        s.lighting.comparison_sample = Some(sample);
        cx.notify();
        Ok(s.focus.clone())
    })??;
    cx.update_window(window, |_, w, cx| {
        cx.activate(true);
        w.activate_window();
        w.focus(&focus, cx);
    })?;
    for _ in 0..45 {
        wait(cx, 135).await;
        if cx.update_window(window, |_, w, _| w.is_window_active())? {
            break;
        }
    }
    for (step, slot) in [
        ("drag", 7),
        ("as-applied", 1),
        ("heat", 5),
        ("fixed", 0),
        ("before", 2),
        ("after", 4),
        ("wipe", 3),
        ("finish", 7),
    ] {
        if observe(app, cx, window, step, slot, hold).await.is_err() {
            eprintln!("MAGS_PRESET_ABORT step={step}");
            bail!("Observation failed");
        }
    }
    Ok(())
}

async fn observe(
    app: &WeakEntity<StudioApp>,
    cx: &mut AsyncApp,
    window: AnyWindowHandle,
    step: &str,
    slot: usize,
    hold: u64,
) -> Result<()> {
    for _ in 0..60 {
        wait(cx, 135).await;
        let state=app.update(cx,|s,cx|->Result<Option<_>> {
            ensure!(offline(s) && s.output_root().is_some_and(|r|s.offline_lab_window(&r)==Some(window)));
            cx.notify();
            let ui=&s.lighting;
            let t=&ui.result_wipe;
            let current=ui.comparison_sample.as_ref().context("No sample")?;
            let fixed=current.fixed.as_ref().context("No matched pair")?;
            let pair=if current.mode.fixed {&fixed.pair} else {&current.raw};
            let scroll=&s.nav.sections.scroll;
            let mask=scroll.bounds();
            let target=if slot==7 {t.wipe.get()} else {t.buttons[slot].get()};
            let picture=if current.mode.heat {t.buttons[6].get()} else {t.wipe.get()};
            let (Some(target),Some(picture))=(target,picture) else {
                // Center the visible half if scrolling to the bottom clipped
                // its sibling. Only dispatch once both have painted.
                let offset=scroll.offset();
                let y=match (target,picture) {
                    (None,Some(p))=>offset.y+mask.center().y-p.top()-px(45.),
                    (Some(t),None)=>offset.y+mask.center().y-t.bottom()-px(140.),
                    _=>-scroll.max_offset().y,
                };
                scroll.set_offset(point(offset.x,px(f32::from(y).clamp(-f32::from(scroll.max_offset().y),0.))));
                return Ok(None);
            };
            if mask.size.height<=px(40.) {return Ok(None);}
            let top=if step=="as-applied" {target.top().min(picture.top())} else {target.top()};
            let bottom=if step=="as-applied" {target.bottom().max(picture.bottom())} else {target.bottom()};
            if top<mask.top()+px(3.) || bottom>mask.bottom()-px(3.) {
                let offset=scroll.offset();
                let y=offset.y+mask.center().y-(top+bottom)*0.5;
                scroll.set_offset(point(offset.x,px(f32::from(y).clamp(-f32::from(scroll.max_offset().y),0.))));
                return Ok(None);
            }
            let start=target.center();
            let end=if step=="drag" {point(target.left()+target.size.width*0.31,start.y)} else {start};
            ensure!(!t.dragging && target.size.width>px(10.) && target.size.height>px(8.)
                && start.x<mask.right()-px(3.) && end.x>mask.left()+px(3.));
            let hash=|image:&Arc<RenderImage>|->Result<String> {
                let b=image.as_bytes(0).context("No pixels")?;
                ensure!(b.len()==960*540*4);
                Ok(sha256_hex(b))
            };
            let observation=json!({
                "step":step,"slot":slot,"fixed":current.mode.fixed,"heat":current.mode.heat,
                "left":hash(&pair.frames.0)?,"right":hash(&pair.frames.1)?,"heatmap":hash(&pair.changes)?,
                "pct":pair.percentage,"split":t.split,"dragging":t.dragging,"offline":true,
                "mask":([mask.left(),mask.top(),mask.right(),mask.bottom()].map(f32::from)),
                "from":([start.x,start.y].map(f32::from)),"to":([end.x,end.y].map(f32::from)),
                "picture":([picture.left(),picture.top(),picture.right(),picture.bottom()].map(f32::from))
            });
            Ok(Some((start,end,observation)))
        })??;
        let Some((start, end, obs)) = state else {
            continue;
        };
        ensure!(cx.update_window(window, |_, w, _| w.is_window_active())?);
        println!("MAGS_PRESET_OBSERVE {obs}");
        if step == "finish" {
            return Ok(());
        }
        if step == "as-applied" {
            println!("MAGS_PRESET_PREVIEW {}", std::process::id());
            wait(cx, hold * 1000).await;
        }
        app.update(cx,|s,_|->Result<()>{
            ensure!(offline(s));
            let t=&s.lighting.result_wipe;
            let hit=if slot==7 {t.wipe.get()} else {t.buttons[slot].get()};
            ensure!(hit.is_some_and(|b|b.center()==start) && json!(t.split)==obs["split"] &&
                    s.lighting.comparison_sample.as_ref().is_some_and(|c|obs["fixed"]==c.mode.fixed && obs["heat"]==c.mode.heat));
            Ok(())
        })??;
        cx.update_window(window, |_, w, cx| -> Result<()> {
            let size = w.viewport_size();
            ensure!(
                w.is_window_active()
                    && end.x > px(0.)
                    && start.x < size.width
                    && start.y > px(0.)
                    && start.y < size.height
            );
            let button = MouseButton::Left;
            w.dispatch_event(
                PlatformInput::MouseMove(MouseMoveEvent {
                    position: start,
                    pressed_button: None,
                    modifiers: Default::default(),
                }),
                cx,
            );
            w.dispatch_event(
                PlatformInput::MouseDown(MouseDownEvent {
                    position: start,
                    button,
                    click_count: 1,
                    first_mouse: false,
                    modifiers: Default::default(),
                }),
                cx,
            );
            if step == "drag" {
                w.dispatch_event(
                    PlatformInput::MouseMove(MouseMoveEvent {
                        position: end,
                        pressed_button: Some(button),
                        modifiers: Default::default(),
                    }),
                    cx,
                );
            }
            w.dispatch_event(
                PlatformInput::MouseUp(MouseUpEvent {
                    position: end,
                    button,
                    click_count: 1,
                    modifiers: Default::default(),
                }),
                cx,
            );
            Ok(())
        })??;
        wait(cx, 185).await;
        return Ok(());
    }
    bail!("No measured control")
}
