//! One local workflow selection for the graph, full task list, and input audit.
//! A cloud task with the same IDs is not the same evidence or owner.
use super::*;
use gpui::{Div, KeyDownEvent, Stateful};
use std::sync::Weak;
use studio_core::{
    dag::TaskNode,
    db::{ReviewItem, ReviewStatus},
    engine::Studio,
};
mod order;
pub(super) mod retry;
#[cfg(debug_assertions)]
mod replay;
#[cfg(debug_assertions)]
pub(in crate::app) use replay::mark as mark_replay_target;
pub(super) use order::priority;
use order::{status, Rows};

#[derive(Clone)]
pub(in crate::app) struct View {
    studio: Weak<Studio>,
    idea: Arc<str>,
    rows: Arc<Rows>,
}

struct Inspection {
    view: View,
    task: String,
    checked: Option<Check>,
    changes: Option<ChangesLookup>,
}

#[derive(Clone, PartialEq)]
struct TaskTurn {
    task: String,
    thread: String,
    turn: String,
}

struct ChangesLookup {
    turn: TaskTurn,
    ticket: Arc<()>,
    note: Option<&'static str>,
}

impl TaskTurn {
    fn from_row((node, thread, turn): &(TaskNode, Option<String>, Option<String>)) -> Option<Self> {
        Some(Self {
            task: node.id.clone(),
            thread: thread.clone().filter(|id| !id.is_empty())?,
            turn: turn.clone().filter(|id| !id.is_empty())?,
        })
    }

    fn current(&self, studio: &Studio, idea: &str) -> bool {
        studio.db.tasks(idea).is_ok_and(|rows| {
            rows.iter().find(|(node, _, _)| node.id == self.task)
                .and_then(Self::from_row).as_ref() == Some(self)
        })
    }
}

struct Check {
    ticket: Arc<()>,
    result: Option<(i64, Result<Vec<String>, String>)>,
}

#[derive(Default)]
pub(in crate::app) struct Inspector(
    Option<Inspection>,
    std::cell::OnceCell<FocusHandle>,
    Option<Arc<retry::Card>>,
);

#[derive(Clone)]
enum Action {
    Cursor,
    Select(String),
    Toggle(String),
    Check(String),
    History(String, String),
    Changes(TaskTurn),
    AssetReview(String, AssetLane, Arc<ReviewItem>),
    Graph,
}

#[derive(Clone, Copy)]
enum AssetLane {
    Required,
    Declared,
}

impl AssetLane {
    fn label(self) -> &'static str {
        match self {
            Self::Required => "Required asset approvals",
            Self::Declared => "Declared asset outputs",
        }
    }

    fn ids(self, studio: &Studio, idea: &str, task: &TaskNode) -> anyhow::Result<Vec<String>> {
        match self {
            Self::Required => Ok(task.consumes_assets.clone()),
            Self::Declared => studio.declared_task_outputs(idea, task),
        }
    }
}

fn exact_review(shown: &ReviewItem, current: &ReviewItem) -> bool {
    current.id == shown.id
        && current.revision == shown.revision
        && current.sha256 == shown.sha256
        && current.status == shown.status
        && current.worktree == shown.worktree
        && current.path == shown.path
        && current.destination == shown.destination
}

impl View {
    pub(super) fn new(studio: &Arc<Studio>, idea: &str, nodes: Vec<TaskNode>) -> Option<Self> {
        Some(Self {
            studio: Arc::downgrade(studio),
            idea: Arc::from(idea),
            rows: Arc::new(Rows::new(nodes)?),
        })
    }

    pub(in crate::app) fn nodes(&self) -> Vec<TaskNode> {
        self.rows.dag.nodes().cloned().collect()
    }

    fn owner(&self, s: &StudioApp) -> Option<Arc<Studio>> {
        let studio = s.backend.studio()?;
        (s.tab == Tab::Blueprint
            && s.model.selected_idea.as_deref() == Some(self.idea.as_ref())
            && s.workspace_ui.owns_draft(&studio)
            && self.studio.ptr_eq(&Arc::downgrade(&studio)))
        .then_some(studio)
    }

    fn current(&self, studio: &Studio) -> bool {
        studio.db.tasks(&self.idea).is_ok_and(|rows| {
            rows.iter()
                .map(|(task, _, _)| task)
                .eq(self.rows.dag.nodes())
        })
    }

