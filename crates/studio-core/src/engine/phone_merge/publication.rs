//! Recovery never grants a merge. It can only recognize the exact approved
//! commit, or retire an unused approval after a protected two-tree checkout.
use super::*;
use crate::db::publication::Intent;
use crate::phone_assets::digest;
use git2::Oid;
use std::io::{BufRead, BufReader, Write};
use std::process::{Child, ChildStdout, Stdio};

#[cfg(test)]
thread_local! {
    pub(super) static STOP: std::cell::Cell<Option<&'static str>> = const { std::cell::Cell::new(None) };
}

fn project(root: &Path) -> Result<String> {
    let canonical = root.canonicalize()?;
    let cli = git(root, &["rev-parse", "--show-toplevel"])?;
    ensure!(
        Path::new(cli.trim_end_matches(['\r', '\n'])).canonicalize()? == canonical,
        "Git is using a different checkout"
    );
    Ok(digest(canonical.to_str().context("Invalid project path")?))
}

fn reference(repo: &Repository, name: &str) -> Result<Oid> {
    repo.find_reference(name)?
        .target()
        .context("A branch is symbolic. Inspect it before merging.")
}

// A user might deliberately move the branch away and back, leaving the
// reviewed tree staged. Never undo that checkout on an OID match alone.
fn reflog(root: &Path, branch: &str) -> Result<Option<String>> {
    let name = format!("refs/heads/{branch}");
    ensure!(
        git2::Reference::is_valid_name(&name),
        "Invalid publication branch"
    );
    let path = git(root, &["rev-parse", "--git-path", &format!("logs/{name}")])?;
    let file = root.join(path.trim_end_matches(['\r', '\n']));
    match file.symlink_metadata() {
        Ok(m) if m.is_file() && m.len() > 0 => Ok(Some(review::sha256_file(&file)?)),
        Ok(_) => Ok(None),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e.into()),
    }
}

fn checked_out(repo: &Repository, name: &str, expected: Oid) -> Result<()> {
    ensure!(
        !repo.is_bare()
            && !repo.is_worktree()
            && repo.state() == RepositoryState::Clean
            && repo.find_reference("HEAD")?.symbolic_target()? == Some(name)
            && reference(repo, name)? == expected,
        "Project branch changed. Inspect the checkout before merging."
    );
    ensure!(
        !repo.path().join("index.lock").try_exists()?,
        "Another Git checkout is in progress."
    );
    Ok(())
}

// The Git process owns the prepared transaction. If the app is killed, EOF
// before 'commit' aborts it and Git releases its own locks. Never unlink a
// lock file (it may belong to a different publisher or editor).
struct RefLock {
    child: Child,
    output: BufReader<ChildStdout>,
}
impl Drop for RefLock {
    fn drop(&mut self) {
        drop(self.child.stdin.take());
        let _ = self.child.wait();
    }
}
impl RefLock {
    fn prepare(root: &Path, intent: &Intent, observed: Oid, publishing: bool) -> Result<Self> {
        let hook = git(
            root,
            &["rev-parse", "--git-path", "hooks/reference-transaction"],
        )?;
        ensure!(
            !root.join(hook.trim()).try_exists()?,
            "Run configured Git hooks on the desktop"
        );
        let target = format!("refs/heads/{}", intent.branch);
        let source = format!("refs/heads/{}", integration_branch(&intent.idea));
        for name in [&target, &source] {
            ensure!(
                git2::Reference::is_valid_name(name) && !name.chars().any(char::is_whitespace),
                "Invalid publication branch"
            );
        }
        let commands = if publishing {
            let to: Oid = intent.commit.parse()?;
            let head: Oid = intent.head.parse()?;
            format!("update {target} {to} {observed}\noption no-deref\nverify {source} {head}")
        } else {
            format!("verify {target} {observed}")
        };
        let mut child = studio_proc::std_command(studio_proc::Tool::Git.default_program())
            .args(gitops::identity_args(root))
            .args(["update-ref", "--stdin", "-m", "MAGS verified phone merge"])
            .current_dir(root)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .context("Starting the Git publication transaction")?;
        let output = BufReader::new(
            child
                .stdout
                .take()
                .context("Missing Git transaction output")?,
        );
        let mut txn = Self { child, output };
        writeln!(
            txn.child
                .stdin
                .as_mut()
                .context("Missing Git transaction input")?,
            "start\noption no-deref\n{commands}\nprepare"
        )?;
        txn.expect("start: ok")?;
        txn.expect("prepare: ok")?;
        Ok(txn)
    }

    fn expect(&mut self, reply: &str) -> Result<()> {
        let mut line = String::new();
        self.output.read_line(&mut line)?;
        ensure!(
            line.trim_end() == reply,
            "Git could not lock or confirm the checked branches. Inspect the project and retry."
        );
        Ok(())
    }

    fn commit(mut self) -> Result<()> {
        writeln!(
            self.child.stdin.take().context("Git transaction closed")?,
            "commit"
        )?;
        self.expect("commit: ok")?;
        ensure!(
            self.child.wait()?.success(),
            "The Git transaction could not be confirmed"
        );
        Ok(())
    }
}

