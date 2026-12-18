use super::*;
use gpui::{Bounds, RenderImage, canvas, fill, point, size};
use std::{fs, io::Read};
use studio_core::{
    anim2d::SheetDoc,
    review::{forge, sha256_file},
    tool_preview::Asset,
};

pub(super) struct PackedSheet {
    cache: Arc<tempfile::TempDir>,
    origin: Option<forge::Origin>,
    visit: Arc<()>,
    root: PathBuf,
    spec: Anim2dSpec,
    files: [Asset; 2],
    doc: SheetDoc,
    atlas: Arc<RenderImage>,
    frame: usize,
}

fn local_file(root: &Path, file: &Path) -> anyhow::Result<()> {
    anyhow::ensure!(
        file.starts_with(root) && file.is_file() && file.canonicalize()? == file,
        "A linked or missing animation source needs attention."
    );
    Ok(())
}

fn build(root: &Path, source: &Path, spec: Anim2dSpec) -> anyhow::Result<PackedSheet> {
    let root = root.canonicalize()?;
    let source = root.join(source);
    local_file(&root, &source)?;
    let saved = fs::read_to_string(&source)?;
    let base = Path::new(&spec.base);
    let origin = base
        .extension()
        .and_then(|ext| ext.to_str())
        .filter(|ext| ext.eq_ignore_ascii_case("png"))
        .and_then(|_| forge::read_source(&root, base).ok())
        .map(|bytes| forge::Origin {
            source: base.to_owned(),
            sha256: forge::digest(&bytes),
            recipe: format!("Sprite sheet · {}", spec.name),
        });
    anyhow::ensure!(
        anim2d::parse(&saved)? == spec,
        "The saved animation set changed."
    );
    let problems = anim2d::validate(&spec);
    anyhow::ensure!(problems.is_empty(), "{}", problems.join(" · "));

    let data = root.join(".gamedev-studio");
    let directory = data.join("anim2d-sheet-previews");
    for folder in [&data, &directory] {
        if !folder.exists() {
            match fs::create_dir(folder) {
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
                result => result?,
            }
        }
        anyhow::ensure!(
            folder.is_dir() && folder.canonicalize()? == *folder,
            "The sheet preview cache must be a project-local directory."
        );
    }

    // Pack a private copy so the resulting rectangles, pivots and timing
    // always describe the same image, even while source art is being edited.
    let scratch = tempfile::Builder::new()
        .prefix("sources-")
        .tempdir_in(&directory)?;
    for action in &spec.actions {
        for source in anim2d::frames_on_disk(&root, &spec.name, &action.name) {
            local_file(&root, &source)?;
            let dest = scratch.path().join(source.strip_prefix(&root)?);
            fs::create_dir_all(dest.parent().expect("copied frame has a parent"))?;
            fs::copy(source, dest)?;
        }
    }
    let (report, doc) = anim2d::pack_sheet(scratch.path(), &spec, "sheet")?;
    anyhow::ensure!(
        fs::read_to_string(&source)? == saved,
        "The animation timing changed while preparing the sheet. Prepare it again."
    );

    let cache = tempfile::Builder::new()
        .prefix("sheet-")
        .tempdir_in(directory)?;
    let publish = |rel: String| -> anyhow::Result<Asset> {
        let from = scratch.path().join(rel);
        let name = from
            .file_name()
            .ok_or_else(|| anyhow::anyhow!("Missing sheet filename."))?;
        let target = cache.path().join(name);
        fs::rename(from, &target)?;
        Ok(Asset {
            relative: target.strip_prefix(&root)?.to_owned(),
            sha256: sha256_file(&target)?,
        })
    };
    let files = [publish(report.sheet)?, publish(report.json)?];
    let mut pixels = image::open(root.join(&files[0].relative))?
        .thumbnail(768, 1024)
        .into_rgba8();
    for pixel in pixels.pixels_mut() {
        pixel.0.swap(0, 2);
    }
    let atlas = Arc::new(RenderImage::new(vec![image::Frame::new(pixels)]));
    Ok(PackedSheet {
        cache: Arc::new(cache),
        origin,
        visit: Arc::new(()),
        root,
        spec,
        files,
        doc,
        atlas,
        frame: 0,
    })
}

