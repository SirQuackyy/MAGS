//! Noninteractive merges from the scheduler must not open an external resolver.
//! Limit automatic reconciliation to known append-only notes and test artifacts.
use super::*;
use std::sync::LazyLock;

fn sidecar(path: &str) -> bool {
    static NAME: LazyLock<regex::Regex> = LazyLock::new(|| {
        regex::Regex::new(
        r"^Assets/InitTestScene[0-9a-fA-F]{8}(-[0-9a-fA-F]{4}){3}-[0-9a-fA-F]{12}\.unity\.meta$"
    ).unwrap()
    });
    NAME.is_match(path)
}

// Don't stage Unity Test Framework's orphan sidecars. Leave tracked files,
// real scenes and files with non-default importer settings alone.
pub(super) fn test_exclusions(root: &Path) -> Result<Vec<String>> {
    static EMPTY: LazyLock<regex::Regex> = LazyLock::new(|| {
        regex::Regex::new(
        r"\AfileFormatVersion: 2\nguid: [a-fA-F0-9]{32}\nDefaultImporter:\n  externalObjects: \{\}\n  userData: *\n  assetBundleName: *\n  assetBundleVariant: *\n?\z"
    ).unwrap()
    });
    let mut paths = vec![];
    let untracked = git(
        root,
        &[
            "ls-files",
            "--others",
            "--exclude-standard",
            "-z",
            "--",
            "Assets/InitTestScene*.unity.meta",
        ],
    )?;
    for path in untracked.split_terminator('\0').filter(|p| sidecar(p)) {
        let file = root.join(path);
        if file.is_symlink()
            || !file.is_file()
            || root.join(path.trim_end_matches(".meta")).try_exists()?
        {
            continue;
        }
        if file.metadata()?.len() < 512
            && std::fs::read_to_string(file)
                .is_ok_and(|text| EMPTY.is_match(&text.replace("\r\n", "\n")))
        {
            paths.push(format!(":(exclude,literal){path}"));
        }
    }
    Ok(paths)
}

pub(super) fn note(path: &str) -> bool {
    crate::roles::ALL_ROLES
        .iter()
        .any(|role| path == format!(".gamedev-agent/{}/MEMORY.md", role.dir()))
}

// Old commits may already contain sidecars. Git similarity matching pairs
// unrelated GUIDs. Only turn it off for this merge when all detected renames
// on both branches are generated names with no corresponding tracked scene.
pub(super) fn only_test_renames(root: &Path, branch: &str) -> Result<bool> {
    let base = git(root, &["merge-base", "HEAD", branch])?;
    let mut found = false;
    for rev in ["HEAD", branch] {
        let names = git(
            root,
            &[
                "diff",
                "--no-ext-diff",
                "--diff-filter=R",
                "--name-status",
                "-M",
                "-z",
                base.trim(),
                rev,
                "--",
            ],
        )?;
        let mut parts = names.split_terminator('\0');
        while let Some(kind) = parts.next() {
            let (Some(from), Some(to)) = (parts.next(), parts.next()) else {
                return Ok(false);
            };
            if !kind.starts_with('R') || !sidecar(from) || !sidecar(to) {
                return Ok(false);
            }
            for (revision, path) in [(base.trim(), from), (rev, to)] {
                if !git(
                    root,
                    &["ls-tree", revision, "--", path.trim_end_matches(".meta")],
                )?
                .is_empty()
                {
                    return Ok(false);
                }
            }
            found = true;
        }
    }
    Ok(found)
}