    fn same_owner(&self, other: &Self) -> bool {
        self.idea == other.idea && self.studio.ptr_eq(&other.studio)
    }

    fn selected<'a>(&self, s: &'a StudioApp) -> Option<&'a Inspection> {
        s.nav
            .workflow_inspector
            .0
            .as_ref()
            .filter(|item| self.same_owner(&item.view) && self.rows.dag.get(&item.task).is_some())
    }

    pub(in crate::app) fn active(&self, s: &StudioApp, id: &str) -> bool {
        self.selected(s).is_some_and(|item| item.task == id)
    }

    fn choose(&self, s: &mut StudioApp, id: Option<&str>) {
        if id.is_some_and(|id| self.active(s, id)) {
            return;
        }
        s.nav.workflow_inspector.0 = id.and_then(|id| {
            self.rows.dag.get(id).map(|_| Inspection {
                view: self.clone(),
                task: id.to_owned(),
                checked: None,
                changes: None,
            })
        });
    }

    fn inspect(
        &self,
        s: &mut StudioApp,
        studio: Arc<Studio>,
        id: &str,
        cx: &mut Context<StudioApp>,
    ) {
        if !self.active(s, id) {
            return;
        }
        let Some(item) = s.nav.workflow_inspector.0.as_mut() else {
            return;
        };
        if item
            .checked
            .as_ref()
            .is_some_and(|check| check.result.is_none())
        {
            return;
        }
        let ticket = Arc::new(());
        item.view = self.clone();
        item.checked = Some(Check {
            ticket: ticket.clone(),
            result: None,
        });
        let source = self.clone();
        let task = id.to_owned();
        let pair = (self.idea.clone(), task.clone());
        let job = s.backend.rt.spawn_blocking(move || {
            studio
                .inspect_task_inputs(&pair.0, &pair.1)
                .map_err(|e| e.to_string())
        });
        cx.spawn(async move |app, cx| {
            let result = job
                .await
                .unwrap_or_else(|_| Err("Input check interrupted. Check again.".into()));
            let _ = app.update(cx, |s, cx| {
                let bound = source.owner(s);
                let Some(item) = &mut s.nav.workflow_inspector.0 else {
                    return;
                };
                if !item.view.same_owner(&source) || item.task != task {
                    return;
                }
                let Some(check) = &mut item.checked else {
                    return;
                };
                if !Arc::ptr_eq(&check.ticket, &ticket) {
                    return;
                }
                if bound.is_some_and(|studio| source.current(&studio)) {
                    check.result = Some((studio_core::db::now_ms(), result));
                } else {
                    item.checked = None;
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn open_changes(
        &self, s: &mut StudioApp, studio: Arc<Studio>, turn: &TaskTurn,
        cx: &mut Context<StudioApp>,
    ) {
        if !self.active(s, &turn.task) || !turn.current(&studio, &self.idea) {
            return;
        }
        let Some(item) = s.nav.workflow_inspector.0.as_mut() else { return };
        if item.changes.as_ref().is_some_and(|old| old.turn == *turn && old.note.is_none()) {
            return;
        }
        let ticket = Arc::new(());
        item.changes = Some(ChangesLookup { turn: turn.clone(), ticket: ticket.clone(), note: None });
        let source = self.clone();
        let lookup = turn.clone();
        let job = s.backend.rt.spawn_blocking(move || {
            studio_core::timeline::task_turn_diff_range(&studio.db, &source.idea, &lookup.task, &lookup.thread, &lookup.turn)
        });
        let source = self.clone();
        let turn = turn.clone();
        cx.spawn(async move |app, cx| {
            let result = job.await;
            let _ = app.update(cx, |s, cx| {
                let valid = source.owner(s).is_some_and(|studio| {
                    source.current(&studio) && turn.current(&studio, &source.idea)
                }) && (!s.editor_visible() || s.editor_unobstructed());
                let Some(item) = s.nav.workflow_inspector.0.as_mut() else { return };
                let Some(current) = &mut item.changes else { return };
                if !Arc::ptr_eq(&current.ticket, &ticket) {
                    return;
                }
                if !valid || s.diff_review.is_some() {
                    item.changes = None;
                    cx.notify();
                    return;
                }
                match result {
                    Ok(Ok(Some((base, head)))) => {
                        item.changes = None;
                        let key = format!("task-turn:{}:{}", turn.thread, turn.turn);
                        let title = format!("{} · last turn  {} → {}", turn.task,
                            base.get(..8).unwrap_or(&base), head.get(..8).unwrap_or(&head));
                        s.open_range_review(key, title, base, head, cx);
                    }
                    Ok(Ok(None)) => current.note = Some("No finished change snapshot for this turn"),
                    _ => current.note = Some("Could not read this turn’s change snapshot. Try again."),
                }
                cx.notify();
            });
        }).detach();
    }

    fn dispatch(
        &self,
        s: &mut StudioApp,
        action: &Action,
        key: &str,
        w: &mut Window,
        cx: &mut Context<StudioApp>,
    ) {
        let Some(studio) = self.owner(s) else { return };
        if !w.is_window_active()
            || cx.active_window() != Some(w.window_handle())
            || (s.editor_visible() && !s.editor_unobstructed())
            || !self.current(&studio)
        {
            cx.notify();
            return;
        }
        match action {
            Action::Graph => s.nav.show_graph = !s.nav.show_graph,
            Action::Cursor => {
                if key == "escape" || (key == "enter" && self.selected(s).is_some()) {
                    self.choose(s, None);
                } else {
                    let current = self.selected(s).map(|i| i.task.as_str());
                    let key = if key == "enter" { "home" } else { key };
                    if let Some(id) = self.rows.navigate(current, key) {
                        self.choose(s, Some(id));
                    }
                }
            }
            Action::Select(id) => self.choose(s, Some(id)),
            Action::Toggle(id) => {
                let next = (!self.active(s, id)).then_some(id.as_str());
                self.choose(s, next);
            }
            Action::Check(id) => self.inspect(s, studio, id, cx),
            Action::History(task, thread) if self.active(s, task) => {
                s.open_workflow_thread(&studio, &self.idea, task, thread, w, cx);
            }
            Action::History(_, _) => return,
            Action::Changes(turn) => self.open_changes(s, studio, turn, cx),
            Action::AssetReview(task, lane, shown) => {
                let asset = shown.asset_id.as_deref().filter(|asset| {
                    self.active(s, task) && self.rows.dag.get(task).is_some_and(|node| {
                        lane.ids(&studio, &self.idea, node)
                            .is_ok_and(|ids| ids.iter().any(|id| id.as_str() == *asset))
                    })
                });
                if let Some(current) = asset.and_then(|asset| {
                    studio.db.latest_asset_review(&self.idea, asset).ok().flatten()
                }).filter(|current| exact_review(shown, current)) {
                    s.inspect_submission(current, cx);
                    w.focus(&s.focus, cx);
                }
            }
        }
        cx.notify();
    }

    fn bind(
        &self,
        button: Stateful<Div>,
        action: Action,
        cx: &mut Context<StudioApp>,
    ) -> Stateful<Div> {
        #[cfg(debug_assertions)]
        let button = replay::mark_action(&action, button, cx);
        let owner = self.clone();
        let key_owner = owner.clone();
        let key_action = action.clone();
        button
            .tab_index(0)
            .focus(|d| d.border_color(rgb(ACCENT)).bg(rgb(PANEL2)))
            .on_click(cx.listener(move |s, _, w, cx| owner.dispatch(s, &action, "enter", w, cx)))
            .on_key_down(cx.listener(move |s, event: &KeyDownEvent, w, cx| {
                let key = event.keystroke.key.as_str();
                let cursor = matches!(&key_action, Action::Cursor)
                    && matches!(
                        key,
                        "up" | "down" | "home" | "end" | "left" | "right" | "escape"
                    );
                if (!cursor && key != "enter")
                    || event.keystroke.modifiers != Default::default()
                    || event.prefer_character_input
                    || w.pending_input().is_some()
                {
                    return;
                }
                cx.stop_propagation();
                if !event.is_held {
                    key_owner.dispatch(s, &key_action, key, w, cx);
                }
            }))
    }

    pub(in crate::app) fn graph_node(
        &self,
        button: Stateful<Div>,
        id: String,
        cx: &mut Context<StudioApp>,
    ) -> Stateful<Div> {
        #[cfg(debug_assertions)]
        let button = if id == "base" {
            replay::mark("graph-base", button, cx)
        } else {
            button
        };
        self.bind(button, Action::Select(id), cx)
    }

    pub(super) fn summary(
        &self,
        id: &str,
        label: String,
        selected: bool,
        cx: &mut Context<StudioApp>,
    ) -> Stateful<Div> {
        let btn = button(
            SharedString::from(format!("summary-{}-{id}", self.idea)),
            label,
            if selected { ACCENT } else { MUTED },
        );
        self.bind(btn, Action::Toggle(id.into()), cx)
    }

    pub(super) fn graph_toggle(&self, open: bool, cx: &mut Context<StudioApp>) -> Stateful<Div> {
        self.bind(
            button(
                "graph-toggle",
                if open {
                    "Hide dependencies"
                } else {
                    "Show dependencies"
                },
                ACCENT,
            ),
            Action::Graph,
            cx,
        )
    }

    pub(super) fn can_pause(&self, s: &StudioApp, w: &Window) -> Option<Arc<Studio>> {
        self.owner(s).filter(|studio| {
            w.is_window_active()
                && (!s.editor_visible() || s.editor_unobstructed())
                && self.current(studio)
        })
    }

    pub(super) fn inspect_panel(
        &self,
        s: &StudioApp,
        rows: &[(TaskNode, Option<String>, Option<String>)],
        quick: bool,
        cx: &mut Context<StudioApp>,
    ) -> Div {
        let selected = self.selected(s);
        let number = selected.and_then(|i| self.rows.order.iter().position(|t| t == &i.task));
        let label = number.map_or_else(
            || format!("Browse {} tasks", self.rows.order.len()),
            |i| format!("Task {} of {}  ·  Close", i + 1, self.rows.order.len()),
        );
        let cursor = s
            .nav
            .workflow_inspector
            .1
            .get_or_init(|| cx.focus_handle().tab_stop(true))
            .clone();
        let browse = self
            .bind(button("workflow-cursor", label, ACCENT), Action::Cursor, cx)
            .track_focus(&cursor)
            .on_mouse_down(gpui::MouseButton::Left, move |_, w, cx| {
                w.focus(&cursor, cx)
            });
        let controls = div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap_2()
            .child(browse)
            .child(hint(
                "↑ ↓  tasks    ←  input    →  next consumer    Enter  open or close",
            ));
        let mut panel = div()
            .flex()
            .flex_col()
            .gap_2()
            .p_3()
            .bg(rgb(PANEL))
            .rounded_md()
            .border_1()
            .border_color(rgb(BORDER))
            .child(controls);
        if !quick {
            let gate = self.rows.gate();
            let color = if gate.warning { WARN } else { MUTED };
            panel = panel.child(if let Some(qa) = gate.qa {
                self.bind(
                    button("workflow-qa", gate.text, color),
                    Action::Select(qa.id.clone()),
                    cx,
                )
                .into_any_element()
            } else {
                div()
                    .text_color(rgb(color))
                    .text_xs()
                    .child(gate.text)
                    .into_any_element()
            });
        }
        let Some(item) = selected else { return panel };
        let Some(task) = self.rows.dag.get(&item.task) else {
            return panel;
        };
        let mut heading = div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap_2()
            .child(chip(task.role.badge(), task.role.color()))
            .child(title(task.title.clone()))
            .child(chip(status(task.status), status_color(task.status)));
        let changed = !item.view.rows.dag.nodes().eq(self.rows.dag.nodes());
        let busy = item.checked.as_ref().is_some_and(|r| r.result.is_none());
        if quick {
            heading = heading.child(hint("Quick Edit · review with Apply or Discard"));
        } else if !busy {
            heading = heading.child(self.bind(
                button("task-inputs", "Check Git inputs", ACCENT),
                Action::Check(task.id.clone()),
                cx,
            ));
        } else {
            heading = heading.child(hint("Checking Git inputs…"));
        }
        let row = rows.iter().find(|(node, _, _)| node == task);
        if let Some(thread) = row.and_then(|(_, thread, _)| thread.clone())
            .filter(|id| !id.is_empty())
        {
            heading = heading.child(self.bind(
                button("task-history", "Open task timeline", MUTED),
                Action::History(task.id.clone(), thread),
                cx,
            ));
        }
        if let Some(turn) = row.and_then(TaskTurn::from_row) {
            let lookup = item.changes.as_ref().filter(|lookup| lookup.turn == turn);
            if lookup.is_some_and(|lookup| lookup.note.is_none()) {
                heading = heading.child(hint("Finding recorded changes…"));
            } else {
                heading = heading.child(self.bind(
                    button("task-changes", "Review last turn changes", ACCENT),
                    Action::Changes(turn),
                    cx,
                ));
                if let Some(note) = lookup.and_then(|lookup| lookup.note) {
                    heading = heading.child(hint(note));
                }
            }
        }
        panel = panel.child(heading).child(hint(format!(
            "{}  ·  {}  ·  {} recorded failures",
            task.id,
            task.role.display_name(),
            task.attempts
        )));
        for (label, list) in [
            ("Requires", &task.deps[..]),
            ("Used by", self.rows.dag.dependents(&task.id)),
        ] {
            if list.is_empty() {
                continue;
            }
            let mut line = div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap_1()
                .child(hint(label));
            for id in list {
                let Some(dep) = self.rows.dag.get(id) else {
                    continue;
                };
                let color = if label == "Requires" && dep.status != TaskStatus::Done {
                    WARN
                } else {
                    MUTED
                };
                line = line.child(self.bind(
                    button(
                        SharedString::from(format!("task-{label}-{id}")),
                        format!("{id} · {}", status(dep.status)),
                        color,
                    ),
                    Action::Select(dep.id.clone()),
                    cx,
                ));
            }
            panel = panel.child(line);
        }
        if let Some(studio) = self.owner(s) {
            for lane in [AssetLane::Required, AssetLane::Declared] {
                let ids = match lane.ids(&studio, &self.idea, task) {
                    Ok(ids) if !ids.is_empty() => ids,
                    Ok(_) => continue,
                    Err(_) => {
                        panel = panel.child(hint("Declared asset outputs unavailable · check the approved plan"));
                        continue;
                    }
                };
                panel = panel.child(hint(lane.label()));
                let mut entries = div().flex().flex_wrap().items_center().gap_2();
                for id in ids {
                    let child = match studio.db.latest_asset_review(&self.idea, &id) {
                        Ok(Some(review)) => {
                            let state = match review.status {
                                ReviewStatus::Pending => "Pending",
                                ReviewStatus::Accepted => "Accepted",
                                ReviewStatus::Imported => "Imported",
                                ReviewStatus::Rejected => "Rejected",
                                ReviewStatus::SentBack => "Sent back",
                                ReviewStatus::Superseded => "Superseded",
                            };
                            self.bind(
                                button(
                                    SharedString::from(format!("task-asset-{}-{id}", lane.label())),
                                    format!("{id} · {state} · r{}", review.revision),
                                    ACCENT,
                                ),
                                Action::AssetReview(task.id.clone(), lane, Arc::new(review)),
                                cx,
                            ).into_any_element()
                        }
                        Ok(None) => hint(format!("{id} · No submission")).into_any_element(),
                        Err(_) => hint(format!("{id} · Review unavailable")).into_any_element(),
                    };
                    entries = entries.child(child);
                }
                panel = panel.child(entries);
            }
        }
        if let Some((when, result)) = item.checked.as_ref().and_then(|c| c.result.as_ref()) {
            if changed {
                panel = panel.child(hint(
                    "Task data changed since inspection. Check Git inputs again.",
                ));
            } else {
                panel = panel.child(hint(format!(
                    "Input history · checked at {} · merge approval is separate",
                    ts_label(*when)
                )));
                match result {
                    Ok(lines) => {
                        for line in lines {
                            panel = panel.child(
                                div()
                                    .text_xs()
                                    .font_family(MONO)
                                    .text_color(rgb(TEXT))
                                    .child(line.clone()),
                            );
                        }
                    }
                    Err(note) => {
                        panel =
                            panel.child(div().text_xs().text_color(rgb(WARN)).child(note.clone()))
                    }
                }
            }
        }
        panel
    }
}
