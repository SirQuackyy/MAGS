//! Jam tab + countdown banner: start a game jam (theme, duration, platforms, constraints), watch
//! the milestones, approve scope cuts, work through the submission checklist, and end the jam
//! with a retrospective. "Submit" opens the Ship tab — publishing always goes through its own
//! explicit confirmation.

use super::{StudioApp, Tab};
use crate::widgets::{button, chip, dot, primary, section, theme::*, TextInput};
use gpui::{div, prelude::*, px, relative, rgb, AnyElement, Context, Entity, SharedString};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use studio_core::build_targets::BuildTarget;
use studio_core::db::BacklogStatus;
use studio_core::engine::jam::JamView;
use studio_core::events::Level;
use studio_core::jam::{self, JamSettings, JamState, Milestone};

pub struct JamUi {
    theme: Entity<TextInput>,
    hours: Entity<TextInput>,
    constraints: Entity<TextInput>,
    budget: Entity<TextInput>,
    milestones: Entity<TextInput>,
    platforms: Vec<BuildTarget>,
    auto_approve: bool,
    auto_accept: bool,
    starting: bool,
    started: Arc<Mutex<Option<Result<JamState, String>>>>,
    error: Option<String>,
    confirm_end: bool,
    cache: Option<(Instant, Option<JamView>)>,
}

fn input(cx: &mut Context<StudioApp>, placeholder: &str, value: &str) -> Entity<TextInput> {
    cx.new(|cx| {
        let mut t = TextInput::new(cx, placeholder, false);
        t.text = value.to_owned();
        t
    })
}

fn milestones_text(ms: &[Milestone]) -> String {
    ms.iter().map(|m| format!("{} {}", m.name, m.pct)).collect::<Vec<_>>().join(", ")
}

/// "Concept 5, Playable 35, …" → milestones.
pub fn parse_milestones(s: &str) -> Result<Vec<Milestone>, String> {
    let mut out = vec![];
    for part in s.split(',').map(str::trim).filter(|p| !p.is_empty()) {
        let (name, pct) = part.rsplit_once(' ').ok_or_else(|| format!("`{part}`: write it as `Name percent`"))?;
        let pct: u8 = pct.trim_end_matches('%').parse().map_err(|_| format!("`{part}`: `{pct}` is not a percentage"))?;
        out.push(Milestone { name: name.trim().to_owned(), pct });
    }
    jam::validate_milestones(&out).map_err(|e| format!("{e:#}"))?;
    Ok(out)
}

pub fn fmt_left(ms: i64) -> String {
    let m = ms.max(0) / 60_000;
    let (d, h, mm) = (m / 1440, (m / 60) % 24, m % 60);
    if d > 0 {
        format!("{d}d {h}h {mm:02}m")
    } else {
        format!("{h}h {mm:02}m")
    }
}

impl JamUi {
    pub fn new(cx: &mut Context<StudioApp>) -> Self {
        let d = JamSettings::default();
        Self {
            theme: input(cx, "Jam theme (e.g. \"Only one button\")", ""),
            hours: input(cx, "Duration in hours", "48"),
            constraints: input(cx, "Rules / constraints (optional)", ""),
            budget: input(cx, "Jam token budget (e.g. 30M) — empty = keep current caps", ""),
            milestones: input(cx, "Milestones", &milestones_text(&d.milestones)),
            platforms: d.platforms,
            auto_approve: false,
            auto_accept: false,
            starting: false,
            started: Default::default(),
            error: None,
            confirm_end: false,
            cache: None,
        }
    }
}

impl StudioApp {
    /// Cached jam view (refreshed every 5 s — it scans Marketing/ and Assets/ for the checklist).
    fn jam_view_cached(&mut self, force: bool) -> Option<JamView> {
        let fresh = self.jam_ui.cache.as_ref().is_some_and(|(t, _)| t.elapsed() < Duration::from_secs(5));
        if force || !fresh {
            let v = self.backend.studio().and_then(|s| s.jam_view());
            self.jam_ui.cache = Some((Instant::now(), v));
        }
        self.jam_ui.cache.as_ref().and_then(|(_, v)| v.clone())
    }

