//! Run executable contracts against repository objects, never an agent's checkout.
//! Results are scoped to an exact commit and retained outside the exported project.
use super::*;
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

#[derive(Debug, Serialize, Deserialize, Clone)]
pub(super) struct Run {
    pub(super) stage: String,
    head: String,
    editor: String,
    archive: String,
    log: String,
    xml: Option<String>,
    pub(super) result: String,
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
    stages: BTreeSet<String>,
    names: BTreeMap<String, BTreeSet<String>>,
}
impl Required {
    fn add(&mut self, k: &str) -> Result<()> {
        match k{
            "changed-files"=>(),
            "compile"|"play-mode"|"edit-mode"=>{self.stages.insert(k.into());self.stages.insert("compile".into());}
            _=>bail!("Could not verify required check '{k}'. A matching executable verifier is required.")
        }
        Ok(())
    }
}
// The Editor owns an open log handle. Only the immutable bytes inspected by
// this verifier may become a receipt. Keep that archive off the writer's inode,
// reject unstable output and never repair or overwrite an existing receipt.
async fn seal_log(writer: &Path, archive: &Path) -> Result<String> {
    ensure!(
        fs::symlink_metadata(writer)?.is_file(),
        "Invalid verification log"
    );
    let mut observed = fs::read_to_string(writer)?;
    for _ in 0..8 {
        tokio::time::sleep(std::time::Duration::from_millis(125)).await;
        let current = fs::read_to_string(writer)?;
        if observed != current {
            observed = current;
            continue;
        }
        ensure!(
            fs::symlink_metadata(writer)?.is_file(),
            "Invalid verification log"
        );
        let mut file = fs::File::create_new(archive)?;
        file.write_all(observed.as_bytes())?;
        file.sync_all()?;
        drop(file);
        ensure!(
            review::sha256_file(archive)? == crate::phone_assets::digest(&observed),
            "Verification log changed during archival"
        );
        return Ok(observed);
    }
    bail!("Verification log is still changing. Recheck the merge.")
}

