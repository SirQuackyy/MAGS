//! Run executable contracts against repository objects, never an agent's checkout.
//! Results are scoped to an exact commit and retained outside the exported project.
use super::*;
pub(super) mod storage;
mod suite;
// v5 seals Unity's console evidence at exit. Legacy failures can be
// checked once on this verifier without re-running the producing tasks.
pub(super) const POLICY: &str = "unity-verified-v5";
use anyhow::ensure;
use git2::Repository;
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    io::Write,
    process::Stdio,
};
pub(super) use suite::{assess as suite, Assessment};

#[derive(Debug, Serialize, Deserialize, Clone)]
pub(super) struct Run {
    pub(super) stage: String,
    head: String,
    editor: String,
    archive: String,
    log: String,
    xml: Option<String>,
    pub(super) result: String,
    #[serde(default, skip_serializing_if = "is_zero")]
    pub(super) deferred: usize,
}
/// Unity's compiler and ILPP children may keep an inherited log descriptor
/// after the editor exits. Preserve the complete live stream for diagnosis,
/// but bind proof to exactly the bytes the verifier read at successful exit.
fn seal_log(stream:&Path, archived:&Path) -> Result<String> {
    use std::fs::OpenOptions;
    let text=fs::read_to_string(stream)?;
    ensure!(!text.trim().is_empty() && !text.contains("error CS")
        && !text.contains("Scripts have compiler errors"),
        "Compiler failure or missing log in {}",stream.display());
    let mut f=OpenOptions::new().create_new(true).write(true).open(archived)?;
    f.write_all(text.as_bytes())?;
    f.sync_all()?;
    let digest=crate::phone_assets::digest(&text);
    ensure!(review::sha256_file(archived)?==digest, "Changed archived log");
    Ok(digest)
}

fn is_zero(n: &usize) -> bool {
    *n == 0
}
#[derive(Default)]
struct Required {
    external: BTreeSet<String>,
    stages: BTreeSet<String>,
    names: BTreeMap<String, BTreeSet<String>>,
}
impl Required {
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
    project_graph::UNITY_ROOTS.into_iter().chain(["Tests"])
}

