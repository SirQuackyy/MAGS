//! A live Editor input exercise scoped to a disposable project.
use super::*;
use anyhow::{Context as _, Result, ensure};
use std::path::Path;

const MATERIAL: &str = "Assets/Amber.mat";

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
    let start = Instant::now();
    let (window, root) = loop {
        cx.background_executor()
            .timer(Duration::from_millis(200))
            .await;
        ensure!(
            start.elapsed() < Duration::from_secs(20),
            "fixture did not attach"
        );
        if let Some(ready) = this.update(cx, |app, cx| {
            if !attached(app) || !app.editor.files.iter().any(|p| p == Path::new(MATERIAL)) {
                return None;
            }
            let window = app.editor.windows.main?;
            let root = marked(app)?.clone();
            app.editor.inspect_asset(PathBuf::from(MATERIAL), cx);
            app.editor_command(Command::Still, cx);
            app.editor_command(Command::Locate(Tab::Materials, "shader_preview"), cx);
            Some((window, root))
        })? {
            break ready;
        }
    };
    cx.update_window(window, |_, w, cx| {
        cx.activate(true);
        w.activate_window();
    })?;
    for id in ["form-open", "form-shader-material", "form-shader-render"] {
        let start = Instant::now();
        let hit = loop {
            cx.background_executor()
                .timer(Duration::from_millis(180))
                .await;
            ensure!(
                start.elapsed() < Duration::from_secs(9),
                "control unavailable: {id}"
            );
            let hit = this.update(cx, |app, _| {
                (attached(app) && app.tab == Tab::Materials)
                    .then(|| app.editor.lab_targets.borrow_mut().remove(id))
                    .flatten()
            })?;
            if let Some(hit) = hit {
                break hit;
            }
        };
        cx.update_window(window, |_, w, cx| -> Result<()> {
            ensure!(w.is_window_active(), "inactive GPUI window before {id}");
            sound::click(hit, w, cx);
            Ok(())
        })??;
        println!("MAGS_DIRECT_SHADER_CLICK {id}");
    }
    let start = Instant::now();
    loop {
        cx.background_executor()
            .timer(Duration::from_millis(200))
            .await;
        ensure!(
            start.elapsed() < Duration::from_secs(18),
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
                    let name = path.strip_prefix(&root).ok()?.to_str()?;
                    let (_, digest) =
                        app.lab_tool_set(&[path.clone()], 0, "Unity shader render")?;
                    Some((name.to_owned(), digest))
                })
        })?;
        if let Some((relative, digest)) = ready {
            println!("MAGS_DIRECT_SHADER_PREVIEW {relative} {digest}");
            break;
        }
    }
    cx.background_executor().timer(Duration::from_secs(8)).await;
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
