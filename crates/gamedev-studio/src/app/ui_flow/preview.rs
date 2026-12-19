use super::{gen, uf, Screen, StudioApp};
use crate::widgets::{button, chip, theme::*};
use gpui::{div, img, prelude::*, px, rgb, Context, Div, ObjectFit, RenderImage, SharedString};
use std::{path::Path, sync::Arc};
use studio_media::uxml::{
    default_matrix, render_matrix, MatrixOptions, Resolution, ResolutionReport,
};

#[derive(Default)]
pub(super) struct Preview {
    pub(super) busy: bool,
    capture: Option<Capture>,
}

struct Capture {
    draft: Screen,
    resolution: Resolution,
    result: Result<LayoutEstimate, String>,
}

struct LayoutEstimate {
    report: ResolutionReport,
    image: Arc<RenderImage>,
}

fn render_draft(
    root: &Path,
    draft: &Screen,
    resolution: Resolution,
) -> anyhow::Result<LayoutEstimate> {
    anyhow::ensure!(uf::valid_id(&draft.id), "The screen needs a valid ID.");
    anyhow::ensure!(
        draft.elements.len() <= 256,
        "Layout estimates support up to 256 elements per screen."
    );
    let uxml = gen::render_uxml(draft);
    let uss = gen::render_uss(draft, &gen::project_tokens(root));
    anyhow::ensure!(
        uxml.len() + uss.len() <= 1024 * 1024,
        "The generated layout exceeds 1 MiB."
    );
    let tmp = tempfile::tempdir()?;
    let name = gen::pascal(&draft.id);
    let layout = tmp.path().join(format!("{name}.uxml"));
    std::fs::write(&layout, uxml)?;
    std::fs::write(tmp.path().join(format!("{name}.uss")), uss)?;
    let opts = MatrixOptions {
        resolutions: vec![resolution],
        out_dir: Some(tmp.path().join("previews")),
        ..Default::default()
    };
    let mut report = render_matrix(&layout, &opts)?
        .per_resolution
        .pop()
        .ok_or_else(|| anyhow::anyhow!("No layout estimate was produced."))?;
    let png = report
        .png_path
        .take()
        .ok_or_else(|| anyhow::anyhow!("No wireframe was produced."))?;
    let image = super::super::lighting::to_render_image(image::open(png)?.into_rgba8());
    Ok(LayoutEstimate { report, image })
}

impl Preview {
    pub(super) fn clear(&mut self) {
        self.capture = None;
    }
}

