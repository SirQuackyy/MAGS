//! A paired phone can approve an exact, clean local merge after the normal merge
//! queue. The phone sends a digest, never a ref, path, patch or Git arguments.
use super::*;
use crate::worktree::{git, integration_branch};
use anyhow::ensure;
use git2::{Delta, FileMode, Repository, RepositoryState};
use serde::Serialize;
use std::path::Path;

mod publication;
mod preview;

const LIMIT: usize = 1500000;

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct FileChange {
    path: String,
    status: &'static str,
    before: Option<String>,
    after: Option<String>,
    bytes: u64,
    patch: Option<String>,
    binary: bool,
    insertions: usize,
    deletions: usize,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Offer {
    #[serde(skip)]
    acceptance: verification::Accepted,
    #[serde(skip)]
    local_notes: Option<String>,
    id: String,
    title: String,
    branch: String,
    base: String,
    head: String,
    source: String,
    checked: i64,
    #[serde(skip)]
    proof_record: String,
    #[serde(skip)]
    pin_record: String,
    tasks: usize,
    qa: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    checks: Option<Vec<super::merge_checks::Check>>,
    files: Vec<FileChange>,
}

fn encode(plan: &Offer) -> Result<String> {
    let body = serde_json::to_string(plan)?;
    ensure!(body.len() <= LIMIT, "Review a large change on the desktop");
    Ok(body)
}

fn branch_head(repo: &Repository, idea: &str) -> Result<String> {
    Ok(repo
        .find_reference(&format!("refs/heads/{}", integration_branch(idea)))?
        .peel_to_commit()?
        .id()
        .to_string())
}

fn clean(root: &Path, repo: &Repository, base: git2::Oid, head: git2::Oid) -> Result<Option<String>> {
    ensure!(
        repo.state() == RepositoryState::Clean && !repo.is_bare() && !repo.is_worktree(),
        "Finish the current Git operation on the desktop"
    );
    gitops::merge_hooks::check(root)?;
    evidence::phone_notes::snapshot(root, base, head)
}

// Mirror the relay's conservative assignment filter. Withhold values even
// when a source identifier looks like a credential. Never change Git content.
fn preview_text(text: &str) -> std::borrow::Cow<'_, str> {
    static FILTER: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    FILTER.get_or_init(|| regex::Regex::new(r#"(?i)\b(?:secret|token|credentials?|authorization|private[-_ ]key|signature)["']?\s*[:=]\s*["']?[a-z0-9._~-]{8}[^\r\n]*"#).unwrap())
        .replace_all(text, "[private assignment hidden]")
}

fn changes(
    root: &Path,
    repo: &Repository,
    base: git2::Oid,
    head: git2::Oid,
) -> Result<(Vec<FileChange>, Vec<String>)> {
    let old = repo.find_commit(base)?.tree()?;
    let new = repo.find_commit(head)?.tree()?;
    let mut options = git2::DiffOptions::new();
    options.max_size(2 * 1024 * 1024).context_lines(3);
    let diff = repo.diff_tree_to_tree(Some(&old), Some(&new), Some(&mut options))?;
    ensure!(
        (1..=600).contains(&diff.deltas().len()),
        "No changes or too many files"
    );
    let mut files = Vec::new();
    let mut budget = LIMIT;
    let mut notices = Vec::new();
    let mut masked = 0;
    let mut paths = std::collections::HashSet::new();
    for (i, d) in diff.deltas().enumerate() {
        let status = match d.status() {
            Delta::Added => "added",
            Delta::Deleted => "deleted",
            Delta::Modified => "modified",
            _ => bail!("Resolve special changes on the desktop"),
        };
        let file = if d.status() == Delta::Deleted {
            d.old_file()
        } else {
            d.new_file()
        };
        let path = file
            .path()
            .and_then(Path::to_str)
            .context("Invalid Git path")?;
        let note = crate::roles::ALL_ROLES
            .into_iter()
            .find(|r| path == format!(".gamedev-agent/{}/MEMORY.md", r.dir()));
        ensure!(
            path.len() <= 500
                && !path.contains('\\')
                && !path.chars().any(char::is_control)
                && (note.is_some()
                    || path
                        .split('/')
                        .all(|p| !p.is_empty() && !p.starts_with('.')))
                && paths.insert(path.to_lowercase()),
            "Unsafe paths"
        );
        for side in [d.old_file(), d.new_file()] {
            ensure!(
                matches!(side.mode(), FileMode::Unreadable | FileMode::Blob),
                "Review links, executable files and submodules on the desktop"
            );
        }
        if d.status() == Delta::Added {
            ensure!(
                matches!(std::fs::symlink_metadata(root.join(path)),Err(e) if e.kind()==std::io::ErrorKind::NotFound),
                "An untracked or ignored file is in the way"
            );
        }
        for dir in root
            .join(path)
            .ancestors()
            .skip(1)
            .take_while(|p| *p != root)
        {
            if let Ok(meta) = std::fs::symlink_metadata(dir) {
                ensure!(
                    meta.is_dir() && !meta.is_symlink(),
                    "Cannot merge through a link"
                )
            }
        }
        let before = (!d.old_file().id().is_zero()).then(|| d.old_file().id().to_string());
        let after = (!d.new_file().id().is_zero()).then(|| d.new_file().id().to_string());
        let bytes = repo.odb()?.read_header(file.id())?.0 as u64;
        if let Some(role) = note {
            // Only additive, regular, UTF-8 notes in a known role directory.
            // The exact blobs are bound to the same approval as the public diff.
            ensure!(
                status != "deleted" && bytes <= 1024 * 1024,
                "Restricted role notes"
            );
            let blob = repo.find_blob(file.id())?;
            ensure!(
                !blob.is_binary() && std::str::from_utf8(blob.content()).is_ok(),
                "Restricted role notes"
            );
            let patch = git2::Patch::from_diff(&diff, i)?.context("Restricted role notes")?;
            let (_, plus, minus) = patch.line_stats()?;
            ensure!(
                plus > 0 && minus == 0 && plus <= 500,
                "Restricted role notes"
            );
            notices.push(format!(
                "Private desktop notes · {} · +{plus} lines · blob {}",
                role.dir(),
                file.id()
            ));
            continue;
        }
        preview::path(path)?;
        let (patch, insertions, deletions, binary) = match git2::Patch::from_diff(&diff, i)? {
            Some(mut patch) if !patch.delta().flags().is_binary() => {
                let (_, plus, minus) = patch.line_stats()?;
                let bytes = patch.to_buf()?;
                ensure!(bytes.len() <= budget, "Review large changes on the desktop");
                budget -= bytes.len();
                (
                    Some({
                        let raw = std::str::from_utf8(&bytes)?;
                        let safe = preview::render(raw, preview::prose(path))?;
                        if safe != raw {
                            masked += 1;
                        }
                        safe
                    }),
                    plus,
                    minus,
                    false,
                )
            }
            _ => (None, 0, 0, true),
        };
        files.push(FileChange {
            path: path.to_owned(),
            status,
            before,
            after,
            bytes,
            patch,
            binary,
            insertions,
            deletions,
        });
    }
    ensure!(!files.is_empty(), "No public project changes");
    if masked > 0 {
        notices.push(format!(
            "Private assignments or local paths hidden in {masked} file(s). Approval includes the full changes."
        ));
    }
    Ok((files, notices))
}

impl Studio {
    // A save point or integration can advance during a review. Refresh only
    // on the same branch and only when both histories are preserved.
    // Never call the task scheduler, auto-merge or publish a PR from recovery.
    pub(super) async fn refresh_integrations(self: &Arc<Self>) {
        if let Err(e)=self.recheck_changed_rules().await {
            self.log(Level::Warn,"revalidation",format!("{e:#}"));
        }
        let ids=self.db.with(|c|{
            let mut q=c.prepare("SELECT i.id FROM ideas i WHERE i.gate='approved'
                AND EXISTS(SELECT 1 FROM meta WHERE key IN ('merge-done:'||i.id,'merge-recheck:'||i.id))
                AND i.source IS NOT 'producer-repair'
                AND NOT EXISTS(SELECT 1 FROM meta WHERE key='repair-draft-link:'||i.id)
                AND NOT EXISTS(SELECT 1 FROM meta WHERE key IN ('main-merge:'||i.id,'main-merge-undone:'||i.id,'merge-blocked:'||i.id,'mags-cancelled:'||i.id,'mags-deleted:'||i.id,'discarded:'||i.id))
                ORDER BY i.seq DESC LIMIT 40")?;
            let ids=q.query_map([],|r|r.get::<_,String>(0))?.collect::<rusqlite::Result<Vec<_>>>()?;
            Ok(ids)
        }).unwrap_or_default();
        for id in ids {
            if self
                .shutting_down
                .load(std::sync::atomic::Ordering::Acquire)
            {
                return;
            }
            if self.advanced_integration(&id).unwrap_or(false) {
                if let Err(err) = self.clone().check_finished_merge(&id).await {
                    self.log(
                        Level::Warn,
                        "merge",
                        format!("Updated integration for {id} requires review: {err}"),
                    );
                    if self.cfg.read().autopilot.auto_resolve_conflicts
                        && self
                            .db
                            .meta_get(&format!("merge-blocked:{id}"))
                            .ok()
                            .flatten()
                            .is_some()
                        && self.reserve_execution(&id)
                    {
                        let _slot=self.executing_reservation(&id);
                        self.clone().resolve_new_block(&id).await;
                    }
                }
            }
        }
    }
    pub(super) fn advanced_integration(&self, id: &str) -> Result<bool> {
        if self.db.manually_paused(id, None)? {
            return Ok(false);
        }
        let checked = self.db.meta_get(&format!("merge-done:{id}"))?;
        let interrupted = checked.is_none();
        let old = if let Some(checked) = checked {
            self.db
                .meta_get(&format!("phone-merge-pin:{id}"))?
                .context("No pin")?
                .strip_prefix(&format!("{checked}:"))
                .context("No matching pin")?
                .to_owned()
        } else {
            self.db
                .meta_get(&format!("merge-recheck:{id}"))?
                .context("No interrupted check")?
        };
        let (branch, base, old_head): (String, String, String) = serde_json::from_str(&old)?;
        let (current, target, head): (String, String, String) =
            serde_json::from_str(&self.phone_pin(id)?)?;
        if current != branch
            || (target == base && head == old_head && !interrupted && self.verified(id).is_ok())
            || branch.starts_with("studio/")
        {
            return Ok(false);
        }
        let root = self.worktrees.ensure_integration(id)?.path;
        let repo = Repository::open(&root)?;
        let h = head.parse()?;
        Ok(repo.is_worktree()
            && repo.state() == RepositoryState::Clean
            && repo.head()?.shorthand()? == integration_branch(id)
            && (head == old_head || repo.graph_descendant_of(h, old_head.parse()?)?)
            && (target == base || repo.graph_descendant_of(target.parse()?, base.parse()?)?)
            && head != target
            && !repo.graph_descendant_of(target.parse()?, h)?
            && git(
                &root,
                &["status", "--porcelain=v1", "--untracked-files=all"],
            )?
            .is_empty())
    }

    pub(super) fn phone_pin(&self, idea: &str) -> Result<String> {
        let repo = Repository::open(&self.paths.root)?;
        Self::phone_pin_in(&repo, idea)
    }

    fn phone_pin_in(repo: &Repository, idea: &str) -> Result<String> {
        let branch = repo.head()?;
        ensure!(branch.is_branch(), "Detached HEAD");
        let base = branch.peel_to_commit()?.id().to_string();
        Ok(serde_json::to_string(&(
            branch.shorthand().context("Invalid branch")?,
            base,
            branch_head(repo, idea)?,
        ))?)
    }

    fn merge_offer(&self, idea: &str) -> Result<Offer> {
        self.require_upstream_merges(idea)?;
        let proof_record = self.db.meta_get(&format!("verified-v1:{idea}"))?.context("Recheck this workflow")?;
        let (proof, acceptance)=self.verified_with_receipts(idea)?;
        let target = self.checked_merge_target(idea)?;
        ensure!(self.db.meta_get(&format!("verified-v1:{idea}"))?.as_ref() == Some(&proof_record),
            "The workflow was rechecked while preparing this offer");
        ensure!(
            !idea.is_empty()
                && idea.len() <= 128
                && idea
                    .bytes()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_')),
            "Invalid workflow"
        );
        let row = self.db.idea(idea)?.context("Unknown workflow")?;
        let checked = self
            .db
            .meta_get(&format!("merge-done:{idea}"))?
            .context("Checks still running")?;
        ensure!(
            self.db
                .meta_get(&format!("merge-blocked:{idea}"))?
                .is_none()
                && !self.db.manually_paused(idea, None)?
                && self
                    .db
                    .meta_get(&format!("mags-cancelled:{idea}"))?
                    .is_none()
                && self.db.meta_get(&format!("mags-deleted:{idea}"))?.is_none(),
            "Workflow blocked or paused"
        );
        let pin = self.phone_pin(idea)?;
        ensure!(
            self.db.meta_get(&format!("phone-merge-pin:{idea}"))?
                == Some(format!("{checked}:{pin}")),
            "Branches changed since the checks"
        );
        ensure!(
            row.gate == GateState::Approved
                && self.db.meta_get(&main_merge_key(idea))?.is_none()
                && self
                    .db
                    .meta_get(&format!("main-merge-undone:{idea}"))?
                    .is_none()
                && self.db.meta_get(&format!("discarded:{idea}"))?.is_none(),
            "Inactive workflow"
        );
        // Owner override is local only. A phone must never act as a team reviewer.
        if self.team_settings().enabled && !self.is_quick_edit(idea) {
            ensure!(
                self.team_feature_pr(idea)
                    .is_some_and(|r| r.approved() && r.override_ms.is_none()),
                "Team approval required"
            );
        }
        let tasks = self.db.tasks(idea)?;
        ensure!(
            !tasks.is_empty() && tasks.iter().all(|(n, _, _)| n.status == TaskStatus::Done),
            "Open or failed tasks"
        );
        ensure!(
            !self.db.review_items(None)?.iter().any(|r| r.idea_id == idea
                && matches!(r.status, ReviewStatus::Pending | ReviewStatus::SentBack)),
            "Resolve pending reviews first"
        );
        let mut qa: Vec<String> = tasks
            .iter()
            .filter(|(n, _, _)| n.role == Role::QaTelemetry)
            .map(|(n, _, s)| {
                s.clone()
                    .filter(|v| !v.trim().is_empty())
                    .unwrap_or_else(|| n.title.clone())
            })
            .collect();
        let (branch, base, head): (String, String, String) = serde_json::from_str(&pin)?;
        ensure!(proof.checked.to_string()==checked && proof.head==head
            && proof.inputs.base==base && proof.inputs.branch==branch,
            "Branches changed since the checks");
        ensure!(
            !branch.starts_with("studio/") && branch.len() <= 180,
            "Use the game branch"
        );
        let root = &self.paths.root;
        let repo = Repository::open(root)?;
        let (b, h) = (git2::Oid::from_str(&base)?, git2::Oid::from_str(&head)?);
        ensure!(
            repo.graph_descendant_of(h, b)?,
            "Resolve diverged branches on the desktop"
        );
        let local_notes = clean(root, &repo, b, h)?;
        let (files, mut notices) = changes(root, &repo, b, h)?;
        if let Some(pin) = &local_notes {
            notices.push(format!("Keep extra desktop journal entries unstaged · {pin}"));
        }
        let mut masked_qa = false;
        for summary in &mut qa {
            let safe = preview::render(summary, true)?;
            masked_qa |= safe != *summary;
            *summary = safe;
        }
        if masked_qa {
            notices.push("Local paths or private assignments hidden in QA text.".to_owned());
        }
        if !notices.is_empty() {
            let mut notice = notices.join("\n");
            if let Some(first) = qa.first_mut() {
                notice.push_str("\n\n");
                notice.push_str(first);
                *first = notice;
            } else {
                qa.push(notice);
            }
        }
        let title = row.blueprint.map(|b| b.title).unwrap_or(row.title);
        ensure!(
            !title.trim().is_empty() && title.len() <= 400 && !title.chars().any(char::is_control),
            "Invalid title"
        );
        ensure!(head == target.head && branch == target.branch && base == target.base && checked == target.checked_ms.to_string(),
            "The merge changed during review");
        preview::label(&title)?;
        preview::label(&branch)?;
        Ok(Offer {
            acceptance,
            local_notes,
            proof_record,
            pin_record: format!("{checked}:{pin}"),
            id: idea.to_owned(),
            title,
            branch,
            base,
            head,
            source: integration_branch(idea),
            checks: self.checks_for_offer(idea, &checked, &pin),
            checked: checked.parse()?,
            tasks: tasks.len(),
            qa,
            files,
        })
    }

    // Expose stable codes only. Git errors can contain absolute paths or private text.
    pub(super) fn merge_restriction(&self, idea: &str) -> Option<&'static str> {
        let err = self.merge_offer(idea).and_then(|p| encode(&p)).err()?;
        Some(match err.to_string().as_str() {
            "Resolve diverged branches on the desktop" => "diverged",
            "Branches changed since the checks" => "changed",
            "Staged changes" => "staged",
            e if e.starts_with("Overlapping local edits") => "overlap",
            "An untracked or ignored file is in the way" => "untracked",
            "Team approval required" => "team",
            "Resolve pending reviews first" => "reviews",
            gitops::merge_hooks::REQUIRED => "hooks",
            "Finish the current Git operation on the desktop" => "operation",
            "Review large changes on the desktop"
            | "Review a large change on the desktop"
            | "No changes or too many files" => "size",
            "Workflow blocked or paused" => "paused",
            _ => "restricted",
        })
    }

    pub fn phone_merges(&self) -> Value {
        let mut local = 0;
        let mut items = Vec::new();
        let mut remaining = 2200000;
        // Keep unavailable reviews in the desktop count, but don't let them
        // consume the limited Git/diff budget. This is only a scheduling hint.
        // merge_offer rechecks the live inputs and all approval requirements.
        let ideas = self.db.with(|c| {
            let mut q = c.prepare(
                "SELECT i.id, m.value, p.value,
                    (p.value IS NOT NULL
                     AND NOT EXISTS (SELECT 1 FROM meta WHERE key IN
                        ('merge-blocked:'||i.id,'mags-pause:'||i.id,'mags-cancelled:'||i.id,'mags-deleted:'||i.id))
                     AND EXISTS (SELECT 1 FROM tasks WHERE idea_id=i.id)
                     AND NOT EXISTS (SELECT 1 FROM tasks WHERE idea_id=i.id AND status!='done')
                     AND NOT EXISTS (SELECT 1 FROM review_items WHERE idea_id=i.id AND status IN ('pending','sent-back'))
                    ) AS candidate
                 FROM ideas i JOIN meta m ON m.key='merge-done:'||i.id
                 LEFT JOIN meta p ON p.key='phone-merge-pin:'||i.id
                 WHERE i.gate='approved' AND i.source IS NOT 'producer-repair'
                   AND NOT EXISTS (SELECT 1 FROM meta WHERE key='repair-draft-link:'||i.id)
                   AND NOT EXISTS (SELECT 1 FROM meta WHERE key IN
                       ('main-merge:'||i.id,'discarded:'||i.id,'main-merge-undone:'||i.id))
                 ORDER BY candidate DESC, i.seq DESC LIMIT 1000",
            )?;
            let rows = q.query_map([], |r| Ok((
                r.get::<_, String>(0)?, r.get::<_, String>(1)?,
                r.get::<_, Option<String>>(2)?, r.get::<_, bool>(3)?,
            )))?;
            rows.collect::<rusqlite::Result<Vec<_>>>()
        }).unwrap_or_default();
        let mut attempts = 0;
        let repo = ideas.first().and_then(|_| Repository::open(&self.paths.root).ok());
        for (id, checked, saved, candidate) in ideas {
            if candidate && attempts < 16 && items.len() < 6 && repo.as_ref().is_some_and(|repo| {
                Self::phone_pin_in(repo, &id).is_ok_and(|pin| saved == Some(format!("{checked}:{pin}")))
            }) {
                attempts += 1;
                if let Ok(body) = self.merge_offer(&id).and_then(|plan| encode(&plan)) {
                    let size = body.len();
                    if size <= remaining {
                        remaining -= size;
                        items.push(json!({"id":id,"body":body}));
                        continue;
                    }
                }
            }
            local += 1;
        }
        json!({"items":items,"local":local})
    }
}

impl Studio {
    pub(super) fn approve_phone_merge(
        &self,
        idea: &str,
        expected: &str,
        ticket: &str,
    ) -> Result<()> {
        if self.db.meta_get(ticket)?.is_some() {
            return Ok(());
        }
        let _write=self.checked_project_write()?;
        if self.db.meta_get(ticket)?.is_some() { return Ok(()); }
        let plan = match self.merge_offer(idea) {
            Ok(plan)
                if encode(&plan).is_ok_and(|v| crate::phone_assets::digest(&v) == expected) =>
            {
                plan
            }
            _ => {
                self.db.meta_set(ticket, "stale")?;
                return Ok(());
            }
        };
        self.team_merge_check(idea)?;
        let Some(intent)=self.prepare_phone_merge(&plan,expected,ticket)? else{return Ok(())};
        let published=match self.apply_phone_publication(&intent) {
            Ok(applied)=>applied,
            Err(error)=>{
                // An interrupted ref commit may have taken effect. Reconcile
                // under the same project lock before reporting a failure.
                self.reconcile_phone_locked().context("Inspect the interrupted phone merge. Local edits were preserved.")?;
                if self.db.meta_get(ticket)?.as_deref()!=Some("started") {return Err(error);}
                true
            }
        };
        if published {
            let title=plan.title;
            let commit=intent.commit;
            self.docs_on_merge(idea,&title,&commit);
            self.toast(
                "Merged from Companion",
                &format!("{title} — use Undo merge on this desktop to revert it."),
            );
            let message = format!("merged into your branch ({})", &commit[..8]);
            self.log(Level::Info, "git", format!("{idea}: {message}"));
            self.emit(StudioEvent::MainMerge {
                idea: idea.into(),
                ok: true,
                message,
                commit: Some(commit),
                undone: false,
            });
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dag::TaskNode;
    use crate::worktree::{commit_all, tests::init_repo};
    use std::fs;
    const REMOVED: &str = "Assets/_Project/Scripts/Removed.cs";
    const SCRIPT: &str = "Assets/_Project/Scripts/A.cs";
    const EXTRA: &str = "Assets/_Project/Scripts/Orchard.cs";
    const JOURNAL: &str = ".gamedev-agent/qa-telemetry/MEMORY.md";
    const JOURNAL_BASE: &str = "## Findings\n- initially committed\n";
    const JOURNAL_INCOMING: &str = "- incoming private journal\n";
    const REVIEW_DOC: &str = "Docs/Execution.md";
    const REVIEW_BODY: &str = "Checkout: /Users/fixture/Private Files/record\nVerified the orchard round.\n";

    async fn fixture() -> (tempfile::TempDir, Arc<Studio>, String) {
        fixture_with_qa(false).await
    }

    async fn interrupted(at: &'static str) -> Result<(tempfile::TempDir, crate::db::publication::Intent)> {
        let (dir, s, id) = fixture_variant(false,at=="deletion").await;
        let at=if at=="deletion" {"checkout"} else {at};
        let plan = s.merge_offer(&id)?;
        let expected = crate::phone_assets::digest(&encode(&plan)?);
        let ticket = "mags-desktop-run:interrupted";
        {
            let _guard=s.write_guard("project")?;
            let p=s.prepare_phone_merge(&plan, &expected, ticket)?.context("not staged")?;
            if at!="intent" {
                publication::STOP.set(Some(at));
                let result=s.apply_phone_publication(&p);
                publication::STOP.set(None);
                assert_eq!(result.unwrap_err().to_string(),format!("interrupted after {at}"));
            }
        }
        let pending = s.db.phone_publication()?.context("journal lost across rollback")?;
        assert!(s.db.meta_get(ticket)?.is_none());
        assert!(s.main_merge_commit(&id).is_none());
        s.shutdown().await;
        drop(s);
        Ok((dir,pending))
    }

    async fn reopen(root: &Path) -> Result<Arc<Studio>> {
        let (tx, _) = crate::events::channel();
        let mut config=StudioConfig::default();
        config.harness.notifications=false;
        Studio::open(root,config,tx).await
    }

    #[tokio::test]
    async fn publication_before_ref_recovers_checkout_without_reusing_approval() -> Result<()> {
        for boundary in ["intent","checkout"] {
            let (dir,p)=interrupted(boundary).await?;
            let root=dir.path();
            assert_eq!(git(root,&["rev-parse","HEAD"])?.trim(),p.base);
            assert_eq!(root.join(EXTRA).exists(),boundary=="checkout");
            let ignored=fs::read_to_string(root.join(".gitignore"))?+"# unrelated user edit\n";
            fs::write(root.join(".gitignore"),&ignored)?;
            let s=reopen(root).await?;
            assert!(s.db.phone_publication()?.is_none());
            assert_eq!(s.db.meta_get(&p.ticket)?.as_deref(),Some("stale"));
            assert!(s.main_merge_commit(&p.idea).is_none());
            assert_eq!(git(root,&["rev-parse","HEAD"])?.trim(),p.base);
            assert_eq!(fs::read_to_string(root.join(SCRIPT))?,"class A {}\n");
            assert_eq!(fs::read_to_string(root.join(".gitignore"))?,ignored);
            assert!(!root.join(EXTRA).exists());
            assert!(git(root,&["diff","--cached","--name-only"])?.is_empty());
            s.approve_phone_merge(&p.idea,&p.offer,&p.ticket)?;
            assert!(s.main_merge_commit(&p.idea).is_none());
            assert_eq!(s.db.tasks(&p.idea)?[0].0.status,TaskStatus::Done);
            assert!(crate::models::auto_merge_blocked(&s.db,&p.idea));
            assert!(s.apply_to_main(&p.idea,true).unwrap_err().to_string().contains("Review and approve"));
            let fresh=crate::phone_assets::digest(&encode(&s.merge_offer(&p.idea)?)?);
            s.approve_phone_merge(&p.idea,&fresh,"mags-desktop-run:reviewed-again")?;
            assert_eq!(s.db.meta_get("mags-desktop-run:reviewed-again")?.as_deref(),Some("started"));
            assert_eq!(s.db.meta_get(&p.ticket)?.as_deref(),Some("stale"));
            s.shutdown().await;
        }
        Ok(())
    }

    #[tokio::test]
    async fn publication_after_ref_repairs_only_the_receipt_and_ticket() -> Result<()> {
        let (dir,p)=interrupted("ref").await?;
        let root=dir.path();
        assert_eq!(git(root,&["rev-parse","HEAD"])?.trim(),p.commit);
        fs::write(root.join(SCRIPT),"user changes after the approved merge")?;
        git(root,&["add",SCRIPT])?;
        let staged=git(root,&["diff","--cached"])?;
        let s=reopen(root).await?;
        assert!(s.db.phone_publication()?.is_none());
        s.db.fail_phone_publication(&p.ticket)?;
        assert_eq!(s.main_merge_commit(&p.idea).as_deref(),Some(p.commit.as_str()));
        assert_eq!(s.db.meta_get(&p.ticket)?.as_deref(),Some("started"));
        s.recover_phone_publication()?;
        s.approve_phone_merge(&p.idea,&p.offer,&p.ticket)?;
        assert_eq!(git(root,&["rev-parse","HEAD"])?.trim(),p.commit);
        assert_eq!(git(root,&["diff","--cached"])?,staged);
        assert_eq!(fs::read_to_string(root.join(SCRIPT))?,"user changes after the approved merge");
        s.shutdown().await;
        Ok(())
    }

    #[tokio::test]
    async fn publication_preserves_intervening_edits_and_requires_review_on_ambiguous_state() -> Result<()> {
        let (dir,p)=interrupted("checkout").await?;
        let root=dir.path();
        fs::write(root.join(EXTRA),"user edited the added file")?;
        let staged=git(root,&["diff","--cached"])?;
        let s=reopen(root).await?;
        assert!(s.db.phone_publication()?.is_some());
        s.db.fail_phone_publication(&p.ticket)?;
        assert!(s.db.meta_get(&p.ticket)?.is_none());
        assert!(s.recover_phone_publication().is_err());
        assert!(s.save_point(Some("must not include a pending merge")).is_err());
        assert!(s.merge_to_main(&p.idea).is_err());
        assert_eq!(git(root,&["diff","--cached"])?,staged);
        assert_eq!(fs::read_to_string(root.join(EXTRA))?,"user edited the added file");
        assert_eq!(git(root,&["rev-parse","HEAD"])?.trim(),p.base);
        git(root,&["add",EXTRA])?;
        let edited=git(root,&["diff","--cached"])?;
        assert!(s.recover_phone_publication().is_err());
        assert_eq!(git(root,&["diff","--cached"])?,edited);
        assert_eq!(s.db.tasks(&p.idea)?[0].0.status,TaskStatus::Done);
        s.shutdown().await;
        Ok(())
    }

    #[tokio::test]
    async fn publication_protects_late_ignored_files_on_desktop_and_phone_approval() -> Result<()> {
        use crate::engine::evidence::BEFORE_INSTALL;
        for phone in [false,true] {
            let (dir,s,id)=fixture().await;
            let root=dir.path();
            let plan=s.merge_offer(&id)?;
            let hash=crate::phone_assets::digest(&encode(&plan)?);
            fs::write(root.join(".git/info/exclude"),format!("/{EXTRA}\n"))?;
            BEFORE_INSTALL.set(Some(|root|fs::write(root.join(EXTRA),"new local ignored bytes").unwrap()));
            if phone {
                assert!(s.approve_phone_merge(&id,&hash,"mags-desktop-run:late-file").is_err());
            } else {
                assert!(s.merge_to_main(&id).is_err());
            }
            assert!(BEFORE_INSTALL.take().is_none());
            assert_eq!(git(root,&["check-ignore","--no-index",EXTRA])?.trim(),EXTRA);
            assert_eq!(fs::read_to_string(root.join(EXTRA))?,"new local ignored bytes");
            assert_eq!(fs::read_to_string(root.join(SCRIPT))?,"class A {}\n");
            assert_eq!(git(root,&["rev-parse","HEAD"])?.trim(),plan.base);
            assert!(git(root,&["diff","--cached","--name-only"])?.is_empty());
            assert!(s.main_merge_commit(&id).is_none());
            s.shutdown().await;
        }
        Ok(())
    }

    #[tokio::test]
    async fn publication_rollback_refuses_an_ignored_file_created_after_the_final_preflight() -> Result<()> {
        use crate::engine::evidence::BEFORE_INSTALL;
        let (dir,p)=interrupted("deletion").await?;
        let root=dir.path();
        let staged=git(root,&["diff","--cached"])?;
        fs::write(root.join(".git/info/exclude"),format!("/{REMOVED}\n"))?;
        BEFORE_INSTALL.set(Some(|root|fs::write(root.join(REMOVED),"ignored file arrived during recovery").unwrap()));
        let s=reopen(root).await?;
        assert!(BEFORE_INSTALL.take().is_none());
        assert!(s.db.phone_publication()?.is_some());
        assert!(s.db.meta_get(&p.ticket)?.is_none());
        assert_eq!(git(root,&["rev-parse","HEAD"])?.trim(),p.base);
        assert_eq!(git(root,&["diff","--cached"])?,staged);
        assert_eq!(fs::read_to_string(root.join(REMOVED))?,"ignored file arrived during recovery");
        assert_eq!(fs::read_to_string(root.join(EXTRA))?,"class Orchard {}\n");
        s.shutdown().await;
        Ok(())
    }

    #[tokio::test]
    async fn publication_does_not_overwrite_an_ignored_replacement_for_a_deleted_file() -> Result<()> {
        let (dir,p)=interrupted("deletion").await?;
        let root=dir.path();
        assert!(!root.join(REMOVED).exists());
        fs::write(root.join(".git/info/exclude"),format!("/{REMOVED}\n"))?;
        fs::write(root.join(REMOVED),"local ignored work")?;
        assert_eq!(git(root,&["check-ignore","--no-index",REMOVED])?.trim(),REMOVED);
        let staged=git(root,&["diff","--cached"])?;
        let s=reopen(root).await?;
        assert!(s.recover_phone_publication().is_err());
        assert_eq!(git(root,&["diff","--cached"])?,staged);
        assert_eq!(fs::read_to_string(root.join(REMOVED))?,"local ignored work");
        assert_eq!(git(root,&["rev-parse","HEAD"])?.trim(),p.base);
        s.shutdown().await;
        Ok(())
    }

    #[tokio::test]
    async fn publication_preserves_staged_files_when_the_branch_moved_away_and_back() -> Result<()> {
        let (dir,p)=interrupted("checkout").await?;
        let root=dir.path();
        let name=format!("refs/heads/{}",p.branch);
        git(root,&["update-ref",&name,&p.commit,&p.base])?;
        git(root,&["update-ref",&name,&p.base,&p.commit])?;
        let staged=git(root,&["diff","--cached"])?;
        let s=reopen(root).await?;
        assert!(s.db.phone_publication()?.is_some());
        assert!(s.recover_phone_publication().is_err());
        assert_eq!(git(root,&["diff","--cached"])?,staged);
        assert_eq!(git(root,&["rev-parse","HEAD"])?.trim(),p.base);
        assert!(root.join(EXTRA).exists());
        s.shutdown().await;
        Ok(())
    }

    #[tokio::test]
    async fn publication_final_transaction_rejects_late_changes_and_cold_replay() -> Result<()> {
        let (dir, s, id) = fixture().await;
        let peer = rusqlite::Connection::open(s.db.path())?;
        // A separate writer wins *after* the last offer and team review.
        // Neither the check timestamp nor verified-v1 changes in this race.
        for (n, key) in [
            format!("plan-v1:{id}"),
            format!("plan-copy-v2:{id}"),
            format!("inputs-v1:{id}:review"),
            format!("output-v1:{id}:review"),
            format!("team-pr:{id}"),
            format!("cross-input-v1:{id}/review"),
            String::new(),
        ].into_iter().enumerate() {
            let plan = s.merge_offer(&id)?;
            let expected = crate::phone_assets::digest(&encode(&plan)?);
            let ticket = format!("mags-desktop-run:late-change-{n}");
            let mut p = s.prepare_phone_merge(&plan, &expected, &ticket)?.unwrap();
            assert_eq!(encode(&s.merge_offer(&id)?)?, encode(&plan)?);
            s.team_merge_check(&id)?;
            if key.is_empty() {
                p = s.db.phone_publication()?.unwrap();
                assert!(p.live.is_none());
            } else {
                peer.execute("INSERT INTO meta(key,value) VALUES(?1,'changed')", [&key])?;
            }
            assert!(!s.db.finish_phone_publication(&p, false, || {
                panic!("stale evidence must be rejected before touching Git")
            })?);
            assert_eq!(s.db.meta_get(&ticket)?.as_deref(), Some("stale"));
            assert!(s.db.phone_publication()?.is_none());
            assert!(s.main_merge_commit(&id).is_none());
            assert_eq!(git(dir.path(), &["rev-parse", "HEAD"])?.trim(), plan.base);
            assert!(!dir.path().join(EXTRA).exists());
            if !key.is_empty() {
                peer.execute("DELETE FROM meta WHERE key=?1", [&key])?;
            }
        }
        assert_eq!(s.db.tasks(&id)?[0].0.status, TaskStatus::Done);
        s.shutdown().await;
        Ok(())
    }

    #[tokio::test]
    async fn publication_ignores_unrelated_receipts_while_retaining_the_checked_offer() -> Result<()> {
        let (dir, s, id) = fixture().await;
        let plan = s.merge_offer(&id)?;
        let expected = crate::phone_assets::digest(&encode(&plan)?);
        let p = s.prepare_phone_merge(&plan, &expected, "mags-desktop-run:parallel")?.unwrap();
        s.db.meta_set(&format!("output-v1:{id}-other:review"), "unrelated")?;
        assert!(s.apply_phone_publication(&p)?);
        assert_eq!(git(dir.path(), &["rev-parse", "HEAD"])?.trim(), p.commit);
        assert_eq!(s.db.meta_get(&p.ticket)?.as_deref(), Some("started"));
        s.shutdown().await;
        Ok(())
    }

    #[tokio::test]
    async fn publication_rejects_replaced_evidence_symbolic_destinations_and_changed_branch() -> Result<()> {
        let (dir,s,id)=fixture().await;
        let root=dir.path();
        let plan=s.merge_offer(&id)?;
        let hash=crate::phone_assets::digest(&encode(&plan)?);
        let p=s.prepare_phone_merge(&plan,&hash,"mags-desktop-run:guard")?.unwrap();
        s.db.meta_set(&format!("verified-v1:{id}"),"{}")?;
        assert!(s.apply_phone_publication(&p).is_err());
        assert_eq!(git(root,&["rev-parse","HEAD"])?.trim(),plan.base);
        git(root,&["branch","other",&plan.base])?;
        git(root,&["symbolic-ref","HEAD","refs/heads/other"])?;
        assert!(s.recover_phone_publication().is_err());
        git(root,&["symbolic-ref","refs/heads/main","refs/heads/other"])?;
        assert!(s.recover_phone_publication().is_err());
        assert!(s.db.meta_get(&p.ticket)?.is_none());
        assert!(s.main_merge_commit(&id).is_none());
        assert_eq!(git(root,&["rev-parse","HEAD"])?.trim(),plan.base);
        assert!(!root.join(EXTRA).exists());
        s.shutdown().await;
        Ok(())
    }

    async fn fixture_with_qa(signed: bool) -> (tempfile::TempDir, Arc<Studio>, String) {
        fixture_variant(signed,false).await
    }

    async fn fixture_variant(signed: bool, deletion: bool) -> (tempfile::TempDir, Arc<Studio>, String) {
        fixture_with_review(signed, deletion, false).await
    }

    async fn fixture_with_review(
        signed: bool,
        deletion: bool,
        journal: bool,
    ) -> (tempfile::TempDir, Arc<Studio>, String) {
        let dir = init_repo();
        if deletion { fs::write(dir.path().join(REMOVED),"class Removed {}").unwrap(); }
        if journal {
            let path = dir.path().join(JOURNAL);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, JOURNAL_BASE).unwrap();
        }
        fs::write(
            dir.path().join(".gitignore"),
            "/worktrees/\n/.gamedev-studio/\n/Library/\n/_Staging/\n",
        )
        .unwrap();
        let mut config=StudioConfig::default();
        config.harness.notifications=false;
        if signed {
            fs::create_dir_all(dir.path().join("ProjectSettings")).unwrap();
            fs::write(dir.path().join("ProjectSettings/ProjectVersion.txt"),"m_EditorVersion: 6000.0.0f1").unwrap();
            fs::write(dir.path().join(format!("{SCRIPT}.meta")),"guid: 77b15aa6f0504e78be5905dc868af666\n").unwrap();
            config.unity.version="fixture-runner".into();
            config.autopilot.enabled=true;
            config.autopilot.auto_merge_to_main=false;
            config.autopilot.stop_on_failure=false;
        }
        commit_all(dir.path(), "ignore local state").unwrap();
        let (tx, _rx) = crate::events::channel();
        let studio = Studio::open(dir.path(), config, tx)
            .await
            .unwrap();
        let id = studio
            .db
            .create_idea(
                "Collect ten pears",
                "A ten-pear round",
                "Full-Feature",
                None,
            )
            .unwrap();
        if signed {
            let mut bp=crate::blueprint::quick_edit_blueprint("Collect ten pears");
            bp.tasks[0].id="review".into();
            bp.tasks[0].role=Role::QaTelemetry;
            bp.tasks[0].contract.checks=vec!["console".into(),"owner-review".into()];
            bp.activated_agents=vec![Role::QaTelemetry];
            studio.db.set_blueprint(&id,&bp).unwrap();
        }
        studio.db.set_gate(&id, GateState::Approved).unwrap();
        let task = TaskNode {
            id: "review".into(),
            title: "Verified ten pears".into(),
            detail: String::new(),
            deps: vec![],
            consumes_assets: vec![],
            attempts: 1,
            status: TaskStatus::Done,
            role: Role::QaTelemetry,
        };
        studio.db.save_tasks(&id, &[task], None).unwrap();
        studio.worktrees.ensure(Role::QaTelemetry,&id).unwrap();
        let wt = studio.worktrees.ensure_integration(&id).unwrap();
        if deletion { fs::remove_file(wt.path.join(REMOVED)).unwrap(); }
        if journal {
            fs::write(wt.path.join(JOURNAL), format!("{JOURNAL_BASE}{JOURNAL_INCOMING}")).unwrap();
            fs::create_dir_all(wt.path.join("Docs")).unwrap();
            fs::write(wt.path.join(REVIEW_DOC), REVIEW_BODY).unwrap();
        }
        fs::write(
            wt.path.join(SCRIPT),
            "class A { public const int Goal = 10; }\n",
        )
        .unwrap();
        if !signed {
            fs::write(wt.path.join(EXTRA), "class Orchard {}\n").unwrap();
        }
        commit_all(&wt.path, "ten pears").unwrap();
        studio.clone().merge_queue(&id,false).await;
        // The offer can display a legacy report without any diagnostic rows,
        // but application still needs independent native verification.
        studio.db.meta_delete(&format!("merge-evidence:{id}")).unwrap();
        (dir, studio, id)
    }

    #[tokio::test]
    async fn approval_keeps_local_journal_through_checkout_recovery() -> Result<()> {
        let (dir, studio, id) = fixture_with_review(false, false, true).await;
        let root = dir.path();
        let journal = root.join(JOURNAL);
        let base = git(root, &["rev-parse", "HEAD"])?;
        let notes = format!("{JOURNAL_BASE}- local note one\n");
        fs::write(&journal, &notes)?;

        let review = encode(&studio.merge_offer(&id)?)?;
        assert!(review.contains("[local path hidden]"));
        assert!(review.contains("Verified the orchard round."));
        for private in ["/Users/fixture", JOURNAL, "local note one", "incoming private journal"] {
            assert!(!review.contains(private), "Private text in merge review");
        }
        let notes = notes + "- local note two\n";
        fs::write(&journal, &notes)?;
        let stale = "mags-desktop-run:old-notes";
        studio.approve_phone_merge(&id, &crate::phone_assets::digest(&review), stale)?;
        assert_eq!(studio.db.meta_get(stale)?.as_deref(), Some("stale"));
        assert_eq!(git(root, &["rev-parse", "HEAD"])?, base);

        let plan = studio.merge_offer(&id)?;
        let digest = crate::phone_assets::digest(&encode(&plan)?);
        let interrupted = "mags-desktop-run:journal-interrupted";
        {
            let _guard = studio.write_guard("project")?;
            let intent = studio.prepare_phone_merge(&plan, &digest, interrupted)?
                .context("Journal publication was not prepared")?;
            publication::STOP.set(Some("checkout"));
            let result = studio.apply_phone_publication(&intent);
            publication::STOP.set(None);
            assert_eq!(result.unwrap_err().to_string(), "interrupted after checkout");
        }
        studio.shutdown().await;
        drop(studio);

        let studio = reopen(root).await?;
        assert!(studio.db.phone_publication()?.is_none());
        assert_eq!(studio.db.meta_get(interrupted)?.as_deref(), Some("stale"));
        assert_eq!(git(root, &["rev-parse", "HEAD"])?, base);
        assert!(git(root, &["diff", "--cached", "--name-only"])?.is_empty());
        let preserved = format!("{notes}{JOURNAL_INCOMING}");
        assert_eq!(fs::read_to_string(&journal)?, preserved);
        let fresh = crate::phone_assets::digest(&encode(&studio.merge_offer(&id)?)?);
        studio.approve_phone_merge(&id, &fresh, "mags-desktop-run:journal-reviewed")?;
        assert!(studio.main_merge_commit(&id).is_some());
        let committed = git(root, &["show", &format!("HEAD:{JOURNAL}")])?;
        assert_eq!(committed.trim_end(), format!("{JOURNAL_BASE}{JOURNAL_INCOMING}").trim_end());
        assert_eq!(fs::read_to_string(journal)?, preserved);
        assert_eq!(fs::read_to_string(root.join(REVIEW_DOC))?, REVIEW_BODY);
        studio.shutdown().await;
        Ok(())
    }


    #[tokio::test]
    async fn delayed_signed_qa_resumes_the_exact_candidate_without_replaying_work() -> Result<()> {
        use ring::{rand::SystemRandom,signature::{Ed25519KeyPair, KeyPair}};
        use serde_json::{json,Value};
        let data=tempfile::tempdir()?;
        // Test-local trust. Never write to the actual machine's QA keys.
        verification::TEST_QA_DATA.with(|d| d.replace(Some(data.path().to_path_buf())));
        let (dir,s,id)=fixture_with_qa(true).await;
        let wait=format!("qa-wait-v1:{id}");
        let pending:Value=serde_json::from_str(&s.db.meta_get(&wait)?.with_context(||format!(
            "Expected an offline QA wait, got {:?}",s.db.meta_get(&format!("merge-blocked:{id}"))))?)?;
        let head=pending["head"].as_str().unwrap();
        let run=pending["runs"][0]["archive"].as_str().unwrap();
        let archive=s.paths.studio_dir().join("verification").join(head);
        let folder=archive.join(run).join("acceptance");
        let challenge=fs::read_dir(&folder)?.next().unwrap()?.path();
        let key=crate::phone_assets::digest(&fs::read_to_string(&challenge)?);
        let base=git(dir.path(),&["rev-parse","HEAD"])?;
        let tasks=s.db.tasks(&id)?;
        assert!(!s.resume_signed_qa(&id)?);
        assert!(s.merge_offer(&id).is_err());
        let pair=Ed25519KeyPair::from_pkcs8(
            Ed25519KeyPair::generate_pkcs8(&SystemRandom::new()).unwrap().as_ref()).unwrap();
        let hex=|bytes:&[u8]|bytes.iter().map(|b|format!("{b:02x}")).collect::<String>();
        let pk=hex(pair.public_key().as_ref());
        let body=serde_json::to_vec(&json!({"role":"console","challenge":key,"instance":"vm1",
            "session":"session","outcome":"passed","assertions":25,"failures":0,"skipped":0,"inconclusive":0}))?;
        let seal=pair.sign(&[b"MAGS-QA-v1\0".as_slice(),&body].concat());
        fs::write(folder.join(format!("{key}.console.evidence.json")),&body)?;
        fs::write(folder.join(format!("{key}.console.signature.json")),
            serde_json::to_vec(&json!({"publicKey":pk,"signature":hex(seal.as_ref())}))?)?;
        assert!(!s.resume_signed_qa(&id)?);
        fs::create_dir(data.path().join("qa"))?;
        let trust=data.path().join("qa/trust-v1.json");
        fs::write(&trust,serde_json::to_vec(&json!({"console":[pk]}))?)?;
        let pause=format!("mags-pause:{id}");
        s.db.meta_set(&pause,"1")?;
        assert!(!s.resume_signed_qa(&id)?);
        s.db.meta_delete(&pause)?;
        s.cfg.write().autopilot.auto_merge_to_main=true;
        assert!(!s.resume_signed_qa(&id)?,"A changed policy must invalidate the waiting proof");
        s.cfg.write().autopilot.auto_merge_to_main=false;
        s.service_integrations().await?;
        let proof=s.verified(&id)?;
        assert_eq!(proof.head,head);
        assert_eq!(serde_json::to_value(&proof.runs)?,pending["runs"]);
        assert_eq!(fs::read_dir(archive)?.count(),1);
        assert_eq!(s.db.tasks(&id)?[0].0.attempts,tasks[0].0.attempts);
        assert!(s.db.meta_get(&wait)?.is_none());
        assert!(!s.resume_signed_qa(&id)?);
        assert!(!s.qa_allows_automatic_merge(&id));
        let offer=s.merge_offer(&id)?;
        let expected=crate::phone_assets::digest(&encode(&offer)?);
        let log=folder.parent().unwrap().join("Compile.log");
        let original=fs::read(&log)?;
        fs::write(&log,"a different compile")?;
        assert!(offer.acceptance.recheck(dir.path()).is_err());
        fs::write(&log,original)?;
        offer.acceptance.recheck(dir.path())?;
        fs::write(&trust,b"{}")?;
        assert!(offer.acceptance.recheck(dir.path()).is_err());
        s.approve_phone_merge(&id,&expected,"qa-revoked")?;
        assert_eq!(git(dir.path(),&["rev-parse","HEAD"])?,base);
        assert_eq!(s.db.meta_get("qa-revoked")?.as_deref(),Some("stale"));
        s.shutdown().await;
        verification::TEST_QA_DATA.with(|d| d.replace(None));
        Ok(())
    }

    #[tokio::test]
    async fn integration_poll_finishes_once_after_transient_holds_clear() {
        let (dir,s,id)=fixture().await;
        let root=dir.path();
        let original=git(root,&["rev-parse","HEAD"]).unwrap();
        s.cfg.write().autopilot.enabled=true;
        s.cfg.write().autopilot.auto_merge_to_main=false;
        assert!(!s.finish_ready().unwrap());
        s.cfg.write().autopilot.auto_merge_to_main=true;
        // Consent and the binary form part of a candidate's proof. A changed
        // policy requires a new verification before it may be applied.
        assert!(!s.finish_ready().unwrap());
        s.refresh_integrations().await;
        s.verified(&id).unwrap();
        for marker in ["mags-pause","merge-recheck","merge-repair","merge-blocked","main-merge-undone"] {
            let key=format!("{marker}:{id}");
            s.db.meta_set(&key,"1").unwrap();
            assert!(!s.finish_ready().unwrap(),"{marker}");
            s.db.meta_delete(&key).unwrap();
        }
        let quick=format!("quick-edit:{id}");
        s.db.meta_set(&quick,"1").unwrap();
        assert!(!s.finish_ready().unwrap());
        s.db.meta_delete(&quick).unwrap();
        let file=root.join(SCRIPT);
        let saved=fs::read(&file).unwrap();
        fs::write(&file,"local uncommitted changes").unwrap();
        assert!(!s.finish_ready().unwrap());
        assert_eq!(git(root,&["rev-parse","HEAD"]).unwrap(),original);
        assert_eq!(fs::read_to_string(&file).unwrap(),"local uncommitted changes");
        fs::write(&file,saved).unwrap();
        assert!(s.finish_ready().unwrap());
        assert!(s.main_merge_commit(&id).is_some());
        assert!(!s.finish_ready().unwrap());
        s.shutdown().await;
    }

    #[cfg(target_os = "macos")]
    #[tokio::test]
    async fn mac_rechecks_blocked_v5_compile_only_once() {
        let (_dir,s,id)=fixture().await;
        s.cfg.write().autopilot.enabled=true;
        let blocked=format!("merge-blocked:{id}");
        let version=format!("unity-verifier:{id}");
        s.db.meta_delete(&format!("merge-done:{id}")).unwrap();
        let failure="merge-gate violations: Required executable checks: Compile failed (exit status: 1). See Compile.runner.log";
        s.db.meta_set(&blocked, failure).unwrap();
        s.db.meta_set(&version,"unity-verified-v5").unwrap();
        s.recheck_legacy_verification().await.unwrap();
        assert!(s.db.meta_get(&blocked).unwrap().is_none());
        assert!(s.db.meta_get(&format!("merge-done:{id}")).unwrap().is_some());
        assert!(s.main_merge_commit(&id).is_none());
        s.db.meta_delete(&format!("merge-done:{id}")).unwrap();
        s.db.meta_set(&blocked, failure).unwrap();
        s.db.meta_set(&version,super::super::verification::POLICY).unwrap();
        s.recheck_legacy_verification().await.unwrap();
        assert_eq!(s.db.meta_get(&blocked).unwrap().as_deref(),Some(failure));
        s.shutdown().await;
    }

    #[tokio::test]
    async fn updated_verifier_rechecks_only_the_matching_post_repair_diagnostic() {
        let (_dir, s, id) = fixture().await;
        s.cfg.write().autopilot.enabled = true;
        let blocked = format!("merge-blocked:{id}");
        let repair = format!("merge-repair:{id}");
        let policy = format!("unity-verifier:{id}");
        let failure = "merged 4 branch(es) into studio/example/candidate; merge-gate violations: Required executable checks: Compile failed (exit status: 1). See Compile.runner.log";
        s.db.meta_delete(&format!("merge-done:{id}")).unwrap();
        s.db.meta_set(&blocked, failure).unwrap();
        s.db.meta_set(&policy, "unity-verified-v4").unwrap();
        let mut seed = serde_json::to_value(s.repair_view(&id).unwrap()).unwrap();
        seed["stage"] = "remaining".into();
        seed["at"] = 123.into();
        assert_eq!(seed["reason"], "rules");
        for (field, value) in [
            ("backup", serde_json::json!("saved")),
            ("choices", serde_json::json!(["task"])),
            ("sideSelection", serde_json::json!(true)),
            ("snapshot", serde_json::json!("reviewed")),
            ("binding", serde_json::json!("older-attempt")),
            ("validation", serde_json::json!(["manual hold"])),
            ("futureDecision", serde_json::json!("keep")),
        ] {
            let mut edited = seed.clone();
            edited[field] = value;
            s.db.meta_set(&repair, &edited.to_string()).unwrap();
            s.recheck_legacy_verification().await.unwrap();
            assert_eq!(s.db.meta_get(&repair).unwrap(), Some(edited.to_string()), "{field}");
            assert_eq!(s.db.meta_get(&blocked).unwrap().as_deref(), Some(failure));
        }
        s.db.meta_set(&repair, &seed.to_string()).unwrap();
        s.db.meta_set(&policy, super::super::verification::POLICY).unwrap();
        s.recheck_legacy_verification().await.unwrap();
        assert_eq!(s.db.meta_get(&repair).unwrap(), Some(seed.to_string()));
        s.db.meta_set(&policy, "unity-verified-v4").unwrap();
        s.recheck_legacy_verification().await.unwrap();
        assert!(s.db.meta_get(&repair).unwrap().is_none());
        assert!(s.db.meta_get(&blocked).unwrap().is_none());
        assert!(s.verified(&id).is_ok());
        assert!(s.main_merge_commit(&id).is_none());
        s.shutdown().await;
    }

    #[tokio::test]
    async fn updated_verifier_rechecks_only_empty_inspection_and_keeps_user_choices() {
        let (_dir,s,id)=fixture().await;
        s.cfg.write().autopilot.enabled=true;
        let blocked=format!("merge-blocked:{id}");
        let repair=format!("merge-repair:{id}");
        s.db.meta_delete(&format!("merge-done:{id}")).unwrap();
        s.db.meta_set(&blocked, "merge-gate violations: Required executable checks: Missing or changed EditMode log. Recheck the merge.").unwrap();
        s.db.meta_set(&format!("unity-verifier:{id}"),"unity-verified-v4").unwrap();
        let mut v=serde_json::json!({"id":id,"stage":"inspected","reason":"rules","role":"","files":[],
            "binding":"previous","snapshot":"saved","backup":null,"at":123,"agent":"","qa":false,
            "advice":[],"choices":["task"],"task":"","draft":null,"composer":true});
        s.db.meta_set(&repair,&v.to_string()).unwrap();
        s.recheck_legacy_verification().await.unwrap();
        assert_eq!(s.db.meta_get(&repair).unwrap(),Some(v.to_string()));
        assert!(s.db.meta_get(&blocked).unwrap().is_some());
        v["choices"]=serde_json::json!([]);
        s.db.meta_set(&repair,&v.to_string()).unwrap();
        s.recheck_legacy_verification().await.unwrap();
        assert!(s.db.meta_get(&blocked).unwrap().is_none());
        assert!(s.db.meta_get(&repair).unwrap().is_none());
        assert!(s.verified(&id).is_ok());
    }

    #[tokio::test]
    async fn updated_verifier_rechecks_legacy_blocks_without_replaying_tasks_or_applying() {
        let (dir,s,id)=fixture().await;
        let base=git(dir.path(),&["rev-parse","HEAD"]).unwrap();
        let before=s.db.tasks(&id).unwrap();
        let blocked=format!("merge-blocked:{id}");
        let marker=format!("unity-verifier:{id}");
        s.db.meta_delete(&format!("merge-done:{id}")).unwrap();
        s.db.meta_set(&blocked,"merged 2 branch(es) into candidate; merge-gate violations: Required executable checks: EditMode failed (exit status: 2).").unwrap();
        s.cfg.write().autopilot.enabled=false;
        s.recheck_legacy_verification().await.unwrap();
        assert!(s.db.meta_get(&blocked).unwrap().is_some());
        s.cfg.write().autopilot.enabled=true;
        let pause=format!("mags-pause:{id}");
        s.db.meta_set(&pause,"1").unwrap();
        s.recheck_legacy_verification().await.unwrap();
        assert!(s.db.meta_get(&blocked).unwrap().is_some());
        s.db.meta_delete(&pause).unwrap();
        s.db.meta_set(&marker,super::super::verification::POLICY).unwrap();
        s.recheck_legacy_verification().await.unwrap();
        assert!(s.db.meta_get(&blocked).unwrap().is_some());
        // A previous verifier lost its log after a successful repair. Only
        // terminal repair history may coexist with a fresh executable check.
        s.db.meta_set(&marker,"unity-verified-v4").unwrap();
        let repair=format!("merge-repair:{id}");
        for held in ["invalid", "{}", r#"{"stage":"working"}"#, r#"{"stage":"review"}"#] {
            s.db.meta_set(&repair,held).unwrap();
            s.recheck_legacy_verification().await.unwrap();
            assert!(s.db.meta_get(&blocked).unwrap().is_some());
        }
        s.db.meta_set(&repair,r#"{"stage":"passed"}"#).unwrap();
        s.recheck_legacy_verification().await.unwrap();
        assert!(s.db.meta_get(&blocked).unwrap().is_none());
        assert!(s.verified(&id).is_ok());
        assert_eq!(git(dir.path(),&["rev-parse","HEAD"]).unwrap(),base);
        let after=s.db.tasks(&id).unwrap();
        assert_eq!(after[0].0.status,TaskStatus::Done);
        assert_eq!(before[0].0.attempts,after[0].0.attempts);
        assert_eq!(before[0].2,after[0].2);
        s.shutdown().await;
    }

    #[tokio::test]
    async fn deferred_editor_checks_resume_only_for_the_pinned_workflow() -> Result<()> {
        let (dir,s,id)=fixture().await;
        s.cfg.write().autopilot.enabled=true;
        let destination=git(dir.path(),&["rev-parse","HEAD"])?;
        let before=s.db.tasks(&id)?;
        let blocked=format!("merge-blocked:{id}");
        let pending=format!("unity-editor-wait:{id}");
        let policy=format!("unity-verifier:{id}");
        s.db.meta_delete(&format!("merge-done:{id}"))?;
        s.db.meta_set(&blocked,"merge-gate violations: Required executable checks: Waiting for a compatible Unity Editor.")?;
        s.db.meta_set(&policy,super::super::verification::POLICY)?;
        let wait=|pin:String| serde_json::json!({
            "base":destination,"head":destination,"workflow_pin":pin
        }).to_string();
        s.cfg.write().unity.allow_batch=false;
        s.db.meta_set(&pending,&wait(s.phone_pin(&id)?))?;
        s.recheck_legacy_verification().await?;
        assert!(s.db.meta_get(&blocked)?.is_some());
        assert!(s.db.meta_get(&pending)?.is_some());

        // A newly configured verifier cannot resume if the saved workflow inputs changed.
        s.cfg.write().unity.allow_batch=true;
        s.cfg.write().unity.version="fixture-runner".into();
        s.db.meta_set(&pending,&wait("another workflow pin".into()))?;
        s.recheck_legacy_verification().await?;
        assert!(s.db.meta_get(&blocked)?.is_some());
        assert!(s.db.meta_get(&pending)?.is_none());

        // A current, explicitly parked wait is eligible despite the current policy marker.
        s.db.meta_set(&pending,&wait(s.phone_pin(&id)?))?;
        s.recheck_legacy_verification().await?;
        assert!(s.db.meta_get(&blocked)?.is_none());
        assert!(s.db.meta_get(&pending)?.is_none());
        assert_eq!(git(dir.path(),&["rev-parse","HEAD"])?,destination);
        assert_eq!(s.db.tasks(&id)?[0].0.attempts,before[0].0.attempts);
        s.shutdown().await;
        Ok(())
    }

    #[tokio::test]
    async fn completed_qa_hold_revokes_an_offer_and_survives_rechecking() {
        let (_dir, s, id) = fixture().await;
        let before = s.verified(&id).unwrap();
        let tasks = s.db.tasks(&id).unwrap();
        s.db.set_task_summary(&id, "review", "**Result — FAIL. Hold integration.**\n705 checks passed.").unwrap();
        assert!(!s.qa_allows_automatic_merge(&id));
        assert!(s.merge_offer(&id).is_err());
        let error = s.clone().check_finished_merge(&id).await.unwrap_err();
        assert!(error.to_string().contains("QA held integration"), "{error:#}");
        assert!(s.repair_view(&id).unwrap().qa);
        assert!(s.verified(&id).is_err());
        assert!(s.db.meta_get(&format!("merge-done:{id}")).unwrap().is_none());
        assert_eq!(s.companion_merge_checks()[0]["state"], "blocked");
        let after = s.db.tasks(&id).unwrap();
        assert_eq!(after[0].0.status, TaskStatus::Done);
        assert_eq!(after[0].0.attempts, tasks[0].0.attempts);
        // Replacing the verdict alone does not restore the previous approval.
        s.db.set_task_summary(&id, "review", "Result: PASS").unwrap();
        assert!(s.verified(&id).is_err());
        assert_eq!(s.phone_pin(&id).unwrap(), serde_json::to_string(&(
            before.inputs.branch, before.inputs.base, before.head
        )).unwrap());
    }

    #[tokio::test]
    async fn reviewed_desktop_and_phone_require_the_same_live_upstream_merge() {
        let (_dir, s, idea) = fixture().await;
        let producer = s.db.create_idea("Harvest", "Dependency", "Full-Feature", None).unwrap();
        let target = s.checked_merge_target(&idea).unwrap();
        let inputs = json!([[producer, "orchard", target.base]]);
        s.db.meta_set(&format!("blueprint-inputs:{idea}"), &inputs.to_string()).unwrap();
        assert!(s.checked_merge_target(&idea).is_err());
        assert!(s.merge_offer(&idea).is_err());
        assert!(s.merge_reviewed_target(&idea, &target).is_err());
        s.db.meta_set(&main_merge_key(&producer), &json!({"commit": target.base}).to_string()).unwrap();
        // Adding a dependency invalidates the checked policy even if both commits
        // still match. A refreshed offer must require fresh candidate evidence.
        assert!(s.merge_offer(&idea).is_err());
        assert!(s.merge_reviewed_target(&idea, &target).is_err());
        s.clone().check_finished_merge(&idea).await.unwrap();
        let target = s.checked_merge_target(&idea).unwrap();
        assert!(s.merge_offer(&idea).is_ok());
        s.db.meta_set(&format!("main-merge-undone:{producer}"), "yes").unwrap();
        assert!(s.merge_offer(&idea).is_err());
        assert!(s.merge_reviewed_target(&idea, &target).is_err());
        assert!(s.main_merge_commit(&idea).is_none());
        assert_eq!(git(&s.paths.root, &["rev-parse", "HEAD"]).unwrap().trim(), target.base);
        s.shutdown().await;
    }

    #[tokio::test]
    async fn quick_discard_checks_every_worktree_and_the_displayed_revision_first() {
        let (_dir, s, idea) = fixture().await;
        let target = s.checked_merge_target(&idea).unwrap();
        let discard = || s.discard_reviewed_quick(&idea, &target.base, &target.head);
        assert!(discard().is_err(), "a feature is not a Quick Edit");
        s.db.meta_set(&format!("quick-edit:{idea}"), "1").unwrap();
        let wt = s.worktrees.ensure_integration(&idea).unwrap().path;
        let role = s.worktrees.ensure(Role::UnitySystems, &idea).unwrap().path;
        let candidate = s.worktrees.candidate(&idea).unwrap();
        let task = s.worktrees.ensure_task(Role::QaTelemetry, &idea, "review").unwrap();
        s.db.meta_set(&format!("task-tree:{idea}:review"), &task.name).unwrap();
        let note = task.path.join("Uncommitted.txt");
        fs::write(&note, "local task edit").unwrap();
        assert!(discard().is_err());
        assert!(candidate.path.exists() && wt.exists() && role.exists());
        fs::remove_file(note).unwrap();
        let local = role.join("Local.cs");
        fs::write(&local, "class Local {}").unwrap();
        assert!(discard().is_err());
        assert!(wt.join(SCRIPT).is_file() && local.is_file());
        git(&role, &["add", "Local.cs"]).unwrap();
        assert!(discard().is_err());
        commit_all(&role, "Separate work").unwrap();
        assert!(discard().unwrap_err().to_string().contains("outside this review"));
        assert!(wt.join(SCRIPT).is_file() && local.is_file());
        git(&wt, &["merge", "--ff-only", &worktree::role_branch(&idea, Role::UnitySystems)]).unwrap();
        assert!(discard().is_err(), "the candidate has advanced");
        let revised = git(&wt, &["rev-parse","HEAD"]).unwrap();
        assert!(s.discard_reviewed_quick(&idea, &target.head, revised.trim()).is_err());
        s.discard_reviewed_quick(&idea, &target.base, revised.trim()).unwrap();
        assert!(!wt.exists() && !role.exists() && !candidate.path.exists() && !task.path.exists());
        for branch in [&candidate.branch, &task.branch, &worktree::integration_branch(&idea),
                       &worktree::role_branch(&idea, Role::UnitySystems)] {
            assert!(git(&s.paths.root, &["rev-parse", "--verify", &format!("refs/heads/{branch}")]).is_err());
        }
        assert_eq!(git(&s.paths.root, &["rev-parse","HEAD"]).unwrap().trim(), target.base);
        assert!(discard().is_err());
        s.shutdown().await;
    }

    #[tokio::test]
    async fn quick_discard_protects_private_candidate_hidden_edits_and_worktree_locks() {
        let (_dir, s, idea) = fixture().await;
        let shown = s.checked_merge_target(&idea).unwrap();
        s.db.meta_set(&format!("quick-edit:{idea}"), "1").unwrap();
        let candidate = s.worktrees.candidate(&idea).unwrap();
        let integration = s.worktrees.ensure_integration(&idea).unwrap();
        let role = s.worktrees.ensure(Role::QaTelemetry, &idea).unwrap();
        let root = &s.paths.root;
        let refuse = || {
            assert!(s.discard_reviewed_quick(&idea, &shown.base, &shown.head).is_err());
            assert!(s.discard(&idea).is_err(), "generic discard must use the same guard");
            assert!(integration.path.join(SCRIPT).exists() && role.path.exists() && candidate.path.exists());
            assert!(s.db.meta_get(&format!("discarded:{idea}")).unwrap().is_none());
            assert_eq!(git(root, &["rev-parse", "HEAD"]).unwrap().trim(), shown.base);
        };
        let note = candidate.path.join("Draft.cs");
        fs::write(&note, "private note").unwrap();
        refuse();
        git(&candidate.path, &["add", "Draft.cs"]).unwrap();
        refuse();
        git(&candidate.path, &["rm", "--cached", "-q", "Draft.cs"]).unwrap();
        fs::remove_file(&note).unwrap();
        let staging = candidate.path.join("_Staging");
        fs::create_dir_all(&staging).unwrap();
        fs::write(staging.join("art.psd"), b"unsaved").unwrap();
        refuse();
        assert_eq!(fs::read(staging.join("art.psd")).unwrap(), b"unsaved");
        fs::remove_file(staging.join("art.psd")).unwrap();
        git(&candidate.path, &["update-index", "--assume-unchanged", SCRIPT]).unwrap();
        let local = candidate.path.join(SCRIPT);
        let original = fs::read(&local).unwrap();
        fs::write(&local, "hidden").unwrap();
        refuse();
        assert_eq!(fs::read(&local).unwrap(), b"hidden");
        fs::write(local, original).unwrap();
        git(&candidate.path, &["update-index", "--no-assume-unchanged", SCRIPT]).unwrap();
        let path = candidate.path.to_str().unwrap();
        git(root, &["worktree", "lock", path]).unwrap();
        refuse();
        git(root, &["worktree", "unlock", path]).unwrap();
        git(&candidate.path, &["checkout", "-q", "--detach"]).unwrap();
        refuse();
        git(&candidate.path, &["checkout", "-q", &candidate.branch]).unwrap();
        let busy = s.write_guard(&format!("queue-{idea}")).unwrap();
        refuse();
        drop(busy);
        fs::write(&note, "independent work").unwrap();
        commit_all(&candidate.path, "private work after review").unwrap();
        refuse();
        assert_eq!(fs::read_to_string(&note).unwrap(), "independent work");
        s.shutdown().await;
    }

    #[tokio::test]
    async fn quick_discard_requires_the_displayed_private_revert_and_preserves_unrelated_work() {
        let (_dir, s, idea) = fixture().await;
        let shown = s.checked_merge_target(&idea).unwrap();
        s.db.meta_set(&format!("quick-edit:{idea}"), "1").unwrap();
        let (revised, _) = s.review_revert_checked_file(&idea, EXTRA, &shown).unwrap();
        let candidate = s.worktrees.candidate(&idea).unwrap();
        let integration = s.worktrees.ensure_integration(&idea).unwrap();
        let other = s.worktrees.ensure(Role::QaTelemetry, "unrelated-idea").unwrap();
        fs::write(other.path.join("mine.txt"), b"another worker").unwrap();
        let unsaved = s.paths.root.join(SCRIPT);
        fs::write(&unsaved, "project edit").unwrap();
        assert!(s.discard_reviewed_quick(&idea, &shown.base, &shown.head).is_err());
        assert!(s.discard(&idea).is_err(), "an unpublished revert needs explicit review");
        assert!(integration.path.join(EXTRA).exists() && !candidate.path.join(EXTRA).exists());
        let refreshed = s.review_diff(&idea).unwrap();
        assert_eq!(refreshed.head, revised);
        s.discard_reviewed_quick(&idea, &refreshed.base, &refreshed.head).unwrap();
        assert!(!candidate.path.exists() && !integration.path.exists());
        assert_eq!(fs::read_to_string(unsaved).unwrap(), "project edit");
        assert_eq!(fs::read(other.path.join("mine.txt")).unwrap(), b"another worker");
        assert_eq!(git(&s.paths.root, &["rev-parse", "HEAD"]).unwrap().trim(), shown.base);
        s.shutdown().await;
    }

    #[tokio::test]
    async fn desktop_review_rejects_moved_source_target_and_replaced_gate() {
        let (dir, s, id) = fixture().await;
        let target = s.checked_merge_target(&id).unwrap();
        assert_eq!(s.review_diff(&id).unwrap().head, target.head);
        assert!(target.checks.is_empty());
        let mut invented = target.clone();
        invented.checks.push(CheckedRun {
            stage: "Compile".into(),
            result: "Passed".into(),
            log_sha256: "b".repeat(64),
            editor_sha256: "c".repeat(64),
            results_sha256: None,
        });
        assert!(s.merge_reviewed_target(&id, &invented).is_err());
        assert_eq!(s.checked_merge_target(&id).unwrap(), target);
        let wt = s.worktrees.ensure_integration(&id).unwrap();
        fs::write(wt.path.join(EXTRA), "class ChangedAfterReview {}").unwrap();
        commit_all(&wt.path, "changed after review").unwrap();
        assert!(s.merge_to_main(&id).is_err());
        assert!(s.merge_reviewed_target(&id, &target).is_err());
        assert!(!dir.path().join(EXTRA).exists());
        let new_check = target.checked_ms + 1;
        let pin = s.phone_pin(&id).unwrap();
        s.db.meta_set(&format!("phone-merge-pin:{id}"), &format!("{new_check}:{pin}")).unwrap();
        s.db.meta_set(&format!("merge-done:{id}"), &new_check.to_string()).unwrap();
        // A timestamp and pin alone cannot certify an unrecognized change.
        assert!(s.checked_merge_target(&id).is_err());
        assert!(s.merge_offer(&id).is_err());
        assert!(s.merge_to_main(&id).is_err());
        assert!(s.clone().check_finished_merge(&id).await.is_err());
        assert!(!dir.path().join(EXTRA).exists());
        s.shutdown().await;
    }

    #[tokio::test]
    async fn desktop_review_rejects_a_changed_project_branch() {
        let (dir, s, id) = fixture().await;
        let current = s.checked_merge_target(&id).unwrap();
        fs::write(dir.path().join("Another.txt"), "human edit").unwrap();
        commit_all(dir.path(), "move target").unwrap();
        assert!(s.merge_reviewed_target(&id, &current).is_err());
        assert!(!dir.path().join(EXTRA).exists());
        s.shutdown().await;
    }

    #[tokio::test]
    async fn changed_proof_or_pin_never_advances_a_phone_merge_after_offer_validation() -> Result<()> {
        let (dir, s, id) = fixture().await;
        let offer = s.merge_offer(&id)?;
        let body = encode(&offer)?;
        assert!(!body.contains("proofRecord") && !body.contains("pinRecord"));
        for (i, key) in ["verified-v1", "phone-merge-pin"].iter().enumerate() {
            let record = format!("{key}:{id}");
            let before = s.db.meta_get(&record)?.unwrap();
            let ticket = format!("test:changed-proof:{i}");
            s.db.meta_set(&record, "replaced")?;
            let apply = || s.db.commit_phone_merge(
                &id, &offer.title, offer.checked, &ticket, &offer.proof_record, &offer.pin_record,
                || panic!("A stale decision must not touch Git"),
            );
            assert!(apply()?.is_none());
            assert_eq!(s.db.meta_get(&ticket)?.as_deref(), Some("stale"));
            s.db.meta_set(&record, &before)?;
            assert!(apply()?.is_none(), "A retry must respect the original denial");
            assert_eq!(git(dir.path(), &["rev-parse", "HEAD"])?.trim(), offer.base);
        }
        assert!(s.main_merge_commit(&id).is_none());
        s.shutdown().await;
        Ok(())
    }

    #[tokio::test]
    async fn hooks_installed_after_review_block_desktop_and_phone_before_publication() -> Result<()> {
        let (dir, s, id) = fixture().await;
        let root = dir.path();
        let shown = s.checked_merge_target(&id)?;
        let body = encode(&s.merge_offer(&id)?)?;
        let digest = crate::phone_assets::digest(&body);
        let hooks = root.join("Library/local merge checks");
        fs::create_dir_all(&hooks)?;
        git(root, &["config", "core.hooksPath", "Library/local merge checks"])?;
        for name in ["pre-merge-commit", "prepare-commit-msg", "commit-msg", "reference-transaction"] {
            let hook = hooks.join(name);
            fs::write(&hook, "#!/bin/sh\necho unexpected > Library/hook-ran\nexit 1\n")?;
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                fs::set_permissions(&hook, fs::Permissions::from_mode(0o755))?;
            }
            assert_eq!(s.merge_restriction(&id), Some("hooks"));
            let ticket = format!("test:hook:{name}");
            s.approve_phone_merge(&id, &digest, &ticket)?;
            assert_eq!(s.db.meta_get(&ticket)?.as_deref(), Some("stale"));
            let err = s.merge_reviewed_target(&id, &shown).unwrap_err();
            assert_eq!(err.to_string(), gitops::merge_hooks::REQUIRED);
            assert_eq!(git(root, &["rev-parse", "HEAD"])?.trim(), shown.base);
            assert!(!root.join(EXTRA).exists() && !root.join("Library/hook-ran").exists());
            assert!(s.main_merge_commit(&id).is_none());
            fs::remove_file(hook)?;
        }
        s.merge_reviewed_target(&id, &shown)?;
        assert!(root.join(EXTRA).is_file());
        s.shutdown().await;
        Ok(())
    }

    #[tokio::test]
    async fn desktop_rechecks_restrictions_and_staged_edits_before_merging() {
        let (dir, s, id) = fixture().await;
        let root = dir.path();
        let shown = s.checked_merge_target(&id).unwrap();
        for key in ["mags-cancelled", "merge-blocked", "mags-deleted"] {
            let flag = format!("{key}:{id}");
            s.db.meta_set(&flag, "1").unwrap();
            assert!(s.merge_reviewed_target(&id, &shown).is_err());
            s.db.meta_delete(&flag).unwrap();
        }
        let ignore = root.join(".gitignore");
        let change = fs::read_to_string(&ignore).unwrap() + "# unsaved local choice\n";
        fs::write(&ignore, &change).unwrap();
        git(root, &["add", ".gitignore"]).unwrap();
        assert!(s.merge_reviewed_target(&id, &shown).is_err());
        assert_eq!(git(root, &["show", ":.gitignore"]).unwrap(), change);
        assert!(!root.join(EXTRA).exists());
        git(root, &["restore", "--staged", ".gitignore"]).unwrap();
        s.merge_reviewed_target(&id, &shown).unwrap();
        assert_eq!(fs::read_to_string(ignore).unwrap(), change);
        assert!(!git(root, &["show", "HEAD:.gitignore"]).unwrap().contains("unsaved local choice"));
        let repo = Repository::open(root).unwrap();
        let sha = s.main_merge_commit(&id).unwrap().parse().unwrap();
        let merge = repo.find_commit(sha).unwrap();
        assert_eq!(merge.parent_id(0).unwrap().to_string(), shown.base);
        assert_eq!(merge.parent_id(1).unwrap().to_string(), shown.head);
        s.shutdown().await;
    }

    #[tokio::test]
    async fn review_waits_for_the_one_running_check_and_reads_the_exact_candidate() {
        let (dir, studio, id) = fixture().await;
        let old = studio.checked_merge_target(&id).unwrap();
        fs::write(dir.path().join("separate.txt"), "independent edit").unwrap();
        commit_all(dir.path(), "advance merge target").unwrap();
        let base = git(dir.path(), &["rev-parse", "HEAD"]).unwrap();
        assert!(studio.checked_merge_target(&id).is_err());
        assert!(studio.executing.lock().insert(id.clone()));
        let running = studio.executing_reservation(&id);
        let (review, checked) = tokio::join!(
            studio.clone().check_finished_merge_from_review(&id),
            async {
                let busy = studio.clone().check_finished_merge(&id).await.unwrap_err();
                assert_eq!(busy.to_string(), "Workflow already executing");
                drop(running);
                studio.clone().check_finished_merge(&id).await.unwrap();
                studio.checked_merge_target(&id).unwrap()
            }
        );
        review.unwrap();
        assert_eq!(checked.base, base.trim());
        assert_ne!(checked.head, old.head);
        assert!(studio.checked_merge_target(&id).unwrap() == checked);
        assert!(studio.main_merge_commit(&id).is_none());
        studio.shutdown().await;
    }

    #[tokio::test]
    async fn review_waiting_for_checks_surfaces_a_block_and_never_retries_it() {
        let (_dir, studio, id) = fixture().await;
        let blocked = format!("merge-blocked:{id}");
        let receipt = format!("merge-done:{id}");
        assert!(studio.executing.lock().insert(id.clone()));
        let running = studio.executing_reservation(&id);
        let (review, ()) = tokio::join!(
            studio.clone().check_finished_merge_from_review(&id),
            async {
                studio.db.meta_delete(&receipt).unwrap();
                studio.db.meta_set(&blocked, "Candidate failed verification").unwrap();
                drop(running);
            }
        );
        assert_eq!(review.unwrap_err().to_string(), "Candidate failed verification");
        assert!(studio.db.meta_get(&receipt).unwrap().is_none());
        assert!(studio.checked_merge_target(&id).is_err());
        studio.shutdown().await;
    }

    #[tokio::test]
    async fn revert_recheck_and_apply_bind_the_displayed_file_and_surviving_diff() {
        let (dir, s, id) = fixture().await;
        let shown = s.checked_merge_target(&id).unwrap();
        let wt = s.worktrees.ensure_integration(&id).unwrap();
        s.clone().check_finished_merge(&id).await.unwrap();
        assert!(s.review_revert_checked_file(&id, EXTRA, &shown).is_err());
        let current = s.checked_merge_target(&id).unwrap();
        let (after_revert, _) = s.review_revert_checked_file(&id, EXTRA, &current).unwrap();
        assert!(wt.path.join(EXTRA).exists(), "Published input stays intact until rechecked");
        assert_eq!(s.review_diff(&id).unwrap().head, after_revert);
        assert!(!s.worktrees.candidate(&id).unwrap().path.join(EXTRA).exists());
        assert!(s.merge_offer(&id).is_err());
        assert!(s.checked_merge_target(&id).is_err());
        assert!(s.merge_reviewed_target(&id, &current).is_err());
        s.clone().check_finished_merge(&id).await.unwrap();
        let checked = s.checked_merge_target(&id).unwrap();
        assert_eq!(checked.head, after_revert);
        assert!(!wt.path.join(EXTRA).exists());
        let diff = s.review_diff(&id).unwrap();
        assert_eq!(diff.files.len(), 1);
        assert_eq!(diff.files[0].path, SCRIPT);
        assert_eq!(diff.head, checked.head);
        assert!(s.main_merge_commit(&id).is_none());
        assert!(!fs::read_to_string(dir.path().join(SCRIPT)).unwrap().contains("Goal = 10"));
        s.merge_reviewed_target(&id, &checked).unwrap();
        assert!(!dir.path().join(EXTRA).exists());
        assert!(fs::read_to_string(dir.path().join(SCRIPT)).unwrap().contains("Goal = 10"));
        s.shutdown().await;
    }

    #[tokio::test]
    async fn interrupted_recheck_resumes_once_without_applying_or_retrieving_tasks() {
        let (dir, s, id) = fixture().await;
        let reviewed = s.checked_merge_target(&id).unwrap();
        let key = format!("merge-recheck:{id}");
        s.db.meta_set(&key, &s.phone_pin(&id).unwrap()).unwrap();
        s.db.meta_delete(&format!("merge-done:{id}")).unwrap();
        s.db.meta_delete(&format!("phone-merge-pin:{id}")).unwrap();
        assert!(s.merge_reviewed_target(&id, &reviewed).is_err());
        s.refresh_integrations().await;
        let fresh = s.checked_merge_target(&id).unwrap();
        assert_eq!(fresh.head, reviewed.head);
        assert_eq!(fresh.base, reviewed.base);
        assert!(s.db.meta_get(&key).unwrap().is_none());
        s.refresh_integrations().await;
        assert_eq!(fresh, s.checked_merge_target(&id).unwrap());
        assert!(s.main_merge_commit(&id).is_none());
        assert!(!dir.path().join(EXTRA).exists());
        let tasks = s.db.tasks(&id).unwrap();
        assert_eq!(tasks.len(), 1);
        assert_eq!(tasks[0].0.attempts, 1);
        assert_eq!(tasks[0].0.status, TaskStatus::Done);
        s.shutdown().await;
    }

    #[tokio::test]
    async fn cancelled_recheck_preserves_the_existing_receipt() {
        let (_dir, s, id) = fixture().await;
        let shown = s.checked_merge_target(&id).unwrap();
        let key = format!("mags-cancelled:{id}");
        s.db.meta_set(&key, "1").unwrap();
        assert!(s.can_recheck_finished_merge(&id).is_err());
        assert!(s.clone().check_finished_merge(&id).await.is_err());
        s.db.meta_delete(&key).unwrap();
        assert_eq!(s.checked_merge_target(&id).unwrap(), shown);
        s.shutdown().await;
    }

    #[tokio::test]
    async fn desktop_review_applies_the_displayed_commit_and_can_revert() -> Result<()> {
        let (dir, s, id) = fixture().await;
        let target = s.checked_merge_target(&id).unwrap();
        s.merge_reviewed_target(&id, &target).unwrap();
        let repo = Repository::open(dir.path()).unwrap();
        // Capturing a decision can add a documentation commit after the merge.
        let recorded = git2::Oid::from_str(&s.main_merge_commit(&id).unwrap()).unwrap();
        let merge = repo.find_commit(recorded).unwrap();
        let tip = repo.head().unwrap().peel_to_commit().unwrap().id();
        assert!(tip == recorded || repo.graph_descendant_of(tip, recorded).unwrap());
        assert_eq!(merge.parent_id(0).unwrap().to_string(), target.base);
        assert_eq!(merge.parent_id(1).unwrap().to_string(), target.head);
        assert!(s.merge_reviewed_target(&id, &target).is_err());
        s.undo_merge(&id).unwrap();
        let revert = repo.head().unwrap().peel_to_commit().unwrap().id();
        assert_eq!(s.main_merge_revert(&id).unwrap(), Some(revert.to_string()));
        assert!(s.checked_merge_target(&id).unwrap_err().to_string().contains("reverted"));
        assert!(s.clone().check_finished_merge(&id).await.is_err());
        assert!(s.merge_reviewed_target(&id, &target).is_err());
        assert!(s.merge_offer(&id).is_err());
        assert_eq!(repo.head().unwrap().peel_to_commit().unwrap().id(), revert);
        assert!(!dir.path().join(EXTRA).exists());
        s.shutdown().await;
        Ok(())
    }

    #[tokio::test]
    async fn newer_unavailable_reviews_do_not_hide_a_checked_diff() -> Result<()> {
        let (_dir, s, id) = fixture().await;
        let expected = encode(&s.merge_offer(&id)?)?;
        let checked = s.db.meta_get(&format!("merge-done:{id}"))?.unwrap();
        let pin = s.db.meta_get(&format!("phone-merge-pin:{id}"))?.unwrap();
        let tasks = s.db.tasks(&id)?;
        for i in 0..32 {
            let next = s.db.create_idea(&format!("Later review {i}"), "Review", "Full-Feature", None)?;
            s.db.set_gate(&next, GateState::Approved)?;
            s.db.meta_set(&format!("merge-done:{next}"), &checked)?;
            s.db.save_tasks(&next, &[tasks[0].0.clone()], None)?;
            if i % 4 != 0 {
                s.db.meta_set(&format!("phone-merge-pin:{next}"), &pin)?;
            }
            match i % 4 {
                1 => s.db.meta_set(&format!("merge-blocked:{next}"), "hold")?,
                2 => s.db.meta_set(&format!("mags-pause:{next}"), "1")?,
                _ => {} // Absent pin or no matching integration branch.
            }
        }
        let feed = s.phone_merges();
        assert_eq!(feed["items"], json!([{"id":id,"body":expected}]));
        assert_eq!(feed["local"], 32);
        s.db.meta_set(&format!("mags-pause:{id}"), "1")?;
        assert_eq!(s.phone_merges(), json!({"items":[],"local":33}));
        s.shutdown().await;
        Ok(())
    }

    #[tokio::test]
    async fn reviewed_merge_is_bound_to_both_commits_and_undo_works() {
        let (dir, s, id) = fixture().await;
        let plan = s.merge_offer(&id).unwrap();
        assert_eq!(plan.files.len(), 2);
        assert_eq!(plan.qa, vec!["Verified ten pears"]);
        assert!(plan.files[0]
            .patch
            .as_ref()
            .unwrap()
            .contains("+class A { public const int Goal = 10; }"));
        let body = encode(&plan).unwrap();
        let pending = s.phone_merges();
        assert_eq!(pending["items"][0]["body"], body);
        let hash = crate::phone_assets::digest(&body);
        s.approve_phone_merge(&id, &"e".repeat(64), "stale")
            .unwrap();
        assert_eq!(s.db.meta_get("stale").unwrap().as_deref(), Some("stale"));
        assert!(!dir.path().join(EXTRA).exists());
        for _ in 0..2 {
            s.clone()
                .companion_request(
                    "test".into(),
                    "merge".into(),
                    String::new(),
                    id.clone(),
                    hash.clone(),
                )
                .await
                .unwrap();
        }
        let head = s.main_merge_commit(&id).unwrap();
        assert_eq!(
            s.db.meta_get("mags-desktop-run:test").unwrap().as_deref(),
            Some("started")
        );
        assert_eq!(
            git(dir.path(), &["show", "--format=%P", "-s", "HEAD"])
                .unwrap()
                .trim(),
            format!("{} {}", plan.base, plan.head)
        );
        assert_eq!(
            git(dir.path(), &["rev-parse", "HEAD"]).unwrap().trim(),
            head
        );
        assert!(dir.path().join(EXTRA).exists());
        assert_eq!(s.phone_merges()["items"], json!([]));
        s.undo_merge(&id).unwrap();
        assert_eq!(
            fs::read_to_string(dir.path().join(SCRIPT)).unwrap(),
            "class A {}\n"
        );
        assert!(!dir.path().join(EXTRA).exists());
        assert!(s.merge_offer(&id).is_err());
    }

    #[tokio::test]
    async fn unrelated_edits_survive_and_staged_edits_block_approval() {
        let (dir, s, id) = fixture().await;
        let root = dir.path();
        let ignore = root.join(".gitignore");
        let change = fs::read_to_string(&ignore).unwrap() + "# local preference\n";
        fs::write(&ignore, &change).unwrap();
        let plan = s.merge_offer(&id).unwrap();
        let hash = crate::phone_assets::digest(&encode(&plan).unwrap());
        git(root, &["add", ".gitignore"]).unwrap();
        assert_eq!(s.merge_restriction(&id), Some("staged"));
        git(root, &["restore", "--staged", ".gitignore"]).unwrap();
        s.approve_phone_merge(&id, &hash, "test-unrelated").unwrap();
        assert!(root.join(EXTRA).exists());
        assert_eq!(fs::read_to_string(&ignore).unwrap(), change);
        assert!(!git(root, &["show", "HEAD:.gitignore"])
            .unwrap()
            .contains("local preference"));
    }

    #[tokio::test]
    async fn every_stale_approval_combination_fails_before_desktop_or_phone_apply()->Result<()>{
        let (dir,s,id)=fixture().await;
        let root=dir.path();
        let verified=s.verified(&id)?;
        let project=format!("refs/heads/{}",verified.inputs.branch);
        let green=format!("refs/heads/{}",worktree::integration_branch(&id));
        let initial=s.config();
        let alternate=git(root,&["rev-parse",&format!("{}^{{tree}}",verified.head)])?;
        let mut args=gitops::identity_args(root);
        args.extend(["commit-tree",alternate.trim(),"-p",&verified.head,"-m","advanced"]);
        let other=git(root,&args)?;
        for mask in 0..16{
            let head=if mask&1!=0{other.trim()}else{&verified.head};
            let base=if mask&2!=0{other.trim()}else{&verified.inputs.base};
            git(root,&["update-ref",&green,head])?;
            git(root,&["update-ref",&project,base])?;
            s.cfg.write().autopilot.enabled=initial.autopilot.enabled^(mask&4!=0);
            s.cfg.write().unity.version=if mask&8!=0{"other".into()}else{initial.unity.version.clone()};
            assert_eq!(s.verified(&id).is_ok(),mask==0,"mask {mask}");
            assert_eq!(s.merge_offer(&id).is_ok(),mask==0,"phone {mask}");
            if mask!=0{assert!(s.merge_to_main(&id).is_err());}
            assert_eq!(git(root,&["rev-parse","HEAD"])?.trim(),base);
            assert!(!root.join(EXTRA).exists());
        }
        git(root,&["update-ref",&green,&verified.head])?;
        git(root,&["update-ref",&project,&verified.inputs.base])?;
        *s.cfg.write()=initial;
        let target = s.checked_merge_target(&id)?;
        let mut stale_head = target.clone();
        stale_head.head = other.trim().to_owned();
        assert!(s.merge_reviewed_target(&id, &stale_head).is_err());
        let mut stale_base = target.clone();
        stale_base.base = other.trim().to_owned();
        assert!(s.merge_reviewed_target(&id, &stale_base).is_err());
        assert_eq!(git(root, &["rev-parse", "HEAD"])?.trim(), verified.inputs.base);
        s.merge_reviewed_target(&id, &target)?;
        assert_eq!(git(root,&["rev-parse","HEAD^{tree}"])?.trim(),verified.tree);
        Ok(())
    }

    #[tokio::test]
    async fn hidden_candidate_edits_do_not_replace_the_last_verified_ref()->Result<()>{
        let (_dir,s,id)=fixture().await;
        let old=s.verified(&id)?;
        let candidate=s.worktrees.candidate(&id)?;
        fs::write(candidate.path.join(SCRIPT),"class Hidden {}\n")?;
        commit_all(&candidate.path,"unplanned change")?;
        assert!(s.clone().check_finished_merge(&id).await.is_err());
        assert!(s.verified(&id).is_err());
        assert_eq!(git(&s.paths.root,&["rev-parse",&worktree::integration_branch(&id)])?.trim(),old.head);
        assert_eq!(fs::read_to_string(s.paths.root.join(SCRIPT))?,"class A {}\n");
        Ok(())
    }

    #[tokio::test]
    async fn opening_a_project_does_not_wait_for_or_publish_stale_checks() {
        let (dir, s, id) = fixture().await;
        let stale = s.merge_offer(&id).unwrap();
        fs::write(dir.path().join("other.txt"), "new work").unwrap();
        commit_all(dir.path(), "advance project").unwrap();
        let before = s.db.tasks(&id).unwrap();
        s.shutdown().await;
        drop(s);
        let (tx, _rx) = crate::events::channel();
        let scoped = Studio::open_for_review(dir.path(), StudioConfig::default(), tx).unwrap();
        assert!(scoped.background.lock().is_empty());
        assert!(scoped.merge_offer(&id).is_err());
        assert!(scoped.advanced_integration(&id).unwrap());
        assert!(Studio::open_for_review(dir.path(),StudioConfig::default(),crate::events::channel().0).is_err());
        drop(scoped);
        let (tx, _rx) = crate::events::channel();
        let s = Studio::open(dir.path(), StudioConfig::default(), tx).await.unwrap();
        assert!(!s.background.lock().is_empty());
        assert!(s.merge_offer(&id).is_err());
        assert!(s.advanced_integration(&id).unwrap());
        s.refresh_integrations().await;
        let fresh = s.merge_offer(&id).unwrap();
        assert_ne!(stale.base, fresh.base);
        assert!(s.main_merge_commit(&id).is_none());
        assert_eq!(s.db.tasks(&id).unwrap()[0].0.attempts, before[0].0.attempts);
        s.shutdown().await;
    }

    #[tokio::test]
    async fn project_updates_are_checked_before_the_phone_can_approve() {
        let (dir, s, id) = fixture().await;
        let root = dir.path();
        let stale = s.merge_offer(&id).unwrap();
        fs::write(root.join("project.txt"), "new project work").unwrap();
        commit_all(root, "advance project").unwrap();
        let base = git(root, &["rev-parse", "HEAD"]).unwrap();
        assert!(s.merge_offer(&id).is_err());
        s.refresh_integrations().await;
        let fresh = s.merge_offer(&id).unwrap();
        assert_ne!(fresh.head, stale.head);
        assert_eq!(fresh.base, base.trim());
        assert_eq!(fresh.files.len(), 2);
        assert!(!root.join(EXTRA).exists());
        let wt = s.worktrees.ensure(Role::QaTelemetry,&id).unwrap();
        let note = wt.path.join(".gamedev-agent/qa-telemetry/MEMORY.md");
        fs::create_dir_all(note.parent().unwrap()).unwrap();
        fs::write(&note, "Local details stay private.\n").unwrap();
        commit_all(&wt.path, "append private notes").unwrap();
        assert!(s.merge_offer(&id).is_err());
        s.refresh_integrations().await;
        let body = encode(&s.merge_offer(&id).unwrap()).unwrap();
        assert!(body.contains("Private desktop notes") && !body.contains("Local details"));
        assert_eq!(git(root, &["rev-parse", "HEAD"]).unwrap(), base);
        fs::write(&note, "replace private notes.\n").unwrap();
        assert!(preview_text("token = some.long.variable;").contains("hidden"));
    }

    #[tokio::test]
    async fn protect_local_edits_untracked_files_and_failed_tasks() {
        let (dir, s, id) = fixture().await;
        let body = encode(&s.merge_offer(&id).unwrap()).unwrap();
        let hash = crate::phone_assets::digest(&body);
        let root = dir.path();
        fs::write(root.join(SCRIPT), "unsaved").unwrap();
        s.approve_phone_merge(&id, &hash, "dirty").unwrap();
        assert_eq!(fs::read_to_string(root.join(SCRIPT)).unwrap(), "unsaved");
        assert_eq!(s.db.meta_get("dirty").unwrap().as_deref(), Some("stale"));
        fs::write(root.join(SCRIPT), "class A {}\n").unwrap();
        fs::write(root.join(EXTRA), "untracked").unwrap();
        s.approve_phone_merge(&id, &hash, "untracked").unwrap();
        assert_eq!(fs::read_to_string(root.join(EXTRA)).unwrap(), "untracked");
        fs::remove_file(root.join(EXTRA)).unwrap();
        assert!(s.merge_offer(&id).is_ok());
        s.db.set_task_status(&id, "review", TaskStatus::Failed)
            .unwrap();
        s.approve_phone_merge(&id, &hash, "failed").unwrap();
        assert!(!root.join(EXTRA).exists());
        assert!(s.main_merge_commit(&id).is_none());
    }

    #[tokio::test]
    async fn neither_changed_head_nor_a_moved_branch_gets_an_offer() {
        let (dir, s, id) = fixture().await;
        let pin = s.phone_pin(&id).unwrap();
        let wt = s.worktrees.ensure_integration(&id).unwrap();
        fs::write(wt.path.join(EXTRA), "changed").unwrap();
        commit_all(&wt.path, "new feature commit").unwrap();
        assert!(s.merge_offer(&id).is_err());
        assert_ne!(s.phone_pin(&id).unwrap(), pin);
        let (other, s, id) = fixture().await;
        git(other.path(), &["checkout", "-b", "other"]).unwrap();
        assert!(s.merge_offer(&id).is_err());
        git(other.path(), &["checkout", "main"]).unwrap();
        assert!(s.merge_offer(&id).is_ok());
        fs::write(other.path().join("New.txt"), "new").unwrap();
        commit_all(other.path(), "local save").unwrap();
        assert!(s.merge_offer(&id).is_err());
        assert!(!dir.path().join(EXTRA).exists());
    }

    #[tokio::test]
    async fn phone_checks_are_safe_for_reports_and_cannot_be_reused_as_approval() {
        use crate::engine::merge_checks::{Check, Gate};
        let (_dir, s, id) = fixture().await;
        let pin = s.phone_pin(&id).unwrap();
        let old = s.merge_offer(&id).unwrap();
        assert!(old.checks.is_none());
        let original = encode(&old).unwrap();
        s.blocked_checks(
            &id,
            "plugin gate(s) failed at /Users/hidden/project with private-token".into(),
            vec![Check::passed(Gate::Tasks), Check::blocked(Gate::Plugins)],
            None,
        );
        let report = s.companion_reports();
        let blocked = &report["project"]["mergeChecks"][0];
        assert_eq!(blocked["id"], id);
        assert_eq!(blocked["state"], "blocked");
        assert_eq!(blocked["rows"][1]["gate"], "plugins");
        assert!(blocked.get("head").is_none());
        assert!(!report.to_string().contains("private-token"));
        assert!(!report.to_string().contains("/Users/hidden"));
        assert!(s.merge_offer(&id).is_err());
        s.approve_phone_merge(&id, &crate::phone_assets::digest(&original), "no-override")
            .unwrap();
        assert_eq!(
            s.db.meta_get("no-override").unwrap().as_deref(),
            Some("stale")
        );
        s.db.meta_set(&format!("merge-blocked:{id}"), "old failure /private/log")
            .unwrap();
        let previous = &s.companion_merge_checks()[0];
        assert_eq!(previous["rows"][0]["gate"], "queue");
        assert!(previous["checked"].is_null());
        s.db.meta_delete(&format!("merge-blocked:{id}")).unwrap();
        s.remember_checks(
            &id,
            old.checked,
            Some(pin),
            None,
            vec![
                Check::passed(Gate::Tasks),
                Check::measured(Gate::Licenses, Some(2), 0),
                Check::measured(Gate::Visuals, None, 0),
                Check::passed(Gate::Revisions),
            ],
        );
        let body = encode(&s.merge_offer(&id).unwrap()).unwrap();
        assert_ne!(body, original);
        let ready = &s.companion_merge_checks()[0];
        assert_eq!(ready["base"], old.base);
        assert_eq!(ready["head"], old.head);
        assert_eq!(ready["state"], "ready");
        assert_eq!(ready["rows"][1]["state"], "warning");
        assert_eq!(ready["rows"][2]["state"], "unavailable");
        assert_eq!(
            ready["rows"],
            serde_json::from_str::<Value>(&body).unwrap()["checks"]
        );
        // A workflow cannot be newly paused once complete. Simulate a hold
        // already in place when the final review finished.
        s.db.meta_set(&format!("mags-pause:{id}"), "1").unwrap();
        assert!(s.merge_offer(&id).is_err());
        s.db.meta_delete(&format!("mags-pause:{id}")).unwrap();
        assert!(s.merge_offer(&id).is_ok());
        let wt = s.worktrees.ensure_integration(&id).unwrap();
        fs::write(wt.path.join(EXTRA), "class PearsChanged {}").unwrap();
        commit_all(&wt.path, "after checks").unwrap();
        assert_eq!(s.companion_merge_checks()[0]["state"], "stale");
        assert!(s.merge_offer(&id).is_err());
        s.shutdown().await;
    }

    #[tokio::test]
    async fn finished_queue_delivers_current_checks_with_the_verified_diff() {
        let (_dir, s, id) = fixture().await;
        s.clone().check_finished_merge(&id).await.unwrap();
        let plan = s.merge_offer(&id).unwrap();
        let value = serde_json::to_value(&plan).unwrap();
        let report = &s.companion_reports()["project"]["mergeChecks"][0];
        assert_eq!(report["head"], plan.head);
        assert_eq!(report["base"], plan.base);
        assert_eq!(report["checked"], plan.checked);
        assert!(value["checks"].as_array().unwrap().len() >= 8);
        assert_eq!(value["checks"], report["rows"]);
        assert!(!value["checks"]
            .as_array()
            .unwrap()
            .iter()
            .any(|row| row["state"] == "blocked"));
        let hash = crate::phone_assets::digest(&encode(&plan).unwrap());
        s.approve_phone_merge(&id, &hash, "merged-once").unwrap();
        let merged = s.main_merge_commit(&id).unwrap();
        s.approve_phone_merge(&id, &hash, "merged-once").unwrap();
        assert_eq!(s.main_merge_commit(&id), Some(merged));
        assert!(s.companion_merge_checks().is_empty());
        s.shutdown().await;
    }
}
