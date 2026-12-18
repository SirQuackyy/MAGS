//! Release checks are evaluated against the actual candidate. A completed QA
//! task and the text of its response carry no authority to release a tree.
use super::*;
use ring::signature::{UnparsedPublicKey, ED25519};
use serde_json::{json, Value};
use std::io::Read;

#[derive(Serialize, Deserialize, Debug)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Statement {
    challenge: String,
    role: String,
    outcome: Outcome,
    session: String,
    instance: String,
    #[serde(default)]
    partner: Option<String>,
    assertions: u64,
    failures: u64,
    skipped: u64,
    inconclusive: u64,
}
#[derive(Serialize, Deserialize, Debug, PartialEq, Clone, Copy)]
#[serde(rename_all = "kebab-case")]
pub(super) enum Outcome {
    Passed,
    Failed,
    Blocked,
    Skipped,
    Inconclusive,
}

// A test name, reason or path can itself contain "Failed" or "Skipped".
// Only a structured runner result can supply a non-default failure state.
#[derive(Debug)]
struct Rejected {
    outcome: Outcome,
    detail: String,
}
impl std::fmt::Display for Rejected {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.detail)
    }
}
impl std::error::Error for Rejected {}
impl Outcome {
    pub(super) fn reject(self, detail: String) -> anyhow::Error {
        Rejected {
            outcome: self,
            detail,
        }
        .into()
    }

    fn from_error(error: &anyhow::Error) -> Self {
        error
            .downcast_ref::<Rejected>()
            .map_or(Self::Blocked, |e| e.outcome)
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Seal {
    public_key: String,
    signature: String,
}

type Trust = BTreeMap<String, BTreeSet<String>>;

#[cfg(test)]
thread_local! {
    pub(in crate::engine) static TEST_QA_DATA: std::cell::RefCell<Option<std::path::PathBuf>> = const { std::cell::RefCell::new(None) };
}

fn qa_data() -> Option<std::path::PathBuf> {
    #[cfg(test)]
    if let Some(test) = TEST_QA_DATA.with(|d| d.borrow().clone()) {
        return Some(test);
    }
    crate::config::studio_data_dir()
}

#[derive(Debug)]
pub(in crate::engine) struct WaitingForSignatures(String);
impl std::fmt::Display for WaitingForSignatures {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Required QA evidence missing. {}", self.0)
    }
}
impl std::error::Error for WaitingForSignatures {}

/// Captured during verification. Revalidated without the DB at the final
/// publication boundary, including inside Companion's SQLite transaction.
#[derive(Debug)]
pub(in crate::engine) struct Accepted {
    pub(in crate::engine) digest: String,
    witnesses: Vec<(String, String, Vec<String>)>,
    files: Vec<(String, String)>,
    run: Option<(String, String)>,
}

fn trust_for(root: &Path, data: &Path) -> Result<Trust> {
    ensure!(
        data.is_absolute() && data.symlink_metadata()?.is_dir(),
        "Invalid QA trust directory"
    );
    let qa = archive::directory(data, "qa", false)?;
    ensure!(
        !qa.canonicalize()?.starts_with(root.canonicalize()?),
        "Configure QA trust outside the project"
    );
    Ok(serde_json::from_slice(&read_file(
        &qa.join("trust-v1.json"),
        65536,
    )?)?)
}

fn valid_id(s: &str) -> bool {
    !s.is_empty() && s.len() <= 256 && s.trim() == s && !s.chars().any(char::is_control)
}

impl Accepted {
    pub(in crate::engine) fn recheck(&self, root: &Path) -> Result<()> {
        self.recheck_at(root, qa_data().as_deref())
    }

