//! Verify a hosted candidate from its pinned ref in an isolated bare store.
use super::*;

#[derive(Debug, Deserialize)]
pub struct CandidateLease {
    pub candidate: String,
    pub commit: String,
    pub generation: u64,
    pub fence: String,
    pub scratch: u64,
    checks: BTreeMap<String, Check>,
}

#[derive(Debug, Deserialize)]
struct Check {
    id: String,
    kind: String,
    environment: String,
}

#[derive(Debug, Serialize)]
pub struct CandidateEvidence {
    pub candidate: String,
    pub commit: String,
    pub generation: u64,
    pub archive: PathBuf,
    checks: BTreeMap<String, Evidence>,
}

#[derive(Debug, Serialize)]
struct Evidence {
    kind: String,
    environment: String,
    log: String,
    xml: Option<String>,
}

fn hex(value: &str, length: usize) -> bool {
    value.len() == length && value.bytes().all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c))
}

fn environment(editor: &str) -> Result<String> {
    planning::digest(&(POLICY, std::env::consts::OS, std::env::consts::ARCH, editor))
}

/// Environment identifier to advertise for native Unity check capabilities.
pub fn candidate_environment(editor: &Path) -> Result<String> {
    environment(&review::sha256_file(editor)?)
}

fn validate_pin(store: &Path, lease: &CandidateLease) -> Result<()> {
    ensure!(
        lease.generation > 0 && hex(&lease.candidate, 64)
            && hex(&lease.commit, 40) && hex(&lease.fence, 64),
        "Invalid hosted verification lease"
    );
    let repo = Repository::open_bare(store)?;
    ensure!(
        repo.find_reference(&format!("refs/mags/candidates/{}", lease.candidate))?
            .target().is_some_and(|oid| oid.to_string() == lease.commit),
        "Hosted candidate ref does not match the leased commit"
    );
    repo.find_commit(lease.commit.parse()?)?;
    Ok(())
}

fn stages<'a>(lease: &'a CandidateLease, environment: &str) -> Result<Vec<(&'static str, &'a Check)>> {
    ensure!(!lease.checks.is_empty() && lease.checks.len() <= 3, "Unsupported hosted check count");
    let mut ordered = BTreeMap::new();
    for (id, check) in &lease.checks {
        ensure!(
            id == &check.id && !id.is_empty() && id.len() <= 96
                && id.bytes().all(|c| c.is_ascii_alphanumeric() || b"_.-".contains(&c))
                && check.environment == environment,
            "Hosted check identifier or editor environment does not match"
        );
        let (order, stage) = match check.kind.as_str() {
            "unity-compile" => (0, "Compile"),
            "edit-mode" => (1, "EditMode"),
            "play-mode" => (2, "PlayMode"),
            _ => bail!("Hosted check requires a different verifier"),
        };
        ensure!(ordered.insert(order, (stage, check)).is_none(), "Duplicate hosted Unity stage");
    }
    Ok(ordered.into_values().collect())
}

