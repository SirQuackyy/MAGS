//! Inspect one exact pending asset with the bundled bridge and a separate
//! Unity project. No source project code, metadata, or packages are copied.
use super::*;
use anyhow::Context as _;
use std::{fs, time::Duration};
use studio_core::unity::{CallOptions, UnityBridge};

const EDITOR: &str = "6000.5.10f1";
const GLTFAST: &str = "6.21.0";
const MAX_BYTES: u64 = 16 * 1024 * 1024;

fn extension(pending: &forge::Pending) -> Option<&str> {
    let [file] = pending.plan.files.as_slice() else {
        return None;
    };
    let ext = Path::new(&file.destination).extension()?.to_str()?;
    (pending.plan.recovery.is_none()
        && matches!(ext, "glb" | "png" | "wav")
        && file.proposed.bytes <= MAX_BYTES
        && file.proposed.sha256 == pending.item.sha256)
        .then_some(ext)
}

pub(super) struct Report {
    note: String,
    importer: String,
    revision: forge::StagedRevision,
    digest: String,
}

impl Report {
    fn matches(&self, pending: &forge::Pending) -> bool {
        self.revision == forge::StagedRevision::from(&pending.item)
            && self.digest == pending.item.sha256
    }
}

async fn verify(
    root: PathBuf,
    pending: forge::Pending,
    editor_path: Option<PathBuf>,
) -> Result<Report> {
    let ext = extension(&pending).context("Choose one supported staged asset up to 16 MiB.")?;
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
        format!("m_EditorVersion: {EDITOR}\n"),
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
            && result["unityVersion"] == EDITOR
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
    let importer = if ext == "glb" {
        ensure!(
            result["package"] == "com.unity.cloud.gltfast" && result["packageVersion"] == GLTFAST,
            "The scratch model did not use the pinned glTFast importer."
        );
        format!("Unity {EDITOR} · glTFast {GLTFAST}")
    } else {
        let expected = if ext == "png" {
            "UnityEditor.TextureImporter"
        } else {
            "UnityEditor.AudioImporter"
        };
        ensure!(
            result["importer"] == expected,
            "The scratch Editor loaded an unexpected importer."
        );
        format!(
            "Unity {EDITOR} · default {} importer",
            if ext == "png" { "texture" } else { "audio" }
        )
    };
    // Reject an edit, discard, approval or branch change made in a second
    // window while the scratch Editor worked. It has no approval authority.
    forge::staged_preview(&root, &pending)?;
    Ok(Report {
        note: verify::describe(Path::new(&relative), &result)?,
        importer,
        revision: forge::StagedRevision::from(&pending.item),
        digest: pending.item.sha256,
    })
}

impl StudioApp {
    pub(super) fn forge_scratch_control(&self, cx: &mut Context<Self>) -> Option<Div> {
        let v = &self.editor.variants;
        let pending = v.history.pending.as_ref()?;
        extension(pending)?;
        let mut card = div()
            .flex()
            .flex_col()
            .flex_none()
            .gap_1()
            .p_2()
            .bg(rgb(0x191e28))
            .rounded_md()
            .child(label("Unity scratch import").text_xs());
        if let Some(report) = v.scratch.as_ref().filter(|r| r.matches(pending)) {
            card = card
                .child(div().text_xs().child(report.note.clone()))
                .child(label(report.importer.clone()).text_xs())
                .child(
                    label(format!(
                        "Scratch settings · r{} · {}",
                        report.revision.revision,
                        short(&report.digest)
                    ))
                    .text_xs(),
                );
        } else if v.checking_scratch {
            card = card
                .child(label("Checking the staged copy in a separate Unity project…").text_xs());
        } else {
            card =
                card.child(label(format!("Unity {EDITOR} · default scratch settings")).text_xs());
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
                    && extension(p).is_some()
            })
            .cloned()
        else {
            return;
        };
        let editor = unity.and_then(|config| config.editor_path);
        v.decision = Decision::default();
        v.scratch_error = None;
        v.scratch = None;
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
                    Ok(Ok(report)) => v.scratch = Some(report),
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