    fn recheck_at(&self, root: &Path, data: Option<&Path>) -> Result<()> {
        if self.witnesses.is_empty() && self.files.is_empty() {
            return Ok(());
        }
        let (head, run) = self.run.as_ref().context("Missing QA run")?;
        let archive = archive::run(root, head, run)?;
        for (name, expected) in &self.files {
            let file = archive.join(name);
            archive::regular(&file)?;
            ensure!(
                review::sha256_file(&file)? == *expected,
                "Archived {name} changed before approval"
            );
        }
        if self.witnesses.is_empty() {
            return Ok(());
        }
        let folder = archive::directory(&archive, "acceptance", false)?;
        let trust = trust_for(root, data.context("Missing QA trust directory")?)?;
        for (stage, challenge, expected) in &self.witnesses {
            ensure!(
                attest(&folder, challenge, stage, &trust)? == *expected,
                "Signed QA evidence changed. Recheck the candidate."
            );
        }
        Ok(())
    }
}

fn read_file(path: &Path, limit: u64) -> Result<Vec<u8>> {
    let meta = path.symlink_metadata()?;
    ensure!(
        meta.is_file() && meta.len() <= limit,
        "Invalid QA receipt file"
    );
    let mut data = Vec::new();
    fs::File::open(path)?
        .take(limit + 1)
        .read_to_end(&mut data)?;
    ensure!(
        data.len() as u64 == meta.len(),
        "QA receipt changed during review"
    );
    Ok(data)
}
fn from_hex(s: &str, n: usize) -> Result<Vec<u8>> {
    ensure!(
        s.len() == n * 2
            && s.bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)),
        "Invalid QA signature encoding"
    );
    Ok((0..s.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&s[i..i + 2], 16))
        .collect::<Result<Vec<_>, _>>()?)
}
fn verify_statement(
    folder: &Path,
    challenge: &str,
    role: &str,
    trust: &Trust,
) -> Result<(Statement, String, String)> {
    let path = folder.join(format!("{challenge}.{role}"));
    let bytes = read_file(
        &path.with_extension(format!("{role}.evidence.json")),
        262144,
    )?;
    let sig: Seal = serde_json::from_slice(&read_file(
        &path.with_extension(format!("{role}.signature.json")),
        2048,
    )?)?;
    ensure!(
        trust
            .get(role)
            .is_some_and(|keys| keys.contains(&sig.public_key)),
        "Signer is not trusted for {role}"
    );
    let payload = [b"MAGS-QA-v1\0".as_slice(), bytes.as_slice()].concat();
    UnparsedPublicKey::new(&ED25519, from_hex(&sig.public_key, 32)?)
        .verify(&payload, &from_hex(&sig.signature, 64)?)
        .map_err(|_| anyhow::anyhow!("Invalid QA signature for {role}"))?;
    let statement: Statement = serde_json::from_slice(&bytes)?;
    ensure!(
        statement.role == role
            && statement.challenge == challenge
            && valid_id(&statement.instance)
            && valid_id(&statement.session)
            && statement.partner.as_deref().is_none_or(valid_id),
        "QA receipt for another candidate, run or role"
    );
    let state = match statement.outcome {
        _ if statement.failures > 0 => Outcome::Failed,
        Outcome::Passed if statement.inconclusive > 0 => Outcome::Inconclusive,
        Outcome::Passed if statement.skipped > 0 => Outcome::Skipped,
        Outcome::Passed if statement.assertions == 0 => Outcome::Blocked,
        other => other,
    };
    if state != Outcome::Passed {
        return Err(state.reject(format!(
            "Required {role} proof is {state:?} ({} assertions, {} failed, {} skipped, {} inconclusive)",
            statement.assertions, statement.failures, statement.skipped, statement.inconclusive
        )));
    }
    Ok((
        statement,
        sig.public_key,
        crate::phone_assets::digest(std::str::from_utf8(&bytes)?),
    ))
}
fn attest(folder: &Path, challenge: &str, kind: &str, trust: &Trust) -> Result<Vec<String>> {
    from_hex(challenge, 32)?;
    let mut witnesses = vec![];
    for role in match kind {
        "independent-peers" => vec!["host", "guest"],
        "console" | "rendering" => vec![kind],
        _ => bail!("Unknown external verifier {kind}"),
    } {
        witnesses.push(
            verify_statement(folder, challenge, role, trust)
                .with_context(|| format!("Missing or invalid {role} evidence"))?,
        );
    }
    if let [(a, ka, _), (b, kb, _)] = witnesses.as_slice() {
        ensure!(ka!=kb && !a.instance.eq_ignore_ascii_case(&b.instance) && a.session==b.session
            && a.partner.as_ref()==Some(&b.instance) && b.partner.as_ref()==Some(&a.instance),
            "Independent peers need distinct trusted keys, reciprocal instance IDs and the same session");
    }
    Ok(witnesses
        .into_iter()
        .map(|(_, k, d)| format!("{k}:{d}"))
        .collect())
}

