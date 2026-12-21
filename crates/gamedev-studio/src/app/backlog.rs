//! Backlog + Autopilot: queue requests, let the studio work through them
//! (with conservative auto-approve / auto-accept / auto-merge policies), plan
//! a backlog from the GDD, and read the session report.

use super::{StudioApp, Tab};
use crate::widgets::{button, chip, primary, section, theme::*};
use gpui::{div, prelude::*, rgb, Context, SharedString};
use studio_core::config::AutopilotConfig;
use studio_core::db::BacklogStatus;
use studio_core::events::Level;

fn status_color(s: BacklogStatus) -> u32 {
    match s {
        BacklogStatus::Queued => MUTED,
        BacklogStatus::Running => ACCENT,
        BacklogStatus::Done => OK,
        BacklogStatus::Failed => ERR,
        BacklogStatus::Skipped => WARN,
    }
}

impl StudioApp {
    pub(super) fn refresh_backlog(&mut self) {
        if let Some(s) = self.backend.studio() {
            self.backlog = s.backlog().unwrap_or_default();
        }
    }

    /// Change one autopilot policy, persist it, and keep the Settings draft in sync.
    pub(super) fn set_autopilot(&mut self, f: impl FnOnce(&mut AutopilotConfig)) {
        let mut cfg = self.backend.config();
        let was = cfg.autopilot.enabled;
        f(&mut cfg.autopilot);
        if cfg.autopilot.enabled && !was {
            if let Some(s) = self.backend.studio() {
                s.autopilot_clear_stop();
            }
        }
        self.settings.draft.autopilot = cfg.autopilot.clone();
        self.backend.save_config(cfg);
    }

    pub(super) fn project_auto_active(&self) -> bool {
        self.backend.studio().map_or_else(|| self.backend.config().autopilot.enabled, |s| s.project_auto_active())
    }

    pub(super) fn toggle_autopilot(&mut self, cx:&mut Context<Self>) {
        let on = !self.project_auto_active();
        if let Some(s)=self.backend.studio().filter(|s|super::SessionHost::bound(&s.paths.root)) {
            if on {
                self.review_launch(s.paths.root.clone(), super::runner_prompt::Action::Auto, cx);
            } else if s.db.meta_set("account-auto-enabled","no").is_err() {
                self.backend.log(Level::Error,"autopilot","Could not save the project setting.");
            }
            return;
        }
        self.set_autopilot(|a| a.enabled = on);
        self.backend.log(Level::Info, "autopilot", if on { "autopilot ON — working through the backlog" } else { "autopilot OFF — running items finish, nothing new starts" });
    }

    pub(super) fn enqueue_text(&mut self, text: String, quick: bool, with_refs: bool) -> bool {
        let Some(s) = self.backend.studio() else {
            self.backend.log(Level::Warn, "backlog", "Open a project first. Your request is still here.");
            return false;
        };
        if !self.workspace_ui.owns_draft(&s) {
            self.backend.log(Level::Warn, "backlog", "Project changed. Review the draft before queuing it.");
            return false;
        }
        self.enqueue_owned(&s, text, quick, with_refs)
    }

    pub(super) fn enqueue_owned(&mut self, s: &studio_core::engine::Studio, text: String, quick: bool, with_refs: bool) -> bool {
        let text = if quick && studio_core::router::strip_quick_prefix(&text).is_none() { format!("quick: {text}") } else { text };
        let refs = if with_refs { self.attachments.as_slice() } else { &[] };
        match s.enqueue_manual(&text, &[], refs, self.backlog_priority) {
            Ok(id) => {
                if with_refs { self.attachments.clear(); }
                self.backend.log(Level::Info, "backlog", format!("queued #{id}"));
                self.refresh_backlog();
                true
            }
            Err(e) => {
                self.backend.log(Level::Error, "backlog", format!("{e:#}"));
                false
            }
        }
    }

    pub(super) fn plan_from_gdd(&mut self) {
        let Some(s) = self.backend.studio() else { return };
        self.backend.log(Level::Info, "backlog", "asking the Ideation agent to plan a backlog from Docs/GDD.md…");
        self.backend.spawn("backlog", async move { s.plan_backlog_from_gdd().await.map(|_| ()) });
    }

