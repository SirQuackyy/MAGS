//! Devlog tab: draft a devlog post from what happened (merged features, decisions, fixes,
//! performance, playtests) with the project's best GIFs / screenshots, edit it, and copy it
//! out as Markdown, Steam event BBCode or HTML (itch.io / blogs). Posting is always manual.

use super::design_doc::markdown;
use super::{StudioApp, Tab, editor::PreviewScope};
use crate::widgets::{button, chip, primary, theme::*, TextInput};
use gpui::{App, ClickEvent, Div, Window as GpuiWindow, div, img, prelude::*, px, rgb, Context, Entity};
use std::path::PathBuf;
use std::sync::{Arc, Weak};
use studio_core::engine::Studio;
use studio_core::devlog::{self as dl, Activity, Audience, DevlogOptions, DraftInfo, ExportFormat, Length, MediaKind, Tone};
use studio_core::engine::devlog::devlog_busy;
use studio_core::events::Level;

#[derive(Clone, Copy, PartialEq, Eq, Default)]
enum Window {
    #[default]
    ThisWeek,
    LastWeek,
    TwoWeeks,
}

struct ExportPreview {
    format: ExportFormat,
    source: String,
    page: usize,
    text: String,
    media: Vec<String>,
}

#[derive(Default)]
pub struct DevlogUi {
    owner: Option<Weak<Studio>>,
    project_generation: u64,
    activity_request: Option<Arc<()>>,
    window: Window,
    opts: DevlogOptions,
    focus: Option<Entity<TextInput>>,
    activity: Option<Activity>,
    drafts: Vec<DraftInfo>,
    open: Option<String>,
    editor: Option<Entity<TextInput>>,
    saved_text: Option<String>,
    preview: bool,
    export_preview: Option<ExportPreview>,
    copied: bool,
    error: Option<String>,
    confirm_delete: bool,
    capturing: Option<String>,
    candidate: Option<(String, String)>,
    loaded_ms: i64,
}

impl Window {
    fn label(self) -> &'static str {
        match self {
            Window::ThisWeek => "This week",
            Window::LastWeek => "Last week",
            Window::TwoWeeks => "Last 14 days",
        }
    }

    fn range(self) -> (Option<i64>, Option<i64>) {
        let tz = jiff::tz::TimeZone::system();
        let now = studio_core::db::now_ms();
        match self {
            Window::ThisWeek => (None, None),
            Window::LastWeek => {
                let (a, b) = dl::last_week(now, &tz);
                (Some(a), Some(b))
            }
            Window::TwoWeeks => (Some(now - 14 * 86_400_000), None),
        }
    }
}

fn media_rel_links(md: &str) -> Vec<String> {
    dl::export(md, ExportFormat::Markdown).1
}

fn draft_preview(studio: &Studio, text: &str) -> Div {
    let (_, body) = dl::front_matter(text);
    let mut pics = div().flex().flex_wrap().gap_1().pt_1();
    for media in media_rel_links(text).into_iter().take(6) {
        let card = match studio.devlog_media_path(&media) {
            Some(path) if !media.ends_with(".mp4") => div().child(img(path).w(px(160.)).max_h(px(100.))),
            Some(_) => div().text_xs().text_color(rgb(MUTED)).child(media),
            None => div().text_xs().text_color(rgb(WARN)).child(format!("Unavailable in this project · {media}")),
        };
        pics = pics.child(card);
    }
    div().p_2().rounded_md().bg(rgb(BG)).child(markdown(body)).child(pics)
}

impl StudioApp {
    fn devlog_owner(&self) -> Option<Arc<Studio>> {
        let studio = self.backend.studio()?;
        let owner = self.devlog.owner.as_ref()?;
        (self.devlog.project_generation == self.backend.project_generation()
            && owner.ptr_eq(&Arc::downgrade(&studio)))
        .then_some(studio)
    }

    fn owns_devlog_task(&self, owner: &Weak<Studio>, generation: u64) -> bool {
        self.devlog.project_generation == generation
            && self.devlog_owner().is_some_and(|studio| owner.ptr_eq(&Arc::downgrade(&studio)))
    }

    fn devlog_opts(&self, cx: &Context<Self>) -> DevlogOptions {
        let (since, until) = self.devlog.window.range();
        let focus = self.devlog.focus.as_ref().map(|f| f.read(cx).text.trim().to_owned()).filter(|f| !f.is_empty());
        DevlogOptions { since_ms: since, until_ms: until, focus, ..self.devlog.opts.clone() }
    }

