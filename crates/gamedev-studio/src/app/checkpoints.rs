//! Restore an exact agent worktree checkpoint. IDs are local to a project's
//! database. Bind both the painted row and the review to the active Studio.
use super::*;
use gpui::{Div, KeyDownEvent, Stateful};
use studio_core::{
    checkpoint::review::{same_row, Review},
    engine::Studio,
};

#[cfg(debug_assertions)]
pub(super) mod replay;

mod files;
use files::{Files,Scope};
const PAGE: usize = 6;

#[derive(Default)]
pub(super) enum State {
    #[default]
    Idle,
    Reading(Arc<Source>),
    Ready(Arc<Source>, Arc<Review>, Files),
    Restoring(Arc<Source>),
    Notice(Arc<Source>, String, u32),
}

pub(super) struct Source {
    owner: decisions::Owner,
    row: CheckpointRow,
}

impl Source {
    fn current(&self, app: &StudioApp) -> Option<Arc<Studio>> {
        if app.tab != Tab::Checkpoints
            || app.model.selected_idea.as_ref() != Some(&self.row.idea_id)
            || !app.checkpoints.iter().any(|cp| same_row(&self.row, cp))
        {
            return None;
        }
        self.owner.resolve(app)
    }
}

impl State {
    fn source(&self) -> Option<&Arc<Source>> {
        match self {
            Self::Idle => None,
            Self::Reading(s) | Self::Restoring(s) | Self::Ready(s, ..) | Self::Notice(s, ..) => {
                Some(s)
            }
        }
    }

    fn owns(&self, source: &Arc<Source>) -> bool {
        self.source().is_some_and(|s| Arc::ptr_eq(s, source))
    }
}

#[derive(Clone)]
enum Action {
    Inspect,
    Cancel,
    Browse(Arc<Review>, Files, Files),
    Confirm(Arc<Review>, Files),
    Copy(String),
}

fn same_confirmation<S, P>(
    current: &Arc<S>,
    review: &Arc<P>,
    shown: &Arc<S>,
    painted: &Arc<P>,
    blocked: bool,
) -> bool {
    !blocked && Arc::ptr_eq(current, shown) && Arc::ptr_eq(review, painted)
}

// A queued click must expire even if switching back reuses the exact
// original Studio. Only the active GPUI visit keeps this token alive.
fn dispatch_allowed<T>(
    visit: &std::sync::Weak<()>,
    expected: &Arc<T>,
    visible: Option<&Arc<T>>,
    active: Option<&Arc<T>>,
) -> bool {
    visible.is_some_and(|owner| Arc::ptr_eq(expected, owner))
        && active.is_some_and(|owner| Arc::ptr_eq(expected, owner))
        && visit.upgrade().is_some()
}

fn current(backend: &Backend, owner: &Arc<Studio>) -> bool {
    backend
        .studio()
        .as_ref()
        .is_some_and(|s| Arc::ptr_eq(owner, s))
        && backend
            .engines
            .active()
            .as_ref()
            .is_some_and(|s| Arc::ptr_eq(owner, s))
}

fn labeled(id: &'static str, title: &str, short: String, full: String) -> Stateful<Div> {
    div()
        .id(id)
        .min_w_0()
        .truncate()
        .text_xs()
        .text_color(rgb(TEXT))
        .child(format!("{title}   {short}"))
        .tooltip(tooltip(full))
}

fn small(s: &str) -> String {
    s.chars().take(10).collect()
}

fn unavailable(error: &str) -> String {
    // Only return messages defined by the review. A library diagnostic can
    // contain the developer's private project path.
    if error.len() <= 180
        && !error.contains(['/', '\\', '\n'])
        && [
            "This workflow is busy.",
            "The checkpoint ",
            "The task branch ",
            "The registered task ",
            "The saved checkpoint ",
            "The current task history ",
            "The checkout has conflicts",
            "Restore requires ",
            "Wait for running tasks ",
            "Finish active work ",
            "Inspect LFS-backed ",
            "Restore exceeds ",
            "Only a registered ",
            "Linked files,",
            "More than 512 ",
            "A file changed type.",
            "The selected task ",
            "This checkpoint ",
            "The project or index ",
            "The workflow ",
            "Checkpoint changed.",
            "Restore review is stale",
            "The checkpoint changed.",
            "Git is busy or ",
            "Workflow changed.",
            "The registered ",
            "File content changed.",
        ]
        .iter()
        .any(|s| error.starts_with(*s))
    {
        return error.to_owned();
    }
    "Could not verify this checkpoint and its task checkout. Check the branch, saved ref and local files before continuing.".into()
}

