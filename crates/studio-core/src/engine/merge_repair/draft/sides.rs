//! A manual choice is a proposal, never a Git operation. Only indices in
//! the inspected order cross the wire. All paths and blob IDs come from Git.
use super::*;

pub(in crate::engine::merge_repair) fn valid_sides(text: &str) -> bool {
    (1..=256).contains(&text.len()) && text.bytes().all(|b| matches!(b, b'L' | b'T'))
}

impl Studio {
    pub(in crate::engine::merge_repair) fn can_choose_sides(&self, view: &RepairView) -> bool {
        if view.stage != "inspected"
            || view.reason != "conflict"
            || view.agent == "desktop"
            || view.batch.is_some()
            || !(1..=256).contains(&view.files.len())
        {
            return false;
        }
        // Never flatten a pile of pending branches to an arbitrary pair.
        // The existing batch planner is the authority on remaining inputs.
        let Ok(pair) = self.single_pair(view) else {
            return false;
        };
        view.files.iter().all(|f| {
            f.change == "conflict"
                && f.local != f.committed
                && pair.allows(&f.path, &view.id)
                && (!whole_only(&f.path) || f.local.is_some() && f.committed.is_some())
        }) && self.expand_traced(&mut view.clone(), None, true).is_ok()
    }

    pub(in crate::engine::merge_repair) fn chosen_draft(
        &self,
        prior: &RepairView,
        choices: &str,
    ) -> Result<RepairView> {
        ensure!(
            prior.stage == "inspected"
                && prior.reason == "conflict"
                && prior.side_selection
                && valid_sides(choices)
                && choices.len() == prior.files.len(),
            "Choose one version of every inspected file"
        );
        let mut view = self.scan_repair(&prior.id)?;
        ensure!(
            view.side_selection
                && view.snapshot == prior.snapshot
                && view.binding == prior.binding
                && view.task == prior.task
                && serde_json::to_vec(&view.files)? == serde_json::to_vec(&prior.files)?,
            "The comparison changed. Inspect the latest files before choosing again."
        );
        view.backup = prior.backup.clone();
        let files = choices
            .bytes()
            .enumerate()
            .map(|(index, c)| {
                let file = &view.files[index];
                let (base, selected) = if c == b'L' {
                    ("local", &file.local)
                } else {
                    ("task", &file.committed)
                };
                let why = if let Some(oid) = selected {
                    format!(
                        "Keep the complete {base} version ({}) as selected.",
                        &oid[..12]
                    )
                } else {
                    format!("Keep the deletion from the {base} side. This file will be removed.")
                };
                Pick {
                    index,
                    base: base.into(),
                    why,
                    edits: vec![],
                }
            })
            .collect();
        let answer = Answer {
            summary: "Review your selected versions. Nothing has been applied yet.".into(),
            question: String::new(),
            files,
        };
        // Reuse the normal patch validator, including file modes, role policy,
        // Unity metadata, exact blobs, diff limits and both parent commits.
        self.materialize(&mut view, answer, vec![])?;
        view.draft
            .as_mut()
            .context("Missing reviewed selection")?
            .user_selection = true;
        self.check_draft(&view)?;
        ensure!(
            self.scan_repair(&view.id)?.snapshot == prior.snapshot,
            "Files or project rules changed. Inspect the latest versions."
        );
        ensure!(
            serde_json::to_vec(&view)?.len() <= 190000,
            "Selection is too large for review"
        );
        Ok(view)
    }
}

#[cfg(test)]
mod tests {
    use super::super::super::tests::{command, fixture, NEW, SCRIPT};
    use super::*;
    use std::fs;
    const IMAGE: &str = "Assets/_Project/Scripts/Icon.PNG";

    async fn setup() -> (tempfile::TempDir, Arc<Studio>, String, PathBuf, PathBuf) {
        let (tmp, s, id, root, task) = fixture().await;
        fs::remove_file(root.join(NEW)).unwrap();
        fs::write(root.join(IMAGE), b"\0local").unwrap();
        fs::write(task.join(IMAGE), b"\0incoming").unwrap();
        crate::worktree::commit_all(&root, "role image and script").unwrap();
        crate::worktree::commit_all(&task, "incoming image").unwrap();
        s.db.meta_set(&format!("merge-blocked:{id}"),
          "Task integration paused. Conflict integrating move into unity-systems: script and icon").unwrap();
        command(&s, &id, "repair-inspect").await.unwrap();
        (tmp, s, id, root, task)
    }

