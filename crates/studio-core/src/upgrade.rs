//! Unity upgrade assistant — the pure parts: `ProjectVersion.txt` rewrite, manifest version
//! bumps (formatting kept), Editor.log parsing (compile errors / warnings / API Updater /
//! package-resolution and licence errors), the known-obsoletion hint table, the agent task
//! for whatever the API Updater could not fix, and the upgrade report.
//!
//! The flow itself (worktree, headless Editor, agent task, review → merge) lives in
//! `engine::upgrade`. An upgrade runs as a Quick-Edit-style idea, so its changes land on
//! `studio/<idea>/integration` and use the normal Review changes → Apply flow.

use crate::blueprint::{Architecture, BlueprintTask, FeatureBlueprint, ScopeEstimate, TestSpec};
use crate::roles::Role;
use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::ffi::OsString;
use std::path::{Path, PathBuf};

/// `ProjectSettings/ProjectVersion.txt`.
pub const PROJECT_VERSION_FILE: &str = "ProjectSettings/ProjectVersion.txt";
/// Per-worktree Editor override (ignored by git via `/.gamedev-studio/`): every
/// [`crate::unity::UnityBridge`] created for that folder uses this Editor instead of the
/// configured one, so an upgrade's agent compiles with the *target* Editor.
pub const EDITOR_OVERRIDE_FILE: &str = ".gamedev-studio/unity-editor.json";
/// Task id of the single "finish the upgrade" task.
pub const UPGRADE_TASK: &str = "unity-upgrade";
/// Default time budget for the headless Editor run (first import of a big project is slow).
pub const EDITOR_TIMEOUT_MINUTES: u64 = 90;

// ------------------------------------------------------------ Editor versions

/// `6000.7.0f1` → comparable key (year, minor, patch, stage, build). Stage: a < b < f < p < x.
pub fn editor_version_key(v: &str) -> Option<(u32, u32, u32, u8, u32)> {
    let mut it = v.trim().split('.');
    let year: u32 = it.next()?.parse().ok()?;
    let minor: u32 = it.next()?.parse().ok()?;
    let rest = it.next().unwrap_or("0");
    let pos = rest.find(|c: char| c.is_ascii_alphabetic()).unwrap_or(rest.len());
    let patch: u32 = rest[..pos].parse().ok()?;
    let (stage, build) = if pos < rest.len() {
        let stage = match rest.as_bytes()[pos] {
            b'a' => 0,
            b'b' => 1,
            b'f' => 2,
            b'p' => 3,
            _ => 4,
        };
        (stage, rest[pos + 1..].parse().unwrap_or(0))
    } else {
        (2, 0)
    };
    Some((year, minor, patch, stage, build))
}

/// `true` when `to` is a newer Editor than `from`.
pub fn is_newer_editor(from: &str, to: &str) -> bool {
    matches!((editor_version_key(from), editor_version_key(to)), (Some(a), Some(b)) if b > a)
}

/// Major line of an Editor version (`2022.3`, `6000.7`).
pub fn editor_stream(v: &str) -> String {
    v.split('.').take(2).collect::<Vec<_>>().join(".")
}

// ------------------------------------------------------------ ProjectVersion.txt

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProjectVersion {
    pub editor_version: String,
    /// The changeset in `m_EditorVersionWithRevision: <v> (<rev>)`, when present.
    pub revision: Option<String>,
}

pub fn parse_project_version(text: &str) -> Option<ProjectVersion> {
    let mut version = None;
    let mut revision = None;
    for l in text.lines() {
        if let Some(v) = l.strip_prefix("m_EditorVersion:") {
            version = Some(v.trim().to_owned());
        } else if let Some(v) = l.strip_prefix("m_EditorVersionWithRevision:") {
            revision = v.split_once('(').and_then(|(_, r)| r.split_once(')')).map(|(r, _)| r.trim().to_owned()).filter(|r| !r.is_empty());
        }
    }
    version.filter(|v| !v.is_empty()).map(|editor_version| ProjectVersion { editor_version, revision })
}

pub fn read_project_version(root: &Path) -> Option<ProjectVersion> {
    parse_project_version(&std::fs::read_to_string(root.join(PROJECT_VERSION_FILE)).ok()?)
}

/// Point `ProjectVersion.txt` at `version`. With a known `revision` the
/// `m_EditorVersionWithRevision` line is (re)written; without one it is dropped rather than
/// left pointing at the old changeset — the target Editor writes it back when it opens the project.
pub fn rewrite_project_version(text: &str, version: &str, revision: Option<&str>) -> String {
    let nl = if text.contains("\r\n") { "\r\n" } else { "\n" };
    let mut out: Vec<String> = Vec::new();
    let mut wrote_version = false;
    for l in text.lines() {
        if l.starts_with("m_EditorVersion:") {
            out.push(format!("m_EditorVersion: {version}"));
            wrote_version = true;
            if let Some(r) = revision {
                out.push(format!("m_EditorVersionWithRevision: {version} ({r})"));
            }
        } else if l.starts_with("m_EditorVersionWithRevision:") {
            // replaced (or dropped) next to m_EditorVersion
        } else {
            out.push(l.to_owned());
        }
    }
    if !wrote_version {
        out.insert(0, format!("m_EditorVersion: {version}"));
        if let Some(r) = revision {
            out.insert(1, format!("m_EditorVersionWithRevision: {version} ({r})"));
        }
    }
    let mut s = out.join(nl);
    s.push_str(nl);
    s
}

// ------------------------------------------------------------ manifest.json editing

/// One `"name": "value"` entry of a manifest's `dependencies` object, with the byte range of
/// the value's contents (inside the quotes) so it can be replaced without reformatting.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DependencyEntry {
    pub name: String,
    pub value: String,
    pub value_span: std::ops::Range<usize>,
}

/// Parse a JSON string starting at `bytes[i] == '"'`; returns (unescaped, end index after the closing quote).
fn json_string_at(s: &str, i: usize) -> Option<(String, usize)> {
    let b = s.as_bytes();
    if b.get(i) != Some(&b'"') {
        return None;
    }
    let mut j = i + 1;
    let mut esc = false;
    while j < b.len() {
        match b[j] {
            b'\\' if !esc => esc = true,
            b'"' if !esc => {
                let raw = &s[i..=j];
                let v: String = serde_json::from_str(raw).ok()?;
                return Some((v, j + 1));
            }
            _ => esc = false,
        }
        j += 1;
    }
    None
}

