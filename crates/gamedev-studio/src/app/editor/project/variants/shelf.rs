//! Discover pending and approved work by source without decoding every asset.
use super::*;
use studio_core::review::ImportReceipt;
type Approvals = Vec<(forge::Origin, ImportReceipt)>;

pub(super) struct Shelf {
    token: Arc<()>,
    root: PathBuf,
    approved: Option<Result<Approvals>>,
    show_approved: bool,
    approved_page: usize,
    entries: Option<Result<Vec<(forge::Origin, i64)>>>,
    page: usize,
}

impl StudioApp {
    pub(in crate::app::editor) fn observe_forge(&mut self, cx: &mut Context<Self>) {
        let v = &self.editor.variants;
        if v.source.is_some() || v.shelf.is_some() || !self.manual_writes() {
            return;
        }
        let Some(root) = self.output_root() else {
            return;
        };
        let token = Arc::new(());
        self.editor.variants.shelf = Some(Shelf {
            token: token.clone(),
            root: root.clone(),
            approved: None,
            show_approved: false,
            approved_page: 0,
            entries: None,
            page: 0,
        });
        let work = self.backend.rt.spawn_blocking(move || {
            (
                forge::pending_sources(&root),
                forge::approved_sources(&root),
            )
        });
        cx.spawn(async move |app, cx| {
            let (result, approved) = work.await.unwrap_or_else(|_| {
                (
                    Err(anyhow::anyhow!("Staging unavailable")),
                    Err(anyhow::anyhow!("History unavailable")),
                )
            });
            let _ = app.update(cx, |app, cx| {
                let Some(current) = app.editor.variants.shelf.as_mut() else {
                    return;
                };
                if Arc::ptr_eq(&current.token, &token) {
                    current.entries = Some(result);
                    current.approved = Some(approved);
                    cx.notify();
                }
            });
        })
        .detach();
    }

