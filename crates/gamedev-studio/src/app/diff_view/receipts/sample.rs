//! A presentation-only sample for the native, disconnected review replay.
//! The Studio target and its verification record always retain zero executable
//! checks. No sample row can participate in Apply, Merge, Recheck or Revert.
use super::*;
use anyhow::{ensure, Result};
use serde_json::{json, Value};
use std::{cell::RefCell, rc::Rc};

pub(super) type Hits = Rc<RefCell<HashMap<&'static str, Bounds<Pixels>>>>;
pub(super) type Labels = Rc<RefCell<HashMap<&'static str, String>>>;

pub(in crate::app::diff_view) struct Sample {
    target: CheckedMerge,
    generation: u64,
    run: CheckedRun,
    frozen: Option<Selection>,
    hits: Hits,
    painted: Labels,
}

impl Sample {
    pub(super) fn rows(&self, target: &CheckedMerge, generation: u64) -> &[CheckedRun] {
        if target == &self.target && generation == self.generation {
            std::slice::from_ref(&self.run)
        } else {
            &[]
        }
    }

    pub(in crate::app::diff_view) fn trace(&self, review: &ReviewUi) -> Value {
        json!({"synthetic":true, "generation":self.generation,
            "painted":std::mem::take(&mut *self.painted.borrow_mut()),
            "armed":matches!(&review.target,Some(Ok(t)) if self.rows(t,review.generation).len()==1)})
    }
}

pub(super) fn mark(
    review: &ReviewUi,
    id: &'static str,
    value: Option<&str>,
    view: Stateful<gpui::Div>,
) -> Stateful<gpui::Div> {
    let (labels, hits) = match (&review.receipt_sample, &review.archived_receipt) {
        (Some(sample), None) => (sample.painted.clone(), sample.hits.clone()),
        (None, Some(archive)) => (archive.painted.clone(), archive.hits.clone()),
        #[cfg(feature = "quick-compile-lab")]
        (None, None) if review.active_probe.is_some() => {
            let probe = review.active_probe.as_ref().unwrap();
            (probe.painted.clone(), probe.hits.clone())
        }
        _ => return view,
    };
    let value = value.map(str::to_owned);
    view.relative().child(
        canvas(
            |_, _, _| {},
            move |bounds, _, window, _| {
                if bounds.size.width > px(8.)
                    && bounds.size.height > px(8.)
                    && window.content_mask().bounds.contains(&bounds.center())
                {
                    hits.borrow_mut().insert(id, bounds);
                    if let Some(text) = &value {
                        labels.borrow_mut().insert(id, text.clone());
                    }
                }
            },
        )
        .absolute()
        .top_0()
        .left_0()
        .size_full(),
    )
}

impl StudioApp {
    pub(in crate::app) fn begin_receipt_sample(&mut self, target: &CheckedMerge) -> Result<()> {
        let studio = self
            .backend
            .studio()
            .ok_or_else(|| anyhow::anyhow!("no lab owner"))?;
        let root = &studio.paths.root;
        ensure!(root
            .parent()
            .and_then(|parent| self.receipt_lab_window(parent))
            .is_some());
        let r = self
            .diff_review
            .as_mut()
            .ok_or_else(|| anyhow::anyhow!("no review"))?;
        ensure!(
            std::env::var("MAGS_CHECK_INPUT").as_deref() == Ok("merge-recheck")
                && std::env::var("MAGS_REVIEW_SCENARIO").as_deref() == Ok("receipt")
                && root.join(".mags-disposable").is_file()
                && !root.join("ProjectSettings").exists()
                && r.owner.ptr_eq(&Arc::downgrade(&studio))
                && !r.quick
                && r.range.is_none()
                && r.receipt_sample.is_none()
                && target.checks.is_empty()
                && target == &studio.checked_merge_target(&r.idea)?
        );
        let sha = studio_core::golden::sha256_hex;
        r.receipt_sample = Some(Sample {
            target: target.clone(),
            generation: r.generation,
            run: CheckedRun {
                stage: "Compile".into(),
                result: "Simulated".into(),
                editor_sha256: sha(b"MAGS sample only. No Unity Editor.\n"),
                log_sha256: sha(
                    format!("Offline sample\n{}\n{}\n", target.base, target.head).as_bytes(),
                ),
                results_sha256: None,
            },
            frozen: None,
            hits: self.editor.lab_targets.clone(),
            painted: Default::default(),
        });
        r.title = "Simulated compile receipt · no Unity run".into();
        r.can_revert = false;
        Ok(())
    }

    pub(in crate::app) fn clear_receipt_paint(&self) {
        if let Some(sample) = self
            .diff_review
            .as_ref()
            .and_then(|r| r.receipt_sample.as_ref())
        {
            sample.painted.borrow_mut().clear();
        }
    }

    pub(in crate::app) fn freeze_receipt_sample(&mut self) -> Result<()> {
        let r = self
            .diff_review
            .as_mut()
            .ok_or_else(|| anyhow::anyhow!("review closed"))?;
        let selected = r
            .inspected_run
            .clone()
            .ok_or_else(|| anyhow::anyhow!("no expanded receipt"))?;
        ensure!(selected.available(r));
        let sample = r
            .receipt_sample
            .as_mut()
            .ok_or_else(|| anyhow::anyhow!("no sample"))?;
        ensure!(sample.frozen.replace(selected).is_none());
        Ok(())
    }

    // A direct late callback is separate from the measured GPUI clicks. No
    // copy or decision is attempted. It must fail against the reloaded diff.
    pub(in crate::app) fn refuse_frozen_receipt(&mut self, cx: &mut Context<Self>) -> Result<()> {
        let r = self
            .diff_review
            .as_mut()
            .ok_or_else(|| anyhow::anyhow!("review closed"))?;
        let frozen = r
            .receipt_sample
            .as_mut()
            .and_then(|s| s.frozen.take())
            .ok_or_else(|| anyhow::anyhow!("no old selection"))?;
        ensure!(
            r.inspected_run.is_none()
                && r.generation != frozen.generation
                && matches!(&r.target, Some(Err(_)))
                && matches!(&r.diff, Load::Ready(d) if d.head != frozen.head)
                && !frozen.available(r)
        );
        frozen.handle(self, false, cx);
        ensure!(self
            .diff_review
            .as_ref()
            .is_some_and(|r| r.inspected_run.is_none()));
        Ok(())
    }
}
