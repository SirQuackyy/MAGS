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
    let signing_key = hmac::Key::new(hmac::HMAC_SHA256,key);
    let tag = hmac::sign(&signing_key,&message);
    Ok(tag.as_ref().iter().map(|b| format!("{b:02x}")).collect())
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
            ensure!(
                crate::phone_assets::digest(&log) == evidence.log
                    && log.lines().any(|line| line == "Exiting batchmode successfully now!")
                    && !log.contains("error CS") && !log.contains("Scripts have compiler errors"),
                "Archive does not record a clean Unity exit"
            );
            if let Some(expected) = &evidence.xml {
                let mut args = log.lines();
                ensure!(args.any(|line| line=="-testPlatform") && args.next()==Some(evidence.stage),
                        "Archive does not record the required Unity test platform");
                let xml = fs::read_to_string(self.archive.join(format!("{}.xml",evidence.stage)))?;
                let required = &lease.checks.get(name).context("Missing leased check")?.cases;
                ensure!(&crate::phone_assets::digest(&xml)==expected && suite(&xml,Some(required))?.deferred.is_empty(),
                        "Archived Unity test results are incomplete or changed");
            }
            checks.insert(name.as_str(),OrderedCheck {
                case_digest:evidence.case_digest.as_deref(),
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
            case_digest:None, environment:&environment,kind:"unity-compile",log:&log,xml:None,
        })]);
        let record=OrderedEvidence { candidate:&"a".repeat(64), checks, commit:&"b".repeat(40) };
        assert_eq!(planning::digest(&record)?,"1875ea99eb61cd4208e9cf5ffc4121cc8cfc4e5c912639388fa036bf678fbac6");
        let fence=planning::digest(&"f".repeat(64))?;
        assert_eq!(planning::digest(&format!("verify-evidence#original#2#{fence}"))?,
                   "e771936d5b42264c6cbed48ca09e608a6f01244571fcb79b4116fe73d5d9a132");
        Ok(())
    }
}
