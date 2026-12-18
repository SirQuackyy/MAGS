//! Relay Unity slot waits to the requesting tool call. MCP progress is
//! opt-in. A cancellation can release a waiting ticket even without a token.
use serde_json::{json, Value};
use std::{
    collections::HashMap,
    sync::{
        atomic::{AtomicBool, AtomicU64, Ordering},
        Arc, Weak,
    },
};
use tokio::sync::mpsc::UnboundedSender;

#[derive(Default)]
pub(super) struct Pending(HashMap<String, Weak<AtomicBool>>);

fn key(id: &Value) -> Option<String> {
    (id.is_string() || id.is_number()).then(|| id.to_string())
}

impl Pending {
    pub(super) fn cancel(&self, id: &Value) {
        if let Some(flag) = key(id).and_then(|id| self.0.get(&id)?.upgrade()) {
            flag.store(true, Ordering::Release);
        }
    }

    pub(super) fn register(&mut self, request: &Value) -> Option<Arc<AtomicBool>> {
        if request["method"] != "tools/call" {
            return None;
        }
        let id = key(&request["id"])?;
        self.0.retain(|_, old| old.strong_count() > 0);
        let flag = Arc::new(AtomicBool::new(false));
        self.0.insert(id, Arc::downgrade(&flag));
        Some(flag)
    }
}

pub(super) fn reporter(
    request: &Value,
    tx: UnboundedSender<String>,
) -> impl Fn(u64, Option<usize>) {
    let token = request
        .pointer("/params/_meta/progressToken")
        .filter(|t| t.is_string() || t.is_number())
        .cloned();
    let count = AtomicU64::new(0);
    move |seconds, ahead| {
        let Some(token) = &token else { return };
        let message = match ahead {
            Some(n) => format!("Waiting {seconds}s for the shared Unity Editor slot. {n} earlier requests queued. The Editor log starts after admission."),
            None => format!("Acquired the shared Unity Editor slot after {seconds}s."),
        };
        let progress = count.fetch_add(1, Ordering::Relaxed) + 1;
        let _ = tx.send(
            json!({
                "jsonrpc":"2.0", "method":"notifications/progress",
                "params":{"progressToken": token, "progress":progress, "message":message}
            })
            .to_string(),
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cancellation_matches_the_request_id_not_the_progress_token() {
        let mut map = Pending::default();
        let mut call =
            json!({"method":"tools/call","id":31,"params":{"_meta":{"progressToken":"31"}}});
        let first = map.register(&call).unwrap();
        call["id"] = json!("31");
        let second = map.register(&call).unwrap();
        map.cancel(&json!(31));
        assert!(first.load(Ordering::Acquire));
        assert!(!second.load(Ordering::Acquire));
        drop(first);
        drop(second);
        let later = map.register(&call).unwrap();
        assert!(!later.load(Ordering::Acquire));
        assert_eq!(map.0.len(), 1);
    }

    #[test]
    fn progress_requires_a_token_and_increases_across_queue_entries() {
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        for params in [json!({}), json!({"_meta":{"progressToken":false}})] {
            reporter(&json!({"params":params}), tx.clone())(0, Some(0));
        }
        assert!(rx.try_recv().is_err());
        for token in [json!(0), json!("client-1")] {
            let call = json!({"params":{"_meta":{"progressToken":token}}});
            let send = reporter(&call, tx.clone());
            for (n, ahead) in [Some(2), Some(0), None, Some(1)].into_iter().enumerate() {
                send(n as u64 * 30, ahead);
                let note: Value = serde_json::from_str(&rx.try_recv().unwrap()).unwrap();
                assert_eq!(note["method"], "notifications/progress");
                assert_eq!(note["params"]["progressToken"], token);
                assert_eq!(note["params"]["progress"], n + 1);
                assert!(note.get("id").is_none());
                assert_eq!(
                    note["params"]["message"]
                        .as_str()
                        .unwrap()
                        .contains("Acquired"),
                    ahead.is_none()
                );
            }
        }
    }
}
