//! Explicit local read of the last player attempt, independent of signing,
//! publishing, Run Last and the currently attached Unity session.
use super::*;
#[cfg(debug_assertions)]
pub(super) mod replay;
use std::{
    hash::{DefaultHasher, Hash, Hasher},
    sync::Weak,
};
use studio_core::engine::{
    ship::build_log::{self, Evidence, Outcome, Receipt},
    Studio,
};

pub(super) struct Read {
    owner: Weak<Studio>,
    token: Arc<()>,
    target: BuildTarget,
    signal: u64,
    result: Option<Result<Option<(Receipt, Evidence)>, ()>>,
    at: Instant,
}

impl Read {
    fn current(&self, owner: &Arc<Studio>, target: BuildTarget) -> bool {
        self.target == target && self.owner.ptr_eq(&Arc::downgrade(owner))
    }
}

fn signal(app: &StudioApp) -> u64 {
    // Ignore the text itself. A new build event must retire a prior check,
    // including when a failed build has left the previous bytes in place.
    let mut state = DefaultHasher::new();
    app.model.build.hash(&mut state);
    app.model.build_output.hash(&mut state);
    state.finish()
}

fn explanation(e: Evidence) -> &'static str {
    match e {
        Evidence::Pending => "No final receipt. Check the Console before retrying.",
        Evidence::NoOutput => "No confirmed output. Check the Console before retrying.",
        Evidence::ReturnedOnly => "Source or report unverified. Check the original build log.",
        Evidence::Missing => {
            "Output unavailable, replaced or linked. Recheck the selected destination."
        }
        Evidence::Changed => "Output bytes or file list changed after the build.",
        Evidence::TooLarge => "Size only. This build receipt has no output digest.",
        Evidence::UnverifiedSource => "Source revision could not be verified.",
        Evidence::SourceChanged => "The source revision or checkout changed.",
        Evidence::Dirty => "Local changes at build or check time. Git cannot identify all inputs.",
        Evidence::Matched => {
            "Git head and output contents matched at this check. Signing is separate."
        }
    }
}

fn status(outcome: Outcome) -> &'static str {
    match outcome {
        Outcome::Pending => "Awaiting result",
        Outcome::Refused => "Refused before dispatch",
        Outcome::Failed => "Failed",
        Outcome::Cancelled => "Cancelled",
        Outcome::Unknown => "Unknown result",
        Outcome::Reported => "Reported success",
        Outcome::Succeeded => "Unity succeeded",
    }
}

fn source_moved(integration: bool, recorded: Option<&str>, current: Option<&str>) -> bool {
    !integration && matches!((recorded,current),(Some(a),Some(b)) if a != b)
}

fn footprint_label(change: &build_log::FootprintChange<'_>) -> String {
    let summary = if !change.manifest_changed {
        "Unchanged manifest".to_owned()
    } else if change.bytes == 0 && change.files == 0 {
        "Same size · Different content or names".to_owned()
    } else {
        let unit = if change.files.unsigned_abs() == 1 {
            "file"
        } else {
            "files"
        };
        format!("{:+} B · {:+} {unit}", change.bytes, change.files)
    };
    // The same value is available in full on hover, including the prior commit.
    format!(
        "{summary} · from {} B in {} {} · {}",
        change.previous_bytes,
        change.previous_files,
        if change.previous_files == 1 {
            "file"
        } else {
            "files"
        },
        change.previous_head
    )
}

