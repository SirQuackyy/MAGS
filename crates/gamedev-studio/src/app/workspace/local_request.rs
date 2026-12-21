//! Explicit local snapshots of unsent requests, stored in the owning project's database.
use super::{request, StudioApp, TextInput};
use crate::app::{
    nav::{meta, ALL},
    path,
};
use anyhow::{ensure, Result};
use gpui::{AppContext, Context};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use studio_core::{db::Db, events::Level};

const KEY: &str = "editor:local-request-draft:v1";
const LIMIT: usize = 256 * 1024;

#[derive(Debug, PartialEq, Serialize, Deserialize)]
struct Draft {
    id: uuid::Uuid,
    text: String,
    steps: Vec<String>,
    notes: BTreeMap<String, String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    rows: Vec<SavedStep>,
}

#[derive(Debug, PartialEq, Serialize, Deserialize)]
struct SavedStep {
    id: uuid::Uuid,
    module: String,
    mode: studio_core::module_path::Intent,
    after: bool,
    method: usize,
    note: String,
}

impl Draft {
    fn read(encoded: &str) -> Result<Self> {
        ensure!(encoded.len() <= LIMIT, "Saved draft exceeds its size limit");
        Ok(serde_json::from_str(encoded)?)
    }

    fn write(&self, db: &Db) -> Result<String> {
        let encoded = serde_json::to_string(self)?;
        ensure!(encoded.len() <= LIMIT, "Local drafts must be under 256 KiB");
        db.meta_set(KEY, &encoded)?;
        Ok(encoded)
    }

    fn restore(self, app: &mut StudioApp, cx: &mut Context<StudioApp>) {
        let module = |id: &str| {
            ALL.iter()
                .copied()
                .find(|&tab| meta(tab).id == id && path::available(tab))
        };
        app.prompt.update(cx, |input, _| input.text = self.text);
        let restore_note = |app: &mut StudioApp, id, note: String, cx: &mut Context<StudioApp>| {
            if note.trim().is_empty() {
                return;
            }
            let field = cx.new(|cx| {
                let mut input = TextInput::new(
                    cx, "Optional instructions or output path for this step", false,
                );
                input.text = note;
                input
            });
            app.nav.notes.insert(id, field);
        };
        if self.rows.is_empty() {
            // The original format associated notes with module names.
            for name in self.steps {
                if let Some(tab) = module(&name) {
                    app.nav.modules.add(tab);
                    if let Some(index) = app.nav.modules.focused(tab) {
                        if let Some(note) = self.notes.get(&name) {
                            restore_note(app, app.nav.modules.steps()[index].id, note.clone(), cx);
                        }
                    }
                }
            }
            return;
        }
        for row in self.rows {
            if let Some(tab) = module(&row.module) {
                let entry = path::Entry {
                    id: row.id, tab, mode: row.mode, after: row.after, method: row.method,
                };
                if app.nav.modules.restore(entry) {
                    restore_note(app, row.id, row.note, cx);
                }
            }
        }
    }
}

/// A newer save, even of identical text, survives completion of a pending request.
pub(in crate::app) fn retire(db: &Db, draft: Option<&str>) {
    if let Some(expected) = draft {
        if let Err(error) = db.meta_delete_matching(KEY, expected) {
            tracing::warn!(%error, "Could not retire the saved draft");
        }
    }
}

impl StudioApp {
    pub(in crate::app) fn local_request_ticket(
        &self,
        cx: &Context<Self>,
    ) -> Option<request::Request> {
        let owner = self
            .backend
            .studio()
            .filter(|s| self.workspace_ui.owns_draft(s))?;
        let prompt = self.prompt.read(cx);
        let composing = prompt.composition_pending()
            || self
                .nav
                .notes
                .values()
                .any(|note| note.read(cx).composition_pending());
        request::Request::capture(&owner, &prompt.text, composing)
    }