    pub(super) fn approved_list(&self, cx: &mut Context<Self>) -> Option<Div> {
        let shelf = self.editor.variants.shelf.as_ref()?;
        let result = shelf.approved.as_ref()?;
        let Ok(entries) = result else {
            return Some(
                row()
                    .flex_wrap()
                    .child(label("Approval history unavailable").text_xs())
                    .child(
                        button("retry-approvals", "Refresh", MUTED).on_click(cx.listener(
                            |app, _, _, cx| {
                                app.editor.variants.shelf = None;
                                cx.notify();
                            },
                        )),
                    ),
            );
        };
        if entries.is_empty() {
            return None;
        }
        let mut header = row()
            .flex_wrap()
            .child(
                measure(
                    self,
                    "approved-list",
                    button(
                        "approved-list",
                        if shelf.show_approved {
                            "Hide approvals".to_owned()
                        } else {
                            format!("Approved ({})", entries.len())
                        },
                        ACCENT,
                    ),
                )
                .on_click(cx.listener(|app, _, _, cx| {
                    if let Some(shelf) = app.editor.variants.shelf.as_mut() {
                        shelf.show_approved = !shelf.show_approved;
                        cx.notify();
                    }
                })),
            )
            .child(label("Local history").text_xs())
            .child(div().flex_1());
        if !shelf.show_approved {
            return Some(header);
        }
        const PAGE: usize = 3;
        for (id, title, enabled, page) in [
            (
                "approved-prev",
                "Previous",
                shelf.approved_page > 0,
                shelf.approved_page.saturating_sub(1),
            ),
            (
                "approved-next",
                "Next",
                (shelf.approved_page + 1) * PAGE < entries.len(),
                shelf.approved_page + 1,
            ),
        ] {
            if enabled {
                header = header.child(measure(self, id, button(id, title, ACCENT)).on_click(
                    cx.listener(move |app, _, _, cx| {
                        if let Some(shelf) = app.editor.variants.shelf.as_mut() {
                            shelf.approved_page = page;
                            cx.notify();
                        }
                    }),
                ));
            }
        }
        let mut panel = div()
            .flex()
            .flex_col()
            .gap_1()
            .p_2()
            .rounded_md()
            .bg(rgb(0x191e28))
            .child(header)
            .child(label("Latest approval per source · Read only").text_xs());
        for (i, (origin, receipt)) in entries
            .iter()
            .skip(shelf.approved_page * PAGE)
            .take(PAGE)
            .enumerate()
        {
            let entry = (origin.clone(), receipt.clone());
            let mut open = button(("browse-approval", receipt.id as usize), "Inspect", ACCENT);
            if i == 0 {
                open = measure(self, "inspect-approval", open);
            }
            panel = panel.child(
                row()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .child(name(&origin.source))
                            .id(("approved-name", receipt.id as usize))
                            .tooltip(crate::app::perf::tip(
                                origin.source.to_string_lossy().into_owned(),
                            )),
                    )
                    .child(label(format!("{} · r{}", origin.recipe, receipt.revision)).text_xs())
                    .child(
                        label(receipt.branch.clone())
                            .text_xs()
                            .max_w(px(110.))
                            .truncate(),
                    )
                    .child(open.on_click(cx.listener(move |app, _, _, cx| {
                        let Some(root) = app.output_root() else {
                            return;
                        };
                        if app.tab != Tab::Forge || !app.manual_writes() {
                            return;
                        }
                        let v = &mut app.editor.variants;
                        if v.source.is_some()
                            || v.busy.is_some()
                            || !v.shelf.as_ref().is_some_and(|s| {
                                s.root == root
                                    && s.show_approved
                                    && s.approved
                                        .as_ref()
                                        .and_then(|r| r.as_ref().ok())
                                        .is_some_and(|list| list.contains(&entry))
                            })
                        {
                            return;
                        }
                        v.root = Some(root);
                        v.source = Some(entry.0.source.clone());
                        v.archive_only = true;
                        app.open_approval(entry.clone(), cx);
                    }))),
            );
        }
        Some(panel)
    }

    pub(super) fn staged_list(&self, cx: &mut Context<Self>) -> Option<Div> {
        let shelf = self.editor.variants.shelf.as_ref()?;
        let entries = shelf.entries.as_ref()?;
        let reload =
            button("reload-staging", "Refresh", MUTED).on_click(cx.listener(|s, _, _, cx| {
                s.editor.variants.shelf = None;
                cx.notify();
            }));
        let Ok(entries) = entries else {
            return Some(
                row()
                    .child(label("Staging unavailable. Check the local queue."))
                    .child(reload),
            );
        };
        if entries.is_empty() {
            return None;
        }
        const PAGE: usize = 3;
        let mut head = row()
            .child(chip(format!("{} staged", entries.len()), ACCENT))
            .child(div().flex_1());
        for (id, title, show, forward) in [
            ("prev-staged", "Previous", shelf.page > 0, false),
            (
                "next-staged",
                "Next",
                (shelf.page + 1) * PAGE < entries.len(),
                true,
            ),
        ] {
            if show {
                head = head.child(button(id, title, ACCENT).on_click(cx.listener(
                    move |s, _, _, cx| {
                        if let Some(current) = s.editor.variants.shelf.as_mut() {
                            current.page = if forward {
                                current.page + 1
                            } else {
                                current.page.saturating_sub(1)
                            };
                            cx.notify();
                        }
                    },
                )));
            }
        }
        let mut list = div()
            .flex()
            .flex_col()
            .gap_1()
            .p_2()
            .rounded_md()
            .bg(rgb(0x191e28))
            .child(head.child(reload));
        for (index, (origin, revision)) in entries
            .iter()
            .enumerate()
            .skip(shelf.page * PAGE)
            .take(PAGE)
        {
            let path = origin.source.clone();
            let mut select = button(("staged-source", index), "Resume", ACCENT);
            if index == 0 {
                select = measure(self, "resume", select);
            }
            list = list.child(
                row()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .child(name(&path))
                            .id(("staged-name", index))
                            .tooltip(crate::app::perf::tip(path.to_string_lossy().into_owned())),
                    )
                    .child(label(format!("{} · r{}", origin.recipe, revision)))
                    .child(select.on_click(
                        cx.listener(move |s, _, _, cx| s.open_variants(path.clone(), cx)),
                    )),
            );
        }
        Some(list)
    }
}
