//! Team review mode: Tier-1 (blueprint) and Tier-2 (asset) approvals, plus the feature-PR merge
//! check, through GitHub pull-request reviews — using **your own** `gh auth login` (the studio
//! stores no GitHub token).
//!
//! Per-project opt-in in `.gamedev-agent/project.toml`:
//!
//! ```toml
//! [team]
//! enabled = false               # nothing is pushed / posted to GitHub while this is false
//! reviewers = ["alice", "bob"]  # GitHub logins; empty = anyone with write access (owner/member/collaborator)
//! required_approvals = 1
//! allow_self_approval = true    # the PR author's (your) `/approve` comment counts
//! on_changes_requested = "revise"   # or "reject"
//! merge_blueprint_doc = false   # merge the blueprint PR (Docs/blueprints/<idea>.md) instead of closing it
//! draft = true                  # open blueprint / asset PRs as drafts
//! ```
//!
//! This module is pure (settings, `gh` argv builders, review-state → decision rules, the
//! comment-command parser and the Markdown renderers); the [`crate::engine`] side (`engine/team.rs`)
//! pushes branches, polls PRs and applies decisions.
//!
//! **Who counts:** only the configured reviewers (or, with an empty list, users GitHub reports as
//! OWNER / MEMBER / COLLABORATOR) — commands and reviews from anyone else are ignored. GitHub does
//! not let a PR author approve their own PR, so "self-approval" means the author's `/approve`
//! comment, and only when `allow_self_approval` is on.

use crate::blueprint::FeatureBlueprint;
use crate::capabilities::ProjectCapabilities;
use crate::github_sync::Gh;
use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

/// GitHub rejects comment bodies over 65 536 characters.
const MAX_COMMENT: usize = 60_000;

// ------------------------------------------------------------------ settings

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum OnChangesRequested {
    /// Feed the review bodies back as constraints → the orchestrator re-drafts, the PR gets a new revision.
    #[default]
    Revise,
    /// Reject the idea with the review bodies as the reason.
    Reject,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct TeamSettings {
    pub enabled: bool,
    pub reviewers: Vec<String>,
    pub required_approvals: u32,
    pub allow_self_approval: bool,
    pub on_changes_requested: OnChangesRequested,
    pub merge_blueprint_doc: bool,
    pub draft: bool,
}

impl Default for TeamSettings {
    fn default() -> Self {
        Self {
            enabled: false,
            reviewers: vec![],
            required_approvals: 1,
            allow_self_approval: true,
            on_changes_requested: OnChangesRequested::Revise,
            merge_blueprint_doc: false,
            draft: true,
        }
    }
}

/// GitHub login rules: 1–39 alphanumerics or single hyphens, not starting/ending with '-'.
pub fn valid_login(l: &str) -> bool {
    !l.is_empty() && l.len() <= 39 && !l.starts_with('-') && !l.ends_with('-') && !l.contains("--") && l.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
}

impl TeamSettings {
    pub fn load(root: &Path) -> Result<Self> {
        let caps = ProjectCapabilities::load(root)?;
        Self::from_table(&caps.other)
    }

    pub fn from_table(t: &toml::Table) -> Result<Self> {
        match t.get("team") {
            Some(v) => v.clone().try_into().context("parsing [team] in .gamedev-agent/project.toml"),
            None => Ok(Self::default()),
        }
    }

    /// Write `[team]` into `project.toml`, keeping capabilities and every other table.
    pub fn save(&self, root: &Path) -> Result<()> {
        self.validate()?;
        let mut caps = ProjectCapabilities::load(root)?;
        caps.other.insert("team".into(), toml::Value::try_from(self)?);
        caps.save(root)
    }

    pub fn validate(&self) -> Result<()> {
        for r in &self.reviewers {
            if r.contains('/') {
                bail!("[team] reviewers: `{r}` looks like an org/team slug — list individual GitHub logins");
            }
            if !valid_login(r) {
                bail!("[team] reviewers: `{r}` is not a valid GitHub login");
            }
        }
        if !(1..=10).contains(&self.required_approvals) {
            bail!("[team] required_approvals must be between 1 and 10");
        }
        Ok(())
    }

    /// Parse a comma/space separated reviewer list (as typed in the UI); `@` prefixes are dropped.
    pub fn parse_reviewers(s: &str) -> Vec<String> {
        let mut seen = BTreeSet::new();
        s.split([',', ' ', ';', '\n']).map(|r| r.trim().trim_start_matches('@').to_owned()).filter(|r| !r.is_empty() && seen.insert(r.to_ascii_lowercase())).collect()
    }

    /// Is `login` one of the reviewers (or, with an empty list, someone with write access)?
    pub fn is_reviewer(&self, login: &str, association: &str) -> bool {
        if self.reviewers.is_empty() {
            matches!(association, "OWNER" | "MEMBER" | "COLLABORATOR")
        } else {
            self.reviewers.iter().any(|r| r.eq_ignore_ascii_case(login))
        }
    }

    /// Does this user's review / command count on a PR opened by `pr_author`?
    pub fn counts(&self, login: &str, association: &str, pr_author: &str) -> bool {
        if login.is_empty() {
            return false;
        }
        if !pr_author.is_empty() && login.eq_ignore_ascii_case(pr_author) {
            return self.allow_self_approval;
        }
        self.is_reviewer(login, association)
    }
}

// ------------------------------------------------------------------ gh JSON

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Login {
    pub login: String,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Oid {
    pub oid: String,
}

/// One entry of `gh pr view --json reviews`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Review {
    pub id: String,
    pub author: Login,
    pub author_association: String,
    pub body: String,
    pub submitted_at: Option<String>,
    /// APPROVED, CHANGES_REQUESTED, COMMENTED, DISMISSED or PENDING.
    pub state: String,
    pub commit: Option<Oid>,
}

/// One entry of `gh pr view --json comments` (conversation comments).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct PrComment {
    pub id: String,
    pub author: Login,
    pub author_association: String,
    pub body: String,
    pub created_at: String,
}

/// `gh pr view <n> --json` [`PR_VIEW_FIELDS`].
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct PrView {
    pub number: u64,
    pub url: String,
    /// OPEN, CLOSED or MERGED.
    pub state: String,
    pub is_draft: bool,
    pub author: Login,
    pub head_ref_oid: String,
    /// APPROVED / CHANGES_REQUESTED / REVIEW_REQUIRED — empty when the repo requires no reviews.
    pub review_decision: Option<String>,
    pub reviews: Vec<Review>,
    pub comments: Vec<PrComment>,
}

pub const PR_VIEW_FIELDS: &str = "number,url,state,isDraft,author,headRefOid,reviewDecision,reviews,comments";

pub fn parse_pr_view(json: &str) -> Result<PrView> {
    serde_json::from_str(json.trim()).context("gh pr view returned unexpected JSON")
}

/// ISO-8601 timestamp → unix ms (0 when missing/unparseable).
pub fn ts_ms(s: &str) -> i64 {
    s.trim().parse::<jiff::Timestamp>().map(|t| t.as_millisecond()).unwrap_or(0)
}

// ------------------------------------------------------------------ decisions

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "outcome", rename_all = "kebab-case")]
pub enum ReviewOutcome {
    Pending { approvals: Vec<String>, needed: u32 },
    Approved { by: Vec<String> },
    ChangesRequested { by: Vec<String>, feedback: String },
    Rejected { by: String, reason: String },
}

impl ReviewOutcome {
    pub fn label(&self) -> String {
        match self {
            ReviewOutcome::Pending { approvals, needed } => format!("waiting for approvals ({}/{needed})", approvals.len()),
            ReviewOutcome::Approved { by } => format!("approved by {}", at_list(by)),
            ReviewOutcome::ChangesRequested { by, .. } => format!("changes requested by {}", at_list(by)),
            ReviewOutcome::Rejected { by, .. } => format!("rejected by @{by}"),
        }
    }
}

pub fn at_list(v: &[String]) -> String {
    if v.is_empty() {
        return "—".into();
    }
    v.iter().map(|l| format!("@{l}")).collect::<Vec<_>>().join(", ")
}

