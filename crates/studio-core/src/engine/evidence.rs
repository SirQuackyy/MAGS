//! Portable merge evidence. A UI timestamp is never authorization to apply.
use super::*;
mod recovery;
mod journals;
pub(super) fn project_ready(root: &Path, base: Oid, head: Oid) -> Result<()> {
    journals::plan(root, base, head).map(drop)
}
use anyhow::ensure;
use git2::{Oid, Repository, RepositoryState};
use serde::{Deserialize, Serialize};
use std::fs::{File, OpenOptions};
use worktree::{git, WorktreeInfo};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub(super) struct Inputs {
    pub branch: String,
    pub base: String,
    pub green: String,
    policy: String,
    tools: String,
    sources: String,
}
impl Inputs {
    pub(super) fn acceptance_scope(&self)->Result<String>{
        // Green advances once after validation. The authorized project target,
        // policy, toolchain and producer receipts must remain identical.
        planning::digest(&(&self.branch, &self.base, &self.policy, &self.tools, &self.sources))
    }
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub(super) struct Proof {
    pub inputs: Inputs,
    pub head: String,
    pub tree: String,
    pub checked: i64,
    pub checks: Vec<merge_checks::Check>,
    pub runs: Vec<verification::Run>,
    #[serde(default)]
    acceptance: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hosted: Option<verification::HostedProof>,
}

pub(super) enum ExecutableEvidence {
    Local(Vec<verification::Run>),
    Hosted(verification::HostedProof),
}

fn rev(repo: &Repository, branch: &str) -> Result<String> {
    Ok(repo
        .refname_to_id(&format!("refs/heads/{branch}"))?
        .to_string())
}
fn file_hash(root: &Path, p: &str) -> Result<Option<String>> {
    let file = root.join(p);
    match file.try_exists()? {
        false => Ok(None),
        true => Ok(Some(review::sha256_file(&file)?)),
    }
}
pub(super) fn clean_candidate(c: &WorktreeInfo) -> Result<String> {
    let repo = Repository::open(&c.path)?;
    ensure!(
        repo.is_worktree()
            && repo.state() == RepositoryState::Clean
            && repo.head()?.shorthand()? == c.branch
            && git(
                &c.path,
                &["status", "--porcelain=v1", "--untracked-files=all"]
            )?
            .is_empty(),
        "Save changes in the candidate checkout and rerun checks"
    );
    rev(&repo, &c.branch)
}
fn tree(root: &Path, oid: &str) -> Result<String> {
    Ok(Repository::open(root)?
        .find_commit(oid.parse()?)?
        .tree_id()
        .to_string())
}
pub(super) struct Writer(File);
impl Drop for Writer {
    fn drop(&mut self) {
        let _ = self.0.unlock();
    }
}
impl Studio {
    pub(super) fn write_guard(&self, slot: &str) -> Result<Writer> {
        let path = self
            .paths
            .studio_dir()
            .join(format!("write-{}.lock", planning::digest(&slot)?));
        let f = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(path)?;
        // Independent queues may finish together. Serialize only the short
        // project publication step. Duplicate queue requests still coalesce.
        let start = std::time::Instant::now();
        loop {
            match f.try_lock() {
                Ok(()) => return Ok(Writer(f)),
                Err(std::fs::TryLockError::WouldBlock)
                    if slot == "project" && start.elapsed() < Duration::from_secs(5) =>
                {
                    std::thread::sleep(Duration::from_millis(15))
                }
                Err(std::fs::TryLockError::WouldBlock) => {
                    bail!("Another MAGS operation owns this checkout. Recheck after it finishes.")
                }
                Err(std::fs::TryLockError::Error(e)) => return Err(e.into()),
            }
        }
    }
    pub(super) fn checked_inputs_at_head(&self, idea: &str) -> Result<Inputs> {
        let root = &self.paths.root;
        let repo = Repository::open(root)?;
        let current = repo.head()?;
        let branch = current.shorthand()?.to_owned();
        ensure!(
            current.is_branch() && !branch.starts_with("studio/"),
            "Choose a project branch before verification"
        );
        let base = current.peel_to_commit()?.id().to_string();
        let green = rev(&repo, &worktree::integration_branch(idea))?;
        let cfg = self.config();
        let mut files = vec![];
        for name in [
            ".gamedev-agent/architecture.toml",
            ".gamedev-agent/project.toml",
            "Tests/Golden/golden.toml",
            "ProjectSettings/ProjectVersion.txt",
            "Packages/manifest.json",
            "Packages/packages-lock.json",
            ".gitattributes",
            ".gamedev-agent/GLOBAL_RULES.md",
        ] {
            files.push((name, file_hash(root, name)?));
        }
        let policy = planning::digest(&(
            &cfg.autopilot,
            &cfg.harness,
            &files,
            self.team_settings(),
            self.db.meta_get(&format!("blueprint-inputs:{idea}"))?,
        ))?;
        let binary = std::env::current_exe()?;
        static BINARY: std::sync::OnceLock<String> = std::sync::OnceLock::new();
        if BINARY.get().is_none() {
            let _ = BINARY.set(review::sha256_file(&binary)?);
        }
        let editor = cfg
            .unity
            .editor_path
            .as_ref()
            .map(|p| {
                let exe = if p.is_dir() && p.extension().is_some_and(|ext| ext == "app") {
                    p.join("Contents/MacOS/Unity")
                } else {
                    p.clone()
                };
                file_hash(
                    Path::new(""),
                    exe.to_str().context("Invalid Unity editor path")?,
                )
            })
            .transpose()?;
        let tools = planning::digest(&(
            1,
            BINARY.get(),
            env!("CARGO_PKG_VERSION"),
            git(root, &["--version"])?,
            &cfg.unity,
            editor,
            std::env::consts::OS,
            std::env::consts::ARCH,
        ))?;
        let row = self.db.idea(idea)?.context("Missing workflow")?;
        let tasks = self.db.tasks(idea)?;
        let followup=self.checked_followup(idea)?;
        let mut refs = std::collections::BTreeMap::new();
        for (node, _, _) in &tasks {
            ensure!(
                node.status == TaskStatus::Done,
                "Task {} is unfinished",
                node.id
            );
            if node.role.needs_worktree() {
                let (_, b) = self.task_checkout(idea, node)?;
                for name in [b, worktree::role_branch(idea, node.role)] {
                    refs.insert(name.clone(), rev(&repo, &name)?);
                }
            }
        }
        let reviews: Vec<_> = self
            .db
            .review_items(None)?
            .into_iter()
            .filter(|r| r.idea_id == idea)
            .collect();
        ensure!(
            !reviews
                .iter()
                .any(|r| matches!(r.status, ReviewStatus::Pending | ReviewStatus::SentBack)),
            "Unresolved asset review"
        );
        let mut outputs = self.db.meta_prefixed(&format!("output-v1:{idea}:"))?;
        outputs.sort();
        let mut sources = planning::digest(&(
            row.blueprint,
            self.execution_plan(idea)?,
            &refs,
            &tasks,
            &reviews,
            outputs,
        ))?;
        if let Some(f)=followup {sources=planning::digest(&(sources,f))?;}
        Ok(Inputs {
            branch,
            base,
            green,
            policy,
            tools,
            sources,
        })
    }

