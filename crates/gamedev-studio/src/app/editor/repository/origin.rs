//! Ordinary Git tracking refs are independent of checkpoints, LFS and save
//! points. A preview only inspects an explicitly selected local bare origin.
mod changes;
use super::*;
use std::sync::Weak;
use studio_core::{
    engine::Studio,
    gitops::inspection::{OriginIssue, OriginReview, OriginSnapshot},
};

type Owner = Option<Weak<Studio>>;

#[derive(Default)]
pub(super) struct Preview {
    generation: Arc<()>,
    pending: Option<Arc<()>>,
    page: usize,
    last: Option<(
        Owner,
        OriginReview,
        Instant,
        Result<OriginSnapshot, OriginIssue>,
    )>,
    #[cfg(debug_assertions)]
    painted: std::rc::Rc<std::cell::RefCell<Option<(gpui::Bounds<gpui::Pixels>, Value)>>>,
    #[cfg(debug_assertions)]
    refresh_bounds: std::rc::Rc<std::cell::Cell<Option<gpui::Bounds<gpui::Pixels>>>>,
    #[cfg(debug_assertions)]
    change_paint: std::rc::Rc<std::cell::RefCell<Option<(Arc<()>, Value)>>>,
}

// A matching branch and HEAD alone do not identify a displayed action.
// Reopening Transfer or refreshing an unchanged checkout retires old input.
#[derive(Clone)]
struct Ticket {
    rendered: Arc<()>,
    checked: Instant,
}

impl Preview {
    fn ticket(&self, checked: Option<Instant>, refreshing: bool) -> Option<Ticket> {
        if refreshing || self.pending.is_some() {
            return None;
        }
        Some(Ticket {
            rendered: self.generation.clone(),
            checked: checked?,
        })
    }

    fn reserve(&mut self, ticket: &Ticket, checked: Option<Instant>, refreshing: bool) -> bool {
        if refreshing
            || checked != Some(ticket.checked)
            || self.pending.is_some()
            || !Arc::ptr_eq(&self.generation, &ticket.rendered)
        {
            return false;
        }
        self.generation = Arc::new(());
        self.pending = Some(ticket.rendered.clone());
        self.last = None;
        self.page = 0;
        true
    }

    fn finish(&mut self, ticket: &Ticket, checked: Option<Instant>, refreshing: bool) -> bool {
        // A stale reply must never release a newer read or become the receipt
        // of a local check that completed while the bare origin was open.
        if !self
            .pending
            .as_ref()
            .is_some_and(|p| Arc::ptr_eq(p, &ticket.rendered))
        {
            return false;
        }
        self.pending = None;
        !refreshing && checked == Some(ticket.checked)
    }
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
        let Some(ticket) = state.ticket(e.repo_checked, e.repo_pending) else {
            return panel.child(label("Checking the local branch. Origin preview paused."));
        };
        let result = state
            .last
            .as_ref()
            .filter(|(owner, shown, _, _)| bound(self, owner, shown));
        let owner = self.backend.studio().as_ref().map(Arc::downgrade);
        if bound(self, &owner, plan) {
            let title = if result.is_some() {
                "Recheck origin"
            } else {
                "Preview origin and Pull"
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
                    s.preview_local_origin(shown.clone(), owner.clone(), ticket.clone(), cx);
                }));
            #[cfg(debug_assertions)]
            let action = state.measure(action, plan, result.and_then(|v| v.3.as_ref().ok()));
            panel = panel.child(row().child(action).child(label(origin).truncate()));
        } else {
            panel = panel.child(label("Waiting for the active branch check…"));
        }
        let Some((_, _, at, receipt)) = result else {
            return panel.child(label(
                "Inspect Fetch and fast-forward Pull   ·   No transfer or checkout",
            ));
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
        let project = e
            .link
            .as_ref()
            .and_then(|link| link.root.file_name())
            .and_then(|name| name.to_str())
            .filter(|name| !name.chars().any(char::is_control))
            .unwrap_or("Project");
        let identity = format!(
            "Project   {project}\nProject path SHA-256   {}\nBranch   refs/heads/{}\nCheckout   {}\nCached   {}\nOrigin   {}\nOrigin URL SHA-256   {}\nOnly a fast-forward is modelled. No merge, rebase, submodule checkout or archive update.",
            plan.project_fingerprint(), plan.branch, plan.local, plan.cached, snapshot.tip, plan.origin_id,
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
                    .truncate()
                    .tooltip(crate::app::perf::tip(identity))
                    .child(format!(
                        "Pull   ·   {project} / {}   ·   HEAD {}    →    Origin {}",
                        plan.branch,
                        short(&plan.local),
                        short(&snapshot.tip)
                    )),
            );
        panel = panel.child(self.origin_changes(plan, snapshot, *at, cx));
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

    fn preview_local_origin(
        &mut self,
        plan: OriginReview,
        owner: Owner,
        ticket: Ticket,
        cx: &mut Context<Self>,
    ) {
        if !bound(self, &owner, &plan) || !self.editor_unobstructed() {
            return;
        }
        let e = &mut self.editor;
        if e.capture || e.drag.is_some() || e.camera_drag.is_some() {
            return;
        }
        let Some(root) = e.link.as_ref().map(|link| link.root.clone()) else {
            return;
        };
        if !e
            .repo_browser
            .origin
            .reserve(&ticket, e.repo_checked, e.repo_pending)
        {
            return;
        }
        let session = e.keys.clone();
        let lab = e.lab.clone();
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
                if !Arc::ptr_eq(&session, &app.editor.keys) {
                    return;
                }
                let visible = bound(app, &owner, &plan);
                let e = &mut app.editor;
                if e.repo_browser
                    .origin
                    .finish(&ticket, e.repo_checked, e.repo_pending)
                    && visible
                {
                    e.repo_browser.origin.last = Some((owner, plan, Instant::now(), receipt));
                }
                cx.notify();
            });
        })
        .detach();
    }
}