fn validate(root: &Path, p: &Intent) -> Result<Repository> {
    ensure!(
        project(root)? == p.project && p.branch.len() <= 180 && !p.branch.starts_with("studio/"),
        "The pending merge belongs to a different project or destination."
    );
    let repo = Repository::open(root)?;
    let base = p.base.parse()?;
    let head = p.head.parse()?;
    {
        let commit = repo.find_commit(p.commit.parse()?)?;
        ensure!(
            commit.parent_count() == 2
                && commit.parent_id(0)? == base
                && commit.parent_id(1)? == head
                && commit.tree_id().to_string() == p.tree
                && repo.find_commit(head)?.tree_id() == commit.tree_id()
                && repo.graph_descendant_of(head, base)?,
            "Unexpected merge commit"
        );
    }
    Ok(repo)
}

fn index_matches(root: &Path, commit: &str) -> Result<bool> {
    Ok(git(
        root,
        &[
            "diff-index",
            "--cached",
            "--no-ext-diff",
            "--no-renames",
            "--ignore-submodules=none",
            "--name-only",
            "-z",
            commit,
            "--",
        ],
    )?
    .is_empty())
}

// A user may have edited or restored files while MAGS was closed. Accept
// only regular files with the reviewed bytes and modes, no changed symlink
// ancestor and no newly occupied old path (including ignored objects).
fn rollback_checkout(root: &Path, repo: &Repository, p: &Intent) -> Result<()> {
    let old = repo.find_commit(p.base.parse()?)?.tree()?;
    let new = repo.find_commit(p.commit.parse()?)?.tree()?;
    let delta = repo.diff_tree_to_tree(Some(&old), Some(&new), None)?;
    ensure!(
        (1..=600).contains(&delta.deltas().len()),
        "Unexpected checkout delta"
    );
    let mut notes = evidence::phone_notes::Recovery::default();
    for change in delta.deltas() {
        let path = change.new_file().path().context("Invalid checkout path")?;
        let name = path.to_str().context("Invalid checkout path")?;
        ensure!(
            path.components()
                .all(|c| matches!(c, std::path::Component::Normal(_)))
                && !name.contains('\\')
                && change.old_file().path() == Some(path)
                && matches!(
                    change.status(),
                    Delta::Added | Delta::Modified | Delta::Deleted
                ),
            "Unexpected checkout path"
        );
        for ancestor in path.ancestors().skip(1) {
            match root.join(ancestor).symlink_metadata() {
                Ok(m) => ensure!(m.is_dir() && !m.is_symlink(), "A parent directory changed"),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(e) => return Err(e.into()),
            }
        }
        let file = root.join(path);
        if change.status() == Delta::Deleted {
            ensure!(
                file.symlink_metadata()
                    .is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound),
                "A local file occupies a deleted path"
            );
        } else {
            let metadata = file.symlink_metadata()?;
            ensure!(
                metadata.is_file() && change.new_file().mode() == FileMode::Blob,
                "A checked file changed type"
            );
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                ensure!(
                    metadata.permissions().mode() & 0o111 == 0,
                    "A checked file changed mode"
                );
            }
            if git(root, &["hash-object", "--no-filters", "--", name])?.trim()
                != change.new_file().id().to_string()
            {
                ensure!(change.status() == Delta::Modified, "A checked file has local edits");
                notes.preserve(root, p.base.parse()?, p.commit.parse()?, name)?;
            }
        }
    }
    // Recheck under the prepared target lock. Git takes the index lock and
    // rechecks overlapping tracked edits. No reset, forced checkout or clean.
    checked_out(repo, &format!("refs/heads/{}", p.branch), p.base.parse()?)?;
    ensure!(
        index_matches(root, &p.commit)?,
        "The staged checkout changed during recovery"
    );
    notes.rollback(root, &p.commit, &p.base)?;
    ensure!(
        index_matches(root, &p.base)?,
        "Inspect the recovered checkout before approving again"
    );
    Ok(())
}

impl Studio {
    pub(super) fn prepare_phone_merge(
        &self,
        plan: &Offer,
        expected: &str,
        ticket: &str,
    ) -> Result<Option<Intent>> {
        let root = &self.paths.root;
        let repo = Repository::open(root)?;
        let tree = repo.find_commit(plan.head.parse()?)?.tree_id().to_string();
        let message = format!("Merge {} ({}) from MAGS", plan.title, plan.id);
        let mut args = gitops::identity_args(root);
        args.extend([
            "commit-tree",
            &tree,
            "-p",
            &plan.base,
            "-p",
            &plan.head,
            "-m",
            &message,
        ]);
        let commit = git(root, &args)?.trim().to_owned();
        let proof = self
            .db
            .meta_get(&format!("verified-v1:{}", plan.id))?
            .context("Missing verification receipt")?;
        if proof != plan.proof_record
            || self.db.meta_get(&format!("phone-merge-pin:{}", plan.id))?.as_deref()
                != Some(plan.pin_record.as_str())
        {
            self.db.meta_set(ticket, "stale")?;
            return Ok(None);
        }
        let mut intent = Intent {
            project: project(root)?,
            idea: plan.id.clone(),
            title: plan.title.clone(),
            branch: plan.branch.clone(),
            reflog: reflog(root, &plan.branch)?,
            base: plan.base.clone(),
            head: plan.head.clone(),
            tree,
            commit,
            checked: plan.checked,
            offer: expected.into(),
            proof: digest(&proof),
            ticket: ticket.into(),
            at: crate::db::now_ms(),
            live: None,
        };
        validate(root, &intent)?;
        ensure!(digest(&encode(plan)?) == expected, "Approval changed");
        Ok(self
            .db
            .stage_phone_publication(&mut intent)?
            .then_some(intent))
    }

