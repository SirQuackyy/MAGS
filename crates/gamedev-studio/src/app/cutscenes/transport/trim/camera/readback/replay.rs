//! One explicit import, isolated to the fixed script and a ticketed Editor.
//! The Python verifier authorizes the second Editor edit only after confirming
//! the first GPUI comparison. No gesture calls an Editor mutation directly.
use super::*;
use anyhow::{bail, Context as _};
use gpui::{AnyWindowHandle, AppContext, AsyncApp, Keystroke, PlatformInput, WeakEntity};
use serde_json::json;
use std::{fs, time::Duration};
use studio_core::config::StudioConfig;

const FILE: &str = "Design/cutscenes/MagsCameraImport.toml";
const PLAN: &str = "f584ebbeac3ff6d55b93497a523f2ce63caf9582418c23b508317f859e9efd31";
const SCRIPT: &str = r#"# Preserve this note and the hand-authored track in Unity.
name = "MagsCameraImport"
scene = "Assets/MagsCameraImport.unity"

[[shot]]
id = "pier"
duration = 2.0
camera = "wide"
subject = "Lantern"
"#;

fn saved() -> Result<String> {
    cutscene::patch_camera_keys(
        SCRIPT,
        0,
        &[
            CameraKey {
                t: 0.,
                offset: [3., 3., 10.],
            },
            CameraKey {
                t: 2.,
                offset: [2., 4., 11.],
            },
        ],
    )
}

fn read(root: &Path, file: &str) -> Option<String> {
    let path = root.join(file);
    if path.canonicalize().ok()? != path || fs::metadata(&path).ok()?.len() > 16384 {
        return None;
    }
    fs::read_to_string(path).ok()
}

fn marked(root: &Path, changed: bool) -> bool {
    let Some(pid) = std::env::var("MAGS_CAMERA_READ_PID")
        .ok()
        .and_then(|s| s.parse::<u32>().ok())
        .filter(|p| *p > 0)
    else {
        return false;
    };
    let json = |name: &str| serde_json::from_str::<Value>(&read(root, name)?).ok();
    let Some(h) = json("Library/AgentBridge/heartbeat.json") else {
        return false;
    };
    let Some(ticket) = read(root, ".mags-camera-fixture/replay") else {
        return false;
    };
    let Some(ready) = json(if changed {
        ".mags-camera-fixture/changed.json"
    } else {
        ".mags-camera-fixture/ready.json"
    }) else {
        return false;
    };
    let age = studio_core::db::now_ms().saturating_sub(h["utcMs"].as_i64().unwrap_or(0));
    std::env::var("MAGS_CHECK_INPUT").as_deref() == Ok("story-camera-read")
        && std::env::var("MAGS_DISABLE_STREAM").as_deref() == Ok("1")
        && std::env::var("MAGS_EDITOR_START").as_deref() == Ok("storyboard")
        && std::env::var("GIT_ALLOW_PROTOCOL").as_deref() == Ok("")
        && root.file_name().is_some_and(|n| n == "Lab")
        && root.canonicalize().as_deref().ok() == Some(root)
        && !root.join(".git").exists()
        && !root.join(".mags-workspace.json").exists()
        && read(root, ".mags-disposable").as_deref() == Some("")
        && read(root, ".mags-timeline-issued").as_deref()
            == Some("8fb41ac13cd3deb62ba0f5674e7efe05e10761c28bf56c04a5386b3da6c423e4")
        && ticket.len() == 32
        && ticket.bytes().all(|b| b.is_ascii_hexdigit())
        && read(root, ".mags-camera-fixture/issued").as_ref() == Some(&ticket)
        && ready["ticket"] == ticket
        && ready["pid"] == pid
        && ready["plan"] == PLAN
        && ready["clean"] == true
        && ready["artistTrack"] == true
        && ready["firstX"] == if changed { 3 } else { 1 }
        && h["pid"] == pid
        && h["protocol"] == 1
        && h["unityVersion"] == "6000.5.10f1"
        && h["projectPath"]
            .as_str()
            .is_some_and(|p| Path::new(p).canonicalize().as_deref().ok() == Some(root))
        && (-1000..6000).contains(&age)
        && h["isPlaying"] == false
        && h["isUpdating"] == false
        && h["isCompiling"] == false
        && h["busyJobId"].is_null()
}

impl Transport {
    pub(in crate::app::cutscenes::transport::trim) fn verify_camera_lab_save(
        root: &Path,
        rel: &str,
        base: &str,
        text: &str,
        proof: Option<&CameraValues>,
    ) -> Result<()> {
        ensure!(
            rel == FILE
                && base == SCRIPT
                && marked(root, true)
                && text == saved()?
                && proof.is_some_and(|s| s.shot == "pier"
                    && s.plan_sha256 == PLAN
                    && s.scene_path == "Assets/MagsCameraImport.unity"),
            "Blocked an unexpected fixture save."
        );
        Ok(())
    }
}

