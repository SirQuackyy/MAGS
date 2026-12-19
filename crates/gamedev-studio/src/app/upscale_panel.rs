//! Materials tab → **Upscale & clean up**: enlarge or clean textures, sprites and concept images.
//!
//! Pick images (or use dropped ones), choose what they are (realistic / painted / pixel art) and
//! the factor; results are written next to each source as `<stem>@<k>x.png` (or `_clean.png`) with
//! a provenance sidecar — and the source's licence sidecar when it has one — and shown as
//! before/after previews. The AI modes use Real-ESRGAN from the `ai-upscaler` capability; pixel and
//! smooth modes need nothing. Agents do the same with `texture_upscale`.

use super::perf::tip;
use super::StudioApp;
use crate::widgets::{button, chip, primary, section, theme::*};
use super::editor::routes::measure_tool;
use gpui::{div, img, prelude::*, px, rgb, Context, Div, PathPromptOptions, SharedString};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Weak};
use std::time::Duration;
use studio_core::engine::Studio;
use studio_core::events::Level;
use studio_media::upscale::{self, AiUpscaler, PixelAlgo, UpscaleMode, UpscaleModel, UpscaleOptions};

/// The "what is it" choices, in plain words.
pub const UPSCALE_KINDS: &[(&str, &str, UpscaleMode)] = &[
    ("Photo / realistic", "Real-ESRGAN x4plus — best for photos, scans and PBR albedo; also removes noise and JPEG blocks", UpscaleMode::Ai { model: UpscaleModel::General }),
    ("Painted / anime", "Real-ESRGAN x4plus-anime — hand-painted, cel-shaded and illustrated art", UpscaleMode::Ai { model: UpscaleModel::Anime }),
    ("Fast AI", "Real-ESRGAN animevideov3 — small and fast, good for previews and big batches", UpscaleMode::Ai { model: UpscaleModel::Fast }),
    ("Pixel art (smooth edges)", "Scale2x / Scale3x — keeps every pixel and the palette, rounds diagonal steps (no AI)", UpscaleMode::Pixel { algo: PixelAlgo::Scale2x }),
    ("Pixel art (blocky)", "Nearest neighbour — exact square pixels (no AI)", UpscaleMode::Pixel { algo: PixelAlgo::Nearest }),
    ("Smooth (no AI)", "Lanczos resampling — works everywhere, no GPU needed", UpscaleMode::Smooth),
];

pub struct UpscaleUi {
    pub inputs: Vec<PathBuf>,
    pub mode: UpscaleMode,
    pub scale: u32,
    pub tileable: bool,
    pub preserve_palette: bool,
    pub busy: Option<String>,
    pub status: Option<(String, u32)>,
    /// (output, before/after preview, one-line summary)
    results: Vec<(PathBuf, Option<PathBuf>, String)>,
    owner: Option<Weak<Studio>>,
    root: Option<PathBuf>,
    _preview_dir: Option<tempfile::TempDir>,
    controls: Arc<()>,
}

impl Default for UpscaleUi {
    fn default() -> Self {
        Self {
            inputs: vec![],
            mode: UpscaleMode::Ai { model: UpscaleModel::General },
            scale: 2,
            tileable: false,
            preserve_palette: false,
            busy: None,
            status: None,
            results: vec![],
            owner: None,
            root: None,
            _preview_dir: None,
            controls: Arc::new(()),
        }
    }
}

fn same_studio(expected: Option<&Weak<Studio>>, current: Option<&Arc<Studio>>) -> bool {
    match (expected, current) {
        (None, None) => true,
        (Some(expected), Some(current)) => expected.ptr_eq(&Arc::downgrade(current)),
        _ => false,
    }
}

fn comparison_directory(root: Option<&Path>) -> std::io::Result<tempfile::TempDir> {
    let builder = || {
        let mut builder = tempfile::Builder::new();
        builder.prefix("upscale-comparison-");
        builder
    };
    let Some(root) = root else {
        return builder().tempdir();
    };
    let studio_dir = root.join(".gamedev-studio");
    match std::fs::create_dir(&studio_dir) {
        Ok(()) => {}
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
        Err(error) => return Err(error),
    }
    if !studio_dir.symlink_metadata()?.is_dir() {
        return Err(std::io::Error::other("Studio cache directory is redirected"));
    }
    builder().tempdir_in(studio_dir)
}

