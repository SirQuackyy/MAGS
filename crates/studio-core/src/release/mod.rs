//! Release manager (Release tab): the player version (PlayerSettings bundleVersion, Android
//! bundleVersionCode, iOS build number), release notes since the last release tag, the go/no-go
//! checklist that rolls up every quality system the studio already has ([`checks`]), and the
//! local git side of a release — a `release/<version>` branch plus an annotated `v<version>` tag,
//! or a `hotfix/<version>` branch cut from an older tag with cherry-picked fixes.
//!
//! Everything here is local: tagging, branching and cherry-picking never push, and publishing
//! stays in the Ship tab's confirmed flow (human-only). Agents read the checklist
//! (`release_status`) and the plan (`release_prepare`); they never tag or publish.

pub mod checks;

use crate::gitops::identity_args;
use crate::publish::MergedFeature;
use crate::worktree::git;
use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};
use std::fmt;
use std::path::{Path, PathBuf};

pub use checks::{evaluate, CheckItem, CheckStatus, Checklist, ReleaseInputs, Verdict};

/// Release tags are `v<semver>`.
pub const TAG_PREFIX: &str = "v";
/// Where the studio keeps its throw-away hotfix worktrees (removed after each cherry-pick run).
pub const HOTFIX_DIR: &str = ".gamedev-studio/hotfix";
pub const CHANGELOG_MD: &str = "Docs/CHANGELOG.md";

// ------------------------------------------------------------------ settings

/// `[release]` in `.gamedev-agent/project.toml`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ReleaseSettings {
    /// Soak findings older than this don't count (days).
    pub soak_days: u32,
    /// A test run older than this is "stale" (warn), days.
    pub tests_max_age_days: u32,
    /// Frame-time p95 budget for the profiler history (ms; 16.7 = 60 fps).
    pub perf_p95_budget_ms: f64,
    /// Warn when the newest build of a target is this much bigger than the median of the previous ones (%).
    pub build_size_warn_pct: f64,
    /// Warn when neither itch.io nor Steam is set up in the Ship tab.
    pub require_publish_settings: bool,
    /// Targets the release builds (BuildTarget keys, e.g. "windows64", "webgl"); empty = the last build target.
    pub targets: Vec<String>,
    /// Checks the user switched off (ids from [`checks::CHECK_IDS`]).
    pub disabled: Vec<String>,
}

impl Default for ReleaseSettings {
    fn default() -> Self {
        Self { soak_days: 14, tests_max_age_days: 7, perf_p95_budget_ms: 16.7, build_size_warn_pct: 10.0, require_publish_settings: true, targets: vec![], disabled: vec![] }
    }
}

impl ReleaseSettings {
    pub fn load(root: &Path) -> Self {
        crate::capabilities::ProjectCapabilities::feature(root, "release")
    }

    pub fn save(&self, root: &Path) -> Result<()> {
        crate::capabilities::ProjectCapabilities::set_feature(root, "release", self)
    }
}

// ------------------------------------------------------------------ semver

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct Version {
    pub major: u64,
    pub minor: u64,
    pub patch: u64,
    /// Pre-release suffix without the `-` (e.g. `beta.1`); sorts before the plain version.
    pub pre: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Bump {
    Major,
    Minor,
    Patch,
}

impl Version {
    /// `1`, `1.2`, `1.2.3`, `v1.2.3`, `1.2.3-beta.1` (build metadata after `+` is ignored).
    pub fn parse(s: &str) -> Option<Version> {
        let s = s.trim();
        let s = s.strip_prefix(TAG_PREFIX).unwrap_or(s);
        let s = s.split('+').next().unwrap_or(s);
        let (core, pre) = match s.split_once('-') {
            Some((c, p)) => (c, Some(p.to_owned())),
            None => (s, None),
        };
        if pre.as_deref().is_some_and(|p| p.is_empty() || !p.chars().all(|c| c.is_ascii_alphanumeric() || c == '.')) {
            return None;
        }
        let parts: Vec<&str> = core.split('.').collect();
        if parts.is_empty() || parts.len() > 3 || parts.iter().any(|p| p.is_empty() || !p.chars().all(|c| c.is_ascii_digit()) || p.len() > 9) {
            return None;
        }
        let n = |i: usize| parts.get(i).map(|p| p.parse::<u64>().unwrap_or(0)).unwrap_or(0);
        Some(Version { major: n(0), minor: n(1), patch: n(2), pre })
    }

    pub fn bump(&self, b: Bump) -> Version {
        match b {
            Bump::Major => Version { major: self.major + 1, minor: 0, patch: 0, pre: None },
            Bump::Minor => Version { major: self.major, minor: self.minor + 1, patch: 0, pre: None },
            // a pre-release of x.y.z bumps to the release x.y.z itself
            Bump::Patch if self.pre.is_some() => Version { pre: None, ..self.clone() },
            Bump::Patch => Version { major: self.major, minor: self.minor, patch: self.patch + 1, pre: None },
        }
    }

    pub fn tag(&self) -> String {
        format!("{TAG_PREFIX}{self}")
    }

    /// Sort key: a pre-release sorts before its release.
    fn key(&self) -> (u64, u64, u64, bool, String) {
        (self.major, self.minor, self.patch, self.pre.is_none(), self.pre.clone().unwrap_or_default())
    }
}

impl fmt::Display for Version {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}.{}.{}", self.major, self.minor, self.patch)?;
        if let Some(p) = &self.pre {
            write!(f, "-{p}")?;
        }
        Ok(())
    }
}

