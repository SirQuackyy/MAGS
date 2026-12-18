//! Inspect one exact pending asset with the bundled bridge and a separate
//! Unity project. No source project code, metadata, or packages are copied.
use super::*;
use anyhow::Context as _;
use std::{fs, time::Duration};
use studio_core::unity::{CallOptions, UnityBridge};

use forge::{ScratchImportMeasurement, SCRATCH_EDITOR};

async fn verify(
    root: PathBuf,
    pending: forge::Pending,
    editor_path: Option<PathBuf>,
) -> Result<ScratchImportMeasurement> {
    let ext = pending
        .scratch_extension()
        .context("Choose one supported staged asset up to 16 MiB.")?;
    let bytes = forge::staged_preview(&root, &pending)?;
    let mut folders = tempfile::Builder::new();
    folders.prefix("mags-forge-check-").rand_bytes(16);
    // Bee builds a Unix socket path below TMPDIR. On macOS that address has
    // a 104-byte limit, independent of the scratch project's asset paths.
    #[cfg(target_os = "macos")]
    let temp = folders.tempdir_in("/private/tmp")?;
    #[cfg(not(target_os = "macos"))]
    let temp = folders.tempdir()?;
    let scratch = studio_core::guard::dunce_canonical(temp.path());
    #[cfg(target_os = "macos")]
    let child_env = vec![(
        "TMPDIR".to_owned(),
        scratch
            .to_str()
            .context("Invalid scratch directory path")?
            .to_owned(),
    )];
    #[cfg(not(target_os = "macos"))]
    let child_env = Vec::new();
    let token = forge::digest(scratch.as_os_str().as_encoded_bytes())[..32].to_owned();
    let relative = format!("Assets/_Project/forge/Candidate.{ext}");
    let model = scratch.join(&relative);
    let settings = scratch.join("ProjectSettings");
    fs::create_dir_all(model.parent().context("Missing scratch asset directory")?)?;
    fs::create_dir(&settings)?;
    fs::create_dir(scratch.join("Packages"))?;
    fs::write(scratch.join(".mags-forge-scratch"), &token)?;
    fs::write(&model, bytes)?;
    if ext == "glb" {
        ensure!(
            studio_mesh::gltf_review_resources(&model)?.is_empty(),
            "The staged model needs separate resources. Use an embedded GLB."
        );
    }
    fs::write(
        settings.join("ProjectVersion.txt"),
        format!("m_EditorVersion: {SCRATCH_EDITOR}\n"),
    )?;
    fs::write(
        scratch.join("Packages/manifest.json"),
        include_bytes!("scratch-packages.json"),
    )?;
    studio_core::unity_meta::update_bridge_package(&scratch)?;

    let bridge = UnityBridge::new(&scratch, editor_path);
    let opts = CallOptions {
        timeout: Duration::from_secs(45),
        role: "studio".into(),
        allow_batch: true,
    };
    let result = bridge
        .call_batch_env(
            "forge_preflight",
            json!({
                "token": token, "path": relative, "sha256": pending.item.sha256,
            }),
            &opts,
            &child_env,
            &["-magsForgeScratch", &token, "-job-worker-count", "2"],
        )
        .await?
        .into_result()?;

    let meta = scratch.join(format!("{relative}.meta"));
    let guid = settings::identity(&scratch, Path::new(&relative));
    ensure!(
        result["token"] == token
            && result["path"] == relative
            && result["unityVersion"] == SCRATCH_EDITOR
            && result["sha256"] == pending.item.sha256
            && result["metadata"] == forge::digest(&fs::read(meta)?)
            && result["guid"].as_str() == guid.as_deref()
            && guid.is_some()
            && forge::digest(&fs::read(&model)?) == pending.item.sha256,
        "Unity returned an unverified scratch import."
    );
    ensure!(
        result["usable"] == true,
        "Unity could not load the staged asset."
    );
    let summary = verify::describe(Path::new(&relative), &result)?;
    // Keep the reviewed snapshot and the eventual write under Core's queue lock.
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