impl StudioApp {
    pub(super) fn prepare_animation_sheet(
        &mut self,
        source: PathBuf,
        spec: Anim2dSpec,
        cx: &mut Context<Self>,
    ) {
        if self.anim2d_ui.sheet_pending.is_some()
            || self.anim2d_ui.sheet_staging.is_some()
            || self.anim2d_ui.busy.is_some()
        {
            return;
        }
        let Some(studio) = self.backend.studio() else {
            return;
        };
        let owner = Arc::downgrade(&studio);
        let root = studio.paths.root.clone();
        let name = spec.name.clone();
        self.anim2d_ui.sheet_pending = Some(name.clone());
        self.anim2d_ui.sheet_error = None;
        self.run_bg(
            "anim2d-sheet",
            async move { Ok(tokio::task::spawn_blocking(move || build(&root, &source, spec)).await?) },
            cx,
            move |app, result| {
                if !app.backend.studio().is_some_and(|s| owner.ptr_eq(&Arc::downgrade(&s))) {
                    return;
                }
                app.anim2d_ui.sheet_pending = None;
                match result {
                    Ok(preview) => app.anim2d_ui.packed_sheet = Some(preview),
                    Err(error) => app.anim2d_ui.sheet_error = Some((name, error.to_string())),
                }
            },
        );
    }

    fn stage_animation_sheet(&mut self, visit: &Weak<()>, index: usize, cx: &mut Context<Self>) {
        if !self.editor_visible() || self.anim2d_ui.sheet_staging.is_some() {
            return;
        }
        let Some(studio) = self.backend.studio() else {
            return;
        };
        let owner = Arc::downgrade(&studio);
        let Some(sheet) = self.active_animation_sheet_mut(visit, index) else {
            return;
        };
        let Some(origin) = sheet.origin.clone() else {
            return;
        };
        let cache = sheet.cache.clone();
        let root = sheet.root.clone();
        let name = sheet.spec.name.clone();
        let files = sheet
            .files
            .each_ref()
            .map(|file| (file.relative.clone(), file.sha256.clone()));
        self.anim2d_ui.sheet_staging = Some(name.clone());
        self.anim2d_ui.sheet_error = None;
        let visit = visit.clone();
        cx.notify();
        self.run_bg(
            "anim2d-sheet-stage",
            async move {
                let work = tokio::task::spawn_blocking(move || {
                    let read = |relative: &Path| -> anyhow::Result<Vec<u8>> {
                        let file = root.join(relative);
                        anyhow::ensure!(
                            file.starts_with(cache.path()),
                            "Prepared sheet cache changed"
                        );
                        local_file(&root, &file)?;
                        let mut bytes = Vec::new();
                        fs::File::open(file)?
                            .take(forge::LIMIT + 1)
                            .read_to_end(&mut bytes)?;
                        anyhow::ensure!(
                            bytes.len() as u64 <= forge::LIMIT,
                            "Sheet file exceeds 32 MiB"
                        );
                        Ok(bytes)
                    };
                    let atlas = read(&files[0].0)?;
                    let manifest = read(&files[1].0)?;
                    forge::stage_sprite_sheet(
                        &root,
                        &origin,
                        &atlas,
                        &files[0].1,
                        &manifest,
                        &files[1].1,
                    )
                })
                .await;
                Ok(work.unwrap_or_else(|err| Err(err.into())))
            },
            cx,
            move |app, result| {
                if !app
                    .backend
                    .studio()
                    .is_some_and(|s| owner.ptr_eq(&Arc::downgrade(&s)))
                {
                    return;
                }
                app.anim2d_ui.sheet_staging = None;
                match result {
                    Ok(staged) => {
                        app.anim2d_ui.status =
                            Some("Sheet and manifest staged in Asset Forge.".into());
                        if app.anim2d_ui.selected.as_deref() == Some(&name)
                            && app
                                .anim2d_ui
                                .packed_sheet
                                .as_ref()
                                .is_some_and(|sheet| visit.ptr_eq(&Arc::downgrade(&sheet.visit)))
                            && app.tab == Tab::Anim2d
                        {
                            app.open_staged_sprite_sheet(staged, cx);
                        }
                    }
                    Err(error) => app.anim2d_ui.sheet_error = Some((name, error.to_string())),
                }
            },
        );
    }

