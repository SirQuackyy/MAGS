//! Dependency update bot — the pure parts: semver + policy (patch/minor = safe/auto, major =
//! manual), Unity-registry / OpenUPM / NuGet / git-tag parsing and Editor-compatibility
//! filtering, in-place edits of `Packages/manifest.json` and NuGetForUnity's
//! `Assets/packages.config`, the backlog marker, the per-update agent task, and the studio's
//! own capability pins (report-only; a PR-ready patch for download pins).
//!
//! Network reads happen in the app (`backend::deps`): registries over HTTPS and
//! `git ls-remote --tags`. Applying an update runs as a Quick-Edit-style feature in a
//! worktree (`engine::upgrade`), so nothing touches your project until you Apply it.

use crate::blueprint::{Architecture, BlueprintTask, FeatureBlueprint, ScopeEstimate, TestSpec};
use crate::roles::Role;
use crate::upgrade::{editor_version_key, manifest_dependencies, manifest_set_versions, PackageChange};
use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::cmp::Ordering;
use std::collections::BTreeMap;
use std::path::Path;

pub const MANIFEST: &str = "Packages/manifest.json";
pub const PACKAGES_CONFIG: &str = "Assets/packages.config";
pub const UNITY_REGISTRY: &str = "https://packages.unity.com";
/// First line of a backlog item that applies a stored update bundle.
pub const BACKLOG_PREFIX: &str = "deps-update:";
/// Task id of the single "verify the update" task.
pub const UPDATE_TASK: &str = "deps-update";
/// Days between scheduled checks.
pub const CHECK_INTERVAL_DAYS: i64 = 7;

// ------------------------------------------------------------ semver

#[derive(Debug, Clone, PartialEq, Eq)]
enum PreId {
    Num(u64),
    Alpha(String),
}

/// `1.20.2`, `2.0.0-pre.3`, `0.2.8-preview`, NuGet's 4-part `1.0.0.1`, an optional `v` prefix.
/// Equality is version equality (`1.2` == `1.2.0`); [`Self::as_str`] keeps the original text.
#[derive(Debug, Clone)]
pub struct SemVer {
    pub major: u64,
    pub minor: u64,
    pub patch: u64,
    pub rev: u64,
    pre: Vec<PreId>,
    text: String,
}

impl SemVer {
    pub fn parse(s: &str) -> Option<SemVer> {
        let t = s.trim();
        let body = t.strip_prefix(['v', 'V']).unwrap_or(t);
        let body = body.split('+').next()?;
        let (core, pre) = match body.split_once('-') {
            Some((c, p)) => (c, Some(p)),
            None => (body, None),
        };
        let nums: Vec<&str> = core.split('.').collect();
        if nums.is_empty() || nums.len() > 4 || nums.iter().any(|n| n.is_empty() || !n.bytes().all(|b| b.is_ascii_digit())) {
            return None;
        }
        let n = |i: usize| nums.get(i).map(|x| x.parse::<u64>().ok()).unwrap_or(Some(0));
        let pre = match pre {
            None => vec![],
            Some("") => return None,
            Some(p) => p.split('.').map(|id| id.parse::<u64>().map(PreId::Num).unwrap_or_else(|_| PreId::Alpha(id.to_owned()))).collect(),
        };
        Some(SemVer { major: n(0)?, minor: n(1)?, patch: n(2)?, rev: n(3)?, pre, text: t.to_owned() })
    }

    pub fn is_stable(&self) -> bool {
        self.pre.is_empty()
    }

    pub fn as_str(&self) -> &str {
        &self.text
    }
}

impl Ord for SemVer {
    fn cmp(&self, o: &Self) -> Ordering {
        (self.major, self.minor, self.patch, self.rev).cmp(&(o.major, o.minor, o.patch, o.rev)).then_with(|| match (self.pre.is_empty(), o.pre.is_empty()) {
            (true, true) => Ordering::Equal,
            (true, false) => Ordering::Greater,
            (false, true) => Ordering::Less,
            (false, false) => {
                for (a, b) in self.pre.iter().zip(&o.pre) {
                    let c = match (a, b) {
                        (PreId::Num(x), PreId::Num(y)) => x.cmp(y),
                        (PreId::Num(_), PreId::Alpha(_)) => Ordering::Less,
                        (PreId::Alpha(_), PreId::Num(_)) => Ordering::Greater,
                        (PreId::Alpha(x), PreId::Alpha(y)) => x.cmp(y),
                    };
                    if c != Ordering::Equal {
                        return c;
                    }
                }
                self.pre.len().cmp(&o.pre.len())
            }
        })
    }
}

impl PartialOrd for SemVer {
    fn partial_cmp(&self, o: &Self) -> Option<Ordering> {
        Some(self.cmp(o))
    }
}

impl PartialEq for SemVer {
    fn eq(&self, o: &Self) -> bool {
        self.cmp(o) == Ordering::Equal
    }
}

impl Eq for SemVer {}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum BumpKind {
    Patch,
    Minor,
    Major,
}

impl BumpKind {
    /// Semver: a major change, or any minor change below 1.0 (0.x minors are breaking).
    pub fn of(from: &SemVer, to: &SemVer) -> BumpKind {
        if to.major != from.major || (from.major == 0 && to.minor != from.minor) {
            BumpKind::Major
        } else if to.minor != from.minor {
            BumpKind::Minor
        } else {
            BumpKind::Patch
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            BumpKind::Patch => "patch",
            BumpKind::Minor => "minor",
            BumpKind::Major => "major",
        }
    }
}

/// Safe ("auto") = a stable patch/minor release from a stable version. Majors and anything
/// pre-release always need a human.
pub fn is_safe(from: &SemVer, to: &SemVer) -> bool {
    from.is_stable() && to.is_stable() && BumpKind::of(from, to) != BumpKind::Major
}

/// The newest safe candidate and the newest major candidate above `current` (stable only;
/// pre-releases are offered only when the current version is itself a pre-release).
pub fn pick_candidates<'a>(current: &SemVer, candidates: impl IntoIterator<Item = &'a SemVer>) -> (Option<SemVer>, Option<SemVer>) {
    let mut safe: Option<SemVer> = None;
    let mut major: Option<SemVer> = None;
    for c in candidates {
        if c <= current || (!c.is_stable() && current.is_stable()) {
            continue;
        }
        let slot = if is_safe(current, c) || (!current.is_stable() && BumpKind::of(current, c) != BumpKind::Major) { &mut safe } else { &mut major };
        if slot.as_ref().is_none_or(|s| c > s) {
            *slot = Some(c.clone());
        }
    }
    (safe, major)
}

// ------------------------------------------------------------ Editor compatibility

/// A package's `unity` (`"6000.0"`) + optional `unityRelease` (`"0b5"`, `"16f1"`) minimum
/// against an Editor version (`6000.3.30f1`). Unknown minimums are treated as compatible.
pub fn editor_satisfies(editor: &str, unity: Option<&str>, unity_release: Option<&str>) -> bool {
    let Some(min) = unity.filter(|u| !u.trim().is_empty()) else { return true };
    let full = match unity_release.filter(|r| !r.trim().is_empty()) {
        Some(r) => format!("{}.{}", min.trim(), r.trim()),
        None => format!("{}.0a0", min.trim()),
    };
    match (editor_version_key(editor), editor_version_key(&full)) {
        (Some(e), Some(m)) => e >= m,
        _ => true,
    }
}

