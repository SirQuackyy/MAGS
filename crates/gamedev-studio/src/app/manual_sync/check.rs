//! Opt-in native smoke test for a disconnected, newly marked workspace.
//! A separate in-memory Connection is never registered with any service.
use super::*;
use gpui::{Bounds, Pixels};
use std::{cell::RefCell, io::Write, rc::Rc};

fn peer_enabled() -> bool {
    std::env::var("MAGS_SYNC_PEER").as_deref() == Ok("1")
}

#[derive(Default)]
pub(in crate::app::settings) struct Lab {
    pub(super) view: Connection,
    inspector: inspect_check::Paint,
    pub(super) impact: impact_check::ImpactLab,
    attempt: Option<Attempt>,
    pub(super) started: u8,
    painted: Rc<RefCell<Option<(Arc<()>, Bounds<Pixels>)>>>,
    report: Rc<RefCell<Option<(Arc<()>, SharedString, u32)>>>,
}

impl StudioApp {
    pub(in crate::app::settings) fn manual_lab_controls(
        &self,
        cx: &mut Context<Self>,
    ) -> gpui::Div {
        if impact_check::enabled() {
            return self.impact_lab_controls(cx);
        }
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
                    if peer_enabled() {
                        // A request is emitted only by an accepted click. The
                        // offline Python peer waits for the blocked second click.
                        println!("MAGS_WORKSPACE_SYNC_REQUEST {}", lab.started);
                        let _ = std::io::stdout().flush();
                    }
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
        let receipt = if inspect_check::enabled() {
            self.inspect_sync_lab(&lab.view, &lab.inspector, cx)
        } else if peer_enabled() {
            lab.view.manual.presented_line().map(|(row, text, color)| {
                let report = lab.report.clone();
                let version = lab.view.manual.version.clone();
                row.relative().child(
                    gpui::canvas(
                        |_, _, _| {},
                        move |bounds, _, window, _| {
                            let mask = window.content_mask().bounds;
                            let size = window.viewport_size();
                            let visible = bounds.size.width > gpui::px(48.)
                                && bounds.size.height > gpui::px(8.)
                                && bounds.origin.x >= mask.origin.x.max(gpui::px(0.))
                                && bounds.origin.y >= mask.origin.y.max(gpui::px(0.))
                                && bounds.origin.x + bounds.size.width
                                    <= (mask.origin.x + mask.size.width).min(size.width)
                                && bounds.origin.y + bounds.size.height
                                    <= (mask.origin.y + mask.size.height).min(size.height);
                            *report.borrow_mut() = visible.then_some((version, text, color));
                        },
                    )
                    .absolute()
                    .top_0()
                    .left_0()
                    .size_full(),
                )
            })
        } else {
            lab.view.manual.line()
        };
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
            .children(receipt)
    }

    pub(in crate::app) fn lab_sync_observation(
        &self,
    ) -> Option<(Bounds<Pixels>, serde_json::Value)> {
        if !self.manual_fixture_only() {
            return None;
        }
        let lab = &self.settings.manual_lab;
        if impact_check::enabled() {
            return lab.impact.sample();
        }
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
        let mut state = serde_json::json!({"state":status,"attempts":lab.started,
            "disabled":ledger.pending(),"receipt":ledger.last.is_some(),"connected":lab.view.connected});
        if peer_enabled() {
            let paint = if ledger.pending() || ledger.last.is_some() {
                let (stamp, label, color) = lab.report.borrow_mut().take()?;
                if !Arc::ptr_eq(&stamp, &version) {
                    return None;
                }
                serde_json::json!({"text": label.to_string(), "color":color, "visible":true})
            } else {
                serde_json::Value::Null
            };
            state["presentation"] = paint;
            state["manualHead"] = serde_json::json!(ledger.reported_head);
            state["watch"] = serde_json::json!({"open":lab.view.watch_open, "route":lab.view.route,
                "checkpoint":lab.view.head, "conflict":lab.view.conflicting});
        }
        if inspect_check::enabled() {
            state["details"] = serde_json::Value::Null;
            if ledger.last.is_some() {
                let (toggle, card) = lab.inspector.observation(&lab.view)?;
                state["details"] = card;
                return Some((toggle, state));
            }
        }
        Some((bounds, state))
    }

    pub(in crate::app) fn lab_sync_seed_watch(&mut self) -> bool {
        if !self.manual_fixture_only() || !(peer_enabled() || inspect_check::enabled()) {
            return false;
        }
        let lab = &mut self.settings.manual_lab;
        if lab.started != 0 || lab.attempt.is_some() || lab.view.watch_open {
            return false;
        }
        lab.view.watch_open = true;
        lab.view.route = "Local first · harbor".into();
        if !lab.view.observe_checkpoint(7, Instant::now(), true) {
            return false;
        }
        lab.view.conflicting = peer_enabled();
        lab.view.manual.reset();
        true
    }

    // Only accept the two prescribed typed transcripts inside this token-bound
    // fixture. No data from the directory is interpreted as an executable.
    pub(in crate::app) fn lab_sync_peer_reply(&self, step: &str) -> Option<String> {
        if !peer_enabled() || !self.manual_fixture_only() {
            return None;
        }
        let n = self.settings.manual_lab.started;
        let expected = match (n, step) {
            (1, "wrong-route") => {
                "MAGS_ROUTE local harbor\nMAGS_HEAD 8\nMAGS_SYNCED\nMAGS_ROUTE cloud harbor\n"
            }
            (2, "regression") => "MAGS_ROUTE local harbor\nMAGS_HEAD 9\nMAGS_SYNCED\nMAGS_HEAD 6\n",
            _ => return None,
        };
        let git = self.manual_fixture_git()?;
        if !git.symlink_metadata().ok()?.is_dir() {
            return None;
        }
        let path = git.join(format!("mags-sync-reply-{n}"));
        let meta = path.symlink_metadata().ok()?;
        if !meta.is_file() || meta.len() != expected.len() as u64 {
            return None;
        }
        use std::io::Read;
        let mut text = String::new();
        std::fs::File::open(path)
            .ok()?
            .take(256)
            .read_to_string(&mut text)
            .ok()?;
        (text == expected).then_some(text)
    }

    pub(in crate::app) fn lab_sync_reply(&mut self, step: &str, cx: &mut Context<Self>) -> bool {
        if !self.manual_fixture_only() {
            return false;
        }
        let peer = self.lab_sync_peer_reply(step);
        let lab = &mut self.settings.manual_lab;
        let Some(mut attempt) = lab.attempt.take() else {
            return false;
        };
        if !attempt.ready(&lab.view) {
            return false;
        }
        let (lines, started, exit) = match step {
            "no-ack" => ("MAGS_HEAD 22", true, true),
            "not-started" => ("", false, false),
            "conflict" => ("MAGS_CONFLICT", true, false),
            "restricted" => ("MAGS_SYNC_RESTRICTED", true, true),
            "confirmed" => ("MAGS_SYNCED", true, true),
            "checkpoint" if inspect_check::enabled() && lab.started == 1 =>
                ("MAGS_ROUTE local harbor\nMAGS_HEAD 8\nMAGS_SYNCED", true, true),
            "wrong-route" | "regression" => {
                let Some(reply) = peer.as_deref() else {
                    return false;
                };
                (reply, true, true)
            }
            _ => return false,
        };
        for line in lines.lines() {
            if attempt.observe(line) && line == "MAGS_CONFLICT" {
                lab.view.note_sync("sync", line)
            }
        }
        let recorded = attempt.finish(&mut lab.view, true, started, exit).is_some();
        cx.notify();
        recorded
    }
}
