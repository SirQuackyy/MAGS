//! Team review mode UI: the `[team]` settings (Ship tab → GitHub) and the per-feature panel
//! (blueprint PR, asset PR, feature PR status with Refresh / Owner override).
//!
//! Outward-facing: while team review is ON, the studio pushes `studio/<idea>/{blueprint,assets}`
//! branches, opens review PRs, requests reviewers and posts comments on them with **your own**
//! `gh` / `git` credentials. Nothing is pushed or posted while it is off.

use super::StudioApp;
use crate::widgets::{button, chip, primary, section, theme::*, TextInput};
use gpui::{div, prelude::*, rgb, Context, Entity};
use std::path::PathBuf;
use studio_core::events::Level;
use studio_core::team_review::{self as tr, OnChangesRequested, PrSnapshot, ReviewOutcome, TeamSettings};

pub struct TeamUi {
    pub loaded_for: Option<PathBuf>,
    pub enabled: bool,
    pub allow_self: bool,
    pub revise: bool,
    pub merge_doc: bool,
    pub draft: bool,
    pub reviewers: Entity<TextInput>,
    pub required: Entity<TextInput>,
    /// Idea waiting for the "merge without team approval?" confirmation.
    pub confirm_override: Option<String>,
}

impl TeamUi {
    pub fn new(cx: &mut Context<StudioApp>) -> Self {
        Self {
            loaded_for: None,
            enabled: false,
            allow_self: true,
            revise: true,
            merge_doc: false,
            draft: true,
            reviewers: cx.new(|cx| TextInput::new(cx, "Reviewers (GitHub logins, comma separated; empty = anyone with write access)", false)),
            required: cx.new(|cx| TextInput::new(cx, "Required approvals (1)", false)),
            confirm_override: None,
        }
    }
}

fn toggle(on: bool, label: &str) -> String {
    format!("{}{label}", if on { "● " } else { "○ " })
}

fn outcome_color(o: Option<&ReviewOutcome>) -> u32 {
    match o {
        Some(ReviewOutcome::Approved { .. }) => OK,
        Some(ReviewOutcome::ChangesRequested { .. }) => WARN,
        Some(ReviewOutcome::Rejected { .. }) => ERR,
        _ => MUTED,
    }
}

fn remarks(snap: Option<&PrSnapshot>) -> gpui::Div {
    let Some(s) = snap else { return div() };
    div().flex().flex_col().gap_1().children(s.remarks.iter().rev().take(6).map(|r| {
        let color = match r.kind.as_str() {
            "APPROVED" => OK,
            "CHANGES_REQUESTED" => WARN,
            "DISMISSED" => MUTED,
            _ => TEXT,
        };
        div()
            .pl_2()
            .border_l_2()
            .border_color(rgb(color))
            .child(div().text_xs().text_color(rgb(color)).child(format!("@{} · {}", r.login, r.kind.to_lowercase().replace('_', " "))))
            .when(!r.body.is_empty(), |d| d.child(div().text_xs().text_color(rgb(TEXT)).child(r.body.chars().take(300).collect::<String>())))
    }))
}

impl StudioApp {
    fn team_load(&mut self, cx: &mut Context<Self>) {
        let Some(s) = self.backend.studio() else { return };
        if self.team.loaded_for.as_deref() == Some(s.paths.root.as_path()) {
            return;
        }
        self.team.loaded_for = Some(s.paths.root.clone());
        let t = s.team_settings();
        self.team.enabled = t.enabled;
        self.team.allow_self = t.allow_self_approval;
        self.team.revise = t.on_changes_requested == OnChangesRequested::Revise;
        self.team.merge_doc = t.merge_blueprint_doc;
        self.team.draft = t.draft;
        let (r, n) = (t.reviewers.join(", "), t.required_approvals.to_string());
        self.team.reviewers.update(cx, |i, _| i.text = r);
        self.team.required.update(cx, |i, _| i.text = n);
    }

    fn team_form(&self, cx: &Context<Self>) -> anyhow::Result<TeamSettings> {
        let req = self.team.required.read(cx).text.trim().to_owned();
        let t = TeamSettings {
            enabled: self.team.enabled,
            reviewers: TeamSettings::parse_reviewers(&self.team.reviewers.read(cx).text),
            required_approvals: if req.is_empty() { 1 } else { req.parse().map_err(|_| anyhow::anyhow!("required approvals must be a number"))? },
            allow_self_approval: self.team.allow_self,
            on_changes_requested: if self.team.revise { OnChangesRequested::Revise } else { OnChangesRequested::Reject },
            merge_blueprint_doc: self.team.merge_doc,
            draft: self.team.draft,
        };
        t.validate()?;
        Ok(t)
    }

