//! Persist only user choices and unsent text in memory. Chat history and
//! streams are always reopened from the active project's own mailbox.
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use studio_core::editor_chat::{
    self as ec, ChatActionKind, ChatHistory, ChatMessage, ChatMode, ChatRole, MsgState,
};

#[derive(Default)]
pub(in crate::app) struct Draft {
    pub(super) conversation: Option<String>,
    pub(super) mode: ChatMode,
    pub(super) text: String,
    others: BTreeMap<Option<String>, (String, ChatMode)>,
    root: Option<std::path::PathBuf>,
    // A ready message does not become consumable again on a project switch.
    sent: BTreeSet<Edit>,
}

impl Draft {
    pub(in crate::app) fn has_text(&self) -> bool {
        !self.text.trim().is_empty() || self.others.values().any(|(s, _)| !s.trim().is_empty())
    }

    pub(super) fn belongs(&self, root: &Path) -> bool {
        self.root.as_deref().is_none_or(|r| r == root)
    }

    pub(super) fn observe(&mut self, root: &Path, history: &ChatHistory) {
        if !self.belongs(root) {
            return;
        }
        // Do this once. Unity can start a different thread while the user is typing.
        if self.root.is_none() {
            self.root = Some(root.to_owned());
            self.conversation = history
                .conversations
                .iter()
                .filter(|c| ec::is_safe_id(&c.id))
                .max_by_key(|c| c.updated_ms)
                .map(|c| c.id.clone());
        }
        // A missing or temporarily unreadable history is not an acknowledgement.
        self.sent.retain(|item| {
            !history.conversation(&item.conversation).is_some_and(|c| {
                c.messages.iter().any(|m| {
                    m.id == item.message
                        && m.idea.as_deref() == Some(item.idea.as_str())
                        && matches!(m.state, MsgState::Applied | MsgState::Discarded)
                })
            })
        });
    }

    pub(super) fn select(&mut self, next: Option<String>, text: String) {
        if !text.is_empty() || self.mode != ChatMode::Ask {
            self.others
                .insert(self.conversation.take(), (text, self.mode));
        }
        (self.text, self.mode) = self.others.remove(&next).unwrap_or_default();
        self.conversation = next;
    }

    pub(super) fn unnamed(&self) -> bool {
        self.others
            .get(&None)
            .is_some_and(|(text, _)| !text.is_empty())
    }

    pub(super) fn post(
        &mut self,
        root: &Path,
        event: &str,
        current: &str,
        composing: bool,
    ) -> anyhow::Result<bool> {
        anyhow::ensure!(
            event.trim().chars().count() <= ec::MAX_TEXT_CHARS,
            "Shorten the message to 8,000 characters before sending."
        );
        if self.root.as_deref() != Some(root) || !self.accepts(event, current, composing) {
            return Ok(false);
        }
        let conversation = match &self.conversation {
            Some(id) => {
                anyhow::ensure!(
                    ec::is_safe_id(id)
                        && ChatHistory::load(root)
                            .conversations
                            .iter()
                            .filter(|c| &c.id == id)
                            .count()
                            == 1,
                    "Conversation unavailable. Wait for it to load or choose another conversation."
                );
                id.clone()
            }
            None => super::new_id("c"),
        };
        let req = ec::ChatRequest {
            id: super::new_id("s"),
            conversation: conversation.clone(),
            mode: self.mode,
            text: event.trim().to_owned(),
            from: ec::ChatFrom::Studio,
            created_at: ec::now_ms(),
            ..Default::default()
        };
        ec::send(root, &req)?;
        self.conversation = Some(conversation);
        Ok(true)
    }

    fn accepts(&self, event: &str, current: &str, composing: bool) -> bool {
        !composing && !event.trim().is_empty() && event.trim() == current.trim()
    }

    pub(super) fn can_act(
        &self,
        target: &Edit,
        kind: ChatActionKind,
        confirmed: Option<&Edit>,
        root: &Path,
    ) -> bool {
        self.root.as_deref() == Some(root)
            && kind != ChatActionKind::NewConversation
            && self.conversation.as_ref() == Some(&target.conversation)
            && (kind == ChatActionKind::Review || !self.sent.contains(target))
            && (kind != ChatActionKind::Apply || confirmed == Some(target))
            && target.ready(&ChatHistory::load(root))
    }

