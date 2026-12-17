//! Run on the trusted QA host only. Never place its private key in a checkout,
//! a workflow input, a MAGS workspace archive, or a cloud worker payload.
use anyhow::{bail, ensure, Context, Result};
use ring::{
    rand::SystemRandom,
    signature::{Ed25519KeyPair, KeyPair},
};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{fs, io::Write, path::Path};

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn provision(path: &Path) -> Result<String> {
    let key = Ed25519KeyPair::generate_pkcs8(&SystemRandom::new())
        .map_err(|_| anyhow::anyhow!("Could not generate QA signing key"))?;
    let mut opts = fs::OpenOptions::new();
    opts.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    let mut file = opts.open(path)?;
    file.write_all(key.as_ref())?;
    file.sync_all()?;
    let pair = Ed25519KeyPair::from_pkcs8(key.as_ref())
        .map_err(|_| anyhow::anyhow!("Invalid signing key"))?;
    Ok(hex(pair.public_key().as_ref()))
}

fn attest(keyfile: &Path, challenge: &Path, statement: &Path, out: &Path) -> Result<()> {
    let meta = keyfile.symlink_metadata()?;
    ensure!(
        meta.is_file() && meta.len() < 4096,
        "Use an isolated regular signing key file"
    );
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        ensure!(
            meta.permissions().mode() & 0o077 == 0,
            "QA key permissions must be owner-only"
        );
    }
    ensure!(
        challenge.metadata()?.len() <= 65536 && statement.metadata()?.len() <= 262144,
        "Unexpected evidence size"
    );
    let key = Ed25519KeyPair::from_pkcs8(&fs::read(keyfile)?)
        .map_err(|_| anyhow::anyhow!("Invalid signing key"))?;
    let challenge_bytes = fs::read(challenge)?;
    let digest = hex(&Sha256::digest(&challenge_bytes));
    let request: Value = serde_json::from_slice(&challenge_bytes)?;
    let body = fs::read(statement)?;
    let observation: Value = serde_json::from_slice(&body)?;
    ensure!(
        request["schema"] == "mags-qa-v1" && observation["challenge"] == digest,
        "Wrong QA challenge"
    );
    let role = observation["role"].as_str().context("Missing role")?;
    ensure!(
        matches!(
            (request["stage"].as_str(), role),
            (Some("independent-peers"), "guest" | "host")
                | (Some("rendering"), "rendering")
                | (Some("console"), "console")
        ),
        "This runner does not cover the requested gate"
    );
    let signature = key.sign(&[b"MAGS-QA-v1\0".as_slice(), &body].concat());
    let seal = serde_json::to_vec(
        &json!({"publicKey":hex(key.public_key().as_ref()),"signature":hex(signature.as_ref())}),
    )?;
    for (suffix, bytes) in [("evidence", &body), ("signature", &seal)] {
        let path = out.join(format!("{digest}.{role}.{suffix}.json"));
        let mut f = tempfile::NamedTempFile::new_in(out)?;
        f.write_all(bytes)?;
        f.as_file().sync_all()?;
        f.persist(path)?;
    }
    Ok(())
}
fn main() -> Result<()> {
    let args = std::env::args_os().skip(1).collect::<Vec<_>>();
    match args.as_slice(){
        [cmd,key] if cmd=="keygen"=>println!("{}",provision(Path::new(key))?),
        [cmd,key,challenge,observation,out] if cmd=="sign"=>attest(Path::new(key),Path::new(challenge),Path::new(observation),Path::new(out))?,
        _=>bail!("Usage: qa_attest keygen KEY | qa_attest sign KEY CHALLENGE.json RUNNER.json OUTPUT_DIRECTORY"),
    }
    Ok(())
}
#[cfg(test)]
mod tests {
    use super::*;
    use ring::signature::{UnparsedPublicKey, ED25519};
    #[test]
    fn provision_and_sign_real_runner_bytes() -> Result<()> {
        let d = tempfile::tempdir()?;
        let key = d.path().join("private");
        let public = provision(&key)?;
        assert!(provision(&key).is_err());
        let challenge = d.path().join("challenge.json");
        let request = br#"{"schema":"mags-qa-v1","stage":"independent-peers","head":"candidate"}"#;
        fs::write(&challenge, request)?;
        let id = hex(&Sha256::digest(request));
        let data = d.path().join("runner.json");
        let body = serde_json::to_vec(
            &json!({"challenge":id,"role":"guest","outcome":"passed","assertions":1,
            "session":"session","instance":"guest","partner":"host","failures":0,"skipped":0,"inconclusive":0}),
        )?;
        fs::write(&data, &body)?;
        attest(&key, &challenge, &data, d.path())?;
        let seal: Value = serde_json::from_slice(&fs::read(
            d.path().join(format!("{id}.guest.signature.json")),
        )?)?;
        assert_eq!(seal["publicKey"], public);
        let decode = |s: &str| -> Vec<u8> {
            (0..s.len())
                .step_by(2)
                .map(|n| u8::from_str_radix(&s[n..n + 2], 16).unwrap())
                .collect()
        };
        let bytes = fs::read(d.path().join(format!("{id}.guest.evidence.json")))?;
        assert_eq!(bytes, body);
        UnparsedPublicKey::new(&ED25519, decode(&public))
            .verify(
                &[b"MAGS-QA-v1\0".as_slice(), &bytes].concat(),
                &decode(seal["signature"].as_str().unwrap()),
            )
            .unwrap();
        fs::write(challenge.clone(), b"{}")?;
        assert!(attest(&key, &challenge, &data, d.path()).is_err());
        Ok(())
    }
}
