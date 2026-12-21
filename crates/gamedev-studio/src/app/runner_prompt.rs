//! Keep the user's exact launch intent until the other projects have replied.
use super::{settings::account, *};

pub(super) enum Action {
    Submit(String, Vec<String>, Vec<PathBuf>, Option<String>),
    Approve(String),
    Auto,
}

pub(super) struct Pending {
    root: PathBuf,
    binding: Option<(String, String)>,
    action: Action,
    others: Vec<account::OtherRun>,
    checking: bool,
    failed: bool,
}

impl StudioApp {
    pub(super) fn review_launch(&mut self, root: PathBuf, action: Action, cx: &mut Context<Self>) {
        if self.launch_check.is_some() {
            return;
        }
        let binding = account::binding(&root);
        self.launch_check = Some(Pending {
            root,
            binding,
            action,
            others: vec![],
            checking: false,
            failed: false,
        });
        self.check_launch(false, cx);
    }

    fn check_launch(&mut self, pause: bool, cx: &mut Context<Self>) {
        let Some(check) = self.launch_check.as_mut() else {
            return;
        };
        let Some(identity) = check.binding.clone() else {
            return self.finish_launch(cx);
        };
        let mut siblings = Vec::new();
        for project in self.backend.config().projects {
            let Ok(root) = project.path.canonicalize() else {
                continue;
            };
            if let Some((owner, id)) = account::binding(&root) {
                if owner == identity.0 && id != identity.1 && !siblings.contains(&id) {
                    siblings.push(id);
                }
            }
        }
        if siblings.is_empty() {
            return self.finish_launch(cx);
        }
        check.checking = true;
        let holds = if pause { check.others.clone() } else { vec![] };
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { account::competing_work(&identity, &siblings, &holds) })
                .await;
            let _ = this.update(cx, |app, cx| {
                let Some(check) = app.launch_check.as_mut() else {
                    return;
                };
                check.checking = false;
                check.failed = result.is_err();
                if let Ok(others) = result {
                    check.others = others;
                    if check.others.is_empty() {
                        app.finish_launch(cx);
                    }
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn cancel_launch(&mut self, cx: &mut Context<Self>) {
        if let Some(Pending {
            action: Action::Submit(text, _, refs, _),
            ..
        }) = self.launch_check.take()
        {
            self.prompt.update(cx, |p, cx| {
                if !p.text.is_empty() {
                    p.text.push('\n');
                }
                p.text.push_str(&text);
                cx.notify();
            });
            self.attachments.extend(refs);
        }
        cx.notify();
    }

    fn finish_launch(&mut self, cx: &mut Context<Self>) {
        let Some(p) = self.launch_check.as_ref() else {
            return;
        };
        if p.checking || p.failed {
            return;
        }
        let Some(studio) = self.backend.studio().filter(|s| {
            s.paths.root == p.root && !s.draining() && p.binding == account::binding(&p.root)
        }) else {
            self.backend.log(
                Level::Warn,
                "runner",
                "Project changed. Reopen the original project or cancel this request.",
            );
            return;
        };
        match self.launch_check.take().unwrap().action {
            Action::Submit(text, labels, refs, saved_draft) => self.backend.spawn("submit", async move {
                studio.clone().submit_with_refs(text, labels, refs).await?;
                workspace::local_request::retire(&studio.db, saved_draft.as_deref());
                Ok(())
            }),
            Action::Approve(idea) => self.backend.spawn("gate", async move {
                studio.decide_gate(idea, GateDecision::Approve).await
            }),
            Action::Auto => {
                if studio
                    .db
                    .meta_set("account-auto-enabled", "yes")
                    .and_then(|_| studio.db.meta_set("account-auto-hold", "no"))
                    .is_ok()
                {
                    studio.autopilot_clear_stop();
                    self.backend.log(
                        Level::Info,
                        "autopilot",
                        "Autopilot started for this project.",
                    );
                } else {
                    self.backend.log(
                        Level::Error,
                        "autopilot",
                        "Could not save the project setting.",
                    );
                }
            }
        }
        cx.notify();
    }

    pub(super) fn launch_banner(&self, cx: &mut Context<Self>) -> Option<impl IntoElement> {
        let p = self.launch_check.as_ref()?;
        let header = if p.checking {
            "Checking this Mac’s other projects…"
        } else if p.failed {
            "Could not confirm all project states. Nothing new started. Check for partial pauses."
        } else {
            "Other work is active on this Mac. Running together shares its resources."
        };
        Some(
            div()
                .flex()
                .flex_col()
                .gap_1()
                .p_2()
                .bg(rgb(PANEL2))
                .child(div().text_sm().text_color(rgb(WARN)).child(header))
                .when(!p.checking, |d| {
                    d.child(
                        div()
                            .id("other-work")
                            .max_h(px(120.))
                            .overflow_y_scroll()
                            .children(
                                p.others
                                    .iter()
                                    .map(|r| div().text_xs().child(r.name.clone())),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .gap_2()
                            .when(!p.failed, |d| {
                                d.child(
                                    button("runner-together", "Run together", ACCENT).on_click(
                                        cx.listener(|app, _, _, cx| app.finish_launch(cx)),
                                    ),
                                )
                                .child(
                                    button("runner-hold", "Pause other work first", WARN).on_click(
                                        cx.listener(|app, _, _, cx| app.check_launch(true, cx)),
                                    ),
                                )
                            })
                            .when(p.failed, |d| {
                                d.child(button("runner-retry", "Check again", ACCENT).on_click(
                                    cx.listener(|app, _, _, cx| app.check_launch(false, cx)),
                                ))
                            })
                            .child(
                                button("runner-cancel", "Cancel", MUTED)
                                    .on_click(cx.listener(|app, _, _, cx| app.cancel_launch(cx))),
                            ),
                    )
                }),
        )
    }
}
