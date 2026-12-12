//! "Resolve scene conflicts" — the [`Studio`] side of [`crate::yaml_merge`].
//!
//! The studio's merges (merge queue, "Merge into my project") already merge Unity YAML
//! structurally and finish on their own when nothing truly conflicts. When properties do
//! conflict, the merge is aborted (your checkout is untouched) and a session is parked; these
//! methods list sessions, describe their conflicts in plain words, preview a choice and apply
//! it (redoing the merge with the user's picks and committing it).

use super::{main_merge_key, Studio};
use crate::events::{Level, StudioEvent};
use crate::review_diff::{GuidIndex, YamlSummary};
use crate::yaml_merge::{self as ym, ConflictView, Resolution, SceneSession};
use anyhow::{Context, Result};
use serde::Serialize;
use serde_json::json;
use std::collections::BTreeMap;
use std::sync::Arc;

/// `path → conflict id → choice`
pub type SceneChoices = BTreeMap<String, BTreeMap<usize, Resolution>>;

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SceneSessionSummary {
    pub id: String,
    pub branch: String,
    pub idea: Option<String>,
    /// `your project` or `feature integration (<role>)`.
    pub target: String,
    pub into_project: bool,
    pub files: usize,
    pub conflicts: usize,
    pub auto_resolved: Vec<String>,
    /// The checkout or the branch moved since the conflict was found.
    pub stale: bool,
    pub created_ms: i64,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SceneFileView {
    pub path: String,
    pub conflicts: Vec<ConflictView>,
    /// Set when the structural merge could not read this file (shown instead of conflicts).
    pub error: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SceneSessionView {
    pub summary: SceneSessionSummary,
    pub files: Vec<SceneFileView>,
}

/// `studio/<idea>/integration` → (`idea`, None); `studio/<idea>/<role>` → (`idea`, Some(role)).
fn idea_of(branch: &str) -> (Option<String>, Option<String>) {
    let mut parts = branch.splitn(3, '/');
    match (parts.next(), parts.next(), parts.next()) {
        (Some("studio"), Some(idea), Some(rest)) => (Some(idea.to_owned()), (rest != "integration").then(|| rest.to_owned())),
        _ => (None, None),
    }
}

impl Studio {
    fn summarize_session(&self, s: &SceneSession) -> SceneSessionSummary {
        let into_project = std::fs::canonicalize(&s.worktree).ok() == std::fs::canonicalize(&self.paths.root).ok();
        let (idea, role) = idea_of(&s.branch);
        let conflicts = s.files.iter().map(|f| ym::merge3(f.base.as_deref(), &f.ours, &f.theirs).map(|r| r.conflicts.len()).unwrap_or(0)).sum();
        SceneSessionSummary {
            id: s.id.clone(),
            branch: s.branch.clone(),
            idea,
            target: if into_project { "your project".into() } else { format!("feature integration ({})", role.unwrap_or_else(|| "branch".into())) },
            into_project,
            files: s.files.len(),
            conflicts,
            auto_resolved: s.auto_resolved.clone(),
            stale: ym::is_stale(s),
            created_ms: s.created_ms,
        }
    }

    /// Open scene/prefab merge sessions (newest first).
    pub fn scene_merge_sessions(&self) -> Vec<SceneSessionSummary> {
        ym::list_sessions(&self.paths.root).unwrap_or_default().iter().map(|s| self.summarize_session(s)).collect()
    }

    /// The conflicts of one session in plain words.
    pub fn scene_merge_session(&self, id: &str) -> Result<SceneSessionView> {
        let s = ym::load_session(&self.paths.root, id)?;
        let guids = GuidIndex::lazy(&self.paths.root);
        let files = s
            .files
            .iter()
            .map(|f| match ym::merge3(f.base.as_deref(), &f.ours, &f.theirs) {
                Ok(r) => SceneFileView { path: f.path.clone(), conflicts: ym::describe(&r, &guids), error: None },
                Err(e) => SceneFileView { path: f.path.clone(), conflicts: vec![], error: Some(format!("{e:#}")) },
            })
            .collect();
        Ok(SceneSessionView { summary: self.summarize_session(&s), files })
    }

    /// What the choices change in your version of each file (only files whose conflicts are all decided).
    pub fn scene_merge_preview(&self, id: &str, choices: &SceneChoices) -> Result<Vec<(String, YamlSummary)>> {
        let s = ym::load_session(&self.paths.root, id)?;
        let guids = GuidIndex::lazy(&self.paths.root);
        let mut out = vec![];
        for f in &s.files {
            let r = ym::merge3(f.base.as_deref(), &f.ours, &f.theirs)?;
            let empty = BTreeMap::new();
            if let Ok(p) = ym::preview(&r, choices.get(&f.path).unwrap_or(&empty), &guids) {
                out.push((f.path.clone(), p));
            }
        }
        Ok(out)
    }

    /// Redo the merge with `choices` and commit it. Into your project the merge is recorded like
    /// "Merge into my project"; into an integration branch the merge queue runs again.
    pub fn scene_merge_apply(self: &Arc<Self>, id: &str, choices: &SceneChoices) -> Result<String> {
        let s = ym::load_session(&self.paths.root, id)?;
        let summary = self.summarize_session(&s);
        let identity = crate::gitops::identity_args(&s.worktree);
        let commit = ym::apply_session(&s, choices, &identity).with_context(|| format!("applying your choices for {}", s.branch))?;
        let short = commit[..8.min(commit.len())].to_owned();
        let (idea, _) = idea_of(&s.branch);
        if summary.into_project {
            if let Some(idea) = idea.as_deref() {
                let title = self
                    .db
                    .idea(idea)
                    .ok()
                    .flatten()
                    .map(|row| row.blueprint.as_ref().map(|b| b.title.clone()).unwrap_or(row.title.clone()))
                    .unwrap_or_else(|| idea.to_owned());
                self.db.meta_set(&main_merge_key(idea), &json!({"commit": commit, "at": crate::db::now_ms(), "title": title}).to_string())?;
                self.github_progress(idea, crate::github_sync::Stage::Merged { commit: commit.clone() });
                self.docs_on_merge(idea, &title, &commit);
                let message = format!("merged into your branch ({short}) with your scene conflict choices");
                self.toast("Merged into your project", &format!("{title} — scene conflicts resolved. Undo merge reverts it."));
                self.emit(StudioEvent::MainMerge { idea: idea.into(), ok: true, message: message.clone(), commit: Some(commit.clone()), undone: false });
            }
        } else if let Some(idea) = idea.clone() {
            self.log(Level::Info, "merge-queue", format!("{idea}: scene conflicts resolved in {} ({short}) — running the merge queue again", s.branch));
            self.clone().rerun_merge_queue(idea);
        }
        self.log(Level::Info, "scene-merge", format!("{}: applied ({short})", s.branch));
        Ok(commit)
    }

    /// Drop a session (the merge stays aborted; nothing in the checkout changes).
    pub fn scene_merge_discard(&self, id: &str) -> Result<()> {
        ym::discard_session(&self.paths.root, id)
    }

    /// Sentence for a failed merge of `branch` when a session is waiting for the user.
    pub(crate) fn scene_conflict_hint(&self, branch: &str) -> String {
        match self.scene_merge_sessions().into_iter().find(|s| s.branch == branch && !s.stale) {
            Some(s) => format!(" {} scene/prefab conflict(s) can be resolved in the studio: open “Resolve scene conflicts”.", s.conflicts),
            None => String::new(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn branch_names_map_to_ideas() {
        assert_eq!(idea_of("studio/idea-7/integration"), (Some("idea-7".into()), None));
        assert_eq!(idea_of("studio/idea-7/unity-systems"), (Some("idea-7".into()), Some("unity-systems".into())));
        assert_eq!(idea_of("main"), (None, None));
    }
}
