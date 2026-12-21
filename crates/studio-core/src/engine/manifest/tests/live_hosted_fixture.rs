use super::*;
use std::process::Stdio;
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use tokio::io::AsyncWriteExt;

async fn broker(action: &str, request: Value) -> Result<Value> {
    broker_with_timeout(action, request, Duration::from_secs(75)).await
}

pub(in crate::engine) async fn broker_with_timeout(
    action: &str, request: Value, timeout: Duration,
) -> Result<Value> {
    let python =
        std::env::var_os("MAGS_LIVE_RECEIPT_PYTHON").context("Missing broker interpreter")?;
    let script = std::env::var_os("MAGS_LIVE_RECEIPT_BROKER").context("Missing broker script")?;
    let mut child = tokio::process::Command::new(python)
        .arg(script)
        .arg(action)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::inherit())
        .kill_on_drop(true)
        .spawn()?;
    let mut stdin = child.stdin.take().context("Missing broker request pipe")?;
    stdin.write_all(&serde_json::to_vec(&request)?).await?;
    drop(stdin);
    let result = tokio::time::timeout(timeout, child.wait_with_output()).await??;
    ensure!(result.status.success(), "Fixture broker {action} failed");
    Ok(serde_json::from_slice(&result.stdout)?)
}

pub(in crate::engine) const NAMED_CASE: &str = "MagsHostedResumeFixture.VerifiedValue";

async fn import_named_fixture(root: &Path, editor: &Path, evidence: &Path) -> Result<()> {
    let assets = root.join("Assets/_Project");
    let scripts = assets.join("Scripts");
    let tests = assets.join("Tests");
    fs::create_dir(&tests)?;
    fs::write(
        scripts.join("A.cs"),
        "public static class Reviewed { public static int Value() => 41; }\n",
    )?;
    fs::write(
        scripts.join("Mags.ResumeFixture.asmdef"),
        r#"{"name":"Mags.ResumeFixture"}"#,
    )?;
    fs::write(
        tests.join("Mags.ResumeFixture.Tests.asmdef"),
        r#"{
      "name":"Mags.ResumeFixture.Tests",
      "references":["Mags.ResumeFixture","UnityEngine.TestRunner","UnityEditor.TestRunner"],
      "includePlatforms":["Editor"],
      "precompiledReferences":["nunit.framework.dll"],
      "overrideReferences":true
    }"#,
    )?;
    fs::write(
        tests.join("MagsHostedResumeFixture.cs"),
        r#"using NUnit.Framework;
public sealed class MagsHostedResumeFixture {
    [Test] public void VerifiedValue() { Assert.That(Reviewed.Value(), Is.EqualTo(42)); }
}
"#,
    )?;
    fs::write(
        root.join("Packages/manifest.json"),
        br#"{"dependencies":{"com.unity.test-framework":"1.7.0"}}"#,
    )?;
    fs::create_dir_all(evidence)?;
    let _slot =
        tokio::time::timeout(Duration::from_secs(90), crate::unity::verification_slot()).await??;
    let mut unity = tokio::process::Command::new(editor);
    unity
        .args(["-batchmode", "-nographics", "-quit", "-projectPath"])
        .arg(root)
        .arg("-logFile")
        .arg(evidence.join("baseline-import.log"))
        .kill_on_drop(true);
    let status = tokio::time::timeout(Duration::from_secs(180), unity.status()).await??;
    ensure!(
        status.success(),
        "Could not initialize the test-only Unity fixture"
    );
    Ok(())
}

pub(in crate::engine) async fn prepare_hosted_fixture(
    root: &Path, named: bool,
) -> Result<(PathBuf, PathBuf)> {
    let editor =
        PathBuf::from(std::env::var_os("MAGS_LIVE_RECEIPT_EDITOR").context("Missing QA Editor")?);
    let seed = PathBuf::from(
        std::env::var_os("MAGS_LIVE_RECEIPT_SEED").context("Missing pinned Unity seed")?,
    );
    let evidence = PathBuf::from(
        std::env::var_os("MAGS_LIVE_RECEIPT_EVIDENCE").context("Missing evidence folder")?,
    );
    let seed = Repository::open(seed)?;
    let tree = seed.head()?.peel_to_tree()?;
    // Use the settings from an already imported test fixture so Unity needn't
    // add or rewrite a project file during the leased compile.
    for section in ["ProjectSettings", "Packages"] {
        let tree = tree
            .get_path(Path::new(section))?
            .to_object(&seed)?
            .peel_to_tree()?;
        let folder = root.join(section);
        fs::create_dir(&folder)?;
        for item in tree.iter() {
            let name = item.name().context("Invalid seed filename")?;
            let blob = seed.find_blob(item.id())?;
            fs::write(folder.join(name), blob.content())?;
        }
    }
    for (path, guid, folder) in [
        (
            "Assets/_Project.meta",
            "418db8f40d5f49c793f55cffb4ee0586",
            true,
        ),
        (
            "Assets/_Project/Scripts.meta",
            "bcc909ed004b4db0bc80b1bddaa970a3",
            true,
        ),
        (
            "Assets/_Project/Scripts/A.cs.meta",
            "0699efffb38d470b919f3710fa5c2029",
            false,
        ),
    ] {
        let importer = if folder {
            "folderAsset: yes\nDefaultImporter:\n"
        } else {
            "MonoImporter:\n  serializedVersion: 2\n  defaultReferences: []\n  executionOrder: 0\n  icon: {instanceID: 0}\n"
        };
        fs::write(root.join(path), format!(
            "fileFormatVersion: 2\nguid: {guid}\n{importer}  externalObjects: {{}}\n  userData: \n  assetBundleName: \n  assetBundleVariant: \n"
        ))?;
    }
    if named {
        import_named_fixture(root, &editor, &evidence).await?;
    }
    commit_all(root, "Pin imported Unity QA fixture")?;
    Ok((editor, evidence))
}

