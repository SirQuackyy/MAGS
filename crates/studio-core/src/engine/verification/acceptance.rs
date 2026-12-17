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
#[derive(Serialize, Deserialize, Debug, PartialEq)]
#[serde(rename_all = "kebab-case")]
enum Outcome {
    Passed,
    Failed,
    Blocked,
    Skipped,
    Inconclusive,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Seal {
    public_key: String,
    signature: String,
}

type Trust = BTreeMap<String, BTreeSet<String>>;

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
            && !statement.instance.trim().is_empty()
            && !statement.session.trim().is_empty(),
        "QA receipt for another candidate, run or role"
    );
    ensure!(
        statement.outcome == Outcome::Passed
            && statement.assertions > 0
            && statement.failures == 0
            && statement.skipped == 0
            && statement.inconclusive == 0,
        "Required {role} proof is {:?} or incomplete",
        statement.outcome
    );
    Ok((
        statement,
        sig.public_key,
        crate::phone_assets::digest(std::str::from_utf8(&bytes)?),
    ))
}
fn attest(folder: &Path, challenge: &str, kind: &str, trust: &Trust) -> Result<Vec<String>> {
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
        ensure!(ka!=kb && a.instance!=b.instance && a.session==b.session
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
    pub(in crate::engine) fn needs_owner_review(&self, id: &str) -> Result<bool> {
        let row = self.db.idea(id)?.context("Missing workflow")?;
        Ok(row.blueprint.as_ref().is_some_and(owner_review))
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
    ) -> Result<String> {
        let required = self.required_runs(id, None, base, head)?;
        let mut rows = Vec::<Value>::new();
        let mut gaps = Vec::<String>::new();
        let mut receipt = |stage: &str, name: &str, evidence: &str, check: Result<Vec<String>>| {
            let (outcome, signatures) = match check {
                Ok(s) => (Outcome::Passed, s),
                Err(e) => {
                    let detail = format!("{e:#}");
                    let state = if detail.contains("Skipped") {
                        Outcome::Skipped
                    } else if detail.contains("Inconclusive") {
                        Outcome::Inconclusive
                    } else if detail.contains("Failed") {
                        Outcome::Failed
                    } else {
                        Outcome::Blocked
                    };
                    gaps.push(format!("{stage} {name} · {detail}"));
                    (state, vec![])
                }
            };
            rows.push(json!({"stage":stage,"name":name,"outcome":outcome,"hash":evidence,"signatures":signatures}));
        };
        let archive = self.paths.studio_dir().join("verification").join(head);
        for run in runs {
            let key = match run.stage.as_str() {
                "Compile" => {
                    receipt("Compile", "Scripts", &run.log, Ok(vec![]));
                    continue;
                }
                "EditMode" => "edit-mode",
                "PlayMode" => "play-mode",
                _ => bail!("Unexpected verification stage"),
            };
            let xml = fs::read_to_string(
                archive
                    .join(&run.archive)
                    .join(format!("{}.xml", run.stage)),
            )?;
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
                suite::require_passes(&xml, names).map(|_| vec![]),
            );
        }
        if !required.attested.is_empty() {
            let bp = self.db.idea(id)?.context("Missing workflow")?.blueprint;
            let folder = archive
                .join(&runs.first().context("Missing candidate run")?.archive)
                .join("acceptance");
            if record {
                fs::create_dir_all(&folder)?;
            }
            let trust = crate::config::studio_data_dir()
                .map(|p| p.join("qa/trust-v1.json"))
                .and_then(|path| read_file(&path, 65536).ok())
                .and_then(|raw| serde_json::from_slice::<Trust>(&raw).ok());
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
                    .context("No trusted runner configured for this check")
                    .and_then(|keys| attest(&folder, &key, stage, keys));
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
        ensure!(
            gaps.is_empty(),
            "Required QA evidence missing. {}",
            gaps.join(" · ")
        );
        planning::digest(&report)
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
        let folder = dir.path();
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
        for (n, peer, session, skips) in [
            (0, "h", "s", 0),
            (1, "h", "x", 0),
            (1, "bad", "s", 0),
            (1, "h", "s", 1),
        ] {
            write(n, "guest", "g", peer, session, skips)?;
            assert!(attest(folder, &challenge, "independent-peers", &trust).is_err());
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
