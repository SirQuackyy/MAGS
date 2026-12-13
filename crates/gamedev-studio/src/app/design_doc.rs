//! Design doc tab: Docs/GDD.md as a living document — section tree with stable ids, rendered
//! markdown, linked features / backlog items, "possibly stale" marks after merges, an in-app
//! section editor, and the consistency check's findings (Update doc / Create backlog task /
//! Dismiss).

use super::StudioApp;
use crate::widgets::{button, chip, primary, theme::*, TextInput};
use gpui::{div, prelude::*, px, rgb, Context, Div, Entity, SharedString};
use studio_core::engine::docs::{docs_jobs, ConsistencyReport, GddView};
use studio_core::events::Level;
use studio_core::gdd::{self, Block, Inline, LinkKind, Suggestion};

#[derive(Default)]
pub struct DesignDocUi {
    view: Option<GddView>,
    loaded_ms: i64,
    selected: Option<String>,
    /// Section being edited and its editor.
    editing: Option<(String, Entity<TextInput>)>,
    link_input: Option<Entity<TextInput>>,
    report: Option<ConsistencyReport>,
}

fn spans(sp: &[(Inline, String)]) -> Div {
    let mut d = div().flex().flex_wrap().text_xs().text_color(rgb(TEXT));
    for (k, t) in sp {
        let s = div().child(SharedString::from(t.clone()));
        d = d.child(match k {
            Inline::Plain => s,
            Inline::Bold => s.font_weight(gpui::FontWeight::BOLD),
            Inline::Italic => s.italic(),
            Inline::Code => s.font_family(MONO).px_1().rounded_sm().bg(rgb(BG)),
        });
    }
    d
}

/// Render markdown with the tiny block renderer (headings, lists, emphasis, code, tables as text).
pub(super) fn markdown(md: &str) -> Div {
    let mut d = div().flex().flex_col().gap_1();
    for b in gdd::render_blocks(md) {
        d = d.child(match b {
            Block::Heading(l, t) => div().pt_1().text_color(rgb(TEXT)).font_weight(gpui::FontWeight::SEMIBOLD).when(l <= 2, |d| d.text_sm()).when(l > 2, |d| d.text_xs()).child(t),
            Block::Paragraph(sp) => spans(&sp),
            Block::Item(indent, marker, sp) => div().flex().gap_1().pl(px(8. + 12. * indent as f32)).child(div().text_xs().text_color(rgb(MUTED)).child(marker)).child(spans(&sp).flex_1()),
            Block::Code(c) => div().p_1().rounded_sm().bg(rgb(BG)).text_xs().font_family(MONO).text_color(rgb(TEXT)).children(c.lines().map(|l| div().child(l.to_owned())).collect::<Vec<_>>()),
            Block::TableRow { cells, header } => div()
                .flex()
                .gap_2()
                .text_xs()
                .font_family(MONO)
                .text_color(rgb(if header { MUTED } else { TEXT }))
                .children(cells.into_iter().map(|c| div().flex_1().min_w_0().truncate().child(c)).collect::<Vec<_>>()),
            Block::Quote(sp) => div().pl_2().border_l_2().border_color(rgb(BORDER)).child(spans(&sp).text_color(rgb(MUTED))),
            Block::Rule => div().h(px(1.)).bg(rgb(BORDER)),
        });
    }
    d
}

fn input(cx: &mut Context<StudioApp>, placeholder: &str, value: String, multiline: bool) -> Entity<TextInput> {
    cx.new(|cx| {
        let mut t = TextInput::new(cx, placeholder, multiline);
        t.text = value;
        t
    })
}

impl StudioApp {
    fn refresh_design_doc(&mut self, force: bool, cx: &mut Context<Self>) {
        let now = studio_core::db::now_ms();
        if !force && now - self.design_doc_ui.loaded_ms < 3000 {
            return;
        }
        self.design_doc_ui.loaded_ms = now;
        if self.design_doc_ui.link_input.is_none() {
            self.design_doc_ui.link_input = Some(input(cx, "idea id (idea-0003-…) or backlog #id", String::new(), false));
        }
        let Some(s) = self.backend.studio() else { return };
        match s.gdd_view() {
            Ok(v) => {
                if self.design_doc_ui.selected.as_ref().is_none_or(|id| v.doc.section(id).is_none()) {
                    self.design_doc_ui.selected = v.doc.sections.iter().find(|x| x.level >= 2).or(v.doc.sections.first()).map(|x| x.id.clone());
                }
                self.design_doc_ui.view = Some(v);
            }
            Err(e) => self.backend.log(Level::Error, "gdd", format!("{e:#}")),
        }
    }

