//! Team review mode — the [`Studio`] side of [`crate::team_review`].
//!
//! While `[team] enabled = true` (and only then) the studio:
//! * pushes `studio/<idea>/blueprint` with `Docs/blueprints/<idea>.md` when a blueprint is ready
//!   and opens a (draft) PR requesting the reviewers; the Tier-1 gate resolves from that PR's
//!   reviews (polled every ~60 s, or "Refresh"); the local buttons still work as an owner
//!   override, which is recorded on the PR;
//! * pushes `studio/<idea>/assets` with thumbnails of staged images/previews and opens a PR for the
//!   Tier-2 queue; `/approve #id`, `/reject #id reason`, `/send-back #id feedback`, `/approve-all`
//!   comments by reviewers decide items; every decision is logged in the gate history;
//! * requests the reviewers on the feature PR ("Open PR") and blocks "Merge into my project"
//!   until it is approved (owner override possible, logged and commented).
//!
//! Everything goes through the user's own `gh` / `git` credentials; nothing is stored. Only the
//! studio's own `studio/<idea>/{blueprint,assets}` branches are ever pushed by this module.

use super::Studio;
use crate::blueprint::{FeatureBlueprint, GateDecision, GateState};
use crate::config::AutopilotConfig;
use crate::db::{Db, ReviewItem, ReviewStatus};
use crate::events::{EventTx, Level, StudioEvent};
use crate::github_sync::Gh;
use crate::review::ReviewDecision;
use crate::team_review::{self as tr, AssetAction, AssetEntry, AssetLogEntry, AssetRef, AssetVerdict, AssetsPr, BlueprintPr, DecideOpts, FeaturePr, OnChangesRequested, PrSnapshot, Resolution, ReviewOutcome, TeamGh, TeamSettings};
use anyhow::{bail, Context, Result};
use serde::{de::DeserializeOwned, Serialize};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

const POLL: Duration = Duration::from_secs(60);
const MAX_THUMB: u64 = 5 << 20;
const MAX_PUSH: u64 = 40 << 20;

/// One team operation at a time (gh / git plumbing on the same refs and records).
static TEAM_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

fn team_lock() -> std::sync::MutexGuard<'static, ()> {
    TEAM_LOCK.lock().unwrap_or_else(|e| e.into_inner())
}

fn bp_key(idea: &str) -> String {
    format!("team-bp:{idea}")
}
fn assets_key(idea: &str) -> String {
    format!("team-assets:{idea}")
}
fn pr_key(idea: &str) -> String {
    format!("team-pr:{idea}")
}
fn err_key(idea: &str) -> String {
    format!("team-err:{idea}")
}

/// Everything a blocking team operation needs (cloneable into threads / `spawn_blocking`).
#[derive(Clone)]
struct Ctx {
    db: Db,
    tx: EventTx,
    root: PathBuf,
    gh: Gh,
    team: TeamSettings,
}

impl Ctx {
    fn log(&self, level: Level, msg: impl Into<String>) {
        let _ = self.tx.try_send(StudioEvent::log(level, "team", msg));
    }

    fn load<T: DeserializeOwned + Default>(&self, key: &str) -> T {
        self.db.meta_get(key).ok().flatten().and_then(|v| serde_json::from_str(&v).ok()).unwrap_or_default()
    }

    fn store<T: Serialize>(&self, key: &str, v: &T) -> Result<()> {
        self.db.meta_set(key, &serde_json::to_string(v)?)
    }

