//! Local Project and Console filtering. No shortcut here sends Unity edits.
use super::shell::{col, label, row};
use super::*;
use crate::widgets::{InputEvent, TextInput};
use gpui::Div;
pub(super) mod source;

// Keep a bounded history independent of the number of rows we paint per frame.
pub(super) const CONSOLE_LIMIT: usize = 500;
const CONSOLE_PAGE: usize = 60;
const PROJECT_PAGE: usize = 80;

fn page_size(panel: Panel) -> usize {
    if panel == Panel::Console {
        CONSOLE_PAGE
    } else {
        PROJECT_PAGE
    }
}

fn page_range(cursor: usize, count: usize, size: usize) -> std::ops::Range<usize> {
    let first = cursor.min(count.saturating_sub(1)) / size * size;
    first..(first + size).min(count)
}

#[derive(Default)]
pub(super) struct Search {
    pub(super) field: Option<Entity<TextInput>>,
    panel: Option<Panel>,
    query: String,
    cursor: usize,
    focus: Option<bool>,
    detail: Option<usize>,
    source: Option<source::Preview>,
    // Filtering long stack traces on every camera frame is needlessly expensive.
    console_hits: std::cell::RefCell<Option<Vec<usize>>>,
    scroll: gpui::ScrollHandle,
    pub(super) to_review: bool,
}

pub(super) fn matches(query: &str, content: &str) -> bool {
    if query.is_empty() {
        return true;
    }
    let lower = content.to_lowercase();
    query.split_whitespace().all(|word| lower.contains(word))
}

impl Search {
    #[cfg(debug_assertions)]
    pub(super) fn has_detail(&self) -> bool {
        self.detail.is_some()
    }
    pub(super) fn clear(&mut self) {
        *self = Self {
            focus: Some(false),
            ..Default::default()
        };
    }
    pub(super) fn select_asset(&mut self, cursor: usize) {
        self.cursor = cursor;
        self.reveal_asset();
    }
    pub(super) fn reveal_asset(&self) {
        self.scroll.scroll_to_item(self.cursor % PROJECT_PAGE);
    }
    pub(super) fn refresh_assets(&mut self) {
        self.cursor = 0;
        self.scroll.scroll_to_item(0);
    }
    pub(super) fn fresh_console(&mut self) {
        self.console_hits.get_mut().take();
        self.source = None;
        if self.panel == Some(Panel::Project) {
            return;
        }
        self.detail = None;
        self.cursor = 0;
        self.scroll.scroll_to_item(0);
    }

    fn toggle_detail(&mut self, record: usize) {
        self.detail = (self.detail != Some(record)).then_some(record);
        self.source = None;
    }
}

impl Editor {
    #[cfg(debug_assertions)]
    pub(super) fn asset_replay_point(&self, path: &str) -> Option<gpui::Point<gpui::Pixels>> {
        let row = self.lower_matches().iter().position(|&index| self.files[index] == std::path::Path::new(path))?;
        if row / PROJECT_PAGE != self.search.cursor / PROJECT_PAGE {
            return None;
        }
        self.search.scroll.bounds_for_item(row % PROJECT_PAGE).map(|bounds| bounds.center())
    }