    fn gdd_do(&mut self, what: &'static str, f: impl FnOnce(&std::sync::Arc<studio_core::engine::Studio>) -> anyhow::Result<String>, cx: &mut Context<Self>) {
        if let Some(s) = self.backend.studio() {
            match f(&s) {
                Ok(msg) if !msg.is_empty() => self.backend.log(Level::Info, what, msg),
                Ok(_) => {}
                Err(e) => self.backend.log(Level::Error, what, format!("{e:#}")),
            }
        }
        self.refresh_design_doc(true, cx);
        cx.notify();
    }

    fn gdd_link_from_input(&mut self, section: String, cx: &mut Context<Self>) {
        let raw = self.design_doc_ui.link_input.as_ref().map(|e| e.read(cx).text.trim().to_owned()).unwrap_or_default();
        if raw.is_empty() {
            return;
        }
        let (kind, target) = match raw.strip_prefix('#').map(str::trim).filter(|t| t.chars().all(|c| c.is_ascii_digit())) {
            Some(n) => (LinkKind::Backlog, n.to_owned()),
            None if raw.chars().all(|c| c.is_ascii_digit()) => (LinkKind::Backlog, raw.clone()),
            None => (LinkKind::Feature, raw.clone()),
        };
        if let Some(e) = self.design_doc_ui.link_input.as_ref() {
            e.update(cx, |t, _| t.text.clear());
        }
        self.gdd_do("gdd", move |s| s.gdd_link(&section, kind, &target).map(|_| format!("linked `{section}` → {target}")), cx);
    }

