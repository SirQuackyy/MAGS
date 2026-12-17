//! Exercise an armed review, never a live retry. The fixture inserts one unconfirmed
//! provider record after review. Even an erroneous dispatch hits the debug tripwire.
use super::*;

pub(super) fn enabled() -> bool {
    std::env::var("MAGS_WORKFLOW_RETRY").as_deref() == Ok("1")
}

fn inspect(lab: &Lab<'_>, cx: &mut AsyncApp, step: &str, state: &str) -> Result<()> {
    lab.app.update(cx, |s, _| -> Result<()> {
        lab.check(s)?;
        let db = &lab.f.studio.db;
        let idea = &lab.f.id;
        let rows = db.tasks(idea)?;
        ensure!(
            rows.len() == 3
                && rows.iter().all(|(n, _, _)| n.attempts == 0)
                && rows.iter().map(|(n, _, _)| (n.id.as_str(), n.status)).eq([
                    ("base", TaskStatus::Done),
                    ("light", TaskStatus::Failed),
                    ("qa", TaskStatus::Cancelled)
                ])
        );
        ensure!(db.meta_prefixed("mags-local-retry:")?.is_empty());
        let live = db.review_retry(idea)?;
        let visible = s.nav.workflow_inspector.2.as_ref();
        match state {
            "closed" => ensure!(visible.is_none()),
            "stale" => ensure!(visible.is_some_and(|card| card.stale && card.review.is_none())),
            "review" | "unconfirmed" => {
                let card = visible.context("Review did not open")?;
                let proof = card.review.as_ref().context("Missing recovery set")?;
                ensure!(
                    !card.stale
                        && proof.idea() == idea
                        && proof.revision() == live.revision()
                        && proof.kept() == 1
                        && proof
                            .selected()
                            .iter()
                            .map(|n| (n.id.as_str(), n.status))
                            .eq([("light", TaskStatus::Failed), ("qa", TaskStatus::Cancelled)])
                );
                if state == "review" {
                    ensure!(proof.blocked().is_none());
                } else {
                    ensure!(
                        proof.blocked().is_some_and(
                            |message| message.contains("provider request is unconfirmed")
                        )
                    );
                }
            }
            _ => anyhow::bail!("Unexpected fixture state"),
        }
        println!(
            "MAGS_FLOW_RETRY {}",
            json!({"step":step,"state":state,"revision":live.revision(),
            "selected":live.selected().iter().map(|n|&n.id).collect::<Vec<_>>(),
            "kept":live.kept(),"blocked":live.blocked().is_some()})
        );
        Ok(())
    })?
}

pub(super) async fn run(lab: &Lab<'_>, cx: &mut AsyncApp, hold: u64) -> Result<()> {
    inspect(lab, cx, "start", "closed")?;
    lab.click(cx, "retry-preview").await?;
    inspect(lab, cx, "opened", "review")?;
    wait(cx, hold).await;
    lab.key(cx, "shift-enter").await?;
    inspect(lab, cx, "modifier", "review")?;
    lab.key(cx, "escape").await?;
    inspect(lab, cx, "keyboard-back", "closed")?;
    lab.click(cx, "retry-preview").await?;
    inspect(lab, cx, "reopened", "review")?;
    lab.click(cx, "retry-back").await?;
    inspect(lab, cx, "button-back", "closed")?;
    lab.click(cx, "retry-preview").await?;
    inspect(lab, cx, "pending", "review")?;
    // A provider response became ambiguous in another client. Keep the exact
    // same task IDs and status, so a status-only check would incorrectly pass.
    fixture::check(&lab.f.studio.paths.root, false)?;
    let key = format!("effect-v1:{}:light:offline", lab.f.id);
    ensure!(lab.f.studio.db.meta_get(&key)?.is_none());
    lab.f.studio.db.meta_set(&key, r#"{"state":"uncertain"}"#)?;
    println!("MAGS_FLOW_GUARD provider-uncertain");
    lab.click(cx, "retry-confirm").await?;
    inspect(lab, cx, "stopped", "stale")?;
    lab.click(cx, "retry-back").await?;
    inspect(lab, cx, "dismissed", "closed")?;
    lab.click(cx, "retry-preview").await?;
    inspect(lab, cx, "blocked", "unconfirmed")?;
    wait(cx, hold).await;
    lab.key(cx, "enter").await?;
    inspect(lab, cx, "closed", "closed")?;
    fixture::check(&lab.f.studio.paths.root, false)?;
    Ok(())
}
