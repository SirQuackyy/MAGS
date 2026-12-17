//! Standalone GPUI mouse input. No Studio, bridge, runner, password vault or
//! build actions are attached. Only the disposable file supplies saved facts.
use super::*;
use gpui::{AppContext, MouseDownEvent, MouseMoveEvent, MouseUpEvent, PlatformInput};
use std::{fs, path::Path, sync::Mutex};

const MARKER: &str = ".mags-build-settings-lab";
const PROFILE: &str = "[build.android]\napp_bundle = true\n";
const READ: &str = "read-build-settings";
const DRAFT: &str = "settings-draft";

pub(in crate::app::editor::build_profile) struct Lab {
    root: PathBuf,
    painted: Mutex<Option<Paint>>,
}

#[derive(Clone)]
struct Paint {
    token: Option<Arc<()>>,
    facts: Value,
}

impl Source for Lab {
    fn profile_root(&self) -> &PathBuf {
        &self.root
    }
    fn runner(&self, target: BuildTarget, saved: Option<&Saved>) -> RunnerCheck {
        RunnerCheck::inspect(&Default::default(), target, saved)
    }
}

fn valid(root: &Path) -> bool {
    let file = |path: &str, bytes: &[u8]| {
        let item = root.join(path);
        item.symlink_metadata()
            .is_ok_and(|m| m.is_file() && m.len() == bytes.len() as u64)
            && fs::read(item).is_ok_and(|data| data == bytes)
    };
    root.canonicalize().ok().as_deref() == Some(root)
        && root.file_name().is_some_and(|s| s == "Lab")
        && !root.join(".git").try_exists().unwrap_or(true)
        && !root.join("ProjectSettings").try_exists().unwrap_or(true)
        && ["Assets", ".gamedev-agent", "Library", "Library/Preferences"]
            .into_iter()
            .all(|p| root.join(p).symlink_metadata().is_ok_and(|m| m.is_dir()))
        && fs::read_dir(root.join("Assets")).is_ok_and(|mut entries| entries.next().is_none())
        && file(".mags-disposable", b"")
        && file(MARKER, b"")
        && file(".gamedev-agent/project.toml", PROFILE.as_bytes())
        && std::env::var("MAGS_DISABLE_STREAM").as_deref() == Ok("1")
        && std::env::var("MAGS_CHECK_INPUT").as_deref() == Ok("build-settings")
        && std::env::var("GIT_ALLOW_PROTOCOL").as_deref() == Ok("")
        && studio_core::config::studio_config_dir()
            == Some(root.join("Library/Preferences/gamedev-studio"))
}

pub(in crate::app::editor::build_profile) fn owner(s: &StudioApp) -> Option<Arc<Lab>> {
    let lab = s.editor.profile_check.settings_lab.as_ref()?;
    (s.backend.studio().is_none()
        && !s.editor.connected
        && !s.editor.busy
        && s.editor.lab.as_ref() == Some(&lab.root)
        && s.ship.loaded_for.as_ref() == Some(&lab.root)
        && s.ship.target == Some(BuildTarget::Android)
        && s.editor.lab_target == Some(BuildTarget::Android)
        && valid(&lab.root))
    .then(|| lab.clone())
}

impl Lab {
    pub(in crate::app::editor::build_profile) fn draft_control(
        self: &Arc<Self>,
        s: &StudioApp,
        facts: Option<&Facts>,
        extension: &'static str,
        cx: &mut Context<StudioApp>,
    ) -> Div {
        let Some(f) = facts else { return div() };
        let profile = &s.editor.profile_check;
        let paint = Paint {
            token: profile.settings.as_ref().map(|c| c.token.clone()),
            facts: json!({
                "target":"android", "detail":format!("{:?}",profile.detail),
                "draftBundle":s.ship.app_bundle, "checked":f.checked, "changed":f.changed,
                "output":extension, "remote":f.remote(), "keystore":f.android.map(|a| a.keystore),
                "alias":f.android.map(|a| a.alias), "bundle":f.android.map(|a| a.bundle),
                "warning":f.issue(BuildTarget::Android).map(|b| format!("{:?}", b.0)),
                "pending":profile.settings.as_ref().is_some_and(|c|c.result.is_none()),
                "studio":s.backend.studio().is_some(), "connected":s.editor.connected,
            }),
        };
        let expected = self.clone();
        let lab = self.clone();
        // Production's App Bundle switch immediately saves. This test control
        // changes only the in-memory draft so a disk write is impossible.
        let control = choice(DRAFT, "Lab · Toggle draft", s.ship.app_bundle).on_click(cx.listener(
            move |s, _, w, cx| {
                if !w.is_window_active()
                    || !s.owns_build_card(Some(&expected.root), false, w)
                    || !owner(s).is_some_and(|live| Arc::ptr_eq(&expected, &live))
                {
                    return;
                }
                s.ship.app_bundle = !s.ship.app_bundle;
                cx.notify();
            },
        ));
        row().child(measured(&s.editor, DRAFT, control)).child(
            gpui::canvas(
                |_, _, _| {},
                move |_, _, _, _| {
                    *lab.painted.lock().unwrap() = Some(paint);
                },
            )
            .w(px(1.))
            .h(px(1.)),
        )
    }
}

