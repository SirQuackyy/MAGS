//! Review only the executable checks returned by Studio::checked_merge_target.
//! A successful queue check on its own says nothing about compilation.
use super::*;
use studio_core::engine::{CheckedMerge, CheckedRun, QuickCompileHistory};

mod history;
#[cfg(all(debug_assertions, feature = "quick-compile-lab"))]
pub(super) mod active;

#[cfg(debug_assertions)]
pub(super) mod sample;
#[cfg(debug_assertions)]
pub(super) mod archived;

// Rendering consumes only an immutable view. An archived display cannot
// construct a CheckedMerge or supply a target to a decision handler.
#[derive(Clone, Copy)]
struct Display<'a> {
    checked_ms: i64,
    base: &'a str,
    head: &'a str,
    checks: &'a [CheckedRun],
}

impl<'a> Display<'a> {
    fn current(target: &'a CheckedMerge, _review: &'a ReviewUi) -> Self {
        let checks = target.checks.as_slice();
        #[cfg(debug_assertions)]
        let checks = _review.receipt_sample.as_ref()
            .map_or(checks, |s| s.rows(target, _review.generation));
        Self { checked_ms: target.checked_ms, base: &target.base, head: &target.head, checks }
    }

    fn for_review(review: &'a ReviewUi) -> Option<Self> {
        #[cfg(debug_assertions)]
        if let Some(archive) = &review.archived_receipt {
            return archive.display(review);
        }
        let target = review.target.as_ref()?.as_ref().ok()?;
        Some(Self::current(target, review))
    }
}

fn label(run: &CheckedRun) -> String {
    if run.stage == "Compile" && run.result == "Passed" {
        "Compile passed".into()
    } else {
        format!("{} · {}", run.stage, run.result)
    }
}

fn details(head: &str, run: &CheckedRun) -> String {
    let mut text = format!(
        "{}\nCandidate {}\nEditor SHA-256  {}\nLog SHA-256  {}",
        label(run),
        head,
        run.editor_sha256,
        run.log_sha256,
    );
    if let Some(sha) = &run.results_sha256 {
        text.push_str(&format!("\nResults SHA-256  {sha}"));
    }
    text
}

/// A selection always refers to one rendered check, even when multiple runs
/// of the same stage have identical labels. Never key an action by row alone.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Selection {
    generation: u64,
    checked_ms: i64,
    base: String,
    head: String,
    pub(super) index: usize,
    run: CheckedRun,
    previous: Option<QuickCompileHistory>,
}

fn previous<'a>(review: &'a ReviewUi, index: usize, run: &CheckedRun) -> Option<&'a QuickCompileHistory> {
    if !review.quick || review.range.is_some() || run.stage != "Compile" || run.result != "Passed" {
        return None;
    }
    let checked = review.target.as_ref()?.as_ref().ok()?;
    if checked.checks.get(index)? != run {
        return None;
    }
    review.previous_compile.as_ref()
}

impl Selection {
    fn description(&self) -> String {
        let mut text = format!("{}\nProject {}", details(&self.head, &self.run), self.base);
        if let Some(prior) = &self.previous {
            text.push_str("\n\n");
            text.push_str(&history::details(prior));
        }
        text
    }

    fn current(
        &self,
        generation: u64,
        checked_ms: i64,
        base: &str,
        head: &str,
        checks: &[CheckedRun],
    ) -> bool {
        self.generation == generation
            && self.checked_ms == checked_ms
            && self.base == base
            && self.head == head
            && checks.get(self.index) == Some(&self.run)
    }

    fn available(&self, review: &ReviewUi) -> bool {
        let Some(target) = Display::for_review(review) else {
            return false;
        };
        !review.busy
            && !review.rechecking
            && !review.confirm_discard
            && review.confirm_revert.is_none()
            && matches!(&review.diff, Load::Ready(diff) if diff.head == self.head && diff.base == self.base)
            && self.previous.as_ref() == previous(review, self.index, &self.run)
            && self.current(
                review.generation,
                target.checked_ms,
                target.base,
                target.head,
                target.checks,
            )
    }

    fn handle(&self, app: &mut StudioApp, copy: bool, cx: &mut Context<StudioApp>) {
        let (Some(studio), Some(review)) = (app.backend.studio(), app.diff_review.as_mut()) else {
            return;
        };
        if !review.owner.ptr_eq(&Arc::downgrade(&studio)) || !self.available(review) {
            return;
        }
        let expanded = review.inspected_run.as_ref() == Some(self);
        if copy {
            if expanded {
                let text = self.description();
                cx.write_to_clipboard(gpui::ClipboardItem::new_string(text));
            }
        } else {
            review.inspected_run = (!expanded).then(|| self.clone());
            cx.notify();
        }
    }
}