    pub(super) fn animation_sheet_preview(
        &self,
        spec: &Anim2dSpec,
        cx: &mut Context<Self>,
    ) -> gpui::Div {
        let mut card = div().flex().flex_col().gap_2().min_w_0();
        if self.anim2d_ui.sheet_pending.as_deref() == Some(spec.name.as_str()) {
            card = card.child(
                div()
                    .text_xs()
                    .text_color(rgb(MUTED))
                    .child("Preparing sheet preview…"),
            );
        }
        if let Some((_, error)) = self
            .anim2d_ui
            .sheet_error
            .as_ref()
            .filter(|(name, _)| name == &spec.name)
        {
            card = card.child(div().text_xs().text_color(rgb(WARN)).child(error.clone()));
        }
        let Some(preview) = self
            .anim2d_ui
            .packed_sheet
            .as_ref()
            .filter(|sheet| sheet.spec == *spec)
        else {
            return card;
        };
        let Some(frame) = preview.doc.frames.get(preview.frame).cloned() else {
            return card;
        };
        let doc = &preview.doc;
        let index = preview.frame;
        let visit = Arc::downgrade(&preview.visit);
        let picture = preview.atlas.clone();
        let (width, height) = (doc.width as f32, doc.height as f32);
        let rect = (
            frame.x as f32,
            frame.y as f32,
            frame.w as f32,
            frame.h as f32,
        );
        let pivot = frame.pivot;
        let atlas = div()
            .relative()
            .w_full()
            .h(px(170.))
            .bg(rgb(BG))
            .rounded_md()
            .overflow_hidden()
            .child(
                canvas(
                    |_, _, _| (),
                    move |bounds, _, window, _| {
                        let (w, h) = (f32::from(bounds.size.width), f32::from(bounds.size.height));
                        let scale = (w / width).min(h / height);
                        if scale <= 0.0 {
                            return;
                        }
                        let origin_x = f32::from(bounds.origin.x) + (w - width * scale) / 2.0;
                        let origin_y = f32::from(bounds.origin.y) + (h - height * scale) / 2.0;
                        let image = Bounds::new(
                            point(px(origin_x), px(origin_y)),
                            size(px(width * scale), px(height * scale)),
                        );
                        if window
                            .paint_image(
                                image,
                                image,
                                Default::default(),
                                picture.clone(),
                                0,
                                false,
                            )
                            .is_err()
                        {
                            return;
                        }
                        let left = origin_x + rect.0 * scale;
                        let top = origin_y + rect.1 * scale;
                        let (rw, rh) = (rect.2 * scale, rect.3 * scale);
                        let center = (left + rw * pivot[0], top + rh * (1.0 - pivot[1]));
                        for (x, y, w, h, color) in [
                            (left, top, rw, 1.0, ACCENT),
                            (left, top + rh - 1.0, rw, 1.0, ACCENT),
                            (left, top, 1.0, rh, ACCENT),
                            (left + rw - 1.0, top, 1.0, rh, ACCENT),
                            (center.0 - 4.0, center.1, 9.0, 1.0, WARN),
                            (center.0, center.1 - 4.0, 1.0, 9.0, WARN),
                        ] {
                            window.paint_quad(fill(
                                Bounds::new(point(px(x), px(y)), size(px(w), px(h))),
                                rgb(color),
                            ));
                        }
                    },
                )
                .absolute()
                .size_full(),
            );
        let summary = format!(
            "{} × {}  ·  {} frames  ·  {} actions  ·  {}",
            doc.width,
            doc.height,
            doc.frames.len(),
            doc.animations.len(),
            doc.filter_mode,
        );
        let timing = doc
            .animations
            .iter()
            .find(|anim| anim.frames.contains(&frame.name))
            .map(|anim| {
                let first = anim
                    .frames
                    .iter()
                    .position(|name| name == &frame.name)
                    .unwrap_or_default();
                let hold = anim
                    .frames
                    .iter()
                    .filter(|name| *name == &frame.name)
                    .count();
                format!(
                    "{} · {:.3}s · hold {:.3}s",
                    anim.name,
                    first as f32 / anim.fps,
                    hold as f32 / anim.fps
                )
            });
        let mut controls = div().flex().flex_wrap().gap_1();
        for (id, label, next) in [
            ("sheet-prev", "Previous", index.checked_sub(1)),
            (
                "sheet-next",
                "Next",
                (index + 1 < doc.frames.len()).then_some(index + 1),
            ),
        ] {
            let control = button(id, label, MUTED);
            let visit = visit.clone();
            controls = controls.child(match next {
                Some(next) => control.on_click(cx.listener(move |app, _, _, cx| {
                    if let Some(sheet) = app.active_animation_sheet_mut(&visit, index) {
                        sheet.frame = next;
                        cx.notify();
                    }
                })),
                None => control.cursor_default().opacity(0.45),
            });
        }
        if self.editor_visible() {
            let inspect = visit.clone();
            controls = controls.child(
                button("inspect-packed-sheet", "Inspect sheet and manifest", ACCENT).on_click(
                    cx.listener(move |app, _, _, cx| {
                        let root = app.output_root();
                        let Some(sheet) = app.active_animation_sheet_mut(&inspect, index) else {
                            return;
                        };
                        if root.as_ref() != Some(&sheet.root) {
                            return;
                        }
                        let assets = sheet
                            .files
                            .iter()
                            .map(|file| Asset {
                                relative: file.relative.clone(),
                                sha256: file.sha256.clone(),
                            })
                            .collect();
                        app.inspect_saved_capture(assets, "Packed sprite sheet", cx);
                    }),
                ),
            );
            let staging = self.anim2d_ui.sheet_staging.is_some();
            let stage = button(
                "stage-packed-sheet",
                if staging {
                    "Staging sheet…"
                } else {
                    "Stage in Asset Forge"
                },
                ACCENT,
            );
            if preview.origin.is_some() && !staging && self.anim2d_ui.sheet_pending.is_none() {
                controls = controls.child(stage.on_click(cx.listener(move |app, _, _, cx| {
                    app.stage_animation_sheet(&visit, index, cx);
                })));
            } else {
                controls = controls.child(stage.cursor_default().opacity(0.45));
                if preview.origin.is_none() {
                    card = card.child(
                        div()
                            .text_xs()
                            .text_color(rgb(MUTED))
                            .child("Staging needs a readable PNG source in Project."),
                    );
                }
            }
        }
        card.child(
            div()
                .flex()
                .flex_col()
                .gap_2()
                .rounded_md()
                .p_2()
                .bg(rgb(PANEL))
                .child(div().text_xs().text_color(rgb(MUTED)).child(summary))
                .child(atlas)
                .child(div().text_sm().child(format!(
                    "{} · Frame {} of {}",
                    frame.name,
                    index + 1,
                    doc.frames.len()
                )))
                .child(div().text_xs().text_color(rgb(MUTED)).child(format!(
                    "{} × {} px · pivot {:.3}, {:.3}",
                    frame.w, frame.h, pivot[0], pivot[1]
                )))
                .when_some(timing, |d, timing| {
                    d.child(div().text_xs().text_color(rgb(MUTED)).child(timing))
                })
                .child(controls),
        )
    }

    fn active_animation_sheet_mut(
        &mut self,
        visit: &Weak<()>,
        index: usize,
    ) -> Option<&mut PackedSheet> {
        let owner = self.backend.studio().as_ref().map(Arc::downgrade)?;
        if self.tab != Tab::Anim2d
            || !self
                .anim2d_ui
                .owner
                .as_ref()
                .is_some_and(|current| current.ptr_eq(&owner))
        {
            return None;
        }
        let sheet = self.anim2d_ui.packed_sheet.as_mut()?;
        let selected = self.anim2d_ui.selected.as_ref()?;
        let spec = self
            .anim2d_ui
            .list
            .iter()
            .find(|entry| &entry.name == selected)?
            .spec
            .as_ref()?;
        (visit.ptr_eq(&Arc::downgrade(&sheet.visit)) && sheet.frame == index && &sheet.spec == spec)
            .then_some(sheet)
    }
}
