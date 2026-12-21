//! Knowledge tab: search the project knowledge base (decisions, conventions, design doc, agent
//! memories, commits, gate feedback, code comments), "Ask" a grounded question with citations,
//! "Remember this", the recent decision log, and conventions proposals as a reviewable diff.

use super::design_doc::markdown;
use super::StudioApp;
use crate::widgets::{button, chip, primary, theme::*, InputEvent, TextInput};
use gpui::{div, prelude::*, rgb, Context, Entity};
use std::collections::BTreeSet;
use studio_core::engine::docs::docs_jobs;
use studio_core::events::Level;
use studio_core::knowledge::{line_diff, Answer, Hit, KbDoc, Kind, KnowledgeSettings, Proposal, RefreshStats};

mod session;
pub(super) use session::Draft;
use session::Lane;
use std::sync::Arc;

#[derive(Default)]
pub struct KnowledgeUi {
    resume: Draft,
    pending: [Arc<()>; 3],
    query: Option<Entity<TextInput>>,
    remember: Option<Entity<TextInput>>,
    kinds: BTreeSet<Kind>,
    hits: Vec<Hit>,
    searched: Option<String>,
    open: Option<KbDoc>,
    answer: Option<Answer>,
    recent: Vec<KbDoc>,
    proposals: Vec<Proposal>,
    diff_open: Option<i64>,
    settings: KnowledgeSettings,
    stats: Option<RefreshStats>,
    loaded_ms: i64,
}

fn kind_color(k: Kind) -> u32 {
    match k {
        Kind::Decision => ACCENT,
        Kind::Convention => OK,
        Kind::Gdd => WARN,
        Kind::Gate => ERR,
        _ => MUTED,
    }
}

impl StudioApp {
    fn refresh_knowledge(&mut self, force: bool, cx: &mut Context<Self>) {
        let now = studio_core::db::now_ms();
        if !force && now - self.knowledge_ui.loaded_ms < 4000 {
            return;
        }
        self.knowledge_ui.loaded_ms = now;
        if self.knowledge_ui.query.is_none() {
            let q = cx.new(|cx| TextInput::new(cx, "Search: why is X like this? naming? save format?", false));
            cx.subscribe(&q, |this: &mut Self, input, ev: &InputEvent, cx| {
                if this.tab != super::Tab::Knowledge || this.kb_owner(Some(input.entity_id())).is_none() {return;}
                if let InputEvent::Submit(t) = ev {
                    this.kb_run_search(t.clone(), cx);
                }
            })
            .detach();
            let resume=std::mem::take(&mut self.knowledge_ui.resume);
            q.update(cx,|field,_|field.text=resume.query);
            self.knowledge_ui.query = Some(q);
            self.knowledge_ui.remember = Some(cx.new(|cx| TextInput::new(cx, "Remember this: a decision or rule agents should follow (or type `remember: …` in the prompt box)", true)));
            if let Some(note)=&self.knowledge_ui.remember {
                note.update(cx, |field,_|field.text=resume.note);
            }
        }
        let Some(s) = self.kb_owner(self.knowledge_ui.query.as_ref().map(|q|q.entity_id())) else { return };
        self.knowledge_ui.settings = s.knowledge_settings();
        self.knowledge_ui.recent = s.kb_recent_decisions(8);
        self.knowledge_ui.proposals = s.kb_proposals();
    }

    fn kb_query_text(&self, cx: &Context<Self>) -> String {
        self.knowledge_ui.query.as_ref().map(|e| e.read(cx).text.trim().to_owned()).unwrap_or_default()
    }

    fn kb_run_search(&mut self, q: String, cx: &mut Context<Self>) {
        let Some(s) = self.kb_owner(self.knowledge_ui.query.as_ref().map(|q|q.entity_id())) else { return };
        self.knowledge_ui.pending[Lane::Search as usize] = Arc::new(());
        if q.trim().is_empty() {
            self.knowledge_ui.hits.clear();
            self.knowledge_ui.open=None;
            self.knowledge_ui.searched=None;
            return;
        }
        let kinds: Vec<Kind> = self.knowledge_ui.kinds.iter().copied().collect();
        let q2 = q.clone();
        let owner=s.clone();
        self.kb_background(&owner,Lane::Search,async move { s.kb_search(&q2, 20, if kinds.is_empty() { None } else { Some(&kinds) }) }, cx, move |app, hits: Vec<Hit>| {
            app.knowledge_ui.hits = hits;
            app.knowledge_ui.searched = Some(q);
            app.knowledge_ui.open = None;
        });
    }

