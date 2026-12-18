//! Verify a hosted candidate from its pinned ref in an isolated bare store.
use super::*;
mod transfer;
mod session;
mod recovery;
pub(super) mod guardian;
pub use guardian::{run_hosted_unity_guardian, HOSTED_UNITY_GUARDIAN_ARG};

#[derive(Debug)]
pub(super) struct EditorStopped;

impl std::fmt::Display for EditorStopped {
    fn fmt(&self, format: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        format.write_str("Hosted verification lease ended and the Editor stopped")
    }
}

impl std::error::Error for EditorStopped {}
mod attestation;
pub(super) mod failure;
pub use attestation::{VerifierKey, VerifierScope};
pub use session::HostedSession;
pub use transfer::{fetch_hosted_candidate, HostedCandidate};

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
    #[serde(default)]
    cases: BTreeSet<String>,
}

impl Check {
    fn case_digest(&self) -> Option<String> {
        case_digest(&self.cases)
    }
}

pub(super) fn case_digest(cases: &BTreeSet<String>) -> Option<String> {
    (!cases.is_empty()).then(|| {
        let names = cases.iter().map(String::as_str).collect::<Vec<_>>();
        crate::phone_assets::digest(&names.join("\0"))
    })
}

#[derive(Debug)]
pub struct CandidateEvidence {
    pub candidate: String,
    pub commit: String,
    pub generation: u64,
    pub archive: PathBuf,
    attempt: String,
    checks: BTreeMap<String, Evidence>,
}

#[derive(Debug, Serialize)]
struct Evidence {
    #[serde(skip)]
    stage: &'static str,
    #[serde(rename = "caseDigest", skip_serializing_if = "Option::is_none")]
    case_digest: Option<String>,
    kind: String,
    environment: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    diagnostic: Option<String>,
    log: String,
    xml: Option<String>,
}

