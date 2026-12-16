//! Discover pending local decisions by source without decoding every asset.
use super::*;

pub(super) struct Shelf {
    token: Arc<()>,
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
            entries: None,
            page: 0,
        });
        let work = self
            .backend
            .rt
            .spawn_blocking(move || forge::pending_sources(&root));
        cx.spawn(async move |app, cx| {
            let result = work
                .await
                .unwrap_or_else(|_| Err(anyhow::anyhow!("Staging unavailable")));
            let _ = app.update(cx, |app, cx| {
                let Some(current) = app.editor.variants.shelf.as_mut() else {
                    return;
                };
                if Arc::ptr_eq(&current.token, &token) {
                    current.entries = Some(result);
                    cx.notify();
                }
            });
        })
        .detach();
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
