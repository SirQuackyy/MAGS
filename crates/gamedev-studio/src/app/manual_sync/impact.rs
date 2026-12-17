//! An explicit, local-only review of what the active folder can tell us.
//! The adapter is not invoked until confirmation and a separate recheck.
use super::*;
use crate::app::{workspace::sections::Section, Tab};
use std::sync::Weak;
use studio_core::{
    engine::Studio,
    gitops::inspection::{SyncBlock, SyncImpact},
};

#[path = "impact/pages.rs"]
pub(super) mod pages;
#[path = "impact/panel.rs"]
pub(super) mod panel;
type Branch = (Option<String>, Option<String>, bool);

pub(super) fn explanation(issue: SyncBlock) -> &'static str {
    match issue {
        SyncBlock::Binding => "The local pairing file is unreadable, linked or too large. Verify the folder binding before syncing.",
        SyncBlock::Busy => "The Git index is locked. Finish the other Git operation, then review again.",
        SyncBlock::Unresolved => "Finish the pending Git operation or resolve unreadable or conflicted files before syncing.",
        SyncBlock::UnsafeFile => "A changed path is linked, unsupported or unreadable. Check files in Git before syncing.",
        SyncBlock::Limit => "Sync review covers up to 4,096 changed files, 64 MiB per working file and 256 MiB total. Review large changes in Git first.",
        SyncBlock::Unknown => "MAGS could not verify this folder or its Git status. Check the local checkout before syncing.",
        SyncBlock::Changed => "The folder, pairing, branch, Git status or session changed. Review the latest state before syncing.",
        SyncBlock::Expired => "This review expired. Check the folder again before syncing.",
    }
}

pub(in crate::app::settings) struct Review {
    ticket: Arc<Ticket>,
    // None while the read-only scan is running. No confirmation until a
    // successful scan and the same project instance are both available.
    result: Option<Result<Arc<SyncImpact>, SyncBlock>>,
    page: usize,
}

struct Ticket<T = Studio> {
    owner: Weak<T>,
    tab: Tab,
    scope: Scope,
    gate: Gate,
    branch: Option<Branch>,
}

fn surface(tab: Tab, section: Section) -> bool {
    matches!(tab, Tab::Settings | Tab::Setup) || (tab == Tab::Workspace && section == Section::Sync)
}

fn same_checkout(expected: Option<&Branch>, plan: &SyncImpact) -> bool {
    expected.is_none_or(|(branch, head, detached)| {
        plan.changes().is_some()
            && plan.branch() == branch.as_deref()
            && &plan.head() == head
            && *detached == plan.branch().is_none()
    })
}

impl<T> Ticket<T> {
    fn matches(
        &self,
        owner: &Arc<T>,
        tab: Tab,
        section: Section,
        gate: Option<&Gate>,
        branch: Option<&Branch>,
        view: &Connection,
    ) -> bool {
        self.owner.ptr_eq(&Arc::downgrade(owner))
            && surface(tab, section)
            && self.tab == tab
            && gate == Some(&self.gate)
            && self.branch.as_ref() == branch
            && self.scope.matches(view)
            && !view.manual.pending()
            && view.pending_pair.is_none()
            && view.checkpoint.rejected.is_none()
    }
}

impl Attempt {
    pub(in crate::app::settings) async fn recheck_files(
        &mut self,
        plan: Arc<SyncImpact>,
        root: &std::path::Path,
    ) -> bool {
        let path = root.to_path_buf();
        let result = tokio::task::spawn_blocking(move || plan.recheck(&path))
            .await
            .unwrap_or(Err(SyncBlock::Unknown));
        self.local_issue = result.err();
        result.is_ok()
    }
}

