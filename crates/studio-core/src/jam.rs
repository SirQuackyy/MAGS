//! Game jam mode — the pure parts: settings, the milestone schedule, behind-schedule
//! detection, scope-cut proposals, the submission checklist and the retrospective.
//!
//! The engine side (`engine::jam`) asks the ideation agent for a scope-cut plan, turns it into
//! backlog items (must-haves first) and persists [`JamState`]. Nothing here publishes anything:
//! "Submit" goes through the Ship tab's publish flow and its explicit confirmation.

use crate::build_targets::BuildTarget;
use crate::config::{AutopilotConfig, StudioConfig};
use crate::db::BacklogStatus;
use anyhow::{bail, Result};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::path::Path;

/// Feature work that is still queued when the scope cutter runs without any history.
pub const DEFAULT_ITEM_MINUTES: u32 = 45;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Milestone {
    pub name: String,
    /// Deadline as % of the jam duration (cumulative, strictly increasing, last = 100).
    pub pct: u8,
}

pub fn default_milestones() -> Vec<Milestone> {
    [("Concept", 5), ("Playable", 35), ("Content", 65), ("Polish", 85), ("Submit", 100)].into_iter().map(|(n, p)| Milestone { name: n.into(), pct: p }).collect()
}

pub fn validate_milestones(ms: &[Milestone]) -> Result<()> {
    if ms.len() < 2 {
        bail!("a jam needs at least two milestones (… and Submit)");
    }
    let mut last = 0u8;
    for m in ms {
        if m.name.trim().is_empty() {
            bail!("milestone names can't be empty");
        }
        if m.pct <= last || m.pct > 100 {
            bail!("milestone `{}` at {}%: percentages must increase and stay ≤ 100", m.name, m.pct);
        }
        last = m.pct;
    }
    if last != 100 {
        bail!("the last milestone must be at 100% (the submission deadline)");
    }
    Ok(())
}

/// What the user fills in on "Start jam".
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct JamSettings {
    pub theme: String,
    pub duration_hours: f64,
    pub platforms: Vec<BuildTarget>,
    /// Jam rules / personal constraints ("one button", "no text", "art only from the CC0 library").
    pub constraints: String,
    pub milestones: Vec<Milestone>,
    /// Let the autopilot approve Tier-1 blueprints — only while must-haves remain.
    pub auto_approve_must_haves: bool,
    /// Let the autopilot accept assets whose automated gate passed (off: the asset gate stays manual).
    pub auto_accept_assets: bool,
    /// Token cap for the whole jam (applied as the autopilot run cap); `None` = keep the current cap.
    pub token_budget: Option<i64>,
}

impl Default for JamSettings {
    fn default() -> Self {
        Self {
            theme: String::new(),
            duration_hours: 48.0,
            platforms: vec![BuildTarget::Webgl, BuildTarget::host()],
            constraints: String::new(),
            milestones: default_milestones(),
            auto_approve_must_haves: false,
            auto_accept_assets: false,
            token_budget: None,
        }
    }
}

impl JamSettings {
    pub fn validate(&self) -> Result<()> {
        if self.theme.trim().is_empty() {
            bail!("enter the jam theme");
        }
        if !(self.duration_hours.is_finite() && (1.0..=24.0 * 14.0).contains(&self.duration_hours)) {
            bail!("jam duration must be between 1 hour and 14 days");
        }
        if self.platforms.is_empty() {
            bail!("pick at least one target platform");
        }
        if self.token_budget.is_some_and(|b| b <= 0) {
            bail!("the jam token budget must be positive (or empty for none)");
        }
        validate_milestones(&self.milestones)
    }
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct PlanItem {
    pub title: String,
    /// Self-contained feature request that goes into the backlog.
    pub prompt: String,
    pub estimate_minutes: u32,
}

/// The ideation agent's scope-cut plan.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct JamPlan {
    pub title: String,
    pub pitch: String,
    /// Controls text for the jam page / Docs/CONTROLS.md.
    pub controls: String,
    pub must_haves: Vec<PlanItem>,
    pub nice_to_haves: Vec<PlanItem>,
    /// Ideas deliberately left out (shown, never queued).
    pub cut_list: Vec<String>,
}

impl JamPlan {
    pub fn validate(&self) -> Result<()> {
        if self.must_haves.is_empty() {
            bail!("the jam plan has no must-haves");
        }
        for i in self.must_haves.iter().chain(&self.nice_to_haves) {
            if i.title.trim().is_empty() || i.prompt.trim().is_empty() {
                bail!("every plan item needs a title and a prompt");
            }
        }
        Ok(())
    }

