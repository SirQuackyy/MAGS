//! UTF-16 is used at the platform boundary only. Store UTF-8 offsets at
//! character boundaries internally. An IME composition is one history edit.
use super::*;
use gpui::{
    canvas, Bounds, ClipboardItem, ElementInputHandler, EntityInputHandler, Pixels, Point,
    UTF16Selection,
};
use std::ops::Range;

#[derive(Clone, Default)]
struct Caret {
    anchor: usize,
    head: usize,
}
impl Caret {
    fn range(&self) -> Range<usize> {
        self.anchor.min(self.head)..self.anchor.max(self.head)
    }
    fn at(n: usize) -> Self {
        Self { anchor: n, head: n }
    }
}
type Entry = (String, Caret);
#[derive(Default)]
pub(super) struct Editing {
    caret: Caret,
    marked: Option<Range<usize>>,
    undo: Vec<Entry>,
    redo: Vec<Entry>,
    fingerprint: Option<u64>,
}
fn fingerprint(text: &str) -> u64 {
    use std::hash::{DefaultHasher, Hash, Hasher};
    let mut state = DefaultHasher::new();
    text.hash(&mut state);
    state.finish()
}
fn byte(text: &str, index: usize) -> usize {
    let mut consumed = 0;
    for (i, c) in text.char_indices() {
        consumed += c.len_utf16();
        if consumed > index {
            return i;
        }
    }
    text.len()
}
fn bytes(text: &str, r: Range<usize>) -> Range<usize> {
    byte(text, r.start)..byte(text, r.end.max(r.start))
}
fn units(text: &str, r: Range<usize>) -> Range<usize> {
    text[..r.start].encode_utf16().count()..text[..r.end].encode_utf16().count()
}

impl TextInput {
    pub(crate) fn edit_selected_text(&mut self, text:String) {
        self.text=text;
        self.edit=Editing::default();
        self.sync();
        self.edit.caret.anchor=0;
    }

    pub(crate) fn select_file_stem(&mut self, stem:&str) {
        let start=self.text.rsplit_once('/').map_or(0,|(dir,_)|dir.len()+1);
        if !self.text[start..].starts_with(stem){return;}
        self.sync();
        self.edit.caret=Caret {anchor:start,head:start+stem.len()};
    }

    pub(crate) fn composition_pending(&self) -> bool {self.edit.marked.is_some()}

    /// Apply one reviewed document change through the same history as typing.
    pub(crate) fn apply_document_edit(&mut self, expected: &str, next: &str, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if !self.multiline || self.masked || self.composition_pending() || self.text != expected || expected == next {
            return false;
        }
        self.sync();
        self.replace(0..self.text.len(), next, false);
        window.notify_text_input_changed(&self.focus);
        cx.notify();
        true
    }

    fn sync(&mut self) {
        let hash = fingerprint(&self.text);
        if self.edit.fingerprint != Some(hash) {
            // Programmatic replacement (including a project switch) starts
            // a new document. Never expose the previous field's undo stack.
            self.edit = Editing {
                caret: Caret::at(self.text.len()),
                fingerprint: Some(hash),
                ..Default::default()
            };
        }
    }
    fn replace(&mut self, r: Range<usize>, value: &str, marked: bool) {
        let clean = if self.multiline {
            value.to_string()
        } else {
            value.replace(['\n', '\r'], " ")
        };
        if self.edit.marked.is_none() && !self.masked {
            if self.edit.undo.len() >= 64 {
                self.edit.undo.remove(0);
            }
            self.edit
                .undo
                .push((self.text.clone(), self.edit.caret.clone()));
            self.edit.redo.clear();
        }
        let end = r.start + clean.len();
        self.edit.marked = marked.then_some(r.start..end);
        self.text.replace_range(r, &clean);
        self.edit.caret = Caret::at(end);
        self.edit.fingerprint = Some(fingerprint(&self.text));
    }
    pub(crate) fn replace_from_picker(
        &mut self,
        expected: &str,
        value: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.text != expected || self.masked || self.composition_pending()
            || value.is_empty() || value == expected || value.contains(['\r', '\n'])
        {
            return false;
        }
        self.sync();
        self.replace(0..self.text.len(), value, false);
        window.notify_text_input_changed(&self.focus);
        cx.notify();
        true
    }