    fn kb_save_settings(&mut self, f: impl FnOnce(&mut KnowledgeSettings), cx: &mut Context<Self>) {
        let Some(s) = self.kb_owner(self.knowledge_ui.query.as_ref().map(|q|q.entity_id())) else { return };
        let mut st = s.knowledge_settings();
        f(&mut st);
        if let Err(e) = s.save_knowledge_settings(&st) {
            self.backend.log(Level::Error, "knowledge", format!("{e:#}"));
        }
        self.refresh_knowledge(true, cx);
    }

    pub(super) fn knowledge_tab(&mut self, cx: &mut Context<Self>) -> impl IntoElement {
        let desk = self.nav.sections.clone();
        self.refresh_knowledge(false, cx);
        let (_, distilling, asking) = docs_jobs();
        let ui = &self.knowledge_ui;
        let origin=ui.query.as_ref().map(|q|q.entity_id());
        let st = ui.settings.clone();
        let mut out = div().flex().flex_col().gap_1().child(div().text_xs().text_color(rgb(MUTED)).child(
            "Search this project’s decisions, conventions, design notes, commits and code locally. Ask sends the question and matching context to the configured agent.",
        ));

        // search + ask
        let kinds = ui.kinds.clone();
        let mut filters = div().flex().flex_wrap().gap_1();
        for (ix, k) in Kind::ALL.into_iter().enumerate() {
            let on = kinds.contains(&k);
            filters = filters.child(button(("kb-kind", ix as u64), k.label(), if on { kind_color(k) } else { MUTED }).on_click(cx.listener(move |this, _, _, cx| {
                    if this.tab != super::Tab::Knowledge || this.kb_owner(origin).is_none(){return;}
                if !this.knowledge_ui.kinds.remove(&k) {
                    this.knowledge_ui.kinds.insert(k);
                }
                let q = this.kb_query_text(cx);
                this.kb_run_search(q, cx);
                cx.notify();
            })));
        }
        out = out.child(desk.heading("Search", "Search")).when_some(ui.query.clone(), |d, q| d.child(q)).child(
            div()
                .flex()
                .flex_wrap()
                .gap_1()
                .child(button("kb-search", "Search", ACCENT).on_click(cx.listener(move |this, _, _, cx| {
                    if this.tab != super::Tab::Knowledge || this.kb_owner(origin).is_none(){return;}
                    let q = this.kb_query_text(cx);
                    this.kb_run_search(q, cx);
                    cx.notify();
                })))
                .child(primary("kb-ask", if asking { "Asking…" } else { "Ask (agent, read-only)" }, if asking { MUTED } else { OK }).on_click(cx.listener(move |this, _, _, cx| {
                    if this.tab != super::Tab::Knowledge || this.kb_owner(origin).is_none(){return;}
                    let q = this.kb_query_text(cx);
                    if let (Some(s), false, false) = (this.kb_owner(origin), q.is_empty(), docs_jobs().2) {
                        this.kb_background(&s,Lane::Ask,s.clone().kb_ask(q), cx, |app, a: Answer| app.knowledge_ui.answer = Some(a));
                    }
                    cx.notify();
                })))
                .child(button("kb-reindex", "Refresh index", MUTED).on_click(cx.listener(move |this, _, _, cx| {
                    if this.tab != super::Tab::Knowledge || this.kb_owner(origin).is_none(){return;}
                    if let Some(s) = this.kb_owner(origin) {
                        match s.kb_refresh() {
                            Ok(st) => this.knowledge_ui.stats = Some(st),
                            Err(e) => this.backend.log(Level::Error, "knowledge", format!("{e:#}")),
                        }
                    }
                    this.refresh_knowledge(true, cx);
                    cx.notify();
                }))),
        );
        out = out.child(filters);
        if let Some(stx) = &ui.stats {
            out = out.child(div().text_xs().text_color(rgb(MUTED)).child(format!("index: {} item(s) from {} source(s) · {} re-read · {} ms", stx.docs, stx.sources, stx.sources_changed, stx.ms)));
        }

        if let Some(a) = ui.answer.clone() {
            out = out.child(desk.heading("Answer", format!("ANSWER — {}", a.question))).child(div().p_2().rounded_md().bg(rgb(PANEL2)).child(markdown(&a.answer)));
            if !a.citations.is_empty() {
                out = out.child(div().flex().flex_wrap().gap_1().children(a.citations.iter().map(|h| chip(format!("[{}] {}", h.key, h.title), kind_color(h.kind))).collect::<Vec<_>>()));
            }
            if !a.unknown_citations.is_empty() {
                out = out.child(div().text_xs().text_color(rgb(WARN)).child(format!("⚠ cited ids not in the retrieved items: {}", a.unknown_citations.join(", "))));
            }
            out = out.child(button("kb-ans-close", "Clear answer", MUTED).on_click(cx.listener(move |this, _, _, cx| {
                    if this.tab != super::Tab::Knowledge || this.kb_owner(origin).is_none(){return;}
                this.knowledge_ui.pending[Lane::Ask as usize]=Arc::new(());
                this.knowledge_ui.answer = None;
                cx.notify();
            })));
        }

        if let Some(q) = &ui.searched {
            out = out.child(desk.heading("Results", format!("RESULTS FOR “{q}” ({})", ui.hits.len())));
            if ui.hits.is_empty() {
                out = out.child(div().text_xs().text_color(rgb(MUTED)).child("No matches — try identifiers, file names or other words."));
            }
            for (ix, h) in ui.hits.iter().enumerate() {
                let key = h.key.clone();
                let open = ui.open.as_ref().is_some_and(|d| d.key == h.key);
                let mut card = div()
                    .id(("kb-hit", ix as u64))
                    .flex()
                    .flex_col()
                    .gap_1()
                    .p_1()
                    .rounded_sm()
                    .cursor_pointer()
                    .bg(rgb(if open { PANEL2 } else { PANEL }))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_1()
                            .child(chip(h.kind.label(), kind_color(h.kind)))
                            .child(div().text_xs().font_family(MONO).text_color(rgb(MUTED)).child(h.key.clone()))
                            .child(div().flex_1().min_w_0().truncate().text_xs().text_color(rgb(TEXT)).child(h.title.clone())),
                    )
                    .child(div().text_xs().text_color(rgb(MUTED)).child(h.snippet.clone()))
                    .on_click(cx.listener(move |this, _, _, cx| {
                    if this.tab != super::Tab::Knowledge || this.kb_owner(origin).is_none(){return;}
                        let doc = if this.knowledge_ui.open.as_ref().is_some_and(|d| d.key == key) { None } else { this.kb_owner(origin).and_then(|s| s.kb_get(&key)) };
                        this.knowledge_ui.open = doc;
                        cx.notify();
                    }));
                if let (true, Some(d)) = (open, ui.open.as_ref()) {
                    card = card.child(div().p_1().rounded_sm().bg(rgb(BG)).child(markdown(&d.body)));
                    if let (Some(p), Some(root)) = (d.path.clone(), self.kb_owner(origin).map(|s| s.paths.root.clone())) {
                        card = card.child(button(("kb-open", ix as u64), format!("Open {p}"), MUTED).on_click(cx.listener(move |this, _, _, cx| {
                    if this.tab != super::Tab::Knowledge || this.kb_owner(origin).is_none(){return;}
                            cx.open_with_system(&root.join(&p));
                        })));
                    }
                }
                out = out.child(card);
            }
        }