fn display(
    panel: Div,
    row: &Receipt,
    evidence: Evidence,
    cached: Option<&str>,
    _app: &StudioApp,
    _check: &Read,
) -> Div {
    let mode = if row.development {
        "Development"
    } else {
        "Release"
    };
    let route = match (row.runner, row.integration) {
        (false, false) => "Local project",
        (true, false) => "Runner",
        (false, true) => "Local integration",
        (true, true) => "Runner integration",
    };
    let proof =
        if evidence == Evidence::Matched && source_moved(row.integration, row.head(), cached) {
            Evidence::SourceChanged
        } else {
            evidence
        };
    let age = studio_core::db::now_ms()
        .saturating_sub(row.started_ms)
        .max(0)
        / 1000;
    let elapsed = row.elapsed_ms.map_or_else(
        || "No duration".into(),
        |ms| format!("{:.1}s", ms as f64 / 1000.),
    );
    let mut panel = panel.child(field(
        "Last attempt",
        format!("{} · {mode} · {route}", status(row.outcome)),
        if proof == Evidence::Matched { OK } else { WARN },
    ));
    let (title, value, color) = if proof == Evidence::Matched {
        let title = if matches!(row.target, BuildTarget::Windows64 | BuildTarget::Linux64) {
            "Exe vs prior"
        } else {
            "vs prior build"
        };
        let comparison = row
            .footprint_change(proof)
            .as_ref()
            .map(footprint_label)
            .unwrap_or_else(|| "No comparable prior local record".to_owned());
        (title, comparison, 0x9fbfff)
    } else {
        // Keep the current result visible beside the historical attempt, even
        // when the rest of the build report extends below the tool viewport.
        ("Output check", explanation(proof).to_owned(), WARN)
    };
    let result = field(title, value.clone(), color);
    #[cfg(debug_assertions)]
    let result = match replay::owner(_app).filter(|_| replay::footprint_lab()) {
        Some(lab) => lab.observe_field(result, _check, title, value),
        None => result,
    };
    panel = panel
        .child(result)
        .child(field(
            "Timing",
            format!("Started {age}s ago · {elapsed}"),
            0xadb8c9,
        ))
        .child(field(
            "Build revision",
            row.head().unwrap_or("Unverified").into(),
            0xd5dce8,
        ));
    if let (Some(errors), Some(warnings)) = (row.errors, row.warnings) {
        panel = panel.child(field(
            "Unity report",
            format!("{errors} errors · {warnings} warnings"),
            if errors > 0 { WARN } else { 0xd5dce8 },
        ));
    }
    if let Some(bytes) = row.unity_bytes {
        panel = panel.child(field(
            "Unity size",
            studio_core::perf::fmt_bytes(bytes as f64),
            0xadb8c9,
        ));
    }
    if let Some(output) = &row.output {
        let scope = if matches!(row.target, BuildTarget::Windows64 | BuildTarget::Linux64) {
            "Executable only".to_owned()
        } else if output.files == 1 {
            "1 file".to_owned()
        } else {
            format!("{} files", output.files)
        };
        panel = panel.child(field(
            "Recorded size",
            format!(
                "{} · {scope}",
                studio_core::perf::fmt_bytes(output.bytes as f64)
            ),
            0xd5dce8,
        ));
        if let Some(hash) = output
            .sha256
            .as_ref()
            .filter(|h| h.len() == 64 && h.bytes().all(|b| b.is_ascii_hexdigit()))
        {
            panel = panel.child(field("Manifest SHA", hash.clone(), 0xadb8c9));
        }
    }
    if proof == Evidence::Matched {
        panel.child(label(explanation(proof)).text_color(rgb(0xadb8c9)))
    } else {
        panel
    }
}

impl StudioApp {
    pub(super) fn build_log_owner(&self) -> Option<Arc<Studio>> {
        if self.editor.lab.is_some() {
            #[cfg(debug_assertions)]
            if let Some(lab) = replay::owner(self) {
                return Some(lab.studio.clone());
            }
            return None;
        }
        self.backend.studio()
    }

    pub(super) fn build_log_review(
        &self,
        owner: &Arc<Studio>,
        target: BuildTarget,
        picker: bool,
        cx: &mut Context<Self>,
    ) -> Div {
        let check = self
            .editor
            .profile_check
            .build_log
            .as_ref()
            .filter(|c| c.current(owner, target));
        let mut panel = div().flex().flex_col().gap_1().mt_1();
        if check.is_some_and(|c| c.result.is_none()) {
            return panel.child(label("Checking the last build and local output…"));
        }
        let expected = Arc::downgrade(owner);
        let prior = check.map(|c| c.token.clone());
        let title = if prior.is_some() {
            "Recheck build log"
        } else {
            "Inspect last build"
        };
        panel = panel.child(row().child(measured(
            &self.editor,
            "check-build-receipt",
            choice("check-build-receipt", title, false).on_click(cx.listener(
                move |s, _, w, cx| {
                    let Some(studio) = s.build_log_owner() else {
                        return;
                    };
                    if !expected.ptr_eq(&Arc::downgrade(&studio))
                        || !w.is_window_active()
                        || !s.owns_build_card(
                            s.editor.lab.as_deref().or(Some(&studio.paths.root)),
                            picker,
                            w,
                        )
                        || s.ship.loaded_for.as_ref() != Some(&studio.paths.root)
                        || s.editor.profile_check.detail != Detail::Summary
                    {
                        return;
                    }
                    let active = if picker {
                        s.editor.profile_check.chooser.as_ref().map(|c| c.target)
                    } else {
                        s.ship.target
                    };
                    if active != Some(target) {
                        return;
                    }
                    s.check_build_receipt(studio, target, &expected, prior.as_ref(), cx);
                },
            )),
        )));
        #[cfg(debug_assertions)]
        if let Some(lab) = replay::owner(self) {
            panel = lab.mark(
                panel,
                check,
                self.editor.repo.as_ref().and_then(|r| r.head.as_deref()),
            );
        }
        self.display_build_receipt(panel, check)
    }