    fn tg(&self) -> TeamGh<'_> {
        TeamGh(&self.gh)
    }

    /// Remember the last error per idea; log it only when it changes (the poller retries every minute).
    fn note_error(&self, idea: &str, e: &anyhow::Error) {
        let msg = format!("{e:#}");
        if self.db.meta_get(&err_key(idea)).ok().flatten().as_deref() != Some(msg.as_str()) {
            self.log(Level::Warn, format!("{idea}: {msg}"));
            let _ = self.db.meta_set(&err_key(idea), &msg);
        }
    }

    fn clear_error(&self, idea: &str) {
        let _ = self.db.meta_delete(&err_key(idea));
    }

    // ------------------------------------------------------------ Tier 1

    /// Push the blueprint doc and open the PR, or push a new revision onto the open PR.
    /// Idempotent: an unchanged blueprint pushes nothing.
    fn ensure_blueprint_pr(&self, idea: &str, bp: &FeatureBlueprint) -> Result<BlueprintPr> {
        let mut rec: BlueprintPr = self.load(&bp_key(idea));
        if rec.closed || rec.resolved.is_some() {
            // decided, or closed on GitHub without a decision: never reopen behind the user's back
            return Ok(rec);
        }
        let doc = tr::blueprint_doc(idea, bp);
        let hash = tr::doc_hash(&doc);
        if rec.number > 0 && rec.doc_hash == hash {
            if rec.revising {
                rec.revising = false;
                self.store(&bp_key(idea), &rec)?;
            }
            return Ok(rec);
        }
        let default = crate::forge::default_branch(&self.root);
        let base = tr::review_base(&self.root, &default)?;
        let branch = tr::blueprint_branch(idea);
        let file = tr::BodyFile::new(&self.root, &doc)?;
        let revision = rec.revision + 1;
        let sha = tr::commit_to_branch(&self.root, &branch, &base, &[(tr::blueprint_doc_path(idea), file.0.clone())], &format!("Blueprint r{revision}: {} ({idea})", bp.title.trim()))?;
        tr::push_branch(&self.root, &branch).context("pushing the blueprint branch (team review needs an `origin` remote on GitHub you can push to)")?;
        if rec.number == 0 {
            let (number, url) = self.tg().create_pr(&default, &branch, &tr::blueprint_pr_title(bp), &tr::blueprint_pr_body(idea, bp, &self.team), self.team.draft, &self.team.reviewers)?;
            self.log(Level::Info, format!("{idea}: blueprint PR #{number} opened for team review — {url}"));
            rec = BlueprintPr { number, url, branch, revision: rec.revision, ..Default::default() };
        } else {
            let n = rec.number.to_string();
            self.tg().comment(&n, &tr::revision_comment(revision, &bp.constraints))?;
            self.tg().add_reviewers(&n, &self.team.reviewers)?;
            self.log(Level::Info, format!("{idea}: blueprint revision {revision} pushed to PR #{}", rec.number));
        }
        rec.head_sha = sha;
        rec.doc_hash = hash;
        rec.pushed_ms = crate::db::now_ms();
        rec.revision = revision;
        rec.revising = false;
        self.store(&bp_key(idea), &rec)?;
        Ok(rec)
    }

    /// Read the blueprint PR's reviews; returns the gate decision to apply, if any.
    fn poll_blueprint(&self, idea: &str) -> Result<Option<GateDecision>> {
        let mut rec: BlueprintPr = self.load(&bp_key(idea));
        if rec.number == 0 || rec.closed || rec.resolved.is_some() || rec.revising {
            return Ok(None);
        }
        let pr = self.tg().view(&rec.number.to_string())?;
        // comments have no commit: for revision ≥ 2 only commands after the push count (5 s slack for clock skew)
        let since = (rec.revision > 1).then(|| rec.pushed_ms - 5_000);
        let outcome = tr::decide(&pr, &self.team, &DecideOpts { head_sha: Some(&rec.head_sha), since_ms: since, handled: Some(&rec.handled), commands: true });
        rec.snapshot = Some(PrSnapshot::of(&pr, Some(outcome.clone()), crate::db::now_ms()));
        if pr.state != "OPEN" {
            rec.closed = true;
            self.store(&bp_key(idea), &rec)?;
            self.log(Level::Warn, format!("{idea}: blueprint PR #{} was {} on GitHub without a decision — decide in the studio", rec.number, pr.state.to_lowercase()));
            return Ok(None);
        }
        let now = crate::db::now_ms();
        let action = match outcome {
            ReviewOutcome::Approved { by } => {
                rec.resolved = Some(Resolution { decision: "approved".into(), by, source: "github".into(), at_ms: now });
                Some(GateDecision::Approve)
            }
            ReviewOutcome::Rejected { by, reason } => {
                rec.resolved = Some(Resolution { decision: "rejected".into(), by: vec![by.clone()], source: "github".into(), at_ms: now });
                Some(GateDecision::Reject { reason: format!("{reason} (@{by} on GitHub)") })
            }
            ReviewOutcome::ChangesRequested { by, feedback } => {
                rec.handled.extend(pr.reviews.iter().filter(|r| r.state == "CHANGES_REQUESTED").map(|r| r.id.clone()));
                match self.team.on_changes_requested {
                    OnChangesRequested::Revise => {
                        rec.revising = true;
                        rec.revise_source = "github".into();
                        let constraints = feedback.lines().map(|l| format!("Team review — {}", l.trim())).filter(|l| !l.trim().is_empty()).collect();
                        Some(GateDecision::EditConstraints { constraints })
                    }
                    OnChangesRequested::Reject => {
                        rec.resolved = Some(Resolution { decision: "rejected".into(), by, source: "github".into(), at_ms: now });
                        Some(GateDecision::Reject { reason: feedback })
                    }
                }
            }
            ReviewOutcome::Pending { .. } => None,
        };
        self.store(&bp_key(idea), &rec)?;
        Ok(action)
    }

    /// After the gate was decided (from GitHub or locally): record an owner override, comment
    /// and close (or merge) the blueprint PR.
    fn finish_blueprint(&self, idea: &str, decision: &GateDecision) -> Result<()> {
        let mut rec: BlueprintPr = self.load(&bp_key(idea));
        if rec.number == 0 || rec.closed {
            return Ok(());
        }
        let n = rec.number.to_string();
        let now = crate::db::now_ms();
        match decision {
            GateDecision::Approve => {
                let res = rec.resolved.get_or_insert_with(|| Resolution { decision: "approved".into(), by: vec![], source: "owner".into(), at_ms: now }).clone();
                let text = if res.source == "owner" {
                    "✅ Approved in the studio by the project owner (overrides the team review). Agents are starting.".to_owned()
                } else {
                    format!("✅ Approved by {} — agents are starting.", tr::at_list(&res.by))
                };
                if self.team.merge_blueprint_doc {
                    self.tg().comment(&n, &text)?;
                    if let Err(e) = self.tg().merge(&n, self.team.draft) {
                        self.log(Level::Warn, format!("{idea}: could not merge blueprint PR #{n}: {e:#}"));
                    }
                } else {
                    self.tg().close(&n, &format!("{text} Closing this review PR."), true)?;
                }
                self.log(Level::Info, format!("{idea}: blueprint PR #{n} — {}", if res.source == "owner" { "owner override recorded" } else { "approved by the team" }));
                rec.closed = true;
            }
            GateDecision::Reject { reason } => {
                let owner = rec.resolved.is_none();
                rec.resolved.get_or_insert_with(|| Resolution { decision: "rejected".into(), by: vec![], source: "owner".into(), at_ms: now });
                let who = if owner { "in the studio by the project owner" } else { "in team review" };
                self.tg().close(&n, &format!("✖ Rejected {who}: {}", tr::clip(reason.trim(), 1500)), true)?;
                rec.closed = true;
            }
            GateDecision::EditConstraints { constraints } => {
                if rec.revise_source == "github" {
                    rec.revise_source.clear();
                } else {
                    // a revision the owner asked for in the studio (runs after the re-draft)
                    let list = constraints.iter().map(|c| format!("- {}", tr::clip(c, 400))).collect::<Vec<_>>().join("\n");
                    self.tg().comment(&n, &format!("✏️ The project owner asked for a revision in the studio with these constraints:\n{list}"))?;
                }
            }
        }
        self.store(&bp_key(idea), &rec)
    }

    // ------------------------------------------------------------ Tier 2

    /// Post new staged items (thumbnails on `studio/<idea>/assets`), then read reviewer commands.
    fn sync_assets(&self, idea: &str, title: &str, items: &[ReviewItem]) -> Result<Vec<AssetAction>> {
        let mut rec: AssetsPr = self.load(&assets_key(idea));
        if rec.closed {
            rec = AssetsPr::default();
        }
        let new: Vec<&ReviewItem> = items.iter().filter(|i| i.status == ReviewStatus::Pending && rec.posted.get(&i.id) != Some(&i.revision)).collect();
        if !new.is_empty() {
            let mut files: Vec<(String, PathBuf)> = vec![];
            let mut entries = vec![];
            let mut budget = MAX_PUSH;
            for it in &new {
                let src = it.worktree.join(&it.path);
                let mut cands: Vec<PathBuf> = vec![];
                if tr::is_thumb(&src) {
                    cands.push(src.clone());
                }
                cands.extend(it.previews.iter().map(|p| if p.is_absolute() { p.clone() } else { it.worktree.join(p) }).filter(|p| tr::is_thumb(p)));
                let mut thumbs = vec![];
                for (k, c) in cands.iter().enumerate().take(3) {
                    let Ok(len) = std::fs::metadata(c).map(|m| m.len()) else { continue };
                    if len > MAX_THUMB || len > budget {
                        continue;
                    }
                    budget -= len;
                    let name = c.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| format!("preview-{k}.png"));
                    let path = format!("_Review/{idea}/{}-r{}-{}", it.id, it.revision, tr::safe_name(&name));
                    files.push((path.clone(), c.clone()));
                    thumbs.push(path);
                }
                entries.push(AssetEntry {
                    id: it.id,
                    name: it.path.replace('\\', "/").rsplit('/').next().unwrap_or(&it.path).to_owned(),
                    kind: format!("{:?}", it.kind),
                    role: it.role.display_name().to_owned(),
                    auto_pass: it.auto_pass,
                    notes: it.notes.clone(),
                    thumbs,
                    size_bytes: std::fs::metadata(&src).map(|m| m.len()).ok(),
                });
            }
            let manifest = entries.iter().map(|e| format!("- #{} {} ({}, {})\n", e.id, e.name, e.kind, e.role)).collect::<String>();
            let readme = tr::BodyFile::new(&self.root, &format!("# Staged assets for {title} ({idea})\n\nReview vehicle for MAGS's Tier-2 gate — not meant to be merged.\n\n{manifest}"))?;
            files.push((format!("_Review/{idea}/README.md"), readme.0.clone()));
            let default = crate::forge::default_branch(&self.root);
            let base = tr::review_base(&self.root, &default)?;
            let branch = tr::assets_branch(idea);
            let sha = tr::commit_to_branch(&self.root, &branch, &base, &files, &format!("Staged assets for review: {title} ({idea})"))?;
            tr::push_branch(&self.root, &branch).context("pushing the assets branch (team review needs an `origin` remote on GitHub you can push to)")?;
            let body = tr::assets_markdown(title, &self.gh.repo, &sha, &entries, rec.number == 0);
            if rec.number == 0 {
                let (number, url) = self.tg().create_pr(&default, &branch, &format!("Assets for review: {}", title.trim()).chars().take(240).collect::<String>(), &body, self.team.draft, &self.team.reviewers)?;
                self.log(Level::Info, format!("{idea}: asset review PR #{number} opened — {url}"));
                rec.number = number;
                rec.url = url;
                rec.branch = branch;
            } else {
                self.tg().comment(&rec.number.to_string(), &body)?;
            }
            rec.head_sha = sha;
            for it in &new {
                rec.posted.insert(it.id, it.revision);
            }
            self.store(&assets_key(idea), &rec)?;
        }
        if rec.number == 0 {
            return Ok(vec![]);
        }
        let pr = self.tg().view(&rec.number.to_string())?;
        let refs: Vec<AssetRef> = items
            .iter()
            .filter(|i| rec.posted.contains_key(&i.id))
            .map(|i| AssetRef { id: i.id, asset_id: i.asset_id.clone(), path: i.path.clone(), pending: i.status == ReviewStatus::Pending })
            .collect();
        let plan = tr::plan_asset_actions(&pr, &self.team, &refs, &rec.processed);
        for l in &plan.ignored {
            self.log(Level::Debug, format!("{idea}: {l}"));
        }
        rec.processed.extend(plan.processed.iter().cloned());
        rec.snapshot = Some(PrSnapshot::of(&pr, None, crate::db::now_ms()));
        if pr.state != "OPEN" {
            rec.closed = true;
        }
        self.store(&assets_key(idea), &rec)?;
        if !plan.replies.is_empty() && pr.state == "OPEN" {
            self.tg().comment(&rec.number.to_string(), &plan.replies.join("\n"))?;
        }
        Ok(if pr.state == "OPEN" { plan.actions } else { vec![] })
    }

    /// Log applied decisions (and owner decisions made in the studio) on the PR; close it once
    /// every posted asset is decided.
    fn asset_receipt(&self, idea: &str, applied: &[(AssetAction, Option<String>)], items: &[ReviewItem]) -> Result<()> {
        let mut rec: AssetsPr = self.load(&assets_key(idea));
        if rec.number == 0 || rec.closed {
            return Ok(());
        }
        let now = crate::db::now_ms();
        let mut lines = vec![];
        for (a, err) in applied {
            match err {
                None => {
                    let detail = match &a.verdict {
                        AssetVerdict::Accept => String::new(),
                        AssetVerdict::Reject(t) | AssetVerdict::SendBack(t) => format!(" — {}", tr::clip(t, 300)),
                    };
                    lines.push(format!("{} #{} {}{detail} (@{})", if a.verdict == AssetVerdict::Accept { "✅" } else { "↩️" }, a.item, a.verdict.key(), a.by));
                    rec.log.push(AssetLogEntry { item: a.item, verdict: a.verdict.key().into(), by: a.by.clone(), at_ms: now });
                }
                Some(e) => lines.push(format!("⚠️ #{}: could not apply `{}` — {}", a.item, a.verdict.key(), tr::clip(e, 300))),
            }
        }
        // decisions taken in the studio itself
        for it in items.iter().filter(|i| rec.posted.contains_key(&i.id) && !matches!(i.status, ReviewStatus::Pending)) {
            if !rec.log.iter().any(|l| l.item == it.id) {
                let v = match it.status {
                    ReviewStatus::Accepted | ReviewStatus::Imported => "accepted",
                    ReviewStatus::Rejected => "rejected",
                    ReviewStatus::SentBack => "sent back",
                    _ => "superseded",
                };
                lines.push(format!("🧑‍💻 #{} {v} in the studio by the project owner", it.id));
                rec.log.push(AssetLogEntry { item: it.id, verdict: v.into(), by: "owner (studio)".into(), at_ms: now });
            }
        }
        let n = rec.number.to_string();
        if !lines.is_empty() {
            self.tg().comment(&n, &lines.join("\n"))?;
        }
        let open = items.iter().any(|i| rec.posted.contains_key(&i.id) && matches!(i.status, ReviewStatus::Pending | ReviewStatus::SentBack));
        if !open && !rec.posted.is_empty() {
            self.tg().close(&n, "All staged assets are decided — closing this review PR.", true)?;
            rec.closed = true;
            self.log(Level::Info, format!("{idea}: asset review PR #{n} closed (all items decided)"));
        }
        self.store(&assets_key(idea), &rec)
    }

    // ------------------------------------------------------------ feature PR

    fn feature_pr_opened(&self, idea: &str, url: &str) -> Result<()> {
        self.tg().add_reviewers(url, &self.team.reviewers)?;
        let who = if self.team.reviewers.is_empty() { "a collaborator".to_owned() } else { tr::at_list(&self.team.reviewers) };
        self.tg().comment(url, &format!("👥 Team review is on: merging this feature into the project waits for {} approval(s) from {who}.", self.team.required_approvals))?;
        let mut rec: FeaturePr = self.load(&pr_key(idea));
        rec.url = url.to_owned();
        self.store(&pr_key(idea), &rec)
    }

    fn poll_feature_pr(&self, idea: &str) -> Result<()> {
        let mut rec: FeaturePr = self.load(&pr_key(idea));
        if rec.url.is_empty() {
            return Ok(());
        }
        let pr = self.tg().view(&rec.url)?;
        let outcome = tr::feature_pr_outcome(&pr, &self.team);
        rec.snapshot = Some(PrSnapshot::of(&pr, Some(outcome), crate::db::now_ms()));
        self.store(&pr_key(idea), &rec)
    }
}

