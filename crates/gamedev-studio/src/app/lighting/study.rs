//! Explicit URP scene study. The renderer is attached-only. A ticket names the
//! reviewed scene, camera and light, never a path supplied by the desktop.
#[cfg(debug_assertions)]
mod check;

use super::*;
use crate::app::Tab;
use anyhow::{ensure, Context as _};
use gpui::Div;
use serde::Deserialize;
use std::{io::Read, sync::Weak};
use studio_core::{editor_session::EditorSession, engine::Studio, golden::sha256_hex};
use studio_media::{exposure::analyze, image_diff::compare};

pub(super) const SIZE: (u32, u32) = (960, 540);
const LIMIT: u64 = 3_000_000;
const COMMAND: &str = "lighting_study";

#[derive(Clone, Debug, Deserialize)]
struct Instance {
    id: String,
    asset: String,
    count: usize,
    overrides: usize,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Receipt {
    epoch: String,
    scene: String,
    ticket: String,
    selection: bool,
    instance: Option<Instance>,
    camera: String,
    sun: String,
    meshes: usize,
    skipped: usize,
    reason: String,
    fixed_exposure: bool,
    before: String,
    after: String,
    from: f32,
    to: f32,
}

pub(super) fn hex(value: &str, length: usize) -> bool {
    value.len() == length
        && value
            .bytes()
            .all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c))
}

impl Receipt {
    fn check(&self, epoch: &str, intensity: f32) -> Result<()> {
        let label = |s: &str| s.len() <= 1024 && !s.chars().any(char::is_control);
        ensure!(
            !epoch.is_empty()
                && self.epoch == epoch
                && self.fixed_exposure
                && label(&self.scene)
                && self.scene.starts_with("Assets/")
                && self.scene.ends_with(".unity")
                && !self.scene.contains(['\\', ':'])
                && self.scene.split('/').all(|s| !matches!(s, "" | "." | ".."))
                && label(&self.camera)
                && !self.camera.is_empty()
                && label(&self.sun)
                && !self.sun.is_empty()
                && label(&self.reason)
                && self
                    .instance
                    .as_ref()
                    .is_none_or(|link| link.id.starts_with("GlobalObjectId_")
                        && label(&link.id)
                        && label(&link.asset)
                        && link.asset.ends_with(".prefab")
                        && !link.asset.contains(['\\', '/', ':'])
                        && link.count > 0
                        && link.overrides <= 128)
                && hex(&self.ticket, 32)
                && hex(&self.before, 64)
                && hex(&self.after, 64)
                && (1..=2048).contains(&self.meshes)
                && self.from.is_finite()
                && (self.to - intensity).abs() < 0.0001,
            "The camera or lighting receipt could not be verified. Compare again."
        );
        Ok(())
    }

    fn checked_change(&self, r: Value, action: &str, ticket: &str) -> Result<Phase> {
        ensure!(
            hex(ticket, 32)
                && r["epoch"] == self.epoch
                && r["scene"] == self.scene
                && match &self.instance {
                    Some(link) => r["instanceId"] == link.id,
                    None => r.get("instanceId").is_none_or(|v| v.as_str() == Some("")),
                }
                && r["op"] == action
                && r["ticket"] == ticket
                && r["saved"] == false,
            "Unity returned a different scene or review."
        );
        match (action, r["restore"].as_str()) {
            ("apply", Some(token))
                if ticket == self.ticket && hex(token, 32) && token != ticket =>
            {
                Ok(Phase::Applied(token.to_owned()))
            }
            ("restore", Some("")) if ticket != self.ticket => Ok(Phase::Restored),
            _ => bail!("Unity did not confirm the reviewed change."),
        }
    }
}

// Read only the two fixed filenames for the verified ticket. Check bytes,
// dimensions and content before decoding, never load a bridge-provided path.
fn frame(root: &Path, receipt: &Receipt, before: bool) -> Result<image::RgbaImage> {
    let (side, digest) = if before {
        ("a", &receipt.before)
    } else {
        ("b", &receipt.after)
    };
    verified_png(root, &receipt.ticket, side, digest)
}