// ------------------------------------------------------------ registries (npm-style)

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RegistryVersion {
    pub version: String,
    pub unity: Option<String>,
    pub unity_release: Option<String>,
    pub documentation_url: Option<String>,
    pub changelog_url: Option<String>,
    /// `_upm.changelog` (Unity registry) — shown as release notes.
    pub changelog: Option<String>,
    pub repository: Option<String>,
    pub deprecated: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RegistryPackage {
    pub name: String,
    pub versions: Vec<RegistryVersion>,
}

/// `GET <registry>/<name>` (packages.unity.com, package.openupm.com — both npm-style:
/// `{"name", "dist-tags", "versions": {"1.2.3": {"unity", "unityRelease", "_upm": {"changelog"}, …}}}`).
pub fn parse_registry_package(json: &str) -> Result<RegistryPackage> {
    let v: Value = serde_json::from_str(json).context("registry response is not JSON")?;
    let name = v["name"].as_str().context("registry response has no name")?.to_owned();
    let versions = v["versions"].as_object().context("registry response has no versions")?;
    let s = |x: &Value| x.as_str().map(str::to_owned).filter(|t| !t.is_empty());
    let mut out: Vec<RegistryVersion> = versions
        .iter()
        .map(|(ver, e)| RegistryVersion {
            version: e["version"].as_str().unwrap_or(ver).to_owned(),
            unity: s(&e["unity"]),
            unity_release: s(&e["unityRelease"]),
            documentation_url: s(&e["documentationUrl"]),
            changelog_url: s(&e["changelogUrl"]),
            changelog: s(&e["_upm"]["changelog"]),
            repository: s(&e["repository"]["url"]).or_else(|| s(&e["repository"])),
            deprecated: s(&e["deprecated"]),
        })
        .collect();
    out.sort_by(|a, b| match (SemVer::parse(&a.version), SemVer::parse(&b.version)) {
        (Some(x), Some(y)) => x.cmp(&y),
        _ => a.version.cmp(&b.version),
    });
    Ok(RegistryPackage { name, versions: out })
}

/// Unity's changelog page for a package version (`…/Packages/<name>@<major.minor>/changelog/CHANGELOG.html`).
pub fn unity_changelog_url(name: &str, version: &str) -> String {
    let mm: Vec<&str> = version.split(['.', '-']).take(2).collect();
    format!("https://docs.unity3d.com/Packages/{name}@{}/changelog/CHANGELOG.html", mm.join("."))
}

/// `git+https://github.com/o/r.git` / `https://github.com/o/r` → `o/r`.
pub fn github_repo(url: &str) -> Option<String> {
    let u = url.trim().trim_start_matches("git+");
    let rest = u.strip_prefix("https://github.com/").or_else(|| u.strip_prefix("http://github.com/")).or_else(|| u.strip_prefix("ssh://git@github.com/")).or_else(|| u.strip_prefix("git@github.com:"))?;
    let rest = rest.split(['?', '#']).next()?.trim_end_matches('/').trim_end_matches(".git");
    let mut it = rest.split('/');
    let (o, r) = (it.next()?, it.next()?);
    (!o.is_empty() && !r.is_empty()).then(|| format!("{o}/{r}"))
}

fn first_lines(text: &str, n: usize, max: usize) -> String {
    let mut s: String = text.lines().map(str::trim_end).filter(|l| !l.trim().is_empty()).take(n).collect::<Vec<_>>().join("\n");
    if s.chars().count() > max {
        s = s.chars().take(max).collect::<String>() + "…";
    }
    s
}

// ------------------------------------------------------------ manifest classification

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case", tag = "kind")]
pub enum DepSource {
    /// A registry (the Unity registry or a scopedRegistry such as OpenUPM).
    Registry { url: String },
    /// A git URL; `ls_remote` is what `git ls-remote` takes, `reference` the `#…` part.
    Git { ls_remote: String, base: String, reference: Option<String> },
    /// `file:` / local tarball / embedded — never updated.
    Local,
    /// `com.unity.modules.*` — part of the Editor.
    Module,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ManifestDep {
    pub name: String,
    pub value: String,
    pub source: DepSource,
}

fn looks_like_git(v: &str) -> bool {
    let l = v.to_ascii_lowercase();
    l.starts_with("git+") || l.starts_with("git@") || l.starts_with("ssh://") || l.starts_with("git://") || ((l.starts_with("https://") || l.starts_with("http://")) && (l.contains(".git") || l.contains('#')))
}

/// Which source each manifest dependency resolves from (scopes: longest match wins, as in UPM).
pub fn classify_manifest(manifest_json: &str) -> Result<Vec<ManifestDep>> {
    let v: Value = serde_json::from_str(manifest_json).context("manifest.json is not valid JSON")?;
    let default_registry = v["registry"].as_str().unwrap_or(UNITY_REGISTRY).trim_end_matches('/').to_owned();
    let mut scopes: Vec<(String, String)> = vec![];
    for r in v["scopedRegistries"].as_array().into_iter().flatten() {
        let Some(url) = r["url"].as_str() else { continue };
        for s in r["scopes"].as_array().into_iter().flatten().filter_map(Value::as_str) {
            scopes.push((s.to_owned(), url.trim_end_matches('/').to_owned()));
        }
    }
    let registry_for = |name: &str| -> String {
        scopes
            .iter()
            .filter(|(s, _)| name == s || name.starts_with(&format!("{s}.")))
            .max_by_key(|(s, _)| s.len())
            .map(|(_, u)| u.clone())
            .unwrap_or_else(|| default_registry.clone())
    };
    Ok(manifest_dependencies(manifest_json)?
        .into_iter()
        .map(|d| {
            let source = if d.name.starts_with("com.unity.modules.") {
                DepSource::Module
            } else if looks_like_git(&d.value) {
                let (base, reference) = match d.value.split_once('#') {
                    Some((b, r)) => (b.to_owned(), Some(r.to_owned()).filter(|r| !r.is_empty())),
                    None => (d.value.clone(), None),
                };
                let ls_remote = base.trim_start_matches("git+").split('?').next().unwrap_or(&base).to_owned();
                DepSource::Git { ls_remote, base, reference }
            } else if SemVer::parse(&d.value).is_some() {
                DepSource::Registry { url: registry_for(&d.name) }
            } else {
                DepSource::Local
            };
            ManifestDep { name: d.name, value: d.value, source }
        })
        .collect())
}

// ------------------------------------------------------------ updates

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum UpdateSource {
    UnityRegistry,
    ScopedRegistry,
    Git,
    NuGet,
}

impl UpdateSource {
    pub fn label(self) -> &'static str {
        match self {
            UpdateSource::UnityRegistry => "Unity registry",
            UpdateSource::ScopedRegistry => "scoped registry",
            UpdateSource::Git => "git",
            UpdateSource::NuGet => "NuGet",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DependencyUpdate {
    /// Stable id: `<source>:<name>@<candidate>`.
    pub id: String,
    pub source: UpdateSource,
    pub name: String,
    pub current: String,
    /// The new version / tag.
    pub candidate: String,
    /// What gets written: the version, or `base#tag` for git, into [`Self::file`].
    pub new_value: String,
    pub bump: BumpKind,
    /// Patch/minor of a stable release → part of "safe updates".
    pub auto: bool,
    pub changelog_url: Option<String>,
    pub notes: Option<String>,
    pub file: String,
}

impl DependencyUpdate {
    pub fn summary(&self) -> String {
        format!("{} {} → {} ({}, {})", self.name, self.current, self.candidate, self.bump.label(), self.source.label())
    }
}

#[allow(clippy::too_many_arguments)]
fn make_update(source: UpdateSource, name: &str, current: &str, cand: &SemVer, new_value: String, file: &str, changelog_url: Option<String>, notes: Option<String>) -> Option<DependencyUpdate> {
    let cur = SemVer::parse(current)?;
    let bump = BumpKind::of(&cur, cand);
    Some(DependencyUpdate {
        id: format!("{}:{name}@{}", match source {
            UpdateSource::UnityRegistry => "upm",
            UpdateSource::ScopedRegistry => "scoped",
            UpdateSource::Git => "git",
            UpdateSource::NuGet => "nuget",
        }, cand.as_str()),
        source,
        name: name.to_owned(),
        current: current.to_owned(),
        candidate: cand.as_str().to_owned(),
        new_value,
        bump,
        auto: is_safe(&cur, cand),
        changelog_url,
        notes,
        file: file.to_owned(),
    })
}

/// Updates (safe and/or major) for a registry dependency: only versions whose `unity`
/// minimum the project's Editor satisfies, never deprecated ones. Packages the Editor bundles
/// (`bundled`) are Editor-managed and skipped — the Unity upgrade assistant moves those.
pub fn registry_updates(dep: &ManifestDep, pkg: &RegistryPackage, editor: &str, bundled: &BTreeMap<String, String>) -> Vec<DependencyUpdate> {
    let DepSource::Registry { url } = &dep.source else { return vec![] };
    if bundled.contains_key(&dep.name) {
        return vec![];
    }
    let Some(cur) = SemVer::parse(&dep.value) else { return vec![] };
    let unity = url.trim_end_matches('/') == UNITY_REGISTRY;
    let compatible: Vec<(SemVer, &RegistryVersion)> = pkg
        .versions
        .iter()
        .filter(|v| v.deprecated.is_none() && editor_satisfies(editor, v.unity.as_deref(), v.unity_release.as_deref()))
        .filter_map(|v| SemVer::parse(&v.version).map(|s| (s, v)))
        .collect();
    let (safe, major) = pick_candidates(&cur, compatible.iter().map(|(s, _)| s));
    [safe, major]
        .into_iter()
        .flatten()
        .filter_map(|c| {
            let info = compatible.iter().find(|(s, _)| s == &c).map(|(_, v)| *v)?;
            let changelog_url = info
                .changelog_url
                .clone()
                .or_else(|| unity.then(|| unity_changelog_url(&dep.name, c.as_str())))
                .or_else(|| info.repository.as_deref().and_then(github_repo).map(|r| format!("https://github.com/{r}/releases")))
                .or_else(|| url.contains("openupm.com").then(|| format!("https://openupm.com/packages/{}/", dep.name)));
            let notes = info.changelog.as_deref().map(|c| first_lines(c, 8, 600));
            make_update(if unity { UpdateSource::UnityRegistry } else { UpdateSource::ScopedRegistry }, &dep.name, &dep.value, &c, c.as_str().to_owned(), MANIFEST, changelog_url, notes)
        })
        .collect()
}

/// Tag names from `git ls-remote --tags --refs <url>` (`<sha>\trefs/tags/<name>`).
pub fn parse_ls_remote_tags(out: &str) -> Vec<String> {
    out.lines().filter_map(|l| l.split('\t').nth(1)).filter_map(|r| r.trim().strip_prefix("refs/tags/")).map(|t| t.trim_end_matches("^{}").to_owned()).collect()
}

/// `upm/v1.2.3` → (`upm/v`, semver) — tags keep their prefix family when updated.
fn split_tag(tag: &str) -> Option<(String, SemVer)> {
    let i = tag.find(|c: char| c.is_ascii_digit())?;
    let prefix = tag[..i].trim_end_matches(['v', 'V']);
    let vpart = &tag[prefix.len()..];
    let v_family = if vpart.starts_with(['v', 'V']) { "v" } else { "" };
    Some((format!("{prefix}{v_family}"), SemVer::parse(vpart)?))
}

/// Git dependency pinned to a version-like tag → newer tags of the same family. Unpinned
/// (branch / no `#ref`) and commit-pinned dependencies are reported by [`git_skip_reason`].
pub fn git_updates(dep: &ManifestDep, tags: &[String]) -> Vec<DependencyUpdate> {
    let DepSource::Git { base, reference: Some(r), ls_remote } = &dep.source else { return vec![] };
    let Some((prefix, cur)) = split_tag(r) else { return vec![] };
    let family: Vec<(String, SemVer)> = tags.iter().filter_map(|t| split_tag(t).filter(|(p, _)| p == &prefix).map(|(_, s)| (t.clone(), s))).collect();
    let (safe, major) = pick_candidates(&cur, family.iter().map(|(_, s)| s));
    let repo = github_repo(ls_remote);
    [safe, major]
        .into_iter()
        .flatten()
        .filter_map(|c| {
            let tag = family.iter().find(|(_, s)| s == &c).map(|(t, _)| t.clone())?;
            let compare = repo.as_ref().map(|repo| format!("https://github.com/{repo}/compare/{r}...{tag}"));
            let mut u = make_update(UpdateSource::Git, &dep.name, cur.as_str(), &c, format!("{base}#{tag}"), MANIFEST, compare, None)?;
            u.current = r.clone();
            u.candidate = tag;
            u.id = format!("git:{}@{}", dep.name, u.candidate);
            Some(u)
        })
        .collect()
}

/// Why a git dependency can't be checked automatically.
pub fn git_skip_reason(dep: &ManifestDep) -> Option<String> {
    let DepSource::Git { reference, .. } = &dep.source else { return None };
    match reference {
        None => Some("follows the default branch (no #tag) — pin a tag to get update checks".into()),
        Some(r) if r.len() >= 7 && r.len() <= 40 && r.bytes().all(|b| b.is_ascii_hexdigit()) => Some(format!("pinned to commit {} — pin a release tag to get update checks", &r[..7])),
        Some(r) if split_tag(r).is_none() => Some(format!("follows branch/ref `{r}`")),
        _ => None,
    }
}

// ------------------------------------------------------------ NuGetForUnity

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NugetEntry {
    pub id: String,
    pub version: String,
    pub version_span: std::ops::Range<usize>,
}

/// `<package id="Newtonsoft.Json" version="13.0.3" manuallyInstalled="true" />` entries
/// (attribute order free) of NuGetForUnity's `Assets/packages.config`.
pub fn parse_packages_config(xml: &str) -> Vec<NugetEntry> {
    let el = regex::Regex::new(r"<package\b[^>]*>").unwrap();
    let attr = regex::Regex::new(r#"\b(id|version)\s*=\s*"([^"]*)""#).unwrap();
    el.find_iter(xml)
        .filter_map(|m| {
            let mut id = None;
            let mut ver = None;
            for c in attr.captures_iter(m.as_str()) {
                let g = c.get(2).unwrap();
                match &c[1] {
                    "id" => id = Some(g.as_str().to_owned()),
                    _ => ver = Some((g.as_str().to_owned(), m.start() + g.start()..m.start() + g.end())),
                }
            }
            let (version, version_span) = ver?;
            Some(NugetEntry { id: id?, version, version_span })
        })
        .collect()
}

/// Set package versions in `packages.config` without touching anything else.
pub fn packages_config_set_versions(xml: &str, set: &BTreeMap<String, String>) -> String {
    let mut out = xml.to_owned();
    for e in parse_packages_config(xml).iter().rev() {
        if let Some(v) = set.get(&e.id) {
            out.replace_range(e.version_span.clone(), v);
        }
    }
    out
}

/// nuget.org v3 flat container: `GET https://api.nuget.org/v3-flatcontainer/<id-lowercase>/index.json`.
pub fn nuget_index_url(id: &str) -> String {
    format!("https://api.nuget.org/v3-flatcontainer/{}/index.json", id.to_ascii_lowercase())
}

/// `{"versions": [...]}` → updates for one package.
pub fn nuget_updates(entry: &NugetEntry, index_json: &str) -> Result<Vec<DependencyUpdate>> {
    let v: Value = serde_json::from_str(index_json).context("NuGet index is not JSON")?;
    let versions: Vec<SemVer> = v["versions"].as_array().context("NuGet index has no versions")?.iter().filter_map(Value::as_str).filter_map(SemVer::parse).collect();
    let Some(cur) = SemVer::parse(&entry.version) else { return Ok(vec![]) };
    let (safe, major) = pick_candidates(&cur, versions.iter());
    Ok([safe, major]
        .into_iter()
        .flatten()
        .filter_map(|c| make_update(UpdateSource::NuGet, &entry.id, &entry.version, &c, c.as_str().to_owned(), PACKAGES_CONFIG, Some(format!("https://www.nuget.org/packages/{}/{}", entry.id, c.as_str())), None))
        .collect())
}

// ------------------------------------------------------------ check result + apply

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DepsCheck {
    pub checked_ms: i64,
    pub editor_version: String,
    pub updates: Vec<DependencyUpdate>,
    /// (name, why it was not checked)
    pub skipped: Vec<(String, String)>,
    pub errors: Vec<String>,
    pub pins: Vec<PinStatus>,
}

impl DepsCheck {
    pub fn safe(&self) -> Vec<DependencyUpdate> {
        self.updates.iter().filter(|u| u.auto).cloned().collect()
    }
    pub fn headline(&self) -> String {
        let safe = self.updates.iter().filter(|u| u.auto).count();
        let pins = self.pins.iter().filter(|p| p.latest.is_some()).count();
        format!("{} update(s): {safe} safe, {} major/manual · {pins} studio pin update(s)", self.updates.len(), self.updates.len() - safe)
    }
}

/// `.gamedev-agent/project.toml` `[maintenance]`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct MaintenanceSettings {
    /// Read the registries once a week when the project opens (reads only — nothing is
    /// queued or applied unless `auto_queue_safe`).
    pub weekly_check: bool,
    /// Queue the safe (patch/minor) bundle on the backlog after a scheduled check.
    pub auto_queue_safe: bool,
}

impl Default for MaintenanceSettings {
    fn default() -> Self {
        Self { weekly_check: true, auto_queue_safe: false }
    }
}

impl MaintenanceSettings {
    pub fn load(root: &Path) -> Self {
        crate::capabilities::ProjectCapabilities::feature(root, "maintenance")
    }
    pub fn save(&self, root: &Path) -> Result<()> {
        crate::capabilities::ProjectCapabilities::set_feature(root, "maintenance", self)
    }
}

/// Is a scheduled check due? (`last_ms` = 0 → never checked.)
pub fn check_due(last_ms: i64, now_ms: i64) -> bool {
    last_ms <= 0 || now_ms - last_ms >= CHECK_INTERVAL_DAYS * 86_400_000
}

/// Write the updates into `root`'s manifest / packages.config (one value per package; when
/// several candidates of one package are passed, the last wins). Returns what changed.
pub fn apply_updates(root: &Path, updates: &[DependencyUpdate]) -> Result<Vec<PackageChange>> {
    let mut by_file: BTreeMap<&str, BTreeMap<String, &DependencyUpdate>> = BTreeMap::new();
    for u in updates {
        by_file.entry(u.file.as_str()).or_default().insert(u.name.clone(), u);
    }
    let mut changed = vec![];
    for (file, ups) in by_file {
        let path = root.join(file);
        let text = std::fs::read_to_string(&path).with_context(|| format!("reading {file}"))?;
        let set: BTreeMap<String, String> = ups.iter().map(|(n, u)| (n.clone(), u.new_value.clone())).collect();
        let new = match file {
            MANIFEST => {
                let present: Vec<String> = manifest_dependencies(&text)?.into_iter().map(|d| d.name).collect();
                if let Some(missing) = set.keys().find(|n| !present.contains(n)) {
                    bail!("{missing} is no longer in {file}");
                }
                manifest_set_versions(&text, &set)?
            }
            PACKAGES_CONFIG => packages_config_set_versions(&text, &set),
            other => bail!("don't know how to update {other}"),
        };
        if new != text {
            std::fs::write(&path, new)?;
        }
        for u in ups.values() {
            changed.push(PackageChange { name: u.name.clone(), from: u.current.clone(), to: u.candidate.clone(), why: format!("{} update", u.bump.label()) });
        }
    }
    Ok(changed)
}

/// Backlog prompt for a stored bundle (first line is the marker the engine routes on).
pub fn backlog_prompt(bundle_id: &str, updates: &[DependencyUpdate]) -> String {
    let mut s = format!("{BACKLOG_PREFIX} {bundle_id}\nUpdate {} package(s):", updates.len());
    for u in updates.iter().take(12) {
        s.push_str(&format!("\n- {}", u.summary()));
    }
    s
}

/// The bundle id when `prompt` is a dependency-update backlog item.
pub fn backlog_marker(prompt: &str) -> Option<&str> {
    prompt.lines().next()?.trim().strip_prefix(BACKLOG_PREFIX).map(str::trim).filter(|s| !s.is_empty() && s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-'))
}

/// One task: compile, fix fallout in your area, run tests, report (fixed format as for upgrades).
pub fn update_blueprint(updates: &[DependencyUpdate]) -> FeatureBlueprint {
    let title = match updates {
        [u] => format!("Update {} → {}", u.name, u.candidate),
        _ => format!("Update {} packages", updates.len()),
    };
    let mut detail = String::from("DEPENDENCY UPDATE. The studio already changed the package versions below in this worktree (Packages/manifest.json / Assets/packages.config):\n");
    for u in updates {
        detail.push_str(&format!("- {}", u.summary()));
        if let Some(c) = &u.changelog_url {
            detail.push_str(&format!(" — changelog: {c}"));
        }
        detail.push('\n');
        if let Some(n) = &u.notes {
            for l in n.lines().take(6) {
                detail.push_str(&format!("    {l}\n"));
            }
        }
    }
    detail.push_str(
        "\nSTEPS:\n\
         1. Call unity_compile (the Editor resolves the new versions first). Fix compile errors caused by API changes in the updated packages with the smallest change; do NOT change the versions back.\n\
         2. Run unity_run_tests for EditMode, then PlayMode.\n\
         3. Finish with EXACTLY these lines:\n\
         COMPILE: <n> errors\n\
         TESTS EditMode: <passed> passed, <failed> failed\n\
         TESTS PlayMode: <passed> passed, <failed> failed\n\
         MANUAL FIXES NEEDED:\n\
         - <file>: <what> (or `- none`)\n\
         NOTES: <breaking changes you noticed, one line>\n\
         If a package version can't be resolved or the update needs a decision (breaking change with no small fix), reply `STATUS: BLOCKED` with the reason.",
    );
    FeatureBlueprint {
        title: title.clone(),
        summary: updates.iter().map(DependencyUpdate::summary).collect::<Vec<_>>().join("; "),
        activated_agents: vec![Role::UnitySystems],
        architecture: Architecture { modules: vec![], event_channels: vec![], save_data_impact: "none expected".into(), integration_points: vec![] },
        assets: vec![],
        test_plan: vec![
            TestSpec { name: "EditMode tests".into(), kind: "edit-mode".into(), asserts: "all pass".into() },
            TestSpec { name: "PlayMode tests".into(), kind: "play-mode".into(), asserts: "all pass".into() },
        ],
        tasks: vec![BlueprintTask { contract: Default::default(), id: UPDATE_TASK.into(), role: Role::UnitySystems, title, detail, deps: vec![], produces_assets: vec![], consumes_assets: vec![], persona: None }],
        risks: updates.iter().filter(|u| u.bump == BumpKind::Major).map(|u| format!("{} is a major update", u.name)).collect(),
        scope: ScopeEstimate { scripts: 0, models: 0, animations: 0, ui_screens: 0, sfx: 0 },
        critique: vec![],
        constraints: vec!["Dependency update: keep the new versions; minimal compile fixes".into()],
        gdd_sections: vec![],
        alternatives: vec![],
    }
}

// ------------------------------------------------------------ studio pins

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case", tag = "kind")]
pub enum PinKind {
    /// Pinned to a release tag (`v1.3`).
    ReleaseTag { current: String },
    /// Pinned to a commit of the default branch.
    Commit { current: String },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StudioPin {
    pub id: String,
    pub title: String,
    /// GitHub `owner/name`.
    pub repo: String,
    pub pin: PinKind,
    /// Studio source file holding the pin.
    pub file: String,
    /// The studio can produce a patch (download pins whose URL embeds the version).
    pub patchable: bool,
}

/// The capability pins in this crate's catalog (`capabilities.rs`).
pub fn studio_pins() -> Vec<StudioPin> {
    use crate::capabilities::{ASEPRITE_BUILD, GLTFPACK, PIXELFX_LIB, REMOTE_SKILLS};
    let file = "crates/studio-core/src/capabilities.rs".to_string();
    let mut v = vec![];
    if let Some(g) = GLTFPACK.windows.as_ref().or(GLTFPACK.macos.as_ref()) {
        v.push(StudioPin { id: "gltfpack".into(), title: "gltfpack (meshoptimizer)".into(), repo: "zeux/meshoptimizer".into(), pin: PinKind::ReleaseTag { current: format!("v{}", g.version) }, file: file.clone(), patchable: true });
    }
    v.push(StudioPin {
        id: "aseprite".into(),
        title: "Aseprite source build".into(),
        repo: github_repo(ASEPRITE_BUILD.git_url).unwrap_or_else(|| "aseprite/aseprite".into()),
        pin: PinKind::ReleaseTag { current: ASEPRITE_BUILD.tag.into() },
        file: file.clone(),
        patchable: false,
    });
    v.push(StudioPin { id: "pixelfx".into(), title: "PixelFX library".into(), repo: PIXELFX_LIB.repo.into(), pin: PinKind::Commit { current: PIXELFX_LIB.commit.into() }, file: file.clone(), patchable: false });
    for s in REMOTE_SKILLS {
        if v.iter().any(|p| p.repo == s.repo && matches!(&p.pin, PinKind::Commit { current } if current == s.commit)) {
            continue;
        }
        v.push(StudioPin { id: format!("skill:{}", s.repo), title: format!("Skill repo {}", s.repo), repo: s.repo.into(), pin: PinKind::Commit { current: s.commit.into() }, file: file.clone(), patchable: false });
    }
    v
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PinStatus {
    pub pin: StudioPin,
    /// Newer tag / commit, if any.
    pub latest: Option<String>,
    pub compare_url: Option<String>,
    pub note: Option<String>,
}

/// Compare a pin with `git ls-remote` output (`--tags --refs` for tag pins, `HEAD` for commit pins).
pub fn pin_status(pin: &StudioPin, ls_remote: &str) -> PinStatus {
    match &pin.pin {
        PinKind::ReleaseTag { current } => {
            let tags = parse_ls_remote_tags(ls_remote);
            let cur = SemVer::parse(current);
            let newest = tags.iter().filter_map(|t| SemVer::parse(t).filter(SemVer::is_stable).map(|s| (t, s))).max_by(|a, b| a.1.cmp(&b.1));
            let latest = match (cur, newest) {
                (Some(c), Some((t, s))) if s > c => Some(t.clone()),
                _ => None,
            };
            let compare_url = latest.as_ref().map(|l| format!("https://github.com/{}/compare/{current}...{l}", pin.repo));
            let note = (!pin.patchable && latest.is_some()).then(|| "report only: bump the tag + commit and re-verify the build by hand".to_string());
            PinStatus { pin: pin.clone(), latest, compare_url, note }
        }
        PinKind::Commit { current } => {
            let head = ls_remote.lines().find(|l| l.ends_with("\tHEAD")).and_then(|l| l.split('\t').next()).map(str::trim).filter(|h| h.len() == 40);
            let latest = head.filter(|h| *h != current).map(str::to_owned);
            let compare_url = latest.as_ref().map(|l| format!("https://github.com/{}/compare/{}...{}", pin.repo, &current[..12.min(current.len())], &l[..12]));
            let note = latest.as_ref().map(|_| "report only: a new commit needs a new tree hash — review the diff, then re-pin".to_string());
            PinStatus { pin: pin.clone(), latest, compare_url, note }
        }
    }
}

/// This crate's `capabilities.rs`, for building pin patches against the exact source this
/// binary was built from.
const CAPABILITIES_SRC: &str = include_str!("capabilities.rs");

/// gltfpack download URLs for `version` (Windows, macOS), derived from the current pins.
pub fn gltfpack_urls(version: &str) -> Vec<(&'static str, String, &'static str)> {
    let g = &crate::capabilities::GLTFPACK;
    [("windows", g.windows.as_ref()), ("macos", g.macos.as_ref())]
        .into_iter()
        .filter_map(|(p, d)| d.map(|d| (p, d.url.replace(&format!("/v{}/", d.version), &format!("/v{version}/")), d.member)))
        .collect()
}

/// Unified diff (paths `a/<file>` / `b/<file>`) between two texts with the same number of lines.
pub fn unified_diff_same_len(file: &str, old: &str, new: &str) -> String {
    let a: Vec<&str> = old.lines().collect();
    let b: Vec<&str> = new.lines().collect();
    let changed: Vec<usize> = (0..a.len().min(b.len())).filter(|&i| a[i] != b[i]).collect();
    if changed.is_empty() {
        return String::new();
    }
    let ctx = 3usize;
    let mut groups: Vec<(usize, usize)> = vec![];
    for &i in &changed {
        let (s, e) = (i.saturating_sub(ctx), (i + ctx + 1).min(a.len()));
        match groups.last_mut() {
            Some(g) if s <= g.1 => g.1 = e,
            _ => groups.push((s, e)),
        }
    }
    let mut out = format!("--- a/{file}\n+++ b/{file}\n");
    for (s, e) in groups {
        out.push_str(&format!("@@ -{},{} +{},{} @@\n", s + 1, e - s, s + 1, e - s));
        for i in s..e {
            if a[i] == b[i] {
                out.push_str(&format!(" {}\n", a[i]));
            } else {
                out.push_str(&format!("-{}\n+{}\n", a[i], b[i]));
            }
        }
    }
    out
}

/// PR-ready patch bumping the gltfpack pin to `version` with the verified SHA-256 of each
/// platform archive (`("windows", sha)`, `("macos", sha)`).
pub fn gltfpack_patch(version: &str, shas: &BTreeMap<String, String>) -> Result<String> {
    gltfpack_patch_in(CAPABILITIES_SRC, version, shas)
}

fn gltfpack_patch_in(src: &str, version: &str, shas: &BTreeMap<String, String>) -> Result<String> {
    let g = &crate::capabilities::GLTFPACK;
    let start = src.find("pub static GLTFPACK").context("GLTFPACK pin not found in capabilities.rs")?;
    let end = start + src[start..].find("\n};").context("end of the GLTFPACK pin")?;
    let doc_start = src[..start].rfind("\n///").map(|i| i + 1).unwrap_or(start);
    let block = &src[start..end];
    let mut new_block = String::with_capacity(block.len());
    let mut platform = None;
    for line in block.split_inclusive('\n') {
        let t = line.trim_start();
        if t.starts_with("windows:") {
            platform = Some(("windows", g.windows.as_ref()));
        } else if t.starts_with("macos:") {
            platform = Some(("macos", g.macos.as_ref()));
        }
        let mut l = line.to_owned();
        if let Some((p, Some(d))) = platform {
            if t.starts_with("version:") {
                l = line.replace(&format!("\"{}\"", d.version), &format!("\"{version}\""));
            } else if t.starts_with("url:") {
                l = line.replace(&format!("/v{}/", d.version), &format!("/v{version}/"));
            } else if t.starts_with("sha256:") {
                let sha = shas.get(p).with_context(|| format!("no verified SHA-256 for the {p} archive"))?;
                if sha.len() != 64 || !sha.bytes().all(|b| b.is_ascii_hexdigit()) {
                    bail!("bad SHA-256 for {p}");
                }
                l = line.replace(d.sha256, &sha.to_ascii_lowercase());
            }
        }
        new_block.push_str(&l);
    }
    let old_ver = g.windows.as_ref().or(g.macos.as_ref()).map(|d| d.version).unwrap_or_default();
    let doc = &src[doc_start..start];
    let new_doc = doc.replace(&format!("gltfpack v{old_ver}"), &format!("gltfpack v{version}"));
    let new_src = format!("{}{}{}{}", &src[..doc_start], new_doc, new_block, &src[end..]);
    let patch = unified_diff_same_len("crates/studio-core/src/capabilities.rs", src, &new_src);
    if patch.is_empty() {
        bail!("gltfpack is already pinned to {version}");
    }
    Ok(patch)
}

#[cfg(test)]
mod tests {
    use super::*;

    const UNITY_PKG: &str = include_str!("../tests/fixtures/upgrade/registry-inputsystem.json");
    const OPENUPM_PKG: &str = include_str!("../tests/fixtures/upgrade/openupm-unitask.json");
    const NUGET_INDEX: &str = include_str!("../tests/fixtures/upgrade/nuget-newtonsoft-index.json");

    fn sv(s: &str) -> SemVer {
        SemVer::parse(s).unwrap()
    }

    #[test]
    fn semver_order_and_parse() {
        assert!(sv("1.20.2") > sv("1.19.0"));
        assert!(sv("2.0.0") > sv("2.0.0-pre.3"));
        assert!(sv("2.0.0-pre.10") > sv("2.0.0-pre.3"));
        assert!(sv("1.0.0-preview.12") < sv("1.0.0"));
        assert!(sv("0.2.8-preview") > sv("0.2.6-preview"));
        assert!(sv("v1.3.18.6") > sv("v1.3.18.5"));
        assert!(sv("13.0.3") > sv("13.0.1"));
        assert_eq!(sv("1.2"), sv("1.2.0").clone());
        assert!(SemVer::parse("file:../x").is_none());
        assert!(SemVer::parse("1.2.x").is_none());
        assert!(SemVer::parse("1.2.3-").is_none());
        assert!(!sv("1.0.0-exp.1").is_stable());
        assert_eq!(sv("v1.3").as_str(), "v1.3");
    }

    #[test]
    fn bump_policy() {
        assert_eq!(BumpKind::of(&sv("1.19.0"), &sv("1.20.2")), BumpKind::Minor);
        assert_eq!(BumpKind::of(&sv("1.19.0"), &sv("1.19.1")), BumpKind::Patch);
        assert_eq!(BumpKind::of(&sv("1.19.0"), &sv("2.0.0")), BumpKind::Major);
        assert_eq!(BumpKind::of(&sv("0.3.1"), &sv("0.4.0")), BumpKind::Major, "0.x minors are breaking");
        assert!(is_safe(&sv("1.19.0"), &sv("1.20.2")));
        assert!(!is_safe(&sv("1.19.0"), &sv("2.0.0")));
        assert!(!is_safe(&sv("1.19.0"), &sv("1.20.0-pre.1")));
        let all: Vec<SemVer> = ["1.18.0", "1.19.0", "1.19.3", "1.20.2", "1.21.0-pre.1", "2.0.0", "2.1.0"].iter().map(|s| sv(s)).collect();
        let (safe, major) = pick_candidates(&sv("1.19.0"), all.iter());
        assert_eq!(safe.unwrap().as_str(), "1.20.2");
        assert_eq!(major.unwrap().as_str(), "2.1.0");
        let (safe, major) = pick_candidates(&sv("2.1.0"), all.iter());
        assert!(safe.is_none() && major.is_none());
        // on a pre-release, newer pre-releases of the same line are offered (never "auto")
        let pre: Vec<SemVer> = ["2.0.0-pre.3", "2.0.0-pre.5", "2.0.0"].iter().map(|s| sv(s)).collect();
        assert_eq!(pick_candidates(&sv("2.0.0-pre.3"), pre.iter()).0.unwrap().as_str(), "2.0.0");
    }

    #[test]
    fn editor_compatibility() {
        assert!(editor_satisfies("6000.3.30f1", Some("6000.0"), None));
        assert!(!editor_satisfies("2022.3.62f3", Some("6000.0"), None));
        assert!(editor_satisfies("2022.3.62f3", Some("2022.3"), None));
        assert!(editor_satisfies("6000.3.30f1", Some("6000.3"), Some("16f1")));
        assert!(!editor_satisfies("6000.3.10f1", Some("6000.3"), Some("16f1")));
        assert!(editor_satisfies("6000.3.0f1", Some("6000.3"), Some("0b5")));
        assert!(editor_satisfies("6000.3.30f1", None, None));
    }

    #[test]
    fn unity_registry_fixture_filtered_by_editor() {
        let pkg = parse_registry_package(UNITY_PKG).unwrap();
        assert_eq!(pkg.name, "com.unity.inputsystem");
        assert!(pkg.versions.windows(2).all(|w| sv(&w[0].version) < sv(&w[1].version)), "sorted ascending");
        let m = "{\"dependencies\":{\"com.unity.inputsystem\":\"1.14.0\",\"com.unity.modules.audio\":\"1.0.0\"}}";
        let deps = classify_manifest(m).unwrap();
        assert_eq!(deps[0].source, DepSource::Registry { url: UNITY_REGISTRY.into() });
        assert_eq!(deps[1].source, DepSource::Module);

        // 2022.3: 1.20.x needs Unity 6 → the newest compatible is 1.19.0 (minor, safe)
        let ups = registry_updates(&deps[0], &pkg, "2022.3.62f3", &BTreeMap::new());
        assert_eq!(ups.len(), 1, "{ups:#?}");
        assert_eq!(ups[0].candidate, "1.19.0");
        assert!(ups[0].auto);
        assert_eq!(ups[0].source, UpdateSource::UnityRegistry);
        assert_eq!(ups[0].changelog_url.as_deref(), Some("https://docs.unity3d.com/Packages/com.unity.inputsystem@1.19/changelog/CHANGELOG.html"));
        assert!(ups[0].notes.as_deref().unwrap().contains("USE_IMGUI_EDITOR_FOR_ASSETS"));
        assert_eq!(ups[0].id, "upm:com.unity.inputsystem@1.19.0");

        // Unity 6: 1.20.2
        let ups6 = registry_updates(&deps[0], &pkg, "6000.3.30f1", &BTreeMap::new());
        assert_eq!(ups6[0].candidate, "1.20.2");
        // Editor-bundled packages belong to the upgrade assistant
        let bundled: BTreeMap<String, String> = [("com.unity.inputsystem".to_string(), "1.20.2".to_string())].into();
        assert!(registry_updates(&deps[0], &pkg, "6000.3.30f1", &bundled).is_empty());
    }

    #[test]
    fn scoped_registry_and_git_classification() {
        let m = r#"{
  "dependencies": {
    "com.cysharp.unitask": "2.5.4",
    "com.cysharp.r3.extra": "1.0.0",
    "jp.hadashikick.vcontainer": "https://github.com/hadashiA/VContainer.git?path=VContainer/Assets/VContainer#1.16.7",
    "com.foo.branch": "https://github.com/foo/bar.git",
    "com.foo.commit": "git@github.com:foo/bar.git#a1b2c3d4e5f6",
    "com.local": "file:../LocalPkg"
  },
  "scopedRegistries": [
    { "name": "OpenUPM", "url": "https://package.openupm.com/", "scopes": ["com.cysharp"] },
    { "name": "Other", "url": "https://example.com/reg", "scopes": ["com.cysharp.r3"] }
  ]
}"#;
        let d = classify_manifest(m).unwrap();
        assert_eq!(d[0].source, DepSource::Registry { url: "https://package.openupm.com".into() });
        assert_eq!(d[1].source, DepSource::Registry { url: "https://example.com/reg".into() }, "longest scope wins");
        assert_eq!(d[2].source, DepSource::Git {
            ls_remote: "https://github.com/hadashiA/VContainer.git".into(),
            base: "https://github.com/hadashiA/VContainer.git?path=VContainer/Assets/VContainer".into(),
            reference: Some("1.16.7".into())
        });
        assert!(git_skip_reason(&d[3]).unwrap().contains("default branch"));
        assert!(git_skip_reason(&d[4]).unwrap().contains("pinned to commit a1b2c3d"));
        assert!(git_skip_reason(&d[2]).is_none());
        assert_eq!(d[5].source, DepSource::Local);

        let pkg = parse_registry_package(OPENUPM_PKG).unwrap();
        let ups = registry_updates(&d[0], &pkg, "6000.3.30f1", &BTreeMap::new());
        assert_eq!(ups.len(), 1);
        assert_eq!((ups[0].candidate.as_str(), ups[0].source, ups[0].bump), ("2.5.11", UpdateSource::ScopedRegistry, BumpKind::Patch));
        assert_eq!(ups[0].changelog_url.as_deref(), Some("https://github.com/Cysharp/UniTask/releases"));

        let ls = "aaa\trefs/tags/1.16.6\nbbb\trefs/tags/1.16.9\nccc\trefs/tags/1.17.0\nddd\trefs/tags/2.0.0\neee\trefs/tags/2.1.0-preview\nfff\trefs/tags/upm/1.99.0\n";
        let tags = parse_ls_remote_tags(ls);
        assert_eq!(tags.len(), 6);
        let g = git_updates(&d[2], &tags);
        assert_eq!(g.iter().map(|u| (u.candidate.as_str(), u.auto)).collect::<Vec<_>>(), [("1.17.0", true), ("2.0.0", false)]);
        assert_eq!(g[0].new_value, "https://github.com/hadashiA/VContainer.git?path=VContainer/Assets/VContainer#1.17.0");
        assert_eq!(g[0].current, "1.16.7");
        assert_eq!(g[0].changelog_url.as_deref(), Some("https://github.com/hadashiA/VContainer/compare/1.16.7...1.17.0"));
        // `v`-prefixed families stay `v`-prefixed
        let vdep = ManifestDep { name: "x".into(), value: "https://github.com/o/r.git#v1.0.0".into(), source: DepSource::Git { ls_remote: "https://github.com/o/r.git".into(), base: "https://github.com/o/r.git".into(), reference: Some("v1.0.0".into()) } };
        let vt = parse_ls_remote_tags("a\trefs/tags/v1.0.1\nb\trefs/tags/1.0.5\n");
        assert_eq!(git_updates(&vdep, &vt)[0].candidate, "v1.0.1");
    }

    #[test]
    fn nuget_packages_config_round_trip() {
        let xml = "<?xml version=\"1.0\" encoding=\"utf-8\"?>\n<packages>\n  <package id=\"Newtonsoft.Json\" version=\"13.0.1\" manuallyInstalled=\"true\" />\n  <package version=\"4.5.0\" id=\"System.Memory\" />\n</packages>\n";
        let e = parse_packages_config(xml);
        assert_eq!(e.iter().map(|x| (x.id.as_str(), x.version.as_str())).collect::<Vec<_>>(), [("Newtonsoft.Json", "13.0.1"), ("System.Memory", "4.5.0")]);
        let ups = nuget_updates(&e[0], NUGET_INDEX).unwrap();
        assert_eq!(ups[0].candidate, "13.0.4");
        assert!(ups[0].auto);
        assert_eq!(ups[0].file, PACKAGES_CONFIG);
        assert_eq!(nuget_index_url("Newtonsoft.Json"), "https://api.nuget.org/v3-flatcontainer/newtonsoft.json/index.json");
        let out = packages_config_set_versions(xml, &[("System.Memory".to_string(), "4.6.3".to_string())].into());
        assert_eq!(out, xml.replace("\"4.5.0\"", "\"4.6.3\""));
        assert!(nuget_updates(&e[0], "{}").is_err());
    }

    #[test]
    fn apply_and_backlog_marker() {
        let d = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(d.path().join("Packages")).unwrap();
        std::fs::create_dir_all(d.path().join("Assets")).unwrap();
        let manifest = "{\n    \"dependencies\": {\n        \"com.unity.inputsystem\": \"1.14.0\",\n        \"com.x\": \"https://github.com/o/r.git#1.0.0\"\n    }\n}\n";
        std::fs::write(d.path().join(MANIFEST), manifest).unwrap();
        std::fs::write(d.path().join(PACKAGES_CONFIG), "<packages><package id=\"A\" version=\"1.0.0\" /></packages>").unwrap();
        let up = |name: &str, cur: &str, cand: &str, value: &str, file: &str| DependencyUpdate {
            id: format!("t:{name}@{cand}"),
            source: UpdateSource::UnityRegistry,
            name: name.into(),
            current: cur.into(),
            candidate: cand.into(),
            new_value: value.into(),
            bump: BumpKind::Minor,
            auto: true,
            changelog_url: None,
            notes: None,
            file: file.into(),
        };
        let ups = vec![
            up("com.unity.inputsystem", "1.14.0", "1.19.0", "1.19.0", MANIFEST),
            up("com.x", "1.0.0", "1.1.0", "https://github.com/o/r.git#1.1.0", MANIFEST),
            up("A", "1.0.0", "1.2.0", "1.2.0", PACKAGES_CONFIG),
        ];
        let changed = apply_updates(d.path(), &ups).unwrap();
        assert_eq!(changed.len(), 3);
        let m = std::fs::read_to_string(d.path().join(MANIFEST)).unwrap();
        assert_eq!(m, manifest.replace("\"1.14.0\"", "\"1.19.0\"").replace("#1.0.0", "#1.1.0"));
        assert!(std::fs::read_to_string(d.path().join(PACKAGES_CONFIG)).unwrap().contains("version=\"1.2.0\""));
        // a package removed meanwhile → refuse instead of silently skipping
        assert!(apply_updates(d.path(), &[up("gone", "1.0.0", "1.1.0", "1.1.0", MANIFEST)]).is_err());

        let p = backlog_prompt("b-123", &ups);
        assert_eq!(backlog_marker(&p), Some("b-123"));
        assert!(p.contains("com.unity.inputsystem 1.14.0 → 1.19.0 (minor, Unity registry)"));
        assert_eq!(backlog_marker("quick: do things"), None);
        assert_eq!(backlog_marker("deps-update: ../../etc"), None, "ids are plain");
        let bp = update_blueprint(&ups);
        assert_eq!(bp.title, "Update 3 packages");
        assert!(bp.tasks[0].detail.contains("do NOT change the versions back"));
        assert!(bp.to_dag().is_ok());
        assert!(check_due(0, 5));
        assert!(!check_due(1_000, 1_000 + 86_400_000));
        assert!(check_due(1_000, 1_000 + 7 * 86_400_000));
    }

    #[test]
    fn pins_and_patch() {
        let pins = studio_pins();
        let g = pins.iter().find(|p| p.id == "gltfpack").unwrap();
        assert_eq!(g.pin, PinKind::ReleaseTag { current: "v1.3".into() });
        assert!(pins.iter().any(|p| p.id == "pixelfx" && matches!(p.pin, PinKind::Commit { .. })));
        let st = pin_status(g, "a\trefs/tags/v1.2\nb\trefs/tags/v1.3\nc\trefs/tags/v1.4\nd\trefs/tags/v2.0-rc1\n");
        assert_eq!(st.latest.as_deref(), Some("v1.4"));
        assert_eq!(st.compare_url.as_deref(), Some("https://github.com/zeux/meshoptimizer/compare/v1.3...v1.4"));
        assert!(pin_status(g, "a\trefs/tags/v1.3\n").latest.is_none());
        let px = pins.iter().find(|p| p.id == "pixelfx").unwrap();
        let head = format!("{}\tHEAD\n", "f".repeat(40));
        let st = pin_status(px, &head);
        assert_eq!(st.latest.as_deref(), Some("f".repeat(40).as_str()));
        assert!(st.note.unwrap().contains("tree hash"));

        let urls = gltfpack_urls("1.4");
        assert_eq!(urls[0], ("windows", "https://github.com/zeux/meshoptimizer/releases/download/v1.4/gltfpack-windows.zip".into(), "gltfpack.exe"));
        let shas: BTreeMap<String, String> = [("windows".to_string(), "A".repeat(64)), ("macos".to_string(), "b".repeat(64))].into();
        let patch = gltfpack_patch("1.4", &shas).unwrap();
        assert!(patch.starts_with("--- a/crates/studio-core/src/capabilities.rs\n+++ b/crates/studio-core/src/capabilities.rs\n@@ -"));
        assert!(patch.contains("+        version: \"1.4\","));
        assert!(patch.contains("+        url: \"https://github.com/zeux/meshoptimizer/releases/download/v1.4/gltfpack-macos.zip\","));
        assert!(patch.contains(&format!("+        sha256: \"{}\",", "a".repeat(64))), "lower-cased");
        assert!(patch.contains("+/// gltfpack v1.4"));
        assert_eq!(patch.lines().filter(|l| l.starts_with('+') && !l.starts_with("+++")).count(), 7);
        assert!(gltfpack_patch("1.4", &BTreeMap::new()).is_err(), "needs verified hashes");
        assert!(gltfpack_patch("1.3", &[("windows".to_string(), "f6e9c09d66af23da3da71b86f0652d2413e81c734e0aecd1cd3d0e6e6e8645c0".to_string()), ("macos".to_string(), "1002fe6a437aa005eca541502c27b8d2b184f91f4ad0c6d282e3614a1e35e75a".to_string())].into()).is_err());
    }

    #[test]
    fn maintenance_settings_round_trip_keep_other_tables() {
        let d = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(d.path().join(".gamedev-agent")).unwrap();
        std::fs::write(d.path().join(crate::capabilities::PROJECT_TOML), "[localization]\nlocales = [\"fr\"]\n").unwrap();
        assert_eq!(MaintenanceSettings::load(d.path()), MaintenanceSettings::default());
        assert!(MaintenanceSettings::default().weekly_check && !MaintenanceSettings::default().auto_queue_safe);
        let s = MaintenanceSettings { weekly_check: false, auto_queue_safe: true };
        s.save(d.path()).unwrap();
        assert_eq!(MaintenanceSettings::load(d.path()), s);
        let toml = std::fs::read_to_string(d.path().join(crate::capabilities::PROJECT_TOML)).unwrap();
        assert!(toml.contains("[maintenance]") && toml.contains("locales"), "{toml}");
    }

    #[test]
    fn unified_diff_hunks() {
        let old = (1..=20).map(|i| format!("l{i}")).collect::<Vec<_>>().join("\n");
        let new = old.replace("l5\n", "L5\n").replace("l18\n", "L18\n");
        let d = unified_diff_same_len("f.txt", &old, &new);
        assert_eq!(d.matches("@@ -").count(), 2);
        assert!(d.contains("@@ -2,7 +2,7 @@\n l2\n l3\n l4\n-l5\n+L5\n"));
        assert_eq!(unified_diff_same_len("f", "a\nb", "a\nb"), "");
    }
}
