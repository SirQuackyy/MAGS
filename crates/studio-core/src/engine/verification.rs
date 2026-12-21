//! Run executable contracts against repository objects, never an agent's checkout.
//! Results are scoped to an exact commit and retained outside the exported project.
use super::*;
pub(super) mod storage;
mod suite;
mod review_fixture;
pub(super) use review_fixture::{policy_for, review_policy};
mod acceptance;
mod archive;
pub(super) use archive::cached_lfs;
use archive::cached_lfs_with_cache;
pub(super) use acceptance::{Accepted, WaitingForSignatures};
#[cfg(test)]
pub(super) use acceptance::TEST_QA_DATA;
mod context;
mod progress;
mod hosted;
mod handoff;
pub(super) use handoff::{workflow_job, HostedProof};
pub use hosted::{candidate_environment, fetch_hosted_candidate, run_hosted_candidate, CandidateEvidence, CandidateLease, HostedCandidate};
pub use hosted::{run_hosted_unity_guardian, HostedSession, VerifierKey, VerifierScope, HOSTED_UNITY_GUARDIAN_ARG};
// On macOS, recheck legacy executable failures once with the short Bee
// IPC path. The regular revalidation gate preserves tasks and user decisions.
#[cfg(target_os = "macos")]
pub(super) const POLICY: &str = "unity-verified-v6";
#[cfg(not(target_os = "macos"))]
pub(super) const POLICY: &str = "unity-verified-v5";
mod rejected;
use anyhow::ensure;
use git2::Repository;
pub use rejected::QuickCompileHistory;
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    io::Write,
    process::Stdio,
};
pub(super) use suite::{assess as suite, Assessment};

#[derive(Serialize, Deserialize)]
pub(super) struct PendingEditor {
    base: String,
    head: String,
    pub(super) workflow_pin: String,
}

#[derive(Debug, Serialize, Deserialize, Clone)]
pub(super) struct Run {
    pub(super) stage: String,
    head: String,
    editor: String,
    archive: String,
    log: String,
    xml: Option<String>,
    #[serde(default, skip_serializing_if="Option::is_none")]
    context: Option<String>,
    pub(super) result: String,
    #[serde(default, skip_serializing_if = "is_zero")]
    pub(super) deferred: usize,
}
mod editor_temp;

// Only a verifier-owned error can preserve a completed producer on retry.
// Compiler and test failures must still allow a worker to repair the output.
#[derive(Debug, thiserror::Error)]
pub(super) enum Interrupted {
    #[error("Waiting for Unity verification. Enable batch validation to resume this revision.")]
    BatchDisabled,
    #[error("Waiting for a compatible Unity Editor to verify this revision")]
    NoEditor,
    #[error("Editor changed during verification")]
    EditorChanged,
    #[error("Verification paused or cancelled")]
    Paused,
    #[error("Unity IPC path exceeded the local socket limit. Use a shorter verification scratch path and recheck. See {0}")]
    SocketLimit(String),
}

fn check_socket_path(text: &str, stream: &Path) -> Result<()> {
    ensure!(!text.contains("invalid length for use with domain sockets"),
        Interrupted::SocketLimit(stream.display().to_string()));
    Ok(())
}

fn check_failed_runner(stream: &Path) -> Result<()> {
    if archive::regular(stream).is_ok() && fs::metadata(stream).is_ok_and(|m| m.len() <= 32 * 1024 * 1024) {
        if let Ok(text) = fs::read_to_string(stream) {
            check_socket_path(&text, stream)?;
        }
    }
    Ok(())
}

/// Unity's compiler and ILPP children may keep an inherited log descriptor
/// after the editor exits. Preserve the complete live stream for diagnosis,
/// but bind proof to exactly the bytes the verifier read at successful exit.
fn seal_log(stream:&Path, archived:&Path) -> Result<String> {
    archive::regular(stream)?;
    let text=fs::read_to_string(stream)?;
    check_socket_path(&text, stream)?;
    ensure!(!text.trim().is_empty() && !text.contains("error CS")
        && !text.contains("Scripts have compiler errors"),
        "Compiler failure or missing log in {}",stream.display());
    archive_log(&text, archived)
}

fn archive_log(text: &str, archived: &Path) -> Result<String> {
    use std::fs::OpenOptions;
    let mut f=OpenOptions::new().create_new(true).write(true).open(archived)?;
    f.write_all(text.as_bytes())?;
    f.sync_all()?;
    let digest=crate::phone_assets::digest(text);
    ensure!(review::sha256_file(archived)?==digest, "Changed archived log");
    Ok(digest)
}

fn is_zero(n: &usize) -> bool {
    *n == 0
}
impl Run {
    pub(super) fn receipt(&self) -> CheckedRun {
        CheckedRun {
            stage: self.stage.clone(),
            result: self.result.clone(),
            log_sha256: self.log.clone(),
            editor_sha256: self.editor.clone(),
            results_sha256: self.xml.clone(),
        }
    }
}

#[derive(Default)]
struct Required {
    review: Option<review_fixture::ReviewFixture>,
    external: BTreeSet<String>,
    attested: BTreeSet<(String, String)>,
    stages: BTreeSet<String>,
    names: BTreeMap<String, BTreeSet<String>>,
    full_suites: BTreeSet<String>,
}
impl Required {
    fn checked_stages(&self, runs: &[Run]) -> Result<Vec<(&'static str, &'static str)>> {
        let stages = [
            ("compile", "Compile"),
            ("edit-mode", "EditMode"),
            ("play-mode", "PlayMode"),
        ]
        .into_iter()
        .filter(|(key, _)| self.stages.contains(*key))
        .collect::<Vec<_>>();
        for (index, (_, name)) in stages.iter().enumerate() {
            ensure!(
                runs.get(index).is_some_and(|run| run.stage == *name),
                "Missing or out-of-order {name} evidence. Recheck the merge."
            );
        }
        ensure!(
            runs.len() == stages.len(),
            "Unexpected executable check. Recheck the merge."
        );
        Ok(stages)
    }

    fn compile_summary(&self) -> String {
        if self.external.is_empty() {
            "Passed".into()
        } else {
            format!("Passed · {} external checks deferred", self.external.len())
        }
    }
    fn add(&mut self, k: &str) -> Result<()> {
        match k{
            "changed-files"=>(),
            "compile"|"play-mode"|"edit-mode"=>{self.stages.insert(k.into());self.stages.insert("compile".into());}
            _=>bail!("Could not verify required check '{k}'. A matching executable verifier is required.")
        }
        Ok(())
    }
}
// Project-relative fixtures are executable test inputs, but are not Unity
// assets. Select them from the same commit and audit the same roots after
// every stage. Never copy a local replay over the candidate's version.
fn input_roots() -> impl Iterator<Item = &'static str> {
    project_graph::UNITY_ROOTS.into_iter().chain(["Design", "Tests"])
}

// Exporting a Git tree cannot reveal a *missing* required file. Check the
// declared fixtures even on legacy workflows without task delivery receipts.
// Do not infer paths from test names or natural-language QA summaries.
fn check_fixtures(repo: &Repository, tree: &git2::Tree<'_>, bp: &FeatureBlueprint) -> Result<()> {
    for task in &bp.tasks {
        for path in &task.contract.required_files {
            let Some((root, _)) = path.split_once('/') else {
                continue;
            };
            if !input_roots().any(|r| r == root)
                || (root != "Design" && !path.split('/').any(|part| part == "Tests"))
            {
                continue;
            }
            let entry = tree.get_path(Path::new(path)).with_context(|| {
                format!("Missing required test fixture {path} for task {}", task.id)
            })?;
            ensure!(
                matches!(entry.filemode(), 0o100644 | 0o100755),
                "Expected a regular test fixture at {path}"
            );
            let blob = repo.find_blob(entry.id())?;
            ensure!(
                !blob.content().is_empty()
                    && !matches!(
                        cached_lfs(repo.commondir(), blob.content(), path)?,
                        Some((_, _, 0))
                    ),
                "Empty required test fixture {path}"
            );
        }
    }
    Ok(())
}

/// Missing approval evidence always blocks publication. Independently check
/// the pinned candidate for missing test inputs, so restoring the plan does
/// not leave the next known blocker hidden. Never run code or use worktree
/// files as evidence while the approval is unresolved.
pub(super) fn missing_fixture_on_hold(
    studio: &Studio,
    idea: &str,
    candidate: &worktree::WorktreeInfo,
) -> Option<String> {
    let bp = studio.db.idea(idea).ok()??.blueprint?;
    let head = super::evidence::clean_candidate(candidate).ok()?;
    studio.prepare_private(idea, candidate).ok()?;
    let repo = Repository::open(&studio.paths.root).ok()?;
    let tree = repo.find_commit(head.parse().ok()?).ok()?.tree().ok()?;
    let error = check_fixtures(&repo, &tree, &bp).err()?;
    if error.downcast_ref::<git2::Error>()?.code() != git2::ErrorCode::NotFound
        || super::evidence::clean_candidate(candidate).ok()? != head
    {
        return None;
    }
    let detail = error.to_string();
    detail.starts_with("Missing required test fixture ").then_some(detail)
}


