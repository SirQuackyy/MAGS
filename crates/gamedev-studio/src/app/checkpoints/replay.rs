//! Read the actual active review without invoking a mutation. The native
//! replay intentionally presents two Studios with overlapping checkpoint IDs.
use super::*;
use anyhow::{ensure, Result};
use serde_json::{json, Value};

pub(in crate::app) fn enabled() -> bool {
    std::env::var("MAGS_CHECK_INPUT").as_deref() == Ok("thread-switch")
        && std::env::var("MAGS_THREAD_RESTORE").as_deref() == Ok("1")
        && std::env::var("MAGS_DISABLE_STREAM").as_deref() == Ok("1")
}

pub(super) fn measure(
    name: &'static str,
    view: Stateful<Div>,
    cx: &Context<StudioApp>,
) -> Stateful<Div> {
    let weak = cx.weak_entity();
    view.relative().child(
        gpui::canvas(
            |_, _, _| {},
            move |bounds, _, w, cx| {
                if bounds.size.width > px(5.)
                    && bounds.size.height > px(5.)
                    && w.content_mask().bounds.contains(&bounds.center())
                {
                    if let Some(app) = weak.upgrade() {
                        app.read(cx)
                            .editor
                            .lab_targets
                            .borrow_mut()
                            .insert(name, bounds);
                    }
                }
            },
        )
        .absolute()
        .top_0()
        .left_0()
        .size_full(),
    )
}

pub(in crate::app) struct Ticket(Arc<Source>, Arc<Review>, std::sync::Weak<()>);

pub(in crate::app) fn filters() -> bool {
    enabled() && std::env::var("MAGS_RESTORE_FILTER").as_deref() == Ok("1")
}

pub(in crate::app) fn check_filter(
    app: &StudioApp,
    ticket: &Ticket,
    removed: bool,
) -> Result<bool> {
    let State::Ready(source, plan, view) = &app.checkpoint_review else {
        anyhow::bail!("No checkpoint review after filter click")
    };
    let controls = app.editor.lab_targets.borrow();
    ensure!(
        filters()
            && ticket
                .2
                .upgrade()
                .is_some_and(|v| Arc::ptr_eq(&v, &app.nav.workflow_controls)),
        "Checkpoint visit changed"
    );
    ensure!(
        Arc::ptr_eq(&ticket.0, source)
            && Arc::ptr_eq(&ticket.1, plan)
            && source.current(app).is_some(),
        "Checkpoint source or plan changed"
    );
    ensure!(
        view.page == 0 && !view.loss_first,
        "Filter changed page or order"
    );
    let order: Vec<_> = view
        .ordered(&plan.changes)
        .into_iter()
        .map(|(i, _)| i)
        .collect();
    if removed {
        ensure!(
            view.scope == Scope::Removed && order == [1],
            "Removal filter did not select the exact file"
        );
        ensure!(
            !controls.contains_key("restore-confirm"),
            "Filtered review exposed confirmation"
        );
    } else {
        ensure!(
            view.scope == Scope::All && order == [0, 1],
            "Return did not restore file order"
        );
        ensure!(
            !controls.contains_key("restore-all"),
            "Return left a stale control"
        );
    }
    Ok(controls.contains_key(if removed {
        "restore-all"
    } else {
        "restore-cancel"
    }))
}

pub(in crate::app) fn idle(app: &StudioApp) -> bool {
    enabled() && app.tab == Tab::Checkpoints && matches!(&app.checkpoint_review, State::Idle)
}

pub(in crate::app) fn observe(
    app: &StudioApp,
    owner: &Arc<Studio>,
    old: Option<&Ticket>,
) -> Result<Option<(Ticket, Value)>> {
    ensure!(enabled() && app.tab == Tab::Checkpoints && app.checkpoints.len() == 1);
    let (source, plan) = match &app.checkpoint_review {
        State::Reading(_) => return Ok(None),
        State::Ready(
            s,
            p,
            Files {
                page: 0,
                loss_first: false,
                scope: super::files::Scope::All,
            },
        ) => (s, p),
        State::Notice(_, reason, _) => anyhow::bail!("Restore preview unavailable: {reason}"),
        _ => anyhow::bail!("Restore preview did not open"),
    };
    ensure!(
        source.current(app).is_some_and(|s| Arc::ptr_eq(&s, owner))
            && plan.blocked.is_none()
            && plan.id == 1
            && plan.step == 1
            && plan.task == "light"
            && plan.reset == ["light", "qa"]
            && !plan.reverts_thread
            && plan.retained.is_none()
            && plan.changes.len() == if filters() { 2 } else { 1 }
            && (!filters()
                || (plan.changes[1].path == "Z-Removed.txt"
                    && plan.changes[1].action == "Remove"
                    && plan.changes[1].before.is_some()
                    && plan.changes[1].after.is_none()
                    && matches!(
                        plan.changes[1].difference,
                        studio_core::checkpoint::review::Difference::Removed
                    )))
            && plan.changes[0].path == "Beacon.txt"
            && plan.changes[0].action == "Replace"
            && app
                .editor
                .lab_targets
                .borrow()
                .contains_key("restore-cancel"),
        "Wrong task impact or owner"
    );
    let stale = if let Some(Ticket(prior, seen, visit)) = old {
        ensure!(
            seen.id == plan.id
                && seen.step == plan.step
                && seen.idea == plan.idea
                && seen.task == plan.task
                && seen.checkout == plan.checkout
                && seen.branch == plan.branch
                && seen.snapshot != plan.snapshot
                && prior.owner.resolve(app).is_none()
                && prior.current(app).is_none()
                && visit.upgrade().is_none()
                && !same_confirmation(source, plan, prior, seen, false),
            "Stale restore ticket was accepted"
        );
        true
    } else {
        false
    };
    let file = &plan.changes[0];
    let removal = filters().then(|| &plan.changes[1].before);
    let mut evidence = json!({
        "idea":plan.idea,"id":plan.id,"step":plan.step,"task":plan.task,"reset":plan.reset,
        "branch":plan.branch,"head":plan.head,"parent":plan.parent,"snapshot":plan.snapshot,
        "priorBytes":file.before_bytes,"impact":files::detail(file),
        "before":file.before,"after":file.after,"bytes":file.bytes,"revertsThread":plan.reverts_thread,
        "staleOwnerRefused":stale,"cancelVisible":true
    });
    if let Some(id) = removal {
        evidence["removal"] = json!(id);
    }
    Ok(Some((
        Ticket(
            source.clone(),
            plan.clone(),
            Arc::downgrade(&app.nav.workflow_controls),
        ),
        evidence,
    )))
}
