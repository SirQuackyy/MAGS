//! An explicit Git commit is independent of Unity Save, checkpoint sync,
//! workflow approvals, publishing and background jobs.
use super::*;
use crate::widgets::{
    button, primary,
    theme::{ACCENT, ERR, MONO, MUTED, OK, WARN},
};
use studio_core::gitops::save_review::{self, Failure, Preview};
use studio_core::{blueprint::FeatureBlueprint, engine::Studio};
mod target;
use target::Target;

#[cfg(debug_assertions)]
mod replay;

#[derive(Default)]
pub(super) enum Save {
    #[default]
    Idle,
    Working(Arc<()>, bool),
    Review(Arc<Preview>, usize),
    Committed(String),
    SavedForPlan(String, bool),
    ApprovalChanged,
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
            _ => {
                self.save = Save::Idle;
                self.save_scope = None;
            }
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

// The debug lab is a different trust boundary. It has no Studio and cannot
// reach the combined save and approve path.
pub(super) struct Scope {
    root: PathBuf,
    owner: Option<Target<Studio>>,
    editor: bool,
    approval: Option<(String, FeatureBlueprint)>,
}

impl Scope {
    fn writable(&self) -> bool {
        #[cfg(debug_assertions)]
        if self.owner.is_none() {
            // The disconnected legacy probe is never a writer, even during
            // the transition from the flagged desktop to the old shell.
            return self.editor && !replay::legacy_requested();
        }
        self.owner.is_some()
    }

    fn current(&self, backend: &Backend) -> bool {
        let published = backend.studio();
        let active = backend.engines.active();
        match &self.owner {
            Some(owner) => {
                owner.matches(published.as_ref(), active.as_ref())
                    && published.is_some_and(|s| s.paths.root == self.root)
            }
            None => {
                let preview = self.editor;
                #[cfg(debug_assertions)]
                let preview = preview || replay::legacy_lab(&self.root);
                preview
                    && self.approval.is_none()
                    && published.is_none()
                    && active.is_none()
                    && allowed_lab(&self.root)
            }
        }
    }

    fn prepare_or_commit(
        &self,
        backend: &Backend,
        plan: Option<Arc<Preview>>,
    ) -> std::result::Result<Save, Failure> {
        if !self.current(backend) || (plan.is_some() && !self.writable()) {
            return Err(Failure::Changed);
        }
        // Keep the engine and its project lease alive through the exact local
        // operation, even if a subsequent UI switch parks its owner.
        let active = backend.studio();
        if let Some(target) = &self.owner {
            if !target.matches(active.as_ref(), backend.engines.active().as_ref()) {
                return Err(Failure::Changed);
            }
        }
        let Some(plan) = plan else {
            return save_review::prepare(&self.root)
                .map(|preview| Save::Review(Arc::new(preview), 0));
        };
        let Some((idea, bp)) = &self.approval else {
            return plan.commit(&self.root).map(Save::Committed);
        };
        let studio = active.ok_or(Failure::Changed)?;
        match backend
            .rt
            .handle()
            .block_on(studio.save_reviewed_and_approve(idea.clone(), bp, &plan))
        {
            Ok((id, approval)) => Ok(Save::SavedForPlan(id, approval.is_ok())),
            Err(error) => match error.downcast_ref::<Failure>() {
                Some(failure) => Err(*failure),
                None => Ok(Save::ApprovalChanged),
            },
        }
    }
}

impl StudioApp {
    pub(in crate::app) fn review_save_point(&mut self, cx: &mut Context<Self>) {
        self.enter_save_review(None, cx);
    }

    pub(in crate::app) fn review_plan_save(
        &mut self,
        studio: &Arc<Studio>,
        idea: String,
        bp: FeatureBlueprint,
        cx: &mut Context<Self>,
    ) {
        if self.editor.lab.is_none()
            && self
                .backend
                .studio()
                .is_some_and(|s| Arc::ptr_eq(&s, studio))
        {
            self.enter_save_review(Some((studio.clone(), idea, bp)), cx);
        }
    }

    fn enter_save_review(
        &mut self,
        approval: Option<(Arc<Studio>, String, FeatureBlueprint)>,
        cx: &mut Context<Self>,
    ) {
        if self.editor_visible() && !self.editor_unobstructed() {
            return;
        }
        self.workspace_ui.open_repository();
        if self.editor_visible() {
            self.editor_command(Command::Page(Tab::Workspace), cx);
        } else {
            self.go_tab(Tab::Workspace);
        }
        self.begin_save_review(approval, cx);
    }