impl Studio {
    // ---------------------------------------------------------------- settings

    pub fn team_settings(&self) -> TeamSettings {
        TeamSettings::load(&self.paths.root).unwrap_or_default()
    }

    pub fn save_team_settings(&self, t: &TeamSettings) -> Result<()> {
        if t.enabled && self.ship_settings().github.repo.trim().is_empty() {
            bail!("set the GitHub repo (owner/name) first — team review uses it for the review PRs");
        }
        t.save(&self.paths.root)?;
        self.log(Level::Info, "team", if t.enabled { "team review on: blueprint/asset/feature approvals come from GitHub PR reviews" } else { "team review off" });
        Ok(())
    }

    pub fn team_blueprint(&self, idea: &str) -> Option<BlueprintPr> {
        self.db.meta_get(&bp_key(idea)).ok().flatten().and_then(|v| serde_json::from_str(&v).ok())
    }

    pub fn team_assets(&self, idea: &str) -> Option<AssetsPr> {
        self.db.meta_get(&assets_key(idea)).ok().flatten().and_then(|v| serde_json::from_str(&v).ok())
    }

    pub fn team_feature_pr(&self, idea: &str) -> Option<FeaturePr> {
        self.db.meta_get(&pr_key(idea)).ok().flatten().and_then(|v| serde_json::from_str(&v).ok())
    }

