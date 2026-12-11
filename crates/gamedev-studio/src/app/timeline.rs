//! Agent run timeline on the feature / Quick Edit card: every thread of the idea, its turns
//! and items (prompts, messages, reasoning summaries, commands, file changes with patches, MCP
//! tool calls with args/results, approvals, token usage, errors) with timestamps and
//! durations; a scrub bar, per-kind filters, "Open turn diff" (visual diff review of one turn's
//! snapshot) and "Fork from here".

use super::StudioApp;
use crate::widgets::{button, chip, fmt_tokens, primary, section, theme::*, ts_label, TextInput};
use gpui::{div, prelude::*, px, rgb, Context, Entity, SharedString};
use std::collections::HashSet;
use std::sync::Arc;
use std::time::{Duration, Instant};
use studio_core::events::Level;
use studio_core::timeline::{EventKind, ThreadInfo, TimelineEvent};

/// Rows rendered around the selection (the scrub bar reaches the rest).
const WINDOW: usize = 60;
/// Buckets in the scrub bar.
const BUCKETS: usize = 120;

pub struct TimelineUi {
    pub open: bool,
    idea: String,
    thread: Option<String>,
    threads: Vec<ThreadInfo>,
    events: Arc<Vec<TimelineEvent>>,
    loaded: Option<Instant>,
    hidden: HashSet<EventKind>,
    /// Selected event id.
    sel: Option<i64>,
    fork_input: Entity<TextInput>,
    fork_turn: Option<String>,
}