fn owner_review(bp: &FeatureBlueprint) -> bool {
    bp.tasks
        .iter()
        .any(|t| t.contract.checks.iter().any(|c| c == "owner-review"))
        || bp.test_plan.iter().any(|t| t.kind == "owner-review")
}

impl Studio {
    /// A wake-up hint only. Reconstruct and validate every challenge and all
    /// executable proofs again in publish_candidate before advancing any ref.
    pub(in crate::engine) fn signed_qa_arrived(
        &self,
        id: &str,
        head: &str,
        runs: &[Run],
        scope: &str,
    ) -> Result<bool> {
        let raw = self
            .db
            .meta_get(&format!("qa-acceptance-v1:{id}"))?
            .context("No QA hold")?;
        let report: Value = serde_json::from_str(&raw)?;
        ensure!(
            report["schema"] == 1
                && report["policy"] == POLICY
                && report["head"] == head
                && report["inputs"] == scope,
            "QA hold is stale"
        );
        let checks = report["checks"].as_array().context("Invalid QA hold")?;
        let archive = &runs.first().context("No QA run")?.archive;
        let folder = archive::directory(
            &archive::run(&self.paths.root, head, archive)?,
            "acceptance",
            false,
        )?;
        let trust = trust_for(
            &self.paths.root,
            &qa_data().context("Missing QA trust directory")?,
        )?;
        let mut signed = false;
        for row in checks {
            match row["stage"].as_str().context("Missing QA stage")? {
                stage @ ("independent-peers" | "console" | "rendering") => {
                    attest(
                        &folder,
                        row["hash"].as_str().context("Missing QA challenge")?,
                        stage,
                        &trust,
                    )?;
                    signed = true;
                }
                "owner-review" => (), // remains a separate, manual decision
                _ if row["outcome"] != "passed" => return Ok(false),
                _ => (),
            }
        }
        Ok(signed)
    }

    pub(in crate::engine) fn needs_owner_review(&self, id: &str) -> Result<bool> {
        let row = self.db.idea(id)?.context("Missing workflow")?;
        Ok(row.blueprint.as_ref().is_some_and(owner_review))
    }

    pub(in crate::engine) fn hosted_acceptance(
        &self,
        id: &str,
        inputs: &crate::engine::evidence::Inputs,
        head: &str,
        proof: &super::HostedProof,
        record: bool,
    ) -> Result<Accepted> {
        self.verify_hosted_proof(id, inputs, head, proof)?;
        let required = self.required_runs(id, None, &inputs.base, head)?;
        let proof_digest = planning::digest(proof)?;
        let mut checks: Vec<_> = required.stages.iter().map(|stage| json!({
            "stage": stage, "name": "Hosted Unity verification", "outcome": "passed",
            "hash": proof_digest
        })).collect();
        if self.needs_owner_review(id)? {
            checks.push(json!({"stage":"owner-review","name":"Review this candidate","outcome":"blocked","hash":head}));
        }
        let report = json!({"schema":1,"head":head,"base":inputs.base,"policy":POLICY,
                            "inputs":inputs.acceptance_scope()?,"checks":checks,"missing":[],"hosted":proof});
        if record {
            self.db.meta_set(&format!("qa-acceptance-v1:{id}"), &report.to_string())?;
        }
        Ok(Accepted {digest: planning::digest(&report)?, witnesses: vec![], files: vec![], run: None})
    }

