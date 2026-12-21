//! Chat tab: the same conversations as the Unity Agent Studio window's Chat tab (both render
//! `Library/AgentBridge/chat/history.json`; messages typed here go through the same mailbox).
//! Core: `studio_core::editor_chat` + `studio_core::engine::chat`.

use super::{StudioApp, Tab};
use std::{path::Path, sync::Arc};
#[cfg(debug_assertions)]
mod replay;
mod session;
use crate::widgets::{button, chip, primary, section, theme::*, InputEvent, TextInput};
use gpui::{div, prelude::*, px, rgb, Context, Entity, SharedString};
pub(super) use session::Draft;
use session::Edit;
use studio_core::editor_chat::{
    self as ec, ChatAction, ChatActionKind, ChatFrom, ChatHistory, ChatMessage, ChatMode,
    ChatRequest, ChatRequestKind, ChatRole, MsgState,
};
use studio_core::events::Level;

#[derive(Default)]
pub struct EditorChatUi {
    input: Option<Entity<TextInput>>,
    draft: Draft,
    controls: Arc<()>,
    history: ChatHistory,
    loaded_ms: i64,
    confirm_apply: Option<Edit>,
    waiting_until: i64,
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
    format!(
        "{prefix}{}{:03}",
        studio_core::db::now_ms(),
        N.fetch_add(1, Ordering::Relaxed) % 1000
    )
}

impl StudioApp {
    pub(super) fn park_chat(&mut self, cx: &mut Context<Self>) -> Draft {
        let mut old = std::mem::take(&mut self.chat_ui);
        if let Some(field) = old.input.take() {
            old.draft.text = field.update(cx, |value, _| value.take());
        }
        old.draft
    }

    pub(super) fn restore_chat(&mut self, draft: Draft) {
        self.chat_ui = EditorChatUi {
            draft,
            ..Default::default()
        };
    }

    fn chat_root(&self) -> Option<std::path::PathBuf> {
        let studio = self.backend.studio()?;
        (self.tab == Tab::Chat
            && self.workspace_ui.owns_draft(&studio)
            && self.chat_ui.draft.belongs(&studio.paths.root))
        .then(|| studio.paths.root.clone())
    }

    fn chat_click<F>(
        &self,
        cx: &Context<Self>,
        apply: F,
    ) -> impl Fn(&gpui::ClickEvent, &mut gpui::Window, &mut gpui::App) + 'static + use<F>
    where
        F: Fn(&mut Self, &gpui::ClickEvent, &mut gpui::Window, &mut Context<Self>) + 'static,
    {
        let ticket = Arc::downgrade(&self.chat_ui.controls);
        let view = cx.entity().downgrade();
        move |event: &gpui::ClickEvent, w: &mut gpui::Window, app: &mut gpui::App| {
            let _ = view.update(app, |this, cx| {
                if ticket.ptr_eq(&Arc::downgrade(&this.chat_ui.controls))
                    && this.chat_root().is_some()
                {
                    apply(this, event, w, cx);
                }
            });
        }
    }

    fn chat_new_context(&mut self) {
        self.chat_ui.controls = Arc::new(());
        self.chat_ui.confirm_apply = None;
        self.chat_ui.poll_scheduled = false;
    }

    fn chat_choose(&mut self, id: Option<String>, cx: &mut Context<Self>) {
        let old = self
            .chat_ui
            .input
            .take()
            .map(|i| i.update(cx, |f, _| f.take()))
            .unwrap_or_else(|| std::mem::take(&mut self.chat_ui.draft.text));
        self.chat_ui.draft.select(id, old);
        self.chat_new_context();
        self.chat_ui.loaded_ms = 0;
        cx.notify();
    }

