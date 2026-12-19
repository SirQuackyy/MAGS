//! Shader input exercises scoped to attached and offline disposable projects.
use super::*;
use anyhow::{Context as _, Result, ensure};
use std::path::Path;

const MATERIAL: &str = "Assets/Amber.mat";
const CANDIDATE: &str = "Assets/Iron.mat";
const SOURCE: &str = "Assets/MagsSourceCheck.shader";

fn marked(app: &StudioApp) -> Option<&PathBuf> {
    app.editor.lab.as_ref().filter(|root| {
        app.backend.studio().is_none()
            && !root.join(".git").exists()
            && root.join(".mags-disposable").is_file()
            && root.join(".mags-direct-shader").is_file()
            && root.join(MATERIAL).is_file()
            && std::env::var("MAGS_DISABLE_STREAM").as_deref() == Ok("1")
    })
}

fn attached(app: &StudioApp) -> bool {
    marked(app).is_some_and(|root| {
        let e = &app.editor;
        e.connected
            && e.state["playing"] == false
            && e.link.as_ref().is_some_and(|link| &link.root == root)
            && e.peer
                .as_ref()
                .is_some_and(|peer| &peer.project == root && peer.shader_preview)
    })
}

fn offline_source() -> bool {
    std::env::var_os("MAGS_CHECK_SHADER_SOURCE").is_some()
        && std::env::var("MAGS_CHECK_SHADER_SOURCE_OFFLINE").as_deref() == Ok("1")
}

fn ready(app: &StudioApp) -> bool {
    if offline_source() {
        marked(app).is_some_and(|root| {
            !app.editor.connected
                && app.editor.peer.is_none()
                && app.editor.link.as_ref().is_some_and(|link| &link.root == root)
        })
    } else {
        attached(app)
    }
}

impl StudioApp {
    pub(in crate::app::editor) fn check_direct_shader(&mut self, cx: &mut Context<Self>) {
        if marked(self).is_none() {
            return;
        }
        self._tasks.push(cx.spawn(async move |this, cx| {
            match exercise(&this, cx).await {
                Ok(()) => println!("MAGS_DIRECT_SHADER_PASS"),
                Err(error) => eprintln!("MAGS_DIRECT_SHADER_FAILED {error:#}"),
            }
            cx.update(|cx| cx.quit());
        }));
    }
}

