//! Both Unity importers generated a new GUID for the very same pre-existing C# file.
//! Reuse an existing blob only. A referenced GUID, custom importer or ambiguous
//! ancestry must go through review. Never generate or rewrite Unity metadata.
use super::*;
use anyhow::ensure;
use std::collections::BTreeSet;

fn identity(repo: &Repository, oid: git2::Oid) -> Result<String> {
    let blob = repo.find_blob(oid)?;
    ensure!(blob.size() < 100, "custom importer");
    let s = std::str::from_utf8(blob.content())?.replace("\r\n", "\n");
    let id = s
        .trim_end_matches('\n')
        .strip_prefix("fileFormatVersion: 2\nguid: ")
        .context("non-default metadata")?;
    ensure!(
        id.len() == 32
            && id.bytes().all(|c| c.is_ascii_hexdigit())
            && !id.bytes().all(|c| c == b'0'),
        "invalid GUID"
    );
    Ok(id.to_ascii_lowercase())
}
fn unchanged_script(tree: &git2::Tree, path: &str) -> Result<git2::Oid> {
    let file = tree.get_path(Path::new(path))?;
    ensure!(file.filemode() == 0o100644, "expected ordinary script");
    Ok(file.id())
}
fn verify(root: &Path, paths: &[String]) -> Result<Vec<(String, git2::Oid)>> {
    ensure!(
        !paths.is_empty() && paths.len() <= 32,
        "unexpected conflict set"
    );
    let repo = Repository::open(root)?;
    ensure!(
        repo.state() == git2::RepositoryState::Merge,
        "missing merge"
    );
    let a = repo.head()?.peel_to_commit()?;
    let b = repo.revparse_single("MERGE_HEAD")?.peel_to_commit()?;
    verify_index(root, &repo, &repo.index()?, &a, &b, paths)
}

