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

#[cfg(debug_assertions)]
pub(in crate::app) struct PendingFixture {
    origin: EntityId,
    release: tokio::sync::oneshot::Sender<()>,
    done: std::sync::Arc<std::sync::atomic::AtomicBool>,
}

#[cfg(debug_assertions)]
impl PendingFixture {
    pub(in crate::app) fn release(
        self,
        app: &StudioApp,
    ) -> anyhow::Result<std::sync::Arc<std::sync::atomic::AtomicBool>> {
        anyhow::ensure!(
            app.kb_owner(Some(self.origin)).is_none(),
            "Stale Knowledge owner"
        );
        self.release
            .send(())
            .map_err(|_| anyhow::anyhow!("Missing pending search"))?;
        Ok(self.done)
    }
}

#[cfg(debug_assertions)]
impl StudioApp {
    pub(in crate::app) fn knowledge_fixture(
        &mut self,
        label: &str,
        returned: bool,
        cx: &mut Context<Self>,
    ) -> anyhow::Result<()> {
        anyhow::ensure!(
            matches!(label, "Alpha" | "Beta") && self.tab == super::super::Tab::Knowledge
        );
        let ui = &self.knowledge_ui;
        anyhow::ensure!(
            ui.searched.is_none() && ui.open.is_none() && ui.answer.is_none() && ui.hits.is_empty()
        );
        for (entry, field) in [(&ui.query, "query"), (&ui.remember, "note")] {
            let input = entry
                .as_ref()
                .ok_or_else(|| anyhow::anyhow!("Knowledge input not mounted"))?;
            let value = format!("{label} {field} draft");
            anyhow::ensure!(
                input.read(cx).text
                    == if returned {
                        value.clone()
                    } else {
                        String::new()
                    }
            );
            if !returned {
                input.update(cx, |v, cx| {
                    v.text = value;
                    cx.notify();
                });
            }
        }
        Ok(())
    }

    pub(in crate::app) fn delay_knowledge_fixture(
        &mut self,
        cx: &mut Context<Self>,
    ) -> anyhow::Result<PendingFixture> {
        use std::sync::atomic::{AtomicBool, Ordering};
        struct Finished(Arc<AtomicBool>);
        impl Drop for Finished {
            fn drop(&mut self) {
                self.0.store(true, Ordering::Release);
            }
        }
        let origin = self.knowledge_ui.query.as_ref().unwrap().entity_id();
        let owner = self
            .kb_owner(Some(origin))
            .ok_or_else(|| anyhow::anyhow!("Detached fixture"))?;
        let (release, wait) = tokio::sync::oneshot::channel();
        let done = Arc::new(AtomicBool::new(false));
        let finished = Finished(done.clone());
        self.kb_background(
            &owner,
            Lane::Search,
            async move {
                wait.await?;
                Ok(())
            },
            cx,
            move |app, _| {
                app.knowledge_ui.searched = Some("Late result".into());
                drop(finished);
            },
        );
        Ok(PendingFixture {
            origin,
            release,
            done,
        })
    }
}
