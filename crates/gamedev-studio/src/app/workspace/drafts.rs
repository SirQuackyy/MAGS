//! Per-project UI choices, never a queue of actions. Parking a draft must
//! not retain a running engine, an Apply confirmation or a history cache.
use super::*;

pub(super) struct Saved<N> {
    pub(super) request: String,
    pub(super) attachments: Vec<PathBuf>,
    pub(super) backlog: String,
    pub(super) modules: super::super::path::ModulePath,
    pub(super) notes: N,
    pub(super) chat: super::super::editor_chat::Draft,
    pub(super) idea: Option<String>,
    pub(super) knowledge: super::super::knowledge::Draft,
    pub(super) timeline: super::super::timeline::Bookmark,
}

impl Saved<super::super::desk::Notes> {
    pub(super) fn unfinished(&self) -> bool {
        !self.request.trim().is_empty()
            || !self.attachments.is_empty()
            || !self.backlog.trim().is_empty()
            || !self.modules.steps().is_empty()
            || !self.notes.is_empty()
            || self.knowledge.has_text()
            || self.chat.has_text()
            || self.timeline.has_draft()
    }
}

impl StudioApp {
    pub(super) fn park_draft(
        &mut self,
        cx: &mut Context<Self>,
    ) -> Saved<super::super::desk::Notes> {
        Saved {
            request: self.prompt.update(cx, |p, _| p.take()),
            attachments: std::mem::take(&mut self.attachments),
            backlog: self.backlog_input.update(cx, |p, _| p.take()),
            modules: std::mem::take(&mut self.nav.modules),
            notes: std::mem::take(&mut self.nav.notes),
            chat: self.park_chat(cx),
            knowledge: self.knowledge_ui.park(cx),
            idea: self.model.selected_idea.take(),
            timeline: self.timeline_ui.park(cx),
        }
    }

    pub(super) fn resume_draft(
        &mut self,
        saved: Saved<super::super::desk::Notes>,
        cx: &mut Context<Self>,
    ) {
        self.prompt.update(cx, |p, _| p.text = saved.request);
        self.attachments = saved.attachments;
        self.backlog_input.update(cx, |p, _| p.text = saved.backlog);
        self.nav.modules = saved.modules;
        self.nav.notes = saved.notes;
        self.restore_chat(saved.chat);
        self.knowledge_ui.resume(saved.knowledge);
        self.timeline_ui.resume(saved.timeline);
        // refresh_lists() has already rebuilt the active project's durable ideas.
        self.model.selected_idea = saved.idea.filter(|id| self.model.ideas.contains_key(id));
        if let (Some(id), Some(s)) = (&self.model.selected_idea, self.backend.studio()) {
            if self.workspace_ui.owns_draft(&s) {
                self.checkpoints = s.db.checkpoints(id).unwrap_or_default();
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::Saved;
    use crate::app::nav::{meta, Tab};
    use std::{collections::BTreeMap, path::PathBuf};

    type TestDraft = Saved<BTreeMap<&'static str, String>>;

    fn draft(project: &str) -> TestDraft {
        let mut d = Saved {
            request: format!("Request for {project}"),
            attachments: vec![PathBuf::from(project).join("reference.png")],
            backlog: format!("Follow up {project}"),
            modules: Default::default(),
            notes: BTreeMap::new(),
            chat: Default::default(),
            knowledge: Default::default(),
            timeline: Default::default(),
            idea: Some(format!("{project}-idea")),
        };
        for step in [Tab::Lighting, Tab::Levels, Tab::Review] {
            d.modules.toggle(step);
            d.notes
                .insert(meta(step).id, format!("{project} {}", meta(step).label));
        }
        d
    }

    #[test]
    fn identical_folder_names_do_not_mix_ordered_steps_notes_or_backlogs() {
        let mut first = draft("Pier");
        first.modules.earlier(Tab::Levels);
        first.modules.toggle(Tab::Review);
        let a = PathBuf::from("demo/Game");
        let b = PathBuf::from("sample/Game");
        let mut saved = BTreeMap::from([(a.clone(), first), (b.clone(), draft("Tower"))]);
        let resumed = saved.remove(&a).unwrap();
        let request = resumed
            .modules
            .with_notes(&resumed.request, |t| resumed.notes[meta(t).id].clone());
        assert_eq!(resumed.modules.steps(), &[Tab::Levels, Tab::Lighting]);
        assert!(request.contains("Levels instructions: Pier Levels"));
        assert!(request.contains("Lighting instructions: Pier Lighting"));
        assert!(!request.contains("Tower") && !request.contains("Pier Review"));
        assert_eq!(
            resumed.attachments,
            [PathBuf::from("Pier").join("reference.png")]
        );
        assert_eq!(resumed.backlog, "Follow up Pier");
        assert_eq!(resumed.idea.as_deref(), Some("Pier-idea"));
        assert!(saved.remove(&a).is_none());
        let other = saved.remove(&b).unwrap();
        assert_eq!(
            other.modules.steps(),
            &[Tab::Lighting, Tab::Levels, Tab::Review]
        );
        assert!(other.notes.values().all(|s| s.starts_with("Tower")));
    }
}
