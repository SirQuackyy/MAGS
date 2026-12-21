//! A desktop or Companion approval spans Git, the working tree and SQLite. Git cannot join
//! the database transaction. Keep the staged inputs and a private recovery
//! record until all three agree. Never replay a commit after an ambiguous exit.
use super::*;
pub(super) mod recovery;
use crate::worktree::git;
use anyhow::ensure;
use std::fs;
use std::io::Write;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ImportReceipt {
    pub id: i64,
    pub revision: i64,
    pub sha256: String,
    pub branch: String,
    pub parent: String,
    pub commit: String,
    pub destination: String,
    pub files: usize,
    pub replaced: usize,
    pub recorded_ms: i64,
}

impl ImportReceipt {
    pub(crate) fn key(id: i64) -> String {
        format!("review-import-v1:{id}")
    }
    pub fn read(db: &Db, item: &ReviewItem) -> Result<Option<Self>> {
        if item.status != ReviewStatus::Imported {
            return Ok(None);
        }
        let Some(raw) = db.meta_get(&Self::key(item.id))? else {
            return Ok(None);
        };
        let r: Self = serde_json::from_str(&raw)?;
        ensure!(r.matches(item), "Receipt does not match this revision");
        Ok(Some(r))
    }

    pub fn verify_commit(&self, item: &ReviewItem) -> Result<()> {
        ensure!(self.matches(item), "Receipt does not match this revision");
        ensure!(
            self.destination == destination_for(item.kind, &item.idea_id, &item.path)?,
            "Invalid import destination"
        );
        let root = crate::guard::dunce_canonical(&item.worktree);
        let repo = git2::Repository::open(&root)?;
        ensure!(
            repo.workdir().is_some_and(|path| crate::guard::dunce_canonical(path) == root),
            "The role checkout is unavailable"
        );
        let commit = repo.find_commit(git2::Oid::from_str(&self.commit)?)?;
        ensure!(
            commit.parent_count() == 1 && commit.parent_id(0)?.to_string() == self.parent,
            "The import parent does not match its receipt"
        );
        Ok(())
    }

