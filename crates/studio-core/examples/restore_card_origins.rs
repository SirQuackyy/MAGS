//! Recover approval provenance from a trusted pre-plan backup. Preview by default.
use anyhow::{ensure, Result};
use std::path::Path;
use studio_core::db::Db;
fn main() -> Result<()> {
    let args: Vec<_> = std::env::args().skip(1).collect();
    ensure!(
        args.len() >= 4 && matches!(args[0].as_str(), "--preview" | "--apply"),
        "usage: restore_card_origins --preview|--apply PROJECT EARLIER_DATABASE IDEA..."
    );
    let db = Path::new(&args[1]).join(".gamedev-studio/studio.db");
    let n = Db::restore_card_origins(&db, Path::new(&args[2]), &args[3..], args[0] == "--apply")?;
    println!("{}: {n} origins, {} checked", args[0], args.len() - 3);
    Ok(())
}
