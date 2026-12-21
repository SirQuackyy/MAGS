//! The harness owns the Git index. An ignored staging directory must not
//! silently discard required evidence, or expose sibling files and raw media.
use super::*;
use crate::guard::{resolve_in_root, WriteGuard};
use anyhow::ensure;

pub(super) fn declared(idea: &str, path: &str) -> bool {
    let Some(rel) = path.strip_prefix(&format!("_Staging/{idea}/")) else {
        return false;
    };
    let Some((kind, rest)) = rel.split_once('/') else {
        return false;
    };
    (!kind.is_empty() && rest.starts_with("evidence/") && rest.ends_with(".json"))
        || (kind == "models" && rest == "_reuse/decisions.json")
}

pub(super) fn stage(
    wt: &Path,
    idea: &str,
    role: Role,
    scope: &blueprint::TaskContract,
) -> Result<()> {
    if scope.read_only {
        return Ok(());
    }
    let guard = WriteGuard::new(role, Some(idea));
    let mut args = vec!["--literal-pathspecs", "add", "--force", "--"];
    for path in scope.required_files.iter().filter(|p| declared(idea, p)) {
        let (file, rel) = resolve_in_root(wt, path)?;
        ensure!(
            rel == *path && scope.allows(path) && guard.check_rel(path).is_allowed(),
            "Staged evidence outside approved role or task scope at {path}"
        );
        // A partial or blocked turn may legitimately have missing files. The
        // delivery verifier still requires every approved path for completion.
        if !file.try_exists()? {
            continue;
        }
        ensure!(
            file.is_file() && crate::guard::dunce_canonical(&file.canonicalize()?) == file,
            "Expected a regular, unlinked evidence file at {path}"
        );
        args.push(path);
    }
    if args.len() > 4 {
        worktree::git(wt, &args)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn captures_exact_ignored_evidence_only() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let root = dir.path();
        worktree::git(root, &["init", "-q"])?;
        std::fs::write(root.join(".gitignore"), "_Staging/\n")?;
        let base = "_Staging/idea-1/audio/evidence/cues/";
        std::fs::create_dir_all(root.join(base))?;
        for f in ["a[1].json", "a1.json", "private.json", "track.wav"] {
            std::fs::write(root.join(format!("{base}{f}")), b"{}")?;
        }
        let mut scope = blueprint::TaskContract {
            targets: vec![base.into()],
            required_files: vec![
                format!("{base}a[1].json"),
                format!("{base}track.wav"),
                format!("{base}absent.json"),
            ],
            ..Default::default()
        };
        let files = || worktree::git(root, &["diff", "--cached", "--name-only"]);
        assert!(stage(root, "idea-1", Role::UnitySystems, &scope).is_err());
        scope.read_only = true;
        stage(root, "idea-1", Role::AudioSound, &scope)?;
        assert!(files()?.is_empty());
        scope.read_only = false;
        stage(root, "idea-1", Role::AudioSound, &scope)?;
        assert_eq!(files()?.trim(), scope.required_files[0]);
        assert!(worktree::git(root, &["check-ignore", &format!("{base}private.json")]).is_ok());
        #[cfg(unix)]
        {
            let link = format!("{base}link.json");
            std::os::unix::fs::symlink("private.json", root.join(&link))?;
            scope.required_files.push(link);
            assert!(stage(root, "idea-1", Role::AudioSound, &scope).is_err());
        }
        Ok(())
    }

    #[test]
    fn captures_declared_model_reuse_decision_without_siblings() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let root = dir.path();
        worktree::git(root, &["init", "-q"])?;
        std::fs::write(root.join(".gitignore"), "_Staging/\n")?;
        let folder = "_Staging/idea-15/models/_reuse";
        std::fs::create_dir_all(root.join(folder))?;
        let decision = format!("{folder}/decisions.json");
        let inventory = format!("{folder}/inventory.json");
        for path in [&decision, &inventory] {
            std::fs::write(root.join(path), b"{}")?;
        }
        let mut scope = blueprint::TaskContract {
            targets: vec![decision.clone()],
            required_files: vec![decision.clone(), inventory],
            ..Default::default()
        };
        assert!(stage(root, "idea-15", Role::UnitySystems, &scope).is_err());
        stage(root, "idea-15", Role::Modeling3d, &scope)?;
        let added = worktree::git(root, &["diff", "--cached", "--name-only"])?;
        assert_eq!(added.trim(), decision);
        scope.targets.clear();
        scope.targets.push("Docs/".to_owned());
        assert!(stage(root, "idea-15", Role::Modeling3d, &scope).is_err());
        Ok(())
    }
}
