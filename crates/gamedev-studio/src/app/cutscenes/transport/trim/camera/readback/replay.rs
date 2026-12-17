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

const CUE_PLAN: &str = "757ead41718e9ad9a1f1717524b142e8d99526a493787b3adca9febbbb4f4b76";
const CURVE_PLAN: &str = "bd52fbe58966a2bd9a4493e9d8e5ce4065aec92f19393ff2a05cee6d7c2f0f49";
const MOTION_PLAN: &str = "59b7ea4f23a4638a9fff92bd3457c616e409c96922773cd4e1c4464f45127014";
const VOICE_TARGET: usize = 30;
const MOTION_TARGET: usize = 31;

fn motion_mode() -> bool {
    std::env::var("MAGS_CAMERA_READ_MOTION").as_deref() == Ok("1")
}

fn motion_parts() -> bool {
    std::env::var("MAGS_CAMERA_READ_MOTION_PARTS").as_deref() == Ok("1")
}

fn motion_script() -> String {
    format!(
        r#"{SCRIPT}animations = [{{ target = "Lantern", clip = "Assets/MagsCameraAction.anim", at = 0.40000001, duration = 0.60 }}] # keep my notes
"#
    )
}

fn curve_mode() -> bool {
    std::env::var("MAGS_CAMERA_READ_CURVE").as_deref() == Ok("1")
}

// Use the exact moving shot from the XYZ replay as the curve-only source.
fn curve_saved() -> Result<String> {
    let base = saved()?;
    let keys = cutscene::parse(&base)?.shots.remove(0).camera_keys;
    cutscene::patch_camera_motion(&base, 0, &keys, CameraInterpolation::Hold)
}

fn cue_mode() -> bool {
    std::env::var("MAGS_CAMERA_READ_CUE").as_deref() == Ok("1")
}

fn cue_pair() -> bool {
    std::env::var("MAGS_CAMERA_READ_CUE_PAIR").as_deref() == Ok("1")
}