    pub(super) fn prepare_private(&self, id: &str, c: &WorktreeInfo) -> Result<()> {
        let head = clean_candidate(c)?;
        let repo = Repository::open(&self.paths.root)?;
        let green = rev(&repo, &worktree::integration_branch(id))?;
        let prior = self.db.meta_get(&format!("private-head:{id}"))?;
        let prepared = self.db.meta_get(&format!("prepared-input:{id}"))?;
        ensure!(head==green||Some(&head)==prior.as_ref()||Some(&head)==prepared.as_ref()||self.is_staged_hosted_head(id, &head)?,
            "Unrecognized changes in the private candidate. Preserve and inspect the changes before rebuilding.");
        if let Some(raw) = self.db.meta_get(&format!("verified-v1:{id}"))? {
            let previous: Proof = serde_json::from_str(&raw)?;
            ensure!(green==previous.head,"Published integration was modified outside verification. Inspect the new revision.");
        }
        Ok(())
    }
    pub(super) fn remember_private(&self, id: &str, c: &WorktreeInfo) -> Result<()> {
        self.db
            .meta_set(&format!("private-head:{id}"), &clean_candidate(c)?)
    }
    pub(super) fn inspect_candidate(
        &self,
        id: &str,
        c: &WorktreeInfo,
        initial: &Inputs,
    ) -> Result<String> {
        let head = clean_candidate(c)?;
        if let Some(f)=self.checked_followup(id)? {ensure!(head==f.head,"Merged tree differs from reviewed QA correction");}
        let repo = Repository::open(&self.paths.root)?;
        ensure!(
            rev(&repo, &c.branch)? == head
                && (head == initial.base
                    || repo.graph_descendant_of(head.parse()?, initial.base.parse()?)?),
            "Candidate is missing its project base"
        );
        ensure!(
            &self.checked_inputs_at_head(id)? == initial,
            "Inputs, policy or destination changed during verification. Recheck."
        );
        Ok(head)
    }