    pub fn to_markdown(&self, s: &JamSettings) -> String {
        let mut md = format!("# {} — jam plan\n\nTheme: **{}** · {} h · platforms: {}\n\n{}\n\n", self.title, s.theme, s.duration_hours, s.platforms.iter().map(|p| p.label()).collect::<Vec<_>>().join(", "), self.pitch);
        if !s.constraints.trim().is_empty() {
            md.push_str(&format!("Constraints: {}\n\n", s.constraints.trim()));
        }
        let list = |title: &str, items: &[PlanItem]| {
            let mut out = format!("## {title}\n\n");
            for i in items {
                out.push_str(&format!("- **{}** (~{} min) — {}\n", i.title, i.estimate_minutes, i.prompt.lines().next().unwrap_or("")));
            }
            out.push('\n');
            out
        };
        md.push_str(&list("Must-haves (MVP)", &self.must_haves));
        md.push_str(&list("Nice-to-haves", &self.nice_to_haves));
        md.push_str("## Cut list (not planned)\n\n");
        for c in &self.cut_list {
            md.push_str(&format!("- {c}\n"));
        }
        if !self.controls.trim().is_empty() {
            md.push_str(&format!("\n## Controls\n\n{}\n", self.controls.trim()));
        }
        md
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Tier {
    Must,
    Nice,
}

impl Tier {
    pub fn label(self) -> &'static str {
        match self {
            Tier::Must => "must-have",
            Tier::Nice => "nice-to-have",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct JamItem {
    pub backlog_id: i64,
    pub title: String,
    pub tier: Tier,
    pub estimate_minutes: u32,
    pub cut: bool,
}

/// What jam mode changed in the machine config, restored when the jam ends.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SavedConfig {
    pub autopilot: AutopilotConfig,
    pub autopilot_run_cap: Option<i64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CutProposal {
    pub backlog_id: i64,
    pub title: String,
    pub tier: Tier,
    /// Work it saves (ms of agent time on one lane).
    pub saves_ms: i64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct JamState {
    pub settings: JamSettings,
    pub started_ms: i64,
    pub ends_ms: i64,
    pub plan: JamPlan,
    pub items: Vec<JamItem>,
    /// Proposals the user dismissed (not offered again).
    #[serde(default)]
    pub dismissed: Vec<i64>,
    #[serde(default)]
    pub saved: Option<SavedConfig>,
    #[serde(default)]
    pub finished_ms: Option<i64>,
}

impl JamState {
    pub fn new(settings: JamSettings, plan: JamPlan, started_ms: i64) -> Self {
        let ends_ms = started_ms + (settings.duration_hours * 3_600_000.0) as i64;
        Self { settings, started_ms, ends_ms, plan, items: vec![], dismissed: vec![], saved: None, finished_ms: None }
    }

    pub fn deadline(&self, pct: u8) -> i64 {
        self.started_ms + ((self.ends_ms - self.started_ms) as f64 * pct as f64 / 100.0) as i64
    }

    /// Feature work should be done by the "Content" milestone (else the last one at ≤ 75 %, else
    /// 65 %): the rest of the jam is polish and submission.
    pub fn feature_deadline_ms(&self) -> i64 {
        let ms = &self.settings.milestones;
        let pct = ms
            .iter()
            .find(|m| m.name.eq_ignore_ascii_case("content"))
            .or_else(|| ms.iter().rev().find(|m| m.pct <= 75))
            .map(|m| m.pct)
            .unwrap_or(65);
        self.deadline(pct)
    }
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MilestoneAt {
    pub name: String,
    pub pct: u8,
    pub deadline_ms: i64,
    pub passed: bool,
}

pub fn schedule(state: &JamState, now_ms: i64) -> Vec<MilestoneAt> {
    state.settings.milestones.iter().map(|m| {
        let d = state.deadline(m.pct);
        MilestoneAt { name: m.name.clone(), pct: m.pct, deadline_ms: d, passed: now_ms >= d }
    }).collect()
}

/// Index of the milestone being worked towards (the first whose deadline is still ahead).
pub fn current_milestone(sched: &[MilestoneAt]) -> usize {
    sched.iter().position(|m| !m.passed).unwrap_or(sched.len().saturating_sub(1))
}

/// Backlog status of one jam item (from the db).
#[derive(Debug, Clone, PartialEq)]
pub struct ItemProgress {
    pub backlog_id: i64,
    pub status: BacklogStatus,
    pub started_ms: Option<i64>,
    pub finished_ms: Option<i64>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ScheduleStatus {
    pub now_ms: i64,
    pub time_left_ms: i64,
    pub feature_deadline_ms: i64,
    pub remaining_items: usize,
    /// Estimated feature work left, divided over the parallel feature lanes.
    pub remaining_work_ms: i64,
    /// Time until the feature deadline.
    pub available_ms: i64,
    pub behind_ms: i64,
    pub behind: bool,
    /// Median duration of finished backlog items (`None` = no history; plan estimates used).
    pub median_item_ms: Option<i64>,
}

/// Median of finished `(started, finished)` durations.
pub fn median_duration(history: &[(i64, i64)]) -> Option<i64> {
    let mut v: Vec<i64> = history.iter().map(|(s, f)| f - s).filter(|d| *d > 0).collect();
    if v.is_empty() {
        return None;
    }
    v.sort_unstable();
    let n = v.len();
    Some(if n % 2 == 1 { v[n / 2] } else { (v[n / 2 - 1] + v[n / 2]) / 2 })
}

fn item_estimate(item: &JamItem, median: Option<i64>) -> i64 {
    median.unwrap_or_else(|| item.estimate_minutes.max(5) as i64 * 60_000)
}

fn progress_of(p: &[ItemProgress], id: i64) -> Option<&ItemProgress> {
    p.iter().find(|x| x.backlog_id == id)
}

/// Is the jam behind schedule? Remaining (not cut, queued or running) items × their expected
/// duration, spread over `parallel` lanes, vs the time left until the feature deadline.
pub fn status(state: &JamState, progress: &[ItemProgress], median: Option<i64>, parallel: usize, now_ms: i64) -> ScheduleStatus {
    let mut remaining_items = 0;
    let mut work = 0i64;
    for it in state.items.iter().filter(|i| !i.cut) {
        let Some(p) = progress_of(progress, it.backlog_id) else { continue };
        let est = item_estimate(it, median);
        match p.status {
            BacklogStatus::Queued => {
                remaining_items += 1;
                work += est;
            }
            BacklogStatus::Running => {
                remaining_items += 1;
                let elapsed = p.started_ms.map(|s| (now_ms - s).max(0)).unwrap_or(0);
                work += (est - elapsed).max(est / 4);
            }
            _ => {}
        }
    }
    let lanes = parallel.max(1) as i64;
    let remaining_work_ms = (work + lanes - 1) / lanes;
    let feature_deadline_ms = state.feature_deadline_ms();
    let available_ms = (feature_deadline_ms - now_ms).max(0);
    let behind_ms = (remaining_work_ms - available_ms).max(0);
    ScheduleStatus {
        now_ms,
        time_left_ms: (state.ends_ms - now_ms).max(0),
        feature_deadline_ms,
        remaining_items,
        remaining_work_ms,
        available_ms,
        behind_ms,
        behind: remaining_items > 0 && behind_ms > 0,
        median_item_ms: median,
    }
}

/// Cuts that would bring the jam back on schedule: queued (never running) items, nice-to-haves
/// before must-haves, the last-planned first within a tier, until the saved work covers the
/// deficit. Dismissed items are not offered again.
pub fn propose_cuts(state: &JamState, progress: &[ItemProgress], st: &ScheduleStatus, parallel: usize) -> Vec<CutProposal> {
    if !st.behind {
        return vec![];
    }
    let lanes = parallel.max(1) as i64;
    let mut need = st.behind_ms * lanes;
    let queued = |i: &&JamItem| !i.cut && !state.dismissed.contains(&i.backlog_id) && progress_of(progress, i.backlog_id).is_some_and(|p| p.status == BacklogStatus::Queued);
    let mut out = vec![];
    for tier in [Tier::Nice, Tier::Must] {
        for it in state.items.iter().rev().filter(|i| i.tier == tier).filter(queued) {
            if need <= 0 {
                return out;
            }
            let saves = item_estimate(it, st.median_item_ms);
            need -= saves;
            out.push(CutProposal { backlog_id: it.backlog_id, title: it.title.clone(), tier, saves_ms: saves });
        }
    }
    out
}

/// Should the autopilot auto-approve blueprints right now? Only if the user ticked it and a
/// must-have is still queued or running (nice-to-haves always get a human Tier-1 look).
pub fn want_auto_approve(state: &JamState, progress: &[ItemProgress]) -> bool {
    state.settings.auto_approve_must_haves
        && state.finished_ms.is_none()
        && state.items.iter().filter(|i| i.tier == Tier::Must && !i.cut).any(|i| progress_of(progress, i.backlog_id).is_some_and(|p| matches!(p.status, BacklogStatus::Queued | BacklogStatus::Running)))
}

/// Jam preset: autopilot on, Quick Edit routing, keep going after a failure, the jam budget as
/// the autopilot run cap; Tier-1 auto-approval starts off and follows [`want_auto_approve`];
/// assets stay manual unless ticked. Returns what to restore afterwards.
pub fn apply_preset(cfg: &mut StudioConfig, s: &JamSettings) -> SavedConfig {
    let saved = SavedConfig { autopilot: cfg.autopilot.clone(), autopilot_run_cap: cfg.budget.autopilot_run_cap };
    cfg.autopilot.enabled = true;
    cfg.autopilot.quick_edit_auto = true;
    cfg.autopilot.stop_on_failure = false;
    cfg.autopilot.auto_approve_blueprints = s.auto_approve_must_haves;
    cfg.autopilot.auto_accept_passing_assets = s.auto_accept_assets;
    if s.token_budget.is_some() {
        cfg.budget.autopilot_run_cap = s.token_budget;
    }
    saved
}

pub fn restore_preset(cfg: &mut StudioConfig, saved: &SavedConfig) {
    cfg.autopilot = saved.autopilot.clone();
    cfg.budget.autopilot_run_cap = saved.autopilot_run_cap;
}

// ------------------------------------------------------------------ submission checklist

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CheckItem {
    pub id: String,
    pub label: String,
    pub done: bool,
    pub detail: String,
}

/// Facts the checklist is computed from (gathered from the db / project folder).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ChecklistInputs {
    /// `(target id — possibly `id@runner`, ok)` for builds since the jam started.
    pub builds: Vec<(String, bool)>,
    pub itch_configured: bool,
    pub version: String,
    /// Screenshots / GIFs / videos under Marketing/ or Docs/Screenshots changed since the start.
    pub media: usize,
    pub has_gif: bool,
    pub controls_text: bool,
    /// Licence / provenance sidecars under Assets/ whose asset is not named in Docs/CREDITS.md.
    pub credits_missing: Vec<String>,
    pub credits_file: bool,
}

pub fn checklist(state: &JamState, progress: &[ItemProgress], inp: &ChecklistInputs) -> Vec<CheckItem> {
    let mut out = vec![];
    for t in &state.settings.platforms {
        let ok = inp.builds.iter().any(|(id, ok)| *ok && (id == t.id() || id.starts_with(&format!("{}@", t.id()))));
        out.push(CheckItem {
            id: format!("build-{}", t.id()),
            label: format!("{} build", t.label()),
            done: ok,
            detail: if ok { "built during the jam".into() } else { format!("build {} (Ship tab){}", t.label(), if *t == BuildTarget::Webgl { " — itch.io plays it in the browser" } else { "" }) },
        });
    }
    let open_must: Vec<&JamItem> = state
        .items
        .iter()
        .filter(|i| i.tier == Tier::Must && !i.cut)
        .filter(|i| progress_of(progress, i.backlog_id).is_none_or(|p| !matches!(p.status, BacklogStatus::Done)))
        .collect();
    out.push(CheckItem {
        id: "must-haves".into(),
        label: "Must-haves done (or cut)".into(),
        done: open_must.is_empty(),
        detail: if open_must.is_empty() { "all done".into() } else { open_must.iter().map(|i| i.title.as_str()).collect::<Vec<_>>().join(", ") },
    });
    out.push(CheckItem {
        id: "itch-page".into(),
        label: "itch.io page (user / game in Ship → Publish)".into(),
        done: inp.itch_configured,
        detail: if inp.itch_configured { "configured".into() } else { "create the game page on itch.io, then fill [publish.itch] user and game".into() },
    });
    out.push(CheckItem {
        id: "version".into(),
        label: "Version set".into(),
        done: !inp.version.trim().is_empty(),
        detail: if inp.version.trim().is_empty() { "set a version (e.g. 1.0.0-jam) in Ship → Publish".into() } else { inp.version.clone() },
    });
    out.push(CheckItem {
        id: "media".into(),
        label: "Screenshots / GIF".into(),
        done: inp.media >= 3,
        detail: format!("{} image(s){} under Marketing/ — jam pages want 3–5 screenshots and a GIF (Store kit)", inp.media, if inp.has_gif { " incl. a GIF" } else { "" }),
    });
    out.push(CheckItem {
        id: "controls".into(),
        label: "Controls text".into(),
        done: inp.controls_text,
        detail: if inp.controls_text { "Docs/CONTROLS.md".into() } else { "write Docs/CONTROLS.md (the plan's controls are a starting point)".into() },
    });
    out.push(CheckItem {
        id: "credits".into(),
        label: "Credits & licences".into(),
        done: inp.credits_file && inp.credits_missing.is_empty(),
        detail: if !inp.credits_file {
            "Docs/CREDITS.md is missing".into()
        } else if inp.credits_missing.is_empty() {
            "every library / generated asset is credited".into()
        } else {
            format!("not in Docs/CREDITS.md: {}", inp.credits_missing.iter().take(8).cloned().collect::<Vec<_>>().join(", "))
        },
    });
    out
}

/// Scan the project for the checklist's file-based facts.
pub fn gather_files(root: &Path, since_ms: i64) -> ChecklistInputs {
    let mut inp = ChecklistInputs::default();
    let since = std::time::UNIX_EPOCH + std::time::Duration::from_millis(since_ms.max(0) as u64);
    for dir in ["Marketing", "Docs/Screenshots"] {
        for e in walkdir::WalkDir::new(root.join(dir)).max_depth(4).into_iter().flatten().filter(|e| e.file_type().is_file()) {
            let ext = e.path().extension().and_then(|x| x.to_str()).unwrap_or("").to_ascii_lowercase();
            if !matches!(ext.as_str(), "png" | "jpg" | "jpeg" | "gif" | "mp4" | "webm") {
                continue;
            }
            if e.metadata().ok().and_then(|m| m.modified().ok()).is_some_and(|m| m >= since) {
                inp.media += 1;
                inp.has_gif |= ext == "gif";
            }
        }
    }
    inp.controls_text = std::fs::read_to_string(root.join("Docs/CONTROLS.md")).is_ok_and(|s| s.trim().len() > 10);
    let credits = std::fs::read_to_string(root.join("Docs/CREDITS.md")).ok();
    inp.credits_file = credits.is_some();
    let credits = credits.unwrap_or_default().to_ascii_lowercase();
    for e in walkdir::WalkDir::new(root.join("Assets")).into_iter().flatten().filter(|e| e.file_type().is_file()) {
        let name = e.file_name().to_string_lossy();
        let Some(stem) = name.strip_suffix(".license.json").or_else(|| name.strip_suffix(".provenance.json")) else { continue };
        if !credits.contains(&stem.to_ascii_lowercase()) && !inp.credits_missing.iter().any(|m| m == stem) {
            inp.credits_missing.push(stem.to_owned());
        }
    }
    inp
}

// ------------------------------------------------------------------ retrospective

fn fmt_dur(ms: i64) -> String {
    let m = ms.max(0) / 60_000;
    if m >= 60 {
        format!("{}h {:02}m", m / 60, m % 60)
    } else {
        format!("{m}m")
    }
}

pub fn retrospective(state: &JamState, progress: &[ItemProgress], tokens: i64, builds: &[(String, bool)], checks: &[CheckItem], now_ms: i64) -> String {
    let s = &state.settings;
    let st = |id: i64| progress_of(progress, id).map(|p| p.status);
    let done: Vec<&JamItem> = state.items.iter().filter(|i| st(i.backlog_id) == Some(BacklogStatus::Done)).collect();
    let cut: Vec<&JamItem> = state.items.iter().filter(|i| i.cut).collect();
    let failed: Vec<&JamItem> = state.items.iter().filter(|i| !i.cut && st(i.backlog_id) == Some(BacklogStatus::Failed)).collect();
    let open: Vec<&JamItem> = state.items.iter().filter(|i| !i.cut && matches!(st(i.backlog_id), Some(BacklogStatus::Queued | BacklogStatus::Running) | None)).collect();
    let mut md = format!(
        "# Jam retrospective — {}\n\nTheme: **{}** · planned {} h · actual {} · {} token(s) · {} build(s) ({} ok)\n\n",
        state.plan.title,
        s.theme,
        s.duration_hours,
        fmt_dur(now_ms - state.started_ms),
        tokens,
        builds.len(),
        builds.iter().filter(|b| b.1).count()
    );
    let list = |title: &str, items: &[&JamItem]| {
        let mut o = format!("## {title} ({})\n\n", items.len());
        for i in items {
            let dur = progress_of(progress, i.backlog_id).and_then(|p| Some((p.finished_ms? - p.started_ms?).max(0))).map(|d| format!(" — {}", fmt_dur(d))).unwrap_or_default();
            o.push_str(&format!("- {} ({}, est. {} min){dur}\n", i.title, i.tier.label(), i.estimate_minutes));
        }
        o.push('\n');
        o
    };
    md.push_str(&list("Shipped", &done));
    md.push_str(&list("Cut during the jam", &cut));
    md.push_str(&list("Failed", &failed));
    md.push_str(&list("Not finished", &open));
    md.push_str("## Schedule\n\n");
    for m in schedule(state, now_ms) {
        md.push_str(&format!("- {} at {}%\n", m.name, m.pct));
    }
    md.push_str("\n## Submission checklist\n\n");
    for c in checks {
        md.push_str(&format!("- [{}] {} — {}\n", if c.done { "x" } else { " " }, c.label, c.detail));
    }
    let est: i64 = done.iter().map(|i| i.estimate_minutes as i64 * 60_000).sum();
    let actual: i64 = done.iter().filter_map(|i| progress_of(progress, i.backlog_id).and_then(|p| Some(p.finished_ms? - p.started_ms?))).sum();
    if est > 0 && actual > 0 {
        md.push_str(&format!("\nEstimates vs actual for shipped items: {} planned, {} taken ({:.0}%).\n", fmt_dur(est), fmt_dur(actual), actual as f64 * 100.0 / est as f64));
    }
    md.push_str("\n## Notes\n\n- What went well:\n- What to cut sooner next time:\n- What to reuse:\n");
    md
}

// ------------------------------------------------------------------ ideation prompt

pub fn plan_schema() -> Value {
    let item = json!({"type":"object","additionalProperties":false,
        "properties":{"title":{"type":"string"},"prompt":{"type":"string"},"estimateMinutes":{"type":"integer"}},
        "required":["title","prompt","estimateMinutes"]});
    json!({"type":"object","additionalProperties":false,
        "properties":{
            "title":{"type":"string"},"pitch":{"type":"string"},"controls":{"type":"string"},
            "mustHaves":{"type":"array","items":item},"niceToHaves":{"type":"array","items":item},
            "cutList":{"type":"array","items":{"type":"string"}}},
        "required":["title","pitch","controls","mustHaves","niceToHaves","cutList"]})
}

pub fn plan_prompt(s: &JamSettings) -> String {
    let feature_h = s.duration_hours * s.milestones.iter().find(|m| m.name.eq_ignore_ascii_case("content")).map(|m| m.pct as f64 / 100.0).unwrap_or(0.65);
    format!(
        "GAME JAM PLAN. Theme: \"{theme}\". Total time: {dur} hours (feature work must be done after about {feature_h:.0} h; the rest is polish and submission). \
Target platforms: {platforms}. Constraints: {constraints}.\n\n\
Look at the current Unity project (what already exists) and design the smallest fun game for this theme that a multi-agent team can finish in time. \
Return JSON with: title, a two-sentence pitch, controls (one line per input), mustHaves (the MVP — 3 to 6 items, in build order; the core loop first), \
niceToHaves (0 to 6 items, in value order), cutList (tempting ideas you deliberately leave out). \
Each item's prompt must be a self-contained feature request for the studio backlog (what to build, how it should feel, which existing scripts/scenes to extend), \
and estimateMinutes is the agent time it needs. Prefer free CC0 library assets and simple shapes over custom art; keep WebGL limits in mind if WebGL is a target.",
        theme = s.theme.trim(),
        dur = s.duration_hours,
        platforms = s.platforms.iter().map(|p| p.label()).collect::<Vec<_>>().join(", "),
        constraints = if s.constraints.trim().is_empty() { "none" } else { s.constraints.trim() },
    )
}

/// Backlog prompt for a plan item.
pub fn backlog_prompt(theme: &str, tier: Tier, item: &PlanItem) -> String {
    format!("{}\n\n{}\n\n(Game jam \"{theme}\" — {}: keep it minimal, playable first, no scope creep.)", item.title, item.prompt.trim(), tier.label())
}

#[cfg(test)]
mod tests {
    use super::*;

    const H: i64 = 3_600_000;
    const M: i64 = 60_000;

    fn state(items: &[(i64, Tier, u32)]) -> JamState {
        let mut s = JamState::new(JamSettings { theme: "Tiny".into(), duration_hours: 10.0, ..Default::default() }, JamPlan::default(), 0);
        s.items = items.iter().map(|(id, t, e)| JamItem { backlog_id: *id, title: format!("item {id}"), tier: *t, estimate_minutes: *e, cut: false }).collect();
        s
    }

    fn prog(id: i64, status: BacklogStatus) -> ItemProgress {
        ItemProgress { backlog_id: id, status, started_ms: None, finished_ms: None }
    }

    #[test]
    fn milestone_schedule_math() {
        let s = state(&[]);
        let sch = schedule(&s, 4 * H);
        let at: Vec<(String, i64)> = sch.iter().map(|m| (m.name.clone(), m.deadline_ms)).collect();
        assert_eq!(at, vec![("Concept".into(), 30 * M), ("Playable".into(), 3 * H + 30 * M), ("Content".into(), 6 * H + 30 * M), ("Polish".into(), 8 * H + 30 * M), ("Submit".into(), 10 * H)]);
        assert_eq!(current_milestone(&sch), 2, "after Playable, working towards Content");
        assert_eq!(s.feature_deadline_ms(), 6 * H + 30 * M);
        assert_eq!(current_milestone(&schedule(&s, 11 * H)), 4, "past the end stays on Submit");
        assert!(validate_milestones(&default_milestones()).is_ok());
        assert!(validate_milestones(&[Milestone { name: "a".into(), pct: 50 }, Milestone { name: "b".into(), pct: 40 }]).is_err());
        assert!(validate_milestones(&[Milestone { name: "a".into(), pct: 50 }, Milestone { name: "b".into(), pct: 90 }]).is_err(), "must end at 100");
        let mut custom = s.clone();
        custom.settings.milestones = vec![Milestone { name: "Build".into(), pct: 70 }, Milestone { name: "Ship".into(), pct: 100 }];
        assert_eq!(custom.feature_deadline_ms(), 7 * H, "no Content milestone: last at ≤ 75%");
    }

    #[test]
    fn behind_schedule_and_cut_order() {
        let s = state(&[(1, Tier::Must, 60), (2, Tier::Must, 60), (3, Tier::Must, 60), (4, Tier::Nice, 60), (5, Tier::Nice, 60)]);
        let p = vec![prog(1, BacklogStatus::Done), prog(2, BacklogStatus::Queued), prog(3, BacklogStatus::Queued), prog(4, BacklogStatus::Queued), prog(5, BacklogStatus::Queued)];
        // 6h30 feature deadline; at 2h: 4 items × 1h = 4h of work on 1 lane → on time
        let ok = status(&s, &p, None, 1, 2 * H);
        assert!(!ok.behind && ok.remaining_items == 4 && ok.remaining_work_ms == 4 * H);
        assert!(propose_cuts(&s, &p, &ok, 1).is_empty());
        // at 4h30: 2h left, 4h of work → 2h behind → cut the last two nice-to-haves (5 then 4)
        let late = status(&s, &p, None, 1, 4 * H + 30 * M);
        assert!(late.behind);
        assert_eq!(late.behind_ms, 2 * H);
        let cuts = propose_cuts(&s, &p, &late, 1);
        assert_eq!(cuts.iter().map(|c| c.backlog_id).collect::<Vec<_>>(), vec![5, 4]);
        assert!(cuts.iter().all(|c| c.tier == Tier::Nice));
        // with history: median 2h per item → must-haves get proposed after the nice-to-haves
        let hist = median_duration(&[(0, 2 * H), (0, 2 * H), (0, 3 * H)]);
        assert_eq!(hist, Some(2 * H));
        let worse = status(&s, &p, hist, 1, 4 * H + 30 * M);
        let cuts = propose_cuts(&s, &p, &worse, 1);
        assert_eq!(cuts.iter().map(|c| c.backlog_id).collect::<Vec<_>>(), vec![5, 4, 3], "nice first, then the last must-have");
        // two lanes halve the remaining work
        assert_eq!(status(&s, &p, None, 2, 2 * H).remaining_work_ms, 2 * H);
        // dismissed and cut items are skipped; running items are never proposed
        let mut s2 = s.clone();
        s2.dismissed = vec![5];
        s2.items[3].cut = true;
        let mut p2 = p.clone();
        p2[2].status = BacklogStatus::Running;
        p2[2].started_ms = Some(4 * H);
        let st2 = status(&s2, &p2, hist, 1, 6 * H);
        let c2 = propose_cuts(&s2, &p2, &st2, 1);
        assert!(c2.iter().all(|c| ![3, 4, 5].contains(&c.backlog_id)), "{c2:?}");
        // a running item counts its remaining time (at least a quarter of the estimate)
        assert_eq!(status(&s2, &[prog(1, BacklogStatus::Done), ItemProgress { backlog_id: 2, status: BacklogStatus::Running, started_ms: Some(0), finished_ms: None }], None, 1, 10 * H).remaining_work_ms, 15 * M);
    }

    #[test]
    fn auto_approve_only_while_must_haves_remain() {
        let mut s = state(&[(1, Tier::Must, 30), (2, Tier::Nice, 30)]);
        let p = vec![prog(1, BacklogStatus::Running), prog(2, BacklogStatus::Queued)];
        assert!(!want_auto_approve(&s, &p), "not ticked");
        s.settings.auto_approve_must_haves = true;
        assert!(want_auto_approve(&s, &p));
        assert!(!want_auto_approve(&s, &[prog(1, BacklogStatus::Done), prog(2, BacklogStatus::Queued)]), "only nice-to-haves left");
        let mut cfg = StudioConfig::default();
        cfg.budget.autopilot_run_cap = Some(5);
        s.settings.token_budget = Some(9_000_000);
        let saved = apply_preset(&mut cfg, &s.settings);
        assert!(cfg.autopilot.enabled && cfg.autopilot.auto_approve_blueprints && !cfg.autopilot.auto_accept_passing_assets && !cfg.autopilot.stop_on_failure);
        assert_eq!(cfg.budget.autopilot_run_cap, Some(9_000_000));
        restore_preset(&mut cfg, &saved);
        assert_eq!(cfg.autopilot, AutopilotConfig::default());
        assert_eq!(cfg.budget.autopilot_run_cap, Some(5));
    }

    #[test]
    fn checklist_generation() {
        let mut s = state(&[(1, Tier::Must, 30), (2, Tier::Must, 30), (3, Tier::Nice, 30)]);
        s.settings.platforms = vec![BuildTarget::Webgl, BuildTarget::Windows64];
        s.items[1].cut = true;
        let p = vec![prog(1, BacklogStatus::Done), prog(2, BacklogStatus::Queued), prog(3, BacklogStatus::Queued)];
        let inp = ChecklistInputs {
            builds: vec![("webgl@buildbox".into(), true), ("windows64".into(), false)],
            itch_configured: true,
            version: "1.0.0-jam".into(),
            media: 2,
            has_gif: true,
            controls_text: true,
            credits_missing: vec!["rock_01".into()],
            credits_file: true,
        };
        let c = checklist(&s, &p, &inp);
        let get = |id: &str| c.iter().find(|x| x.id == id).unwrap();
        assert!(get("build-webgl").done, "remote builds count");
        assert!(!get("build-windows64").done, "failed builds don't");
        assert!(get("must-haves").done, "one done, the other cut");
        assert!(get("itch-page").done && get("version").done && get("controls").done);
        assert!(!get("media").done);
        assert!(!get("credits").done && get("credits").detail.contains("rock_01"));
        let retro = retrospective(&s, &p, 1234, &inp.builds, &c, 5 * H);
        assert!(retro.contains("## Shipped (1)") && retro.contains("## Cut during the jam (1)") && retro.contains("## Not finished (1)"));
        assert!(retro.contains("- [ ] Credits & licences"));
        assert!(retro.contains("actual 5h 00m"));
    }

    #[test]
    fn files_scan_finds_media_and_uncredited_assets() {
        let d = tempfile::tempdir().unwrap();
        let r = d.path();
        std::fs::create_dir_all(r.join("Marketing/2026-12-11")).unwrap();
        for f in ["a.png", "b.gif", "notes.txt"] {
            std::fs::write(r.join("Marketing/2026-12-11").join(f), "x").unwrap();
        }
        std::fs::create_dir_all(r.join("Assets/Art")).unwrap();
        std::fs::write(r.join("Assets/Art/rock_01.license.json"), "{}").unwrap();
        std::fs::write(r.join("Assets/Art/hero.provenance.json"), "{}").unwrap();
        std::fs::create_dir_all(r.join("Docs")).unwrap();
        std::fs::write(r.join("Docs/CREDITS.md"), "- Hero sprite (generated)\n").unwrap();
        let inp = gather_files(r, 0);
        assert_eq!(inp.media, 2);
        assert!(inp.has_gif && inp.credits_file && !inp.controls_text);
        assert_eq!(inp.credits_missing, vec!["rock_01".to_string()]);
    }

    #[test]
    fn plan_schema_prompt_and_validation() {
        let s = JamSettings { theme: "Only one".into(), ..Default::default() };
        s.validate().unwrap();
        assert!(JamSettings { theme: " ".into(), ..Default::default() }.validate().is_err());
        assert!(JamSettings { theme: "x".into(), duration_hours: 0.2, ..Default::default() }.validate().is_err());
        let p = plan_prompt(&s);
        assert!(p.contains("\"Only one\"") && p.contains("48 hours") && p.contains("about 31 h"));
        let v = json!({"title":"One","pitch":"p","controls":"Space: jump","mustHaves":[{"title":"Core loop","prompt":"make it","estimateMinutes":40}],"niceToHaves":[],"cutList":["multiplayer"]});
        let plan: JamPlan = serde_json::from_value(v).unwrap();
        plan.validate().unwrap();
        assert_eq!(plan.must_haves[0].estimate_minutes, 40);
        assert!(plan.to_markdown(&s).contains("- multiplayer"));
        assert!(plan_schema()["required"].as_array().unwrap().len() == 6);
        assert!(backlog_prompt("Only one", Tier::Must, &plan.must_haves[0]).contains("must-have"));
        assert!(JamPlan::default().validate().is_err());
    }
}