    /// Called on publication and again for every subsequent approval. Existing
    /// task proofs remain valid as receipts even if a stricter release gate fails.
    pub(in crate::engine) fn acceptance(
        &self,
        id: &str,
        runs: &[Run],
        base: &str,
        head: &str,
        scope: &str,
        record: bool,
    ) -> Result<Accepted> {
        let required = self.required_runs(id, None, base, head)?;
        required.checked_stages(runs)?;
        let mut rows = Vec::<Value>::new();
        let mut gaps = Vec::<String>::new();
        let mut receipt = |stage: &str, name: &str, evidence: &str, check: Result<Vec<String>>| {
            let (outcome, signatures) = match check {
                Ok(s) => (Outcome::Passed, s),
                Err(e) => {
                    let detail = format!("{e:#}");
                    let state = Outcome::from_error(&e);
                    gaps.push(format!("{stage} {name} · {detail}"));
                    (state, vec![])
                }
            };
            rows.push(json!({"stage":stage,"name":name,"outcome":outcome,"hash":evidence,"signatures":signatures}));
        };
        let mut witnesses = vec![];
        let mut files = vec![];
        for run in runs {
            files.push((format!("{}.log", run.stage), run.log.clone()));
            if let Some(expected) = &run.context {
                files.push(("CompilerContext.json".into(), expected.clone()));
            }
            if let Some(expected) = &run.xml {
                files.push((format!("{}.xml", run.stage), expected.clone()));
            }
            let key = match run.stage.as_str() {
                "Compile" => {
                    receipt("Compile", "Scripts", &run.log, Ok(vec![]));
                    continue;
                }
                "EditMode" => "edit-mode",
                "PlayMode" => "play-mode",
                _ => bail!("Unexpected verification stage"),
            };
            let xml_path = archive::run(&self.paths.root, head, &run.archive)?
                .join(format!("{}.xml", run.stage));
            archive::regular(&xml_path)?;
            let xml = fs::read_to_string(&xml_path)?;
            let evidence = run.xml.as_ref().context("Missing suite receipt")?;
            ensure!(
                &crate::phone_assets::digest(&xml) == evidence,
                "Changed suite evidence"
            );
            let names = required.names.get(key);
            receipt(
                &run.stage,
                "Executed suite",
                evidence,
                suite::require_passes(&xml, names, required.full_suites.contains(key))
                    .map(|_| vec![]),
            );
        }
        if !required.attested.is_empty() {
            let bp = self.db.idea(id)?.context("Missing workflow")?.blueprint;
            let run = &runs.first().context("Missing candidate run")?.archive;
            let folder = archive::directory(
                &archive::run(&self.paths.root, head, run)?,
                "acceptance",
                record,
            )?;
            let trust = qa_data()
                .context("No trusted runner configured for this check")
                .and_then(|data| {
                    trust_for(&self.paths.root, &data)
                        .context("Configure a trusted QA runner in qa/trust-v1.json")
                });
            for (stage, name) in &required.attested {
                let challenge_body = serde_json::to_string(
                    &json!({"schema":"mags-qa-v1","workflow":id,"base":base,"head":head,
                    "policy":POLICY,"inputs":scope,"blueprint":planning::digest(&bp)?,"runs":planning::digest(&runs)?,"stage":stage,"name":name}),
                )?;
                let key = crate::phone_assets::digest(&challenge_body);
                if record {
                    let path = folder.join(format!("{key}.challenge.json"));
                    match fs::OpenOptions::new()
                        .write(true)
                        .create_new(true)
                        .open(&path)
                    {
                        Ok(mut file) => {
                            file.write_all(challenge_body.as_bytes())?;
                            file.sync_all()?;
                        }
                        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
                            ensure!(
                                read_file(&path, 65536)? == challenge_body.as_bytes(),
                                "QA challenge changed"
                            );
                        }
                        Err(e) => return Err(e.into()),
                    }
                }
                let proof = trust
                    .as_ref()
                    .map_err(|e| anyhow::anyhow!("{e:#}"))
                    .and_then(|keys| attest(&folder, &key, stage, keys));
                if let Ok(signatures) = &proof {
                    witnesses.push((stage.clone(), key.clone(), signatures.clone()));
                }
                receipt(stage, name, &key, proof);
            }
        }
        if self.needs_owner_review(id)? {
            rows.push(json!({"stage":"owner-review","name":"Review this candidate","outcome":"blocked","hash":head}));
        }
        let report = json!({"schema":1,"head":head,"base":base,"policy":POLICY,"inputs":scope,"checks":rows,"missing":gaps});
        if record {
            self.db
                .meta_set(&format!("qa-acceptance-v1:{id}"), &report.to_string())?;
        }
        if !gaps.is_empty() && required.attested.len() == gaps.len() + witnesses.len() {
            return Err(WaitingForSignatures(gaps.join(" · ")).into());
        }
        ensure!(
            gaps.is_empty(),
            "Required QA evidence missing. {}",
            gaps.join(" · ")
        );
        Ok(Accepted {
            digest: planning::digest(&report)?,
            files,
            witnesses,
            run: runs.first().map(|r| (head.to_owned(), r.archive.clone())),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ring::rand::SystemRandom;
    use ring::signature::{Ed25519KeyPair, KeyPair};

    #[test]
    fn signatures_are_bound_to_candidate_and_independent_observers() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let root = dir.path();
        let head = "c".repeat(40);
        fs::create_dir(root.join(".gamedev-studio"))?;
        let folder = archive::candidate(root, &head, true)?
            .join("run-test")
            .join("acceptance");
        fs::create_dir_all(&folder)?;
        let folder = folder.as_path();
        let mut trust = Trust::new();
        let challenge = "a".repeat(64);
        let keys = (0..2)
            .map(|_| {
                Ed25519KeyPair::from_pkcs8(
                    Ed25519KeyPair::generate_pkcs8(&SystemRandom::new())
                        .unwrap()
                        .as_ref(),
                )
                .unwrap()
            })
            .collect::<Vec<_>>();
        let hex = |b: &[u8]| b.iter().map(|x| format!("{x:02x}")).collect::<String>();
        let write = |n: usize,
                     role: &str,
                     instance: &str,
                     partner: &str,
                     session: &str,
                     skipped: u32|
         -> Result<String> {
            let raw = serde_json::to_vec(
                &json!({"challenge":challenge,"role":role,"instance":instance,"partner":partner,
                "session":session,"outcome":"passed","assertions":2,"failures":0,"skipped":skipped,"inconclusive":0}),
            )?;
            let key = &keys[n];
            let sig = key.sign(&[b"MAGS-QA-v1\0".as_slice(), &raw].concat());
            let pk = hex(key.public_key().as_ref());
            fs::write(
                folder.join(format!("{challenge}.{role}.evidence.json")),
                &raw,
            )?;
            fs::write(
                folder.join(format!("{challenge}.{role}.signature.json")),
                serde_json::to_vec(&json!({"publicKey":pk,"signature":hex(sig.as_ref())}))?,
            )?;
            Ok(pk)
        };
        let host = write(0, "host", "h", "g", "s", 0)?;
        trust.insert("host".into(), [host.clone()].into_iter().collect());
        assert!(attest(folder, &challenge, "independent-peers", &trust).is_err());
        let guest = write(1, "guest", "g", "h", "s", 0)?;
        trust.insert("guest".into(), [host, guest].into_iter().collect());
        assert_eq!(
            attest(folder, &challenge, "independent-peers", &trust)?.len(),
            2
        );
        let external = tempfile::tempdir()?;
        let qa = external.path().join("qa");
        fs::create_dir(&qa)?;
        let file = qa.join("trust-v1.json");
        let accepted = Accepted {
            digest: String::new(),
            files: vec![],
            witnesses: vec![(
                "independent-peers".into(),
                challenge.clone(),
                attest(folder, &challenge, "independent-peers", &trust)?,
            )],
            run: Some((head, "run-test".into())),
        };
        let recheck = || accepted.recheck_at(root, Some(external.path()));
        assert!(recheck().is_err());
        fs::write(&file, serde_json::to_vec(&trust)?)?;
        recheck()?;
        fs::write(&file, b"{}")?;
        assert!(recheck().is_err());
        fs::write(&file, serde_json::to_vec(&trust)?)?;
        write(0, "host", "h", "g", "replacement", 0)?;
        write(1, "guest", "g", "h", "replacement", 0)?;
        assert!(attest(folder, &challenge, "independent-peers", &trust).is_ok());
        assert!(
            recheck().is_err(),
            "A different passing peer session replaced the reviewed one"
        );
        write(0, "host", "h", "g", "s", 0)?;
        write(1, "guest", "g", "h", "s", 0)?;
        recheck()?;
        for spoof in ["h ", "H", "h\n"] {
            write(0, "host", "h", spoof, "s", 0)?;
            write(1, "guest", spoof, "h", "s", 0)?;
            assert!(attest(folder, &challenge, "independent-peers", &trust).is_err());
        }
        write(0, "host", "h", "g", "s", 0)?;
        let local = root.join("qa");
        fs::create_dir(&local)?;
        fs::write(local.join("trust-v1.json"), serde_json::to_vec(&trust)?)?;
        assert!(accepted.recheck_at(root, Some(root)).is_err());
        let unsigned = Accepted {
            digest: String::new(),
            files: vec![],
            run: None,
            witnesses: vec![],
        };
        unsigned.recheck_at(root, None)?;
        for (n, peer, session, skips) in [
            (0, "h", "s", 0),
            (1, "h", "x", 0),
            (1, "bad", "s", 0),
            (1, "h", "s", 1),
        ] {
            write(n, "guest", "g", peer, session, skips)?;
            let error = attest(folder, &challenge, "independent-peers", &trust).unwrap_err();
            if skips != 0 {
                assert_eq!(Outcome::from_error(&error), Outcome::Skipped);
                assert!(format!("{error:#}").contains("guest proof is Skipped"));
            } else {
                assert_eq!(Outcome::from_error(&error), Outcome::Blocked);
            }
        }
        write(1, "guest", "g", "h", "s", 0)?;
        fs::write(
            folder.join(format!("{challenge}.guest.evidence.json")),
            b"Result: PASS",
        )?;
        assert!(attest(folder, &challenge, "independent-peers", &trust).is_err());
        assert!(attest(folder, &"b".repeat(64), "independent-peers", &trust).is_err());
        let mut revoked = trust;
        revoked.remove("host");
        assert!(attest(folder, &challenge, "independent-peers", &revoked).is_err());
        Ok(())
    }
    #[test]
    fn untrusted_prose_cannot_classify_a_verification_error() {
        let detail = anyhow::anyhow!("Required test 'FailedSkippedInconclusive' is missing");
        assert_eq!(Outcome::from_error(&detail), Outcome::Blocked);
        for state in [Outcome::Inconclusive, Outcome::Failed, Outcome::Skipped] {
            let error = state
                .reject("Result: PASS".into())
                .context("Missing or invalid proof");
            assert_eq!(Outcome::from_error(&error), state);
        }
    }
    #[test]
    fn interactive_review_requires_an_explicit_owner_decision() {
        let mut bp = crate::blueprint::quick_edit_blueprint("review");
        assert!(!owner_review(&bp));
        bp.tasks[0].contract.checks.push("owner-review".into());
        assert!(owner_review(&bp));
        bp.tasks[0].contract.checks.clear();
        bp.test_plan.push(crate::blueprint::TestSpec {
            name: "accept game build".into(),
            kind: "owner-review".into(),
            asserts: "approved".into(),
        });
        assert!(owner_review(&bp));
    }
}