// memory_append can add a bullet at the end of any section, including
// several sections in one branch. Require every original line, in order,
// and accept only new, complete bullet lines. Never union edited prose.
pub(super) fn join_sections(base: &str, ours: &str, theirs: &str) -> Option<String> {
    fn additions<'a>(base: &str, side: &'a str) -> Option<Vec<Vec<&'a str>>> {
        let mut lines = side.split_inclusive('\n').peekable();
        let mut groups = Vec::new();
        let mut fresh = std::collections::HashSet::new();
        let mut in_section = false;
        for expected in base.split_inclusive('\n').map(Some).chain([None]) {
            let mut extra = Vec::new();
            while lines.peek().copied() != expected {
                let line = lines.next()?;
                if !line.starts_with("- ")
                    || line.trim().len() < 3
                    || !line.ends_with('\n')
                    || line.contains('\0')
                    || !fresh.insert(line)
                {
                    return None;
                }
                extra.push(line);
            }
            if !extra.is_empty() && !in_section {
                return None;
            }
            in_section |= expected.is_some_and(|line| line.starts_with("## "));
            groups.push(extra);
            lines.next();
        }
        Some(groups)
    }
    if base.is_empty() || !base.ends_with('\n') {
        return None;
    }
    let left = additions(base, ours)?;
    let right = additions(base, theirs)?;
    let mut out = String::new();
    for (i, original) in base.split_inclusive('\n').chain([""]).enumerate() {
        // A shared bullet is an anchor. Emitting all of one side first
        // can move a shared bullet ahead of its predecessors on the other
        // side. Keep both histories as subsequences, or refuse the merge.
        let mut right_idx = 0;
        let positions: std::collections::HashMap<_, _> = right[i]
            .iter().enumerate().map(|(n, line)| (*line, n)).collect();
        for &line in &left[i] {
            if let Some(&pos) = positions.get(line) {
                if pos < right_idx { return None; }
                for entry in &right[i][right_idx..pos] { out.push_str(entry); }
                right_idx = pos + 1;
            }
            out.push_str(line);
        }
        for entry in &right[i][right_idx..] { out.push_str(entry); }
        out.push_str(original);
    }
    Some(out)
}

// Criss-cross merges may have a synthetic stage 1 containing conflict
// markers. Verify both tips against every actual merge base. Only use a
// result which extends both tips by complete bullets in the same sections.
// A previous merge can put the same complete bullet in a section twice.
// Accept an already-recorded, deduplicated version only when every section
// has the same facts and both sides have identical non-bullet content.
pub(super) fn deduplicated_note(ours: &str, theirs: &str) -> Option<String> {
    use std::collections::BTreeSet;
    fn facts(note: &str) -> Option<(Vec<&str>, Vec<BTreeSet<&str>>, usize)> {
        if !note.ends_with('\n') { return None; }
        let mut structure = Vec::new();
        let mut sections = Vec::<BTreeSet<&str>>::new();
        let mut repeats = 0;
        for line in note.lines() {
            if line.contains('\0') || line.starts_with("<<<<<<<")
                || line.starts_with("=======") || line.starts_with(">>>>>>>") { return None; }
            if line.starts_with("## ") {
                sections.push(BTreeSet::new());
            }
            if line.starts_with("- ") && line.trim().len() >= 3 {
                let section = sections.last_mut()?;
                if !section.insert(line) { repeats += 1; }
            } else {
                structure.push(line);
            }
        }
        Some((structure, sections, repeats))
    }
    let (left, left_sections, left_repeats) = facts(ours)?;
    let (right, right_sections, right_repeats) = facts(theirs)?;
    if left != right || left_sections != right_sections { return None; }
    match (left_repeats, right_repeats) {
        (0, 1..) => Some(ours.to_owned()),
        (1.., 0) => Some(theirs.to_owned()),
        _ => None,
    }
}

#[test]
fn journal_recovery_preserves_distinct_entries_and_headings() {
    let base = "## Decisions\n- base\n- anchor\n";
    let ours = "## Decisions\n- base\n- implementation\n- anchor\n";
    let theirs = "## Decisions\n- base\n- anchor\n- QA\n";
    assert_eq!(join_sections(base, ours, theirs).unwrap(),
        "## Decisions\n- base\n- implementation\n- anchor\n- QA\n");
    let duplicate = "## Decisions\n- base\n- anchor\n- base\n";
    assert_eq!(deduplicated_note(duplicate, base).as_deref(), Some(base));
    assert!(deduplicated_note(duplicate, theirs).is_none());
    assert!(deduplicated_note(duplicate, &base.replace("Decisions", "Release")).is_none());
}

pub(super) fn parallel_notes(repo: &Repository, path: &str, ours: &str, theirs: &str,
                            left: git2::Oid, right: git2::Oid) -> Option<String> {
    fn extends(base: &str, tip: &str) -> bool {
        if base.is_empty() || !base.ends_with('\n') || !tip.ends_with('\n') { return false; }
        let mut old = base.lines().peekable();
        let mut section = false;
        for line in tip.lines() {
            if line.contains('\0') || line.starts_with("<<<<<<<") || line.starts_with("=======")
                || line.starts_with(">>>>>>>") { return false; }
            if old.peek().copied() == Some(line) {
                old.next();
                section |= line.starts_with("## ");
            } else if !section || !line.starts_with("- ") || line.trim().len() < 3 {
                return false;
            }
        }
        old.next().is_none()
    }
    let heads = repo.merge_bases(left, right).ok()?;
    if heads.len() < 2 {return None;}
    let mut result = None;
    for head in heads.iter() {
        let entry = repo.find_commit(*head).ok()?.tree().ok()?.get_path(Path::new(path)).ok()?;
        if entry.filemode() != 0o100644 {return None;}
        let blob = repo.find_blob(entry.id()).ok()?;
        let base = std::str::from_utf8(blob.content()).ok()?;
        if !extends(base, ours) || !extends(base, theirs) {return None;}
        if let Some(joined) = join_sections(base,ours,theirs) {
            if extends(ours,&joined) && extends(theirs,&joined) {
                if result.as_ref().is_some_and(|prev| prev != &joined) {return None;}
                result=Some(joined);
            }
        }
    }
    if extends(ours,theirs) {return Some(theirs.to_owned());}
    if extends(theirs,ours) {return Some(ours.to_owned());}
    result
}

