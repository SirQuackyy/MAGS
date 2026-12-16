//! A local check and an explicit transfer have independent receipts.
use super::*;
use crate::widgets::{
    button,
    theme::{ACCENT, MUTED, WARN},
};
use studio_core::gitops::lfs_fetch::{self, Failure, Plan};

#[derive(Default)]
pub(super) enum Download {
    #[default]
    Idle,
    Working(Arc<()>, bool),
    Review(Arc<Plan>),
    Failed(Failure),
    Saved,
}
impl Download {
    pub(super) fn busy(&self) -> bool {
        matches!(self, Self::Working(..))
    }
}

impl Browser {
    fn missing(&self, pointer: &Pointer) -> bool {
        self.view == 3
            && !self.lost_pointer
            && self.checking.is_none()
            && self
                .checked
                .as_ref()
                .is_some_and(|(p, r, _)| p == pointer && *r == CacheCheck::Missing)
    }
}

impl StudioApp {
    pub(in crate::app::editor) fn lfs_transfer(
        &mut self,
        command: Command,
        cx: &mut Context<Self>,
    ) {
        let Some(root) = self.output_root() else {
            return;
        };
        let e = &mut self.editor;
        let b = &mut e.repo_browser;
        if self.tab != Tab::Workspace
            || b.archive.is_some()
            || e.repo_pending
            || e.repo_checked.is_none()
            || e.link.as_ref().is_none_or(|link| link.root != root)
            || b.download.busy()
        {
            return;
        }
        let Some(pointer) = e
            .repo
            .as_ref()
            .and_then(|repo| repo.details.as_ref())
            .and_then(|d| d.pointers.get(b.index))
            .cloned()
        else {
            return;
        };
        if !b.missing(&pointer) {
            return;
        }
        let plan = match (&b.download, command) {
            (Download::Idle, Command::ReviewLfs) => None,
            (Download::Review(plan), Command::FetchLfs) if plan.target() == &pointer => {
                Some(plan.clone())
            }
            _ => return,
        };
        let lab = e.lab.is_some();
        let ticket = Arc::new(());
        b.download = Download::Working(ticket.clone(), plan.is_some());
        cx.notify();
        cx.spawn(async move |this, cx| {
            let reviewed = pointer.clone();
            let start = root.clone();
            let result = cx
                .background_executor()
                .spawn(async move {
                    if lab
                        && (!start.join(".mags-disposable").is_file()
                            || !start.join(".git/mags-lfs-fixture").is_file()
                            || start.join("ProjectSettings").exists())
                    {
                        return Err(Failure::Unsupported);
                    }
                    if let Some(plan) = plan {
                        if lab && !plan.is_local_fixture(&start) {
                            return Err(Failure::Unsupported);
                        }
                        plan.fetch()?;
                        Ok(None)
                    } else {
                        let next = lfs_fetch::prepare(&start, &reviewed)?;
                        if lab && !next.is_local_fixture(&start) {
                            return Err(Failure::Unsupported);
                        }
                        Ok(Some(Arc::new(next)))
                    }
                })
                .await;
            let _ = this.update(cx, |app, cx| {
                if app.output_root().as_ref() != Some(&root) {
                    return;
                }
                let b = &mut app.editor.repo_browser;
                if !matches!(&b.download,Download::Working(active,_) if Arc::ptr_eq(active,&ticket))
                {
                    return;
                }
                b.download = match result {
                    Ok(Some(plan)) => Download::Review(plan),
                    Ok(None) => {
                        b.checked = Some((pointer, CacheCheck::Matched, Instant::now()));
                        Download::Saved
                    }
                    Err(err) => {
                        b.checked = None;
                        Download::Failed(err)
                    }
                };
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn lfs_panel(
        &self,
        mut panel: Div,
        pointer: &Pointer,
        cx: &mut Context<Self>,
    ) -> Div {
        let b = &self.editor.repo_browser;
        let (command, expected) = match &b.download {
            Download::Idle if b.missing(pointer) => (Command::ReviewLfs, None),
            Download::Idle => return panel,
            Download::Working(_, fetch) => {
                return panel.child(label(if *fetch {
                    "Downloading and verifying one object…"
                } else {
                    "Preparing an object preview…"
                }))
            }
            Download::Saved => {
                return panel.child(label(
                    "Verified in the Git LFS cache · Working files unchanged",
                ))
            }
            Download::Failed(err) => {
                return panel.child(label(err.to_string()).text_color(rgb(WARN)))
            }
            Download::Review(plan) if plan.target() == pointer => {
                panel = panel.child(
                    col()
                        .gap_1()
                        .bg(rgb(0x182435))
                        .p_2()
                        .rounded_md()
                        .child(label(format!("origin · {}", plan.label)))
                        .child(label(format!(
                            "{} · {} · {} bytes",
                            plan.branch(),
                            short(&plan.head().to_string()),
                            pointer.bytes
                        )))
                        .child(label(
                            "One object to cache only · No checkout or project edits",
                        )),
                );
                (Command::FetchLfs, Some(plan.clone()))
            }
            _ => return panel,
        };
        let p = pointer.clone();
        let mut actions = row().flex_wrap();
        if !self.editor.repo_pending {
            let action = button("lfs-action", shortcuts::label(command), ACCENT).on_click(
                cx.listener(move |app, _, w, cx| {
                    let b = &app.editor.repo_browser;
                    if !b.missing(&p)
                        || !match (&expected, &b.download) {
                            (None, Download::Idle) => true,
                            (Some(old), Download::Review(now)) => Arc::ptr_eq(old, now),
                            _ => false,
                        }
                    {
                        return;
                    }
                    w.focus(&app.pane_focus(w), cx);
                    app.editor.dock.scene_focus = false;
                    app.editor_command(command, cx);
                }),
            );
            #[cfg(debug_assertions)]
            let action = if self.editor.lab.is_some()
                && matches!(
                    std::env::var("MAGS_CHECK_INPUT").as_deref(),
                    Ok("lfs-fetch" | "project-lfs")
                ) {
                let targets = self.editor.lab_targets.clone();
                action.relative().child(
                    gpui::canvas(
                        |_, _, _| {},
                        move |bounds, _, _, _| {
                            targets.borrow_mut().insert(
                                if command == Command::FetchLfs {
                                    "fetch-object"
                                } else {
                                    "review-object"
                                },
                                bounds,
                            );
                        },
                    )
                    .absolute()
                    .top_0()
                    .left_0()
                    .size_full(),
                )
            } else {
                action
            };
            actions = actions.child(action);
        }
        if let Download::Review(plan) = &b.download {
            let shown = plan.clone();
            actions = actions.child(button("lfs-cancel", "Cancel", MUTED).on_click(cx.listener(
                move |app, _, _, cx| {
                    let b = &mut app.editor.repo_browser;
                    if matches!(&b.download,Download::Review(plan) if Arc::ptr_eq(&shown,plan)) {
                        b.download = Download::Idle;
                        cx.notify();
                    }
                },
            )));
        }
        panel.child(actions)
    }
}

#[cfg(debug_assertions)]
impl StudioApp {
    pub(in crate::app::editor) fn check_lfs_transfer(&mut self, cx: &mut Context<Self>) {
        use gpui::{
            AppContext, Keystroke, MouseDownEvent, MouseMoveEvent, MouseUpEvent, PlatformInput,
        };
        self._tasks.push(cx.spawn(async move |this, cx| {
            let handle = cx.update(|cx| cx.windows()[0]);
            let project = std::env::var("MAGS_CHECK_INPUT").as_deref() == Ok("project-lfs");
            let steps: &[&str] = if !project {
                &[
                    "ctrl-0",
                    "right",
                    "right",
                    "right",
                    "ctrl-shift-alt-l",
                    "ctrl-alt-l",
                    "ctrl-shift-alt-l",
                    "down",
                    "up",
                    "ctrl-shift-alt-l",
                    "fetch-object",
                    "ctrl-alt-l",
                    "finish",
                ]
            } else if std::env::var_os("MAGS_POINTER_REJECT").is_some() {
                &[
                    "ctrl-5",
                    "right",
                    "right",
                    "project-open-pointer",
                    "enter",
                    "finish",
                ]
            } else {
                &[
                    "ctrl-5",
                    "right",
                    "right",
                    "project-open-pointer",
                    "ctrl-shift-alt-l",
                    "ctrl-alt-l",
                    "ctrl-shift-alt-l",
                    "ctrl-1",
                    "ctrl-5",
                    "enter",
                    "ctrl-alt-l",
                    "ctrl-shift-alt-l",
                    "fetch-object",
                    "ctrl-alt-l",
                    "finish",
                ]
            };
            for (i, key) in steps.iter().copied().enumerate() {
                cx.background_executor()
                    .timer(Duration::from_millis(if i == 0 { 1200 } else { 420 }))
                    .await;
                let mut click = None;
                let mut observed = false;
                for _ in 0..80 {
                    let ready = this
                        .update(cx, |app, _| {
                            let e = &app.editor;
                            let lab = e.lab.as_ref()?;
                            if e.connected
                                || app.backend.studio().is_some()
                                || !lab.join(".mags-disposable").is_file()
                                || !lab.join(".git/mags-lfs-fixture").is_file()
                                || lab.join("ProjectSettings").exists()
                            {
                                return None;
                            }
                            let b = &e.repo_browser;
                            if project
                                && (e.repo_pending
                                    || !b.ready_for_pointer()
                                    || e.files.len() != 2
                                    || key == "project-open-pointer" && !e.project.has_pointer())
                            {
                                return None;
                            }
                            if !project
                                && i > 0
                                && (app.tab != Tab::Workspace
                                    || e.repo_pending
                                    || b.checking.is_some()
                                    || b.download.busy()
                                    || e.repo.as_ref().is_none_or(|r| r.details.is_none()))
                            {
                                return None;
                            }
                            if matches!(key, "fetch-object" | "project-open-pointer") {
                                click = Some(e.lab_targets.borrow().get(key)?.center());
                            }
                            let status = match &b.download {
                                Download::Idle => "idle",
                                Download::Review(_) => "review",
                                Download::Failed(_) => "failed",
                                Download::Saved => "saved",
                                Download::Working(..) => "busy",
                            };
                            if project {
                                let linked = b.from_project.as_ref();
                                let shown = e
                                    .repo
                                    .as_ref()
                                    .and_then(|r| r.details.as_ref())
                                    .and_then(|d| d.pointers.get(b.index));
                                println!(
                                    "MAGS_POINTER {}",
                                    json!({
                                        "step": key, "tab": format!("{:?}", app.tab),
                                        "selected": e.project.selected(),
                                        "linked": linked.map(|p| &p.path),
                                        "exact": linked.is_some() && shown == linked,
                                        "view": b.view, "index": b.index, "status": status,
                                        "check": b.checked.as_ref().map(|v| format!("{:?}", v.1)),
                                        "state": e.project.pointer_state()
                                    })
                                );
                            }
                            println!(
                                "MAGS_LFS_STEP {i} {key} {} {} {status} {:?}",
                                b.view,
                                b.index,
                                b.checked.as_ref().map(|v| v.1)
                            );
                            e.lab_targets.borrow_mut().clear();
                            Some(())
                        })
                        .ok()
                        .flatten()
                        .is_some();
                    if ready {
                        observed = true;
                        break;
                    }
                    cx.background_executor()
                        .timer(Duration::from_millis(50))
                        .await;
                }
                if !observed || key == "finish" {
                    break;
                }
                let _ = cx.update_window(handle, |_, w, cx| {
                    if let Some(position) = click {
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
                    } else {
                        w.dispatch_keystroke(Keystroke::parse(key).unwrap(), cx);
                    }
                });
            }
            cx.update(|cx| cx.quit());
        }));
    }
}