#[derive(Debug, Clone, PartialEq)]
enum Vote {
    Approve,
    Changes(String),
    Reject(String),
    Clear,
}

/// What to take into account when computing a decision.
#[derive(Debug, Clone, Default)]
pub struct DecideOpts<'a> {
    /// Reviews of another commit than this one are stale (the blueprint was revised since).
    pub head_sha: Option<&'a str>,
    /// Commands (and reviews without a known commit) before this time (ms) are stale.
    pub since_ms: Option<i64>,
    /// Review / comment ids already acted on (a handled "changes requested" must not re-trigger).
    pub handled: Option<&'a BTreeSet<String>>,
    /// Honour `/approve` and `/reject <reason>` conversation comments.
    pub commands: bool,
}

/// Review state → gate decision. The **latest** decisive review (or command) per user wins;
/// COMMENTED/PENDING reviews don't change a vote, DISMISSED clears it; a `/reject` beats
/// "changes requested", which beats approvals; approvals need `required_approvals` distinct users.
pub fn decide(pr: &PrView, team: &TeamSettings, o: &DecideOpts) -> ReviewOutcome {
    let author = pr.author.login.as_str();
    let mut events: Vec<(i64, String, Vote)> = vec![];
    let fresh = |id: &str, at: i64| o.since_ms.is_none_or(|s| at >= s) && o.handled.is_none_or(|h| !h.contains(id));
    for r in &pr.reviews {
        if !team.counts(&r.author.login, &r.author_association, author) {
            continue;
        }
        let at = r.submitted_at.as_deref().map(ts_ms).unwrap_or(0);
        // a review of a known commit is judged by that commit (no clock involved); others by time
        let commit = r.commit.as_ref().map(|c| c.oid.as_str()).filter(|c| !c.is_empty());
        match (o.head_sha.filter(|h| !h.is_empty()), commit) {
            (Some(head), Some(c)) => {
                if c != head || o.handled.is_some_and(|h| h.contains(&r.id)) {
                    continue;
                }
            }
            _ if !fresh(&r.id, at) => continue,
            _ => {}
        }
        let vote = match r.state.as_str() {
            "APPROVED" => Vote::Approve,
            "CHANGES_REQUESTED" => Vote::Changes(r.body.trim().to_owned()),
            "DISMISSED" => Vote::Clear,
            _ => continue,
        };
        events.push((at, r.author.login.to_ascii_lowercase(), vote));
    }
    if o.commands {
        for c in &pr.comments {
            if !team.counts(&c.author.login, &c.author_association, author) {
                continue;
            }
            let at = ts_ms(&c.created_at);
            if !fresh(&c.id, at) {
                continue;
            }
            for cmd in parse_commands(&c.body) {
                let vote = match cmd.verb {
                    Verb::Approve if cmd.args.is_empty() => Vote::Approve,
                    Verb::Reject => Vote::Reject(if cmd.args.is_empty() { "rejected in team review".into() } else { cmd.args.clone() }),
                    _ => continue,
                };
                events.push((at, c.author.login.to_ascii_lowercase(), vote));
            }
        }
    }
    events.sort_by_key(|e| e.0); // stable: same-time events keep document order
    let mut latest: BTreeMap<String, Vote> = BTreeMap::new();
    for (_, who, v) in events {
        latest.insert(who, v);
    }
    // display names: keep the login spelling GitHub used
    let name = |lower: &str| -> String {
        pr.reviews.iter().map(|r| &r.author.login).chain(pr.comments.iter().map(|c| &c.author.login)).find(|l| l.eq_ignore_ascii_case(lower)).cloned().unwrap_or_else(|| lower.to_owned())
    };
    if let Some((who, Vote::Reject(reason))) = latest.iter().find(|(_, v)| matches!(v, Vote::Reject(_))) {
        return ReviewOutcome::Rejected { by: name(who), reason: reason.clone() };
    }
    let changes: Vec<(String, String)> = latest.iter().filter_map(|(w, v)| if let Vote::Changes(b) = v { Some((name(w), b.clone())) } else { None }).collect();
    if !changes.is_empty() {
        let feedback = changes.iter().map(|(w, b)| if b.is_empty() { format!("@{w} requested changes") } else { format!("@{w}: {b}") }).collect::<Vec<_>>().join("\n");
        return ReviewOutcome::ChangesRequested { by: changes.into_iter().map(|c| c.0).collect(), feedback };
    }
    let approvals: Vec<String> = latest.iter().filter(|(_, v)| **v == Vote::Approve).map(|(w, _)| name(w)).collect();
    if approvals.len() as u32 >= team.required_approvals {
        ReviewOutcome::Approved { by: approvals }
    } else {
        ReviewOutcome::Pending { approvals, needed: team.required_approvals }
    }
}

/// Feature PR: our rule, overridden by GitHub's own `reviewDecision` (branch protection) when set.
pub fn feature_pr_outcome(pr: &PrView, team: &TeamSettings) -> ReviewOutcome {
    let ours = decide(pr, team, &DecideOpts { commands: true, ..Default::default() });
    match (pr.review_decision.as_deref().unwrap_or(""), &ours) {
        ("CHANGES_REQUESTED", ReviewOutcome::Pending { .. } | ReviewOutcome::Approved { .. }) => {
            ReviewOutcome::ChangesRequested { by: vec![], feedback: "changes requested on GitHub".into() }
        }
        ("APPROVED", ReviewOutcome::Pending { approvals, .. }) => ReviewOutcome::Approved { by: if approvals.is_empty() { vec!["GitHub".into()] } else { approvals.clone() } },
        _ => ours,
    }
}

// ------------------------------------------------------------------ comment commands

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Verb {
    Approve,
    ApproveAll,
    Reject,
    SendBack,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Command {
    pub verb: Verb,
    pub args: String,
}

/// Slash commands at the start of a line: `/approve [asset]`, `/approve-all`,
/// `/reject [asset] [reason]`, `/send-back <asset> <feedback>` (alias `/revise`). Quoted lines
/// (`> …`) and fenced code blocks are ignored, so quoting someone else's command does nothing.
pub fn parse_commands(body: &str) -> Vec<Command> {
    let mut out = vec![];
    let mut fence = false;
    for line in body.lines() {
        let mut t = line.trim();
        if t.starts_with("```") || t.starts_with("~~~") {
            fence = !fence;
            continue;
        }
        if fence || t.starts_with('>') {
            continue;
        }
        if t.len() > 1 && t.starts_with('`') && t.ends_with('`') {
            t = t[1..t.len() - 1].trim();
        }
        let Some(rest) = t.strip_prefix('/') else { continue };
        let (word, args) = rest.split_once(char::is_whitespace).unwrap_or((rest, ""));
        let verb = match word.trim_end_matches([':', ',', '.']).to_ascii_lowercase().as_str() {
            "approve" | "lgtm" => Verb::Approve,
            "approve-all" | "approve_all" | "approveall" => Verb::ApproveAll,
            "reject" => Verb::Reject,
            "send-back" | "send_back" | "sendback" | "revise" => Verb::SendBack,
            _ => continue,
        };
        out.push(Command { verb, args: args.trim().to_owned() });
    }
    out
}

/// First argument as an asset token (`#12`, `12`, `` `Hero Sword.png` ``, `"Hero Sword"`, or a bare
/// word) and the rest (reason / feedback, with a leading `:`/`-` dropped).
pub fn split_asset(args: &str) -> Option<(String, String)> {
    let a = args.trim();
    if a.is_empty() {
        return None;
    }
    let (tok, rest) = match a.chars().next() {
        Some(q @ ('`' | '"' | '\'')) => {
            let inner = &a[1..];
            match inner.find(q) {
                Some(end) => (inner[..end].to_owned(), &inner[end + 1..]),
                None => (inner.to_owned(), ""),
            }
        }
        _ => {
            let (t, r) = a.split_once(char::is_whitespace).unwrap_or((a, ""));
            (t.trim_end_matches([':', ',', ';']).to_owned(), r)
        }
    };
    let rest = rest.trim().trim_start_matches([':', '-', '–', '—']).trim().to_owned();
    (!tok.trim().is_empty()).then(|| (tok.trim().to_owned(), rest))
}

/// A staged asset as referenced from review comments.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AssetRef {
    pub id: i64,
    pub asset_id: Option<String>,
    /// Worktree-relative path (`_Staging/<idea>/…/Hero.png`).
    pub path: String,
    pub pending: bool,
}