    fn refresh_devlog(&mut self, force: bool, cx: &mut Context<Self>) {
        let now = studio_core::db::now_ms();
        if self.devlog.focus.is_none() {
            self.devlog.focus = Some(cx.new(|cx| TextInput::new(cx, "Angle (optional): e.g. \"the new boss\", \"performance week\"", false)));
        }
        if !force && now - self.devlog.loaded_ms < 10_000 {
            return;
        }
        self.devlog.loaded_ms = now;
        let Some(s) = self.devlog_owner() else { return };
        self.devlog.drafts = s.devlog_drafts();
        let opts = self.devlog_opts(cx);
        let owner = Arc::downgrade(&s);
        let generation = self.devlog.project_generation;
        let request = Arc::new(());
        self.devlog.activity_request = Some(request.clone());
        self.run_bg("devlog", async move { tokio::task::spawn_blocking(move || s.devlog_activity(&opts)).await? }, cx, move |app, activity: Activity| {
            if app.owns_devlog_task(&owner, generation)
                && app.devlog.activity_request.as_ref().is_some_and(|active| Arc::ptr_eq(active, &request))
            {
                app.devlog.activity = Some(activity);
            }
        });
    }

    fn devlog_open(&mut self, rel: String, cx: &mut Context<Self>) {
        let Some(s) = self.devlog_owner() else { return };
        if self.devlog_has_edits(cx) {
            self.devlog.error = Some("Save or discard the current draft before opening another.".to_owned());
            return;
        }
        match s.devlog_read(&rel) {
            Ok(text) => self.devlog_open_text(rel, text, true, cx),
            Err(error) => self.devlog.error = Some(format!("{error:#}")),
        }
    }

    fn devlog_open_text(&mut self, rel: String, text: String, saved: bool, cx: &mut Context<Self>) {
        let saved_text = saved.then(|| text.clone());
        let editor = cx.new(|cx| {
            let mut input = TextInput::new(cx, "Markdown", true);
            input.text = text;
            input
        });
        self.devlog.editor = Some(editor);
        self.devlog.saved_text = saved_text;
        self.devlog.open = Some(rel);
        self.devlog.preview = true;
        self.devlog.export_preview = None;
        self.devlog.copied = false;
        self.devlog.error = None;
        self.devlog.confirm_delete = false;
    }

    fn devlog_has_edits(&self, cx: &Context<Self>) -> bool {
        self.devlog.editor.as_ref().is_some_and(|editor| {
            self.devlog.saved_text.as_deref() != Some(editor.read(cx).text.as_str())
        })
    }

    fn devlog_text(&self, cx: &Context<Self>) -> String {
        self.devlog.editor.as_ref().map(|e| e.read(cx).text.clone()).unwrap_or_default()
    }

    fn devlog_save(&mut self, cx: &mut Context<Self>) {
        let (Some(s), Some(rel)) = (self.devlog_owner(), self.devlog.open.clone()) else { return };
        let text = self.devlog_text(cx);
        if self.devlog.saved_text.as_deref() == Some(text.as_str()) {
            return;
        }
        match s.devlog_save_review(&rel, &text, self.devlog.saved_text.as_deref()) {
            Ok(()) => {
                self.devlog.saved_text = Some(text);
                self.devlog.error = None;
                self.backend.log(Level::Info, "devlog", format!("saved {rel}"));
                self.refresh_devlog(true, cx);
            }
            Err(error) => self.devlog.error = Some(format!("{error:#}")),
        }
    }

    fn devlog_discard(&mut self, cx: &mut Context<Self>) {
        let (Some(s), Some(rel)) = (self.devlog_owner(), self.devlog.open.clone()) else { return };
        if self.devlog.saved_text.is_some() {
            match s.devlog_read(&rel) {
                Ok(text) => self.devlog_open_text(rel, text, true, cx),
                Err(error) => self.devlog.error = Some(format!("{error:#}")),
            }
        } else {
            self.devlog_reset_selection();
        }
    }

    fn devlog_reset_selection(&mut self) {
        self.devlog.open = None;
        self.devlog.editor = None;
        self.devlog.saved_text = None;
        self.devlog.export_preview = None;
        self.devlog.copied = false;
        self.devlog.error = None;
        self.devlog.confirm_delete = false;
    }