pub(super) fn verified_png(
    root: &Path,
    ticket: &str,
    side: &str,
    digest: &str,
) -> Result<image::RgbaImage> {
    ensure!(
        hex(ticket, 32) && hex(digest, 64) && matches!(side, "a" | "b" | "before" | "after" | "fixed-before" | "fixed-after"),
        "Invalid lighting image receipt."
    );
    let path = root
        .canonicalize()?
        .join("Library/AgentBridge/shots")
        .join(format!("{ticket}-{side}.png"));
    let meta = path.symlink_metadata()?;
    ensure!(
        meta.is_file() && meta.len() <= LIMIT && path.canonicalize()? == path,
        "The study frame is unavailable in this project."
    );
    let mut bytes = Vec::new();
    std::fs::File::open(&path)?
        .take(LIMIT + 1)
        .read_to_end(&mut bytes)?;
    ensure!(
        bytes.len() as u64 == meta.len() && sha256_hex(&bytes) == digest,
        "The study frame changed. Compare again."
    );
    ensure!(
        image::ImageReader::with_format(std::io::Cursor::new(&bytes), image::ImageFormat::Png)
            .into_dimensions()?
            == SIZE,
        "Unexpected study frame size."
    );
    Ok(image::load_from_memory_with_format(&bytes, image::ImageFormat::Png)?.to_rgba8())
}

#[derive(Debug, PartialEq)]
enum Phase {
    Reviewed,
    Applied(String),
    Restored,
    Unconfirmed,
}

impl Phase {
    fn action(&self, r: &Receipt, unchanged: bool) -> Option<(&'static str, String)> {
        match self {
            Self::Reviewed if unchanged && r.reason.is_empty() => Some(("apply", r.ticket.clone())),
            Self::Applied(ticket) => Some(("restore", ticket.clone())),
            _ => None,
        }
    }
}

pub(super) struct Study {
    owner: Weak<Studio>,
    preset: LightingPreset,
    receipt: Receipt,
    phase: Phase,
    frames: (Arc<RenderImage>, Arc<RenderImage>),
    stats: String,
}

async fn session(root: &Path) -> Result<EditorSession> {
    let editor = EditorSession::attach(root).await?;
    ensure!(editor.supports(COMMAND), "The attached Editor needs the URP lighting study capability. The local study is still available.");
    ensure!(
        !editor.validate()?.is_playing,
        "Stop Play mode before reviewing the sun."
    );
    Ok(editor)
}

async fn render(root: PathBuf, preset: LightingPreset, owner: Weak<Studio>) -> Result<Study> {
    let editor = session(&root).await?;
    let epoch = editor
        .epoch
        .as_deref()
        .context("Reconnect Unity to verify its session.")?;
    let result = editor
        .request(
            COMMAND,
            json!({"op":"compare","sun":preset.plan(None)["sun"]}),
        )
        .await?;
    let receipt: Receipt = serde_json::from_value(result)?;
    receipt.check(epoch, preset.sun.intensity)?;
    let a = frame(&root, &receipt, true)?;
    let b = frame(&root, &receipt, false)?;
    let delta = compare(&a, &b, 8).stats.changed_pct();
    let (ea, eb) = (analyze(&a), analyze(&b));
    let stats = format!(
        "{delta:.1}% changed · Mean light {:.0} → {:.0} / 255 · Clipped whites {:.1}% → {:.1}%",
        ea.mean, eb.mean, ea.over_pct, eb.over_pct
    );
    Ok(Study {
        owner,
        preset,
        receipt,
        phase: Phase::Reviewed,
        frames: (to_render_image(a), to_render_image(b)),
        stats,
    })
}

