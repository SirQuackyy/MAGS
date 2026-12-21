//! Last profile attempt per target. The DB row records observations, never a
//! grant to run or publish. Keep private paths, command output and runner names
//! out of the receipt. Re-check both source and local output on explicit demand.
mod footprint_change;
use super::{BuildTarget, Studio};
use crate::db::{now_ms, Db};
use anyhow::{ensure, Context, Result};
pub use footprint_change::FootprintChange;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::{
    fs,
    io::Read,
    path::{Path, PathBuf},
    time::Instant,
};

// Keep verification work bounded while covering normal standalone bundles.
// Both the original digest and later checks run on background workers.
const HASH_LIMIT: u64 = 1024 * 1024 * 1024;
const ENTRY_LIMIT: usize = 16_384;

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub enum Outcome {
    Pending,
    Refused,
    Failed,
    Cancelled,
    Unknown,
    Reported,
    Succeeded,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Footprint {
    pub files: usize,
    pub bytes: u64,
    pub sha256: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct Source {
    head: String,
    clean: bool,
    checkout: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Receipt {
    id: String,
    pub target: BuildTarget,
    pub development: bool,
    pub runner: bool,
    pub integration: bool,
    pub started_ms: i64,
    pub elapsed_ms: Option<u64>,
    pub outcome: Outcome,
    start: Option<Source>,
    end: Option<Source>,
    pub errors: Option<u64>,
    pub warnings: Option<u64>,
    pub unity_bytes: Option<u64>,
    pub output: Option<Footprint>,
    path_hash: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    previous: Option<footprint_change::Previous>,
}

impl Receipt {
    pub fn head(&self) -> Option<&str> {
        self.start
            .as_ref()
            .map(|s| s.head.as_str())
            .filter(|s| valid_sha(s))
    }

    fn key(&self) -> String {
        key(self.target)
    }
}

fn valid_sha(s: &str) -> bool {
    matches!(s.len(), 40 | 64) && s.bytes().all(|b| b.is_ascii_hexdigit())
}

fn key(target: BuildTarget) -> String {
    format!("profile-log-v1:{}", target.id())
}
fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}
fn identity(path: &Path) -> String {
    hex(&Sha256::digest(path.as_os_str().as_encoded_bytes()))
}

fn source(root: &Path) -> Option<Source> {
    let repo = git2::Repository::open(root).ok()?;
    let checkout = root.canonicalize().ok()?;
    if repo.workdir()?.canonicalize().ok()? != checkout {
        return None;
    }
    let head = repo.head().ok()?.target()?;
    let mut options = git2::StatusOptions::new();
    options
        .include_untracked(true)
        .include_ignored(false)
        .update_index(false);
    let clean = repo.statuses(Some(&mut options)).ok()?.is_empty();
    let stable = repo.head().ok()?.target()? == head;
    stable.then(|| Source {
        head: head.to_string(),
        clean,
        checkout: identity(&checkout),
    })
}

// Only hash the validated artifact itself. For standalone Windows/Linux
// players this deliberately excludes arbitrary sibling files in the folder.
fn footprint(output: &Path, limit: u64) -> Result<Footprint> {
    let canonical = output.canonicalize()?;
    ensure!(crate::guard::normalize_canonical_path(canonical.clone())
        == crate::guard::normalize_canonical_path(output.to_owned()));
    let output = canonical.as_path();
    let mut files = Vec::new();
    let mut bytes = 0u64;
    for (i, entry) in walkdir::WalkDir::new(output)
        .follow_links(false)
        .follow_root_links(false)
        .into_iter()
        .enumerate()
    {
        ensure!(i < ENTRY_LIMIT, "Too many entries");
        let entry = entry?;
        let kind = entry.file_type();
        if kind.is_dir() {
            continue;
        }
        ensure!(kind.is_file(), "Linked or special output");
        let data = entry.metadata()?;
        bytes = bytes.checked_add(data.len()).context("Size overflow")?;
        files.push((entry.into_path(), data.len(), data.modified()?));
    }
    ensure!(!files.is_empty() && bytes > 0, "Empty output");
    let mut result = Footprint {
        files: files.len(),
        bytes,
        sha256: None,
    };
    if bytes > limit {
        return Ok(result);
    }
    files.sort_unstable_by(|a, b| a.0.cmp(&b.0));
    let mut hash = Sha256::new();
    for (path, size, stamp) in files {
        ensure!(path.canonicalize()? == path);
        let relative = path.strip_prefix(output)?.as_os_str().as_encoded_bytes();
        hash.update((relative.len() as u64).to_le_bytes());
        hash.update(relative);
        hash.update(size.to_le_bytes());
        let mut options = fs::OpenOptions::new();
        options.read(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
        }
        let file = options.open(&path)?;
        let check =
            |m: fs::Metadata| m.is_file() && m.len() == size && m.modified().ok() == Some(stamp);
        ensure!(check(file.metadata()?) && path.canonicalize()? == path);
        let mut input = file.take(size + 1);
        let mut buf = [0u8; 32 * 1024];
        let mut n = 0u64;
        loop {
            let len = input.read(&mut buf)?;
            if len == 0 {
                break;
            }
            n += len as u64;
            hash.update(&buf[..len]);
        }
        ensure!(n == size && check(input.get_ref().metadata()?) && check(path.symlink_metadata()?));
    }
    result.sha256 = Some(hex(&hash.finalize()));
    Ok(result)
}

pub(super) struct Attempt {
    row: Receipt,
    started: Instant,
    initial: Option<String>,
    previous: Option<footprint_change::Previous>,
    project: Option<PathBuf>,
    dispatched: bool,
}

impl Attempt {
    pub(super) fn start(
        db: &Db,
        target: BuildTarget,
        development: bool,
        runner: bool,
        integration: bool,
    ) -> Self {
        let row = Receipt {
            id: uuid::Uuid::now_v7().to_string(),
            target,
            development,
            runner,
            integration,
            started_ms: now_ms(),
            elapsed_ms: None,
            outcome: Outcome::Pending,
            start: None,
            end: None,
            errors: None,
            warnings: None,
            unity_bytes: None,
            output: None,
            path_hash: None,
            previous: None,
        };
        let (initial, previous) = match footprint_change::replace(db, &row) {
            Ok((initial, previous)) => (Some(initial), previous),
            Err(_) => (None, None),
        };
        Self {
            row,
            started: Instant::now(),
            initial,
            previous,
            project: None,
            dispatched: false,
        }
    }

    pub(super) fn dispatched(&mut self, project: Option<&Path>) {
        self.dispatched = true;
        self.project = project.map(Path::to_owned);
        self.row.start = project.and_then(source);
    }

    pub(super) fn unity_report(&mut self, value: &Value, expected: &Path) {
        self.row.errors = value["totalErrors"].as_u64();
        self.row.warnings = value["totalWarnings"].as_u64();
        self.row.unity_bytes = value["totalSizeBytes"].as_u64();
        let exact = value["target"] == self.row.target.id()
            && value["development"] == self.row.development
            && value["outputPath"]
                .as_str()
                .is_some_and(|s| Path::new(s) == expected);
        self.row.outcome = match value["result"].as_str() {
            Some("Succeeded")
                if exact
                    && self.row.errors == Some(0)
                    && value
                        .get("errors")
                        .is_none_or(|v| v.as_array().is_some_and(Vec::is_empty)) =>
            {
                Outcome::Succeeded
            }
            Some("Succeeded") => Outcome::Reported,
            Some("Cancelled") => Outcome::Cancelled,
            Some("Failed") => Outcome::Failed,
            _ => Outcome::Unknown,
        }
    }

    fn complete(&mut self, output: Option<&Path>) {
        self.row.elapsed_ms = Some(self.started.elapsed().as_millis() as u64);
        self.row.end = self.project.as_deref().and_then(source);
        if self.row.outcome == Outcome::Pending {
            self.row.outcome = match (self.dispatched, output.is_some()) {
                (false, _) => Outcome::Refused,
                // A lost or malformed reply does not prove that Unity failed.
                (true, false) => Outcome::Unknown,
                (true, true) => Outcome::Reported,
            };
        }
        if let Some(output) = output {
            self.row.path_hash = Some(identity(output));
        }
    }

    fn persist(&self, db: &Db) -> Result<bool> {
        let Some(initial) = &self.initial else {
            return Ok(false);
        };
        let mut row = self.row.clone();
        row.previous = self
            .previous
            .as_ref()
            .filter(|old| old.comparable(&row))
            .cloned();
        let end = serde_json::to_string(&row)?;
        // Never let an older completion replace a newer attempt, even when
        // they selected the same target and returned exactly the same path.
        Ok(db.with(|c| {
            c.execute(
                "UPDATE meta SET value=?1 WHERE key=?2 AND value=?3",
                [&end, &self.row.key(), initial],
            )
        })? == 1)
    }

    pub(super) fn finish(mut self, studio: &Studio, output: Option<&Path>) {
        self.complete(output);
        if output.is_some() {
            self.row.output = resolve(studio, &self.row)
                .ok()
                .and_then(|(path, _)| footprint(&path, HASH_LIMIT).ok());
        }
        let _ = self.persist(&studio.db);
    }
}

fn resolve(studio: &Studio, receipt: &Receipt) -> Result<(PathBuf, PathBuf)> {
    let value = studio
        .db
        .meta_get(&format!("build-out:{}", receipt.target.id()))?
        .context("No player recorded")?;
    let path = Path::new(&value);
    ensure!(receipt.path_hash.as_ref() == Some(&identity(path)));
    let (target, canonical) = studio.checked_run_output(path)?;
    ensure!(target == receipt.target);
    let root = &studio.paths.root;
    let project = super::run::checkout(root, path.strip_prefix(root)?)?;
    ensure!(receipt.runner || receipt.integration == (project != *root));
    Ok((canonical, project))
}

#[derive(Debug, PartialEq, Eq, Clone, Copy)]
pub enum Evidence {
    Pending,
    NoOutput,
    ReturnedOnly,
    Missing,
    Changed,
    TooLarge,
    UnverifiedSource,
    SourceChanged,
    Dirty,
    Matched,
}

fn verify(receipt: &Receipt, current: Option<&Source>, measured: Option<&Footprint>) -> Evidence {
    use Evidence::*;
    match receipt.outcome {
        Outcome::Pending => return Pending,
        Outcome::Reported => return ReturnedOnly,
        Outcome::Succeeded => {}
        _ => return NoOutput,
    }
    if receipt.errors != Some(0) || receipt.elapsed_ms.is_none() {
        return ReturnedOnly;
    }
    let (Some(build), Some(now)) = (&receipt.output, measured) else {
        return Missing;
    };
    if build != now {
        return Changed;
    }
    if build
        .sha256
        .as_deref()
        .is_none_or(|s| s.len() != 64 || !valid_sha(s))
    {
        return TooLarge;
    }
    let (Some(start), Some(end), Some(live)) = (&receipt.start, &receipt.end, current) else {
        return UnverifiedSource;
    };
    if receipt.runner || receipt.head().is_none() {
        return UnverifiedSource;
    }
    if [start, end]
        .iter()
        .any(|s| s.head != live.head || s.checkout != live.checkout)
    {
        return SourceChanged;
    }
    if !(start.clean && end.clean && live.clean) {
        return Dirty;
    }
    Matched
}

/// Read once on a background worker. This is a point-in-time comparison,
/// never a guarantee about the contents of a future launch or release.
pub fn inspect(studio: &Studio, target: BuildTarget) -> Result<Option<(Receipt, Evidence)>> {
    let key = key(target);
    let Some(raw) = studio.db.meta_get(&key)? else {
        return Ok(None);
    };
    ensure!(raw.len() < 8192);
    let row: Receipt = serde_json::from_str(&raw)?;
    ensure!(row.target == target && row.started_ms > 0 && row.started_ms <= now_ms());
    let evidence = if row.outcome == Outcome::Succeeded {
        let (current, measured) = match resolve(studio, &row) {
            Ok((output, project)) => {
                // A historical size-only receipt has no digest to compare.
                // The larger budget only applies to builds that captured one.
                let limit = if row.output.as_ref().is_some_and(|build| build.sha256.is_some()) {
                    HASH_LIMIT
                } else {
                    0
                };
                let measured = footprint(&output, limit).ok();
                ensure!(resolve(studio, &row)? == (output, project.clone()));
                (source(&project), measured)
            }
            Err(_) => (None, None),
        };
        verify(&row, current.as_ref(), measured.as_ref())
    } else {
        verify(&row, None, None)
    };
    ensure!(studio.db.meta_get(&key)?.as_ref() == Some(&raw));
    Ok(Some((row, evidence)))
}

#[cfg(test)]
mod tests;
