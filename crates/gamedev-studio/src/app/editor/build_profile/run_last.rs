//! F5 through GPUI, the production event reducer, Studio and SQLite. Only the
//! final launch is replaced. The macOS output is an empty directory, never code.
use super::*;
use gpui::{AppContext, Keystroke, PlatformInput};
use std::{fs, path::Path, sync::Weak};
use studio_core::{
    config::StudioConfig,
    engine::Studio,
    events::StudioEvent,
    worktree::{commit_all, git},
};

const OUTPUT: &str = "build-out:macos";
const MARK: &str = ".mags-run-last-fixture";

pub(super) struct Observer {
    owner: Weak<Studio>,
    output: PathBuf,
}

impl Editor {
    pub(in crate::app::editor) fn run_last_lab_enabled(&self) -> bool {
        self.profile_check.run_last.is_some()
            && self.lab.as_ref().is_some_and(|p| p.join(MARK).is_file())
            && !self.connected
    }

    // Losing the observer or marker can never turn a replay into a launch.
    pub(in crate::app) fn run_last_sandbox(&self) -> bool {
        self.profile_check.run_last.is_some()
            || std::env::var("MAGS_CHECK_INPUT").as_deref() == Ok("run-last")
    }

    pub(in crate::app) fn observe_last_build(
        &self,
        owner: &Arc<Studio>,
        target: BuildTarget,
        path: &Path,
    ) {
        let Some(tap) = &self.profile_check.run_last else {
            eprintln!("MAGS_RUN_LAST_BLOCKED no observer");
            return;
        };
        let same = tap.owner.upgrade().is_some_and(|s| Arc::ptr_eq(&s, owner));
        let exact = same
            && self.run_last_lab_enabled()
            && target == BuildTarget::Macos
            && path == tap.output
            && !path.is_symlink();
        let empty = exact && fs::read_dir(path).is_ok_and(|mut entries| entries.next().is_none());
        println!(
            "MAGS_RUN_OBSERVER {}",
            json!({
                "target":target.id(), "owner":same, "exact":exact, "empty":empty,
                "lastSelection": owner.last_build_target().id(),
            })
        );
    }
}

pub(super) async fn fixture(lab: PathBuf) -> Result<(tempfile::TempDir, Arc<Studio>)> {
    let dir = tempfile::Builder::new()
        .prefix("run-last-")
        .tempdir_in(lab)?;
    let root = dir.path().join("Lab Game");
    fs::create_dir_all(root.join("Assets"))?;
    git(&root, &["init", "--template=", "-q", "-b", "main"])?;
    fs::write(root.join(".mags-disposable"), "")?;
    fs::write(root.join(".gitignore"), "/.gamedev-studio/\n/Builds/\n")?;
    commit_all(&root, "Empty output fixture")?;
    let (tx, _rx) = studio_core::events::channel();
    let studio = Studio::open(&root, StudioConfig::default(), tx).await?;
    Ok((dir, studio))
}

impl StudioApp {
    pub(in crate::app::editor) fn check_run_last(&mut self, cx: &mut Context<Self>) {
        let Some(lab) = self.editor.lab.clone() else {
            return;
        };
        if self.backend.studio().is_some()
            || self.editor.connected
            || lab.canonicalize().ok().as_ref() != Some(&lab)
            || !lab.join(".mags-disposable").is_file()
            || !lab.join(MARK).is_file()
            || lab.join("ProjectSettings").exists()
            || lab.join(".git").exists()
            || std::env::var("MAGS_DISABLE_STREAM").as_deref() != Ok("1")
            || std::env::var("GIT_ALLOW_PROTOCOL").as_deref() != Ok("")
            || studio_core::config::studio_config_dir()
                != Some(lab.join("Library/Preferences/gamedev-studio"))
        {
            return;
        }
        let task = self.backend.rt.spawn(fixture(lab));
        self._tasks.push(cx.spawn(async move |this, cx| {
            match task.await {
                Ok(Ok((dir, studio))) => {
                    if let Err(e) = replay(&this, cx, &studio, dir.path()).await {
                        eprintln!("MAGS_RUN_LAST_FAILED {e:#}");
                    }
                    let end = this.update(cx, |app, _| {
                        app.backend.rt.spawn(async move {
                            studio.shutdown().await;
                        })
                    });
                    if let Ok(end) = end {
                        let _ = end.await;
                    }
                }
                _ => eprintln!("MAGS_RUN_LAST_FAILED disposable studio unavailable"),
            }
            cx.update(|app| app.quit());
        }));
    }
}

fn warning(text: &str) -> &'static str {
    if text.starts_with("no build yet") {
        "no-build"
    } else if text.contains("was replaced or could not be confirmed") {
        "replaced"
    } else if text.contains("moved or is linked") {
        "missing"
    } else if text.contains("belongs to a different project") {
        "foreign"
    } else if text.contains("Missing macOS player") {
        "wrong-kind"
    } else {
        "unexpected"
    }
}

