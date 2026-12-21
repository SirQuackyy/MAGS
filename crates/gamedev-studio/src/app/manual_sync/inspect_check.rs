//! A private in-memory watch and a single successful manual request. Click
//! the same receipt panel while the watch passes it in both directions.
use super::check::Lab;
use super::*;
use gpui::{Bounds, Pixels};
use std::{cell::RefCell, rc::Rc};

pub(super) fn enabled() -> bool {
    std::env::var("MAGS_SYNC_DETAILS").as_deref() == Ok("1")
}

#[derive(Clone)]
struct Stamp {
    drawn: Scope,
    expanded: bool,
}

impl Stamp {
    fn matches(&self, view: &Connection) -> bool {
        self.drawn.matches(view) && self.expanded == view.manual.detail_open
    }
}

#[derive(Default)]
pub(super) struct Paint {
    button: Rc<RefCell<Option<(Stamp, Bounds<Pixels>)>>>,
    card: Rc<RefCell<Option<(Stamp, serde_json::Value)>>>,
}

pub(super) fn visible(b: Bounds<Pixels>, window: &gpui::Window) -> bool {
    let mask = window.content_mask().bounds;
    let size = window.viewport_size();
    b.size.width > gpui::px(16.)
        && b.size.height > gpui::px(8.)
        && b.origin.x >= mask.origin.x.max(gpui::px(0.))
        && b.origin.y >= mask.origin.y.max(gpui::px(0.))
        && b.origin.x + b.size.width <= (mask.origin.x + mask.size.width).min(size.width)
        && b.origin.y + b.size.height <= (mask.origin.y + mask.size.height).min(size.height)
}

impl StudioApp {
    pub(super) fn inspect_sync_lab(
        &self,
        view: &Connection,
        paint: &Paint,
        cx: &mut Context<Self>,
    ) -> Option<gpui::Div> {
        if view.manual.pending() {
            return view.manual.line();
        }
        let summary = view.receipt_summary()?;
        let expanded = view.manual.detail_open;
        let drawn = Scope::new(view);
        let stamp = Stamp {
            drawn: drawn.clone(),
            expanded,
        };
        let painted = paint.button.clone();
        let button_stamp = stamp.clone();
        let branch = self.workspace_branch_observation()?;
        let toggle = inspector::receipt_toggle(expanded)
            .on_click(cx.listener(move |app, _, _, cx| {
                if !app.manual_fixture_only()
                    || !enabled()
                    || app.workspace_branch_observation().as_ref() != Some(&branch)
                {
                    return;
                }
                if app
                    .settings
                    .manual_lab
                    .view
                    .toggle_manual_details(&drawn, expanded)
                {
                    cx.notify();
                }
            }))
            .relative()
            .child(
                gpui::canvas(
                    |_, _, _| {},
                    move |b, _, w, _| {
                        *painted.borrow_mut() = visible(b, w).then_some((button_stamp, b))
                    },
                )
                .absolute()
                .top_0()
                .left_0()
                .size_full(),
            );
        let card = inspector::receipt_panel(view, &summary, toggle)?;
        let facts = serde_json::json!({
            "title":summary.title, "observation":summary.observation,
            "warning":summary.caution, "expanded":expanded, "visible":true,
            "process":expanded.then_some(summary.process), "limits":expanded.then_some(receipt::LIMIT),
        });
        let painted = paint.card.clone();
        Some(
            card.relative().child(
                gpui::canvas(
                    |_, _, _| {},
                    move |b, _, w, _| {
                        *painted.borrow_mut() = visible(b, w).then_some((stamp, facts))
                    },
                )
                .absolute()
                .top_0()
                .left_0()
                .size_full(),
            ),
        )
    }

    pub(in crate::app) fn lab_sync_advance_watch(&mut self, cx: &mut Context<Self>) -> bool {
        if !enabled() || !self.manual_fixture_only() {
            return false;
        }
        let lab: &mut Lab = &mut self.settings.manual_lab;
        if lab.started != 1
            || lab.view.last_watch_checkpoint() != Some(7)
            || !lab.view.manual.detail_open
            || lab.view.manual.reported_head != Some(8)
            || lab.view.manual.pending()
            || !lab.view.observe_checkpoint(11, Instant::now(), true)
        {
            return false;
        }
        cx.notify();
        true
    }
}

impl Paint {
    pub(super) fn observation(
        &self,
        view: &Connection,
    ) -> Option<(Bounds<Pixels>, serde_json::Value)> {
        let (button, b) = self.button.borrow_mut().take()?;
        let (card, facts) = self.card.borrow_mut().take()?;
        (button.matches(view) && card.matches(view)).then_some((b, facts))
    }
}
