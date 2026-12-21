//! Local Tier 1 and Tier 2 controls. Re-read the exact painted evidence
//! before dispatch. The engine remains authoritative for policy and bytes.
use super::*;
use std::{collections::BTreeSet, sync::Weak};
use studio_core::{blueprint::FeatureBlueprint, engine::Studio};

#[derive(Default)]
pub(super) struct State {
    plan: Option<Arc<Plan>>,
    palette: Option<Arc<Batch>>,
    plans_in_flight: std::collections::BTreeMap<String, Weak<()>>,
    reviews_in_flight: std::collections::BTreeMap<i64, Weak<()>>,
}

/// Distinct instances can share a path, review IDs and even identical bytes.
pub(super) struct Owner<T = Studio> {
    studio: Weak<T>,
    visit: Weak<()>,
    tab: Tab,
}

impl<T> Owner<T> {
    fn new(studio: &Arc<T>, visit: &Arc<()>, tab: Tab) -> Self {
        Self {
            studio: Arc::downgrade(studio),
            visit: Arc::downgrade(visit),
            tab,
        }
    }

    fn matches(&self, current: &Arc<T>, slot: Option<&Arc<T>>, visit: &Arc<()>, tab: Tab) -> bool {
        self.tab == tab
            && self.visit.ptr_eq(&Arc::downgrade(visit))
            && self.studio.ptr_eq(&Arc::downgrade(current))
            && slot.is_some_and(|active| Arc::ptr_eq(current, active))
    }
}

impl Owner {
    pub(super) fn capture(s: &StudioApp) -> Option<Self> {
        let current = s.backend.studio()?;
        s.workspace_ui
            .owns_draft(&current)
            .then(|| Self::new(&current, &s.nav.workflow_controls, s.tab))
    }

    pub(super) fn resolve(&self, s: &StudioApp) -> Option<Arc<Studio>> {
        let current = s.backend.studio()?;
        (s.workspace_ui.owns_draft(&current)
            && self.matches(
                &current,
                s.backend.engines.active().as_ref(),
                &s.nav.workflow_controls,
                s.tab,
            )
            && (!s.editor_visible() || s.editor_unobstructed()))
        .then_some(current)
    }
}

pub(super) enum PlanAction {
    Approve,
    SaveAndApprove,
    Reject,
    Constraint(String),
}

struct Plan {
    owner: Owner,
    idea: String,
    bp: FeatureBlueprint,
    changes: usize,
}

impl Plan {
    fn fresh(&self, studio: &Studio) -> bool {
        studio
            .db
            .idea(&self.idea)
            .ok()
            .flatten()
            .is_some_and(|row| {
                row.id == self.idea
                    && row.gate == GateState::AwaitingApproval
                    && row.blueprint.as_ref() == Some(&self.bp)
            })
            && matches!(
                studio.db.meta_get(&format!("mags-deleted:{}", self.idea)),
                Ok(None)
            )
    }
}

pub(super) enum ItemAction {
    Accept,
    Reject,
    SendBack,
}

pub(super) fn same_row(a: &ReviewItem, b: &ReviewItem) -> bool {
    a.id == b.id
        && a.idea_id == b.idea_id
        && a.asset_id == b.asset_id
        && a.kind == b.kind
        && a.role == b.role
        && a.worktree == b.worktree
        && a.path == b.path
        && a.status == b.status
        && a.auto_report == b.auto_report
        && a.auto_pass == b.auto_pass
        && a.notes == b.notes
        && a.feedback == b.feedback
        && a.previews == b.previews
        && a.sha256 == b.sha256
        && a.destination == b.destination
        && a.revision == b.revision
        && a.created_ms == b.created_ms
}

pub(super) fn current_pending(studio: &Studio, it: &ReviewItem) -> bool {
    it.status == ReviewStatus::Pending
        && studio.db.review_revision_checkouts().is_ok_and(|held| !held.contains(&it.worktree))
        && studio
            .db
            .review_item(it.id)
            .ok()
            .flatten()
            .is_some_and(|now| same_row(it, &now))
}

struct Batch {
    key: Arc<()>,
    owner: Owner,
    // Legacy palette covers all ideas. The Review page uses its current filter.
    scope: Option<String>,
    rows: Vec<ReviewItem>,
}

pub(super) const REVISION_WAITING: &str =
    "Waiting for the revision turn to be confirmed. You can preview this submission while decisions are paused.";

pub(super) fn passing<'a>(
    items: &'a [ReviewItem],
    scope: Option<&str>,
    revising: &BTreeSet<PathBuf>,
) -> Vec<&'a ReviewItem> {
    let mut eligible: Vec<_> = items
        .iter()
        .filter(|i| {
            i.status == ReviewStatus::Pending
                && i.feedback.is_none()
                && !revising.contains(&i.worktree)
                && i.auto_pass
                && scope.is_none_or(|id| i.idea_id == id)
        })
        .collect();
    eligible.sort_unstable_by_key(|i| i.id);
    eligible
}