    pub(super) fn submitted(&mut self, target: Edit) {
        self.sent.insert(target);
    }

    pub(super) fn outstanding(&self, target: &Edit) -> bool {
        self.sent.contains(target)
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Ord, PartialOrd)]
pub(super) struct Edit {
    pub(super) conversation: String,
    pub(super) idea: String,
    pub(super) message: String,
}

impl Edit {
    pub(super) fn from_message(conversation: &str, m: &ChatMessage) -> Option<Self> {
        let idea = m.idea.as_deref()?;
        (ec::is_safe_id(conversation)
            && ec::is_safe_id(&m.id)
            && !idea.is_empty()
            && m.role == ChatRole::Assistant
            && m.mode == ChatMode::Edit
            && m.state == MsgState::Ready)
            .then(|| Self {
                conversation: conversation.to_owned(),
                idea: idea.to_owned(),
                message: m.id.clone(),
            })
    }

    pub(super) fn ready(&self, history: &ChatHistory) -> bool {
        let mut choices = history
            .conversations
            .iter()
            .filter(|c| c.id == self.conversation);
        let Some(thread) = choices.next() else {
            return false;
        };
        if choices.next().is_some() {
            return false;
        }
        let mut answers = thread.messages.iter().filter(|m| m.id == self.message);
        let Some(answer) = answers.next() else {
            return false;
        };
        answers.next().is_none() && Self::from_message(&thread.id, answer).as_ref() == Some(self)
    }
}