async fn exercise(this: &gpui::WeakEntity<StudioApp>, cx: &mut gpui::AsyncApp) -> Result<()> {
    let check_source = std::env::var_os("MAGS_CHECK_SHADER_SOURCE").is_some();
    let from_project = check_source || std::env::var_os("MAGS_CHECK_SHADER_FROM_PROJECT").is_some();
    let asset = if check_source { SOURCE } else { MATERIAL };
    let start = Instant::now();
    let (window, root) = loop {
        cx.background_executor()
            .timer(Duration::from_millis(200))
            .await;
        ensure!(
            start.elapsed() < Duration::from_secs(20),
            "fixture did not become ready"
        );
        if let Some(ready) = this.update(cx, |app, cx| {
            if !ready(app) || !app.editor.files.iter().any(|p| p == Path::new(asset)) {
                return None;
            }
            let window = app.editor.windows.main?;
            let root = marked(app)?.clone();
            app.editor.inspect_asset(PathBuf::from(asset), cx);
            app.editor_command(Command::Still, cx);
            if from_project {
                app.editor_command(Command::Panel(Panel::Project), cx);
            } else {
                app.editor_command(Command::Locate(Tab::Materials, "shader_preview"), cx);
            }
            Some((window, root))
        })? {
            break ready;
        }
    };
    cx.update_window(window, |_, w, cx| {
        cx.activate(true);
        w.activate_window();
    })?;
    if check_source {
        let from = this.update(cx, |app, _| app.tab)?;
        click(this, cx, window, "project-open-shader-check", from).await?;
        click(this, cx, window, "form-open", Tab::Materials).await?;
        click(this, cx, window, "project-file", Tab::Materials).await?;
        click(this, cx, window, "form-shader-check", Tab::Materials).await?;
        wait_for(this, cx, "source check or Scene still unavailable", |app| {
            let has_scene = if offline_source() {
                ready(app) && app.lab_cached_scene_bytes().is_some_and(|bytes| !bytes.is_empty())
            } else {
                attached(app) && app.editor.still.is_some()
            };
            has_scene
                && app.editor.tool_form.as_ref().and_then(|form| form.lab_shader_source())
                    == Some((true, 2))
        }).await?;
        if offline_source() {
            println!("MAGS_SHADER_SOURCE_OFFLINE_PASS");
        }
        println!("MAGS_SHADER_SOURCE_PREVIEW");
        cx.background_executor().timer(Duration::from_secs(8)).await;
        println!("MAGS_SHADER_SOURCE_PASS");
        return Ok(());
    }
    if from_project {
        let from = this.update(cx, |app, _| app.tab)?;
        click(this, cx, window, "project-open-shader-preview", from).await?;
    }
    click(this, cx, window, "form-open", Tab::Materials).await?;
    wait_for(this, cx, "no Scene still after attachment", |app| app.editor.still.is_some()).await?;
    render_selected_material(this, cx, window).await?;
    let (baseline, digest) = wait_render(this, cx, &root).await?;
    println!("MAGS_DIRECT_SHADER_PREVIEW {} {digest}", baseline.display());
    cx.background_executor().timer(Duration::from_secs(8)).await;
    back(this, cx, window).await?;
    if std::env::var("MAGS_CHECK_SHADER_PAIR").as_deref() == Ok("1") {
        ensure!(root.join(CANDIDATE).is_file(), "candidate fixture missing");
        click(this, cx, window, "form-shader-baseline", Tab::Materials).await?;
        this.update(cx, |app, cx| {
            app.editor.inspect_asset(PathBuf::from(CANDIDATE), cx);
            let mut targets = app.editor.lab_targets.borrow_mut();
            targets.remove("form-shader-material");
            targets.remove("form-shader-render");
        })?;
        render_selected_material(this, cx, window).await?;
        let (candidate, digest) = wait_render(this, cx, &root).await?;
        ensure!(candidate != baseline, "candidate render did not advance");
        back(this, cx, window).await?;
        click(this, cx, window, "form-shader-compare", Tab::Materials).await?;
        wait_for(this, cx, "comparison unavailable", |app| {
            app.lab_shader_pair(&baseline).as_ref() == Some(&(candidate.clone(), digest.clone()))
        })
        .await?;
        for (id, split) in [("shader-a", 1.), ("shader-b", 0.), ("shader-wipe", 0.5)] {
            click(this, cx, window, id, Tab::Review).await?;
            wait_for(this, cx, "comparison mode did not change beside Scene", |app| {
                app.lab_shader_showing(split)
            }).await?;
        }
        println!(
            "MAGS_SHADER_PAIR_PREVIEW {} {}",
            baseline.display(),
            candidate.display()
        );
        cx.background_executor().timer(Duration::from_secs(8)).await;
        let path = root.join(&baseline);
        let original = std::fs::read(&path)?;
        std::fs::write(&path, b"replaced baseline")?;
        let rejection = async {
            click(this, cx, window, "refresh-output", Tab::Review).await?;
            wait_for(
                this,
                cx,
                "changed baseline was not refused",
                StudioApp::lab_shader_rejected_baseline,
            )
            .await
        }
        .await;
        std::fs::write(path, original)?;
        rejection?;
        click(this, cx, window, "refresh-output", Tab::Review).await?;
        wait_for(this, cx, "restored baseline unavailable", |app| {
            app.lab_shader_pair(&baseline).is_some()
        })
        .await?;
        back(this, cx, window).await?;
        println!("MAGS_SHADER_PAIR_PASS");
    }
    Ok(())
}

