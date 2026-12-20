//! Local, on-demand previews of unsent request attachments.
use super::*;
use gpui::{ObjectFit, RenderImage, img};
use std::{
    fs::File,
    io::{Cursor, Read},
    path::Path,
};

pub(in crate::app) const MAX_BYTES: u64 = 32 * 1024 * 1024;
static PREVIEW_DECODES: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(2);

pub(in crate::app) struct Preview {
    path: PathBuf,
    origin: Tab,
    request: Arc<()>,
    detail: bool,
    result: Option<Result<Picture, String>>,
}

struct Picture {
    image: Arc<RenderImage>,
    width: u32,
    height: u32,
}

fn decode(path: &Path) -> anyhow::Result<Picture> {
    let metadata = path.metadata()?;
    anyhow::ensure!(metadata.is_file(), "This reference is no longer a file.");
    anyhow::ensure!(
        metadata.len() <= MAX_BYTES,
        "This reference exceeds the 32 MiB preview limit."
    );
    let mut bytes = Vec::new();
    File::open(path)?
        .take(MAX_BYTES + 1)
        .read_to_end(&mut bytes)?;
    anyhow::ensure!(
        bytes.len() as u64 <= MAX_BYTES,
        "This reference exceeds the 32 MiB preview limit."
    );

    let mut reader = image::ImageReader::new(Cursor::new(bytes));
    if let Some(format) = path
        .extension()
        .and_then(std::ffi::OsStr::to_str)
        .and_then(image::ImageFormat::from_extension)
    {
        reader.set_format(format);
    }
    let mut reader = reader.with_guessed_format()?;
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(8192);
    limits.max_image_height = Some(8192);
    limits.max_alloc = Some(96 * 1024 * 1024);
    reader.limits(limits);
    let source = reader.decode()?;
    let image = lighting::to_render_image(source.thumbnail(960, 640).into_rgba8());
    Ok(Picture {
        image,
        width: source.width(),
        height: source.height(),
    })
}

impl StudioApp {
    pub(in crate::app) fn retire_request_preview(&mut self, cx: &mut Context<Self>) {
        if let Some(Preview {
            result: Some(Ok(picture)),
            ..
        }) = self.workspace_ui.request_preview.take()
        {
            cx.defer(move |cx| cx.drop_image(picture.image, None));
        }
    }

    pub(in crate::app) fn close_request_preview_for(
        &mut self,
        path: &Path,
        cx: &mut Context<Self>,
    ) {
        if self
            .workspace_ui
            .request_preview
            .as_ref()
            .is_some_and(|preview| preview.path == path)
        {
            self.retire_request_preview(cx);
        }
    }

