//! One timeline per explicit desktop operation. No paths, payloads, asset
//! names, session tokens, prompts or arbitrary Editor messages are retained.
use super::*;
use std::{
    collections::VecDeque,
    future::Future,
    sync::{Arc, Mutex},
};
pub(crate) mod receipt;

#[derive(Clone, Default)]
pub struct History(Arc<Mutex<VecDeque<Record>>>);

#[derive(Clone, Debug)]
pub struct Record {
    pub title: &'static str,
    pub start: Instant,
    pub utc_ms: i64,
    pub steps: Vec<(u64, &'static str)>,
    pub issue: Option<&'static str>,
    pub desktop_ms: Option<u64>,
    pub editor_ms: Option<u64>,
    pub id: Option<uuid::Uuid>,
}

impl Record {
    fn push(&mut self, step: &'static str) {
        let ms = self.start.elapsed().as_millis() as u64;
        if self.steps.last().is_some_and(|(_, old)| *old == step) {
            return;
        }
        if self.steps.len() >= 32 {
            self.steps.remove(1);
        }
        self.steps.push((ms, step));
    }
}

tokio::task_local! { static CURRENT: (History, Instant); }

pub(crate) fn active() -> bool {
    CURRENT.try_with(|_| ()).is_ok()
}

fn update(f: impl FnOnce(&mut Record)) {
    let _ = CURRENT.try_with(|(h, start)| h.update(*start, f));
}
pub(crate) fn note(step: &'static str) {
    update(|r| r.push(step));
}
pub(crate) fn published(id: &str) {
    update(|r| {
        r.id = uuid::Uuid::parse_str(id).ok();
        r.editor_ms = None;
        r.push("Published to Unity");
    });
}
pub(crate) fn reply(editor_ms: u64, ok: bool) {
    update(|r| {
        r.editor_ms = Some(editor_ms);
        r.push(if ok {
            "Verified reply"
        } else {
            "Unity reported an error"
        });
    });
}
fn reason(error: &anyhow::Error) -> &'static str {
    let text = error.to_string();
    match text.as_str() {
        receipt::CONFLICT => "Conflicting Unity receipts · edits paused",
        "Unity offline" => "No heartbeat",
        "Stale Editor heartbeat" => "Stale heartbeat",
        "Wrong Unity project" | "Editor identity changed" => "Wrong project or version",
        "Unity busy" => "Editor busy",
        "Incompatible Editor heartbeat" => "Unsupported bridge",
        "Editor restarted" => "Editor restarted",
        "Editor session reloaded" => "Editor reloaded",
        "Unsupported by attached AgentBridge" | "Editor upgrade required" => "Unsupported command",
        _ if text.contains("timed out") => "Timed out",
        _ if text.contains("receipt") => "Awaiting original receipt",
        _ if text.starts_with("unity bridge error:") => "Unity reported an error",
        _ => "Could not verify",
    }
}
impl History {
    fn update(&self, start: Instant, f: impl FnOnce(&mut Record)) {
        if let Ok(mut h) = self.0.lock() {
            if let Some(r) = h.iter_mut().find(|r| r.start == start) {
                f(r);
            }
        }
    }
    pub fn rows(&self) -> Vec<Record> {
        self.0
            .lock()
            .map(|h| h.iter().cloned().collect())
            .unwrap_or_default()
    }
    /// A retried connection receives a copy. A late worker cannot publish
    /// into the next connection's history, even for the same root.
    pub fn reconnect(&self) -> Self {
        Self(Arc::new(Mutex::new(self.rows().into())))
    }
    pub async fn observe<T>(
        &self,
        title: &'static str,
        start: Instant,
        work: impl Future<Output = Result<T>>,
    ) -> Result<T> {
        if let Ok(mut h) = self.0.lock() {
            h.truncate(23);
            let ms = start.elapsed().as_millis() as u64;
            h.push_front(Record {
                title,
                start,
                utc_ms: crate::db::now_ms() - ms as i64,
                steps: vec![(0, "Requested"), (ms, "Worker started")],
                issue: None,
                desktop_ms: None,
                editor_ms: None,
                id: None,
            });
        }
        let result = CURRENT.scope((self.clone(), start), work).await;
        if let Err(ref error) = result {
            self.update(start, |r| r.issue = Some(reason(error)));
        }
        result
    }
    /// Normal status traffic must not evict an operator's request. Keep the
    /// timeline only when a poll actually ends the interactive session.
    pub async fn monitor<T>(&self, work: impl Future<Output = Result<T>>) -> Result<T> {
        let sample = History::default();
        let result = sample
            .observe("Connection check", Instant::now(), work)
            .await;
        if result.is_err() {
            if let (Ok(mut h), Some(r)) = (self.0.lock(), sample.rows().pop()) {
                h.truncate(23);
                h.push_front(r);
            }
        }
        result
    }
    pub fn delivered(&self, start: Option<Instant>) {
        if let Ok(mut h) = self.0.lock() {
            if let Some(r) = h
                .iter_mut()
                .find(|r| r.desktop_ms.is_none() && start.is_none_or(|s| s == r.start))
            {
                r.desktop_ms = Some(r.start.elapsed().as_millis() as u64);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test]
    async fn timeout_retains_only_confirmed_stages_and_private_values_never_enter_history() {
        let log = History::default();
        let start = Instant::now();
        let _: Result<()> = log
            .observe("Console", start, async {
                note("Heartbeat valid");
                published(&uuid::Uuid::now_v7().to_string());
                note("Claimed by Unity");
                bail!("timed out after 6s /private/path/and-secret")
            })
            .await;
        let copy = log.reconnect();
        log.delivered(Some(start));
        let row = log.rows().remove(0);
        assert_eq!(row.issue, Some("Timed out"));
        assert_eq!(row.steps.last().unwrap().1, "Claimed by Unity");
        assert!(row.editor_ms.is_none() && row.desktop_ms.is_some());
        assert!(!format!("{row:?}").contains("private"));
        assert!(copy.rows()[0].desktop_ms.is_none());
        assert!(!active());
        for _ in 0..26 {
            log.observe("Read", Instant::now(), async { Ok(()) })
                .await
                .unwrap();
        }
        assert_eq!(log.rows().len(), 24);
    }
}