/// Resolve an asset token to a review item id (unique match on #id, blueprint asset id, file
/// name, file stem or path; case-insensitive).
pub fn resolve_asset(token: &str, items: &[AssetRef]) -> std::result::Result<i64, String> {
    let t = token.trim().trim_start_matches('#');
    if let Ok(n) = t.parse::<i64>() {
        return items.iter().find(|i| i.id == n).map(|i| i.id).ok_or_else(|| format!("there is no asset #{n} in this review"));
    }
    let tl = t.to_ascii_lowercase();
    let hits: BTreeSet<i64> = items
        .iter()
        .filter(|i| {
            let p = i.path.replace('\\', "/").to_ascii_lowercase();
            let file = p.rsplit('/').next().unwrap_or(&p).to_owned();
            let stem = file.rsplit_once('.').map(|(s, _)| s.to_owned()).unwrap_or(file.clone());
            i.asset_id.as_deref().is_some_and(|a| a.eq_ignore_ascii_case(t)) || file == tl || stem == tl || p == tl || p.ends_with(&format!("/{tl}"))
        })
        .map(|i| i.id)
        .collect();
    match hits.len() {
        1 => Ok(*hits.iter().next().unwrap()),
        0 => Err(format!("no staged asset matches `{t}`")),
        _ => Err(format!("`{t}` matches several assets ({}) — use the #id", hits.iter().map(|i| format!("#{i}")).collect::<Vec<_>>().join(", "))),
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "verdict", content = "text", rename_all = "kebab-case")]
pub enum AssetVerdict {
    Accept,
    Reject(String),
    SendBack(String),
}