impl StudioApp {
    pub(super) fn clear_sun_study(&mut self, cx: &mut Context<Self>) {
        self.lighting.sun_wipe.discard(cx);
        self.lighting.study_notice = None;
        if let Some(study) = self.lighting.study.take() {
            cx.defer(move |cx| {
                cx.drop_image(study.frames.0, None);
                cx.drop_image(study.frames.1, None);
            });
        }
    }

    pub(super) fn sun_current(&self, owner: &Weak<Studio>) -> bool {
        self.backend
            .studio()
            .is_some_and(|studio| owner.ptr_eq(&Arc::downgrade(&studio)))
    }

    fn sun_can_click(&self, token: &Arc<()>) -> bool {
        self.tab == Tab::Lighting
            && (self.editor_visible() || self.lighting.study.is_some())
            && !self.palette_open
            && self.owns_lighting(token)
            && self.lighting.busy.is_none()
            && !self.lighting.baking
    }

    fn compare_sun(&mut self, token: &Arc<()>, preset: &LightingPreset, cx: &mut Context<Self>) {
        if !self.sun_can_click(token)
            || self.lighting.trial.invalid
            || &self.lighting.edit != preset
            || self
                .lighting
                .study
                .as_ref()
                .is_some_and(|s| s.phase != Phase::Reviewed)
        {
            return;
        }
        if let Err(err) = preset.validate() {
            self.lighting.study_notice = Some((false, err.to_string()));
            cx.notify();
            return;
        }
        let Some(studio) = self.backend.studio() else {
            return;
        };
        let owner = Arc::downgrade(&studio);
        self.clear_sun_study(cx);
        self.lighting.busy = Some("Rendering a matched pair in Unity…".into());
        let token = token.clone();
        self.env_bg(
            render(studio.paths.root.clone(), preset.clone(), owner.clone()),
            cx,
            move |app, result, cx| {
                if !app.finish_lighting(&token, cx) || !app.sun_current(&owner) {
                    return;
                }
                match result {
                    Ok(study) => app.lighting.study = Some(study),
                    Err(e) => {
                        app.lighting.study_notice =
                            Some((false, format!("Comparison unavailable · {e}")))
                    }
                }
            },
        );
        cx.notify();
    }

    fn change_sun(&mut self, token: &Arc<()>, shown: &str, cx: &mut Context<Self>) {
        if !self.sun_can_click(token) {
            return;
        }
        let ui = &self.lighting;
        let Some(study) = &ui.study else {
            return;
        };
        let Some((op, ticket)) = study
            .phase
            .action(&study.receipt, study.preset == ui.edit && !ui.trial.invalid)
        else {
            return;
        };
        if ticket != shown || !self.sun_current(&study.owner) {
            return;
        }
        let Some(root) = self.lighting_root() else {
            return;
        };
        let owner = study.owner.clone();
        let receipt = study.receipt.clone();
        let token = token.clone();
        // Consume the proposed action before dispatch, including on timeout.
        self.lighting.study.as_mut().unwrap().phase = Phase::Unconfirmed;
        self.lighting.study_notice = None;
        self.lighting.busy = Some(
            if op == "restore" {
                "Restoring the reviewed sun…"
            } else {
                "Applying the reviewed sun…"
            }
            .into(),
        );
        self.env_bg(
            async move {
                let editor = session(&root).await?;
                ensure!(
                    editor.epoch.as_ref() == Some(&receipt.epoch),
                    "The Editor session changed."
                );
                let r = editor
                    .request(COMMAND, json!({"op":op,"ticket":ticket, "instanceId":receipt.instance.as_ref().map_or("",|link|link.id.as_str())}))
                    .await?;
                receipt.checked_change(r, op, &ticket)
            },
            cx,
            move |app, result, cx| {
                if !app.finish_lighting(&token, cx) || !app.sun_current(&owner) {
                    return;
                }
                let Some(study) = app.lighting.study.as_mut() else {
                    return;
                };
                match result {
                    Ok(phase) => study.phase = phase,
                    Err(e) => {
                        let warning = "Check Unity before continuing. No automatic retry.";
                        app.lighting.study_notice =
                            Some((false, format!("Change unconfirmed · {e} {warning}")));
                    }
                }
            },
        );
        cx.notify();
    }