    fn devlog_write(&mut self, template_only: bool, cx: &mut Context<Self>) {
        let Some(s) = self.devlog_owner() else { return };
        if devlog_busy() {
            return;
        }
        if self.devlog_has_edits(cx) {
            self.devlog.error = Some("Save or discard the current draft before generating another.".to_owned());
            return;
        }
        let opts = self.devlog_opts(cx);
        let owner = Arc::downgrade(&s);
        let generation = self.devlog.project_generation;
        self.devlog.error = None;
        self.run_bg("devlog", async move { Ok(s.devlog_prepare(opts, template_only).await) }, cx, move |app, result| {
            if app.owns_devlog_task(&owner, generation) {
                match result {
                    Ok(candidate) => app.devlog.candidate = Some(candidate),
                    Err(error) => app.devlog.error = Some(format!("{error:#}")),
                }
            }
        });
    }

    fn devlog_preview_export(&mut self, format: ExportFormat, cx: &mut Context<Self>) {
        if self.devlog_owner().is_none() || self.devlog.editor.is_none() {
            return;
        }
        let source = self.devlog_text(cx);
        let (text, media) = dl::export(&source, format);
        self.devlog.export_preview = Some(ExportPreview { format, source, page: 0, text, media });
        self.devlog.copied = false;
    }

    fn devlog_copy_export(&mut self, cx: &mut Context<Self>) {
        if self.devlog_owner().is_none() {
            return;
        }
        let text = self.devlog_text(cx);
        if let Some(preview) = self.devlog.export_preview.as_ref().filter(|preview| preview.source == text) {
            cx.write_to_clipboard(gpui::ClipboardItem::new_string(preview.text.clone()));
            self.devlog.copied = true;
        }
    }

    fn devlog_insert_media(&mut self, path: &str, cx: &mut Context<Self>) {
        let Some(studio) = self.devlog_owner() else { return };
        if studio.devlog_media_path(path).is_none() {
            self.devlog.error = Some("The selected media is unavailable in this project.".into());
            return;
        }
        let Some(ed) = self.devlog.editor.clone() else { return };
        let name = path.rsplit('/').next().unwrap_or(path).to_owned();
        let link = format!("\n![{name}](../../{path})\n");
        ed.update(cx, |t, cx| {
            t.text.push_str(&link);
            cx.notify();
        });
        self.devlog.preview = false;
    }

    fn devlog_capture_gif(&mut self, cx: &mut Context<Self>) {
        let Some(s) = self.devlog_owner() else { return };
        if self.devlog.capturing.is_some() {
            return;
        }
        self.devlog.capturing = Some("Recording 8 s in Unity…".into());
        let (project, editor) = (s.paths.root.clone(), s.config().unity.editor_path.clone());
        let fut = async move {
            let (video, _) = super::store_kit::capture_trailer(project.clone(), editor, None, 8, None).await?;
            tokio::task::spawn_blocking(move || -> anyhow::Result<PathBuf> {
                let ff = studio_media::trailer::Ffmpeg::resolve(None)?;
                let out = super::store_kit::marketing_dir(&project)?.join("clips").join("devlog.gif");
                studio_media::trailer::make_gif(&ff, &video, &out, None, 6.0, 8 * 1024 * 1024)?;
                Ok(out)
            })
            .await?
        };
        let owner = Arc::downgrade(&s);
        let generation = self.devlog.project_generation;
        self.run_bg("devlog", async move { Ok(fut.await) }, cx, move |app, result| {
            if app.owns_devlog_task(&owner, generation) {
                app.devlog.capturing = None;
                match result {
                    Ok(path) => app.backend.log(Level::Info, "devlog", format!("GIF ready: {}", path.display())),
                    Err(error) => app.devlog.error = Some(format!("{error:#}")),
                }
                app.devlog.loaded_ms = 0;
            }
        });
    }

