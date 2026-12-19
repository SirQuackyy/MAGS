use super::*;
use anyhow::{Context as _, Result};
use gpui::{Div, Window};

#[derive(Default)]
pub(super) struct State {
    request: Option<Arc<()>>,
    capture: Option<Arc<Capture>>,
    sample: usize,
    error: Option<String>,
}

impl State {
    pub(super) fn clear(&mut self) {
        *self = Self::default();
    }
}

struct Capture {
    spec: VfxSpec,
    directory: tempfile::TempDir,
    samples: Vec<Sample>,
}

struct Sample {
    time: f64,
    particles: usize,
    path: PathBuf,
}

impl Capture {
    fn render(spec: VfxSpec) -> Result<Self> {
        let plan = vfx::plan(&spec)?;
        let directory = tempfile::Builder::new()
            .prefix("mags-vfx-preset-")
            .tempdir()?;
        let mut times = vfx::preview_times(&plan, 4);
        times.push(vfx::thumbnail_time(&plan));
        times.sort_by(f64::total_cmp);
        times.dedup();
        let frames: Vec<_> = times
            .iter()
            .map(|time| vfx::sketch(&plan, *time, 7))
            .collect();
        let bounds = frames
            .iter()
            .filter(|frame| !frame.is_empty())
            .map(|frame| vfx::sketch_bounds(frame))
            .reduce(|a, b| {
                [
                    a[0].min(b[0]),
                    a[1].min(b[1]),
                    a[2].max(b[2]),
                    a[3].max(b[3]),
                ]
            })
            .unwrap_or([-1., -1., 1., 1.])
            .map(|value| value as f32);
        let samples = times
            .into_iter()
            .zip(frames)
            .enumerate()
            .map(|(index, (time, sprites))| {
                let path = vfx_textures::render_sketch(
                    &to_media(&sprites),
                    bounds,
                    plan.renderer.blend == vfx::BlendMode::Additive,
                    256,
                    &directory.path().join(format!("sample-{index}.png")),
                )?;
                Ok::<_, anyhow::Error>(Sample {
                    time,
                    particles: sprites.len(),
                    path,
                })
            })
            .collect::<Result<Vec<_>>>()?;
        Ok(Self {
            spec,
            directory,
            samples,
        })
    }
}

impl StudioApp {
    pub(super) fn preview_vfx_preset(&mut self, key: &'static str, cx: &mut Context<Self>) {
        let Some(studio) = self.backend.studio() else {
            return;
        };
        let state = &mut self.vfx_ui.preset_preview;
        if state.request.is_some() || self.vfx_ui.busy.is_some() {
            return;
        }
        state.clear();
        let request = Arc::new(());
        state.request = Some(request.clone());
        let owner = Arc::downgrade(&studio);
        let root = studio.paths.root.clone();
        self.run_bg(
            "vfx",
            async move {
                Ok(tokio::task::spawn_blocking(move || {
                    let stem: String = key
                        .split('_')
                        .map(|part| part[..1].to_uppercase() + &part[1..])
                        .collect();
                    let name = std::iter::once(stem.clone())
                        .chain((2..1000).map(|n| format!("{stem}{n}")))
                        .find(|name| !root.join(vfx::spec_rel(name)).exists())
                        .context("No available name for this effect")?;
                    Capture::render(vfx::spec_from_preset(&name, key))
                })
                .await
                .unwrap_or_else(|error| {
                    Err(anyhow::Error::new(error).context("VFX preview worker ended"))
                }))
            },
            cx,
            move |app, result| {
                let state = &mut app.vfx_ui.preset_preview;
                if !app
                    .backend
                    .studio()
                    .is_some_and(|studio| owner.ptr_eq(&Arc::downgrade(&studio)))
                    || !state
                        .request
                        .as_ref()
                        .is_some_and(|current| Arc::ptr_eq(current, &request))
                {
                    return;
                }
                state.request = None;
                match result {
                    Ok(capture) => {
                        state.sample = capture
                            .samples
                            .iter()
                            .enumerate()
                            .max_by_key(|(_, sample)| sample.particles)
                            .map_or(0, |(index, _)| index);
                        state.capture = Some(Arc::new(capture));
                    }
                    Err(error) => state.error = Some(error.to_string()),
                }
            },
        );
        cx.notify();
    }

