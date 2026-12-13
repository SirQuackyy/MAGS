//! Devlog tab: draft a devlog post from what happened (merged features, decisions, fixes,
//! performance, playtests) with the project's best GIFs / screenshots, edit it, and copy it
//! out as Markdown, Steam event BBCode or HTML (itch.io / blogs). Posting is always manual.

use super::design_doc::markdown;
use super::StudioApp;
use crate::widgets::{button, chip, primary, theme::*, TextInput};
use gpui::{div, img, prelude::*, px, rgb, Context, Entity, SharedString};
use std::path::PathBuf;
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

#[derive(Default)]
pub struct DevlogUi {
    window: Window,
    opts: DevlogOptions,
    focus: Option<Entity<TextInput>>,
    activity: Option<Activity>,
    drafts: Vec<DraftInfo>,
    open: Option<String>,
    editor: Option<Entity<TextInput>>,
    saved_text: String,
    preview: bool,
    exported: Option<(ExportFormat, Vec<String>)>,
    confirm_delete: bool,
    capturing: Option<String>,
    /// A freshly written draft to open on the next render (needs a `Context` for the editor).
    pending_open: Option<String>,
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

impl StudioApp {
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
        let Some(s) = self.backend.studio() else { return };
        self.devlog.drafts = s.devlog_drafts();
        let opts = self.devlog_opts(cx);
        self.run_bg("devlog", async move { tokio::task::spawn_blocking(move || s.devlog_activity(&opts)).await? }, cx, |app, a: Activity| app.devlog.activity = Some(a));
    }

    fn devlog_open(&mut self, rel: String, cx: &mut Context<Self>) {
        let Some(s) = self.backend.studio() else { return };
        match s.devlog_read(&rel) {
            Ok(text) => {
                let t2 = text.clone();
                let ed = cx.new(|cx| {
                    let mut t = TextInput::new(cx, "Markdown", true);
                    t.text = t2;
                    t
                });
                self.devlog.editor = Some(ed);
                self.devlog.saved_text = text;
                self.devlog.open = Some(rel);
                self.devlog.preview = true;
                self.devlog.exported = None;
                self.devlog.confirm_delete = false;
            }
            Err(e) => self.backend.log(Level::Error, "devlog", format!("{e:#}")),
        }
    }

    fn devlog_text(&self, cx: &Context<Self>) -> String {
        self.devlog.editor.as_ref().map(|e| e.read(cx).text.clone()).unwrap_or_default()
    }

    fn devlog_save(&mut self, cx: &mut Context<Self>) {
        let (Some(s), Some(rel)) = (self.backend.studio(), self.devlog.open.clone()) else { return };
        let text = self.devlog_text(cx);
        match s.devlog_save(&rel, &text) {
            Ok(()) => {
                self.devlog.saved_text = text;
                self.backend.log(Level::Info, "devlog", format!("saved {rel}"));
                self.refresh_devlog(true, cx);
            }
            Err(e) => self.backend.log(Level::Error, "devlog", format!("{e:#}")),
        }
    }

    fn devlog_write(&mut self, template_only: bool, cx: &mut Context<Self>) {
        let Some(s) = self.backend.studio() else { return };
        if devlog_busy() {
            return;
        }
        let opts = self.devlog_opts(cx);
        self.run_bg("devlog", s.devlog_generate(opts, template_only), cx, |app, rel: String| {
            app.devlog.loaded_ms = 0;
            app.devlog.pending_open = Some(rel);
        });
    }

    fn devlog_insert_media(&mut self, path: &str, cx: &mut Context<Self>) {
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
        let Some(s) = self.backend.studio() else { return };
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
        self.run_bg("devlog", fut, cx, |app, p: PathBuf| {
            app.devlog.capturing = None;
            app.backend.log(Level::Info, "devlog", format!("GIF ready: {}", p.display()));
            app.devlog.loaded_ms = 0;
        });
    }