pub fn cmp_versions(a: &Version, b: &Version) -> std::cmp::Ordering {
    a.key().cmp(&b.key())
}

// ------------------------------------------------------------------ player version

/// The three numbers stores look at, as in ProjectSettings.asset.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PlayerVersion {
    pub bundle_version: Option<String>,
    pub android_version_code: Option<u64>,
    pub ios_build_number: Option<String>,
}

/// Read the version fields from `ProjectSettings/ProjectSettings.asset` text (no Unity needed).
pub fn parse_player_version(text: &str) -> PlayerVersion {
    let mut v = PlayerVersion::default();
    let mut in_build_number = false;
    for line in text.lines() {
        let t = line.trim();
        if let Some(x) = t.strip_prefix("bundleVersion:") {
            v.bundle_version = Some(x.trim().trim_matches('"').to_owned()).filter(|s| !s.is_empty());
        } else if let Some(x) = t.strip_prefix("AndroidBundleVersionCode:") {
            v.android_version_code = x.trim().parse().ok();
        }
        if t == "buildNumber:" {
            in_build_number = true;
            continue;
        }
        if in_build_number {
            // nested map: `    iPhone: 12`; leaves at the first line that isn't deeper-indented
            let indent = line.len() - line.trim_start().len();
            if indent <= 2 || t.is_empty() {
                in_build_number = false;
            } else if let Some(x) = t.strip_prefix("iPhone:") {
                v.ios_build_number = Some(x.trim().trim_matches('"').to_owned()).filter(|s| !s.is_empty());
            }
        }
    }
    v
}

pub fn read_player_version(project: &Path) -> PlayerVersion {
    std::fs::read_to_string(project.join("ProjectSettings/ProjectSettings.asset")).map(|t| parse_player_version(&t)).unwrap_or_default()
}

/// Rewrite the version fields in ProjectSettings.asset text (used only while Unity is closed —
/// with the Editor open the bridge's `release_version` sets PlayerSettings instead, because
/// Unity rewrites the file on save). Fields that are `None` stay as they are; a missing
/// `iPhone:` entry is not invented.
pub fn write_player_version(text: &str, new: &PlayerVersion) -> Result<String> {
    if let Some(v) = &new.bundle_version {
        if !crate::publish::valid_version(v) {
            bail!("`{v}` is not a valid version");
        }
    }
    if let Some(b) = &new.ios_build_number {
        if b.is_empty() || !b.chars().all(|c| c.is_ascii_digit() || c == '.') {
            bail!("iOS build number must be digits and dots");
        }
    }
    let mut out = String::with_capacity(text.len() + 16);
    let (mut saw_bundle, mut saw_code) = (false, false);
    let mut in_build_number = false;
    for line in text.split_inclusive('\n') {
        let body = line.trim_end_matches(['\n', '\r']);
        let eol = &line[body.len()..];
        let indent = &body[..body.len() - body.trim_start().len()];
        let t = body.trim();
        if in_build_number && (indent.len() <= 2 || t.is_empty()) {
            in_build_number = false;
        }
        if t == "buildNumber:" {
            in_build_number = true;
        }
        let replaced = if t.starts_with("bundleVersion:") && new.bundle_version.is_some() {
            saw_bundle = true;
            Some(format!("{indent}bundleVersion: {}", new.bundle_version.as_deref().unwrap_or_default()))
        } else if t.starts_with("AndroidBundleVersionCode:") && new.android_version_code.is_some() {
            saw_code = true;
            Some(format!("{indent}AndroidBundleVersionCode: {}", new.android_version_code.unwrap_or(1)))
        } else if in_build_number && t.starts_with("iPhone:") && new.ios_build_number.is_some() {
            Some(format!("{indent}iPhone: {}", new.ios_build_number.as_deref().unwrap_or_default()))
        } else {
            None
        };
        match replaced {
            Some(r) => {
                out.push_str(&r);
                out.push_str(eol);
            }
            None => out.push_str(line),
        }
    }
    if new.bundle_version.is_some() && !saw_bundle {
        bail!("ProjectSettings.asset has no bundleVersion line — open the project in Unity once");
    }
    if new.android_version_code.is_some() && !saw_code {
        bail!("ProjectSettings.asset has no AndroidBundleVersionCode line — open the project in Unity once");
    }
    Ok(out)
}

