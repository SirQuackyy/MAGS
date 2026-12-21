//! Explicit, read-only Unity measurements beside the verified review preview.
use super::*;
use crate::app::editor::scratch_import::{self, Import, MipPreview};
use studio_core::db::{Db, ReviewItem};
use studio_core::engine::Studio;
use studio_core::review::{forge::SCRATCH_EDITOR, unity_comparison as evidence, ImportPlan};

#[derive(Clone, Copy)]
enum Check {
    Measure,
    Mips,
}

#[derive(Default)]
pub(super) struct State {
    checking: Option<Check>,
    error: Option<String>,
    mips: Option<MipPair>,
}

impl State {
    pub(super) fn clear(&mut self, cx: &mut Context<StudioApp>) {
        if let Some(pair) = self.mips.take() {
            for mip in pair.current.into_iter().flatten().chain(pair.proposed) {
                cx.drop_image(mip.image, None);
            }
        }
        *self = Self::default();
    }
}

struct MipPair {
    current: Option<Vec<MipPreview>>,
    proposed: Vec<MipPreview>,
    level: u32,
}

enum CheckResult {
    Measured(evidence::Report),
    Captured(MipPair),
}

impl MipPair {
    fn adjacent(&self, direction: i32) -> Option<u32> {
        let next = self.level.checked_add_signed(direction)?;
        self.current
            .iter()
            .flatten()
            .chain(&self.proposed)
            .any(|frame| frame.level == next)
            .then_some(next)
    }
}

pub(super) fn saved(db: &Db, review: &ReviewItem, plan: &ImportPlan) -> Option<evidence::Report> {
    match evidence::read(db, review, plan) {
        Ok(report) => report,
        Err(error) => {
            tracing::warn!(%error, "Could not read the saved Unity import comparison");
            None
        }
    }
}

async fn check(
    studio: Arc<Studio>,
    review: ReviewItem,
    plan: ImportPlan,
    mode: Check,
) -> Result<CheckResult> {
    let cfg = studio.config().unity;
    ensure!(cfg.allow_batch, "Local Unity batch checks are disabled.");
    let snapshot = evidence::prepare(&studio.db, &review, &plan)?;
    let ext = snapshot.extension();
    ensure!(
        matches!(mode, Check::Measure) || ext == "png",
        "Mips require an imported PNG"
    );
    let current = match &snapshot.current {
        Some(input) => Some(import(input, ext, cfg.editor_path.clone(), mode).await?),
        None => None,
    };
    let proposed = import(&snapshot.proposed, ext, cfg.editor_path, mode).await?;
    if matches!(mode, Check::Mips) {
        snapshot.verify_current(&studio.db, &review, &plan)?;
        let level = current
            .iter()
            .flat_map(|side| &side.mips)
            .chain(&proposed.mips)
            .map(|frame| frame.level)
            .min()
            .context("Unity did not return any preview levels")?;
        return Ok(CheckResult::Captured(MipPair {
            current: current.map(|side| side.mips),
            proposed: proposed.mips,
            level,
        }));
    }
    Ok(CheckResult::Measured(evidence::record(
        &studio.db,
        &review,
        &plan,
        &snapshot,
        current.as_ref().map(|side| &side.properties),
        &proposed.properties,
    )?))
}

async fn import(
    input: &evidence::Input,
    ext: &str,
    editor: Option<PathBuf>,
    mode: Check,
) -> Result<Import> {
    if matches!(mode, Check::Mips) {
        return scratch_import::capture_mips(input, editor).await;
    }
    let properties = scratch_import::measure(
        &input.bytes,
        input.metadata.as_deref(),
        &input.resources,
        ext,
        &input.sha256,
        editor,
    )
    .await?;
    Ok(Import {
        properties,
        mips: Vec::new(),
    })
}

fn summary(measurement: &evidence::Measurement) -> String {
    let data = &measurement.properties;
    match data["type"].as_str() {
        Some("Texture2D") => format!("{} × {} px", data["width"], data["height"]),
        Some("AudioClip") => format!("{} Hz · {} ch", data["rate"], data["channels"]),
        Some("GameObject") if data["importedTriangles"].is_u64() => {
            format!(
                "{} vertices · {} stored triangles",
                data["importedVertices"], data["importedTriangles"]
            )
        }
        _ => format!("{} mesh uses", data["meshes"]),
    }
}

fn texture_details(data: &Value) -> (Option<String>, Option<&str>) {
    if data["type"] != "Texture2D" {
        return (None, None);
    }
    let levels = data["mipLevels"].as_u64().map(|levels| match levels {
        1 => "1 mip level".into(),
        _ => format!("{levels} mip levels"),
    });
    (levels, data["graphicsFormat"].as_str())
}