async fn open(root: PathBuf) -> Result<Arc<Studio>> {
    let home = PathBuf::from(std::env::var_os("HOME").context("Missing home")?);
    ensure!(
        marked(&root, false)
            && read(&root, FILE).as_deref() == Some(SCRIPT)
            && studio_core::config::studio_config_dir() == Some(home.join("prefs/gamedev-studio"))
            && studio_core::config::studio_data_dir() == Some(home.join("data/gamedev-studio"))
            && cutscene::plan_digest(&cutscene::plan(
                &cutscene::parse(SCRIPT)?,
                "MagsCameraImport"
            )?)? == PLAN
    );
    let (tx, _rx) = studio_core::events::channel();
    let mut cfg = StudioConfig::default();
    cfg.blender.host.clear();
    Studio::open(&root, cfg, tx).await
}

impl StudioApp {
    pub(in crate::app) fn check_story_camera_read(&mut self, cx: &mut Context<Self>) {
        let Some(root) = self
            .output_root()
            .filter(|r| marked(r, false) && self.backend.studio().is_none())
        else {
            eprintln!("MAGS_CAMERA_READ_FAILED initial");
            cx.quit();
            return;
        };
        let task = self.backend.rt.spawn(open(root));
        self._tasks.push(cx.spawn(async move |this, cx| {
            if let Ok(Ok(studio)) = task.await {
                let result = replay(&this, cx, &studio).await;
                let end = this.update(cx, |s, _| {
                    let mut current = s.backend.studio.lock().unwrap();
                    if current
                        .as_ref()
                        .is_some_and(|owner| Arc::ptr_eq(owner, &studio))
                    {
                        current.take();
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
                    println!("MAGS_CAMERA_READ_DONE");
                } else {
                    eprintln!("MAGS_CAMERA_READ_FAILED replay");
                }
            } else {
                eprintln!("MAGS_CAMERA_READ_FAILED setup");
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
    window: AnyWindowHandle,
}

impl Lab<'_> {
    fn inspect<T>(
        &self,
        cx: &mut AsyncApp,
        changed: bool,
        f: impl FnOnce(&StudioApp) -> T,
    ) -> Result<T> {
        self.app.update(cx, |s, _| {
            let ui = &s.cutscene_ui;
            let root = &self.studio.paths.root;
            ensure!(
                s.camera_read_lab_window(root) == Some(self.window)
                    && marked(root, changed)
                    && s.cutscene_owner()
                        .is_some_and(|owner| Arc::ptr_eq(&owner, self.studio))
                    && ui.last_build.is_none()
                    && ui.sheet.is_none()
                    && ui.busy.is_none()
                    && ui
                        .revision
                        .as_ref()
                        .is_some_and(|d| ui.current(d) && d.rel == FILE && d.matches_disk())
            );
            Ok(f(s))
        })?
    }

    async fn gesture(
        &self,
        cx: &mut AsyncApp,
        changed: bool,
        step: &str,
        slot: usize,
        key: &'static str,
    ) -> Result<()> {
        if !key.is_empty() {
            self.inspect(cx, changed, |_| ())?;
            cx.update_window(self.window, |_, w, cx| -> Result<()> {
                ensure!(w.is_window_active());
                w.dispatch_keystroke(Keystroke::parse(key).unwrap(), cx);
                Ok(())
            })??;
            println!("MAGS_CAMERA_READ_INPUT {}", json!({"step":step,"key":key}));
            return Ok(());
        }
        for attempt in 0..36 {
            self.app.update(cx, |s, cx| {
                s.cutscene_ui.transport.targets[slot].set(None);
                cx.notify();
            })?;
            wait(cx, 150).await;
            let (hit, scroll) = self.inspect(cx, changed, |s| {
                (
                    s.cutscene_ui.transport.targets[slot].get(),
                    s.nav.sections.scroll.clone(),
                )
            })?;
            let mask = scroll.bounds();
            ensure!(mask.size.width > px(110.) && mask.size.height > px(48.));
            if let Some(hit) = hit {
                let position = hit.center();
                if hit.size.height > px(8.)
                    && hit.size.width > px(8.)
                    && position.x > mask.origin.x + px(4.)
                    && position.x < mask.origin.x + mask.size.width - px(4.)
                    && position.y > mask.top() + px(4.)
                    && position.y < mask.bottom() - px(4.)
                {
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
                    println!(
                        "MAGS_CAMERA_READ_INPUT {}",
                        json!({"step":step,"slot":slot,"x":f32::from(position.x),"y":f32::from(position.y),
                        "viewport":([mask.origin.x,mask.top(),mask.origin.x+mask.size.width,mask.bottom()].map(f32::from))})
                    );
                    return Ok(());
                }
            }
            let offset = scroll.offset();
            let y = if let Some(b) = hit {
                offset.y + mask.center().y - b.center().y
            } else if attempt == 0 {
                px(0.)
            } else {
                offset.y - mask.size.height * 0.55
            };
            scroll.set_offset(point(
                offset.x,
                px(f32::from(y).clamp(-f32::from(scroll.max_offset().y), 0.)),
            ));
        }
        bail!("Missing visible control")
    }

    async fn observe(&self, cx: &mut AsyncApp, changed: bool, step: &str) -> Result<()> {
        for _ in 0..90 {
            wait(cx, 125).await;
            let ready = self.app.update(cx, |s, cx| {
                cx.notify();
                s.cutscene_ui.busy.is_none()
                    && s.camera_read_lab_window(&self.studio.paths.root) == Some(self.window)
            })?;
            if !ready || !marked(&self.studio.paths.root, changed) {
                continue;
            }
            let obs=self.inspect(cx,changed,|s|{
                let t=&s.cutscene_ui.transport;
                let c=t.draft.as_ref().and_then(Draft::camera);
                let r=c.and_then(|c|c.review.as_ref());
                let disk=read(&self.studio.paths.root,FILE);
                json!({"step":step,"keys":c.map(|c|&c.frame.keys),"review":r.map(|r|&r.frame.keys),
                    "selected":r.map(|r|r.frame.selected),"source":r.and_then(|r|r.frame.imported.as_ref()).or_else(||c.and_then(|c|c.frame.imported.as_ref())).map(|v|&v.revision),
                    "undo":c.map(|c|c.undo.len()),"redo":c.map(|c|c.redo.len()),
                    "stale":t.notice.as_deref()==Some(CHANGED),"disk":if disk.as_deref()==Some(SCRIPT) {"original"} else if disk==saved().ok() {"saved"} else {"other"},
                    "plan":t.source.as_ref().map(|(_,_,p)|&p.shots[0].camera.keys)})
            })?;
            println!("MAGS_CAMERA_READ_STATE {obs}");
            return Ok(());
        }
        bail!("Missing receipt")
    }
}

async fn replay(
    this: &WeakEntity<StudioApp>,
    cx: &mut AsyncApp,
    studio: &Arc<Studio>,
) -> Result<()> {
    let root = &studio.paths.root;
    this.update(cx, |s, cx| -> Result<()> {
        ensure!(
            marked(root, false)
                && s.backend.studio().is_none()
                && s.output_root().as_ref() == Some(root)
        );
        *s.backend.studio.lock().unwrap() = Some(studio.clone());
        s.refresh_cutscenes(true, cx);
        s.cutscene_ui.selected = Some(FILE.into());
        s.refresh_cutscenes(true, cx);
        cx.notify();
        Ok(())
    })??;
    let mut handle = None;
    for _ in 0..90 {
        wait(cx, 140).await;
        handle = this.update(cx, |s, cx| {
            cx.notify();
            s.camera_read_lab_window(root)
        })?;
        if handle.is_some() {
            break;
        }
    }
    let lab = Lab {
        app: this,
        studio,
        window: handle.context("No camera window")?,
    };
    let mut changed = false;
    for (step, slot, key) in [
        ("open", 8, ""),
        ("compare", 3, ""),
        ("blocked-save", 0, "ctrl-s"),
        ("reject", 4, ""),
        ("back", 2, ""),
        ("refresh", 3, ""),
        ("next", 3, ""),
        ("accept", 4, ""),
        ("undo", 0, "ctrl-z"),
        ("redo", 0, "ctrl-shift-z"),
        ("save", 19, ""),
        ("reopen", 8, ""),
        ("close", 0, "escape"),
    ] {
        if step == "reject" {
            for _ in 0..75 {
                if marked(root, true) {
                    changed = true;
                    break;
                }
                wait(cx, 140).await;
            }
            ensure!(changed);
        }
        lab.gesture(cx, changed, step, slot, key).await?;
        lab.observe(cx, changed, step).await?;
        if step == "next" {
            let seconds = std::env::var("MAGS_CAMERA_PREVIEW_SECONDS")
                .ok()
                .and_then(|s| s.parse::<u64>().ok())
                .unwrap_or(0)
                .min(6);
            wait(cx, seconds * 1000).await;
        }
    }
    Ok(())
}

#[cfg(test)]
#[test]
fn attached_camera_lab_plan_matches_signed_fixture_and_retains_source_comment() {
    let digest = cutscene::plan_digest(
        &cutscene::plan(&cutscene::parse(SCRIPT).unwrap(), "MagsCameraImport").unwrap(),
    )
    .unwrap();
    assert_eq!(digest, PLAN);
    let text = saved().unwrap();
    assert!(text.starts_with("# Preserve this note"));
    assert_eq!(
        cutscene::parse(&text).unwrap().shots[0].camera_keys[0].offset,
        [3., 3., 10.]
    );
}
