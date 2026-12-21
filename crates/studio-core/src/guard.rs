//! Per-role file guard: write allowlists, the global raw-YAML deny list, and
//! path-traversal-safe resolution of agent-supplied paths.

use crate::roles::{Role, GLOBAL_DENY};
use globset::{Glob, GlobBuilder, GlobSet, GlobSetBuilder};
use std::path::{Component, Path, PathBuf};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Verdict {
    Allowed,
    Denied(String),
}

impl Verdict {
    pub fn is_allowed(&self) -> bool {
        matches!(self, Verdict::Allowed)
    }
}

#[derive(Debug, thiserror::Error)]
pub enum PathError {
    #[error("path `{0}` escapes the project root")]
    Escapes(String),
    #[error("absolute path `{0}` is outside the project root")]
    Outside(String),
    #[error("empty path")]
    Empty,
}

/// Lexically normalise `input` (relative to `root`, or absolute inside it)
/// into a root-relative, `/`-separated path. Rejects `..` escapes, drive
/// prefixes outside the root and UNC paths. Symlinks/junctions are resolved
/// for the existing prefix so a junction cannot smuggle writes elsewhere.
pub fn resolve_in_root(root: &Path, input: &str) -> Result<(PathBuf, String), PathError> {
    let input = input.trim();
    if input.is_empty() {
        return Err(PathError::Empty);
    }
    let canon_root = dunce_canonical(root);
    let p = Path::new(input);
    let joined = if p.is_absolute() || p.has_root() {
        let abs = dunce_canonical(p);
        if !abs.starts_with(&canon_root) {
            return Err(PathError::Outside(input.to_owned()));
        }
        abs
    } else {
        canon_root.join(p)
    };
    let mut out = PathBuf::new();
    for c in joined.components() {
        match c {
            Component::ParentDir => {
                if !out.pop() {
                    return Err(PathError::Escapes(input.to_owned()));
                }
            }
            Component::CurDir => {}
            other => out.push(other.as_os_str()),
        }
    }
    if !out.starts_with(&canon_root) {
        return Err(PathError::Escapes(input.to_owned()));
    }
    // Resolve the deepest existing ancestor to defeat symlink/junction escapes.
    let mut probe = out.clone();
    while !probe.exists() {
        if !probe.pop() {
            break;
        }
    }
    if probe.exists() {
        let real = dunce_canonical(&probe);
        if !real.starts_with(&canon_root) {
            return Err(PathError::Escapes(input.to_owned()));
        }
    }
    let rel = out
        .strip_prefix(&canon_root)
        .map_err(|_| PathError::Escapes(input.to_owned()))?
        .components()
        .map(|c| c.as_os_str().to_string_lossy().into_owned())
        .collect::<Vec<_>>()
        .join("/");
    Ok((out, rel))
}

/// `canonicalize` without the `\\?\` prefix on Windows, falling back to the
/// input when the path does not exist.
pub fn dunce_canonical(p: &Path) -> PathBuf {
    canonical_local_path(p).unwrap_or_else(|_| p.to_owned())
}

/// Canonical path with a normalized Windows drive prefix, preserving resolution errors.
pub fn canonical_local_path(path: &Path) -> std::io::Result<PathBuf> {
    std::fs::canonicalize(path).map(normalize_canonical_path)
}

