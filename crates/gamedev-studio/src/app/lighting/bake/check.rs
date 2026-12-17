//! GPUI clicks use an empty, marked staging root. The optional test relay
//! checks a separate disposable Editor and forwards only two review reads.
//! The desktop never receives that project's path or any writable capability.
use super::*;
use anyhow::{bail, ensure, Context as _};
use gpui::{
    canvas, point, AnyWindowHandle, AppContext, AsyncApp, Bounds, MouseButton, MouseDownEvent,
    MouseMoveEvent, MouseUpEvent, Pixels, PlatformInput, WeakEntity,
};
use std::{cell::Cell, env, fs, rc::Rc};
use studio_core::config::StudioConfig;

#[derive(Default)]
pub struct Hits([Rc<Cell<Option<Bounds<Pixels>>>>; 9]);

impl Hits {
    pub(super) fn reset(&self) {
        for b in &self.0 {
            b.set(None);
        }
    }

    pub(super) fn marker(&self, slot: usize) -> impl IntoElement {
        let hit = self.0[slot].clone();
        canvas(|_, _, _| {}, move |b, _, _, _| hit.set(Some(b)))
            .absolute()
            .top_0()
            .left_0()
            .size_full()
    }
}

fn absent(root: &Path, name: &str) -> bool {
    root.join(name)
        .symlink_metadata()
        .is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound)
}

pub(super) fn relay() -> bool {
    env::var("MAGS_BAKE_READ_RELAY").as_deref() == Ok("1")
}

fn guard(root: &Path) -> Result<()> {
    let home = root.parent().context("No fixture home")?;
    let nonce = env::var("MAGS_BAKE_NONCE")?;
    let marker = root.join(".mags-bake-read");
    let heartbeat = root.join("Library/AgentBridge/heartbeat.json");
    ensure!(
        read_only_lab()
            && root.file_name().is_some_and(|n| n == "Lab")
            && root.canonicalize()? == root
            && Path::new(&env::var("HOME")?) == home
            && env::var("MAGS_EDITOR_START")? == "lighting"
            && env::var("MAGS_DISABLE_STREAM")? == "1"
            && env::var("GIT_ALLOW_PROTOCOL")? == ""
            && studio_core::config::studio_config_dir() == Some(home.join("prefs/gamedev-studio"))
            && studio_core::config::studio_data_dir() == Some(home.join("data/gamedev-studio"))
            && nonce.len() == 32
            && nonce.as_bytes().iter().all(u8::is_ascii_hexdigit)
            && marker.canonicalize()? == marker
            && marker.metadata()?.len() == 32
            && fs::read_to_string(marker)? == nonce
            && root
                .join(".mags-disposable")
                .symlink_metadata()
                .is_ok_and(|m| m.is_file() && m.len() == 0)
            && [
                "Assets",
                "Packages",
                "ProjectSettings",
                ".git",
                "Design",
                ".mags-workspace.json"
            ]
            .iter()
            .all(|p| absent(root, p))
            && heartbeat.canonicalize()? == heartbeat
            && heartbeat.metadata()?.len() < 4096
    );
    let pulse: Value = serde_json::from_slice(&fs::read(heartbeat)?)?;
    let age = studio_core::db::now_ms().saturating_sub(pulse["utcMs"].as_i64().unwrap_or(0));
    let version = if relay() {
        let pin = root.join(".mags-bake-relay");
        ensure!(
            pin.canonicalize()? == pin
                && pin.metadata()?.len() == 32
                && fs::read_to_string(pin)? == nonce
        );
        "MAGS READ RELAY"
    } else {
        ensure!(absent(root, ".mags-bake-relay"));
        "MAGS OFFLINE BAKE"
    };
    ensure!(
        pulse["unityVersion"] == version
            && pulse["fixture"] == nonce
            && pulse["projectPath"] == json!(root)
            && pulse["pid"] == env::var("MAGS_BAKE_PEER")?.parse::<u32>()?
            && pulse["protocol"] == 1
            && (-1000..5000).contains(&age)
    );
    for dir in ["inbox", "outbox"] {
        let p = root.join("Library/AgentBridge").join(dir);
        ensure!(p.is_dir() && p.canonicalize()? == p);
    }
    Ok(())
}

async fn open(root: PathBuf) -> Result<Arc<Studio>> {
    guard(&root)?;
    ensure!(absent(&root, ".gamedev-studio"));
    let (tx, _rx) = studio_core::events::channel();
    let mut config = StudioConfig::default();
    config.blender.host.clear();
    Studio::open(&root, config, tx).await
}