fn export(root: &Path, head: &str) -> Result<(tempfile::TempDir, BTreeMap<String, String>, u64)> {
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
    let needed = storage::required_space(bytes, files.len());
    let dir = storage::select_scratch(needed)?;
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
            let target = dir.path().join(&path);
            fs::create_dir_all(target.parent().unwrap())?;
            let b = repo.find_blob(oid)?;
            let mut f = fs::File::create_new(&target)?;
            if b.content()
                .starts_with(b"version https://git-lfs.github.com/spec/v1\n")
            {
                let sha = std::str::from_utf8(b.content())?
                    .lines()
                    .find_map(|s| s.strip_prefix("oid sha256:"))
                    .filter(|h| h.len() == 64 && h.bytes().all(|c| c.is_ascii_hexdigit()))
                    .context("Invalid LFS hash")?;
                let p = repo
                    .commondir()
                    .join("lfs/objects")
                    .join(&sha[..2])
                    .join(&sha[2..4])
                    .join(sha);
                std::io::copy(
                    &mut fs::File::open(p)
                        .with_context(|| format!("Missing cached LFS content for {path}"))?,
                    &mut f,
                )?;
                drop(f);
                ensure!(
                    review::sha256_file(&target)? == sha,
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
    let hashes = write_files.map_err(|e| if storage::disk_full(&e) {
        storage::Hold { needed }.into()
    } else {
        e
    })?;
    Ok((dir, hashes, needed))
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

impl Studio {
    fn verification_editor(&self, id: &str) -> Result<PathBuf> {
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
                    required.add(c)?;
                }
            }
            if task.is_none() || qa {
                for t in &bp.test_plan {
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
                    if !matches!(
                        (t.kind.as_str(), t.name.as_str()),
                        ("edit-mode", "EditMode tests") | ("play-mode", "PlayMode tests")
                    ) {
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
            let project = Repository::open(&self.paths.root)?
                .find_commit(head.parse()?)?
                .tree()?
                .get_path(Path::new("ProjectSettings/ProjectVersion.txt"))
                .is_ok();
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
        Ok(required)
    }
    pub(super) async fn verify_runs(
        &self,
        id: &str,
        task: Option<&str>,
        base: &str,
        head: &str,
    ) -> Result<Vec<Run>> {
        let required = self.required_runs(id, task, base, head)?;
        if required.stages.is_empty() {
            return Ok(vec![]);
        }
        let cfg = self.config().unity;
        ensure!(cfg.allow_batch,"Required Unity validation is disabled. Enable batch validation to verify this revision.");
        let exe = self.verification_editor(id)?;
        let editor = review::sha256_file(&exe)?;
        let mut runs = vec![];
        let _lease = crate::unity::verification_slot().await?;
        ensure!(
            !self
                .shutting_down
                .load(std::sync::atomic::Ordering::Acquire)
                && !self.db.manually_paused(id, task)?
                && self.db.meta_get(&format!("mags-cancelled:{id}"))?.is_none(),
            "Verification paused or cancelled"
        );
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
        if !storage::archive_ready(&root) {
            return Err(storage::Hold { needed: storage::required_space(0, 0) }.into());
        }
        let (dir, hashes, needed) = tokio::task::spawn_blocking(move || export(&root, &sha)).await??;
        let out = self.paths.studio_dir().join("verification").join(head);
        let logs = (|| -> Result<PathBuf> {
            fs::create_dir_all(&out)?;
            Ok(tempfile::Builder::new().prefix("run-").tempdir_in(out)?.keep())
        })().map_err(|error| if storage::disk_full(&error) {
            storage::Hold { needed }.into()
        } else { error })?;
        for (key, stage) in [
            ("compile", "Compile"),
            ("edit-mode", "EditMode"),
            ("play-mode", "PlayMode"),
        ] {
            if !required.stages.contains(key) {
                continue;
            }
            ensure!(
                !self
                    .shutting_down
                    .load(std::sync::atomic::Ordering::Acquire)
                    && !self.db.manually_paused(id, task)?
                    && self.db.meta_get(&format!("mags-cancelled:{id}"))?.is_none(),
                "Verification paused or cancelled"
            );
            ensure!(
                review::sha256_file(&exe)? == editor,
                "Editor changed during verification"
            );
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
            let temp = dir.path().join(".mags-temp");
            fs::create_dir_all(&temp)?;
            cmd.kill_on_drop(true)
                .current_dir(dir.path())
                .env("TMPDIR", &temp)
                .env("TMP", &temp)
                .env("TEMP", &temp)
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .args(["-batchmode", "-nographics", "-projectPath"])
                .arg(dir.path())
                .arg("-logFile")
                .arg(&stream);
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
            let status = cmd.status().await.map_err(|error| storage::classify_io(error.into(), needed))?;
            if !status.success() {
                let issue = fs::read_to_string(&xml)
                    .ok()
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
                bail!("{stage} failed ({status}).{issue} See {}", stream.display());
            }
            let sealed_log = seal_log(&stream, &log).map_err(|error| storage::classify_io(error, needed))?;
            let (result, xml, deferred) = if key == "compile" {
                (
                    required.compile_summary(),
                    None,
                    required.external.iter().cloned().collect::<Vec<_>>(),
                )
            } else {
                let text = fs::read_to_string(&xml).map_err(|error| storage::classify_io(error.into(), needed))?;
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
                xml,
            });
        }
        if let Some(key) = key {
            self.verify_tool(id, &runs, base, head)?;
            self.db.meta_set(&key, &serde_json::to_string(&runs)?)?;
        }
        Ok(runs)
    }
    pub(super) fn verify_tool(&self, id: &str, runs: &[Run], base: &str, head: &str) -> Result<()> {
        let required = self.required_runs(id, None, base, head)?;
        let ordered = [
            ("compile", "Compile"),
            ("edit-mode", "EditMode"),
            ("play-mode", "PlayMode"),
        ];
        let stages = ordered
            .into_iter()
            .filter(|(key, _)| required.stages.contains(*key));
        ensure!(
            runs.iter()
                .map(|r| r.stage.as_str())
                .eq(stages.clone().map(|(_, name)| name)),
            "Missing or unexpected executable check. Recheck the merge."
        );
        if runs.is_empty() {
            return Ok(());
        }
        let hash = review::sha256_file(&self.verification_editor(id)?)?;
        for (run, (key, name)) in runs.iter().zip(stages) {
            ensure!(
                run.head == head
                    && run.editor == hash
                    && run.archive == runs[0].archive
                    && run.archive.starts_with("run-")
                    && run
                        .archive
                        .bytes()
                        .all(|c| c.is_ascii_alphanumeric() || c == b'-'),
                "Evidence belongs to another editor, revision or verification run"
            );
            let dir = self
                .paths
                .studio_dir()
                .join("verification")
                .join(head)
                .join(&run.archive);
            let log = dir.join(format!("{name}.log"));
            ensure!(
                review::sha256_file(&log).is_ok_and(|h| h == run.log),
                "Missing or changed {name} log. Recheck the merge."
            );
            if key == "compile" {
                ensure!(
                    run.result == required.compile_summary()
                        && run.deferred == required.external.len()
                        && run.xml.is_none(),
                    "Incomplete compile evidence"
                );
            } else {
                let xml = dir.join(format!("{name}.xml"));
                let text = fs::read_to_string(&xml)
                    .with_context(|| format!("Missing {name} results. Recheck the merge."))?;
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
        let digest=seal_log(&source,&archive)?;
        writeln!(child,"VB/C# compiler server shut down successfully.")?;
        assert_eq!(review::sha256_file(&archive)?,digest);
        assert_ne!(review::sha256_file(&source)?,digest);
        assert!(seal_log(&source,&archive).is_err());
        fs::write(&archive,"changed")?;
        assert_ne!(review::sha256_file(&archive)?,digest);
        fs::write(&source,"error CS1234: build failed")?;
        assert!(seal_log(&source,&dir.path().join("failed.log")).is_err());
        Ok(())
    }
    #[test]
    fn verification_exports_only_pinned_test_inputs_and_detects_drift() -> Result<()> {
        let repo = crate::worktree::tests::init_repo();
        let root = repo.path();
        const REPLAY: &str = "Tests/Replays/session/replay.json";
        for (path, contents) in [
            (
                "ProjectSettings/ProjectVersion.txt",
                "m_EditorVersion: 6000.0.0f1",
            ),
            (REPLAY, "pinned"),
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
        fs::write(root.join("Tests/local.json"), "untracked")?;

        let (dir, hashes, _) = export(root, &head)?;
        let copy = dir.path();
        let replay = copy.join(REPLAY);
        assert_eq!(fs::read(&replay)?, b"pinned");
        assert_eq!(
            fs::read(copy.join("Tests/Fixtures/expected.bin"))?,
            b"fixture"
        );
        assert!(!copy.join("Tests/local.json").exists());
        assert!(!copy.join("Docs").exists());
        unchanged(copy, &hashes)?;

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
        let (dir, hashes, _) = export(root, &head)?;
        fs::remove_dir_all(dir.path().join("Tests"))?;
        symlink(root.join("Tests"), dir.path().join("Tests"))?;
        assert!(unchanged(dir.path(), &hashes).is_err());

        symlink("../../.git/config", root.join("Tests/Replays/link"))?;
        let linked = crate::worktree::commit_all(root, "linked fixture")?.unwrap();
        assert!(export(root, &linked).is_err());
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
            fs::write(log, "Compilation completed successfully").unwrap();
            if Path::new(&xml).ends_with("PlayMode.xml") && Path::new("Tests/Peer.txt").exists() {
                fs::write(xml, r#"<test-run passed="1" total="2" skipped="1" failed="0" inconclusive="0" result="Skipped:Ignored"><test-case result="Passed" name="Fixture"/><test-case result="Skipped" name="Peer"><reason><message>Requires the opt-in independent process runner.</message></reason></test-case></test-run>"#).unwrap();
            } else {
                fs::write(xml,r#"<test-run passed="1" total="1" skipped="0" failed="0" inconclusive="0" result="Passed"><test-case result="Passed" name="Fixture"/></test-run>"#).unwrap();
            }
        }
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
        cfg.unity.allow_batch = true;
        let (tx, _) = crate::events::channel();
        let s = Studio::open(dir.path(), cfg, tx).await?;
        let id = s.db.create_idea("test", "test", "feature", None)?;
        assert!(s.verify_tool(&id, &[], &head, &head).is_err());
        let runs = s.verify_runs(&id, None, &head, &head).await?;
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
                let Some(hold) = error.downcast_ref::<storage::Hold>() else { return Err(error) };
                self.db.defer_active_worker(idea, &node.id, &hold.to_string(), crate::db::now_ms(), node.status)?;
                Ok(TaskStatus::Pending)
            }
        }
    }
}