impl AssetVerdict {
    pub fn key(&self) -> &'static str {
        match self {
            AssetVerdict::Accept => "accepted",
            AssetVerdict::Reject(_) => "rejected",
            AssetVerdict::SendBack(_) => "sent back",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AssetAction {
    /// Comment / review id the command came from.
    pub source: String,
    pub by: String,
    pub item: i64,
    pub verdict: AssetVerdict,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AssetPlan {
    pub actions: Vec<AssetAction>,
    /// Answers to post back (unknown asset, already decided…) — only for allowed reviewers.
    pub replies: Vec<String>,
    /// Comment/review ids consumed by this pass (never evaluated again).
    pub processed: Vec<String>,
    /// Local log lines (ignored commands from non-reviewers…), never posted.
    pub ignored: Vec<String>,
}

/// Tier-2: turn `/approve`, `/reject`, `/send-back`, `/approve-all` comments (and review bodies)
/// of allowed reviewers into per-asset decisions. The first decision per asset in a pass wins;
/// assets that are no longer pending get a reply instead.
pub fn plan_asset_actions(pr: &PrView, team: &TeamSettings, items: &[AssetRef], done: &BTreeSet<String>) -> AssetPlan {
    let author = pr.author.login.as_str();
    let mut sources: Vec<(i64, &str, &str, &str, &str)> = pr
        .comments
        .iter()
        .map(|c| (ts_ms(&c.created_at), c.id.as_str(), c.author.login.as_str(), c.author_association.as_str(), c.body.as_str()))
        .chain(pr.reviews.iter().filter(|r| !r.body.trim().is_empty()).map(|r| (r.submitted_at.as_deref().map(ts_ms).unwrap_or(0), r.id.as_str(), r.author.login.as_str(), r.author_association.as_str(), r.body.as_str())))
        .filter(|s| !s.1.is_empty() && !done.contains(s.1))
        .collect();
    sources.sort_by_key(|s| s.0);
    let mut plan = AssetPlan::default();
    let mut decided: BTreeSet<i64> = BTreeSet::new();
    for (_, id, login, assoc, body) in sources {
        let cmds = parse_commands(body);
        plan.processed.push(id.to_owned());
        if cmds.is_empty() {
            continue;
        }
        if !team.counts(login, assoc, author) {
            plan.ignored.push(format!("ignored {} command(s) from @{login} (not a configured reviewer)", cmds.len()));
            continue;
        }
        for cmd in cmds {
            let mut settle = |item: i64, verdict: AssetVerdict, plan: &mut AssetPlan| {
                let Some(it) = items.iter().find(|i| i.id == item) else { return };
                if !it.pending {
                    plan.replies.push(format!("@{login}: #{item} was already decided — ignored"));
                } else if decided.insert(item) {
                    plan.actions.push(AssetAction { source: id.to_owned(), by: login.to_owned(), item, verdict });
                }
            };
            match cmd.verb {
                Verb::ApproveAll => {
                    for it in items.iter().filter(|i| i.pending) {
                        settle(it.id, AssetVerdict::Accept, &mut plan);
                    }
                }
                verb => {
                    let Some((tok, rest)) = split_asset(&cmd.args) else {
                        plan.replies.push(format!("@{login}: name the asset, e.g. `/{} #12` (or `/approve-all`)", match verb {
                            Verb::Approve => "approve",
                            Verb::Reject => "reject",
                            _ => "send-back",
                        }));
                        continue;
                    };
                    let item = match resolve_asset(&tok, items) {
                        Ok(i) => i,
                        Err(e) => {
                            plan.replies.push(format!("@{login}: {e}"));
                            continue;
                        }
                    };
                    let verdict = match verb {
                        Verb::Approve => AssetVerdict::Accept,
                        Verb::Reject => AssetVerdict::Reject(if rest.is_empty() { format!("rejected in team review by @{login}") } else { format!("{rest} (@{login})") }),
                        _ if rest.is_empty() => {
                            plan.replies.push(format!("@{login}: `/send-back {tok}` needs feedback, e.g. `/send-back {tok} make the blade longer`"));
                            continue;
                        }
                        _ => AssetVerdict::SendBack(format!("{rest} (@{login})")),
                    };
                    settle(item, verdict, &mut plan);
                }
            }
        }
    }
    plan
}

// ------------------------------------------------------------------ persisted state

/// A review/comment as shown in the gate card.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Remark {
    pub login: String,
    /// Review state (APPROVED, CHANGES_REQUESTED…) or "COMMENT".
    pub kind: String,
    pub body: String,
    pub at: String,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct PrSnapshot {
    pub state: String,
    pub outcome: Option<ReviewOutcome>,
    pub remarks: Vec<Remark>,
    pub fetched_ms: i64,
}

impl PrSnapshot {
    pub fn of(pr: &PrView, outcome: Option<ReviewOutcome>, now_ms: i64) -> Self {
        let mut remarks: Vec<Remark> = pr
            .reviews
            .iter()
            .filter(|r| r.state != "PENDING")
            .map(|r| Remark { login: r.author.login.clone(), kind: r.state.clone(), body: clip(r.body.trim(), 600), at: r.submitted_at.clone().unwrap_or_default() })
            .chain(pr.comments.iter().filter(|c| !c.body.contains(STUDIO_MARK)).map(|c| Remark { login: c.author.login.clone(), kind: "COMMENT".into(), body: clip(c.body.trim(), 600), at: c.created_at.clone() }))
            .collect();
        remarks.sort_by_key(|r| ts_ms(&r.at));
        let skip = remarks.len().saturating_sub(20);
        Self { state: pr.state.clone(), outcome, remarks: remarks.into_iter().skip(skip).collect(), fetched_ms: now_ms }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Resolution {
    /// approved / rejected
    pub decision: String,
    pub by: Vec<String>,
    /// "github" (reviews / commands) or "owner" (the local buttons — an override).
    pub source: String,
    pub at_ms: i64,
}

/// Tier-1 blueprint PR (`studio/<idea>/blueprint`), db meta `team-bp:<idea>`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct BlueprintPr {
    pub number: u64,
    pub url: String,
    pub branch: String,
    pub head_sha: String,
    pub doc_hash: String,
    pub pushed_ms: i64,
    pub revision: u32,
    /// A revision was requested; wait for the re-drafted blueprint before evaluating again.
    pub revising: bool,
    /// "github" while a revision requested in review is being drafted (vs. an owner revision).
    pub revise_source: String,
    pub handled: BTreeSet<String>,
    pub resolved: Option<Resolution>,
    pub closed: bool,
    pub snapshot: Option<PrSnapshot>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AssetLogEntry {
    pub item: i64,
    pub verdict: String,
    pub by: String,
    pub at_ms: i64,
}

/// Tier-2 asset PR (`studio/<idea>/assets`), db meta `team-assets:<idea>`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct AssetsPr {
    pub number: u64,
    pub url: String,
    pub branch: String,
    pub head_sha: String,
    /// review item id → revision posted (a resubmission after "send back" is posted again).
    pub posted: BTreeMap<i64, i64>,
    pub processed: BTreeSet<String>,
    pub log: Vec<AssetLogEntry>,
    pub closed: bool,
    pub snapshot: Option<PrSnapshot>,
}

/// The feature PR opened by "Open PR", db meta `team-pr:<idea>`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct FeaturePr {
    pub url: String,
    pub snapshot: Option<PrSnapshot>,
    /// Owner override of the merge block (ms) — logged and commented on the PR.
    #[serde(rename = "override")]
    pub override_ms: Option<i64>,
}

impl FeaturePr {
    pub fn approved(&self) -> bool {
        matches!(self.snapshot.as_ref().and_then(|s| s.outcome.as_ref()), Some(ReviewOutcome::Approved { .. }))
    }
}

// ------------------------------------------------------------------ rendering

/// Marker in every comment the studio posts (so they are not shown back as reviewer remarks).
pub const STUDIO_MARK: &str = "<!-- gamedev-agent-studio -->";

pub fn clip(s: &str, max: usize) -> String {
    if s.len() <= max {
        return s.to_owned();
    }
    let mut end = max;
    while !s.is_char_boundary(end) {
        end -= 1;
    }
    format!("{}…", &s[..end])
}

/// Comment body with the studio marker, clipped to GitHub's limit.
pub fn studio_comment(body: &str) -> String {
    clip(&format!("{}\n\n{STUDIO_MARK}", body.trim_end()), MAX_COMMENT)
}

pub fn blueprint_doc_path(idea: &str) -> String {
    format!("Docs/blueprints/{idea}.md")
}

pub fn blueprint_branch(idea: &str) -> String {
    format!("studio/{idea}/blueprint")
}

pub fn assets_branch(idea: &str) -> String {
    format!("studio/{idea}/assets")
}

pub fn doc_hash(doc: &str) -> String {
    use sha2::Digest;
    sha2::Sha256::digest(doc.as_bytes()).iter().take(8).map(|b| format!("{b:02x}")).collect()
}

/// `Docs/blueprints/<idea>.md` — the reviewable blueprint document.
pub fn blueprint_doc(idea: &str, bp: &FeatureBlueprint) -> String {
    let mut s = format!("<!-- Feature Blueprint {idea} — generated by GameDev Agent Studio -->\n\n{}", bp.to_markdown());
    if !bp.critique.is_empty() {
        s += "\n## Adversarial critique\n";
        for c in &bp.critique {
            s += &format!("- **{}** ({}) {} — {} → {}\n", c.severity, c.role.badge(), c.title, c.detail, c.suggestion);
        }
    }
    if !bp.risks.is_empty() {
        s += "\n## Risks\n";
        for r in &bp.risks {
            s += &format!("- {r}\n");
        }
    }
    if !bp.constraints.is_empty() {
        s += "\n## Human constraints\n";
        for r in &bp.constraints {
            s += &format!("- {r}\n");
        }
    }
    s
}

fn how_to_review(team: &TeamSettings) -> String {
    let who = if team.reviewers.is_empty() { "anyone with write access".to_owned() } else { at_list(&team.reviewers) };
    let changes = match team.on_changes_requested {
        OnChangesRequested::Revise => "**Request changes** with what to change — the orchestrator re-drafts the blueprint and pushes a new revision here",
        OnChangesRequested::Reject => "**Request changes** to reject the idea (your review text is the reason)",
    };
    format!(
        "### How to review\n- **Approve** this PR (or comment `/approve`) — {} approval(s) from {who} start the agents\n- {changes}\n- Comment `/reject <reason>` to drop the idea\n\nOnly reviews from {who} count{}.",
        team.required_approvals,
        if team.allow_self_approval { " (plus the author's `/approve`)" } else { "" }
    )
}

pub fn blueprint_pr_title(bp: &FeatureBlueprint) -> String {
    format!("Blueprint: {}", bp.title.trim()).chars().take(240).collect()
}

pub fn blueprint_pr_body(idea: &str, bp: &FeatureBlueprint, team: &TeamSettings) -> String {
    studio_comment(&format!(
        "## Tier-1 gate · {}\n\n{}\n\nThe full blueprint is in [`{}`]({}) (rendered in *Files changed*).\n\n{}\n\n_Opened by GameDev Agent Studio (team review mode). This PR is only a review vehicle — it is closed (not merged) once the gate is decided{}._",
        bp.title.trim(),
        bp.summary.trim(),
        blueprint_doc_path(idea),
        blueprint_doc_path(idea),
        how_to_review(team),
        if team.merge_blueprint_doc { ", unless the project merges approved blueprint docs" } else { "" }
    ))
}

pub fn revision_comment(revision: u32, constraints: &[String]) -> String {
    let mut s = format!("📝 **Blueprint revision {revision}** pushed — please review again (earlier reviews no longer count).");
    if !constraints.is_empty() {
        s += "\n\nConstraints so far:\n";
        for c in constraints {
            s += &format!("- {}\n", clip(c, 400));
        }
    }
    studio_comment(&s)
}

/// One staged asset for the Tier-2 PR.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct AssetEntry {
    pub id: i64,
    pub name: String,
    pub kind: String,
    pub role: String,
    pub auto_pass: bool,
    pub notes: String,
    /// Repo paths (on the assets branch) of pushed images: the asset itself and/or previews.
    pub thumbs: Vec<String>,
    pub size_bytes: Option<u64>,
}

fn url_path(p: &str) -> String {
    p.bytes()
        .map(|b| if b.is_ascii_alphanumeric() || b"/._-".contains(&b) { (b as char).to_string() } else { format!("%{b:02X}") })
        .collect()
}

/// Raw link to a pushed file (renders for anyone who can see the repo, private repos included).
pub fn raw_url(repo: &str, sha: &str, path: &str) -> String {
    format!("https://github.com/{repo}/blob/{sha}/{}?raw=true", url_path(path))
}

pub fn assets_markdown(title: &str, repo: &str, sha: &str, entries: &[AssetEntry], first: bool) -> String {
    let mut s = if first {
        format!("## Tier-2 asset review · {}\n\nStaged assets waiting for a decision:\n\n", title.trim())
    } else {
        "### New staged assets\n\n".to_owned()
    };
    s += "| # | Asset | Kind | Agent | Automated checks | Preview |\n|---|---|---|---|---|---|\n";
    for e in entries {
        let size = e.size_bytes.map(|b| format!(" ({:.1} KB)", b as f64 / 1024.0)).unwrap_or_default();
        let checks = if e.auto_pass { "✅ passed".to_owned() } else { "⚠️ failed".to_owned() };
        let notes = if e.notes.trim().is_empty() { String::new() } else { format!("<br>{}", clip(&e.notes.replace('\n', " ").replace('|', "/"), 200)) };
        let preview = if e.thumbs.is_empty() {
            "—".to_owned()
        } else {
            e.thumbs.iter().take(3).map(|t| format!("<img src=\"{}\" width=\"160\">", raw_url(repo, sha, t))).collect::<Vec<_>>().join(" ")
        };
        s += &format!("| #{} | `{}`{size}{notes} | {} | {} | {checks} | {preview} |\n", e.id, e.name.replace('|', "/"), e.kind, e.role);
    }
    s += "\n**Commands** (one per line, by configured reviewers): `/approve #12`, `/approve-all`, `/reject #12 too noisy`, `/send-back #12 make the blade longer`. Assets can also be named by file name.";
    studio_comment(&s)
}

// ------------------------------------------------------------------ gh argv

fn sv(v: &[&str]) -> Vec<String> {
    v.iter().map(|s| s.to_string()).collect()
}

pub fn pr_create_args(gh: &Gh, base: &str, head: &str, title: &str, body_file: &Path, draft: bool, reviewers: &[String]) -> Vec<String> {
    let mut a = sv(&["pr", "create", "--repo", &gh.repo, "--base", base, "--head", head, "--title", title, "--body-file"]);
    a.push(body_file.to_string_lossy().into_owned());
    if draft {
        a.push("--draft".into());
    }
    if !reviewers.is_empty() {
        a.extend(["--reviewer".into(), reviewers.join(",")]);
    }
    a
}

pub fn pr_view_args(gh: &Gh, pr: &str) -> Vec<String> {
    sv(&["pr", "view", pr, "--repo", &gh.repo, "--json", PR_VIEW_FIELDS])
}

pub fn pr_comment_args(gh: &Gh, pr: &str, body_file: &Path) -> Vec<String> {
    let mut a = sv(&["pr", "comment", pr, "--repo", &gh.repo, "--body-file"]);
    a.push(body_file.to_string_lossy().into_owned());
    a
}

pub fn pr_add_reviewers_args(gh: &Gh, pr: &str, reviewers: &[String]) -> Vec<String> {
    sv(&["pr", "edit", pr, "--repo", &gh.repo, "--add-reviewer", &reviewers.join(",")])
}

pub fn pr_close_args(gh: &Gh, pr: &str, comment: &str, delete_branch: bool) -> Vec<String> {
    let mut a = sv(&["pr", "close", pr, "--repo", &gh.repo, "--comment", &clip(comment, 2000)]);
    if delete_branch {
        a.push("--delete-branch".into());
    }
    a
}

pub fn pr_ready_args(gh: &Gh, pr: &str) -> Vec<String> {
    sv(&["pr", "ready", pr, "--repo", &gh.repo])
}

pub fn pr_merge_args(gh: &Gh, pr: &str) -> Vec<String> {
    sv(&["pr", "merge", pr, "--repo", &gh.repo, "--squash", "--delete-branch"])
}

/// `https://github.com/o/r/pull/7` → 7.
pub fn parse_pr_url(out: &str) -> Option<(u64, String)> {
    out.lines().rev().map(str::trim).find_map(|l| {
        let (_, n) = l.rsplit_once("/pull/")?;
        Some((n.trim_end_matches('/').parse().ok()?, l.to_owned()))
    })
}

/// Temp body file under `<project>/.gamedev-studio/team/` (git-ignored), removed on drop.
pub struct BodyFile(pub std::path::PathBuf);

impl BodyFile {
    pub fn new(root: &Path, body: &str) -> Result<Self> {
        use std::sync::atomic::{AtomicU64, Ordering};
        static N: AtomicU64 = AtomicU64::new(0);
        let dir = root.join(".gamedev-studio").join("team");
        std::fs::create_dir_all(&dir)?;
        let p = dir.join(format!("body-{}-{}.md", std::process::id(), N.fetch_add(1, Ordering::Relaxed)));
        std::fs::write(&p, body)?;
        Ok(Self(p))
    }
}

impl Drop for BodyFile {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

/// Thin `gh pr …` wrapper used by the engine.
pub struct TeamGh<'a>(pub &'a Gh);

impl TeamGh<'_> {
    pub fn create_pr(&self, base: &str, head: &str, title: &str, body: &str, draft: bool, reviewers: &[String]) -> Result<(u64, String)> {
        let f = BodyFile::new(&self.0.cwd, body)?;
        let out = self.0.run(&pr_create_args(self.0, base, head, title, &f.0, draft, reviewers))?;
        parse_pr_url(&out).with_context(|| format!("gh pr create printed no PR URL: {}", out.trim()))
    }

    pub fn view(&self, pr: &str) -> Result<PrView> {
        parse_pr_view(&self.0.run(&pr_view_args(self.0, pr))?)
    }

    pub fn comment(&self, pr: &str, body: &str) -> Result<()> {
        let f = BodyFile::new(&self.0.cwd, &studio_comment(body))?;
        self.0.run(&pr_comment_args(self.0, pr, &f.0)).map(|_| ())
    }

    pub fn add_reviewers(&self, pr: &str, reviewers: &[String]) -> Result<()> {
        if reviewers.is_empty() {
            return Ok(());
        }
        self.0.run(&pr_add_reviewers_args(self.0, pr, reviewers)).map(|_| ())
    }

    pub fn close(&self, pr: &str, comment: &str, delete_branch: bool) -> Result<()> {
        self.0.run(&pr_close_args(self.0, pr, comment, delete_branch)).map(|_| ())
    }

    /// Mark ready (drafts can't be merged) and squash-merge.
    pub fn merge(&self, pr: &str, was_draft: bool) -> Result<()> {
        if was_draft {
            self.0.run(&pr_ready_args(self.0, pr))?;
        }
        self.0.run(&pr_merge_args(self.0, pr)).map(|_| ())
    }
}

// ------------------------------------------------------------------ branch publishing

fn git_env(repo: &Path, index: Option<&Path>, args: &[&str]) -> Result<String> {
    let mut c = studio_proc::std_command(studio_proc::Tool::Git.default_program());
    c.args(args).current_dir(repo).stdin(std::process::Stdio::null());
    if let Some(i) = index {
        c.env("GIT_INDEX_FILE", i);
    }
    let out = c.output().context("running git")?;
    if !out.status.success() {
        bail!("git {} failed: {}", args.first().copied().unwrap_or(""), String::from_utf8_lossy(&out.stderr).trim());
    }
    Ok(String::from_utf8_lossy(&out.stdout).trim().to_owned())
}

/// The commit a review branch starts from: `origin/<default>` when known (so the PR shows only
/// the studio's files), else the local default branch, else HEAD.
pub fn review_base(repo: &Path, default_branch: &str) -> Result<String> {
    for r in [format!("refs/remotes/origin/{default_branch}"), format!("refs/heads/{default_branch}"), "HEAD".to_owned()] {
        if let Ok(s) = git_env(repo, None, &["rev-parse", "--verify", "--quiet", &format!("{r}^{{commit}}")]) {
            if !s.is_empty() {
                return Ok(s);
            }
        }
    }
    bail!("no commit to base the review branch on")
}

/// Commit `files` (repo path → source file) on top of `branch` (or `base` when the branch does
/// not exist yet) **without touching the working tree or the real index** (a private index file
/// under `.gamedev-studio/`), update `refs/heads/<branch>` and return the new commit.
/// Files are stored as-is (`--no-filters`: no LFS clean filter, no line-ending conversion).
pub fn commit_to_branch(repo: &Path, branch: &str, base: &str, files: &[(String, std::path::PathBuf)], message: &str) -> Result<String> {
    if files.is_empty() {
        bail!("nothing to commit on {branch}");
    }
    let parent = git_env(repo, None, &["rev-parse", "--verify", "--quiet", &format!("refs/heads/{branch}")]).ok().filter(|s| !s.is_empty()).unwrap_or_else(|| base.to_owned());
    let dir = repo.join(".gamedev-studio").join("team");
    std::fs::create_dir_all(&dir)?;
    let index = dir.join(format!("index-{}-{}", std::process::id(), branch.replace('/', "_")));
    let _ = std::fs::remove_file(&index);
    let r = (|| -> Result<String> {
        git_env(repo, Some(&index), &["read-tree", &parent])?;
        for (path, src) in files {
            if path.split('/').any(|c| c.is_empty() || c == "..") || path.starts_with(".git") {
                bail!("refusing to write `{path}` on the review branch");
            }
            let blob = git_env(repo, None, &["hash-object", "-w", "--no-filters", &src.to_string_lossy()])?;
            git_env(repo, Some(&index), &["update-index", "--add", "--cacheinfo", &format!("100644,{blob},{path}")])?;
        }
        let tree = git_env(repo, Some(&index), &["write-tree"])?;
        // like save points: the developer's identity when configured, else the studio's
        let mut args: Vec<&str> = crate::gitops::identity_args(repo);
        args.extend(["commit-tree", tree.as_str(), "-p", parent.as_str(), "-m", message]);
        let commit = git_env(repo, None, &args)?;
        git_env(repo, None, &["update-ref", &format!("refs/heads/{branch}"), &commit])?;
        Ok(commit)
    })();
    let _ = std::fs::remove_file(&index);
    r
}

/// Push a review branch (the studio's own `studio/<idea>/{blueprint,assets}` refs only).
pub fn push_branch(repo: &Path, branch: &str) -> Result<()> {
    if !branch.starts_with("studio/") {
        bail!("refusing to push `{branch}` — team review only pushes studio/<idea>/… branches");
    }
    git_env(repo, None, &["push", "--quiet", "origin", &format!("refs/heads/{branch}:refs/heads/{branch}")]).map(|_| ())
}

/// Image files worth pushing as thumbnails.
pub fn is_thumb(path: &Path) -> bool {
    path.extension().and_then(|e| e.to_str()).is_some_and(|e| matches!(e.to_ascii_lowercase().as_str(), "png" | "jpg" | "jpeg" | "gif" | "webp"))
}

/// Safe file-name component for the assets branch.
pub fn safe_name(s: &str) -> String {
    let n: String = s.chars().map(|c| if c.is_ascii_alphanumeric() || "._-".contains(c) { c } else { '_' }).collect();
    let n = n.trim_matches('.').to_owned();
    if n.is_empty() { "file".into() } else { n.chars().take(80).collect() }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rv(id: &str, login: &str, assoc: &str, state: &str, at: &str, body: &str, commit: &str) -> Review {
        Review {
            id: id.into(),
            author: Login { login: login.into() },
            author_association: assoc.into(),
            body: body.into(),
            submitted_at: Some(at.into()),
            state: state.into(),
            commit: (!commit.is_empty()).then(|| Oid { oid: commit.into() }),
        }
    }

    fn cm(id: &str, login: &str, assoc: &str, at: &str, body: &str) -> PrComment {
        PrComment { id: id.into(), author: Login { login: login.into() }, author_association: assoc.into(), body: body.into(), created_at: at.into() }
    }

    fn pr(reviews: Vec<Review>, comments: Vec<PrComment>) -> PrView {
        PrView { number: 7, url: "https://github.com/o/r/pull/7".into(), state: "OPEN".into(), author: Login { login: "owner".into() }, reviews, comments, ..Default::default() }
    }

    fn team(reviewers: &[&str], n: u32) -> TeamSettings {
        TeamSettings { enabled: true, reviewers: reviewers.iter().map(|s| s.to_string()).collect(), required_approvals: n, ..Default::default() }
    }

    const T1: &str = "2026-12-01T10:00:00Z";
    const T2: &str = "2026-12-01T11:00:00Z";
    const T3: &str = "2026-12-01T12:00:00Z";

    #[test]
    fn distinct_reviewers_and_required_approvals() {
        let t = team(&["alice", "bob"], 2);
        let o = DecideOpts::default();
        // the same reviewer approving twice is one approval
        let p = pr(vec![rv("1", "alice", "COLLABORATOR", "APPROVED", T1, "", ""), rv("2", "Alice", "COLLABORATOR", "APPROVED", T2, "", "")], vec![]);
        assert_eq!(decide(&p, &t, &o), ReviewOutcome::Pending { approvals: vec!["alice".into()], needed: 2 });
        let p = pr(vec![rv("1", "alice", "COLLABORATOR", "APPROVED", T1, "", ""), rv("2", "bob", "COLLABORATOR", "APPROVED", T2, "", "")], vec![]);
        assert_eq!(decide(&p, &t, &o), ReviewOutcome::Approved { by: vec!["alice".into(), "bob".into()] });
        // non-reviewers never count, even with write access
        let p = pr(vec![rv("1", "alice", "MEMBER", "APPROVED", T1, "", ""), rv("2", "mallory", "OWNER", "APPROVED", T2, "", "")], vec![]);
        assert!(matches!(decide(&p, &t, &o), ReviewOutcome::Pending { .. }));
        // empty list = anyone with write access
        let open = team(&[], 1);
        let p = pr(vec![rv("1", "drive-by", "NONE", "APPROVED", T1, "", "")], vec![]);
        assert!(matches!(decide(&p, &open, &o), ReviewOutcome::Pending { .. }));
        let p = pr(vec![rv("1", "carol", "MEMBER", "APPROVED", T1, "", "")], vec![]);
        assert_eq!(decide(&p, &open, &o), ReviewOutcome::Approved { by: vec!["carol".into()] });
    }

    #[test]
    fn latest_review_per_user_wins_and_dismissed_clears() {
        let t = team(&["alice", "bob"], 1);
        let o = DecideOpts::default();
        let p = pr(vec![rv("1", "alice", "MEMBER", "CHANGES_REQUESTED", T1, "smaller scope", ""), rv("2", "alice", "MEMBER", "APPROVED", T2, "", "")], vec![]);
        assert_eq!(decide(&p, &t, &o), ReviewOutcome::Approved { by: vec!["alice".into()] });
        let p = pr(vec![rv("1", "alice", "MEMBER", "APPROVED", T1, "", ""), rv("2", "alice", "MEMBER", "CHANGES_REQUESTED", T2, "no", "")], vec![]);
        assert_eq!(decide(&p, &t, &o), ReviewOutcome::ChangesRequested { by: vec!["alice".into()], feedback: "@alice: no".into() });
        // a later COMMENTED review doesn't change the vote
        let p = pr(vec![rv("1", "alice", "MEMBER", "APPROVED", T1, "", ""), rv("2", "alice", "MEMBER", "COMMENTED", T2, "nit", "")], vec![]);
        assert!(matches!(decide(&p, &t, &o), ReviewOutcome::Approved { .. }));
        // dismissed review = no vote
        let p = pr(vec![rv("1", "alice", "MEMBER", "DISMISSED", T1, "", "")], vec![]);
        assert_eq!(decide(&p, &t, &o), ReviewOutcome::Pending { approvals: vec![], needed: 1 });
        // out-of-order input is sorted by time
        let p = pr(vec![rv("2", "bob", "MEMBER", "APPROVED", T3, "", ""), rv("1", "bob", "MEMBER", "CHANGES_REQUESTED", T1, "x", "")], vec![]);
        assert!(matches!(decide(&p, &t, &o), ReviewOutcome::Approved { .. }));
        // changes requested by one reviewer blocks the other's approval
        let p = pr(vec![rv("1", "alice", "MEMBER", "APPROVED", T1, "", ""), rv("2", "bob", "MEMBER", "CHANGES_REQUESTED", T2, "", "")], vec![]);
        assert_eq!(decide(&p, &t, &o), ReviewOutcome::ChangesRequested { by: vec!["bob".into()], feedback: "@bob requested changes".into() });
    }

    #[test]
    fn stale_reviews_and_handled_ids_are_skipped() {
        let t = team(&["alice"], 1);
        let p = pr(vec![rv("r1", "alice", "MEMBER", "CHANGES_REQUESTED", T1, "add a test", "old")], vec![]);
        let handled: BTreeSet<String> = ["r1".to_string()].into();
        assert!(matches!(decide(&p, &t, &DecideOpts { head_sha: Some("new"), ..Default::default() }), ReviewOutcome::Pending { .. }), "review of an older revision");
        assert!(matches!(decide(&p, &t, &DecideOpts { head_sha: Some("old"), ..Default::default() }), ReviewOutcome::ChangesRequested { .. }));
        assert!(matches!(decide(&p, &t, &DecideOpts { handled: Some(&handled), ..Default::default() }), ReviewOutcome::Pending { .. }));
        assert!(matches!(decide(&p, &t, &DecideOpts { since_ms: Some(ts_ms(T2)), ..Default::default() }), ReviewOutcome::Pending { .. }));
    }

    #[test]
    fn self_approval_rule_and_commands() {
        let mut t = team(&["alice"], 1);
        let o = DecideOpts { commands: true, ..Default::default() };
        // the PR author (the studio user) comments /approve
        let p = pr(vec![], vec![cm("c1", "owner", "OWNER", T1, "/approve")]);
        assert_eq!(decide(&p, &t, &o), ReviewOutcome::Approved { by: vec!["owner".into()] });
        t.allow_self_approval = false;
        assert!(matches!(decide(&p, &t, &o), ReviewOutcome::Pending { .. }));
        // without `commands`, comments are not votes
        let p = pr(vec![], vec![cm("c1", "alice", "MEMBER", T1, "/approve")]);
        assert!(matches!(decide(&p, &t, &DecideOpts::default()), ReviewOutcome::Pending { .. }));
        assert!(matches!(decide(&p, &t, &o), ReviewOutcome::Approved { .. }));
        // /reject beats approvals, quoted commands do nothing, non-reviewers are ignored
        let p = pr(
            vec![rv("1", "alice", "MEMBER", "APPROVED", T1, "", "")],
            vec![cm("c1", "mallory", "NONE", T2, "/reject spam"), cm("c2", "alice", "MEMBER", T2, "> /reject quoted"), cm("c3", "alice", "MEMBER", T3, "hmm\n/reject out of scope for the demo")],
        );
        assert_eq!(decide(&p, &t, &o), ReviewOutcome::Rejected { by: "alice".into(), reason: "out of scope for the demo".into() });
        // a later /approve from the same user replaces their /reject
        let mut p2 = p.clone();
        p2.comments.push(cm("c4", "alice", "MEMBER", "2026-12-01T13:00:00Z", "/approve"));
        assert!(matches!(decide(&p2, &t, &o), ReviewOutcome::Approved { .. }));
    }

    #[test]
    fn feature_pr_respects_github_review_decision() {
        let t = team(&["alice"], 1);
        let mut p = pr(vec![], vec![]);
        assert!(matches!(feature_pr_outcome(&p, &t), ReviewOutcome::Pending { .. }));
        p.review_decision = Some("APPROVED".into());
        assert!(matches!(feature_pr_outcome(&p, &t), ReviewOutcome::Approved { .. }));
        p.review_decision = Some("CHANGES_REQUESTED".into());
        p.reviews.push(rv("1", "alice", "MEMBER", "APPROVED", T1, "", ""));
        assert!(matches!(feature_pr_outcome(&p, &t), ReviewOutcome::ChangesRequested { .. }), "branch protection says no");
        p.review_decision = Some(String::new());
        assert!(matches!(feature_pr_outcome(&p, &t), ReviewOutcome::Approved { .. }));
    }

    #[test]
    fn command_parser() {
        let body = "Looks good overall.\n/approve #12\n  `/reject #13 too noisy`\n> /approve-all\n```\n/approve-all\n```\n/send-back \"Hero Sword\": make the blade longer\n/APPROVE-ALL\n/unknown x\nnot/approve\n/lgtm";
        let c = parse_commands(body);
        assert_eq!(
            c,
            vec![
                Command { verb: Verb::Approve, args: "#12".into() },
                Command { verb: Verb::Reject, args: "#13 too noisy".into() },
                Command { verb: Verb::SendBack, args: "\"Hero Sword\": make the blade longer".into() },
                Command { verb: Verb::ApproveAll, args: String::new() },
                Command { verb: Verb::Approve, args: String::new() },
            ]
        );
        assert_eq!(split_asset("#13 too noisy"), Some(("#13".into(), "too noisy".into())));
        assert_eq!(split_asset("\"Hero Sword\": make the blade longer"), Some(("Hero Sword".into(), "make the blade longer".into())));
        assert_eq!(split_asset("`hero.png` - meh"), Some(("hero.png".into(), "meh".into())));
        assert_eq!(split_asset("hero.png, meh"), Some(("hero.png".into(), "meh".into())));
        assert_eq!(split_asset("   "), None);
        assert_eq!(split_asset("\"unterminated"), Some(("unterminated".into(), String::new())));
    }

    fn items() -> Vec<AssetRef> {
        vec![
            AssetRef { id: 12, asset_id: Some("hero-sword".into()), path: "_Staging/idea-1/models/Hero Sword.fbx".into(), pending: true },
            AssetRef { id: 13, asset_id: None, path: "_Staging/idea-1/audio/whoosh.wav".into(), pending: true },
            AssetRef { id: 14, asset_id: None, path: "_Staging/idea-1/ui/icon.png".into(), pending: false },
            AssetRef { id: 15, asset_id: None, path: "_Staging/idea-1/ui2/icon.png".into(), pending: true },
        ]
    }

    #[test]
    fn asset_resolution() {
        let it = items();
        assert_eq!(resolve_asset("#13", &it), Ok(13));
        assert_eq!(resolve_asset("13", &it), Ok(13));
        assert_eq!(resolve_asset("hero-sword", &it), Ok(12));
        assert_eq!(resolve_asset("Hero Sword", &it), Ok(12), "file stem");
        assert_eq!(resolve_asset("WHOOSH.wav", &it), Ok(13));
        assert!(resolve_asset("icon.png", &it).unwrap_err().contains("#14, #15"));
        assert!(resolve_asset("#99", &it).is_err());
        assert!(resolve_asset("dragon", &it).is_err());
    }

    #[test]
    fn asset_actions_from_comments() {
        let t = team(&["alice", "bob"], 1);
        let p = pr(
            vec![rv("rv1", "bob", "MEMBER", "COMMENTED", T3, "/send-back whoosh.wav quieter tail", "")],
            vec![
                cm("c1", "mallory", "NONE", T1, "/approve-all"),
                cm("c2", "alice", "MEMBER", T1, "/approve #12\n/reject #14 nope\n/reject dragon\n/approve"),
                cm("c3", "alice", "MEMBER", T2, "/reject #12 changed my mind"),
                cm("c4", "bob", "MEMBER", T2, "no commands here"),
            ],
        );
        let done: BTreeSet<String> = BTreeSet::new();
        let plan = plan_asset_actions(&p, &t, &items(), &done);
        assert_eq!(
            plan.actions,
            vec![
                AssetAction { source: "c2".into(), by: "alice".into(), item: 12, verdict: AssetVerdict::Accept },
                AssetAction { source: "rv1".into(), by: "bob".into(), item: 13, verdict: AssetVerdict::SendBack("quieter tail (@bob)".into()) },
            ],
            "the first decision per asset wins; non-reviewer /approve-all ignored"
        );
        assert_eq!(plan.ignored.len(), 1);
        assert!(plan.replies.iter().any(|r| r.contains("#14 was already decided")));
        assert!(plan.replies.iter().any(|r| r.contains("no staged asset matches `dragon`")));
        assert!(plan.replies.iter().any(|r| r.contains("name the asset")));
        assert_eq!(plan.processed, vec!["c1", "c2", "c3", "c4", "rv1"]);
        // processed ids are never evaluated again
        let done: BTreeSet<String> = plan.processed.iter().cloned().collect();
        assert_eq!(plan_asset_actions(&p, &t, &items(), &done), AssetPlan::default());
        // /approve-all from a reviewer approves every pending item
        let p = pr(vec![], vec![cm("c9", "bob", "MEMBER", T1, "/approve-all")]);
        let plan = plan_asset_actions(&p, &t, &items(), &BTreeSet::new());
        assert_eq!(plan.actions.iter().map(|a| a.item).collect::<Vec<_>>(), vec![12, 13, 15]);
    }

    #[test]
    fn settings_roundtrip_and_validation() {
        let tmp = tempfile::tempdir().unwrap();
        let p = ProjectCapabilities::path(tmp.path());
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(&p, "[capabilities.unitask]\nenabled = true\n\n[github]\nrepo = \"o/r\"\n").unwrap();
        assert_eq!(TeamSettings::load(tmp.path()).unwrap(), TeamSettings::default());
        let t = TeamSettings { enabled: true, reviewers: TeamSettings::parse_reviewers("@alice, bob  alice"), required_approvals: 2, on_changes_requested: OnChangesRequested::Reject, ..Default::default() };
        assert_eq!(t.reviewers, vec!["alice", "bob"]);
        t.save(tmp.path()).unwrap();
        assert_eq!(TeamSettings::load(tmp.path()).unwrap(), t);
        let text = std::fs::read_to_string(&p).unwrap();
        assert!(text.contains("[team]") && text.contains("on_changes_requested = \"reject\"") && text.contains("[github]") && text.contains("unitask"), "{text}");
        assert_eq!(crate::project_settings::ShipSettings::load(tmp.path()).unwrap().github.repo, "o/r");
        assert!(TeamSettings { reviewers: vec!["org/team".into()], ..Default::default() }.validate().is_err());
        assert!(TeamSettings { reviewers: vec!["-bad".into()], ..Default::default() }.validate().is_err());
        assert!(TeamSettings { required_approvals: 0, ..Default::default() }.validate().is_err());
        assert!(valid_login("octo-cat") && !valid_login("octo--cat") && !valid_login(""));
    }

    #[test]
    fn rendering() {
        let entries = vec![AssetEntry { id: 3, name: "Hero Sword.fbx".into(), kind: "Model".into(), role: "3D Modeling".into(), auto_pass: true, notes: "tris 1200 | ok".into(), thumbs: vec!["_Review/idea-1/3-preview 1.png".into()], size_bytes: Some(2048) }];
        let md = assets_markdown("Grapple", "o/r", "abc", &entries, true);
        assert!(md.contains("| #3 | `Hero Sword.fbx` (2.0 KB)<br>tris 1200 / ok |"), "{md}");
        assert!(md.contains("https://github.com/o/r/blob/abc/_Review/idea-1/3-preview%201.png?raw=true"));
        assert!(md.ends_with(STUDIO_MARK));
        assert_eq!(parse_pr_url("Creating pull request\nhttps://github.com/o/r/pull/42\n"), Some((42, "https://github.com/o/r/pull/42".into())));
        assert_eq!(safe_name("../Hero Sword!.png"), "_Hero_Sword_.png");
        assert!(studio_comment(&"x".repeat(70_000)).len() <= MAX_COMMENT + 3);
        let pv = parse_pr_view(r#"{"number":5,"url":"u","state":"OPEN","isDraft":true,"author":{"login":"me","is_bot":false},"headRefOid":"h","reviewDecision":null,"reviews":[{"id":"PRR_1","author":{"login":"a"},"authorAssociation":"MEMBER","body":"","submittedAt":"2026-12-01T10:00:00Z","includesCreatedEdit":false,"reactionGroups":[],"state":"APPROVED","commit":{"oid":"h"}}],"comments":[]}"#).unwrap();
        assert_eq!((pv.number, pv.is_draft, pv.review_decision.clone(), pv.reviews[0].commit.clone().unwrap().oid), (5, true, None, "h".to_string()));
        let snap = PrSnapshot::of(&pv, Some(ReviewOutcome::Pending { approvals: vec![], needed: 1 }), 1);
        assert_eq!(snap.remarks.len(), 1);
    }

    #[test]
    fn branch_commit_without_touching_the_worktree() {
        let repo = crate::worktree::tests::init_repo();
        let root = repo.path();
        // real projects git-ignore .gamedev-studio/ (bundle .gitignore); the bare test repo doesn't
        std::fs::write(root.join(".git/info/exclude"), "/.gamedev-studio/\n").unwrap();
        let status_before = crate::worktree::git(root, &["status", "--porcelain"]).unwrap();
        let base = review_base(root, "main").unwrap();
        let src = root.join(".gamedev-studio").join("doc.md");
        std::fs::create_dir_all(src.parent().unwrap()).unwrap();
        std::fs::write(&src, "# Blueprint\n").unwrap();
        let c1 = commit_to_branch(root, "studio/idea-1/blueprint", &base, &[("Docs/blueprints/idea-1.md".into(), src.clone())], "Blueprint r1").unwrap();
        std::fs::write(&src, "# Blueprint v2\n").unwrap();
        let c2 = commit_to_branch(root, "studio/idea-1/blueprint", &base, &[("Docs/blueprints/idea-1.md".into(), src.clone())], "Blueprint r2").unwrap();
        assert_eq!(crate::worktree::git(root, &["rev-parse", &format!("{c2}^")]).unwrap().trim(), c1, "revisions stack on the branch");
        assert_eq!(crate::worktree::git(root, &["show", &format!("{c2}:Docs/blueprints/idea-1.md")]).unwrap(), "# Blueprint v2\n");
        assert_eq!(crate::worktree::git(root, &["status", "--porcelain"]).unwrap(), status_before, "working tree and index untouched");
        assert!(commit_to_branch(root, "studio/idea-1/assets", &base, &[("../evil".into(), src.clone())], "x").is_err());
        assert!(push_branch(root, "main").is_err(), "only studio/… branches are pushed");
    }

    #[cfg(unix)]
    fn fake_gh(dir: &Path, script_body: &str) -> (std::path::PathBuf, std::path::PathBuf) {
        use std::os::unix::fs::PermissionsExt;
        let rec = dir.join("argv.log");
        let p = dir.join("gh");
        std::fs::write(&p, format!("#!/bin/sh\n[ -n \"$FAKE_GH_PROBE\" ] && exit 0\nfirst=1\nfor a in \"$@\"; do if [ $first = 1 ]; then first=0; else printf '\\037' >> '{rec}'; fi; printf '%s' \"$a\" >> '{rec}'; done\nprintf '\\n' >> '{rec}'\n{script_body}\n", rec = rec.display())).unwrap();
        std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
        // Another test thread forking while this file was open for writing makes exec fail with
        // ETXTBSY for a moment (Linux) — wait until the script can be executed.
        for _ in 0..100 {
            if std::process::Command::new(&p).env("FAKE_GH_PROBE", "1").status().is_ok() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        (p, rec)
    }

    #[cfg(unix)]
    #[test]
    fn gh_argv() {
        let t = tempfile::tempdir().unwrap();
        let (prog, rec) = fake_gh(
            t.path(),
            r#"case "$1 $2" in
  "pr create") echo "https://github.com/o/r/pull/9" ;;
  "pr view") echo '{"number":9,"url":"https://github.com/o/r/pull/9","state":"OPEN","isDraft":true,"author":{"login":"me"},"headRefOid":"abc","reviewDecision":"","reviews":[],"comments":[]}' ;;
esac"#,
        );
        let gh = Gh::new(prog, "o/r", t.path());
        let tg = TeamGh(&gh);
        let reviewers = vec!["alice".to_string(), "bob".to_string()];
        assert_eq!(tg.create_pr("main", "studio/idea-1/blueprint", "Blueprint: X", "body", true, &reviewers).unwrap().0, 9);
        assert_eq!(tg.view("9").unwrap().head_ref_oid, "abc");
        tg.comment("9", "hello").unwrap();
        tg.add_reviewers("9", &reviewers).unwrap();
        tg.add_reviewers("9", &[]).unwrap();
        tg.close("9", "done", true).unwrap();
        tg.merge("9", true).unwrap();
        let c: Vec<Vec<String>> = std::fs::read_to_string(&rec).unwrap().lines().map(|l| l.split('\u{1f}').map(String::from).collect()).collect();
        assert_eq!(c.len(), 7, "{c:?}");
        assert_eq!(&c[0][..10], ["pr", "create", "--repo", "o/r", "--base", "main", "--head", "studio/idea-1/blueprint", "--title", "Blueprint: X"]);
        assert_eq!(c[0][10], "--body-file");
        assert!(c[0][11].ends_with(".md"), "body via file");
        assert!(!Path::new(&c[0][11]).exists(), "body file removed");
        assert_eq!(&c[0][12..], ["--draft", "--reviewer", "alice,bob"]);
        assert_eq!(c[1], ["pr", "view", "9", "--repo", "o/r", "--json", PR_VIEW_FIELDS]);
        assert_eq!(&c[2][..6], ["pr", "comment", "9", "--repo", "o/r", "--body-file"]);
        assert_eq!(c[3], ["pr", "edit", "9", "--repo", "o/r", "--add-reviewer", "alice,bob"]);
        assert_eq!(c[4], ["pr", "close", "9", "--repo", "o/r", "--comment", "done", "--delete-branch"]);
        assert_eq!(c[5], ["pr", "ready", "9", "--repo", "o/r"]);
        assert_eq!(c[6], ["pr", "merge", "9", "--repo", "o/r", "--squash", "--delete-branch"]);
    }
}