/// Version fields after a bump: semver bump of bundleVersion, Android version code +1, iOS
/// build number +1 (only for fields that exist).
pub fn bumped(cur: &PlayerVersion, b: Bump) -> PlayerVersion {
    let base = cur.bundle_version.as_deref().and_then(Version::parse).unwrap_or(Version { major: 0, minor: 1, patch: 0, pre: None });
    let next = if cur.bundle_version.is_none() { base } else { base.bump(b) };
    PlayerVersion {
        bundle_version: Some(next.to_string()),
        android_version_code: Some(cur.android_version_code.unwrap_or(0) + 1),
        ios_build_number: cur.ios_build_number.as_ref().map(|n| match n.parse::<u64>() {
            Ok(x) => (x + 1).to_string(),
            Err(_) => n.clone(),
        }),
    }
}

// ------------------------------------------------------------------ tags & notes

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReleaseTag {
    pub tag: String,
    pub version: Version,
    pub commit: String,
    /// Tag (annotated) or commit (lightweight) time.
    pub at_ms: i64,
}

/// Parse `git for-each-ref refs/tags --format='%(refname:short)|%(*objectname)|%(objectname)|%(creatordate:unix)'`.
pub fn parse_tag_list(out: &str) -> Vec<ReleaseTag> {
    let mut v: Vec<ReleaseTag> = out
        .lines()
        .filter_map(|l| {
            let mut p = l.split('|');
            let (tag, peeled, obj, at) = (p.next()?.trim(), p.next()?.trim(), p.next()?.trim(), p.next()?.trim());
            if !tag.starts_with(TAG_PREFIX) {
                return None;
            }
            let version = Version::parse(tag)?;
            let commit = if peeled.is_empty() { obj } else { peeled };
            Some(ReleaseTag { tag: tag.to_owned(), version, commit: commit.to_owned(), at_ms: at.parse::<i64>().unwrap_or(0) * 1000 })
        })
        .collect();
    v.sort_by(|a, b| cmp_versions(&b.version, &a.version));
    v
}

/// Release tags, newest version first.
pub fn release_tags(root: &Path) -> Vec<ReleaseTag> {
    git(root, &["for-each-ref", "refs/tags", "--format=%(refname:short)|%(*objectname)|%(objectname)|%(creatordate:unix)"]).map(|o| parse_tag_list(&o)).unwrap_or_default()
}

pub fn latest_tag(root: &Path) -> Option<ReleaseTag> {
    release_tags(root).into_iter().find(|t| t.version.pre.is_none()).or_else(|| release_tags(root).into_iter().next())
}

/// Features merged by the studio after `since_ms`, oldest first.
pub fn features_since(all: &[MergedFeature], since_ms: i64) -> Vec<MergedFeature> {
    let mut v: Vec<MergedFeature> = all.iter().filter(|f| f.at_ms > since_ms).cloned().collect();
    v.sort_by_key(|f| f.at_ms);
    v
}