    fn start_jam(&mut self, cx: &mut Context<Self>) {
        let Some(s) = self.backend.studio() else {
            self.jam_ui.error = Some("open a project first".into());
            return;
        };
        let read = |e: &Entity<TextInput>, cx: &mut Context<Self>| e.read(cx).text.trim().to_owned();
        let hours = read(&self.jam_ui.hours, cx);
        let Ok(duration_hours) = hours.parse::<f64>() else {
            self.jam_ui.error = Some(format!("duration `{hours}` is not a number of hours"));
            return;
        };
        let milestones = match parse_milestones(&read(&self.jam_ui.milestones, cx)) {
            Ok(m) => m,
            Err(e) => {
                self.jam_ui.error = Some(e);
                return;
            }
        };
        let token_budget = match studio_core::budget::parse_tokens(&read(&self.jam_ui.budget, cx)) {
            Ok(b) => b,
            Err(e) => {
                self.jam_ui.error = Some(format!("jam budget: {e}"));
                return;
            }
        };
        let settings = JamSettings {
            theme: read(&self.jam_ui.theme, cx),
            duration_hours,
            platforms: self.jam_ui.platforms.clone(),
            constraints: read(&self.jam_ui.constraints, cx),
            milestones,
            auto_approve_must_haves: self.jam_ui.auto_approve,
            auto_accept_assets: self.jam_ui.auto_accept,
            token_budget,
        };
        if let Err(e) = settings.validate() {
            self.jam_ui.error = Some(format!("{e:#}"));
            return;
        }
        self.jam_ui.error = None;
        self.jam_ui.starting = true;
        let out = self.jam_ui.started.clone();
        self.backend.rt.spawn(async move {
            let r = s.start_jam(settings).await.map_err(|e| format!("{e:#}"));
            *out.lock().unwrap() = Some(r);
        });
    }

    /// A finished `start_jam`: apply the jam preset to the machine config and remember what to restore.
    fn poll_jam_start(&mut self) {
        let Some(r) = self.jam_ui.started.lock().unwrap().take() else { return };
        self.jam_ui.starting = false;
        match r {
            Ok(state) => {
                let mut c = self.backend.config();
                let saved = jam::apply_preset(&mut c, &state.settings);
                self.backend.save_config(c.clone());
                self.settings.draft.autopilot = c.autopilot.clone();
                self.settings.draft.budget = c.budget.clone();
                if let Some(s) = self.backend.studio() {
                    if let Err(e) = s.jam_set_saved(saved) {
                        self.backend.log(Level::Warn, "jam", format!("{e:#}"));
                    }
                }
                self.backend.log(Level::Info, "jam", "jam preset on: autopilot enabled, Quick Edit routing, keeps going after failures (your settings come back when the jam ends)");
                self.jam_ui.cache = None;
            }
            Err(e) => self.jam_ui.error = Some(e),
        }
    }

    fn end_jam(&mut self) {
        let Some(s) = self.backend.studio() else { return };
        match s.end_jam() {
            Ok((path, saved)) => {
                if let Some(saved) = saved {
                    let mut c = self.backend.config();
                    jam::restore_preset(&mut c, &saved);
                    self.backend.save_config(c.clone());
                    self.settings.draft.autopilot = c.autopilot.clone();
                    self.settings.draft.budget = c.budget.clone();
                }
                self.backend.log(Level::Info, "jam", format!("retrospective written to {} — your autopilot settings are restored", path.display()));
            }
            Err(e) => self.backend.log(Level::Error, "jam", format!("{e:#}")),
        }
        self.jam_ui.confirm_end = false;
        self.jam_ui.cache = None;
    }

    /// Keep Tier-1 auto-approval in step with "must-haves only" (only when the user ticked it).
    fn sync_jam_auto_approve(&mut self, v: &JamView) {
        if !v.state.settings.auto_approve_must_haves || v.state.finished_ms.is_some() {
            return;
        }
        let mut c = self.backend.config();
        if c.autopilot.auto_approve_blueprints != v.want_auto_approve {
            c.autopilot.auto_approve_blueprints = v.want_auto_approve;
            self.backend.save_config(c.clone());
            self.settings.draft.autopilot = c.autopilot;
            self.backend.log(
                Level::Info,
                "jam",
                if v.want_auto_approve { "auto-approving blueprints for must-haves" } else { "must-haves are through — nice-to-have blueprints wait for your approval" },
            );
        }
    }