fn verify_index(
    root: &Path,
    repo: &Repository,
    index: &git2::Index,
    a: &git2::Commit,
    b: &git2::Commit,
    paths: &[String],
) -> Result<Vec<(String, git2::Oid)>> {
    ensure!(
        !paths.is_empty() && paths.len() <= 32,
        "unexpected conflict set"
    );
    let bases = repo.merge_bases(a.id(), b.id())?;
    ensure!(bases.len() == 1, "ambiguous merge base");
    let base = repo.find_commit(bases[0])?.tree()?;
    let left = a.tree()?;
    let right = b.tree()?;

    let mut ids = BTreeSet::new();
    let mut plan = vec![];
    let valid = regex::Regex::new(r"^Assets/(?:[a-zA-Z0-9_ -]+/)*[a-zA-Z0-9_. -]+\.cs\.meta$")?;
    for path in paths {
        ensure!(
            valid.is_match(path) && !path.contains("..") && !root.join(path).is_symlink(),
            "unexpected path"
        );
        let p = Path::new(path);
        ensure!(
            base.get_path(p)
                .is_err_and(|e| e.code() == git2::ErrorCode::NotFound)
                && index.get_path(p, 1).is_none(),
            "already tracked"
        );
        let script = path.trim_end_matches(".meta");
        let original = unchanged_script(&base, script)?;
        ensure!(
            original == unchanged_script(&left, script)?
                && original == unchanged_script(&right, script)?
                && index
                    .get_path(Path::new(script), 0)
                    .is_some_and(|v| v.id == original),
            "script changed"
        );
        for (stage, tree) in [(2, &left), (3, &right)] {
            let entry = index.get_path(p, stage).context("stage missing")?;
            ensure!(
                entry.mode == 0o100644 && entry.id == tree.get_path(p)?.id(),
                "stale index"
            );
            let id = identity(&repo, entry.id)?;
            ensure!(ids.insert(id), "reused GUID");
            if stage == 2 {
                plan.push((path.clone(), entry.id));
            }
        }
    }
    // Scan both complete trees, including binary blobs. Ambiguous or missing
    // results fail closed. Each generated GUID may occur in its own file only.
    let mut args = vec!["grep", "-a", "-i", "-l", "-z", "-F"];
    for id in &ids {
        args.extend(["-e", id.as_str()]);
    }
    let (left_ref, right_ref) = (a.id().to_string(), b.id().to_string());
    args.extend([left_ref.as_str(), right_ref.as_str(), "--"]);
    let found = git(root, &args)?;
    let got: BTreeSet<_> = found.split_terminator('\0').map(str::to_owned).collect();
    let expected: BTreeSet<_> = paths
        .iter()
        .flat_map(|p| [format!("{left_ref}:{p}"), format!("{right_ref}:{p}")])
        .collect();
    ensure!(got == expected, "a script ID is referenced elsewhere");
    Ok(plan)
}
pub(super) fn adopt(root: &Path, paths: &[String], msg: &str) -> Result<bool> {
    let (journals, metadata): (Vec<_>, Vec<_>) =
        paths.iter().cloned().partition(|path| super::automatic::note(path));
    let plan = verify(root, &metadata)?;
    for (path, id) in &plan {
        git(root, &["checkout", "--ours", "--", path])?;
        git(root, &["add", "--", path])?;
        ensure!(
            git(root, &["rev-parse", &format!(":{path}")])?.trim() == id.to_string(),
            "metadata changed"
        );
    }
    // The caller aborts the entire Git merge on any refusal. For a mixed
    // set, only the existing journal verifier may commit the staged result.
    if !journals.is_empty() {
        return super::automatic::join_notes(root, &journals, msg);
    }
    git(
        root,
        &[
            "-c",
            "user.name=MAGS",
            "-c",
            "user.email=studio@localhost",
            "commit",
            "-q",
            "-m",
            msg,
        ],
    )?;
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    #[test]
    fn preparation_reports_source_conflicts_before_generated_files() -> Result<()> {
        let dir = crate::worktree::tests::init_repo();
        let root = dir.path();
        git(root, &["checkout", "-b", "parallel"])?;
        for side in ["parallel", "main"] {
            git(root, &["checkout", side])?;
            for i in 0..8 {
                fs::write(root.join(format!("Assets/Worker{i}.cs")), side)?;
                if i < 5 {
                    fs::write(root.join(format!("Assets/Worker{i}.cs.meta")), side)?;
                }
            }
            commit_all(root, side)?;
        }
        let repo = Repository::open(root)?;
        let a = repo.head()?.peel_to_commit()?;
        let b = repo.revparse_single("parallel")?.peel_to_commit()?;
        let mut index = repo.merge_commits(&a, &b, None)?;
        let entries = |i: &git2::Index| i.iter().map(|e| (e.path, e.id, e.flags)).collect::<Vec<_>>();
        let before = entries(&index);
        for allow in [true, false] {
            let error = prepare_input(root, &repo, &mut index, &a, &b, allow,
                ("join-ownership", "capture", "published")).unwrap_err().to_string();
            assert!(error.contains("13 conflicts") && error.contains("8 source"), "{error}");
            for i in 0..8 {
                assert!(error.contains(&format!("Assets/Worker{i}.cs")), "{error}");
            }
            assert_eq!(entries(&index), before);
            assert_eq!(repo.head()?.target(), Some(a.id()));
        }
        Ok(())
    }

    #[test]
    fn journal_and_script_id_are_accepted_or_refused_together() -> Result<()> {
        for (referenced, edited) in [(false, false), (true, false), (false, true)] {
            let dir = crate::worktree::tests::init_repo();
            let root = dir.path();
            let note = ".gamedev-agent/unity-systems/MEMORY.md";
            let path = "Assets/_Project/Scripts/A.cs.meta";
            fs::create_dir_all(root.join(note).parent().unwrap())?;
            fs::write(root.join(note), "shared entry\n")?;
            git(root, &["add", "-f", "--", note])?;
            commit_all(root, "shared history")?;
            git(root, &["checkout", "-b", "parallel"])?;
            let incoming = "fileFormatVersion: 2\nguid: 123456789abcdeff123456789abcdeff\n";
            fs::write(root.join(path), incoming)?;
            fs::write(root.join(note), "shared entry\nsecond worker\n")?;
            if referenced {
                fs::write(root.join("Assets/ref.txt"), "link 123456789abcdeff123456789abcdeff")?;
            }
            commit_all(root, "import right")?;
            git(root, &["checkout", "main"])?;
            let primary = incoming.replace("12345678", "abcd0123");
            fs::write(root.join(path), &primary)?;
            let initial = if edited { "rewritten entry\nfirst worker\n" } else { "shared entry\nfirst worker\n" };
            fs::write(root.join(note), initial)?;
            commit_all(root, "import left")?;
            let repo = Repository::open(root)?;
            let left = repo.head()?.peel_to_commit()?;
            let right = repo.revparse_single("parallel")?.peel_to_commit()?;
            let refuse = referenced || edited;
            let mut index = repo.merge_commits(&left, &right, None)?;
            assert!(index.has_conflicts());
            let result = prepare_input(root, &repo, &mut index, &left, &right, true,
                ("join-ownership", "#33/integrate", "#3/project@12345678"));
            assert_eq!(result.is_err(), refuse);
            if let Err(err) = result {
                let text = err.to_string();
                assert!(text.starts_with("merge conflict preparing join-ownership"));
                for part in ["#33/integrate", "#3/project@12345678", &right.id().to_string()[..12], path, note] {
                    assert!(text.contains(part), "{text}");
                }
            }
            assert_eq!(repo.head()?.target(), Some(left.id()));
            assert_eq!(fs::read_to_string(root.join(note))?, initial);
            let outcome = merge_task_branch(root, "parallel", "checked", true)?;
            assert_eq!(matches!(outcome, MergeOutcome::Conflict(_)), refuse);
            assert_eq!(fs::read_to_string(root.join(path))?, primary);
            assert_eq!(repo.state(), git2::RepositoryState::Clean);
            assert!(git(root, &["status", "--porcelain"])?.is_empty());
            let head = repo.head()?.peel_to_commit()?;
            if refuse {
                assert_eq!(head.id(), left.id());
                assert_eq!(fs::read_to_string(root.join(note))?, initial);
            } else {
                assert_eq!(head.parent_count(), 2);
                assert_eq!(head.tree_id(), index.write_tree_to(&repo)?);
                assert_eq!(fs::read_to_string(root.join(note))?, "shared entry\nfirst worker\nsecond worker\n");
            }
        }
        Ok(())
    }

    #[test]
    fn default_add_add_requires_unchanged_unreferenced_script() {
        for referenced in [true, false] {
            let dir = crate::worktree::tests::init_repo();
            let root = dir.path();
            let path = "Assets/_Project/Scripts/A.cs.meta";
            git(root, &["checkout", "-b", "parallel"]).unwrap();
            let incoming = "fileFormatVersion: 2\nguid: 123456789abcdeff123456789abcdeff\n";
            fs::write(root.join(path), incoming).unwrap();
            if referenced {
                fs::write(
                    root.join("Assets/ref.txt"),
                    "link 123456789abcdeff123456789abcdeff",
                )
                .unwrap();
            }
            commit_all(root, "import 1").unwrap();
            git(root, &["checkout", "main"]).unwrap();
            let primary = incoming.replace("12345678", "abcd0123");
            fs::write(root.join(path), &primary).unwrap();
            commit_all(root, "import 2").unwrap();
            let outcome = merge_task_branch(root, "parallel", "checked", true).unwrap();
            assert_eq!(matches!(outcome, MergeOutcome::Conflict(_)), referenced);
            assert_eq!(fs::read_to_string(root.join(path)).unwrap(), primary);
        }
    }
}

