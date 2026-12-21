//! Synthetic historical build only. The temporary Studio is never installed
//! in Backend. The single measured action is the ordinary read-only check.
use super::*;
use gpui::{AppContext, MouseDownEvent, MouseMoveEvent, MouseUpEvent, PlatformInput};
use sha2::{Digest, Sha256};
use std::{fs, io::Write, path::Path, sync::Mutex};
use studio_core::worktree::git;

const MARKER: &str = ".mags-build-log-lab";
const HIT: &str = "check-build-receipt";
const GOOD: &[u8] = b"unloaded web fixture A";
const OTHER: &[u8] = b"unloaded web fixture B";
const KEY: &str = "profile-log-v1:webgl";

pub(in crate::app::editor::build_profile) struct Lab {
    pub(super) studio: Arc<Studio>,
    root: PathBuf,
    paint: Mutex<Option<(Option<Arc<()>>, Value)>>,
    output: Mutex<Option<Observed>>,
}

struct Observed {
    token: Arc<()>,
    bounds: gpui::Bounds<gpui::Pixels>,
    title: &'static str,
    text: String,
}

pub(super) fn footprint_lab() -> bool {
    std::env::var("MAGS_RECEIPT_FOOTPRINT").as_deref() == Ok("1")
}

fn allowed(root: &Path) -> bool {
    root.canonicalize().ok().as_deref() == Some(root)
        && root.file_name().is_some_and(|name| name == "Lab")
        && [MARKER, ".mags-disposable"].into_iter().all(|name| {
            root.join(name)
                .symlink_metadata()
                .is_ok_and(|m| m.is_file() && m.len() == 0)
        })
        && !root.join("ProjectSettings").try_exists().unwrap_or(true)
        && !root.join(".git").try_exists().unwrap_or(true)
        && fs::read_dir(root.join("Assets")).is_ok_and(|mut d| d.next().is_none())
        && std::env::var("MAGS_DISABLE_STREAM").as_deref() == Ok("1")
        && std::env::var("MAGS_CHECK_INPUT").as_deref() == Ok("build-log")
        && std::env::var("GIT_ALLOW_PROTOCOL").as_deref() == Ok("")
        && std::env::var("GIT_CONFIG_NOSYSTEM").as_deref() == Ok("1")
        && studio_core::config::studio_config_dir()
            == Some(root.join("Library/Preferences/gamedev-studio"))
}

pub(super) fn owner(s: &StudioApp) -> Option<Arc<Lab>> {
    let lab = s.editor.profile_check.log_lab.as_ref()?;
    (s.backend.studio().is_none()
        && s.editor.lab.as_ref() == Some(&lab.root)
        && !s.editor.connected
        && !s.editor.busy
        && allowed(&lab.root)
        && s.ship.loaded_for.as_ref() == Some(&lab.studio.paths.root)
        && s.ship.target == Some(BuildTarget::Webgl)
        && s.editor.lab_target == s.ship.target)
        .then(|| lab.clone())
}

impl Lab {
    pub(super) fn observe_field(
        self: &Arc<Self>,
        field: Div,
        check: &Read,
        title: &'static str,
        text: String,
    ) -> Div {
        let lab = self.clone();
        let token = check.token.clone();
        field.relative().child(
            gpui::canvas(
                |_, _, _| {},
                move |bounds, _, _, _| {
                    *lab.output.lock().unwrap() = Some(Observed {
                        token,
                        bounds,
                        title,
                        text,
                    });
                },
            )
            .absolute()
            .top_0()
            .left_0()
            .size_full(),
        )
    }
    pub(super) fn mark(
        self: &Arc<Self>,
        panel: Div,
        check: Option<&Read>,
        head: Option<&str>,
    ) -> Div {
        let mut state = json!({"phase":"ready","target":"webgl"});
        if let Some(check) = check {
            let Some(Ok(Some((row, proof)))) = check.result.as_ref() else {
                return panel;
            };
            let Some(output) = &row.output else {
                return panel;
            };
            let proof =
                if *proof == Evidence::Matched && source_moved(row.integration, row.head(), head) {
                    Evidence::SourceChanged
                } else {
                    *proof
                };
            state = json!({"phase":format!("{proof:?}"),"target":row.target.id(),
                "status":status(row.outcome),"notice":explanation(proof),"head":row.head(),
                "duration":row.elapsed_ms,"warnings":row.warnings,"errors":row.errors,"files":output.files,
                "bytes":output.bytes,"manifest":output.sha256,"development":row.development,"runner":row.runner});
        }
        let token = check.map(|r| r.token.clone());
        let lab = self.clone();
        panel.relative().child(
            gpui::canvas(
                |_, _, _| {},
                move |_, _, _, _| {
                    *lab.paint.lock().unwrap() = Some((token, state));
                },
            )
            .absolute()
            .top_0()
            .left_0()
            .size_full(),
        )
    }
}