pub(in crate::engine) async fn verify_hosted_fixture(
    root: &Path, editor: &Path, evidence: &Path, plan: &Value,
) -> Result<Value> {
    let sha = plan["commit"]
        .as_str()
        .context("Missing candidate commit")?;
    let environment = crate::engine::candidate_environment(editor)?;
    let scratch = tempfile::tempdir()?;
    let store = scratch.path().join("hosted-fixture.git");
    git(
        root,
        &[
            "clone",
            "--bare",
            "--no-hardlinks",
            ".",
            store.to_str().context("Invalid store path")?,
        ],
    )?;

    let result = async {
        let bytes = crate::doctor::free_bytes(&std::env::temp_dir()).await?;
        ensure!(
            bytes >= 2300 * 1024 * 1024,
            "Fixture requires 2300 MiB of free scratch storage"
        );
        let claimed = broker(
            "claim",
            serde_json::json!({"plan":plan,"environment":environment,"free":bytes}),
        )
        .await?;
        let lease: crate::engine::CandidateLease =
            serde_json::from_value(claimed["lease"].clone())?;
        ensure!(
            lease.commit == sha,
            "Lease was issued for another candidate"
        );
        let deadline = claimed["lease"]["deadline"]
            .as_u64()
            .context("Missing fixture deadline")?;
        let reference = format!("refs/mags/candidates/{}", lease.candidate);
        git(&store, &["update-ref", &reference, sha])?;
        fs::create_dir_all(evidence)?;
        let active = || {
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .is_ok_and(|now| now.as_secs() < deadline)
        };
        let native = crate::engine::run_hosted_candidate(
            &store, editor, evidence, &lease, true, None, active,
        )
        .await?;
        let verifier = &claimed["verifier"];
        let scope = crate::engine::VerifierScope {
            account: serde_json::from_value(verifier["account"].clone())?,
            project: serde_json::from_value(verifier["project"].clone())?,
            worker: serde_json::from_value(verifier["worker"].clone())?,
            job: plan["workflow"]
                .as_str()
                .context("Missing fixture workflow")?,
            key_revision: verifier["keyRevision"]
                .as_u64()
                .context("Missing enrollment revision")?,
        };
        let job = format!("native-auto-{}", scope.job);
        let scope = crate::engine::VerifierScope { job: &job, ..scope };
        let encoded = verifier["key"]
            .as_str()
            .context("Missing disposable fixture verifier key")?;
        ensure!(
            encoded.len() == 64 && encoded.bytes().all(|b| b.is_ascii_hexdigit()),
            "Invalid fixture key"
        );
        let mut key = zeroize::Zeroizing::new([0u8; 32]);
        for (index, slot) in key.iter_mut().enumerate() {
            *slot = u8::from_str_radix(&encoded[index * 2..index * 2 + 2], 16)?;
        }
        let receipt = broker(
            "confirm",
            serde_json::json!({
                "report":native.report(&lease)?, "archive":native.archive,
                "attestation":native.attest(&lease, &scope, &key)?
            }),
        )
        .await?;
        Ok::<Value, anyhow::Error>(receipt)
    }
    .await;
    let cleanup = broker("cleanup", serde_json::json!({})).await;
    let receipt = result?;
    cleanup?;
    Ok(receipt)
}