    pub(crate) fn insert_snapshot(&mut self, line: &str) -> bool {
        self.sync();
        if !self.multiline || self.masked || self.edit.marked.is_some() || self.text.trim().is_empty()
            || self.text.lines().any(|s| s == line) || line.contains(['\r','\n']) {
            return false;
        }
        let end = self.text.len();
        self.replace(end..end, &format!("\n{line}"), false);
        true
    }
    fn history(&mut self, redo: bool) {
        let (from, to) = if redo {
            (&mut self.edit.redo, &mut self.edit.undo)
        } else {
            (&mut self.edit.undo, &mut self.edit.redo)
        };
        if let Some((text, caret)) = from.pop() {
            to.push((
                std::mem::replace(&mut self.text, text),
                std::mem::replace(&mut self.edit.caret, caret),
            ));
            self.edit.marked = None;
            self.edit.fingerprint = Some(fingerprint(&self.text));
        }
    }
    fn copy_selection(&mut self, value: String, cx: &mut Context<Self>) {
        // A marked offline replay must leave the system clipboard untouched.
        #[cfg(debug_assertions)]
        if let Some(clipboard) = &mut self.lab_clipboard {
            *clipboard = value;
            return;
        }
        cx.write_to_clipboard(ClipboardItem::new_string(value));
    }
    fn clipboard_text(&self, cx: &Context<Self>) -> Option<String> {
        #[cfg(debug_assertions)]
        if let Some(clipboard) = &self.lab_clipboard {
            return Some(clipboard.clone());
        }
        cx.read_from_clipboard().and_then(|item| item.text())
    }
    fn edit_key(&mut self, ev: &KeyDownEvent, w: &mut Window, cx: &mut Context<Self>) {
        self.sync();
        let k = &ev.keystroke;
        let m = k.modifiers;
        if self.edit.marked.is_some() {
            if k.key == "tab" {
                cx.stop_propagation();
            }
            return;
        }
        // The platform owns AltGr and composition. Do not turn them into
        // clipboard, history or submission shortcuts.
        if (ev.prefer_character_input && (m.alt || m.control))
            || (m.control && m.platform)
            || (m.platform && !cfg!(target_os = "macos"))
            || m.function && (m.control || m.platform)
        {
            return;
        }
        let primary = (m.control || m.platform) && !m.alt;
        let range = self.edit.caret.range();
        let head = self.edit.caret.head;
        let prev = self.text[..head]
            .char_indices()
            .next_back()
            .map_or(0, |x| x.0);
        let next = self.text[head..]
            .chars()
            .next()
            .map_or(head, |c| head + c.len_utf8());
        match k.key.as_str() {
            "z" if primary => {
                if !ev.is_held {
                    self.history(m.shift)
                }
            }
            "y" if primary && !m.shift && !cfg!(target_os = "macos") => {
                if !ev.is_held {
                    self.history(true)
                }
            }
            "a" if primary => {
                self.edit.caret = Caret {
                    anchor: 0,
                    head: self.text.len(),
                }
            }
            "c" | "x" if primary && !m.shift => {
                if !self.masked && !range.is_empty() {
                    self.copy_selection(self.text[range.clone()].to_owned(), cx);
                    if k.key == "x" {
                        self.replace(range, "", false)
                    }
                }
            }
            "v" if primary => {
                if let Some(t) = self.clipboard_text(cx) {
                    self.replace(range, &t, false)
                }
            }
            "left" | "right" | "home" | "end" => {
                let n = match k.key.as_str() {
                    "home" => 0,
                    "end" => self.text.len(),
                    "left" if primary => 0,
                    "right" if primary => self.text.len(),
                    "left" if !m.shift && !range.is_empty() => range.start,
                    "right" if !m.shift && !range.is_empty() => range.end,
                    "left" => prev,
                    _ => next,
                };
                self.edit.caret.head = n;
                if !m.shift {
                    self.edit.caret.anchor = n
                }
            }
            "backspace" | "delete" => {
                let r = if !range.is_empty() {
                    range
                } else if k.key == "delete" {
                    head..next
                } else if primary {
                    self.text[..head]
                        .trim_end()
                        .trim_end_matches(|c: char| !c.is_whitespace())
                        .len()..head
                } else {
                    prev..head
                };
                if !r.is_empty() {
                    self.replace(r, "", false)
                }
            }
            "enter" if m.alt || m.function => return,
            "enter" if ev.is_held && (primary || !m.shift) => {}
            "enter" if m.shift && !primary && self.multiline => self.replace(range, "\n", false),
            "enter" if !ev.is_held => {
                let t = self.text.trim().to_owned();
                if m.shift && primary {
                    if !t.is_empty() {
                        cx.emit(InputEvent::SubmitAlt(t))
                    }
                } else {
                    cx.emit(InputEvent::Submit(t))
                }
            }
            "escape" => {
                cx.emit(InputEvent::Cancel);
            }
            "up" => cx.emit(InputEvent::Nav(-1)),
            "down" => cx.emit(InputEvent::Nav(1)),
            _ => return, // Native input supplies committed or marked text.
        }
        cx.stop_propagation();
        w.notify_text_input_changed(&self.focus);
        cx.notify();
    }
    pub(super) fn field(&mut self, w: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.sync();
        let entity = cx.entity();
        let focus = self.focus.clone();
        let focused = focus.is_focused(w);
        let r = self.edit.caret.range();
        let display = |slice: &str| {
            if self.masked {
                "•".repeat(slice.chars().count())
            } else {
                slice.to_owned()
            }
        };
        let text = if self.text.is_empty() {
            div().text_color(rgb(MUTED)).child(self.placeholder.clone())
        } else {
            div()
                .flex()
                .flex_wrap()
                .child(display(&self.text[..r.start]))
                .when(focused && self.edit.caret.head == r.start, |d| {
                    d.child(div().w(px(1.)).h(px(16.)).bg(rgb(ACCENT)))
                })
                .when(!r.is_empty(), |d| {
                    d.child(
                        div()
                            .bg(rgb(SELECTED))
                            .child(display(&self.text[r.clone()])),
                    )
                })
                .when(focused && self.edit.caret.head != r.start, |d| {
                    d.child(div().w(px(1.)).h(px(16.)).bg(rgb(ACCENT)))
                })
                .child(display(&self.text[r.end..]))
        };
        div()
            .id("text-input")
            .relative()
            .track_focus(&focus)
            .key_context("TextInput")
            .on_key_down(cx.listener(Self::edit_key))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|s, _, w, cx| {
                    w.focus(&s.focus, cx);
                    cx.notify();
                }),
            )
            .w_full()
            .min_h(px(if self.multiline { 76. } else { 30. }))
            .px_2()
            .py_1()
            .rounded_md()
            .overflow_hidden()
            .bg(rgb(BG))
            .border_1()
            .border_color(rgb(if focused { ACCENT } else { BORDER }))
            .text_sm()
            .cursor_text()
            .child(text)
            .child(
                canvas(
                    |_, _, _| {},
                    move |bounds, _, window, cx| {
                        window.handle_input(&focus, ElementInputHandler::new(bounds, entity), cx);
                    },
                )
                .absolute()
                .size_full(),
            )
    }
}

