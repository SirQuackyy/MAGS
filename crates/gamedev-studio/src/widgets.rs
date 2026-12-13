//! Theme + small reusable widgets (buttons, chips, a minimal text input).

use gpui::{
    div, prelude::*, px, rgb, Context, Div, ElementId, EventEmitter, FocusHandle, KeyDownEvent, MouseButton,
    SharedString, Stateful, Window,
};

pub mod theme {
    pub const BG: u32 = 0x101419;
    pub const PANEL: u32 = 0x171d25;
    pub const PANEL2: u32 = 0x222e3b;
    pub const BORDER: u32 = 0x354251;
    pub const TEXT: u32 = 0xeaf0f7;
    pub const MUTED: u32 = 0xa8b6c7;
    pub const ACCENT: u32 = 0x84c5ff;
    pub const OK: u32 = 0x76dfb5;
    pub const WARN: u32 = 0xffc778;
    pub const ERR: u32 = 0xff9299;
    pub const MONO: &str = if cfg!(windows) { "Cascadia Mono" } else if cfg!(target_os = "macos") { "Menlo" } else { "monospace" };
    pub const UI: &str = if cfg!(windows) { "Segoe UI" } else if cfg!(target_os = "macos") { ".SystemUIFont" } else { "sans-serif" };
}

use theme::*;

pub fn button(id: impl Into<ElementId>, label: impl Into<SharedString>, color: u32) -> Stateful<Div> {
    div()
        .id(id.into())
        .px_2()
        .py(px(6.))
        .rounded_md()
        .border_1()
        .border_color(rgb(if color == MUTED { BORDER } else { color }))
        .text_color(rgb(color))
        .text_xs()
        .cursor_pointer()
        .hover(|s| s.bg(rgb(PANEL2)))
        .child(label.into())
}

pub fn primary(id: impl Into<ElementId>, label: impl Into<SharedString>, color: u32) -> Stateful<Div> {
    div()
        .id(id.into())
        .px_3()
        .py(px(7.))
        .rounded_md()
        .bg(rgb(color))
        .text_color(rgb(BG))
        .text_xs()
        .font_weight(gpui::FontWeight::SEMIBOLD)
        .cursor_pointer()
        .hover(|s| s.opacity(0.85))
        .child(label.into())
}

pub fn chip(text: impl Into<SharedString>, color: u32) -> Div {
    div()
        .px_1()
        .rounded_sm()
        .border_1()
        .border_color(rgb(color))
        .text_color(rgb(color))
        .text_xs()
        .whitespace_nowrap()
        .child(text.into())
}

pub fn section(title: impl Into<SharedString>) -> Div {
    div().pt_2().pb_1().text_xs().text_color(rgb(MUTED)).font_weight(gpui::FontWeight::SEMIBOLD).child(title.into())
}

pub fn dot(color: u32) -> Div {
    div().size(px(8.)).rounded_full().bg(rgb(color))
}

pub enum InputEvent {
    /// Enter (Ctrl+Enter too).
    Submit(String),
    /// Ctrl+Shift+Enter (the prompt box uses it for Quick Edit).
    SubmitAlt(String),
    /// Up (-1) / Down (+1) — list navigation (command palette).
    Nav(i32),
    /// Escape (after clearing the text).
    Cancel,
}

/// Minimal single/multi-line text input (no IME composition; paste via Ctrl+V).
pub struct TextInput {
    focus: FocusHandle,
    pub text: String,
    placeholder: SharedString,
    masked: bool,
    multiline: bool,
}

impl EventEmitter<InputEvent> for TextInput {}

impl TextInput {
    pub fn new(cx: &mut Context<Self>, placeholder: &str, multiline: bool) -> Self {
        Self { focus: cx.focus_handle(), text: String::new(), placeholder: placeholder.to_owned().into(), masked: false, multiline }
    }

    pub fn masked(mut self) -> Self {
        self.masked = true;
        self
    }

    pub fn take(&mut self) -> String {
        std::mem::take(&mut self.text)
    }

    pub fn focus_handle(&self) -> FocusHandle {
        self.focus.clone()
    }

    fn on_key(&mut self, ev: &KeyDownEvent, _w: &mut Window, cx: &mut Context<Self>) {
        let k = &ev.keystroke;
        let ctrl = k.modifiers.control || k.modifiers.platform;
        match k.key.as_str() {
            "backspace" => {
                if ctrl {
                    let trimmed = self.text.trim_end_matches(|c: char| !c.is_whitespace()).trim_end().len();
                    self.text.truncate(trimmed);
                } else {
                    self.text.pop();
                }
            }
            "enter" if ctrl && k.modifiers.shift => {
                let t = self.text.trim().to_owned();
                if !t.is_empty() {
                    cx.emit(InputEvent::SubmitAlt(t));
                }
            }
            "enter" if self.multiline && k.modifiers.shift => self.text.push('\n'),
            "enter" => {
                let t = self.text.trim().to_owned();
                cx.emit(InputEvent::Submit(t));
            }
            "escape" => {
                self.text.clear();
                cx.emit(InputEvent::Cancel);
            }
            "up" => cx.emit(InputEvent::Nav(-1)),
            "down" => cx.emit(InputEvent::Nav(1)),
            "v" if ctrl => {
                if let Some(item) = cx.read_from_clipboard() {
                    if let Some(t) = item.text() {
                        let t = if self.multiline { t } else { t.replace(['\r', '\n'], " ") };
                        self.text.push_str(&t);
                    }
                }
            }
            "a" if ctrl => {}
            _ => {
                if ctrl {
                    return;
                }
                if let Some(ch) = &k.key_char {
                    if !ch.chars().any(|c| c.is_control()) {
                        self.text.push_str(ch);
                    }
                } else if k.key == "space" {
                    self.text.push(' ');
                } else if k.key == "tab" {
                    return;
                }
            }
        }
        cx.notify();
    }
}

impl Render for TextInput {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let focused = self.focus.is_focused(window);
        let shown: SharedString = if self.text.is_empty() {
            self.placeholder.clone()
        } else if self.masked {
            "•".repeat(self.text.chars().count()).into()
        } else {
            self.text.clone().into()
        };
        let empty = self.text.is_empty();
        div()
            .id("text-input")
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::on_key))
            .on_mouse_down(MouseButton::Left, cx.listener(|this, _, window, cx| {
                window.focus(&this.focus, cx);
            }))
            .w_full()
            .min_h(px(if self.multiline { 76. } else { 30. }))
            .px_2()
            .py_1()
            .rounded_md()
            .bg(rgb(BG))
            .border_1()
            .border_color(rgb(if focused { ACCENT } else { BORDER }))
            .text_sm()
            .cursor_text()
            .text_color(rgb(if empty { MUTED } else { TEXT }))
            .child(div().flex().flex_wrap().child(shown).when(focused, |d| d.child(div().text_color(rgb(ACCENT)).child("▏"))))
    }
}

pub fn fmt_tokens(n: i64) -> String {
    if n >= 1_000_000 {
        format!("{:.1}M", n as f64 / 1e6)
    } else if n >= 1_000 {
        format!("{:.1}k", n as f64 / 1e3)
    } else {
        n.to_string()
    }
}

pub fn ts_label(ms: i64) -> String {
    jiff::Timestamp::from_millisecond(ms)
        .map(|t| t.to_zoned_datetime(jiff::tz::TimeZone::system()).strftime("%H:%M:%S").to_string())
        .unwrap_or_default()
}