    /// The last team-sync error for an idea (shown in the gate card).
    pub fn team_error(&self, idea: &str) -> Option<String> {
        self.db.meta_get(&err_key(idea)).ok().flatten()
    }

    fn team_ctx(&self) -> Result<Option<Ctx>> {
        let team = self.team_settings();
        if !team.enabled {
            return Ok(None);
        }
        let gh = Gh::from_settings(&self.ship_settings().github, &self.paths.root)?;
        Ok(Some(Ctx { db: self.db.clone(), tx: self.events.clone(), root: self.paths.root.clone(), gh, team }))
    }

    /// Run a blocking team operation on a thread (hooks from sync code paths); errors are noted, never fatal.
    fn team_background(&self, idea: &str, what: &'static str, f: impl FnOnce(&Ctx) -> Result<()> + Send + 'static) {
        let ctx = match self.team_ctx() {
            Ok(Some(c)) => c,
            Ok(None) => return,
            Err(e) => {
                self.log(Level::Warn, "team", format!("{idea}: {what}: {e:#}"));
                return;
            }
        };
        let idea = idea.to_owned();
        std::thread::spawn(move || {
            let _g = team_lock();
            match f(&ctx) {
                Ok(()) => ctx.clear_error(&idea),
                Err(e) => ctx.note_error(&idea, &e.context(what)),
            }
            let _ = ctx.tx.try_send(StudioEvent::ReviewQueueChanged);
        });
    }

