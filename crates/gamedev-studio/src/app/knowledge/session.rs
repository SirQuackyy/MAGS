//! Each project keeps only unsent text. Answers, selections, callbacks and
//! pending permissions belong to the exact Studio and view that rendered them.
use super::*;
use gpui::EntityId;
use std::sync::Arc;
use studio_core::engine::Studio;

#[derive(Default)]
pub(in crate::app) struct Draft {
    pub(super) query: String,
    pub(super) note: String,
}

impl Draft {
    pub(in crate::app) fn has_text(&self) -> bool {
        !self.query.trim().is_empty() || !self.note.trim().is_empty()
    }
}

impl KnowledgeUi {
    pub(in crate::app) fn park(&mut self, cx: &mut Context<StudioApp>) -> Draft {
        let old = std::mem::take(self);
        let mut draft = old.resume;
        if let Some(query) = old.query {
            draft.query = query.update(cx, |field, _| field.take());
        }
        if let Some(note) = old.remember {
            draft.note = note.update(cx, |field, _| field.take());
        }
        draft
    }
    pub(in crate::app) fn resume(&mut self, draft: Draft) {
        *self = Self {
            resume: draft,
            ..Default::default()
        };
    }
}

#[derive(Copy, Clone)]
pub(super) enum Lane {
    Search,
    Ask,
    Distill,
}

impl StudioApp {
    pub(super) fn kb_owner(&self, query: Option<EntityId>) -> Option<Arc<Studio>> {
        if self.knowledge_ui.query.as_ref()?.entity_id() != query? {
            return None;
        }
        self.backend
            .studio()
            .filter(|owner| self.workspace_ui.owns_draft(owner))
    }

    pub(super) fn kb_background<T: Send + 'static>(
        &mut self,
        owner: &Arc<Studio>,
        lane: Lane,
        task: impl std::future::Future<Output = anyhow::Result<T>> + Send + 'static,
        cx: &mut Context<Self>,
        finish: impl FnOnce(&mut Self, T) + 'static,
    ) {
        let query = self.knowledge_ui.query.as_ref().map(|v| v.entity_id());
        let Some(active) = self.kb_owner(query) else {
            return;
        };
        if !Arc::ptr_eq(owner, &active) {
            return;
        }
        let expected = Arc::downgrade(owner);
        let request = Arc::new(());
        self.knowledge_ui.pending[lane as usize] = request.clone();
        let job = self.backend.rt.spawn(task);
        cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |app, cx| {
                if !app
                    .kb_owner(query)
                    .is_some_and(|owner| expected.ptr_eq(&Arc::downgrade(&owner)))
                    || !Arc::ptr_eq(&request, &app.knowledge_ui.pending[lane as usize])
                {
                    return;
                }
                match result {
                    Ok(Ok(value)) => finish(app, value),
                    Ok(Err(error)) => {
                        app.backend
                            .log(Level::Error, "knowledge", format!("{error:#}"))
                    }
                    Err(error) => app.backend.log(
                        Level::Error,
                        "knowledge",
                        format!("Background task failed: {error}"),
                    ),
                }
                cx.notify();
            });
        })
        .detach();
    }
}
