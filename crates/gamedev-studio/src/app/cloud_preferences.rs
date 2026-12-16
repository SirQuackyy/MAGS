//! The watch adapter is the only source of cloud queue settings. Its opaque
//! scope and field versions are echoed verbatim in conditional edits.
use serde_json::{json, Value};
use std::sync::Arc;

#[derive(Clone, Copy, Debug)]
pub(super) enum Key {
    Pause,
    Films,
    Parallel,
}

impl Key {
    fn name(self) -> &'static str {
        match self {
            Self::Pause => "pauseQueue",
            Self::Films => "allowFilms",
            Self::Parallel => "parallelJobs",
        }
    }

    fn max(self) -> u64 {
        if matches!(self, Self::Parallel) {
            32
        } else {
            1
        }
    }
}

#[derive(Clone, Copy, PartialEq)]
pub(super) struct Field {
    pub value: u64,
    version: u64,
}

impl Field {
    fn parse(doc: &Value, key: Key) -> Option<Self> {
        let row = &doc["fields"][key.name()];
        let value = row["value"].as_u64()?;
        let version = row["version"].as_u64()?;
        if version == 0
            || version > i64::MAX as u64
            || value > key.max()
            || !row["pending"].is_null()
            || !row["issue"].is_null()
            || (!doc["revision"].is_null() && version > doc["revision"].as_u64()?)
        {
            return None;
        }
        Some(Self { value, version })
    }
}

#[derive(Clone)]
struct Edit {
    key: Key,
    original: Arc<Field>,
    value: u64,
    ticket: String,
    sent: bool,
}

#[derive(Default, Clone)]
pub(super) struct Queue {
    scope: Option<String>,
    revision: Option<u64>,
    fields: [Option<Arc<Field>>; 3],
    // Keep the last accepted version even when a partial report hides a field.
    seen: [Option<Field>; 3],
    pending: Option<Edit>,
    pub warning: bool,
}

impl Queue {
    pub fn field(&self, key: Key) -> Option<&Arc<Field>> {
        self.fields[key as usize].as_ref()
    }

    pub fn waiting(&self) -> bool {
        self.pending.is_some()
    }

    pub fn suspend(&mut self) {
        self.fields = Default::default();
        self.warning |= self.pending.take().is_some();
    }

    pub fn close(&mut self) {
        self.suspend();
        self.scope = None;
        self.revision = None;
        self.seen = Default::default();
    }

    pub fn receive(&mut self, raw: &str) {
        let doc = (raw.len() < 4096)
            .then(|| serde_json::from_str::<Value>(raw).ok())
            .flatten();
        let Some(doc) = doc else {
            self.suspend();
            return;
        };
        let reply = doc["reply"].as_str().filter(|r| !r.is_empty());
        if let Some(reply) = reply {
            // An old reply must neither settle a different edit nor install its data.
            if !self
                .pending
                .as_ref()
                .is_some_and(|p| p.sent && p.ticket == reply)
            {
                return;
            }
        }
        let scope = doc["scope"]
            .as_str()
            .filter(|s| !s.is_empty() && !s.chars().any(|c| c.is_whitespace() || c.is_control()));
        let Some(scope) = scope else {
            self.suspend();
            return;
        };
        if self.scope.as_deref().is_some_and(|s| s != scope)
            || !doc["fields"].is_object()
            || !(doc["error"].is_null() || doc["error"] == false)
        {
            self.suspend();
            self.warning = true;
            return;
        }
        // Allow adapters with only per-field versions. Once the watch supplies
        // a page revision, an older or unversioned page must never restore a
        // field omitted by a newer page, even if we have no prior field version.
        let revision = doc["revision"].as_i64().and_then(|n| u64::try_from(n).ok());
        if revision.is_none() && (!doc["revision"].is_null() || self.revision.is_some()) {
            self.suspend();
            self.warning = true;
            return;
        }
        if revision < self.revision {
            if reply.is_some() {
                self.suspend();
                self.warning = true;
            }
            return;
        }
        self.scope = Some(scope.to_owned());
        self.revision = revision;
        for key in [Key::Pause, Key::Films, Key::Parallel] {
            let i = key as usize;
            let next = Field::parse(&doc, key)
                .filter(|f| self.seen[i].is_none_or(|old| f.version > old.version || *f == old));
            if let Some(field) = next {
                self.seen[i] = Some(field);
            }
            if self.fields[i].as_deref() != next.as_ref() {
                self.fields[i] = next.map(Arc::new);
            }
        }
        if let Some(p) = self.pending.as_ref() {
            let current = self.field(p.key);
            let replied = reply.is_some();
            if replied || !current.is_some_and(|f| Arc::ptr_eq(f, &p.original)) {
                // A fresh read can supersede an uncertain edit, but it is not a receipt.
                self.warning = !replied
                    || !current
                        .is_some_and(|f| f.version > p.original.version && f.value == p.value);
                self.pending = None;
            }
        }
    }

    pub fn stage(&mut self, key: Key, original: &Arc<Field>, value: u64) {
        // Arc identity also fences old render callbacks after a reconnect where
        // the service returned the very same version and value.
        if self.pending.is_some()
            || value > key.max()
            || value.abs_diff(original.value) != 1
            || !self
                .field(key)
                .is_some_and(|field| Arc::ptr_eq(field, original))
        {
            return;
        }
        self.warning = false;
        self.pending = Some(Edit {
            key,
            original: original.clone(),
            value,
            ticket: format!("{:?}", std::time::SystemTime::now()),
            sent: false,
        });
    }

