//! Only an explicit confirmation writes private copies of the reviewed
//! index blobs. Recovery does not resolve, stage or replace any game file.
use super::*;
use studio_core::gitops::inspection::recovery::{self, Failure, Plan, Receipt};

#[derive(Default)]
pub(super) enum Recovery {
    #[default]
    Idle,
    Pending(Arc<()>, &'static str),
    Review(Arc<Plan>),
    Saved(Arc<Receipt>, bool),
    Failed(Failure),
}

#[derive(Clone)]
enum Action {
    Review(bool),
    Inspect(Arc<Receipt>),
    Cancel(Arc<Plan>),
    Save(Arc<Plan>),
    Verify(Arc<Receipt>, bool),
}

impl Action {
    fn button(self, owner: &Arc<()>, cx: &mut Context<StudioApp>) -> impl IntoElement {
        let (name, caption) = match &self {
            Self::Review(true) => ("recovery-review", "Preserve both…"),
            Self::Review(false) => ("recovery-review", "Review recovery copy"),
            Self::Inspect(_) => ("recovery-inspect", "Inspect saved versions"),
            Self::Cancel(_) => ("recovery-cancel", "Cancel"),
            Self::Save(_) => ("recovery-save", "Save private copies"),
            Self::Verify(_, false) => ("recovery-verify", "Verify again"),
            Self::Verify(_, true) => ("recovery-reveal", "Show manifest"),
        };
        let source = owner.clone();
        let key_owner = owner.clone();
        let key_action = self.clone();
        let primary = matches!(self, Self::Save(_));
        let button = div()
            .id(name)
            .tab_index(0)
            .rounded_sm()
            .focus(|d| d.border_1().border_color(rgb(0xaad0ff)))
            .px_2()
            .py_1()
            .cursor_pointer()
            .bg(rgb(if primary { 0x2858c9 } else { 0x26364c }))
            .hover(|d| d.bg(rgb(0x415c93)))
            .child(caption)
            .on_key_down(cx.listener(move |app, ev: &KeyDownEvent, w, cx| {
                if ev.keystroke.modifiers != Default::default() {
                    return;
                }
                let action = match (ev.keystroke.key.as_str(), &key_action) {
                    ("enter", action) => action.clone(),
                    ("escape", Self::Save(plan) | Self::Cancel(plan)) => Self::Cancel(plan.clone()),
                    _ => return,
                };
                cx.stop_propagation();
                if !ev.is_held && !ev.prefer_character_input && w.is_window_active() {
                    w.focus(&app.pane_focus(w), cx);
                    app.run_recovery(action, &key_owner, cx);
                }
            }))
            .on_click(cx.listener(move |app, _, w, cx| {
                if w.is_window_active() {
                    w.focus(&app.pane_focus(w), cx);
                    app.run_recovery(self.clone(), &source, cx);
                }
            }));
        measure(name, button, cx)
    }
}

impl Recovery {
    pub(super) fn busy(&self) -> bool {
        matches!(self, Self::Pending(..))
    }
    #[cfg(debug_assertions)]
    pub(super) fn sample(&self) -> (&'static str, usize, Option<&str>) {
        match self {
            Self::Idle => ("idle", 0, None),
            Self::Pending(..) => ("busy", 0, None),
            Self::Review(plan) => ("review", plan.count(), None),
            Self::Saved(receipt, again) => (
                if *again { "rechecked" } else { "saved" },
                receipt.count(),
                Some(receipt.sha256()),
            ),
            Self::Failed(Failure::Changed) => ("stale", 0, None),
            Self::Failed(_) => ("failed", 0, None),
        }
    }
    pub(super) fn panel(
        &self,
        owner: &Arc<()>,
        target: &Conflict,
        cx: &mut Context<StudioApp>,
    ) -> Div {
        let panel = col().gap_1().flex_none();
        if !cfg!(unix) {
            return panel.child(label(
                "Private recovery copies are unavailable on this platform.",
            ));
        }
        match self {
            Self::Idle => panel.child(
                row().child(
                    Action::Review(target.local.is_some() && target.incoming.is_some())
                        .button(owner, cx),
                ),
            ),
            Self::Pending(_, what) => panel.child(label(*what)),
            Self::Failed(err) => panel.child(label(err.to_string()).text_color(rgb(0xffbe75))),
            Self::Review(plan) => {
                let asset = plan.present(false);
                let meta = plan.present(true);
                panel.rounded_sm().bg(rgb(0x172736)).p_2()
                    .child(label(format!("{} versions   ·   {} bytes   ·   Private folder in .git",plan.count(),plan.bytes())))
                    .when(!asset.is_empty(),|d|d.child(label(format!("Asset   ·   {}",asset.join(", ")))))
                    .when(!meta.is_empty(),|d|d.child(label(format!("Metadata   ·   {}",meta.join(", ")))))
                    .child(label("Keep Git versions outside Assets. LFS pointers stay pointers. This leaves the conflict open."))
                    .child(row().flex_wrap()
                        .child(Action::Save(plan.clone()).button(owner,cx))
                        .child(Action::Cancel(plan.clone()).button(owner,cx)))
            }
            Self::Saved(receipt, again) => {
                let status = if *again {
                    "Last checked"
                } else {
                    "Verified at save"
                };
                panel
                    .rounded_sm()
                    .bg(rgb(0x152f2b))
                    .p_2()
                    .child(label(format!(
                        "{status} {} copies   ·   No resolution applied",
                        receipt.count()
                    )))
                    .child(
                        div()
                            .id("recovery-manifest")
                            .tooltip(crate::app::perf::tip(receipt.sha256().to_owned()))
                            .child(format!("Manifest SHA-256   {}…", &receipt.sha256()[..20])),
                    )
                    .child(
                        row()
                            .flex_wrap()
                            .child(Action::Inspect(receipt.clone()).button(owner, cx))
                            .child(Action::Verify(receipt.clone(), false).button(owner, cx))
                            .child(Action::Verify(receipt.clone(), true).button(owner, cx)),
                    )
            }
        }
    }
}

impl StudioApp {
    fn run_recovery(&mut self, action: Action, owner: &Arc<()>, cx: &mut Context<Self>) {
        let Some(root) = self.output_root() else {
            return;
        };
        if !self.editor_unobstructed() || !self.workspace_ui.browsing_repository() {
            return;
        }
        let e = &mut self.editor;
        let b = &mut e.repo_browser;
        if self.tab != Tab::Workspace
            || b.archive.is_some()
            || b.staging.is_some()
            || !matches!(
                b.compare.resolution,
                super::resolve::Resolution::Idle | super::resolve::Resolution::Denied(_)
            )
            || e.capture
            || !matches!(b.save, save_point::Save::Idle)
            || b.transfer_busy()
            || e.drag.is_some()
            || e.repo_pending
            || e.repo_checked.is_none()
            || e.link.as_ref().is_none_or(|l| l.root != root)
            || b.view != 2
            || b.compare.loading.is_some()
            || !matches!(&b.compare.result, Some(Ok(c)) if Arc::ptr_eq(&c.ticket,owner))
        {
            return;
        }
        let Some(repo) = e.repo.as_ref() else { return };
        let Some(items) = repo.details.as_ref().and_then(|d| d.conflicts.as_ref()) else {
            return;
        };
        let Some(target) = items.get(b.index).cloned() else {
            return;
        };
        let status = match (&b.compare.recovery, &action) {
            (Recovery::Idle, Action::Review(_)) => "Checking the selected Git versions…",
            (Recovery::Saved(live, _), Action::Inspect(shown)) if Arc::ptr_eq(live, shown) => {
                self.inspect_saved_backup(shown.clone(), cx);
                return;
            }
            (Recovery::Review(live), Action::Cancel(shown)) if Arc::ptr_eq(live, shown) => {
                b.compare.recovery = Recovery::Idle;
                cx.notify();
                return;
            }
            (Recovery::Review(live), Action::Save(shown)) if Arc::ptr_eq(live, shown) => {
                "Saving and verifying private copies…"
            }
            (Recovery::Saved(live, _), Action::Verify(shown, _)) if Arc::ptr_eq(live, shown) => {
                "Verifying saved versions…"
            }
            _ => return,
        };
        let branch = repo.branch.clone();
        let head = repo.head.clone();
        let paired = target.companion_index(items).map(|i| items[i].clone());
        let ticket = Arc::new(());
        b.compare.recovery = Recovery::Pending(ticket.clone(), status);
        let fixture = e.lab.is_some();
        cx.notify();
        cx.spawn(async move |this, cx| {
            let here = root.clone();
            let result = cx
                .background_executor()
                .spawn(async move {
                    if fixture
                        && (!here.join(".mags-disposable").is_file()
                            || !here.join(".git/mags-conflict-fixture").is_file()
                            || here.join("ProjectSettings").exists())
                    {
                        return Err(Failure::Unsupported);
                    }
                    let (next, reveal) = match action {
                        Action::Review(_) => {
                            let p = recovery::prepare(
                                &here,
                                branch.as_deref(),
                                head.as_deref(),
                                &target,
                                paired.as_ref(),
                            )?;
                            (Recovery::Review(Arc::new(p)), None)
                        }
                        Action::Save(plan) => {
                            (Recovery::Saved(Arc::new(plan.export()?), false), None)
                        }
                        Action::Verify(saved, reveal) => {
                            let manifest = saved.verify()?;
                            (
                                Recovery::Saved(saved, true),
                                (reveal && !fixture).then_some(manifest),
                            )
                        }
                        Action::Cancel(_) | Action::Inspect(_) => return Err(Failure::Changed),
                    };
                    Ok((next, reveal))
                })
                .await;
            let _ = this.update(cx, |s, cx| {
                if s.output_root().as_ref() != Some(&root) {
                    return;
                }
                let state = &mut s.editor.repo_browser.compare.recovery;
                if !matches!(state,Recovery::Pending(active,_) if Arc::ptr_eq(active,&ticket)) {
                    return;
                }
                match result {
                    Ok((next, reveal)) => {
                        *state = next;
                        if let Some(path) = reveal.filter(|_| s.tab == Tab::Workspace) {
                            cx.reveal_path(&path);
                        }
                    }
                    Err(err) => *state = Recovery::Failed(err),
                }
                cx.notify();
            });
        })
        .detach();
    }
}
