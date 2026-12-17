//! An explicit Git commit is independent of Unity Save, checkpoint sync,
//! workflow approvals, publishing and background jobs.
use super::*;
use crate::widgets::{
    button, primary,
    theme::{ACCENT, ERR, MONO, MUTED, OK, WARN},
};
use studio_core::gitops::save_review::{self, Failure, Preview};

#[cfg(debug_assertions)]
mod replay;

#[derive(Default)]
pub(super) enum Save {
    #[default]
    Idle,
    Working(Arc<()>, bool),
    Review(Arc<Preview>, usize),
    Committed(String),
    Failed(Failure),
}
impl Browser {
    pub(in crate::app::editor) fn cancel_save_point(&mut self) -> bool {
        if self.archive.take().is_some() {
            return true;
        }
        match self.save {
            Save::Idle => return false,
            Save::Working(_, true) => {}
            _ => self.save = Save::Idle,
        }
        true
    }
}

impl Save {
    pub(super) fn navigate(&mut self, cmd: Command) -> bool {
        if let Self::Review(plan, index) = self {
            let last = plan.files().len() - 1;
            *index = match cmd {
                Command::Row(true) => index.saturating_sub(1),
                Command::Row(false) => (*index + 1).min(last),
                Command::Branch(false) => index.saturating_sub(PAGE),
                Command::Branch(true) => (*index + PAGE).min(last),
                _ => *index,
            };
        }
        !matches!(self, Self::Idle)
    }
    fn current(&self, plan: &Arc<Preview>) -> bool {
        matches!(self,Self::Review(current,_) if Arc::ptr_eq(plan, current))
    }
}

fn allowed_lab(root: &std::path::Path) -> bool {
    cfg!(debug_assertions)
        && std::env::var("MAGS_CHECK_INPUT").as_deref() == Ok("review-save")
        && std::env::var("MAGS_DISABLE_STREAM").as_deref() == Ok("1")
        && [".mags-disposable", ".git/mags-save-fixture"]
            .iter()
            .all(|f| root.join(f).symlink_metadata().is_ok_and(|m| m.is_file()))
        && root
            .join(".git")
            .symlink_metadata()
            .is_ok_and(|m| m.is_dir())
        && !root.join("ProjectSettings").exists()
}

impl StudioApp {
    pub(in crate::app) fn review_save_point(&mut self, cx: &mut Context<Self>) {
        if !self.editor_visible() || !self.editor_unobstructed() {
            return;
        }
        self.workspace_ui.open_repository();
        self.editor_command(Command::Page(Tab::Workspace), cx);
        self.run_save_point(None, cx);
    }

    fn run_save_point(&mut self, plan: Option<Arc<Preview>>, cx: &mut Context<Self>) {
        if !self.editor_unobstructed() {
            return;
        }
        let Some(root) = self.output_root() else {
            return;
        };
        let e = &mut self.editor;
        let lab = e.lab.is_some();
        let b = &mut e.repo_browser;
        if self.tab != Tab::Workspace
            || e.legacy
            || e.link.as_ref().is_none_or(|v| v.root != root)
            || e.drag.is_some()
            || e.capture
            || b.archive.is_some()
            || b.staging.is_some() || b.compare.recovery_busy()
            || matches!(b.save, Save::Working(..))
            || matches!(b.save, Save::Failed(err) if err.needs_inspection())
            || b.transfer_busy()
            || plan.as_ref().is_some_and(|shown| !b.save.current(shown))
            || lab && (self.backend.studio().is_some() || e.connected)
        {
            return;
        }
        b.select(1, 0);
        let ticket = Arc::new(());
        b.save = Save::Working(ticket.clone(), plan.is_some());
        cx.notify();
        cx.spawn(async move |this,cx| {
            let dir=root.clone();
            let result=cx.background_executor().spawn(async move {
                if lab && !allowed_lab(&dir) {return Err(Failure::Unsupported)}
                if let Some(plan)=plan {
                    let id=plan.commit(&dir)?;
                    let dirty=(!lab).then(||studio_core::bootstrap::uncommitted_changes(&dir));
                    Ok((Save::Committed(id),dirty))
                } else {
                    let preview=save_review::prepare(&dir)?;
                    Ok((Save::Review(Arc::new(preview),0),None))
                }
            }).await;
            let _=this.update(cx,|app,cx|{
                if app.output_root().as_ref()!=Some(&root) {return}
                let e=&mut app.editor;
                if !matches!(&e.repo_browser.save,Save::Working(active,_) if Arc::ptr_eq(active,&ticket)) {return}
                let (next,dirty)=result.unwrap_or_else(|err|(Save::Failed(err),None));
                if let Some(n)=dirty {app.uncommitted=n;}
                if let Save::Committed(id)=&next {
                    if !lab {app.backend.log(Level::Info,"git",format!("Local save point {}", short(id)));}
                }
                if !matches!(next,Save::Review(..)) {
                    e.repo_checked=None;
                    e.repo_browsed=false;
                }
                e.repo_browser.save=next;
                cx.notify();
            });
        }).detach();
    }

