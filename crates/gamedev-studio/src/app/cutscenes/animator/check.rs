//! Native, opt-in GPUI replay. The matching launcher creates a new two-shot
//! project. Only local Studio state, the real panel and text entry are used.
use super::*;
use anyhow::{bail, Context as _};
use gpui::{
    point, AnyWindowHandle, AppContext, AsyncApp, EntityInputHandler, Keystroke, MouseButton, MouseDownEvent,
    MouseMoveEvent, MouseUpEvent, PlatformInput, WeakEntity,
};
use serde_json::json;
use std::{fs, time::Duration};
use studio_core::config::StudioConfig;

const FILE: &str = "Design/cutscenes/lookout.toml";
const MARK: &str = ".mags-animator-test";
const SCRIPT: &str = r#"# Animator input fixture
name = "lookout"
[[shot]]
id = "wide"
duration = 2.0
subject = "Harbor"
[[shot]]
id = "gate"
duration = 3.0
subject = "Pier"
"#;
const VALUES: [&str; 3] = ["Harbor/Gate", "Open", "0.625"];

fn enabled() -> bool {
    std::env::var("MAGS_CHECK_INPUT").as_deref() == Ok("story-animator")
}

// Never turn a missed click into a provider request or a saved script. Both
// are failures, including when the fixture markers have disappeared.
pub(in crate::app::cutscenes) fn reject_dispatch(kind: &str) -> bool {
    if enabled() {
        eprintln!("MAGS_ANIMATOR_BLOCKED {kind}");
        true
    } else {
        false
    }
}

fn marker(name: &'static str, cx: &Context<StudioApp>) -> impl IntoElement {
    let owner = cx.entity().downgrade();
    gpui::canvas(
        |_, _, _| {},
        move |bounds, _, _, cx| {
            if let Some(app) = owner.upgrade() {
                app.read(cx).editor.lab_targets.borrow_mut().insert(name, bounds);
            }
        },
    )
    .absolute()
    .top_0()
    .left_0()
    .size_full()
}

pub(super) fn button(
    name: &'static str,
    b: gpui::Stateful<Div>,
    cx: &Context<StudioApp>,
) -> gpui::Stateful<Div> {
    if enabled() {
        b.relative().child(marker(name, cx))
    } else {
        b
    }
}

pub(in crate::app::cutscenes) fn field(
    name: &'static str,
    input: Entity<TextInput>,
    cx: &Context<StudioApp>,
) -> gpui::AnyElement {
    if !enabled() {
        return input.into_any_element();
    }
    div()
        .relative()
        .child(input)
        .child(marker(name, cx))
        .into_any_element()
}

fn exactly(root: &Path, allowed: &[&str]) -> Result<()> {
    let mut count = 0;
    for entry in fs::read_dir(root)? {
        let entry = entry?;
        ensure!(
            !entry.file_type()?.is_symlink() && allowed.iter().any(|s| entry.file_name() == *s),
            "unexpected fixture entry"
        );
        count += 1;
    }
    ensure!(count == allowed.len(), "missing fixture entry");
    Ok(())
}

fn marked(root: &Path) -> bool {
    enabled()
        && std::env::var("MAGS_DISABLE_STREAM").as_deref() == Ok("1")
        && std::env::var("MAGS_EDITOR_START").as_deref() == Ok("storyboard")
        && std::env::var("GIT_ALLOW_PROTOCOL").as_deref() == Ok("")
        && root.canonicalize().as_deref().ok() == Some(root)
        && [".mags-disposable", MARK]
            .iter()
            .all(|m| fs::symlink_metadata(root.join(m)).is_ok_and(|f| f.is_file() && f.len() == 0))
        && !root.join("ProjectSettings").exists()
        && !root.join(".git").exists()
        && !root.join(".mags-workspace.json").exists()
        && !root.join("Library").exists()
}

async fn open(root: PathBuf) -> Result<Arc<Studio>> {
    let home = PathBuf::from(std::env::var_os("HOME").context("missing lab home")?);
    ensure!(
        marked(&root)
            && root == home.join("AnimatorLab")
            && studio_core::config::studio_config_dir() == Some(home.join("prefs/gamedev-studio"))
            && studio_core::config::studio_data_dir() == Some(home.join("data/gamedev-studio")),
        "unsafe fixture home"
    );
    exactly(&root, &["Assets", "Design", MARK, ".mags-disposable"])?;
    exactly(&root.join("Assets"), &[])?;
    exactly(&root.join("Design"), &["cutscenes"])?;
    exactly(&root.join("Design/cutscenes"), &["lookout.toml"])?;
    let path = root.join(FILE);
    ensure!(fs::metadata(&path)?.len() == SCRIPT.len() as u64 && fs::read_to_string(&path)? == SCRIPT);
    let (tx, _rx) = studio_core::events::channel();
    let mut cfg = StudioConfig::default();
    // Reject health networking at address validation, even for local Blender.
    cfg.blender.host.clear();
    Studio::open(&root, cfg, tx).await
}