        // remember
        out = out.child(desk.heading("New entry", "New entry")).when_some(ui.remember.clone(), |d, r| d.child(r)).child(button("kb-remember", "Save as a decision record", ACCENT).on_click(cx.listener(move |this, _, _, cx| {
                    if this.tab != super::Tab::Knowledge || this.kb_owner(origin).is_none(){return;}
            if this.knowledge_ui.remember.as_ref().is_some_and(|e|e.read(cx).composition_pending()) {return;}
            let text = this.knowledge_ui.remember.as_ref().map(|e| e.read(cx).text.clone()).unwrap_or_default();
            if let Some(s) = this.kb_owner(origin) {
                match s.kb_remember(&text, "knowledge-tab") {
                    Ok(id) => {
                        this.backend.log(Level::Info, "knowledge", format!("remembered as {id}"));
                        if let Some(e) = this.knowledge_ui.remember.as_ref() {
                            e.update(cx, |t, cx| {t.take(); cx.notify();});
                        }
                    }
                    Err(e) => this.backend.log(Level::Error, "knowledge", format!("{e:#}")),
                }
            }
            this.refresh_knowledge(true, cx);
            cx.notify();
        })));

        // conventions
        out = out.child(desk.heading("Conventions", "CONVENTIONS (Docs/CONVENTIONS.md)")).child(
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap_1()
                .child(button("kb-distill", if distilling { "Distilling…" } else { "Distill from recent merges" }, if distilling { MUTED } else { ACCENT }).on_click(cx.listener(move |this, _, _, cx| {
                    if this.tab != super::Tab::Knowledge || this.kb_owner(origin).is_none(){return;}
                    if let (Some(s), false) = (this.kb_owner(origin), docs_jobs().1) {
                        this.kb_background(&s,Lane::Distill,s.clone().kb_distill_conventions(), cx, |app, id: Option<i64>| {
                            if id.is_none() {
                                app.backend.log(Level::Info, "knowledge", "conventions are up to date");
                            }
                            app.knowledge_ui.loaded_ms = 0;
                        });
                    }
                    cx.notify();
                })))
                .child(div().text_xs().text_color(rgb(MUTED)).child(if st.distill_every_merges == 0 { "automatic proposals off".to_string() } else { format!("proposed automatically every {} merge(s)", st.distill_every_merges) })),
        );
        for (ix, p) in ui.proposals.iter().enumerate() {
            let (a, r, t) = (p.id, p.id, p.id);
            let open = ui.diff_open == Some(p.id);
            let diff = line_diff(&p.old, &p.new);
            let (adds, dels) = (diff.iter().filter(|l| l.tag == '+').count(), diff.iter().filter(|l| l.tag == '-').count());
            let mut card = div()
                .flex()
                .flex_col()
                .gap_1()
                .p_2()
                .rounded_md()
                .bg(rgb(PANEL2))
                .child(div().flex().items_center().gap_2().child(chip(format!("proposal #{}", p.id), ACCENT)).child(div().text_xs().text_color(rgb(MUTED)).child(format!("+{adds} −{dels} · {}", crate::widgets::ts_label(p.created_ms)))))
                .when(!p.summary.is_empty(), |d| d.child(div().text_xs().text_color(rgb(TEXT)).child(p.summary.clone())))
                .child(
                    div()
                        .flex()
                        .gap_1()
                        .child(button(("kb-pdiff", ix as u64), if open { "Hide diff" } else { "Show diff" }, MUTED).on_click(cx.listener(move |this, _, _, cx| {
                    if this.tab != super::Tab::Knowledge || this.kb_owner(origin).is_none(){return;}
                            this.knowledge_ui.diff_open = if this.knowledge_ui.diff_open == Some(t) { None } else { Some(t) };
                            cx.notify();
                        })))
                        .child(button(("kb-pacc", ix as u64), "Accept", OK).on_click(cx.listener(move |this, _, _, cx| {
                    if this.tab != super::Tab::Knowledge || this.kb_owner(origin).is_none(){return;}
                            if let Some(s) = this.kb_owner(origin) {
                                match s.kb_decide_proposal(a, true) {
                                    Ok(()) => this.backend.log(Level::Info, "knowledge", "updated Docs/CONVENTIONS.md"),
                                    Err(e) => this.backend.log(Level::Error, "knowledge", format!("{e:#}")),
                                }
                            }
                            this.refresh_knowledge(true, cx);
                            cx.notify();
                        })))
                        .child(button(("kb-prej", ix as u64), "Reject", ERR).on_click(cx.listener(move |this, _, _, cx| {
                    if this.tab != super::Tab::Knowledge || this.kb_owner(origin).is_none(){return;}
                            if let Some(s) = this.kb_owner(origin) {
                                if let Err(e) = s.kb_decide_proposal(r, false) {
                                    this.backend.log(Level::Error, "knowledge", format!("{e:#}"));
                                }
                            }
                            this.refresh_knowledge(true, cx);
                            cx.notify();
                        }))),
                );
            if open {
                let mut lines = div().flex().flex_col().p_1().rounded_sm().bg(rgb(BG)).text_xs().font_family(MONO);
                for l in diff.iter().take(600) {
                    lines = lines.child(div().text_color(rgb(match l.tag {
                        '+' => OK,
                        '-' => ERR,
                        _ => MUTED,
                    })).child(format!("{} {}", l.tag, l.text)));
                }
                card = card.child(lines);
            }
            out = out.child(card);
        }

