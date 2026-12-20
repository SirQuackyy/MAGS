//! Agent run timeline on the feature / Quick Edit card: every thread of the idea, its turns
//! and items (prompts, messages, reasoning summaries, commands, file changes with patches, MCP
//! tool calls with private inputs and read-only results, approvals, token usage, errors) with timestamps and
//! durations; a scrub bar, per-kind filters, "Open turn diff" (visual diff review of one turn's
//! snapshot) and "Fork from here".

use super::StudioApp;
use crate::widgets::{button, chip, fmt_tokens, primary, section, theme::*, ts_label, TextInput};
use gpui::{div, prelude::*, px, rgb, Context, Div, Entity, SharedString};
use std::sync::Arc;
use std::time::{Duration, Instant};
use studio_core::events::Level;
use studio_core::timeline::{EventKind, ThreadInfo, TimelineEvent};

/// Rows rendered around the selection (the scrub bar reaches the rest).
const WINDOW: usize = 60;
/// Buckets in the scrub bar.
const BUCKETS: usize = 120;

mod bookmark;
mod saved_result;
mod visibility;
pub(super) use bookmark::Bookmark;
use bookmark::ForkDrafts;

pub struct TimelineUi {
    view: visibility::Visibility,
    idea: String,
    thread: Option<String>,
    threads: Vec<ThreadInfo>,
    events: Arc<Vec<TimelineEvent>>,
    loaded: Option<Instant>,
    recorded_by: std::sync::Weak<studio_core::engine::Studio>,
    saved_result: Option<saved_result::Recorded>,
    fork_input: Entity<TextInput>,
    fork_turn: Option<String>,
    drafts: ForkDrafts,
    requested_task: Option<(String, String)>,
    task_anchor: Option<gpui::ScrollAnchor>,
    result_anchor: Option<gpui::ScrollAnchor>,
}

impl TimelineUi {
    pub fn new(cx: &mut Context<StudioApp>) -> Self {
        Self {
            view: Default::default(),
            idea: String::new(),
            thread: None,
            threads: vec![],
            events: Arc::new(vec![]),
            loaded: None,
            recorded_by: std::sync::Weak::new(),
            saved_result: None,
            fork_input: cx.new(|cx| TextInput::new(cx, "What should the fork do differently from here?", true)),
            fork_turn: None,
            drafts: Default::default(),
            requested_task: None,
            task_anchor: None,
            result_anchor: None,
        }
    }

    #[cfg(debug_assertions)]
    pub(super) fn at_workflow_task(&self, idea: &str, task: &str, thread: &str) -> bool {
        self.view.open && self.idea == idea && self.thread.as_deref() == Some(thread)
            && self.requested_task.as_ref().is_some_and(|(t,id)| t==task && id==thread)
            && bookmark::task_thread(&self.threads, idea, task, thread, Some(thread)).is_some()
            && self.fork_turn.is_none()
    }

    #[cfg(debug_assertions)]
    fn recorded_fixture_item(item: Option<&str>) -> bool {
        matches!(
            item,
            Some(
                "console-fixture"
                    | "shader-check-fixture"
                    | "vfx-capture-fixture"
                    | "cutscene-capture-fixture"
                    | "texture-upscale-fixture"
                    | "shader-preview-fixture"
                    | "terrain-preview-fixture"
                    | "motion-contact-fixture"
                    | "golden-compare-fixture"
                    | "accessibility-preview-fixture"
                    | "level-sketch-preview-fixture"
                    | "ui-resolution-matrix-fixture"
                    | "ui-screen-preview-fixture"
            )
        )
    }

    #[cfg(debug_assertions)]
    pub(in crate::app) fn select_recorded_fixture(&mut self) -> Option<i64> {
        let id = self.events.iter().find(|event| {
            event.kind == EventKind::ToolCall && Self::recorded_fixture_item(event.item_id.as_deref())
        })?.id;
        self.view.select(Some(id));
        Some(id)
    }