fn digest(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

fn seed(studio: &Studio) -> Result<(PathBuf, String)> {
    let root = &studio.paths.root;
    let folder = studio.webgl_build_dir();
    ensure!(folder.starts_with(root) && !folder.try_exists()?);
    fs::create_dir_all(&folder)?;
    let index = folder.join("index.html");
    fs::File::create_new(&index)?.write_all(GOOD)?;
    let head = git(root, &["rev-parse", "HEAD"])?;
    let source = json!({"head":head.trim(),"clean":true,"checkout":digest(root.canonicalize()?.as_os_str().as_encoded_bytes())});
    let mut manifest = Vec::new();
    let name = b"index.html";
    manifest.extend((name.len() as u64).to_le_bytes());
    manifest.extend(name);
    manifest.extend((GOOD.len() as u64).to_le_bytes());
    manifest.extend(GOOD);
    let mut data = json!({"id":"generated-lab-receipt","target":"webgl","development":true,"runner":false,
        "integration":false,"started_ms":studio_core::db::now_ms()-1350,"elapsed_ms":1350,
        "outcome":"Succeeded","start":source,"end":source,"errors":0,"warnings":2,
        "unity_bytes":GOOD.len(),"output":{"files":1,"bytes":GOOD.len(),"sha256":digest(&manifest)},
        "path_hash":digest(folder.as_os_str().as_encoded_bytes())});
    if footprint_lab() {
        // Deliberately synthetic historical measurements. Never create or
        // execute another player. Both observations belong to this checkout.
        let mut previous = Vec::new();
        let mut bytes = 0;
        for (name, contents) in [
            ("index.html", "previous web fixture, never executed"),
            ("player.data", "data"),
        ] {
            previous.extend((name.len() as u64).to_le_bytes());
            previous.extend(name.as_bytes());
            previous.extend((contents.len() as u64).to_le_bytes());
            previous.extend(contents.as_bytes());
            bytes += contents.len();
        }
        data["previous"] = json!({
            "target":"webgl","development":true,"integration":false,
            "head":head.trim(),"path_hash":data["path_hash"],"checkout":source["checkout"],
            "ended_ms":data["started_ms"].as_i64().unwrap()-60_000,
            "output":{"bytes":bytes,"files":2,"sha256":digest(&previous)}
        });
    }
    let receipt = data.to_string();
    ensure!(studio.db.meta_get(KEY)?.is_none());
    studio
        .db
        .meta_set("build-out:webgl", folder.to_str().unwrap())?;
    studio.db.meta_set(KEY, &receipt)?;
    Ok((index, receipt))
}

impl StudioApp {
    pub(in crate::app::editor) fn check_build_log(&mut self, cx: &mut Context<Self>) {
        let Some(root) = self.editor.lab.clone() else {
            return;
        };
        if self.backend.studio().is_some()
            || self.editor.connected
            || !allowed(&root)
            || self.ship.loaded_for.is_some()
        {
            eprintln!("MAGS_LOG_REPLAY_FAILED admission");
            cx.quit();
            return;
        }
        let setup = self
            .backend
            .rt
            .spawn(super::super::run_last::fixture(root.clone()));
        self._tasks.push(cx.spawn(async move |this, cx| {
            if let Ok(Ok((dir, studio))) = setup.await {
                let lab = Arc::new(Lab {
                    studio: studio.clone(),
                    root,
                    paint: Mutex::new(None),
                    output: Mutex::new(None),
                });
                if let Err(error) = replay(&this, cx, &lab, dir.path()).await {
                    eprintln!("MAGS_LOG_REPLAY_FAILED {error}");
                }
                let stop = this.update(cx, |s, _| {
                    s.editor.profile_check.log_lab = None;
                    s.backend.rt.spawn(async move {
                        studio.shutdown().await;
                    })
                });
                if let Ok(stop) = stop {
                    let _ = stop.await;
                }
                drop(lab);
                drop(dir);
            } else {
                eprintln!("MAGS_LOG_REPLAY_FAILED fixture");
            }
            cx.update(|app| app.quit());
        }));
    }
}

async fn replay(
    this: &gpui::WeakEntity<StudioApp>,
    cx: &mut gpui::AsyncApp,
    lab: &Arc<Lab>,
    temp: &Path,
) -> Result<()> {
    ensure!(
        temp.parent() == Some(lab.root.as_path()) && lab.studio.paths.root == temp.join("Lab Game")
    );
    let (file, receipt) = seed(&lab.studio)?;
    this.update(cx, |s, cx| -> Result<()> {
        ensure!(s.backend.studio().is_none() && s.editor.lab.as_ref() == Some(&lab.root));
        s.tab = Tab::Ship;
        s.ship.loaded_for = Some(lab.studio.paths.root.clone());
        s.ship.target = Some(BuildTarget::Webgl);
        s.editor.lab_target = s.ship.target;
        s.editor.profile_check.log_lab = Some(lab.clone());
        cx.notify();
        Ok(())
    })??;
    let mut prior = None;
    for (step, phase) in ["ready", "Matched", "Changed", "Matched"]
        .into_iter()
        .enumerate()
    {
        let start = Instant::now();
        let (handle, position, token, mut state) = loop {
            cx.background_executor()
                .timer(Duration::from_millis(120))
                .await;
            ensure!(
                start.elapsed() < Duration::from_secs(12),
                "timeout step {step}"
            );
            let Some(data) = this.update(cx, |s, _| {
                let active = owner(s)?;
                if !Arc::ptr_eq(&active, lab)
                    || !s.editor_unobstructed()
                    || s.tab != Tab::Ship
                    || s.editor.profile_check.detail != Detail::Summary
                    || s.model.build.is_some()
                {
                    return None;
                }
                let (token, state) = lab.paint.lock().unwrap().clone()?;
                if step > 0
                    && (token.is_none()
                        || token.as_ref().map(Arc::as_ptr) == prior.as_ref().map(Arc::as_ptr))
                {
                    return None;
                }
                Some((
                    s.editor.windows.main?,
                    s.editor.lab_targets.borrow().get(HIT)?.center(),
                    token,
                    state,
                ))
            })?
            else {
                continue;
            };
            if !cx.update_window(data.0, |_, w, _| w.is_window_active())? {
                ensure!(step == 0, "lost focus");
                continue;
            }
            break data;
        };
        ensure!(state["phase"] == phase, "unexpected phase at step {step}");
        ensure!(lab.studio.db.meta_get(KEY)?.as_ref() == Some(&receipt));
        ensure!(file.canonicalize()? == file && file.symlink_metadata()?.is_file());
        let expected = if step == 2 { OTHER } else { GOOD };
        ensure!(fs::read(&file)? == expected);
        if footprint_lab() && step > 0 {
            let bounds = {
                let field = lab.output.lock().unwrap();
                let visible = field
                    .as_ref()
                    .filter(|v| token.as_ref().is_some_and(|t| Arc::ptr_eq(t, &v.token)))
                    .ok_or_else(|| anyhow::anyhow!("missing current output row at {step}"))?;
                state["outputLabel"] = json!(visible.title);
                state["outputValue"] = json!(visible.text);
                visible.bounds
            };
            cx.update_window(handle, |_, w, cx| -> Result<()> {
                let view = w.viewport_size();
                ensure!(
                    w.is_window_active()
                        && cx.active_window() == Some(handle)
                        && bounds.origin.x > px(4.)
                        && bounds.origin.y > px(8.)
                        && bounds.size.width > px(210.)
                        && bounds.size.height > px(18.)
                        && bounds.right() <= view.width
                        && bounds.bottom() < view.height - px(24.),
                    "clipped or unfocused output row at step {step}"
                );
                Ok(())
            })??;
            state["inView"] = json!(true);
        }
        state["step"] = json!(step);
        state["observed"] = json!(digest(expected));
        // A capture helper may be slower than an arbitrary frame hold under load.
        // The isolated launcher acknowledges this exact observation only after
        // validating its PNG. Keep the output file and the visible state pinned.
        let frame = format!("MAGS_LOG_REPLAY {state}");
        let capture =
            (1..=2).contains(&step) && std::env::var("MAGS_RECEIPT_CAPTURE").as_deref() == Ok("1");
        let ack = lab.root.join(format!("Library/receipt-{step}.ack"));
        if capture {
            ensure!(
                ack.symlink_metadata().is_err(),
                "stale capture acknowledgement"
            );
        }
        println!("{frame}");
        prior = token;
        if step == 3 {
            break;
        }
        if capture {
            let start = Instant::now();
            let hash = digest(frame.as_bytes());
            loop {
                ensure!(
                    start.elapsed() < Duration::from_secs(10),
                    "missing capture for step {step}"
                );
                if let Ok(meta) = ack.symlink_metadata() {
                    ensure!(
                        meta.is_file() && meta.len() == 64 && fs::read_to_string(&ack)? == hash,
                        "wrong capture acknowledgement"
                    );
                    break;
                }
                cx.background_executor()
                    .timer(Duration::from_millis(40))
                    .await;
            }
        }
        this.update(cx, |s, _| -> Result<()> {
            ensure!(
                owner(s).is_some_and(|v| Arc::ptr_eq(&v, lab))
                    && s.editor.windows.main == Some(handle)
                    && s.tab == Tab::Ship
                    && s.editor_unobstructed()
                    && s.editor
                        .lab_targets
                        .borrow()
                        .get(HIT)
                        .is_some_and(|r| r.center() == position)
            );
            s.editor.lab_targets.borrow_mut().clear();
            *lab.paint.lock().unwrap() = None;
            *lab.output.lock().unwrap() = None;
            Ok(())
        })??;
        if step > 0 {
            ensure!(
                file.canonicalize()? == file
                    && file.symlink_metadata()?.is_file()
                    && fs::read(&file)? == expected
            );
            fs::write(&file, if step == 1 { OTHER } else { GOOD })?;
        }
        cx.update_window(handle, |_, w, cx| -> Result<()> {
            ensure!(w.is_window_active(), "inactive step {step}");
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
    }
    println!("MAGS_LOG_REPLAY_DONE");
    Ok(())
}