    pub fn dispatch(&mut self) -> Option<Value> {
        // Mark sent before writing. Even a failed write can arrive in full.
        let scope = self.scope.as_deref()?;
        let edit = self.pending.as_mut().filter(|p| !p.sent)?;
        edit.sent = true;
        Some(json!({
            "scope": scope,
            "name": edit.key.name(),
            "value": edit.value,
            "version": edit.original.version,
            "ticket": edit.ticket,
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::{Key::*, *};

    fn report() -> Value {
        json!({"scope":"test-workspace", "revision":8, "fields":{
            "pauseQueue":{"version":3,"value":0},
            "allowFilms":{"version":5,"value":1},
            "parallelJobs":{"version":8,"value":0}
        }})
    }

    fn queue() -> Queue {
        let mut q = Queue::default();
        q.receive(&report().to_string());
        q
    }

    #[test]
    fn incomplete_reports_never_invent_defaults_or_edits() {
        for invalid in [
            json!(null),
            json!({}),
            json!({"version":5, "value":false}),
            json!({"version":0,"value":0}),
            json!({"version":9,"value":1}),
            json!({"version":3,"value":2}),
            json!({"version":3,"value":1,"pending":0}),
        ] {
            let mut page = report();
            page["fields"]["pauseQueue"] = invalid;
            page["fields"]["parallelJobs"]["value"] = json!(33);
            let mut q = queue();
            q.receive(&page.to_string());
            assert!(q.field(Pause).is_none() && q.field(Parallel).is_none());
            assert_eq!(q.field(Films).unwrap().value, 1);
        }
        for raw in ["{}", "{", &"x".repeat(4096)] {
            let mut q = queue();
            q.receive(raw);
            assert!(q.field(Parallel).is_none());
        }
    }

    #[test]
    fn conditional_change_is_sent_once_and_only_a_matching_receipt_confirms() {
        let mut q = queue();
        let prior = q.field(Parallel).unwrap().clone();
        q.stage(Parallel, &prior, 2);
        assert!(!q.waiting());
        q.stage(Parallel, &prior, 1);
        q.stage(Pause, &q.field(Pause).unwrap().clone(), 1);
        let wire = q.dispatch().unwrap();
        assert_eq!(
            wire,
            json!({"scope":"test-workspace", "name":"parallelJobs",
            "version":8,"value":1,"ticket":wire["ticket"]})
        );
        assert!(wire["ticket"].is_string());
        assert!(q.dispatch().is_none());
        let mut next = report();
        next["revision"] = json!(9);
        next["fields"]["parallelJobs"] = json!({"version":9,"value":1});
        next["reply"] = json!("stale-ticket");
        q.receive(&next.to_string());
        assert!(q.waiting() && q.dispatch().is_none());
        assert_eq!(q.field(Parallel).unwrap().value, 0);
        next["reply"] = wire["ticket"].clone();
        q.receive(&next.to_string());
        assert!(!q.waiting() && !q.warning);
        assert_eq!(q.field(Parallel).unwrap().value, 1);
        q.stage(Parallel, &prior, 1);
        assert!(q.dispatch().is_none());
    }

    #[test]
    fn changed_scope_or_reopened_project_invalidates_rendered_controls() {
        let mut q = queue();
        let old = q.field(Pause).unwrap().clone();
        q.stage(Pause, &old, 1);
        let mut other = report();
        other["scope"] = json!("other-workspace");
        q.receive(&other.to_string());
        assert!(q.field(Pause).is_none() && q.dispatch().is_none());
        q.close();
        q.receive(&report().to_string());
        q.stage(Pause, &old, 1);
        assert!(q.dispatch().is_none());
        q.stage(Pause, &q.field(Pause).unwrap().clone(), 1);
        assert!(q.dispatch().is_some());
        q.close();
        q.receive(&report().to_string());
        assert!(q.warning && !q.waiting() && q.dispatch().is_none());
    }

    #[test]
    fn newer_companion_value_cancels_unsent_edit_and_older_versions_stay_hidden() {
        let mut q = queue();
        q.stage(Films, &q.field(Films).unwrap().clone(), 0);
        let mut page = report();
        page["fields"]["allowFilms"] = json!({"value":0, "version":8});
        q.receive(&page.to_string());
        assert!(q.warning && !q.waiting() && q.dispatch().is_none());
        assert_eq!(q.field(Films).unwrap().value, 0);
        page["fields"]["allowFilms"]["value"] = json!(1);
        q.receive(&page.to_string());
        assert!(q.field(Films).is_none());
        q.receive(&report().to_string());
        assert!(q.field(Films).is_none());
    }

    #[test]
    fn older_page_cannot_restore_a_field_missing_from_a_newer_snapshot() {
        let mut current = report();
        current["revision"] = json!(9);
        current["fields"]
            .as_object_mut()
            .unwrap()
            .remove("parallelJobs");
        let mut q = Queue::default();
        q.receive(&current.to_string());
        q.receive(&report().to_string());
        assert!(q.field(Parallel).is_none());
        assert_eq!(q.field(Films).unwrap().value, 1);
        let mut legacy = report();
        legacy.as_object_mut().unwrap().remove("revision");
        q.receive(&legacy.to_string());
        assert!(q.field(Parallel).is_none());
        q.close();
        q.receive(&legacy.to_string());
        assert_eq!(q.field(Parallel).unwrap().value, 0);
    }

    #[test]
    fn denied_or_ambiguous_response_never_replays_or_asserts_success() {
        for outcome in [json!(true), json!(false)] {
            let mut q = queue();
            q.stage(Pause, &q.field(Pause).unwrap().clone(), 1);
            let wire = q.dispatch().unwrap();
            let mut page = report();
            page["reply"] = wire["ticket"].clone();
            page["error"] = outcome;
            q.receive(&page.to_string());
            assert!(q.warning && !q.waiting() && q.dispatch().is_none());
        }
    }
}