    // ---------------------------------------------------------------- hooks

    /// Hook: a blueprint is ready for the Tier-1 gate.
    pub(crate) fn team_blueprint_ready(&self, idea: &str, bp: &FeatureBlueprint) {
        let (i, bp) = (idea.to_owned(), bp.clone());
        self.team_background(idea, "opening the blueprint review PR", move |c| c.ensure_blueprint_pr(&i, &bp).map(|_| ()));
    }

    /// Hook: the Tier-1 gate was decided (from GitHub or with the local buttons).
    pub(crate) fn team_on_gate_decision(&self, idea: &str, decision: &GateDecision) {
        if self.team_blueprint(idea).is_none_or(|r| r.number == 0 || r.closed) {
            return;
        }
        let (i, d) = (idea.to_owned(), decision.clone());
        self.team_background(idea, "updating the blueprint review PR", move |c| c.finish_blueprint(&i, &d));
    }

    /// Hook: "Open PR" created the feature PR.
    pub(crate) fn team_pr_opened(&self, idea: &str, url: &str) {
        let (i, u) = (idea.to_owned(), url.to_owned());
        self.team_background(idea, "requesting reviewers on the feature PR", move |c| c.feature_pr_opened(&i, &u));
    }

    /// Hook: "Merge into my project" — blocked in team mode until the feature PR is approved.
    pub(crate) fn team_merge_check(&self, idea: &str) -> Result<()> {
        let team = self.team_settings();
        if !team.enabled || self.is_quick_edit(idea) {
            return Ok(());
        }
        let rec = self.team_feature_pr(idea);
        let why = match &rec {
            Some(r) if r.override_ms.is_some() || r.approved() => return Ok(()),
            Some(r) if !r.url.is_empty() => format!(
                "team review: {} on {} — click Refresh after reviewers approve, or use Owner override",
                r.snapshot.as_ref().and_then(|s| s.outcome.as_ref()).map(|o| o.label()).unwrap_or_else(|| "not checked yet".into()),
                r.url
            ),
            _ => "team review is on: open a PR for this feature first (\"Open PR\") so reviewers can approve it, or use Owner override".to_owned(),
        };
        self.log(Level::Warn, "team", format!("{idea}: merge blocked — {why}"));
        self.emit(StudioEvent::MainMerge { idea: idea.into(), ok: false, message: why.clone(), commit: None, undone: false });
        bail!(why)
    }

    /// Autopilot must not approve blueprints / accept assets on the team's behalf.
    pub(crate) fn team_autopilot_policy(&self, mut p: AutopilotConfig) -> AutopilotConfig {
        // Preserve callers' policy overrides. Never recursively take the configuration
        // read lock while the caller still holds its guard.
        p.enabled = self.automation_with_default(p.enabled);
        if p.enabled && (p.auto_approve_blueprints || p.auto_accept_passing_assets) && self.team_settings().enabled {
            p.auto_approve_blueprints = false;
            p.auto_accept_passing_assets = false;
        }
        p
    }

    /// "Owner override & merge": merge without the team's approval (logged, and commented on the PR).
    pub fn team_override_merge(&self, idea: &str) -> Result<String> {
        let mut rec = self.team_feature_pr(idea).unwrap_or_default();
        rec.override_ms = Some(crate::db::now_ms());
        self.db.meta_set(&pr_key(idea), &serde_json::to_string(&rec)?)?;
        self.log(Level::Warn, "team", format!("{idea}: owner override — merging without team approval"));
        if !rec.url.is_empty() {
            let url = rec.url.clone();
            self.team_background(idea, "recording the owner override on the PR", move |c| c.tg().comment(&url, "⚠️ Merged into the project by the owner **without** team approval (owner override in the studio)."));
        }
        self.merge_to_main(idea)
    }

    // ---------------------------------------------------------------- polling