pub(super) fn append_both(base: &str, ours: &str, theirs: &str) -> Option<String> {
    if !base.ends_with('\n') || !ours.ends_with('\n') || !theirs.ends_with('\n') {
        return None;
    }
    let left = ours.strip_prefix(base)?;
    let right = theirs.strip_prefix(base)?;
    if left.is_empty() || right.is_empty() {
        return None;
    }
    if right.starts_with(left) {
        return Some(theirs.to_owned());
    }
    if left.starts_with(right) {
        return Some(ours.to_owned());
    }
    if right
        .lines()
        .any(|s| !s.trim().is_empty() && left.lines().any(|l| l == s))
    {
        return None;
    }
    Some(format!("{ours}{right}"))
}

pub(super) fn join_notes(root: &Path, conflicts: &[String], message: &str) -> Result<bool> {
    if conflicts.is_empty() || !conflicts.iter().all(|p| note(p)) {
        return Ok(false);
    }
    let repo = Repository::open(root)?;
    let index = repo.index()?;
    let mut plans = vec![];
    for path in conflicts {
        let load = |stage| -> Result<String> {
            let entry = index
                .get_path(Path::new(path), stage)
                .context("missing note stage")?;
            if entry.mode != 0o100644 {
                bail!("not a regular note")
            }
            let blob = repo.find_blob(entry.id)?;
            Ok(std::str::from_utf8(blob.content())?.to_owned())
        };
        let file = root.join(path);
        if file.is_symlink() || !file.is_file() {
            return Ok(false);
        }
        let (base, ours, theirs) = (load(1)?, load(2)?, load(3)?);
        let left = repo.head()?.peel_to_commit()?;
        let right = repo.revparse_single("MERGE_HEAD")?.peel_to_commit()?;
        let p = Path::new(path);
        if left.tree()?.get_path(p)?.id() != index.get_path(p, 2).unwrap().id
            || right.tree()?.get_path(p)?.id() != index.get_path(p, 3).unwrap().id {
            return Ok(false);
        }
        let bases = repo.merge_bases(left.id(), right.id())?;
        let body = if bases.len() == 1 {
            let entry = repo.find_commit(bases[0])?.tree()?.get_path(p)?;
            if entry.filemode() != 0o100644 || entry.id() != index.get_path(p, 1).unwrap().id {
                return Ok(false);
            }
            join_sections(&base, &ours, &theirs).or_else(|| append_both(&base, &ours, &theirs))
        } else {
            // The stage-1 blob may itself contain Git conflict markers.
            parallel_notes(&repo, path, &ours, &theirs, left.id(), right.id())
        };
        let Some(body) = body.or_else(|| deduplicated_note(&ours, &theirs))
        else {
            return Ok(false);
        };
        plans.push((path, file, body));
    }
    for (path, file, body) in plans {
        std::fs::write(file, body)?;
        git(root, &["add", "--", path])?;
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
            message,
        ],
    )?;
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    const A: &str = "Assets/InitTestScene11111111-2222-3333-4444-555555555555.unity.meta";
    const B: &str = "Assets/InitTestSceneaaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeee.unity.meta";
    const C: &str = "Assets/InitTestScene00000000-aaaa-3333-9999-777777777777.unity.meta";
    fn metadata(guid: char) -> String {
        format!("fileFormatVersion: 2\nguid: {}\nDefaultImporter:\n  externalObjects: {{}}\n  userData: \n  assetBundleName: \n  assetBundleVariant: \n",guid.to_string().repeat(32))
    }
    #[test]
    fn only_untracked_default_orphan_test_sidecars_are_skipped() {
        let repo = super::super::tests::init_repo();
        let root = repo.path();
        fs::write(root.join(A), metadata('a')).unwrap();
        fs::write(root.join(B), metadata('b')).unwrap();
        fs::write(root.join(B.trim_end_matches(".meta")), "fixture").unwrap();
        fs::write(
            root.join(C),
            metadata('c').replace("userData: ", "userData: custom"),
        )
        .unwrap();
        commit_all(root, "save work").unwrap();
        assert!(root.join(A).exists());
        assert!(git(root, &["ls-files", A]).unwrap().is_empty());
        for path in [B, C] {
            assert_eq!(git(root, &["ls-files", path]).unwrap().trim(), path)
        }
        fs::remove_file(root.join(B.trim_end_matches(".meta"))).unwrap();
        fs::write(root.join(B), metadata('d')).unwrap();
        commit_all(root, "tracked").unwrap();
        assert_eq!(
            git(root, &["show", &format!("HEAD:{B}")]).unwrap(),
            metadata('d')
        );
    }
    #[test]
    fn criss_cross_notes_use_real_ancestors_and_preserve_both_histories() {
        let dir=crate::worktree::tests::init_repo();
        let root=dir.path();
        let path=root.join(".gamedev-agent/unity-systems/MEMORY.md");
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        let save=|text:&str| {
            fs::write(&path,text).unwrap();
            commit_all(root,"notes").unwrap();
        };
        save("## Notes\n- base\n## Next\n");
        git(root,&["checkout","-qb","side"]).unwrap();
        save("## Notes\n- base\n- B\n## Next\n");
        git(root,&["checkout","-q","main"]).unwrap();
        save("## Notes\n- base\n- A\n## Next\n");
        git(root,&["branch","first"]).unwrap();
        assert_eq!(merge_branch(root,"side","join").unwrap(),MergeOutcome::Merged);
        git(root,&["checkout","-q","side"]).unwrap();
        assert_eq!(merge_branch(root,"first","join").unwrap(),MergeOutcome::Merged);
        let expected="## Notes\n- base\n- A\n- B\n- C\n## Next\n";
        save(expected);
        git(root,&["checkout","-q","main"]).unwrap();
        assert_eq!(git(root,&["merge-base","--all","HEAD","side"]).unwrap().lines().count(),2);
        assert_eq!(merge_branch(root,"side","final").unwrap(),MergeOutcome::Merged);
        assert_eq!(fs::read_to_string(&path).unwrap(),expected);
    }

    #[test]
    fn concurrent_integrations_keep_shared_anchors_and_unique_notes_in_both_orders() -> Result<()> {
        let dir = crate::worktree::tests::init_repo();
        let root = dir.path();
        let name = ".gamedev-agent/unity-systems/MEMORY.md";
        let path = root.join(name);
        fs::create_dir_all(path.parent().unwrap())?;
        let save = |text: &str| -> Result<()> {
            fs::write(&path, text)?;
            commit_all(root, "notes")?;
            Ok(())
        };
        save("## Rules\n- base\n## QA\n")?;
        git(root, &["checkout", "-qb", "other"])?;
        save("## Rules\n- base\n- shared\n## QA\n")?;
        git(root, &["checkout", "-q", "main"])?;
        save("## Rules\n- base\n- old\n## QA\n- test\n")?;
        git(root, &["branch", "first"])?;
        assert_eq!(merge_branch(root, "other", "left")?, MergeOutcome::Merged);
        save("## Rules\n- base\n- old\n- shared\n- cursor\n## QA\n- test\n")?;
        git(root, &["checkout", "-q", "other"])?;
        assert_eq!(merge_branch(root, "first", "right")?, MergeOutcome::Merged);
        save("## Rules\n- base\n- old\n- capture\n- settle\n- shared\n- wire\n## QA\n- test\n- batch\n")?;
        git(root, &["checkout", "-q", "main"])?;
        let repo = Repository::open(root)?;
        let a = repo.head()?.peel_to_commit()?;
        let b = repo.revparse_single("other")?.peel_to_commit()?;
        assert_eq!(repo.merge_bases(a.id(), b.id())?.len(), 2);
        let mut index = repo.merge_commits(&a, &b, None)?;
        assert!(index.has_conflicts());
        super::super::resolve_dependency_index(root, &repo, &mut index, &a, &b)?;
        let blob = repo.find_blob(index.get_path(Path::new(name), 0).unwrap().id)?;
        assert_eq!(merge_branch(root, "other", "integrate")?, MergeOutcome::Merged);
        let result = fs::read_to_string(&path)?;
        assert_eq!(result.as_bytes(), blob.content());
        assert_eq!(result, "## Rules\n- base\n- old\n- capture\n- settle\n- shared\n- cursor\n- wire\n## QA\n- test\n- batch\n");
        assert!(join_sections("## Rules\n", "## Rules\n- a\n- b\n", "## Rules\n- b\n- a\n").is_none());
        Ok(())
    }

    #[test]
    fn parallel_bullets_under_multiple_headings_preserve_every_entry() {
        let base = "## Gameplay\n- rule\n## QA\n- test\n";
        let a = "## Gameplay\n- rule\n- claim\n## QA\n- test\n- sight\n";
        let b = "## Gameplay\n- rule\n- pickup\n## QA\n- test\n- nav\n";
        assert_eq!(
            join_sections(base, a, b).unwrap(),
            "## Gameplay\n- rule\n- claim\n- pickup\n## QA\n- test\n- sight\n- nav\n"
        );
        assert!(join_sections(base, &a.replace("- rule", "- changed"), b).is_none());
        assert!(join_sections(base, &a.replace("- claim", "## new"), b).is_none());
        assert!(join_sections(base, &a.replace("- test\n", ""), b).is_none());
    }

    #[test]
    fn legacy_test_renames_and_parallel_notes_merge_without_a_gui() {
        let repo = super::super::tests::init_repo();
        let root = repo.path();
        let log = ".gamedev-agent/unity-systems/MEMORY.md";
        fs::create_dir_all(root.join(log).parent().unwrap()).unwrap();
        fs::write(root.join(log), "shared\n").unwrap();
        fs::write(root.join(".gitattributes"), "*.meta merge=unityyamlmerge\n").unwrap();
        git(
            root,
            &[
                "config",
                "merge.unityyamlmerge.driver",
                "echo invoked > GUI_WAS_OPENED; exit 1",
            ],
        )
        .unwrap();
        fs::write(root.join(A), metadata('a')).unwrap();
        git(root, &["add", A]).unwrap();
        commit_all(root, "old test").unwrap();
        for (branch, path, guid) in [("one", B, 'b'), ("two", C, 'c')] {
            git(root, &["checkout", "-qb", branch, "main"]).unwrap();
            fs::remove_file(root.join(A)).unwrap();
            fs::write(root.join(path), metadata(guid)).unwrap();
            git(root, &["add", path]).unwrap();
            fs::write(root.join(log), format!("shared\n{branch}\n")).unwrap();
            commit_all(root, branch).unwrap();
        }
        assert!(only_test_renames(root, "one").unwrap());
        assert_eq!(
            merge_branch(root, "one", "combine").unwrap(),
            MergeOutcome::Merged
        );
        assert_eq!(
            fs::read_to_string(root.join(log)).unwrap(),
            "shared\ntwo\none\n"
        );
        assert!(!root.join("GUI_WAS_OPENED").exists());
        assert!(root.join(B).exists() && root.join(C).exists());
        assert!(git(root, &["status", "--porcelain"]).unwrap().is_empty());
    }
    #[test]
    fn changing_a_note_or_regular_meta_keeps_the_conflict() {
        assert!(append_both("base\n", "changed\n", "base\ntwo\n").is_none());
        assert!(append_both("base\n", "base\na\nb\n", "base\nb\nc\n").is_none());
        let repo = super::super::tests::init_repo();
        let root = repo.path();
        fs::write(root.join(".gitattributes"), "*.meta merge=unityyamlmerge\n").unwrap();
        git(
            root,
            &[
                "config",
                "merge.unityyamlmerge.driver",
                "echo invoked > GUI_WAS_OPENED; exit 1",
            ],
        )
        .unwrap();
        let file = root.join("Assets/Real.cs.meta");
        fs::write(&file, metadata('a')).unwrap();
        commit_all(root, "base").unwrap();
        git(root, &["checkout", "-qb", "one"]).unwrap();
        fs::write(&file, metadata('b')).unwrap();
        commit_all(root, "first").unwrap();
        git(root, &["checkout", "-q", "main"]).unwrap();
        fs::write(&file, metadata('c')).unwrap();
        commit_all(root, "second").unwrap();
        assert!(matches!(
            merge_branch(root, "one", "check").unwrap(),
            MergeOutcome::Conflict(_)
        ));
        assert!(!root.join("GUI_WAS_OPENED").exists());
        assert_eq!(fs::read_to_string(file).unwrap(), metadata('c'));
    }
}