impl StudioApp {
    pub(in crate::app) fn check_story_animator(&mut self, cx: &mut Context<Self>) {
        let Some(root) = self
            .output_root()
            .filter(|p| marked(p) && self.backend.studio().is_none())
        else {
            eprintln!("MAGS_ANIMATOR_FAILED unsafe initial state");
            cx.quit();
            return;
        };
        let task = self.backend.rt.spawn(open(root));
        self._tasks.push(cx.spawn(async move |this, cx| {
            match task.await {
                Ok(Ok(studio)) => {
                    let result = replay(&this, cx, &studio).await;
                    let end = this.update(cx, |app, _| {
                        let mut active = app.backend.studio.lock().unwrap();
                        if active.as_ref().is_some_and(|s| Arc::ptr_eq(s, &studio)) {
                            active.take();
                        }
                        app.backend.rt.spawn(async move {
                            studio.shutdown().await;
                        })
                    });
                    let closed = match end {
                        Ok(task) => task.await.is_ok(),
                        Err(_) => false,
                    };
                    match result {
                        Err(e) => eprintln!("MAGS_ANIMATOR_FAILED {e:#}"),
                        Ok(()) if closed => println!("MAGS_ANIMATOR_DONE"),
                        _ => eprintln!("MAGS_ANIMATOR_FAILED fixture shutdown"),
                    }
                }
                _ => eprintln!("MAGS_ANIMATOR_FAILED isolated Studio unavailable"),
            }
            cx.update(|app| app.quit());
        }));
    }
}

struct Replay<'a> {
    app: &'a WeakEntity<StudioApp>,
    owner: &'a Arc<Studio>,
    window: AnyWindowHandle,
    revision: Arc<Revision>,
    field: Entity<TextInput>,
}

async fn wait(cx: &AsyncApp, ms: u64) {
    cx.background_executor().timer(Duration::from_millis(ms)).await;
}