async fn render_selected_material(
    this: &gpui::WeakEntity<StudioApp>,
    cx: &mut gpui::AsyncApp,
    window: gpui::AnyWindowHandle,
) -> Result<()> {
    click(this, cx, window, "form-shader-material", Tab::Materials).await?;
    this.update(cx, |app, cx| {
        app.editor.lab_targets.borrow_mut().remove("form-shader-render");
        cx.notify();
    })?;
    click(this, cx, window, "form-shader-render", Tab::Materials).await
}

async fn wait_render(
    this: &gpui::WeakEntity<StudioApp>,
    cx: &mut gpui::AsyncApp,
    root: &Path,
) -> Result<(PathBuf, String)> {
    let start = Instant::now();
    loop {
        cx.background_executor()
            .timer(Duration::from_millis(200))
            .await;
        ensure!(
            start.elapsed() < Duration::from_secs(50),
            "no decoded Unity render"
        );
        let ready = this.update(cx, |app, _| {
            if !attached(app) || !app.editor.review_with_scene() || app.editor.still.is_none() {
                return None;
            }
            let renders = root.join("Library/AgentBridge/shader-previews");
            std::fs::read_dir(renders)
                .ok()?
                .flatten()
                .find_map(|entry| {
                    let path = entry.path();
                    let name = path.strip_prefix(root).ok()?.to_owned();
                    let (_, digest) =
                        app.lab_tool_set(&[path.clone()], 0, "Unity shader render")?;
                    Some((name, digest))
                })
        })?;
        if let Some(ready) = ready {
            return Ok(ready);
        }
    }
}

async fn click(
    this: &gpui::WeakEntity<StudioApp>,
    cx: &mut gpui::AsyncApp,
    window: gpui::AnyWindowHandle,
    id: &'static str,
    tab: Tab,
) -> Result<()> {
    let start = Instant::now();
    let hit = loop {
        cx.background_executor()
            .timer(Duration::from_millis(180))
            .await;
        ensure!(
            start.elapsed() < Duration::from_secs(9),
            "control unavailable: {id}"
        );
        if let Some(hit) = this.update(cx, |app, _| {
            (ready(app) && app.tab == tab)
                .then(|| app.editor.lab_targets.borrow_mut().remove(id))
                .flatten()
        })? {
            break hit;
        }
    };
    cx.update_window(window, |_, w, cx| -> Result<()> {
        ensure!(w.is_window_active(), "inactive GPUI window before {id}");
        sound::click(hit, w, cx);
        Ok(())
    })??;
    println!("MAGS_DIRECT_SHADER_CLICK {id}");
    Ok(())
}

async fn wait_for(
    this: &gpui::WeakEntity<StudioApp>,
    cx: &mut gpui::AsyncApp,
    error: &'static str,
    pass: impl Fn(&StudioApp) -> bool,
) -> Result<()> {
    let start = Instant::now();
    loop {
        cx.background_executor()
            .timer(Duration::from_millis(180))
            .await;
        ensure!(start.elapsed() < Duration::from_secs(9), "{error}");
        if this.update(cx, |app, _| pass(app))? {
            return Ok(());
        }
    }
}

async fn back(
    this: &gpui::WeakEntity<StudioApp>,
    cx: &mut gpui::AsyncApp,
    window: gpui::AnyWindowHandle,
) -> Result<()> {
    cx.update_window(window, |_, w, cx| {
        w.dispatch_event(
            PlatformInput::KeyDown(gpui::KeyDownEvent {
                keystroke: Keystroke::parse("escape").expect("valid Escape binding"),
                is_held: false,
                prefer_character_input: false,
            }),
            cx,
        );
    })?;
    cx.background_executor()
        .timer(Duration::from_millis(250))
        .await;
    this.update(cx, |app, _| {
        (app.tab == Tab::Materials
            && app.editor.tool_detail == Some((Tab::Materials, "shader_preview")))
        .then_some(())
        .context("Escape did not restore the shader tool")
    })??;
    Ok(())
}