impl StudioApp {
    pub(in crate::app::editor) fn check_build_settings(&mut self, cx: &mut Context<Self>) {
        let Some(root) = self.editor.lab.clone() else {
            return;
        };
        if self.backend.studio().is_some()
            || self.editor.connected
            || !valid(&root)
            || self.ship.loaded_for.is_some()
            || self.editor.profile_check.settings.is_some()
        {
            eprintln!("MAGS_BUILD_SETTINGS_FAILED admission");
            cx.quit();
            return;
        }
        self.tab = Tab::Ship;
        self.ship.loaded_for = Some(root.clone());
        self.ship.target = Some(BuildTarget::Android);
        self.ship.app_bundle = false;
        self.editor.lab_target = Some(BuildTarget::Android);
        let lab = Arc::new(Lab {
            root,
            painted: Mutex::new(None),
        });
        self.editor.profile_check.settings_lab = Some(lab.clone());
        cx.notify();
        self._tasks.push(cx.spawn(async move |this, cx| {
            if let Err(e) = replay(&this, cx, &lab).await {
                eprintln!("MAGS_BUILD_SETTINGS_FAILED {e}");
            }
            cx.update(|app| app.quit());
        }));
    }
}

async fn replay(
    this: &gpui::WeakEntity<StudioApp>,
    cx: &mut gpui::AsyncApp,
    lab: &Arc<Lab>,
) -> Result<()> {
    let mut last: Option<Arc<()>> = None;
    for (i, step) in [
        READ,
        DRAFT,
        "build-summary",
        "build-signing",
        DRAFT,
        READ,
        DRAFT,
        "finish",
    ]
    .into_iter()
    .enumerate()
    {
        let start = Instant::now();
        let (window, hit, mut receipt) = loop {
            cx.background_executor()
                .timer(Duration::from_millis(140))
                .await;
            ensure!(
                start.elapsed() < Duration::from_secs(10),
                "timeout at step {i}"
            );
            let Some((window, hit, paint)) = this.update(cx, |s, _| {
                if s.tab != Tab::Ship
                    || !s.editor_unobstructed()
                    || !owner(s).is_some_and(|v| Arc::ptr_eq(lab, &v))
                {
                    return None;
                }
                let paint = lab.painted.lock().unwrap().clone()?;
                let check = s.editor.profile_check.settings.as_ref();
                if paint.facts["pending"] != false
                    || check.is_some_and(|c| c.result.is_none())
                    || paint.token.as_ref().map(Arc::as_ptr) != check.map(|c| Arc::as_ptr(&c.token))
                    || paint.facts["draftBundle"] != s.ship.app_bundle
                    || paint.facts["detail"] != format!("{:?}", s.editor.profile_check.detail)
                {
                    return None;
                }
                let hit = if step == "finish" {
                    None
                } else {
                    Some(s.editor.lab_targets.borrow().get(step)?.center())
                };
                Some((s.editor.windows.main?, hit, paint))
            })?
            else {
                continue;
            };
            if !cx.update_window(window, |_, w, _| w.is_window_active())? {
                ensure!(i == 0, "lost focus at step {i}");
                continue;
            }
            break (window, hit, paint);
        };
        let fresh = receipt
            .token
            .as_ref()
            .is_some_and(|next| !last.as_ref().is_some_and(|prior| Arc::ptr_eq(prior, next)));
        ensure!(
            fresh == matches!(i, 1 | 6),
            "unexpected settings read at step {i}"
        );
        last = receipt.token;
        receipt.facts["before"] = json!(step);
        receipt.facts["fresh"] = json!(fresh);
        println!("MAGS_BUILD_SETTINGS {}", receipt.facts);
        if i == 6 {
            cx.background_executor()
                .timer(Duration::from_millis(1750))
                .await;
        }
        if let Some(position) = hit {
            this.update(cx, |s, _| -> Result<()> {
                ensure!(
                    owner(s).is_some_and(|v| Arc::ptr_eq(lab, &v))
                        && s.editor.windows.main == Some(window)
                        && s.tab == Tab::Ship
                        && s.editor_unobstructed()
                        && s.editor
                            .lab_targets
                            .borrow()
                            .get(step)
                            .is_some_and(|b| b.center() == position),
                    "stale control at step {i}"
                );
                s.editor.lab_targets.borrow_mut().clear();
                *lab.painted.lock().unwrap() = None;
                Ok(())
            })??;
            cx.update_window(window, |_, w, cx| -> Result<()> {
                ensure!(w.is_window_active(), "inactive step {i}");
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
    }
    println!("MAGS_BUILD_SETTINGS_DONE");
    Ok(())
}