fn export_using_cache(
    root: &Path,
    head: &str,
    lfs_objects: Option<&Path>,
    minimum_scratch: u64,
    fixture: bool,
) -> Result<(storage::Scratch, BTreeMap<String, String>, u64)> {
    let repo = Repository::open(root)?;
    let files = project_graph::files(&repo, head, input_roots())?;
    ensure!(
        files.contains_key("ProjectSettings/ProjectVersion.txt"),
        "No Unity project at the required revision"
    );
    let mut bytes = 0u64;
    let odb = repo.odb()?;
    for (path, oid) in &files {
        let (len, _) = odb.read_header(*oid)?;
        let expanded = if len <= 1024 {
            let blob = repo.find_blob(*oid)?;
            if blob.content().starts_with(b"version https://git-lfs.github.com/spec/v1\n") {
                std::str::from_utf8(blob.content())?.lines()
                    .find_map(|line| line.strip_prefix("size "))
                    .and_then(|value| value.parse::<u64>().ok())
                    .with_context(|| format!("Invalid LFS size for {path}"))?
            } else { len as u64 }
        } else { len as u64 };
        bytes = bytes.saturating_add(expanded);
    }
    let needed = storage::required_space(bytes, files.len()).max(minimum_scratch);
    // Synthetic verifier fixtures write only a few files and do not import Unity assets.
    let dir = if cfg!(test) && fixture {
        storage::Scratch::pin(tempfile::tempdir()?, needed)?
    } else {
        storage::select_scratch(needed)?
    };
    let write_files = (|| -> Result<BTreeMap<String, String>> {
        let mut hashes = BTreeMap::new();
        for (path, oid) in files {
            ensure!(
                !path.contains([':', '\\'])
                    && path
                        .split('/')
                        .all(|c| !matches!(c, "" | "." | ".." | ".git")),
                "Invalid Unity input"
            );
            dir.ensure_current()?;
            let target = dir.path().join(&path);
            fs::create_dir_all(target.parent().unwrap())?;
            let b = repo.find_blob(oid)?;
            let mut f = fs::File::create_new(&target)?;
            if let Some((path_to_content, sha, size)) =
                cached_lfs_with_cache(repo.commondir(), lfs_objects, b.content(), &path)?
            {
                let file = fs::File::open(path_to_content)
                    .with_context(|| format!("Missing cached LFS content for {path}"))?;
                let copied = std::io::copy(&mut std::io::Read::take(file, size + 1), &mut f)?;
                drop(f);
                ensure!(
                    copied == size && review::sha256_file(&target)? == sha,
                    "Wrong LFS bytes for {path}"
                );
                hashes.insert(path, sha.to_owned());
            } else {
                f.write_all(b.content())?;
                drop(f);
                hashes.insert(path, review::sha256_file(&target)?);
            }
        }
        Ok(hashes)
    })();
    dir.ensure_current()?;
    Ok((dir, write_files.map_err(|error| storage::classify_io(error, needed))?, needed))
}