    pub fn matches(&self, item: &ReviewItem) -> bool {
        item.status == ReviewStatus::Imported
            && self.id == item.id
            && self.revision == item.revision
            && self.sha256 == item.sha256
            && item.destination.as_ref() == Some(&self.destination)
            && self.files > 0
            && self.replaced <= self.files
            && self.recorded_ms > 0
            && !self.branch.is_empty()
            && !self.branch.chars().any(char::is_control)
            && self.parent != self.commit
            && [&self.parent, &self.commit]
                .iter()
                .all(|s| s.len() == 40 && s.bytes().all(|b| b.is_ascii_hexdigit()))
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct Target {
    pub branch: String,
    pub head: String,
}

// A disconnected read-only sample has no Git worktree. It can compare files,
// but a real decision must have a named branch and a resolved base commit.
pub(super) fn target(root: &Path) -> Result<Option<Target>> {
    let repo = match git2::Repository::open(root) {
        Ok(r) => r,
        Err(e) if e.code() == git2::ErrorCode::NotFound => return Ok(None),
        Err(e) => return Err(e.into()),
    };
    ensure!(
        repo.workdir().is_some_and(
            |p| crate::guard::dunce_canonical(p) == crate::guard::dunce_canonical(root)
        ),
        "Unexpected repository root"
    );
    let head = repo.head()?;
    let oid = head.peel_to_commit()?.id().to_string();
    ensure!(head.is_branch(), "Select the role branch before reviewing");
    Ok(Some(Target {
        branch: head.shorthand().context("Invalid branch")?.to_owned(),
        head: oid,
    }))
}

// A branch can already have been switched before opening the comparison.
// Managed role and parallel task folders have a canonical branch. Standalone
// legacy checkouts still bind the decision to the displayed branch and HEAD.
pub(super) fn review_target(item: &ReviewItem) -> Result<Option<Target>> {
    let root = crate::guard::dunce_canonical(&item.worktree);
    let Some(base) = target(&root)? else {
        return Ok(None);
    };
    if root
        .parent()
        .and_then(Path::file_name)
        .is_some_and(|name| name == crate::worktree::WORKTREES_DIR)
    {
        let name = root
            .file_name()
            .and_then(|s| s.to_str())
            .context("Invalid role folder")?;
        let role = item.role.dir();
        let expected = if name == format!("{role}-{}", item.idea_id) {
            crate::worktree::role_branch(&item.idea_id, item.role)
        } else {
            let digest = name
                .strip_prefix(&format!("{role}-task-"))
                .context("Unexpected role worktree")?;
            ensure!(
                digest.len() == 24 && digest.bytes().all(|b| b.is_ascii_hexdigit()),
                "Invalid task worktree"
            );
            format!("studio/{}/{name}", item.idea_id)
        };
        ensure!(
            base.branch == expected,
            "Restore the owning role branch before reviewing"
        );
    }
    Ok(Some(base))
}

#[derive(Debug, thiserror::Error)]
pub enum ImportFailure {
    #[error("Git did not commit. The previous files were restored. Refresh Review before deciding again.")]
    Restored,
    #[error("Import needs inspection. Keep the staging files and recovery record. Check the role branch before another decision.")]
    Inspect,
}

fn git_index(root: &Path, index: &Path, args: &[&str]) -> Result<String> {
    let result = studio_proc::std_command(studio_proc::Tool::Git.default_program())
        .current_dir(root)
        .env("GIT_INDEX_FILE", index)
        .args(args)
        .output()?;
    ensure!(
        result.status.success(),
        "Git stopped during the reviewed import"
    );
    Ok(String::from_utf8(result.stdout)?.trim_end().to_owned())
}

fn plain(path: &Path) -> Result<bool> {
    match path.symlink_metadata() {
        Ok(m) if m.is_file() => Ok(true),
        Ok(_) => bail!("Not a regular file"),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(e.into()),
    }
}

fn unchanged(root: &Path, path: &Path, expected: &str) -> bool {
    path.strip_prefix(root).ok().is_some_and(|rel| {
        let mut out = root.to_owned();
        for c in rel.components() {
            out.push(c);
            if !out.symlink_metadata().is_ok_and(|m| !m.is_symlink()) {
                return false;
            }
        }
        plain(path).is_ok_and(|v| v) && sha256_file(path).is_ok_and(|h| h == expected)
    })
}

#[derive(Serialize, Deserialize)]
struct Entry {
    source: String,
    destination: String,
    sha256: String,
    previous: Option<String>,
}
#[derive(Serialize, Deserialize)]
struct Record {
    id: i64,
    revision: i64,
    base: Target,
    entries: Vec<Entry>,
    metadata: std::collections::BTreeMap<String, String>,
    #[serde(default)]
    retained_metadata: std::collections::BTreeMap<String, String>,
    #[serde(skip)]
    bodies: std::collections::BTreeMap<String, String>,
}

fn persist(dir: &Path, name: &str, record: &impl Serialize) -> Result<()> {
    let mut file = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(dir.join(name))?;
    serde_json::to_writer_pretty(&mut file, record)?;
    file.flush()?;
    file.sync_all()?;
    Ok(())
}

fn relative(root: &Path, path: &Path) -> Result<String> {
    Ok(path
        .strip_prefix(root)?
        .to_str()
        .context("Invalid file name")?
        .replace('\\', "/"))
}

fn clean_index(root: &Path, head: &str, paths: &[String]) -> Result<()> {
    let mut args = vec![
        "--literal-pathspecs",
        "diff",
        "--cached",
        "--name-only",
        "-z",
        head,
        "--",
    ];
    args.extend(paths.iter().map(String::as_str));
    ensure!(
        git(root, &args)?.is_empty(),
        "This import overlaps files already staged in Git"
    );
    Ok(())
}

impl Record {
    fn prepare(item: &ReviewItem, plan: &ImportPlan, root: &Path) -> Result<Self> {
        let base = plan
            .base
            .clone()
            .context("The role branch is unavailable")?;
        let mut entries = vec![];
        let mut bodies = std::collections::BTreeMap::new();
        let mut metadata = std::collections::BTreeMap::new();
        let assets = root.join("Assets");
        for change in &plan.files {
            let src = Path::new(&item.path).with_file_name(&change.proposed.name);
            let path = root.join(&change.destination);
            ensure!(!change.destination.contains('\\'), "Invalid destination");
            entries.push(Entry {
                source: src
                    .to_str()
                    .context("Invalid submission path")?
                    .replace('\\', "/"),
                destination: change.destination.clone(),
                sha256: change.proposed.sha256.clone(),
                previous: change.current.as_ref().map(|c| c.sha256.clone()),
            });
            for p in path.ancestors().take_while(|p| *p != assets) {
                ensure!(p.starts_with(&assets), "Destination outside Assets");
                if p.extension().is_some_and(|v| v == "meta") {
                    continue;
                }
                let rel = relative(root, p)?;
                let name = format!("{rel}.meta");
                if plan.files.iter().any(|f| f.destination == name) {
                    continue;
                }
                let present = plain(&root.join(&name))?;
                if p == path {
                    ensure!(
                        present == plan.retained_metadata.contains_key(&name),
                        "The Unity importer changed after review"
                    );
                }
                if present {
                    continue;
                }
                let guid = crate::unity_meta::deterministic_guid(&rel);
                let content = if p == path {
                    crate::unity_meta::meta_for_file(&guid)
                } else {
                    crate::unity_meta::meta_for_folder(&guid)
                };
                let hash = sha2::Sha256::digest(content.as_bytes())
                    .iter()
                    .map(|v| format!("{v:02x}"))
                    .collect();
                bodies.insert(name.clone(), content);
                metadata.insert(name, hash);
            }
        }
        Ok(Self {
            id: item.id,
            revision: item.revision,
            base,
            entries,
            metadata,
            retained_metadata: plan.retained_metadata.clone(),
            bodies,
        })
    }

    fn verify_importers(&self, root: &Path) -> Result<()> {
        for (path, hash) in &self.retained_metadata {
            ensure!(
                unchanged(root, &root.join(path), hash),
                "An existing Unity importer changed during review"
            );
        }
        Ok(())
    }

    fn paths(&self, root: &Path) -> Result<(Vec<String>, Vec<String>)> {
        let mut paths = self.metadata.keys().cloned().collect::<Vec<_>>();
        let mut tracked = vec![];
        for e in &self.entries {
            paths.push(e.destination.clone());
            if !git(
                root,
                &["--literal-pathspecs", "ls-files", "-z", "--", &e.source],
            )?
            .is_empty()
            {
                tracked.push(e.source.clone());
            }
        }
        Ok((paths, tracked))
    }

    fn verify_base(&self, root: &Path) -> Result<()> {
        ensure!(
            target(root)?.as_ref() == Some(&self.base)
                && git2::Repository::open(root)?.state() == git2::RepositoryState::Clean,
            "Role checkout changed during review"
        );
        Ok(())
    }

    // Restore only paths this attempt changed. A changed working file or HEAD
    // keeps the original backup and manifest available for manual inspection.
    fn restore(&self, root: &Path, dir: &Path, installed: usize, metas: &[String]) -> Result<()> {
        self.verify_base(root)?;
        for (i, e) in self.entries.iter().enumerate().take(installed) {
            let dest = root.join(&e.destination);
            ensure!(
                unchanged(root, &dest, &e.sha256),
                "Destination edited during import"
            );
            if let Some(hash) = &e.previous {
                ensure!(
                    unchanged(dir, &dir.join(format!("old-{i}")), hash),
                    "Backup changed"
                );
            }
        }
        for path in metas {
            ensure!(
                self.metadata
                    .get(path)
                    .is_some_and(|h| unchanged(root, &root.join(path), h)),
                "Generated metadata changed"
            );
        }
        for path in metas.iter().rev() {
            fs::remove_file(root.join(path))?;
        }
        for (i, e) in self.entries.iter().enumerate().take(installed).rev() {
            let dest = root.join(&e.destination);
            ensure!(unchanged(root, &dest, &e.sha256), "Destination changed");
            fs::remove_file(&dest)?;
            if e.previous.is_some() {
                fs::hard_link(dir.join(format!("old-{i}")), dest)?;
            }
        }
        Ok(())
    }
}

pub(super) fn commit(
    item: &ReviewItem,
    expected: Option<&ImportPlan>,
) -> Result<(ImportReceipt, PathBuf)> {
    commit_inner(item, expected, false)
}

/// Companion offers are add-only. Re-establish this restriction inside the
/// journaled importer, after rebuilding the human comparison.
pub(crate) fn commit_new(
    item: &ReviewItem,
    expected: &ImportPlan,
) -> Result<(ImportReceipt, PathBuf)> {
    commit_inner(item, Some(expected), true)
}

fn commit_inner(
    item: &ReviewItem,
    expected: Option<&ImportPlan>,
    new_only: bool,
) -> Result<(ImportReceipt, PathBuf)> {
    let plan = import_plan(item)?;
    if let Some(shown) = expected {
        ensure!(
            shown == &plan,
            "Import destination or role branch changed. Refresh the comparison."
        );
    }
    let root = crate::guard::dunce_canonical(&item.worktree);
    let record = Record::prepare(item, &plan, &root)?;
    record.verify_base(&root)?;
    record.verify_importers(&root)?;
    let gitdir = git2::Repository::open(&root)?.path().canonicalize()?;
    let dir = gitdir.join("mags-review-import");
    if dir.try_exists()? {
        return Err(ImportFailure::Inspect.into());
    }
    let (paths, tracked) = record.paths(&root)?;
    if new_only {
        ensure!(
            tracked.is_empty()
                && record.entries.iter().all(|e| e.previous.is_none()
                    && record
                        .metadata
                        .contains_key(&format!("{}.meta", e.destination))),
            "Companion import would replace a file or reuse an existing importer"
        );
    }
    let mut all = paths.clone();
    all.extend(tracked.iter().cloned());
    // An already staged deletion disappears from ls-files, but still
    // belongs to the user. Include untracked inputs in the index guard.
    let mut guarded = paths.clone();
    guarded.extend(record.entries.iter().map(|e| e.source.clone()));
    clean_index(&root, &record.base.head, &guarded)?;
    // Do not silently recreate locally removed assets or their Unity GUIDs.
    let mut deleted = vec!["--literal-pathspecs", "ls-files", "--deleted", "-z", "--"];
    deleted.extend(paths.iter().map(String::as_str));
    ensure!(
        git(&root, &deleted)?.is_empty(),
        "A tracked destination was locally removed"
    );
    // A prior unknown outcome must be reconciled before another attempt.
    fs::create_dir(&dir).map_err(|_| ImportFailure::Inspect)?;
    let index = dir.join("index");
    let mut installed = 0;
    let mut metas = vec![];
    let mut committed = false;
    let result = (|| -> Result<ImportReceipt> {
        persist(&dir, "plan.json", &record)?;
        git_index(&root, &index, &["read-tree", &record.base.head])?;
        for (i, e) in record.entries.iter().enumerate() {
            let source = root.join(&e.source);
            ensure!(unchanged(&root, &source, &e.sha256), "Submission changed");
            let new = dir.join(format!("new-{i}"));
            fs::copy(&source, &new)?;
            ensure!(sha256_file(&new)? == e.sha256, "The staged bytes changed");
            let dest = root.join(&e.destination);
            let folder = dest.parent().context("Missing asset folder")?;
            fs::create_dir_all(folder)?;
            ensure!(
                crate::guard::dunce_canonical(folder) == folder,
                "Unsafe destination parent"
            );
            // Reserve the old inode before replacement. A newly appeared file
            // makes hard_link fail without replacing the competing edit.
            if let Some(old) = &e.previous {
                ensure!(unchanged(&root, &dest, old), "The destination changed");
                fs::hard_link(&dest, dir.join(format!("old-{i}")))?;
                fs::remove_file(&dest)?;
            }
            if let Err(err) = fs::hard_link(&new, &dest) {
                if e.previous.is_some() {
                    fs::hard_link(dir.join(format!("old-{i}")), &dest)
                        .map_err(|_| ImportFailure::Inspect)?;
                }
                return Err(err.into());
            }
            installed += 1;
        }
        // Use the established Unity metadata generator. Install each missing
        // file exclusively, so a newly created Unity GUID is never overwritten.
        for (i, (name, body)) in record.bodies.iter().enumerate() {
            let tmp = dir.join(format!("meta-{i}"));
            fs::write(&tmp, body)?;
            let dest = root.join(name);
            let parent = dest.parent().context("Missing metadata folder")?;
            ensure!(
                crate::guard::dunce_canonical(parent) == parent,
                "Unsafe metadata parent"
            );
            fs::hard_link(tmp, dest)?;
            metas.push(name.clone());
        }
        let mut add = vec!["--literal-pathspecs", "add", "--"];
        add.extend(paths.iter().map(String::as_str));
        git_index(&root, &index, &add)?;
        if !tracked.is_empty() {
            let mut rm = vec!["--literal-pathspecs", "rm", "--cached", "-q", "--"];
            rm.extend(tracked.iter().map(String::as_str));
            git_index(&root, &index, &rm)?;
        }
        let tree = git_index(&root, &index, &["write-tree"])?;
        let repo = git2::Repository::open(&root)?;
        let proposed = repo.find_tree(tree.parse()?)?;
        for file in &plan.files {
            blobs::verify(
                &repo,
                &proposed,
                &file.destination,
                &file.proposed.sha256,
                Some(file.proposed.bytes),
            )?;
        }
        for (name, hash) in &record.metadata {
            blobs::verify(
                &repo,
                &proposed,
                name,
                hash,
                Some(record.bodies[name].len() as u64),
            )?;
        }
        record.verify_base(&root)?;
        clean_index(&root, &record.base.head, &guarded)?;
        let verify = || -> Result<()> {
            record.verify_importers(&root)?;
            for e in &record.entries {
                ensure!(
                    unchanged(&root, &root.join(&e.destination), &e.sha256)
                        && unchanged(&root, &root.join(&e.source), &e.sha256),
                    "Asset changed while importing"
                );
            }
            for (path, h) in &record.metadata {
                ensure!(unchanged(&root, &root.join(path), h), "Metadata changed");
            }
            Ok(())
        };
        verify()?;
        let destination = record.entries[0].destination.clone();
        let message = format!(
            "Accept {} for {} (review #{})",
            destination, item.idea_id, item.id
        );
        git_index(
            &root,
            &index,
            &[
                "-c",
                "user.name=MAGS",
                "-c",
                "user.email=studio@localhost",
                "commit",
                "--allow-empty",
                "-q",
                "-m",
                &message,
            ],
        )?;
        committed = true;
        let after = target(&root)?.context("Missing branch after import")?;
        let committed_head = repo.find_commit(after.head.parse()?)?;
        ensure!(
            after.branch == record.base.branch
                && committed_head.parent_count() == 1
                && committed_head.parent_id(0)?.to_string() == record.base.head
                && committed_head.tree_id() == proposed.id(),
            "Unexpected commit contents"
        );
        verify()?;
        clean_index(&root, &record.base.head, &guarded)?;
        let mut restore = vec![
            "--literal-pathspecs",
            "restore",
            "--staged",
            "--source",
            &after.head,
            "--",
        ];
        restore.extend(all.iter().map(String::as_str));
        git(&root, &restore)?;
        ensure!(
            target(&root)?.as_ref() == Some(&after),
            "Branch moved during import"
        );
        verify()?;
        let receipt = ImportReceipt {
            id: item.id,
            revision: item.revision,
            sha256: item.sha256.clone(),
            recorded_ms: crate::db::now_ms(),
            parent: record.base.head.clone(),
            branch: after.branch,
            commit: after.head,
            destination,
            files: record.entries.len(),
            replaced: plan
                .files
                .iter()
                .filter(|f| f.action() == "Replace")
                .count(),
        };
        persist(&dir, "commit.json", &receipt)?;
        Ok(receipt)
    })();
    match result {
        Ok(receipt) => Ok((receipt, dir)),
        Err(e)
            if !committed
                && e.downcast_ref::<ImportFailure>().is_none()
                && record.restore(&root, &dir, installed, &metas).is_ok() =>
        {
            fs::remove_dir_all(dir).map_err(|_| ImportFailure::Inspect)?;
            Err(ImportFailure::Restored.into())
        }
        Err(_) => Err(ImportFailure::Inspect.into()),
    }
}

pub(crate) fn cleanup(item: &ReviewItem, files: &[IncludedFile], dir: &Path) {
    let root = crate::guard::dunce_canonical(&item.worktree);
    let main = root.join(&item.path);
    let mut sources = vec![(main.clone(), &item.sha256)];
    sources.extend(
        files
            .iter()
            .map(|f| (main.with_file_name(&f.name), &f.sha256)),
    );
    for (path, hash) in sources {
        if unchanged(&root, &path, hash) {
            let _ = fs::remove_file(&path);
        }
    }
    let _ = fs::remove_dir_all(dir);
}

#[cfg(test)]
mod tests;