impl StudioApp {
    pub(in crate::app) fn check_bake_panel(&mut self, cx: &mut Context<Self>) {
        let Some(root) = self
            .output_root()
            .filter(|_| self.backend.studio().is_none())
        else {
            eprintln!("MAGS_BAKE_ABORT initial");
            cx.quit();
            return;
        };
        let task = self.backend.rt.spawn(open(root));
        self._tasks.push(cx.spawn(async move |this, cx| {
            if let Ok(Ok(studio)) = task.await {
                let result = replay(&this, cx, &studio).await;
                let closed = this.update(cx, |app, _| {
                    let mut owner = app.backend.studio.lock().unwrap();
                    if owner
                        .as_ref()
                        .is_some_and(|other| Arc::ptr_eq(other, &studio))
                    {
                        owner.take();
                    }
                    app.backend.rt.spawn(async move {
                        studio.shutdown().await;
                    })
                });
                let closed = match closed {
                    Ok(t) => t.await.is_ok(),
                    Err(_) => false,
                };
                if result.is_ok() && closed {
                    println!("MAGS_BAKE_DONE");
                } else {
                    eprintln!("MAGS_BAKE_ABORT playback");
                }
            } else {
                eprintln!("MAGS_BAKE_ABORT setup");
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

struct Replay<'a> {
    app: &'a WeakEntity<StudioApp>,
    studio: &'a Arc<Studio>,
    window: AnyWindowHandle,
}

impl Replay<'_> {
    fn current(&self, s: &StudioApp) -> bool {
        let ui = &s.lighting;
        s.offline_lab_window(&self.studio.paths.root) == Some(self.window)
            && s.backend
                .studio()
                .is_some_and(|p| Arc::ptr_eq(&p, self.studio))
            && s.bake_idle(&ui.owner)
            && ui.outcome.is_none()
            && ui.bake_started.is_none()
            && ui.bake_progress.is_none()
            && ui
                .bake_proposal
                .as_ref()
                .is_none_or(|p| s.sun_current(&p.project))
    }

    async fn step(&self, cx: &mut AsyncApp, step: &str, slot: usize, hold: u64) -> Result<()> {
        ensure!(slot < 8);
        for _ in 0..64 {
            wait(cx, 125).await;
            let next=self.app.update(cx, |s,cx| -> Result<Option<Value>> {
                cx.notify();
                if !self.current(s) { return Ok(None); }
                let ui=&s.lighting;
                let scroll=&s.nav.sections.scroll;
                let mask=scroll.bounds();
                let hit=|slot:usize|ui.bake_hits.0[slot].get();
                let Some(target)=hit(slot) else {
                    if scroll.max_offset().y>px(0.) {
                        scroll.set_offset(point(px(0.),-scroll.max_offset().y));
                    }
                    return Ok(None);
                };
                // A taller receipt may appear below the previous scroll boundary.
                // Reveal the newly measured panel before looking for its actions.
                let needs_review = ui.bake_proposal.is_some();
                let capture=step=="change-quality";
                if (needs_review && hit(7).is_none()) || (capture && (hit(0).is_none() || hit(8).is_none())) {
                    scroll.set_offset(point(px(0.),-scroll.max_offset().y));
                    return Ok(None);
                }
                let top=if capture {hit(0).context("Missing mode")?.top()} else {target.top()};
                let bottom=if capture {hit(8).context("Missing review")?.bottom()} else {target.bottom()};
                let position=target.center();
                if top < mask.top()+px(3.) || bottom > mask.bottom()-px(3.) {
                    let offset=scroll.offset();
                    let y=offset.y+mask.center().y-(top+bottom)*0.5;
                    scroll.set_offset(point(offset.x,px(f32::from(y).clamp(-f32::from(scroll.max_offset().y),0.))));
                    return Ok(None);
                }
                ensure!(target.size.width>px(10.) && target.size.height>px(8.)
                    && position.x>mask.left()+px(3.) && position.x<mask.right()-px(3.));
                let review=ui.bake_proposal.as_ref().map(|p|&p.shown.raw);
                let result=match &ui.bake_notice {
                    None=>"none",
                    Some((false,msg)) if msg.contains("Older AgentBridge")=>"legacy",
                    Some((false,msg)) if msg.contains("Bake review does not match")=>"stale",
                    _=>bail!("Unexpected notice"),
                };
                let ready=ui.bake_proposal.as_ref().is_some_and(|p|p.shown.ready(ui.bake_mode,ui.bake_quality,&p.shown.ticket));
                if ready!=hit(8).is_some() || review.is_some()!=hit(7).is_some()
                    || (ui.bake_mode!=BakeMode::Realtime)!=hit(6).is_some() { return Ok(None); }
                Ok(Some(json!({
                    "step":step,"slot":slot,"x":f32::from(position.x),"y":f32::from(position.y),
                    "mask":([mask.left(),mask.top(),mask.right(),mask.bottom()].map(f32::from)),
                    "mode":format!("{:?}",ui.bake_mode),"quality":format!("{:?}",ui.bake_quality),
                    "review":review,"notice":result,"ready":ready,"dismiss":hit(7).is_some(),
                    "confirm":hit(8).is_some(),"reviewButton":hit(6).is_some(),"offline":!relay(),
                    "relay":relay(),"confirmationDisabled":read_only_lab()
                })))
            })??;
            let Some(state) = next else { continue };
            guard(&self.studio.paths.root)?;
            ensure!(cx.update_window(self.window, |_, w, _| w.is_window_active())?);
            println!("MAGS_BAKE_OBSERVE {state}");
            if step == "finish" {
                return Ok(());
            }
            if step == "change-quality" {
                println!("MAGS_BAKE_PREVIEW {}", std::process::id());
                wait(cx, hold * 1000).await;
                guard(&self.studio.paths.root)?;
            }
            let position = self.app.update(cx, |s, _| -> Result<_> {
                ensure!(self.current(s));
                let ui = &s.lighting;
                let pos = ui.bake_hits.0[slot]
                    .get()
                    .context("Control moved")?
                    .center();
                ensure!(
                    state["x"] == json!(f32::from(pos.x))
                        && state["y"] == json!(f32::from(pos.y))
                        && state["review"]
                            == json!(ui.bake_proposal.as_ref().map(|p| &p.shown.raw))
                );
                Ok(pos)
            })??;
            cx.update_window(self.window, |_, w, cx| -> Result<()> {
                let size = w.viewport_size();
                ensure!(
                    w.is_window_active()
                        && position.x > px(0.)
                        && position.x < size.width
                        && position.y > px(0.)
                        && position.y < size.height
                );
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
                Ok(())
            })??;
            wait(cx, 195).await;
            return Ok(());
        }
        bail!("No visible target")
    }
}

async fn replay(
    app: &WeakEntity<StudioApp>,
    cx: &mut AsyncApp,
    studio: &Arc<Studio>,
) -> Result<()> {
    let hold = env::var("MAGS_BAKE_HOLD")?.parse::<u64>()?;
    ensure!(hold <= 15);
    let root = &studio.paths.root;
    let mut window = None;
    for _ in 0..70 {
        wait(cx, 125).await;
        window = app.update(cx, |s, _| s.offline_lab_window(root))?;
        if window.is_some() {
            break;
        }
    }
    let window = window.context("No offline window")?;
    let focus = app.update(cx, |s, cx| -> Result<_> {
        ensure!(s.backend.studio().is_none() && s.tab == Tab::Lighting);
        *s.backend.studio.lock().unwrap() = Some(studio.clone());
        s.lighting_reload(cx);
        cx.notify();
        Ok(s.focus.clone())
    })??;
    cx.update_window(window, |_, w, cx| {
        cx.activate(true);
        w.activate_window();
        w.focus(&focus, cx);
    })?;
    for _ in 0..45 {
        wait(cx, 145).await;
        if cx.update_window(window, |_, w, _| w.is_window_active())? {
            break;
        }
    }
    let run = Replay {
        app,
        studio,
        window,
    };
    if relay() {
        for (step, slot) in [
            ("live-mixed", 6),
            ("change-quality", 4),
            ("live-baked", 2),
            ("live-review", 6),
            ("dismiss-ready", 7),
            ("finish", 6),
        ] {
            if let Err(error) = run.step(cx, step, slot, hold).await {
                eprintln!("MAGS_BAKE_ABORT step={step}");
                return Err(error);
            }
        }
        return Ok(());
    }
    for (step, slot) in [
        ("legacy", 6),
        ("upgrade", 6),
        ("dismiss-block", 7),
        ("wrong-epoch", 6),
        ("fully", 2),
        ("medium", 4),
        ("review", 6),
        ("change-quality", 5),
        ("occupied", 6),
        ("realtime", 0),
        ("mixed", 1),
        ("draft", 3),
        ("last", 6),
        ("dismiss-ready", 7),
        ("finish", 6),
    ] {
        if let Err(error) = run.step(cx, step, slot, hold).await {
            eprintln!("MAGS_BAKE_ABORT step={step}");
            return Err(error);
        }
    }
    Ok(())
}
