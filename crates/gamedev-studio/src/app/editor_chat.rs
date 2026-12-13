//! Chat tab: the same conversations as the Unity Agent Studio window's Chat tab (both render
//! `Library/AgentBridge/chat/history.json`; messages typed here go through the same mailbox).
//! Core: `studio_core::editor_chat` + `studio_core::engine::chat`.

use super::StudioApp;
use crate::widgets::{button, chip, primary, section, theme::*, InputEvent, TextInput};
use gpui::{div, prelude::*, px, rgb, Context, Entity, SharedString};
use studio_core::editor_chat::{self as ec, ChatAction, ChatActionKind, ChatFrom, ChatHistory, ChatMessage, ChatMode, ChatRequest, ChatRequestKind, ChatRole, MsgState};
use studio_core::events::Level;

#[derive(Default)]
pub struct EditorChatUi {
    input: Option<Entity<TextInput>>,
    mode: ChatMode,
    /// Selected conversation (None = the most recent one).
    conversation: Option<String>,
    history: ChatHistory,
    loaded_ms: i64,
    /// Apply waiting for its second click: (idea, message).
    confirm_apply: Option<(String, String)>,
    poll_scheduled: bool,
}

/// Split Markdown-ish text into (is_code, text) blocks on ``` fences.
pub fn blocks(text: &str) -> Vec<(bool, String)> {
    let mut out = vec![];
    let mut code = false;
    let mut cur = String::new();
    for line in text.lines() {
        if line.trim_start().starts_with("```") {
            if !cur.trim().is_empty() || code {
                out.push((code, cur.trim_end_matches('\n').to_owned()));
            }
            cur.clear();
            code = !code;
            continue;
        }
        cur.push_str(line);
        cur.push('\n');
    }
    if !cur.trim().is_empty() {
        out.push((code, cur.trim_end_matches('\n').to_owned()));
    }
    out
}

fn new_id(prefix: &str) -> String {
    use std::sync::atomic::{AtomicU64, Ordering};
    static N: AtomicU64 = AtomicU64::new(0);
    format!("{prefix}{}{:03}", studio_core::db::now_ms(), N.fetch_add(1, Ordering::Relaxed) % 1000)
}

impl StudioApp {
    fn chat_root(&self) -> Option<std::path::PathBuf> {
        self.backend.studio().map(|s| s.paths.root.clone())
    }

    fn chat_refresh(&mut self, force: bool, cx: &mut Context<Self>) {
        if self.chat_ui.input.is_none() {
            let i = cx.new(|cx| TextInput::new(cx, "Ask about the project, or describe a change (Edit mode) — Enter to send", true));
            cx.subscribe(&i, |this: &mut Self, _, ev: &InputEvent, cx| {
                if let InputEvent::Submit(t) = ev {
                    let t = t.clone();
                    this.chat_send(t, cx);
                }
            })
            .detach();
            self.chat_ui.input = Some(i);
        }
        let now = studio_core::db::now_ms();
        if !force && now - self.chat_ui.loaded_ms < 400 {
            return;
        }
        self.chat_ui.loaded_ms = now;
        if let Some(root) = self.chat_root() {
            self.chat_ui.history = ChatHistory::load(&root);
        }
    }

    fn chat_current(&self) -> Option<String> {
        self.chat_ui.conversation.clone().or_else(|| self.chat_ui.history.conversations.iter().max_by_key(|c| c.updated_ms).map(|c| c.id.clone()))
    }

    fn chat_send(&mut self, text: String, cx: &mut Context<Self>) {
        let text = text.trim().to_owned();
        let Some(root) = self.chat_root() else {
            self.backend.log(Level::Warn, "chat", "open a project first");
            return;
        };
        if text.is_empty() {
            return;
        }
        let conversation = self.chat_current().unwrap_or_else(|| new_id("c"));
        let req = ChatRequest { id: new_id("s"), conversation: conversation.clone(), mode: self.chat_ui.mode, text, from: ChatFrom::Studio, created_at: ec::now_ms(), ..Default::default() };
        match ec::send(&root, &req) {
            Ok(()) => {
                self.chat_ui.conversation = Some(conversation);
                if let Some(i) = &self.chat_ui.input {
                    i.update(cx, |t, _| t.text.clear());
                }
            }
            Err(e) => self.backend.log(Level::Error, "chat", format!("{e:#}")),
        }
        self.chat_ui.loaded_ms = 0;
        cx.notify();
    }

    fn chat_act(&mut self, kind: ChatActionKind, idea: Option<String>, message: Option<String>, cx: &mut Context<Self>) {
        let Some(root) = self.chat_root() else { return };
        let conversation = if kind == ChatActionKind::NewConversation { new_id("c") } else { self.chat_current().unwrap_or_else(|| "default".into()) };
        let req = ChatRequest {
            id: new_id("a"),
            conversation: conversation.clone(),
            kind: ChatRequestKind::Action,
            action: Some(ChatAction { kind, idea, message }),
            from: ChatFrom::Studio,
            created_at: ec::now_ms(),
            ..Default::default()
        };
        if let Err(e) = ec::send(&root, &req) {
            self.backend.log(Level::Error, "chat", format!("{e:#}"));
        }
        if kind == ChatActionKind::NewConversation {
            self.chat_ui.conversation = Some(conversation);
        }
        self.chat_ui.loaded_ms = 0;
        cx.notify();
    }

