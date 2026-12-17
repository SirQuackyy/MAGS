//! Review a matching Git side or a completed text merge already on disk.
//! The exact worktree text and all index identities are checked a second time.
use super::*;
use stage::{Issue, Review, Staged};
use studio_core::gitops::inspection::recovery::resolve as stage;

#[derive(Default)]
pub(super) enum Resolution {
    #[default]
    Idle,
    Checking(Arc<()>),
    Ready(Arc<Review>),
    Saving,
    Denied(Issue),
}

#[derive(Clone)]
enum Action {
    Review,
    Merge,
    Reopen,
    Cancel(Arc<Review>),
    Confirm(Arc<Review>),
}

impl Action {
    fn button(self, owner: &Arc<()>, cx: &mut Context<StudioApp>) -> impl IntoElement {
        let (id, title) = match &self {
            Self::Review => ("resolve-review", "Review working file…"),
            Self::Merge => ("resolve-merge", "Review merged text…"),
            Self::Reopen => ("resolve-reopen", "Reopen latest conflict"),
            Self::Cancel(_) => ("resolve-cancel", "Cancel"),
            Self::Confirm(plan) => (
                "resolve-confirm",
                if plan.edited() {
                    "Stage merged text"
                } else if plan.ours() {
                    "Stage Ours"
                } else {
                    "Stage Theirs"
                },
            ),
        };
        let primary = matches!(self, Self::Confirm(_));
        let ticket = owner.clone();
        let by_key = (ticket.clone(), self.clone());
        let button = div()
            .id(id)
            .tab_index(0)
            .rounded_sm()
            .px_2()
            .py_1()
            .cursor_pointer()
            .bg(rgb(if primary { 0x2858c9 } else { 0x26364c }))
            .hover(|d| d.bg(rgb(0x415c93)))
            .focus(|d| d.border_1().border_color(rgb(0xaad0ff)))
            .child(title)
            .on_key_down(cx.listener(move |s, ev: &KeyDownEvent, w, cx| {
                if ev.keystroke.modifiers != Default::default() {
                    return;
                }
                let action = match (ev.keystroke.key.as_str(), &by_key.1) {
                    ("enter", action) => action.clone(),
                    ("escape", Self::Confirm(plan) | Self::Cancel(plan)) => {
                        Self::Cancel(plan.clone())
                    }
                    _ => return,
                };
                cx.stop_propagation();
                if !ev.is_held && !ev.prefer_character_input {
                    s.run_resolution(&by_key.0, action, w, cx);
                }
            }))
            .on_click(
                cx.listener(move |s, _, w, cx| s.run_resolution(&ticket, self.clone(), w, cx)),
            );
        measure(id, button, cx)
    }
}

impl Resolution {
    pub(super) fn busy(&self) -> bool {
        matches!(self, Self::Checking(_) | Self::Saving)
    }
    #[cfg(debug_assertions)]
    pub(super) fn sample(&self) -> &'static str {
        match self {
            Self::Idle => "idle",
            Self::Checking(_) => "checking",
            Self::Saving => "saving",
            Self::Ready(p) if p.edited() => "merged",
            Self::Ready(p) if p.ours() => "ours",
            Self::Ready(_) => "theirs",
            Self::Denied(Issue::Different) => "different",
            Self::Denied(Issue::Stale) => "stale",
            Self::Denied(_) => "denied",
        }
    }
}

