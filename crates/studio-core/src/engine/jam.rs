//! Engine side of game jam mode ([`crate::jam`]): ask the ideation agent for a scope-cut plan,
//! queue it in the backlog (must-haves first), track the schedule, apply approved cuts, and
//! write the plan / retrospective under `Docs/Jams/`.
//!
//! The machine-config preset (autopilot, jam budget) is applied and restored by the app, which
//! owns `config.toml`; the engine only stores what to restore in the jam state. Submission is
//! never automatic: it goes through the Ship tab's publish flow and its confirmation.

use super::*;
use crate::jam::{self, CheckItem, ItemProgress, JamItem, JamPlan, JamSettings, JamState, MilestoneAt, SavedConfig, ScheduleStatus, Tier};
use serde::Serialize;

const JAM_KEY: &str = "jam:current";

/// Everything the Jam tab / countdown banner shows.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct JamView {
    pub state: JamState,
    pub schedule: Vec<MilestoneAt>,
    pub current: usize,
    pub status: ScheduleStatus,
    pub proposals: Vec<jam::CutProposal>,
    pub items: Vec<(JamItem, Option<BacklogStatus>)>,
    pub checklist: Vec<CheckItem>,
    /// What the autopilot's Tier-1 auto-approval should be right now (must-haves only).
    pub want_auto_approve: bool,
}

fn date_slug(ms: i64, theme: &str) -> String {
    let date = jiff::Timestamp::from_millisecond(ms).map(|t| t.to_zoned_datetime(jiff::tz::TimeZone::system()).strftime("%Y-%m-%d").to_string()).unwrap_or_else(|_| "jam".into());
    let t: String = theme.chars().map(|c| if c.is_ascii_alphanumeric() { c.to_ascii_lowercase() } else { '-' }).collect();
    let t = t.split('-').filter(|s| !s.is_empty()).take(6).collect::<Vec<_>>().join("-");
    if t.is_empty() { date } else { format!("{date}-{t}") }
}

impl Studio {
    pub fn jam(&self) -> Option<JamState> {
        self.db.meta_get(JAM_KEY).ok().flatten().and_then(|s| serde_json::from_str(&s).ok())
    }

    fn save_jam(&self, s: &JamState) -> Result<()> {
        self.db.meta_set(JAM_KEY, &serde_json::to_string(s)?)
    }

    /// Folder for this jam's plan and retrospective (`Docs/Jams/<date>-<theme>/`).
    pub fn jam_dir(&self, s: &JamState) -> PathBuf {
        self.paths.root.join("Docs/Jams").join(date_slug(s.started_ms, &s.settings.theme))
    }

    /// Plan the jam with the ideation agent and queue it. The app applies the autopilot preset
    /// right after (and calls [`Self::jam_set_saved`] with what to restore).
    pub async fn start_jam(self: Arc<Self>, settings: JamSettings) -> Result<JamState> {
        settings.validate()?;
        if self.jam().is_some_and(|j| j.finished_ms.is_none()) {
            bail!("a jam is already running — end it first");
        }
        self.log(Level::Info, "jam", format!("planning a {} h jam for \"{}\"…", settings.duration_hours, settings.theme));
        let out = self.structured_turns(Role::IdeationGeneralist, "jam-plan", &[jam::plan_prompt(&settings)], jam::plan_schema()).await?;
        let plan: JamPlan = serde_json::from_value(out.into_iter().next().context("no plan returned")?).context("reading the jam plan")?;
        plan.validate()?;
        let mut state = JamState::new(settings, plan, crate::db::now_ms());
        for (tier, items) in [(Tier::Must, state.plan.must_haves.clone()), (Tier::Nice, state.plan.nice_to_haves.clone())] {
            for it in items {
                let labels = vec!["jam".to_owned(), tier.label().to_owned()];
                let id = self.db.backlog_add(&jam::backlog_prompt(&state.settings.theme, tier, &it), &labels, &[], if tier == Tier::Must { 1 } else { 3 })?;
                state.items.push(JamItem { backlog_id: id, title: it.title.clone(), tier, estimate_minutes: it.estimate_minutes.max(5), cut: false });
            }
        }
        let dir = self.jam_dir(&state);
        std::fs::create_dir_all(&dir)?;
        std::fs::write(dir.join("PLAN.md"), state.plan.to_markdown(&state.settings))?;
        let controls = self.paths.root.join("Docs/CONTROLS.md");
        if !controls.exists() && !state.plan.controls.trim().is_empty() {
            std::fs::write(&controls, format!("# Controls\n\n{}\n", state.plan.controls.trim()))?;
        }
        self.save_jam(&state)?;
        self.log(Level::Info, "jam", format!("\"{}\": {} must-have(s), {} nice-to-have(s) queued; plan in {}", state.plan.title, state.plan.must_haves.len(), state.plan.nice_to_haves.len(), dir.display()));
        self.toast("Jam started", &format!("{} — {} h on the clock", state.plan.title, state.settings.duration_hours));
        self.wake.notify_waiters();
        Ok(state)
    }

    /// Remember the config the jam preset replaced (restored by [`Self::end_jam`]'s caller).
    pub fn jam_set_saved(&self, saved: SavedConfig) -> Result<()> {
        let mut s = self.jam().context("no jam running")?;
        if s.saved.is_none() {
            s.saved = Some(saved);
        }
        self.save_jam(&s)
    }

