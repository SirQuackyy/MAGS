//! Explicitly bind a local operator's checked projection to one branch retry.
use anyhow::{ensure, Result};
use sha2::{Digest, Sha256};
use std::path::Path;
use studio_core::db::{retained::RetainedSource, Db};
fn main() -> Result<()> {
    let args: Vec<_> = std::env::args().collect();
    ensure!(
        args.len() == 6,
        "usage: retry_retained PROJECT SPEC_PATH SPEC_SHA256 TICKET RETRY_REVISION"
    );
    let root = Path::new(&args[1]).canonicalize()?;
    let path = root.join(".gamedev-studio/studio.db");
    let repo = git2::Repository::open(&root)?;
    ensure!(
        repo.workdir() == Some(root.as_path()) && path.is_file() && path.canonicalize()? == path,
        "Unexpected project"
    );
    let data = std::fs::read(&args[2])?;
    ensure!(
        Sha256::digest(&data)
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect::<String>()
            == args[3],
        "Operator projection changed"
    );
    let spec: RetainedSource = serde_json::from_slice(&data)?;
    let db = Db::open(&path)?;
    let n = db.retry_retained(&repo, &spec, &args[4], &args[5])?;
    ensure!(n > 0, "Stale recovery request");
    println!("Queued {n} unfinished tasks on {}", spec.source);
    Ok(())
}