/// Optional offline regression with a caller-supplied read-only object store.
/// Only the temporary clone is checked out or merged.
#[test]
fn replay_import_in_disposable_repository() {
    let Some(path) = std::env::var_os("MAGS_TEST_SCRIPT_IMPORT_REPO") else {
        return;
    };
    let a = std::env::var("MAGS_TEST_SCRIPT_IMPORT_HEAD").unwrap();
    let b = std::env::var("MAGS_TEST_SCRIPT_IMPORT_OTHER").unwrap();
    let source = Repository::open(path).unwrap();
    let parent = source.find_commit(a.parse().unwrap()).unwrap();
    let other = source.find_commit(b.parse().unwrap()).unwrap();
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let copy = Repository::init(root).unwrap();
    let objects = source.commondir().join("objects").canonicalize().unwrap();
    std::fs::write(
        copy.path().join("objects/info/alternates"),
        format!("{}\n", objects.display()),
    )
    .unwrap();
    // Sparse index and working tree keep the case independent of Unity and LFS.
    git(
        root,
        &[
            "sparse-checkout",
            "set",
            "--no-cone",
            "/Assets/_Project/Scripts/Gameplay/Heartjack/",
            "/Assets/_Project/Scripts/Starter/ThirdPerson/",
            "/Assets/_Project/Tests/PlayMode/Heartjack/",
        ],
    )
    .unwrap();
    git(root, &["checkout", "-b", "fixture", &a]).unwrap();
    let result = merge_task_branch(root, &b, "Replay generated sidecars", true).unwrap();
    assert!(matches!(result, MergeOutcome::Merged), "{result:?}");
    let head = copy.head().unwrap().peel_to_commit().unwrap();
    assert!(
        copy.graph_descendant_of(head.id(), parent.id()).unwrap()
            && copy.graph_descendant_of(head.id(), other.id()).unwrap()
    );
    assert!(!copy.index().unwrap().has_conflicts());
    println!("PASS two-parent script import merge {}", head.id());
}