fn texture_formats(current: Option<&str>, proposed: Option<&str>) -> Vec<String> {
    match (current, proposed) {
        (Some(current), Some(proposed)) if current == proposed => {
            vec![format!("Both use {current}")]
        }
        (current, proposed) => [
            current.map(|format| format!("Current: {format}")),
            proposed.map(|format| format!("Proposed: {format}")),
        ]
        .into_iter()
        .flatten()
        .collect(),
    }
}

fn side(name: &str, photo: Option<&Photo>, report: Option<&evidence::Measurement>) -> Div {
    col()
        .flex_1()
        .min_w_0()
        .gap_1()
        .child(label(name).text_xs())
        .when_some(
            photo.map(|p| format!("Source {}×{}", p.width, p.height)),
            |d, text| d.child(label(text).text_xs()),
        )
        .when_some(report, |d, measure| {
            let count = measure
                .resources
                .keys()
                .filter(|name| !name.ends_with(".meta"))
                .count();
            let (mips, _) = texture_details(&measure.properties);
            d.child(div().text_xs().child(summary(measure)))
                .when_some(mips, |d, text| d.child(label(text).text_xs()))
                .when_some(
                    measure.properties["nativeMemoryBytes"].as_u64(),
                    |d, bytes| d.child(label(format!("Unity memory {bytes} B")).text_xs()),
                )
                .when_some(measure.properties["widthMetres"].as_f64(), |d, width| {
                    d.child(label(format!("X width {width:.3} m")).text_xs())
                })
                .when(count > 0, |d| {
                    d.child(label(format!("{count} verified linked")).text_xs())
                })
                .child(
                    label(if measure.copied_metadata {
                        "Copied importer settings"
                    } else {
                        "Default importer settings"
                    })
                    .text_xs(),
                )
        })
}

fn instance_triangles(properties: &Value) -> Option<u64> {
    if let Some(count) = properties["importedInstanceTriangles"].as_u64() {
        return Some(count);
    }
    // Older results only measured unique meshes. They are sufficient when
    // each mesh appears once in the imported model.
    let uses = properties["meshes"].as_u64()?;
    (properties["uniqueMeshes"].as_u64()? == uses)
        .then(|| properties["importedTriangles"].as_u64())
        .flatten()
}

fn budget_side(measurement: Option<&evidence::Measurement>, limit: u64) -> Div {
    let cell = div().flex_1().min_w_0().text_xs();
    let Some(measurement) = measurement else {
        return cell.child(label("No file at destination"));
    };
    match instance_triangles(&measurement.properties) {
        Some(count) => cell
            .when(count > limit, |cell| cell.text_color(rgb(WARN)))
            .child(format!(
                "{count} · {}",
                versions::budget_margin(limit, count)
            )),
        None => cell.child(label("Recheck in Unity")),
    }
}

fn imported_budget(report: &evidence::Report, limit: u64) -> Div {
    col()
        .gap_1()
        .child(label(format!("Instance triangles · source limit {limit}")).text_xs())
        .child(
            row()
                .items_start()
                .gap_2()
                .child(budget_side(report.current.as_ref(), limit))
                .child(budget_side(Some(&report.proposed), limit)),
        )
}

fn linked_texture_text(side: Option<&evidence::Measurement>, name: &str) -> String {
    let Some(side) = side else {
        return "No prior model".into();
    };
    if !side.resources.contains_key(name) {
        return "Not a linked resource".into();
    }
    let Some(texture) = side.properties["linkedTextures"].get(name) else {
        return "Not measured".into();
    };
    match (
        texture["type"].as_str(),
        texture["width"].as_u64(),
        texture["height"].as_u64(),
        texture["bound"].as_bool(),
    ) {
        (Some("Texture2D"), Some(width), Some(height), Some(bound)) if width > 0 && height > 0 => {
            let state = if bound { "Bound" } else { "Unbound" };
            format!("{width} × {height} · {state}")
        }
        (Some("Cubemap"), _, _, _) => "Cubemap".into(),
        _ => "Unavailable".into(),
    }
}

