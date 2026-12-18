//! Hands the measured profile controls a single disposable, attached Editor.
use super::*;
use anyhow::bail;

use gpui::{AppContext, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, PlatformInput};
use std::path::Path;
use studio_core::{
    config::StudioConfig, engine::Studio, unity::UnityBridge, workspace::BackgroundPolicy,
};

const MARKER: &str = ".mags-player-build-fixture";
const MODE: &str = "local-player-build";
const NAME: &str = "Player Lab";

fn fixture_root(root: &Path) -> bool {
    root.file_name().is_some_and(|name| name == NAME)
        && root
            .canonicalize()
            .as_deref()
            .is_ok_and(|real| real == root)
        && root.join(MARKER).is_file()
        && root.join(".mags-disposable").is_file()
        && root.join("Library/MagsPlayerReady").is_file()
        && root.parent().is_some_and(|parent| {
            studio_core::config::studio_config_dir()
                == Some(parent.join("preferences/gamedev-studio"))
        })
        && std::env::var("GIT_ALLOW_PROTOCOL").as_deref() == Ok("")
        && std::env::var("MAGS_DISABLE_STREAM").as_deref() == Ok("1")
}

pub(in crate::app) fn allows(
    app: &StudioApp,
    owner: &Studio,
    target: BuildTarget,
    output: Option<&Path>,
) -> bool {
    if std::env::var("MAGS_CHECK_INPUT").as_deref() != Ok(MODE) {
        return true;
    }
    let root = &owner.paths.root;
    let config = owner.config();
    let expected = BuildTarget::Macos.output_path(&root.join("Builds"), NAME, false);
    app.editor.lab.as_ref() == Some(root)
        && fixture_root(root)
        && owner.build_runner().is_none()
        && target == BuildTarget::Macos
        && owner.build_root(root) == root.join("Builds")
        && !root.join("Builds").is_symlink()
        && output.is_none_or(|out| out == expected)
        && UnityBridge::new(root, config.unity.editor_path.clone()).is_online()
}

impl StudioApp {
    pub(in crate::app::editor) fn check_local_player_build(&mut self, cx: &mut Context<Self>) {
        let Some(root) = self.editor.lab.clone().filter(|p| fixture_root(p)) else {
            return;
        };
        if self.backend.studio().is_some() || root.join("Builds").exists() {
            return;
        }
        let backend = self.backend.clone();
        let setup = self.backend.rt.spawn(async move {
            let open_root = root.clone();
            let (studio, _) = backend
                .engines
                .activate(&root, BackgroundPolicy::Close, 0, |tx| async move {
                    Studio::open(&open_root, StudioConfig::default(), tx).await
                })
                .await?;
            *backend.studio.lock().unwrap() = Some(studio.clone());
            anyhow::Ok(studio)
        });
        self._tasks.push(cx.spawn(async move |this, cx| {
            let result = async {
                let owner = setup.await??;
                let root = &owner.paths.root;
                this.update(cx, |app, cx| {
                    app.tab = Tab::Ship;
                    app.ship.target = Some(BuildTarget::Macos);
                    cx.notify();
                })?;
                click(&this, cx, "profile-build-dev", &owner, None).await?;
                println!("MAGS_PLAYER_BUILD_CLICKED");
                let expected = BuildTarget::Macos.output_path(&owner.build_root(root), NAME, false);
                let ended = Instant::now();
                loop {
                    ensure!(
                        ended.elapsed() < Duration::from_secs(900),
                        "build did not produce a runnable output"
                    );
                    cx.background_executor()
                        .timer(Duration::from_millis(250))
                        .await;
                    if this.update(cx, |app, _| {
                        app.model.build_output.as_deref() == expected.to_str()
                            && !app.ship_building(&owner)
                    })? {
                        break;
                    }
                }
                ensure!(
                    !root.join("Library/MagsPlayerStarted").exists(),
                    "Build also launched the player"
                );
                println!("MAGS_PLAYER_AWAITING_RUN");
                // Let the native capture driver observe the completed build profile before Run.
                cx.background_executor()
                    .timer(Duration::from_millis(3500))
                    .await;
                click(&this, cx, "profile-run-last", &owner, Some(&expected)).await?;
                println!("MAGS_PLAYER_RUN_CLICKED");
                for _ in 0..120 {
                    cx.background_executor()
                        .timer(Duration::from_millis(250))
                        .await;
                    if root.join("Library/MagsPlayerStarted").is_file() {
                        println!("MAGS_PLAYER_STARTED");
                        return Ok(());
                    }
                }
                bail!("player launch produced no runtime receipt");
            }
            .await;
            if let Err(error) = result {
                eprintln!("MAGS_PLAYER_FAILED {error:#}");
            }
            cx.update(|app| app.quit());
        }));
    }
}

async fn click(
    this: &gpui::WeakEntity<StudioApp>,
    cx: &mut gpui::AsyncApp,
    id: &str,
    owner: &Arc<Studio>,
    output: Option<&Path>,
) -> Result<()> {
    for _ in 0..80 {
        cx.background_executor()
            .timer(Duration::from_millis(125))
            .await;
        let Some((window, bounds)) = this.update(cx, |app, _| {
            if !allows(app, owner, BuildTarget::Macos, output)
                || !app.editor_visible()
                || !app
                    .backend
                    .studio()
                    .is_some_and(|other| Arc::ptr_eq(&other, owner))
            {
                return None;
            }
            Some((
                app.editor.windows.main?,
                *app.editor.lab_targets.borrow().get(id)?,
            ))
        })?
        else {
            continue;
        };
        cx.update_window(window, |_, w, cx| {
            let position = bounds.center();
            let button = MouseButton::Left;
            let modifiers = Default::default();
            w.dispatch_event(
                PlatformInput::MouseMove(MouseMoveEvent {
                    position,
                    modifiers,
                    pressed_button: None,
                }),
                cx,
            );
            w.dispatch_event(
                PlatformInput::MouseDown(MouseDownEvent {
                    button,
                    position,
                    modifiers,
                    click_count: 1,
                    first_mouse: false,
                }),
                cx,
            );
            w.dispatch_event(
                PlatformInput::MouseUp(MouseUpEvent {
                    button,
                    position,
                    modifiers,
                    click_count: 1,
                }),
                cx,
            );
        })?;
        return Ok(());
    }
    bail!("profile control {id} did not paint")
}