pub(super) fn stream_for(
    root: &Path,
    conversation: &str,
    message: &str,
) -> Option<ec::StreamState> {
    ec::read_stream(root, message).filter(|s| s.id == message && s.conversation == conversation)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn history(root: &Path) -> ChatHistory {
        let mut history = ChatHistory::default();
        let conversation = history.conversation_mut("pier", "One", 1);
        conversation.thread_id = Some("first-thread".into());
        conversation.messages.push(ChatMessage {
            id: "ready-1".into(),
            idea: Some("one".into()),
            role: ChatRole::Assistant,
            mode: ChatMode::Edit,
            state: MsgState::Ready,
            ..Default::default()
        });
        history.save(root).unwrap();
        ChatHistory::load(root)
    }

    #[test]
    fn another_editor_conversation_does_not_retarget_an_in_progress_message() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        let mut history = history(root);
        let mut ui = Draft::default();
        ui.observe(root, &history);
        ui.mode = ChatMode::Edit;
        history.conversation_mut("other", "Two", 2);
        history.save(root).unwrap();
        ui.observe(root, &ChatHistory::load(root));
        assert_eq!(ui.conversation.as_deref(), Some("pier"));
        ui.select(Some("other".into()), "unsent".into());
        assert!(ui.has_text() && ui.text.is_empty() && ui.mode == ChatMode::Ask);
        ui.select(Some("pier".into()), "another draft".into());
        assert_eq!((ui.text.as_str(), ui.mode), ("unsent", ChatMode::Edit));
        ui.select(Some("other".into()), "unsent".into());
        assert_eq!(
            (ui.text.as_str(), ui.mode),
            ("another draft", ChatMode::Ask)
        );
        assert!(ec::claim(root).is_empty());
    }

    #[test]
    fn unnamed_composer_survives_new_conversation_and_restore() {
        let mut ui = Draft::default();
        ui.select(Some("new".into()), "in progress".into());
        assert!(ui.unnamed());
        ui.select(None, "second".into());
        assert_eq!(ui.text, "in progress");
        assert!(!ui.unnamed());
    }

    #[test]
    fn same_named_projects_restore_their_own_stream_without_resubmitting() {
        let temp = tempfile::tempdir().unwrap();
        let a = temp.path().join("a/Pier");
        let b = temp.path().join("b/Pier");
        let mut ui = Draft::default();
        ui.observe(&a, &history(&a));
        let other = history(&b);
        ui.observe(&b, &other);
        assert!(!ui.belongs(&b));
        assert!(!ui.post(&b, "turn", "turn", false).unwrap());
        assert!(!ui.post(&a, "turn", "turn", true).unwrap());
        assert!(!ui.post(&a, "turn", "new text", false).unwrap());
        assert!(ui.post(&a, "turn", "turn", false).unwrap());
        assert!(!ui.post(&a, "turn", "", false).unwrap());
        let messages = ec::claim(&a);
        assert_eq!(messages.len(), 1);
        assert_eq!(messages[0].conversation, "pier");
        let mut current = ChatHistory::load(&a);
        current.upsert(
            "pier",
            ChatMessage {
                id: "reply".into(),
                state: MsgState::Thinking,
                role: ChatRole::Assistant,
                reply_to: Some(messages[0].id.clone()),
                ..Default::default()
            },
        );
        current.save(&a).unwrap();
        let mut parked = BTreeMap::from([(a.clone(), ui)]);
        let mut second = Draft::default();
        second.observe(&b, &other);
        let mut w = ec::StreamWriter::new(&a, "pier", "reply", MsgState::Streaming);
        w.set_text("A only");
        w.flush(true).unwrap();
        assert!(stream_for(&b, "pier", "reply").is_none());
        assert!(stream_for(&a, "other", "reply").is_none());
        let mut restored = parked.remove(&a).unwrap();
        restored.observe(&a, &ChatHistory::load(&a));
        assert_eq!(restored.conversation.as_deref(), Some("pier"));
        assert_eq!(stream_for(&a, "pier", "reply").unwrap().text, "A only");
        assert_eq!(
            ChatHistory::load(&a)
                .conversation("pier")
                .unwrap()
                .thread_id
                .as_deref(),
            Some("first-thread")
        );
        assert!(ec::claim(&a).is_empty() && ec::claim(&b).is_empty());
    }

    #[test]
    fn loaded_review_requires_same_project_idea_reply_and_exact_confirmation() {
        let temp = tempfile::tempdir().unwrap();
        let a = temp.path().join("a");
        let b = temp.path().join("b");
        let mut first = history(&a);
        history(&b);
        let mut ui = Draft::default();
        ui.observe(&a, &first);
        let edit = Edit::from_message("pier", &first.conversations[0].messages[0]).unwrap();
        let wrong = Edit {
            message: "ready-2".into(),
            ..edit.clone()
        };
        let apply = ChatActionKind::Apply;
        assert!(!ui.can_act(&edit, apply, None, &a));
        assert!(!ui.can_act(&edit, apply, Some(&wrong), &a));
        assert!(!ui.can_act(&edit, apply, Some(&edit), &b));
        assert!(ui.can_act(&edit, apply, Some(&edit), &a));
        first.conversations[0].messages[0].state = MsgState::Applied;
        first.save(&a).unwrap();
        assert!(!ui.can_act(&edit, apply, Some(&edit), &a));
        assert!(!ui.can_act(&edit, ChatActionKind::Discard, None, &a));
        let mut duplicate = history(&a);
        duplicate
            .conversations
            .push(duplicate.conversations[0].clone());
        duplicate.save(&a).unwrap();
        assert!(!ui.can_act(&edit, apply, Some(&edit), &a));
        assert!(ui.post(&a, "edit", "edit", false).is_err());
        assert!(ec::claim(&a).is_empty() && ec::claim(&b).is_empty());
    }

    #[test]
    fn acknowledgement_gap_does_not_reenable_apply_or_discard() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        let data = history(root);
        let mut ui = Draft::default();
        ui.observe(root, &data);
        let edit = Edit::from_message("pier", &data.conversations[0].messages[0]).unwrap();
        ui.submitted(edit.clone());
        ui.observe(root, &ChatHistory::default());
        ui.observe(root, &data);
        assert!(ui.outstanding(&edit));
        assert!(!ui.can_act(&edit, ChatActionKind::Apply, Some(&edit), root));
        assert!(!ui.can_act(&edit, ChatActionKind::Discard, None, root));
        assert!(ui.can_act(&edit, ChatActionKind::Review, None, root));
    }
}