    fn devlog_preview_click<F>(
        &self,
        dock: Option<&PreviewScope>,
        cx: &Context<Self>,
        apply: F,
    ) -> impl Fn(&ClickEvent, &mut GpuiWindow, &mut App) + 'static + use<F>
    where
        F: Fn(&mut StudioApp, &mut Context<StudioApp>) + 'static,
    {
        let owner = self.devlog.owner.clone();
        let generation = self.devlog.project_generation;
        let editor = self.devlog.editor.as_ref().map(Entity::entity_id);
        let dock = dock.cloned();
        let app = cx.weak_entity();
        move |_, window, cx| {
            let _ = app.update(cx, |app, cx| {
                let visible = dock.as_ref().map_or_else(
                    || app.tab == Tab::Devlog && window.is_window_active(),
                    |scope| scope.current(app, window, cx),
                );
                if visible
                    && owner.as_ref().is_some_and(|owner| app.owns_devlog_task(owner, generation))
                    && editor == app.devlog.editor.as_ref().map(Entity::entity_id)
                {
                    apply(app, cx);
                    cx.notify();
                }
            });
        }
    }

    fn devlog_export_panel(
        &self, studio: &Studio, text: &str, dock: Option<&PreviewScope>, cx: &Context<Self>,
    ) -> Div {
        let ui = &self.devlog;
        let (format_id, source_id, page_id) = if dock.is_some() {
            ("dl-dock-format", "dl-dock-source", "dl-dock-page")
        } else {
            ("dl-exp", "dl-export-source", "dl-export-page")
        };
        let mut formats = div().flex().flex_wrap().gap_1();
        let draft: Arc<str> = text.into();
        for (index, format) in ExportFormat::ALL.into_iter().enumerate() {
            let active = ui.export_preview.as_ref().is_some_and(|preview| preview.format == format);
            let draft = draft.clone();
            formats = formats.child(button((format_id, index as u64),
                format.label(), if active { ACCENT } else { MUTED })
                .on_click(self.devlog_preview_click(dock, cx, move |app, cx| {
                    if app.devlog_text(cx) == draft.as_ref() {
                        app.devlog_preview_export(format, cx);
                    }
                })));
        }
        let out = div().flex().flex_col().gap_1().child(formats);
        let Some(preview) = &ui.export_preview else { return out };
        if preview.source != text {
            return out.child(div().text_xs().text_color(rgb(WARN))
                .child("Draft changed. Select a format again to refresh its preview."));
        }
        const PAGE_LINES: usize = 120;
        let count = preview.text.lines().count().div_ceil(PAGE_LINES).max(1);
        let page = preview.page.min(count - 1);
        let format = preview.format;
        let mut out = out.child(div().id((source_id, page as u64))
            .max_h(px(250.)).overflow_y_scroll().p_2().bg(rgb(PANEL2)).text_xs().font_family(MONO)
            .children(preview.text.lines().skip(page * PAGE_LINES).take(PAGE_LINES).map(|line| {
                div().child(if line.is_empty() { " ".to_owned() } else { line.to_owned() })
            })));
        if dock.is_none() {
            let draft = draft.clone();
            out = out.child(button("dl-copy", if ui.copied { "Copied" } else { "Copy previewed export" }, ACCENT)
                .on_click(self.devlog_preview_click(dock, cx, move |app, cx| {
                    if app.devlog.export_preview.as_ref().is_some_and(|preview| {
                        preview.format == format && preview.source == draft.as_ref()
                    }) {
                        app.devlog_copy_export(cx);
                    }
                })));
        }
        if count > 1 {
            let mut pages = div().flex().items_center().gap_1()
                .child(chip(format!("Page {} of {count}", page + 1), MUTED));
            for (label, destination) in [
                ("Previous", page.checked_sub(1)),
                ("Next", (page + 1 < count).then_some(page + 1)),
            ] {
                if let Some(destination) = destination {
                    let draft = draft.clone();
                    pages = pages.child(button((page_id, destination as u64), label, ACCENT)
                        .on_click(self.devlog_preview_click(dock, cx, move |app, cx| {
                            if app.devlog_text(cx) != draft.as_ref() {
                                return;
                            }
                            if let Some(preview) = &mut app.devlog.export_preview {
                                if preview.format == format && preview.source == draft.as_ref() && preview.page == page {
                                    preview.page = destination;
                                }
                            }
                        })));
                }
            }
            out = out.child(pages);
        }
        out.children(preview.media.iter().map(|media| {
            let description = if studio.devlog_media_path(media).is_some() {
                format!("Include media · {media}")
            } else {
                format!("Missing media · {media}")
            };
            div().text_xs().text_color(rgb(MUTED)).child(description)
        }))
    }

