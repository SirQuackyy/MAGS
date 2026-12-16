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
    let bases = repo.merge_bases(a.id(), b.id())?;
    ensure!(bases.len() == 1, "ambiguous merge base");
    let base = repo.find_commit(bases[0])?.tree()?;
    let left = a.tree()?;
    let right = b.tree()?;
    let index = repo.index()?;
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
    args.extend(["HEAD", "MERGE_HEAD", "--"]);
    let found = git(root, &args)?;
    let got: BTreeSet<_> = found.split_terminator('\0').map(str::to_owned).collect();
    let expected: BTreeSet<_> = paths
        .iter()
        .flat_map(|p| [format!("HEAD:{p}"), format!("MERGE_HEAD:{p}")])
        .collect();
    ensure!(got == expected, "a script ID is referenced elsewhere");
    Ok(plan)
}
pub(super) fn adopt(root: &Path, paths: &[String], msg: &str) -> Result<bool> {
    let plan = verify(root, paths)?;
    for (path, id) in &plan {
        git(root, &["checkout", "--ours", "--", path])?;
        git(root, &["add", "--", path])?;
        ensure!(
            git(root, &["rev-parse", &format!(":{path}")])?.trim() == id.to_string(),
            "metadata changed"
        );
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
