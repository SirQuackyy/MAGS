//! Offline review / cancel / reject exercise. There is deliberately no
//! adapter dispatch, even if a changed checkout were accepted by mistake.
use super::*;
use gpui::{Bounds, Pixels};
use std::{cell::RefCell, rc::Rc};

fn pages_enabled() -> bool {
    std::env::var("MAGS_SYNC_PAGES").as_deref() == Ok("1")
}

pub(super) fn enabled() -> bool {
    std::env::var("MAGS_SYNC_IMPACT").as_deref() == Ok("1")
}

#[derive(Default)]
pub(super) struct ImpactLab {
    stamp: Arc<()>,
    reads: usize,
    page: usize,
    jumps: usize,
    checked: usize,
    pending: bool,
    plan: Option<Arc<SyncImpact>>,
    blocked: Option<SyncBlock>,
    button: Rc<RefCell<Option<(Arc<()>, Bounds<Pixels>)>>>,
    panel: Rc<RefCell<Option<(Arc<()>, serde_json::Value)>>>,
}

impl ImpactLab {
    pub(super) fn sample(&self) -> Option<(Bounds<Pixels>, serde_json::Value)> {
        if self.pending {
            return None;
        }
        let (ticket, button) = self.button.borrow_mut().take()?;
        let (card, data) = self.panel.borrow_mut().take()?;
        (Arc::ptr_eq(&self.stamp, &ticket) && Arc::ptr_eq(&self.stamp, &card))
            .then_some((button, data))
    }

    fn target(&self, d: gpui::Stateful<gpui::Div>) -> gpui::Stateful<gpui::Div> {
        let stamp = self.stamp.clone();
        let output = self.button.clone();
        d.relative().child(
            gpui::canvas(
                |_, _, _| {},
                move |b, _, w, _| {
                    *output.borrow_mut() = inspect_check::visible(b, w).then_some((stamp, b))
                },
            )
            .absolute()
            .top_0()
            .left_0()
            .size_full(),
        )
    }
}

impl StudioApp {
    fn impact_lab_click(&mut self, stamp: &Arc<()>, op: &str, cx: &mut Context<Self>) {
        if !enabled() || !self.manual_fixture_only() || !self.editor_unobstructed() {
            return;
        }
        let Some(git) = self
            .manual_fixture_git()
            .filter(|g| g.symlink_metadata().is_ok_and(|m| m.is_dir()))
        else {
            return;
        };
        let Some(root) = git.parent().map(std::path::Path::to_path_buf) else {
            return;
        };
        let lab = &mut self.settings.manual_lab.impact;
        if !Arc::ptr_eq(stamp, &lab.stamp) || lab.pending || lab.blocked.is_some() {
            return;
        }
        if let Some(plan) = lab
            .plan
            .as_ref()
            .filter(|_| pages_enabled() && op.starts_with("sync-page-"))
        {
            let Some(rows) = plan.review_rows() else {
                return;
            };
            let pages = impact::pages::Pages::read(rows, lab.page);
            let Some(target) = pages
                .buttons(lab.page)
                .into_iter()
                .find(|(id, _, _)| *id == op)
                .and_then(|(_, _, p)| p)
            else {
                return;
            };
            if !plan.expired() && pages.permits(lab.page, lab.page, target) {
                lab.jumps += 1;
                lab.page = target;
                lab.stamp = Arc::new(());
                cx.notify();
            }
            return;
        }
        let plan = match op {
            "review" if lab.plan.is_none() && lab.reads < 2 => {
                lab.reads += 1;
                lab.page = 0;
                None
            }
            "cancel" if lab.plan.is_some() => {
                lab.plan = None;
                lab.stamp = Arc::new(());
                cx.notify();
                return;
            }
            "confirm" if lab.plan.is_some() && lab.checked == 0 => {
                lab.checked += 1;
                lab.plan.take()
            }
            _ => return,
        };
        lab.pending = true;
        let token = Arc::new(());
        lab.stamp = token.clone();
        cx.notify();
        cx.spawn(async move |this, cx| {
            let response = cx
                .background_executor()
                .spawn(async move {
                    match plan {
                        None => SyncImpact::inspect(&root).map(Arc::new),
                        Some(plan) => plan.recheck(&root).map(|_| plan),
                    }
                })
                .await;
            let _ = this.update(cx, |app, cx| {
                if !app.manual_fixture_only() || !enabled() {
                    return;
                }
                let lab = &mut app.settings.manual_lab.impact;
                if lab.pending && Arc::ptr_eq(&token, &lab.stamp) {
                    lab.pending = false;
                    lab.stamp = Arc::new(());
                    match response {
                        Ok(plan) => lab.plan = Some(plan),
                        Err(issue) => lab.blocked = Some(issue),
                    }
                    cx.notify();
                }
            });
        })
        .detach();
    }