    pub(super) fn devlog_dock_preview(&self, scope: &PreviewScope, cx: &Context<Self>) -> Div {
        let mut out = div().flex().flex_col().gap_2().text_sm();
        let Some(studio) = self.devlog_owner() else {
            return out.child("Open Devlog controls to load this project's drafts.");
        };
        let dirty = self.devlog_has_edits(cx);
        let ui = &self.devlog;
        if !dirty && !ui.drafts.is_empty() {
            let choices = ui.drafts.iter().take(12).enumerate().map(|(index, draft)| {
                let rel = draft.path.clone();
                let selected = ui.open.as_deref() == Some(rel.as_str());
                button(("dl-dock-draft", index as u64), draft.title.clone(), if selected { ACCENT } else { MUTED })
                    .on_click(self.devlog_preview_click(Some(scope), cx, move |app, cx| {
                        if app.devlog.open.as_deref() != Some(rel.as_str())
                            && app.devlog.drafts.iter().any(|draft| draft.path == rel)
                        {
                            app.devlog_open(rel.clone(), cx);
                        }
                    }))
            });
            out = out.child(div().flex().flex_wrap().gap_1().children(choices));
            if ui.drafts.len() > 12 {
                out = out.child(div().text_xs().text_color(rgb(MUTED)).child("Open controls for all drafts."));
            }
        }
        if let Some(rel) = &ui.open {
            let name = rel.rsplit('/').next().unwrap_or(rel);
            let text = self.devlog_text(cx);
            out = out.child(chip(format!("{name} · {}", if dirty { "Unsaved draft" } else { "Saved draft" }), MUTED))
                .child(draft_preview(&studio, &text))
                .child(self.devlog_export_panel(&studio, &text, Some(scope), cx));
        }
        if ui.open.is_none() && ui.drafts.is_empty() {
            out = out.child("No saved drafts. Open Devlog controls to prepare a draft.");
        }
        out.when_some(ui.error.clone(), |out, error| {
            out.child(div().text_xs().text_color(rgb(ERR)).child(error))
        })
    }