    fn team_save(&mut self, cx: &Context<Self>) {
        let Some(s) = self.backend.studio() else { return };
        match self.team_form(cx).and_then(|t| s.save_team_settings(&t)) {
            Ok(()) => {}
            Err(e) => {
                self.backend.log(Level::Error, "team", format!("{e:#}"));
                // keep the form in sync with what is actually saved
                self.team.enabled = s.team_settings().enabled;
            }
        }
    }

    /// `[team]` settings, shown in the Ship tab's GitHub section.
    pub(super) fn team_settings_box(&mut self, cx: &mut Context<Self>) -> gpui::Div {
        self.team_load(cx);
        let flag = |id: &'static str, on: bool, label: &str, f: fn(&mut TeamUi), cx: &mut Context<Self>| {
            button(id, toggle(on, label), if on { ACCENT } else { MUTED }).on_click(cx.listener(move |this, _, _, cx| {
                f(&mut this.team);
                this.team_save(cx);
                cx.notify();
            }))
        };
        div()
            .flex()
            .flex_col()
            .gap_1()
            .child(section("TEAM REVIEW (GitHub PR reviews)"))
            .child(div().flex().gap_1().child(div().flex_1().child(self.team.reviewers.clone())).child(div().w_32().child(self.team.required.clone())))
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap_1()
                    .child(flag("tm-on", self.team.enabled, "Team review", |t| t.enabled = !t.enabled, cx))
                    .child(flag("tm-self", self.team.allow_self, "My /approve counts", |t| t.allow_self = !t.allow_self, cx))
                    .child(flag("tm-revise", self.team.revise, if self.team.revise { "Changes requested → revise" } else { "Changes requested → reject" }, |t| t.revise = !t.revise, cx))
                    .child(flag("tm-doc", self.team.merge_doc, "Merge approved blueprint docs", |t| t.merge_doc = !t.merge_doc, cx))
                    .child(flag("tm-draft", self.team.draft, "Draft PRs", |t| t.draft = !t.draft, cx))
                    .child(button("tm-save", "Save reviewers", ACCENT).on_click(cx.listener(|this, _, _, cx| {
                        this.team_save(cx);
                        cx.notify();
                    }))),
            )
            .child(div().text_xs().text_color(rgb(if self.team.enabled { WARN } else { MUTED })).child(
                "While team review is ON the studio pushes studio/<idea>/blueprint and studio/<idea>/assets branches to origin, opens review PRs, requests the reviewers and comments on those PRs — with your own `gh auth login` and git credentials. Blueprints are approved by PR reviews (or `/approve`), assets by `/approve #id`, `/reject #id reason`, `/send-back #id feedback`, `/approve-all` comments, and \"Merge into my project\" waits for the feature PR's approval. The studio's own buttons remain as an owner override, recorded on the PR. Nothing is pushed or posted while it is off.",
            ))
    }

    /// Team review status for the selected feature (blueprint card).
    pub(super) fn team_panel(&self, idea: &str, cx: &mut Context<Self>) -> gpui::Div {
        let Some(s) = self.backend.studio() else { return div() };
        let team = s.team_settings();
        let bp = s.team_blueprint(idea);
        let assets = s.team_assets(idea);
        let feature = s.team_feature_pr(idea);
        if !team.enabled && bp.is_none() && assets.is_none() && feature.is_none() {
            return div();
        }
        let err = s.team_error(idea);
        let merge_ready = s.db.meta_get(&format!("merge-done:{idea}")).ok().flatten().is_some()
            && s.main_merge_commit(idea).is_none()
            && matches!(s.main_merge_revert(idea), Ok(None));
        let refresh = {
            let idea = idea.to_owned();
            button("tm-refresh", "↻ Refresh from GitHub", ACCENT).on_click(cx.listener(move |this, _, _, _| {
                if let Some(s) = this.backend.studio() {
                    let idea = idea.clone();
                    this.backend.spawn("team", async move { s.team_refresh(Some(idea)).await });
                }
            }))
        };
        let confirming = self.team.confirm_override.as_deref() == Some(idea);
        div()
            .flex()
            .flex_col()
            .gap_1()
            .child(section(if team.enabled { "TEAM REVIEW" } else { "TEAM REVIEW (off)" }))
            .when_some(bp, |d, r| {
                let o = r.snapshot.as_ref().and_then(|s| s.outcome.clone());
                let status = match (&r.resolved, r.closed) {
                    (Some(res), _) => format!("{} ({})", res.decision, if res.source == "owner" { "owner override" } else { "team" }),
                    (None, true) => "closed on GitHub without a decision — decide here".into(),
                    (None, false) if r.revising => "revision being drafted…".into(),
                    _ => o.as_ref().map(|o| o.label()).unwrap_or_else(|| "waiting for reviews".into()),
                };
                d.child(div().flex().gap_1().items_center().child(chip(format!("Blueprint PR #{} · rev {}", r.number, r.revision), ACCENT)).child(div().text_xs().text_color(rgb(outcome_color(o.as_ref()))).child(status)))
                    .child(div().text_xs().text_color(rgb(MUTED)).child(r.url.clone()))
                    .when(r.resolved.is_none() && !r.closed, |d| d.child(div().text_xs().text_color(rgb(MUTED)).child("Approving / rejecting with the buttons above is an owner override — it is recorded on the PR.")))
                    .child(remarks(r.snapshot.as_ref()))
            })
            .when_some(assets, |d, a| {
                let pending = a.posted.len().saturating_sub(a.log.len());
                d.child(div().flex().gap_1().items_center().child(chip(format!("Asset PR #{}", a.number), ACCENT)).child(div().text_xs().text_color(rgb(if a.closed { OK } else { MUTED })).child(if a.closed {
                    "all posted assets decided".to_owned()
                } else {
                    format!("{} posted · {} decided via review · ~{pending} waiting", a.posted.len(), a.log.len())
                })))
                .children(a.log.iter().rev().take(8).map(|l| div().text_xs().text_color(rgb(TEXT)).child(format!("#{} {} by {}", l.item, l.verdict, if l.by.contains(' ') { l.by.clone() } else { format!("@{}", l.by) }))))
                .child(div().text_xs().text_color(rgb(MUTED)).child(a.url.clone()))
            })
            .when(team.enabled && merge_ready, |d| match &feature {
                None => d.child(div().text_xs().text_color(rgb(WARN)).child("Merge into my project waits for team approval of the feature PR — click Open PR first.")),
                Some(f) => {
                    let o = f.snapshot.as_ref().and_then(|s| s.outcome.clone());
                    d.child(div().flex().gap_1().items_center().child(chip("Feature PR", ACCENT)).child(div().text_xs().text_color(rgb(outcome_color(o.as_ref()))).child(
                        if f.override_ms.is_some() { "owner override".to_owned() } else { o.as_ref().map(|o| o.label()).unwrap_or_else(|| "not checked yet — Refresh".into()) },
                    )))
                    .child(div().text_xs().text_color(rgb(MUTED)).child(f.url.clone()))
                    .child(remarks(f.snapshot.as_ref()))
                }
            })
            .when_some(err, |d, e| d.child(div().text_xs().text_color(rgb(ERR)).child(format!("Last sync error: {e}"))))
            .when(team.enabled, |d| {
                d.child(
                    div()
                        .flex()
                        .gap_1()
                        .child(refresh)
                        .when(merge_ready && !confirming && !feature.as_ref().is_some_and(|f| f.approved()), |d| {
                            let idea = idea.to_owned();
                            d.child(button("tm-override", "Owner override & merge…", WARN).on_click(cx.listener(move |this, _, _, cx| {
                                this.team.confirm_override = Some(idea.clone());
                                cx.notify();
                            })))
                        })
                        .when(confirming, |d| {
                            let idea = idea.to_owned();
                            d.child(div().text_xs().text_color(rgb(WARN)).child("Merge without the team's approval? This is logged and commented on the PR."))
                                .child(primary("tm-ov-yes", "Merge anyway", WARN).on_click(cx.listener(move |this, _, _, cx| {
                                    this.team.confirm_override = None;
                                    if let Some(s) = this.backend.studio() {
                                        match s.team_override_merge(&idea) {
                                            Ok(_) => this.model.ideas.entry(idea.clone()).or_default().merged_commit = s.main_merge_commit(&idea),
                                            Err(e) => this.backend.log(Level::Error, "team", format!("{e:#}")),
                                        }
                                        this.uncommitted = studio_core::bootstrap::uncommitted_changes(&s.paths.root);
                                    }
                                    cx.notify();
                                })))
                                .child(button("tm-ov-no", "Cancel", MUTED).on_click(cx.listener(|this, _, _, cx| {
                                    this.team.confirm_override = None;
                                    cx.notify();
                                })))
                        }),
                )
            })
            .child(div().text_xs().text_color(rgb(MUTED)).child(format!("Reviewers: {} · {} approval(s) needed", if team.reviewers.is_empty() { "anyone with write access".to_owned() } else { tr::at_list(&team.reviewers) }, team.required_approvals)))
    }
}