impl StudioApp {
    fn restore_button(
        &self,
        id: impl Into<gpui::ElementId>,
        title: &'static str,
        color: u32,
        source: &Arc<Source>,
        action: Action,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        #[cfg(debug_assertions)]
        let lab_action=match &action {
            Action::Inspect=>Some("restore-review"),
            Action::Confirm(_,_)=>Some("restore-confirm"),
            Action::Cancel=>Some("restore-cancel"),
            Action::Browse(_,old,new) if old.scope==Scope::All && new.scope==Scope::Removed => Some("restore-removed"),
            Action::Browse(_,old,new) if old.scope==Scope::Removed && new.scope==Scope::All && title=="Review all files" => Some("restore-all"),
            _=>None,
        };
        let shown = source.clone();
        let handler = move |s: &mut StudioApp, w: &mut Window, cx: &mut Context<Self>| {
            if !w.is_window_active()
                || cx.active_window() != Some(w.window_handle())
                || w.pending_input().is_some()
                || s.palette_open
                || s.onboarding.open
                || s.diff_review.is_some()
            {
                return;
            }
            let Some(studio) = shown.current(s) else {
                return;
            };
            let state = &s.checkpoint_review;
            match &action {
                Action::Inspect if matches!(state, State::Idle) => {
                    s.inspect_checkpoint(shown.clone(), studio, cx)
                }
                Action::Cancel if state.owns(&shown) && !matches!(state, State::Restoring(_)) => {
                    s.checkpoint_review = State::Idle;
                    cx.notify();
                }
                Action::Confirm(plan, view) if matches!(state,State::Ready(owner,stored,files) if files == view && files.scope == Scope::All && same_confirmation(owner,stored,&shown,plan,plan.blocked.is_some())) =>
                {
                    s.restore_checkpoint(shown.clone(), studio, plan.clone(), cx);
                }
                Action::Browse(painted, previous, next) if state.owns(&shown) => {
                    if let State::Ready(_, plan, files) = &mut s.checkpoint_review {
                        if Arc::ptr_eq(plan, painted) && files.allows(*previous, *next, &plan.changes) {
                            *files = *next;
                            cx.notify();
                        }
                    }
                }
                Action::Copy(text) if state.owns(&shown) => {
                    cx.write_to_clipboard(gpui::ClipboardItem::new_string(text.clone()))
                }
                _ => {}
            }
        };
        let key = handler.clone();
        let view=button(id, title, color)
            .tab_index(0)
            .focus(|d| d.border_color(rgb(TEXT)))
            .on_key_down(cx.listener(move |s, ev: &KeyDownEvent, w, cx| {
                if ev.keystroke.key == "enter" && ev.keystroke.modifiers == Default::default() {
                    cx.stop_propagation();
                    if !ev.is_held && !ev.prefer_character_input {
                        key(s, w, cx)
                    }
                }
            }))
            .on_click(cx.listener(move |s, _, w, cx| handler(s, w, cx)));
        #[cfg(debug_assertions)]
        if let Some(name)=lab_action.filter(|_|replay::enabled()){
            return replay::measure(name,view,cx);
        }
        view
    }

    fn inspect_checkpoint(
        &mut self,
        source: Arc<Source>,
        owner: Arc<Studio>,
        cx: &mut Context<Self>,
    ) {
        self.checkpoint_review = State::Reading(source.clone());
        let selected = source.row.clone();
        let backend = self.backend.clone();
        let worker = self.backend.rt.spawn_blocking(move || {
            if !current(&backend, &owner) {
                return Err("The selected project changed.".into());
            }
            owner
                .review_rewind(&selected)
                .map_err(|e| unavailable(&e.to_string()))
        });
        cx.notify();
        cx.spawn(async move |this, cx| {
            let result = worker.await;
            let _ = this.update(cx, |s, cx| {
                if !matches!(&s.checkpoint_review,State::Reading(t) if Arc::ptr_eq(t,&source)) {
                    return;
                }
                s.checkpoint_review = match result {
                    _ if source.current(s).is_none() => State::Idle,
                    Ok(Ok(plan)) => State::Ready(source, Arc::new(plan), Files::default()),
                    Ok(Err(e)) => State::Notice(source, e, WARN),
                    Err(_) => State::Notice(
                        source,
                        "Review interrupted. No restore requested.".into(),
                        WARN,
                    ),
                };
                cx.notify();
            });
        })
        .detach();
    }