    pub(super) fn devlog_tab(&mut self, cx: &mut Context<Self>) -> impl IntoElement {
        let desk = self.nav.sections.clone();
        let Some(studio) = self.backend.studio() else {
            return div().text_xs().text_color(rgb(MUTED)).child("Open a project to prepare its devlog.").into_any_element();
        };
        if self.devlog_owner().is_none() {
            self.devlog = DevlogUi {
                owner: Some(Arc::downgrade(&studio)),
                project_generation: self.backend.project_generation(),
                ..DevlogUi::default()
            };
        }
        if !self.devlog_has_edits(cx) {
            if let Some((rel, text)) = self.devlog.candidate.take() {
                self.devlog_open_text(rel, text, false, cx);
            }
        }
        self.refresh_devlog(false, cx);
        let busy = devlog_busy();
        let ui = &self.devlog;
        let mut out = div().flex().flex_col().gap_1();
        if ui.editor.is_none() {
            if let Some(error) = &ui.error {
                out = out.child(div().text_xs().text_color(rgb(ERR)).child(error.clone()));
            }
        }
        if ui.candidate.is_some() {
            out = out.child(div().flex().flex_wrap().gap_2().items_center()
                .child(div().text_xs().text_color(rgb(TEXT)).child("A generated draft is waiting. Save or discard your edits to review it."))
                .child(button("dl-discard-candidate", "Discard generated draft", MUTED)
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.devlog.candidate = None;
                        cx.notify();
                    }))));
        }

        // what to cover
        let mut win = div().flex().flex_wrap().gap_1();
        for (ix, w) in [Window::ThisWeek, Window::LastWeek, Window::TwoWeeks].into_iter().enumerate() {
            let on = ui.window == w;
            win = win.child(button(("dl-win", ix as u64), w.label(), if on { ACCENT } else { MUTED }).on_click(cx.listener(move |this, _, _, cx| {
                this.devlog.window = w;
                this.devlog.activity = None;
                this.refresh_devlog(true, cx);
                cx.notify();
            })));
        }
        out = out.child(desk.heading("Scope", "Scope")).child(win);
        match &ui.activity {
            Some(a) => {
                let tz = jiff::tz::TimeZone::system();
                out = out.child(div().text_xs().text_color(rgb(TEXT)).child(format!("{} → {}: {}", dl::date_of(a.since_ms, &tz), dl::date_of(a.until_ms, &tz), a.headline())));
                for f in a.features.iter().take(6) {
                    out = out.child(div().pl_2().text_xs().text_color(rgb(MUTED)).child(format!("• {}", f.title)));
                }
                if a.is_empty() {
                    out = out.child(div().text_xs().text_color(rgb(WARN)).child("Nothing happened in this window yet — pick a longer one, or merge a feature first."));
                }
            }
            None => out = out.child(div().text_xs().text_color(rgb(MUTED)).child("Gathering activity…")),
        }

        // style
        let mut style = div().flex().flex_col().gap_1();
        let mut tones = div().flex().flex_wrap().gap_1().child(div().w(px(70.)).text_xs().text_color(rgb(MUTED)).child("Tone"));
        for (ix, t) in Tone::ALL.into_iter().enumerate() {
            tones = tones.child(button(("dl-tone", ix as u64), t.label(), if ui.opts.tone == t { ACCENT } else { MUTED }).on_click(cx.listener(move |this, _, _, cx| {
                this.devlog.opts.tone = t;
                cx.notify();
            })));
        }
        let mut aud = div().flex().flex_wrap().gap_1().child(div().w(px(70.)).text_xs().text_color(rgb(MUTED)).child("For"));
        for (ix, a) in Audience::ALL.into_iter().enumerate() {
            aud = aud.child(button(("dl-aud", ix as u64), a.label(), if ui.opts.audience == a { ACCENT } else { MUTED }).on_click(cx.listener(move |this, _, _, cx| {
                this.devlog.opts.audience = a;
                cx.notify();
            })));
        }
        let mut len = div().flex().flex_wrap().gap_1().child(div().w(px(70.)).text_xs().text_color(rgb(MUTED)).child("Length"));
        for (ix, l) in Length::ALL.into_iter().enumerate() {
            len = len.child(button(("dl-len", ix as u64), format!("{} (~{} words)", l.label(), l.words()), if ui.opts.length == l { ACCENT } else { MUTED }).on_click(cx.listener(move |this, _, _, cx| {
                this.devlog.opts.length = l;
                cx.notify();
            })));
        }
        style = style.child(tones).child(aud).child(len).when_some(ui.focus.clone(), |d, f| d.child(f));
        out = out.child(desk.heading("Style", "Style")).child(style).child(
            div()
                .flex()
                .flex_wrap()
                .gap_1()
                .pt_1()
                .child(primary("dl-write", if busy { "Writing…" } else { "✍ Write devlog draft" }, if busy { MUTED } else { OK }).on_click(cx.listener(|this, _, _, cx| {
                    this.devlog_write(false, cx);
                    cx.notify();
                })))
                .child(button("dl-template", "Quick template (no agent)", MUTED).on_click(cx.listener(|this, _, _, cx| {
                    this.devlog_write(true, cx);
                    cx.notify();
                }))),
        );

        // media
        out = out.child(desk.heading("Media", "3 · MEDIA (best first)"));
        let media: Vec<dl::MediaItem> = ui.activity.as_ref().map(|a| a.media.iter().take(9).cloned().collect()).unwrap_or_default();
        if media.is_empty() {
            out = out.child(div().text_xs().text_color(rgb(MUTED)).child("No GIFs or screenshots in this window. Make some in the Store kit tab, or capture a GIF below."));
        }
        let mut grid = div().flex().flex_wrap().gap_1();
        let editing = ui.editor.is_some();
        for (ix, m) in media.iter().enumerate() {
            let p = m.path.clone();
            let abs = studio.devlog_media_path(&m.path);
            let thumb = match (m.kind, abs) {
                (MediaKind::Video, _) | (_, None) => div().w(px(164.)).h(px(92.)).rounded_md().bg(rgb(BG)).flex().items_center().justify_center().text_xs().text_color(rgb(MUTED)).child("🎞 video"),
                (_, Some(a)) => div().w(px(164.)).rounded_md().bg(rgb(BG)).p_0p5().child(img(a).w(px(160.)).max_h(px(92.))),
            };
            grid = grid.child(
                div()
                    .flex()
                    .flex_col()
                    .w(px(168.))
                    .gap_0p5()
                    .child(thumb)
                    .child(div().text_xs().text_color(rgb(TEXT)).truncate().child(m.path.rsplit('/').next().unwrap_or(&m.path).to_owned()))
                    .child(div().flex().gap_1().child(chip(format!("{:?}", m.kind).to_lowercase(), if m.kind == MediaKind::Gif { OK } else { MUTED })).child(chip(m.source.label(), MUTED)))
                    .when(editing, |d| {
                        d.child(button(("dl-ins", ix as u64), "＋ Insert", ACCENT).on_click(cx.listener(move |this, _, _, cx| {
                            this.devlog_insert_media(&p, cx);
                            cx.notify();
                        })))
                    }),
            );
        }
        out = out.child(grid).child(
            div().flex().gap_1().items_center().child(button("dl-gif", ui.capturing.clone().unwrap_or_else(|| "🎬 Capture a GIF of the game now (Unity open)".into()), if ui.capturing.is_some() { MUTED } else { ACCENT }).on_click(cx.listener(|this, _, _, cx| {
                this.devlog_capture_gif(cx);
                cx.notify();
            }))),
        );

        // drafts
        out = out.child(desk.heading("Drafts", "Drafts"));
        if ui.drafts.is_empty() {
            out = out.child(div().text_xs().text_color(rgb(MUTED)).child("No drafts yet — they are saved in Docs/Devlog/."));
        }
        for (ix, d) in ui.drafts.iter().enumerate() {
            let rel = d.path.clone();
            let open = ui.open.as_deref() == Some(d.path.as_str());
            out = out.child(
                div()
                    .id(("dl-draft", ix as u64))
                    .flex()
                    .items_center()
                    .gap_2()
                    .p_1()
                    .rounded_sm()
                    .cursor_pointer()
                    .bg(rgb(if open { PANEL2 } else { PANEL }))
                    .hover(|s| s.bg(rgb(PANEL2)))
                    .child(div().flex_1().min_w_0().truncate().text_sm().text_color(rgb(TEXT)).child(d.title.clone()))
                    .child(div().text_xs().text_color(rgb(MUTED)).child(format!("{} · {} words", d.date, d.words)))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.devlog_open(rel.clone(), cx);
                        cx.notify();
                    })),
            );
        }

        // editor / preview / export
        if let (Some(rel), Some(ed)) = (ui.open.clone(), ui.editor.clone()) {
            let text = ed.read(cx).text.clone();
            let dirty = ui.saved_text.as_deref() != Some(text.as_str());
            let preview = ui.preview;
            out = out.child(desk.heading("Selection", rel.rsplit('/').next().unwrap_or(&rel).to_owned())).child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap_1()
                    .child(button("dl-mode", if preview { "✎ Edit" } else { "👁 Preview" }, ACCENT).on_click(cx.listener(|this, _, _, cx| {
                        this.devlog.preview = !this.devlog.preview;
                        cx.notify();
                    })))
                    .child(primary("dl-save", if dirty { "Save" } else { "Saved" }, if dirty { OK } else { MUTED }).on_click(cx.listener(|this, _, _, cx| {
                        this.devlog_save(cx);
                        cx.notify();
                    })))
                    .when(dirty, |controls| controls.child(button("dl-discard", "Discard changes", MUTED).on_click(cx.listener(|this, _, _, cx| {
                        this.devlog_discard(cx);
                        cx.notify();
                    }))))
                    .when(ui.saved_text.is_some() && !dirty, |controls| controls.child(
                        button("dl-del", if ui.confirm_delete { "Confirm delete" } else { "Delete" }, ERR).on_click(cx.listener(move |this, _, _, cx| {
                            if !this.devlog.confirm_delete {
                                this.devlog.confirm_delete = true;
                            } else if let (Some(s), Some(path), Some(expected)) =
                                (this.devlog_owner(), this.devlog.open.as_ref(), this.devlog.saved_text.as_deref())
                            {
                                match s.devlog_delete_review(path, expected) {
                                    Ok(()) => {
                                        this.devlog_reset_selection();
                                        this.refresh_devlog(true, cx);
                                    }
                                    Err(error) => this.devlog.error = Some(format!("{error:#}")),
                                }
                            }
                            cx.notify();
                        })))),
            );
            if let Some(error) = &ui.error {
                out = out.child(div().text_xs().text_color(rgb(ERR)).child(error.clone()));
            }
            let draft_body = if preview {
                draft_preview(&studio, &text)
            } else {
                div().min_h(px(260.)).child(ed)
            };
            out = out.child(desk.heading("Export", "Export preview"))
                .child(self.devlog_export_panel(&studio, &text, None, cx));
            out = out.child(draft_body);
        }
        out.into_any_element()
    }
}
