//! Inspect one exact pending asset with the bundled bridge and a separate
//! Unity project. No source project code, metadata, or packages are copied.
use super::*;
use crate::app::editor::scratch_import;
use anyhow::Context as _;

use forge::{ScratchImportMeasurement, SCRATCH_EDITOR};

async fn verify(
    root: PathBuf,
    pending: forge::Pending,
    editor_path: Option<PathBuf>,
) -> Result<ScratchImportMeasurement> {
    let ext = pending.scratch_extension().context("Choose one supported staged asset up to 16 MiB.")?;
    let bytes = forge::staged_preview(&root, &pending)?;
    let result = scratch_import::measure(
        &bytes, None, &Default::default(), ext, &pending.item.sha256, editor_path,
    ).await?;
    let relative = format!("Assets/_Project/forge/Candidate.{ext}");
    let summary = verify::describe(Path::new(&relative), &result)?;
    forge::record_scratch_import(&root, &pending, &result, &summary)
}

impl StudioApp {
    pub(super) fn forge_scratch_control(&self, cx: &mut Context<Self>) -> Option<Div> {
        let v = &self.editor.variants;
        let pending = v.history.pending.as_ref()?;
        pending.scratch_extension()?;
        let mut card = div()
            .flex()
            .flex_col()
            .flex_none()
            .gap_1()
            .p_2()
            .bg(rgb(0x191e28))
            .rounded_md()
            .child(label("Unity scratch import").text_xs());
        if v.checking_scratch {
            card = card
                .child(label("Checking the staged copy in a separate Unity project…").text_xs());
        } else if let Some(report) = &v.history.pending_scratch {
            card = card
                .child(div().text_xs().child(report.summary.clone()))
                .child(
                    label(format!(
                        "Unity {} · {}",
                        report.unity_version, report.importer
                    ))
                    .text_xs(),
                )
                .child(
                    label(format!(
                        "Saved scratch measurement · r{} · {}",
                        pending.item.revision,
                        short(&pending.item.sha256),
                    ))
                    .text_xs(),
                );
        } else {
            card = card.child(
                label(format!("Unity {SCRATCH_EDITOR} · default scratch settings")).text_xs(),
            );
        }
        if let Some(error) = &v.scratch_error {
            card = card.child(div().text_xs().text_color(rgb(WARN)).child(error.clone()));
        }
        if self
            .backend
            .studio()
            .is_some_and(|studio| !studio.config().unity.allow_batch)
        {
            return Some(card.child(label("Unity batch mode is disabled in Settings.").text_xs()));
        }
        let r = forge::StagedRevision::from(&pending.item);
        let shown = v.decision.controls.clone();
        let visit = self.editor.dock.visit_token.clone();
        let digest = pending.item.sha256.clone();
        if v.busy.is_none() && !v.error && !v.archived() && v.decision.pending.is_none() {
            card = card.child(row().child(
                button("variant-scratch-import", "Check in scratch Unity", ACCENT).on_click(
                    cx.listener(move |app, _, _, cx| {
                        if Arc::ptr_eq(&visit, &app.editor.dock.visit_token) {
                            app.check_forge_scratch(r, &digest, &shown, cx);
                        }
                    }),
                ),
            ));
        }
        Some(card)
    }

    fn check_forge_scratch(
        &mut self,
        revision: forge::StagedRevision,
        digest: &str,
        shown: &Arc<()>,
        cx: &mut Context<Self>,
    ) {
        if self.tab != Tab::Forge || !self.editor_unobstructed() {
            return;
        }
        let Some(root) = self.output_root() else {
            return;
        };
        let unity = self
            .backend
            .studio()
            .map(|studio| studio.config().unity.clone());
        if unity.as_ref().is_some_and(|config| !config.allow_batch) {
            return;
        }
        let v = &mut self.editor.variants;
        if v.busy.is_some()
            || v.error
            || v.archived()
            || v.root.as_ref() != Some(&root)
            || v.decision.pending.is_some()
            || !Arc::ptr_eq(shown, &v.decision.controls)
        {
            return;
        }
        let Some(pending) = v
            .history
            .pending
            .as_ref()
            .filter(|p| {
                forge::StagedRevision::from(&p.item) == revision
                    && p.item.sha256 == digest
                    && p.scratch_extension().is_some()
            })
            .cloned()
        else {
            return;
        };
        let editor = unity.and_then(|config| config.editor_path);
        v.decision = Decision::default();
        v.scratch_error = None;
        v.checking_scratch = true;
        let key = Arc::new(());
        v.busy = Some(key.clone());
        let task = self.backend.rt.spawn(verify(root.clone(), pending, editor));
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |s, cx| {
                let same_root = s.output_root().as_ref() == Some(&root);
                let v = &mut s.editor.variants;
                if !v.is_current(&key) {
                    return;
                }
                v.busy = None;
                v.checking_scratch = false;
                if !same_root {
                    cx.notify();
                    return;
                }
                match result {
                    Ok(Ok(report)) => v.history.pending_scratch = Some(report),
                    Ok(Err(error)) if error.is::<forge::ScratchReviewChanged>() => {
                        v.history.pending_scratch = None;
                        v.error = true;
                        v.notice = Some(
                            "The staged review changed during the Unity check. Reload Forge to see the current revision."
                                .into(),
                        );
                    }
                    Ok(Err(error)) if scratch_import::is_storage_full(&error) => {
                        v.scratch_error = Some(scratch_import::STORAGE_FULL_MESSAGE.into());
                    }
                    Ok(Err(error)) => {
                        tracing::warn!(error = %error, "Forge scratch import could not be verified");
                        v.scratch_error = Some("Unity check incomplete. Review the Studio log or reload the staged copy.".into());
                    }
                    Err(_) => v.scratch_error = Some("Unity check interrupted. Reload the staged copy.".into()),
                }
                cx.notify();
            });
        }).detach();
        cx.notify();
    }
}