/// The options the panel's choices stand for (pixel modes pick the scaler that supports the factor).
pub fn upscale_panel_options(mode: UpscaleMode, scale: u32, tileable: bool, preserve_palette: bool) -> UpscaleOptions {
    let mode = match mode {
        UpscaleMode::Pixel { algo: PixelAlgo::Scale2x | PixelAlgo::Scale3x } => UpscaleMode::Pixel { algo: if scale == 3 { PixelAlgo::Scale3x } else { PixelAlgo::Scale2x } },
        m => m,
    };
    UpscaleOptions { mode, scale, tileable, preserve_palette, ..Default::default() }
}

fn upscale_ok_image(p: &std::path::Path) -> bool {
    matches!(studio_media::library::ext_lower(p).as_str(), "png" | "jpg" | "jpeg" | "tga" | "bmp")
}

impl StudioApp {
    #[cfg(debug_assertions)]
    pub(in crate::app) fn lab_upscale_result(&self, index: usize) -> Option<[PathBuf; 2]> {
        let (output, comparison, _) = self.upscale_ui.results.get(index)?;
        Some([comparison.clone()?, output.clone()])
    }

    fn sync_upscale_project(&mut self) {
        let root = self.output_root();
        let studio = self.backend.studio();
        if self.upscale_ui.root != root
            || !same_studio(self.upscale_ui.owner.as_ref(), studio.as_ref())
        {
            self.upscale_ui = UpscaleUi {
                root,
                owner: studio.as_ref().map(Arc::downgrade),
                ..UpscaleUi::default()
            };
        }
    }

    pub(in crate::app) fn local_upscale_files(&self) -> impl Iterator<Item = &PathBuf> {
        let scoped = self.output_root() == self.upscale_ui.root
            && same_studio(self.upscale_ui.owner.as_ref(), self.backend.studio().as_ref());
        self.upscale_ui.results.iter().take(if scoped { 32 } else { 0 })
            .flat_map(|(output, comparison, _)| comparison.iter().chain(std::iter::once(output)))
    }

    fn ups_ai(&self) -> Option<AiUpscaler> {
        let dir = studio_core::capabilities::bundle_dir(&studio_core::capabilities::REALESRGAN)?;
        let mut ai = AiUpscaler::in_dir(&dir);
        if let Some(s) = self.backend.studio() {
            let tile = studio_core::capabilities::ProjectCapabilities::load(&s.paths.root).ok().and_then(|c| c.settings("ai-upscaler").int_opt("tile_size")).unwrap_or(0);
            ai.tile = (tile >= 32).then_some(tile as u32);
        }
        Some(ai)
    }

    fn ups_pick(&mut self, cx: &mut Context<Self>) {
        let controls = Arc::downgrade(&self.upscale_ui.controls);
        let rx = cx.prompt_for_paths(PathPromptOptions { files: true, directories: false, multiple: true, prompt: Some("Select images to upscale (PNG, JPG, TGA, BMP)".into()) });
        cx.spawn(async move |this, cx| {
            if let Ok(Ok(Some(paths))) = rx.await {
                let _ = this.update(cx, |app, cx| {
                    app.sync_upscale_project();
                    if !controls.ptr_eq(&Arc::downgrade(&app.upscale_ui.controls)) {
                        return;
                    }
                    for p in paths.into_iter().filter(|p| upscale_ok_image(p)) {
                        if !app.upscale_ui.inputs.contains(&p) {
                            app.upscale_ui.inputs.push(p);
                        }
                    }
                    cx.notify();
                });
            }
        })
        .detach();
    }