    fn save_action(
        &self,
        id: &'static str,
        title: String,
        plan: Option<Arc<Preview>>,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<Div> {
        let action = if plan.is_some() {
            primary(id, title, ACCENT)
        } else {
            button(id, title, ACCENT)
        };
        let by_key = plan.clone();
        let action = action
            .tab_index(0)
            .focus(|d| d.border_1().border_color(rgb(OK)))
            .on_key_down(cx.listener(move |s, ev: &KeyDownEvent, w, cx| {
                if ev.keystroke.key != "enter" || ev.keystroke.modifiers != Default::default() {
                    return;
                }
                cx.stop_propagation();
                if !ev.is_held && !ev.prefer_character_input {
                    w.focus(&s.pane_focus(w), cx);
                    s.editor.dock.scene_focus = false;
                    s.run_save_point(by_key.clone(), cx);
                }
            }))
            .on_click(cx.listener(move |s, _, w, cx| {
                w.focus(&s.pane_focus(w), cx);
                s.editor.dock.scene_focus = false;
                s.run_save_point(plan.clone(), cx);
            }));
        #[cfg(debug_assertions)]
        let action = if self.editor.lab.is_some()
            && std::env::var("MAGS_CHECK_INPUT").as_deref() == Ok("review-save")
        {
            let targets = self.editor.lab_targets.clone();
            action.relative().child(
                gpui::canvas(
                    |_, _, _| {},
                    move |bounds, _, _, _| {
                        targets.borrow_mut().insert(id, bounds);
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
        action
    }

    pub(super) fn review_save_button(&self, cx: &mut Context<Self>) -> gpui::Stateful<Div> {
        self.save_action("review-save", "Save point…".into(), None, cx)
    }

    pub(super) fn save_panel(&self, cx: &mut Context<Self>) -> Option<Div> {
        let save = &self.editor.repo_browser.save;
        if matches!(save, Save::Idle) {
            return None;
        }
        let mut heading = row()
            .flex_wrap()
            .child(
                div()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child("Local save point"),
            )
            .child(div().flex_1());
        if !matches!(save, Save::Working(_, true)) {
            heading = heading.child(
                button(
                    "exit-save",
                    if matches!(save, Save::Review(..)) {
                        "Cancel"
                    } else {
                        "Close"
                    },
                    MUTED,
                )
                .on_click(cx.listener(|app, _, w, cx| {
                    let s = &mut app.editor.repo_browser.save;
                    if !matches!(s, Save::Working(_, true)) {
                        *s = Save::Idle;
                        w.focus(&app.pane_focus(w), cx);
                        cx.notify();
                    }
                })),
            );
        }
        let mut panel = col()
            .flex_none()
            .p_2()
            .gap_1()
            .rounded_md()
            .text_xs()
            .child(heading);
        let (plan, index) = match save {
            Save::Idle => return None,
            Save::Working(_, writing) => {
                return Some(panel.child(label(if *writing {
                    "Rechecking the preview and committing locally…"
                } else {
                    "Preparing a private preview of the current files…"
                })))
            }
            Save::Failed(err) => {
                panel = panel.child(
                    div()
                        .text_color(rgb(if *err == Failure::Empty { MUTED } else { WARN }))
                        .child(err.to_string()),
                );
                if !err.needs_inspection() {
                    panel = panel.child(row().child(self.save_action(
                        "refresh-save",
                        "Review again".into(),
                        None,
                        cx,
                    )));
                }
                return Some(panel);
            }
            Save::Committed(id) => {
                return Some(
                    panel
                        .child(div().text_color(rgb(OK)).child("Committed locally"))
                        .child(div().font_family(MONO).child(id.clone()))
                        .child(label("No push, checkpoint or workflow approval requested.")),
                )
            }
            Save::Review(p, i) => (p, *i),
        };
        let n = plan.files().len();
        let staged = plan.files().iter().filter(|f| f.staged).count();
        let first = index / PAGE * PAGE;
        let end = (first + PAGE).min(n);
        panel = panel
            .child(div().text_color(rgb(ACCENT)).child(format!(
                "{}   ·   {}",
                plan.branch(),
                short(plan.head())
            )))
            .child(label(format!(
                "{n} changed   ·   {staged} staged   ·   {} unstaged",
                n - staged
            )))
            .child(label(format!(
                "Tree {}   ·   File {} of {n}",
                short(plan.tree()),
                index + 1
            )));
        for i in first..end {
            let f = &plan.files()[i];
            let shown = plan.clone();
            panel = panel.child(
                row()
                    .id(("save-file", i))
                    .cursor_pointer()
                    .px_1()
                    .py(px(2.))
                    .rounded_sm()
                    .when(i == index, |d| d.bg(rgb(SELECTED)))
                    .hover(|d| d.bg(rgb(0x344761)))
                    .child(div().flex_1().min_w_0().truncate().child(f.path.clone()))
                    .child(label(if f.staged { "Staged" } else { "" }))
                    .child(
                        div()
                            .text_color(rgb(match f.status {
                                "Delete" => ERR,
                                "Add" => OK,
                                _ => ACCENT,
                            }))
                            .child(f.status),
                    )
                    .on_click(cx.listener(move |app, _, w, cx| {
                        let b = &mut app.editor.repo_browser;
                        if b.save.current(&shown) {
                            b.save = Save::Review(shown.clone(), i);
                            w.focus(&app.pane_focus(w), cx);
                            app.editor.dock.scene_focus = false;
                            cx.notify();
                        }
                    })),
            );
        }
        if n > PAGE {
            let mut pages = row();
            for (id, title, forward, visible) in [
                ("save-prev", "Previous", false, first > 0),
                ("save-next", "Next", true, end < n),
            ] {
                if visible {
                    pages = pages.child(button(id, title, MUTED).on_click(cx.listener(
                        move |app, _, _, cx| {
                            app.editor
                                .repo_browser
                                .save
                                .navigate(Command::Branch(forward));
                            cx.notify();
                        },
                    )));
                }
            }
            panel = panel.child(pages);
        }
        let f = &plan.files()[index];
        panel = panel.child(
            div()
                .font_weight(FontWeight::SEMIBOLD)
                .child(f.path.clone()),
        );
        if let (Some(bytes), Some(digest)) = (f.bytes, &f.sha256) {
            panel = panel.child(label(format!(
                "{bytes} bytes   ·   SHA-256  {}…",
                &digest[..16]
            )));
        }
        let mut patch = div()
            .id(("save-patch", index))
            .overflow_scroll()
            .flex_none()
            .h(px(136.))
            .rounded_sm()
            .bg(rgb(0x12161c))
            .p_1()
            .font_family(MONO);
        for line in &f.patch {
            patch = patch.child(
                div()
                    .whitespace_nowrap()
                    .text_color(rgb(match line.as_bytes().first() {
                        Some(b'+') => OK,
                        Some(b'-') => ERR,
                        Some(b'@') => ACCENT,
                        _ => MUTED,
                    }))
                    .child(line.clone()),
            );
        }
        Some(
            panel
                .child(patch)
                .child(div().text_color(rgb(WARN)).child(
                    "Commits all listed files. Unsaved Unity edits stay outside this commit.",
                ))
                .child(label(
                    "Local only   ·   No push, checkpoint or workflow approval",
                ))
                .child(
                    row()
                        .flex_wrap()
                        .child(self.save_action("refresh-save", "Refresh".into(), None, cx))
                        .child(self.save_action(
                            "confirm-save",
                            format!("Commit {n} file{}", if n == 1 { "" } else { "s" }),
                            Some(plan.clone()),
                            cx,
                        )),
                ),
        )
    }
}