    /// Countdown strip under the top bar while a jam runs.
    pub(super) fn jam_banner(&mut self, cx: &mut Context<Self>) -> Option<AnyElement> {
        self.poll_jam_start();
        let v = self.jam_view_cached(false)?;
        self.sync_jam_auto_approve(&v);
        let now = studio_core::db::now_ms();
        let left = v.state.ends_ms - now;
        let next = v.schedule.get(v.current).map(|m| format!("{} in {}", m.name, fmt_left(m.deadline_ms - now))).unwrap_or_default();
        let (label, color) = if left <= 0 {
            ("time's up — submit and end the jam".to_owned(), ERR)
        } else if v.status.behind {
            (format!("behind by {} — {} cut(s) proposed", fmt_left(v.status.behind_ms), v.proposals.len()), WARN)
        } else {
            ("on track".to_owned(), OK)
        };
        Some(
            div()
                .flex()
                .items_center()
                .gap_2()
                .px_2()
                .py_1()
                .bg(rgb(PANEL2))
                .border_b_1()
                .border_color(rgb(BORDER))
                .child(dot(color))
                .child(div().text_xs().font_weight(gpui::FontWeight::BOLD).text_color(rgb(TEXT)).child(format!("JAM · {} · {} left", v.state.plan.title, fmt_left(left))))
                .child(div().text_xs().text_color(rgb(MUTED)).child(next))
                .child(div().text_xs().text_color(rgb(color)).child(label))
                .child(div().flex_1())
                .child(button("jam-open", "Jam tab", ACCENT).on_click(cx.listener(|this, _, _, cx| {
                    this.tab = Tab::Jam;
                    cx.notify();
                })))
                .into_any_element(),
        )
    }

    pub(super) fn jam_tab(&mut self, cx: &mut Context<Self>) -> impl IntoElement {
        self.poll_jam_start();
        match self.jam_view_cached(false) {
            Some(v) => self.jam_running(v, cx).into_any_element(),
            None => self.jam_start_form(cx).into_any_element(),
        }
    }

