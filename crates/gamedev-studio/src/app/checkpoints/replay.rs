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
        State::Ready(s, p, Files { page: 0, loss_first: false }) => (s, p),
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
            && plan.changes.len() == 1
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
    Ok(Some((
        Ticket(
            source.clone(),
            plan.clone(),
            Arc::downgrade(&app.nav.workflow_controls),
        ),
        json!({
            "idea":plan.idea,"id":plan.id,"step":plan.step,"task":plan.task,"reset":plan.reset,
            "branch":plan.branch,"head":plan.head,"parent":plan.parent,"snapshot":plan.snapshot,
            "priorBytes":file.before_bytes,"impact":files::detail(file),
            "before":file.before,"after":file.after,"bytes":file.bytes,"revertsThread":plan.reverts_thread,
            "staleOwnerRefused":stale,"cancelVisible":true
        }),
    )))
}
