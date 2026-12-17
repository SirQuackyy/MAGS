//! Actual desktop review clicks in a repository created for this process.
//! Never attach a provided project, reuse an engine, or invoke external tools.
use super::*;
use crate::app::palette::Cmd;
use gpui::{AppContext, MouseDownEvent, MouseMoveEvent, MouseUpEvent, PlatformInput};
use std::fs;
use studio_core::router::TaskKind;
use studio_core::{
    blueprint::GateState,
    config::StudioConfig,
    dag::{TaskNode, TaskStatus},
    engine::Studio,
    roles::Role,
    worktree::{commit_all, git},
};

mod recovery;
mod receipt;

const LIMIT: &str = "Assets/_Project/Scripts/Limit.cs";
const TALLY: &str = "Assets/_Project/Scripts/Tally.cs";

const MODEL: &str = "Assets/Lantern.glb";
fn model_review() -> bool {
    std::env::var("MAGS_REVIEW_SCENARIO").as_deref() == Ok("model")
}

const SCENE: &str = "Assets/North Pier.unity";
fn scene_review() -> bool {
    std::env::var("MAGS_REVIEW_SCENARIO").as_deref() == Ok("scene")
}

const ICON: &str = "Assets/Beacon.png";

fn image_review() -> bool {
    std::env::var("MAGS_REVIEW_SCENARIO").as_deref() == Ok("image")
}

fn save_icon(root: &std::path::Path, lit: bool) -> Result<()> {
    // A small deterministic pixel-art fixture makes the changed area measurable.
    image::RgbaImage::from_fn(192, 192, |x, y| {
        let (x, y) = (x / 8, y / 8);
        let c = match (x, y) {
            (10..=13, 2)
            | (9 | 14, 3..=5)
            | (7..=16, 6)
            | (6..=17, 7..=8)
            | (7..=8 | 15..=16, 9..=17)
            | (6..=17, 18..=19)
            | (8..=15, 20) => [126, 157, 204, 255],
            (9..=14, 9..=17) if lit => [255, 186, 65, 255],
            (9..=14, 9..=17) => [59, 89, 128, 255],
            _ => [23, 33, 52, 255],
        };
        image::Rgba(c)
    })
    .save(root.join(ICON))?;
    Ok(())
}

fn archive_review() -> bool {
    std::env::var("MAGS_REVIEW_SCENARIO").as_deref() == Ok("verified-receipt")
}