    /// One sync pass (all ideas, or just `only`): open/refresh review PRs, apply decisions.
    pub async fn team_refresh(self: Arc<Self>, only: Option<String>) -> Result<()> {
        let Some(ctx) = self.team_ctx()? else { bail!("team review is off for this project") };
        for row in self.db.ideas()? {
            if only.as_deref().is_some_and(|o| o != row.id) || self.is_quick_edit(&row.id) {
                continue;
            }
            let idea = row.id.clone();
            let mut changed = false;
            let r: Result<()> = async {
                match (row.gate, row.blueprint.clone()) {
                    (GateState::AwaitingApproval, Some(bp)) => {
                        let (c, i) = (ctx.clone(), idea.clone());
                        let action = tokio::task::spawn_blocking(move || -> Result<Option<GateDecision>> {
                            let _g = team_lock();
                            c.ensure_blueprint_pr(&i, &bp)?;
                            c.poll_blueprint(&i)
                        })
                        .await??;
                        changed = true;
                        if let Some(d) = action {
                            self.clone().apply_team_gate(&idea, d).await;
                        }
                    }
                    (GateState::Approved, _) => {
                        let items: Vec<ReviewItem> = self.db.review_items(None)?.into_iter().filter(|i| i.idea_id == idea).collect();
                        let rec = self.team_assets(&idea).unwrap_or_default();
                        let live = items.iter().any(|i| i.status == ReviewStatus::Pending) || (rec.number > 0 && !rec.closed);
                        if live {
                            let title = row.blueprint.as_ref().map(|b| b.title.clone()).unwrap_or(row.title.clone());
                            let (c, i, its, t) = (ctx.clone(), idea.clone(), items.clone(), title);
                            let actions = tokio::task::spawn_blocking(move || {
                                let _g = team_lock();
                                c.sync_assets(&i, &t, &its)
                            })
                            .await??;
                            let mut applied = vec![];
                            for a in actions {
                                let d = match &a.verdict {
                                    AssetVerdict::Accept => ReviewDecision::Accept,
                                    AssetVerdict::Reject(r) => ReviewDecision::Reject { reason: r.clone() },
                                    AssetVerdict::SendBack(f) => ReviewDecision::SendBack { feedback: f.clone() },
                                };
                                let err = self.clone().review_decision(a.item, d).await.err().map(|e| format!("{e:#}"));
                                if err.is_none() {
                                    self.log(Level::Info, "team", format!("{idea}: #{} {} by @{} (GitHub)", a.item, a.verdict.key(), a.by));
                                }
                                applied.push((a, err));
                            }
                            let items: Vec<ReviewItem> = self.db.review_items(None)?.into_iter().filter(|i| i.idea_id == idea).collect();
                            let (c, i) = (ctx.clone(), idea.clone());
                            tokio::task::spawn_blocking(move || {
                                let _g = team_lock();
                                c.asset_receipt(&i, &applied, &items)
                            })
                            .await??;
                            changed = true;
                        }
                    }
                    _ => {}
                }
                if self.team_feature_pr(&idea).is_some_and(|r| !r.url.is_empty() && r.override_ms.is_none()) && self.main_merge_commit(&idea).is_none() {
                    let (c, i) = (ctx.clone(), idea.clone());
                    tokio::task::spawn_blocking(move || {
                        let _g = team_lock();
                        c.poll_feature_pr(&i)
                    })
                    .await??;
                    changed = true;
                }
                Ok(())
            }
            .await;
            match r {
                Ok(()) => ctx.clear_error(&idea),
                Err(e) => ctx.note_error(&idea, &e),
            }
            if changed {
                self.emit(StudioEvent::ReviewQueueChanged);
            }
        }
        Ok(())
    }

    /// Apply a gate decision that came from GitHub; roll the record back if the studio refuses it.
    async fn apply_team_gate(self: Arc<Self>, idea: &str, d: GateDecision) {
        let what = match &d {
            GateDecision::Approve => "approved",
            GateDecision::Reject { .. } => "rejected",
            GateDecision::EditConstraints { .. } => "sent back for a revision",
        };
        self.log(Level::Info, "team", format!("{idea}: blueprint {what} in team review"));
        if matches!(d, GateDecision::Approve) {
            self.toast("Blueprint approved by the team", idea);
        }
        if let Err(e) = self.clone().decide_gate(idea.to_owned(), d).await {
            self.log(Level::Warn, "team", format!("{idea}: could not apply the team's decision: {e:#}"));
            let mut rec = self.team_blueprint(idea).unwrap_or_default();
            rec.resolved = None;
            rec.revising = false;
            let _ = self.db.meta_set(&bp_key(idea), &serde_json::to_string(&rec).unwrap_or_default());
        }
    }

