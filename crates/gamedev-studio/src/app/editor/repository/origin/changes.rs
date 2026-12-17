//! A separate on-demand delta. Never overwrite the cached Transfer rows or
//! treat inspection of a bare sibling as a completed Fetch.
mod fork;
use super::*;
use studio_core::gitops::inspection::{LocalRisk, OriginChange};

const AMBER: u32 = 0xffbe75;
const PAGE_SIZE: usize = 4;

fn proof(entry: &Option<(i32, String)>) -> String {
    entry
        .as_ref()
        .map_or_else(|| "Absent".into(), |(mode, id)| format!("{mode:o}   {id}"))
}

fn excluded(risk: LocalRisk) -> &'static str {
    match risk {
        LocalRisk::NoReportedChange => "committed version only",
        LocalRisk::Staged => "staged edits excluded",
        LocalRisk::Working => "working edits excluded",
        LocalRisk::StagedAndWorking => "staged and working edits excluded",
        LocalRisk::Conflict => "conflict unresolved in checkout",
        LocalRisk::Untracked => "untracked file excluded",
        LocalRisk::Ignored => "ignored file excluded",
        LocalRisk::Unsupported | LocalRisk::Unknown => "local file state unknown",
    }
}

fn summary_line(change: &OriginChange, outgoing: bool) -> (String, bool) {
    let (mut risk, blocked) = if outgoing {
        let mut detail = format!("File — {}", excluded(change.risk.file));
        if let Some(other) = change.risk.companion {
            let pair = if change.path.ends_with(".meta") {
                "Asset"
            } else {
                ".meta"
            };
            detail.push_str(&format!("   ·   {pair} — {}", excluded(other)));
        }
        (
            detail,
            change.risk.file != LocalRisk::NoReportedChange
                || change
                    .risk
                    .companion
                    .is_some_and(|v| v != LocalRisk::NoReportedChange),
        )
    } else {
        compare::Compare::origin_file_evidence(change.risk, &change.path)
    };
    if change.risk.operation {
        risk.push_str("   ·   Git operation, lock or recovery pending");
    }
    (
        risk,
        blocked || change.risk.operation || change.change == "Deleted",
    )
}