impl StudioApp {
    fn ui_flow_render_draft(&mut self, resolution: Resolution, cx: &mut Context<Self>) {
        let Some(studio) = self.backend.studio() else {
            return;
        };
        let Some(screen) = self.ui_flow.selected_screen() else {
            return;
        };
        if self.ui_flow.preview.busy {
            return;
        }
        let draft = screen.clone();
        let root = studio.paths.root.clone();
        let studio = Arc::downgrade(&studio);
        self.ui_flow.preview.busy = true;
        self.ui_flow.preview.clear();
        let input = draft.clone();
        let size = resolution.clone();
        let task = self
            .backend
            .rt
            .spawn_blocking(move || render_draft(&root, &input, size));
        cx.spawn(async move |this, cx| {
            let result = match task.await {
                Ok(result) => result.map_err(|e| e.to_string()),
                Err(_) => Err("The layout preview stopped. Choose a size to retry.".into()),
            };
            let _ = this.update(cx, move |app, cx| {
                app.ui_flow.preview.busy = false;
                let same_project = app
                    .backend
                    .studio()
                    .is_some_and(|s| studio.ptr_eq(&Arc::downgrade(&s)));
                if same_project && app.ui_flow.selected_screen() == Some(&draft) {
                    app.ui_flow.preview.capture = Some(Capture {
                        draft,
                        resolution,
                        result,
                    });
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    pub(super) fn ui_flow_preview(&self, screen: &Screen, cx: &mut Context<Self>) -> Div {
        let preview = &self.ui_flow.preview;
        let capture = preview.capture.as_ref().filter(|c| &c.draft == screen);
        let mut sizes = div().flex().flex_wrap().gap_1().items_center();
        if preview.busy {
            sizes = sizes.child(chip("Rendering layout…", WARN));
        } else {
            for (i, size) in default_matrix().into_iter().enumerate() {
                let color = if capture.is_some_and(|c| c.resolution == size) {
                    ACCENT
                } else {
                    MUTED
                };
                sizes = sizes.child(
                    button(("uf-preview-size", i as u64), size.name.clone(), color).on_click(
                        cx.listener(move |app, _, _, cx| {
                            app.ui_flow_render_draft(size.clone(), cx)
                        }),
                    ),
                );
            }
        }
        let summary = div().text_xs().text_color(rgb(MUTED)).child(format!(
            "{} · Select a size to preview the draft wireframe and layout checks. Unity font and runtime checks run separately.",
            screen.display_title()
        ));
        let panel = self
            .nav
            .sections
            .panel("Layout preview")
            .child(summary)
            .child(sizes);
        match capture.map(|c| &c.result) {
            None if preview.capture.is_some() => panel.child(
                div()
                    .text_xs()
                    .text_color(rgb(WARN))
                    .child("Choose a size to preview the current draft."),
            ),
            None => panel,
            Some(Err(error)) => {
                panel.child(div().text_xs().text_color(rgb(WARN)).child(error.clone()))
            }
            Some(Ok(estimate)) => {
                let report = &estimate.report;
                let has_issue = !report.pass || !report.safe_zone_violations.is_empty();
                let findings = [
                    format!("{} overlaps", report.overlaps.len()),
                    format!("{} offscreen", report.offscreen.len()),
                    format!("{} text overflows", report.text_overflow.len()),
                    format!("{} safe-zone warnings", report.safe_zone_violations.len()),
                ]
                .join(" · ");
                let names = report
                    .overlaps
                    .iter()
                    .map(|v| format!("Overlap · {} / {}", v.a, v.b))
                    .chain(
                        report
                            .offscreen
                            .iter()
                            .map(|v| format!("Offscreen · {}", v.element)),
                    )
                    .chain(
                        report
                            .text_overflow
                            .iter()
                            .map(|v| format!("Text overflow · {}", v.element)),
                    )
                    .chain(
                        report
                            .safe_zone_violations
                            .iter()
                            .map(|v| format!("Safe zone · {}", v.element)),
                    );
                panel
                    .child(chip(
                        format!("{} × {}", report.width, report.height),
                        ACCENT,
                    ))
                    .child(
                        img(estimate.image.clone())
                            .w_full()
                            .h(px(204.))
                            .object_fit(ObjectFit::Contain),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(rgb(if has_issue { WARN } else { OK }))
                            .child(findings),
                    )
                    .children(names.take(8).map(|name| {
                        div()
                            .text_xs()
                            .text_color(rgb(TEXT))
                            .child(SharedString::from(name))
                    }))
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preview_checks_the_unsaved_draft_without_writing_project_files() {
        let dir = tempfile::tempdir().unwrap();
        let mut draft = uf::Flow::starter().screens.remove(0);
        let mut overlap = draft.elements[1].clone();
        overlap.id = "extra".into();
        draft.elements.push(overlap);
        let result = render_draft(dir.path(), &draft, default_matrix().remove(2)).unwrap();
        assert_eq!((result.report.width, result.report.height), (2560, 1080));
        assert!(result
            .report
            .overlaps
            .iter()
            .any(|o| o.a == "Button#extra" || o.b == "Button#extra"));
        assert!(result.report.png_path.is_none());
        assert!(std::fs::read_dir(dir.path()).unwrap().next().is_none());
    }
}
