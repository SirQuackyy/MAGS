//! Bind locally validated Unity artifacts to an individually enrolled verifier.
use super::*;
use ring::hmac;
use uuid::Uuid;
use zeroize::Zeroizing;

const PROFILE: &str = "unity-native-attestation-v1";

/// An enrollment serialized as an 8-byte revision and a 32-byte key.
pub struct VerifierKey {
    pub revision: u64,
    pub(super) secret: Zeroizing<[u8; 32]>,
}

impl VerifierKey {
    pub fn from_record(record: &[u8]) -> Result<Self> {
        ensure!(record.len()==40,"Invalid verifier credential length");
        let revision=u64::from_be_bytes(record[..8].try_into()?);
        ensure!(revision>0 && revision<=(1<<53)-1,"Invalid verifier credential revision");
        let mut secret=Zeroizing::new([0;32]);
        secret.copy_from_slice(&record[8..]);
        Ok(Self {revision,secret})
    }
}

pub struct VerifierScope<'a> {
    pub account: Uuid,
    pub project: Uuid,
    pub worker: Uuid,
    pub job: &'a str,
    pub key_revision: u64,
}

// Struct field order intentionally follows Python's sorted JSON for the
// evidence record. Check IDs are sorted by the existing BTreeMap.
#[derive(Serialize)]
struct OrderedCheck<'a> {
    #[serde(rename = "caseDigest", skip_serializing_if = "Option::is_none")]
    case_digest: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    diagnostic: Option<&'a str>,
    environment: &'a str,
    kind: &'a str,
    log: &'a str,
    xml: Option<&'a str>,
}

#[derive(Serialize)]
struct OrderedEvidence<'a> {
    candidate: &'a str,
    checks: BTreeMap<&'a str, OrderedCheck<'a>>,
    commit: &'a str,
}

fn sign(scope: &VerifierScope<'_>, generation: u64, attempt: &str, evidence: &str, key: &[u8;32]) -> Result<String> {
    let message = serde_json::to_vec(&(PROFILE,scope.account,scope.project,scope.worker,scope.job,
                                      generation,attempt,evidence,scope.key_revision))?;
    Ok(signature(&message, key))
}

fn signature(message: &[u8], key: &[u8;32]) -> String {
    let signing_key = hmac::Key::new(hmac::HMAC_SHA256,key);
    let tag = hmac::sign(&signing_key,message);
    tag.as_ref().iter().map(|b| format!("{b:02x}")).collect()
}

pub(super) fn recovery_proof(scope: &VerifierScope<'_>, record: &recovery::Record, key: &[u8;32]) -> Result<serde_json::Value> {
    let message = serde_json::to_vec(&("unity-native-recovery-v1", scope.account, scope.project,
        scope.worker, scope.job, record.generation, &record.lease_digest, scope.key_revision))?;
    Ok(serde_json::json!({
        "request":record.request, "worker":scope.worker, "job":scope.job,
        "generation":record.generation, "leaseDigest":record.lease_digest,
        "keyRevision":scope.key_revision, "signature":signature(&message,key),
    }))
}

fn validate_archive_log(log: &str, stage: &str) -> Result<()> {
    const BATCH_EXIT: &str = "Exiting batchmode successfully now!";
    const TEST_EXIT: &str = "Test run completed. Exiting with code 0 (Ok). Run completed.";
    let batch_exit = log.lines().any(|line| line == BATCH_EXIT);
    let mut test_exits = log.lines().filter(|line| line.starts_with("Test run completed. Exiting with code ")).peekable();
    let completed = if stage == "Compile" {
        batch_exit && test_exits.peek().is_none()
    } else {
        (batch_exit || test_exits.peek().is_some()) && test_exits.all(|line| line == TEST_EXIT)
    };
    ensure!(
        completed && !log.contains("error CS") && !log.contains("Scripts have compiler errors"),
        "Archive does not record a clean Unity exit"
    );
    if stage != "Compile" {
        let args: Vec<_> = log.lines().collect();
        let mut platforms = args.windows(2).filter_map(|lines| (lines[0] == "-testPlatform").then_some(lines[1])).peekable();
        ensure!(
            args.contains(&"-runTests") && platforms.peek().is_some() && platforms.all(|name| name == stage),
            "Archive does not record the required Unity test platform"
        );
    }
    Ok(())
}