async fn replay(
    this: &gpui::WeakEntity<StudioApp>,
    cx: &mut gpui::AsyncApp,
    owner: &Arc<Studio>,
    dir: &Path,
) -> Result<()> {
    let root = &owner.paths.root;
    ensure!(root == &dir.join("Lab Game") && root.canonicalize()? == *root);
    let output = BuildTarget::Macos.output_path(&owner.build_root(root), "Lab Game", true);
    let foreign = dir.join("Foreign.app");
    fs::create_dir_all(&output)?;
    fs::create_dir(&foreign)?;
    // The last selected profile must not override the output from the build event.
    owner.set_last_build_target(BuildTarget::Webgl);
    let start = Instant::now();
    let (window, pane, prompt, backend) = loop {
        cx.background_executor()
            .timer(Duration::from_millis(150))
            .await;
        ensure!(start.elapsed() < Duration::from_secs(10), "no input window");
        if let Some(handles) = this.update(cx, |s, _| {
            Some((
                s.editor.windows.main?,
                s.focus.clone(),
                s.prompt.clone(),
                s.backend.clone(),
            ))
        })? {
            break handles;
        }
    };
    this.update(cx, |s, _| -> Result<()> {
        ensure!(
            s.backend.studio().is_none() && !s.editor.connected && s.model.build_output.is_none()
        );
        s.editor.profile_check.run_last = Some(Observer {
            owner: Arc::downgrade(owner),
            output: output.clone(),
        });
        Ok(())
    })??;
    for step in [
        "none",
        "verified",
        "held",
        "composer",
        "replaced",
        "missing",
        "wrong-kind",
        "foreign",
        "building",
        "failed",
        "restored",
    ] {
        let path = if step == "foreign" { &foreign } else { &output };
        match step {
            "verified" | "missing" => owner.db.meta_set(OUTPUT, output.to_str().unwrap())?,
            "replaced" => owner.db.meta_set(OUTPUT, foreign.to_str().unwrap())?,
            _ => {}
        }
        match step {
            "missing" => fs::remove_dir(&output)?,
            "wrong-kind" => {
                fs::File::create_new(&output)?;
            }
            "foreign" => {
                fs::remove_file(&output)?;
                fs::create_dir(&output)?;
            }
            _ => {}
        }
        let recorded = owner.db.meta_get(OUTPUT)?;
        let (before, model_output) = this.update(cx, |s, _| -> Result<_> {
            ensure!(
                s.editor.run_last_lab_enabled()
                    && s.editor_unobstructed()
                    && s.editor.windows.main == Some(window)
                    && s.backend.studio().is_none()
            );
            if matches!(step, "building" | "failed") {
                // Each transition must invalidate an independently runnable output.
                s.model.apply(StudioEvent::Build {
                    ok: true,
                    message: "Prior fixture result".into(),
                    output: Some(output.to_str().unwrap().to_owned()),
                });
                ensure!(s.model.build_output.as_deref() == output.to_str());
            }
            if matches!(
                step,
                "verified" | "foreign" | "building" | "failed" | "restored"
            ) {
                s.model.apply(StudioEvent::Build {
                    ok: step != "failed",
                    message: "Input fixture".into(),
                    output: (step != "building").then(|| path.to_str().unwrap().to_owned()),
                });
            }
            Ok((s.model.rows.len(), s.model.build_output.clone()))
        })??;
        let field = step == "composer";
        let held = step == "held";
        cx.update_window(window, |_, w, cx| {
            if field {
                w.focus(&prompt.read(cx).focus_handle(), cx);
            } else {
                w.focus(&pane, cx);
            }
        })?;
        cx.background_executor()
            .timer(Duration::from_millis(160))
            .await;
        cx.update_window(window, |_, w, cx| -> Result<()> {
            let in_field = prompt.read(cx).focus_handle().is_focused(w);
            let in_pane = pane.is_focused(w);
            ensure!(
                field == in_field && in_pane != field,
                "wrong focus at {step}"
            );
            println!(
                "MAGS_RUN_INPUT {}",
                json!({"step":step, "pane":in_pane,"composer":in_field,"held":held})
            );
            // Scope the disposable owner to the synchronous key event. No
            // project is attached between events or during async work.
            let mut slot = backend.studio.lock().unwrap();
            ensure!(slot.is_none());
            *slot = Some(owner.clone());
            drop(slot);
            w.dispatch_event(
                PlatformInput::KeyDown(KeyDownEvent {
                    keystroke: Keystroke::parse("f5").unwrap(),
                    is_held: held,
                    prefer_character_input: false,
                }),
                cx,
            );
            let mut slot = backend.studio.lock().unwrap();
            ensure!(slot.as_ref().is_some_and(|s| Arc::ptr_eq(s, owner)));
            *slot = None;
            Ok(())
        })??;
        // Allow the actual event pump to deliver rejection logs.
        cx.background_executor()
            .timer(Duration::from_millis(350))
            .await;
        ensure!(owner.db.meta_get(OUTPUT)? == recorded);
        this.update(cx, |s, _| -> Result<()> {
            ensure!(s.backend.studio().is_none() && s.editor.run_last_lab_enabled()
                && s.ship.preview.is_none() && s.model.build_output == model_output);
            let mut warnings = Vec::new();
            for row in s.model.rows.iter().skip(before) {
                ensure!(row.source != "build");
                if row.source == "run" {
                    ensure!(row.kind == RowKind::Log(Level::Warn));
                    warnings.push(warning(&row.text));
                }
            }
            println!("MAGS_RUN_RESULT {}", json!({"step":step,"warnings":warnings,
                "hasOutput":model_output.is_some(), "recordCurrent":recorded.as_deref() == output.to_str()}));
            Ok(())
        })??;
    }
    println!("MAGS_RUN_LAST_DONE");
    Ok(())
}