    #[tokio::test]
    async fn manual_choices_are_bound_to_exact_files_and_staged_without_a_write() -> Result<()> {
        let (_tmp, s, id, root, _task) = setup().await;
        let before = git(&root, &["rev-parse", "HEAD"])?;
        let view = s.repair_view(&id)?;
        assert!(view.side_selection, "{:?}", view.validation);
        assert_eq!(view.files.len(), 2);
        let image = view.files.iter().position(|f| f.path == IMAGE).unwrap();
        assert_eq!(view.whole_files, vec![image]);
        let choices: String = view
            .files
            .iter()
            .map(|f| if f.path == IMAGE { 'T' } else { 'L' })
            .collect();
        let ticket = uuid::Uuid::new_v4().to_string();
        s.clone()
            .companion_request(
                ticket.clone(),
                "repair-choose".into(),
                choices.clone(),
                id.clone(),
                view.digest(),
            )
            .await?;
        let proposal = s.repair_view(&id)?;
        assert_eq!(proposal.stage, "review");
        assert!(!proposal.side_selection);
        let draft = proposal.draft.as_ref().unwrap();
        assert!(draft.user_selection);
        assert_eq!(draft.rows[image].result, view.files[image].committed);
        assert!(draft.rows[image].diff.is_empty());
        assert_eq!(git(&root, &["rev-parse", "HEAD"])?, before);
        assert_eq!(fs::read(root.join(IMAGE))?, b"\0local");
        s.clone()
            .companion_request(
                ticket,
                "repair-choose".into(),
                choices,
                id.clone(),
                view.digest(),
            )
            .await?;
        assert_eq!(s.repair_view(&id)?.digest(), proposal.digest());
        assert!(s
            .clone()
            .repair_command(
                id.clone(),
                "repair-apply".into(),
                view.digest(),
                String::new(),
                None
            )
            .await
            .is_err());
        command(&s, &id, "repair-apply").await?;
        assert_eq!(fs::read(root.join(IMAGE))?, b"\0incoming");
        assert_eq!(
            fs::read_to_string(root.join(SCRIPT))?,
            "class InProgress {}\n"
        );
        assert_eq!(s.db.tasks(&id)?[0].0.attempts, 2);
        assert_eq!(s.db.tasks(&id)?[0].0.status, TaskStatus::Done);
        s.shutdown().await;
        Ok(())
    }
    #[tokio::test]
    async fn malformed_stale_or_unoffered_choices_never_touch_a_branch() -> Result<()> {
        let (_tmp, s, id, root, task) = setup().await;
        let before = git(&root, &["rev-parse", "HEAD"])?;
        let view = s.repair_view(&id)?;
        assert!(view.side_selection);
        for bad in ["", "L", "TTT", "LX", "tt", "LT\n", "🚪", "L T"] {
            assert!(s
                .clone()
                .repair_command(
                    id.clone(),
                    "repair-choose".into(),
                    view.digest(),
                    bad.into(),
                    None
                )
                .await
                .is_err());
            assert_eq!(s.repair_view(&id)?.digest(), view.digest());
        }
        let mut previous = view.clone();
        previous.side_selection = false;
        assert!(s.chosen_draft(&previous, "LT").is_err());
        previous = view.clone();
        previous.files.reverse();
        assert!(s.chosen_draft(&previous, "LT").is_err());
        fs::write(task.join(IMAGE), b"\0newer")?;
        crate::worktree::commit_all(&task, "new image")?;
        assert!(s
            .clone()
            .repair_command(
                id.clone(),
                "repair-choose".into(),
                view.digest(),
                "TT".into(),
                None
            )
            .await
            .is_err());
        assert_eq!(git(&root, &["rev-parse", "HEAD"])?, before);
        assert_eq!(fs::read(root.join(IMAGE))?, b"\0local");
        s.shutdown().await;
        Ok(())
    }

    #[tokio::test]
    async fn a_lost_ticket_write_cannot_publish_a_draft_or_strand_an_interrupted_review(
    ) -> Result<()> {
        let (_tmp, s, id, _root, _task) = setup().await;
        let before = s.repair_view(&id)?;
        let mut attempted = before.clone();
        attempted.mark("working");
        let ticket = "mags-desktop-run:crash";
        s.db.with(|conn| {
            conn.execute_batch(
                "CREATE TEMP TRIGGER no_plan BEFORE UPDATE OF value ON meta
             WHEN NEW.key LIKE 'merge-repair:%'
             BEGIN SELECT RAISE(ABORT, 'simulated checkpoint failure'); END;",
            )
        })?;
        assert!(s.begin_ticketed_repair(&attempted, Some(ticket)).is_err());
        assert!(s.db.meta_get(ticket)?.is_none());
        assert_eq!(s.repair_view(&id)?.digest(), before.digest());
        s.db.with(|conn| conn.execute_batch("DROP TRIGGER no_plan"))?;
        s.begin_ticketed_repair(&attempted, Some(ticket))?;
        assert_eq!(s.repair_view(&id)?.stage, "interrupted");
        assert!(s.begin_ticketed_repair(&before, Some(ticket)).is_err());
        assert_eq!(s.repair_view(&id)?.stage, "interrupted");
        command(&s, &id, "repair-inspect").await?;
        assert_eq!(s.repair_view(&id)?.stage, "inspected");
        s.shutdown().await;
        Ok(())
    }
}