    /// While a reply is pending, re-render every ~400 ms (the engine writes the stream files).
    fn chat_schedule_poll(&mut self, cx: &mut Context<Self>) {
        if self.chat_ui.poll_scheduled {
            return;
        }
        self.chat_ui.poll_scheduled = true;
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(std::time::Duration::from_millis(400)).await;
            let _ = this.update(cx, |app, cx| {
                app.chat_ui.poll_scheduled = false;
                cx.notify();
            });
        })
        .detach();
    }

    fn chat_message(&self, m: &ChatMessage, root: &std::path::Path, cx: &mut Context<Self>) -> gpui::Div {
        let (text, state) = if m.role == ChatRole::Assistant && m.state.is_pending() {
            match ec::read_stream(root, &m.id) {
                Some(s) => (s.text, s.state),
                None => (m.text.clone(), m.state),
            }
        } else {
            (m.text.clone(), m.state)
        };
        let (who, border, bg) = match m.role {
            ChatRole::User => (if m.from == ChatFrom::Unity { "You (Unity)" } else { "You" }, ACCENT, PANEL),
            ChatRole::Assistant => ("Studio", if state == MsgState::Error { ERR } else { BORDER }, PANEL2),
            ChatRole::System => ("", BORDER, BG),
        };
        let mut head = div().flex().items_center().gap_1();
        if !who.is_empty() {
            head = head.child(div().text_xs().text_color(rgb(MUTED)).child(who.to_owned()));
        }
        head = head.child(chip(m.mode.label(), if m.mode == ChatMode::Edit { WARN } else { MUTED }));
        if m.role == ChatRole::Assistant {
            let c = match state {
                MsgState::Error => ERR,
                MsgState::Ready | MsgState::Applied | MsgState::Done => OK,
                MsgState::Discarded => MUTED,
                _ => ACCENT,
            };
            head = head.child(chip(state.label(), c));
        }
        if let Some(s) = &m.selection_summary {
            head = head.child(chip(format!("selection: {s}"), MUTED));
        }
        let mut body = div().flex().flex_col().gap_1();
        if text.trim().is_empty() && state.is_pending() {
            body = body.child(div().text_sm().text_color(rgb(MUTED)).child(state.label()));
        }
        for (code, t) in blocks(&text) {
            body = body.child(if code {
                div().px_2().py_1().rounded_md().bg(rgb(BG)).font_family(MONO).text_xs().text_color(rgb(TEXT)).child(t)
            } else {
                div().text_sm().text_color(rgb(if m.role == ChatRole::System { MUTED } else { TEXT })).child(t)
            });
        }
        let mut card = div().flex().flex_col().gap_1().p_2().rounded_md().border_1().border_color(rgb(border)).bg(rgb(bg)).child(head).child(body);
        if m.role == ChatRole::Assistant && state == MsgState::Ready {
            if let Some(idea) = m.idea.clone() {
                let confirming = self.chat_ui.confirm_apply.as_ref().is_some_and(|(i, _)| *i == idea);
                let (i1, i2, i3, mid) = (idea.clone(), idea.clone(), idea.clone(), m.id.clone());
                let (mid2, mid3) = (mid.clone(), mid.clone());
                let mut actions = div().flex().items_center().gap_1().child(button(SharedString::from(format!("ch-rev-{}", m.id)), "Review in studio", ACCENT).on_click(cx.listener(
                    move |this, _, _, cx| {
                        this.chat_act(ChatActionKind::Review, Some(i1.clone()), Some(mid.clone()), cx);
                    },
                )));
                if confirming {
                    actions = actions
                        .child(div().text_xs().text_color(rgb(WARN)).child("Merge this edit into your project?"))
                        .child(primary(SharedString::from(format!("ch-yes-{}", m.id)), "Apply", OK).on_click(cx.listener(move |this, _, _, cx| {
                            this.chat_ui.confirm_apply = None;
                            this.chat_act(ChatActionKind::Apply, Some(i2.clone()), Some(mid2.clone()), cx);
                        })))
                        .child(button(SharedString::from(format!("ch-no-{}", m.id)), "Cancel", MUTED).on_click(cx.listener(|this, _, _, cx| {
                            this.chat_ui.confirm_apply = None;
                            cx.notify();
                        })));
                } else {
                    let i4 = idea.clone();
                    actions = actions
                        .child(button(SharedString::from(format!("ch-apply-{}", m.id)), "Apply…", OK).on_click(cx.listener(move |this, _, _, cx| {
                            this.chat_ui.confirm_apply = Some((i4.clone(), String::new()));
                            cx.notify();
                        })))
                        .child(button(SharedString::from(format!("ch-disc-{}", m.id)), "Discard", MUTED).on_click(cx.listener(move |this, _, _, cx| {
                            this.chat_act(ChatActionKind::Discard, Some(i3.clone()), Some(mid3.clone()), cx);
                        })));
                }
                card = card.child(actions);
            }
        }
        if m.role == ChatRole::User {
            div().flex().justify_end().child(div().max_w(px(720.)).child(card))
        } else {
            div().flex().child(div().max_w(px(820.)).child(card))
        }
    }

    pub(super) fn editor_chat_tab(&mut self, cx: &mut Context<Self>) -> impl IntoElement {
        self.chat_refresh(false, cx);
        let Some(root) = self.chat_root() else {
            return div().flex().flex_col().gap_1().child(section("CHAT")).child(div().text_sm().text_color(rgb(MUTED)).child("Open a project to chat with it (Setup tab)."));
        };
        let current = self.chat_current();
        // conversation list
        let mut convs: Vec<_> = self.chat_ui.history.conversations.iter().map(|c| (c.id.clone(), c.title.clone(), c.updated_ms, c.messages.len())).collect();
        convs.sort_by_key(|c| std::cmp::Reverse(c.2));
        let mut list = div()
            .flex()
            .flex_col()
            .gap_1()
            .w(px(230.))
            .child(button("ch-new", "+ New chat", ACCENT).on_click(cx.listener(|this, _, _, cx| this.chat_act(ChatActionKind::NewConversation, None, None, cx))));
        for (id, title, when, n) in convs.iter().take(30) {
            let on = current.as_deref() == Some(id.as_str());
            let id2 = id.clone();
            list = list.child(
                div()
                    .id(SharedString::from(format!("ch-c-{id}")))
                    .px_2()
                    .py_1()
                    .rounded_md()
                    .cursor_pointer()
                    .bg(rgb(if on { PANEL2 } else { PANEL }))
                    .border_1()
                    .border_color(rgb(if on { ACCENT } else { BORDER }))
                    .child(div().text_sm().text_color(rgb(TEXT)).child(if title.is_empty() { "Chat".to_owned() } else { title.clone() }))
                    .child(div().text_xs().text_color(rgb(MUTED)).child(format!("{} · {n} message(s)", crate::widgets::ts_label(*when))))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.chat_ui.conversation = Some(id2.clone());
                        cx.notify();
                    })),
            );
        }

        // messages
        let mut msgs = div().flex().flex_col().gap_2().flex_1();
        let mut pending = false;
        match current.as_ref().and_then(|c| self.chat_ui.history.conversation(c)).cloned() {
            None => {
                msgs = msgs.child(div().text_sm().text_color(rgb(MUTED)).child(
                    "No conversation yet. Ask a question (Ask = read-only answer) or describe a change (Edit = a Quick Edit in its own worktree you review and apply). \
                     The same chat is in Unity: Window → Studio → Agent Studio → Chat — there you can include the current selection.",
                ));
            }
            Some(c) => {
                for m in &c.messages {
                    pending |= m.state.is_pending();
                    msgs = msgs.child(self.chat_message(m, &root, cx));
                }
            }
        }
        if pending {
            self.chat_schedule_poll(cx);
        }

        // composer
        let mut modes = div().flex().items_center().gap_1();
        for (m, tip) in [(ChatMode::Ask, "read-only answer"), (ChatMode::Edit, "Quick Edit you review & apply"), (ChatMode::Auto, "pick by wording")] {
            let on = self.chat_ui.mode == m;
            modes = modes.child(button(SharedString::from(format!("ch-m-{}", m.label())), format!("{} — {tip}", m.label()), if on { ACCENT } else { MUTED }).on_click(cx.listener(move |this, _, _, cx| {
                this.chat_ui.mode = m;
                cx.notify();
            })));
        }
        let composer = div()
            .flex()
            .flex_col()
            .gap_1()
            .child(modes)
            .child(div().flex().items_end().gap_1().child(div().flex_1().children(self.chat_ui.input.clone())).child(primary("ch-send", "Send", ACCENT).on_click(cx.listener(|this, _, _, cx| {
                let t = this.chat_ui.input.as_ref().map(|i| i.read(cx).text.clone()).unwrap_or_default();
                this.chat_send(t, cx);
            }))));

        div()
            .flex()
            .flex_col()
            .gap_1()
            .child(section("Project conversations"))
            .child(div().flex().gap_3().when(self.nav.window_width < 960., |d| d.flex_col()).child(list).child(div().flex().flex_col().gap_2().when(self.nav.window_width >= 960., |d| d.flex_1()).child(msgs).child(composer)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splits_code_fences() {
        let b = blocks("Use this:\n```csharp\nvoid Jump() {}\n```\nThen compile.");
        assert_eq!(b, vec![(false, "Use this:".to_owned()), (true, "void Jump() {}".to_owned()), (false, "Then compile.".to_owned())]);
        assert_eq!(blocks("plain"), vec![(false, "plain".to_owned())]);
        assert_eq!(blocks("```\nunterminated"), vec![(true, "unterminated".to_owned())]);
        assert!(blocks("").is_empty());
        assert_ne!(new_id("s"), new_id("s"));
        assert!(ec::is_safe_id(&new_id("c")));
    }
}
