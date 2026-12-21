use super::*;
mod search;
use crate::app::{
    editor::{
        shell::row,
        shortcuts::{self, format_key},
    },
    StudioApp,
};
use crate::widgets::{button, chip, primary, theme::*};
use gpui::{div, prelude::*, px, rgb, rgba, Context, Div, KeyDownEvent, Window};
use search::{Filter, Search};
use std::sync::Arc;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Stage {
    Browse,
    Record,
    Swap(&'static str),
    Defaults,
}

pub(in crate::app::editor) struct Panel {
    initial: Profile,
    draft: Remaps,
    rows: Vec<(Command, &'static str, &'static str)>,
    selected: usize,
    search: Search,
    stage: Stage,
    note: String,
    report: import::Report,
    details: bool,
    was_active: bool,
    scroll: gpui::ScrollHandle,
    log_page: usize,
    picker: Option<Arc<()>>,
}

const GROUPS: &[&str] = &["Scene", "Edit", "Windows", "Play & tools", "Navigation"];
fn group(cmd: Command) -> usize {
    use Command::*;
    match cmd {
        Tool(_) | Frame | Follow | HandleCenter | HandleGlobal | AlignSelection => 0,
        Undo | Redo | Save | SaveAs | NewScene | OpenScene | Copy | Paste | Duplicate | CreateChild | Rename
        | SelectAllAssets => 1,
        Panel(_) | Page(_) | WorkspaceSection(_) | Console | Maximize | ToggleWindow | ToolRowPlacement => 2,
        OpenUnity | RunBuild | BuildPreview | BuildProfiles | Play | Pause | Step | PreviewPlayback | MusicMute
        | MusicSolo | MusicLayer(_) | CameraFrame(_) | CameraCue(_) | InsertCameraKey | MoveCameraKey
        | VerifyLocalLfs | ReviewLfs | CompareConflict => 3,
        _ => 4,
    }
}

impl Panel {
    pub(in crate::app::editor) fn new() -> Self {
        let initial = snapshot();
        let mut rows = REGISTRY
            .iter()
            .copied()
            .filter(|row| !row.2.is_empty())
            .collect::<Vec<_>>();
        rows.sort_by_key(|r| group(r.0));
        Self {
            draft: initial.effective.clone(),
            report: initial.report.clone(),
            initial,
            rows,
            selected: 0,
            search: Search::default(),
            stage: Stage::Browse,
            note: String::new(),
            details: false,
            was_active: false,
            scroll: gpui::ScrollHandle::new(),
            log_page: 0,
            picker: None,
        }
    }
    fn changed(&self) -> usize {
        self.rows
            .iter()
            .filter(|e| binding(&self.draft, e.2) != binding(&self.initial.effective, e.2))
            .count()
    }
    fn choose(&mut self, row: usize) {
        self.selected = row;
        self.reveal_selected();
        self.stage = Stage::Browse;
        self.details = false;
        self.note.clear();
    }
    fn tab(&mut self, g: usize) {
        if let Some(row) = self.rows.iter().position(|r| group(r.0) == g) {
            self.choose(row);
        }
    }
    fn start(&mut self) {
        self.details = false;
        if fixed(self.rows[self.selected].2) {
            self.note = "This command always keeps its required shortcut.".into();
        } else {
            self.stage = Stage::Record;
            self.note.clear();
        }
    }
    fn change(&mut self, to: &str, voice: &str) {
        let (_, _, from) = self.rows[self.selected];
        self.stage = Stage::Browse;
        if fixed(from) {
            self.start();
            return;
        }
        if let Err(why) = check_target(to, voice) {
            self.note = match owner(&self.draft, to).and_then(name) {
                Some(title) if fixed(to) => format!("Reserved by {title}. This shortcut is fixed."),
                _ => why.into(),
            };
            return;
        }
        if let Some(other) = owner(&self.draft, to).filter(|k| *k != from) {
            if fixed(other) {
                self.note = "That key is reserved.".into();
            } else if binding(&self.draft, from).is_empty() {
                self.note = format!(
                    "Already used by {}. Choose a free key or reassign that command first.",
                    name(other).unwrap_or(other)
                );
            } else {
                self.stage = Stage::Swap(other);
                self.note.clear();
            }
            return;
        }
        self.draft.insert(from.into(), to.into());
        self.note.clear();
    }
    fn confirm(&mut self, voice: &str) {
        match self.stage {
            Stage::Swap(other) => {
                let from = self.rows[self.selected].2;
                let left = binding(&self.draft, from).to_owned();
                let right = binding(&self.draft, other).to_owned();
                if let Err(why) =
                    check_target(&left, voice).and_then(|_| check_target(&right, voice))
                {
                    self.note = why.into();
                } else {
                    self.draft.insert(from.into(), right);
                    self.draft.insert(other.into(), left);
                    self.note = "Swapped in draft. Save to activate both shortcuts.".into();
                }
            }
            Stage::Defaults => {
                // Explicit identity values override startup imports on relaunch.
                self.draft = self
                    .initial
                    .effective
                    .keys()
                    .map(|k| (k.clone(), k.clone()))
                    .collect();
                self.note = "Unity-style defaults staged. Save to activate.".into();
            }
            _ => return,
        }
        self.stage = Stage::Browse;
    }
    fn save(&mut self, voice: &str) -> Result<()> {
        if self.stage != Stage::Browse || self.picker.is_some() {
            return Err("Finish the current shortcut first");
        }
        if self.changed() == 0 {
            return Ok(());
        }
        for (_, _, key) in &self.rows {
            let next = binding(&self.draft, key);
            if next != binding(&self.initial.effective, key) {
                check_target(next, voice)?;
            }
        }
        let mut live = active().write().unwrap_or_else(|e| e.into_inner());
        if live.raw != self.initial.raw {
            return Err("Shortcuts changed. Reopen the keyboard editor.");
        }
        let bytes = self.initial.persist(&path()?, &self.draft)?;
        live.raw = Some(bytes);
        live.effective = self.draft.clone();
        Ok(())
    }
}

#[derive(Clone, Copy)]
enum Edit {
    Select(usize),
    Filter(Filter),
    Clear,
    Group(usize),
    Log(usize),
    Record,
    Reset,
    Defaults,
    Confirm,
    Back,
    Cancel,
    Save,
    Import,
    Details,
}

impl StudioApp {
    pub(in crate::app) fn keyboard_open(&self) -> bool {
        self.editor.keyboard.is_some()
    }
    fn edit_key(&mut self, action: Edit, cx: &mut Context<Self>) {
        let Some(p) = self.editor.keyboard.as_mut() else {
            return;
        };
        let voice = self.backend.config().voice.push_to_talk;
        if p.picker.is_some() && !matches!(action, Edit::Cancel) {
            return;
        }
        match action {
            Edit::Select(i) if p.stage == Stage::Browse && p.matches_row(i) => p.choose(i),
            Edit::Select(_) => return,
            Edit::Filter(scope) if p.stage == Stage::Browse => p.change_filter(scope),
            Edit::Clear if p.stage == Stage::Browse => p.clear_search(cx),
            Edit::Clear | Edit::Filter(_) => return,
            Edit::Record | Edit::Reset if !p.matches_row(p.selected) => return,
            Edit::Log(i) => p.log_page = i,
            Edit::Group(g) => p.tab(g),
            Edit::Record => p.start(),
            Edit::Reset => {
                p.change(p.rows[p.selected].2, &voice);
                p.reconcile_search();
            }
            Edit::Defaults => {
                p.stage = Stage::Defaults;
                p.note.clear();
                p.details = false;
            }
            Edit::Confirm => {
                p.confirm(&voice);
                p.reconcile_search();
            }
            Edit::Back => p.choose(p.selected),
            Edit::Cancel => self.editor.keyboard = None,
            Edit::Save => match p.save(&voice) {
                Err(reason) => p.note = reason.into(),
                Ok(()) => {
                    self.editor.keyboard = None;
                    // The same registry drives menu labels, tooltips and input.
                    shortcuts::install(cx);
                }
            },
            Edit::Details => {
                p.details = !p.details;
                p.stage = Stage::Browse;
                p.note.clear();
            }
            Edit::Import => {
                let ticket = Arc::new(());
                p.picker = Some(ticket.clone());
                let rx = cx.prompt_for_paths(gpui::PathPromptOptions {
                    files: true,
                    directories: false,
                    multiple: false,
                    prompt: Some("Choose Unity .shortcut".into()),
                });
                cx.spawn(async move |this, cx| {
                    let selection = match rx.await {
                        Ok(Ok(Some(paths))) => paths.into_iter().next(),
                        Ok(Ok(None)) => None,
                        _ => {
                            let _ = this.update(cx, |s, cx| {
                                s.profile_imported(
                                    &ticket,
                                    Some(Err("Unable to open file chooser")),
                                    cx,
                                )
                            });
                            return;
                        }
                    };
                    let result = if let Some(path) = selection {
                        Some(
                            cx.background_executor()
                                .spawn(async move { import::read(&path) })
                                .await,
                        )
                    } else {
                        None
                    };
                    let _ = this.update(cx, |s, cx| s.profile_imported(&ticket, result, cx));
                })
                .detach();
            }
        }
        cx.notify();
    }
    fn profile_imported(
        &mut self,
        ticket: &Arc<()>,
        result: Option<Result<Vec<u8>>>,
        cx: &mut Context<Self>,
    ) {
        let Some(p) = self
            .editor
            .keyboard
            .as_mut()
            .filter(|p| p.picker.as_ref().is_some_and(|t| Arc::ptr_eq(t, ticket)))
        else {
            return;
        };
        p.picker = None;
        if let Some(result) = result {
            p.stage = Stage::Browse;
            p.note.clear();
            p.report = match result.and_then(|bytes| {
                import::apply(
                    &bytes,
                    &mut p.draft,
                    false,
                    &self.backend.config().voice.push_to_talk,
                )
            }) {
                Ok(report) => report,
                Err(reason) => import::Report {
                    error: Some(reason),
                    ..Default::default()
                },
            };
            p.details = true;
            p.log_page = 0;
            p.reconcile_search();
        }
        cx.notify();
    }
    pub(in crate::app) fn keyboard_input(&mut self, ev: &KeyDownEvent, cx: &mut Context<Self>) {
        let Some(p) = self.editor.keyboard.as_mut() else {
            return;
        };
        if ev.is_held || p.picker.is_some() {
            return;
        }
        let stroke = normalize(&ev.keystroke);
        let key = stroke.as_deref().unwrap_or("");
        let i = p.selected;
        let n = p.rows.len();
        let g = group(p.rows[i].0);
        let edit = match key {
            "escape" if p.stage != Stage::Browse || p.details => Edit::Back,
            "escape" => Edit::Cancel,
            _ if p.stage == Stage::Record => {
                if ev.prefer_character_input
                    && (ev.keystroke.modifiers.alt || ev.keystroke.modifiers.control)
                    || key.is_empty()
                {
                    p.note = "That input belongs to the system or text entry.".into();
                    p.stage = Stage::Browse;
                } else {
                    p.change(key, &self.backend.config().voice.push_to_talk);
                    p.reconcile_search();
                }
                cx.notify();
                return;
            }
            "enter" if p.stage != Stage::Browse => Edit::Confirm,
            _ if p.stage != Stage::Browse => return,
            "ctrl-s" => Edit::Save,
            "ctrl-i" => Edit::Import,
            "ctrl-r" => Edit::Defaults,
            "tab"
                if p.report.error.is_some()
                    || !p.report.accepted.is_empty()
                    || !p.report.skipped.is_empty() =>
            {
                Edit::Details
            }
            "enter" if p.details => Edit::Back,
            "left" if p.details => Edit::Log(p.log_page.saturating_sub(1)),
            "right" if p.details => Edit::Log((p.log_page + 1).min(
                (p.report.skipped.len() + p.report.accepted.len()).saturating_sub(1) / LOG_PAGE,
            )),
            "enter" | "backspace" if !p.matches_row(i) => return,
            "up" | "down" if p.searching() => {
                let Some(row) = p.move_result(key == "up") else {
                    return;
                };
                Edit::Select(row)
            }
            "left" | "right" if p.searching() => return,
            "enter" => Edit::Record,
            "up" => Edit::Select((i + n - 1) % n),
            "down" => Edit::Select((i + 1) % n),
            "left" => Edit::Group((g + GROUPS.len() - 1) % GROUPS.len()),
            "right" => Edit::Group((g + 1) % GROUPS.len()),
            "backspace" => Edit::Reset,
            _ => return,
        };
        self.edit_key(edit, cx);
    }
}

const LOG_PAGE: usize = 6;

fn control(
    cx: &mut Context<StudioApp>,
    id: &'static str,
    title: impl Into<gpui::SharedString>,
    action: Edit,
    active: bool,
) -> gpui::Stateful<Div> {
    let b = if active {
        primary(id, title, ACCENT)
    } else {
        button(id, title, MUTED)
    };
    b.flex_none().on_click(cx.listener(move |s, _, w, cx| {
        if !matches!(action, Edit::Filter(_)) {
            w.focus(&s.focus, cx);
        }
        s.edit_key(action, cx)
    }))
}

impl Panel {
    fn log(&self, cx: &mut Context<StudioApp>) -> Div {
        let report = &self.report;
        let pages = (report.skipped.len() + report.accepted.len())
            .div_ceil(LOG_PAGE)
            .max(1);
        let page = self.log_page.min(pages - 1);
        div()
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .gap_2()
            .child(
                row()
                    .flex_wrap()
                    .child(chip(format!("{} compatible", report.accepted.len()), OK))
                    .child(chip(format!("{} skipped", report.skipped.len()), WARN))
                    .child(div().flex_1())
                    .when(page > 0, |d| {
                        d.child(control(
                            cx,
                            "keys-prev",
                            "Previous",
                            Edit::Log(page - 1),
                            false,
                        ))
                    })
                    .child(format!("{} / {}", page + 1, pages))
                    .when(page + 1 < pages, |d| {
                        d.child(control(cx, "keys-next", "Next", Edit::Log(page + 1), false))
                    }),
            )
            .child(
                div()
                    .text_color(rgb(MUTED))
                    .child("Unity files stay unchanged. Only Save updates MAGS preferences."),
            )
            .child(
                div()
                    .id("keys-issues")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .when_some(report.error, |d, err| {
                        d.child(div().text_color(rgb(ERR)).child(err))
                    })
                    .when(report.error.is_none() && report.skipped.is_empty(), |d| {
                        d.child("No shortcuts were skipped.")
                    })
                    .children(
                        report
                            .accepted
                            .iter()
                            .map(|s| (s, OK))
                            .chain(report.skipped.iter().map(|s| (s, MUTED)))
                            .skip(page * LOG_PAGE)
                            .take(LOG_PAGE)
                            .map(|(reason, color)| {
                                div()
                                    .text_color(rgb(color))
                                    .py_2()
                                    .border_b_1()
                                    .border_color(rgb(BORDER))
                                    .child(reason.clone())
                            }),
                    ),
            )
    }
    fn list(&self, cx: &mut Context<StudioApp>) -> Div {
        let current = group(self.rows[self.selected].0);
        let filtered = self.searching();
        let count = if filtered { self.results().len() } else { 0 };
        div()
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .child(self.search_bar(cx))
            .child(if filtered {
                row()
                    .pb_2()
                    .gap_2()
                    .child(chip(
                        if count == 1 {
                            "1 match".to_owned()
                        } else {
                            format!("{count} matches")
                        },
                        ACCENT,
                    ))
                    .child(
                        div()
                            .text_color(rgb(MUTED))
                            .child("All groups   ·   ↑ ↓ Select   ·   Esc clears filters"),
                    )
            } else {
                row()
                    .flex_wrap()
                    .pb_2()
                    .children(GROUPS.iter().enumerate().map(|(i, &title)| {
                        div()
                            .id(("keys-group", i))
                            .px_2()
                            .py_1()
                            .rounded_sm()
                            .cursor_pointer()
                            .when(i == current, |d| d.bg(rgb(0x2858c9)))
                            .hover(|d| d.bg(rgb(BORDER)))
                            .child(title)
                            .on_click(
                                cx.listener(move |s, _, _, cx| s.edit_key(Edit::Group(i), cx)),
                            )
                    }))
            })
            .child(
                row()
                    .px_2()
                    .py_1()
                    .text_color(rgb(MUTED))
                    .bg(rgb(PANEL2))
                    .child(div().flex_1().child("Command"))
                    .child(div().w(px(116.)).child("Default"))
                    .child(div().w(px(144.)).child("Shortcut")),
            )
            .child(
                div()
                    .id("key-list")
                    .track_scroll(&self.scroll)
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .when(filtered && count == 0, |d| {
                        d.child(
                            div().p_3().text_color(rgb(MUTED)).child(
                                "No matching shortcuts. Try another command, key or filter.",
                            ),
                        )
                    })
                    .children(
                        self.rows
                            .iter()
                            .enumerate()
                            .filter(|(i, r)| {
                                if filtered {
                                    self.matches_row(*i)
                                } else {
                                    group(r.0) == current
                                }
                            })
                            .map(|(i, &(cmd, title, before))| {
                                let after = binding(&self.draft, before);
                                let selected = i == self.selected;
                                let recording = selected && self.stage == Stage::Record;
                                let color = if recording {
                                    WARN
                                } else if after != binding(&self.initial.effective, before) {
                                    OK
                                } else if after != before {
                                    ACCENT
                                } else {
                                    TEXT
                                };
                                row()
                                    .id(("key-row", i))
                                    .h(px(34.))
                                    .px_2()
                                    .border_b_1()
                                    .border_color(rgb(PANEL2))
                                    .when(selected, |d| d.bg(rgb(SELECTED)))
                                    .cursor_pointer()
                                    .hover(|d| d.bg(rgb(BORDER)))
                                    .tooltip(crate::app::perf::tip(title))
                                    .child(div().flex_1().min_w_0().truncate().child(title))
                                    .when(filtered, |d| {
                                        d.child(
                                            div().text_color(rgb(MUTED)).child(GROUPS[group(cmd)]),
                                        )
                                    })
                                    .when(fixed(before), |d| {
                                        d.child(div().text_color(rgb(MUTED)).child("Fixed"))
                                    })
                                    .child(
                                        div()
                                            .w(px(116.))
                                            .text_color(rgb(MUTED))
                                            .child(format_key(cmd, before)),
                                    )
                                    .child(div().w(px(144.)).text_color(rgb(color)).child(
                                        if recording {
                                            "Press keys…".into()
                                        } else if after.is_empty() {
                                            "Unassigned".into()
                                        } else {
                                            format_key(cmd, after)
                                        },
                                    ))
                                    .on_click(cx.listener(move |s, _, w, cx| {
                                        if !s.editor.keyboard.as_ref().is_some_and(|p| {
                                            p.stage == Stage::Browse && p.matches_row(i)
                                        }) {
                                            return;
                                        }
                                        w.focus(&s.focus, cx);
                                        s.edit_key(Edit::Select(i), cx);
                                        if !fixed(before) {
                                            s.edit_key(Edit::Record, cx);
                                        }
                                    }))
                            }),
                    ),
            )
    }
    fn actions(&self, cx: &mut Context<StudioApp>) -> Div {
        let (cmd, title, before) = self.rows[self.selected];
        let hint =
            |text: String, color| div().flex_1().min_w_0().text_color(rgb(color)).child(text);
        let base = row()
            .flex_none()
            .flex_wrap()
            .p_2()
            .bg(rgb(PANEL2))
            .rounded_md();
        if self.details {
            return base
                .child(hint("← →  Pages    ·    Enter to return".into(), MUTED))
                .child(control(
                    cx,
                    "keys-return",
                    "Back to shortcuts",
                    Edit::Back,
                    false,
                ));
        }
        match self.stage {
            Stage::Record => base
                .child(hint(
                    format!("{title}  ·  Press a shortcut or Esc to cancel"),
                    WARN,
                ))
                .child(control(
                    cx,
                    "keys-stop",
                    "Cancel recording",
                    Edit::Back,
                    false,
                )),
            Stage::Swap(other) => {
                let from = format_key(cmd, binding(&self.draft, before));
                let to = format_key(cmd, binding(&self.draft, other));
                base.child(hint(
                    format!(
                        "{to} belongs to {}. Swap to give it {from} and assign {to} to {title}?",
                        name(other).unwrap_or(other)
                    ),
                    WARN,
                ))
                .child(control(cx, "keys-back", "Cancel", Edit::Back, false))
                .child(control(
                    cx,
                    "keys-confirm",
                    "Swap keys",
                    Edit::Confirm,
                    true,
                ))
            }
            Stage::Defaults => base
                .child(hint(
                    "Reset all commands to Unity-style defaults in this draft?".into(),
                    WARN,
                ))
                .child(control(cx, "keys-back", "Cancel", Edit::Back, false))
                .child(control(
                    cx,
                    "keys-confirm",
                    "Reset all",
                    Edit::Confirm,
                    true,
                )),
            Stage::Browse if !self.matches_row(self.selected) => base.child(hint(
                "No command selected. Your draft is unchanged.".into(),
                MUTED,
            )),
            Stage::Browse => base
                .child(hint(
                    if self.note.is_empty() {
                        if cfg!(target_os = "linux") && cmd == Command::OpenUnity
                            && binding(&self.draft, before) == "ctrl-shift-u" {
                            "Linux may use this key for Unicode input. Press Enter to remap.".into()
                        } else if fixed(before) {
                            "This shortcut is fixed.".into()
                        } else if self.searching() {
                            "Enter records a shortcut. Esc clears all filters.".into()
                        } else {
                            "↑ ↓  Select    ·    ← →  Group    ·    Enter  Record".into()
                        }
                    } else {
                        self.note.clone()
                    },
                    if self.note.is_empty() { MUTED } else { WARN },
                ))
                .when(!fixed(before), |d| {
                    d.child(control(cx, "keys-reset", "Reset key", Edit::Reset, false))
                        .child(control(cx, "keys-record", "Record", Edit::Record, false))
                }),
        }
    }
}

impl StudioApp {
    pub(in crate::app) fn keyboard_overlay(
        &mut self,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<Div> {
        let p = self.editor.keyboard.as_mut()?;
        p.attach_search(cx);
        if p.was_active && !w.is_window_active() && p.stage == Stage::Record {
            p.stage = Stage::Browse;
            p.note = "Recording canceled when the window lost focus.".into();
        }
        p.was_active = w.is_window_active();
        let changed = p.changed();
        let can_save = changed > 0
            && p.stage == Stage::Browse
            && p.initial.blocked.is_none()
            && p.picker.is_none();
        let log = p.report.error.is_some()
            || !p.report.accepted.is_empty()
            || !p.report.skipped.is_empty();
        let save = if cfg!(target_os = "macos") {
            "Save   ⌘S"
        } else {
            "Save   Ctrl+S"
        };
        Some(div().absolute().inset_0().occlude().bg(rgba(0x05070bc0)).flex().items_center().justify_center().text_xs()
            .child(div().id("shortcut-editor").w(px(740_f32.min((self.nav.window_width-24.).max(280.))))
                .h(px(654_f32.min((self.nav.window_height-28.).max(200.))))
                .flex().flex_col().gap_2().p_3().rounded_lg().bg(rgb(PANEL)).border_1().border_color(rgb(BORDER)).occlude()
                .child(row().flex_wrap().child(div().text_base().font_weight(gpui::FontWeight::SEMIBOLD).child("Keyboard shortcuts"))
                    .child(chip("Unity-style",ACCENT)).child(div().flex_1())
                    .when(log,|d|d.child(control(cx,"keys-report",if p.details{"Shortcuts".to_string()}else{format!("Import log · {} skipped",p.report.skipped.len())},Edit::Details,false)))
                    .child(control(cx,"keys-import",if p.picker.is_some(){"Reading…"}else{"Import Unity…"},Edit::Import,false)))
                .child(div().text_color(rgb(MUTED)).child(if cfg!(target_os="macos"){
                    "All projects   ·   Search by name or current shortcut   ·   ⌘1 / ⌘2 / ⌘3 toggle filters"
                }else{
                    "All projects   ·   Search by name or current shortcut   ·   Ctrl+1 / 2 / 3 toggle filters"
                }))
                .when_some(p.initial.blocked,|d,why|d.child(div().text_color(rgb(ERR)).child(why)))
                .child(if p.details{p.log(cx)}else{p.list(cx)})
                .child(p.actions(cx))
                .child(row().flex_wrap()
                    .child(control(cx,"keys-defaults","Reset all…",Edit::Defaults,false))
                    .child(div().flex_1().px_2().text_color(rgb(if changed==0{MUTED}else{OK})).child(if changed==0{"No changes".into()}else{format!("{changed} changed")}))
                    .child(control(cx,"keys-cancel",if changed==0{"Close"}else{"Discard"},Edit::Cancel,false))
                    .when(can_save,|d|d.child(control(cx,"keys-save",save,Edit::Save,true)))
                    .when(!can_save,|d|d.child(chip(save,MUTED))))))
    }
}

#[cfg(debug_assertions)]
impl Panel {
    pub(super) fn probe(&self) -> serde_json::Value {
        serde_json::json!({"selected":self.rows[self.selected].2,"state":format!("{:?}",self.stage),"changed":self.changed(),
            "query":self.search.query,"filter":format!("{:?}",self.search.scope),
            "results":self.results().iter().map(|i|self.rows[*i].2).collect::<Vec<_>>(),
            "move":binding(&self.draft,"w"),"rotate":binding(&self.draft,"e"),"note":self.note,
            "applied":self.report.accepted.len(),"skipped":self.report.skipped.len(),"details":self.details})
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn edit(chord: &str) -> Panel {
        let mut p = Panel::new();
        p.choose(p.rows.iter().position(|row| row.2 == chord).unwrap());
        p
    }
    #[test]
    fn moving_and_switching_tabs_need_an_explicit_swap_in_the_editor() {
        for from in ["ctrl-pageup", "ctrl-pagedown"] {
            for to in ["ctrl-shift-alt-left", "ctrl-shift-alt-right"] {
                let mut panel = edit(from);
                panel.change(to, "");
                assert_eq!(panel.stage, Stage::Swap(to));
                assert_eq!(panel.changed(), 0);
                panel.choose(panel.selected);
                assert_eq!(panel.stage, Stage::Browse);
                assert_eq!(owner(&panel.draft, to), Some(to));
                panel.change(to, "");
                panel.confirm("");
                assert_eq!(owner(&panel.draft, to), Some(from));
                assert_eq!(owner(&panel.draft, from), Some(to));
                assert_eq!(panel.changed(), 2);
                assert!(valid(&panel.draft));
            }
        }
    }

    #[test]
    fn canceled_and_confirmed_swaps_never_change_live_dispatch() {
        let mut p = edit("w");
        p.start();
        p.change("e", "");
        assert_eq!(p.stage, Stage::Swap("e"));
        assert_eq!(p.changed(), 0);
        p.choose(p.selected);
        assert_eq!(p.stage, Stage::Browse);
        assert_eq!(p.changed(), 0);
        p.change("e", "");
        p.confirm("");
        assert_eq!(p.changed(), 2);
        assert_eq!(binding(&p.draft, "w"), "e");
        assert_eq!(binding(&p.draft, "e"), "w");
        assert!(valid(&p.draft));
        assert_eq!(super::super::current("w"), "w");
        p.change("w", "");
        assert_eq!(p.stage, Stage::Swap("e"));
        p.confirm("");
        assert_eq!(p.changed(), 0);
    }
    #[test]
    fn inherited_ctrl_a_owner_is_not_displaced_by_an_unassigned_swap() {
        let mut p = edit("ctrl-a");
        p.initial.effective = Remaps::from([("w".into(), "ctrl-a".into())]);
        p.draft = p.initial.effective.clone();
        p.change("ctrl-a", "");
        assert_eq!(p.stage, Stage::Browse);
        assert_eq!(p.changed(), 0);
        assert!(p.note.contains("Move"));
        p.change("i", "");
        assert_eq!(p.changed(), 1);
        assert_eq!(owner(&p.draft, "ctrl-a"), Some("w"));
        assert_eq!(owner(&p.draft, "i"), Some("ctrl-a"));
        assert!(valid(&p.draft));
    }
    #[test]
    fn protected_aliases_cannot_start_capture_or_become_swap_targets() {
        for key in FIXED.iter().copied().filter(|k| name(k).is_some()) {
            let mut p = edit(key);
            p.start();
            assert_eq!(p.stage, Stage::Browse);
            p.change("i", "");
            assert_eq!(p.changed(), 0);
            let mut p = edit("w");
            p.change(key, "");
            assert_eq!(p.stage, Stage::Browse);
            assert_eq!(p.changed(), 0);
        }
    }
    #[test]
    fn defaults_stage_overrides_for_an_imported_swap_and_unrelated_edits() {
        let mut p = edit("r");
        p.initial.effective = Remaps::from([("w".into(), "e".into()), ("e".into(), "w".into())]);
        p.draft = p.initial.effective.clone();
        p.change("i", "");
        assert_eq!(p.changed(), 1);
        p.stage = Stage::Defaults;
        p.confirm("");
        assert_eq!(p.changed(), 2);
        assert_eq!(
            p.draft,
            Remaps::from([("w".into(), "w".into()), ("e".into(), "e".into())])
        );
        assert!(valid(&p.draft));
    }
}