    /// Background poller (every ~60 s while team review is on).
    pub(crate) fn team_poller(self: &Arc<Self>) -> tokio::task::JoinHandle<()> {
        let s = self.clone();
        tokio::spawn(async move {
            loop {
                tokio::time::sleep(POLL).await;
                if !s.team_settings().enabled {
                    continue;
                }
                if let Err(e) = s.clone().team_refresh(None).await {
                    s.log(Level::Debug, "team", format!("sync: {e:#}"));
                }
            }
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::StudioConfig;
    use crate::project_settings::ShipSettings;

    async fn studio() -> (tempfile::TempDir, Arc<Studio>, crate::events::EventRx) {
        let repo = crate::worktree::tests::init_repo();
        std::fs::write(repo.path().join(".git/info/exclude"), "/.gamedev-studio/\n").unwrap();
        let (tx, rx) = crate::events::channel();
        let s = Studio::open(repo.path(), StudioConfig::default(), tx).await.unwrap();
        (repo, s, rx)
    }

    #[tokio::test]
    async fn off_by_default_and_merge_gate() {
        let (_repo, s, _rx) = studio().await;
        let idea = s.db.create_idea("Grapple", "grapple hook", "feature", None).unwrap();
        // team review off: no checks, no records
        s.team_merge_check(&idea).unwrap();
        s.team_blueprint_ready(&idea, &crate::blueprint::quick_edit_blueprint("x"));
        assert!(s.team_blueprint(&idea).is_none());
        let p = AutopilotConfig { enabled: true, auto_approve_blueprints: true, auto_accept_passing_assets: true, ..Default::default() };
        assert!(s.team_autopilot_policy(p.clone()).auto_approve_blueprints);
        // enabling needs a repo
        let on = TeamSettings { enabled: true, reviewers: vec!["alice".into()], ..Default::default() };
        assert!(s.save_team_settings(&on).is_err());
        let mut ship = ShipSettings::default();
        ship.github.repo = "o/r".into();
        s.save_ship_settings(&ship).unwrap();
        s.save_team_settings(&on).unwrap();
        assert!(s.team_settings().enabled);
        let p2 = s.team_autopilot_policy(p);
        assert!(!p2.auto_approve_blueprints && !p2.auto_accept_passing_assets, "the team approves, not the autopilot");
        // merge blocked until the feature PR is approved
        let e = s.team_merge_check(&idea).unwrap_err();
        assert!(format!("{e}").contains("open a PR"));
        let mut rec = FeaturePr { url: "https://github.com/o/r/pull/3".into(), ..Default::default() };
        s.db.meta_set(&pr_key(&idea), &serde_json::to_string(&rec).unwrap()).unwrap();
        assert!(format!("{}", s.team_merge_check(&idea).unwrap_err()).contains("pull/3"));
        rec.snapshot = Some(PrSnapshot { outcome: Some(ReviewOutcome::Approved { by: vec!["alice".into()] }), ..Default::default() });
        s.db.meta_set(&pr_key(&idea), &serde_json::to_string(&rec).unwrap()).unwrap();
        s.team_merge_check(&idea).unwrap();
        // quick edits are never gated
        let q = s.db.create_idea("tweak", "quick", "quick-edit", None).unwrap();
        s.db.meta_set(&format!("quick-edit:{q}"), "1").unwrap();
        s.team_merge_check(&q).unwrap();
        s.shutdown().await;
    }

    /// End-to-end against a fake `gh` and a local bare `origin`: blueprint PR → approval → gate
    /// approved → PR closed; a revision after "changes requested"; asset commands.
    #[cfg(unix)]
    #[tokio::test]
    async fn blueprint_and_asset_flow_with_fake_gh() {
        use std::os::unix::fs::PermissionsExt;
        let (repo, s, _rx) = studio().await;
        let root = repo.path().to_path_buf();
        let origin = tempfile::tempdir().unwrap();
        crate::worktree::git(origin.path(), &["init", "-q", "--bare"]).unwrap();
        crate::worktree::git(&root, &["remote", "add", "origin", &origin.path().to_string_lossy()]).unwrap();
        // fake gh: records argv; `pr view` prints $VIEW_FILE
        let bin = tempfile::tempdir().unwrap();
        let rec_log = bin.path().join("argv.log");
        let view = bin.path().join("view.json");
        let gh = bin.path().join("gh");
        std::fs::write(
            &gh,
            format!(
                "#!/bin/sh\n[ -n \"$FAKE_GH_PROBE\" ] && exit 0\necho \"$*\" >> '{log}'\ncase \"$1 $2\" in\n  \"pr create\") echo https://github.com/o/r/pull/$(grep -c 'pr create' '{log}') ;;\n  \"pr view\") cat '{view}' ;;\n  \"pr comment\") cat \"$(echo \"$*\" | sed 's/.*--body-file //')\" >> '{log}'; echo >> '{log}' ;;\nesac\n",
                log = rec_log.display(),
                view = view.display()
            ),
        )
        .unwrap();
        std::fs::set_permissions(&gh, std::fs::Permissions::from_mode(0o755)).unwrap();
        for _ in 0..100 {
            if std::process::Command::new(&gh).env("FAKE_GH_PROBE", "1").status().is_ok() {
                break;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        let team = TeamSettings { enabled: true, reviewers: vec!["alice".into()], ..Default::default() };
        let ctx = Ctx { db: s.db.clone(), tx: s.events.clone(), root: root.clone(), gh: Gh::new(gh.clone(), "o/r", &root), team };
        let calls = || std::fs::read_to_string(&rec_log).unwrap_or_default();

        // Tier 1: open the PR
        let idea = s.db.create_idea("Grapple", "grapple hook", "feature", None).unwrap();
        let mut bp = crate::blueprint::quick_edit_blueprint("grapple hook");
        bp.title = "Grapple hook".into();
        let r1 = ctx.ensure_blueprint_pr(&idea, &bp).unwrap();
        assert_eq!((r1.number, r1.revision), (1, 1));
        assert!(calls().contains("pr create --repo o/r --base") && calls().contains("--draft --reviewer alice"), "{}", calls());
        let pushed = crate::worktree::git(origin.path(), &["show", &format!("studio/{idea}/blueprint:Docs/blueprints/{idea}.md")]).unwrap();
        assert!(pushed.contains("# Grapple hook"));
        // unchanged blueprint → nothing new
        ctx.ensure_blueprint_pr(&idea, &bp).unwrap();
        assert_eq!(calls().matches("pr create").count(), 1);

        // changes requested on the current head → revise
        let head = r1.head_sha.clone();
        let pr_json = |reviews: &str| format!(r#"{{"number":1,"url":"https://github.com/o/r/pull/1","state":"OPEN","isDraft":true,"author":{{"login":"me"}},"headRefOid":"x","reviewDecision":"","reviews":[{reviews}],"comments":[]}}"#);
        std::fs::write(&view, pr_json(&format!(r#"{{"id":"R1","author":{{"login":"alice"}},"authorAssociation":"MEMBER","body":"keep it under 3 scripts","submittedAt":"2026-12-01T10:00:00Z","state":"CHANGES_REQUESTED","commit":{{"oid":"{head}"}}}}"#))).unwrap();
        let d = ctx.poll_blueprint(&idea).unwrap();
        assert_eq!(d, Some(GateDecision::EditConstraints { constraints: vec!["Team review — @alice: keep it under 3 scripts".into()] }));
        assert_eq!(ctx.poll_blueprint(&idea).unwrap(), None, "waiting for the revision");
        bp.constraints = vec!["Team review — @alice: keep it under 3 scripts".into()];
        let r2 = ctx.ensure_blueprint_pr(&idea, &bp).unwrap();
        assert_eq!((r2.number, r2.revision, r2.revising), (1, 2, false));
        assert!(calls().contains("pr comment 1 --repo o/r --body-file") && calls().contains("pr edit 1 --repo o/r --add-reviewer alice"));
        // the old review is stale now; an approval of the new head approves the gate
        assert_eq!(ctx.poll_blueprint(&idea).unwrap(), None);
        std::fs::write(&view, pr_json(&format!(r#"{{"id":"R2","author":{{"login":"alice"}},"authorAssociation":"MEMBER","body":"","submittedAt":"2026-12-01T11:00:00Z","state":"APPROVED","commit":{{"oid":"{}"}}}}"#, r2.head_sha))).unwrap();
        assert_eq!(ctx.poll_blueprint(&idea).unwrap(), Some(GateDecision::Approve));
        let rec = s.team_blueprint(&idea).unwrap();
        assert_eq!(rec.resolved.as_ref().map(|r| (r.source.as_str(), r.by.clone())), Some(("github", vec!["alice".to_string()])));
        ctx.finish_blueprint(&idea, &GateDecision::Approve).unwrap();
        assert!(calls().contains("pr close 1 --repo o/r --comment ✅ Approved by @alice"), "{}", calls());
        assert!(s.team_blueprint(&idea).unwrap().closed);

        // owner override on another idea: local Approve is recorded as such
        let idea2 = s.db.create_idea("Dash", "dash", "feature", None).unwrap();
        ctx.ensure_blueprint_pr(&idea2, &bp).unwrap();
        ctx.finish_blueprint(&idea2, &GateDecision::Approve).unwrap();
        assert!(calls().contains("Approved in the studio by the project owner"));
        assert_eq!(s.team_blueprint(&idea2).unwrap().resolved.unwrap().source, "owner");

        // Tier 2: a staged PNG gets posted with a thumbnail, then `/approve #id` accepts it
        let wt = root.join("wt");
        std::fs::create_dir_all(wt.join("_Staging/x")).unwrap();
        std::fs::write(wt.join("_Staging/x/Icon.png"), b"\x89PNG fake").unwrap();
        let id = s.db.insert_review_item(&idea, Some("icon"), crate::blueprint::AssetKind::Sprite, crate::roles::Role::UiDesign2d, &wt, "_Staging/x/Icon.png", &serde_json::json!({}), true, "", &[], "h").unwrap();
        let items: Vec<ReviewItem> = s.db.review_items(None).unwrap();
        std::fs::write(&view, r#"{"number":3,"url":"u","state":"OPEN","author":{"login":"me"},"reviews":[],"comments":[{"id":"C1","author":{"login":"alice"},"authorAssociation":"MEMBER","body":"/approve icon\n/reject nope","createdAt":"2026-12-01T12:00:00Z"},{"id":"C2","author":{"login":"eve"},"authorAssociation":"NONE","body":"/approve-all","createdAt":"2026-12-01T12:01:00Z"}]}"#).unwrap();
        let actions = ctx.sync_assets(&idea, "Grapple hook", &items).unwrap();
        assert_eq!(actions, vec![AssetAction { source: "C1".into(), by: "alice".into(), item: id, verdict: AssetVerdict::Accept }]);
        let a = s.team_assets(&idea).unwrap();
        assert_eq!((a.number, a.posted.get(&id).copied()), (3, Some(1)));
        let thumb = format!("studio/{idea}/assets:_Review/{idea}/{id}-r1-Icon.png");
        assert_eq!(crate::worktree::git(origin.path(), &["cat-file", "-s", &thumb]).unwrap().trim(), "9", "thumbnail pushed");
        assert!(calls().contains("no staged asset matches `nope`"), "reply for the unknown asset");
        // nothing new on a second pass (comments processed once, item posted once)
        let n_calls = calls().lines().count();
        assert!(ctx.sync_assets(&idea, "Grapple hook", &items).unwrap().is_empty());
        assert_eq!(calls().lines().count(), n_calls + 1, "only the pr view");
        // after the decision: receipt + close
        s.db.decide_review(id, ReviewStatus::Accepted, None, Some("Assets/x/Icon.png")).unwrap();
        let items: Vec<ReviewItem> = s.db.review_items(None).unwrap();
        ctx.asset_receipt(&idea, &[(actions[0].clone(), None)], &items).unwrap();
        assert!(calls().contains("pr close 3 --repo o/r --comment All staged assets are decided"));
        let a = s.team_assets(&idea).unwrap();
        assert!(a.closed && a.log.len() == 1 && a.log[0].by == "alice");
        s.shutdown().await;
    }
}
