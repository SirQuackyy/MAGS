//! Compare the local tracking ref with the checked bare branch. A Fetch
//! changes the object store and tracking ref independently of the checkout.
use super::*;

fn tracking_summary(snapshot: &OriginSnapshot) -> (String, bool) {
    match (snapshot.linear_ahead, &snapshot.tracking_files) {
        (Some(0), _) => (
            "The tracking ref already matches this origin tip.".into(),
            false,
        ),
        (Some(_), None) => (
            "The tracking ref would advance. The complete path list is unavailable.".into(),
            true,
        ),
        (None, _) => (
            "The tracking history could not be verified. Inspect the ref in Git.".into(),
            true,
        ),
        (Some(commits), Some(paths)) => {
            let deleted = paths.iter().filter(|file| file.after.is_none()).count();
            (
                format!(
                    "Tracking history   ·   +{commits}   ·   {} changed   ·   {deleted} removed",
                    paths.len()
                ),
                false,
            )
        }
    }
}

impl StudioApp {
    pub(in super::super) fn tracking_toggle(
        &self,
        at: Instant,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<Div> {
        let state = &self.editor.repo_browser.origin;
        let generation = state.generation.clone();
        let (page, tracking) = (state.page, state.tracking);
        let button = div()
            .id("preview-tracking-ref")
            .cursor_pointer()
            .text_color(rgb(ACCENT))
            .child(if tracking {
                "Back to Pull and Push"
            } else {
                "Fetch impact"
            })
            .on_click(cx.listener(move |app, _, w, cx| {
                if !available(app, w, &generation, tracking, page, at) {
                    return;
                }
                let shown = &mut app.editor.repo_browser.origin;
                shown.page = 0;
                shown.tracking = !tracking;
                cx.notify();
            }));
        #[cfg(debug_assertions)]
        let button = state.measure_tracking(button);
        button
    }

    pub(in super::super) fn tracking_paths(
        &self,
        plan: &OriginReview,
        snapshot: &OriginSnapshot,
        at: Instant,
        cx: &mut Context<Self>,
    ) -> Div {
        let mut panel = col().gap_1().flex_none();
        let (summary, caution) = tracking_summary(snapshot);
        panel = panel
            .child(label(format!(
                "Fetch   ·   origin/{}   ·   {} → {}",
                plan.branch,
                short(&plan.cached),
                short(&snapshot.tip)
            )))
            .child(label(summary).when(caution, |d| d.text_color(rgb(AMBER))))
            .child(label(
                "Tracking ref only. Files in the project and the index stay as they are.",
            ));
        if at.elapsed() > Duration::from_secs(15) {
            panel = panel.child(
                label("Previous observation. Recheck origin to refresh.").text_color(rgb(AMBER)),
            );
        }
        if let Some(files) = &snapshot.tracking_files {
            let start = self.editor.repo_browser.origin.page * PAGE_SIZE;
            for (index, file) in files.iter().enumerate().skip(start).take(PAGE_SIZE) {
                let evidence = format!(
                    "{}\nTracking ref   {}\nOrigin branch   {}\nCached file   {}\nOrigin file   {}",
                    file.path,
                    plan.cached,
                    snapshot.tip,
                    proof(&file.before),
                    proof(&file.after)
                );
                let title = format!("{}    {}", file.change, file.path);
                let line = div().child(
                    div()
                        .id(("tracking-path", index))
                        .truncate()
                        .tooltip(crate::app::perf::tip(evidence))
                        .child(title.clone()),
                );
                #[cfg(debug_assertions)]
                let line = if files.len() == 1
                    && std::env::var("MAGS_ORIGIN_TRACKING").as_deref() == Ok("1")
                {
                    self.editor.repo_browser.origin.measure_change(line,
                        json!({"title":title,"from":plan.cached,"to":snapshot.tip,
                               "before":file.before,"after":file.after,"commits":snapshot.linear_ahead,
                               "count":files.len(),"summary":tracking_summary(snapshot).0}))
                } else {
                    line
                };
                panel = panel.child(line);
            }
            panel = self.origin_pages(panel, files.len().div_ceil(PAGE_SIZE).max(1), at, cx);
        }
        panel.child(label("Preview of this branch only. No refs, objects, LFS files or checkpoints were transferred."))
    }
}