// Report original pinned inputs, not the temporary commit that combines
// earlier inputs. Capture paths before the private index can be modified.
pub(crate) fn prepare_input(
    root: &Path,
    repo: &Repository,
    index: &mut git2::Index,
    a: &git2::Commit,
    b: &git2::Commit,
    allow: bool,
    (task, label, prior): (&str, &str, &str),
) -> Result<()> {
    if !index.has_conflicts() {
        return Ok(());
    }
    let clip = |s: &str, limit| s.chars().flat_map(char::escape_default).take(limit).collect::<String>();
    // Keep the diagnostic bounded even for a large import. A journal or
    // generated sidecar must not crowd a source conflict out of the preview.
    const MAX_PATHS: usize = 12;
    let mut sources = Vec::new();
    let mut auxiliary = Vec::new();
    let mut total = 0;
    let mut source_count = 0;
    for conflict in index.conflicts()? {
        let c = conflict?;
        total += 1;
        if let Some(entry) = c.our.or(c.their).or(c.ancestor) {
            let path = String::from_utf8_lossy(&entry.path);
            let group = if path.ends_with(".cs.meta") || super::automatic::note(&path) {
                &mut auxiliary
            } else {
                source_count += 1;
                &mut sources
            };
            if group.len() < MAX_PATHS {
                group.push(clip(&path, 135));
            }
        }
    }
    let result = if allow {
        resolve_dependency_index(root, repo, index, a, b)
    } else {
        Err(anyhow::anyhow!("automatic resolution disabled"))
    };
    if let Err(error) = result {
        let mut paths = sources.into_iter().chain(auxiliary).take(MAX_PATHS).collect::<Vec<_>>();
        if total > paths.len() {
            paths.push(format!("{} more", total - paths.len()));
        }
        let count = if total == 1 {
            "Conflicts in".to_owned()
        } else {
            format!("{total} conflicts ({source_count} source) in")
        };
        bail!("merge conflict preparing {} from {}@{} with {}. {}. {} {}. Both inputs retained.",
            clip(task, 80), clip(label, 100), &b.id().to_string()[..12], clip(prior, 180),
            clip(&error.to_string(), 150), count, paths.join(", "));
    }
    Ok(())
}

