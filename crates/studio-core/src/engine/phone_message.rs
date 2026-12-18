//! A phone can steer a currently executing task. No new turn, checkout or
//! approval can be created by the message path. A dropped drive retires the
//! recipient even when no TurnCompleted event was observed.
use super::*;
use std::sync::Weak;

type Key = (String, String);
type Recipient = (String, String, Arc<CodexAppServer>);

#[derive(Default)]
pub(super) struct Recipients(Mutex<HashMap<Key, Weak<Active>>>);

pub(super) struct Active {
    server: Arc<CodexAppServer>,
    thread: String,
    turn: Mutex<Option<String>>,
}

impl Recipients {
    pub(super) fn bind(&self, idea: &str, task: &str, session: &AgentSession) -> Arc<Active> {
        let active = Arc::new(Active {
            server: session.server().clone(),
            thread: session.thread_id.clone(),
            turn: Default::default(),
        });
        let mut slots = self.0.lock();
        slots.retain(|_, value| value.strong_count() != 0);
        slots.insert((idea.into(), task.into()), Arc::downgrade(&active));
        active
    }
    fn recipient(&self, idea: &str, task: &str) -> Option<Recipient> {
        let active = self.0.lock().get(&(idea.into(), task.into()))?.upgrade()?;
        let turn = active.turn.lock().clone()?;
        Some((active.thread.clone(), turn, active.server.clone()))
    }
}

impl Active {
    pub(super) fn observe(&self, e: &AgentEvent) {
        match e {
            AgentEvent::TurnStarted { turn_id } => *self.turn.lock() = Some(turn_id.clone()),
            AgentEvent::TurnCompleted { .. } | AgentEvent::Handoff { .. } => {
                *self.turn.lock() = None
            }
            _ => {}
        }
    }
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct Note {
    task: String,
    text: String,
}

impl Studio {
    pub(super) async fn phone_message(
        &self,
        ticket: &str,
        idea: &str,
        digest: &str,
        raw: &str,
    ) -> Result<()> {
        let valid = |s: &str| {
            (1..=128).contains(&s.len())
                && s.bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
        };
        anyhow::ensure!(
            valid(idea) && raw.len() <= 26000 && digest.len() == 64,
            "Invalid message target"
        );
        let note: Note = serde_json::from_str(raw)?;
        let text = note.text.trim();
        anyhow::ensure!(
            valid(&note.task) && !text.is_empty() && text.len() <= 4000 && !text.contains('\0'),
            "Invalid message"
        );
        let Some((thread, turn, server)) = self.phone_recipients.recipient(idea, &note.task) else {
            self.db.meta_set(ticket, "stale")?;
            return Ok(());
        };
        if !self
            .db
            .claim_message(ticket, idea, &note.task, &thread, digest)?
        {
            return Ok(());
        }
        let body = format!(
            "Feedback from the paired iPhone on this task. Keep the approved task scope and all approval and payment requirements. This is not authorization for other actions.\n\n{text}"
        );
        // Codex rejects the message if this exact turn has already ended.
        match server.turn_steer(&thread, &turn, &body).await {
            Ok(_) => self.db.finish_message(ticket, &thread, &turn, text)?,
            Err(e) => {
                self.db.meta_set(ticket, "failed")?;
                return Err(e);
            }
        }
        Ok(())
    }
}