    fn restore_checkpoint(
        &mut self,
        source: Arc<Source>,
        owner: Arc<Studio>,
        plan: Arc<Review>,
        cx: &mut Context<Self>,
    ) {
        #[cfg(debug_assertions)]
        if std::env::var("MAGS_CHECK_INPUT").as_deref()==Ok("thread-switch"){
            eprintln!("MAGS_RESTORE_BLOCKED");
            return;
        }
        // Consume this UI ticket before queueing. Repeated key or pointer
        // input can never be delivered as another restore request.
        self.checkpoint_review = State::Restoring(source.clone());
        let backend = self.backend.clone();
        let shown = plan.clone();
        let visit = Arc::downgrade(&self.nav.workflow_controls);
        let task = self.backend.rt.spawn(async move {
            let allowed = || dispatch_allowed(
                &visit,
                &owner,
                backend.studio().as_ref(),
                backend.engines.active().as_ref(),
            );
            if !allowed() {
                return None;
            }
            match owner.clone().rewind_reviewed_if(shown, allowed).await {
                Ok(true) => Some(Ok(())),
                Ok(false) => None,
                Err(e) => Some(Err(unavailable(&e.to_string()))),
            }
        });
        cx.notify();
        cx.spawn(async move|this,cx|{
            let outcome=task.await;
            let _=this.update(cx,|s,cx|{
                if !matches!(&s.checkpoint_review,State::Restoring(t) if Arc::ptr_eq(t,&source)){return}
                let (text,color)=match outcome {
                    Ok(Some(Ok(())))=>(format!("Restored {} to step {}. {} tasks reset. Your prior task commit is retained at {}.",plan.task,plan.step,plan.reset.len(),plan.recovery),OK),
                    Ok(None)=>("Project changed before dispatch. No restore requested.".into(),WARN),
                    other=>{
                        let detail=if let Ok(Some(Err(e)))=other{e}else{"The restore worker stopped.".into()};
                        (format!("{detail} Restore unconfirmed. Inspect the checkout and recovery ref {} before continuing. Nothing was retried.",plan.recovery),WARN)
                    }
                };
                // The next visible render rechecks the original owner, even if
                // a temporary dialog covered this tab when the receipt arrived.
                s.checkpoint_review=State::Notice(source,text,color);
                cx.notify();
            });
        }).detach();
    }