// A prerequisite can contain both generated .cs.meta sidecars and additive
// role notes. Verify the entire set against immutable trees before editing
// the private merge index. No checkout, live branch or source file is touched.
pub(crate) fn resolve_dependency_index(
    root: &Path,
    repo: &Repository,
    index: &mut git2::Index,
    a: &git2::Commit,
    b: &git2::Commit,
) -> Result<()> {
    if !index.has_conflicts() {
        return Ok(());
    }
    let bases = repo.merge_bases(a.id(), b.id())?;
    ensure!(!bases.is_empty(), "Unrelated prerequisite histories");
    let left = a.tree()?;
    let right = b.tree()?;
    let mut notes = Vec::new();
    let mut sidecars = Vec::new();
    for conflict in index.conflicts()? {
        let c = conflict?;
        let ours = c.our.context("deleted input")?;
        let theirs = c.their.context("deleted input")?;
        ensure!(
            ours.path == theirs.path && ours.mode == 0o100644 && theirs.mode == ours.mode,
            "renamed or non-regular input"
        );
        let path = std::str::from_utf8(&ours.path)?.to_owned();
        if path.ends_with(".cs.meta") {
            ensure!(bases.len() == 1, "Ambiguous script metadata ancestry");
            sidecars.push(path);
            continue;
        }
        ensure!(
            super::automatic::note(&path),
            "Conflicting source file {path} requires review"
        );
        let ancestor = c.ancestor.context("Missing note base")?;
        let p = Path::new(&path);
        ensure!(
            ancestor.path == ours.path
                && ancestor.mode == ours.mode
                && (bases.len() > 1 || repo.find_commit(bases[0])?.tree()?.get_path(p)?.id() == ancestor.id)
                && left.get_path(p)?.id() == ours.id
                && right.get_path(p)?.id() == theirs.id,
            "Changed note inputs"
        );
        let load = |id| -> Result<String> {
            Ok(std::str::from_utf8(repo.find_blob(id)?.content())?.to_string())
        };
        let (one, two) = (load(ours.id)?, load(theirs.id)?);
        let text = if bases.len() == 1 {
            let before = load(ancestor.id)?;
            super::automatic::join_sections(&before, &one, &two)
                .or_else(|| super::automatic::append_both(&before, &one, &two))
        } else {
            super::automatic::parallel_notes(repo, &path, &one, &two, a.id(), b.id())
        }.or_else(|| super::automatic::deduplicated_note(&one, &two))
            .context("Overlapping note edits")?;
        notes.push((path, repo.blob(text.as_bytes())?));
    }
    if !sidecars.is_empty() {
        notes.extend(verify_index(root, repo, index, a, b, &sidecars)?);
    }
    for (name, id) in notes {
        let path = Path::new(&name);
        let mut entry = index.get_path(path, 2).context("Missing original stage")?;
        entry.id = id;
        entry.flags &= !0x3000;
        entry.file_size = repo.find_blob(id)?.size().try_into()?;
        index.conflict_remove(path)?;
        index.add(&entry)?;
    }
    ensure!(!index.has_conflicts(), "Unresolved inputs");
    Ok(())
}

#[test]
fn replay_cross_workflow_notes_and_sidecars_without_modifying_sources() -> Result<()> {
    let Some(root) = std::env::var_os("MAGS_CROSS_REPO") else {
        return Ok(());
    };
    let source = Repository::open(root)?;
    let temp = tempfile::tempdir()?;
    let r = Repository::init(temp.path())?;
    let objects = source.commondir().join("objects").canonicalize()?;
    std::fs::write(
        r.path().join("objects/info/alternates"),
        format!("{}\n", objects.display()),
    )?;
    let mut next = r.find_commit(std::env::var("MAGS_CROSS_BASE")?.parse()?)?;
    let sig = git2::Signature::now("MAGS", "studio@localhost")?;
    for rev in std::env::var("MAGS_CROSS_TIPS")?.split(',') {
        let incoming = r.find_commit(rev.parse()?)?;
        let mut index = r.merge_commits(&next, &incoming, None)?;
        let count = index.conflicts()?.count();
        resolve_dependency_index(temp.path(), &r, &mut index, &next, &incoming)?;
        let tree = r.find_tree(index.write_tree_to(&r)?)?;
        let oid = r.commit(
            None,
            &sig,
            &sig,
            "Disposable input rehearsal",
            &tree,
            &[&next, &incoming],
        )?;
        println!("Verified {count} cross-workflow conflicts for {rev} in scratch only");
        next = r.find_commit(oid)?;
    }
    Ok(())
}