impl TimelineUi {
    pub fn new(cx: &mut Context<StudioApp>) -> Self {
        let mut hidden = HashSet::new();
        hidden.insert(EventKind::Usage);
        Self {
            open: false,
            idea: String::new(),
            thread: None,
            threads: vec![],
            events: Arc::new(vec![]),
            loaded: None,
            hidden,
            sel: None,
            fork_input: cx.new(|cx| TextInput::new(cx, "What should the fork do differently from here?", true)),
            fork_turn: None,
        }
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
    fn timeline_reload(&mut self, idea: &str, force: bool) {
        let Some(s) = self.backend.studio() else { return };
        let t = &mut self.timeline_ui;
        let stale = t.loaded.is_none_or(|l| l.elapsed() > Duration::from_millis(1500));
        if t.idea != idea {
            t.idea = idea.to_owned();
            t.thread = None;
            t.sel = None;
            t.fork_turn = None;
        } else if !stale && !force {
            return;
        }
        t.threads = s.timeline_threads(idea).unwrap_or_default();
        if t.thread.as_ref().is_none_or(|th| !t.threads.iter().any(|x| &x.thread_id == th)) {
            // newest live thread first
            t.thread = t.threads.iter().rev().find(|x| !x.retired).or(t.threads.last()).map(|x| x.thread_id.clone());
        }
        t.events = Arc::new(t.thread.as_deref().map(|th| s.timeline_events(th).unwrap_or_default()).unwrap_or_default());
        t.loaded = Some(Instant::now());
    }

    /// The TIMELINE section of a feature / Quick Edit card.
    pub(super) fn timeline_section(&mut self, idea: &str, cx: &mut Context<Self>) -> gpui::Div {
        let open = self.timeline_ui.open && self.timeline_ui.idea == idea;
        let head = div()
            .flex()
            .items_center()
            .gap_2()
            .child(section("TIMELINE"))
            .child(button("tl-toggle", if open { "▾ Hide" } else { "▸ Show agent run timeline" }, ACCENT).on_click({
                let i = idea.to_owned();
                cx.listener(move |this, _, _, cx| {
                    let now = !(this.timeline_ui.open && this.timeline_ui.idea == i);
                    this.timeline_ui.open = now;
                    if now {
                        this.timeline_reload(&i, true);
                    }
                    cx.notify();
                })
            }));
        if !open {
            return div().flex().flex_col().child(head);
        }
        self.timeline_reload(idea, false);
        let t = &self.timeline_ui;
        if t.threads.is_empty() {
            return div().flex().flex_col().child(head).child(div().text_xs().text_color(rgb(MUTED)).child("No agent threads yet for this idea."));
        }
        let events = t.events.clone();
        let current = t.thread.clone();
        let threads = t.threads.clone();
        let hidden = t.hidden.clone();
        let filtered: Vec<usize> = events.iter().enumerate().filter(|(_, e)| !hidden.contains(&e.kind)).map(|(i, _)| i).collect();
        let sel_pos = t.sel.and_then(|id| filtered.iter().position(|&i| events[i].id == id));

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
            button(SharedString::from(format!("tl-th-{id}")), label, if on { th.role.color() } else { MUTED }).on_click(cx.listener(move |this, _, _, cx| {
                this.timeline_ui.thread = Some(id.clone());
                this.timeline_ui.sel = None;
                this.timeline_ui.fork_turn = None;
                let i = this.timeline_ui.idea.clone();
                this.timeline_reload(&i, true);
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
            button(SharedString::from(format!("tl-f-{}", k.as_str())), format!("{} {} {n}", k.icon(), k.label()), if on { kind_color(k) } else { BORDER }).on_click(cx.listener(move |this, _, _, cx| {
                let h = &mut this.timeline_ui.hidden;
                if !h.remove(&k) {
                    h.insert(k);
                }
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
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.timeline_ui.sel = Some(first);
                    cx.notify();
                }))
        }));
        let step = |id: &'static str, label: &'static str, delta: isize, cx: &mut Context<Self>| {
            let ids: Vec<i64> = filtered.iter().map(|&i| events[i].id).collect();
            button(id, label, MUTED).on_click(cx.listener(move |this, _, _, cx| {
                if ids.is_empty() {
                    return;
                }
                let pos = this.timeline_ui.sel.and_then(|s| ids.iter().position(|&x| x == s)).map(|p| p as isize).unwrap_or(ids.len() as isize);
                let next = if delta == isize::MAX { ids.len() as isize - 1 } else { (pos + delta).clamp(0, ids.len() as isize - 1) };
                this.timeline_ui.sel = Some(ids[next as usize]);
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
            .child(button("tl-reload", "⟳", MUTED).on_click(cx.listener(|this, _, _, cx| {
                let i = this.timeline_ui.idea.clone();
                this.timeline_reload(&i, true);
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
            let on = Some(e.id) == self.timeline_ui.sel;
            let id = e.id;
            div()
                .id(SharedString::from(format!("tl-e-{id}")))
                .flex()
                .gap_2()
                .px_1()
                .rounded_sm()
                .when(on, |d| d.bg(rgb(PANEL2)))
                .cursor_pointer()
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.timeline_ui.sel = Some(id);
                    cx.notify();
                }))
                .text_xs()
                .child(div().w(px(56.)).flex_none().text_color(rgb(MUTED)).child(format!("+{}", dur((e.ts_ms - t0).max(0)))))
                .child(div().w(px(14.)).flex_none().text_color(rgb(kind_color(e.kind))).child(e.kind.icon()))
                .child(div().flex_1().min_w_0().truncate().text_color(rgb(if e.kind == EventKind::Error { ERR } else { TEXT })).child(e.title.clone()))
                .when_some(e.duration_ms, |d, ms| d.child(div().flex_none().text_color(rgb(MUTED)).child(dur(ms))))
                .when_some(e.status.clone().filter(|s| s != "completed" && s != "inProgress"), |d, st| d.child(div().flex_none().text_color(rgb(WARN)).child(st)))
        }));

        let detail = self.timeline_ui.sel.and_then(|id| events.iter().find(|e| e.id == id)).cloned().map(|e| self.timeline_detail(&e, &threads, &events, cx));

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
            .when(!e.body.is_empty(), |d| d.child(body_view(e)))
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
                        d.child(button("tl-diff", "🔍 Open turn diff", ACCENT).on_click(cx.listener(move |this, _, _, cx| {
                            this.open_range_review(key.clone(), title.clone(), base.clone(), head.clone(), cx);
                        })))
                    })
                    .when(can_fork && !forking, |d| {
                        let t = turn.clone();
                        d.child(button("tl-fork", "⑂ Fork from here", WARN).on_click(cx.listener(move |this, _, _, cx| {
                            this.timeline_ui.fork_turn = t.clone();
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
                        .child(primary("tl-fork-go", "⑂ Start fork", OK).on_click(cx.listener(move |this, _, _, cx| {
                            let text = this.timeline_ui.fork_input.update(cx, |t, _| t.take());
                            let (Some(s), Some(turn)) = (this.backend.studio(), turn.clone()) else { return };
                            if text.trim().is_empty() {
                                this.backend.log(Level::Warn, "timeline", "say what the fork should do differently");
                                return;
                            }
                            this.timeline_ui.fork_turn = None;
                            let thread = thread.clone();
                            this.backend.spawn("fork", async move { s.fork_from_turn(thread, turn, text).await.map(|_| ()) });
                            cx.notify();
                        })))
                        .child(button("tl-fork-cancel", "Cancel", MUTED).on_click(cx.listener(|this, _, _, cx| {
                            this.timeline_ui.fork_turn = None;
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