    fn checkpoint_card(
        &self,
        source: &Arc<Source>,
        plan: &Arc<Review>,
        files: Files,
        cx: &mut Context<Self>,
    ) -> Div {
        let mut card=self.nav.sections.panel("Review restore")
            .child(div().flex().flex_wrap().items_center().gap_2()
                .child(chip(format!("{}  ·  Step {}",plan.task,plan.step),ACCENT))
                .child(self.restore_button("cancel-restore","Cancel",MUTED,source,Action::Cancel,cx))
                .when(files.scope != Scope::All, |d|d.child(self.restore_button(
                    "restore-all-files","Review all files",ACCENT,source,
                    Action::Browse(plan.clone(),files,Files{page:0,scope:Scope::All,..files}),cx))))
            .child(labeled("review-branch","Task branch",plan.branch.clone(),format!("{}\nAgent checkout   {}",plan.branch,plan.checkout)))
            .child(labeled("review-head","HEAD and index",format!("{} → {}",small(&plan.head),small(&plan.parent)),format!("{} → {}",plan.head,plan.parent)))
            .child(labeled("review-tree","Saved files",small(&plan.snapshot),plan.snapshot.clone()))
            .child(div().text_xs().text_color(rgb(MUTED)).child("Only this agent checkout changes. Untracked and ignored files stay in place. The project branch, cloud archive and devices are untouched by the restore."))
            .child(div().id("restore-impact").flex().items_center().flex_wrap().gap_2()
                .child(chip(files::changed_count(plan.changes.len()),ACCENT))
                .child(chip(format!("{} removed",plan.changes.iter().filter(|f|f.after.is_none()).count()),WARN))
                .when(plan.blocked.is_none(), |d| d.child(self.restore_button("copy-restore-ref","Copy planned ref",
                      MUTED,source,Action::Copy(plan.recovery.clone()),cx).tooltip(tooltip(plan.recovery.clone())))));
        if let Some(key) = &plan.retained {
            if let Some(tip) = key.rsplit('/').nth(1) {
                card = card.child(
                    div().flex().items_center().flex_wrap().gap_2()
                        .child(labeled("review-recovery-head","Prior task commit",small(tip),tip.to_owned()))
                        .child(self.restore_button("copy-retained-ref","Copy retained ref",MUTED,source,
                            Action::Copy(key.clone()),cx).tooltip(tooltip(key.clone())))
                );
            }
        }
        let page = files.page;
        let from = page * PAGE;
        let visible = files.scope.count(&plan.changes);
        let mut groups = div().flex().flex_wrap().items_center().gap_2().text_xs();
        let mut populated = 0;
        for (slot,(scope,title)) in Scope::GROUPS.into_iter().enumerate() {
            let count = scope.count(&plan.changes);
            if count == 0 { continue; }
            populated += 1;
            let next = if scope == files.scope { Scope::All } else { scope };
            let button = self.restore_button(("restore-scope",slot),title,
                if scope == files.scope { ACCENT } else { MUTED },source,
                Action::Browse(plan.clone(),files,Files{scope:next,page:0,..files}),cx);
            groups=groups.child(div().flex().gap_1().items_center().child(button).child(count.to_string()));
        }
        if populated>1 {card=card.child(groups);}
        if files.scope != Scope::All {
            card=card.child(div().text_xs().text_color(rgb(WARN)).child(format!(
                "Showing {visible} of {} files. Restore applies the entire checkpoint.",plan.changes.len())));
        }
        let before: usize = plan.changes.iter().map(|f| f.before_bytes).sum();
        let after: usize = plan.changes.iter().map(|f| f.bytes).sum();
        if !plan.changes.is_empty() {
            let mut totals = div().flex().flex_wrap().gap_2().items_center().text_xs()
                .child(format!("All changes · HEAD {before} B → Saved {after} B"));
            if visible > 1 {
                totals = totals.child(self.restore_button("restore-file-order",
                    if files.loss_first { "Show file order" } else { "Show losses first" }, MUTED, source,
                    Action::Browse(plan.clone(), files, Files { page: 0, loss_first: !files.loss_first, ..files }), cx));
            }
            card = card.child(totals);
        }
        for (i, f) in files.ordered(&plan.changes).into_iter().skip(from).take(PAGE) {
            let impact = files::detail(f);
            let detail = format!(
                "{}\nHEAD   {}\nSaved   {}\n{impact}",
                f.path, f.before.as_deref().unwrap_or("absent"), f.after.as_deref().unwrap_or("absent"),
            );
            card = card.child(
                div()
                    .id(("restore-change", i as u64))
                    .flex()
                    .gap_2()
                    .items_center()
                    .text_xs()
                    .child(
                        div()
                            .w(px(61.))
                            .text_color(rgb(if f.after.is_none() { WARN } else { ACCENT }))
                            .child(f.action),
                    )
                    .child(div().min_w_0().flex_1().flex().flex_col()
                        .child(div().truncate().child(f.path.clone()))
                        .child(div().text_color(rgb(MUTED)).child(impact)))
                    .tooltip(tooltip(detail)),
            );
        }
        if visible > PAGE {
            let end = (from + PAGE).min(visible);
            let mut pages = div().flex().items_center().gap_2().child(format!(
                "{}–{} of {}",
                from + 1,
                end,
                visible
            ));
            if page > 0 {
                pages = pages.child(self.restore_button(
                    "restore-prev",
                    "Previous",
                    MUTED,
                    source,
                    Action::Browse(plan.clone(), files, Files { page: page - 1, ..files }),
                    cx,
                ))
            }
            if end < visible {
                pages = pages.child(self.restore_button(
                    "restore-next",
                    "Next",
                    MUTED,
                    source,
                    Action::Browse(plan.clone(), files, Files { page: page + 1, ..files }),
                    cx,
                ))
            }
            card = card.child(pages);
        }
        if files.scope != Scope::All {return card;}
        card = card.child(div().text_xs().text_color(rgb(WARN)).child(format!(
            "Reset {}. {}",
            plan.reset.join(", "),
            if plan.reverts_thread {
                "Also revert the linked Codex thread."
            } else {
                "No linked thread revert."
            }
        )));
        if let Some(reason) = plan.blocked {
            return card.child(div().text_sm().text_color(rgb(WARN)).child(reason));
        }
        card.child(
            div().text_xs().child(
                "Ready tasks may restart under this project’s approval and budget settings.",
            ),
        )
        .child(self.restore_button(
            "apply-restore",
            "Restore and resume",
            WARN,
            source,
            Action::Confirm(plan.clone(), files),
            cx,
        ))
    }