    #[cfg(debug_assertions)]
    pub(in crate::app) fn shows_recorded_fixture(&self, id: i64) -> bool {
        self.view.shows(id, EventKind::ToolCall)
            && self.events.iter().any(|event| event.id == id && Self::recorded_fixture_item(event.item_id.as_deref()))
    }

    fn close_fork(&mut self, cx: &mut Context<StudioApp>) {
        if let (Some(thread), Some(turn)) = (&self.thread, self.fork_turn.take()) {
            let text = self.fork_input.update(cx, |t, _| t.take());
            self.drafts.remember(&self.idea, thread, turn, text);
        }
        self.view.retire();
    }

    pub(super) fn park(&mut self, cx: &mut Context<StudioApp>) -> Bookmark {
        self.close_fork(cx);
        let old = std::mem::replace(self, Self::new(cx));
        Bookmark {
            open: old.view.open,
            idea: old.idea,
            thread: old.thread,
            sel: old.view.selected,
            drafts: old.drafts,
        }
    }

    pub(super) fn resume(&mut self, saved: Bookmark) {
        self.view.disclose(saved.open);
        self.idea = saved.idea;
        self.thread = saved.thread;
        self.view.select(saved.sel);
        self.drafts = saved.drafts;
        self.loaded = None;
    }
}

fn kind_color(k: EventKind) -> u32 {
    match k {
        EventKind::Turn => ACCENT,
        EventKind::UserMessage => TEXT,
        EventKind::AgentMessage => OK,
        EventKind::Reasoning => MUTED,
        EventKind::Command => WARN,
        EventKind::FileChange => 0xcba6f7,
        EventKind::ToolCall => 0x89dceb,
        EventKind::Approval => WARN,
        EventKind::Usage => MUTED,
        EventKind::Error => ERR,
        EventKind::Other => MUTED,
    }
}

/// Which kind colours a scrub bucket (errors and file changes stand out).
fn rank(k: EventKind) -> u8 {
    match k {
        EventKind::Error => 9,
        EventKind::FileChange => 8,
        EventKind::Approval => 7,
        EventKind::Command => 6,
        EventKind::ToolCall => 5,
        EventKind::UserMessage => 4,
        EventKind::AgentMessage => 3,
        EventKind::Turn => 2,
        _ => 1,
    }
}

fn dur(ms: i64) -> String {
    if ms >= 60_000 {
        format!("{}m{:02}s", ms / 60_000, (ms / 1000) % 60)
    } else if ms >= 1000 {
        format!("{:.1}s", ms as f64 / 1000.0)
    } else {
        format!("{ms}ms")
    }
}

/// Patch / output body with diff colouring.
fn body_view(e: &TimelineEvent) -> gpui::Div {
    let patch = e.kind == EventKind::FileChange;
    let lines: Vec<&str> = e.body.lines().take(600).collect();
    let more = e.body.lines().count().saturating_sub(lines.len());
    div()
        .flex()
        .flex_col()
        .p_1()
        .rounded_md()
        .bg(rgb(BG))
        .font_family(MONO)
        .text_xs()
        .children(lines.into_iter().map(move |l| {
            let c = if !patch {
                TEXT
            } else if l.starts_with("+++") || l.starts_with("---") || l.starts_with("===") || l.starts_with("diff --git") {
                ACCENT
            } else if l.starts_with('+') {
                OK
            } else if l.starts_with('-') {
                ERR
            } else if l.starts_with("@@") {
                0x89dceb
            } else {
                MUTED
            };
            div().text_color(rgb(c)).child(if l.is_empty() { " ".to_owned() } else { l.to_owned() })
        }))
        .when(more > 0, |d| d.child(div().text_color(rgb(MUTED)).child(format!("… {more} more line(s)"))))
}