pub(crate) fn normalize_canonical_path(path: PathBuf) -> PathBuf {
    #[cfg(windows)]
    if let Some(stripped) = path.to_str().and_then(|name| name.strip_prefix(r"\\?\")) {
        if !stripped.starts_with("UNC\\") {
            return PathBuf::from(stripped);
        }
    }
    path
}

fn glob(pattern: &str) -> Glob {
    GlobBuilder::new(pattern)
        .literal_separator(true)
        .case_insensitive(cfg!(windows))
        .build()
        .unwrap_or_else(|e| panic!("bad glob {pattern}: {e}"))
}

/// Compiled write policy for one role (optionally scoped to one idea).
#[derive(Debug, Clone)]
pub struct WriteGuard {
    pub role: Role,
    worker: bool,
    allow: GlobSet,
    deny: GlobSet,
    allow_patterns: Vec<String>,
}

impl WriteGuard {
    pub fn new(role: Role, idea_id: Option<&str>) -> Self {
        let idea = idea_id.unwrap_or("*");
        let mut allow_patterns: Vec<String> =
            role.write_globs().iter().map(|g| g.replace("{idea}", idea)).collect();
        allow_patterns.push(format!(".gamedev-agent/{}/MEMORY.md", role.dir()));
        let mut ab = GlobSetBuilder::new();
        for g in &allow_patterns {
            ab.add(glob(g));
        }
        let mut db = GlobSetBuilder::new();
        for g in GLOBAL_DENY {
            db.add(glob(g));
        }
        Self { role, worker: role.needs_worktree() && idea_id.is_some(), allow: ab.build().expect("allow set"), deny: db.build().expect("deny set"), allow_patterns }
    }

    pub fn allow_patterns(&self) -> &[String] {
        &self.allow_patterns
    }

    /// Check a root-relative, `/`-separated path.
    pub fn check_rel(&self, rel: &str) -> Verdict {
        let rel = rel.trim_start_matches("./");
        if self.deny.is_match(rel) {
            let why = if is_raw_unity_yaml(rel) {
                format!(
                    "`{rel}` is Unity serialized YAML; edit it only through unity_prefab_wire / unity_live_eval"
                )
            } else {
                format!("`{rel}` is a protected harness/engine path")
            };
            return Verdict::Denied(why);
        }
        if self.allow.is_match(rel) {
            Verdict::Allowed
        } else {
            Verdict::Denied(format!(
                "role {} may not write `{rel}` (allowed: {})",
                self.role,
                self.allow_patterns.join(", ")
            ))
        }
    }

    /// Check an agent-supplied path (absolute or relative) against `root`.
    pub fn check(&self, root: &Path, input: &str) -> Verdict {
        match resolve_in_root(root, input) {
            // The scheduler creates the inbox only for local workers with peers.
            // Keep check_rel strict: a mailbox must never pass the Git merge gate.
            Ok((_, rel)) if self.worker && rel == TEAM_OUTBOX && has_team_mailbox(root) => Verdict::Allowed,
            Ok((_, rel)) => self.check_rel(&rel),
            Err(e) => Verdict::Denied(e.to_string()),
        }
    }
}

pub(crate) const TEAM_OUTBOX: &str = "Library/MAGS-Team/outbox.txt";

fn has_team_mailbox(root: &Path) -> bool {
    use std::fs::symlink_metadata as metadata;
    if ![".git", "Library/MAGS-Team/inbox.json"].iter().all(|p| metadata(root.join(p)).is_ok_and(|m| m.is_file()))
        || !["Library", "Library/MAGS-Team"].iter().all(|p| metadata(root.join(p)).is_ok_and(|m| m.is_dir()))
    {
        return false;
    }
    match metadata(root.join(TEAM_OUTBOX)) {
        Ok(m) => m.is_file(),
        Err(e) => e.kind() == std::io::ErrorKind::NotFound,
    }
}

pub fn is_raw_unity_yaml(rel: &str) -> bool {
    let lower = rel.to_ascii_lowercase();
    [".unity", ".prefab", ".mat", ".anim", ".controller", ".overridecontroller", ".asset"]
        .iter()
        .any(|ext| lower.ends_with(ext))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn allowlists_and_yaml_law() {
        let g = WriteGuard::new(Role::UnitySystems, Some("idea-0001-dash"));
        assert!(g.check_rel("Assets/_Project/Scripts/Player/Dash.cs").is_allowed());
        assert!(g.check_rel(".gamedev-agent/unity-systems/MEMORY.md").is_allowed());
        assert!(!g.check_rel(".gamedev-agent/qa-telemetry/MEMORY.md").is_allowed());
        assert!(!g.check_rel("Assets/_Project/Scripts/Player/Player.prefab").is_allowed());
        assert!(!g.check_rel("Assets/Scenes/Main.unity").is_allowed());
        assert!(!g.check_rel("Assets/_Project/Scripts/A.cs.meta").is_allowed());
        assert!(!g.check_rel(".gamedev-agent/unity-systems/AGENT.md").is_allowed());

        let m = WriteGuard::new(Role::Modeling3d, Some("idea-0001-dash"));
        assert!(m.check_rel("_Staging/idea-0001-dash/models/crate.fbx").is_allowed());
        assert!(!m.check_rel("_Staging/idea-0002-other/models/crate.fbx").is_allowed());
        assert!(!m.check_rel("Assets/_Project/Art/Models/crate.fbx").is_allowed());
    }

    #[test]
    fn only_the_local_workers_own_team_outbox_is_writable() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let guard = WriteGuard::new(Role::UnitySystems, Some("idea-test"));
        let inbox = "Library/MAGS-Team/inbox.json";
        std::fs::create_dir_all(root.join("Library/MAGS-Team")).unwrap();
        std::fs::write(root.join(".git"), "gitdir: ../test").unwrap();
        assert!(!guard.check(root, TEAM_OUTBOX).is_allowed());
        std::fs::write(root.join(inbox), "[]").unwrap();
        assert!(guard.check(root, TEAM_OUTBOX).is_allowed());
        assert!(!guard.check_rel(TEAM_OUTBOX).is_allowed());
        assert!(!WriteGuard::new(Role::Orchestrator, Some("idea-test")).check(root, TEAM_OUTBOX).is_allowed());
        assert!(!WriteGuard::new(Role::UnitySystems, None).check(root, TEAM_OUTBOX).is_allowed());
        for path in [inbox, "Library/MAGS-Team/outbox.txt.bak", "Library/outbox.txt"] {
            assert!(!guard.check(root, path).is_allowed());
        }
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(root.join(inbox), root.join(TEAM_OUTBOX)).unwrap();
            assert!(!guard.check(root, TEAM_OUTBOX).is_allowed());
        }
    }

    #[test]
    fn traversal_is_rejected() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        std::fs::create_dir_all(root.join("Docs")).unwrap();
        assert!(resolve_in_root(root, "../evil.txt").is_err());
        assert!(resolve_in_root(root, "Docs/../../evil.txt").is_err());
        let (_, rel) = resolve_in_root(root, "Docs/./x/../GDD.md").unwrap();
        assert_eq!(rel, "Docs/GDD.md");
        let abs = dunce_canonical(root).join("Docs/GDD.md");
        let (_, rel) = resolve_in_root(root, abs.to_str().unwrap()).unwrap();
        assert_eq!(rel, "Docs/GDD.md");
        let other = tempfile::tempdir().unwrap();
        assert!(resolve_in_root(root, other.path().to_str().unwrap()).is_err());
    }

    #[cfg(unix)]
    #[test]
    fn symlink_escape_is_rejected() {
        let dir = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        std::os::unix::fs::symlink(outside.path(), dir.path().join("link")).unwrap();
        assert!(resolve_in_root(dir.path(), "link/x.txt").is_err());
    }
}
