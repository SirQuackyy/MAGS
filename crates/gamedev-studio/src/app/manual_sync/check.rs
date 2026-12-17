//! Opt-in native smoke test for a disconnected, newly marked workspace.
//! A separate in-memory Connection is never registered with any service.
use super::*;
use gpui::{Bounds, Pixels};
use std::{cell::RefCell, rc::Rc};

#[derive(Default)]
pub(in crate::app::settings) struct Lab {
    view: Connection,
    attempt: Option<Attempt>,
    started: u8,
    painted: Rc<RefCell<Option<(Arc<()>, Bounds<Pixels>)>>>,
}

impl StudioApp {
    pub(in crate::app::settings) fn manual_lab_controls(
        &self,
        cx: &mut Context<Self>,
    ) -> gpui::Div {
        let lab = &self.settings.manual_lab;
        let rendered = Scope::new(&lab.view);
        let version = rendered.version.clone();
        let painted = lab.painted.clone();
        let control = lab.view.manual.control(false, || {
            button("sync-once", "Sync once", MUTED).on_click(cx.listener(move |app, _, _, cx| {
                if !app.manual_fixture_only() {
                    return;
                }
                let lab = &mut app.settings.manual_lab;
                if !rendered.matches(&lab.view) || lab.attempt.is_some() {
                    return;
                }
                if let Some(mut attempt) = lab.view.reserve_sync() {
                    attempt.guard_checkpoint();
                    lab.started += 1;
                    lab.attempt = Some(attempt);
                    cx.notify();
                }
            }))
        });
        let control = control.relative().child(
            gpui::canvas(
                |_, _, _| {},
                move |bounds, _, window, _| {
                    let mask = window.content_mask().bounds;
                    let at = bounds.center();
                    if bounds.size.width > gpui::px(16.)
                        && bounds.size.height > gpui::px(8.)
                        && at.x > mask.origin.x
                        && at.y > mask.origin.y
                        && at.x < mask.origin.x + mask.size.width
                        && at.y < mask.origin.y + mask.size.height
                    {
                        *painted.borrow_mut() = Some((version, bounds));
                    }
                },
            )
            .absolute()
            .top_0()
            .left_0()
            .size_full(),
        );
        div()
            .flex()
            .flex_col()
            .gap_2()
            .child(
                div()
                    .text_xs()
                    .text_color(rgb(WARN))
                    .child("Offline test · simulated sync responses · no service connection"),
            )
            .child(div().flex().child(control))
            .children(lab.view.manual.line())
    }

    pub(in crate::app) fn lab_sync_observation(
        &self,
    ) -> Option<(Bounds<Pixels>, serde_json::Value)> {
        if !self.manual_fixture_only() {
            return None;
        }
        let lab = &self.settings.manual_lab;
        let (version, bounds) = lab.painted.borrow_mut().take()?;
        let ledger = &lab.view.manual;
        if !Arc::ptr_eq(&ledger.version, &version) {
            return None;
        }
        let status = if ledger.pending() {
            "pending"
        } else {
            match ledger.last.map(|x| x.0) {
                None => "idle",
                Some(Outcome::Unconfirmed | Outcome::SourceChanged) => "unconfirmed",
                Some(Outcome::NotStarted) => "not-started",
                Some(Outcome::Conflict) => "conflict",
                Some(Outcome::Restricted) => "restricted",
                Some(Outcome::Confirmed) => "confirmed",
            }
        };
        Some((
            bounds,
            serde_json::json!({"state":status,"attempts":lab.started,
            "disabled":ledger.pending(),"receipt":ledger.last.is_some(),"connected":lab.view.connected}),
        ))
    }

    pub(in crate::app) fn lab_sync_reply(&mut self, step: &str, cx: &mut Context<Self>) -> bool {
        if !self.manual_fixture_only() {
            return false;
        }
        let lab = &mut self.settings.manual_lab;
        let Some(mut attempt) = lab.attempt.take() else {
            return false;
        };
        if !attempt.ready(&lab.view) {
            return false;
        }
        let (line, started, exit) = match step {
            "no-ack" => ("MAGS_HEAD 22", true, true),
            "not-started" => ("", false, false),
            "conflict" => ("MAGS_CONFLICT", true, false),
            "restricted" => ("MAGS_SYNC_RESTRICTED", true, true),
            "confirmed" => ("MAGS_SYNCED", true, true),
            _ => return false,
        };
        attempt.observe(line);
        if line == "MAGS_CONFLICT" {
            lab.view.note_sync("sync", line)
        }
        let recorded = attempt.finish(&mut lab.view, true, started, exit).is_some();
        cx.notify();
        recorded
    }
}
