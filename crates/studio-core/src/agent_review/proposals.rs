//! Improvement proposals: an Ideation read-only turn reads a role's stats, its top failure
//! examples and its AGENT.md (plus GLOBAL_RULES.md) and proposes concrete find/replace edits.
//! They are kept in `meta` as reviewable diffs; **Accept** (the user) writes the bundle file in
//! the project and commits only that file, **Reject** records the decision. Accepted proposals
//! keep a [`MetricSnapshot`] so the tab can show before → after once new tasks finish.

use super::{MetricSnapshot, RoleStats};
use crate::roles::Role;
use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::path::Path;

pub const META_KEY: &str = "agent-review:proposals";
pub const GLOBAL_RULES: &str = ".gamedev-agent/GLOBAL_RULES.md";
/// Proposals kept (newest first).
const KEEP: usize = 200;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Edit {
    /// Exact text to replace (must occur once). Empty = append `replace` at the end of the file.
    pub find: String,
    pub replace: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ProposalStatus {
    Pending,
    Accepted,
    Rejected,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Proposal {
    pub id: String,
    pub role: Role,
    /// Project-relative bundle file (`.gamedev-agent/<role>/AGENT.md` or GLOBAL_RULES.md).
    pub file: String,
    pub title: String,
    pub rationale: String,
    pub expected_effect: String,
    pub edits: Vec<Edit>,
    /// The file text the edits were made against (stale if the file changed since).
    pub base_hash: String,
    pub status: ProposalStatus,
    pub created_ms: i64,
    #[serde(default)]
    pub decided_ms: Option<i64>,
    #[serde(default)]
    pub baseline: Option<MetricSnapshot>,
    #[serde(default)]
    pub commit: Option<String>,
}

pub fn agent_md(role: Role) -> String {
    format!(".gamedev-agent/{}/AGENT.md", role.dir())
}

/// Only the role's own AGENT.md or GLOBAL_RULES.md may be edited.
pub fn allowed_file(role: Role, file: &str) -> bool {
    file == agent_md(role) || file == GLOBAL_RULES
}

pub fn text_hash(s: &str) -> String {
    use sha2::{Digest, Sha256};
    let d = Sha256::digest(s.as_bytes());
    d.iter().take(8).map(|b| format!("{b:02x}")).collect()
}

/// Apply the edits in order; every non-empty `find` must occur exactly once.
pub fn apply_edits(text: &str, edits: &[Edit]) -> Result<String> {
    if edits.is_empty() {
        bail!("the proposal has no edits");
    }
    let mut out = text.to_owned();
    for (i, e) in edits.iter().enumerate() {
        if e.replace.len() > 4000 || e.find.len() > 4000 {
            bail!("edit {} is too long", i + 1);
        }
        if e.find.is_empty() {
            if !out.ends_with('\n') && !out.is_empty() {
                out.push('\n');
            }
            out.push_str(e.replace.trim_end());
            out.push('\n');
            continue;
        }
        let n = out.matches(e.find.as_str()).count();
        if n != 1 {
            bail!("edit {}: the text to replace occurs {n} times (needs exactly one): {:?}", i + 1, e.find.chars().take(80).collect::<String>());
        }
        out = out.replacen(e.find.as_str(), &e.replace, 1);
    }
    if out == text {
        bail!("the edits change nothing");
    }
    Ok(out)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum DiffOp {
    Same,
    Add,
    Del,
}

/// Line diff (LCS) for display; long unchanged runs are kept — the UI folds them.
pub fn line_diff(old: &str, new: &str) -> Vec<(DiffOp, String)> {
    let a: Vec<&str> = old.lines().collect();
    let b: Vec<&str> = new.lines().collect();
    let (n, m) = (a.len(), b.len());
    if n * m > 4_000_000 {
        // too big for the table: show it as a replace
        return a.iter().map(|l| (DiffOp::Del, l.to_string())).chain(b.iter().map(|l| (DiffOp::Add, l.to_string()))).collect();
    }
    let mut lcs = vec![vec![0u32; m + 1]; n + 1];
    for i in (0..n).rev() {
        for j in (0..m).rev() {
            lcs[i][j] = if a[i] == b[j] { lcs[i + 1][j + 1] + 1 } else { lcs[i + 1][j].max(lcs[i][j + 1]) };
        }
    }
    let (mut i, mut j) = (0, 0);
    let mut out = vec![];
    while i < n && j < m {
        if a[i] == b[j] {
            out.push((DiffOp::Same, a[i].to_owned()));
            i += 1;
            j += 1;
        } else if lcs[i + 1][j] >= lcs[i][j + 1] {
            out.push((DiffOp::Del, a[i].to_owned()));
            i += 1;
        } else {
            out.push((DiffOp::Add, b[j].to_owned()));
            j += 1;
        }
    }
    out.extend(a[i..].iter().map(|l| (DiffOp::Del, l.to_string())));
    out.extend(b[j..].iter().map(|l| (DiffOp::Add, l.to_string())));
    out
}

// ------------------------------------------------------------------ storage

pub fn load_all(db: &crate::db::Db) -> Vec<Proposal> {
    db.meta_get(META_KEY).ok().flatten().and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default()
}

pub fn save_all(db: &crate::db::Db, v: &[Proposal]) -> Result<()> {
    let keep: Vec<&Proposal> = v.iter().take(KEEP).collect();
    db.meta_set(META_KEY, &serde_json::to_string(&keep)?)
}

// ------------------------------------------------------------------ generation

/// JSON schema for the Ideation turn.
pub fn schema() -> Value {
    json!({
        "type": "object",
        "additionalProperties": false,
        "required": ["proposals"],
        "properties": {"proposals": {"type": "array", "maxItems": 3, "items": {
            "type": "object", "additionalProperties": false,
            "required": ["file", "title", "rationale", "expectedEffect", "edits"],
            "properties": {
                "file": {"type": "string"},
                "title": {"type": "string"},
                "rationale": {"type": "string"},
                "expectedEffect": {"type": "string"},
                "edits": {"type": "array", "minItems": 1, "maxItems": 4, "items": {
                    "type": "object", "additionalProperties": false, "required": ["find", "replace"],
                    "properties": {"find": {"type": "string"}, "replace": {"type": "string"}}
                }}
            }
        }}}
    })
}

/// Prompt for one role (stats, failure examples, the current files).
pub fn prompt(role: Role, stats: &RoleStats, examples: &[String], agent_md_text: &str, global_rules: &str) -> String {
    let gates: Vec<String> = stats.gate_failures.iter().map(|(k, n)| format!("{}: {n}", k.label())).collect();
    let mut s = format!(
        "You review how the {name} agent of this game studio performs and propose at most three small, concrete improvements to its instructions.\n\n\
         ## Stats\n- tasks: {tasks} (done {done}, failed {failed}); success rate {rate}\n- retries: {retries}\n- gate failures: {gates}\n- Tier-2 (asset review): {t2r} of {t2} rejected or sent back\n- tokens per task: {tpt}\n\n",
        name = role.display_name(),
        tasks = stats.tasks,
        done = stats.done,
        failed = stats.failed,
        rate = stats.success_rate.map(|r| format!("{:.0}%", r * 100.0)).unwrap_or_else(|| "n/a".into()),
        retries = stats.retries,
        gates = if gates.is_empty() { "none".into() } else { gates.join(", ") },
        t2r = stats.tier2_rejected,
        t2 = stats.tier2_total,
        tpt = stats.tokens_per_task.map(|t| format!("{:.0}", t)).unwrap_or_else(|| "n/a".into()),
    );
    s.push_str("## Recent failure examples (review feedback, gate messages)\n");
    for e in examples.iter().take(12) {
        s.push_str(&format!("- {}\n", e.replace('\n', " ").chars().take(300).collect::<String>()));
    }
    s.push_str(&format!("\n## {} (current)\n````markdown\n{}\n````\n\n## {GLOBAL_RULES} (shared by every role)\n````markdown\n{}\n````\n\n", agent_md(role), agent_md_text.trim(), global_rules.trim()));
    s.push_str(&format!(
        "Rules: only edit `{}` or `{GLOBAL_RULES}` (prefer the role's own file). Each edit's `find` must be an exact, unique snippet of the current file (or empty to append a short section). \
         Keep edits short and specific to the failures above — a rule the agent can follow, not general advice. Don't remove safety rules, tool restrictions or write scopes. \
         If the stats show no clear problem, return an empty list.",
        agent_md(role)
    ));
    s
}

/// Validate the agent's answer against the files and turn it into pending proposals.
pub fn from_answer(role: Role, answer: &Value, files: &dyn Fn(&str) -> Option<String>, stats: &RoleStats, now: i64) -> (Vec<Proposal>, Vec<String>) {
    let mut out = vec![];
    let mut dropped = vec![];
    for (i, p) in answer["proposals"].as_array().into_iter().flatten().enumerate() {
        let file = p["file"].as_str().unwrap_or_default().trim().trim_start_matches("./").to_owned();
        let title = p["title"].as_str().unwrap_or_default().trim().to_owned();
        if !allowed_file(role, &file) {
            dropped.push(format!("{title}: may not edit `{file}`"));
            continue;
        }
        let Some(text) = files(&file) else {
            dropped.push(format!("{title}: `{file}` does not exist"));
            continue;
        };
        let edits: Vec<Edit> = p["edits"].as_array().into_iter().flatten().map(|e| Edit { find: e["find"].as_str().unwrap_or_default().to_owned(), replace: e["replace"].as_str().unwrap_or_default().to_owned() }).collect();
        if let Err(e) = apply_edits(&text, &edits) {
            dropped.push(format!("{title}: {e:#}"));
            continue;
        }
        out.push(Proposal {
            id: format!("{}-{now}-{i}", role.dir()),
            role,
            file,
            title: if title.is_empty() { "Instruction tweak".into() } else { title },
            rationale: p["rationale"].as_str().unwrap_or_default().trim().to_owned(),
            expected_effect: p["expectedEffect"].as_str().unwrap_or_default().trim().to_owned(),
            edits,
            base_hash: text_hash(&text),
            status: ProposalStatus::Pending,
            created_ms: now,
            decided_ms: None,
            baseline: Some(MetricSnapshot::of(stats)),
            commit: None,
        });
    }
    (out, dropped)
}

/// Accept: re-apply against the current file (refused if it changed since), write, commit only that file.
pub fn accept(root: &Path, p: &mut Proposal, now: i64) -> Result<Option<String>> {
    if p.status != ProposalStatus::Pending {
        bail!("this proposal was already {}", if p.status == ProposalStatus::Accepted { "accepted" } else { "rejected" });
    }
    if !allowed_file(p.role, &p.file) {
        bail!("may not edit {}", p.file);
    }
    let path = root.join(&p.file);
    let text = std::fs::read_to_string(&path).with_context(|| format!("reading {}", p.file))?;
    if text_hash(&text) != p.base_hash {
        bail!("{} changed since this proposal was made — generate proposals again", p.file);
    }
    let new = apply_edits(&text, &p.edits)?;
    crate::unity::atomic_write(&path, new.as_bytes())?;
    let commit = crate::gitops::commit_paths(root, &[p.file.as_str()], &format!("Agent review: {} ({})", p.title, p.role.display_name())).ok().flatten();
    p.status = ProposalStatus::Accepted;
    p.decided_ms = Some(now);
    p.commit = commit.clone();
    Ok(commit)
}

pub fn reject(p: &mut Proposal, now: i64) {
    if p.status == ProposalStatus::Pending {
        p.status = ProposalStatus::Rejected;
        p.decided_ms = Some(now);
    }
}