impl EntityInputHandler for TextInput {
    fn text_for_range(
        &mut self,
        r: Range<usize>,
        adjusted: &mut Option<Range<usize>>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<String> {
        if self.masked {
            return None;
        }
        let r = bytes(&self.text, r);
        *adjusted = Some(units(&self.text, r.clone()));
        Some(self.text[r].to_owned())
    }
    fn selected_text_range(
        &mut self,
        _: bool,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<UTF16Selection> {
        self.sync();
        Some(UTF16Selection {
            range: units(&self.text, self.edit.caret.range()),
            reversed: self.edit.caret.anchor > self.edit.caret.head,
        })
    }
    fn set_selected_text_range(&mut self, r: Range<usize>, w: &mut Window, cx: &mut Context<Self>) {
        self.sync();
        let r = bytes(&self.text, r);
        self.edit.caret = Caret {
            anchor: r.start,
            head: r.end,
        };
        w.notify_text_selection_changed(&self.focus);
        cx.notify();
    }
    fn text_length_utf16(&mut self, _: &mut Window, _: &mut Context<Self>) -> Option<usize> {
        Some(self.text.encode_utf16().count())
    }
    fn marked_text_range(&self, _: &mut Window, _: &mut Context<Self>) -> Option<Range<usize>> {
        // A programmatic replacement can arrive before the next draw.
        // Never expose byte ranges from the previous document to an IME.
        self.edit
            .marked
            .clone()
            .filter(|r| {
                self.edit.fingerprint == Some(fingerprint(&self.text))
                    && self.text.get(r.clone()).is_some()
            })
            .map(|r| units(&self.text, r))
    }
    fn unmark_text(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        self.edit.marked = None;
        w.notify_text_input_changed(&self.focus);
        cx.notify();
    }
    fn replace_text_in_range(
        &mut self,
        r: Option<Range<usize>>,
        text: &str,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.sync();
        let r = r
            .map(|r| bytes(&self.text, r))
            .or(self.edit.marked.clone())
            .unwrap_or(self.edit.caret.range());
        self.replace(r, text, false);
        w.notify_text_input_changed(&self.focus);
        cx.notify();
    }
    fn replace_and_mark_text_in_range(
        &mut self,
        r: Option<Range<usize>>,
        text: &str,
        selection: Option<Range<usize>>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.sync();
        let r = r
            .map(|r| bytes(&self.text, r))
            .or(self.edit.marked.clone())
            .unwrap_or(self.edit.caret.range());
        let start = r.start;
        self.replace(r, text, !text.is_empty());
        if let Some(s) = selection {
            let sub = bytes(text, s);
            self.edit.caret = Caret {
                anchor: start + sub.start,
                head: start + sub.end,
            };
        }
        w.notify_text_input_changed(&self.focus);
        cx.notify();
    }
    fn bounds_for_range(
        &mut self,
        _: Range<usize>,
        bounds: Bounds<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        Some(bounds)
    }
    fn character_index_for_point(
        &mut self,
        _: Point<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<usize> {
        None
    }
}
#[test]
fn utf16_surrogates_are_never_split() {
    let s = "a🌱水";
    assert_eq!(&s[bytes(s, 1..3)], "🌱");
    assert_eq!(&s[bytes(s, 2..9)], "🌱水");
    assert_eq!(units(s, 5..8), 3..4);
}
