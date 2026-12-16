//! Run executable contracts against repository objects, never an agent's checkout.
//! Results are scoped to an exact commit and retained outside the exported project.
use super::*;
use anyhow::ensure;
use git2::Repository;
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
        ensure!(!self.shutting_down.load(std::sync::atomic::Ordering::Acquire)
            && !self.db.manually_paused(id, task)? && self.db.meta_get(&format!("mags-cancelled:{id}"))?.is_none(),
            "Verification paused or cancelled");
        // Cache only completed final validation for the exact candidate, plan,
        // engine, editor and host configuration. Executable proofs are checked
        // again under the batch lock. A partial task run can never fill it.
        let key=if task.is_none() {
            let scope=planning::digest(&("verified-v2",id,head,&editor,&cfg,
                &self.db.idea(id)?.context("Missing workflow")?.blueprint,
                &required.stages,&required.names,std::env::consts::OS,std::env::consts::ARCH,
                review::sha256_file(&std::env::current_exe()?)?))?;
            let key=format!("verified-final:{scope}");
            if let Some(prior)=self.db.meta_get(&key)?.and_then(|s|serde_json::from_str::<Vec<Run>>(&s).ok()){
                if self.verify_tool(id,&prior,head).is_ok(){
                    self.log(Level::Info,"verification",format!("Rechecked archived Unity evidence for {id} at {head}."));
                    return Ok(prior)
                }
            }
            self.db.meta_set(&key,"")?;
            Some(key)
        }else{None};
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
                .arg(&log);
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
                    .env("MAGS_FIXTURE_LOG", &log)
                    .env("MAGS_FIXTURE_XML", &xml);
            }
            let status = cmd.status().await?;
            ensure!(
                status.success(),
                "{stage} failed ({status}). See {}",
                log.display()
            );
            let text = fs::read_to_string(&log)?;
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
                (
                    suite(&fs::read_to_string(&xml)?, required.names.get(key))?,
                    Some(review::sha256_file(&xml)?),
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
                log: review::sha256_file(&log)?,
                xml,
            });
        }
        if let Some(key)=key {
            self.verify_tool(id,&runs,head)?;
            self.db.meta_set(&key,&serde_json::to_string(&runs)?)?;
        }
        Ok(runs)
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
            fs::write(log, "Compilation completed successfully").unwrap();
            fs::write(xml,r#"<test-run passed="1" total="1" skipped="0" failed="0" inconclusive="0" result="Passed"><test-case result="Passed" name="Fixture"/></test-run>"#).unwrap();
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
        assert!(s.verify_tool(&id, &[], &head).is_err());
        let runs = s.verify_runs(&id, None, &head).await?;
        s.verify_tool(&id, &runs, &head)?;
        let cached=s.verify_runs(&id,None,&head).await?;
        assert_eq!(cached[0].archive,runs[0].archive);
        let log = s
            .paths
            .studio_dir()
            .join("verification")
            .join(&head)
            .join(&runs[0].archive)
            .join("Compile.log");
        fs::write(&log, "other log")?;
        assert!(s.verify_tool(&id, &runs, &head).is_err());
        let refreshed=s.verify_runs(&id,None,&head).await?;
        assert_ne!(refreshed[0].archive,runs[0].archive);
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