    pub(super) fn dock_build_receipt(
        &self,
        owner: &Arc<Studio>,
        target: BuildTarget,
        dock: &PreviewScope,
        cx: &Context<Self>,
    ) -> Div {
        let check = self
            .editor
            .profile_check
            .build_log
            .as_ref()
            .filter(|check| check.current(owner, target));
        let panel = div().flex().flex_col().gap_1();
        if check.is_some_and(|check| check.result.is_none()) {
            return panel.child(label("Checking the last build and local output…"));
        }
        let expected = Arc::downgrade(owner);
        let prior = check.map(|check| check.token.clone());
        let title = if prior.is_some() {
            "Recheck build log"
        } else {
            "Inspect last build"
        };
        let dock = dock.clone();
        let app = cx.weak_entity();
        let button = choice("dock-check-build-receipt", title, false).on_click(move |_, window, cx| {
            let _ = app.update(cx, |app, cx| {
                let Some(studio) = app.backend.studio() else {
                    return;
                };
                if !dock.current(app, window, cx)
                    || app.ship.loaded_for.as_ref() != Some(&studio.paths.root)
                    || app.ship.target != Some(target)
                    || app.editor.profile_check.dock_view.0 != Detail::Summary
                {
                    return;
                }
                app.check_build_receipt(studio, target, &expected, prior.as_ref(), cx);
            });
        });
        self.display_build_receipt(panel.child(row().child(button)), check)
    }

    fn check_build_receipt(
        &mut self,
        studio: Arc<Studio>,
        target: BuildTarget,
        expected: &Weak<Studio>,
        prior: Option<&Arc<()>>,
        cx: &mut Context<Self>,
    ) {
        let check = self
            .editor
            .profile_check
            .build_log
            .as_ref()
            .filter(|check| check.current(&studio, target));
        if !diagnostics::current_control(
            expected,
            &studio,
            prior,
            check.map(|check| (&check.token, check.result.is_some())),
        ) {
            return;
        }
        let token = Arc::new(());
        self.editor.profile_check.build_log = Some(Read {
            owner: expected.clone(),
            token: token.clone(),
            target,
            signal: signal(self),
            result: None,
            at: Instant::now(),
        });
        cx.notify();
        cx.spawn(async move |this, cx| {
            let read = cx
                .background_executor()
                .spawn(async move { build_log::inspect(&studio, target).map_err(|_| ()) })
                .await;
            let _ = this.update(cx, |app, cx| {
                let owner = app.build_log_owner();
                let profile = &mut app.editor.profile_check;
                let Some(check) = profile
                    .build_log
                    .as_mut()
                    .filter(|check| Arc::ptr_eq(&token, &check.token))
                else {
                    return;
                };
                if owner.as_ref().is_some_and(|owner| check.current(owner, target)) {
                    check.result = Some(read);
                    check.at = Instant::now();
                } else {
                    profile.build_log = None;
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn display_build_receipt(&self, panel: Div, check: Option<&Read>) -> Div {
        let Some(check) = check else { return panel };
        if check.signal != signal(self) {
            return panel
                .child(label("Build activity changed. Check again.").text_color(rgb(WARN)));
        }
        let panel = panel.child(label(format!(
            "Last checked {}s ago",
            check.at.elapsed().as_secs()
        )));
        match check.result.as_ref() {
            Some(Ok(Some((row, proof)))) => display(
                panel,
                row,
                *proof,
                self.editor.repo.as_ref().and_then(|r| r.head.as_deref()),
                self,
                check,
            ),
            Some(Ok(None)) => panel.child(label(
                "No recorded profile build for this target. Earlier outputs are unverified.",
            )),
            _ => panel.child(
                label("Build log unavailable or changed. Check again.").text_color(rgb(WARN)),
            ),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn footprint_explains_equal_sizes_and_reports_decreases() {
        let mut change = build_log::FootprintChange {
            previous_head: "0123456789",
            previous_bytes: 23,
            previous_files: 2,
            bytes: -7,
            files: -1,
            manifest_changed: true,
        };
        assert_eq!(
            footprint_label(&change),
            "-7 B · -1 file · from 23 B in 2 files · 0123456789"
        );
        change.bytes = 0;
        change.files = 0;
        assert!(footprint_label(&change).starts_with("Same size · Different content or names"));
        change.manifest_changed = false;
        assert!(footprint_label(&change).starts_with("Unchanged manifest"));
    }
    #[test]
    fn integration_never_compares_to_an_unrelated_primary_head() {
        assert!(source_moved(false, Some("abc"), Some("def")));
        assert!(!source_moved(true, Some("abc"), Some("def")));
        assert!(!source_moved(false, Some("abc"), Some("abc")));
        assert!(!source_moved(false, Some("abc"), None));
    }
    #[test]
    fn unverified_results_are_distinct_from_unity_success() {
        assert_ne!(status(Outcome::Reported), status(Outcome::Succeeded));
        for e in [
            Evidence::Changed,
            Evidence::Dirty,
            Evidence::TooLarge,
            Evidence::ReturnedOnly,
            Evidence::Pending,
            Evidence::Missing,
            Evidence::SourceChanged,
        ] {
            assert_ne!(explanation(e), explanation(Evidence::Matched));
        }
    }
}