    pub(in crate::app) fn save_local_request(
        &mut self,
        ticket: request::Request,
        cx: &mut Context<Self>,
    ) {
        if self.local_request_ticket(cx).as_ref() != Some(&ticket)
            || (self.editor_visible() && !self.editor_unobstructed())
        {
            return;
        }
        let Some(owner) = self
            .backend
            .studio()
            .filter(|s| self.workspace_ui.owns_draft(s))
        else {
            return;
        };
        let record = Draft {
            id: uuid::Uuid::now_v7(),
            text: self.prompt.read(cx).text.clone(),
            steps: Vec::new(),
            notes: BTreeMap::new(),
            rows: self.nav.modules.steps().iter().map(|step| SavedStep {
                id: step.id,
                module: meta(step.tab).id.to_owned(),
                mode: step.mode,
                after: step.after,
                method: step.method,
                note: self.nav.notes.get(&step.id)
                    .map(|field| field.read(cx).text.clone())
                    .unwrap_or_default(),
            }).collect(),
        };
        match record.write(&owner.db) {
            Ok(encoded) => {
                self.workspace_ui.saved_local_request = Some(encoded);
                let message = if self.attachments.is_empty() {
                    "Draft saved on this computer."
                } else {
                    "Draft saved locally. Reattach reference files after reopening."
                };
                self.backend.log(Level::Info, "request", message);
            }
            Err(error) => self.backend.log(
                Level::Warn,
                "request",
                format!("Could not save the local draft. {error}"),
            ),
        }
        cx.notify();
    }

    pub(super) fn load_local_request(&mut self, restore: bool, cx: &mut Context<Self>) {
        let Some(owner) = self
            .backend
            .studio()
            .filter(|s| self.workspace_ui.owns_draft(s))
        else {
            return;
        };
        let result = (|| -> Result<_> {
            let Some(encoded) = owner.db.meta_get(KEY)? else {
                return Ok(None);
            };
            Ok(Some((Draft::read(&encoded)?, encoded)))
        })();
        match result {
            Ok(Some((record, encoded))) => {
                self.workspace_ui.saved_local_request = Some(encoded);
                if restore
                    && self.prompt.read(cx).text.is_empty()
                    && self.attachments.is_empty()
                    && self.nav.modules.steps().is_empty()
                    && self.nav.notes.is_empty()
                {
                    record.restore(self, cx);
                }
            }
            Ok(None) => {}
            Err(error) => self.backend.log(
                Level::Warn,
                "request",
                format!("Could not read the local draft. {error}"),
            ),
        }
    }

    pub(in crate::app) fn saved_request_version(&self) -> Option<String> {
        self.workspace_ui.saved_local_request.clone()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn local_draft_round_trips_exact_order_and_text_and_retires_only_its_version() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let pier = temp.path().join("pier.db");
        let mut draft = Draft {
            id: uuid::Uuid::now_v7(),
            text: "Prepare the harbor\nwith a safe arrival.".into(),
            steps: vec!["lighting".into(), "levels".into()],
            notes: BTreeMap::from([("lighting".into(), "Keep the blue lamps".into())]),
            rows: Vec::new(),
        };
        let old = {
            let db = Db::open(&pier)?;
            let old = draft.write(&db)?;
            let other = Db::open(&temp.path().join("foundry.db"))?;
            assert!(other.meta_get(KEY)?.is_none());
            old
        };
        let reopened = Db::open(&pier)?;
        assert_eq!(Draft::read(&reopened.meta_get(KEY)?.unwrap())?, draft);
        draft.id = uuid::Uuid::now_v7();
        let current = draft.write(&reopened)?;
        retire(&reopened, Some(&old));
        assert_eq!(reopened.meta_get(KEY)?.as_deref(), Some(current.as_str()));
        retire(&reopened, Some(&current));
        assert!(reopened.meta_get(KEY)?.is_none());
        Ok(())
    }
}