    pub(super) fn write_report_now(&mut self) {
        if let Some(s) = self.backend.studio() {
            if let Err(e) = s.write_report(None) {
                self.backend.log(Level::Error, "report", format!("{e:#}"));
            }
        }
    }

    pub(super) fn backlog_tab(&mut self, cx: &mut Context<Self>) -> impl IntoElement {
        let sections = self.nav.sections.clone();
        let mut ap = self.backend.config().autopilot;
        ap.enabled = self.project_auto_active();
        let (_, detail) = self.model.autopilot.clone();
        let items = self.backlog.clone();
        let proposals = self.model.proposals.clone();
        let report = self.model.report.clone();
        let prio = self.backlog_priority;
        let ap_estimate = self.autopilot_estimate_line();

        let policy = |id: &'static str, label: &'static str, on: bool, f: fn(&mut AutopilotConfig)| {
            button(id, format!("{}{label}", if on { "● " } else { "○ " }), if on { ACCENT } else { MUTED }).on_click(cx.listener(move |this, _, _, cx| {
                this.set_autopilot(f);
                cx.notify();
            }))
        };
        let policies = vec![
            policy("ap-ahead", "Prepare blueprints ahead of execution", ap.plan_ahead, |a| a.plan_ahead = !a.plan_ahead),
            policy("ap-approve", "Auto-approve blueprints of any size after dependency and review checks", ap.auto_approve_blueprints, |a| a.auto_approve_blueprints = !a.auto_approve_blueprints),
            policy("ap-accept", "Auto-accept assets that passed every automated check with zero warnings", ap.auto_accept_passing_assets, |a| a.auto_accept_passing_assets = !a.auto_accept_passing_assets),
            policy("ap-merge", "Auto-merge into my project when QA passed and my tree is clean (local only)", ap.auto_merge_to_main, |a| a.auto_merge_to_main = !a.auto_merge_to_main),
            policy("ap-quick", "Route small tweaks to Quick Edit automatically", ap.quick_edit_auto, |a| a.quick_edit_auto = !a.quick_edit_auto),
            policy("ap-stop", "Stop after the first failure", ap.stop_on_failure, |a| a.stop_on_failure = !a.stop_on_failure),
        ];
        let mut prio_btns = vec![];
        for p in 1..=5i64 {
            prio_btns.push(button(("prio", p as u64), format!("P{p}"), if p == prio { WARN } else { MUTED }).on_click(cx.listener(move |this, _, _, cx| {
                this.backlog_priority = p;
                cx.notify();
            })));
        }
        let queued = items.iter().filter(|i| i.status == BacklogStatus::Queued).count();
        let selected_props = proposals.iter().filter(|(_, on)| *on).count();

        div()
            .flex()
            .flex_col()
            .gap_3()
            .child(sections.panel("New request")
                .child(self.backlog_input.clone())
                .child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap_1()
                    .children(prio_btns)
                    .child(primary("bl-add", "Add", ACCENT).on_click(cx.listener(|this, _, _, cx| {
                        let t = this.backlog_input.read(cx).text.trim().to_owned();
                        if !t.is_empty() && this.enqueue_text(t, false, false) {
                            this.backlog_input.update(cx, |i, _| i.text.clear());
                        }
                        cx.notify();
                    })))
                    .child(button("bl-addq", "Add as Quick Edit", ACCENT).on_click(cx.listener(|this, _, _, cx| {
                        let t = this.backlog_input.read(cx).text.trim().to_owned();
                        if !t.is_empty() && this.enqueue_text(t, true, false) {
                            this.backlog_input.update(cx, |i, _| i.text.clear());
                        }
                        cx.notify();
                    })))
                    .child(button("bl-gdd", "✦ Plan backlog from GDD", WARN).on_click(cx.listener(|this, _, _, cx| {
                        this.plan_from_gdd();
                        cx.notify();
                    }))),
            )
                .when(!self.attachments.is_empty(), |d| d.child(chip(format!("{} reference image(s) will be attached to the next item", self.attachments.len()), MUTED)))
                .when(!proposals.is_empty(), |d| {
                d.child(section("PROPOSED FROM Docs/GDD.md (tick what to queue)"))
                    .children(proposals.iter().enumerate().map(|(i, (p, on))| {
                        let on = *on;
                        div()
                            .id(("prop", i as u64))
                            .flex()
                            .items_start()
                            .gap_1()
                            .p_1()
                            .rounded_md()
                            .cursor_pointer()
                            .hover(|d| d.bg(rgb(PANEL2)))
                            .child(div().text_xs().text_color(rgb(if on { OK } else { MUTED })).child(if on { "☑" } else { "☐" }))
                            .child(chip(format!("P{}", p.priority), WARN))
                            .child(chip(p.kind.clone(), MUTED))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .child(div().text_xs().text_color(rgb(TEXT)).child(p.title.clone()))
                                    .when(!p.key.is_empty(),|d|d.child(div().text_xs().text_color(rgb(ACCENT)).child(if p.depends_on.is_empty(){format!("{} · independent",p.key)}else{format!("{} · needs {}",p.key,p.depends_on.join(", "))})))
                                    .child(div().text_xs().text_color(rgb(MUTED)).child(p.prompt.clone())),
                            )
                            .on_click(cx.listener(move |this, _, _, cx| {
                                if let Some(x) = this.model.proposals.get_mut(i) {
                                    x.1 = !x.1;
                                }
                                cx.notify();
                            }))
                    }))
                    .child(
                        div()
                            .flex()
                            .gap_1()
                            .child(primary("prop-q", format!("Queue {selected_props} selected"), OK).on_click(cx.listener(|this, _, _, cx| {
                                let Some(s) = this.backend.studio() else { return };
                                let picked: Vec<_> = this.model.proposals.iter().filter(|(_, on)| *on).map(|(p, _)| p.clone()).collect();
                                if let Err(e)=s.enqueue_proposals(&picked){
                                    this.backend.log(Level::Error,"backlog",format!("{e:#}"));
                                    return;
                                }
                                this.model.proposals.retain(|(_,on)| !*on);
                                this.backend.log(Level::Info, "backlog", format!("queued {} item(s) from the GDD", picked.len()));
                                this.refresh_backlog();
                                cx.notify();
                            })))
                            .child(button("prop-x", "Dismiss", MUTED).on_click(cx.listener(|this, _, _, cx| {
                                this.model.proposals.clear();
                                cx.notify();
                            }))),
                    )
            }))
            .child(sections.panel("Queue")
                .child(section(format!("QUEUE ({} items, {queued} queued)", items.len())))
                .when(items.is_empty(), |d| d.child(div().text_xs().text_color(rgb(MUTED)).child("Empty. Add requests above, use “Add to backlog” in the Asset Forge, or plan from your GDD.")))
                .children(items.into_iter().rev().take(60).map(|it| {
                let id = it.id;
                let st = it.status;
                let idea = it.idea_id.clone();
                let first = it.prompt.lines().next().unwrap_or_default().to_owned();
                div()
                    .p_1()
                    .rounded_md()
                    .border_1()
                    .border_color(rgb(BORDER))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_1()
                            .child(chip(format!("#{id}"), MUTED))
                            .child(chip(if st==BacklogStatus::Running {match it.note.as_deref().unwrap_or_default(){
                                n if n.starts_with("Waiting") || n.starts_with("Ready")=>"Waiting".to_string(),
                                n if n.starts_with("Draft") || n.starts_with("Prepar") || n.starts_with("Revis") || n.starts_with("Unity Systems") || n.starts_with("Recheck")=>"Planning".to_string(),
                                "Running tasks"|"Approved · starting tasks"=>"Executing".to_string(),
                                _=>"Review".to_string()
                            }}else{format!("{st:?}")}, status_color(st)))
                            .child(chip(format!("P{}", it.priority), MUTED))
                            .child(div().flex_1().min_w_0().text_xs().text_color(rgb(TEXT)).truncate().child(first))
                            .when(st == BacklogStatus::Queued, |d| {
                                d.child(button(("bl-up", id as u64), "↑", MUTED).on_click(cx.listener(move |this, _, _, cx| {
                                    if let Some(s) = this.backend.studio() {
                                        let _ = s.backlog_move(id, -1);
                                    }
                                    this.refresh_backlog();
                                    cx.notify();
                                })))
                                .child(button(("bl-dn", id as u64), "↓", MUTED).on_click(cx.listener(move |this, _, _, cx| {
                                    if let Some(s) = this.backend.studio() {
                                        let _ = s.backlog_move(id, 1);
                                    }
                                    this.refresh_backlog();
                                    cx.notify();
                                })))
                            })
                            .when(matches!(st, BacklogStatus::Failed | BacklogStatus::Skipped), |d| {
                                d.child(button(("bl-re", id as u64), "↻ Re-queue", ACCENT).on_click(cx.listener(move |this, _, _, cx| {
                                    if let Some(s) = this.backend.studio() {
                                        if let Err(e) = s.backlog_retry(id) {
                                            this.backend.log(Level::Error, "backlog", format!("{e:#}"));
                                        }
                                    }
                                    this.refresh_backlog();
                                    cx.notify();
                                })))
                            })
                            .when(st != BacklogStatus::Running, |d| {
                                d.child(button(("bl-rm", id as u64), "✕", ERR).on_click(cx.listener(move |this, _, _, cx| {
                                    if let Some(s) = this.backend.studio() {
                                        if let Err(e) = s.backlog_remove(id) {
                                            this.backend.log(Level::Error, "backlog", format!("{e:#}"));
                                        }
                                    }
                                    this.refresh_backlog();
                                    cx.notify();
                                })))
                            })
                            .when_some(idea.clone(), |d, idea| {
                                d.child(button(SharedString::from(format!("bl-open-{id}")), "Open", ACCENT).on_click(cx.listener(move |this, _, _, cx| {
                                    this.model.selected_idea = Some(idea.clone());
                                    this.tab = Tab::Blueprint;
                                    this.refresh_lists();
                                    cx.notify();
                                })))
                            }),
                    )
                    .when_some(it.note.clone(), |d, n| d.child(div().text_xs().text_color(rgb(status_color(st))).child(n)))
            })))
            .child(sections.panel("Scheduling")
                .child(div().text_xs().text_color(rgb(MUTED)).child(
                "Queue requests and let the studio work through them while you do something else. Autopilot respects rate limits (it waits), never pushes, and stops at anything that needs you unless a policy below allows it.",
            ))
                .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(primary("ap-toggle", if ap.enabled { "■ Autopilot ON — click to stop" } else { "▶ Start autopilot" }, if ap.enabled { WARN } else { OK }).on_click(cx.listener(|this, _, _, cx| {
                        this.toggle_autopilot(cx);
                        cx.notify();
                    })))
                    .child(div().flex_1().text_xs().text_color(rgb(if ap.enabled { ACCENT } else { MUTED })).truncate().child(if ap.enabled { detail } else { format!("off · {queued} queued") })),
            )
                .children(ap_estimate))
            .child(sections.panel("Automation rules")
                .child(div().flex().flex_col().gap_1().children(policies))
                .child(div().text_xs().text_color(rgb(MUTED)).child(format!(
                "{} executing at once. Script and asset counts do not limit approval. Planning shares the agent limit. Use “Depends on: #3” or “Depends on: #3/task-id” in a request.",
                ap.max_parallel_features
            ))))
            .child(sections.panel("Session report")
                .child(button("rep-now", "Write report now (Docs/Reports/)", ACCENT).on_click(cx.listener(|this, _, _, cx| {
                this.write_report_now();
                cx.notify();
            })))
                .when_some(report, |d, (path, md)| {
                d.child(div().text_xs().text_color(rgb(MUTED)).child(path)).child(div().p_1().rounded_md().bg(rgb(BG)).font_family(MONO).text_xs().text_color(rgb(TEXT)).child(md))
            }))
    }
}