/// Run the exact leased candidate with the existing Unity verifier and archive local evidence.
/// The caller owns lease renewal, attempt cancellation and delivery of the evidence.
pub async fn run_hosted_candidate(
    store: &Path,
    editor: &Path,
    evidence_root: &Path,
    lease: &CandidateLease,
    allow_batch: bool,
    active: impl Fn() -> bool + Send + Sync,
) -> Result<CandidateEvidence> {
    ensure!(allow_batch, "Enable Unity batch validation to run hosted checks");
    validate_pin(store, lease)?;
    let editor_digest = review::sha256_file(editor)?;
    let ordered = stages(lease, &environment(&editor_digest)?)?;
    let _slot = tokio::select! {
        biased;
        _ = until_inactive(Some(&active)) => bail!("Hosted verification lease ended"),
        slot = crate::unity::verification_slot() => slot?,
    };
    ensure!(active(), "Hosted verification lease ended");

    // This volume can differ from the Git store or the current checkout.
    #[cfg(test)]
    let fixture = editor == std::env::current_exe()?;
    #[cfg(not(test))]
    let fixture = false;
    if !fixture {
        let path = store.to_owned();
        let commit = lease.commit.clone();
        let needed = tokio::task::spawn_blocking(move || required_scratch(&path, &commit)).await??;
        let free = crate::doctor::free_bytes(&std::env::temp_dir()).await?;
        ensure!(free >= needed.max(lease.scratch), "Out of storage for hosted Unity verification");
    }
    let path = store.to_owned();
    let commit = lease.commit.clone();
    let (exported, hashes) = tokio::task::spawn_blocking(move || export(&path, &commit)).await??;
    let archive = tempfile::Builder::new().prefix("hosted-run-").tempdir_in(evidence_root)?.keep();
    let mut checks = BTreeMap::new();
    for (stage, check) in ordered {
        ensure!(active(), "Hosted verification lease ended");
        ensure!(review::sha256_file(editor)? == editor_digest, "Editor changed during hosted verification");
        let (log, _, xml, deferred) = run_stage(
            editor, exported.path(), &hashes, &archive, stage,
            "Passed".into(), vec![], None, fixture, Some(&active),
        ).await.with_context(|| format!("Hosted {stage} evidence is in {}", archive.display()))?;
        ensure!(deferred.is_empty(), "Hosted check contains deferred results");
        checks.insert(check.id.clone(), Evidence {
            kind: check.kind.clone(), environment: check.environment.clone(), log, xml,
        });
    }
    ensure!(active(), "Hosted verification lease ended");
    validate_pin(store, lease)?;
    Ok(CandidateEvidence {
        candidate: lease.candidate.clone(),
        commit: lease.commit.clone(),
        generation: lease.generation,
        archive,
        checks,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn binds_native_evidence_to_the_bare_candidate_and_editor() -> Result<()> {
        let root = crate::worktree::tests::init_repo();
        fs::create_dir(root.path().join("ProjectSettings"))?;
        fs::write(root.path().join("ProjectSettings/ProjectVersion.txt"), "m_EditorVersion: 6000.5.10f1")?;
        let commit = crate::worktree::commit_all(root.path(), "verified fixture")?.unwrap();
        let staging = tempfile::tempdir()?;
        let store = staging.path().join("store.git");
        let evidence = staging.path().join("evidence");
        fs::create_dir(&evidence)?;
        crate::worktree::git(root.path(), &["clone", "--bare", "--no-hardlinks", ".", store.to_str().unwrap()])?;
        let candidate = "a".repeat(64);
        let reference = format!("refs/mags/candidates/{candidate}");
        crate::worktree::git(&store, &["update-ref", &reference, &commit])?;
        let editor = std::env::current_exe()?;
        let env = candidate_environment(&editor)?;
        let mut lease: CandidateLease = serde_json::from_value(serde_json::json!({
            "candidate": candidate, "commit": commit, "generation": 5, "fence": "b".repeat(64),
            "scratch": 0, "checks": {
                "compile-before-merge": {"id": "compile-before-merge", "kind": "unity-compile", "environment": env},
                "tests": {"id": "tests", "kind": "edit-mode", "environment": env},
            },
        }))?;
        fs::write(root.path().join("ProjectSettings/ProjectVersion.txt"), "primary checkout edit")?;
        assert!(run_hosted_candidate(&store, &editor, &evidence, &lease, false, || true).await.is_err());
        assert!(run_hosted_candidate(&store, &editor, &evidence, &lease, true, || false).await.is_err());
        lease.checks.get_mut("tests").unwrap().environment = "c".repeat(64);
        assert!(run_hosted_candidate(&store, &editor, &evidence, &lease, true, || true).await.is_err());
        lease.checks.get_mut("tests").unwrap().environment = env;
        let result = run_hosted_candidate(&store, &editor, &evidence, &lease, true, || true).await?;
        assert_eq!(result.commit, commit);
        assert_eq!(result.generation, 5);
        assert_eq!(result.checks["compile-before-merge"].log, review::sha256_file(&result.archive.join("Compile.log"))?);
        assert_eq!(result.checks["tests"].xml.as_deref(), Some(review::sha256_file(&result.archive.join("EditMode.xml"))?.as_str()));
        assert_eq!(fs::read_to_string(root.path().join("ProjectSettings/ProjectVersion.txt"))?, "primary checkout edit");
        crate::worktree::git(&store, &["update-ref", "-d", &reference])?;
        assert!(run_hosted_candidate(&store, &editor, &evidence, &lease, true, || true).await.is_err());
        Ok(())
    }
}
