use super::*;

/// Shallow candidate objects, cleaned up after verification or a failed fetch.
pub struct HostedCandidate(tempfile::TempDir);

impl HostedCandidate {
    pub fn path(&self) -> &Path {
        self.0.path()
    }
}

pub(super) fn github_remote(repository: &str) -> Result<String> {
    let (owner, name) = repository.split_once('/').context("Invalid registered repository")?;
    ensure!(
        [owner, name].into_iter().all(|part| {
            !part.is_empty() && part.len() <= 100 && !matches!(part, "." | "..")
                && part.bytes().all(|c| c.is_ascii_alphanumeric() || b"_.-".contains(&c))
        }),
        "Invalid registered repository"
    );
    Ok(format!("https://github.com/{owner}/{name}.git"))
}

/// Fetch a private verification branch by exact commit. The repository name comes
/// from the account binding; access uses the Mac's existing HTTPS Git credentials.
pub async fn fetch_hosted_candidate(
    repository: &str,
    store_parent: &Path,
    lease: &CandidateLease,
    active: impl Fn() -> bool + Send + Sync,
) -> Result<HostedCandidate> {
    let remote = github_remote(repository)?;
    fetch(&remote, "https", store_parent, lease, &active).await
}

async fn fetch(
    remote: &str,
    protocol: &str,
    store_parent: &Path,
    lease: &CandidateLease,
    active: &(dyn Fn() -> bool + Sync),
) -> Result<HostedCandidate> {
    validate_lease_shape(lease)?;
    ensure!(active(), "Hosted verification lease ended");
    let store = tempfile::Builder::new().prefix("verification-objects-").tempdir_in(store_parent)?;
    let mut options = git2::RepositoryInitOptions::new();
    options.bare(true).no_reinit(true).external_template(false);
    Repository::init_opts(store.path(), &options)?;
    let source = format!("refs/heads/mags/verify/{}", lease.candidate);
    let target = format!("refs/mags/candidates/{}", lease.candidate);
    let mut git = studio_proc::tokio_command(studio_proc::Tool::Git.default_program());
    git.current_dir(store.path())
        .kill_on_drop(true)
        .env_remove("GIT_DIR")
        .env_remove("GIT_COMMON_DIR")
        .env_remove("GIT_WORK_TREE")
        .env_remove("GIT_NAMESPACE")
        .env_remove("GIT_SHALLOW_FILE")
        .env_remove("GIT_INDEX_FILE")
        .env_remove("GIT_OBJECT_DIRECTORY")
        .env_remove("GIT_ALTERNATE_OBJECT_DIRECTORIES")
        .env_remove("GIT_CONFIG_COUNT")
        .env_remove("GIT_CONFIG_PARAMETERS")
        .env("GIT_ALLOW_PROTOCOL", protocol)
        .env("GIT_TERMINAL_PROMPT", "0")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .args(["-c", "core.hooksPath=/dev/null", "-c", "http.followRedirects=false",
            "-c", "http.sslVerify=true", "-c", "fetch.fsckObjects=true",
            "fetch", "--depth=1", "--no-tags", "--no-recurse-submodules", "--no-write-fetch-head", "--",
            remote, &format!("{source}:{target}")]);
    let mut child = git.spawn()?;
    let status = tokio::select! {
        biased;
        _ = until_inactive(Some(active)) => {
            child.kill().await?;
            bail!("Hosted verification lease ended while fetching");
        }
        status = child.wait() => status?,
    };
    ensure!(status.success(), "Could not fetch the assigned candidate using the Mac's Git credentials");
    ensure!(active(), "Hosted verification lease ended");
    validate_pin(store.path(), lease)?;
    Ok(HostedCandidate(store))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn fetches_only_the_pinned_candidate_and_cleans_up_mismatches() -> Result<()> {
        let origin = crate::worktree::tests::init_repo();
        let staging = tempfile::tempdir()?;
        fs::write(origin.path().join("data.txt"), "first")?;
        let commit = crate::worktree::commit_all(origin.path(), "candidate")?.unwrap();
        let candidate = "a".repeat(64);
        let branch = format!("refs/heads/mags/verify/{candidate}");
        crate::worktree::git(origin.path(), &["update-ref", &branch, &commit])?;
        let mut lease = CandidateLease {
            candidate, commit, generation: 1, fence: "b".repeat(64), scratch: 0, checks: BTreeMap::new(),
        };
        let source = format!("file://{}", origin.path().display());
        {
            let store = fetch(&source, "file", staging.path(), &lease, &|| true).await?;
            assert!(Repository::open_bare(store.path())?.is_shallow());
            assert!(!store.path().join("data.txt").exists());
            assert!(!store.path().join("FETCH_HEAD").exists());
        }
        assert_eq!(fs::read_dir(staging.path())?.count(), 0);
        lease.commit = "c".repeat(40);
        assert!(fetch(&source, "file", staging.path(), &lease, &|| true).await.is_err());
        assert_eq!(fs::read_dir(staging.path())?.count(), 0);
        assert!(fetch(&source, "file", staging.path(), &lease, &|| false).await.is_err());
        assert!(github_remote("owner/repo").is_ok());
        for bad in ["https://github.com/owner/repo", "owner/../repo", "owner/repo@evil.test"] {
            assert!(github_remote(bad).is_err());
        }
        Ok(())
    }
}