pub(super) fn badges(
    target: &CheckedMerge,
    review: &ReviewUi,
    cx: &mut Context<StudioApp>,
) -> gpui::Div {
    badge_rows(Display::current(target, review), review, cx)
}

fn badge_rows(target: Display<'_>, review: &ReviewUi, cx: &mut Context<StudioApp>) -> gpui::Div {
    let mut strip = div().min_w_0().flex().flex_wrap().items_center().gap_1();
    let runs = target.checks;
    if runs.is_empty() {
        return strip.child(
            chip("No compile check", MUTED)
                .id("review-no-compile")
                .tooltip(crate::app::perf::tip(
                    "The queue checked the changes. This review did not require a compile run.",
                )),
        );
    }
    for (index, run) in runs.iter().enumerate() {
        let selected = Selection {
            generation: review.generation,
            checked_ms: target.checked_ms,
            base: target.base.to_owned(),
            head: target.head.to_owned(),
            index,
            run: run.clone(),
            previous: previous(review, index, run).cloned(),
        };
        let active = review.inspected_run.as_ref() == Some(&selected);
        let arrow = if active { "▴" } else { "▾" };
        let badge = chip(format!("{}  {arrow}", label(run)), OK)
            .id(("review-receipt", index))
            .tooltip(crate::app::perf::tip(selected.description()));
        if let Some(prior) = &selected.previous {
            let toggle = selected.clone();
            let earlier = chip(history::label(prior), WARN)
                .id(("review-previous", index))
                .tooltip(crate::app::perf::tip(history::details(prior)));
            #[cfg(all(debug_assertions, feature = "quick-compile-lab"))]
            let earlier = sample::mark(review, "rv-previous", Some(&history::label(prior)), earlier);
            strip = strip.child(earlier.when(selected.available(review), |d| d.cursor_pointer()
                    .hover(|s| s.bg(rgb(PANEL2)))
                    .on_click(cx.listener(move |app, _, _, cx| toggle.handle(app, false, cx)))));
        }
        #[cfg(debug_assertions)]
        let badge = sample::mark(review, "rv-receipt", Some(&label(run)), badge);
        strip = strip.child(if selected.available(review) {
            badge
                .cursor_pointer()
                .hover(|s| s.bg(rgb(PANEL2)))
                .on_click(cx.listener(move |app, _, _, cx| selected.handle(app, false, cx)))
        } else {
            badge
        });
    }
    strip
}

fn digest_row(_review: &ReviewUi, id: &'static str, title: &'static str, value: &str) -> gpui::Div {
    let digest = div().id(id).min_w_0().flex_1().truncate()
        .text_color(rgb(TEXT))
        .tooltip(crate::app::perf::tip(value.to_owned()))
        .child(value.to_owned());
    #[cfg(debug_assertions)]
    let digest = sample::mark(_review, id, Some(value), digest);
    div()
        .min_w_0()
        .flex()
        .items_center()
        .gap_2()
        .child(
            div()
                .w(px(92.))
                .flex_shrink_0()
                .text_color(rgb(MUTED))
                .child(title),
        )
        .child(digest)
}

pub(super) fn expanded(
    target: &CheckedMerge,
    review: &ReviewUi,
    cx: &mut Context<StudioApp>,
) -> Option<gpui::Div> {
    expanded_rows(Display::current(target, review), review, cx)
}