    pub(super) fn vfx_preset_panel(
        &self,
        dock: Option<&PreviewScope>,
        cx: &mut Context<Self>,
    ) -> Option<Div> {
        let state = &self.vfx_ui.preset_preview;
        let label = |text: String| div().text_xs().text_color(rgb(MUTED)).child(text);
        let message = || {
            state
                .error
                .as_ref()
                .map(|error| div().text_xs().text_color(rgb(WARN)).child(error.clone()))
        };
        if state.request.is_some() {
            return Some(label("Rendering local preset samples…".into()));
        }
        let Some(capture) = &state.capture else {
            return message();
        };
        let Some(output) = OutputScope::capture(self) else {
            return None;
        };
        let preview = Arc::downgrade(capture);
        let dock = dock.cloned();
        let current = move |app: &StudioApp, window: &Window, cx: &gpui::App| {
            output.current(app)
                && dock
                    .as_ref()
                    .map_or(app.tab == Tab::Vfx, |dock| dock.current(app, window, cx))
                && app
                    .vfx_ui
                    .preset_preview
                    .capture
                    .as_ref()
                    .is_some_and(|current| preview.ptr_eq(&Arc::downgrade(current)))
        };
        let pending_edit = self.vfx_ui.dirty;
        let create = current.clone();
        let close = current.clone();
        let mut controls = div().flex().flex_wrap().gap_1();
        for (index, sample) in capture.samples.iter().enumerate() {
            let choose = current.clone();
            controls = controls.child(
                button(
                    ("vfx-preset-sample", index),
                    format!("{:.3} s", sample.time),
                    if state.sample == index { ACCENT } else { MUTED },
                )
                .tab_index(0)
                .on_click(cx.listener(move |app, _, w, cx| {
                    if choose(app, w, cx) {
                        app.vfx_ui.preset_preview.sample = index;
                        cx.notify();
                    }
                })),
            );
        }
        let sample = &capture.samples[state.sample];
        // The capture owns the private files until Close, Create or project switch.
        debug_assert!(sample.path.starts_with(capture.directory.path()));
        let panel = div()
            .id("vfx-preset-preview")
            .p_2()
            .bg(rgb(PANEL2))
            .rounded_md()
            .flex()
            .flex_col()
            .gap_1()
            .child(label(format!(
                "{} · Offline preset sketch",
                capture.spec.name
            )))
            .child(controls)
            .child(label(format!(
                "{:.3} s · {} sketch particles · Fixed framing",
                sample.time, sample.particles
            )))
            .child(
                img(sample.path.clone())
                    .w_full()
                    .h(px(192.))
                    .object_fit(ObjectFit::Contain),
            )
            .child(label(format!(
                "New effect · {}",
                vfx::spec_rel(&capture.spec.name)
            )))
            .children(message())
            .when(pending_edit, |panel| {
                panel.child(label(
                    "Save the current effect before creating another.".into(),
                ))
            })
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap_1()
                    .when(!pending_edit, |row| {
                        row.child(
                            primary("vfx-create-preset", "Create effect", ACCENT)
                                .tab_index(0)
                                .on_click(cx.listener(move |app, _, w, cx| {
                                    if create(app, w, cx)
                                        && !app.vfx_ui.dirty
                                        && app.vfx_ui.busy.is_none()
                                    {
                                        app.create_vfx_preset();
                                        cx.notify();
                                    }
                                })),
                        )
                    })
                    .child(
                        button("vfx-close-preset", "Close preset preview", MUTED)
                            .tab_index(0)
                            .on_click(cx.listener(move |app, _, w, cx| {
                                if close(app, w, cx) {
                                    app.vfx_ui.preset_preview.clear();
                                    cx.notify();
                                }
                            })),
                    ),
            );
        Some(div().child(panel))
    }

    fn create_vfx_preset(&mut self) {
        let (Some(studio), Some(capture)) =
            (self.backend.studio(), &self.vfx_ui.preset_preview.capture)
        else {
            return;
        };
        let name = capture.spec.name.clone();
        match vfx::create(&studio.paths.root, &capture.spec) {
            Ok(relative) => {
                self.vfx_ui.preset_preview.clear();
                self.backend
                    .log(Level::Info, "vfx", format!("created {relative}"));
                self.refresh_vfx(true);
                self.select_vfx(name);
                if self.editor_visible() && self.tab == Tab::Vfx {
                    self.show_vfx_desk_view(DeskView::Effects);
                }
            }
            Err(error) => self.vfx_ui.preset_preview.error = Some(error.to_string()),
        }
    }
}
