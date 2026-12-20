//! A focus request lasts one paint. It never submits, restores history,
//! changes a project or retains a copy of an unsent prompt.
use super::*;
use gpui::Window;
use sha2::{Digest, Sha256};
use std::sync::{Arc, Weak};
use studio_core::engine::Studio;

pub struct Request<T = Studio> {
    owner: Weak<T>,
    stamp: [u8; 32],
}

impl<T> Clone for Request<T> {
    fn clone(&self) -> Self {
        Self {
            owner: self.owner.clone(),
            stamp: self.stamp,
        }
    }
}

impl<T> std::fmt::Debug for Request<T> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Local request draft")
    }
}

impl<T> PartialEq for Request<T> {
    fn eq(&self, other: &Self) -> bool {
        self.owner.ptr_eq(&other.owner) && self.stamp == other.stamp
    }
}

impl<T> Request<T> {
    pub(super) fn capture(owner: &Arc<T>, text: &str, composing: bool) -> Option<Self> {
        (!composing && !text.trim().is_empty()).then(|| Self {
            owner: Arc::downgrade(owner),
            stamp: Sha256::digest(text.as_bytes()).into(),
        })
    }
}

impl StudioApp {
    pub(in crate::app) fn request_visit(&self, cx: &Context<Self>) -> Option<Request> {
        if !self.editor_visible() {
            return None;
        }
        let studio = self
            .backend
            .studio()
            .filter(|s| self.workspace_ui.owns_draft(s))?;
        let prompt = self.prompt.read(cx);
        Request::capture(&studio, &prompt.text, prompt.composition_pending())
    }

    pub(in crate::app) fn queue_request_visit(&mut self, request: Request, cx: &mut Context<Self>) {
        if self.editor_unobstructed() && self.request_visit(cx).as_ref() == Some(&request) {
            self.workspace_ui.request_focus = Some(request);
            cx.notify();
        }
    }

    pub(in crate::app) fn focus_pending_request(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let Some(request) = self.workspace_ui.request_focus.take() else {
            return;
        };
        if !self.editor_unobstructed()
            || !w.is_window_active()
            || cx.active_window() != Some(w.window_handle())
            || w.pending_input().is_some()
            || self.request_visit(cx).as_ref() != Some(&request)
            || !self.request_window_ready(w)
        {
            return;
        }
        self.reveal_request_context(cx);
        self.workspace_ui.section = Section::Projects;
        // The palette may close on the same frame that mounts the composer.
        // Wait for the new focus tree and refuse to steal a later selection.
        let owner = cx.entity().downgrade();
        let root = w.window_handle();
        let prior = w.focused(cx);
        w.on_next_frame(move |w, cx| {
            let Some(owner) = owner.upgrade() else { return };
            if w.window_handle() != root
                || !w.is_window_active()
                || cx.active_window() != Some(root)
                || w.pending_input().is_some()
                || w.focused(cx) != prior
            {
                return;
            }
            owner.update(cx, |app, cx| {
                if app.editor_unobstructed()
                    && app.request_window_ready(w)
                    && app.request_context_visible()
                    && app.workspace_section_key() == "Projects"
                    && app.request_visit(cx).as_ref() == Some(&request)
                {
                    let field = app.prompt.read(cx).focus_handle();
                    w.focus(&field, cx);
                }
            });
        });
        w.refresh();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn resume_uses_the_exact_live_owner_and_unmodified_local_text() {
        let a = Arc::new("Pier");
        let b = Arc::new("Pier");
        let visit = Request::capture(&a, "unsent", false).unwrap();
        assert_eq!(visit, Request::capture(&a, "unsent", false).unwrap());
        assert_ne!(visit, Request::capture(&a, "unsent ", false).unwrap());
        assert_ne!(visit, Request::capture(&b, "unsent", false).unwrap());
        assert!(Request::capture(&a, "unsent", true).is_none());
        assert!(Request::capture(&a, "   \n", false).is_none());
        assert!(!format!("{visit:?}").contains("unsent"));
        drop(a);
        assert!(visit.owner.upgrade().is_none());
    }
}