impl StudioApp {
    pub(super) fn open_workflow_thread(
        &mut self, studio: &Arc<studio_core::engine::Studio>, idea: &str, task: &str,
        thread: &str, w: &mut gpui::Window, cx: &mut Context<Self>,
    ) {
        if self.model.selected_idea.as_deref() != Some(idea)
            || !self.workspace_ui.owns_draft(studio)
            || !self.backend.studio().is_some_and(|s| Arc::ptr_eq(&s, studio)) {
            return;
        }
        let ui = &mut self.timeline_ui;
        ui.close_fork(cx);
        ui.view.disclose(true);
        ui.idea = idea.to_owned();
        ui.view.select(None);
        ui.requested_task = Some((task.to_owned(), thread.to_owned()));
        ui.loaded = None;
        if let Some(anchor) = &ui.task_anchor {
            anchor.scroll_to(w, cx);
        }
        self.timeline_reload(idea, true, cx);
    }

    // Every interaction also needs the original active workspace, page and
    // confirmation ticket. A project root can recur with a different Studio.
    fn timeline_click<F>(
        &self,
        cx: &Context<Self>,
        apply: F,
    ) -> impl Fn(&gpui::ClickEvent, &mut gpui::Window, &mut gpui::App) + 'static + use<F>
    where
        F: Fn(&mut Self, Arc<studio_core::engine::Studio>, &mut Context<Self>) + 'static,
    {
        let ticket = self.timeline_ui.view.ticket();
        let idea = self.model.selected_idea.clone();
        self.workflow_click(cx, move |app, owner, cx| {
            if app.tab == super::Tab::Blueprint && app.model.selected_idea == idea
                && app.timeline_ui.view.current(&ticket) {
                apply(app, owner, cx);
            }
        })
    }

    fn timeline_reload(&mut self, idea: &str, force: bool, cx: &mut Context<Self>) {
        let Some(s) = self.backend.studio().filter(|s| self.workspace_ui.owns_draft(s)) else { return };
        let t = &mut self.timeline_ui;
        let same_owner = t.recorded_by.ptr_eq(&Arc::downgrade(&s));
        let stale = !same_owner || t.loaded.is_none_or(|l| l.elapsed() > Duration::from_millis(1500));
        if t.idea != idea {
            t.close_fork(cx);
            t.idea = idea.to_owned();
            t.requested_task = None;
            t.thread = None;
            t.view.select(None);
            t.fork_turn = None;
        } else if !stale && !force {
            return;
        }
        t.threads = s.timeline_threads(idea).unwrap_or_default();
        let next = if let Some((task, thread)) = &t.requested_task {
            let current = s.db.tasks(idea).ok().and_then(|rows| rows.into_iter()
                .find(|(node, _, _)| &node.id == task).and_then(|(_, id, _)| id));
            bookmark::task_thread(&t.threads, idea, task, thread, current.as_deref())
        } else {
            bookmark::thread_for(&t.threads, t.thread.as_deref())
        };
        if next != t.thread {
            t.close_fork(cx);
            t.view.select(None);
            t.thread = next;
        }
        let next = t.thread.as_deref().map(|th| s.timeline_events(th).unwrap_or_default()).unwrap_or_default();
        if !same_owner || t.view.selected.is_some_and(|id| {
            t.events.iter().find(|event| event.id == id) != next.iter().find(|event| event.id == id)
        }) {
            t.view.retire();
        }
        if let Some(report) = &t.saved_result {
            if !same_owner || !report.retained(&t.events, &next) {
                t.saved_result = None;
            }
        }
        t.recorded_by = Arc::downgrade(&s);
        t.events = Arc::new(next);
        t.loaded = Some(Instant::now());
    }