fn skip_ws(b: &[u8], mut i: usize) -> usize {
    while i < b.len() && b[i].is_ascii_whitespace() {
        i += 1;
    }
    i
}

/// Byte span of the top-level `"dependencies": { … }` object (from `{` to its `}` inclusive).
fn dependencies_object_span(s: &str) -> Option<(usize, usize)> {
    let b = s.as_bytes();
    let mut depth = 0i32;
    let mut i = 0;
    while i < b.len() {
        match b[i] {
            b'"' => {
                let (key, end) = json_string_at(s, i)?;
                let j = skip_ws(b, end);
                if depth == 1 && key == "dependencies" && b.get(j) == Some(&b':') {
                    let k = skip_ws(b, j + 1);
                    if b.get(k) != Some(&b'{') {
                        return None;
                    }
                    // find the matching brace
                    let mut d = 0i32;
                    let mut m = k;
                    while m < b.len() {
                        match b[m] {
                            b'"' => {
                                let (_, e) = json_string_at(s, m)?;
                                m = e;
                                continue;
                            }
                            b'{' => d += 1,
                            b'}' => {
                                d -= 1;
                                if d == 0 {
                                    return Some((k, m));
                                }
                            }
                            _ => {}
                        }
                        m += 1;
                    }
                    return None;
                }
                i = end;
                continue;
            }
            b'{' | b'[' => depth += 1,
            b'}' | b']' => depth -= 1,
            _ => {}
        }
        i += 1;
    }
    None
}

/// The manifest's dependencies in file order (string values only; others are skipped).
pub fn manifest_dependencies(manifest_json: &str) -> Result<Vec<DependencyEntry>> {
    serde_json::from_str::<serde_json::Value>(manifest_json).context("manifest.json is not valid JSON")?;
    let (open, close) = dependencies_object_span(manifest_json).context("manifest.json has no \"dependencies\" object")?;
    let b = manifest_json.as_bytes();
    let mut out = Vec::new();
    let mut i = open + 1;
    while i < close {
        i = skip_ws(b, i);
        if i >= close {
            break;
        }
        match b[i] {
            b',' => i += 1,
            b'"' => {
                let (name, end) = json_string_at(manifest_json, i).context("bad key in dependencies")?;
                let j = skip_ws(b, end);
                if b.get(j) != Some(&b':') {
                    bail!("expected ':' after \"{name}\" in dependencies");
                }
                let k = skip_ws(b, j + 1);
                if b.get(k) == Some(&b'"') {
                    let (value, vend) = json_string_at(manifest_json, k).context("bad value in dependencies")?;
                    out.push(DependencyEntry { name, value, value_span: k + 1..vend - 1 });
                    i = vend;
                } else {
                    // non-string value: skip to the next top-level ',' of this object
                    let mut m = k;
                    let mut d = 0i32;
                    while m < close {
                        match b[m] {
                            b'"' => {
                                m = json_string_at(manifest_json, m).map(|(_, e)| e).unwrap_or(m + 1);
                                continue;
                            }
                            b'{' | b'[' => d += 1,
                            b'}' | b']' => d -= 1,
                            b',' if d == 0 => break,
                            _ => {}
                        }
                        m += 1;
                    }
                    i = m;
                }
            }
            _ => i += 1,
        }
    }
    Ok(out)
}

/// JSON-escape the inside of a string literal.
fn json_inner(v: &str) -> String {
    let q = serde_json::to_string(v).unwrap_or_else(|_| format!("\"{v}\""));
    q[1..q.len() - 1].to_owned()
}

/// Set dependency values (`name → new value`) in place, keeping indentation, key order and
/// everything else byte-for-byte. Names that are not in the manifest are ignored (use
/// `toolchain_manager::manifest_add_dependencies` to add). Returns the edited text.
pub fn manifest_set_versions(manifest_json: &str, set: &BTreeMap<String, String>) -> Result<String> {
    let entries = manifest_dependencies(manifest_json)?;
    let mut out = manifest_json.to_owned();
    // replace from the back so earlier spans stay valid
    for e in entries.iter().rev() {
        if let Some(v) = set.get(&e.name) {
            if v != &e.value {
                out.replace_range(e.value_span.clone(), &json_inner(v));
            }
        }
    }
    serde_json::from_str::<serde_json::Value>(&out).context("edited manifest.json is not valid JSON")?;
    Ok(out)
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PackageChange {
    pub name: String,
    pub from: String,
    pub to: String,
    /// Why: "bundled with Unity 6000.7.0f1", "dependency update", …
    pub why: String,
}

/// Registry dependencies the target Editor ships a *newer* version of (its built-in /
/// offline packages — the versions that Editor resolves and supports). Git, `file:` and
/// non-semver values are left alone; never downgrades.
pub fn bundled_bumps(deps: &[DependencyEntry], bundled: &BTreeMap<String, String>, target_editor: &str) -> Vec<PackageChange> {
    deps.iter()
        .filter(|d| !d.name.starts_with("com.unity.modules."))
        .filter_map(|d| {
            let to = bundled.get(&d.name)?;
            let cur = crate::deps_update::SemVer::parse(&d.value)?;
            let new = crate::deps_update::SemVer::parse(to)?;
            (new > cur).then(|| PackageChange { name: d.name.clone(), from: d.value.clone(), to: to.clone(), why: format!("bundled with Unity {target_editor}") })
        })
        .collect()
}

// ------------------------------------------------------------ Editor.log

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, PartialOrd, Ord, Hash)]
#[serde(rename_all = "camelCase")]
pub struct CompileMessage {
    pub file: String,
    pub line: u32,
    pub col: u32,
    pub code: String,
    pub message: String,
}