    pub(super) fn publish_candidate(
        &self,
        id: &str,
        c: &WorktreeInfo,
        initial: &Inputs,
        head: &str,
        checks: &[merge_checks::Check],
        evidence: ExecutableEvidence,
    ) -> Result<(i64, String)> {
        let (runs, hosted, acceptance) = match evidence {
            ExecutableEvidence::Local(runs) => {
                self.verify_tool(id, &runs, &initial.base, head)?;
                let accepted = match self.acceptance(id,&runs,&initial.base,head,&initial.acceptance_scope()?,true) {
                    Ok(accepted) => accepted,
                    Err(error) => {
                        self.save_qa_wait(id,initial,head,checks,&runs,&error)?;
                        return Err(error);
                    }
                };
                (runs, None, accepted)
            }
            ExecutableEvidence::Hosted(proof) => {
                let accepted = self.hosted_acceptance(id, initial, head, &proof, true)?;
                (Vec::new(), Some(proof), accepted)
            }
        };
        let _project = self.write_guard("project")?;
        ensure!(
            self.inspect_candidate(id, c, initial)? == head,
            "Candidate moved during verification"
        );
        ensure!(
            !self.db.manually_paused(id, None)?
                && self.db.meta_get(&format!("mags-cancelled:{id}"))?.is_none(),
            "Workflow paused or cancelled"
        );
        let branch = worktree::integration_branch(id);
        let root = &self.paths.root;
        let candidate_tree = tree(root, head)?;
        ensure!(
            merge_checks::complete(checks),
            "Required checks did not finish"
        );
        self.verify_outputs_in_tree(id, head)?;
        acceptance.recheck(root)?;
        let path = self.worktrees.path_for(&format!("integration-{id}"));
        if initial.green != head {
            if path.join(".git").exists() {
                advance(&path, &branch, &initial.green, head)?;
            } else {
                let r = Repository::open(root)?;
                ensure!(
                    !r.worktrees()?.iter().flatten().flatten().any(|n| r
                        .find_worktree(n)
                        .ok()
                        .and_then(|w| Repository::open(w.path()).ok())
                        .is_some_and(|t| t
                            .head()
                            .is_ok_and(|h| h.shorthand().ok() == Some(branch.as_str())))),
                    "Integration checked out elsewhere"
                );
                git(
                    root,
                    &[
                        "update-ref",
                        &format!("refs/heads/{branch}"),
                        head,
                        &initial.green,
                    ],
                )?;
            }
        }
        let mut inputs = initial.clone();
        inputs.green = head.into();
        ensure!(
            inputs == self.checked_inputs_at_head(id)?,
            "Verification changed at publication. Recheck."
        );
        let checked = crate::db::now_ms();
        let pin = self.phone_pin(id)?;
        let proof = Proof {
            inputs,
            head: head.into(),
            tree: candidate_tree,
            checked,
            runs,
            hosted,
            checks: checks.to_vec(),
            acceptance: acceptance.digest,
        };
        self.db.record_merge_checks(
            id,
            &checked.to_string(),
            &pin,
            &serde_json::to_string(&proof)?,
        )?;
        Ok((checked, pin))
    }