    pub(super) fn lower_matches(&self) -> Vec<usize> {
        let q = &self.search.query;
        if self.lower == Panel::Console {
            self.search
                .console_hits
                .borrow_mut()
                .get_or_insert_with(|| {
                    self.console
                        .iter()
                        .enumerate()
                        .filter_map(|(i, line)| matches(q, line).then_some(i))
                        .collect()
                })
                .clone()
        } else {
            self.project.matches(&self.files, q)
        }
    }
    pub(super) fn navigate_asset(&mut self, cmd: Command, cx: &mut Context<StudioApp>) {
        if self.link.is_none() || !self.project.can_change_selection() {
            return;
        }
        let visible = self.lower_matches();
        if visible.is_empty() {
            return;
        }
        let current = self
            .project
            .selected()
            .and_then(|p| visible.iter().position(|&i| p == self.files[i]));
        if cmd == Command::SelectAllAssets {
            // Retain an existing preview even when a page button has moved
            // the browser away from it. Never load a preview for every match.
            if current.is_none() {
                let pos = self.search.cursor.min(visible.len() - 1);
                self.search.select_asset(pos);
                self.inspect_asset(self.files[visible[pos]].clone(), cx);
            }
            self.project.select_all(&self.files, &visible);
            return;
        }
        let columns = self.search.scroll.bounds_for_item(0).map_or(1, |first| {
            (1..PROJECT_PAGE)
                .take_while(|&index| {
                    self.search
                        .scroll
                        .bounds_for_item(index)
                        .is_some_and(|b| b.origin.y == first.origin.y)
                })
                .count()
                + 1
        });
        self.project.keep_primary();
        let pos = asset_move(current, self.search.cursor, cmd, columns, visible.len());
        self.search.select_asset(pos);
        let path = self.files[visible[pos]].clone();
        if self.project.selected() != Some(path.as_path()) {
            self.inspect_asset(path, cx);
        }
    }
    pub(super) fn find_below(&mut self, cx: &mut Context<StudioApp>) {
        let panel = self.lower;
        if self.search.panel == Some(panel) {
            self.search.focus = Some(true);
            return;
        }
        let input = cx.new(|cx| {
            TextInput::new(
                cx,
                if panel == Panel::Console {
                    "Filter messages or stack frames"
                } else {
                    "Find assets by name, folder or extension"
                },
                false,
            )
        });
        self.search = Search {
            field: Some(input.clone()),
            panel: Some(panel),
            focus: Some(true),
            ..Default::default()
        };
        cx.observe(&input, |app, field, cx| {
            let search = &mut app.editor.search;
            if search.field.as_ref() != Some(&field) {
                return;
            }
            let query = field.read(cx).text.to_lowercase();
            if query != search.query {
                search.query = query;
                search.console_hits.get_mut().take();
                search.cursor = 0;
                search.scroll.scroll_to_item(0);
                search.detail = None;
                search.source = None;
                if app.editor.lower == Panel::Project {
                    app.editor.project.close_preview(cx);
                }
                cx.notify();
            }
        })
        .detach();
        cx.subscribe(&input, move |app, field, event: &InputEvent, cx| {
            let e = &mut app.editor;
            if (app.tab != Tab::Home && !e.tool_row_visible(app.tab))
                || e.search.field.as_ref() != Some(&field) || e.lower != panel {
                return;
            }
            let visible = e.lower_matches();
            match event {
                InputEvent::Cancel => e.search.clear(),
                InputEvent::Nav(n) if !visible.is_empty() => {
                    e.search.cursor = (e.search.cursor as i64 + *n as i64)
                        .rem_euclid(visible.len() as i64)
                        as usize;
                    e.search.detail = None;
                    if panel == Panel::Project {
                        e.inspect_asset(e.files[visible[e.search.cursor]].clone(), cx);
                    }
                    e.search
                        .scroll
                        .scroll_to_item(e.search.cursor % page_size(panel));
                }
                InputEvent::Submit(_) => {
                    if let Some(&i) = visible.get(e.search.cursor) {
                        if panel == Panel::Console {
                            e.search.toggle_detail(i);
                        } else {
                            let path = e.files[i].clone();
                            if e.project.selected() == Some(path.as_path()) && e.project.has_pointer() {
                                app.open_project_pointer(cx);
                                return;
                            }
                            e.search.focus = Some(true);
                            e.search.to_review = true;
                            app.show_outputs(Some(path), cx);
                        }
                    }
                }
                _ => (),
            }
            cx.notify()
        })
        .detach();
    }
    pub(super) fn lower_page(
        &mut self,
        shown: bool,
        owner: &gpui::FocusHandle,
        w: &mut Window,
        cx: &mut Context<StudioApp>,
    ) -> Div {
        if !shown {
            return col();
        }
        let filter = self.search.field.clone();
        if let Some(focus) = self.search.focus.take() {
            if let Some(field) = filter.as_ref().filter(|_| focus) {
                w.focus(&field.read(cx).focus_handle(), cx)
            } else {
                w.focus(owner, cx)
            }
        }
        let visible = self.lower_matches();
        let cursor = self.search.cursor;
        let mut page = col().flex_1();
        if let Some(input) = filter.clone() {
            let count = visible.len();
            page = page.child(
                row()
                    .px_2()
                    .gap_2()
                    .h(px(31.))
                    .flex_none()
                    .child(div().min_w_0().flex_1().child(input))
                    .child(label(if count == 0 {
                        "No matches".into()
                    } else {
                        format!("{} / {count}", cursor + 1)
                    }))
                    .child(label("↑ ↓   Enter   Esc")),
            );
        }
        if self.lower == Panel::Project && self.link.is_some() {
            page = page.child(self.project.toolbar(&self.search.query, cx));
            if let Some(missing) = self.project.unavailable_favorites(&self.files, cx) {
                page = page.child(missing);
            }
            if visible.is_empty() {
                self.project.clear(cx);
            }
        }
        if visible.is_empty() {
            return page.child(
                label(if filter.is_some() {
                    "No matches. Try fewer words or press Esc."
                } else if self.lower == Panel::Console {
                    "No Console messages in this snapshot."
                } else {
                    self.project.empty_label()
                })
                .p_3(),
            );
        }
        let size = page_size(self.lower);
        let range = page_range(cursor, visible.len(), size);
        let first = range.start;
        if visible.len() > size
            || (self.lower == Panel::Console && self.console.len() >= CONSOLE_LIMIT)
        {
            let mut nav = row().h(px(25.)).px_2().gap_2().flex_none();
            let total = visible.len();
            let qualifier = if self.lower == Panel::Console && self.console.len() >= CONSOLE_LIMIT {
                "   ·   Latest 500 messages"
            } else {
                ""
            };
            nav = nav
                .child(label(format!(
                    "{}–{} of {total}{qualifier}",
                    first + 1,
                    range.end
                )))
                .child(div().flex_1());
            for (id, name, to, enabled) in [
                (
                    "prev-results",
                    "‹ Previous",
                    first.saturating_sub(size),
                    first > 0,
                ),
                ("next-results", "Next ›", range.end, range.end < total),
            ] {
                nav = nav.child(
                    div()
                        .id(id)
                        .px_1()
                        .rounded_sm()
                        .child(name)
                        .when(!enabled, |d| d.text_color(rgb(MUTED)).opacity(0.45))
                        .when(enabled, |d| {
                            d.cursor_pointer()
                                .hover(|d| d.bg(rgb(0x374154)))
                                .on_click(cx.listener(move |app, _, _, cx| {
                                    // Keep the primary preview as the range anchor across pages.
                                    // Browsing a new page must never leave an old move form open.
                                    if app.editor.lower == Panel::Project {
                                        app.editor.project.page_changed(cx);
                                    }
                                    let search = &mut app.editor.search;
                                    search.cursor = to;
                                    search.detail = None;
                                    search.scroll.scroll_to_item(0);
                                    if search.field.is_some() {
                                        search.focus = Some(true);
                                    }
                                    cx.notify();
                                }))
                        }),
                );
            }
            page = page.child(nav);
        }
        if self.lower == Panel::Console {
            let mut list = col()
                .id("unity-console")
                .track_scroll(&self.search.scroll)
                .flex_1()
                .min_h_0()
                .overflow_y_scroll()
                .p_1();
            for (n, &i) in visible.iter().enumerate().skip(first).take(size) {
                let text = &self.console[i];
                let (level, msg) = text.split_once("   ").unwrap_or(("", text));
                let color = match level {
                    "error" | "exception" | "assert" => ERR,
                    "warning" => WARN,
                    _ => MUTED,
                };
                let active = filter.is_some() && n == cursor;
                let expanded = self.search.detail == Some(i);
                list =
                    list.child(
                        col()
                            .flex_none()
                            .child(
                                row()
                                    .id(("console-record", i))
                                    .h(px(24.))
                                    .px_2()
                                    .gap_2()
                                    .cursor_pointer()
                                    .when(active || expanded, |d| d.bg(rgb(0x253f71)))
                                    .hover(|d| d.bg(rgb(0x374154)))
                                    .child(
                                        div()
                                            .w(px(66.))
                                            .text_color(rgb(color))
                                            .child(level.to_owned()),
                                    )
                                    .child(
                                        div().min_w_0().flex_1().truncate().child(
                                            msg.lines().next().unwrap_or_default().to_string(),
                                        ),
                                    )
                                    .child(label(if expanded { "⌃" } else { "⌄" }))
                                    .on_click(cx.listener(move |app, _, _, cx| {
                                        app.editor.search.toggle_detail(i);
                                        cx.notify();
                                    })),
                            )
                            .when(expanded, |d| {
                                d.when_some(self.console_sources.get(i).and_then(Option::as_ref), |d, location| {
                                        d.child(self.console_source_row(i, location, cx))
                                    })
                                    .child(div().px_3().py_2().bg(rgb(0x14171c)).child(msg.to_owned()))
                            }),
                    );
            }
            return page.child(list);
        }
        if let Some(link) = &self.link {
            self.project
                .page(&link.root, &self.files, &visible[range.clone()], cx);
        }
        page.child(self.project.grid(
            &self.files,
            &visible[range],
            first,
            filter.is_some().then_some(cursor),
            &self.search.scroll,
            self,
            w,
            cx,
        ))
        .when(self.files_limited, |d| {
            d.child(
                label("Partial asset index · open files outside the index directly in Review")
                    .px_2(),
            )
        })
    }
}