    fn chat_refresh(&mut self, root: &Path, cx: &mut Context<Self>) {
        let now = studio_core::db::now_ms();
        if now - self.chat_ui.loaded_ms >= 400 {
            let ui = &mut self.chat_ui;
            ui.loaded_ms = now;
            ui.history = ChatHistory::load(root);
            ui.draft.observe(root, &ui.history);
            if ui
                .confirm_apply
                .as_ref()
                .is_some_and(|target| !target.ready(&ui.history))
            {
                self.chat_new_context();
            }
        }
        if self.chat_ui.input.is_none() {
            let text = std::mem::take(&mut self.chat_ui.draft.text);
            let i = cx.new(|cx| {
                let mut field = TextInput::new(
                    cx,
                    "Ask about the project, or describe a change in Edit mode",
                    true,
                );
                field.text = text;
                field
            });
            cx.subscribe(&i, |this: &mut Self, field, ev: &InputEvent, cx| {
                if let InputEvent::Submit(t) = ev {
                    if this.chat_ui.input.as_ref() == Some(&field) {
                        this.chat_send(t.clone(), cx);
                    }
                }
            })
            .detach();
            self.chat_ui.input = Some(i);
        }
    }

    fn chat_send(&mut self, text: String, cx: &mut Context<Self>) {
        #[cfg(debug_assertions)]
        if replay::refuse_dispatch() {
            return;
        }
        let (Some(root), Some(field)) = (self.chat_root(), self.chat_ui.input.as_ref()) else {
            return;
        };
        let input = field.read(cx);
        match self
            .chat_ui
            .draft
            .post(&root, &text, &input.text, input.composition_pending())
        {
            Ok(false) => return,
            Ok(true) => {
                field.update(cx, |t, cx| {
                    t.take();
                    cx.notify();
                });
                self.chat_new_context();
                self.chat_ui.waiting_until = ec::now_ms() + 10_000;
            }
            Err(e) => self.backend.log(Level::Error, "chat", format!("{e:#}")),
        }
        self.chat_ui.loaded_ms = 0;
        cx.notify();
    }

    fn chat_act(&mut self, kind: ChatActionKind, edit: Option<Edit>, cx: &mut Context<Self>) {
        #[cfg(debug_assertions)]
        if replay::refuse_dispatch() {
            return;
        }
        let Some(root) = self.chat_root() else { return };
        let conversation = match &edit {
            None if kind == ChatActionKind::NewConversation => new_id("c"),
            Some(target)
                if self.chat_ui.draft.can_act(
                    target,
                    kind,
                    self.chat_ui.confirm_apply.as_ref(),
                    &root,
                ) =>
            {
                target.conversation.clone()
            }
            _ => {
                self.chat_new_context();
                self.chat_ui.loaded_ms = 0;
                self.backend.log(
                    Level::Warn,
                    "chat",
                    "This reply changed. Reopen the current review before continuing.",
                );
                cx.notify();
                return;
            }
        };
        let req = ChatRequest {
            id: new_id("a"),
            conversation: conversation.clone(),
            kind: ChatRequestKind::Action,
            action: Some(ChatAction {
                kind,
                idea: edit.as_ref().map(|e| e.idea.clone()),
                message: edit.as_ref().map(|e| e.message.clone()),
            }),
            from: ChatFrom::Studio,
            created_at: ec::now_ms(),
            ..Default::default()
        };
        match ec::send(&root, &req) {
            Err(e) => self.backend.log(Level::Error, "chat", format!("{e:#}")),
            Ok(()) => {
                if kind == ChatActionKind::NewConversation {
                    self.chat_choose(Some(conversation), cx);
                } else if let Some(target) = edit.filter(|_| kind != ChatActionKind::Review) {
                    self.chat_ui.draft.submitted(target);
                }
                self.chat_ui.waiting_until = ec::now_ms() + 10_000;
            }
        }
        self.chat_new_context();
        self.chat_ui.loaded_ms = 0;
        cx.notify();
    }