fn linked_imports(report: &evidence::Report) -> Option<Div> {
    let current = report.current.as_ref();
    let proposed = Some(&report.proposed);
    let names: std::collections::BTreeSet<_> = [current, proposed]
        .into_iter()
        .flatten()
        .filter_map(|side| side.properties["linkedTextures"].as_object())
        .flat_map(|textures| textures.keys())
        .collect();
    if names.is_empty() {
        return None;
    }
    let side = |title: &'static str, model: Option<&evidence::Measurement>, name: &str| {
        col()
            .flex_1()
            .min_w_0()
            .child(label(title).text_xs())
            .child(div().text_xs().child(linked_texture_text(model, name)))
    };
    Some(
        col()
            .gap_2()
            .child(label("Linked texture import").text_xs())
            .children(names.into_iter().map(|name| {
                col().child(label(name.clone()).text_xs().truncate()).child(
                    row()
                        .items_start()
                        .gap_2()
                        .child(side("Current", current, name))
                        .child(side("Proposed", proposed, name)),
                )
            })),
    )
}

fn mip_side(name: &str, frames: Option<&[MipPreview]>, level: u32) -> Div {
    let side = col()
        .flex_1()
        .min_w_0()
        .gap_1()
        .child(label(name).text_xs());
    let Some(frames) = frames else {
        return side.child(label("No file at destination").text_xs());
    };
    let Some(frame) = frames.iter().find(|frame| frame.level == level) else {
        return side.child(label("Level unavailable for this import").text_xs());
    };
    side.child(label(format!("{} × {} px", frame.width, frame.height)).text_xs())
        .child(
            div()
                .h(px(132.))
                .w_full()
                .bg(rgb(0x111621))
                .rounded_md()
                .overflow_hidden()
                .child(
                    img(frame.image.clone())
                        .w_full()
                        .h_full()
                        .object_fit(ObjectFit::Contain),
                ),
        )
}

fn mip_pair(
    pair: &MipPair,
    b: &Browser,
    scope: &Option<OutputScope>,
    cx: &Context<StudioApp>,
) -> Div {
    let mut controls = row().gap_2().flex_wrap();
    let expected = pair.level;
    for (direction, id, title) in [
        (-1, "review-mip-previous", "Previous mip"),
        (1, "review-mip-next", "Next mip"),
    ] {
        let next = pair.adjacent(direction);
        let control = if let Some(next) = next {
            inspect_control(tool(id, title, false), true).on_click(OutputScope::inspect(
                scope,
                b,
                cx,
                move |app, window, cx| {
                    if !app.editor_unobstructed()
                        || !window.is_window_active()
                        || cx.active_window() != Some(window.window_handle())
                    {
                        return;
                    }
                    if let Some(pair) =
                        app.editor
                            .outputs
                            .importer_check
                            .mips
                            .as_mut()
                            .filter(|pair| {
                                pair.level == expected && pair.adjacent(direction) == Some(next)
                            })
                    {
                        pair.level = next;
                        cx.notify();
                    }
                },
            ))
        } else {
            row().id(id).h(px(25.)).px_2().child(label(title))
        };
        controls = controls.child(control);
    }
    col()
        .gap_1()
        .child(label(format!("Imported Unity mip {}", pair.level)).text_xs())
        .child(controls)
        .child(
            row()
                .items_start()
                .gap_2()
                .child(mip_side("Current", pair.current.as_deref(), pair.level))
                .child(mip_side("Proposed", Some(&pair.proposed), pair.level)),
        )
}