fn cue_script() -> String {
    format!(
        r#"{SCRIPT}dialogue = [{{ line = "reply", at = 0.3, audio = "Assets/MagsPierCues/Reply.wav" }}]
"#
    )
}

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
        && (!motion_parts() || motion_mode())
        && (std::env::var_os("MAGS_CAMERA_READ_CUE_PAIR").is_none() || (cue_pair() && cue_mode()))
        && [cue_mode(), curve_mode(), motion_mode()]
            .into_iter()
            .filter(|enabled| *enabled)
            .count()
            <= 1
        && ready["plan"]
            == if cue_mode() {
                CUE_PLAN
            } else if curve_mode() {
                CURVE_PLAN
            } else if motion_mode() {
                MOTION_PLAN
            } else {
                PLAN
            }
        && ready["clean"] == true
        && ready["artistTrack"] == true
        && if cue_mode() {
            ready["firstX"] == 0
                && ready["markerMillis"] == if cue_pair() { 475 } else { 300 }
                && ready["voiceMillis"] == if changed { 875 } else { 625 }
        } else if curve_mode() {
            ready["firstX"] == 3
                && ready["checkedAxes"] == 3
                && ready["curveMode"] == if changed { "hold" } else { "linear" }
        } else if motion_mode() {
            ready["firstX"] == 0
                && ready["startMillis"] == if motion_parts() { 625 } else { 400 }
                && ready["motionMillis"] == if changed { 750 } else { 825 }
        } else {
            ready["firstX"] == if changed { 3 } else { 1 }
        }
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
        cue: Option<&cutscene::CueValues>,
    ) -> Result<()> {
        if cue_mode() {
            ensure!(
                rel == FILE
                    && base == cue_script()
                    && marked(root, true)
                    && text == cue_script().replace("at = 0.3,", "at = 0.875,")
                    && proof.is_none()
                    && cue.is_some_and(|s| s.shot == "pier"
                        && s.source == cutscene::CueSource::Signal(0)
                        && s.plan_sha256 == CUE_PLAN
                        && s.scene_path == "Assets/MagsCameraImport.unity"
                        && s.original == 0.3
                        && s.marker == Some(if cue_pair() { 0.475 } else { 0.3 })
                        && s.clip == Some(0.875)
                        && s.offset == 0.875
                        && s.time == 0.875),
                "Blocked an unexpected cue save."
            );
            return Ok(());
        }
        if motion_mode() {
            let (start, offset) = if motion_parts() {
                (0.625, 0.625)
            } else {
                (0.4, 0.40000001)
            };
            ensure!(
                rel == FILE
                    && base == motion_script()
                    && marked(root, true)
                    && text == motion_script().replace("duration = 0.60", "duration = 0.75")
                    && proof.is_none()
                    && cue.is_some_and(|s| s.shot == "pier"
                        && s.source == cutscene::CueSource::Animation(0)
                        && s.plan_sha256 == MOTION_PLAN
                        && s.scene_path == "Assets/MagsCameraImport.unity"
                        && s.original == 0.4
                        && s.marker.is_none()
                        && s.clip == Some(start)
                        && s.clip_duration == Some(0.75)
                        && s.source_duration.is_none()
                        && s.offset == offset
                        && s.time == start),
                "Blocked an unexpected animation trim save."
            );
            return Ok(());
        }
        ensure!(cue.is_none());
        if curve_mode() {
            let keys = cutscene::parse(&saved()?)?.shots.remove(0).camera_keys;
            ensure!(
                rel == FILE
                    && base == saved()?
                    && marked(root, true)
                    && text == curve_saved()?
                    && proof.is_some_and(|s| s.shot == "pier"
                        && s.plan_sha256 == CURVE_PLAN
                        && s.scene_path == "Assets/MagsCameraImport.unity"
                        && s.position_curve == CameraCurveRead::Hold
                        && s.keys == keys),
                "Blocked an unexpected position curve save."
            );
            return Ok(());
        }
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
    let (script, plan) = if cue_mode() {
        (cue_script(), CUE_PLAN)
    } else if curve_mode() {
        (saved()?, CURVE_PLAN)
    } else if motion_mode() {
        (motion_script(), MOTION_PLAN)
    } else {
        (SCRIPT.to_owned(), PLAN)
    };
    let home = PathBuf::from(std::env::var_os("HOME").context("Missing home")?);
    ensure!(
        marked(&root, false)
            && read(&root, FILE).as_deref() == Some(script.as_str())
            && studio_core::config::studio_config_dir() == Some(home.join("prefs/gamedev-studio"))
            && studio_core::config::studio_data_dir() == Some(home.join("data/gamedev-studio"))
            && cutscene::plan_digest(&cutscene::plan(
                &cutscene::parse(&script)?,
                "MagsCameraImport"
            )?)? == plan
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
        let lane = match slot {
            VOICE_TARGET if cue_mode() => Some(Lane::Voice),
            MOTION_TARGET if motion_mode() => Some(Lane::Animation),
            _ => None,
        };
        for attempt in 0..36 {
            self.app.update(cx, |s, cx| {
                if lane.is_some() {
                    s.cutscene_ui.transport.ruler.set(None);
                } else {
                    s.cutscene_ui.transport.targets[slot].set(None);
                }
                cx.notify();
            })?;
            wait(cx, 150).await;
            let (hit, scroll) = self.inspect(cx, changed, |s| {
                let t = &s.cutscene_ui.transport;
                let hit = if lane.is_some() {
                    t.ruler.get()
                } else {
                    t.targets[slot].get()
                };
                let located = hit.and_then(|b| {
                    let Some(lane) = lane else {
                        return Some((b, b.center()));
                    };
                    let (_, _, plan) = t.source.as_ref()?;
                    let marker = t.tracks.events.iter().find(|m| m.lane == lane)?;
                    let center = point(
                        b.origin.x + b.size.width * (marker.time / plan.duration) as f32,
                        b.origin.y + px(t.tracks.row(lane) + 8.),
                    );
                    Some((b, center))
                });
                (located, s.nav.sections.scroll.clone())
            })?;
            let mask = scroll.bounds();
            ensure!(mask.size.width > px(110.) && mask.size.height > px(48.));
            if let Some((hit, position)) = hit {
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
            let y = if let Some((_, center)) = hit {
                offset.y + mask.center().y - center.y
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
                if cue_mode() {
                    let d = t.draft.as_ref().and_then(Draft::timing);
                    let review = d.and_then(|d|d.review.as_deref());
                    let receipt = review.or_else(||d.and_then(|d|d.frame.imported.as_deref()));
                    let disk=read(&self.studio.paths.root,FILE);
                    let script = cue_script();
                    let plan = t.source.as_ref().map(|(_,_,p)|p);
                    let selected = t.selected_event().filter(|m|m.lane == Lane::Voice)
                        .and_then(|m|plan.map(|p|m.title(p)));
                    let mut row = json!({
                        "step":step,
                        "selected":selected,
                        "voice":plan.and_then(|p|p.audio.first()).map(|a|a.time),
                        "line":plan.and_then(|p|p.signals.iter().find(|a|a.name=="Line.reply")).map(|a|a.time),
                        "review":review.map(|v|json!({"marker":v.marker,"clip":v.clip,"start":v.time,"offset":v.offset})),
                        "source":receipt.map(|v|&v.revision),
                        "undo":d.map(|d|d.undo.len()), "redo":d.map(|d|d.redo.len()),
                        "stale":t.notice.as_deref()==Some(cue_read::CHANGED),
                        "disk":if disk.as_deref()==Some(script.as_str()) {"original"}
                          else if disk==Some(script.replace("at = 0.3,", "at = 0.875,")) {"saved"} else {"other"}
                    });
                    if cue_pair() {
                        row["witness"] = json!(receipt.map(|v| [v.marker, v.clip]));
                        row["preview"] = json!(d.filter(|d|d.review.is_some()).map(|d|d.display_times().0));
                        if review.is_some() && !d.is_some_and(|d| d.resolved()) {
                            row["review"]["start"] = Value::Null;
                            row["review"]["offset"] = Value::Null;
                        }
                    }
                    return row;
                }
                if motion_mode() {
                    let d = t.draft.as_ref().and_then(Draft::timing);
                    let review = d.and_then(|d|d.review.as_deref());
                    let receipt = review.or_else(||d.and_then(|d|d.frame.imported.as_deref()));
                    let disk=read(&self.studio.paths.root,FILE);
                    let script = motion_script();
                    let plan = t.source.as_ref().map(|(_,_,p)|p);
                    let selected = t.selected_event().filter(|m|m.lane == Lane::Animation)
                        .and_then(|m|plan.map(|p|m.title(p)));
                    let mut row = json!({
                        "step":step, "selected":selected, "motion":plan.and_then(|p|p.animations.first()),
                        "lengthMode":d.map(|d|d.length), "draft":d.map(|d|d.times()),
                        "review":review.map(|v|json!({"start":v.time,"offset":v.offset,"duration":v.clip_duration})),
                        "source":receipt.map(|v|&v.revision), "verifiedLength":receipt.and_then(|v|v.clip_duration),
                        "undo":d.map(|d|d.undo.len()), "redo":d.map(|d|d.redo.len()),
                        "stale":t.notice.as_deref()==Some(cue_read::CHANGED),
                        "disk":if disk.as_deref()==Some(script.as_str()) {"original"}
                          else if disk==Some(script.replace("duration = 0.60", "duration = 0.75")) {"saved"} else {"other"}
                    });
                    if motion_parts() {
                        row["preview"]=json!(d.filter(|d|d.review.is_some()).map(|d|d.display_times()));
                        row["verifiedStart"]=json!(receipt.map(|s|s.time));
                    }
                    return row;
                }
                let c=t.draft.as_ref().and_then(Draft::camera);
                let r=c.and_then(|c|c.review.as_ref());
                let disk=read(&self.studio.paths.root,FILE);
                if curve_mode() {
                    let proof = r.and_then(|r|r.frame.imported.as_deref()).or_else(|| c.and_then(Session::imported));
                    let displayed = r.map(|r|&r.frame).or_else(||c.map(|c|&c.frame));
                    return json!({
                        "step":step, "keys":c.map(|c|&c.frame.keys), "review":r.map(|r|&r.frame.keys),
                        "keyChanges":r.map(|r|r.changes.len()), "selected":r.map(|r|r.frame.selected),
                        "source":proof.map(|v|&v.revision), "proofMode":proof.and_then(|v|v.position_curve.interpolation()),
                        "draftMode":c.map(|c|c.frame.interpolation), "reviewMode":r.map(|r|r.frame.interpolation),
                        "midpoint":displayed.map(|f|f.sample(1.)), "undo":c.map(|c|c.undo.len()),
                        "redo":c.map(|c|c.redo.len()), "stale":t.notice.as_deref()==Some(CHANGED),
                        "disk":if disk==saved().ok() {"original"} else if disk==curve_saved().ok() {"saved"} else {"other"},
                        "plan":t.source.as_ref().map(|(_,_,p)|&p.shots[0].camera.keys),
                        "planMode":t.source.as_ref().map(|(_,_,p)|p.shots[0].camera_interpolation)
                    });
                }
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
    let steps: &[(&'static str, usize, &'static str)] = if cue_pair() {
        &[
            ("voice", VOICE_TARGET, ""),
            ("open", 0, ""),
            ("compare", 26, ""),
            ("unresolved", 27, ""),
            ("line-before", 1, ""),
            ("blocked-save", 0, "ctrl-s"),
            ("reject", 27, ""),
            ("back", 6, ""),
            ("refresh", 26, ""),
            ("voice-after", 2, ""),
            ("line-after", 1, ""),
            ("choose-voice", 2, ""),
            ("accept", 27, ""),
            ("undo", 0, "ctrl-z"),
            ("redo", 0, "ctrl-shift-z"),
            ("save", 7, ""),
            ("reselect", VOICE_TARGET, ""),
            ("reopen", 0, ""),
            ("close", 0, "escape"),
        ]
    } else if cue_mode() {
        &[
            ("voice", VOICE_TARGET, ""),
            ("open", 0, ""),
            ("compare", 26, ""),
            ("blocked-save", 0, "ctrl-s"),
            ("reject", 27, ""),
            ("back", 6, ""),
            ("refresh", 26, ""),
            ("accept", 27, ""),
            ("undo", 0, "ctrl-z"),
            ("redo", 0, "ctrl-shift-z"),
            ("save", 7, ""),
            ("reselect", VOICE_TARGET, ""),
            ("reopen", 0, ""),
            ("close", 0, "escape"),
        ]
    } else if motion_mode() {
        &[
            ("motion", MOTION_TARGET, ""),
            ("open", 0, ""),
            ("length", 1, ""),
            ("compare", 26, ""),
            ("start-before", 2, ""),
            ("blocked-save", 0, "ctrl-s"),
            ("reject", 27, ""),
            ("back", 6, ""),
            ("refresh", 26, ""),
            ("start-after", 2, ""),
            ("both", 1, ""),
            ("length-only", 3, ""),
            ("accept", 27, ""),
            ("undo", 0, "ctrl-z"),
            ("redo", 0, "ctrl-shift-z"),
            ("save", 7, ""),
            ("reselect", MOTION_TARGET, ""),
            ("reopen", 0, ""),
            ("reopen-length", 1, ""),
            ("close", 0, "escape"),
        ]
    } else {
        &[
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
        ]
    };
    for &(step, slot, key) in steps {
        if !motion_parts()
            && matches!(
                step,
                "start-before" | "start-after" | "both" | "length-only"
            )
        {
            continue;
        }
        if curve_mode() && step == "next" {
            // There is no changed-key navigation for a pure curve change.
            continue;
        }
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
        if step == "next"
            || step == "length-only"
            || step == "choose-voice"
            || ((cue_mode() || curve_mode() || motion_mode())
                && !motion_parts() && !cue_pair()
                && step == "refresh")
        {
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

#[cfg(test)]
#[test]
fn attached_cue_lab_plan_has_one_linked_voice_and_the_verified_digest() {
    let source = cue_script();
    let p = cutscene::plan(&cutscene::parse(&source).unwrap(), "MagsCameraImport").unwrap();
    assert_eq!(cutscene::plan_digest(&p).unwrap(), CUE_PLAN);
    assert_eq!(p.signals.len(), 1);
    assert_eq!(p.audio.len(), 1);
    assert_eq!(p.signals[0].name, "Line.reply");
    assert_eq!(p.signals[0].time, p.audio[0].time);
}

#[cfg(test)]
#[test]
fn attached_curve_lab_changes_only_the_transition_on_the_exact_moving_shot() {
    let source = saved().unwrap();
    let plan = cutscene::plan(&cutscene::parse(&source).unwrap(), "MagsCameraImport").unwrap();
    assert_eq!(cutscene::plan_digest(&plan).unwrap(), CURVE_PLAN);
    assert_eq!(
        plan.shots[0].camera_interpolation,
        CameraInterpolation::Auto
    );
    let changed = curve_saved().unwrap();
    assert_eq!(
        changed,
        source.replace(
            "id = \"pier\"",
            "camera_interpolation = \"hold\"\nid = \"pier\""
        )
    );
    let after = cutscene::plan(&cutscene::parse(&changed).unwrap(), "MagsCameraImport").unwrap();
    assert_eq!(plan.shots[0].camera.keys, after.shots[0].camera.keys);
    assert_eq!(
        after.shots[0].camera_interpolation,
        CameraInterpolation::Hold
    );
}

#[cfg(test)]
#[test]
fn attached_motion_lab_matches_signed_duration_fixture_and_preserves_exact_offset() {
    let script = cutscene::parse(&motion_script()).unwrap();
    assert_eq!(script.shots[0].animations[0].at, 0.40000001);
    let p = cutscene::plan(&script, "MagsCameraImport").unwrap();
    assert_eq!(cutscene::plan_digest(&p).unwrap(), MOTION_PLAN);
    assert_eq!(p.animations.len(), 1);
    assert_eq!(p.animations[0].time, 0.4);
    assert_eq!(p.animations[0].duration, Some(0.6));
}