fn ready(
    shown: &[ReviewItem],
    now: &[ReviewItem],
    scope: Option<&str>,
    revising: &BTreeSet<PathBuf>,
) -> bool {
    let actual = passing(now, scope, revising);
    !shown.is_empty()
        && shown.len() == actual.len()
        && shown.windows(2).all(|p| p[0].id < p[1].id)
        && shown.iter().zip(actual).all(|(a, b)| same_row(a, b))
}

impl StudioApp {
    fn stale_decision(&mut self, cx: &mut Context<Self>) {
        self.backend.log(
            Level::Warn,
            "review",
            "The project, selection or review changed. Check the latest version before deciding.",
        );
        self.model.review_dirty = true;
        cx.notify();
    }

    pub(super) fn bind_plan(
        &mut self,
        idea: &str,
        bp: &FeatureBlueprint,
        awaiting: bool,
        cx: &mut Context<Self>,
    ) {
        if self
            .decisions
            .plan
            .as_ref()
            .is_some_and(|p| !awaiting || p.idea != idea || &p.bp != bp)
        {
            self.constraints.update(cx, |f, _| f.take());
        }
        self.decisions.plan = None;
        if awaiting {
            self.decisions.plan = Owner::capture(self).map(|owner| {
                Arc::new(Plan {
                    owner,
                    idea: idea.into(),
                    bp: bp.clone(),
                    changes: self.uncommitted,
                })
            });
        }
    }