impl StudioApp {
    pub(super) fn review_import_check(&self, item: &Item, cx: &mut Context<Self>) -> Option<Div> {
        let review = item.decision_target()?;
        let b = &self.editor.outputs;
        let data = b.loaded.as_ref()?;
        let comparison = data.comparison.as_ref()?;
        if !evidence::supported(&comparison.plan) {
            return None;
        }
        let waiting = self.revising_checkouts.contains(&review.worktree);
        let can_check = self
            .backend
            .studio()
            .is_some_and(|studio| studio.config().unity.allow_batch);
        let mut card = col()
            .gap_1()
            .p_2()
            .rounded_md()
            .bg(rgb(0x202838))
            .child(label("Unity import comparison").text_xs());
        let measurements = comparison.unity.as_ref().map(|report| {
            col()
                .gap_1()
                .child(
                    row()
                        .items_start()
                        .gap_2()
                        .child(match &report.current {
                            Some(current) => {
                                side("Current", comparison.current.as_ref(), Some(current))
                            }
                            None => col()
                                .flex_1()
                                .child(label("Current").text_xs())
                                .child(label("No file at destination").text_xs()),
                        })
                        .child(side(
                            "Proposed",
                            data.photo.as_ref(),
                            Some(&report.proposed),
                        )),
                )
                .children(
                    texture_formats(
                        report
                            .current
                            .as_ref()
                            .and_then(|side| texture_details(&side.properties).1),
                        texture_details(&report.proposed.properties).1,
                    )
                    .into_iter()
                    .map(|text| label(text).text_xs()),
                )
                .children(linked_imports(report))
                .when_some(comparison.verified_triangle_limit(), |card, limit| {
                    card.child(imported_budget(report, limit))
                })
                .child(
                    label(format!(
                        "Isolated Unity {SCRATCH_EDITOR} · project settings can differ"
                    ))
                    .text_xs(),
                )
        });
        let scope = OutputScope::capture(self);
        if let Some(pair) = &b.importer_check.mips {
            card = card.child(mip_pair(pair, b, &scope, cx));
        }
        if let Some(checking) = b.importer_check.checking {
            return Some(
                card.child(
                    label(match checking {
                        Check::Measure => "Measuring the reviewed copies in isolated Unity…",
                        Check::Mips => "Capturing imported mip levels in isolated Unity…",
                    })
                    .text_xs(),
                )
                .children(measurements),
            );
        }
        if let Some(error) = &b.importer_check.error {
            card = card.child(div().text_xs().text_color(rgb(WARN)).child(error.clone()));
        }
        if !can_check {
            return Some(
                card.child(label("Local Unity batch checks are disabled.").text_xs())
                    .children(measurements),
            );
        }
        if waiting || b.confirm || b.pending.is_some() || self.editor.lab.is_some() {
            return Some(card.children(measurements));
        }
        let selection = b.request.as_ref().map(Arc::downgrade)?;
        let action = |id, title, mode| {
            let selection = selection.clone();
            let plan = comparison.plan.clone();
            let review = review.clone();
            inspect_control(tool(id, title, false), true).on_click(OutputScope::inspect(
                &scope,
                b,
                cx,
                move |s, window, cx| {
                    if window.is_window_active()
                        && cx.active_window() == Some(window.window_handle())
                    {
                        s.start_review_import_check(&selection, &review, &plan, mode, cx);
                    }
                },
            ))
        };
        let mut actions = row().gap_2().flex_wrap();
        if comparison.plan.files.first().is_some_and(|file| {
            Path::new(&file.destination)
                .extension()
                .is_some_and(|ext| ext == "png")
        }) {
            actions = actions.child(action(
                "review-unity-import-mips",
                if b.importer_check.mips.is_some() {
                    "Recapture Unity mips"
                } else {
                    "Capture Unity mips"
                },
                Check::Mips,
            ));
        }
        let actions = actions.child(action(
            "review-unity-import-check",
            if comparison.unity.is_some() {
                "Check again in Unity"
            } else {
                "Measure in Unity"
            },
            Check::Measure,
        ));
        Some(card.child(actions).children(measurements))
    }