    pub(super) fn select_request_preview(
        &mut self,
        owner: &workspace::draft_owner::Owner<studio_core::engine::Studio>,
        path: PathBuf,
        cx: &mut Context<Self>,
    ) {
        let active = self.backend.studio();
        if !owner.owns(active.as_ref())
            || !active
                .as_ref()
                .is_some_and(|studio| self.workspace_ui.owns_draft(studio))
            || !self.attachments.contains(&path)
        {
            return;
        }
        self.retire_request_preview(cx);
        let request = Arc::new(());
        self.workspace_ui.request_preview = Some(Preview {
            path: path.clone(),
            origin: self.tab,
            request: request.clone(),
            detail: false,
            result: None,
        });
        let active = Arc::downgrade(&request);
        let load = self.backend.rt.spawn(async move {
            let _permit = PREVIEW_DECODES.acquire().await.ok()?;
            if active.strong_count() == 0 {
                return None;
            }
            Some(
                tokio::task::spawn_blocking(move || {
                    decode(&path).map_err(|error| match error.downcast_ref::<image::ImageError>() {
                        Some(image::ImageError::Limits(_)) => {
                            "This reference is too large to preview.".to_owned()
                        }
                        Some(_) => "This image format or file cannot be previewed.".to_owned(),
                        None => error.to_string(),
                    })
                })
                .await
                .unwrap_or_else(|_| Err("Preview interrupted.".to_owned())),
            )
        });
        let active = Arc::downgrade(&request);
        cx.spawn(async move |this, cx| {
            let result = match load.await {
                Ok(Some(result)) => result,
                Ok(None) => return,
                Err(_) => Err("Preview interrupted.".to_owned()),
            };
            let _ = this.update(cx, move |app, cx| {
                let Some(preview) = app.workspace_ui.request_preview.as_mut().filter(|preview| {
                    active.ptr_eq(&Arc::downgrade(&preview.request))
                        && app.attachments.contains(&preview.path)
                }) else {
                    return;
                };
                preview.result = Some(result);
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    pub(in crate::app) fn request_preview_panel(&self, cx: &mut Context<Self>) -> Option<gpui::Div> {
        let preview = self.workspace_ui.request_preview.as_ref()?;
        let active = self.backend.studio()?;
        if self.tab != preview.origin || !self.workspace_ui.owns_draft(&active) || !self.attachments.contains(&preview.path) {
            return None;
        }
        let file = preview.path.file_name()?;
        let display = preview
            .path
            .parent()
            .and_then(Path::file_name)
            .map(|folder| Path::new(folder).join(file))
            .unwrap_or_else(|| PathBuf::from(file));
        let path_tip = preview.path.display().to_string();
        let close = Arc::downgrade(&preview.request);
        let preview_toolbar = div()
            .flex()
            .items_center()
            .justify_between()
            .gap_2()
            .child(hint("Reference preview"))
            .child(preview_control(
                "close-request-preview",
                "Close preview",
                cx,
                move |app, cx| {
                    if app
                        .workspace_ui
                        .request_preview
                        .as_ref()
                        .is_some_and(|p| close.ptr_eq(&Arc::downgrade(&p.request)))
                    {
                        app.retire_request_preview(cx);
                        cx.notify();
                    }
                },
            ));
        let body = match &preview.result {
            None => hint("Loading reference…"),
            Some(Err(reason)) => hint(reason.clone()),
            Some(Ok(picture)) => {
                let request = Arc::downgrade(&preview.request);
                let label = if preview.detail {
                    "Fit preview"
                } else {
                    "Enlarge preview"
                };
                div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(hint(format!("{} × {} px", picture.width, picture.height)))
                            .child(preview_control(
                                "resize-request-preview",
                                label,
                                cx,
                                move |app, cx| {
                                    if let Some(p) = app
                                        .workspace_ui
                                        .request_preview
                                        .as_mut()
                                        .filter(|p| request.ptr_eq(&Arc::downgrade(&p.request)))
                                    {
                                        p.detail = !p.detail;
                                        cx.notify();
                                    }
                                },
                            )),
                    )
                    .child(if preview.detail {
                        let size = picture.image.size(0);
                        div()
                            .id("request-reference-detail")
                            .w_full()
                            .h(px(240.))
                            .overflow_scroll()
                            .rounded_md()
                            .bg(rgb(RAIL))
                            .child(
                                img(picture.image.clone())
                                    .w(px(usize::from(size.width) as f32))
                                    .h(px(usize::from(size.height) as f32)),
                            )
                            .into_any_element()
                    } else {
                        div()
                            .w_full()
                            .h(px(138.))
                            .rounded_md()
                            .bg(rgb(RAIL))
                            .child(
                                img(picture.image.clone())
                                    .size_full()
                                    .object_fit(ObjectFit::Contain),
                            )
                            .into_any_element()
                    })
            }
        };
        Some(
            div()
                .flex()
                .flex_col()
                .gap_1()
                .rounded_md()
                .border_1()
                .border_color(rgb(BORDER))
                .p_2()
                .child(preview_toolbar)
                .child(
                    div()
                        .id("request-reference-name")
                        .w_full()
                        .truncate()
                        .text_xs()
                        .tooltip(super::super::perf::tip(path_tip))
                        .child(display.display().to_string()),
                )
                .child(body),
        )
    }
}

fn preview_control<F>(
    id: &'static str,
    label: &'static str,
    cx: &mut Context<StudioApp>,
    action: F,
) -> gpui::Stateful<gpui::Div>
where
    F: Fn(&mut StudioApp, &mut Context<StudioApp>) + Clone + 'static,
{
    let click = action.clone();
    button(id, label, MUTED)
        .tab_index(0)
        .focus(|style| style.border_color(rgb(TEXT)))
        .on_click(cx.listener(move |app, _, _, cx| click(app, cx)))
        .on_key_down(
            cx.listener(move |app, event: &gpui::KeyDownEvent, window, cx| {
                if event.keystroke.key == "enter"
                    && event.keystroke.modifiers == Default::default()
                    && !event.prefer_character_input
                    && window.pending_input().is_none()
                {
                    cx.stop_propagation();
                    if !event.is_held {
                        action(app, cx);
                    }
                }
            }),
        )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn attachment_preview_is_bounded_and_keeps_original_dimensions() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("reference.png");
        image::RgbaImage::from_pixel(1200, 600, image::Rgba([240, 24, 18, 255]))
            .save(&path)
            .unwrap();
        let picture = decode(&path).unwrap();
        assert_eq!((picture.width, picture.height), (1200, 600));
        let size = picture.image.size(0);
        assert_eq!(
            (usize::from(size.width), usize::from(size.height)),
            (960, 480)
        );
        assert!(decode(dir.path()).is_err());
        File::create(&path).unwrap().set_len(MAX_BYTES + 1).unwrap();
        assert!(decode(&path).is_err());
        std::fs::write(&path, b"corrupt").unwrap();
        assert!(decode(&path).is_err());
    }
}