    /// The TIMELINE section of a feature / Quick Edit card.
    pub(super) fn timeline_section(&mut self, idea: &str, cx: &mut Context<Self>) -> gpui::Div {
        self.timeline_ui.result_anchor = None;
        let open = self.timeline_ui.view.open && self.timeline_ui.idea == idea;
        if open {
            self.timeline_reload(idea, false, cx);
        }
        let anchor = gpui::ScrollAnchor::for_handle(self.nav.sections.scroll.clone());
        self.timeline_ui.task_anchor = Some(anchor.clone());
        let head = div().id("workflow-timeline-anchor").anchor_scroll(Some(anchor))
            .flex()
            .items_center()
            .gap_2()
            .child(section("TIMELINE"))
            .child(button("tl-toggle", if open { "▾ Hide" } else { "▸ Show agent run timeline" }, ACCENT).on_click({
                let i = idea.to_owned();
                self.timeline_click(cx, move |this, _, cx| {
                    let now = !(this.timeline_ui.view.open && this.timeline_ui.idea == i);
                    this.timeline_ui.view.disclose(now);
                    this.timeline_ui.requested_task = None;
                    if now {
                        this.timeline_reload(&i, true, cx);
                    }
                    cx.notify();
                })
            }));
        if !open {
            return div().flex().flex_col().child(head);
        }
        let t = &self.timeline_ui;
        if !self.backend.studio().is_some_and(|s| {
            t.recorded_by.ptr_eq(&Arc::downgrade(&s)) && self.workspace_ui.owns_draft(&s)
                && self.backend.engines.active().is_some_and(|active| Arc::ptr_eq(&active, &s))
        }) {
            return div().flex().flex_col().child(head).child("This project's history is unavailable.");
        }
        if t.requested_task.is_some() && t.thread.is_none() {
            return div().flex().flex_col().child(head).child(div().text_xs().text_color(rgb(WARN))
                .child("The selected task’s thread changed or is unavailable. Reopen it from the task list."));
        }
        if t.threads.is_empty() {
            return div().flex().flex_col().child(head).child(div().text_xs().text_color(rgb(MUTED)).child("No agent threads yet for this idea."));
        }
        let events = t.events.clone();
        let current = t.thread.clone();
        let threads = t.threads.clone();
        let hidden = t.view.hidden.clone();
        let filtered: Vec<usize> = events.iter().enumerate().filter(|(_, e)| !hidden.contains(&e.kind)).map(|(i, _)| i).collect();
        let sel_pos = t.view.selected.and_then(|id| filtered.iter().position(|&i| events[i].id == id));

        // threads
        let thread_row = div().flex().flex_wrap().gap_1().children(threads.iter().map(|th| {
            let on = current.as_deref() == Some(th.thread_id.as_str());
            let id = th.thread_id.clone();
            let label = format!(
                "{} {} · {}{}{}",
                th.role.badge(),
                th.task.clone().unwrap_or_else(|| "—".into()),
                ts_label(th.started_ms),
                if th.retired { " · handed off" } else { "" },
                if th.handoff_from.is_some() && !th.retired { " · continued" } else { "" }
            );
            button(SharedString::from(format!("tl-th-{id}")), label, if on { th.role.color() } else { MUTED }).on_click(self.timeline_click(cx, move |this, _, cx| {
                if !this.timeline_ui.threads.iter().any(|thread|thread.thread_id==id) {return;}
                this.timeline_ui.close_fork(cx);
                this.timeline_ui.requested_task = None;
                this.timeline_ui.thread = Some(id.clone());
                this.timeline_ui.view.select(None);
                this.timeline_ui.fork_turn = None;
                let i = this.timeline_ui.idea.clone();
                this.timeline_reload(&i, true, cx);
                cx.notify();
            }))
        }));

        // filters
        let mut counts = std::collections::BTreeMap::new();
        for e in events.iter() {
            *counts.entry(e.kind).or_insert(0usize) += 1;
        }
        let filters = div().flex().flex_wrap().gap_1().children(counts.into_iter().map(|(k, n)| {
            let on = !hidden.contains(&k);
            button(SharedString::from(format!("tl-f-{}", k.as_str())), format!("{} {} {n}", k.icon(), k.label()), if on { kind_color(k) } else { BORDER }).on_click(self.timeline_click(cx, move |this, _, cx| {
                this.timeline_ui.view.toggle(k);
                cx.notify();
            }))
        }));

        // scrub bar
        let n = filtered.len();
        let buckets = n.min(BUCKETS);
        let scrub = div().flex().h(px(16.)).w_full().gap(px(1.)).children((0..buckets).map(|b| {
            let (lo, hi) = (b * n / buckets, ((b + 1) * n / buckets).max(b * n / buckets + 1));
            let slice = &filtered[lo..hi.min(n)];
            let top = slice.iter().map(|&i| events[i].kind).max_by_key(|k| rank(*k)).unwrap_or(EventKind::Other);
            let has_sel = sel_pos.is_some_and(|p| p >= lo && p < hi);
            let first = events[filtered[lo]].id;
            div()
                .id(SharedString::from(format!("tl-b-{b}")))
                .flex_1()
                .h_full()
                .rounded_sm()
                .bg(rgb(kind_color(top)))
                .when(has_sel, |d| d.border_2().border_color(rgb(TEXT)))
                .cursor_pointer()
                .on_click(self.timeline_click(cx, move |this, _, cx| {
                    this.timeline_ui.view.select(Some(first));
                    cx.notify();
                }))
        }));
        let step = |id: &'static str, label: &'static str, delta: isize, cx: &mut Context<Self>| {
            let ids: Vec<i64> = filtered.iter().map(|&i| events[i].id).collect();
            button(id, label, MUTED).on_click(self.timeline_click(cx, move |this, _, cx| {
                if ids.is_empty() {
                    return;
                }
                let pos = this.timeline_ui.view.selected.and_then(|s| ids.iter().position(|&x| x == s)).map(|p| p as isize).unwrap_or(ids.len() as isize);
                let next = if delta == isize::MAX { ids.len() as isize - 1 } else { (pos + delta).clamp(0, ids.len() as isize - 1) };
                this.timeline_ui.view.select(Some(ids[next as usize]));
                cx.notify();
            }))
        };
        let nav = div()
            .flex()
            .items_center()
            .gap_1()
            .child(step("tl-prev", "◀ Prev", -1, cx))
            .child(step("tl-next", "Next ▶", 1, cx))
            .child(step("tl-last", "Latest ⇥", isize::MAX, cx))
            .child(button("tl-reload", "⟳", MUTED).on_click(self.timeline_click(cx, |this, _, cx| {
                let i = this.timeline_ui.idea.clone();
                this.timeline_reload(&i, true, cx);
                cx.notify();
            })))
            .child(div().text_xs().text_color(rgb(MUTED)).child(format!("{} of {} events shown", n, events.len())));

        // list window around the selection (or the newest rows)
        let center = sel_pos.unwrap_or(n.saturating_sub(1));
        let start = center.saturating_sub(WINDOW / 2).min(n.saturating_sub(WINDOW));
        let window: Vec<usize> = filtered.iter().skip(start).take(WINDOW).copied().collect();
        let t0 = events.first().map(|e| e.ts_ms).unwrap_or(0);
        let list = div().flex().flex_col().children(window.into_iter().map(|i| {
            let e = &events[i];
            let on = Some(e.id) == self.timeline_ui.view.selected;
            let id = e.id;
            div()
                .id(SharedString::from(format!("tl-e-{id}")))
                .flex()
                .gap_2()
                .px_1()
                .rounded_sm()
                .when(on, |d| d.bg(rgb(PANEL2)))
                .cursor_pointer()
                .on_click(self.timeline_click(cx, move |this, _, cx| {
                    this.timeline_ui.view.select(Some(id));
                    cx.notify();
                }))
                .text_xs()
                .child(div().w(px(56.)).flex_none().text_color(rgb(MUTED)).child(format!("+{}", dur((e.ts_ms - t0).max(0)))))
                .child(div().w(px(14.)).flex_none().text_color(rgb(kind_color(e.kind))).child(e.kind.icon()))
                .child(div().flex_1().min_w_0().truncate().text_color(rgb(if e.kind == EventKind::Error { ERR } else { TEXT })).child(e.title.clone()))
                .when_some(e.duration_ms, |d, ms| d.child(div().flex_none().text_color(rgb(MUTED)).child(dur(ms))))
                .when_some(e.status.clone().filter(|s| s != "completed" && s != "inProgress"), |d, st| d.child(div().flex_none().text_color(rgb(WARN)).child(st)))
        }));

        let detail = sel_pos.map(|pos| &events[filtered[pos]])
            .map(|e| self.timeline_detail(e, &threads, &events, cx));

        div()
            .flex()
            .flex_col()
            .gap_1()
            .child(head)
            .child(thread_row)
            .child(filters)
            .child(scrub)
            .child(nav)
            .child(div().p_1().rounded_md().bg(rgb(BG)).child(list))
            .children(detail)
    }