    pub(super) fn design_doc_tab(&mut self, cx: &mut Context<Self>) -> impl IntoElement {
        let desk = self.nav.sections.clone();
        self.refresh_design_doc(false, cx);
        let (checking, _, _) = docs_jobs();
        let root = self.backend.studio().map(|s| s.paths.root.clone());
        let ui = &self.design_doc_ui;
        let hint = div().text_xs().text_color(rgb(MUTED)).child(
            "Docs/GDD.md is the canonical design doc. Section ids ({#id}) are stable: blueprints list the sections they implement (gddSections), backlog items can be linked, and merged features mark their sections “possibly stale”. The consistency check asks the Ideation agent (read-only) to compare every section with the code and tunables.",
        );
        let Some(view) = ui.view.clone() else {
            return div().flex().flex_col().gap_1().child(hint).child(div().text_xs().text_color(rgb(MUTED)).child("Open a project first (Setup tab)."));
        };
        let mut out = div().flex().flex_col().gap_1().child(hint);
        if !view.exists {
            return out.child(desk.heading("Start", "Start")).child(primary("gd-create", "Create Docs/GDD.md (from the latest pitch)", OK).on_click(cx.listener(|this, _, _, cx| {
                this.gdd_do("gdd", |s| s.gdd_ensure().map(|c| if c { "created Docs/GDD.md".into() } else { String::new() }), cx);
            })));
        }
        let unanchored = view.doc.sections.iter().filter(|s| !s.anchored).count();
        let report_line = ui.report.as_ref().map(|r| format!("last check: {} mismatch(es){}{}", r.findings, if r.dropped.is_empty() { String::new() } else { format!(", {} dropped", r.dropped.len()) }, if r.summary.is_empty() { String::new() } else { format!(" — {}", r.summary) }));
        out = out.child(desk.heading("Actions", "Actions")).child(
            div()
                .flex()
                .flex_wrap()
                .gap_1()
                .child(primary("gd-check", if checking { "Checking…" } else { "Check consistency" }, if checking { MUTED } else { OK }).on_click(cx.listener(|this, _, _, cx| {
                    if let (Some(s), false) = (this.backend.studio(), docs_jobs().0) {
                        this.run_bg("gdd", s.gdd_check_consistency(), cx, |app, r: ConsistencyReport| {
                            app.design_doc_ui.report = Some(r);
                            app.design_doc_ui.loaded_ms = 0;
                        });
                    }
                    cx.notify();
                })))
                .when(unanchored > 0, |d| {
                    d.child(button("gd-pin", format!("Pin {unanchored} section id(s)"), ACCENT).on_click(cx.listener(|this, _, _, cx| {
                        this.gdd_do("gdd", |s| s.gdd_pin_ids().map(|n| format!("pinned {n} section id(s) in Docs/GDD.md")), cx);
                    })))
                })
                .when_some(root.clone(), |d, root| {
                    d.child(button("gd-open", "Open in editor", MUTED).on_click(cx.listener(move |_this, _, _, cx| {
                        cx.open_with_system(&gdd::gdd_path(&root));
                    })))
                })
                .child(button("gd-refresh", "Refresh", MUTED).on_click(cx.listener(|this, _, _, cx| {
                    this.refresh_design_doc(true, cx);
                    cx.notify();
                }))),
        );
        if let Some(l) = report_line {
            out = out.child(div().text_xs().text_color(rgb(MUTED)).child(l));
        }

        // findings
        if !view.findings.is_empty() {
            out = out.child(desk.heading("Mismatches", format!("MISMATCHES TO REVIEW ({})", view.findings.len())));
            for (ix, f) in view.findings.iter().enumerate() {
                let (a, b, c) = (f.id, f.id, f.id);
                let title = view.doc.section(&f.section_id).map(|s| s.title.clone()).unwrap_or(f.section_id.clone());
                let mut card = div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .p_2()
                    .rounded_md()
                    .bg(rgb(PANEL2))
                    .child(div().flex().items_center().gap_2().child(chip(title, ACCENT)).child(chip(if f.suggestion == Suggestion::UpdateDoc { "update doc" } else { "code change" }, if f.suggestion == Suggestion::UpdateDoc { WARN } else { ERR })))
                    .child(div().text_xs().text_color(rgb(TEXT)).child(format!("Doc: {}", f.claim)))
                    .when(!f.evidence.is_empty(), |d| d.child(div().text_xs().text_color(rgb(MUTED)).child(format!("Code: {}", f.evidence))));
                if f.suggestion == Suggestion::UpdateDoc {
                    card = card.child(
                        div()
                            .flex()
                            .flex_col()
                            .p_1()
                            .rounded_sm()
                            .bg(rgb(BG))
                            .text_xs()
                            .font_family(MONO)
                            .when(!f.patch_find.is_empty(), |d| d.children(f.patch_find.lines().map(|l| div().text_color(rgb(ERR)).child(format!("- {l}"))).collect::<Vec<_>>()))
                            .children(f.patch_replace.lines().map(|l| div().text_color(rgb(OK)).child(format!("+ {l}"))).collect::<Vec<_>>()),
                    );
                } else if !f.task_title.is_empty() {
                    card = card.child(div().text_xs().text_color(rgb(MUTED)).child(format!("Task: {}{}", f.task_title, if f.task_detail.is_empty() { String::new() } else { format!(" — {}", f.task_detail) })));
                }
                card = card.child(
                    div()
                        .flex()
                        .gap_1()
                        .when(f.suggestion == Suggestion::UpdateDoc, |d| {
                            d.child(button(("gd-apply", ix as u64), "Update doc", OK).on_click(cx.listener(move |this, _, _, cx| {
                                this.gdd_do("gdd", move |s| s.gdd_apply_finding(a).map(|_| format!("applied finding #{a}")), cx);
                            })))
                        })
                        .child(button(("gd-task", ix as u64), "Create backlog task", ACCENT).on_click(cx.listener(move |this, _, _, cx| {
                            this.gdd_do("gdd", move |s| s.gdd_finding_to_task(b).map(|id| format!("queued backlog #{id}")), cx);
                        })))
                        .child(button(("gd-dismiss", ix as u64), "Dismiss", MUTED).on_click(cx.listener(move |this, _, _, cx| {
                            this.gdd_do("gdd", move |s| s.gdd_dismiss_finding(c).map(|_| String::new()), cx);
                        }))),
                );
                out = out.child(card);
            }
        }

        // section tree
        out = out.child(desk.heading("Sections", format!("SECTIONS ({})", view.doc.sections.len())));
        let selected = ui.selected.clone();
        let mut tree = div().flex().flex_col();
        for (ix, s) in view.doc.sections.iter().enumerate() {
            let id = s.id.clone();
            let n_links = view.links.iter().filter(|l| l.section_id == s.id).count();
            let stale = view.stale.contains_key(&s.id);
            let on = selected.as_deref() == Some(s.id.as_str());
            tree = tree.child(
                div()
                    .id(("gd-sec", ix as u64))
                    .flex()
                    .items_center()
                    .gap_1()
                    .pl(px(4. + 10. * s.level.saturating_sub(1) as f32))
                    .py(px(1.))
                    .rounded_sm()
                    .cursor_pointer()
                    .when(on, |d| d.bg(rgb(PANEL2)))
                    .child(div().flex_1().min_w_0().truncate().text_xs().text_color(rgb(if on { ACCENT } else { TEXT })).child(s.title.clone()))
                    .child(div().text_xs().font_family(MONO).text_color(rgb(MUTED)).child(format!("#{}", s.id)))
                    .when(n_links > 0, |d| d.child(chip(format!("{n_links} link(s)"), MUTED)))
                    .when(stale, |d| d.child(chip("possibly stale", WARN)))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.design_doc_ui.selected = Some(id.clone());
                        this.design_doc_ui.editing = None;
                        cx.notify();
                    })),
            );
        }
        out = out.child(tree);

        // selected section
        let Some(sel) = selected.and_then(|id| view.doc.section(&id).cloned()) else { return out };
        let sid = sel.id.clone();
        out = out.child(desk.heading("Selection", format!("#{} — {}", sel.id, sel.title)));
        if let Some((since, reason)) = view.stale.get(&sel.id) {
            let sid2 = sid.clone();
            out = out.child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .p_1()
                    .rounded_sm()
                    .bg(rgb(PANEL2))
                    .child(div().flex_1().text_xs().text_color(rgb(WARN)).child(format!("⚠ Possibly stale since {} — {reason}", crate::widgets::ts_label(*since))))
                    .child(button("gd-unstale", "Still accurate", MUTED).on_click(cx.listener(move |this, _, _, cx| {
                        let id = sid2.clone();
                        this.gdd_do("gdd", move |s| s.gdd_clear_stale(&id).map(|_| String::new()), cx);
                    }))),
            );
        }
        let editing = ui.editing.as_ref().filter(|(id, _)| *id == sel.id).map(|(_, e)| e.clone());
        match editing {
            Some(editor) => {
                let sid3 = sid.clone();
                out = out.child(editor).child(
                    div()
                        .flex()
                        .gap_1()
                        .child(button("gd-save", "Save section", OK).on_click(cx.listener(move |this, _, _, cx| {
                            let body = this.design_doc_ui.editing.as_ref().map(|(_, e)| e.read(cx).text.clone()).unwrap_or_default();
                            this.design_doc_ui.editing = None;
                            let id = sid3.clone();
                            this.gdd_do("gdd", move |s| s.gdd_save_section(&id, &body).map(|_| format!("saved section `{id}`")), cx);
                        })))
                        .child(button("gd-cancel", "Cancel", MUTED).on_click(cx.listener(|this, _, _, cx| {
                            this.design_doc_ui.editing = None;
                            cx.notify();
                        })))
                        .child(div().text_xs().text_color(rgb(MUTED)).child("Shift+Enter = new line · larger edits: Open in editor")),
                );
            }
            None => {
                let body = sel.body.clone();
                let sid4 = sid.clone();
                out = out
                    .child(div().p_2().rounded_md().bg(rgb(PANEL2)).child(if sel.body.trim().is_empty() { div().text_xs().text_color(rgb(MUTED)).child("(empty section)") } else { markdown(&sel.body) }))
                    .child(button("gd-edit", "Edit section", ACCENT).on_click(cx.listener(move |this, _, _, cx| {
                        let e = input(cx, "section text (markdown)", body.clone(), true);
                        this.design_doc_ui.editing = Some((sid4.clone(), e));
                        cx.notify();
                    })));
            }
        }
        // links
        let links: Vec<_> = view.links.iter().filter(|l| l.section_id == sel.id).cloned().collect();
        out = out.child(desk.heading("Linked work", format!("LINKED ({})", links.len())));
        for (ix, l) in links.into_iter().enumerate() {
            let (label, status) = match l.kind {
                LinkKind::Feature => view.features.get(&l.target).cloned().map(|(t, st)| (format!("Feature {t} ({})", l.target), st)).unwrap_or((format!("Feature {}", l.target), "unknown".into())),
                LinkKind::Backlog => view.backlog.get(&l.target).cloned().map(|(p, st)| (format!("Backlog #{} {p}", l.target), st)).unwrap_or((format!("Backlog #{}", l.target), "removed".into())),
            };
            let (sec, kind, target) = (l.section_id.clone(), l.kind, l.target.clone());
            out = out.child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(div().flex_1().min_w_0().truncate().text_xs().text_color(rgb(TEXT)).child(label))
                    .child(chip(status.clone(), if status == "merged" { OK } else { MUTED }))
                    .child(button(("gd-unlink", ix as u64), "×", MUTED).on_click(cx.listener(move |this, _, _, cx| {
                        let (sec, target) = (sec.clone(), target.clone());
                        this.gdd_do("gdd", move |s| s.gdd_unlink(&sec, kind, &target).map(|_| String::new()), cx);
                    }))),
            );
        }
        if let Some(li) = ui.link_input.clone() {
            let sid5 = sid.clone();
            out = out.child(div().flex().items_center().gap_1().child(div().flex_1().child(li)).child(button("gd-link", "Link", ACCENT).on_click(cx.listener(move |this, _, _, cx| {
                this.gdd_link_from_input(sid5.clone(), cx);
            }))));
        }
        out
    }
}
