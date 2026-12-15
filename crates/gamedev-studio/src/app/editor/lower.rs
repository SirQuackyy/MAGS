//! Local Project and Console filtering. No shortcut here sends Unity edits.
use super::shell::{col, label, row};
use super::*;
use crate::widgets::{InputEvent, TextInput};
use gpui::Div;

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
    // Filtering long stack traces on every camera frame is needlessly expensive.
    console_hits: std::cell::RefCell<Option<Vec<usize>>>,
    scroll: gpui::ScrollHandle,
    pub(super) to_review: bool,
}

fn matches(query: &str, content: &str) -> bool {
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
    pub(super) fn refresh_assets(&mut self) {
        self.cursor = 0;
        self.scroll.scroll_to_item(0);
    }
    pub(super) fn fresh_console(&mut self) {
        self.console_hits.get_mut().take();
        if self.panel == Some(Panel::Project) {
            return;
        }
        self.detail = None;
        self.cursor = 0;
        self.scroll.scroll_to_item(0);
    }
}

impl Editor {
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
            self.files
                .iter()
                .enumerate()
                .filter_map(|(i, path)| {
                    (self.project.includes(path, q) && matches(q, &path.to_string_lossy()))
                        .then_some(i)
                })
                .collect()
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
                cx.notify();
            }
        })
        .detach();
        cx.subscribe(&input, move |app, field, event: &InputEvent, cx| {
            let e = &mut app.editor;
            if app.tab != Tab::Home || e.search.field.as_ref() != Some(&field) || e.lower != panel {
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
                    e.search
                        .scroll
                        .scroll_to_item(e.search.cursor % page_size(panel));
                }
                InputEvent::Submit(_) => {
                    if let Some(&i) = visible.get(e.search.cursor) {
                        if panel == Panel::Console {
                            e.search.detail = (e.search.detail != Some(i)).then_some(i);
                        } else {
                            let path = e.files[i].clone();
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
                    "No project assets listed."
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
                                        let search = &mut app.editor.search;
                                        search.detail = (!expanded).then_some(i);
                                        cx.notify();
                                    })),
                            )
                            .when(expanded, |d| {
                                d.child(div().px_3().py_2().bg(rgb(0x14171c)).child(msg.to_owned()))
                            }),
                    );
            }
            return page.child(list);
        }
        if let Some(link) = &self.link {
            self.project
                .page(&link.root, &self.files, &visible[range.clone()], cx);
        }
        let mut cards = row()
            .id("assets")
            .track_scroll(&self.search.scroll)
            .flex_1()
            .overflow_x_scroll()
            .px_2()
            .gap_2();
        for (n, &i) in visible.iter().enumerate().skip(first).take(size) {
            let path = self.files[i].clone();
            let name = path
                .file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .into_owned();
            let kind = path
                .extension()
                .unwrap_or_default()
                .to_string_lossy()
                .to_uppercase();
            let tip = path.to_string_lossy().into_owned();
            cards = cards.child(
                col()
                    .id(("open-output", i))
                    .cursor_pointer()
                    .tooltip(crate::app::perf::tip(tip))
                    .hover(|d| d.bg(rgb(0x35455f)))
                    .on_click(
                        cx.listener(move |s, _, _, cx| s.show_outputs(Some(path.clone()), cx)),
                    )
                    .flex_none()
                    .rounded_md()
                    .w(px(112.))
                    .h(px(71.))
                    .items_center()
                    .justify_center()
                    .gap_2()
                    .bg(rgb(if filter.is_some() && n == cursor {
                        0x2858c9
                    } else {
                        0x292c32
                    }))
                    .child(self.project.picture(i, kind))
                    .child(div().max_w(px(101.)).truncate().child(name)),
            );
        }
        page.child(cards)
            .when(visible.len() > first + 80 || self.files_limited, |d| {
                d.child(
                    label(if self.files_limited {
                        "Partial asset index · Refine with Find or open a file directly"
                    } else {
                        "Showing 80 files · Use Find to narrow the list"
                    })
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