#[test]
fn console_search_includes_older_errors_and_invalidates_on_refresh() {
    let mut e = Editor {
        lower: Panel::Console,
        console: vec!["log   tick".into(); 105],
        search: Search {
            query: "error pier".into(),
            ..Default::default()
        },
        ..Default::default()
    };
    e.console.push("error   Failed\nPier.cs".into());
    assert_eq!(e.lower_matches(), vec![105]);
    e.search.fresh_console();
    e.console.truncate(10);
    assert!(e.lower_matches().is_empty());
}
#[test]
fn paging_handles_matching_boundary_empty_and_stale_cursor() {
    assert_eq!(page_range(0, 0, 60), 0..0);
    assert_eq!(page_range(59, 105, 60), 0..60);
    assert_eq!(page_range(60, 105, 60), 60..105);
    assert_eq!(page_range(160, 81, 80), 80..81);
}

#[test]
fn find_combines_tokens_without_changing_asset_identity() {
    let e = Editor {
        files: vec![
            "Assets/Pier/Lantern.prefab".into(),
            "Assets/Barn/Lantern.png".into(),
        ],
        search: Search {
            query: "lantern pier".into(),
            ..Default::default()
        },
        ..Default::default()
    };
    assert_eq!(e.lower_matches(), vec![0]);
    assert!(matches("error pier", "error   Reimport failed\nPier.cs"));
    assert!(!matches("warning pier", "error   Reimport failed\nPier.cs"));
}

fn asset_move(
    current: Option<usize>,
    cursor: usize,
    cmd: Command,
    columns: usize,
    count: usize,
) -> usize {
    let last = count.saturating_sub(1);
    let Some(i) = current else {
        return cursor.min(last);
    };
    match cmd {
        Command::Branch(true) => i.saturating_add(1).min(last),
        Command::Branch(false) => i.saturating_sub(1),
        Command::Row(true) => i.saturating_sub(columns),
        Command::Row(false) => i.saturating_add(columns).min(last),
        _ => i.min(last),
    }
}

#[test]
fn grid_navigation_tracks_measured_columns_and_page_boundaries() {
    assert_eq!(asset_move(None, 3, Command::Row(false), 5, 8), 3);
    assert_eq!(asset_move(Some(79), 79, Command::Branch(true), 3, 86), 80);
    assert_eq!(asset_move(Some(80), 80, Command::Row(true), 3, 86), 77);
    assert_eq!(asset_move(Some(84), 84, Command::Row(false), 5, 86), 85);
    assert_eq!(asset_move(Some(0), 0, Command::Branch(false), 5, 86), 0);
}