    /// While a reply is pending, re-render every ~400 ms (the engine writes the stream files).
    fn chat_schedule_poll(&mut self, cx: &mut Context<Self>) {
        if self.chat_ui.poll_scheduled {
            return;
        }
        self.chat_ui.poll_scheduled = true;
        let ticket = Arc::downgrade(&self.chat_ui.controls);
        cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(std::time::Duration::from_millis(400))
                .await;
            let _ = this.update(cx, |app, cx| {
                if !ticket.ptr_eq(&Arc::downgrade(&app.chat_ui.controls)) {
                    return;
                }
                app.chat_ui.poll_scheduled = false;
                cx.notify();
            });
        })
        .detach();
    }

    fn chat_message(
        &self,
        conversation: &str,
        m: &ChatMessage,
        root: &Path,
        cx: &mut Context<Self>,
    ) -> gpui::Div {
        let (text, state) = if m.role == ChatRole::Assistant && m.state.is_pending() {
            match session::stream_for(root, conversation, &m.id) {
                Some(s) => (s.text, s.state),
                None => (m.text.clone(), m.state),
            }
        } else {
            (m.text.clone(), m.state)
        };
        let (who, border, bg) = match m.role {
            ChatRole::User => (
                if m.from == ChatFrom::Unity {
                    "You (Unity)"
                } else {
                    "You"
                },
                ACCENT,
                PANEL,
            ),
            ChatRole::Assistant => (
                "Studio",
                if state == MsgState::Error {
                    ERR
                } else {
                    BORDER
                },
                PANEL2,
            ),
            ChatRole::System => ("", BORDER, BG),
        };
        let mut head = div().flex().items_center().gap_1();
        if !who.is_empty() {
            head = head.child(div().text_xs().text_color(rgb(MUTED)).child(who.to_owned()));
        }
        head = head.child(chip(
            m.mode.label(),
            if m.mode == ChatMode::Edit {
                WARN
            } else {
                MUTED
            },
        ));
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
                div()
                    .px_2()
                    .py_1()
                    .rounded_md()
                    .bg(rgb(BG))
                    .font_family(MONO)
                    .text_xs()
                    .text_color(rgb(TEXT))
                    .child(t)
            } else {
                div()
                    .text_sm()
                    .text_color(rgb(if m.role == ChatRole::System {
                        MUTED
                    } else {
                        TEXT
                    }))
                    .child(t)
            });
        }
        let mut card = div()
            .flex()
            .flex_col()
            .gap_1()
            .p_2()
            .rounded_md()
            .border_1()
            .border_color(rgb(border))
            .bg(rgb(bg))
            .child(head)
            .child(body);
        if let Some(target) = Edit::from_message(conversation, m) {
            let review = target.clone();
            let mut actions = div().flex().items_center().flex_wrap().gap_1().child(
                button(
                    SharedString::from(format!("ch-rev-{}", m.id)),
                    "Review in studio",
                    ACCENT,
                )
                .on_click(self.chat_click(cx, move |this, _, _, cx| {
                    this.chat_act(ChatActionKind::Review, Some(review.clone()), cx)
                })),
            );
            if self.chat_ui.draft.outstanding(&target) {
                actions = actions.child(
                    div()
                        .text_xs()
                        .text_color(rgb(WARN))
                        .child("Action sent · Check the review for its outcome"),
                );
            } else if self.chat_ui.confirm_apply.as_ref() == Some(&target) {
                actions = actions
                    .child(
                        div()
                            .text_xs()
                            .text_color(rgb(WARN))
                            .child("Merge this edit into your project?"),
                    )
                    .child(
                        primary(SharedString::from(format!("ch-yes-{}", m.id)), "Apply", OK)
                            .on_click(self.chat_click(cx, move |this, _, _, cx| {
                                this.chat_act(ChatActionKind::Apply, Some(target.clone()), cx)
                            })),
                    )
                    .child(
                        button(
                            SharedString::from(format!("ch-no-{}", m.id)),
                            "Cancel",
                            MUTED,
                        )
                        .on_click(self.chat_click(cx, |this, _, _, cx| {
                            this.chat_new_context();
                            cx.notify();
                        })),
                    );
            } else {
                let apply = target.clone();
                let arm = button(
                    SharedString::from(format!("ch-apply-{}", m.id)),
                    "Apply…",
                    OK,
                );
                #[cfg(debug_assertions)]
                let arm = if m.id == "fixture-ready" {
                    replay::mark("thread-arm", arm, cx)
                } else {
                    arm
                };
                actions = actions
                    .child(arm.on_click(self.chat_click(cx, move |this, _, _, cx| {
                        this.chat_new_context();
                        this.chat_ui.confirm_apply = Some(apply.clone());
                        cx.notify();
                    })))
                    .child(
                        button(
                            SharedString::from(format!("ch-disc-{}", m.id)),
                            "Discard",
                            MUTED,
                        )
                        .on_click(self.chat_click(
                            cx,
                            move |this, _, _, cx| {
                                this.chat_act(ChatActionKind::Discard, Some(target.clone()), cx)
                            },
                        )),
                    );
            }
            card = card.child(actions);
        }
        if m.role == ChatRole::User {
            div()
                .flex()
                .justify_end()
                .child(div().max_w(px(720.)).child(card))
        } else {
            div().flex().child(div().max_w(px(820.)).child(card))
        }
    }

    pub(super) fn editor_chat_tab(&mut self, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(root) = self.chat_root() else {
            return div()
                .flex()
                .flex_col()
                .gap_1()
                .child(section("CHAT"))
                .child(
                    div()
                        .text_sm()
                        .text_color(rgb(MUTED))
                        .child("Open a project to chat with it (Setup tab)."),
                );
        };
        self.chat_refresh(&root, cx);
        let current = self.chat_ui.draft.conversation.clone();
        // conversation list
        let mut convs: Vec<_> = self
            .chat_ui
            .history
            .conversations
            .iter()
            .map(|c| {
                (
                    c.id.clone(),
                    c.title.clone(),
                    c.updated_ms,
                    c.messages.len(),
                )
            })
            .collect();
        convs.sort_by_key(|c| std::cmp::Reverse(c.2));
        let mut list = div().flex().flex_col().gap_1().w(px(230.)).child(
            button("ch-new", "+ New chat", ACCENT).on_click(
                self.chat_click(cx, |this, _, _, cx| {
                    this.chat_act(ChatActionKind::NewConversation, None, cx)
                }),
            ),
        );
        if self.chat_ui.draft.unnamed() {
            list = list.child(
                button("ch-unsent", "Unsent draft", MUTED)
                    .on_click(self.chat_click(cx, |this, _, _, cx| this.chat_choose(None, cx))),
            );
        }
        for (id, title, when, n) in convs.iter().take(30) {
            let on = current.as_deref() == Some(id.as_str());
            let id2 = id.clone();
            let row = div().id(SharedString::from(format!("ch-c-{id}")));
            #[cfg(debug_assertions)]
            let row = match id.as_str() {
                "primary" => replay::mark("thread-primary", row, cx),
                "second" => replay::mark("thread-second", row, cx),
                _ => row,
            };
            list = list.child(
                row.px_2()
                    .py_1()
                    .rounded_md()
                    .cursor_pointer()
                    .bg(rgb(if on { PANEL2 } else { PANEL }))
                    .border_1()
                    .border_color(rgb(if on { ACCENT } else { BORDER }))
                    .child(
                        div()
                            .text_sm()
                            .text_color(rgb(TEXT))
                            .child(if title.is_empty() {
                                "Chat".to_owned()
                            } else {
                                title.clone()
                            }),
                    )
                    .child(div().text_xs().text_color(rgb(MUTED)).child(format!(
                        "{} · {n} message(s)",
                        crate::widgets::ts_label(*when)
                    )))
                    .on_click(self.chat_click(cx, move |this, _, _, cx| {
                        if this.chat_ui.history.conversation(&id2).is_some() {
                            this.chat_choose(Some(id2.clone()), cx);
                        }
                    })),
            );
        }

        // messages
        let mut msgs = div().flex().flex_col().gap_2().flex_1();
        let mut pending = false;
        match current
            .as_ref()
            .and_then(|c| self.chat_ui.history.conversation(c))
            .cloned()
        {
            None if current.is_some() => {
                let label = if ec::now_ms() < self.chat_ui.waiting_until {
                    "Waiting for Studio to load this conversation…"
                } else {
                    "This conversation is unavailable. Choose another thread or start a new chat."
                };
                msgs = msgs.child(div().text_sm().text_color(rgb(WARN)).child(label));
            }
            None => {
                msgs = msgs.child(div().text_sm().text_color(rgb(MUTED)).child(
                    "No conversation yet. Ask a question (Ask = read-only answer) or describe a change (Edit = a Quick Edit in its own worktree you review and apply). \
                     The same chat is in Unity: Window → Studio → Agent Studio → Chat — there you can include the current selection.",
                ));
            }
            Some(c) => {
                for m in &c.messages {
                    pending |= m.state.is_pending();
                    msgs = msgs.child(self.chat_message(&c.id, m, &root, cx));
                }
            }
        }
        if pending || ec::now_ms() < self.chat_ui.waiting_until {
            self.chat_schedule_poll(cx);
        }

        // composer
        let mut modes = div().flex().items_center().gap_1();
        for (m, tip) in [
            (ChatMode::Ask, "read-only answer"),
            (ChatMode::Edit, "Quick Edit you review & apply"),
            (ChatMode::Auto, "pick by wording"),
        ] {
            let on = self.chat_ui.draft.mode == m;
            modes = modes.child(
                button(
                    SharedString::from(format!("ch-m-{}", m.label())),
                    format!("{} — {tip}", m.label()),
                    if on { ACCENT } else { MUTED },
                )
                .on_click(self.chat_click(cx, move |this, _, _, cx| {
                    this.chat_new_context();
                    this.chat_ui.draft.mode = m;
                    cx.notify();
                })),
            );
        }
        let composer = div().flex().flex_col().gap_1().child(modes).child(
            div()
                .flex()
                .items_end()
                .gap_1()
                .child(div().flex_1().children(self.chat_ui.input.clone()))
                .child(primary("ch-send", "Send", ACCENT).on_click(self.chat_click(
                    cx,
                    |this, _, _, cx| {
                        let t = this
                            .chat_ui
                            .input
                            .as_ref()
                            .map(|i| i.read(cx).text.clone())
                            .unwrap_or_default();
                        this.chat_send(t, cx);
                    },
                ))),
        );

        div()
            .flex()
            .flex_col()
            .gap_1()
            .child(section("Project conversations"))
            .child(
                div()
                    .flex()
                    .gap_3()
                    .when(self.nav.window_width < 960., |d| d.flex_col())
                    .child(list)
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap_2()
                            .when(self.nav.window_width >= 960., |d| d.flex_1())
                            .child(msgs)
                            .child(composer),
                    ),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splits_code_fences() {
        let b = blocks("Use this:\n```csharp\nvoid Jump() {}\n```\nThen compile.");
        assert_eq!(
            b,
            vec![
                (false, "Use this:".to_owned()),
                (true, "void Jump() {}".to_owned()),
                (false, "Then compile.".to_owned())
            ]
        );
        assert_eq!(blocks("plain"), vec![(false, "plain".to_owned())]);
        assert_eq!(
            blocks("```\nunterminated"),
            vec![(true, "unterminated".to_owned())]
        );
        assert!(blocks("").is_empty());
        assert_ne!(new_id("s"), new_id("s"));
        assert!(ec::is_safe_id(&new_id("c")));
    }
}