    pub(super) fn plan_click(
        &self,
        action: PlanAction,
        cx: &Context<Self>,
    ) -> impl Fn(&gpui::ClickEvent, &mut Window, &mut gpui::App) + 'static + use<> {
        let plan = self.decisions.plan.clone();
        self.workflow_click(cx, move |s, _, cx| {
            if let Some(plan) = &plan {
                s.dispatch_plan(plan, &action, cx)
            }
        })
    }

    pub(super) fn submit_constraint(
        &mut self,
        input: &Entity<TextInput>,
        text: &str,
        cx: &mut Context<Self>,
    ) {
        if !text.is_empty() && input == &self.constraints && input.read(cx).text.trim() == text {
            if let Some(plan) = self.decisions.plan.clone() {
                self.dispatch_plan(&plan, &PlanAction::Constraint(text.into()), cx);
            }
        }
    }

    fn dispatch_plan(&mut self, plan: &Arc<Plan>, action: &PlanAction, cx: &mut Context<Self>) {
        let Some(studio) = plan.owner.resolve(self) else {
            return self.stale_decision(cx);
        };
        let current = self.model.ideas.get(&plan.idea);
        if self.tab != Tab::Blueprint
            || self
                .decisions
                .plans_in_flight
                .get(&plan.idea)
                .and_then(Weak::upgrade)
                .is_some()
            || self.model.selected_idea.as_ref() != Some(&plan.idea)
            || !current.is_some_and(|v| {
                !v.quick
                    && !v.cancelled
                    && v.gate == Some(GateState::AwaitingApproval)
                    && v.blueprint.as_ref() == Some(&plan.bp)
            })
            || !plan.fresh(&studio)
            || (matches!(action, PlanAction::SaveAndApprove)
                && (plan.changes == 0 || plan.changes != self.uncommitted))
        {
            return self.stale_decision(cx);
        }
        self.decisions.plan = None;
        self.nav.workflow_controls = Arc::new(());
        let decision = match action {
            PlanAction::SaveAndApprove => {
                self.review_plan_save(&studio, plan.idea.clone(), plan.bp.clone(), cx);
                return;
            }
            PlanAction::Approve => GateDecision::Approve,
            PlanAction::Reject => GateDecision::Reject {
                reason: self.feedback.update(cx, |f, _| f.take()),
            },
            PlanAction::Constraint(text) => {
                self.constraints.update(cx, |f, _| f.take());
                GateDecision::EditConstraints {
                    constraints: vec![text.clone()],
                }
            }
        };
        let plan = plan.clone();
        let in_flight = Arc::new(());
        self.decisions
            .plans_in_flight
            .retain(|_, target| target.strong_count() != 0);
        self.decisions
            .plans_in_flight
            .insert(plan.idea.clone(), Arc::downgrade(&in_flight));
        self.backend.spawn("gate", async move {
            let _in_flight = in_flight;
            anyhow::ensure!(
                plan.fresh(&studio),
                "Blueprint changed. Review its current revision."
            );
            studio.decide_gate(plan.idea.clone(), decision).await
        });
        cx.notify();
    }

    pub(super) fn review_click(
        &self,
        shown: &ReviewItem,
        action: ItemAction,
        cx: &Context<Self>,
    ) -> impl Fn(&gpui::ClickEvent, &mut Window, &mut gpui::App) + 'static + use<> {
        let shown = shown.clone();
        self.workflow_click(cx, move |s, studio, cx| {
            if s.tab != Tab::Review
                || s.selected_review != Some(shown.id)
                || !s.review.iter().any(|item| same_row(&shown, item))
                || s.decisions
                    .reviews_in_flight
                    .get(&shown.id)
                    .and_then(Weak::upgrade)
                    .is_some()
                || !current_pending(&studio, &shown)
            {
                return s.stale_decision(cx);
            }
            let decision = match action {
                ItemAction::Accept => ReviewDecision::Accept,
                ItemAction::Reject => {
                    let reason = s.feedback.update(cx, |f, _| f.take());
                    ReviewDecision::Reject {
                        reason: if reason.is_empty() {
                            "rejected".into()
                        } else {
                            reason
                        },
                    }
                }
                ItemAction::SendBack => {
                    if s.feedback.read(cx).text.trim().is_empty() {
                        s.backend
                            .log(Level::Warn, "review", "Write feedback for the agent first.");
                        return;
                    }
                    ReviewDecision::SendBack {
                        feedback: s.feedback.update(cx, |f, _| f.take()),
                    }
                }
            };
            s.queue_review(studio, shown.clone(), decision);
            s.retire_selection(cx);
        })
    }

    fn retire_selection(&mut self, cx: &mut Context<Self>) {
        self.nav.workflow_controls = Arc::new(());
        self.preview.update(cx, |p, cx| p.clear(cx));
        self.decisions
            .reviews_in_flight
            .retain(|_, target| target.strong_count() != 0);
        self.selected_review = None;
        cx.notify();
    }

    fn queue_review(&mut self, studio: Arc<Studio>, it: ReviewItem, decision: ReviewDecision) {
        let in_flight = Arc::new(());
        self.decisions
            .reviews_in_flight
            .insert(it.id, Arc::downgrade(&in_flight));
        self.backend.spawn("review", async move {
            let _in_flight = in_flight;
            anyhow::ensure!(
                current_pending(&studio, &it),
                "Review changed. Check the current revision."
            );
            studio.review_decision(it.id, decision).await
        });
    }

    fn passing_batch(&self, scope: Option<String>) -> Option<Arc<Batch>> {
        let rows = passing(&self.review, scope.as_deref(), &self.revising_checkouts)
            .into_iter()
            .cloned()
            .collect::<Vec<_>>();
        if rows.is_empty() {
            return None;
        }
        Some(Arc::new(Batch {
            key: Arc::new(()),
            owner: Owner::capture(self)?,
            scope,
            rows,
        }))
    }

    pub(super) fn passing_click(
        &self,
        cx: &Context<Self>,
    ) -> impl Fn(&gpui::ClickEvent, &mut Window, &mut gpui::App) + 'static + use<> {
        let batch = self.passing_batch(self.model.selected_idea.clone());
        self.workflow_click(cx, move |s, _, cx| {
            if let Some(batch) = &batch {
                if s.tab != Tab::Review || s.model.selected_idea != batch.scope {
                    return s.stale_decision(cx);
                }
                s.dispatch_batch(batch, cx)
            }
        })
    }

    pub(super) fn bind_palette_batch(&mut self) {
        self.decisions.palette = if self.palette_open && !self.editor_visible() {
            self.passing_batch(None)
        } else {
            None
        };
    }

    pub(super) fn palette_batch_token(&self) -> Option<Weak<()>> {
        self.decisions
            .palette
            .as_ref()
            .map(|b| Arc::downgrade(&b.key))
    }

    pub(super) fn accept_palette_batch(&mut self, cx: &mut Context<Self>) {
        if self.editor_visible() {
            return;
        }
        if let Some(batch) = self.decisions.palette.take() {
            self.dispatch_batch(&batch, cx);
        }
    }

    fn dispatch_batch(&mut self, batch: &Batch, cx: &mut Context<Self>) {
        let Some(studio) = batch.owner.resolve(self) else {
            return self.stale_decision(cx);
        };
        let scope = batch.scope.as_deref();
        let Ok(revising) = studio.db.review_revision_checkouts() else {
            return self.stale_decision(cx);
        };
        if batch.rows.iter().any(|r| {
            self.decisions
                .reviews_in_flight
                .get(&r.id)
                .and_then(Weak::upgrade)
                .is_some()
        }) || !ready(&batch.rows, &self.review, scope, &revising)
            || !studio
                .db
                .review_items(Some(ReviewStatus::Pending))
                .is_ok_and(|rows| ready(&batch.rows, &rows, scope, &revising))
        {
            return self.stale_decision(cx);
        }
        // Desktop queues are shown newest first.
        for shown in batch.rows.iter().rev() {
            self.queue_review(studio.clone(), shown.clone(), ReviewDecision::Accept);
        }
        self.retire_selection(cx);
    }
}

#[cfg(test)]
mod tests;