    fn start_review_import_check(
        &mut self,
        selection: &std::sync::Weak<()>,
        review: &ReviewItem,
        plan: &ImportPlan,
        mode: Check,
        cx: &mut Context<Self>,
    ) {
        let Some(scope) = OutputScope::capture(self) else {
            return;
        };
        let Some(studio) = self.backend.studio() else {
            return;
        };
        if !self.editor_unobstructed()
            || !studio.config().unity.allow_batch
            || self.revising_checkouts.contains(&review.worktree)
            || self.editor.lab.is_some()
        {
            return;
        }
        let b = &mut self.editor.outputs;
        if b.importer_check.checking.is_some()
            || b.loading
            || b.confirm
            || b.pending.is_some()
            || !b
                .request
                .as_ref()
                .is_some_and(|key| selection.ptr_eq(&Arc::downgrade(key)))
            || !b
                .chosen
                .as_ref()
                .and_then(Item::decision_target)
                .is_some_and(|shown| crate::app::decisions::same_row(shown, review))
        {
            return;
        }
        b.importer_check.clear(cx);
        b.importer_check.checking = Some(mode);
        let selection = selection.clone();
        let plan = plan.clone();
        let task = self
            .backend
            .rt
            .spawn(check(studio, review.clone(), plan.clone(), mode));
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |s, cx| {
                if !scope.reviewing(s) {
                    return;
                }
                let b = &mut s.editor.outputs;
                if !b.request.as_ref().is_some_and(|k| selection.ptr_eq(&Arc::downgrade(k))) {
                    return;
                }
                b.importer_check.checking = None;
                if let Some(comparison) = b.loaded.as_mut().and_then(|d| d.comparison.as_mut())
                    .filter(|c| c.plan == plan)
                {
                    match result {
                        Ok(Ok(CheckResult::Measured(report))) => comparison.unity = Some(report),
                        Ok(Ok(CheckResult::Captured(mips))) => b.importer_check.mips = Some(mips),
                        Ok(Err(error)) => {
                            if matches!(mode, Check::Measure) || error.is::<evidence::ReviewChanged>() {
                                comparison.unity = None;
                            }
                            b.importer_check.error = Some(
                                if error.is::<evidence::ReviewChanged>() {
                                    "The review or its importer changed. Refresh Review."
                                } else if scratch_import::is_storage_full(&error) {
                                    scratch_import::STORAGE_FULL_MESSAGE
                                } else {
                                    tracing::warn!(%error, "Unity review import check failed");
                                    match mode {
                                        Check::Measure => "Unity could not measure this submission. Check the Studio log.",
                                        Check::Mips => "Unity could not capture exact mip levels for this submission. Check the Studio log.",
                                    }
                                }.into()
                            );
                        }
                        Err(error) => {
                            tracing::warn!(%error, "Unity review import measurement stopped");
                            b.importer_check.error = Some("The Unity measurement stopped. Refresh Review.".into());
                        }
                    }
                }
                cx.notify();
            });
        }).detach();
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exposes_only_saved_unity_texture_details() {
        let old = json!({"type":"Texture2D","width":64,"height":64});
        assert_eq!(texture_details(&old), (None, None));

        let mipped = json!({"type":"Texture2D","mipLevels":7,"graphicsFormat":"RGBA_DXT5_UNorm"});
        assert_eq!(
            texture_details(&mipped),
            (Some("7 mip levels".into()), Some("RGBA_DXT5_UNorm"))
        );
        let base_only = json!({"type":"Texture2D","mipLevels":1});
        assert_eq!(
            texture_details(&base_only),
            (Some("1 mip level".into()), None)
        );

        let mesh = json!({"type":"GameObject","mipLevels":7,"graphicsFormat":"RGBA_DXT5_UNorm"});
        assert_eq!(texture_details(&mesh), (None, None));
    }

    #[test]
    fn keeps_formats_readable_without_merging_different_imports() {
        assert_eq!(
            texture_formats(Some("RGBA_DXT1_UNorm"), Some("RGBA_DXT1_UNorm")),
            ["Both use RGBA_DXT1_UNorm"]
        );
        assert_eq!(
            texture_formats(Some("RGBA_DXT1_UNorm"), Some("RGBA_DXT5_UNorm")),
            ["Current: RGBA_DXT1_UNorm", "Proposed: RGBA_DXT5_UNorm"]
        );
        assert_eq!(
            texture_formats(None, Some("RGBA_DXT5_UNorm")),
            ["Proposed: RGBA_DXT5_UNorm"]
        );
        assert!(texture_formats(None, None).is_empty());
    }

    #[test]
    fn linked_texture_labels_distinguish_absence_from_old_or_incomplete_evidence() {
        let recorded = evidence::Measurement {
            properties: json!({"linkedTextures": {
                "Shared.png": {"type":"Texture2D", "width":512, "height":128, "bound":true},
                "Unused.png": {"type":"Texture2D", "width":64, "height":32, "bound":false},
                "Broken.png": {"type":"Texture2D", "width":16, "height":16}
            }}),
            metadata_sha256: String::new(),
            copied_metadata: false,
            resources: ["Shared.png", "Unused.png", "Broken.png", "Legacy.png"]
                .into_iter()
                .map(|name| (name.into(), String::new()))
                .collect(),
        };
        assert_eq!(
            linked_texture_text(Some(&recorded), "Shared.png"),
            "512 × 128 · Bound"
        );
        assert_eq!(
            linked_texture_text(Some(&recorded), "Unused.png"),
            "64 × 32 · Unbound"
        );
        assert_eq!(
            linked_texture_text(Some(&recorded), "Broken.png"),
            "Unavailable"
        );
        assert_eq!(
            linked_texture_text(Some(&recorded), "Renamed.png"),
            "Not a linked resource"
        );
        assert_eq!(
            linked_texture_text(Some(&recorded), "Legacy.png"),
            "Not measured"
        );
        assert_eq!(linked_texture_text(None, "Shared.png"), "No prior model");
    }

    #[test]
    fn import_budget_counts_shared_mesh_instances_and_handles_old_reports() {
        let mut props = json!({
            "meshes": 3, "uniqueMeshes": 1, "importedTriangles": 120,
            "importedInstanceTriangles": 360
        });
        assert_eq!(instance_triangles(&props), Some(360));
        assert_eq!(versions::budget_margin(300, 360), "60 over");
        props
            .as_object_mut()
            .unwrap()
            .remove("importedInstanceTriangles");
        assert_eq!(instance_triangles(&props), None);
        props["meshes"] = json!(1);
        assert_eq!(instance_triangles(&props), Some(120));
        assert_eq!(versions::budget_margin(300, 120), "180 under");
    }
}