/// Commits since a tag (subject lines, no merges), newest first — the notes fallback when
/// nothing was merged through the studio, and the hotfix cherry-pick picker.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CommitInfo {
    pub sha: String,
    pub subject: String,
    pub at_ms: i64,
}

pub fn parse_commit_list(out: &str) -> Vec<CommitInfo> {
    out.lines()
        .filter_map(|l| {
            let mut p = l.splitn(3, '\u{1f}');
            let (sha, at, subject) = (p.next()?.trim(), p.next()?.trim(), p.next()?.trim());
            (sha.len() >= 7 && sha.chars().all(|c| c.is_ascii_hexdigit())).then(|| CommitInfo { sha: sha.to_owned(), subject: subject.to_owned(), at_ms: at.parse::<i64>().unwrap_or(0) * 1000 })
        })
        .collect()
}

/// Commits in `head` that are not in `tag` (no merges), newest first, at most `limit`.
pub fn commits_since(root: &Path, tag: Option<&str>, head: &str, limit: usize) -> Result<Vec<CommitInfo>> {
    let range = match tag {
        Some(t) => format!("{t}..{head}"),
        None => head.to_owned(),
    };
    let n = format!("-n{}", limit.clamp(1, 500));
    let out = git(root, &["log", "--no-merges", &n, "--format=%H\u{1f}%ct\u{1f}%s", &range])?;
    Ok(parse_commit_list(&out))
}

/// Markdown notes: studio-merged features when there are any, else the commit subjects.
pub fn notes(version: &str, date: &str, features: &[MergedFeature], commits: &[CommitInfo]) -> String {
    if !features.is_empty() || commits.is_empty() {
        return crate::publish::release_notes(version, date, features);
    }
    let mut s = format!("## {version} — {date}\n\n");
    for c in commits.iter().rev().take(60) {
        s.push_str(&format!("- {}\n", c.subject));
    }
    s
}

/// Every feature the studio merged into the project (`main-merge:<idea>` in meta).
pub fn merged_features(db: &crate::db::Db) -> Vec<MergedFeature> {
    let mut out = vec![];
    for (k, v) in db.meta_prefixed("main-merge:").unwrap_or_default() {
        let v: serde_json::Value = serde_json::from_str(&v).unwrap_or_default();
        let idea = k.trim_start_matches("main-merge:").to_owned();
        let title = v["title"].as_str().map(str::to_owned).unwrap_or_else(|| idea.clone());
        out.push(MergedFeature { idea, title, commit: v["commit"].as_str().unwrap_or_default().to_owned(), at_ms: v["at"].as_i64().unwrap_or(0) });
    }
    out.sort_by_key(|f| f.at_ms);
    out
}

/// Draft notes for `version`: features merged since the latest release tag (or commit subjects).
pub fn draft_notes(root: &Path, db: &crate::db::Db, version: &str, date: &str) -> String {
    let last = latest_tag(root);
    let since = last.as_ref().map(|t| t.at_ms).unwrap_or(0);
    let feats = features_since(&merged_features(db), since);
    let commits = commits_since(root, last.as_ref().map(|t| t.tag.as_str()), "HEAD", 200).unwrap_or_default();
    notes(version, date, &feats, &commits)
}

/// Suggested next version: patch bump of the newest of PlayerSettings and the latest tag.
pub fn suggested_version(root: &Path) -> String {
    let player = read_player_version(root).bundle_version.and_then(|v| Version::parse(&v));
    let tag = latest_tag(root).map(|t| t.version);
    match (player, tag) {
        (Some(p), Some(t)) if cmp_versions(&p, &t) == std::cmp::Ordering::Greater => p.to_string(),
        (_, Some(t)) => t.bump(Bump::Patch).to_string(),
        (Some(p), None) => p.to_string(),
        (None, None) => "0.1.0".into(),
    }
}

// ------------------------------------------------------------------ release plan

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReleasePlan {
    pub version: String,
    pub tag: String,
    pub branch: String,
    /// Commit the branch and tag point at (HEAD of the project).
    pub commit: String,
    pub previous_tag: Option<String>,
    pub targets: Vec<String>,
    pub notes: String,
    pub verdict: Verdict,
    /// Failing checklist items (the UI asks for an explicit override when non-empty).
    pub blocking: Vec<String>,
    pub warnings: Vec<String>,
    /// Problems that make the plan impossible (tag exists, dirty tree, bad version).
    pub errors: Vec<String>,
}

