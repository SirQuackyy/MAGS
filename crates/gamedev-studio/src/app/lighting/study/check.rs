//! Debug-only GPUI input. Each mutation is gated by a fresh observation
//! from the external verifier. The driver never sends a Unity edit itself.
use super::*;
use anyhow::Context as _;
use anyhow::{bail, ensure};
use gpui::{
    point, AnyWindowHandle, AppContext, AsyncApp, MouseButton, MouseDownEvent, MouseMoveEvent,
    MouseUpEvent, PlatformInput, WeakEntity,
};
use std::{env, fs};
use studio_core::config::StudioConfig;

const FILE: &str = "Library/MagsSunInput.json";
const SCENE: &str = "Assets/North Pier.unity";

#[derive(Deserialize, Clone, PartialEq)]
#[serde(deny_unknown_fields)]
struct Lease {
    pid: u32,
    epoch: String,
    sun: String,
    nonce: String,
    scene: String,
    expires: i64,
    hold: u64,
}

fn local(root: &Path, name: &str, limit: u64) -> Result<PathBuf> {
    let p = root.join(name);
    let m = p.symlink_metadata()?;
    ensure!(m.is_file() && m.len() <= limit && p.canonicalize()? == p);
    Ok(p)
}

impl Lease {
    fn read(root: &Path) -> Result<Self> {
        let lease: Self = serde_json::from_slice(&fs::read(local(root, FILE, 4096)?)?)?;
        let h: Value = serde_json::from_slice(&fs::read(local(
            root,
            "Library/AgentBridge/heartbeat.json",
            16_384,
        )?)?)?;
        let now = studio_core::db::now_ms();
        let path = Path::new(h["projectPath"].as_str().context("Missing lab")?);
        ensure!(
            root.file_name().is_some_and(|n| n == "Lab")
                && root.canonicalize()? == root
                && !root.join(".git").try_exists()?
                && !root.join(".mags-workspace.json").try_exists()?
                && fs::metadata(local(root, ".mags-disposable", 0)?)?.len() == 0
                && local(root, "Assets/Editor/PierLab.cs", 65_536)?.is_file()
                && lease.pid > 0
                && env::var("MAGS_SUN_INPUT_PID")?.parse::<u32>()? == lease.pid
                && env::var("MAGS_CHECK_INPUT")? == "lighting-sun"
                && env::var("MAGS_DISABLE_STREAM")? == "1"
                && env::var("MAGS_EDITOR_START")? == "lighting"
                && env::var("GIT_ALLOW_PROTOCOL")? == ""
                && lease.hold <= 15
                && hex(&lease.nonce, 32)
                && lease.nonce == env::var("MAGS_SUN_INPUT_NONCE")?
                && hex(&lease.epoch, 32)
                && !lease.sun.is_empty()
                && (1..=180_000).contains(&lease.expires.saturating_sub(now))
                && path.canonicalize()? == root
                && h["pid"] == lease.pid
                && h["protocol"] == 1
                && h["unityVersion"] == "6000.5.10f1"
                && (-1000..5000).contains(&now.saturating_sub(h["utcMs"].as_i64().unwrap_or(0)))
                && h["isPlaying"] == false
                && h["isUpdating"] == false
                && h["isCompiling"] == false
                && h["busyJobId"].is_null()
                && studio_core::review::sha256_file(&local(root, SCENE, 8 * 1024 * 1024)?)?
                    == lease.scene
        );
        Ok(lease)
    }
}

fn preset() -> LightingPreset {
    LightingPreset {
        name: "Pier sunset".into(),
        sun: lighting::SunSpec {
            pitch: 7.,
            yaw: 65.,
            intensity: 3.5,
            color: "#FF7521".into(),
            shadow_strength: 0.75,
            ..Default::default()
        },
        ..Default::default()
    }
}

async fn open(root: PathBuf) -> Result<(Arc<Studio>, Lease, PathBuf)> {
    let lease = Lease::read(&root)?;
    let home = PathBuf::from(env::var_os("HOME").context("Missing home")?);
    ensure!(
        home.canonicalize()? == home
            && !home.starts_with(&root)
            && studio_core::config::studio_config_dir() == Some(home.join("prefs/gamedev-studio"))
            && studio_core::config::studio_data_dir() == Some(home.join("data/gamedev-studio"))
    );
    let editor = session(&root).await?;
    ensure!(editor.pid == lease.pid && editor.epoch.as_ref() == Some(&lease.epoch));
    let state = editor
        .request("editor_objects", json!({"action":"status"}))
        .await?;
    ensure!(
        state["dirty"] == false
            && state["activeScene"] == SCENE
            && state["selection"]["id"] == lease.sun
    );
    let (tx, _rx) = studio_core::events::channel();
    let mut cfg = StudioConfig::default();
    cfg.blender.host.clear();
    Ok((Studio::open(&root, cfg, tx).await?, lease, home))
}