async fn fixture(parent: PathBuf) -> Result<(Arc<Studio>, String)> {
    let dir = tempfile::Builder::new()
        .prefix("review-")
        .tempdir_in(&parent)?;
    let root = dir.path();
    git(root, &["init", "--template=", "-q", "-b", "main"])?;
    fs::create_dir_all(root.join("Assets/_Project/Scripts"))?;
    fs::write(
        root.join(".gitignore"),
        "/worktrees/\n/.gamedev-studio/\n/Library/\n/_Staging/\n/.mags-disposable\n",
    )?;
    fs::write(root.join(".mags-disposable"), "")?;
    if archive_review() {
        // A new empty owner only. No engine workflow, candidate, API or
        // verification state is restored from the original compiler project.
        commit_all(root, "Empty read-only review host")?;
        let (tx, _rx) = studio_core::events::channel();
        let studio = Studio::open(root, StudioConfig::default(), tx).await?;
        let _ = dir.keep();
        return Ok((studio, String::new()));
    }
    fs::write(
        root.join(LIMIT),
        "class Limit { public const int Goal = 3; }\n",
    )?;
    if image_review() {
        save_icon(root, false)?;
    }
    let models = parent.join("Library/ModelPair");
    if model_review() {
        for file in ["before.glb", "after.glb"] {
            let path = models.join(file);
            ensure!(
                path.is_file()
                    && !path.is_symlink()
                    && path.canonicalize()? == path
                    && path.metadata()?.len() < 1024 * 1024
            );
        }
        fs::copy(models.join("before.glb"), root.join(MODEL))?;
    }
    let pair = parent.join("Library/ScenePair");
    if scene_review() {
        for file in ["before.unity", "after.unity", "scene.meta"] {
            let p = pair.join(file);
            ensure!(
                p.is_file()
                    && !p.is_symlink()
                    && p.metadata()?.len() < 1024 * 1024
                    && p.canonicalize()? == p
            );
        }
        fs::copy(pair.join("before.unity"), root.join(SCENE))?;
        fs::copy(pair.join("scene.meta"), root.join(format!("{SCENE}.meta")))?;
    }
    commit_all(root, "Baseline")?;
    let (tx, _rx) = studio_core::events::channel();
    let studio = Studio::open(root, StudioConfig::default(), tx).await?;
    let quick = matches!(
        std::env::var("MAGS_REVIEW_SCENARIO").as_deref(),
        Ok("apply" | "discard")
    );
    let id = studio.db.create_idea(
        if model_review() {
            "Review the pier lantern model"
        } else if scene_review() {
            "Review North Pier lanterns"
        } else if image_review() {
            "Light the beacon icon"
        } else {
            "Update orchard scoring"
        },
        "Local review fixture",
        if quick {
            TaskKind::QuickEdit.label()
        } else {
            "Full-Feature"
        },
        None,
    )?;
    studio.db.set_gate(&id, GateState::Approved)?;
    let code = !scene_review() && !image_review() && !model_review();
    if quick {
        let blueprint = studio_core::blueprint::quick_edit_blueprint("Adjust the orchard limit");
        let mut tasks: Vec<_> = blueprint.to_dag()?.nodes().cloned().collect();
        ensure!(tasks.len() == 1 && tasks[0].role == Role::UnitySystems);
        tasks[0].status = TaskStatus::Done;
        studio.db.meta_set(&format!("quick-edit:{id}"), "1")?;
        studio.db.set_blueprint(&id, &blueprint)?;
        studio.db.upsert_tasks(&id, &tasks)?;
    } else {
        let mut tasks = vec![];
        if code {
            tasks.push(TaskNode {
                id: "scoring".into(),
                title: "Update orchard scoring".into(),
                detail: String::new(),
                deps: vec![],
                consumes_assets: vec![],
                attempts: 1,
                status: TaskStatus::Done,
                role: Role::UnitySystems,
            });
        }
        tasks.push(TaskNode {
            id: "review".into(),
            title: "Fixture checks".into(),
            detail: String::new(),
            deps: tasks.iter().map(|n| n.id.clone()).collect(),
            consumes_assets: vec![],
            attempts: 1,
            status: TaskStatus::Done,
            role: Role::QaTelemetry,
        });
        studio.db.upsert_tasks(&id, &tasks)?;
        studio.worktrees.ensure(Role::QaTelemetry, &id)?;
    }
    // The verifier audits each declared role and owns candidate publication.
    // Code revisions must share an ancestry for the concurrent update below.
    let integration = studio.worktrees.ensure_integration(&id)?.path;
    let wt = if code {
        studio.worktrees.ensure(Role::UnitySystems, &id)?.path
    } else {
        integration
    };
    if model_review() {
        fs::copy(models.join("after.glb"), wt.join(MODEL))?;
    } else if scene_review() {
        fs::copy(pair.join("after.unity"), wt.join(SCENE))?;
    } else if image_review() {
        save_icon(&wt, true)?;
    } else {
        fs::write(
            wt.join(LIMIT),
            "class Limit { public const int Goal = 10; }\n",
        )?;
        if !quick {
            fs::write(wt.join(TALLY), "class Tally { public int Apples; }\n")?;
        }
    }
    commit_all(&wt, "Proposed scoring changes")?;
    studio.clone().check_finished_merge(&id).await?;
    let _ = dir.keep();
    Ok((studio, id))
}

impl StudioApp {
    pub(in crate::app) fn receipt_lab_window(&self, lab: &std::path::Path) -> Option<gpui::AnyWindowHandle> {
        let e = &self.editor;
        (self.editor_visible() && !e.connected && !e.capture && e.lab.as_deref() == Some(lab)
            && std::env::var("MAGS_CHECK_INPUT").as_deref() == Ok("merge-recheck")
            && std::env::var("MAGS_DISABLE_STREAM").as_deref() == Ok("1"))
            .then_some(e.windows.main?)
    }