    pub(super) fn devlog_tab(&mut self, cx: &mut Context<Self>) -> impl IntoElement {
        let desk = self.nav.sections.clone();
        if let Some(rel) = self.devlog.pending_open.take() {
            self.devlog_open(rel, cx);
            self.devlog.loaded_ms = 0;
        }
        self.refresh_devlog(false, cx);
        let busy = devlog_busy();
        let ui = &self.devlog;
        let mut out = div().flex().flex_col().gap_1().child(div().text_xs().text_color(rgb(MUTED)).child(
            "Drafts a devlog post from what actually happened — merged features, decisions, fixed bugs, performance and playtests — with your best GIFs and screenshots. You edit it here and copy it out; the studio never posts anything.",
        ));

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
        let root = self.backend.studio().map(|s| s.paths.root.clone());
        let editing = ui.editor.is_some();
        for (ix, m) in media.iter().enumerate() {
            let p = m.path.clone();
            let abs = root.as_ref().map(|r| r.join(&m.path));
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
            let dirty = text != ui.saved_text;
            let preview = ui.preview;
            out = out.child(desk.heading("Selection", format!("5 · {}", rel.rsplit('/').next().unwrap_or(&rel)))).child(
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
                    .child(button("dl-del", if ui.confirm_delete { "Really delete?" } else { "Delete" }, ERR).on_click(cx.listener(move |this, _, _, cx| {
                        if !this.devlog.confirm_delete {
                            this.devlog.confirm_delete = true;
                        } else if let (Some(s), Some(rel)) = (this.backend.studio(), this.devlog.open.take()) {
                            if let Err(e) = s.devlog_delete(&rel) {
                                this.backend.log(Level::Error, "devlog", format!("{e:#}"));
                            }
                            this.devlog.editor = None;
                            this.devlog.confirm_delete = false;
                            this.refresh_devlog(true, cx);
                        }
                        cx.notify();
                    }))),
            );
            if preview {
                let (_, body) = dl::front_matter(&text);
                let mut pv = div().p_2().rounded_md().bg(rgb(BG)).child(markdown(body));
                if let Some(r) = root.as_ref() {
                    let mut pics = div().flex().flex_wrap().gap_1().pt_1();
                    for m in media_rel_links(&text).into_iter().take(6) {
                        let a = r.join(&m);
                        if a.is_file() && !m.ends_with(".mp4") {
                            pics = pics.child(img(a).w(px(160.)).max_h(px(100.)));
                        }
                    }
                    pv = pv.child(pics);
                }
                out = out.child(pv);
            } else {
                out = out.child(div().min_h(px(260.)).child(ed));
            }
            let mut ex = div().flex().flex_wrap().gap_1().child(div().text_xs().text_color(rgb(MUTED)).child("Copy for:"));
            for (ix, f) in ExportFormat::ALL.into_iter().enumerate() {
                let rel2 = rel.clone();
                ex = ex.child(button(("dl-exp", ix as u64), f.label(), ACCENT).on_click(cx.listener(move |this, _, _, cx| {
                    if this.devlog.editor.as_ref().is_some_and(|e| e.read(cx).text != this.devlog.saved_text) {
                        this.devlog_save(cx);
                    }
                    if let Some(s) = this.backend.studio() {
                        match s.devlog_export(&rel2, f) {
                            Ok((text, imgs)) => {
                                cx.write_to_clipboard(gpui::ClipboardItem::new_string(text));
                                this.devlog.exported = Some((f, imgs));
                            }
                            Err(e) => this.backend.log(Level::Error, "devlog", format!("{e:#}")),
                        }
                    }
                    cx.notify();
                })));
            }
            out = out.child(desk.heading("Export", "6 · EXPORT (copy & paste — nothing is posted)")).child(ex);
            if let Some((f, imgs)) = &ui.exported {
                let hint = match f {
                    ExportFormat::SteamBbcode => "Copied. Paste it into a new Steam event (Steamworks → Events & Announcements). Upload these images in the event editor — Steam hosts its own (JPG, PNG and animated GIF, shown up to 800 px wide):",
                    ExportFormat::Html => "Copied as HTML. Paste it into the itch.io devlog editor (or any blog that accepts HTML), then upload these images there:",
                    ExportFormat::Markdown => "Copied as Markdown (GitHub, Discord, blogs that take Markdown). Images it references:",
                };
                out = out.child(div().text_xs().text_color(rgb(OK)).child(hint.to_owned()));
                for i in imgs {
                    out = out.child(div().pl_2().text_xs().font_family(MONO).text_color(rgb(TEXT)).child(i.clone()));
                }
                if imgs.is_empty() {
                    out = out.child(div().pl_2().text_xs().text_color(rgb(MUTED)).child("(no images)"));
                }
            }
        }
        out.child(div().h(px(8.))).child(div().text_xs().text_color(rgb(MUTED)).child(SharedString::from("Drafts are plain Markdown with front-matter in Docs/Devlog/ — commit them or keep them local, your choice.")))
    }
}