fn expanded_rows(target: Display<'_>, review: &ReviewUi, cx: &mut Context<StudioApp>) -> Option<gpui::Div> {
    let chosen = review
        .inspected_run
        .as_ref()
        .filter(|s| s.available(review))?;
    let run = target.checks.get(chosen.index)?;
    let copy = chosen.clone();
    let close = chosen.clone();
    let hide = button("receipt-collapse","Hide",MUTED);
    #[cfg(debug_assertions)]
    let hide = sample::mark(review, "rv-receipt-hide", None, hide);
    Some(div().w_full().min_w_0().flex().flex_col().gap_1().p_2().rounded_md().bg(rgb(PANEL))
        .child(div().flex().items_center().flex_wrap().gap_2()
            .child(div().flex_1().min_w_0().truncate().font_weight(gpui::FontWeight::SEMIBOLD)
                .text_color(rgb(TEXT)).child(format!("{} receipt", run.stage)))
            .child(button("receipt-copy","Copy details",ACCENT)
                .tooltip(crate::app::perf::tip("Copy the result, exact revisions and file hashes. Excludes paths and log contents."))
                .on_click(cx.listener(move |app,_,_,cx|copy.handle(app,true,cx))))
            .child(hide
                .on_click(cx.listener(move |app,_,_,cx|close.handle(app,false,cx)))))
        .child(digest_row(review, "receipt-project","Project",target.base))
        .child(digest_row(review, "receipt-head","Candidate",target.head))
        .child(digest_row(review, "receipt-editor","Editor SHA-256",&run.editor_sha256))
        .child(digest_row(review, "receipt-log","Log SHA-256",&run.log_sha256))
        .when_some(run.results_sha256.as_deref(),|p,sha|p.child(digest_row(review, "receipt-results","Test SHA-256",sha)))
        .when_some(chosen.previous.as_ref(), |panel, prior| {
            let panel = panel.child(div().pt_1().border_t_1().border_color(rgb(BORDER))
                .text_color(rgb(WARN)).child(history::label(prior)));
            match prior {
                QuickCompileHistory::Rejected { head, log_sha256, .. } => panel
                    .child(digest_row(review, "receipt-failed", "Rejected", head))
                    .child(digest_row(review, "receipt-failed-log", "Prior log SHA", log_sha256)),
                QuickCompileHistory::Unavailable => panel.child(div()
                    .text_color(rgb(MUTED)).child(history::details(prior))),
            }
        }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn badges_distinguish_compile_and_test_results_and_identify_their_logs() {
        let mut run = CheckedRun {
            stage: "Compile".into(),
            result: "Passed".into(),
            editor_sha256: "a".repeat(64),
            log_sha256: "b".repeat(64),
            results_sha256: None,
        };
        let head = "c".repeat(40);
        assert_eq!(label(&run), "Compile passed");
        let text = details(&head, &run);
        assert!(text.contains(&head));
        assert!(text.contains(&run.editor_sha256));
        assert!(text.contains(&run.log_sha256));
        assert!(!text.contains("Results"));
        for stage in ["EditMode", "PlayMode"] {
            run.stage = stage.into();
            run.result = "12 passed".into();
            run.results_sha256 = Some("d".repeat(64));
            assert_eq!(label(&run), format!("{stage} · 12 passed"));
            assert!(details(&head, &run).contains(&"d".repeat(64)));
        }
    }

    #[test]
    fn inspector_pins_the_painted_attempt_and_its_position_even_when_labels_match() {
        let run = CheckedRun {
            stage: "Compile".into(),
            result: "Passed".into(),
            editor_sha256: "a".repeat(64),
            log_sha256: "b".repeat(64),
            results_sha256: None,
        };
        let selected = Selection {
            generation: 9,
            checked_ms: 34,
            base: "base".into(),
            head: "checked".into(),
            index: 1,
            run: run.clone(),
            previous: None,
        };
        let mut with_prior = selected.clone();
        with_prior.previous = Some(QuickCompileHistory::Rejected {
            head: "previous".into(),
            diagnostic: "CS0103".into(),
            log_sha256: "c".repeat(64),
        });
        assert_ne!(selected, with_prior);
        assert!(!selected.description().contains("CS0103"));
        let text = with_prior.description();
        assert!(text.contains("Candidate checked") && text.contains("Rejected revision previous"));
        assert!(text.contains("Compile passed") && text.contains("Earlier compile rejected · CS0103"));
        assert!(text.contains(&"b".repeat(64)) && text.contains(&"c".repeat(64)));
        let mut rows = vec![run.clone(), run];
        assert!(selected.current(9, 34, "base", "checked", &rows));
        assert!(!selected.current(10, 34, "base", "checked", &rows));
        assert!(!selected.current(9, 35, "base", "checked", &rows));
        assert!(!selected.current(9, 34, "moved", "checked", &rows));
        assert!(!selected.current(9, 34, "base", "other", &rows));
        assert!(!selected.current(9, 34, "base", "checked", &rows[..1]));
        rows[1].log_sha256 = "c".repeat(64);
        assert!(!selected.current(9, 34, "base", "checked", &rows));
        rows.reverse();
        assert!(selected.current(9, 34, "base", "checked", &rows));
    }
}