    fn timeline_detail(&mut self, e: &TimelineEvent, threads: &[ThreadInfo], events: &[TimelineEvent], cx: &mut Context<Self>) -> gpui::Div {
        let th = threads.iter().find(|t| t.thread_id == e.thread_id).cloned();
        let result = (e.kind == EventKind::ToolCall).then(|| self.saved_tool_result(e, th.as_ref(), cx));
        let turn_no = e.turn_id.as_deref().and_then(|t| studio_core::timeline::turn_number(events, t));
        let turn_done = e.turn_id.as_deref().is_some_and(|t| events.iter().any(|x| x.turn_id.as_deref() == Some(t) && x.is_turn_end()));
        let can_fork = turn_done && th.as_ref().is_some_and(|t| t.role.needs_worktree());
        let diff_range = match (self.backend.studio(), &e.turn_id) {
            (Some(s), Some(t)) if turn_done => s.turn_diff_range(&e.thread_id, t).ok().flatten(),
            _ => None,
        };
        let forking = self.timeline_ui.fork_turn.is_some() && self.timeline_ui.fork_turn == e.turn_id;
        let meta = format!(
            "{} · {}{}{}{}",
            ts_label(e.ts_ms),
            e.kind.label(),
            turn_no.map(|n| format!(" · turn {n}")).unwrap_or_default(),
            e.duration_ms.map(|d| format!(" · {}", dur(d))).unwrap_or_default(),
            e.tokens.map(|t| format!(" · {} tokens", fmt_tokens(t))).unwrap_or_default(),
        );
        let (thread, turn) = (e.thread_id.clone(), e.turn_id.clone());
        let reviewed = self.timeline_ui.view.ticket();
        let arm = reviewed.clone();
        let diff = reviewed.clone();
        let selected = e.id;
        let idea = self.timeline_ui.idea.clone();
        div()
            .flex()
            .flex_col()
            .gap_1()
            .p_1()
            .rounded_md()
            .border_1()
            .border_color(rgb(kind_color(e.kind)))
            .child(div().flex().items_center().gap_1().child(chip(e.kind.icon(), kind_color(e.kind))).child(div().text_sm().text_color(rgb(TEXT)).child(e.title.clone())))
            .child(div().text_xs().text_color(rgb(MUTED)).child(meta))
            .when_some(e.status.clone(), |d, s| d.child(div().text_xs().text_color(rgb(MUTED)).child(format!("status: {s}"))))
            .children(result.map(|report| {
                let anchor = gpui::ScrollAnchor::for_handle(self.nav.sections.scroll.clone());
                self.timeline_ui.result_anchor = Some(anchor.clone());
                div().id("timeline-result-detail").anchor_scroll(Some(anchor)).child(report)
            }))
            .when(e.kind != EventKind::ToolCall && !e.body.is_empty(), |d| d.child(body_view(e)))
            .when(e.truncated, |d| {
                d.child(div().text_xs().text_color(rgb(WARN)).child(if e.body.is_empty() {
                    "Output not stored — this thread's timeline reached its size cap."
                } else {
                    "Long output: only the beginning and the end are stored."
                }))
            })
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap_1()
                    .when_some(diff_range, |d, (base, head)| {
                        let title = format!("turn {}", turn_no.unwrap_or(0));
                        let key = format!("turn:{}", turn.clone().unwrap_or_default());
                        d.child(button("tl-diff", "🔍 Open turn diff", ACCENT).on_click(self.timeline_click(cx, move |this, _, cx| {
                            if !this.timeline_ui.view.current(&diff) || this.timeline_ui.view.selected!=Some(selected)
                                || !this.backend.studio().is_some_and(|s|this.workspace_ui.owns_draft(&s)) {return;}
                            this.open_range_review(key.clone(), title.clone(), base.clone(), head.clone(), cx);
                        })))
                    })
                    .when(can_fork && !forking, |d| {
                        let t = turn.clone();
                        let th = thread.clone();
                        d.child(button("tl-fork", "⑂ Fork from here", WARN).on_click(self.timeline_click(cx, move |this, _, cx| {
                            let Some(turn)=t.as_ref() else {return};
                            let ui=&mut this.timeline_ui;
                            if !ui.view.current(&arm) || ui.thread.as_ref()!=Some(&th)
                                || ui.view.selected!=Some(selected) || !this.backend.studio().is_some_and(|s|this.workspace_ui.owns_draft(&s)) {return;}
                            ui.close_fork(cx);
                            let text=ui.drafts.take(&ui.idea,&th,turn);
                            ui.fork_input.update(cx,|f,_|f.text=text);
                            ui.fork_turn=t.clone();
                            cx.notify();
                        })))
                    }),
            )
            .when(forking, |d| {
                d.child(div().text_xs().text_color(rgb(MUTED)).child(format!(
                    "Starts a new Quick Edit: a new worktree with the files as they were after turn {}, and a fork of this conversation through that turn. The original stays untouched; nothing is merged automatically.",
                    turn_no.unwrap_or(0)
                )))
                .child(self.timeline_ui.fork_input.clone())
                .child(
                    div()
                        .flex()
                        .gap_1()
                        .child(primary("tl-fork-go", "⑂ Start fork", OK).on_click(self.timeline_click(cx, move |this, s, cx| {
                            let Some(turn) = turn.clone() else { return };
                            let ui=&this.timeline_ui;
                            if !this.workspace_ui.owns_draft(&s) || !ui.view.current(&reviewed)
                                || ui.idea!=idea || ui.thread.as_ref()!=Some(&thread) || ui.view.selected!=Some(selected)
                                || ui.fork_turn.as_ref()!=Some(&turn) || ui.fork_input.read(cx).composition_pending() {return;}
                            let text = this.timeline_ui.fork_input.update(cx, |t, _| t.take());
                            if text.trim().is_empty() {
                                this.backend.log(Level::Warn, "timeline", "say what the fork should do differently");
                                return;
                            }
                            this.timeline_ui.fork_turn = None;
                            this.timeline_ui.view.retire();
                            let thread = thread.clone();
                            this.backend.spawn("fork", async move { s.fork_from_turn(thread, turn, text).await.map(|_| ()) });
                            cx.notify();
                        })))
                        .child(button("tl-fork-cancel", "Cancel", MUTED).on_click(self.timeline_click(cx, |this, _, cx| {
                            this.timeline_ui.close_fork(cx);
                            cx.notify();
                        }))),
                )
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn durations_and_ranks() {
        assert_eq!(dur(850), "850ms");
        assert_eq!(dur(4_200), "4.2s");
        assert_eq!(dur(125_000), "2m05s");
        assert!(rank(EventKind::Error) > rank(EventKind::FileChange) && rank(EventKind::FileChange) > rank(EventKind::Usage));
    }
}