impl Compare {
    pub(super) fn resolution_controls(
        &self,
        cards: &Cards,
        target: &Conflict,
        cx: &mut Context<StudioApp>,
    ) -> Div {
        let owner = &cards.ticket;
        let panel = col().gap_1().flex_none();
        match &self.resolution {
            Resolution::Idle => {
                let recovery = self.recovery.panel(owner, target, cx);
                if !matches!(self.recovery, recovery::Recovery::Idle)
                    || !target.exact_path().is_some_and(stage::supported)
                    || cards.companion.is_some()
                    || !cards
                        .data
                        .stages
                        .iter()
                        .all(|s| matches!(s, StagePreview::Text { .. }))
                {
                    return recovery;
                }
                panel
                    .child(
                        row()
                            .flex_wrap()
                            .child(recovery)
                            .child(Action::Review.button(owner, cx)),
                    )
                    .child(label(
                        "Review a matching side or a completed text merge before staging.",
                    ))
            }
            Resolution::Checking(_) => {
                panel.child(label("Checking the working file against both sides…"))
            }
            Resolution::Saving => panel.child(label(
                "Saving private copies and staging the reviewed document…",
            )),
            Resolution::Denied(error) => panel
                .child(label(error.to_string()).text_color(rgb(0xffbe75)))
                .when(
                    matches!(error, Issue::Stale | Issue::Different | Issue::UnsafeMerge)
                        && matches!(self.recovery, recovery::Recovery::Idle),
                    |d| {
                        d.child(
                            row()
                                .flex_wrap()
                                .when(*error == Issue::Different, |r| {
                                    r.child(Action::Merge.button(owner, cx))
                                })
                                .child(Action::Reopen.button(owner, cx)),
                        )
                    },
                )
                .child(self.recovery.panel(owner, target, cx)),
            Resolution::Ready(plan) => {
                let (side, explanation) = if plan.edited() {
                    ("Merged text", "Keep all three originals and the reviewed result privately. Add this text to Git and stage only this file. No overwrite or commit.")
                } else {
                    (if plan.ours() { "Matches Ours" } else { "Matches Theirs" },
                     "Back up all three versions and resolve only this index entry. No file edit or commit.")
                };
                let proof = format!(
                    "Git blob   {}\nSHA-256   {}\nHEAD   {}",
                    plan.blob(),
                    plan.sha256(),
                    plan.head()
                );
                let summary = format!(
                    "{side}   ·   {} bytes   ·   {} @ {}",
                    plan.text().len(),
                    plan.branch(),
                    short(plan.head())
                );
                panel
                    .p_2()
                    .bg(rgb(0x182d47))
                    .rounded_sm()
                    .child(
                        div()
                            .id("resolve-details")
                            .tooltip(crate::app::perf::tip(proof))
                            .child(summary),
                    )
                    .child(
                        row()
                            .flex_wrap()
                            .child(Action::Confirm(plan.clone()).button(owner, cx))
                            .child(Action::Cancel(plan.clone()).button(owner, cx)),
                    )
                    .child(label(explanation))
                    .child(
                        div()
                            .id("resolve-document")
                            .bg(rgb(0x101d2d))
                            .rounded_sm()
                            .p_1()
                            .h(px(88.))
                            .min_w_0()
                            .overflow_scroll()
                            .child(
                                div()
                                    .font_family(crate::widgets::theme::MONO)
                                    .whitespace_nowrap()
                                    .child(plan.text().to_owned()),
                            ),
                    )
            }
        }
    }
}

pub(super) fn fixture(root: &std::path::Path) -> bool {
    cfg!(debug_assertions)
        && std::env::var("MAGS_CHECK_INPUT").as_deref() == Ok("conflict-review")
        && std::env::var("MAGS_DISABLE_STREAM").as_deref() == Ok("1")
        && matches!(
            std::env::var("MAGS_CONFLICT_RESOLVE").as_deref(),
            Ok("ours" | "theirs" | "stale" | "reopen" | "merge")
        )
        && [
            ".mags-disposable",
            ".git/mags-conflict-fixture",
            ".git/mags-resolve-fixture",
        ]
        .iter()
        .all(|p| root.join(p).symlink_metadata().is_ok_and(|m| m.is_file()))
        && !root.join("ProjectSettings").exists()
}

enum Outcome {
    Reopened(Box<RepositoryStatus>, usize),
    Preview(Arc<Review>),
    Staged(Staged),
}

