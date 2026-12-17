//! Submit a recovery request to the existing scheduler without opening a second Studio.
use anyhow::{ensure, Result};
use std::path::Path;
use studio_core::db::Db;
fn main() -> Result<()> {
    let args: Vec<_> = std::env::args().collect();
    ensure!(
        args.len() == 5,
        "usage: retry_unfinished PROJECT IDEA REQUEST_ID REVISION"
    );
    let path = Path::new(&args[1]).join(".gamedev-studio/studio.db");
    ensure!(path.is_file(), "Missing project database");
    let db = Db::open(&path)?;
    ensure!(!db.manually_paused(&args[2], None)?, "Manually paused");
    let changed = db.retry_failed_revision(&args[2], Some((&args[3], &args[4])))?;
    ensure!(changed > 0, "No eligible tasks or stale revision");
    println!("Queued {changed} unfinished tasks");
    Ok(())
}
