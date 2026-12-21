//! Two independent committed versions. An overlap is not a merge result.
use super::*;
use studio_core::gitops::inspection::{Divergence, ForkPath};

fn classification(file: &ForkPath) -> &'static str {
    if file.different_edits() {
        "Different edits"
    } else if file.origin == file.local {
        "Same result"
    } else if file.origin == file.base {
        "Local only"
    } else {
        "Origin only"
    }
}

fn delta(base: &Option<(i32, String)>, side: &Option<(i32, String)>) -> &'static str {
    match (base, side) {
        (a, b) if a == b => "unchanged",
        (None, Some(_)) => "added",
        (_, None) => "deleted",
        (Some((_, old)), Some((_, new))) if old == new => "mode changed",
        _ => "modified",
    }
}

impl StudioApp {
    pub(super) fn origin_fork(
        &self,
        mut panel: Div,
        fork: &Divergence,
        at: Instant,
        cx: &mut Context<Self>,
    ) -> Div {
        let count = fork.paths.len();
        let overlap = fork.paths.iter().filter(|p| p.different_edits()).count();
        let title = format!(
            "Since {}   ·   Local +{}   ·   Origin +{}",
            short(&fork.base),
            fork.local_commits,
            fork.origin_commits
        );
        panel = panel
            .child(label(title).text_color(rgb(0x9bc1ff)))
            .child(label(format!(
                "{count} paths   ·   {overlap} with different edits   ·   Commits only"
            )));
        if at.elapsed() > Duration::from_secs(15) {
            panel = panel.child(
                label("Previous comparison. Recheck origin to refresh.").text_color(rgb(AMBER)),
            );
        }
        let start = self.editor.repo_browser.origin.page * PAGE_SIZE;
        for (n, file) in fork.paths.iter().enumerate().skip(start).take(PAGE_SIZE) {
            let sides = format!(
                "Local {}   ·   Origin {}",
                delta(&file.base, &file.local),
                delta(&file.base, &file.origin)
            );
            let title = format!("{}   ·   {}", classification(file), file.path);
            let mut description = format!(
                "{}\nBase commit   {}\nBase   {}\nLocal   {}\nOrigin   {}\n{}",
                file.path,
                fork.base,
                proof(&file.base),
                proof(&file.local),
                proof(&file.origin),
                excluded(file.risk.file)
            );
            if let Some(other) = file.risk.companion {
                description.push_str(&format!("\nUnity companion   {}", excluded(other)));
            }
            let local = file.risk.file != LocalRisk::NoReportedChange
                || file
                    .risk
                    .companion
                    .is_some_and(|r| r != LocalRisk::NoReportedChange);
            let line = col()
                .gap_1()
                .flex_none()
                .child(
                    div()
                        .id(("origin-fork-path", n))
                        .truncate()
                        .tooltip(crate::app::perf::tip(description))
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(title.clone())
                        .when(file.different_edits(), |v| v.text_color(rgb(AMBER))),
                )
                .child(label(sides.clone()))
                .when(local, |v| {
                    v.child(
                        label("Check uncommitted files and metadata separately")
                            .text_color(rgb(AMBER)),
                    )
                });
            #[cfg(debug_assertions)]
            let line = if count == 1 && std::env::var("MAGS_ORIGIN_FORK").as_deref() == Ok("1") {
                self.editor.repo_browser.origin.measure_change(line,json!({"title":title,"evidence":sides,
                    "base":fork.base,"before":file.base,"local":file.local,"origin":file.origin,
                    "localCommits":fork.local_commits,"originCommits":fork.origin_commits,"count":count,
                    "warn":file.different_edits(),"uncommitted":local}))
            } else {
                line
            };
            panel = panel.child(line);
        }
        panel = self.origin_pages(panel, count.div_ceil(PAGE_SIZE).max(1), at, cx);
        panel.child(label(
            "Resolve in Git. This comparison does not predict merge conflicts.",
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn mode_change_is_distinct_from_a_replacement_and_a_deletion() {
        let same = Some((0o100644, "a".repeat(40)));
        let exec = Some((0o100755, "a".repeat(40)));
        assert_eq!(delta(&same, &exec), "mode changed");
        assert_eq!(delta(&same, &same), "unchanged");
        assert_eq!(delta(&same, &None), "deleted");
        assert_eq!(delta(&None, &same), "added");
        assert_eq!(delta(&same, &Some((0o100644, "b".repeat(40)))), "modified");
    }
}
