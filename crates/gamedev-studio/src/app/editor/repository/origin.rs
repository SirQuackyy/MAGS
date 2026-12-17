//! Ordinary Git tracking refs are independent of checkpoints, LFS and save
//! points. A preview only inspects an explicitly selected local bare origin.
use super::*;
use std::sync::Weak;
use studio_core::{
    engine::Studio,
    gitops::inspection::{OriginIssue, OriginReview, OriginSnapshot},
};

type Owner = Option<Weak<Studio>>;

#[derive(Default)]
pub(super) struct Preview {
    pending: Option<Arc<()>>,
    last: Option<(
        Owner,
        OriginReview,
        Instant,
        Result<OriginSnapshot, OriginIssue>,
    )>,
    #[cfg(debug_assertions)]
    painted: std::rc::Rc<std::cell::RefCell<Option<(gpui::Bounds<gpui::Pixels>, Value)>>>,
}

fn current_plan(e: &Editor) -> Option<&OriginReview> {
    e.repo.as_ref()?.details.as_ref()?.origin.as_ref()
}

fn bound(app: &StudioApp, owner: &Owner, plan: &OriginReview) -> bool {
    let e = &app.editor;
    let active = app.backend.studio();
    let Some(link) = &e.link else {
        return false;
    };
    app.tab == Tab::Workspace
        && app.workspace_ui.browsing_repository()
        && !e.legacy
        && e.repo_browser.view == 4
        && e.repo_browser.archive.is_none()
        && matches!(e.repo_browser.save, save_point::Save::Idle)
        && current_plan(e) == Some(plan)
        && scene_dispatch::same_project(
            &link.root,
            e.lab.as_deref(),
            owner.as_ref(),
            active.as_ref().map(|s| (s.paths.root.as_path(), s)),
        )
}

fn summary(snapshot: &OriginSnapshot) -> String {
    match snapshot.linear_ahead {
        Some(0) => "Origin matched the cached ref".into(),
        Some(1) => "1 new commit at origin".into(),
        Some(n) => format!("{n} new commits at origin"),
        None => "Tips differ. Linear history could not be verified.".into(),
    }
}

impl StudioApp {
    pub(super) fn origin_panel(&self, cx: &mut Context<Self>) -> Div {
        let e = &self.editor;
        let state = &e.repo_browser.origin;
        let mut panel = col().gap_1().flex_none();
        let Some(plan) = current_plan(e) else {
            return panel.child(label("Origin unchecked. Preview requires a local sibling bare repository tracking the same branch."));
        };
        let origin = format!("origin/{}", plan.branch);
        if state.pending.is_some() {
            return panel.child(label(format!("Reading {origin} locally…")));
        }
        let result = state
            .last
            .as_ref()
            .filter(|(owner, shown, _, _)| bound(self, owner, shown));
        let owner = self.backend.studio().as_ref().map(Arc::downgrade);
        if !e.repo_pending && bound(self, &owner, plan) {
            let title = if result.is_some() {
                "Recheck origin"
            } else {
                "Preview local origin"
            };
            let shown = plan.clone();
            let proof=format!("Local bare repository · read only\nSource   refs/heads/{}\nCached   refs/remotes/{}\nCheckout   {}\nCached revision   {}\nOrigin URL SHA-256   {}",plan.branch,origin,plan.local,plan.cached,plan.origin_id);
            let action = div()
                .id("preview-local-origin")
                .text_color(rgb(ACCENT))
                .cursor_pointer()
                .relative()
                .flex_none()
                .px_1()
                .rounded_sm()
                .hover(|d| d.bg(rgb(0x384865)))
                .tooltip(crate::app::perf::tip(proof))
                .child(title)
                .on_click(cx.listener(move |s, _, w, cx| {
                    if !w.is_window_active() {
                        return;
                    }
                    s.preview_local_origin(shown.clone(), owner.clone(), cx);
                }));
            #[cfg(debug_assertions)]
            let action = state.measure(action, plan, result.and_then(|v| v.3.as_ref().ok()));
            panel = panel.child(row().child(action).child(label(origin).truncate()));
        } else {
            panel = panel.child(label("Waiting for the active branch check…"));
        }
        let Some((_, _, at, receipt)) = result else {
            return panel.child(label("Read branch tips only   ·   No fetch or sync"));
        };
        let snapshot = match receipt {
            Err(reason) => return panel.child(label(reason.to_string()).text_color(rgb(0xffbe75))),
            Ok(s) => s,
        };
        let detail = format!(
            "{}   ·   {}s ago",
            summary(snapshot),
            at.elapsed().as_secs()
        );
        panel = panel
            .child(
                label(detail).text_color(rgb(if snapshot.linear_ahead.is_some() {
                    0x9bc1ff
                } else {
                    0xffbe75
                })),
            )
            .child(
                div()
                    .id("preview-origin-commits")
                    .tooltip(crate::app::perf::tip(format!(
                        "Cached   {}\nOrigin   {}",
                        plan.cached, snapshot.tip
                    )))
                    .child(format!(
                        "Cached {}    →    Origin {}",
                        short(&plan.cached),
                        short(&snapshot.tip)
                    )),
            );
        for (n, (id, title)) in snapshot.recent.iter().enumerate() {
            panel = panel.child(
                div()
                    .id(("origin-recent", n))
                    .truncate()
                    .tooltip(crate::app::perf::tip(format!("{id}\n{title}")))
                    .child(format!("{}    {}", short(id), title)),
            );
        }
        panel.child(label("Read only   ·   Cached ref and project unchanged"))
    }