impl StudioApp {
    fn ticket_surface(&self, ticket: &Ticket) -> Option<Arc<Studio>> {
        let owner = ticket.owner.upgrade()?;
        (self.editor_visible()
            && self.tab == ticket.tab
            && surface(self.tab, self.workspace_ui.section)
            && self.output_root().as_ref() == Some(&owner.paths.root)
            && retry_session(&owner, self.backend.studio()).is_some())
        .then_some(owner)
    }

    fn ticket_current(&self, ticket: &Ticket) -> Option<Arc<Studio>> {
        let owner = self.ticket_surface(ticket)?;
        let branch = self.workspace_branch_observation();
        let gate = self.manual_sync_gate();
        let matches = self
            .settings
            .connections
            .lock()
            .ok()?
            .get(&owner.paths.root)
            .is_some_and(|v| {
                v.reports_for(&owner)
                    && ticket.matches(
                        &owner,
                        self.tab,
                        self.workspace_ui.section,
                        gate.as_ref(),
                        branch.as_ref(),
                        v,
                    )
            });
        matches.then_some(owner)
    }

    pub(in crate::app::settings) fn retire_sync_review(&mut self) {
        if self
            .settings
            .sync_review
            .as_ref()
            .is_some_and(|r| self.ticket_surface(&r.ticket).is_none())
        {
            self.settings.sync_review = None;
        }
    }

    pub(in crate::app::settings) fn review_sync(
        &mut self,
        owner: &Arc<Studio>,
        tab: Tab,
        scope: &Scope,
        cx: &mut Context<Self>,
    ) {
        let Some(gate) = self.manual_sync_gate() else {
            return;
        };
        if self.settings.sync_review.is_some() || !self.editor_unobstructed() {
            return;
        }
        let ticket = Arc::new(Ticket {
            owner: Arc::downgrade(owner),
            tab,
            scope: scope.clone(),
            gate,
            branch: self.workspace_branch_observation(),
        });
        if self.ticket_current(&ticket).is_none() {
            return;
        }
        self.settings.sync_review = Some(Review {
            ticket: ticket.clone(),
            result: None,
            page: 0,
        });
        let path = owner.paths.root.clone();
        cx.notify();
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { SyncImpact::inspect(&path).map(Arc::new) })
                .await;
            let _ = this.update(cx, |app, cx| {
                if app.ticket_surface(&ticket).is_none() {
                    return;
                }
                if let Some(current) = app
                    .settings
                    .sync_review
                    .as_mut()
                    .filter(|r| Arc::ptr_eq(&r.ticket, &ticket))
                {
                    current.result = Some(result);
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn review_owner(&self, ticket: &Ticket, plan: &SyncImpact) -> Result<Arc<Studio>, SyncBlock> {
        if plan.expired() {
            return Err(SyncBlock::Expired);
        }
        if !same_checkout(ticket.branch.as_ref(), plan) {
            return Err(SyncBlock::Changed);
        }
        self.ticket_current(ticket).ok_or(SyncBlock::Changed)
    }

    fn confirm_sync(
        &mut self,
        ticket: &Arc<Ticket>,
        plan: &Arc<SyncImpact>,
        painted: usize,
        cx: &mut Context<Self>,
    ) {
        if !self.editor_unobstructed()
            || !self.settings.sync_review.as_ref().is_some_and(|r| {
                r.page == painted
                    && Arc::ptr_eq(&r.ticket, ticket)
                    && matches!(&r.result,Some(Ok(current)) if Arc::ptr_eq(current,plan))
            })
        {
            return;
        }
        cx.notify();
        let Ok(owner) = self.review_owner(ticket, plan) else {
            return;
        };
        // Consume this review before calling any adapter code. Its original
        // connection generation is checked again under the reservation lock.
        self.settings.sync_review = None;
        let mut scope = ticket.scope.clone();
        scope.review = Some(plan.clone());
        self.start_checked_session(
            &owner.paths.root,
            "sync",
            None,
            false,
            None,
            None,
            Some(&scope),
        );
    }
}

#[cfg(test)]
#[path = "impact/tests.rs"]
mod tests;