    fn begin_save_review(
        &mut self,
        approval: Option<(Arc<Studio>, String, FeatureBlueprint)>,
        cx: &mut Context<Self>,
    ) {
        let Some(root) = self.output_root() else {
            return;
        };
        let active = self.backend.studio();
        if let Some((shown, _, _)) = &approval {
            if !active.as_ref().is_some_and(|s| Arc::ptr_eq(s, shown)) {
                return;
            }
        }
        if active.is_none() && self.editor.lab.is_none() {
            return;
        }
        let scope = Arc::new(Scope {
            root,
            owner: active.as_ref().map(Target::new),
            editor: self.editor_visible(),
            approval: approval.map(|(_, id, bp)| (id, bp)),
        });
        self.run_save_point(scope, None, cx);
    }

    pub(in crate::app) fn retire_save_review(&mut self) {
        let b = &mut self.editor.repo_browser;
        b.save = Save::Idle;
        b.save_scope = None;
    }

    fn run_save_point(
        &mut self,
        scope: Arc<Scope>,
        plan: Option<Arc<Preview>>,
        cx: &mut Context<Self>,
    ) {
        let lab = self.editor.lab.is_some();
        if self.tab != Tab::Workspace
            || !self.workspace_ui.browsing_repository()
            || self.editor_visible() != scope.editor
            || lab != scope.owner.is_none()
            || self.output_root().as_ref() != Some(&scope.root)
            || !scope.current(&self.backend)
            || (plan.is_some() && !scope.writable())
            || (!lab
                && !self
                    .backend
                    .studio()
                    .is_some_and(|s| self.workspace_ui.owns_draft(&s)))
            || (scope.editor
                && (!self.editor_unobstructed()
                    || self
                        .editor
                        .link
                        .as_ref()
                        .is_none_or(|v| v.root != scope.root)))
            || self.palette_open
            || self.diff_review.is_some()
            || self.onboarding.open
            || lab && self.editor.connected
        {
            return;
        }
        let e = &mut self.editor;
        let b = &mut e.repo_browser;
        if e.drag.is_some()
            || e.capture
            || b.archive.is_some()
            || b.staging.is_some()
            || b.compare.recovery_busy()
            || b.transfer_busy()
            || matches!(b.save, Save::Working(..))
            || matches!(b.save,Save::Failed(err) if err.needs_inspection())
            || plan.as_ref().is_some_and(|shown| {
                !b.save.current(shown)
                    || !b
                        .save_scope
                        .as_ref()
                        .is_some_and(|current| Arc::ptr_eq(current, &scope))
            })
        {
            return;
        }
        if let Some((idea, bp)) = &scope.approval {
            if self.model.selected_idea.as_ref() != Some(idea)
                || !self.model.ideas.get(idea).is_some_and(|current| {
                    !current.quick
                        && !current.cancelled
                        && current.gate == Some(studio_core::blueprint::GateState::AwaitingApproval)
                        && current.blueprint.as_ref() == Some(bp)
                })
            {
                b.save_scope = Some(scope);
                b.save = Save::ApprovalChanged;
                cx.notify();
                return;
            }
        }
        b.select(1, 0);
        let ticket = Arc::new(());
        b.save = Save::Working(ticket.clone(), plan.is_some());
        b.save_scope = Some(scope.clone());
        let backend = self.backend.clone();
        let job = scope.clone();
        let task = self.backend.rt.spawn_blocking(move || {
            let state = job.prepare_or_commit(&backend, plan);
            let dirty = (!lab && matches!(state, Ok(Save::Committed(_) | Save::SavedForPlan(..))))
                .then(|| studio_core::bootstrap::uncommitted_changes(&job.root));
            (state, dirty)
        });
        cx.notify();
        cx.spawn(async move |this, cx| {
            // Never reissue a commit after an interrupted worker.
            let (result, dirty) = task.await.unwrap_or((Err(Failure::Inspect), None));
            let _ = this.update(cx, |app, cx| {
                let save = &app.editor.repo_browser.save;
                if !matches!(save,Save::Working(active,_) if Arc::ptr_eq(active,&ticket)) {
                    return;
                }
                if !scope.current(&app.backend) || app.output_root().as_ref() != Some(&scope.root) {
                    // A switch in progress may not yet have published its
                    // owner. Retire this worker, with no receipt in a new UI.
                    app.retire_save_review();
                    cx.notify();
                    return;
                }
                let next = result.unwrap_or_else(Save::Failed);
                if let Some(n) = dirty {
                    app.uncommitted = n
                }
                if let Save::Committed(id) | Save::SavedForPlan(id, _) = &next {
                    if !lab {
                        app.backend.log(
                            Level::Info,
                            "git",
                            format!("Local save point {}", short(id)),
                        );
                    }
                }
                let e = &mut app.editor;
                if !matches!(next, Save::Review(..)) {
                    e.repo_checked = None;
                    e.repo_browsed = false;
                }
                e.repo_browser.save = next;
                cx.notify();
            });
        })
        .detach();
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
        let scope = self.editor.repo_browser.save_scope.clone();
        let generation = Arc::downgrade(&self.nav.workflow_controls);
        let activate = move |s: &mut StudioApp, w: &mut Window, cx: &mut Context<StudioApp>| {
            if !w.is_window_active()
                || cx.active_window() != Some(w.window_handle())
                || w.pending_input().is_some()
                || !generation.ptr_eq(&Arc::downgrade(&s.nav.workflow_controls))
            {
                return;
            }
            let b = &s.editor.repo_browser;
            match (&scope, &b.save_scope) {
                (None, None) if matches!(b.save, Save::Idle) && id == "review-save" => {}
                (Some(painted), Some(current)) if Arc::ptr_eq(painted, current) => {}
                _ => return,
            }
            if s.editor_visible() {
                w.focus(&s.pane_focus(w), cx);
                s.editor.dock.scene_focus = false;
            } else {
                w.focus(&s.focus, cx);
            }
            if let Some(scope) = &scope {
                s.run_save_point(scope.clone(), plan.clone(), cx);
            } else {
                s.begin_save_review(None, cx);
            }
        };
        let by_key = activate.clone();
        let action = action
            .tab_index(0)
            .focus(|d| d.border_1().border_color(rgb(OK)))
            .on_key_down(cx.listener(move |s, ev: &KeyDownEvent, w, cx| {
                if ev.keystroke.key != "enter" || ev.keystroke.modifiers != Default::default() {
                    return;
                }
                cx.stop_propagation();
                if !ev.is_held && !ev.prefer_character_input {
                    by_key(s, w, cx);
                }
            }))
            .on_click(cx.listener(move |s, _, w, cx| activate(s, w, cx)));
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

    pub(in crate::app) fn save_panel(&self, cx: &mut Context<Self>) -> Option<Div> {
        let save = &self.editor.repo_browser.save;
        if matches!(save, Save::Idle) {
            return None;
        }
        let approval = self
            .editor
            .repo_browser
            .save_scope
            .as_ref()
            .and_then(|s| s.approval.as_ref());
        let mut heading = row()
            .flex_wrap()
            .child(
                div()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(if approval.is_some() {
                        "Save point and Blueprint approval"
                    } else {
                        "Local save point"
                    }),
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
                        app.retire_save_review();
                        if app.editor_visible() {
                            w.focus(&app.pane_focus(w), cx);
                        } else {
                            w.focus(&app.focus, cx);
                        }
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
            Save::ApprovalChanged => {
                return Some(panel.child(div().text_color(rgb(WARN)).child(
                    "Blueprint or dependencies changed. No commit was made. Review the plan again.",
                )));
            }
            Save::SavedForPlan(id, approved) => {
                return Some(panel
                    .child(div().text_color(rgb(OK)).child("Committed locally"))
                    .child(div().font_family(MONO).child(id.clone()))
                    .child(div().text_color(rgb(if *approved {OK}else{WARN})).child(if *approved {
                        "Blueprint approved. Follow the tasks in Workflows."
                    }else{
                        "Blueprint approval unconfirmed. Check Workflows before taking another action. Do not repeat the commit."
                    })));
            }
            Save::Review(p, i) => (p, *i),
        };
        if let Some((idea, bp)) = approval {
            panel=panel.child(div().font_weight(FontWeight::SEMIBOLD).child(format!("{} · {idea}",bp.title)))
                .child(div().text_color(rgb(WARN)).child("Confirming commits these files and approves this Blueprint. Its agent tasks may start under the existing project budget and settings."));
        }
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
                            if app.editor_visible() {
                                w.focus(&app.pane_focus(w), cx);
                                app.editor.dock.scene_focus = false;
                            } else {
                                w.focus(&app.focus, cx);
                            }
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
        #[cfg(debug_assertions)]
        if self
            .editor
            .repo_browser
            .save_scope
            .as_ref()
            .is_some_and(|s| !s.writable())
        {
            return Some(
                panel
                    .child(patch)
                    .child(label("Offline test · read-only preview"))
                    .child(self.save_action("refresh-save", "Refresh".into(), None, cx)),
            );
        }
        Some(
            panel
                .child(patch)
                .child(div().text_color(rgb(WARN)).child(
                    "Commits all listed files. Unsaved Unity edits stay outside this commit.",
                ))
                .when(approval.is_none(), |d| {
                    d.child(label(
                        "Local only   ·   No push, checkpoint or workflow approval",
                    ))
                })
                .child(
                    row()
                        .flex_wrap()
                        .child(self.save_action("refresh-save", "Refresh".into(), None, cx))
                        .child(self.save_action(
                            "confirm-save",
                            format!(
                                "Commit {n} file{}{}",
                                if n == 1 { "" } else { "s" },
                                if approval.is_some() {
                                    " and approve plan"
                                } else {
                                    ""
                                }
                            ),
                            Some(plan.clone()),
                            cx,
                        )),
                ),
        )
    }
}