    pub(super) fn impact_lab_controls(&self, cx: &mut Context<Self>) -> gpui::Div {
        let lab = &self.settings.manual_lab;
        let sample = &lab.impact;
        let shell = div().flex().flex_col().gap_2().child(
            div()
                .text_xs()
                .text_color(rgb(WARN))
                .child("Offline test · local Git status · no service connection"),
        );
        if sample.pending {
            return shell.child("Checking folder…");
        }
        let mut facts = serde_json::json!({"reads":sample.reads,"checks":sample.checked,"attempts":lab.started,
            "pending":lab.view.manual.pending(),"visible":true,"status":"idle"});
        let bind =
            |control: gpui::Stateful<gpui::Div>, op: &'static str, cx: &mut Context<Self>| {
                let stamp = sample.stamp.clone();
                control.on_click(cx.listener(move |app, _: &gpui::ClickEvent, _, cx| {
                    app.impact_lab_click(&stamp, op, cx)
                }))
            };
        let panel = if let Some(plan) = &sample.plan {
            let cancel = bind(button("sync-cancel", "Cancel", MUTED), "cancel", cx);
            let confirm = bind(
                primary("sync-confirm", "Confirm sync once", ACCENT),
                "confirm",
                cx,
            );
            let target = match (pages_enabled(), sample.reads, sample.jumps) {
                (true, 1, 0) | (true, 2, 3) => Some("sync-page-risk"),
                (true, 1, 1) => Some("sync-page-last"),
                (true, 1, 2) => Some("sync-page-first"),
                _ => None,
            };
            let mut controls = if target.is_some() {
                div()
                    .flex()
                    .flex_wrap()
                    .gap_1()
                    .child(cancel)
                    .child(confirm)
            } else if sample.reads == 1 {
                div()
                    .flex()
                    .flex_wrap()
                    .gap_1()
                    .child(sample.target(cancel))
                    .child(confirm)
            } else {
                div()
                    .flex()
                    .flex_wrap()
                    .gap_1()
                    .child(cancel)
                    .child(sample.target(confirm))
            };
            facts["status"] = "review".into();
            facts["branch"] = serde_json::json!(plan.branch());
            facts["sha"] = serde_json::json!(plan.head());
            facts["paired"] = serde_json::json!(plan.has_binding());
            if let Some(rows) = plan.review_rows() {
                let count = rows.len();
                let pages = impact::pages::Pages::read(rows, sample.page);
                if pages_enabled() {
                    for (id, title, to) in pages.buttons(sample.page) {
                        if to.is_some() {
                            let btn = bind(button(id, title, MUTED), id, cx);
                            controls = controls.child(if Some(id) == target {
                                sample.target(btn)
                            } else {
                                btn
                            });
                        }
                    }
                    facts["page"] = sample.page.into();
                    facts["riskCount"] = pages.risky.into();
                    facts["jumps"] = sample.jumps.into();
                }
                facts["count"] = serde_json::json!(count);
                facts["rows"] = serde_json::json!(rows
                    .iter()
                    .skip(sample.page * impact::pages::SIZE)
                    .take(impact::pages::SIZE)
                    .map(|r| (&r.path, r.staged, r.working))
                    .collect::<Vec<_>>());
            }
            impact::panel::impact_card(&Scope::new(&lab.view), plan, sample.page, controls)
        } else if let Some(issue) = sample.blocked {
            let reason = impact::explanation(issue);
            facts["status"] = "blocked".into();
            facts["warning"] = reason.into();
            div()
                .flex()
                .flex_col()
                .gap_2()
                .child(div().text_xs().text_color(rgb(WARN)).child(reason))
                .child(div().flex().child(sample.target(button(
                    "sync-refused",
                    "Nothing sent",
                    MUTED,
                ))))
        } else {
            div().flex().child(sample.target(bind(
                button("sync-once", "Review sync once…", MUTED),
                "review",
                cx,
            )))
        };
        let stamp = sample.stamp.clone();
        let output = sample.panel.clone();
        shell.child(
            panel.relative().child(
                gpui::canvas(
                    |_, _, _| {},
                    move |b, _, w, _| {
                        *output.borrow_mut() =
                            inspect_check::visible(b, w).then_some((stamp, facts))
                    },
                )
                .absolute()
                .top_0()
                .left_0()
                .size_full(),
            ),
        )
    }
}
