//! Reconcile the one safe interrupted state: a checked commit exists and
//! SQLite did not record it. The user confirms the exact receipt. This
//! path never calls git add/commit, runs a generator, or rewrites an asset.
use super::*;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Recovery {
    Inspect,
    Confirm(ImportReceipt),
}

pub(crate) fn journal(root: &Path) -> Result<Option<PathBuf>> {
    let repo = match git2::Repository::open(root) {
        Ok(r) => r,
        Err(e) if e.code() == git2::ErrorCode::NotFound => return Ok(None),
        Err(e) => return Err(e.into()),
    };
    let dir = repo.path().canonicalize()?.join("mags-review-import");
    match dir.symlink_metadata() {
        Ok(m) if m.is_dir() && !m.is_symlink() => Ok(Some(dir)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        _ => Err(ImportFailure::Inspect.into()),
    }
}

pub(crate) fn require_clear(item: &ReviewItem) -> Result<()> {
    require_clear_root(&item.worktree)
}

pub(crate) fn require_clear_root(root: &Path) -> Result<()> {
    if journal(root)?.is_some() {
        return Err(ImportFailure::Inspect.into());
    }
    Ok(())
}

pub(crate) fn inspect(item: &ReviewItem, plan: &ImportPlan) -> Option<Recovery> {
    match journal(&item.worktree) {
        Ok(None) => None,
        Ok(Some(dir)) => Some(match verify(item, plan, &dir) {
            Ok(r) => Recovery::Confirm(r),
            Err(_) => Recovery::Inspect,
        }),
        Err(_) => Some(Recovery::Inspect),
    }
}

fn read<T: serde::de::DeserializeOwned>(dir: &Path, name: &str) -> Result<T> {
    let file = dir.join(name);
    ensure!(
        plain(&file)? && file.metadata()?.len() <= 2 * 1024 * 1024,
        "Invalid import evidence"
    );
    Ok(serde_json::from_slice(&fs::read(file)?)?)
}

fn verify(item: &ReviewItem, plan: &ImportPlan, dir: &Path) -> Result<ImportReceipt> {
    let r: ImportReceipt = read(dir, "commit.json")?;
    let record: Record = read(dir, "plan.json")?;
    let root = crate::guard::dunce_canonical(&item.worktree);
    let mut approved = item.clone();
    approved.status = ReviewStatus::Imported;
    approved.destination = Some(destination_for(item.kind, &item.idea_id, &item.path)?);
    ensure!(
        r.matches(&approved)
            && plan.base() == Some((r.branch.as_str(), r.commit.as_str()))
            && record.id == item.id
            && record.revision == item.revision
            && record.base.branch == r.branch
            && record.base.head == r.parent
            && record.entries.len() == r.files
            && plan.files.len() == r.files,
        "The approval or checkout has changed"
    );
    let repo = git2::Repository::open(&root)?;
    let head = repo.find_commit(git2::Oid::from_str(&r.commit)?)?;
    ensure!(
        repo.state() == git2::RepositoryState::Clean
            && head.parent_count() == 1
            && head.parent_id(0)?.to_string() == r.parent,
        "The import commit changed"
    );
    let tree = head.tree()?;
    let mut guarded = Vec::new();
    let mut allowed_meta = std::collections::BTreeSet::new();
    for (change, e) in plan.files.iter().zip(&record.entries) {
        if let Some(path) = change.importer(&plan.files) {
            let expected = record
                .retained_metadata
                .get(&path)
                .or_else(|| record.metadata.get(&path));
            ensure!(
                expected.is_some() && plan.retained_metadata.get(&path) == expected,
                "The Unity importer no longer matches the interrupted approval"
            );
        }
        let source = Path::new(&item.path).with_file_name(&change.proposed.name);
        ensure!(
            source == Path::new(&e.source)
                && e.destination == change.destination
                && e.sha256 == change.proposed.sha256
                && change.current.as_ref() == Some(&change.proposed)
                && unchanged(&root, &root.join(&source), &e.sha256)
                && tree.get_path(&source).is_err(),
            "Import files have changed"
        );
        let dest = Path::new(&change.destination);
        for p in dest.ancestors().take_while(|p| *p != Path::new("Assets")) {
            ensure!(p.starts_with("Assets"), "Invalid import path");
            allowed_meta.insert(format!("{}.meta", p.to_string_lossy().replace('\\', "/")));
        }
        blobs::verify(
            &repo,
            &tree,
            &change.destination,
            &e.sha256,
            Some(change.proposed.bytes),
        )?;
        guarded.push(e.destination.clone());
        guarded.push(e.source.clone());
    }
    for (name, h) in &record.metadata {
        ensure!(
            allowed_meta.contains(name) && unchanged(&root, &root.join(name), h),
            "Metadata changed"
        );
        blobs::verify(
            &repo,
            &tree,
            name,
            h,
            Some(root.join(name).metadata()?.len()),
        )?;
        guarded.push(name.clone());
    }
    let changed = git(
        &root,
        &[
            "diff",
            "--no-renames",
            "--name-only",
            "-z",
            &r.parent,
            &r.commit,
            "--",
        ],
    )?;
    ensure!(
        changed
            .split_terminator('\0')
            .all(|p| guarded.iter().any(|g| g == p)),
        "Unexpected commit paths"
    );
    clean_index(&root, &r.commit, &guarded)?;
    ensure!(target(&root)? == plan.base, "The role checkout changed");
    Ok(r)
}

pub fn recover_receipt(db: &Db, id: i64, expected: &ImportReceipt) -> Result<ReviewItem> {
    let (item, _, files) = verified_pending(db, id)?;
    let dest = destination_for(item.kind, &item.idea_id, &item.path)?;
    db.import_pending(
        &item,
        &dest,
        Some(expected),
        || {
            let plan = import_plan(&item)?;
            let Some(Recovery::Confirm(receipt)) = plan.recovery else {
                return Err(ImportFailure::Inspect.into());
            };
            ensure!(&receipt == expected, "The recovery evidence changed");
            let dir = journal(&item.worktree)?.context("Missing recovery evidence")?;
            Ok((receipt, dir))
        },
        |dir| cleanup(&item, &files, dir),
    )?;
    db.review_item(id)?.context("Missing review after recovery")
}