    pub(crate) fn has_current_proof(&self, id: &str) -> bool {
        self.verified(id).is_ok()
    }
    pub(super) fn verified(&self, id: &str) -> Result<Proof> {
        self.verified_with_receipts(id).map(|(proof, _)|proof)
    }
    pub(super) fn verified_with_receipts(&self, id:&str) -> Result<(Proof, verification::Accepted)> {
        self.ensure_open_workflow(id)?;
        ensure!(
            self.db
                .idea(id)?
                .is_some_and(|row| row.gate == GateState::Approved)
                && self.main_merge_commit(id).is_none(),
            "This workflow is not open for integration"
        );
        let proof: Proof = serde_json::from_str(
            &self
                .db
                .meta_get(&format!("verified-v1:{id}"))?
                .context("No current candidate evidence. Recheck the merge.")?,
        )?;
        ensure!(
            self.db.meta_get(&format!("merge-done:{id}"))? == Some(proof.checked.to_string())
                && self.db.meta_get(&format!("phone-merge-pin:{id}"))?
                    == Some(format!("{}:{}", proof.checked, self.phone_pin(id)?))
                && proof.inputs == self.checked_inputs_at_head(id)?
                && proof.head == proof.inputs.green
                && tree(&self.paths.root, &proof.head)? == proof.tree
                && merge_checks::complete(&proof.checks),
            "Candidate, inputs, policy, toolchain or destination changed. Recheck the merge."
        );
        let acceptance = if let Some(hosted) = &proof.hosted {
            ensure!(proof.runs.is_empty(), "Unexpected local runs in hosted verification proof");
            self.hosted_acceptance(id, &proof.inputs, &proof.head, hosted, false)?
        } else {
            self.verify_tool(id, &proof.runs, &proof.inputs.base, &proof.head)?;
            self.acceptance(id,&proof.runs,&proof.inputs.base,&proof.head,&proof.inputs.acceptance_scope()?,false)?
        };
        ensure!(
            acceptance.digest == proof.acceptance,
            "QA receipt changed. Recheck this candidate before approval."
        );
        Ok((proof,acceptance))
    }
}

/// Lock the actual branch, validate the expected value, perform a two-tree
/// checkout and then commit the ref transaction. Git preserves unrelated edits.
pub(super) fn advance(root: &Path, branch: &str, old: &str, new: &str) -> Result<()> {
    advance_inner(root, branch, old, new, false)
}

pub(super) fn advance_project(root: &Path, branch: &str, old: &str, new: &str) -> Result<()> {
    advance_inner(root, branch, old, new, true)
}

fn advance_inner(root: &Path, branch: &str, old: &str, new: &str, project: bool) -> Result<()> {
    let repo = Repository::open(root)?;
    let name = format!("refs/heads/{branch}");
    let mut tx = repo.transaction()?;
    tx.lock_ref(&name)?;
    let from: Oid = old.parse()?;
    let to: Oid = new.parse()?;
    ensure!(
        repo.state() == RepositoryState::Clean
            && repo.head()?.name()? == name.as_str()
            && repo.refname_to_id(&name)? == from
            && (from == to || repo.graph_descendant_of(to, from)?),
        "Destination changed. Recheck the candidate."
    );
    let notes = prepare_checkout(root, old, new, project)?;
    let sig = git2::Signature::now("MAGS", "studio@localhost")?;
    tx.set_target(&name, to, Some(&sig), "MAGS verified candidate")?;
    install(root, old, new, &notes, false)?;
    if let Err(e) = tx.commit() {
        if repo.refname_to_id(&name)? == from {
            // Never remove text from a live role journal on rollback.
            install(root, new, old, &notes, true)?;
        }
        return Err(e.into());
    }
    ensure!(
        repo.head()?.peel_to_commit()?.id() == to,
        "Project moved during apply"
    );
    Ok(())
}

pub(super) fn check_checkout(root: &Path, old: &str, new: &str) -> Result<()> {
    prepare_checkout(root, old, new, false).map(drop)
}

fn prepare_checkout(root: &Path, old: &str, new: &str, project: bool) -> Result<Vec<journals::Append>> {
    let from: Oid = old.parse()?;
    let to: Oid = new.parse()?;
    // Editors may restore the original bytes with a new mtime. read-tree
    // refuses stale stat data even then. Refresh metadata only, without
    // staging content. The checks below still reject staged and overlapping
    // edits and read-tree rechecks for races while taking the index lock.
    git(root, &["update-index", "-q", "--refresh"])?;
    let notes = if project {
        journals::plan(root, from, to)?
    } else {
        gitops::preserve_worktree(root, from, to)?;
        Vec::new()
    };
    for p in additions(root, old, new)?.split_terminator('\0') {
        ensure!(
            !p.contains('\u{fffd}')
                && std::fs::symlink_metadata(root.join(p))
                    .is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound),
            "Local or ignored file at {p} would be overwritten"
        );
    }
    Ok(notes)
}