    fn preview_local_origin(&mut self, plan: OriginReview, owner: Owner, cx: &mut Context<Self>) {
        if !bound(self, &owner, &plan) || !self.editor_unobstructed() {
            return;
        }
        let e = &mut self.editor;
        if e.capture
            || e.drag.is_some()
            || e.camera_drag.is_some()
            || e.repo_pending
            || e.repo_checked.is_none()
            || e.repo_browser.origin.pending.is_some()
        {
            return;
        }
        let Some(root) = e.link.as_ref().map(|link| link.root.clone()) else {
            return;
        };
        let ticket = Arc::new(());
        let session = e.keys.clone();
        let lab = e.lab.clone();
        e.repo_browser.origin.pending = Some(ticket.clone());
        e.repo_browser.origin.last = None;
        let backend = Arc::downgrade(&self.backend);
        cx.notify();
        cx.spawn(async move |this, cx| {
            let requested = plan.clone();
            let caller = owner.clone();
            let receipt = cx
                .background_executor()
                .spawn(async move {
                    let active = backend.upgrade().ok_or(OriginIssue::Changed)?.studio();
                    if !scene_dispatch::same_project(
                        &root,
                        lab.as_deref(),
                        caller.as_ref(),
                        active.as_ref().map(|s| (s.paths.root.as_path(), s)),
                    ) {
                        return Err(OriginIssue::Changed);
                    }
                    if lab.is_some() && !marked_origin(&root, &requested) {
                        return Err(OriginIssue::Unsupported);
                    }
                    requested.preview(&root)
                })
                .await;
            let _ = this.update(cx, |app, cx| {
                if !Arc::ptr_eq(&session, &app.editor.keys)
                    || !app
                        .editor
                        .repo_browser
                        .origin
                        .pending
                        .as_ref()
                        .is_some_and(|pending| Arc::ptr_eq(&ticket, pending))
                {
                    return;
                }
                let visible = bound(app, &owner, &plan);
                let preview = &mut app.editor.repo_browser.origin;
                preview.pending = None;
                if visible {
                    preview.last = Some((owner, plan, Instant::now(), receipt));
                }
                cx.notify();
            });
        })
        .detach();
    }
}

fn marked_origin(root: &std::path::Path, plan: &OriginReview) -> bool {
    use sha2::{Digest, Sha256};
    let Some(parent) = root.parent() else {
        return false;
    };
    let expected = format!("file://{}", parent.join("origin.git").display());
    root.join(".mags-disposable")
        .symlink_metadata()
        .is_ok_and(|m| m.is_file())
        && !root.join("ProjectSettings").exists()
        && root
            .join(".git/mags-origin-preview")
            .symlink_metadata()
            .is_ok_and(|m| m.is_file())
        && plan.origin_id == format!("{:x}", Sha256::digest(expected.as_bytes()))
}

#[cfg(debug_assertions)]
pub(super) mod check;

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn local_preview_never_promises_transfer_or_linear_history_on_unverified_tips() {
        let snapshot = |linear_ahead| OriginSnapshot {
            tip: "a".repeat(40),
            linear_ahead,
            recent: vec![],
        };
        assert_eq!(summary(&snapshot(Some(0))), "Origin matched the cached ref");
        assert_eq!(summary(&snapshot(Some(1))), "1 new commit at origin");
        assert_eq!(summary(&snapshot(Some(2))), "2 new commits at origin");
        assert_eq!(
            summary(&snapshot(None)),
            "Tips differ. Linear history could not be verified."
        );
    }
    #[test]
    fn leaving_transfer_or_invalidating_the_repo_retires_the_pressed_button() {
        for leave in [true, false] {
            let mut b = Browser::default();
            b.select(4, 0);
            b.origin.pending = Some(Arc::new(()));
            if leave {
                b.select(0, 0);
            } else {
                b.invalidate();
            }
            assert!(b.origin.pending.is_none() && b.origin.last.is_none());
        }
    }
}