    pub(super) fn sun_study_panel(&mut self, cx: &mut Context<Self>) -> Div {
        if self
            .lighting
            .study
            .as_ref()
            .is_some_and(|s| !self.sun_current(&s.owner))
        {
            self.clear_sun_study(cx);
        }
        let ui = &self.lighting;
        #[cfg(debug_assertions)]
        for hit in &ui.sun_wipe.buttons {
            hit.set(None);
        }
        let token = &ui.owner;
        let idle = self.sun_can_click(token);
        let note = |text: String, color| div().text_xs().text_color(rgb(color)).child(text);
        let mut panel = self.nav.sections.panel("Unity · Sun study").child(note(
            "URP · Static meshes · Fixed exposure · No post effects, fog or baked lighting".into(),
            MUTED,
        ));
        let mut controls = div().flex().flex_wrap().gap_1().items_center();
        if idle && !ui.trial.invalid && ui.study.as_ref().is_none_or(|s| s.phase == Phase::Reviewed)
        {
            let preset = ui.edit.clone();
            let key = token.clone();
            controls = controls.child(
                button(
                    "lt-sun-compare",
                    if ui.study.is_some() {
                        "Compare again"
                    } else {
                        "Compare in Unity"
                    },
                    ACCENT,
                )
                .relative()
                .child(ui.sun_wipe.mark(0))
                .on_click(cx.listener(move |s, _, _, cx| s.compare_sun(&key, &preset, cx))),
            );
        }
        if let Some(study) = &ui.study {
            let r = &study.receipt;
            let unchanged = study.preset == ui.edit && !ui.trial.invalid;
            let split = ui.sun_wipe.split;
            panel = panel
                .child(note(
                    format!(
                        "{} · {} camera {} · {} meshes · {} skipped",
                        r.scene,
                        if r.selection { "Selected" } else { "Main" },
                        r.camera,
                        r.meshes,
                        r.skipped
                    ),
                    MUTED,
                ))
                .child(note(
                    format!(
                        "A  Scene   /   B  {}   ·   {}   ·   Intensity {:.2} → {:.2}",
                        study.preset.name, r.sun, r.from, r.to
                    ),
                    TEXT,
                ))
                .child(
                    ui.sun_wipe
                        .wipe_picture(Some(study.frames.clone()), trial::Wipe::Sun, cx),
                )
                .child(note(study.stats.clone(), MUTED));
            if let Some(link) = &r.instance {
                panel = panel.child(note(format!(
                    "{} · 1 of {} scene instances · {} existing light overrides · Prefab asset stays unchanged",
                    link.asset, link.count, link.overrides
                ), ACCENT));
            }
            for (index, id, label, position) in [
                (1, "lt-sun-a", "A · Scene", 1.),
                (2, "lt-sun-split", "Wipe", 0.5),
                (3, "lt-sun-b", "B · Preset", 0.),
            ] {
                controls = controls.child(
                    button(id, label, if split == position { ACCENT } else { MUTED })
                        .relative()
                        .child(ui.sun_wipe.mark(index))
                        .on_click(cx.listener(move |s, _, _, cx| {
                            s.lighting.sun_wipe.split = position;
                            cx.notify();
                        })),
                );
            }
            let (description, color) = match &study.phase {
                Phase::Reviewed if !r.reason.is_empty() => (r.reason.as_str(), WARN),
                Phase::Reviewed if !unchanged => {
                    ("Draft changed. Compare again to enable Apply.", WARN)
                }
                Phase::Reviewed => (
                    "Apply edits only this sun. Undo in Unity or restore here before saving.",
                    MUTED,
                ),
                Phase::Applied(_) => (
                    "Sun applied · Restore before saving or keep and use Unity Undo.",
                    OK,
                ),
                Phase::Restored => (
                    "Sun restored · Scene remains unsaved. Unity Undo is available.",
                    OK,
                ),
                Phase::Unconfirmed => (
                    "Check the result in Unity before making any further edits.",
                    WARN,
                ),
            };
            if ui.busy.is_none() {
                panel = panel.child(note(description.to_string(), color));
            }
            if idle {
                if let Some((op, ticket)) = study.phase.action(r, unchanged) {
                    let key = token.clone();
                    let (label, color) = match (op, r.instance.is_some()) {
                        ("restore", true) => ("Restore instance", WARN),
                        ("restore", false) => ("Restore sun", WARN),
                        (_, true) => ("Apply to this instance", OK),
                        (_, false) => ("Apply sun only", OK),
                    };
                    controls = controls.child(
                        primary("lt-sun-change", label, color)
                            .relative()
                            .child(ui.sun_wipe.mark(4))
                            .on_click(
                                cx.listener(move |s, _, _, cx| s.change_sun(&key, &ticket, cx)),
                            ),
                    );
                }
                let key = token.clone();
                controls = controls.child(
                    button(
                        "lt-sun-close",
                        if matches!(study.phase, Phase::Applied(_)) {
                            "Keep & close"
                        } else {
                            "Close study"
                        },
                        MUTED,
                    )
                    .relative()
                    .child(ui.sun_wipe.mark(5))
                    .on_click(cx.listener(move |s, _, _, cx| {
                        if s.sun_can_click(&key) {
                            s.clear_sun_study(cx);
                            cx.notify();
                        }
                    })),
                );
            }
            panel = panel.child(note(
                "Close the study to apply a full preset, place probes or bake.".into(),
                MUTED,
            ));
        } else {
            panel = panel.child(note("Choose a camera in Unity or use the Main Camera. Compare a saved scene without changing it.".into(),MUTED));
        }
        panel
            .child(controls)
            .when_some(ui.busy.clone(), |d, txt| d.child(note(txt, ACCENT)))
            .when_some(ui.study_notice.clone(), |d, (ok, txt)| {
                d.child(note(txt, if ok { OK } else { ERR }))
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> Receipt {
        serde_json::from_value(json!({"ticket":"a".repeat(32),"epoch":"editor","scene":"Assets/North Pier.unity",
            "sun":"Sun","camera":"Main Camera","selection":false,"meshes":1,"skipped":0,"fixedExposure":true,
            "reason":"","before":"a".repeat(64),"after":"b".repeat(64),"from":2.0,"to":3.0})).unwrap()
    }

    #[test]
    fn compare_requires_matching_epoch_draft_and_a_complete_camera_pair() {
        let r = sample();
        r.check("editor", 3.).unwrap();
        assert!(r.check("other", 3.).is_err());
        assert!(r.check("editor", 2.).is_err());
        for bad in [
            Receipt {
                fixed_exposure: false,
                ..sample()
            },
            Receipt {
                scene: "Assets/../Other.unity".into(),
                ..sample()
            },
            Receipt {
                camera: "".into(),
                ..sample()
            },
            Receipt {
                ticket: ".".repeat(32),
                ..sample()
            },
            Receipt {
                after: "0".repeat(63),
                ..sample()
            },
            Receipt {
                meshes: 2049,
                ..sample()
            },
            Receipt {
                from: f32::NAN,
                ..sample()
            },
        ] {
            assert!(bad.check("editor", 3.).is_err());
        }
    }

    #[test]
    fn soft_locks_and_edited_drafts_block_apply_but_never_hide_a_verified_restore() {
        let mut r = sample();
        assert_eq!(
            Phase::Reviewed.action(&r, true),
            Some(("apply", r.ticket.clone()))
        );
        assert_eq!(Phase::Reviewed.action(&r, false), None);
        r.reason = "Linked light".into();
        assert_eq!(Phase::Reviewed.action(&r, true), None);
        let restore = "b".repeat(32);
        assert_eq!(
            Phase::Applied(restore.clone()).action(&r, false),
            Some(("restore", restore))
        );
        assert!(Phase::Unconfirmed.action(&r, true).is_none());
        assert!(Phase::Restored.action(&r, true).is_none());
    }

    #[test]
    fn reject_saved_mismatched_or_replayed_mutation_receipts() {
        let r = sample();
        let restore = "b".repeat(32);
        let value = json!({"epoch":"editor","scene":r.scene,"op":"apply","ticket":r.ticket,"saved":false,"restore":restore});
        assert_eq!(
            r.checked_change(value.clone(), "apply", &r.ticket).unwrap(),
            Phase::Applied(restore.clone())
        );
        for (key, replacement) in [
            ("epoch", json!("other")),
            ("scene", json!("Assets/Other.unity")),
            ("op", json!("restore")),
            ("ticket", json!(restore)),
            ("saved", json!(true)),
            ("restore", json!(r.ticket)),
            ("restore", Value::Null),
        ] {
            let mut wrong = value.clone();
            wrong[key] = replacement;
            assert!(r.checked_change(wrong, "apply", &r.ticket).is_err());
        }
        let done = json!({"epoch":"editor","scene":r.scene,"op":"restore","ticket":restore,"saved":false,"restore":""});
        assert_eq!(
            r.checked_change(done.clone(), "restore", &restore).unwrap(),
            Phase::Restored
        );
        assert!(r.checked_change(done, "restore", &r.ticket).is_err());
    }

    #[test]
    fn linked_receipt_is_bound_to_one_saved_instance_not_the_asset_or_its_twin() {
        let mut r = sample();
        r.instance = Some(Instance {
            id: "GlobalObjectId_A".into(),
            asset: "Evening sun.prefab".into(),
            count: 2,
            overrides: 2,
        });
        r.check("editor", 3.).unwrap();
        let mut v = json!({"epoch":"editor","scene":r.scene,"op":"apply","ticket":r.ticket,
            "instanceId":"GlobalObjectId_A","saved":false,"restore":"b".repeat(32)});
        r.checked_change(v.clone(), "apply", &r.ticket).unwrap();
        for id in [json!("GlobalObjectId_B"), json!(""), Value::Null] {
            v["instanceId"] = id;
            assert!(r.checked_change(v.clone(), "apply", &r.ticket).is_err());
        }
        r.instance.as_mut().unwrap().asset = "../Other.prefab".into();
        assert!(r.check("editor", 3.).is_err());
        r.instance.as_mut().unwrap().asset = "Evening sun.prefab".into();
        r.instance.as_mut().unwrap().count = 0;
        assert!(r.check("editor", 3.).is_err());
    }

    #[test]
    fn studio_rejects_changed_wrong_sized_or_redirected_png_before_display() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let dir = root.join("Library/AgentBridge/shots");
        std::fs::create_dir_all(&dir).unwrap();
        let mut r = sample();
        let path = dir.join(format!("{}-a.png", r.ticket));
        let image = image::RgbaImage::new(SIZE.0, SIZE.1);
        image.save(&path).unwrap();
        let bytes = std::fs::read(&path).unwrap();
        r.before = sha256_hex(&bytes);
        assert_eq!(frame(root, &r, true).unwrap().dimensions(), SIZE);
        assert!(frame(root, &r, false).is_err());
        image::RgbaImage::new(1, 1).save(&path).unwrap();
        assert!(frame(root, &r, true).is_err());
        r.before = sha256_hex(&std::fs::read(&path).unwrap());
        assert!(frame(root, &r, true).is_err());
        std::fs::File::create(&path)
            .unwrap()
            .set_len(LIMIT + 1)
            .unwrap();
        assert!(frame(root, &r, true).is_err());
        #[cfg(unix)]
        {
            let outside = root.join("other.png");
            std::fs::write(&outside, &bytes).unwrap();
            std::fs::remove_file(&path).unwrap();
            std::os::unix::fs::symlink(&outside, &path).unwrap();
            r.before = sha256_hex(&bytes);
            assert!(frame(root, &r, true).is_err());
        }
    }
}