impl ReleasePlan {
    pub fn can_create(&self) -> bool {
        self.errors.is_empty()
    }

    /// What creating it will do, for the confirmation dialog and `release_prepare`.
    pub fn steps(&self) -> Vec<String> {
        let mut v = vec![format!("create branch `{}` at {}", self.branch, short(&self.commit)), format!("create annotated tag `{}` (local only — nothing is pushed)", self.tag)];
        if !self.targets.is_empty() {
            v.push(format!("build: {}", self.targets.join(", ")));
        }
        v.push(format!("prepend the notes to {CHANGELOG_MD}"));
        v.push("then publish from the Ship tab (you confirm every upload there)".into());
        v
    }
}

fn short(sha: &str) -> &str {
    &sha[..sha.len().min(10)]
}

pub fn branch_for(version: &Version) -> String {
    format!("release/{version}")
}

pub fn valid_ref_part(s: &str) -> bool {
    !s.is_empty() && s.len() <= 80 && s.chars().all(|c| c.is_ascii_alphanumeric() || "._-/".contains(c)) && !s.contains("..") && !s.starts_with('/') && !s.ends_with('/') && !s.ends_with(".lock")
}

fn ref_exists(root: &Path, r: &str) -> bool {
    git(root, &["rev-parse", "--verify", "--quiet", r]).is_ok()
}

/// Plan a release of `version` from HEAD (pure checks; writes nothing).
pub fn plan(root: &Path, version: &str, targets: Vec<String>, notes: String, checklist: &Checklist) -> ReleasePlan {
    let mut errors = vec![];
    let v = Version::parse(version);
    if v.is_none() {
        errors.push(format!("`{version}` is not a semantic version (like 1.2.0)"));
    }
    let v = v.unwrap_or(Version { major: 0, minor: 0, patch: 0, pre: None });
    let (tag, branch) = (v.tag(), branch_for(&v));
    let commit = git(root, &["rev-parse", "HEAD"]).map(|s| s.trim().to_owned()).unwrap_or_default();
    if commit.is_empty() {
        errors.push("the project has no commits yet".into());
    }
    if ref_exists(root, &format!("refs/tags/{tag}")) {
        errors.push(format!("tag `{tag}` already exists — bump the version"));
    }
    if ref_exists(root, &format!("refs/heads/{branch}")) {
        errors.push(format!("branch `{branch}` already exists"));
    }
    if crate::gitops::tracked_changes(root).map(|c| !c.is_empty()).unwrap_or(false) {
        errors.push("uncommitted changes in the project — make a save point first so the tag matches what you built".into());
    }
    let previous = latest_tag(root).map(|t| t.tag);
    let blocking = checklist.items.iter().filter(|i| i.status == CheckStatus::Fail).map(|i| format!("{}: {}", i.title, i.detail)).collect();
    let warnings = checklist.items.iter().filter(|i| i.status == CheckStatus::Warn).map(|i| format!("{}: {}", i.title, i.detail)).collect();
    ReleasePlan { version: v.to_string(), tag, branch, commit, previous_tag: previous, targets, notes, verdict: checklist.verdict, blocking, warnings, errors }
}

/// Create the release branch and the annotated tag (local; the user confirmed the plan).
pub fn create(root: &Path, p: &ReleasePlan) -> Result<()> {
    if !p.can_create() {
        bail!("cannot create the release: {}", p.errors.join("; "));
    }
    if !valid_ref_part(&p.branch) || !valid_ref_part(&p.tag) {
        bail!("invalid branch or tag name");
    }
    git(root, &["branch", &p.branch, &p.commit]).with_context(|| format!("creating {}", p.branch))?;
    let msg = format!("Release {}\n\n{}", p.version, p.notes.trim());
    let mut args = identity_args(root);
    args.extend(["tag", "-a", p.tag.as_str(), "-m", msg.as_str(), p.commit.as_str()]);
    if let Err(e) = git(root, &args) {
        let _ = git(root, &["branch", "-D", &p.branch]);
        return Err(e).with_context(|| format!("creating tag {}", p.tag));
    }
    Ok(())
}

// ------------------------------------------------------------------ hotfix

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HotfixPlan {
    pub from_tag: String,
    pub version: String,
    pub branch: String,
    /// Commits to cherry-pick, oldest first (applied in this order).
    pub picks: Vec<CommitInfo>,
    pub errors: Vec<String>,
}