        // decision log
        out = out.child(desk.heading("Decisions", format!("RECENT DECISIONS ({})", ui.recent.len())));
        if ui.recent.is_empty() {
            out = out.child(div().text_xs().text_color(rgb(MUTED)).child("None yet — approving a blueprint records its decision, alternatives and risks."));
        }
        for (ix, d) in ui.recent.iter().enumerate() {
            let doc = d.clone();
            out = out.child(
                div()
                    .id(("kb-dec", ix as u64))
                    .flex()
                    .items_center()
                    .gap_1()
                    .cursor_pointer()
                    .child(div().text_xs().font_family(MONO).text_color(rgb(ACCENT)).child(d.key.clone()))
                    .child(div().flex_1().min_w_0().truncate().text_xs().text_color(rgb(TEXT)).child(d.title.clone()))
                    .on_click(cx.listener(move |this, _, _, cx| {
                    if this.tab != super::Tab::Knowledge || this.kb_owner(origin).is_none(){return;}
                        this.knowledge_ui.pending[Lane::Search as usize]=Arc::new(());
                        this.knowledge_ui.searched = Some(doc.key.clone());
                        this.knowledge_ui.hits = vec![Hit { key: doc.key.clone(), kind: doc.kind, title: doc.title.clone(), snippet: String::new(), path: doc.path.clone(), line: doc.line, score: 0.0 }];
                        this.knowledge_ui.open = Some(doc.clone());
                        cx.notify();
                    })),
            );
        }