fn additions(root: &Path, old: &str, new: &str) -> Result<String> {
    let paths = git(root, &["diff-tree", "-r", "--no-commit-id", "--name-only",
        "--no-renames", "--diff-filter=A", "-z", old, new, "--"])?;
    ensure!(!paths.contains('\u{fffd}'), "Invalid Git path");
    Ok(paths)
}

#[cfg(test)]
thread_local! {
    pub(super) static BEFORE_INSTALL: std::cell::Cell<Option<fn(&Path)>> = const { std::cell::Cell::new(None) };
}

/// A preflight check alone is insufficient. Git's two-tree checkout can
/// replace an ignored file created while another path is being verified.
/// Never let the worktree-writing command see an added path. Materialize
/// additions privately and install them with atomic no-replace links.
pub(super) fn checkout(root: &Path, old: &str, new: &str) -> Result<()> {
    install(root, old, new, &[], false)
}

fn install(root: &Path, old: &str, new: &str, notes: &[journals::Append], rollback: bool) -> Result<()> {
    // An index-only installation (including a previous interrupted merge)
    // has no stat cache. Refresh it without staging any worktree contents.
    git(root, &["update-index", "-q", "--refresh"])?;
    ensure!(git(root,&["diff-index", "--cached", "--no-renames", "--ignore-submodules=none",
        "--name-only", "-z", old, "--"])?.is_empty(), "The staged checkout changed. Review the index first.");
    let paths = additions(root, old, new)?;
    if paths.is_empty() && notes.is_empty() {
        git(root, &["read-tree", "-m", "-u", old, new])?;
        return Ok(());
    }
    let repo = Repository::open(root)?;
    let private = tempfile::Builder::new().prefix("mags-checkout-").tempdir_in(repo.path())?;
    let files = private.path().join("files");
    std::fs::create_dir(&files)?;
    let index = private.path().join("incoming");
    let tree = repo.find_commit(new.parse()?)?.tree()?;
    let mut unique = HashSet::new();
    for name in paths.split_terminator('\0') {
        let path = Path::new(name);
        ensure!(path.components().all(|c| matches!(c,std::path::Component::Normal(_)))
            && !name.contains('\\') && unique.insert(name.to_lowercase())
            && matches!(tree.get_path(path)?.filemode(), 0o100644 | 0o100755),
            "Special or aliased additions require desktop review");
    }
    let prefix = format!("--prefix={}/",files.to_str().context("Invalid staging path")?.replace(std::path::MAIN_SEPARATOR,"/"));
    private_index(root, &index, &["read-tree",new], "")?;
    if !paths.is_empty() {
        private_index(root, &index, &["checkout-index", &prefix, "-z", "--stdin"], &paths)?;
        private_index(root, &index, &["update-index", "--force-remove", "-z", "--stdin"], &paths)?;
    }
    // Keep the old journal entries in the worktree-writing step. The final
    // index-only step still installs exactly the verified candidate tree.
    for note in notes {
        let prior = repo.find_commit(old.parse()?)?.tree()?.get_path(Path::new(&note.name))?;
        let entry = format!("100644,{},{}", prior.id(), note.name);
        private_index(root, &index, &["update-index", "--cacheinfo", &entry], "")?;
    }
    let tracked = private_index(root, &index, &["write-tree"], "")?;
    let tracked = tracked.trim();
    ensure!(tracked.parse::<Oid>().is_ok() && additions(root,old,tracked)?.is_empty(),
        "Cannot isolate newly created paths");
    git(root,&["read-tree","-n","-m","-u",old,tracked])?;
    for name in paths.split_terminator('\0') {
        ensure!(files.join(name).symlink_metadata()?.is_file(), "Missing staged checkout file");
        let destination=root.join(name);
        ensure!(destination.symlink_metadata().is_err_and(|e|e.kind()==std::io::ErrorKind::NotFound),
            "Local or ignored file at {name} would be overwritten");
        for dir in Path::new(name).ancestors().skip(1).filter(|d| !d.as_os_str().is_empty()) {
            if let Ok(m)=root.join(dir).symlink_metadata(){
                ensure!(m.is_dir()&&!m.is_symlink(),"A checkout parent changed");
            }
        }
    }
    let output=private.path().join("checked");
    let output=format!("--index-output={}",output.to_str().context("Invalid staging path")?);
    #[cfg(test)]
    if let Some(race)=BEFORE_INSTALL.take() {race(root);}
    if !rollback {
        for note in notes {
            note.append(root).context(PARTIAL_CHECKOUT)?;
        }
    }
    for name in paths.split_terminator('\0') {
        let destination=root.join(name);
        let mut parent=root.to_owned();
        for part in Path::new(name).parent().context("Missing checkout parent")?.components(){
            parent.push(part);
            match std::fs::create_dir(&parent) {
                Err(e) if e.kind()!=std::io::ErrorKind::AlreadyExists=>return Err(e).context(PARTIAL_CHECKOUT),
                _=>{}
            }
            let m=parent.symlink_metadata().context(PARTIAL_CHECKOUT)?;
            ensure!(m.is_dir()&&!m.is_symlink(), PARTIAL_CHECKOUT);
        }
        // Never fall back to copy, rename-overwrite, or removing a file on
        // error. A concurrent editor may already own it. Keep the real
        // index unchanged until every file and tracked update succeeds.
        std::fs::hard_link(files.join(name),destination)
            .with_context(||format!("Could not create {name} without replacing an existing file. Check for a local copy and hard-link support. {PARTIAL_CHECKOUT}"))?;
    }
    git(root,&["read-tree",&output,"-m","-u",old,tracked]).context(PARTIAL_CHECKOUT)?;
    git(root,&["read-tree","-m","-i",old,new]).context(PARTIAL_CHECKOUT)?;
    Ok(())
}

const PARTIAL_CHECKOUT:&str="Git stopped before staging the complete change. Inspect unstaged and newly created files on the desktop before retrying. Existing local files were preserved.";

fn private_index(root:&Path,index:&Path,args:&[&str],input:&str)->Result<String>{
    use std::io::Write;
    use std::process::Stdio;
    let mut child=studio_proc::std_command(studio_proc::Tool::Git.default_program())
        .current_dir(root).env("GIT_INDEX_FILE",index)
        .args(["-c","core.splitIndex=false","-c","core.sparseCheckout=false"])
        .args(args).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null())
        .spawn().context("Starting a private checkout")?;
    let sent=child.stdin.take().context("Missing private Git input")?.write_all(input.as_bytes());
    let out=child.wait_with_output()?;
    ensure!(out.status.success()&&sent.is_ok(),"Could not prepare added files. Check Git filters and available disk space, then recheck.");
    Ok(String::from_utf8(out.stdout)?)
}
