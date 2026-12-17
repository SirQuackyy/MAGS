use super::*;
use gpui::Div;

use super::pages::{self, Pages, SIZE as PAGE};

fn line(text: impl Into<SharedString>, color: u32) -> Div {
    div()
        .text_xs()
        .line_height(gpui::px(17.))
        .text_color(rgb(color))
        .child(text.into())
}

fn checkout(plan: &SyncImpact) -> String {
    if plan.changes().is_none() {
        return "No local Git repository · file changes unknown".into();
    }
    format!(
        "{}  ·  {}",
        plan.branch().unwrap_or("Detached HEAD"),
        plan.head().unwrap_or_else(|| "No commit yet".to_owned())
    )
}

pub(in crate::app::settings::manual_sync) fn impact_card(
    scope: &Scope,
    plan: &SyncImpact,
    page: usize,
    controls: Div,
) -> Div {
    let route = if scope.route.is_empty() {
        "Destination not reported"
    } else {
        &scope.route
    };
    let checkpoint = if scope.head.is_empty() {
        "No checkpoint reported"
    } else {
        &scope.head
    };
    let pairing = if plan.has_binding() {
        "Local pairing file present"
    } else {
        "No local pairing file found"
    };
    let mut panel = div()
        .flex()
        .flex_col()
        .gap(gpui::px(2.))
        .p_2()
        .rounded_md()
        .bg(rgb(0x181b20))
        .child(line(
            format!(
                "Review two-way sync  ·  Checked {}s ago  ·  Valid for 2 min",
                plan.age().as_secs()
            ),
            ACCENT,
        ))
        .child(line(format!("{route}  ·  {checkpoint}"), TEXT))
        .child(line(pairing, MUTED))
        .child(line(checkout(plan), TEXT));
    if let Some(rows) = plan.review_rows() {
        let total = rows.len();
        let pages = Pages::read(rows, page);
        let start = (page * PAGE).min(rows.len());
        let end = (start + PAGE).min(rows.len());
        let title = if total == 0 {
            "No local changes reported by Git".to_owned()
        } else {
            format!(
                "Local Git changes {}–{end} of {total}  ·  Index / working file",
                start + 1
            )
        };
        panel = panel.child(line(title, if total == 0 { MUTED } else { WARN }));
        if total > 0 {
            panel = panel.child(line(
                format!(
                    "Page {} of {}  ·  {} staged  ·  {} working  ·  {} deleted, renamed or retyped",
                    page + 1,
                    pages.last + 1,
                    pages.staged,
                    pages.working,
                    pages.risky
                ),
                if pages.risky > 0 { WARN } else { MUTED },
            ));
        }
        for row in &rows[start..end] {
            panel = panel.child(line(
                format!("{}  ·  {} / {}", row.path, row.staged, row.working),
                if pages::risk(row) { WARN } else { TEXT },
            ));
        }
        if total > 0 {
            panel = panel.child(line(
                "Rechecks bytes, mode and index. Excludes ignored files and submodules.",
                MUTED,
            ));
        }
    }
    if scope.flags[3] {
        panel = panel.child(line(
            "The last report included conflicts. Preserve both copies before continuing.",
            WARN,
        ));
    }
    panel
        .child(line(
            "Save first. Incoming changes can replace or delete files.",
            WARN,
        ))
        .child(line(
            "Remote file preview and accepted manifest digest unavailable.",
            MUTED,
        ))
        .child(line(
            "Checkpoint request only. Git stays local. Check device delivery separately.",
            MUTED,
        ))
        .child(controls)
}

impl StudioApp {
    fn sync_review_control(
        id: &'static str,
        label: &'static str,
        ticket: &Arc<Ticket>,
        painted: usize,
        page: Option<usize>,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<Div> {
        let ticket = ticket.clone();
        button(id, label, MUTED).on_click(cx.listener(move |app, _, _, cx| {
            if let Some(current) = app
                .settings
                .sync_review
                .as_mut()
                .filter(|r| r.page == painted && Arc::ptr_eq(&r.ticket, &ticket))
            {
                if let Some(page) = page {
                    let Some(Ok(plan)) = &current.result else {
                        return;
                    };
                    let Some(rows) = plan.review_rows() else {
                        return;
                    };
                    if plan.expired()
                        || !Pages::read(rows, current.page).permits(current.page, painted, page)
                    {
                        return;
                    }
                    current.page = page;
                } else {
                    app.settings.sync_review = None;
                }
                cx.notify();
            }
        }))
    }

    pub(in crate::app::settings) fn sync_impact_panel(
        &self,
        cx: &mut Context<Self>,
    ) -> Option<Div> {
        let current = self.settings.sync_review.as_ref()?;
        let ticket = &current.ticket;
        let owner = self.ticket_surface(ticket)?;
        let page = current.page;
        let mut controls =
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap_1()
                .child(Self::sync_review_control(
                    "sync-cancel",
                    "Cancel",
                    ticket,
                    page,
                    None,
                    cx,
                ));
        let status = match &current.result {
            None => (
                "Checking the local folder, Git status and pairing file…",
                MUTED,
            ),
            Some(Err(issue)) => (explanation(*issue), WARN),
            Some(Ok(plan)) => {
                if let Err(issue) = self.review_owner(ticket, plan) {
                    (explanation(issue), WARN)
                } else {
                    let rows = plan.review_rows().unwrap_or_default();
                    let pages = Pages::read(rows, page);
                    for (id, title, to) in pages.buttons(page) {
                        if let Some(target) = to {
                            controls = controls.child(Self::sync_review_control(
                                id,
                                title,
                                ticket,
                                page,
                                Some(target),
                                cx,
                            ));
                        }
                    }
                    if let Some((reason, true)) = self.manual_sync_scene(&owner.paths.root) {
                        controls = controls.child(line(reason, WARN));
                    } else {
                        let stamp = ticket.clone();
                        let review = plan.clone();
                        controls = controls.child(
                            primary("sync-confirm", "Confirm sync once", ACCENT).on_click(
                                cx.listener(move |app, _, _, cx| {
                                    app.confirm_sync(&stamp, &review, page, cx)
                                }),
                            ),
                        );
                    }
                    return Some(impact_card(&ticket.scope, plan, page, controls));
                }
            }
        };
        Some(
            div()
                .flex()
                .flex_col()
                .gap_2()
                .child(line(status.0, status.1))
                .child(controls),
        )
    }
}