impl CompileMessage {
    pub fn short(&self) -> String {
        format!("{}({},{}): {} {}", self.file, self.line, self.col, self.code, self.message)
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EditorLogSummary {
    pub errors: Vec<CompileMessage>,
    /// CS0618/CS0612 — obsolete APIs that still compile (they tend to become errors next).
    pub obsolete_warnings: Vec<CompileMessage>,
    pub warning_count: usize,
    /// Lines mentioning the API / Script Updater.
    pub api_updater: Vec<String>,
    /// Package Manager resolution errors (the indented block after the header).
    pub package_errors: Vec<String>,
    pub license_error: Option<String>,
    /// "Scripts have compiler errors." / "Aborting batchmode due to failure".
    pub aborted: bool,
}

impl EditorLogSummary {
    pub fn blocking(&self) -> bool {
        !self.errors.is_empty() || !self.package_errors.is_empty() || self.license_error.is_some()
    }
}

/// `Assets/Foo.cs(12,5): error CS0619: 'X' is obsolete: '…'` (Unity's compiler output format).
fn parse_compile_line(l: &str) -> Option<(bool, CompileMessage)> {
    let l = l.trim();
    let open = l.find(".cs(")? + 3;
    let close = open + l[open..].find(')')?;
    let file = l[..open].trim().to_owned();
    let (line, col) = l[open + 1..close].split_once(',')?;
    let rest = l[close + 1..].trim_start().strip_prefix(':')?.trim_start();
    let (is_err, rest) = match rest.strip_prefix("error ") {
        Some(r) => (true, r),
        None => (false, rest.strip_prefix("warning ")?),
    };
    let (code, msg) = rest.split_once(':')?;
    let code = code.trim();
    if !code.starts_with("CS") && !code.starts_with("UNT") && !code.starts_with("IL") {
        return None;
    }
    Some((
        is_err,
        CompileMessage { file: file.replace('\\', "/"), line: line.trim().parse().ok()?, col: col.trim().parse().ok()?, code: code.to_owned(), message: msg.trim().to_owned() },
    ))
}

pub fn parse_editor_log(text: &str) -> EditorLogSummary {
    let mut s = EditorLogSummary::default();
    // Unity prints each message more than once; keep the first occurrence, in log order.
    let mut seen = std::collections::HashSet::new();
    let mut errors = Vec::new();
    let mut obsolete = Vec::new();
    let mut warnings = 0usize;
    let mut in_pkg_block = false;
    for raw in text.lines() {
        let l = raw.trim_end();
        if in_pkg_block {
            if l.starts_with(' ') || l.starts_with('\t') {
                if s.package_errors.len() < 30 && !l.trim().is_empty() {
                    s.package_errors.push(l.trim().to_owned());
                }
                continue;
            }
            in_pkg_block = false;
        }
        if l.contains("An error occurred while resolving packages") {
            in_pkg_block = true;
            if s.package_errors.is_empty() {
                s.package_errors.push(l.trim().to_owned());
            }
            continue;
        }
        if let Some((is_err, m)) = parse_compile_line(l) {
            if seen.insert((is_err, m.clone())) {
                if is_err {
                    errors.push(m);
                } else {
                    warnings += 1;
                    if matches!(m.code.as_str(), "CS0618" | "CS0612") {
                        obsolete.push(m);
                    }
                }
            }
            continue;
        }
        let low = l.to_ascii_lowercase();
        let updater = low.contains("api updater") || low.contains("apiupdater") || low.contains("scriptupdater") || low.contains("script updater");
        if updater && s.api_updater.len() < 40 && !s.api_updater.iter().any(|x| x == l.trim()) {
            s.api_updater.push(l.trim().to_owned());
        }
        if s.license_error.is_none() && (low.contains("no valid unity editor license") || (low.contains("licens") && low.contains("error"))) {
            s.license_error = Some(l.trim().chars().take(300).collect());
        }
        if l.contains("Scripts have compiler errors") || l.contains("Aborting batchmode due to failure") {
            s.aborted = true;
        }
    }
    s.errors = errors;
    s.obsolete_warnings = obsolete;
    s.warning_count = warnings;
    s
}

// ------------------------------------------------------------ known obsoletions

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ObsoletionHint {
    /// Substring matched against the compiler message.
    pub pattern: &'static str,
    pub since: &'static str,
    pub fix: &'static str,
}

/// Upgrade notes for APIs that commonly break between 2022.3 and Unity 6.x (checked against
/// the Unity 6000.7 scripting reference where the replacement is named).
pub const KNOWN_OBSOLETIONS: &[ObsoletionHint] = &[
    ObsoletionHint { pattern: "GetInstanceID", since: "6000.7 (error)", fix: "Object.GetInstanceID() is an obsolete error: use GetEntityId() (EntityId) where an id is needed, or keep a direct object reference / your own stable id; never persist instance ids." },
    ObsoletionHint { pattern: "ImportPackage", since: "6000.7 (error)", fix: "AssetDatabase.ImportPackage is obsolete: call UnityEditor.AssetPackage.Package.Import(path, interactive) under `#if UNITY_6000_7_OR_NEWER`." },
    ObsoletionHint { pattern: "FindObjectsOfType", since: "2023.1", fix: "Object.FindObjectsOfType<T>() → Object.FindObjectsByType<T>(FindObjectsSortMode.None) (add FindObjectsInactive.Include if inactive objects were wanted)." },
    ObsoletionHint { pattern: "FindObjectOfType", since: "2023.1", fix: "Object.FindObjectOfType<T>() → Object.FindFirstObjectByType<T>() (same order) or FindAnyObjectByType<T>() (faster, any match)." },
    ObsoletionHint { pattern: "BakedEmissive", since: "6000.0", fix: "MaterialGlobalIlluminationFlags.BakedEmissive was renamed to BakedEmission." },
    ObsoletionHint { pattern: "velocity", since: "6000.0", fix: "Rigidbody.velocity → Rigidbody.linearVelocity (and drag → linearDamping, angularDrag → angularDamping)." },
    ObsoletionHint { pattern: "drag", since: "6000.0", fix: "Rigidbody.drag → linearDamping, angularDrag → angularDamping." },
    ObsoletionHint { pattern: "ScriptableRenderPass.Execute", since: "URP 17 (Unity 6)", fix: "URP 17 uses the Render Graph: implement RecordRenderGraph(…) in the pass (Execute/Configure only run in Compatibility Mode)." },
    ObsoletionHint { pattern: "BuildTargetGroup", since: "2021.2", fix: "PlayerSettings APIs that take BuildTargetGroup are obsolete: use the NamedBuildTarget overloads (NamedBuildTarget.FromBuildTargetGroup(group))." },
    ObsoletionHint { pattern: "TMPro", since: "6000.0", fix: "TextMesh Pro now ships inside com.unity.ugui 2.x: remove com.unity.textmeshpro from the manifest if it still resolves separately; the TMPro namespace is unchanged." },
    ObsoletionHint { pattern: "WWW", since: "2018.3", fix: "WWW was removed: use UnityEngine.Networking.UnityWebRequest." },
];

/// Hints whose pattern appears in at least one message (each hint once, table order).
pub fn hints_for(messages: &[CompileMessage]) -> Vec<&'static ObsoletionHint> {
    KNOWN_OBSOLETIONS.iter().filter(|h| messages.iter().any(|m| m.message.contains(h.pattern))).collect()
}

// ------------------------------------------------------------ headless Editor

/// Arguments for the one-off headless open that runs the API Updater and the Editor's own
/// project migrations (`-accept-apiupdate` makes batch mode apply API Updater changes).
pub fn editor_open_args(project: &Path, log: &Path) -> Vec<OsString> {
    vec![
        "-batchmode".into(),
        "-nographics".into(),
        "-quit".into(),
        "-accept-apiupdate".into(),
        "-projectPath".into(),
        project.as_os_str().to_owned(),
        "-logFile".into(),
        log.as_os_str().to_owned(),
    ]
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EditorOverride {
    pub editor_path: PathBuf,
    pub version: String,
}

pub fn write_editor_override(dir: &Path, editor_path: &Path, version: &str) -> Result<()> {
    let p = dir.join(EDITOR_OVERRIDE_FILE);
    std::fs::create_dir_all(p.parent().unwrap())?;
    std::fs::write(&p, serde_json::to_string_pretty(&EditorOverride { editor_path: editor_path.to_owned(), version: version.to_owned() })?)?;
    Ok(())
}

/// The Editor pinned for this folder by an upgrade, if the file exists and names a real file.
pub fn editor_override(dir: &Path) -> Option<PathBuf> {
    let s = std::fs::read_to_string(dir.join(EDITOR_OVERRIDE_FILE)).ok()?;
    let o: EditorOverride = serde_json::from_str(&s).ok()?;
    o.editor_path.is_file().then_some(o.editor_path)
}

// ------------------------------------------------------------ file classification

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EditorChanges {
    /// C# files the API Updater rewrote.
    pub scripts: Vec<String>,
    /// ProjectSettings/*.asset migrations (and ProjectVersion.txt).
    pub settings: Vec<String>,
    /// manifest.json / packages-lock.json.
    pub packages: Vec<String>,
    /// Assets the Editor re-serialized (scenes, prefabs, materials, .meta…).
    pub assets: Vec<String>,
}

impl EditorChanges {
    pub fn total(&self) -> usize {
        self.scripts.len() + self.settings.len() + self.packages.len() + self.assets.len()
    }
}

/// Sort `git status --porcelain` paths into what the Editor touched.
pub fn classify_editor_changes(porcelain: &str) -> EditorChanges {
    let mut c = EditorChanges::default();
    for l in porcelain.lines() {
        if l.len() < 4 {
            continue;
        }
        let path = l[3..].rsplit(" -> ").next().unwrap_or("").trim().trim_matches('"').to_owned();
        if path.is_empty() {
            continue;
        }
        let low = path.to_ascii_lowercase();
        if low.ends_with(".cs") {
            c.scripts.push(path);
        } else if low.starts_with("projectsettings/") {
            c.settings.push(path);
        } else if low.starts_with("packages/") {
            c.packages.push(path);
        } else {
            c.assets.push(path);
        }
    }
    c
}

// ------------------------------------------------------------ agent task

/// `true` for paths the Unity Systems agent may edit (others need a human).
pub fn agent_can_fix(path: &str) -> bool {
    let g = crate::guard::WriteGuard::new(Role::UnitySystems, None);
    matches!(g.check_rel(path), crate::guard::Verdict::Allowed)
}

/// The one task that finishes an upgrade: fix what the API Updater left, compile, run tests,
/// and report in a fixed format ([`parse_agent_summary`]).
pub fn upgrade_blueprint(from: &str, to: &str, log: &EditorLogSummary, changes: &EditorChanges, packages: &[PackageChange]) -> FeatureBlueprint {
    let mut detail = format!(
        "UNITY UPGRADE {from} → {to}. The studio already: rewrote ProjectVersion.txt, bumped packages to the versions Unity {to} ships, \
         and opened the project headless with Unity {to} and -accept-apiupdate (API Updater edits are committed). Your Unity tools use Unity {to} in this worktree.\n\n"
    );
    if !packages.is_empty() {
        detail.push_str("PACKAGES CHANGED:\n");
        for p in packages {
            detail.push_str(&format!("- {} {} → {}\n", p.name, p.from, p.to));
        }
        detail.push('\n');
    }
    if !changes.scripts.is_empty() {
        detail.push_str(&format!("API UPDATER rewrote {} script(s): {}\n\n", changes.scripts.len(), changes.scripts.iter().take(15).cloned().collect::<Vec<_>>().join(", ")));
    }
    if log.errors.is_empty() {
        detail.push_str("The headless open reported NO compile errors. Confirm with unity_compile.\n\n");
    } else {
        detail.push_str(&format!("REMAINING COMPILE ERRORS ({}):\n", log.errors.len()));
        for e in log.errors.iter().take(40) {
            let note = if agent_can_fix(&e.file) { "" } else { "  [outside your write area — list it under MANUAL FIXES NEEDED]" };
            detail.push_str(&format!("- {}{note}\n", e.short()));
        }
        if log.errors.len() > 40 {
            detail.push_str(&format!("- … and {} more (unity_compile lists them all)\n", log.errors.len() - 40));
        }
        detail.push('\n');
    }
    let mut all = log.errors.clone();
    all.extend(log.obsolete_warnings.iter().cloned());
    let hints = hints_for(&all);
    if !hints.is_empty() {
        detail.push_str("UPGRADE HINTS:\n");
        for h in hints {
            detail.push_str(&format!("- [{}] {}\n", h.since, h.fix));
        }
        detail.push('\n');
    }
    if !log.obsolete_warnings.is_empty() {
        detail.push_str(&format!(
            "{} obsolete-API warning(s) (CS0618) still compile; fix the ones in your area if the replacement is a one-liner, otherwise list them.\n\n",
            log.obsolete_warnings.len()
        ));
    }
    detail.push_str(
        "STEPS:\n\
         1. Fix the compile errors with the smallest change that keeps behaviour (no refactors). Use #if UNITY_6000_x_OR_NEWER only for code that must still build on the old Editor (normally it does not).\n\
         2. Call unity_compile until it reports 0 errors.\n\
         3. Run unity_run_tests for EditMode, then PlayMode.\n\
         4. Finish with EXACTLY these lines (they become the upgrade report):\n\
         COMPILE: <n> errors\n\
         TESTS EditMode: <passed> passed, <failed> failed\n\
         TESTS PlayMode: <passed> passed, <failed> failed\n\
         MANUAL FIXES NEEDED:\n\
         - <file>: <what and why> (or `- none`)\n\
         NOTES: <one line>\n\
         If the project cannot compile with Unity ",
    );
    detail.push_str(to);
    detail.push_str(" for a reason you cannot fix here (package not available, license), reply `STATUS: BLOCKED` with the reason.");
    FeatureBlueprint {
        title: format!("Upgrade Unity {from} → {to}"),
        summary: format!("Upgrade the project from Unity {from} to {to}: API Updater, package versions, compile fixes, tests."),
        activated_agents: vec![Role::UnitySystems],
        architecture: Architecture { modules: vec![], event_channels: vec![], save_data_impact: "none expected (Editor re-serialization only)".into(), integration_points: vec![] },
        assets: vec![],
        test_plan: vec![
            TestSpec { name: "EditMode tests".into(), kind: "edit-mode".into(), asserts: "all pass".into() },
            TestSpec { name: "PlayMode tests".into(), kind: "play-mode".into(), asserts: "all pass".into() },
        ],
        tasks: vec![BlueprintTask { contract: Default::default(),
            id: UPGRADE_TASK.into(),
            role: Role::UnitySystems,
            title: format!("Finish the Unity {to} upgrade"),
            detail,
            deps: vec![],
            produces_assets: vec![],
            consumes_assets: vec![],
            persona: None,
        }],
        risks: vec!["Editor re-serializes many assets on first open".into()],
        scope: ScopeEstimate { scripts: log.errors.iter().map(|e| &e.file).collect::<BTreeSet<_>>().len() as u32, models: 0, animations: 0, ui_screens: 0, sfx: 0 },
        critique: vec![],
        constraints: vec![format!("Unity upgrade to {to}: compile-clean, tests run, minimal changes")],
        gdd_sections: vec![],
        alternatives: vec![],
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TestCounts {
    pub passed: u32,
    pub failed: u32,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentOutcome {
    pub compile_errors: Option<u32>,
    pub edit_mode: Option<TestCounts>,
    pub play_mode: Option<TestCounts>,
    pub manual_fixes: Vec<String>,
    pub notes: Option<String>,
    pub blocked: Option<String>,
}

fn parse_counts(s: &str) -> Option<TestCounts> {
    let nums: Vec<u32> = s.split(|c: char| !c.is_ascii_digit()).filter(|t| !t.is_empty()).filter_map(|t| t.parse().ok()).collect();
    match nums.as_slice() {
        [p, f, ..] => Some(TestCounts { passed: *p, failed: *f }),
        _ => None,
    }
}

/// Read the fixed-format lines the upgrade task ends with (tolerant of markdown bullets/bold).
pub fn parse_agent_summary(summary: &str) -> AgentOutcome {
    let mut o = AgentOutcome::default();
    let mut in_manual = false;
    for raw in summary.lines() {
        let base = raw.trim().replace("**", "");
        let bullet = base.starts_with('-');
        let l = base.trim_start_matches(['*', '#', '>', '-', ' ']).trim().to_owned();
        let up = l.to_ascii_uppercase();
        if let Some(r) = up.strip_prefix("STATUS: BLOCKED") {
            let _ = r;
            o.blocked = Some(l["STATUS: BLOCKED".len()..].trim_start_matches([':', ' ', '—', '-']).trim().to_owned());
            in_manual = false;
        } else if let Some(r) = up.strip_prefix("COMPILE:") {
            o.compile_errors = r.split(|c: char| !c.is_ascii_digit()).find(|t| !t.is_empty()).and_then(|t| t.parse().ok());
            in_manual = false;
        } else if up.starts_with("TESTS EDITMODE:") {
            o.edit_mode = parse_counts(&l["TESTS EditMode:".len()..]);
            in_manual = false;
        } else if up.starts_with("TESTS PLAYMODE:") {
            o.play_mode = parse_counts(&l["TESTS PlayMode:".len()..]);
            in_manual = false;
        } else if up.starts_with("MANUAL FIXES NEEDED") {
            in_manual = true;
        } else if let Some(r) = up.strip_prefix("NOTES:") {
            let _ = r;
            o.notes = Some(l["NOTES:".len()..].trim().to_owned()).filter(|n| !n.is_empty());
            in_manual = false;
        } else if in_manual {
            if bullet {
                if !l.is_empty() && !l.eq_ignore_ascii_case("none") {
                    o.manual_fixes.push(l.clone());
                }
            } else if !l.is_empty() {
                in_manual = false;
            }
        }
    }
    o
}

// ------------------------------------------------------------ report

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UpgradeReport {
    pub idea: String,
    pub from: String,
    pub to: String,
    pub started_ms: i64,
    pub finished_ms: Option<i64>,
    /// "preparing", "editor", "agent", "ready", "failed".
    pub stage: String,
    pub packages: Vec<PackageChange>,
    pub editor_changes: EditorChanges,
    pub editor_exit: Option<i32>,
    pub editor_log: Option<PathBuf>,
    pub log: EditorLogSummary,
    pub agent: AgentOutcome,
    pub error: Option<String>,
}

impl UpgradeReport {
    pub fn headline(&self) -> String {
        match self.stage.as_str() {
            "ready" => {
                let tests = |t: &Option<TestCounts>| t.as_ref().map(|t| if t.failed == 0 { format!("{} ✓", t.passed) } else { format!("{} failed", t.failed) }).unwrap_or_else(|| "not run".into());
                format!(
                    "Unity {} → {} ready: {} compile error(s), EditMode {}, PlayMode {}",
                    self.from,
                    self.to,
                    self.agent.compile_errors.map(|n| n.to_string()).unwrap_or_else(|| "?".into()),
                    tests(&self.agent.edit_mode),
                    tests(&self.agent.play_mode)
                )
            }
            "failed" => format!("Unity {} → {} failed: {}", self.from, self.to, self.error.clone().unwrap_or_default()),
            s => format!("Unity {} → {}: {s}…", self.from, self.to),
        }
    }

    pub fn render_markdown(&self) -> String {
        let mut s = format!("# Unity upgrade {} → {}\n\n", self.from, self.to);
        s.push_str(&format!("- Feature: `{}` (branch `{}`)\n- Status: {}\n", self.idea, crate::worktree::integration_branch(&self.idea), self.stage));
        if let Some(e) = &self.error {
            s.push_str(&format!("- Error: {e}\n"));
        }
        if let Some(c) = self.editor_exit {
            s.push_str(&format!("- Headless Editor exit code: {c}\n"));
        }
        if let Some(p) = &self.editor_log {
            s.push_str(&format!("- Editor log: `{}`\n", p.display()));
        }
        s.push_str("\n## Packages\n\n");
        if self.packages.is_empty() {
            s.push_str("No manifest changes were needed.\n");
        } else {
            s.push_str("| Package | From | To | Why |\n|---|---|---|---|\n");
            for p in &self.packages {
                s.push_str(&format!("| `{}` | {} | {} | {} |\n", p.name, p.from, p.to, p.why));
            }
        }
        s.push_str("\n## Editor / API Updater changes\n\n");
        let list = |title: &str, v: &[String], s: &mut String| {
            if !v.is_empty() {
                s.push_str(&format!("**{title}** ({}):\n", v.len()));
                for p in v.iter().take(50) {
                    s.push_str(&format!("- `{p}`\n"));
                }
                if v.len() > 50 {
                    s.push_str(&format!("- … {} more\n", v.len() - 50));
                }
                s.push('\n');
            }
        };
        if self.editor_changes.total() == 0 {
            s.push_str("The Editor changed no tracked files.\n\n");
        }
        list("Scripts rewritten by the API Updater", &self.editor_changes.scripts, &mut s);
        list("Project settings migrated", &self.editor_changes.settings, &mut s);
        list("Package files", &self.editor_changes.packages, &mut s);
        list("Assets re-serialized", &self.editor_changes.assets, &mut s);
        if !self.log.api_updater.is_empty() {
            s.push_str("API Updater log lines:\n\n```\n");
            for l in self.log.api_updater.iter().take(15) {
                s.push_str(l);
                s.push('\n');
            }
            s.push_str("```\n\n");
        }
        s.push_str("## Compile after the headless open\n\n");
        if self.log.errors.is_empty() {
            s.push_str("No compile errors.\n");
        } else {
            s.push_str(&format!("{} error(s) handed to the Unity Systems agent:\n\n", self.log.errors.len()));
            for e in self.log.errors.iter().take(30) {
                s.push_str(&format!("- `{}`\n", e.short()));
            }
        }
        if !self.log.package_errors.is_empty() {
            s.push_str("\nPackage Manager errors:\n\n```\n");
            for l in &self.log.package_errors {
                s.push_str(l);
                s.push('\n');
            }
            s.push_str("```\n");
        }
        if let Some(l) = &self.log.license_error {
            s.push_str(&format!("\nLicence: {l}\n"));
        }
        s.push_str("\n## Fixes and tests (agent)\n\n");
        let a = &self.agent;
        if let Some(b) = &a.blocked {
            s.push_str(&format!("**Blocked:** {b}\n\n"));
        }
        s.push_str(&format!("- Compile errors left: {}\n", a.compile_errors.map(|n| n.to_string()).unwrap_or_else(|| "not reported".into())));
        let t = |name: &str, c: &Option<TestCounts>| match c {
            Some(c) => format!("- {name}: {} passed, {} failed\n", c.passed, c.failed),
            None => format!("- {name}: not reported\n"),
        };
        s.push_str(&t("EditMode tests", &a.edit_mode));
        s.push_str(&t("PlayMode tests", &a.play_mode));
        if !a.manual_fixes.is_empty() {
            s.push_str("\n**Manual fixes needed:**\n\n");
            for m in &a.manual_fixes {
                s.push_str(&format!("- {m}\n"));
            }
        }
        if let Some(n) = &a.notes {
            s.push_str(&format!("\nNotes: {n}\n"));
        }
        s.push_str("\n## Warnings\n\n");
        s.push_str(&format!("- {} compiler warning(s) in the headless open, {} of them obsolete-API (CS0618/CS0612)\n", self.log.warning_count, self.log.obsolete_warnings.len()));
        let mut all = self.log.errors.clone();
        all.extend(self.log.obsolete_warnings.iter().cloned());
        for h in hints_for(&all) {
            s.push_str(&format!("- [{}] {}\n", h.since, h.fix));
        }
        s.push_str("\nNext: Review changes, then Apply to merge into your project and reopen it with Unity ");
        s.push_str(&self.to);
        s.push_str(" (the studio picks that Editor automatically).\n");
        s
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const LOG: &str = include_str!("../tests/fixtures/upgrade/Editor-upgrade.log");

    #[test]
    fn editor_versions_compare() {
        assert!(is_newer_editor("2022.3.62f3", "6000.7.0f1"));
        assert!(is_newer_editor("6000.3.30f1", "6000.3.31f1"));
        assert!(is_newer_editor("6000.3.0b4", "6000.3.0f1"));
        assert!(!is_newer_editor("6000.7.0f1", "6000.3.30f1"));
        assert!(!is_newer_editor("6000.7.0f1", "6000.7.0f1"));
        assert_eq!(editor_stream("6000.7.0f1"), "6000.7");
        assert_eq!(editor_version_key("bogus"), None);
    }

    #[test]
    fn project_version_rewrite_keeps_other_lines_and_line_endings() {
        let old = "m_EditorVersion: 2022.3.62f3\nm_EditorVersionWithRevision: 2022.3.62f3 (96770f904ca7)\n";
        let pv = parse_project_version(old).unwrap();
        assert_eq!(pv, ProjectVersion { editor_version: "2022.3.62f3".into(), revision: Some("96770f904ca7".into()) });

        let with_rev = rewrite_project_version(old, "6000.7.0f1", Some("abc123def456"));
        assert_eq!(with_rev, "m_EditorVersion: 6000.7.0f1\nm_EditorVersionWithRevision: 6000.7.0f1 (abc123def456)\n");
        assert_eq!(parse_project_version(&with_rev).unwrap().revision.as_deref(), Some("abc123def456"));

        // unknown revision: the stale changeset line is dropped (the Editor rewrites it on open)
        let no_rev = rewrite_project_version(old, "6000.7.0f1", None);
        assert_eq!(no_rev, "m_EditorVersion: 6000.7.0f1\n");

        let crlf = rewrite_project_version("m_EditorVersion: 2022.3.1f1\r\nm_Other: x\r\n", "6000.0.1f1", None);
        assert_eq!(crlf, "m_EditorVersion: 6000.0.1f1\r\nm_Other: x\r\n");
        assert_eq!(rewrite_project_version("", "6000.0.1f1", None), "m_EditorVersion: 6000.0.1f1\n");
    }

    const MANIFEST: &str = "{\n  \"dependencies\": {\n    \"com.unity.inputsystem\": \"1.19.0\",\n    \"com.unity.render-pipelines.universal\": \"14.0.12\",\n    \"com.cysharp.unitask\": \"https://github.com/Cysharp/UniTask.git?path=src/UniTask/Assets/Plugins/UniTask#2.5.10\",\n    \"com.unity.test-framework\": \"1.1.33\",\n    \"com.unity.modules.audio\": \"1.0.0\"\n  },\n  \"scopedRegistries\": [\n    { \"name\": \"x\", \"url\": \"https://package.openupm.com\", \"scopes\": [\"com.x\"], \"dependencies\": \"not this one\" }\n  ]\n}\n";

    #[test]
    fn manifest_entries_and_in_place_edit() {
        let deps = manifest_dependencies(MANIFEST).unwrap();
        let names: Vec<&str> = deps.iter().map(|d| d.name.as_str()).collect();
        assert_eq!(names, ["com.unity.inputsystem", "com.unity.render-pipelines.universal", "com.cysharp.unitask", "com.unity.test-framework", "com.unity.modules.audio"]);
        assert_eq!(&MANIFEST[deps[0].value_span.clone()], "1.19.0");

        let set: BTreeMap<String, String> =
            [("com.unity.inputsystem".to_string(), "1.20.2".to_string()), ("com.unity.test-framework".into(), "1.9.0".into()), ("not.in.manifest".into(), "9.9.9".into())].into();
        let out = manifest_set_versions(MANIFEST, &set).unwrap();
        // only the two values changed; formatting, order and the scopedRegistries block are byte-identical
        assert_eq!(out, MANIFEST.replace("\"1.19.0\"", "\"1.20.2\"").replace("\"1.1.33\"", "\"1.9.0\""));
        // no-op when nothing changes
        assert_eq!(manifest_set_versions(MANIFEST, &BTreeMap::new()).unwrap(), MANIFEST);
        assert!(manifest_dependencies("{\"x\": 1}").is_err());
        assert!(manifest_dependencies("not json").is_err());
    }

    #[test]
    fn manifest_edit_handles_escapes_and_non_string_values() {
        let m = "{\"dependencies\":{\"a.b\":\"file:../x \\\"q\\\"\",\"weird\":{\"k\":[1,2]},\"c.d\":\"1.0.0\"},\"testables\":[\"a.b\"]}";
        let deps = manifest_dependencies(m).unwrap();
        assert_eq!(deps.iter().map(|d| (d.name.as_str(), d.value.as_str())).collect::<Vec<_>>(), [("a.b", "file:../x \"q\""), ("c.d", "1.0.0")]);
        let out = manifest_set_versions(m, &[("c.d".to_string(), "1.1.0".to_string())].into()).unwrap();
        assert_eq!(out, m.replace("\"1.0.0\"", "\"1.1.0\""));
    }

    #[test]
    fn bundled_bumps_only_upgrade_registry_semver_entries() {
        let deps = manifest_dependencies(MANIFEST).unwrap();
        let bundled: BTreeMap<String, String> = [
            ("com.unity.inputsystem", "1.20.2"),
            ("com.unity.render-pipelines.universal", "17.7.0"),
            ("com.unity.test-framework", "1.1.33"), // same → no change
            ("com.cysharp.unitask", "9.9.9"),        // git URL → never touched
            ("com.unity.modules.audio", "2.0.0"),    // modules are the Editor's own
        ]
        .into_iter()
        .map(|(a, b)| (a.to_string(), b.to_string()))
        .collect();
        let bumps = bundled_bumps(&deps, &bundled, "6000.7.0f1");
        assert_eq!(bumps.iter().map(|b| (b.name.as_str(), b.from.as_str(), b.to.as_str())).collect::<Vec<_>>(), [
            ("com.unity.inputsystem", "1.19.0", "1.20.2"),
            ("com.unity.render-pipelines.universal", "14.0.12", "17.7.0")
        ]);
        assert!(bumps[0].why.contains("6000.7.0f1"));
        // never downgrades
        let older: BTreeMap<String, String> = [("com.unity.inputsystem".to_string(), "1.8.0".to_string())].into();
        assert!(bundled_bumps(&deps, &older, "x").is_empty());
    }

    #[test]
    fn editor_log_fixture() {
        let s = parse_editor_log(LOG);
        // duplicates (Unity prints errors twice) collapse; warnings are separate
        assert_eq!(s.errors.len(), 3, "{:#?}", s.errors);
        assert_eq!(s.errors[0].file, "Assets/_Project/Scripts/Enemies/Spawner.cs");
        assert_eq!((s.errors[0].line, s.errors[0].col), (31, 27));
        assert_eq!(s.errors[0].code, "CS0619");
        assert!(s.errors.iter().any(|e| e.file.starts_with("Assets/Plugins/") && e.code == "CS0246"));
        assert_eq!(s.obsolete_warnings.len(), 1);
        assert_eq!(s.warning_count, 2);
        assert!(s.aborted);
        assert!(s.api_updater.iter().any(|l| l.contains("API Updater")), "{:?}", s.api_updater);
        assert_eq!(s.package_errors.len(), 3, "{:?}", s.package_errors);
        assert!(s.package_errors[2].contains("com.example.missing"));
        assert!(s.license_error.is_none());
        assert!(s.blocking());

        let lic = parse_editor_log("[Licensing::Client] Error: No valid Unity Editor license found. Please activate your license.\n");
        assert!(lic.license_error.unwrap().contains("No valid"));
        assert!(!parse_editor_log("Refresh completed in 0.1 seconds.\nExiting batchmode successfully now!\n").blocking());
    }

    #[test]
    fn hints_and_agent_task() {
        let s = parse_editor_log(LOG);
        let hints = hints_for(&s.errors);
        assert!(hints.iter().any(|h| h.pattern == "GetInstanceID"));
        assert!(hints.iter().any(|h| h.pattern == "FindObjectsOfType"));
        let changes = classify_editor_changes(" M Assets/_Project/Scripts/Player.cs\n M ProjectSettings/ProjectVersion.txt\n?? Packages/packages-lock.json\nR  Assets/a.prefab -> Assets/b.prefab\n M Assets/Scenes/Main.unity\n");
        assert_eq!(changes.scripts, ["Assets/_Project/Scripts/Player.cs"]);
        assert_eq!(changes.settings, ["ProjectSettings/ProjectVersion.txt"]);
        assert_eq!(changes.packages, ["Packages/packages-lock.json"]);
        assert_eq!(changes.assets, ["Assets/b.prefab", "Assets/Scenes/Main.unity"]);
        assert_eq!(changes.total(), 5);

        let pk = vec![PackageChange { name: "com.unity.inputsystem".into(), from: "1.19.0".into(), to: "1.20.2".into(), why: "bundled".into() }];
        let bp = upgrade_blueprint("2022.3.62f3", "6000.7.0f1", &s, &changes, &pk);
        assert_eq!(bp.tasks.len(), 1);
        assert_eq!(bp.tasks[0].role, Role::UnitySystems);
        let d = &bp.tasks[0].detail;
        assert!(d.contains("REMAINING COMPILE ERRORS (3)"));
        assert!(d.contains("Spawner.cs(31,27): CS0619"));
        // third-party code is outside the agent's write area → flagged for a human
        assert!(d.lines().any(|l| l.contains("Assets/Plugins/") && l.contains("outside your write area")));
        assert!(d.contains("com.unity.inputsystem 1.19.0 → 1.20.2"));
        assert!(d.contains("GetEntityId"));
        assert!(d.contains("TESTS PlayMode:"));
        assert!(bp.to_dag().is_ok());
    }

    #[test]
    fn agent_summary_lines() {
        let o = parse_agent_summary(
            "Fixed 3 files.\n\n**COMPILE:** 0 errors\n- TESTS EditMode: 41 passed, 0 failed\nTESTS PlayMode: 7 passed, 1 failed\nMANUAL FIXES NEEDED:\n- Assets/Plugins/Old/Net.cs: uses WWW; vendor update needed\n- none\nNOTES: Rigidbody.velocity renamed in 2 scripts\n",
        );
        assert_eq!(o.compile_errors, Some(0));
        assert_eq!(o.edit_mode, Some(TestCounts { passed: 41, failed: 0 }));
        assert_eq!(o.play_mode, Some(TestCounts { passed: 7, failed: 1 }));
        assert_eq!(o.manual_fixes, ["Assets/Plugins/Old/Net.cs: uses WWW; vendor update needed"]);
        assert_eq!(o.notes.as_deref(), Some("Rigidbody.velocity renamed in 2 scripts"));
        assert!(o.blocked.is_none());
        let b = parse_agent_summary("STATUS: BLOCKED — com.foo has no Unity 6 version\n");
        assert_eq!(b.blocked.as_deref(), Some("com.foo has no Unity 6 version"));
        assert_eq!(parse_agent_summary("nothing structured"), AgentOutcome::default());
    }

    #[test]
    fn report_renders_every_section() {
        let log = parse_editor_log(LOG);
        let r = UpgradeReport {
            idea: "idea-0007-upgrade".into(),
            from: "2022.3.62f3".into(),
            to: "6000.7.0f1".into(),
            started_ms: 1,
            finished_ms: Some(2),
            stage: "ready".into(),
            packages: vec![PackageChange { name: "com.unity.inputsystem".into(), from: "1.19.0".into(), to: "1.20.2".into(), why: "bundled with Unity 6000.7.0f1".into() }],
            editor_changes: classify_editor_changes(" M Assets/_Project/Scripts/Player.cs\n M ProjectSettings/ProjectSettings.asset\n"),
            editor_exit: Some(1),
            editor_log: Some(PathBuf::from("/p/.gamedev-studio/upgrades/x.log")),
            log,
            agent: parse_agent_summary("COMPILE: 0 errors\nTESTS EditMode: 41 passed, 0 failed\nTESTS PlayMode: 7 passed, 1 failed\nMANUAL FIXES NEEDED:\n- Assets/Plugins/Old/Net.cs: WWW\n"),
            error: None,
        };
        let md = r.render_markdown();
        for needle in [
            "# Unity upgrade 2022.3.62f3 → 6000.7.0f1",
            "studio/idea-0007-upgrade/integration",
            "| `com.unity.inputsystem` | 1.19.0 | 1.20.2 |",
            "Scripts rewritten by the API Updater",
            "`Assets/_Project/Scripts/Player.cs`",
            "Project settings migrated",
            "3 error(s) handed to the Unity Systems agent",
            "Package Manager errors",
            "PlayMode tests: 7 passed, 1 failed",
            "Manual fixes needed",
            "obsolete-API (CS0618/CS0612)",
            "Headless Editor exit code: 1",
        ] {
            assert!(md.contains(needle), "missing {needle:?} in\n{md}");
        }
        assert_eq!(r.headline(), "Unity 2022.3.62f3 → 6000.7.0f1 ready: 0 compile error(s), EditMode 41 ✓, PlayMode 1 failed");
        let f = UpgradeReport { stage: "failed".into(), error: Some("no licence".into()), from: "a".into(), to: "b".into(), ..Default::default() };
        assert_eq!(f.headline(), "Unity a → b failed: no licence");
    }

    #[test]
    fn editor_override_round_trip_and_args() {
        let d = tempfile::tempdir().unwrap();
        assert!(editor_override(d.path()).is_none());
        let exe = d.path().join("Unity");
        std::fs::write(&exe, "").unwrap();
        write_editor_override(d.path(), &exe, "6000.7.0f1").unwrap();
        assert_eq!(editor_override(d.path()), Some(exe.clone()));
        std::fs::remove_file(&exe).unwrap();
        assert!(editor_override(d.path()).is_none(), "a missing Editor is ignored");
        let args = editor_open_args(Path::new("/w/p"), Path::new("/w/l.log"));
        let s: Vec<String> = args.iter().map(|a| a.to_string_lossy().into_owned()).collect();
        assert_eq!(s, ["-batchmode", "-nographics", "-quit", "-accept-apiupdate", "-projectPath", "/w/p", "-logFile", "/w/l.log"]);
        assert!(agent_can_fix("Assets/_Project/Scripts/A.cs"));
        assert!(!agent_can_fix("Assets/Plugins/A.cs"));
        assert!(!agent_can_fix("ProjectSettings/ProjectVersion.txt"));
    }
}