impl StudioApp {
    fn run_resolution(
        &mut self,
        owner: &Arc<()>,
        action: Action,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.tab != Tab::Workspace
            || !self.workspace_ui.browsing_repository()
            || !w.is_window_active()
            || self.editor.windows.main != Some(w.window_handle())
            || !self.editor_unobstructed()
            || self.editor.legacy
        {
            return;
        }
        let Some(root) = self.output_root() else {
            return;
        };
        let lab = self.editor.lab.is_some();
        if lab && (self.backend.studio().is_some() || self.editor.connected || !fixture(&root)) {
            return;
        }
        w.focus(&self.pane_focus(w), cx);
        let e = &mut self.editor;
        let b = &mut e.repo_browser;
        if e.capture
            || e.drag.is_some()
            || b.view != 2
            || b.archive.is_some()
            || !matches!(b.save, save_point::Save::Idle)
            || b.transfer_busy()
            || b.staging.is_some()
            || !matches!(b.compare.recovery, recovery::Recovery::Idle)
            || e.link.as_ref().is_none_or(|v| v.root != root)
            || !matches!(&b.compare.result,Some(Ok(c)) if Arc::ptr_eq(owner,&c.ticket) && c.companion.is_none())
        {
            return;
        }
        let confirming = match (&b.compare.resolution, &action) {
            (Resolution::Idle, Action::Review) => false,
            (Resolution::Denied(Issue::Different), Action::Merge) => false,
            (
                Resolution::Denied(Issue::Stale | Issue::Different | Issue::UnsafeMerge),
                Action::Reopen,
            ) => false,
            (Resolution::Ready(active), Action::Cancel(shown)) if Arc::ptr_eq(active, shown) => {
                b.compare.resolution = Resolution::Idle;
                cx.notify();
                return;
            }
            (Resolution::Ready(active), Action::Confirm(shown)) if Arc::ptr_eq(active, shown) => {
                true
            }
            _ => return,
        };
        if e.repo_pending || e.repo_checked.is_none() {
            return;
        }
        let Some(repo) = e.repo.as_ref() else { return };
        let Some(details) = repo.details.as_ref() else {
            return;
        };
        let Some(items) = details.conflicts.as_ref() else {
            return;
        };
        let Some(target) = items.get(b.index).cloned() else {
            return;
        };
        if details.interrupted.is_some()
            || repo.detached
            || repo.branch.is_none()
            || repo.head.is_none()
        {
            b.compare.resolution = Resolution::Denied(if details.interrupted.is_some() {
                Issue::Pending
            } else {
                Issue::Unsupported
            });
            cx.notify();
            return;
        }
        let branch = repo.branch.clone().unwrap();
        let head = repo.head.clone().unwrap();
        let ticket = Arc::new(());
        let session = e.keys.clone();
        let source = owner.clone();
        let reopening = matches!(action, Action::Reopen);
        // Take the same inspection slot as the periodic Workspace check.
        // Keep that poll from racing the fresh branch and row selection.
        if reopening {
            e.repo_pending = true;
        }
        b.compare.resolution = if confirming {
            b.staging = Some(ticket.clone());
            Resolution::Saving
        } else {
            Resolution::Checking(ticket.clone())
        };
        cx.notify();
        cx.spawn(async move |this,cx|{
            let here=root.clone();
            let outcome=cx.background_executor().spawn(async move {
                if lab && !fixture(&here){return Err(Issue::Unsupported)}
                match action {
                    Action::Reopen=>stage::reopen(&here,&branch,&head,target.exact_path().ok_or(Issue::Unsupported)?)
                        .map(|(repo,index)|Outcome::Reopened(Box::new(repo),index)),
                    Action::Review=>stage::review(&here,&branch,&head,&target)
                        .map(|p|Outcome::Preview(Arc::new(p))),
                    Action::Merge=>stage::review_merge(&here,&branch,&head,&target)
                        .map(|p|Outcome::Preview(Arc::new(p))),
                    Action::Confirm(plan) if plan.branch()==branch && plan.head()==head && target.exact_path()==Some(plan.path())=>
                        plan.stage(&here).map(Outcome::Staged),
                    _=>Err(Issue::Stale),
                }
            }).await;
            let _=this.update(cx,|s,cx|{
                if !Arc::ptr_eq(&s.editor.keys,&session) || s.output_root().as_ref()!=Some(&root){return}
                let current=s.tab==Tab::Workspace && s.workspace_ui.browsing_repository();
                let e=&mut s.editor;
                let b=&mut e.repo_browser;
                if reopening {e.repo_pending=false;cx.notify();}
                if confirming {
                    if !b.staging.as_ref().is_some_and(|t|Arc::ptr_eq(t,&ticket)) {return}
                    b.staging=None;
                    if let Ok(Outcome::Staged(saved))=outcome {
                        b.staged=Some(saved);
                        b.invalidate();
                        e.repo_checked=None;
                        e.repo_browsed=false;
                        cx.notify();
                        return;
                    }
                    if matches!(outcome,Err(Issue::Pending)) {
                        e.repo_checked=None;
                        e.repo_browsed=false;
                    }
                    cx.notify();
                }
                if !matches!(&b.compare.result,Some(Ok(c)) if Arc::ptr_eq(&source,&c.ticket)){return}
                if !confirming && !matches!(&b.compare.resolution,Resolution::Checking(t) if Arc::ptr_eq(&ticket,t)){return}
                if let Ok(Outcome::Reopened(repo,index))=outcome {
                    b.invalidate();
                    if current && b.archive.is_none() && b.view==2 {
                        e.repo=Some(*repo);
                        e.repo_browsed=true;
                        e.repo_checked=Some(Instant::now());
                        b.select(2,index);
                        // Re-compare only. An old Review can never be attached
                        // to the newly discovered stages or used to stage them.
                        s.compare_git_versions(cx);
                    } else {
                        e.repo_checked=None;
                    }
                    cx.notify();
                    return;
                }
                b.compare.resolution=match outcome {
                    Ok(Outcome::Preview(plan)) if current=>Resolution::Ready(plan),
                    Err(error)=>Resolution::Denied(error),
                    _=>Resolution::Idle,
                };
                cx.notify();
            });
        }).detach();
    }
}