    fn jam_progress(&self, s: &JamState) -> Vec<ItemProgress> {
        let items = self.db.backlog_items().unwrap_or_default();
        s.items
            .iter()
            .filter_map(|i| items.iter().find(|b| b.id == i.backlog_id).map(|b| ItemProgress { backlog_id: b.id, status: b.status, started_ms: b.started_ms, finished_ms: b.finished_ms }))
            .collect()
    }

    /// Median duration of finished backlog items (any, not just this jam's): the scope cutter's yardstick.
    fn backlog_median_ms(&self) -> Option<i64> {
        let h: Vec<(i64, i64)> = self
            .db
            .backlog_items()
            .unwrap_or_default()
            .into_iter()
            .filter(|b| b.status == BacklogStatus::Done)
            .filter_map(|b| Some((b.started_ms?, b.finished_ms?)))
            .collect();
        jam::median_duration(&h)
    }

    fn jam_builds(&self, since_ms: i64) -> Vec<(String, bool)> {
        self.db
            .with(|c| {
                let mut st = c.prepare("SELECT target, ok FROM builds WHERE ts_ms>=?1 ORDER BY id")?;
                let rows = st.query_map([since_ms], |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)? != 0)))?;
                rows.collect()
            })
            .unwrap_or_default()
    }

    fn jam_checklist(&self, s: &JamState, progress: &[ItemProgress]) -> Vec<CheckItem> {
        let mut inp = jam::gather_files(&self.paths.root, s.started_ms);
        inp.builds = self.jam_builds(s.started_ms);
        let ship = self.ship_settings();
        inp.itch_configured = ship.publish.itch.configured();
        inp.version = ship.publish.version.clone();
        jam::checklist(s, progress, &inp)
    }

    pub fn jam_view(&self) -> Option<JamView> {
        let state = self.jam()?;
        let now = crate::db::now_ms();
        let progress = self.jam_progress(&state);
        let parallel = self.config().autopilot.max_parallel_features.max(1);
        let status = jam::status(&state, &progress, self.backlog_median_ms(), parallel, now);
        let proposals = if state.finished_ms.is_none() { jam::propose_cuts(&state, &progress, &status, parallel) } else { vec![] };
        let schedule = jam::schedule(&state, now);
        let current = jam::current_milestone(&schedule);
        let items = state.items.iter().map(|i| (i.clone(), progress.iter().find(|p| p.backlog_id == i.backlog_id).map(|p| p.status))).collect();
        let checklist = self.jam_checklist(&state, &progress);
        let want_auto_approve = jam::want_auto_approve(&state, &progress);
        Some(JamView { state, schedule, current, status, proposals, items, checklist, want_auto_approve })
    }

    /// Apply cuts the user approved: queued items become `skipped` ("cut by the jam scope cutter").
    pub fn jam_cut(&self, ids: &[i64]) -> Result<usize> {
        let mut s = self.jam().context("no jam running")?;
        let mut n = 0;
        for id in ids {
            let Some(item) = s.items.iter_mut().find(|i| i.backlog_id == *id) else { continue };
            if self.db.backlog_item(*id)?.is_some_and(|b| b.status == BacklogStatus::Queued) {
                self.db.backlog_set_status(*id, BacklogStatus::Skipped, None, Some("cut by the jam scope cutter"))?;
                item.cut = true;
                n += 1;
            }
        }
        self.save_jam(&s)?;
        if n > 0 {
            self.log(Level::Info, "jam", format!("cut {n} item(s) to stay on schedule"));
        }
        Ok(n)
    }

    /// Don't propose these again.
    pub fn jam_dismiss(&self, ids: &[i64]) -> Result<()> {
        let mut s = self.jam().context("no jam running")?;
        for id in ids {
            if !s.dismissed.contains(id) {
                s.dismissed.push(*id);
            }
        }
        self.save_jam(&s)
    }

    /// End the jam: queued jam items are skipped, the retrospective is written, and the config
    /// to restore is returned (the app writes it back).
    pub fn end_jam(&self) -> Result<(PathBuf, Option<SavedConfig>)> {
        let mut s = self.jam().context("no jam running")?;
        let now = crate::db::now_ms();
        for it in &s.items {
            if self.db.backlog_item(it.backlog_id)?.is_some_and(|b| b.status == BacklogStatus::Queued) {
                self.db.backlog_set_status(it.backlog_id, BacklogStatus::Skipped, None, Some("jam ended"))?;
            }
        }
        let progress = self.jam_progress(&s);
        let checks = self.jam_checklist(&s, &progress);
        let tokens = crate::budget::spend_since(&self.db, s.started_ms, None, false).unwrap_or(0);
        let builds = self.jam_builds(s.started_ms);
        let md = jam::retrospective(&s, &progress, tokens, &builds, &checks, now);
        let dir = self.jam_dir(&s);
        std::fs::create_dir_all(&dir)?;
        let path = dir.join("RETRO.md");
        std::fs::write(&path, md)?;
        s.finished_ms = Some(now);
        let saved = s.saved.take();
        let _ = self.db.meta_set(&format!("jam:history:{}", s.started_ms), &serde_json::to_string(&s)?);
        self.db.meta_delete(JAM_KEY)?;
        self.log(Level::Info, "jam", format!("jam over — retrospective in {}", path.display()));
        Ok((path, saved))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slug_is_dated_and_safe() {
        let s = date_slug(1_797_000_000_000, "Only One Button!");
        assert!(s.ends_with("-only-one-button"), "{s}");
        assert_eq!(s.len(), "2026-12-11".len() + "-only-one-button".len());
        assert!(!date_slug(0, "///").contains('/'));
    }
}
