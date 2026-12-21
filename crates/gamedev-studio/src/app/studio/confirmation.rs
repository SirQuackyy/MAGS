//! A workflow id is local to a project. A button drawn for one visit must not
//! authorize another visit, even if the same Studio is still running.
use super::*;
use std::sync::Weak;
use studio_core::engine::Studio;

#[derive(Clone, PartialEq)]
pub(in crate::app) enum Confirmation {
    End {
        idea: String,
        remove: bool,
    },
    SharedHistory(String),
    Film {
        idea: String,
        previous: String,
        options: serde_json::Value,
        count: usize,
        cloud: bool,
    },
}

/// The first and second clicks must see the same pending action they were
/// painted with. Cancel then re-open of an identical review is a new ticket.
fn same_ticket<T>(painted: Option<&Weak<T>>, current: Option<&Arc<T>>) -> bool {
    match (painted, current) {
        (None, None) => true,
        (Some(token), Some(current)) => token.ptr_eq(&Arc::downgrade(current)),
        _ => false,
    }
}

impl StudioApp {
    pub(in crate::app) fn retire_workflow_controls(&mut self) {
        let nav = &mut self.nav;
        nav.workflow_controls = Arc::new(());
        nav.confirm_workflow = None;
        nav.task_detail = None;
        nav.workflow_inspector = Default::default();
        nav.repair_preview = None;
        nav.repair_open = None;
        nav.repair_more = None;
        nav.repair_confirm = None;
        nav.patch_pages = Default::default();
        nav.film_anchor.clear();
        nav.film_focus.clear();
        nav.film_sources.clear();
        nav.film_cloud = false;
    }

    pub(in crate::app) fn workflow_click<F>(
        &self,
        cx: &Context<Self>,
        apply: F,
    ) -> impl Fn(&gpui::ClickEvent, &mut gpui::Window, &mut gpui::App) + 'static + use<F>
    where
        F: Fn(&mut Self, Arc<Studio>, &mut Context<Self>) + 'static,
    {
        let view = cx.entity().downgrade();
        let tab = self.tab;
        let session = Arc::downgrade(&self.nav.workflow_controls);
        let pending = self.nav.confirm_workflow.as_ref().map(Arc::downgrade);
        let owner = self
            .backend
            .studio()
            .filter(|s| self.workspace_ui.owns_draft(s))
            .map(|s| Arc::downgrade(&s));
        move |_, w, app| {
            let _ = view.update(app, |this, cx| {
                let Some(studio) = this.backend.studio() else {
                    return;
                };
                if !w.is_window_active()
                    || cx.active_window() != Some(w.window_handle())
                    || w.pending_input().is_some()
                    || (this.editor_visible() && !this.editor_unobstructed())
                    || this.tab != tab
                    || !session.ptr_eq(&Arc::downgrade(&this.nav.workflow_controls))
                    || !same_ticket(pending.as_ref(), this.nav.confirm_workflow.as_ref())
                    || !same_ticket(owner.as_ref(), Some(&studio))
                    || !this.workspace_ui.owns_draft(&studio)
                    || !this
                        .backend
                        .engines
                        .active()
                        .is_some_and(|active| Arc::ptr_eq(&studio, &active))
                {
                    cx.notify();
                    return;
                }
                apply(this, studio, cx);
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn duplicate_rearmed_and_replaced_workflow_clicks_are_inert() {
        let action = Confirmation::End {
            idea: "same".into(),
            remove: true,
        };
        let armed = Arc::new(action.clone());
        let painted = Arc::downgrade(&armed);
        assert!(same_ticket(Some(&painted), Some(&armed)));
        assert!(!same_ticket(None, Some(&armed)));
        assert!(!same_ticket(Some(&painted), None));
        drop(armed);
        assert!(!same_ticket(Some(&painted), Some(&Arc::new(action))));
        let visit = Arc::new(());
        let old = Arc::downgrade(&visit);
        assert!(!same_ticket(Some(&old), Some(&Arc::new(()))));
    }

    #[test]
    fn workflow_action_kind_route_sources_media_count_and_previous_job_are_part_of_review() {
        let film = |cloud, previous: &str, count, task: &str, unity| Confirmation::Film {
            idea: "same".into(),
            previous: previous.into(),
            count,
            cloud,
            options: json!({"sources":[{"idea":"same","tasks":[task]}],"unity":unity}),
        };
        let initial = film(false, "a", 2, "one", true);
        for changed in [
            film(true, "a", 2, "one", true),
            film(false, "b", 2, "one", true),
            film(false, "a", 3, "one", true),
            film(false, "a", 2, "two", true),
            film(false, "a", 2, "one", false),
            Confirmation::End {
                idea: "same".into(),
                remove: false,
            },
        ] {
            assert!(initial != changed);
        }
        assert!(
            Confirmation::SharedHistory("same".into())
                != Confirmation::End {
                    idea: "same".into(),
                    remove: true
                }
        );
    }
}