fn unchanged(dir: &Path, expected: &BTreeMap<String, String>) -> Result<()> {
    for root in input_roots() {
        let path = dir.join(root);
        match path.symlink_metadata() {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
            other => ensure!(other?.is_dir(), "Expected a directory at {root}"),
        }
        for entry in walkdir::WalkDir::new(path).follow_root_links(false) {
            let entry = entry?;
            if entry.file_type().is_dir() {
                continue;
            }
            let rel = entry
                .path()
                .strip_prefix(dir)?
                .to_str()
                .context("Invalid import path")?
                .replace('\\', "/");
            ensure!(
                entry.file_type().is_file() && expected.contains_key(&rel),
                "Unity generated untracked input {rel}. Include it and recheck."
            );
        }
    }
    for (p, h) in expected {
        ensure!(
            &review::sha256_file(&dir.join(p)).with_context(|| format!(
                "Unity removed or could not read {p}. Check the imported revision."
            ))? == h,
            "Unity rewrote {p}. Check the imported revision."
        );
    }
    Ok(())
}
// Coverage jobs describe a set of tests that does not have names until
// the worker writes it. Resolve those names from the pinned Git diff.
// Never let an unrelated green suite stand in for a new test.
fn coverage_cases(
    root: &Path,
    base: &str,
    head: &str,
) -> Result<BTreeMap<String, BTreeSet<String>>> {
    use crate::code_health::{arch::AsmdefJson, lints::CsFile};
    use crate::coverage::discover::{test_classes_of, types_of, TestKind};

    fn methods(repo: &Repository, file: git2::DiffFile<'_>) -> Result<BTreeSet<String>> {
        let mut out = BTreeSet::new();
        let Some(path) = file.path().and_then(Path::to_str) else {
            return Ok(out);
        };
        if !file.exists() || !path.ends_with(".cs") {
            return Ok(out);
        }
        let blob = repo.find_blob(file.id())?;
        let code = CsFile {
            path: path.to_owned(),
            src: std::str::from_utf8(blob.content())?.to_owned(),
        };
        let classes = test_classes_of(&code, TestKind::Unknown);
        if classes.is_empty() {
            return Ok(out);
        }
        let types = types_of(&code);
        for case in classes.into_iter().flat_map(|c| c.tests) {
            let ty = types
                .iter()
                .find(|ty| {
                    ty.name == case.class
                        && ty
                            .methods
                            .iter()
                            .any(|m| m.line == case.line && m.name == case.method)
                })
                .context("Could not identify the generated test class")?;
            out.insert(if ty.namespace.is_empty() {
                case.id
            } else {
                format!("{}.{}", ty.namespace, case.id)
            });
        }
        Ok(out)
    }

    fn platform(repo: &Repository, tree: &git2::Tree<'_>, path: &Path) -> Result<&'static str> {
        for parent in path
            .ancestors()
            .skip(1)
            .take_while(|p| !p.as_os_str().is_empty())
        {
            let dir = repo.find_tree(tree.get_path(parent)?.id())?;
            if let Some(entry) = dir
                .iter()
                .find(|e| e.name().is_ok_and(|n| n.ends_with(".asmdef")))
            {
                let blob = repo.find_blob(entry.id())?;
                let asm: AsmdefJson = serde_json::from_str(
                    std::str::from_utf8(blob.content())?.trim_start_matches('\u{feff}'),
                )?;
                return Ok(if asm.include_platforms == ["Editor"] {
                    "edit-mode"
                } else {
                    "play-mode"
                });
            };
        }
        Ok(if path.iter().any(|c| c == "Editor") {
            "edit-mode"
        } else {
            "play-mode"
        })
    }

    let repo = Repository::open(root)?;
    let before = repo.find_commit(base.parse()?)?.tree()?;
    let after = repo.find_commit(head.parse()?)?.tree()?;
    let mut options = git2::DiffOptions::new();
    options.pathspec("Assets/").pathspec("Packages/");
    let diff = repo.diff_tree_to_tree(Some(&before), Some(&after), Some(&mut options))?;
    let mut previous = BTreeSet::new();
    let mut cases = BTreeMap::<String, BTreeSet<String>>::new();
    for delta in diff.deltas() {
        previous.extend(methods(&repo, delta.old_file())?);
        let added = methods(&repo, delta.new_file())?;
        if !added.is_empty() {
            let file = delta.new_file();
            let path = file.path().context("Missing test path")?;
            let kind = platform(&repo, &after, path)?;
            cases.entry(kind.into()).or_default().extend(added);
        }
    }
    for names in cases.values_mut() {
        names.retain(|name| !previous.contains(name));
    }
    Ok(cases)
}

// Unity exits with status 2 for a failing case and may exit successfully
// with ignored cases. Surface both outcomes without treating a skip as proof.
fn suite_issue(text: &str) -> Option<String> {
    let doc = roxmltree::Document::parse(text).ok()?;
    let cases = || doc.descendants().filter(|n| n.has_tag_name("test-case"));
    let case = cases()
        .find(|n| n.attribute("result") == Some("Failed"))
        .or_else(|| cases().find(|n| n.attribute("result") != Some("Passed")))?;
    let name = case
        .attribute("fullname")
        .or_else(|| case.attribute("name"))?;
    let state = case.attribute("result").unwrap_or("Unverified");
    let message = case
        .descendants()
        .find(|n| n.has_tag_name("message"))
        .and_then(|n| n.text())
        .unwrap_or_default()
        .lines()
        .next()
        .unwrap_or_default();
    let line = format!("{state} · {name} · {message}");
    Some(line.chars().filter(|c| !c.is_control()).take(400).collect())
}

async fn run_stage(
    exe: &Path,
    scratch: &storage::Scratch,
    hashes: &BTreeMap<String, String>,
    logs: &Path,
    stage: &str,
    compile_summary: String,
    external: Vec<String>,
    names: Option<&BTreeSet<String>>,
    _fixture: bool,
    active: Option<&(dyn Fn() -> bool + Sync)>,
    guardian: Option<&mut hosted::guardian::Guardian>,
) -> Result<(String, String, Option<String>, Vec<String>)> {
    scratch.ensure_current()?;
    let dir = scratch.path();
    let temp = editor_temp::EditorTemp::new(scratch)?;
    let stream = logs.join(format!("{stage}.runner.log"));
    let log = logs.join(format!("{stage}.log"));
    let xml = logs.join(format!("{stage}.xml"));
    ensure!(
        !xml.try_exists()? && !log.try_exists()? && !stream.try_exists()?,
        "Existing results cannot authorize a new run"
    );
    let mut cmd = tokio::process::Command::new(exe);
    cmd.kill_on_drop(true)
        .current_dir(dir)
        .env("TMPDIR", &temp.path)
        .env("TMP", &temp.path)
        .env("TEMP", &temp.path)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .args(["-batchmode", "-nographics", "-projectPath"])
        .arg(dir)
        .arg("-logFile")
        .arg(&stream);
    if stage == "Compile" {
        cmd.arg("-quit");
    } else {
        cmd.args(["-runTests", "-testPlatform", stage, "-testResults"])
            .arg(&xml);
    }
    #[cfg(test)]
    if _fixture {
        cmd = tokio::process::Command::new(exe);
        cmd.current_dir(dir)
            .args(["--exact", "engine::verification::tests::fixture_process"])
            .env("MAGS_FIXTURE_LOG", &stream)
            .env("MAGS_FIXTURE_XML", &xml);
    }
    scratch.ensure_current()?;
    let status = if let Some(guardian) = guardian {
        guardian.start(&cmd).await?;
        tokio::select! {
            biased;
            error = scratch.invalidated() => {
                guardian.close().await?;
                return Err(error);
            },
            _ = until_inactive(active) => {
                guardian.close().await?;
                return Err(hosted::EditorStopped.into());
            },
            status = guardian.wait() => status?,
        }
    } else {
        let mut child = cmd.spawn()?;
        tokio::select! {
            biased;
            error = scratch.invalidated() => {
                let _ = child.kill().await;
                return Err(error);
            },
            _ = until_inactive(active) => {
                child.kill().await?;
                return Err(hosted::EditorStopped.into());
            },
            status = child.wait() => status?.into(),
        }
    };
    scratch.ensure_current()?;
    if !status.success() {
        check_failed_runner(&stream)?;
        let diagnosed_exit = status.code() == Some(if stage == "Compile" { 1 } else { 2 });
        if active.is_some() && diagnosed_exit {
            if let Ok(recorded) = archive_stage_failure(dir, hashes, stage, &stream, &log, &xml, names) {
                scratch.ensure_current()?;
                return Err(recorded.into());
            }
        }
        scratch.ensure_current()?;
        let issue = archive::regular(&xml).ok()
            .and_then(|_| fs::read_to_string(&xml).ok())
            .as_deref()
            .and_then(suite_issue)
            .map(|reason| format!(" {reason}"))
            .unwrap_or_default();
        bail!("{stage} failed ({status}).{issue} See {}", stream.display());
    }
    archive::regular(&stream)?;
    let sealed_log=seal_log(&stream,&log)?;
    let (result, xml, deferred) = if stage == "Compile" {
        (
            compile_summary,
            None,
            external,
        )
    } else {
        archive::regular(&xml)?;
        let text = fs::read_to_string(&xml)?;
        suite::require_passes(&text, names, names.is_none_or(BTreeSet::is_empty))?;
        let assessed = suite(&text, names).with_context(|| {
            format!("{stage} verification incomplete. See {}", xml.display())
        })?;
        (
            assessed.summary,
            Some(crate::phone_assets::digest(&text)),
            assessed.deferred,
        )
    };
    unchanged(dir, hashes)?;
    scratch.ensure_current()?;
    Ok((sealed_log, result, xml, deferred))
}


fn archive_stage_failure(
    dir: &Path, hashes: &BTreeMap<String, String>, stage: &str, stream: &Path,
    log: &Path, results: &Path, names: Option<&BTreeSet<String>>,
) -> Result<hosted::failure::RecordedFailure> {
    use std::io::Read;
    fn bounded(path: &Path) -> Result<String> {
        const MAX: u64 = 32 * 1024 * 1024;
        let mut text = String::new();
        archive::regular(path)?;
        fs::File::open(path)?.take(MAX + 1).read_to_string(&mut text)?;
        ensure!(text.len() as u64 <= MAX, "Unity failure archive is too large");
        Ok(text)
    }

    let text = bounded(stream)?;
    let xml = (stage != "Compile").then(|| bounded(results)).transpose()?;
    let diagnostic = hosted::failure::diagnostic(&text, stage, xml.as_deref(), names)?;
    unchanged(dir, hashes)?;
    let log = archive_log(&text, log)?;
    let xml = xml.as_deref().map(crate::phone_assets::digest);
    Ok(hosted::failure::RecordedFailure::new(log, xml, diagnostic))
}

async fn until_inactive(active: Option<&(dyn Fn() -> bool + Sync)>) {
    if let Some(active) = active {
        while active() {
            tokio::time::sleep(std::time::Duration::from_secs(1)).await;
        }
    } else {
        std::future::pending::<()>().await;
    }
}

impl Studio {
    pub(super) fn executable_wait(&self, id: &str) -> Result<Option<PendingEditor>> {
        self.db.meta_get(&format!("unity-editor-wait:{id}"))?
            .map(|raw| serde_json::from_str(&raw).map_err(Into::into))
            .transpose()
    }

    pub(super) fn park_executable(&self, id: &str, base: &str, head: &str) -> Result<()> {
        let pending = PendingEditor {
            base: base.to_owned(),
            head: head.to_owned(),
            workflow_pin: self.phone_pin(id)?,
        };
        self.db.meta_set(&format!("unity-editor-wait:{id}"), &serde_json::to_string(&pending)?)
    }

    pub(super) fn verification_editor(&self, id: &str) -> Result<PathBuf> {
        #[cfg(test)]
        if self.config().unity.version == "fixture-runner" {
            return Ok(std::env::current_exe()?);
        }
        let mut project = self.paths.root.clone();
        if self.db.meta_get(&format!("upgrade-editor:{id}"))?.is_some() {
            project = self
                .worktrees
                .path_for(&format!("{}-{id}", Role::UnitySystems.dir()));
        }
        let exe =
            UnityBridge::new(&project, self.config().unity.editor_path).launch_executable()?;
        ensure!(exe.is_file(), "The configured Unity Editor executable is unavailable.");
        if let Some(expected) = self.db.meta_get(&format!("upgrade-editor:{id}"))? {
            ensure!(
                review::sha256_file(&exe)? == expected,
                "Upgrade Editor changed since the migration"
            );
        }
        Ok(exe)
    }
    fn required_runs(
        &self,
        id: &str,
        task: Option<&str>,
        base: &str,
        head: &str,
    ) -> Result<Required> {
        let mut required = Required::default();
        let row = self.db.idea(id)?.context("Missing workflow")?;
        let bp = row.blueprint;
        let followup=if task.is_none() {self.checked_followup(id)?} else {None};
        let mut generated = BTreeSet::new();
        let mut qa = false;
        if let Some(bp) = bp.as_ref() {
            for spec in bp.tasks.iter().filter(|t| task.is_none_or(|k| k == t.id)) {
                qa |= spec.role == Role::QaTelemetry;
                for c in &spec.contract.checks {
                    match c.as_str() {
                        "owner-review" => continue,
                        "independent-peers" | "console" | "rendering" => {
                            required.attested.insert((c.clone(), spec.id.clone()));
                            required.add("compile")?;
                        }
                        _ => required.add(c)?,
                    }
                }
            }
            if task.is_none() || qa {
                let parent = if task.is_none() && followup.is_none() && !qa {
                    self.inherited_repair_plan(id, bp)?
                } else { None };
                for t in &bp.test_plan {
                    if matches!(t.kind.as_str(), "independent-peers" | "console" | "rendering" | "owner-review") {
                        ensure!(!t.name.trim().is_empty(), "Unnamed acceptance check");
                        if t.kind != "owner-review" {
                            required.attested.insert((t.kind.clone(), t.name.clone()));
                            required.add("compile")?;
                        }
                        continue;
                    }
                    // These blueprint scenarios have no direct NUnit binding.
                    // Keep them visible without pretending a batch run executed them.
                    if matches!(t.kind.as_str(), "input-replay" | "profiler") {
                        ensure!(
                            !t.name.trim().is_empty(),
                            "Missing external test description"
                        );
                        required.external.insert(format!("{} · {}", t.kind, t.name));
                        required.add("compile")?;
                        continue;
                    }
                    required.add(&t.kind)?;
                    ensure!(
                        matches!(t.kind.as_str(), "edit-mode" | "play-mode")
                            && !t.name.trim().is_empty(),
                        "Missing executable Unity test binding"
                    );
                    if row.source.as_deref() == Some("coverage")
                        && t.name == format!("new {} tests", t.kind)
                    {
                        generated.insert(t.kind.as_str());
                        continue;
                    }
                    if let Some(f)=followup.as_ref(){
                        ensure!(f.head==head,"Test bindings are for a different revision");
                        let names=f.bindings.get(&t.name).context("Missing follow-up test")?;
                        required.names.entry(t.kind.clone()).or_default().extend(names.iter().cloned());
                        if f.deferred.contains(&t.name){required.external.insert(t.name.clone());}
                        continue;
                    }
                    // Built-in upgrades request full suites; other explicit
                    // bindings still require the named case in the XML.
                    if t.full_unity_suite() {
                        required.full_suites.insert(t.kind.clone());
                    } else if let Some(parent) = parent.as_ref() {
                        // Run both inherited suite kinds. Record feature scenarios
                        // against their owner, never as observed NUnit passes.
                        // Reverification reconstructs this same scope from receipts.
                        required.external.insert(format!("Parent {parent} · {} · {}", t.kind, t.name));
                    } else {
                        required
                            .names
                            .entry(t.kind.clone())
                            .or_default()
                            .insert(t.name.clone());
                    }
                }
            }
        }
        if !generated.is_empty() {
            let cases = coverage_cases(&self.paths.root, base, head)?;
            for kind in generated {
                ensure!(
                    cases.get(kind).is_some_and(|names| !names.is_empty()),
                    "No new {kind} test methods found in the coverage changes"
                );
            }
            for (kind, names) in cases {
                if !names.is_empty() {
                    required.add(&kind)?;
                    required.names.entry(kind).or_default().extend(names);
                }
            }
        }
        if task.is_none() || qa {
            let repo = Repository::open(&self.paths.root)?;
            let tree = repo.find_commit(head.parse()?)?.tree()?;
            if task.is_none() {
                if let Some(bp) = bp.as_ref() {
                    check_fixtures(&repo, &tree, bp)?;
                }
            }
            let version = Path::new("ProjectSettings/ProjectVersion.txt");
            let project = tree.get_path(version).is_ok();
            if !project && base != head {
                ensure!(
                    repo.find_commit(base.parse()?)?
                        .tree()?
                        .get_path(version)
                        .is_err(),
                    "Missing Unity input ProjectSettings/ProjectVersion.txt in the candidate"
                );
            }
            if project {
                required.add("compile")?;
                if qa
                    || self
                        .db
                        .tasks(id)?
                        .iter()
                        .any(|(n, _, _)| n.role == Role::QaTelemetry)
                {
                    required.add("edit-mode")?;
                    required.add("play-mode")?;
                }
            }
        }
        if task.is_none() && followup.is_none() && row.gate == crate::blueprint::GateState::Approved {
            if let Some(bp) = bp.as_ref() {
                review_fixture::ReviewFixture::for_final(self, id, bp, head, &mut required)?;
            }
        }
        Ok(required)
    }
    #[cfg(test)]
    pub(super) async fn verify_runs(
        &self,
        id: &str,
        task: Option<&str>,
        base: &str,
        head: &str,
    ) -> Result<Vec<Run>> {
        self.verify_runs_reporting(id,task,base,head,&mut Vec::new()).await
    }

    // Safe summary for the paired phone. Never forward local logs, test names,
    // absolute paths or diagnostics. Only completed stages can report success.
    pub(super) async fn verify_runs_reporting(
        &self, id:&str, task:Option<&str>, base:&str, head:&str,
        report:&mut Vec<super::merge_checks::Stage>,
    ) -> Result<Vec<Run>> {
        self.verify_with_source(id, task, base, head, None, report).await
    }

    pub(super) async fn verify_with_source(
        &self, id: &str, task: Option<&str>, base: &str, head: &str,
        lease: Option<&manifest::SourceLease<'_>>,
        report: &mut Vec<super::merge_checks::Stage>,
    ) -> Result<Vec<Run>> {
        report.clear();
        let required = self.required_runs(id, task, base, head)?;
        let wait_key = format!("unity-editor-wait:{id}");
        if required.stages.is_empty() {
            if task.is_none() { self.db.meta_delete(&wait_key)?; }
            return Ok(vec![]);
        }
        let cfg = self.config().unity;
        if !cfg.allow_batch {
            if task.is_none() { self.park_executable(id, base, head)?; }
            bail!(Interrupted::BatchDisabled);
        }
        let executable = self.verification_editor(id).and_then(|exe| {
            let hash = review::sha256_file(&exe)?;
            Ok((exe, hash))
        });
        let (exe, editor) = match executable {
            Ok(value) => value,
            Err(error) => {
                if task.is_none() { self.park_executable(id, base, head)?; }
                return Err(error.context(Interrupted::NoEditor));
            }
        };
        if task.is_none() { self.db.meta_delete(&wait_key)?; }
        let mut runs = vec![];
        let _lease = self.await_verification_slot(id, task).await?;
        // Cache only completed final validation for the exact candidate, plan,
        // engine, editor and host configuration. Executable proofs are checked
        // again under the batch lock. A partial task run can never fill it.
        let key = if task.is_none() {
            let scope = planning::digest(&(
                POLICY,
                id,
                base,
                head,
                &editor,
                &cfg,
                &self.db.idea(id)?.context("Missing workflow")?.blueprint,
                &required.stages,
                &required.names,
                &required.external,
                std::env::consts::OS,
                std::env::consts::ARCH,
                review::sha256_file(&std::env::current_exe()?)?,
            ))?;
            let key = format!("verified-final:{scope}");
            if let Some(prior) = self
                .db
                .meta_get(&key)?
                .and_then(|s| serde_json::from_str::<Vec<Run>>(&s).ok())
            {
                if self.verify_tool(id, &prior, base, head).is_ok() {
                    self.log(
                        Level::Info,
                        "verification",
                        format!("Rechecked archived Unity evidence for {id} at {head}."),
                    );
                    report.extend(prior.iter().filter_map(super::merge_checks::Stage::finished));
                    self.db.meta_delete(&format!("unity-scratch-wait:{id}"))?;
                    return Ok(prior);
                }
            }
            self.db.meta_set(&key, "")?;
            Some(key)
        } else {
            None
        };
        let root = self.paths.root.clone();
        let sha = head.to_string();
        let fixture = cfg!(test) && cfg.version == "fixture-runner";
        let (dir, mut hashes, needed) =
            tokio::task::spawn_blocking(move || export_using_cache(&root, &sha, None, 0, fixture)).await??;
        if let Some(review) = &required.review {
            dir.ensure_current()?;
            review.install(&self.paths.root, head, dir.path(), &mut hashes)?;
        }
        if !fixture && !storage::archive_ready(&self.paths.root) {
            return Err(storage::Hold { needed }.into());
        }
        let logs = (|| -> Result<PathBuf> {
            let out = archive::candidate(&self.paths.root, head, true)?;
            Ok(tempfile::Builder::new().prefix("run-").tempdir_in(out)?.keep())
        })().map_err(|error| storage::classify_io(error, needed))?;
        if task.is_none() {
            self.db.meta_delete(&format!("unity-scratch-wait:{id}"))?;
        }
        for (key, stage) in [
            ("compile", "Compile"),
            ("edit-mode", "EditMode"),
            ("play-mode", "PlayMode"),
        ] {
            if !required.stages.contains(key) {
                continue;
            }
            report.push(super::merge_checks::Stage::waiting(stage));
            self.check_verification_request(id, task)?;
            ensure!(review::sha256_file(&exe)? == editor, Interrupted::EditorChanged);
            self.log(
                Level::Info,
                "verification",
                format!("{id} · {stage} running on {}", &head[..10]),
            );
            let stream = logs.join(format!("{stage}.runner.log"));
            let log = logs.join(format!("{stage}.log"));
            let xml = logs.join(format!("{stage}.xml"));
            ensure!(
                !xml.try_exists()? && !log.try_exists()? && !stream.try_exists()?,
                "Existing results cannot authorize a new run"
            );
            let mut cmd = tokio::process::Command::new(&exe);
            dir.ensure_current()?;
            let temp = editor_temp::EditorTemp::new(&dir).map_err(|error| storage::classify_io(error, needed))?;
            cmd.kill_on_drop(true)
                .current_dir(dir.path())
                .env("TMPDIR", &temp.path)
                .env("TMP", &temp.path)
                .env("TEMP", &temp.path)
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .args(["-batchmode", "-nographics", "-projectPath"])
                .arg(dir.path())
                .arg("-logFile")
                .arg(&stream);
            let capture=key=="compile" && context::enable(&mut cmd,dir.path());
            if key == "compile" {
                cmd.arg("-quit");
            } else {
                cmd.args(["-runTests", "-testPlatform", stage, "-testResults"])
                    .arg(&xml);
            }
            #[cfg(test)]
            if cfg.version == "fixture-runner" {
                cmd = tokio::process::Command::new(&exe);
                cmd.current_dir(dir.path())
                    .args(["--exact", "engine::verification::tests::fixture_process"])
                    .env("MAGS_FIXTURE_LOG", &stream)
                    .env("MAGS_FIXTURE_XML", &xml);
            }
            dir.ensure_current()?;
            let mut child=cmd.spawn().map_err(|error| storage::classify_io(error.into(), needed))?;
            let status = tokio::select! {
                biased;
                error = dir.invalidated() => {
                    let _ = child.kill().await;
                    return Err(error);
                },
                status = self.await_unity_stage(&mut child, &stream, id, stage) => {
                    status.map_err(|error| storage::classify_io(error, needed))?
                },
            };
            dir.ensure_current()?;
            if key == "compile"
                && self.is_quick_edit(id)
                && task.is_none_or(|task| task == blueprint::QUICK_EDIT_TASK)
                && archive::regular(&stream).is_ok()
                && fs::metadata(&stream).is_ok_and(|info| info.len() <= 2 * 1024 * 1024)
            {
                let history = (|| {
                    let text = fs::read_to_string(&stream).ok()?;
                    if !text.contains("error CS")
                        || unchanged(dir.path(), &hashes).is_err()
                        || !review::sha256_file(&exe).is_ok_and(|sha| sha == editor)
                    {
                        return None;
                    }
                    let name = logs.file_name()?.to_str()?;
                    let record = rejected::capture(id, crate::db::now_ms(), head, &editor, name, &text)?;
                    Some((text, record))
                })();
                if let Some((text, record)) = history {
                    if archive_log(&text, &log).is_ok() {
                        let _ = self.db.meta_set(&rejected::key(id), &record);
                    }
                    bail!("{stage} failed with compiler diagnostics. See {}", stream.display());
                }
            }
            if !status.success() {
                let issue = archive::regular(&xml).ok()
                    .and_then(|_| fs::read_to_string(&xml).ok())
                    .as_deref()
                    .and_then(suite_issue)
                    .map(|reason| format!(" {reason}"))
                    .unwrap_or_default();
                let exhausted = fs::metadata(&stream)
                    .is_ok_and(|info| info.len() <= 2 * 1024 * 1024)
                    && fs::read_to_string(&stream).is_ok_and(|log| {
                        log.contains("ENOSPC")
                            || log.to_ascii_lowercase().contains("no space left on device")
                    });
                if exhausted {
                    return Err(anyhow::Error::new(storage::Hold { needed })
                        .context(format!("{stage} ran out of storage. See {}", stream.display())));

                }
                check_failed_runner(&stream)?;
                bail!("{stage} failed ({status}).{issue} See {}", stream.display());
            }
            archive::regular(&stream)?;
            let sealed_log = seal_log(&stream, &log).map_err(|error| storage::classify_io(error, needed))?;
            let (result, xml, deferred) = if key == "compile" {
                (
                    required.compile_summary(),
                    None,
                    required.external.iter().cloned().collect::<Vec<_>>(),
                )
            } else {
                archive::regular(&xml)?;
                let text = fs::read_to_string(&xml)
                    .map_err(|error| storage::classify_io(error.into(), needed))?;
                if key == "edit-mode" {
                    if let Some(review) = &required.review {
                        review.check_titles(&text)?;
                    }
                }
                let assessed = suite(&text, required.names.get(key)).with_context(|| {
                    format!("{stage} verification incomplete. See {}", xml.display())
                })?;
                (
                    assessed.summary,
                    Some(crate::phone_assets::digest(&text)),
                    assessed.deferred,
                )
            };
            unchanged(dir.path(), &hashes)?;
            dir.ensure_current()?;
            let compiler_context = if capture {
                let (hash,graph)=context::capture(dir.path(),&logs)?;
                dir.ensure_current()?;
                if task.is_none(){
                    if let Some(report)=crate::code_health::guardrails::gate::check_context(&self.paths.root,base,head,&graph)? {
                        self.db.meta_set(&format!("architecture-context:{id}"),&serde_json::to_string(&report)?)?;
                        if report.inconclusive_symbols>0{
                            self.log(Level::Warn,"architecture",format!("{id} · {} symbol checks inconclusive. The original findings remain in effect.",report.inconclusive_symbols));
                        }
                        ensure!(report.blocking.is_empty(),"Unity target context revealed an architecture violation. {}",report.summary());
                    }
                }
                Some(hash)
            } else {None};
            self.log(
                if deferred.is_empty() {
                    Level::Info
                } else {
                    Level::Warn
                },
                "verification",
                format!("{id} · {stage} · {result}"),
            );
            for item in deferred.iter().take(12) {
                self.log(
                    Level::Warn,
                    "verification",
                    format!(
                        "{id} · Deferred · {}",
                        item.chars()
                            .filter(|c| !c.is_control())
                            .take(380)
                            .collect::<String>()
                    ),
                );
            }
            if key == "compile" && deferred.is_empty() {
                if let Some(lease) = lease {
                    lease.compiled(head)?;
                    // Give the woken scheduler a turn while this source lease
                    // is still live, even when the next check returns at once.
                    tokio::task::yield_now().await;
                }
            }
            runs.push(Run {
                head: head.into(),
                stage: stage.into(),
                editor: editor.clone(),
                result,
                deferred: deferred.len(),
                archive: logs
                    .file_name()
                    .and_then(|s| s.to_str())
                    .context("Invalid verification directory")?
                    .to_owned(),
                log: sealed_log,
                context: compiler_context,
                xml,
            });
            report.pop();
            report.extend(runs.last().and_then(super::merge_checks::Stage::finished));
        }
        if let Some(key) = key {
            self.verify_tool(id, &runs, base, head)?;
            self.db.meta_set(&key, &serde_json::to_string(&runs)?)?;
        }
        Ok(runs)
    }
    /// Load on the review worker only. A prior failed compilation can never
    /// supply a CheckedMerge, replace its checks or block a current decision.
    pub fn checked_merge_review(
        &self,
        id: &str,
    ) -> Result<(CheckedMerge, Option<QuickCompileHistory>)> {
        let target = self.checked_merge_target(id)?;
        let history = target
            .checks
            .iter()
            .find(|r| r.stage == "Compile" && r.result.starts_with("Passed") && r.results_sha256.is_none())
            .filter(|_| self.is_quick_edit(id))
            .and_then(|run| {
                let raw = self.db.meta_get(&rejected::key(id)).ok()??;
                let current = rejected::Current {
                    idea: id,
                    checked_ms: target.checked_ms,
                    base: &target.base,
                    head: &target.head,
                    editor: &run.editor_sha256,
                    log: &run.log_sha256,
                };
                current.prior(&self.paths.studio_dir(), &raw)
            });
        Ok((target, history))
    }

    pub(super) fn verify_tool(&self, id: &str, runs: &[Run], base: &str, head: &str) -> Result<()> {
        let required = self.required_runs(id, None, base, head)?;
        let stages = required.checked_stages(runs)?;
        if runs.is_empty() {
            return Ok(());
        }
        let hash = review::sha256_file(&self.verification_editor(id)?)?;
        for (run, (key, name)) in runs.iter().zip(stages) {
            ensure!(
                run.head == head
                    && run.editor == hash
                    && run.archive == runs[0].archive,
                "Evidence belongs to another editor, revision or verification run"
            );
            let dir = archive::run(&self.paths.root, head, &run.archive)?;
            let log = dir.join(format!("{name}.log"));
            archive::regular(&log)?;
            ensure!(
                review::sha256_file(&log).is_ok_and(|h| h == run.log),
                "Missing or changed {name} log. Recheck the merge."
            );
            if let Some(expected)=&run.context {
                archive::regular(&dir.join("CompilerContext.json"))?;
                ensure!(key=="compile" && review::sha256_file(&dir.join("CompilerContext.json")).is_ok_and(|h|h==*expected),
                    "Missing or changed Unity compiler context");
            }
            if key == "compile" {
                ensure!(
                    run.result == required.compile_summary()
                        && run.deferred == required.external.len()
                        && run.xml.is_none(),
                    "Incomplete compile evidence"
                );
            } else {
                let xml = dir.join(format!("{name}.xml"));
                archive::regular(&xml)?;
                let text = fs::read_to_string(&xml)
                    .with_context(|| format!("Missing {name} results. Recheck the merge."))?;
                if key == "edit-mode" {
                    if let Some(review) = &required.review {
                        review.check_titles(&text)?;
                    }
                }
                let assessed = suite(&text, required.names.get(key))?;
                ensure!(
                    run.xml.as_deref() == Some(crate::phone_assets::digest(&text).as_str())
                        && assessed.summary == run.result
                        && assessed.deferred.len() == run.deferred,
                    "Changed {name} evidence. Recheck the merge."
                );
            }
        }
        Ok(())
    }
}
#[cfg(any(test, all(debug_assertions, feature = "quick-compile-lab")))]
mod quick_compile;
#[cfg(all(not(test), debug_assertions, feature = "quick-compile-lab"))]
pub use quick_compile::{start_active_quick_review, ActiveQuickReview};
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn late_compiler_shutdown_does_not_replace_or_modify_verified_bytes()->Result<()> {
        let dir=tempfile::tempdir()?;
        let source=dir.path().join("EditMode.runner.log");
        let archive=dir.path().join("EditMode.log");
        fs::write(&source,"Editor passed\n")?;
        let mut child=fs::OpenOptions::new().append(true).open(&source)?;
        let ipc=dir.path().join("bee.runner.log");
        fs::write(&ipc, "invalid length for use with domain sockets on this platform. Scripts have compiler errors.")?;
        let failure = check_failed_runner(&ipc).unwrap_err().context("Compile failed");
        assert!(matches!(failure.downcast_ref::<Interrupted>(), Some(Interrupted::SocketLimit(_))));
        assert!(seal_log(&ipc, &archive).unwrap_err().to_string().contains("IPC path"));
        let digest=seal_log(&source,&archive)?;
        writeln!(child,"VB/C# compiler server shut down successfully.")?;
        assert_eq!(review::sha256_file(&archive)?,digest);
        assert_ne!(review::sha256_file(&source)?,digest);
        assert!(seal_log(&source,&archive).is_err());
        fs::write(&archive,"changed")?;
        assert_ne!(review::sha256_file(&archive)?,digest);
        fs::write(&source,"error CS1234: build failed")?;
        let failure = seal_log(&source,&dir.path().join("failed.log")).unwrap_err();
        assert!(failure.downcast_ref::<Interrupted>().is_none());
        Ok(())
    }
    #[test]
    fn scratch_estimate_counts_pinned_large_files() -> Result<()> {
        let tmp = crate::worktree::tests::init_repo();
        let root = tmp.path();
        let repo = Repository::open(root)?;
        let data = vec![42u8; 4096];
        let hash = crate::phone_assets::digest(&"*".repeat(data.len()));
        let storage = repo.commondir().join("lfs/objects").join(&hash[..2]).join(&hash[2..4]);
        fs::create_dir_all(&storage)?;
        fs::write(storage.join(&hash), &data)?;
        let pointer = format!("version https://git-lfs.github.com/spec/v1\noid sha256:{hash}\nsize {}\n", data.len());
        let (_, actual, size) = cached_lfs(repo.commondir(), pointer.as_bytes(), "Assets/large.bin")?.unwrap();
        assert_eq!(actual, hash);
        assert_eq!(size, data.len() as u64);
        fs::write(storage.join(&hash), b"wrong length")?;
        assert!(cached_lfs(repo.commondir(), pointer.as_bytes(), "Assets/large.bin").is_err());
        Ok(())
    }

    #[test]
    fn verification_exports_only_pinned_test_inputs_and_detects_drift() -> Result<()> {
        let repo = crate::worktree::tests::init_repo();
        let root = repo.path();
        const REPLAY: &str = "Tests/Replays/session/replay.json";
        const DEFINITION: &str = "Design/levels/boss/definition.json";
        for (path, contents) in [
            (
                "ProjectSettings/ProjectVersion.txt",
                "m_EditorVersion: 6000.0.0f1",
            ),
            (REPLAY, "pinned"),
            (DEFINITION, r#"{"version":1}"#),
            ("Tests/Fixtures/expected.bin", "fixture"),
            ("Docs/private.txt", "not a test input"),
        ] {
            let target = root.join(path);
            fs::create_dir_all(target.parent().unwrap())?;
            fs::write(target, contents)?;
        }
        let head = crate::worktree::commit_all(root, "pin fixtures")?.unwrap();
        fs::write(root.join(REPLAY), "newer commit")?;
        crate::worktree::commit_all(root, "advance branch")?;
        fs::write(root.join(REPLAY), "local edit")?;
        fs::write(root.join(DEFINITION), r#"{"version":2}"#)?;
        fs::write(root.join("Tests/local.json"), "untracked")?;

        let (dir, hashes, _) = export_using_cache(root, &head, None, 0, true)?;
        let copy = dir.path();
        let replay = copy.join(REPLAY);
        assert_eq!(fs::read(&replay)?, b"pinned");
        let definition = copy.join(DEFINITION);
        assert_eq!(fs::read_to_string(&definition)?, r#"{"version":1}"#);
        assert_eq!(
            fs::read(copy.join("Tests/Fixtures/expected.bin"))?,
            b"fixture"
        );
        assert!(!copy.join("Tests/local.json").exists());
        assert!(!copy.join("Docs").exists());
        unchanged(copy, &hashes)?;
        fs::write(&definition, r#"{"version":3}"#)?;
        assert!(unchanged(copy, &hashes).is_err());
        fs::write(&definition, r#"{"version":1}"#)?;

        let extra = copy.join("Tests/Replays/extra.json");
        fs::write(&extra, "untracked")?;
        assert!(unchanged(copy, &hashes).is_err());
        fs::remove_file(extra)?;
        fs::write(&replay, "altered")?;
        assert!(unchanged(copy, &hashes).is_err());
        fs::remove_file(&replay)?;
        assert!(unchanged(copy, &hashes).is_err());
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn verification_rejects_linked_test_inputs() -> Result<()> {
        use std::os::unix::fs::symlink;
        let repo = crate::worktree::tests::init_repo();
        let root = repo.path();
        fs::create_dir_all(root.join("ProjectSettings"))?;
        fs::write(root.join("ProjectSettings/ProjectVersion.txt"), "version")?;
        fs::create_dir_all(root.join("Tests/Replays"))?;
        fs::write(root.join("Tests/Replays/a.json"), "recording")?;
        let head = crate::worktree::commit_all(root, "regular fixture")?.unwrap();
        let (dir, hashes, _) = export_using_cache(root, &head, None, 0, true)?;
        fs::remove_dir_all(dir.path().join("Tests"))?;
        symlink(root.join("Tests"), dir.path().join("Tests"))?;
        assert!(unchanged(dir.path(), &hashes).is_err());

        symlink("../../.git/config", root.join("Tests/Replays/link"))?;
        let linked = crate::worktree::commit_all(root, "linked fixture")?.unwrap();
        assert!(export_using_cache(root, &linked, None, 0, true).is_err());
        Ok(())
    }

    #[test]
    fn generated_coverage_requires_new_cases_in_the_right_suite() -> Result<()> {
        let repo = crate::worktree::tests::init_repo();
        let root = repo.path();
        let play = root.join("Assets/Play");
        let edit = root.join("Assets/Edit");
        fs::create_dir_all(&play)?;
        fs::create_dir_all(&edit)?;
        fs::write(play.join("Play.asmdef"), r#"{"name":"Play"}"#)?;
        fs::write(
            edit.join("Edit.asmdef"),
            r#"{"name":"Edit","includePlatforms":["Editor"]}"#,
        )?;
        let path = play.join("Arena.cs");
        let before = "namespace Game { public class Arena { [Test] public void Existing() {} } }";
        fs::write(&path, before)?;
        let base = crate::worktree::commit_all(root, "existing test")?.unwrap();
        fs::write(
            &path,
            before.replace(
                "Existing() {}",
                "Existing() {} [UnityTest] public void Jump() {}",
            ),
        )?;
        fs::write(
            edit.join("Input.cs"),
            "public class Input { [TestCase(1)] public void Read(int a) {} }",
        )?;
        let head = crate::worktree::commit_all(root, "add tests")?.unwrap();
        fs::write(&path, before)?;
        let names = coverage_cases(root, &base, &head)?;
        assert_eq!(
            names["play-mode"],
            BTreeSet::from(["Game.Arena.Jump".into()])
        );
        assert_eq!(names["edit-mode"], BTreeSet::from(["Input.Read".into()]));
        let xml = r#"<test-run passed="1" total="1" skipped="0" failed="0" inconclusive="0" result="Passed"><test-case result="Passed" classname="Input" methodname="Read" name="Read(1)" fullname="Input.Read(1)"/></test-run>"#;
        assert!(suite(xml, names.get("edit-mode")).is_ok());
        assert!(suite(xml, names.get("play-mode")).is_err());
        assert!(suite(&xml.replace("Input", "Other"), names.get("edit-mode")).is_err());
        assert!(coverage_cases(root, &head, &head)?.is_empty());
        Ok(())
    }

    #[test]
    fn fixture_process() {
        if let (Some(log), Some(xml)) = (
            std::env::var_os("MAGS_FIXTURE_LOG"),
            std::env::var_os("MAGS_FIXTURE_XML"),
        ) {
            assert!(Path::new("ProjectSettings/ProjectVersion.txt").exists());
            if Path::new(quick_compile::MARKER).try_exists().unwrap() {
                quick_compile::compile_export(Path::new(&log)).unwrap();
                return;
            }
            fs::write(log, "Compilation completed successfully").unwrap();
            if Path::new(&xml).ends_with("PlayMode.xml") && Path::new("Tests/Peer.txt").exists() {
                fs::write(xml, r#"<test-run passed="1" total="2" skipped="1" failed="0" inconclusive="0" result="Skipped:Ignored"><test-case result="Passed" name="Fixture"/><test-case result="Skipped" name="Peer"><reason><message>Requires the opt-in independent process runner.</message></reason></test-case></test-run>"#).unwrap();
            } else {
                fs::write(xml,r#"<test-run passed="1" total="1" skipped="0" failed="0" inconclusive="0" result="Passed"><test-case result="Passed" name="Fixture"/></test-run>"#).unwrap();
            }
        }
    }
    #[tokio::test]
    async fn the_inspected_log_survives_a_late_writer_and_cannot_be_resealed() -> Result<()> {
        let root = tempfile::tempdir()?;
        let writer = root.path().join("active");
        let archive = root.path().join("Compile.log");
        assert!(seal_log(&writer, &archive).is_err());
        assert!(!archive.exists());
        let mut live = fs::File::create_new(&writer)?;
        live.write_all(b"Compile completed")?;
        let seen = seal_log(&writer, &archive)?;
        live.write_all(b"\nClosing helper")?;
        assert_ne!(review::sha256_file(&writer)?, seen);
        assert_eq!(review::sha256_file(&archive)?, seen);
        assert!(seal_log(&writer, &archive).is_err());
        assert_eq!(review::sha256_file(&archive)?, seen);
        Ok(())
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn reject_linked_compiler_output() -> Result<()> {
        let root = tempfile::tempdir()?;
        let writer = root.path().join("active");
        let archive = root.path().join("Compile.log");
        fs::write(root.path().join("other"), "old")?;
        std::os::unix::fs::symlink(root.path().join("other"), &writer)?;
        assert!(seal_log(&writer, &archive).is_err());
        assert!(!archive.exists());
        Ok(())
    }

    #[tokio::test]
    async fn automatic_handback_keeps_feature_acceptance_on_the_parent() -> Result<()> {
        use crate::blueprint::{TaskContract, TestSpec};
        let dir = crate::worktree::tests::init_repo();
        let (tx, _rx) = crate::events::channel();
        let s = Studio::open(dir.path(), StudioConfig::default(), tx).await?;
        let mut bp = crate::blueprint::tests::sample();
        bp.assets.clear();
        bp.tasks.truncate(1);
        bp.tasks[0].contract = TaskContract {
            targets: vec!["Assets/_Project/Scripts/A.cs".into()],
            checks: vec!["edit-mode".into()], ..Default::default()
        };
        let mut review = bp.tasks[0].clone();
        review.id = "review-core".into();
        review.deps = vec!["core".into()];
        review.contract = TaskContract { read_only: true, ..Default::default() };
        let mut next = bp.tasks[0].clone();
        next.id = "downstream".into();
        next.deps = vec![review.id.clone()];
        bp.tasks.extend([review, next]);
        bp.test_plan = vec![TestSpec {
            kind: "play-mode".into(), name: "Downstream scenario".into(), asserts: "Must run on parent".into()
        }];
        let parent = s.db.create_idea("Feature", "Test", "Full-Feature", None)?;
        let id = s.db.create_idea("Repair", "Test", "Full-Feature", Some("producer-repair"))?;
        let mut child = manifest::review_repair_fixture(&bp, "core", "review-core", "geometry")?;
        assert!(child.test_plan.is_empty());
        assert_eq!(child.tasks[0].contract, bp.tasks[0].contract);
        assert_eq!(child.tasks[1].contract, bp.tasks[1].contract);
        child.test_plan = bp.test_plan.clone(); // bytes saved by the old generator
        for (key, plan) in [(&parent, &bp), (&id, &child)] {
            s.db.set_blueprint(key, plan)?;
            s.db.set_gate(key, GateState::Approved)?;
            s.worktrees.ensure_integration_branch(key)?;
            s.bind_plan(key, plan)?;
        }
        let base = Repository::open(dir.path())?.head()?.peel_to_commit()?.id().to_string();
        let request = format!("review-repair-v1:{parent}:review-core:{base}");
        let evidence = serde_json::json!({"producer":"core","review":"review-core","commit":base,
            "plan":planning::digest(&bp)?, "finding":"geometry","heldDependents":{"downstream":5}}).to_string();
        let revision = planning::digest(&child)?;
        let link = serde_json::json!({"parent":parent,"review":"review-core","producer":"core",
            "request":request,"commit":base,"blueprint":revision,"evidence":planning::digest(&evidence)?});
        let approval = format!("repair-return-approval-v1:{id}");
        s.db.meta_set(&request, &evidence)?;
        s.db.meta_set(&format!("repair-draft-for:{request}"), &id)?;
        s.db.meta_set(&format!("repair-draft-link:{id}"), &link.to_string())?;
        s.db.meta_set(&approval, &format!("automatic:{revision}"))?;
        let requirements = |key: &str| s.required_runs(key, None, &base, &base);
        let handoff = requirements(&id)?;
        assert!(handoff.names.is_empty());
        assert!(handoff.external.contains(&format!("Parent {parent} · play-mode · Downstream scenario")));
        assert_eq!(handoff.stages, BTreeSet::from(["compile".into(),"edit-mode".into(),"play-mode".into()]));
        assert!(requirements(&parent)?.names["play-mode"].contains("Downstream scenario"));
        assert!(s.require_upstream_merges(&id).is_err());
        s.db.meta_set(&approval, &format!("manual:{revision}"))?;
        assert!(requirements(&id)?.names["play-mode"].contains("Downstream scenario"));
        s.db.meta_set(&approval, &format!("automatic:{revision}"))?;
        s.db.meta_set(&request, &(evidence.clone() + " "))?;
        assert!(requirements(&id).is_err());
        s.db.meta_set(&request, &evidence)?;
        bp.test_plan.clear();
        s.db.set_blueprint(&parent, &bp)?;
        assert!(requirements(&id).is_err());
        s.db.meta_delete(&format!("repair-draft-link:{id}"))?;
        assert!(s.require_upstream_merges(&id).is_err());
        s.shutdown().await;
        Ok(())
    }

    #[tokio::test]
    async fn required_run_cannot_disappear_or_be_substituted() -> Result<()> {
        let dir = crate::worktree::tests::init_repo();
        fs::create_dir_all(dir.path().join("ProjectSettings"))?;
        fs::write(
            dir.path().join("ProjectSettings/ProjectVersion.txt"),
            "m_EditorVersion: 6000.0.0f1",
        )?;
        let head = crate::worktree::commit_all(dir.path(), "fixture project")?.unwrap();
        let mut cfg = StudioConfig::default();
        cfg.unity.version = "fixture-runner".into();
        cfg.unity.allow_batch = false;
        let (tx, _) = crate::events::channel();
        let s = Studio::open(dir.path(), cfg, tx).await?;
        let id = s.db.create_idea("test", "test", "feature", None)?;
        assert!(s.verify_tool(&id, &[], &head, &head).is_err());
        s.worktrees.ensure_integration_branch(&id)?;
        let error = s.verify_runs(&id, None, &head, &head).await.unwrap_err();
        assert!(error.to_string().contains("Waiting for Unity verification"));
        let pending = s.executable_wait(&id)?.context("No persisted Unity wait")?;
        assert_eq!(pending.base, head);
        assert_eq!(pending.head, head);
        assert_eq!(pending.workflow_pin, s.phone_pin(&id)?);
        s.cfg.write().unity.allow_batch = true;
        let runs = s.verify_runs(&id, None, &head, &head).await?;
        assert!(s.executable_wait(&id)?.is_none());
        s.verify_tool(&id, &runs, &head, &head)?;
        let cached = s.verify_runs(&id, None, &head, &head).await?;
        assert_eq!(cached[0].archive, runs[0].archive);
        let log = s
            .paths
            .studio_dir()
            .join("verification")
            .join(&head)
            .join(&runs[0].archive)
            .join("Compile.log");
        fs::write(&log, "other log")?;
        assert!(s.verify_tool(&id, &runs, &head, &head).is_err());
        let refreshed = s.verify_runs(&id, None, &head, &head).await?;
        assert_ne!(refreshed[0].archive, runs[0].archive);
        fs::remove_file(log)?;
        assert!(s.verify_tool(&id, &runs, &head, &head).is_err());
        s.shutdown().await;
        Ok(())
    }

    #[tokio::test]
    async fn final_gate_binds_declared_fixtures_full_suite_and_missing_peers() -> Result<()> {
        use crate::blueprint::{quick_edit_blueprint, TestSpec};
        use crate::worktree::commit_all;
        use serde_json::Value;

        let dir = crate::worktree::tests::init_repo();
        let version = dir.path().join("ProjectSettings/ProjectVersion.txt");
        let peer = dir.path().join("Tests/Peer.txt");
        fs::create_dir_all(version.parent().unwrap())?;
        fs::create_dir_all(peer.parent().unwrap())?;
        fs::write(&version, "version")?;
        let base = commit_all(dir.path(), "missing declared fixture")?.unwrap();
        fs::write(&peer, "")?;
        let empty = commit_all(dir.path(), "empty declared fixture")?.unwrap();
        fs::write(&peer, "independent observer required")?;
        let head = commit_all(dir.path(), "pinned fixture")?.unwrap();
        fs::remove_file(&version)?;
        let removed = commit_all(dir.path(), "lost Unity version")?.unwrap();
        let mut cfg = StudioConfig::default();
        cfg.unity.version = "fixture-runner".into();
        cfg.unity.allow_batch = true;
        let (tx, _) = crate::events::channel();
        let studio = Studio::open(dir.path(), cfg, tx).await?;
        let id = studio.db.create_idea("test", "test", "feature", None)?;
        let mut bp = quick_edit_blueprint("QA result: PASS");
        bp.tasks[0].role = Role::QaTelemetry;
        bp.tasks[0].id = "qa".into();
        bp.tasks[0].contract.required_files = vec!["Tests/Peer.txt".into()];
        bp.tasks[0].contract.checks = vec!["independent-peers".into()];
        for name in ["Fixture", "PlayMode tests"] {
            bp.test_plan.push(TestSpec {
                kind: "play-mode".into(),
                name: name.into(),
                asserts: "all pass".into(),
            });
        }
        studio.db.set_blueprint(&id, &bp)?;
        for invalid in [&base, &empty] {
            let error = studio
                .verify_runs(&id, None, &base, invalid)
                .await
                .unwrap_err();
            assert!(error.to_string().contains("Tests/Peer.txt"), "{error:#}");
        }
        let issue = studio
            .verify_runs(&id, None, &base, &removed)
            .await
            .unwrap_err();
        assert!(issue.to_string().contains("ProjectVersion.txt"));
        let runs = studio.verify_runs(&id, None, &base, &head).await?;
        assert_eq!(runs.len(), 3);
        let review = |runs: &[Run]| studio.acceptance(&id, runs, &base, &head, "fixture", true);
        assert!(review(&runs[..2])
            .unwrap_err()
            .to_string()
            .contains("PlayMode"));
        let trust = tempfile::tempdir()?;
        fs::create_dir(trust.path().join("qa"))?;
        fs::write(trust.path().join("qa/trust-v1.json"), "{}")?;
        let previous = TEST_QA_DATA.with(|d| d.replace(Some(trust.path().to_path_buf())));
        let rejected = review(&runs).unwrap_err();
        let arrived = studio.signed_qa_arrived(&id, &head, &runs, "fixture");
        TEST_QA_DATA.with(|d| d.replace(previous));
        assert!(!rejected.is::<WaitingForSignatures>());
        let key = format!("qa-acceptance-v1:{id}");
        let report: Value = serde_json::from_str(&studio.db.meta_get(&key)?.unwrap())?;
        assert_eq!(report["head"], head);
        assert_eq!(report["checks"][2]["outcome"], "skipped");
        assert_eq!(report["checks"][3]["stage"], "independent-peers");
        assert_eq!(report["checks"][3]["outcome"], "blocked");
        assert!(report["missing"][0].as_str().unwrap().contains("Peer"));
        assert!(report["missing"][1]
            .as_str()
            .unwrap()
            .contains("host evidence"));
        assert!(!arrived?);
        // A narrower plan can retain an unrelated deferral. It still must
        // prove the exact named method, never a stale name or a status string.
        bp.tasks[0].contract.checks.clear();
        bp.test_plan.pop();
        studio.db.set_blueprint(&id, &bp)?;
        studio.verify_tool(&id, &runs, &base, &head)?;
        review(&runs)?.recheck(dir.path())?;

        // Even if the archived digest and declared counts agree with the
        // replacement XML, two records of one test are not two executions.
        let mut duplicate = runs.clone();
        let staged = duplicate.iter_mut().find(|run| run.stage == "EditMode").unwrap();
        let evidence = archive::run(dir.path(), &head, &staged.archive)?.join("EditMode.xml");
        let original = fs::read_to_string(&evidence)?;
        let repeated = original
            .replace(r#"passed="1" total="1""#, r#"passed="2" total="2""#)
            .replace("</test-run>", r#"<test-case result="Passed" name="Fixture"/></test-run>"#);
        fs::write(&evidence, &repeated)?;
        staged.result = "2 passed".into();
        staged.xml = Some(crate::phone_assets::digest(&repeated));
        assert!(studio.verify_tool(&id, &duplicate, &base, &head)
            .unwrap_err().to_string().contains("Duplicate Unity test"));
        assert!(review(&duplicate).unwrap_err().to_string().contains("Duplicate Unity test"));
        fs::write(&evidence, original)?;
        review(&runs)?.recheck(dir.path())?;
        bp.test_plan[0].name = "MissingFixtureCase".into();
        studio.db.set_blueprint(&id, &bp)?;
        assert!(studio
            .verify_tool(&id, &runs, &base, &head)
            .unwrap_err()
            .to_string()
            .contains("MissingFixtureCase"));
        studio.shutdown().await;
        Ok(())
    }

    #[tokio::test]
    async fn task_and_final_rechecks_keep_external_tests_visible_and_bound() -> Result<()> {
        use crate::blueprint::{quick_edit_blueprint, TestSpec};
        let dir = crate::worktree::tests::init_repo();
        fs::create_dir_all(dir.path().join("ProjectSettings"))?;
        fs::write(
            dir.path().join("ProjectSettings/ProjectVersion.txt"),
            "version",
        )?;
        fs::create_dir_all(dir.path().join("Tests"))?;
        fs::write(dir.path().join("Tests/Peer.txt"), "external test")?;
        let head = crate::worktree::commit_all(dir.path(), "pin test inputs")?.unwrap();
        let mut cfg = StudioConfig::default();
        cfg.unity.version = "fixture-runner".into();
        let (tx, _) = crate::events::channel();
        let s = Studio::open(dir.path(), cfg, tx).await?;
        let id = s.db.create_idea("test", "test", "feature", None)?;
        let mut bp = quick_edit_blueprint("test");
        bp.tasks[0].role = Role::QaTelemetry;
        for (kind, name) in [
            ("play-mode", "Fixture"),
            ("play-mode", "Peer"),
            ("input-replay", "Native device"),
            ("profiler", "GPU timing"),
        ] {
            bp.test_plan.push(TestSpec {
                kind: kind.into(),
                name: name.into(),
                asserts: "".into(),
            });
        }
        s.db.set_blueprint(&id, &bp)?;
        let task = s
            .verify_runs(&id, Some(&bp.tasks[0].id), &head, &head)
            .await?;
        let mut runs = s.verify_runs(&id, None, &head, &head).await?;
        for set in [&task, &runs] {
            assert_eq!(
                set.iter().map(|r| r.deferred).collect::<Vec<_>>(),
                [2, 0, 1]
            );
            assert_eq!(set[2].result, "1 passed · 1 deferred");
            let rejected=s.acceptance(&id,set,&head,&head,"fixture",true).unwrap_err().to_string();
            assert!(rejected.contains("Peer") && rejected.contains("Skipped"),"{rejected}");
        }
        let cached = s.verify_runs(&id, None, &head, &head).await?;
        assert_eq!(cached[0].archive, runs[0].archive);
        runs[2].deferred = 0;
        assert!(s.verify_tool(&id, &runs, &head, &head).is_err());
        runs[2].deferred = 1;
        s.verify_tool(&id, &runs, &head, &head)?;
        let xml = s
            .paths
            .studio_dir()
            .join("verification")
            .join(&head)
            .join(&runs[2].archive)
            .join("PlayMode.xml");
        let original = fs::read_to_string(&xml)?;
        fs::write(
            &xml,
            original.replace("independent process runner", "external runner"),
        )?;
        assert!(s.verify_tool(&id, &runs, &head, &head).is_err());
        bp.test_plan[1].kind = "unknown-check".into();
        s.db.set_blueprint(&id, &bp)?;
        assert!(s.required_runs(&id, None, &head, &head).is_err());
        s.shutdown().await;
        Ok(())
    }
    #[test]
    fn skipped_and_failed_cases_are_actionable_and_never_green() {
        let skipped = r#"<test-run result="Skipped:Ignored" total="2" passed="1" failed="0" skipped="1" inconclusive="0"><test-case result="Passed" name="Normal"/><test-case result="Skipped" fullname="Game.Peer"><reason><message>Needs a runner</message></reason></test-case></test-run>"#;
        let issue = suite(skipped, None).unwrap_err().to_string();
        assert!(issue.contains("Game.Peer") && issue.contains("Needs a runner"));
        let failed = r#"<test-run><test-case name="Optional" result="Skipped"/><test-case result="Failed" name="Replay"><failure><message>Missing file</message></failure></test-case></test-run>"#;
        assert!(suite(failed, None)
            .unwrap_err()
            .to_string()
            .contains("Replay"));
        assert!(suite("<test-run/>", None).is_err());
    }

    #[test]
    fn green_but_unrelated_suite_is_not_proof() {
        let xml = r#"<test-run passed="1" total="1" skipped="0" failed="0" inconclusive="0" result="Passed"><test-case result="Passed" name="OldTest"/></test-run>"#;
        assert!(suite(xml, Some(&BTreeSet::from(["NewTest".to_owned()]))).is_err());
        assert!(suite(xml, Some(&BTreeSet::from(["OldTest".to_owned()]))).is_ok());
    }
}


#[derive(Serialize, Deserialize)]
struct SavedVerification {
    head: String,
    input: String,
    summary: String,
}

impl Studio {
    fn saved_verification_key(idea: &str, task: &str) -> String {
        format!("saved-verification-v1:{idea}:{task}")
    }

    pub(super) async fn finish_or_wait_for_verification(
        &self, idea: &str, node: &crate::dag::TaskNode, checkout: &Path, summary: &str,
    ) -> Result<TaskStatus> {
        if self.execution_plan(idea)?.is_none() {
            self.seal_delivery(idea, node, checkout, summary).await?;
            return Ok(TaskStatus::Done);
        }
        let key = Self::saved_verification_key(idea, &node.id);
        let input = self.db.meta_get(&format!("inputs-v1:{idea}:{}", node.id))?
            .context("Missing input receipt before verification")?;
        let head = worktree::git(checkout, &["rev-parse", "HEAD"])?.trim().to_owned();
        let saved = SavedVerification {
            head,
            input: crate::phone_assets::digest(&input),
            summary: summary.to_owned(),
        };
        self.db.meta_set(&key, &serde_json::to_string(&saved)?)?;
        self.check_saved_output(idea, node, checkout, &saved).await
    }

    pub(super) async fn resume_saved_verification(
        &self, idea: &str, node: &crate::dag::TaskNode,
    ) -> Result<Option<TaskStatus>> {
        let Some(raw) = self.db.meta_get(&Self::saved_verification_key(idea, &node.id))? else {
            return Ok(None);
        };
        let saved: SavedVerification = serde_json::from_str(&raw)?;
        let (checkout, _) = self.task_checkout(idea, node)?;
        self.check_saved_output(idea, node, &checkout, &saved).await.map(Some)
    }

    async fn check_saved_output(
        &self, idea: &str, node: &crate::dag::TaskNode, checkout: &Path, saved: &SavedVerification,
    ) -> Result<TaskStatus> {
        ensure!(self.execution_plan(idea)?.is_some(), "Saved verification has no active plan");
        let input = self.db.meta_get(&format!("inputs-v1:{idea}:{}", node.id))?
            .context("Missing saved verification input")?;
        let (_, branch) = self.task_checkout(idea, node)?;
        ensure!(
            crate::phone_assets::digest(&input) == saved.input
                && worktree::git(checkout, &["rev-parse", "HEAD"])?.trim() == saved.head
                && worktree::git(checkout, &["branch", "--show-current"])?.trim() == branch
                && worktree::git(checkout, &["status", "--porcelain", "--untracked-files=all"])?.is_empty(),
            "Saved verification input changed. Review the checkpoint before continuing."
        );
        match self.seal_delivery(idea, node, checkout, &saved.summary).await {
            Ok(()) => Ok(TaskStatus::Done),
            Err(error) => {
                let Some(hold) = error.downcast_ref::<storage::Hold>() else {
                    if error.downcast_ref::<Interrupted>().is_none() {
                        self.db.meta_delete(&Self::saved_verification_key(idea, &node.id))?;
                    }
                    return Err(error);
                };
                self.db.defer_active_worker(idea, &node.id, &hold.to_string(), crate::db::now_ms(), node.status)?;
                Ok(TaskStatus::Pending)
            }
        }
    }
}