impl CandidateEvidence {
    /// Sign only an unchanged, locally revalidated archive that this runner produced.
    pub fn attest(&self, lease: &CandidateLease, scope: &VerifierScope<'_>, key: &[u8;32]) -> Result<serde_json::Value> {
        ensure!(
            scope.key_revision > 0 && !scope.job.is_empty() && scope.job.len() <= 96
                && scope.job.bytes().all(|b| b.is_ascii_alphanumeric() || b"_.-".contains(&b)),
            "Invalid verifier identity"
        );
        self.report(lease)?;
        let mut checks = BTreeMap::new();
        for (name, evidence) in &self.checks {
            let log = fs::read_to_string(self.archive.join(format!("{}.log",evidence.stage)))?;
            ensure!(crate::phone_assets::digest(&log) == evidence.log, "Archived Unity log changed");
            let required = &lease.checks.get(name).context("Missing leased check")?.cases;
            let xml = evidence.xml.as_ref().map(|expected| -> Result<_> {
                let xml = fs::read_to_string(self.archive.join(format!("{}.xml",evidence.stage)))?;
                ensure!(&crate::phone_assets::digest(&xml)==expected, "Archived Unity test results changed");
                Ok(xml)
            }).transpose()?;
            if let Some(expected) = &evidence.diagnostic {
                ensure!(&failure::diagnostic(&log,evidence.stage,xml.as_deref(),Some(required))? == expected,
                        "Archived Unity failure diagnostics changed");
            } else {
                validate_archive_log(&log, evidence.stage)?;
                if let Some(xml) = xml {
                    ensure!(suite(&xml,Some(required))?.deferred.is_empty(),
                            "Archived Unity test results are incomplete");
                }
            }
            checks.insert(name.as_str(),OrderedCheck {
                case_digest:evidence.case_digest.as_deref(),
                diagnostic:evidence.diagnostic.as_deref(),
                environment:&evidence.environment, kind:&evidence.kind, log:&evidence.log,
                xml:evidence.xml.as_deref(),
            });
        }
        let evidence = planning::digest(&OrderedEvidence {
            candidate:&lease.candidate,checks,commit:&lease.commit,
        })?;
        let attempt = planning::digest(&format!("verify-evidence#{}#{}#{}",scope.job,lease.generation,self.attempt))?;
        let signature = sign(scope,lease.generation,&attempt,&evidence,key)?;
        Ok(serde_json::json!({
            "worker":scope.worker, "generation":lease.generation, "attempt":attempt,
            "evidence":evidence, "keyRevision":scope.key_revision, "signature":signature,
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hosted_test_archive_requires_a_successful_matching_unity_test_exit() {
        let command = "-runTests\r\n-testPlatform\r\nEditMode\r\n";
        let passed = "Test run completed. Exiting with code 0 (Ok). Run completed.\r\n";
        let failed = "Test run completed. Exiting with code 2 (Failed). Run completed.\r\n";
        let batch = "Exiting batchmode successfully now!\n";
        assert!(validate_archive_log(&format!("{command}{passed}"), "EditMode").is_ok());
        assert!(validate_archive_log(&format!("{command}{batch}"), "EditMode").is_ok());
        assert!(validate_archive_log(batch, "Compile").is_ok());
        assert!(validate_archive_log(&format!("{command}{batch}{failed}"), "EditMode").is_err());
        assert!(validate_archive_log(&format!("{command}{passed}error CS0001"), "EditMode").is_err());
        assert!(validate_archive_log(&format!("{command}{passed}"), "PlayMode").is_err());
        assert!(validate_archive_log(&format!("{command}{passed}"), "Compile").is_err());
    }

    #[test]
    fn digest_signature_matches_coordinator_vector() -> Result<()> {
        let scope=VerifierScope {
            account:"b0000000-0000-0000-0000-000000000001".parse()?,
            project:"b0000000-0000-0000-0000-000000000002".parse()?,
            worker:"b0000000-0000-0000-0000-000000000003".parse()?,
            job:"original",key_revision:1,
        };
        assert_eq!(sign(&scope,2,&"a".repeat(64),&"b".repeat(64),&[0xcd;32])?,
                   "c165a7899088832b0dfa9cd8aef7060220ae7dfc899c8d8205a3387e9d48a5df");
        Ok(())
    }

    #[test]
    fn named_evidence_digest_matches_coordinator_vector() -> Result<()> {
        let check = Check {
            id: "tests".into(),
            kind: "edit-mode".into(),
            environment: "c".repeat(64),
            cases: BTreeSet::from(["Fixture".into(), "入力".into()]),
        };
        let cases = check.case_digest();
        assert_eq!(
            cases.as_deref(),
            Some("c4e8c60ba942aa37ecf2528a3e82a0c751a6e4b1e736acfe922f95aae4a858da")
        );
        let log = "d".repeat(64);
        let xml = "e".repeat(64);
        let checks = BTreeMap::from([(check.id.as_str(), OrderedCheck {
            case_digest: cases.as_deref(),
            diagnostic: None,
            environment: &check.environment,
            kind: &check.kind,
            log: &log,
            xml: Some(&xml),
        })]);
        let record = OrderedEvidence { candidate: &"a".repeat(64), checks, commit: &"b".repeat(40) };
        assert_eq!(planning::digest(&record)?, "8d53da0be180613e2a5e404c4b02fc6ea21971af4d9c05f53b7612d7bbb2ed3d");
        Ok(())
    }

    #[test]
    fn evidence_digest_and_attempt_match_coordinator_vectors() -> Result<()> {
        let environment="c".repeat(64);
        let log="d".repeat(64);
        let checks=BTreeMap::from([("compile",OrderedCheck{
            case_digest:None, diagnostic:None, environment:&environment,kind:"unity-compile",log:&log,xml:None,
        })]);
        let record=OrderedEvidence { candidate:&"a".repeat(64), checks, commit:&"b".repeat(40) };
        assert_eq!(planning::digest(&record)?,"1875ea99eb61cd4208e9cf5ffc4121cc8cfc4e5c912639388fa036bf678fbac6");
        let fence=planning::digest(&"f".repeat(64))?;
        assert_eq!(planning::digest(&format!("verify-evidence#original#2#{fence}"))?,
                   "e771936d5b42264c6cbed48ca09e608a6f01244571fcb79b4116fe73d5d9a132");
        Ok(())
    }
}