impl StudioApp {
    pub(super) fn origin_changes(
        &self,
        plan: &OriginReview,
        receipt: &OriginSnapshot,
        at: Instant,
        cx: &mut Context<Self>,
    ) -> Div {
        let mut panel = col().gap_1().flex_none();
        let e = &self.editor;
        let Some(repo) = e.repo.as_ref() else {
            return panel;
        };
        let state = &e.repo_browser.origin;
        let (files, commits, outgoing) = match &receipt.push {
            PushPreview::FastForward { commits, files } => (files, *commits, true),
            PushPreview::Diverged => {
                panel = panel.child(
                    label("Branches diverged. Pull and Push are blocked.").text_color(rgb(AMBER)),
                );
                if let Some(diff) = &receipt.divergence {
                    panel = self.origin_fork(panel, diff, at, cx);
                } else {
                    panel = panel.child(
                        label(
                            "Both file lists could not be verified. Compare the branches in Git.",
                        )
                        .text_color(rgb(AMBER)),
                    );
                }
                return panel.child(compare::Compare::origin_warnings(repo, e));
            }
            _ => {
                let Some(pull) = &receipt.pull else {
                    return panel
                        .child(
                            label(
                                "Could not verify a fast-forward. Inspect both histories in Git.",
                            )
                            .text_color(rgb(AMBER)),
                        )
                        .child(compare::Compare::origin_warnings(repo, e));
                };
                if pull.commits == 0 {
                    return panel
                        .child(label("No incoming change at this check. No transfer ran."));
                }
                let Some(files) = &pull.files else {
                    return panel
                        .child(
                            label(
                                "Pull file risk unavailable. Inspect the history and paths in Git.",
                            )
                            .text_color(rgb(AMBER)),
                        )
                        .child(compare::Compare::origin_warnings(repo, e));
                };
                (files, pull.commits, false)
            }
        };
        let page = state.page;
        let pages = files.len().div_ceil(PAGE_SIZE).max(1);
        let count = files.len();
        let deleted = files.iter().filter(|f| f.change == "Deleted").count();
        let risks = files.iter().filter(|f| summary_line(f, outgoing).1).count();
        let summary = format!(
            "Fast-forward only   ·   {} commit{}   ·   {count} paths   ·   {deleted} deleted   ·   Review {risks}",
            commits, if commits == 1 { "" } else { "s" },
        );
        panel = panel.child(label(summary).when(risks > 0, |d| d.text_color(rgb(AMBER))));
        if at.elapsed() > Duration::from_secs(15) {
            panel = panel.child(
                label("Previous path check. Recheck origin to refresh.").text_color(rgb(AMBER)),
            );
        }
        let first = page * PAGE_SIZE;
        for (offset, file) in files.iter().skip(first).take(PAGE_SIZE).enumerate() {
            let (message, blocked) = summary_line(file, outgoing);
            let title = format!("{}    {}", file.change, file.path);
            let (from, to) = if outgoing {
                ("Origin", "HEAD")
            } else {
                ("HEAD", "Origin")
            };
            let evidence = format!(
                "{}\n{from}   {}\n{to}   {}\n{}",
                file.path,
                proof(&file.before),
                proof(&file.after),
                message
            );
            let line = col()
                .gap_1()
                .flex_none()
                .child(
                    div()
                        .id(("origin-path", first + offset))
                        .truncate()
                        .tooltip(crate::app::perf::tip(evidence))
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(title.clone()),
                )
                .child(label(message.clone()).when(blocked, |d| d.text_color(rgb(AMBER))));
            #[cfg(debug_assertions)]
            let line = if count == 1 && std::env::var("MAGS_ORIGIN_NET").as_deref() == Ok("1") {
                let mut proof = json!({"title":title,"evidence":message,"warn":blocked,
                    "before":file.before, "after":file.after, "count":count,
                    "cachedTransfer":repo.details.as_ref().is_some_and(|d|d.transfer.is_some())});
                if std::env::var("MAGS_ORIGIN_PULL").as_deref() == Ok("1") {
                    proof["pull"] = json!({"project":plan.project_fingerprint(),
                        "branch":plan.branch, "local":plan.local, "origin":receipt.tip,
                        "commits":commits, "deleted":deleted, "risks":risks,
                        "cachedDelta":receipt.changes.is_some()});
                }
                if std::env::var("MAGS_ORIGIN_PUSH").as_deref() == Ok("1") && outgoing {
                    proof["push"] = json!({"project":plan.project_fingerprint(),
                        "branch":plan.branch, "local":plan.local, "origin":receipt.tip,
                        "commits":commits, "deleted":deleted, "risks":risks,
                        "cachedDelta":receipt.changes.is_some()});
                }
                state.measure_change(line, proof)
            } else {
                line
            };
            panel = panel.child(line);
        }
        panel = self.origin_pages(panel, pages, at, cx);
        if outgoing {
            let excluded = repo
                .details
                .as_ref()
                .and_then(|d| d.changes.as_ref())
                .map_or_else(
                    || "Local changes unchecked".into(),
                    |(n, _)| format!("{n} local changes excluded"),
                );
            panel.child(label(format!(
                "{excluded}   ·   Committed files only. LFS and permissions unchecked."
            )))
        } else {
            panel.child(compare::Compare::origin_warnings(repo, e))
        }
    }
    fn origin_pages(
        &self,
        mut panel: Div,
        pages: usize,
        at: Instant,
        cx: &mut Context<Self>,
    ) -> Div {
        let state = &self.editor.repo_browser.origin;
        let page = state.page;
        if pages > 1 {
            let step =
                |id: &'static str, title: &'static str, to: usize, cx: &mut Context<Self>| {
                    let generation = state.generation.clone();
                    div()
                        .id(id)
                        .text_color(rgb(ACCENT))
                        .cursor_pointer()
                        .child(title)
                        .on_click(cx.listener(move |app, _, w, cx| {
                            let e = &app.editor;
                            let shown = &e.repo_browser.origin;
                            if to >= pages
                                || !w.is_window_active()
                                || e.windows.main != Some(w.window_handle())
                                || !app.editor_unobstructed()
                                || e.capture
                                || e.drag.is_some()
                                || e.camera_drag.is_some()
                                || e.repo_pending
                                || e.repo_checked.is_none()
                                || shown.pending.is_some()
                                || shown.refresh_local()
                                || !Arc::ptr_eq(&shown.generation, &generation)
                                || shown.page != page
                                || !shown.last.as_ref().is_some_and(
                                    |(owner, source, stamp, outcome)| {
                                        *stamp == at && outcome.is_ok() && bound(app, owner, source)
                                    },
                                )
                            {
                                return;
                            }
                            app.editor.repo_browser.origin.page = to;
                            cx.notify();
                        }))
                };
            panel = panel.child(
                row()
                    .when(page > 0, |d| {
                        d.child(step("origin-prev", "Previous", page.saturating_sub(1), cx))
                    })
                    .child(label(format!("{} / {pages}", page + 1)))
                    .when(page + 1 < pages, |d| {
                        d.child(step("origin-next", "Next", page + 1, cx))
                    }),
            );
        }
        panel
    }
}