impl Replay<'_> {
    fn inspect<T>(&self, cx: &mut AsyncApp, f: impl FnOnce(&StudioApp, &App) -> Result<T>) -> Result<T> {
        self.app.update(cx, |s, cx| {
            let root = &self.owner.paths.root;
            let ui = &s.cutscene_ui;
            ensure!(
                s.animator_lab_window(root) == Some(self.window)
                    && marked(root)
                    && s.cutscene_action(&self.revision)
                        .as_ref()
                        .is_some_and(|v| Arc::ptr_eq(v, self.owner))
                    && self.revision.matches_disk()
                    && self.revision.bytes.as_ref() == SCRIPT
                    && self.revision.rel == FILE
                    && self.revision.root == *root
                    && ui
                        .editor
                        .as_ref()
                        .is_some_and(|ed| ed.field == self.field && ed.base == self.revision)
                    && ui.last_build.is_none()
                    && ui.sheet.is_none()
                    && ui.busy.is_none(),
                "lost active Studio, clean lab or current revision"
            );
            f(s, cx)
        })?
    }

    // Scroll only the production document. Every click is dispatched once,
    // with a hit from a fresh paint inside the window and the viewport.
    async fn click(&self, cx: &mut AsyncApp, name: &'static str) -> Result<()> {
        let mut hold = matches!(name, "cs-trigger-review" | "cs-trigger-apply")
            .then(|| {
                std::env::var("MAGS_ANIMATOR_PREVIEW_SECONDS")
                    .ok()?
                    .parse::<u64>()
                    .ok()
            })
            .flatten()
            .filter(|seconds| (1..=6).contains(seconds));
        for attempt in 0..40 {
            self.app.update(cx, |s, cx| {
                s.editor.lab_targets.borrow_mut().clear();
                cx.notify();
            })?;
            wait(cx, 140).await;
            let (hit, scroll) = self.inspect(cx, |s, _| {
                let targets = s.editor.lab_targets.borrow();
                ensure!(
                    name != "cs-trigger-cancel" || !targets.contains_key("cs-trigger-apply"),
                    "stale apply remained visible"
                );
                Ok((targets.get(name).copied(), s.nav.sections.scroll.clone()))
            })?;
            let mask = scroll.bounds();
            ensure!(
                mask.size.height > px(48.) && mask.size.width > px(120.),
                "missing shot viewport"
            );
            if let Some(hit) = hit {
                let position = hit.center();
                if position.y > mask.top() + px(4.)
                    && position.y < mask.bottom() - px(4.)
                    && position.x > mask.origin.x + px(4.)
                    && position.x < mask.origin.x + mask.size.width - px(4.)
                {
                    ensure!(
                        hit.size.width > px(8.) && hit.size.height > px(8.),
                        "collapsed control {name}"
                    );
                    if let Some(seconds) = hold.take() {
                        // A preview never uses the old hit rectangle after the pause.
                        wait(cx, seconds * 1000).await;
                        continue;
                    }
                    cx.update_window(self.window, |_, w, cx| -> Result<()> {
                        let size = w.viewport_size();
                        ensure!(
                            position.x > px(0.)
                                && position.y > px(0.)
                                && position.x < size.width
                                && position.y < size.height,
                            "off-window target {name}"
                        );
                        let button = MouseButton::Left;
                        let viewport = [
                            mask.origin.x,
                            mask.top(),
                            mask.origin.x + mask.size.width,
                            mask.bottom(),
                        ]
                        .map(f32::from);
                        let receipt = json!({"id": name, "x": f32::from(position.x),
                            "y": f32::from(position.y), "viewport": viewport});
                        println!("MAGS_ANIMATOR_CLICK {receipt}");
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
                    wait(cx, 180).await;
                    return Ok(());
                }
            }
            let offset = scroll.offset();
            let y = if let Some(hit) = hit {
                offset.y + mask.center().y - hit.center().y
            } else if attempt == 0 {
                px(0.)
            } else {
                offset.y - mask.size.height * 0.6
            };
            scroll.set_offset(point(
                offset.x,
                px(f32::from(y).clamp(-f32::from(scroll.max_offset().y), 0.)),
            ));
        }
        bail!("no painted control {name}")
    }

    fn key(
        &self,
        cx: &mut AsyncApp,
        input: &Entity<TextInput>,
        key: &'static str,
        text: Option<&str>,
    ) -> Result<()> {
        self.inspect(cx, |_, _| Ok(()))?;
        cx.update_window(self.window, |_, w, cx| -> Result<()> {
            ensure!(
                input.read(cx).focus_handle().is_focused(w),
                "wrong text focus for {key}"
            );
            w.dispatch_keystroke(Keystroke::parse(key).unwrap(), cx);
            if let Some(text) = text {
                ensure!(input.read(cx).focus_handle().is_focused(w));
                input.update(cx, |field, cx| field.replace_text_in_range(None, text, w, cx));
            }
            Ok(())
        })??;
        Ok(())
    }
}

fn verify_link(text: &str) -> Result<()> {
    let mut expected = cutscene::parse(SCRIPT)?;
    expected.shots[1].triggers.push(ShotTrigger {
        target: VALUES[0].into(),
        trigger: VALUES[1].into(),
        at: 0.625,
    });
    ensure!(
        text.starts_with("# Animator input fixture\n") && cutscene::parse(text)? == expected,
        "unexpected script edit"
    );
    let plan = cutscene::plan(&expected, "lookout")?;
    ensure!(
        plan.signals.len() == 1 && plan.signals[0].time == 2.625 && plan.signals[0].shot == "gate",
        "wrong cue"
    );
    Ok(())
}

impl Replay<'_> {
    // These probes exercise the application handlers, not extra UI clicks.
    // Reuse the picker’s revision lifecycle without creating a second file.
    // The unchanged bytes isolate revision and text-field identity checks.
    fn retention(&mut self, cx: &mut AsyncApp) -> Result<()> {
        let (source, key, fields) = self.inspect(cx, |s, cx| {
            let d = s
                .cutscene_ui
                .animator_link
                .as_ref()
                .context("missing open draft")?;
            ensure!(d.source.current(s, cx) && d.fields.each_ref().map(|f| f.read(cx).text.as_str()) == VALUES);
            Ok((d.source.clone(), d.key.clone(), d.fields.clone()))
        })?;
        let next = self.app.update(cx, |s, cx| -> Result<_> {
            let ui = &mut s.cutscene_ui;
            let selected = ui.selected.take().context("missing selection")?;
            ensure!(selected == FILE);
            ui.install_revision(None, cx);
            ensure!(
                ui.revision.is_none() && ui.editor.is_none() && ui.animator_link.is_none(),
                "old document still owns an active form"
            );
            ensure!(!source.current(s, cx), "old source still accepted while away");
            println!("MAGS_ANIMATOR_RETENTION departed");
            let ui = &mut s.cutscene_ui;
            ui.selected = Some(selected);
            let entry = ui
                .list
                .iter()
                .find(|e| e.path == FILE)
                .context("missing saved script")?;
            let fresh = Revision::read(&self.owner.paths.root, entry)?;
            ensure!(&fresh == self.revision.as_ref(), "saved revision changed");
            ui.install_revision(Some(fresh), cx);
            let restored = ui
                .editor_for_revision(cx)
                .context("editor missing after return")?;
            let next = ui.revision.clone().context("no restored revision")?;
            ensure!(
                restored == self.field
                    && !Arc::ptr_eq(&next, &self.revision)
                    && !ui.current(&self.revision)
                    && ui.current(&next),
                "old revision accepted or script editor lost"
            );
            cx.notify();
            Ok(next)
        })??;
        self.revision = next;
        for action in ["restored", "save", "build", "camera"] {
            if action != "restored" {
                self.app.update(cx, |s, cx| -> Result<()> {
                    ensure!(
                        s.cutscene_action(&self.revision)
                            .is_some_and(|v| Arc::ptr_eq(&v, self.owner))
                            && s.animator_lab_window(&self.owner.paths.root) == Some(self.window)
                    );
                    s.cutscene_ui.message = None;
                    match action {
                        "save" => s.save_cutscene(&self.revision, &self.field, cx),
                        "build" => s.cutscene_job(
                            super::super::document::Action::Build,
                            &self.revision,
                            "lookout",
                            cx,
                        ),
                        "camera" => s.try_animator_camera(cx),
                        _ => unreachable!(),
                    }
                    ensure!(
                        s.cutscene_ui
                            .message
                            .as_deref()
                            .is_some_and(|m| m.contains("Animator")),
                        "missing open-form guard for {action}"
                    );
                    Ok(())
                })??;
            }
            self.inspect(cx, |s, cx| {
                let d = s
                    .cutscene_ui
                    .animator_link
                    .as_ref()
                    .context("open Animator form lost")?;
                ensure!(
                    matches!(d.edit, Edit::Add)
                        && d.index == 1
                        && d.error.is_none()
                        && d.review.is_none()
                        && d.source.current(s, cx)
                        && !source.current(s, cx)
                        && Arc::ptr_eq(&d.source.revision, &self.revision)
                        && !Rc::ptr_eq(&key, &d.key)
                        && d.source.field == self.field
                        && self.field.read(cx).text == SCRIPT
                        && d.fields == fields
                        && d.fields.each_ref().map(|f| f.read(cx).text.as_str()) == VALUES
                        && !s.storyboard_trim_armed(),
                    "rebound draft is stale or changed after {action}"
                );
                println!("MAGS_ANIMATOR_RETENTION {action}");
                Ok(())
            })?;
        }
        Ok(())
    }

    fn observe(&self, cx: &mut AsyncApp, step: &str, expected: &str, stage: &str) -> Result<()> {
        self.inspect(cx, |s, cx| {
            let script = &self.field.read(cx).text;
            ensure!(script == expected, "wrong text after {step}");
            let cues = if script == SCRIPT {
                0
            } else {
                verify_link(script)?;
                1
            };
            let actual = if let Some(d) = &s.cutscene_ui.animator_link {
                ensure!(
                    d.error.is_none()
                        && d.index == 1
                        && d.source.field == self.field
                        && Arc::ptr_eq(&d.source.revision, &self.revision),
                    "wrong draft after {step}"
                );
                if d.source.text.as_ref() != script {
                    ensure!(
                        matches!(d.edit, Edit::Remove(0)) && d.review.is_some() && !d.source.current(s, cx)
                    );
                    "stale"
                } else if let Some(r) = &d.review {
                    match d.edit {
                        Edit::Add => {
                            verify_link(&r.text)?;
                            ensure!(
                                r.before.is_none()
                                    && r.after.as_ref().is_some_and(|a| a.contains("Timeline 2.625 s"))
                            );
                            "review"
                        }
                        Edit::Remove(0) => {
                            ensure!(
                                r.before.is_some()
                                    && r.after.is_none()
                                    && cutscene::parse(&r.text)? == cutscene::parse(SCRIPT)?
                            );
                            "remove"
                        }
                        _ => bail!("wrong operation at review"),
                    }
                } else {
                    ensure!(matches!(d.edit, Edit::Add));
                    "form"
                }
            } else {
                "closed"
            };
            ensure!(actual == stage, "wrong state after {step}, got {actual}");
            let receipt = json!({
                "step":step, "stage":actual, "cues":cues, "dirty":script!=SCRIPT,
                "shot":"gate", "diskCurrent":self.revision.matches_disk(),
                "busy":s.cutscene_ui.busy.is_some(), "built":s.cutscene_ui.last_build.is_some()
            });
            println!("MAGS_ANIMATOR_STATE {receipt}");
            Ok(())
        })
    }
}