    fn ups_run(&mut self, cx: &mut Context<Self>) {
        self.sync_upscale_project();
        let ui = &self.upscale_ui;
        if ui.inputs.is_empty() || ui.busy.is_some() {
            return;
        }
        let opts = upscale_panel_options(ui.mode, ui.scale, ui.tileable, ui.preserve_palette);
        if let Err(e) = opts.validate() {
            self.upscale_ui.status = Some((format!("{e:#}"), ERR));
            cx.notify();
            return;
        }
        let ai = if opts.mode.needs_tool() {
            match self.ups_ai().filter(|a| a.is_installed()) {
                Some(a) => Some(a),
                None => {
                    self.upscale_ui.status = Some((upscale::NOT_INSTALLED.to_string(), WARN));
                    cx.notify();
                    return;
                }
            }
        } else {
            None
        };
        let inputs = ui.inputs.clone();
        let cache_root = ui.root.clone();
        let controls = Arc::downgrade(&ui.controls);
        let n = inputs.len();
        self.upscale_ui.busy = Some(format!("upscaling {n} image(s)…"));
        self.upscale_ui.status = None;
        let handle = self.backend.rt.spawn(async move {
            tokio::task::spawn_blocking(move || {
                let mut out = vec![];
                let mut errors = vec![];
                let mut preview_errors = Vec::new();
                let previews = comparison_directory(cache_root.as_deref()).inspect_err(|error| {
                    preview_errors.push(error.to_string());
                }).ok();
                let work = if ai.is_some() {
                    match tempfile::tempdir() {
                        Ok(dir) => Some(dir),
                        Err(error) => return (out, vec![error.to_string()], preview_errors, previews),
                    }
                } else {
                    None
                };
                let work_path = work.as_ref().map_or(Path::new(""), |dir| dir.path());
                for (index, src) in inputs.into_iter().enumerate() {
                    let dst = upscale::default_output(&src, &opts);
                    let stem = src.file_stem().and_then(|stem| stem.to_str()).unwrap_or("texture");
                    let stem: String = stem.chars().take(32).collect();
                    let r = (|| -> anyhow::Result<_> {
                        let mut comparison = None;
                        let rep = upscale::upscale_file_with_preview(
                            &src, &dst, &opts, ai.as_ref(), work_path, Duration::from_secs(900),
                            |source, result| {
                                if let Some(dir) = &previews {
                                    let path = dir.path().join(format!("{:03}-{stem}-before-after.png", index + 1));
                                    match upscale::before_after(source, result, 360).save(&path) {
                                        Ok(()) => comparison = Some(path),
                                        Err(error) => preview_errors.push(error.to_string()),
                                    }
                                }
                            },
                        )?;
                        let (iw, ih) = rep.outcome.input_size;
                        let (ow, oh) = rep.outcome.output_size;
                        let displayed_source = cache_root.as_ref().and_then(|root| src.strip_prefix(root).ok())
                            .map(|path| path.to_string_lossy())
                            .or_else(|| src.file_name().map(|name| name.to_string_lossy()))
                            .unwrap_or_default();
                        let output_name = dst.file_name().map(|name| name.to_string_lossy()).unwrap_or_default();
                        let mut line = format!("{displayed_source} → {output_name}  ·  {iw}×{ih} → {ow}×{oh}  ·  {}", rep.outcome.mode);
                        if let Some(n) = rep.outcome.notes.first() {
                            line.push_str(&format!("  ·  {n}"));
                        }
                        Ok((dst.clone(), comparison, line))
                    })();
                    match r {
                        Ok(v) => out.push(v),
                        Err(e) => errors.push(format!("{}: {e:#}", src.display())),
                    }
                }
                (out, errors, preview_errors, previews)
            })
            .await
        });
        cx.spawn(async move |this, cx| {
            let r = handle.await;
            let _ = this.update(cx, |app, cx| {
                app.sync_upscale_project();
                if !controls.ptr_eq(&Arc::downgrade(&app.upscale_ui.controls)) {
                    cx.notify();
                    return;
                }
                app.upscale_ui.busy = None;
                match r {
                    Ok(Ok((done, errors, preview_errors, previews))) => {
                        let ok = done.len();
                        app.upscale_ui.results = done;
                        app.upscale_ui._preview_dir = previews;
                        app.upscale_ui.status = Some(if errors.is_empty() {
                            if preview_errors.is_empty() {
                                (format!("{ok} image(s) written next to their sources."), OK)
                            } else {
                                (format!("{ok} image(s) written. Some comparison previews could not be saved."), WARN)
                            }
                        } else {
                            (format!("{ok} done, {} failed: {}", errors.len(), errors.join(" | ")), ERR)
                        });
                        for e in errors {
                            app.backend.log(Level::Error, "upscale", e);
                        }
                        for error in preview_errors {
                            app.backend.log(Level::Warn, "upscale preview", error);
                        }
                    }
                    _ => app.upscale_ui.status = Some(("the upscale task stopped unexpectedly".into(), ERR)),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    pub(super) fn upscale_section(&mut self, cx: &mut Context<Self>) -> Div {
        self.sync_upscale_project();
        let ui = &self.upscale_ui;
        let ai_installed = self.ups_ai().is_some_and(|a| a.is_installed());
        let mut kinds = div().flex().flex_wrap().gap_1().child(div().w(px(150.)).text_xs().text_color(rgb(MUTED)).child("What is it?"));
        let current = ui.mode;
        for (i, (label, tip_text, mode)) in UPSCALE_KINDS.iter().copied().enumerate() {
            let on = match (current, mode) {
                (UpscaleMode::Pixel { algo: a }, UpscaleMode::Pixel { algo: b }) => (a == PixelAlgo::Nearest) == (b == PixelAlgo::Nearest),
                (a, b) => a == b,
            };
            let kind =
                button(SharedString::from(format!("up-k{i}")), label, if on { ACCENT } else { MUTED })
                    .tooltip(tip(tip_text))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.upscale_ui.mode = mode;
                        if !mode.needs_tool() && this.upscale_ui.scale == 1 {
                            this.upscale_ui.scale = 2;
                        }
                        if matches!(mode, UpscaleMode::Pixel { .. }) {
                            this.upscale_ui.preserve_palette = true;
                        }
                        cx.notify();
                    }));
            kinds = kinds.child(measure_tool("manual-upscale-nearest", i == 4, kind, cx));
        }
        let mut scales = div().flex().flex_wrap().gap_1().child(div().w(px(150.)).text_xs().text_color(rgb(MUTED)).child("Size"));
        for (k, label) in [(1u32, "Clean up (same size)"), (2, "×2"), (3, "×3"), (4, "×4")] {
            let allowed = k != 1 || current.needs_tool();
            let on = ui.scale == k;
            scales = scales.child(button(SharedString::from(format!("up-s{k}")), label, if !allowed { BORDER } else if on { ACCENT } else { MUTED }).on_click(cx.listener(move |this, _, _, cx| {
                if allowed {
                    this.upscale_ui.scale = k;
                    cx.notify();
                }
            })));
        }
        let (tileable, palette) = (ui.tileable, ui.preserve_palette);
        let toggles = div()
            .flex()
            .flex_wrap()
            .gap_1()
            .child(div().w(px(150.)).text_xs().text_color(rgb(MUTED)).child("Options"))
            .child(button("up-tile", if tileable { "● Tileable (keep seams invisible)" } else { "○ Tileable (keep seams invisible)" }, ACCENT).on_click(cx.listener(|this, _, _, cx| {
                this.upscale_ui.tileable = !this.upscale_ui.tileable;
                cx.notify();
            })))
            .child(button("up-pal", if palette { "● Keep the original colours" } else { "○ Keep the original colours" }, ACCENT).on_click(cx.listener(|this, _, _, cx| {
                this.upscale_ui.preserve_palette = !this.upscale_ui.preserve_palette;
                cx.notify();
            })));
        let attached: Vec<PathBuf> = self.attachments.iter().filter(|p| upscale_ok_image(p)).cloned().collect();
        let mut inputs = div()
            .flex()
            .flex_wrap()
            .gap_1()
            .items_center()
            .child(div().w(px(150.)).text_xs().text_color(rgb(MUTED)).child("Images"))
            .child(button("up-pick", "Pick images…", ACCENT).on_click(cx.listener(|this, _, _, cx| this.ups_pick(cx))));
        if !attached.is_empty() {
            let imported = button("up-att", format!("Use {} dropped image(s)", attached.len()), ACCENT).on_click(cx.listener(move |this, _, _, cx| {
                for p in &attached {
                    if !this.upscale_ui.inputs.contains(p) {
                        this.upscale_ui.inputs.push(p.clone());
                    }
                }
                cx.notify();
            }));
            inputs = inputs.child(measure_tool("manual-upscale-sources", true, imported, cx));
        }
        for (i, p) in ui.inputs.iter().enumerate() {
            inputs = inputs.child(button(("up-in", i as u64), format!("✕ {}", p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()), MUTED).on_click(cx.listener(move |this, _, _, cx| {
                if i < this.upscale_ui.inputs.len() {
                    this.upscale_ui.inputs.remove(i);
                }
                cx.notify();
            })));
        }
        let can_run = !ui.inputs.is_empty() && ui.busy.is_none();
        let status = match (&ui.busy, &ui.status) {
            (Some(b), _) => Some(chip(b.clone(), WARN)),
            (None, Some((t, c))) => Some(chip(t.clone(), *c)),
            _ => None,
        };
        let mut results = div().flex().flex_col().gap_1();
        for (i, (out, prev, line)) in ui.results.iter().enumerate() {
            let dir = out.parent().map(|d| d.to_path_buf());
            let files = prev.iter().cloned().chain(std::iter::once(out.clone())).collect();
            let inspect = if prev.is_some() { "Inspect comparison and output" } else { "Inspect output" };
            results = results.child(
                div()
                    .flex()
                    .flex_col()
                    .gap_px()
                    .when(self.editor_visible(), |d| {
                        let button = button(("inspect-upscale", i as u64), inspect, ACCENT)
                            .on_click(cx.listener(self.tool_result_click(files, "Texture upscale")));
                        d.child(measure_tool("manual-upscale-review", i == 1, button, cx))
                    })
                    .when_some(prev.clone(), |d, path| d.child(div().rounded_md().overflow_hidden().child(img(path).h(px(180.)).max_w(px(720.)))))
                    .child(div().flex().gap_1().items_center().child(div().text_xs().text_color(rgb(TEXT)).child(line.clone())).when_some(dir, |d, dir| {
                        d.child(button(("up-open", i as u64), "Show folder", MUTED).on_click(cx.listener(move |_, _, _, cx| cx.reveal_path(&dir))))
                    })),
            );
        }
        let run = primary("up-go", "Upscale", if can_run { OK } else { MUTED })
            .on_click(cx.listener(|this, _, _, cx| this.ups_run(cx)));
        let run = measure_tool("manual-upscale-run", can_run, run, cx);
        div()
            .flex()
            .flex_col()
            .gap_1()
            .child(section("UPSCALE & CLEAN UP"))
            .child(div().text_xs().text_color(rgb(MUTED)).child("Make small, blurry or JPEG-blocky textures and sprites bigger and cleaner. Left of each preview: the original (real pixels), right: the result. Files land next to the originals as <name>@2x.png."))
            .child(inputs)
            .child(kinds)
            .child(scales)
            .child(toggles)
            .when(current.needs_tool() && !ai_installed, |d| {
                d.child(chip("The AI modes need the “AI texture upscaler (Real-ESRGAN)” capability — Settings → Capabilities (≈50 MB, local, needs a Vulkan GPU). Pixel-art and smooth modes work without it.", WARN))
            })
            .child(div().flex().gap_2().items_center().child(run).children(status))
            .child(results)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn panel_choices_map_to_valid_options() {
        for (_, _, mode) in UPSCALE_KINDS {
            for k in 1..=4 {
                let o = upscale_panel_options(*mode, k, false, false);
                let valid = o.validate().is_ok();
                // ×1 only for AI; pixel art supports every factor the panel offers (2 → scale2x, 3 → scale3x, 4 → scale2x²)
                assert_eq!(valid, k != 1 || mode.needs_tool(), "{mode:?} ×{k}");
            }
        }
        assert_eq!(upscale_panel_options(UpscaleMode::Pixel { algo: PixelAlgo::Scale2x }, 3, false, false).mode, UpscaleMode::Pixel { algo: PixelAlgo::Scale3x });
        assert!(upscale_ok_image(std::path::Path::new("a/B.PNG")) && !upscale_ok_image(std::path::Path::new("a.webp")));
    }

    #[test]
    fn comparisons_get_one_private_directory_per_batch() {
        let project = tempfile::tempdir().unwrap();
        let first = comparison_directory(Some(project.path())).unwrap();
        let second = comparison_directory(Some(project.path())).unwrap();
        let first_path = first.path().to_path_buf();
        assert_eq!(first_path.parent(), Some(project.path().join(".gamedev-studio").as_path()));
        assert_ne!(first_path, second.path());
        drop(first);
        assert!(!first_path.exists() && second.path().is_dir());
    }
}