fn marked_origin(root: &std::path::Path, plan: &OriginReview) -> bool {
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
        && plan.origin_id == studio_core::golden::sha256_hex(expected.as_bytes())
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
            changes: None,
            pull: None,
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
    fn old_input_cannot_start_an_origin_read_after_reopen_or_an_equal_status_refresh() {
        let at = Instant::now();
        let later = at + Duration::from_millis(1);
        let mut p = Preview::default();
        let shown = p.ticket(Some(at), false).unwrap();
        assert!(p.ticket(None, false).is_none());
        assert!(p.ticket(Some(at), true).is_none());
        assert!(!p.reserve(&shown, None, false));
        assert!(!p.reserve(&shown, Some(at), true));
        assert!(!p.reserve(&shown, Some(later), false));
        assert!(p.reserve(&shown, Some(at), false));
        assert!(p.finish(&shown, Some(at), false));
        assert!(
            !p.reserve(&shown, Some(at), false),
            "cannot reuse a consumed button"
        );
        let current = p.ticket(Some(at), false).unwrap();
        p = Preview::default();
        assert!(
            !p.reserve(&current, Some(at), false),
            "same data after leaving and returning"
        );
    }

    #[test]
    fn pending_or_completed_recheck_retires_old_receipt_even_if_the_checkout_matches() {
        let at = Instant::now();
        for (checked, refreshing) in [
            (None, false),
            (Some(at), true),
            (Some(at + Duration::from_millis(1)), false),
        ] {
            let mut p = Preview::default();
            let shown = p.ticket(Some(at), false).unwrap();
            assert!(p.reserve(&shown, Some(at), false));
            assert!(!p.finish(&shown, checked, refreshing));
            assert!(p.pending.is_none() && p.last.is_none());
        }
    }

    #[test]
    fn a_retired_reply_cannot_satisfy_or_unlock_a_new_read_on_the_same_branch() {
        let at = Some(Instant::now());
        let mut b = Browser::default();
        b.select(4, 0);
        let first = b.origin.ticket(at, false).unwrap();
        assert!(b.origin.reserve(&first, at, false));
        b.invalidate();
        let second = b.origin.ticket(at, false).unwrap();
        assert!(b.origin.reserve(&second, at, false));
        assert!(!b.origin.finish(&first, at, false));
        assert!(b.origin.ticket(at, false).is_none());
        assert!(b.origin.finish(&second, at, false));
        assert!(!b.origin.finish(&second, at, false));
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