impl StudioApp {
    pub(in crate::app) fn check_sun_panel(&mut self, cx: &mut Context<Self>) {
        let Some(root) = self
            .output_root()
            .filter(|_| self.backend.studio().is_none())
        else {
            eprintln!("MAGS_SUN_FAILED initial");
            cx.quit();
            return;
        };
        let task = self.backend.rt.spawn(open(root));
        self._tasks.push(cx.spawn(async move |this, cx| {
            if let Ok(Ok((studio, lease, home))) = task.await {
                let result = replay(&this, cx, &studio, &lease, &home).await;
                let end = this.update(cx, |s, _| {
                    let mut owner = s.backend.studio.lock().unwrap();
                    if owner.as_ref().is_some_and(|o| Arc::ptr_eq(o, &studio)) {
                        owner.take();
                    }
                    s.backend.rt.spawn(async move {
                        studio.shutdown().await;
                    })
                });
                let closed = match end {
                    Ok(t) => t.await.is_ok(),
                    Err(_) => false,
                };
                if result.is_ok() && closed {
                    println!("MAGS_SUN_DONE");
                } else {
                    eprintln!("MAGS_SUN_FAILED replay");
                }
            } else {
                eprintln!("MAGS_SUN_FAILED setup");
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

struct Lab<'a> {
    app: &'a WeakEntity<StudioApp>,
    studio: &'a Arc<Studio>,
    lease: &'a Lease,
    window: AnyWindowHandle,
}

impl Lab<'_> {
    fn current(&self, app: &StudioApp) -> bool {
        app.sun_lab_window(&self.studio.paths.root, &self.lease.epoch, &self.lease.sun)
            == Some(self.window)
            && app
                .backend
                .studio()
                .is_some_and(|v| Arc::ptr_eq(&v, self.studio))
            && app.lighting.edit == preset()
            && !app.lighting.baking
            && app.lighting.outcome.is_none()
    }

    async fn input(&self, cx: &mut AsyncApp, step: &str, slot: usize) -> Result<()> {
        for attempt in 0..38 {
            wait(cx, 145).await;
            let Some((b, scroll)) = self.app.update(cx, |s, cx| {
                cx.notify();
                let ui = &s.lighting;
                if !self.current(s) || ui.busy.is_some() || ui.study_notice.is_some() {
                    return None;
                }
                let t = &ui.sun_wipe;
                let hit = if slot == 7 {
                    t.wipe.get()
                } else {
                    t.buttons[slot].get()
                };
                Some((hit, s.nav.sections.scroll.clone()))
            })?
            else {
                continue;
            };
            let mask = scroll.bounds();
            let offset = scroll.offset();
            if let Some(b) = b {
                let position = if slot == 7 {
                    point(b.origin.x + b.size.width * 0.2, b.center().y)
                } else {
                    b.center()
                };
                let end = if slot == 7 {
                    point(b.origin.x + b.size.width * 0.72, b.center().y)
                } else {
                    position
                };
                if b.size.width > px(8.)
                    && b.size.height > px(8.)
                    && position.x > mask.origin.x + px(4.)
                    && end.x < mask.origin.x + mask.size.width - px(4.)
                    && position.y > mask.top() + px(4.)
                    && position.y < mask.bottom() - px(4.)
                {
                    ensure!(&Lease::read(&self.studio.paths.root)? == self.lease);
                    self.app.update(cx, |s, _| -> Result<()> {
                        ensure!(self.current(s));
                        let ui = &s.lighting;
                        match step {
                            "compare" => ensure!(ui.study.is_none()),
                            "apply" => ensure!(ui.study.as_ref().is_some_and(|t| t.phase
                                == Phase::Reviewed
                                && t.receipt.reason.is_empty())),
                            "restore" => ensure!(ui
                                .study
                                .as_ref()
                                .is_some_and(|t| matches!(t.phase, Phase::Applied(_)))),
                            "close" => ensure!(ui
                                .study
                                .as_ref()
                                .is_some_and(|t| t.phase == Phase::Restored)),
                            _ => ensure!(ui
                                .study
                                .as_ref()
                                .is_some_and(|t| t.phase == Phase::Reviewed)),
                        }
                        Ok(())
                    })??;
                    cx.update_window(self.window, |_, w, cx| -> Result<()> {
                        let sz = w.viewport_size();
                        ensure!(
                            w.is_window_active()
                                && position.x > px(0.)
                                && end.x < sz.width
                                && position.y > px(0.)
                                && position.y < sz.height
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
                        if slot == 7 {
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
                    println!(
                        "MAGS_SUN_INPUT {}",
                        json!({"step":step,"slot":slot,"x":f32::from(position.x),"to":f32::from(end.x),"y":f32::from(position.y),
                        "mask":([mask.origin.x,mask.top(),mask.origin.x+mask.size.width,mask.bottom()].map(f32::from))})
                    );
                    return Ok(());
                }
            }
            let y = if let Some(b) = b {
                offset.y + mask.center().y - b.center().y
            } else if attempt == 0 {
                px(0.)
            } else {
                offset.y - mask.size.height * 0.52
            };
            scroll.set_offset(point(
                offset.x,
                px(f32::from(y).clamp(-f32::from(scroll.max_offset().y), 0.)),
            ));
        }
        bail!("No visible control")
    }

    async fn observe(&self, cx: &mut AsyncApp, step: &str) -> Result<()> {
        for _ in 0..320 {
            wait(cx, 125).await;
            let done=self.app.update(cx,|s,cx| -> Result<bool> {
                cx.notify();
                let ui=&s.lighting;
                if ui.busy.is_some() || !self.current(s) {return Ok(false);}
                ensure!(ui.study_notice.is_none() && !ui.sun_wipe.dragging);
                if step=="close" {
                    ensure!(ui.study.is_none());
                    println!("MAGS_SUN_STATE {}",json!({"step":step,"phase":"closed"}));
                    return Ok(true);
                }
                let study=ui.study.as_ref().context("Missing pair")?;
                let r=&study.receipt;
                let phase=match &study.phase {
                    Phase::Reviewed=>"reviewed", Phase::Applied(_)=>"applied",Phase::Restored=>"restored",Phase::Unconfirmed=>bail!("No acknowledgement")
                };
                ensure!(r.epoch==self.lease.epoch && r.scene==SCENE && r.sun=="Evening sun" && r.camera=="Main Camera"
                    && !r.selection && r.reason.is_empty() && r.fixed_exposure && r.meshes>20 && r.to==3.5 && r.before!=r.after
                    && (r.from-1.7).abs()<0.0001 && study.frames.0.as_bytes(0)!=study.frames.1.as_bytes(0));
                println!("MAGS_SUN_STATE {}",json!({"step":step,"phase":phase,"split":ui.sun_wipe.split,
                    "a":r.before,"b":r.after,"meshes":r.meshes,"camera":r.camera,"sun":r.sun,"from":r.from,"to":r.to,
                    "fixed":r.fixed_exposure,"preset":study.preset.name,"different":true}));
                Ok(true)
            })??;
            if done {
                return Ok(());
            }
        }
        bail!("Timed out")
    }
}

async fn replay(
    this: &WeakEntity<StudioApp>,
    cx: &mut AsyncApp,
    studio: &Arc<Studio>,
    lease: &Lease,
    home: &Path,
) -> Result<()> {
    let root = &studio.paths.root;
    this.update(cx, |s, cx| -> Result<()> {
        ensure!(s.backend.studio().is_none() && s.output_root().as_ref() == Some(root));
        *s.backend.studio.lock().unwrap() = Some(studio.clone());
        s.lighting_reload(cx);
        s.lighting.edit = preset();
        cx.notify();
        Ok(())
    })??;
    let mut window = None;
    for _ in 0..100 {
        wait(cx, 140).await;
        window = this.update(cx, |s, cx| {
            cx.notify();
            s.sun_lab_window(root, &lease.epoch, &lease.sun)
        })?;
        if window.is_some() {
            break;
        }
    }
    let lab = Lab {
        app: this,
        studio,
        lease,
        window: window.context("No attached window")?,
    };
    for (step, slot) in [
        ("compare", 0),
        ("a", 1),
        ("b", 3),
        ("wipe", 2),
        ("drag", 7),
        ("center", 2),
        ("apply", 4),
        ("restore", 4),
        ("close", 5),
    ] {
        lab.input(cx, step, slot).await?;
        lab.observe(cx, step).await?;
        if step == "center" {
            this.update(cx, |s, cx| -> Result<()> {
                let scroll = &s.nav.sections.scroll;
                let b = s.lighting.sun_wipe.wipe.get().context("Missing wipe")?;
                let offset = scroll.offset();
                let y = offset.y + scroll.bounds().center().y - b.center().y;
                scroll.set_offset(point(
                    offset.x,
                    px(f32::from(y).clamp(-f32::from(scroll.max_offset().y), 0.)),
                ));
                cx.notify();
                Ok(())
            })??;
            wait(cx, 450).await;
            println!(
                "MAGS_SUN_PREVIEW {}",
                json!({"pid":std::process::id(),"seconds":lease.hold})
            );
            wait(cx, lease.hold * 1000).await;
        }
        let file = format!("observed-{step}");
        let mut verified = false;
        for _ in 0..100 {
            if local(home, &file, 32)
                .ok()
                .and_then(|p| fs::read_to_string(p).ok())
                .as_deref()
                == Some(lease.nonce.as_str())
            {
                verified = true;
                break;
            }
            wait(cx, 100).await;
        }
        ensure!(verified);
    }
    Ok(())
}