    pub(super) fn apply_phone_publication(&self, p: &Intent) -> Result<bool> {
        let plan = self.merge_offer(&p.idea)?;
        self.team_merge_check(&p.idea)?;
        ensure!(
            digest(&encode(&plan)?) == p.offer && plan.checked == p.checked,
            "The approved offer changed"
        );
        let root = &self.paths.root;
        self.db.finish_phone_publication(p, false, || {
            let repo = validate(root, p)?;
            let target = format!("refs/heads/{}", p.branch);
            let from = p.base.parse()?;
            let locked = RefLock::prepare(root, p, from, true)?;
            checked_out(&repo, &target, from)?;
            ensure!(
                reflog(root, &p.branch)? == p.reflog,
                "Project history changed during approval"
            );
            ensure!(
                reference(
                    &repo,
                    &format!("refs/heads/{}", integration_branch(&p.idea))
                )? == p.head.parse::<Oid>()?,
                "The integration changed"
            );
            ensure!(
                clean(root, &repo, from, p.head.parse()?)? == plan.local_notes,
                "The local notes changed"
            );
            evidence::phone_notes::publish(root, &p.base, &p.commit, &plan.local_notes,
                || plan.acceptance.recheck(root))?;
            #[cfg(test)]
            ensure!(STOP.get() != Some("checkout"), "interrupted after checkout");
            checked_out(&repo, &target, from)?;
            ensure!(
                index_matches(root, &p.commit)?,
                "The checkout changed during publication"
            );
            plan.acceptance.recheck(root)?;
            locked.commit()?;
            #[cfg(test)]
            ensure!(STOP.get() != Some("ref"), "interrupted after ref");
            ensure!(
                reference(&repo, &target)? == p.commit.parse::<Oid>()?,
                "Project moved during apply"
            );
            Ok(true)
        })
    }

    // Caller owns the project publication lock, acquired after the project
    // lease. Keep Git's verify-only transaction locked through SQLite commit.
    pub(super) fn reconcile_phone_locked(&self) -> Result<()> {
        let Some(p) = self.db.phone_publication()? else {
            return Ok(());
        };
        let root = &self.paths.root;
        let mut guard = None;
        let published = self.db.finish_phone_publication(&p, true, || {
            let repo = validate(root, &p)?;
            let target = format!("refs/heads/{}", p.branch);
            let observed = reference(&repo, &target)?;
            guard = Some(RefLock::prepare(root, &p, observed, false)?);
            ensure!(
                reference(&repo, &target)? == observed,
                "Project moved during recovery"
            );
            let approved = p.commit.parse()?;
            if observed == approved || repo.graph_descendant_of(observed, approved)? {
                // This is a historical fact. Never rerun a hook, QA, docs,
                // or the merge itself, even if the user has edited since.
                return Ok(true);
            }
            let base = p.base.parse()?;
            ensure!(
                observed == base,
                "The destination moved. Inspect the pending phone merge."
            );
            checked_out(&repo, &target, base)?;
            if !index_matches(root, &p.base)? {
                ensure!(
                    p.reflog.is_some() && reflog(root, &p.branch)? == p.reflog,
                    "Cannot verify uninterrupted branch history. Inspect the staged files."
                );
                ensure!(
                    index_matches(root, &p.commit)?,
                    "There are staged changes. Inspect the pending phone merge."
                );
                rollback_checkout(root, &repo, &p)?;
            }
            Ok(false)
        })?;
        drop(guard);
        self.log(
            Level::Info,
            "merge",
            if published {
                format!("{}: recovered the approved phone merge receipt.", p.idea)
            } else {
                format!(
                    "{}: interrupted before publication. Review and approve the merge again.",
                    p.idea
                )
            },
        );
        Ok(())
    }

    pub(in crate::engine) fn recover_phone_publication(&self) -> Result<()> {
        if self.db.meta_get(crate::db::publication::KEY)?.is_some() {
            let _guard = self.write_guard("project")?;
            self.reconcile_phone_locked()?;
        }
        Ok(())
    }

    pub(in crate::engine) fn checked_project_write(
        &self,
    ) -> Result<super::super::evidence::Writer> {
        let guard = self.write_guard("project")?;
        self.reconcile_phone_locked()?;
        Ok(guard)
    }
}