fn export(root: &Path, head: &str) -> Result<(tempfile::TempDir, BTreeMap<String, String>)> {
    let repo = Repository::open(root)?;
    let files = project_graph::files(&repo, head)?;
    ensure!(
        files.contains_key("ProjectSettings/ProjectVersion.txt"),
        "No Unity project at the required revision"
    );
    let dir = tempfile::Builder::new().prefix("mags-check-").tempdir()?;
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
    Ok((dir, hashes))
}
fn unchanged(dir: &Path, expected: &BTreeMap<String, String>) -> Result<()> {
    for root in ["Assets", "Packages", "ProjectSettings"] {
        if !dir.join(root).try_exists()? {
            continue;
        }
        for entry in walkdir::WalkDir::new(dir.join(root)) {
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
            &review::sha256_file(&dir.join(p))? == h,
            "Unity rewrote {p}. Check the imported revision."
        );
    }
    Ok(())
}
fn suite(text: &str, names: Option<&BTreeSet<String>>) -> Result<String> {
    let summary = merge_repair::automatic::test_summary(text)?;
    let doc = roxmltree::Document::parse(text)?;
    for test in names.into_iter().flatten() {
        ensure!(
            doc.descendants().any(|n| n.has_tag_name("test-case")
                && ["name", "fullname", "methodname"]
                    .iter()
                    .any(|k| n.attribute(*k) == Some(test.as_str()))),
            "Required test '{test}' was not observed in the run"
        );
    }
    Ok(summary)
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
    fn required_runs(&self, id: &str, task: Option<&str>, head: &str) -> Result<Required> {
        let mut required = Required::default();
        let bp = self.db.idea(id)?.context("Missing workflow")?.blueprint;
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
                    required.add(&t.kind)?;
                    ensure!(
                        matches!(t.kind.as_str(), "edit-mode" | "play-mode")
                            && !t.name.trim().is_empty(),
                        "Missing executable Unity test binding"
                    );
                    // A built-in upgrade asks for both full suites. All
                    // other contracts require the named case in the XML.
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
        head: &str,
    ) -> Result<Vec<Run>> {
        let required = self.required_runs(id, task, head)?;
        if required.stages.is_empty() {
            return Ok(vec![]);
        }
        let cfg = self.config().unity;
        ensure!(cfg.allow_batch,"Required Unity validation is disabled. Enable batch validation to verify this revision.");
        let exe = self.verification_editor(id)?;
        let editor = review::sha256_file(&exe)?;
        let mut runs = vec![];
        let _lease = crate::unity::verification_slot().await?;
        let root = self.paths.root.clone();
        let sha = head.to_string();
        let (dir, hashes) = tokio::task::spawn_blocking(move || export(&root, &sha)).await??;
        let out = self.paths.studio_dir().join("verification").join(head);
        fs::create_dir_all(&out)?;
        let logs = tempfile::Builder::new()
            .prefix("run-")
            .tempdir_in(out)?
            .keep();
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
            let log = logs.join(format!("{stage}.log"));
            let xml = logs.join(format!("{stage}.xml"));
            let scratch = tempfile::Builder::new()
                .prefix("writer-")
                .tempdir_in(&logs)?;
            let writer = scratch.path().join(format!("{stage}.log"));
            ensure!(
                !xml.try_exists()? && !log.try_exists()?,
                "Existing results cannot authorize a new run"
            );
            let mut cmd = tokio::process::Command::new(&exe);
            cmd.kill_on_drop(true)
                .current_dir(dir.path())
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .args(["-batchmode", "-nographics", "-projectPath"])
                .arg(dir.path())
                .arg("-logFile")
                .arg(&writer);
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
                    .env("MAGS_FIXTURE_LOG", &writer)
                    .env("MAGS_FIXTURE_XML", &xml);
            }
            let status = cmd.status().await?;
            let text = seal_log(&writer, &log)
                .await
                .with_context(|| format!("{stage} produced no stable verification log"))?;
            // Failure history is best-effort and scoped to this one Quick Edit.
            // Do not treat agent output, a failed launch, or an unstable export
            // as evidence. The normal rejection below is always authoritative.
            if key == "compile"
                && text.contains("error CS")
                && self.is_quick_edit(id)
                && task.is_none_or(|task| task == blueprint::QUICK_EDIT_TASK)
                && unchanged(dir.path(), &hashes).is_ok()
                && review::sha256_file(&exe).is_ok_and(|sha| sha == editor)
            {
                if let Some(record) =
                    logs.file_name()
                        .and_then(|name| name.to_str())
                        .and_then(|name| {
                            rejected::capture(id, crate::db::now_ms(), head, &editor, name, &text)
                        })
                {
                    let _ = self.db.meta_set(&rejected::key(id), &record);
                }
            }
            ensure!(
                status.success(),
                "{stage} failed ({status}). See {}",
                log.display()
            );
            ensure!(
                !text.trim().is_empty()
                    && !text.contains("error CS")
                    && !text.contains("Scripts have compiler errors"),
                "Compiler failure or missing log in {}",
                log.display()
            );
            let (result, xml) = if key == "compile" {
                ("Passed".into(), None)
            } else {
                let report = fs::read_to_string(&xml)?;
                (
                    suite(&report, required.names.get(key))?,
                    Some(crate::phone_assets::digest(&report)),
                )
            };
            unchanged(dir.path(), &hashes)?;
            self.log(
                Level::Info,
                "verification",
                format!("{id} · {stage} · {result}"),
            );
            runs.push(Run {
                head: head.into(),
                stage: stage.into(),
                editor: editor.clone(),
                result,
                archive: logs
                    .file_name()
                    .and_then(|s| s.to_str())
                    .context("Invalid verification directory")?
                    .to_owned(),
                log: crate::phone_assets::digest(&text),
                xml,
            });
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
            .find(|r| r.stage == "Compile" && r.result == "Passed" && r.results_sha256.is_none())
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

    pub(super) fn verify_tool(&self, id: &str, runs: &[Run], head: &str) -> Result<()> {
        let required = self.required_runs(id, None, head)?;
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
                    run.result == "Passed" && run.xml.is_none(),
                    "Incomplete compile evidence"
                );
            } else {
                let xml = dir.join(format!("{name}.xml"));
                let text = fs::read_to_string(&xml)
                    .with_context(|| format!("Missing {name} results. Recheck the merge."))?;
                ensure!(
                    run.xml.as_deref() == Some(crate::phone_assets::digest(&text).as_str())
                        && suite(&text, required.names.get(key))? == run.result,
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
            fs::write(xml,r#"<test-run passed="1" total="1" skipped="0" failed="0" inconclusive="0" result="Passed"><test-case result="Passed" name="Fixture"/></test-run>"#).unwrap();
        }
    }
    #[tokio::test]
    async fn the_inspected_log_survives_a_late_writer_and_cannot_be_resealed() -> Result<()> {
        let root = tempfile::tempdir()?;
        let writer = root.path().join("active");
        let archive = root.path().join("Compile.log");
        assert!(seal_log(&writer, &archive).await.is_err());
        assert!(!archive.exists());
        let mut live = fs::File::create_new(&writer)?;
        live.write_all(b"Compile completed")?;
        let seen = seal_log(&writer, &archive).await?;
        live.write_all(b"\nClosing helper")?;
        assert_ne!(fs::read_to_string(&writer)?, seen);
        assert_eq!(fs::read_to_string(&archive)?, seen);
        assert!(seal_log(&writer, &archive).await.is_err());
        assert_eq!(fs::read_to_string(&archive)?, seen);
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
        assert!(seal_log(&writer, &archive).await.is_err());
        assert!(!archive.exists());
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
        cfg.unity.allow_batch = true;
        let (tx, _) = crate::events::channel();
        let s = Studio::open(dir.path(), cfg, tx).await?;
        let id = s.db.create_idea("test", "test", "feature", None)?;
        assert!(s.verify_tool(&id, &[], &head).is_err());
        let runs = s.verify_runs(&id, None, &head).await?;
        s.verify_tool(&id, &runs, &head)?;
        let log = s
            .paths
            .studio_dir()
            .join("verification")
            .join(&head)
            .join(&runs[0].archive)
            .join("Compile.log");
        fs::write(&log, "other log")?;
        assert!(s.verify_tool(&id, &runs, &head).is_err());
        fs::remove_file(log)?;
        assert!(s.verify_tool(&id, &runs, &head).is_err());
        s.shutdown().await;
        Ok(())
    }
    #[test]
    fn green_but_unrelated_suite_is_not_proof() {
        let xml = r#"<test-run passed="1" total="1" skipped="0" failed="0" inconclusive="0" result="Passed"><test-case result="Passed" name="OldTest"/></test-run>"#;
        assert!(suite(xml, Some(&BTreeSet::from(["NewTest".to_owned()]))).is_err());
        assert!(suite(xml, Some(&BTreeSet::from(["OldTest".to_owned()]))).is_ok());
    }
}