impl HotfixPlan {
    pub fn steps(&self) -> Vec<String> {
        let mut v = vec![format!("create branch `{}` from `{}`", self.branch, self.from_tag)];
        for c in &self.picks {
            v.push(format!("cherry-pick {} {}", short(&c.sha), c.subject));
        }
        v.push(format!("set the version to {} on that branch when you build it (patch bump)", self.version));
        v
    }
}

/// Plan a hotfix branch from `tag` with `picks` (SHAs, any order). Pure checks.
pub fn hotfix_plan(root: &Path, tag: &str, picks: &[String], candidates: &[CommitInfo]) -> HotfixPlan {
    let mut errors = vec![];
    let from = Version::parse(tag);
    if from.is_none() || !tag.starts_with(TAG_PREFIX) {
        errors.push(format!("`{tag}` is not a release tag (v1.2.3)"));
    }
    let next = from.unwrap_or(Version { major: 0, minor: 0, patch: 0, pre: None }).bump(Bump::Patch);
    let branch = format!("hotfix/{next}");
    if !ref_exists(root, &format!("refs/tags/{tag}")) {
        errors.push(format!("tag `{tag}` does not exist"));
    }
    if ref_exists(root, &format!("refs/heads/{branch}")) {
        errors.push(format!("branch `{branch}` already exists"));
    }
    let mut chosen: Vec<CommitInfo> = vec![];
    for p in picks {
        match candidates.iter().find(|c| c.sha == *p || (p.len() >= 7 && c.sha.starts_with(p.as_str()))) {
            Some(c) => {
                if !chosen.iter().any(|x| x.sha == c.sha) {
                    chosen.push(c.clone());
                }
            }
            None => errors.push(format!("{p} is not a commit after {tag} on your branch")),
        }
    }
    if chosen.is_empty() && errors.is_empty() {
        errors.push("pick at least one commit to cherry-pick".into());
    }
    chosen.sort_by_key(|c| c.at_ms);
    HotfixPlan { from_tag: tag.to_owned(), version: next.to_string(), branch, picks: chosen, errors }
}

/// Create the hotfix branch and cherry-pick (`-x`) in a throw-away worktree, so the user's own
/// checkout is never touched. On a conflict everything is rolled back.
pub fn create_hotfix(root: &Path, p: &HotfixPlan) -> Result<String> {
    if !p.errors.is_empty() {
        bail!("cannot create the hotfix: {}", p.errors.join("; "));
    }
    if !valid_ref_part(&p.branch) {
        bail!("invalid branch name");
    }
    git(root, &["branch", &p.branch, &p.from_tag]).with_context(|| format!("creating {}", p.branch))?;
    let wt: PathBuf = root.join(HOTFIX_DIR).join(p.branch.replace('/', "-"));
    if wt.exists() {
        let _ = git(root, &["worktree", "remove", "--force", &wt.to_string_lossy()]);
        let _ = std::fs::remove_dir_all(&wt);
    }
    if let Some(parent) = wt.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let wt_s = wt.to_string_lossy().into_owned();
    if let Err(e) = git(root, &["worktree", "add", "--quiet", &wt_s, &p.branch]) {
        let _ = git(root, &["branch", "-D", &p.branch]);
        return Err(e).context("creating the hotfix worktree");
    }
    let result = (|| -> Result<String> {
        for c in &p.picks {
            let mut args = identity_args(root);
            args.extend(["cherry-pick", "-x", c.sha.as_str()]);
            if let Err(e) = git(&wt, &args) {
                let _ = git(&wt, &["cherry-pick", "--abort"]);
                bail!("cherry-pick of {} ({}) conflicts — resolve it by hand on `{}` or pick other commits: {e:#}", short(&c.sha), c.subject, p.branch);
            }
        }
        Ok(git(&wt, &["rev-parse", "HEAD"])?.trim().to_owned())
    })();
    let _ = git(root, &["worktree", "remove", "--force", &wt_s]);
    let _ = std::fs::remove_dir_all(&wt);
    let _ = git(root, &["worktree", "prune"]);
    if result.is_err() {
        let _ = git(root, &["branch", "-D", &p.branch]);
    }
    result
}

#[cfg(test)]
mod tests;