impl CandidateEvidence {
    /// Build the desktop report from unchanged local evidence, without paths or log text.
    pub fn report(&self, lease: &CandidateLease) -> Result<serde_json::Value> {
        ensure!(
            self.generation == lease.generation && self.candidate == lease.candidate
                && self.commit == lease.commit && self.attempt == planning::digest(&lease.fence)?,
            "Evidence belongs to another verification attempt"
        );
        let order = |kind: &str| match kind {
            "unity-compile" => 0,
            "edit-mode" => 1,
            "play-mode" => 2,
            _ => 3,
        };
        let failures = self.checks.values().filter(|check| check.diagnostic.is_some()).collect::<Vec<_>>();
        if let [failed] = failures.as_slice() {
            ensure!(
                lease.checks.iter().all(|(id, check)| self.checks.contains_key(id) ==
                    (order(&check.kind) <= order(&failed.kind))),
                "Evidence does not end at its failed Unity stage"
            );
        } else {
            ensure!(failures.is_empty() && self.checks.len() == lease.checks.len(),
                    "Evidence does not cover all leased checks");
        }
        for (id, evidence) in &self.checks {
            let required = lease.checks.get(id).context("Evidence check was not leased")?;
            ensure!(
                evidence.case_digest == required.case_digest() && evidence.kind == required.kind
                    && evidence.environment == required.environment,
                "Evidence does not match the leased check"
            );
            ensure!(
                review::sha256_file(&self.archive.join(format!("{}.log", evidence.stage)))? == evidence.log,
                "Hosted verification log changed before reporting"
            );
            if let Some(xml) = &evidence.xml {
                ensure!(
                    &review::sha256_file(&self.archive.join(format!("{}.xml", evidence.stage)))? == xml,
                    "Hosted verification test results changed before reporting"
                );
            }
        }
        Ok(serde_json::json!({
            "generation": self.generation, "fence": lease.fence,
            "candidate": self.candidate, "commit": self.commit, "checks": self.checks,
        }))
    }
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

fn validate_lease_shape(lease: &CandidateLease) -> Result<()> {
    ensure!(
        lease.generation > 0 && hex(&lease.candidate, 64)
            && hex(&lease.commit, 40) && hex(&lease.fence, 64),
        "Invalid hosted verification lease"
    );
    Ok(())
}

fn validate_pin(store: &Path, lease: &CandidateLease) -> Result<()> {
    validate_lease_shape(lease)?;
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
        ensure!(
            (check.cases.is_empty() || order != 0) && check.cases.len() <= 64
                && check.cases.iter().all(|name| !name.is_empty() && name.chars().count() <= 256
                    && name.trim() == name && !name.chars().any(char::is_control)),
            "Invalid named cases in hosted Unity check"
        );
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
    lfs_project: Option<&Path>,
    active: impl Fn() -> bool + Send + Sync,
) -> Result<CandidateEvidence> {
    run_hosted_candidate_with_guardian(store, editor, evidence_root, lease, allow_batch, lfs_project, active, None).await
}

async fn run_hosted_candidate_with_guardian(
    store: &Path,
    editor: &Path,
    evidence_root: &Path,
    lease: &CandidateLease,
    allow_batch: bool,
    lfs_project: Option<&Path>,
    active: impl Fn() -> bool + Send + Sync,
    mut guardian: Option<&mut guardian::Guardian>,
) -> Result<CandidateEvidence> {
    ensure!(allow_batch, "Enable Unity batch validation to run hosted checks");
    validate_pin(store, lease)?;
    let editor_digest = review::sha256_file(editor)?;
    let ordered = stages(lease, &environment(&editor_digest)?)?;
    let lfs_objects = lfs_project.map(|root| {
        Repository::open(root).map(|repo| repo.commondir().join("lfs/objects"))
    }).transpose()?;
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
    let path = store.to_owned();
    let commit = lease.commit.clone();
    let minimum_scratch = lease.scratch;
    let (exported, hashes, needed) = tokio::task::spawn_blocking(
        move || export_using_cache(&path, &commit, lfs_objects.as_deref(), minimum_scratch, fixture)
    ).await??;
    let archive = tempfile::Builder::new().prefix("hosted-run-").tempdir_in(evidence_root)?.keep();
    let mut checks = BTreeMap::new();
    for (stage, check) in ordered {
        ensure!(active(), "Hosted verification lease ended");
        ensure!(review::sha256_file(editor)? == editor_digest, "Editor changed during hosted verification");
        let run = run_stage(
            editor, &exported, &hashes, &archive, stage,
            "Passed".into(), vec![], Some(&check.cases), fixture, Some(&active), guardian.as_deref_mut(),
        ).await;
        let (log, xml, diagnostic) = match run {
            Ok((log, _, xml, deferred)) => {
                ensure!(deferred.is_empty(), "Hosted check contains deferred results");
                (log, xml, None)
            }
            Err(error) => match storage::classify_io(error, needed).downcast::<failure::RecordedFailure>() {
                Ok(failed) => (failed.log, failed.xml, Some(failed.diagnostic)),
                Err(error) => return Err(error).with_context(|| {
                    format!("Hosted {stage} evidence is in {}", archive.display())
                }),
            },
        };
        let failed = diagnostic.is_some();
        checks.insert(check.id.clone(), Evidence {
            stage, case_digest: check.case_digest(), kind: check.kind.clone(),
            environment: check.environment.clone(), diagnostic, log, xml,
        });
        if failed {
            break;
        }
    }
    ensure!(active(), "Hosted verification lease ended");
    validate_pin(store, lease)?;
    ensure!(review::sha256_file(editor)? == editor_digest, "Editor changed during hosted verification");
    exported.ensure_current()?;
    Ok(CandidateEvidence {
        candidate: lease.candidate.clone(),
        commit: lease.commit.clone(),
        generation: lease.generation,
        archive,
        attempt: planning::digest(&lease.fence)?,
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
        let blob = "cached fixture";
        let hash = crate::phone_assets::digest(blob);
        fs::create_dir_all(root.path().join("Assets"))?;
        fs::write(root.path().join("Assets/data.bin"),
                  format!("version https://git-lfs.github.com/spec/v1\noid sha256:{hash}\nsize {}\n",blob.len()))?;
        let cache = Repository::open(root.path())?.commondir().join("lfs/objects")
            .join(&hash[..2]).join(&hash[2..4]);
        fs::create_dir_all(&cache)?;
        fs::write(cache.join(&hash), blob)?;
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
        assert!(run_hosted_candidate(&store, &editor, &evidence, &lease, false, None, || true).await.is_err());
        assert!(run_hosted_candidate(&store, &editor, &evidence, &lease, true, None, || false).await.is_err());
        lease.checks.get_mut("tests").unwrap().environment = "c".repeat(64);
        assert!(run_hosted_candidate(&store, &editor, &evidence, &lease, true, None, || true).await.is_err());
        lease.checks.get_mut("tests").unwrap().environment = env;
        assert!(run_hosted_candidate(&store, &editor, &evidence, &lease, true, None, || true).await.is_err());
        lease.checks.get_mut("tests").unwrap().cases = BTreeSet::from(["Absent".into()]);
        let missing = run_hosted_candidate(&store, &editor, &evidence, &lease, true, Some(root.path()), || true)
            .await.expect_err("A green suite without the named test must fail");
        assert!(format!("{missing:#}").contains("Required test 'Absent' was not observed"));
        lease.checks.get_mut("tests").unwrap().cases = BTreeSet::from(["Fixture".into()]);
        let result = run_hosted_candidate(&store, &editor, &evidence, &lease, true, Some(root.path()), || true).await?;
        assert_eq!(result.commit, commit);
        assert_eq!(result.generation, 5);
        assert_eq!(result.checks["compile-before-merge"].log, review::sha256_file(&result.archive.join("Compile.log"))?);
        assert_eq!(result.checks["tests"].xml.as_deref(), Some(review::sha256_file(&result.archive.join("EditMode.xml"))?.as_str()));
        assert_eq!(fs::read_to_string(root.path().join("ProjectSettings/ProjectVersion.txt"))?, "primary checkout edit");
        assert_eq!(fs::read_to_string(cache.join(hash))?, blob);
        let report = result.report(&lease)?;
        assert_eq!(report["checks"]["tests"]["caseDigest"], crate::phone_assets::digest("Fixture"));
        assert!(report["checks"]["compile-before-merge"].get("caseDigest").is_none());
        lease.checks.get_mut("tests").unwrap().cases.clear();
        assert!(result.report(&lease).is_err());
        lease.checks.get_mut("tests").unwrap().cases = BTreeSet::from(["Fixture".into()]);
        assert!(report.get("archive").is_none() && report["checks"]["tests"].get("stage").is_none());
        assert_eq!(report["checks"]["tests"]["xml"].as_str(), result.checks["tests"].xml.as_deref());
        lease.fence = "c".repeat(64);
        assert!(result.report(&lease).is_err());
        lease.fence = "b".repeat(64);
        fs::write(result.archive.join("EditMode.xml"), "<changed/>")?;
        assert!(result.report(&lease).is_err());
        crate::worktree::git(&store, &["update-ref", "-d", &reference])?;
        assert!(run_hosted_candidate(&store, &editor, &evidence, &lease, true, None, || true).await.is_err());
        Ok(())
    }
}

#[cfg(test)]
mod negative_unity_test {
    use super::*;
    use uuid::Uuid;

    #[tokio::test]
    #[ignore = "requires disposable bare fixture stores and a local Unity editor"]
    async fn signs_real_failures_with_unrun_later_stages() -> Result<()> {
        let fixture_dir = PathBuf::from(std::env::var_os("MAGS_NEGATIVE_FIXTURE_DIR").context("fixture directory")?);
        let editor = PathBuf::from(std::env::var_os("MAGS_NEGATIVE_EDITOR").context("Unity editor")?);
        let environment = candidate_environment(&editor)?;
        for (fixture, expected) in [
            ("compiler", "6d276f08b3652b99223f59dd9824f8967f48884b74b8ab97e9ec03bf205101e6"),
            ("tests", "b4e27b2594a176e953d728dffd2eca394e089e622ce2bee683258fdaa89a9ec9"),
        ] {
            let store = fixture_dir.join(format!("{fixture}.git"));
            let repo = Repository::open_bare(&store)?;
            let id = repo.head()?.peel_to_commit()?.id();
            let candidate = crate::phone_assets::digest(fixture);
            let reference = format!("refs/mags/candidates/{candidate}");
            repo.reference(&reference, id, true, "Disposable failure verification fixture")?;
            let commit = id.to_string();
            let lease: CandidateLease = serde_json::from_value(serde_json::json!({
                "candidate":candidate,"commit":commit,"generation":1,"fence":"f".repeat(64),"scratch":0,
                "checks":{
                    "compile":{"id":"compile","kind":"unity-compile","environment":environment},
                    "edit":{"id":"edit","kind":"edit-mode","environment":environment,
                            "cases":["VerifiedTestFailure.ExpectedFailure","VerifiedTestFailure.PassingControl"]},
                    "play":{"id":"play","kind":"play-mode","environment":environment}
                }
            }))?;
            let evidence = run_hosted_candidate(&store,&editor,&fixture_dir,&lease,true,None,||true).await?;
            let failing = if fixture == "compiler" { "compile" } else { "edit" };
            let report = evidence.report(&lease)?;
            assert_eq!(report["checks"][failing]["diagnostic"],expected);
            assert!(report["checks"].get("play").is_none());
            assert_eq!(report["checks"].get("edit").is_some(),fixture=="tests");
            let scope=VerifierScope {
                account:Uuid::from_u128(1),project:Uuid::from_u128(2),worker:Uuid::from_u128(3),
                job:fixture,key_revision:1,
            };
            let signed=evidence.attest(&lease,&scope,&[9;32])?;
            let bundle=serde_json::json!({"archive":evidence.archive,"report":report,"attestation":signed});
            fs::write(fixture_dir.join(format!("{fixture}-signed.json")),serde_json::to_vec_pretty(&bundle)?)?;
        }
        Ok(())
    }
}