#[cfg(target_os = "macos")]
#[tokio::test]
#[ignore = "Uses an expressly configured real Mac Editor and MAGS verification fixture broker"]
async fn real_hosted_compile_resumes_the_original_native_workflow() -> Result<()> {
    let dir = init_repo();
    let named = std::env::var_os("MAGS_LIVE_RECEIPT_NAMED_SUITE").is_some();
    let (editor, evidence) = prepare_hosted_fixture(dir.path(), named).await?;
    let label = format!("Live receipt {}", uuid::Uuid::new_v4().simple());
    let (studio, id, plan) =
        parked_hosted_workflow(dir.path(), &label, named.then_some(NAMED_CASE)).await?;
    let result = async {
        let receipt = verify_hosted_fixture(dir.path(), &editor, &evidence, &plan).await?;
        assert!(studio.record_hosted_verification(&receipt.to_string())?);
        studio.clone().check_finished_merge(&id).await?;
        let proof = studio.verified(&id)?;
        assert!(proof.hosted.is_some() && proof.runs.is_empty());
        assert_eq!(proof.head, plan["commit"]);
        assert_eq!(
            plan["destination"]["commit"],
            git(dir.path(), &["rev-parse", "HEAD"])?.trim()
        );
        fs::write(
            evidence.join("verified-workflow.json"),
            serde_json::to_vec_pretty(&serde_json::json!({
                "workflow": id, "candidate": proof.head, "tree": proof.tree,
                "base": proof.inputs.base, "hostedEvidence": receipt["evidence"],
                "integrationProof": true, "projectBranchAdvanced": false,
            }))?,
        )?;
        Ok::<(), anyhow::Error>(())
    }
    .await;
    studio.shutdown().await;
    result
}

/// Runs the normal native Unity and signing code for an externally orchestrated
/// verification fixture. An opt-in local store allows tests of the hosted queue
/// using a disposable Git remote. The signing key stays on stdin.
#[cfg(target_os = "macos")]
#[tokio::test]
#[ignore = "Uses an assigned GitHub verification ref and a real Mac Editor"]
async fn live_github_candidate_worker() -> Result<()> {
    use std::io::Read;
    let editor = PathBuf::from(std::env::var_os("MAGS_LIVE_RECEIPT_EDITOR").context("Missing QA Editor")?);
    let evidence = PathBuf::from(std::env::var_os("MAGS_LIVE_RECEIPT_EVIDENCE").context("Missing evidence root")?);
    let mut request = zeroize::Zeroizing::new(Vec::new());
    std::io::stdin().take(32_769).read_to_end(&mut request)?;
    ensure!(request.len() <= 32_768, "Oversized fixture request");
    fs::create_dir_all(&evidence)?;
    if request.is_empty() {
        let environment = crate::engine::candidate_environment(&editor)?;
        let free = crate::doctor::free_bytes(&std::env::temp_dir()).await?;
        fs::write(evidence.join("worker-readiness.json"), serde_json::to_vec(
            &json!({"environment": environment, "free": free, "namedTests": true}))?)?;
        return Ok(());
    }

    let mut packet: Value = serde_json::from_slice(&request)?;
    let mut key = zeroize::Zeroizing::new([0u8; 32]);
    let secret = packet["key"].take();
    let secret = match secret {
        Value::String(value) => zeroize::Zeroizing::new(value),
        _ => bail!("Missing temporary verifier key"),
    };
    ensure!(secret.len() == 64 && secret.is_ascii(), "Invalid temporary verifier key");
    for (index, slot) in key.iter_mut().enumerate() {
        *slot = u8::from_str_radix(&secret[index * 2..index * 2 + 2], 16)?;
    }
    let lease: crate::engine::CandidateLease = serde_json::from_value(packet["lease"].clone())?;
    let deadline = packet["lease"]["deadline"].as_u64().context("Missing lease deadline")?;
    let scope = crate::engine::VerifierScope {
        account: serde_json::from_value(packet["account"].clone())?,
        project: serde_json::from_value(packet["project"].clone())?,
        worker: serde_json::from_value(packet["worker"].clone())?,
        job: packet["job"].as_str().context("Missing job ID")?,
        key_revision: 1,
    };
    let active = || SystemTime::now().duration_since(UNIX_EPOCH).is_ok_and(|now| now.as_secs() < deadline);
    let editor_store;
    let path = if let Some(store) = std::env::var_os("MAGS_LIVE_RECEIPT_LOCAL_STORE") {
        ensure!(packet.get("repository").is_none(), "Select exactly one fixture transport");
        PathBuf::from(store)
    } else {
        let repository = packet["repository"].as_str().context("Missing registered repository")?;
        editor_store = crate::engine::fetch_hosted_candidate(
            repository, &std::env::temp_dir(), &lease, active,
        ).await?;
        editor_store.path().to_owned()
    };
    let native = crate::engine::run_hosted_candidate(
        &path, &editor, &evidence, &lease, true, None, active,
    ).await?;
    let result = json!({"report":native.report(&lease)?, "archive":native.archive,
                        "attestation":native.attest(&lease, &scope, &key)?});
    fs::write(evidence.join("worker-result.json"), serde_json::to_vec(&result)?)?;
    Ok(())
}