    pub(super) fn checkpoints_tab(&mut self, cx: &mut Context<Self>) -> Div {
        if self.editor_visible() && !self.editor_unobstructed() {
            return div()
                .text_xs()
                .child("Close the active dialog to inspect restore points.");
        }
        if self
            .checkpoint_review
            .source()
            .is_some_and(|s| s.current(self).is_none())
        {
            self.checkpoint_review = State::Idle;
        }
        let project = self.backend.studio().and_then(|s| {
            s.paths
                .root
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
        });
        let mut panel = self.nav.sections.panel("Restore points").child(
            div().text_xs().text_color(rgb(MUTED)).child(format!(
                "{}   ·   {}   ·   Local agent checkpoints",
                project.as_deref().unwrap_or("No active project"),
                self.model
                    .selected_idea
                    .as_deref()
                    .unwrap_or("Select a workflow")
            )),
        );
        match &self.checkpoint_review {
            State::Reading(t) => {
                return panel
                    .child(div().child("Checking task files and branch…"))
                    .child(self.restore_button(
                        "restore-stop",
                        "Cancel",
                        MUTED,
                        t,
                        Action::Cancel,
                        cx,
                    ))
            }
            State::Restoring(_) => {
                return panel.child("Restoring this task checkout and checking the result…")
            }
            State::Ready(t, plan, page) => {
                return panel.child(self.checkpoint_card(t, plan, *page, cx))
            }
            State::Notice(t, text, color) => {
                return panel
                    .child(div().text_xs().text_color(rgb(*color)).child(text.clone()))
                    .child(self.restore_button(
                        "restore-back",
                        "Back to restore points",
                        MUTED,
                        t,
                        Action::Cancel,
                        cx,
                    ))
            }
            State::Idle => {}
        }
        let mut rows = 0;
        for cp in self
            .checkpoints
            .iter()
            .rev()
            .filter(|cp| Some(&cp.idea_id) == self.model.selected_idea.as_ref())
            .take(100)
        {
            let Some(owner) = decisions::Owner::capture(self) else {
                break;
            };
            let ticket = Arc::new(Source {
                owner,
                row: cp.clone(),
            });
            rows += 1;
            panel = panel.child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .min_w_0()
                    .child(div().min_w_0().flex_1().text_xs().truncate().child(format!(
                        "{}  ·  #{}  ·  {}  ·  {}",
                        cp.task_id,
                        cp.step,
                        cp.label,
                        ts_label(cp.created_ms)
                    )))
                    .child(self.restore_button(
                        ("checkpoint-review", cp.id as u64),
                        "Review restore",
                        ACCENT,
                        &ticket,
                        Action::Inspect,
                        cx,
                    )),
            );
        }
        if rows == 0 {
            panel = panel.child(
                div()
                    .text_xs()
                    .text_color(rgb(MUTED))
                    .child("Choose a workflow with saved task checkpoints."),
            )
        }
        panel
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn checkpoint_confirm_requires_the_live_owner_and_same_visible_review() {
        let source = Arc::new(7);
        let review = Arc::new("same ID, branch and label");
        assert!(same_confirmation(
            &source,
            &review,
            &source.clone(),
            &review.clone(),
            false
        ));
        assert!(!same_confirmation(
            &source,
            &review,
            &Arc::new(7),
            &review,
            false
        ));
        assert!(!same_confirmation(
            &source,
            &review,
            &source,
            &Arc::new(*review),
            false
        ));
        assert!(!same_confirmation(&source, &review, &source, &review, true));
    }

    #[test]
    fn checkpoint_dispatch_expires_on_switch_even_if_the_original_studio_returns() {
        let a = Arc::new(1);
        let b = Arc::new(1);
        let page = Arc::new(());
        let visit = Arc::downgrade(&page);
        assert!(dispatch_allowed(&visit, &a, Some(&a), Some(&a)));
        assert!(!dispatch_allowed(&visit, &a, Some(&b), Some(&a)));
        assert!(!dispatch_allowed(&visit, &a, Some(&a), Some(&b)));
        assert!(!dispatch_allowed(&visit, &a, Some(&a), None));
        assert!(!dispatch_allowed(&visit, &a, None, Some(&a)));
        drop(page);
        let reopened = Arc::new(());
        assert!(!dispatch_allowed(&visit, &a, Some(&a), Some(&a)));
        assert!(dispatch_allowed(&Arc::downgrade(&reopened), &a, Some(&a), Some(&a)));
    }

    #[test]
    fn checkpoint_restore_diagnostics_exclude_private_paths_and_arbitrary_output() {
        let known = "The task branch changed. Reopen its original checkout.";
        assert_eq!(unavailable(known), known);
        for raw in [
            "The checkpoint failed at /private/project",
            "The task branch C:\\private",
            "Review failed\nprivate",
            "provider private output",
        ] {
            assert!(!unavailable(raw).contains("private"));
        }
    }
}