        // settings
        let toggle = |id: &'static str, label: &str, on: bool| button(id, format!("{}{label}", if on { "● " } else { "○ " }), if on { ACCENT } else { MUTED });
        out.child(desk.heading("Settings", "SETTINGS (.gamedev-agent/project.toml [knowledge])")).child(
            div()
                .flex()
                .flex_col()
                .gap_1()
                .child(toggle("kb-s-inj", &format!("Inject the top {} decisions/conventions into agent instructions (≤ {} chars)", st.inject_k, st.inject_max_chars), st.enabled).on_click(cx.listener(move |this, _, _, cx| {
                    if this.tab != super::Tab::Knowledge || this.kb_owner(origin).is_none(){return;}
                    this.kb_save_settings(|s| s.enabled = !s.enabled, cx);
                    cx.notify();
                })))
                .child(toggle("kb-s-cap", "Record decisions automatically (approvals, rejections, merges)", st.capture_decisions).on_click(cx.listener(move |this, _, _, cx| {
                    if this.tab != super::Tab::Knowledge || this.kb_owner(origin).is_none(){return;}
                    this.kb_save_settings(|s| s.capture_decisions = !s.capture_decisions, cx);
                    cx.notify();
                })))
                .child(toggle("kb-s-com", "Commit studio-written docs right away (only those files)", st.commit_docs).on_click(cx.listener(move |this, _, _, cx| {
                    if this.tab != super::Tab::Knowledge || this.kb_owner(origin).is_none(){return;}
                    this.kb_save_settings(|s| s.commit_docs = !s.commit_docs, cx);
                    cx.notify();
                })))
                .child(toggle("kb-s-code", "Index C# comments under Assets/", st.index_code_comments).on_click(cx.listener(move |this, _, _, cx| {
                    if this.tab != super::Tab::Knowledge || this.kb_owner(origin).is_none(){return;}
                    this.kb_save_settings(|s| s.index_code_comments = !s.index_code_comments, cx);
                    cx.notify();
                })))
                .child(toggle("kb-s-dist", &format!("Propose a conventions update every {} merge(s)", if st.distill_every_merges == 0 { 5 } else { st.distill_every_merges }), st.distill_every_merges > 0).on_click(cx.listener(move |this, _, _, cx| {
                    if this.tab != super::Tab::Knowledge || this.kb_owner(origin).is_none(){return;}
                    this.kb_save_settings(|s| s.distill_every_merges = if s.distill_every_merges > 0 { 0 } else { 5 }, cx);
                    cx.notify();
                }))),
        )
    }
}