    fn jam_start_form(&mut self, cx: &mut Context<Self>) -> impl IntoElement {
        let mut plats = vec![];
        for t in BuildTarget::ALL {
            let on = self.jam_ui.platforms.contains(&t);
            plats.push(button(SharedString::from(format!("jam-p-{}", t.id())), t.label(), if on { ACCENT } else { MUTED }).on_click(cx.listener(move |this, _, _, cx| {
                if let Some(i) = this.jam_ui.platforms.iter().position(|p| *p == t) {
                    this.jam_ui.platforms.remove(i);
                } else {
                    this.jam_ui.platforms.push(t);
                }
                cx.notify();
            })));
        }
        let tog = |id: &'static str, label: &'static str, on: bool, f: fn(&mut JamUi), cx: &mut Context<Self>| {
            button(id, format!("{}{label}", if on { "● " } else { "○ " }), if on { ACCENT } else { MUTED }).on_click(cx.listener(move |this, _, _, cx| {
                f(&mut this.jam_ui);
                cx.notify();
            }))
        };
        let approve = tog("jam-aa", "Auto-approve Tier-1 blueprints for must-haves", self.jam_ui.auto_approve, |u| u.auto_approve = !u.auto_approve, cx);
        let accept = tog("jam-ac", "Auto-accept assets that pass the automated gate (otherwise the asset gate stays manual)", self.jam_ui.auto_accept, |u| u.auto_accept = !u.auto_accept, cx);
        div()
            .flex()
            .flex_col()
            .gap_1()
            .child(section("GAME JAM MODE"))
            .child(div().text_xs().text_color(rgb(MUTED)).child(
                "The ideation agent plans the smallest fun game for the theme (must-haves, nice-to-haves, a cut list) and queues it in the Backlog. \
                 The autopilot works through it; a countdown tracks the milestones and proposes cuts when you fall behind — you approve every cut. \
                 Your autopilot settings are restored when the jam ends.",
            ))
            .child(self.jam_ui.theme.clone())
            .child(div().flex().gap_1().child(div().w_40().child(self.jam_ui.hours.clone())).child(div().flex_1().child(self.jam_ui.budget.clone())))
            .child(self.jam_ui.constraints.clone())
            .child(div().text_xs().text_color(rgb(MUTED)).child("Milestones (name and % of the jam, last = 100):"))
            .child(self.jam_ui.milestones.clone())
            .child(div().flex().flex_wrap().items_center().gap_1().child(div().text_xs().text_color(rgb(MUTED)).child("Target platforms:")).children(plats))
            .child(approve)
            .child(accept)
            .when_some(self.jam_ui.error.clone(), |d, e| d.child(div().text_xs().text_color(rgb(ERR)).child(e)))
            .child(if self.jam_ui.starting {
                chip("Planning the jam with the ideation agent…", ACCENT).into_any_element()
            } else {
                primary("jam-start", "Start jam", OK)
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.start_jam(cx);
                        cx.notify();
                    }))
                    .into_any_element()
            })
    }

    fn jam_running(&mut self, v: JamView, cx: &mut Context<Self>) -> impl IntoElement {
        let now = studio_core::db::now_ms();
        let total = (v.state.ends_ms - v.state.started_ms).max(1) as f32;
        let frac = ((now - v.state.started_ms) as f32 / total).clamp(0.0, 1.0);
        let mut marks = div().relative().h(px(10.)).w_full().rounded_xs().bg(rgb(PANEL2)).child(div().h_full().rounded_xs().bg(rgb(if v.status.behind { WARN } else { ACCENT })).w(relative(frac)));
        for m in &v.schedule {
            marks = marks.child(div().absolute().top_0().h_full().w(px(2.)).left(relative(m.pct as f32 / 100.0)).bg(rgb(if m.passed { MUTED } else { TEXT })));
        }
        let ms_labels = div().flex().gap_3().children(v.schedule.iter().enumerate().map(|(i, m)| {
            let c = if i == v.current { ACCENT } else if m.passed { MUTED } else { TEXT };
            div().text_xs().text_color(rgb(c)).child(format!("{} {}% · {}", m.name, m.pct, if m.passed { "passed".into() } else { format!("in {}", fmt_left(m.deadline_ms - now)) }))
        }));
        let st = &v.status;
        let status_line = format!(
            "{} item(s) left ≈ {} of agent time ({}), {} until the feature deadline{}",
            st.remaining_items,
            fmt_left(st.remaining_work_ms),
            if st.median_item_ms.is_some() { "from your backlog history" } else { "from the plan's estimates" },
            fmt_left(st.available_ms),
            if st.behind { format!(" — behind by {}", fmt_left(st.behind_ms)) } else { " — on track".into() }
        );
        let mut proposals = vec![];
        for (i, p) in v.proposals.iter().enumerate() {
            let (id1, id2) = (p.backlog_id, p.backlog_id);
            proposals.push(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(chip(p.tier.label(), if p.tier == jam::Tier::Must { ERR } else { WARN }))
                    .child(div().text_xs().text_color(rgb(TEXT)).child(p.title.clone()))
                    .child(div().text_xs().text_color(rgb(MUTED)).child(format!("saves ≈ {}", fmt_left(p.saves_ms))))
                    .child(div().flex_1())
                    .child(button(("jam-cut", i as u64), "Cut", WARN).on_click(cx.listener(move |this, _, _, cx| {
                        if let Some(s) = this.backend.studio() {
                            if let Err(e) = s.jam_cut(&[id1]) {
                                this.backend.log(Level::Error, "jam", format!("{e:#}"));
                            }
                        }
                        this.jam_ui.cache = None;
                        cx.notify();
                    })))
                    .child(button(("jam-keep", i as u64), "Keep", MUTED).on_click(cx.listener(move |this, _, _, cx| {
                        if let Some(s) = this.backend.studio() {
                            let _ = s.jam_dismiss(&[id2]);
                        }
                        this.jam_ui.cache = None;
                        cx.notify();
                    }))),
            );
        }
        let all_ids: Vec<i64> = v.proposals.iter().map(|p| p.backlog_id).collect();
        let items = v.items.iter().map(|(it, status)| {
            let (label, color) = if it.cut {
                ("cut", MUTED)
            } else {
                match status {
                    Some(BacklogStatus::Done) => ("done", OK),
                    Some(BacklogStatus::Running) => ("running", ACCENT),
                    Some(BacklogStatus::Failed) => ("failed", ERR),
                    Some(BacklogStatus::Skipped) => ("skipped", MUTED),
                    Some(BacklogStatus::Queued) => ("queued", TEXT),
                    None => ("removed", MUTED),
                }
            };
            div()
                .flex()
                .items_center()
                .gap_2()
                .child(dot(color))
                .child(div().w_20().text_xs().text_color(rgb(color)).child(label))
                .child(div().w_24().text_xs().text_color(rgb(MUTED)).child(it.tier.label()))
                .child(div().text_xs().text_color(rgb(TEXT)).child(format!("{} (~{} min)", it.title, it.estimate_minutes)))
        });
        let checks = v.checklist.iter().map(|c| {
            div()
                .flex()
                .items_center()
                .gap_2()
                .child(div().text_xs().text_color(rgb(if c.done { OK } else { WARN })).child(if c.done { "✓" } else { "○" }))
                .child(div().w_64().text_xs().text_color(rgb(TEXT)).child(c.label.clone()))
                .child(div().text_xs().text_color(rgb(MUTED)).child(c.detail.clone()))
        });
        let ready = v.checklist.iter().all(|c| c.done);
        div()
            .flex()
            .flex_col()
            .gap_1()
            .child(self.nav.sections.heading("Jam", format!("JAM — {} (theme \"{}\")", v.state.plan.title, v.state.settings.theme)))
            .child(div().text_xs().text_color(rgb(TEXT)).child(v.state.plan.pitch.clone()))
            .child(div().text_xs().text_color(rgb(MUTED)).child(format!("{} left of {} h", fmt_left(v.state.ends_ms - now), v.state.settings.duration_hours)))
            .child(marks)
            .child(ms_labels)
            .child(div().text_xs().text_color(rgb(if st.behind { WARN } else { MUTED })).child(status_line))
            .when(!proposals.is_empty(), |d| {
                d.child(self.nav.sections.heading("Scope", "SCOPE CUTTER — proposed cuts (nothing is cut until you click)"))
                    .children(proposals)
                    .child(button("jam-cut-all", "Cut all proposed", WARN).on_click(cx.listener(move |this, _, _, cx| {
                        if let Some(s) = this.backend.studio() {
                            if let Err(e) = s.jam_cut(&all_ids) {
                                this.backend.log(Level::Error, "jam", format!("{e:#}"));
                            }
                        }
                        this.jam_ui.cache = None;
                        cx.notify();
                    })))
            })
            .child(self.nav.sections.heading("Plan", "PLAN"))
            .children(items)
            .when(!v.state.plan.cut_list.is_empty(), |d| d.child(div().text_xs().text_color(rgb(MUTED)).child(format!("Left out on purpose: {}", v.state.plan.cut_list.join(" · ")))))
            .child(self.nav.sections.heading("Submission", "SUBMISSION CHECKLIST"))
            .children(checks)
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap_1()
                    .child(primary("jam-submit", if ready { "Submit… (Ship tab — you confirm the upload there)" } else { "Open Ship tab to build / publish" }, if ready { OK } else { ACCENT }).on_click(cx.listener(|this, _, _, cx| {
                        this.tab = Tab::Ship;
                        cx.notify();
                    })))
                    .child(button("jam-refresh", "Refresh", MUTED).on_click(cx.listener(|this, _, _, cx| {
                        this.jam_view_cached(true);
                        cx.notify();
                    })))
                    .child(if self.jam_ui.confirm_end {
                        primary("jam-end-yes", "End the jam now (queued items are skipped, retrospective written)", ERR)
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.end_jam();
                                cx.notify();
                            }))
                            .into_any_element()
                    } else {
                        button("jam-end", "End jam…", ERR)
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.jam_ui.confirm_end = true;
                                cx.notify();
                            }))
                            .into_any_element()
                    }),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn milestone_text_round_trip() {
        let ms = jam::default_milestones();
        assert_eq!(parse_milestones(&milestones_text(&ms)).unwrap(), ms);
        assert!(parse_milestones("Build 60, Ship 100%").is_ok());
        assert!(parse_milestones("Build sixty, Ship 100").is_err());
        assert!(parse_milestones("Ship 100, Build 50").is_err());
        assert_eq!(fmt_left(90 * 60_000), "1h 30m");
        assert_eq!(fmt_left(2 * 86_400_000 + 3_600_000), "2d 1h 00m");
        assert_eq!(fmt_left(-5), "0h 00m");
    }
}
