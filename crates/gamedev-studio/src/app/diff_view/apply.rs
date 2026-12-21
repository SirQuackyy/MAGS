//! Apply the exact target that was painted. Verification can read the entire
//! Editor executable several times, so keep it and the Git work off GPUI.
use super::*;
use studio_core::engine::CheckedMerge;

fn same_review<T: Eq>(
    shown: &T,
    target: Option<&T>,
    generation: u64,
    current: u64,
    owned: bool,
) -> bool {
    owned && generation == current && target == Some(shown)
}

impl StudioApp {
    pub(super) fn apply_review(
        &mut self,
        generation: u64,
        shown: CheckedMerge,
        cx: &mut Context<Self>,
    ) {
        let (Some(r), Some(studio)) = (self.diff_review.as_mut(), self.backend.studio()) else {
            return;
        };
        if !same_review(
            &shown,
            r.target.as_ref().and_then(|t| t.as_ref().ok()),
            generation,
            r.generation,
            r.owner.ptr_eq(&Arc::downgrade(&studio)),
        ) || r.confirm_discard
            || r.confirm_revert.is_some()
            || r.busy
            || r.rechecking
            || r.range.is_some()
            || r.discard_error.is_some()
            || self
                .model
                .ideas
                .get(&r.idea)
                .is_some_and(|v| v.discarded || v.merged_commit.is_some() || v.merge_revert.is_some())
            || !matches!(&r.diff,Load::Ready(d) if !d.files.is_empty() && d.head==shown.head && d.base==shown.base)
        {
            return;
        }
        #[cfg(debug_assertions)]
        if r.receipt_sample.is_some() || r.archived_receipt.is_some() {
            return;
        }
        r.busy = true;
        r.applying = true;
        #[cfg(debug_assertions)]
        if std::env::var("MAGS_CHECK_INPUT").as_deref() == Ok("merge-recheck") {
            println!("MAGS_REVIEW_SUBMITTED {generation}");
        }
        r.inspected_run = None;
        let idea = r.idea.clone();
        let worker = studio.clone();
        let id = idea.clone();
        let target = shown.clone();
        let task = self.backend.rt.spawn_blocking(move || {
            let outcome = worker
                .merge_reviewed_target(&id, &target)
                .map(|_| worker.main_merge_commit(&id))
                .map_err(|error| {
                    let retryable = worker.can_recheck_finished_merge(&id).is_ok()
                        && worker.checked_merge_target(&id).is_err();
                    (error.to_string(), retryable)
                });
            let dirty = studio_core::bootstrap::uncommitted_changes(&worker.paths.root);
            (outcome, dirty)
        });
        cx.notify();
        cx.spawn(async move |this, cx| {
            let outcome = task.await;
            let _ = this.update(cx, |app, cx| {
                if !app
                    .backend
                    .studio()
                    .is_some_and(|s| Arc::ptr_eq(&s, &studio))
                {
                    return;
                }
                let Some(r) = app.diff_review.as_mut() else {
                    return;
                };
                if !r.busy
                    || !r.applying
                    || r.idea != idea
                    || !same_review(
                        &shown,
                        r.target.as_ref().and_then(|t| t.as_ref().ok()),
                        generation,
                        r.generation,
                        r.owner.ptr_eq(&Arc::downgrade(&studio)),
                    )
                {
                    return;
                }
                r.applying = false;
                r.busy = false;
                match outcome {
                    Ok((Ok(commit), dirty)) => {
                        app.uncommitted = dirty;
                        if r.upgrade {
                            app.backend.reconfigure_unity();
                        }
                        app.model.ideas.entry(idea).or_default().merged_commit = commit;
                        app.diff_review = None;
                    }
                    Ok((Err((message, retryable)), dirty)) => {
                        app.uncommitted = dirty;
                        r.retryable = retryable;
                        r.target = Some(Err(message));
                    }
                    Err(_) => {
                        // The worker may have advanced the branch. Never repeat it.
                        r.retryable = false;
                        r.target = Some(Err(
                            "Merge outcome unknown. Check project history and refresh this review."
                                .into(),
                        ));
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn apply_is_bound_to_one_owner_generation_and_receipt() {
        // Use the same equality gate without fabricating an engine receipt.
        let t = ("feature", "main", "base", "head", 4, "compile-log");
        assert!(same_review(&t, Some(&t), 4, 4, true));
        assert!(!same_review(&t, Some(&t), 4, 4, false));
        assert!(!same_review(&t, Some(&t), 4, 5, true));
        assert!(!same_review(&t, None, 4, 4, true));
        for changed in [
            ("other", t.1, t.2, t.3, t.4, t.5),
            (t.0, "other", t.2, t.3, t.4, t.5),
            (t.0, t.1, "other", t.3, t.4, t.5),
            (t.0, t.1, t.2, "other", t.4, t.5),
            (t.0, t.1, t.2, t.3, 5, t.5),
            (t.0, t.1, t.2, t.3, t.4, "other"),
        ] {
            assert!(!same_review(&t, Some(&changed), 4, 4, true));
        }
    }
}
