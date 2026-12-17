//! Read-only Sync once details. This view cannot run the adapter or retry.
use super::*;
use crate::app::workspace::sections::Section;
use studio_core::engine::Studio;

impl Connection {
    pub(super) fn toggle_manual_details(&mut self, drawn: &Scope, expanded: bool) -> bool {
        if !drawn.matches(self)
            || self.manual.pending()
            || self.manual.last.is_none()
            || self.manual.receipt.is_none()
            || self.manual.detail_open != expanded
        {
            return false;
        }
        self.manual.detail_open = !expanded;
        true
    }

    pub(super) fn receipt_summary(&self) -> Option<receipt::Summary> {
        let (outcome, _) = self.manual.last?;
        let watch = self.last_watch_checkpoint();
        Some(self.manual.receipt?.summary(
            outcome,
            self.manual.reported_head,
            watch,
            self.conflicting,
        ))
    }
}

impl StudioApp {
    pub(in crate::app::settings) fn manual_receipt(
        &self,
        owner: &Arc<Studio>,
        view: &Connection,
        workspace: bool,
        cx: &mut Context<Self>,
    ) -> Option<gpui::Div> {
        if !workspace || view.manual.pending() {
            return view.manual.line();
        }
        let summary = view.receipt_summary()?;
        let owner = owner.clone();
        let branch = self.workspace_branch_observation();
        let expanded = view.manual.detail_open;
        let drawn = Scope::new(view);
        let toggle = receipt_toggle(expanded).on_click(cx.listener(move |this, _, _, cx| {
            if !this.editor_visible()
                || this.tab != crate::app::Tab::Workspace
                || this.workspace_ui.section != Section::Sync
                || this.output_root().as_ref() != Some(&owner.paths.root)
                || retry_session(&owner, this.backend.studio()).is_none()
                || this.workspace_branch_observation() != branch
            {
                return;
            }
            let changed = {
                let mut map = this.settings.connections.lock().unwrap();
                map.get_mut(&owner.paths.root).is_some_and(|live| {
                    live.reports_for(&owner) && live.toggle_manual_details(&drawn, expanded)
                })
            };
            if changed {
                cx.notify();
            }
        }));
        receipt_panel(view, &summary, toggle)
    }
}

pub(super) fn receipt_toggle(expanded: bool) -> gpui::Stateful<gpui::Div> {
    button(
        "sync-receipt-details",
        if expanded {
            "Hide details"
        } else {
            "Inspect sync"
        },
        ACCENT,
    )
}

pub(super) fn receipt_panel(
    view: &Connection,
    summary: &receipt::Summary,
    toggle: gpui::Stateful<gpui::Div>,
) -> Option<gpui::Div> {
    let (_, at) = view.manual.last?;
    let expanded = view.manual.detail_open;
    let tone = if summary.caution { WARN } else { OK };
    let mut panel = div()
        .min_w_0()
        .flex()
        .flex_col()
        .gap_1()
        .p_2()
        .rounded_md()
        .bg(rgb(0x181b20))
        .text_xs()
        .child(
            div()
                .flex()
                .flex_wrap()
                .gap_2()
                .items_center()
                .child(div().text_color(rgb(tone)).child(format!(
                    "Sync once · {} · {}s ago",
                    summary.title,
                    at.elapsed().as_secs()
                )))
                .child(toggle),
        )
        .child(
            div()
                .text_color(rgb(TEXT))
                .child(summary.observation.clone()),
        );
    if let Some(issue) = view.manual.local_issue {
        panel = panel.child(div().text_color(rgb(WARN)).child(impact::explanation(issue)));
    } else if let Some(Err(issue)) = view.manual.scenes {
        panel = panel.child(div().text_color(rgb(WARN)).child(issue.message()));
    } else if summary.caution {
        panel = panel.child(div().text_color(rgb(WARN)).child(summary.next));
    }
    if expanded {
        panel = panel
            .child(div().text_color(rgb(TEXT)).child(summary.process))
            .when_some(view.manual.scenes.and_then(Result::ok), |d, scenes| {
                d.child(div().text_color(rgb(MUTED)).child(scenes.label()))
            })
            .child(div().text_color(rgb(MUTED)).child(receipt::LIMIT))
            .when(!summary.caution, |d| {
                d.child(div().text_color(rgb(MUTED)).child(summary.next))
            });
    }
    Some(panel)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn receipt_controls_are_read_only_and_retire_on_new_attempt_or_session() {
        let mut view = Connection::default();
        let mut first = view.reserve_sync().unwrap();
        first.guard_checkpoint();
        first.observe("MAGS_HEAD 8");
        first.observe("MAGS_SYNCED");
        first.finish(&mut view, true, true, true).unwrap();
        let shown = Scope::new(&view);
        assert!(view.toggle_manual_details(&shown, false));
        assert!(!view.toggle_manual_details(&shown, false));
        assert!(view.manual.detail_open && !view.manual.pending());
        assert_eq!(view.manual.reported_head, Some(8));
        let prior = view.manual.last;
        view.manual.leave_project();
        assert!(!view.manual.detail_open);
        assert!(!view.toggle_manual_details(&shown, false));
        assert_eq!(view.manual.last, prior);
        let next = Scope::new(&view);
        assert!(view.toggle_manual_details(&next, false));
        let _pending = view.reserve_sync().unwrap();
        assert!(!view.toggle_manual_details(&next, true));
        assert!(!view.manual.detail_open && view.receipt_summary().is_none());
    }

    #[test]
    fn starting_a_watch_cannot_relabel_a_manual_checkpoint() {
        let mut view = Connection::default();
        let mut sync = view.reserve_sync().unwrap();
        sync.guard_checkpoint();
        sync.observe("MAGS_HEAD 8");
        sync.observe("MAGS_SYNCED");
        sync.finish(&mut view, true, true, true).unwrap();
        view.watch_open = true;
        assert!(view.last_watch_checkpoint().is_none());
        assert_eq!(
            view.receipt_summary().unwrap().observation,
            "Before unknown  ·  Manual 8"
        );
        assert!(view.observe_checkpoint(9, Instant::now(), true));
        view.watch_open = false;
        assert_eq!(view.last_watch_checkpoint(), Some(9));
        assert!(view.receipt_summary().unwrap().caution);
        assert!(!view.observe_checkpoint(7, Instant::now(), true));
        assert!(view.last_watch_checkpoint().is_none());
        assert!(view.receipt_summary().is_none());
    }

    #[test]
    fn newer_watch_and_live_conflict_cannot_turn_a_historical_success_green() {
        let mut view = Connection {
            watch_open: true,
            head: "Checkpoint 7".into(),
            ..Default::default()
        };
        let mut sync = view.reserve_sync().unwrap();
        sync.guard_checkpoint();
        sync.observe("MAGS_HEAD 8");
        sync.observe("MAGS_SYNCED");
        sync.finish(&mut view, true, true, true).unwrap();
        let issued = Scope::new(&view);
        assert!(view.observe_checkpoint(11, Instant::now(), true));
        let s = view.receipt_summary().unwrap();
        assert_eq!(s.observation, "Before 7  ·  Manual 8  ·  Last watch 11");
        assert!(s.caution && s.title.contains("newer"));
        assert!(!view.toggle_manual_details(&issued, false));
        view.conflicting = true;
        let current = view.receipt_summary().unwrap();
        assert!(current.caution && current.title.contains("conflict"));
        assert_eq!(view.manual.last.unwrap().0, Outcome::Confirmed);
        view.reset_reports();
        assert!(view.receipt_summary().is_none());
    }
}