    pub(super) fn check_merge_replay(&mut self, cx: &mut Context<Self>) {
        let Some(root) = self.editor.lab.clone() else {
            return;
        };
        if self.backend.studio().is_some()
            || self.editor.connected
            || !root.join(".mags-disposable").is_file()
            || root.join("ProjectSettings").exists()
            || root.join(".git").exists()
            || std::env::var("MAGS_DISABLE_STREAM").as_deref() != Ok("1")
            || std::env::var("GIT_ALLOW_PROTOCOL").as_deref() != Ok("")
            || studio_core::config::studio_config_dir()
                != Some(root.join("Library/Preferences/gamedev-studio"))
        {
            return;
        }
        if std::env::var("MAGS_REVIEW_SCENARIO").as_deref() == Ok("active-quick") {
            #[cfg(feature = "quick-compile-lab")]
            self.start_active_quick_replay(cx);
            #[cfg(not(feature = "quick-compile-lab"))]
            {
                eprintln!("MAGS_CHECK_FAILED active Quick Edit lab is not built");
                cx.quit();
            }
            return;
        }
        let task = self.backend.rt.spawn(fixture(root));
        self._tasks.push(cx.spawn(async move |this, cx| {
            match task.await {
                Ok(Ok((studio, id))) => {
                    if let Err(e) = replay(this.clone(), cx, &studio, &id).await {
                        eprintln!("MAGS_CHECK_FAILED {e:#}");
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
                Ok(Err(e)) => eprintln!("MAGS_CHECK_FAILED {e:#}"),
                Err(e) => eprintln!("MAGS_CHECK_FAILED {e}"),
            }
            cx.update(|app| app.quit());
        }));
    }
}

fn checked(studio: &Studio, id: &str) -> Result<studio_core::engine::CheckedMerge> {
    let target = studio.checked_merge_target(id)?;
    let raw = studio
        .db
        .meta_get(&format!("verified-v1:{id}"))?
        .ok_or_else(|| anyhow::anyhow!("native verification receipt missing"))?;
    let proof: Value = serde_json::from_str(&raw)?;
    let tree = git(
        &studio.paths.root,
        &["rev-parse", &format!("{}^{{tree}}", target.head)],
    )?;
    ensure!(
        proof["inputs"]["branch"] == target.branch
            && proof["inputs"]["base"] == target.base
            && proof["inputs"]["green"] == target.head
            && proof["head"] == target.head
            && proof["tree"] == tree.trim()
            && proof["checked"] == target.checked_ms
            && proof["checks"]
                .as_array()
                .is_some_and(|checks| !checks.is_empty()),
        "displayed target is not the verified candidate"
    );
    println!(
        "MAGS_CHECK_PROOF {}",
        json!({
            "base":target.base, "head":target.head, "tree":tree.trim(), "checked":target.checked_ms,
        })
    );
    Ok(target)
}

async fn replay(
    this: gpui::WeakEntity<StudioApp>,
    cx: &mut gpui::AsyncApp,
    studio: &Arc<Studio>,
    id: &str,
) -> Result<()> {
    if archive_review() {
        ensure!(id.is_empty());
        return crate::app::diff_view::replay_verified_receipt(this, cx, studio).await;
    }
    let target = checked(studio, id)?;
    let mut base = target.base.clone();
    let sample = receipt::enabled();
    let recovery = std::env::var("MAGS_REVIEW_SCENARIO").as_deref() == Ok("branch-recovery");
    let quick = studio.is_quick_edit(id);
    let discard = std::env::var("MAGS_REVIEW_SCENARIO").as_deref() == Ok("discard");
    this.update(cx, |app, cx| -> Result<()> {
        ensure!(app.backend.studio().is_none() && !app.editor.connected);
        if app.editor.cached.is_none() && app.editor.cache_request.is_none() {
            app.editor_command(Command::Still, cx);
        }
        *app.backend.studio.lock().unwrap() = Some(studio.clone());
        let model = app.model.ideas.entry(id.to_owned()).or_default();
        model.quick = quick;
        if quick {
            model.blueprint = studio.db.idea(id)?.unwrap().blueprint;
        }
        app.model.selected_idea = Some(id.to_owned());
        app.run_cmd(
            if discard {
                Cmd::DiscardQuick
            } else {
                Cmd::MergeFeature
            },
            cx,
        );
        if sample {
            app.begin_receipt_sample(&target)?;
        }
        Ok(())
    })??;
    let wt = studio.worktrees.ensure_integration(id)?.path;
    let original_image = if image_review() {
        Some(fs::read(wt.join(ICON))?)
    } else {
        None
    };
    let mut candidate = String::new();
    let mut concurrent_change = false;
    let mut rechecks = 0;
    let axes = scene_review() && std::env::var("MAGS_REVIEW_AXES").as_deref() == Ok("1");
    let steps: &[&str] = if sample {
        receipt::STEPS
    } else if recovery {
        &[
            "rv-merge",
            "rv-recheck",
            "rv-recheck",
            "rv-recheck",
            "rv-merge",
            "finish",
        ]
    } else if model_review() {
        &[
            "rv-model-prev",
            "rv-model-next",
            "rv-model-next",
            "rv-model-before",
            "rv-model-after",
            "rv-model-compare",
            "rv-model-next",
            "rv-model-all",
            "rv-merge",
            "finish",
        ]
    } else if axes {
        &[
            "rv-axes",
            "rv-axis-before",
            "rv-axis-after",
            "rv-axis-overlay",
            "rv-axis-right",
            "rv-axis-left",
            "rv-axis-left",
            "rv-axis-reset",
            "rv-axes",
            "rv-raw",
            "rv-raw",
            "rv-size",
            "rv-size",
            "rv-merge",
            "finish",
        ]
    } else if scene_review() {
        &[
            "rv-raw", "rv-raw", "rv-size", "rv-size", "rv-merge", "finish",
        ]
    } else if image_review() {
        &[
            "rv-before",
            "rv-after",
            "rv-heat",
            "rv-pair",
            "rv-reload",
            "rv-heat",
            "rv-merge",
            "finish",
        ]
    } else if discard {
        &[
            "rv-discard-no",
            "rv-discard",
            "rv-discard-yes",
            "rv-reload",
            "rv-discard",
            "rv-discard-yes",
            "finish",
        ]
    } else if quick {
        &["rv-discard", "rv-discard-no", "rv-merge", "finish"]
    } else {
        &[
            "rv-size",
            "rv-size",
            "rv-revert",
            "rv-revert-yes",
            "rv-recheck",
            "rv-revert",
            "rv-close",
            "reopen",
            "rv-revert",
            "rv-revert-yes",
            "rv-recheck",
            "rv-merge",
            "finish",
        ]
    };
    let mut saw_preview = false;
    for (i, &step) in steps.iter().enumerate() {
        let start = Instant::now();
        let (handle, hit, trace) = loop {
            cx.background_executor()
                .timer(Duration::from_millis(170))
                .await;
            let ready = this.update(cx, |app, cx| -> Result<_> {
                ensure!(
                    !app.editor.connected
                        && app
                            .backend
                            .studio()
                            .as_ref()
                            .is_some_and(|s| Arc::ptr_eq(s, studio))
                );
                let trace = app
                    .diff_review
                    .as_ref()
                    .map(|r| r.lab_state())
                    .unwrap_or(Value::Null);
                let mut hits = app.editor.lab_targets.borrow_mut();
                if let Some(handle) = app.editor.windows.main {
                    if trace["previewing"] == true && hits.contains_key("rv-close") {
                        ensure!(trace["busy"] == true && trace["available"] == false
                            && trace["id"] == id && trace["head"] == target.head
                            && trace["base"] == target.base && trace["quick"] == true);
                        ensure!(["rv-merge", "rv-revert", "rv-recheck", "rv-discard", "rv-discard-yes"]
                            .iter().all(|key| !hits.contains_key(*key)), "Provisional diff offered a decision");
                        if !saw_preview {
                            saw_preview = true;
                            println!("MAGS_REVIEW_PREVIEW {}", json!({"generation":trace["generation"],
                                "head":trace["head"],"base":trace["base"],"files":trace["files"]}));
                        }
                    }
                    if matches!(step, "finish" | "reopen") && trace.is_null() {
                        return Ok(Some((handle, None, trace)));
                    }
                    if let Some(hit) = hits.remove(step) {
                        if trace["busy"] == false && trace["id"] == id {
                            if sample {
                                ensure!(["rv-merge", "rv-revert", "rv-recheck", "rv-discard"]
                                    .iter().all(|key| !hits.contains_key(*key)),
                                    "receipt sample must be read-only");
                            }
                            if (recovery && step == "rv-recheck")
                                || !trace["confirm"].is_null() || trace["discard"] == true
                            {
                                ensure!(!hits.contains_key("rv-merge"));
                            }
                            hits.clear();
                            return Ok(Some((handle, Some(hit), trace)));
                        }
                    }
                }
                ensure!(
                    start.elapsed() < Duration::from_secs(7),
                    "waiting for {step} · {trace}"
                );
                cx.notify();
                Ok(None)
            })??;
            if let Some(x) = ready {
                break x;
            }
        };
        println!(
            "MAGS_CHECK_REVIEW {}",
            json!({"index":i,"step":step,"review":trace})
        );
        if scene_review() && step != "finish" {
            // Only advance when the previous click took effect. A missed raw
            // switch or clipped size control must stop the run before Merge.
            let previous = i.checked_sub(1).and_then(|j| steps.get(j)).copied();
            let first_toggle = previous == Some("rv-raw") && step == "rv-raw";
            let first_resize = previous == Some("rv-size") && step == "rv-size";
            ensure!(trace["raw"] == first_toggle, "Unexpected raw view at {step}");
            ensure!(trace["wide"] == first_resize, "Unexpected review width at {step}");
        }
        if (axes && step == "rv-axis-before")
            || (model_review() && step == "rv-model-before")
            || (recovery && i == 2)
            || (sample && i == 1)
        {
            // Allow a capture of the overlay or conflict in this disposable replay.
            cx.background_executor()
                .timer(Duration::from_millis(1400))
                .await;
        }
        if step == "reopen" {
            this.update(cx, |app, cx| app.open_diff_review(id.to_owned(), cx))?;
            continue;
        }
        if step == "finish" && sample {
            return receipt::finish(studio, id, &target, &candidate);
        }
        if step == "finish" && discard {
            ensure!(!wt.exists() && studio.main_merge_commit(id).is_none());
            ensure!(studio.db.meta_get(&format!("discarded:{id}"))?.is_some());
            println!(
                "MAGS_CHECK_RESULT {}",
                json!({"base":base,"discarded":true})
            );
            return Ok(());
        }
        if step == "finish" {
            let sha = studio
                .main_merge_commit(id)
                .ok_or_else(|| anyhow::anyhow!("merge receipt missing"))?;
            println!(
                "MAGS_CHECK_RESULT {}",
                json!({"base":base,"candidate":candidate,"merge":sha})
            );
            return Ok(());
        }
        ensure!(git(&studio.paths.root, &["rev-parse", "HEAD"])?.trim() == base);
        ensure!(trace["quick"] == quick);
        if sample {
            cx.update_window(handle, |_, w, cx| -> Result<()> {
                ensure!(w.is_window_active() && cx.active_window() == Some(handle)
                    && w.pending_input().is_none() && !w.modifiers().modified(),
                    "receipt replay lost foreground ownership");
                Ok(())
            })??;
            if i == 3 {
                this.update(cx, |app, _| app.freeze_receipt_sample())??;
            }
            receipt::before(i, studio, id, &target, &trace, &mut candidate)?;
            if i == 4 {
                this.update(cx, |app, cx| app.refuse_frozen_receipt(cx))??;
                println!("MAGS_SAMPLE_STALE callback-refused");
            }
        } else if recovery {
            recovery::before_click(i, studio, id, &trace, &mut base, &mut candidate)?;
        } else if step == "rv-reload" && image_review() {
            save_icon(&wt, false)?;
        } else if step == "rv-discard-yes" && !concurrent_change {
            concurrent_change = true;
            fs::write(wt.join("Outside.cs"), "class Outside {}")?;
        } else if step == "rv-reload" {
            ensure!(trace["discard_error"]
                .as_str()
                .is_some_and(|s| s.contains("local changes")));
            ensure!(fs::read_to_string(wt.join("Outside.cs"))? == "class Outside {}");
            fs::create_dir_all(studio.paths.root.join("Library"))?;
            fs::rename(
                wt.join("Outside.cs"),
                studio.paths.root.join("Library/outside-preserved.cs"),
            )?;
        } else if step == "rv-revert-yes" && !concurrent_change {
            concurrent_change = true;
            ensure!(trace["confirm"] == LIMIT);
            let role = studio.worktrees.ensure(Role::UnitySystems, id)?.path;
            fs::write(
                role.join(LIMIT),
                "class Limit { public const int Goal = 14; }\n",
            )?;
            commit_all(&role, "Concurrent change while confirmation is open")?;
            ensure!(
                studio.checked_merge_target(id).is_err(),
                "role change left a stale proof usable"
            );
        } else if step == "rv-recheck" {
            ensure!(trace["available"] == false && trace["retry"] == true);
            let private = studio.worktrees.path_for(&format!("candidate-{id}"));
            let published = fs::read_to_string(wt.join(LIMIT))?;
            let pending = fs::read_to_string(private.join(LIMIT))?;
            match rechecks {
                0 => ensure!(
                    published.contains("Goal = 10") && pending == published,
                    "stale action changed the candidate before checking the new input"
                ),
                1 => ensure!(
                    published.contains("Goal = 14") && pending.contains("Goal = 3"),
                    "revert must remain private until rechecked"
                ),
                _ => anyhow::bail!("unexpected recheck"),
            }
            ensure!(studio.checked_merge_target(id).is_err());
            rechecks += 1;
        } else if step == "rv-merge" {
            if let Some(bytes) = original_image.as_ref() {
                ensure!(trace["image"].as_str().is_some_and(|s| s.contains("9.4%")));
                fs::write(wt.join(ICON), bytes)?;
            }
            let target = checked(studio, id)?;
            ensure!(
                trace["head"] == target.head
                    && trace["files"]
                        == json!([if quick {
                            LIMIT
                        } else if model_review() {
                            MODEL
                        } else if image_review() {
                            ICON
                        } else if scene_review() {
                            SCENE
                        } else {
                            TALLY
                        }])
            );
            candidate = target.head;
        }
        let position = hit.unwrap().center();
        cx.update_window(handle, |_, w, cx| -> Result<()> {
            if sample {
                let size = w.viewport_size();
                ensure!(w.is_window_active() && cx.active_window() == Some(handle)
                    && w.pending_input().is_none() && !w.modifiers().modified()
                    && position.x > gpui::px(0.) && position.y > gpui::px(0.)
                    && position.x < size.width && position.y < size.height);
                println!("MAGS_SAMPLE_CLICK {step}");
            }
            let button = MouseButton::Left;
            w.dispatch_event(
                PlatformInput::MouseMove(MouseMoveEvent {
                    position,
                    pressed_button: None,
                    modifiers: Default::default(),
                }),
                cx,
            );
            // Real rapid input, all before the completion task can repaint.
            // The third press is a fresh single click on the old button.
            let repeat = step == "rv-merge" && !recovery;
            let clicks: &[usize] = if repeat { &[1, 2, 1] } else { &[1] };
            for &click_count in clicks {
                w.dispatch_event(
                    PlatformInput::MouseDown(MouseDownEvent {
                        button,
                        position,
                        click_count,
                        first_mouse: false,
                        modifiers: Default::default(),
                    }),
                    cx,
                );
                w.dispatch_event(
                    PlatformInput::MouseUp(MouseUpEvent {
                        button,
                        position,
                        click_count,
                        modifiers: Default::default(),
                    }),
                    cx,
                );
            }
            if repeat {
                println!("MAGS_REVIEW_BURST 1 2 1");
            }
            Ok(())
        })??;
        if sample {
            this.update(cx, |app, cx| {
                app.clear_receipt_paint();
                app.editor.lab_targets.borrow_mut().clear();
                cx.notify();
            })?;
        }
    }
    anyhow::bail!("review did not finish")
}
