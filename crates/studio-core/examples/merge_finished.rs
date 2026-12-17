//! Run the desktop merge checks on completed tasks without invoking the scheduler.
//! Pass the reviewed base and integration object IDs to apply a checked merge.
use anyhow::{Context, Result, ensure};
use studio_core::{config::StudioConfig, engine::Studio, events::{self, StudioEvent}, worktree};
use std::path::Path;

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<()> {
    let args: Vec<String> = std::env::args().collect();
    ensure!(matches!(args.len(), 3 | 5), "usage: merge_finished ROOT IDEA [BASE_OID INTEGRATION_OID]");
    let root = Path::new(&args[1]);
    let idea = &args[2];
    ensure!(root.join(".gamedev-studio/studio.db").is_file(), "Missing project database");
    let mut cfg = StudioConfig::load(&StudioConfig::default_path().context("Missing MAGS settings directory")?)?;
    cfg.harness.auto_open_pr = false;
    cfg.autopilot.auto_merge_to_main = false;
    let (events, rx) = events::channel();
    let studio = Studio::open_for_review(root, cfg, events)?;
    if let Some(file)=std::env::var_os("MAGS_REVIEWED_QA_FOLLOWUP"){
        let raw=std::fs::read_to_string(file)?;
        studio.stage_qa_followup(idea,&raw)?;
    }
    let checked = studio.clone().check_finished_merge(idea).await;
    while let Ok(e) = rx.try_recv() {
        match e {
            StudioEvent::MergeQueue {ok, message, ..} => println!("Queue pass={ok} {message}"),
            StudioEvent::Log {source, message, ..} => println!("{source} {message}"),
            StudioEvent::Task {..} => anyhow::bail!("Unexpected scheduler event"),
            _ => {}
        }
    }
    checked?;
    let oid = |name: &str| -> Result<String> { Ok(worktree::git(root, &["rev-parse", "--verify", name])?.trim().to_owned()) };
    let base = oid("HEAD")?;
    let integration = oid(&format!("refs/heads/{}", worktree::integration_branch(idea)))?;
    println!("Checked {base} {integration}");
    if args.len() == 5 {
        ensure!(args[3] == base && args[4] == integration, "Reviewed branches changed");
        println!("{}", studio.merge_to_main(idea)?);
        println!("Recorded commit {}", studio.main_merge_commit(idea).context("No merge commit")?);
    }
    studio.shutdown().await;
    Ok(())
}
