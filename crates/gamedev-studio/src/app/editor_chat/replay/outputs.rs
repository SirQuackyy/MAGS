//! A shared disposable output folder lets two Studio instances present the
//! same path, exercising the owner check independently of path comparison.
use super::*;
use crate::app::editor::OutputScope;
use std::io::Write;

pub(super) async fn run(
    lab: &Lab<'_>,
    cx: &mut AsyncApp,
    alpha: &Fixture,
    beta: &Fixture,
    hold: u64,
) -> Result<()> {
    check_root(lab.hub, false)?;
    let entries = [
        ("beta-review.txt", "Beta fixture result\n", "Store kit"),
        ("alpha-review.txt", "Alpha fixture result\n", "Storyboard shots"),
    ];
    for (name, text, _) in entries {
        std::fs::OpenOptions::new().write(true).create_new(true)
            .open(lab.hub.join(name))?.write_all(text.as_bytes())?;
    }

    let mut previous_scope: Option<OutputScope> = None;
    for ((name, _, source), owner, next) in [(entries[0], beta, alpha), (entries[1], alpha, beta)] {
        let scope = lab.this.update(cx, |s, cx| -> Result<OutputScope> {
            ensure!(owns(s, owner) && s.output_root().as_deref() == Some(lab.hub));
            ensure!(s.lab_output_browser_empty());
            let path = PathBuf::from(name);
            s.inspect_tool_files_at(vec![path], None, source, cx);
            OutputScope::capture(s).context("Missing output scope")
        })??;

        let start = Instant::now();
        loop {
            ensure!(start.elapsed() < Duration::from_secs(5), "Missing loaded preview");
            if lab.this.update(cx, |s, _| s.lab_loaded_output(name, source))? {
                break;
            }
            wait(cx, 100).await;
        }
        println!("MAGS_OUTPUT_SWITCH opened {name} {source}");
        wait(cx, hold).await;

        lab.switch(cx, Some(owner), next, false).await?;
        lab.this.update(cx, |s, _| -> Result<()> {
            ensure!(owns(s, next) && s.output_root().as_deref() == Some(lab.hub));
            ensure!(!scope.current(s), "Prior Studio still authorizes a matching path");
            ensure!(s.lab_output_browser_empty(), "Previous result survived the switch");
            if let Some(old) = previous_scope.as_ref() {
                ensure!(!old.current(s), "Returning Studio revived a retired preview visit");
            }
            Ok(())
        })??;
        previous_scope = Some(scope);
        println!("MAGS_OUTPUT_SWITCH dismissed {name}");
    }
    Ok(())
}