async fn replay(this: &WeakEntity<StudioApp>, cx: &mut AsyncApp, owner: &Arc<Studio>) -> Result<()> {
    let root = &owner.paths.root;
    this.update(cx, |s, cx| -> Result<()> {
        ensure!(marked(root) && s.output_root().as_ref() == Some(root) && s.backend.studio().is_none());
        *s.backend.studio.lock().unwrap() = Some(owner.clone());
        cx.notify();
        Ok(())
    })??;
    let mut initialized = None;
    for _ in 0..70 {
        wait(cx, 150).await;
        initialized = this.update(cx, |s, cx| {
            cx.notify();
            Some((
                s.animator_lab_window(root)?,
                s.cutscene_ui.revision.clone()?,
                s.cutscene_ui.editor.as_ref()?.field.clone(),
            ))
        })?;
        if initialized.is_some() {
            break;
        }
    }
    let (window, revision, field) = initialized.context("no active shot editor")?;
    let mut lab = Replay {
        app: this,
        owner,
        window,
        revision,
        field,
    };
    lab.observe(cx, "start", SCRIPT, "closed")?;
    lab.click(cx, "cs-trigger-add").await?;
    lab.observe(cx, "add", SCRIPT, "form")?;
    for (i, id) in ["cs-trigger-target", "cs-trigger-name", "cs-trigger-time"]
        .into_iter()
        .enumerate()
    {
        lab.click(cx, id).await?;
        let field = lab.inspect(cx, |s, _| {
            Ok(s.cutscene_ui
                .animator_link
                .as_ref()
                .context("missing form")?
                .fields[i]
                .clone())
        })?;
        lab.key(cx, &field, "ctrl-a", Some(VALUES[i]))?;
        lab.inspect(cx, |_, cx| {
            ensure!(field.read(cx).text == VALUES[i], "field input mismatch");
            Ok(())
        })?;
    }
    lab.observe(cx, "filled", SCRIPT, "form")?;
    if std::env::var("MAGS_ANIMATOR_RETENTION").as_deref() == Ok("1") {
        lab.retention(cx)?;
    }
    lab.click(cx, "cs-trigger-review").await?;
    lab.observe(cx, "review", SCRIPT, "review")?;
    let patched = lab.inspect(cx, |s, _| {
        Ok(s.cutscene_ui
            .animator_link
            .as_ref()
            .and_then(|d| d.review.as_ref())
            .context("missing review")?
            .text
            .clone())
    })?;
    lab.click(cx, "cs-trigger-apply").await?;
    lab.observe(cx, "apply", &patched, "closed")?;
    lab.key(cx, &lab.field, "ctrl-z", None)?;
    lab.observe(cx, "undo", SCRIPT, "closed")?;
    lab.key(cx, &lab.field, "ctrl-shift-z", None)?;
    lab.observe(cx, "redo", &patched, "closed")?;
    // Make a reviewed removal stale through a real edit in its document.
    // No synthetic generation, callback, forced rebase or write is used.
    lab.click(cx, "cs-trigger-remove").await?;
    lab.observe(cx, "review-remove", &patched, "remove")?;
    lab.click(cx, "cs-trigger-script").await?;
    lab.key(cx, &lab.field, "ctrl-z", None)?;
    lab.observe(cx, "stale", SCRIPT, "stale")?;
    lab.click(cx, "cs-trigger-cancel").await?;
    lab.observe(cx, "cancel", SCRIPT, "closed")?;
    lab.click(cx, "cs-trigger-script").await?;
    lab.key(cx, &lab.field, "ctrl-shift-z", None)?;
    lab.observe(cx, "redo-after-cancel", &patched, "closed")?;
    lab.key(cx, &lab.field, "ctrl-z", None)?;
    lab.observe(cx, "finish", SCRIPT, "closed")?;
    ensure!(fs::read_to_string(root.join(FILE))? == SCRIPT);
    exactly(&root.join("Assets"), &[])?;
    Ok(())
}
