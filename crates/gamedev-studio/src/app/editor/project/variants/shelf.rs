//! Discover pending and approved work by source without decoding every asset.
use super::*;
use studio_core::review::ImportReceipt;
type Approvals = Vec<(forge::Origin, ImportReceipt)>;

const PER_PAGE: usize = 3;

fn page_for(entries: &Approvals, page: usize, anchor: Option<&Path>) -> usize {
    anchor
        .and_then(|path| entries.iter().position(|(src, _)| src.source == path))
        .map(|index| index / PER_PAGE)
        .unwrap_or_else(|| page.min(entries.len().saturating_sub(1) / PER_PAGE))
}

pub(super) struct Shelf {
    token: Arc<()>,
    root: PathBuf,
    approved: Option<Result<Approvals>>,
    show_approved: bool,
    approved_page: usize,
    anchor: Option<PathBuf>,
    entries: Option<Result<Vec<(forge::Origin, i64)>>>,
    page: usize,
}

impl Shelf {
    fn turn(&mut self, token: &Arc<()>, approved: bool, shown: usize, next: usize) {
        if !Arc::ptr_eq(token, &self.token) || shown.abs_diff(next) != 1 {
            return;
        }
        if approved {
            if self.show_approved
                && self.approved_page == shown
                && self
                    .approved
                    .as_ref()
                    .is_some_and(|r| r.as_ref().is_ok_and(|v| next < v.len().div_ceil(PER_PAGE)))
            {
                self.approved_page = next;
                self.anchor = None;
            }
        } else if self.page == shown
            && self
                .entries
                .as_ref()
                .is_some_and(|r| r.as_ref().is_ok_and(|v| next < v.len().div_ceil(PER_PAGE)))
        {
            self.page = next;
        }
    }

    fn visible(&self) -> &[(forge::Origin, ImportReceipt)] {
        let rows = self
            .approved
            .as_ref()
            .and_then(|r| r.as_deref().ok())
            .unwrap_or_default();
        let start = (self.approved_page * PER_PAGE).min(rows.len());
        &rows[start..(start + PER_PAGE).min(rows.len())]
    }
    #[cfg(debug_assertions)]
    pub(super) fn staged_sample(&self) -> Option<serde_json::Value> {
        let entries = self.entries.as_ref()?.as_ref().ok()?;
        let paths = entries.iter().skip(self.page * PER_PAGE).take(PER_PAGE)
            .map(|(origin, _)| &origin.source).collect::<Vec<_>>();
        Some(json!({"page":self.page+1,"total":entries.len(),"paths":paths}))
    }

    #[cfg(debug_assertions)]
    pub(super) fn sample(&self) -> serde_json::Value {
        json!({"open":self.show_approved,"page":self.approved_page+1,
            "total":self.approved.as_ref().and_then(|r|r.as_ref().ok()).map(Vec::len),
            "paths":self.visible().iter().map(|(o,_)| &o.source).collect::<Vec<_>>(),
            "commits":self.visible().iter().map(|(_,r)| &r.commit).collect::<Vec<_>>()})
    }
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
        self.load_forge_list(root, false, 0, 0, None, cx);
    }

    pub(super) fn refresh_approvals(&mut self, anchor: Option<PathBuf>, cx: &mut Context<Self>) {
        let Some(root) = self.output_root() else {
            return;
        };
        if self.tab != Tab::Forge || !self.manual_writes() {
            return;
        }
        let v = &mut self.editor.variants;
        let Some(shelf) = v.shelf.as_ref().filter(|s| s.root == root) else {
            return;
        };
        let page = shelf.approved_page;
        let staged_page = shelf.page;
        v.close(cx);
        self.load_forge_list(root, true, page, staged_page, anchor, cx);
        cx.notify();
    }

    fn load_forge_list(
        &mut self,
        root: PathBuf,
        show_approved: bool,
        approved_page: usize,
        page: usize,
        anchor: Option<PathBuf>,
        cx: &mut Context<Self>,
    ) {
        let token = Arc::new(());
        self.editor.variants.shelf = Some(Shelf {
            token: token.clone(),
            root: root.clone(),
            approved: None,
            show_approved,
            approved_page,
            anchor,
            entries: None,
            page,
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
                    if let Ok(rows) = &approved {
                        current.approved_page =
                            page_for(rows, current.approved_page, current.anchor.as_deref());
                    }
                    if let Ok(rows) = &result {
                        current.page = current.page.min(rows.len().saturating_sub(1) / PER_PAGE);
                    }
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
        let Some(result) = shelf.approved.as_ref() else {
            return shelf
                .show_approved
                .then(|| label("Reading local approvals…").text_xs());
        };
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
            return shelf
                .show_approved
                .then(|| label("No local approvals remain.").text_xs());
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
            .child(
                label(if shelf.show_approved {
                    format!(
                        "Page {} of {}  ·  {} files",
                        shelf.approved_page + 1,
                        entries.len().div_ceil(PER_PAGE),
                        entries.len()
                    )
                } else {
                    "Local history".into()
                })
                .text_xs(),
            )
            .child(div().flex_1());
        if !shelf.show_approved {
            return Some(header);
        }
        let token = shelf.token.clone();
        header = header.child(
            measure(
                self,
                "refresh-list",
                button("refresh-list", "Refresh", MUTED),
            )
            .on_click(cx.listener(move |app, _, _, cx| {
                if app
                    .editor
                    .variants
                    .shelf
                    .as_ref()
                    .is_some_and(|s| Arc::ptr_eq(&s.token, &token))
                {
                    app.refresh_approvals(None, cx);
                }
            })),
        );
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
                (shelf.approved_page + 1) * PER_PAGE < entries.len(),
                shelf.approved_page + 1,
            ),
        ] {
            if enabled {
                let shown = shelf.approved_page;
                let token = shelf.token.clone();
                header = header.child(measure(self, id, button(id, title, ACCENT)).on_click(
                    cx.listener(move |app, _, _, cx| {
                        if let Some(shelf) = app.editor.variants.shelf.as_mut() {
                            shelf.turn(&token, true, shown, page);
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
        for (i, (origin, receipt)) in shelf.visible().iter().enumerate() {
            let entry = (origin.clone(), receipt.clone());
            let id = receipt.id as usize;
            let token = shelf.token.clone();
            let folder = origin
                .source
                .parent()
                .unwrap_or_else(|| Path::new("Assets"))
                .to_string_lossy()
                .into_owned();
            let active = shelf.anchor.as_ref() == Some(&origin.source);
            let open = measure(
                self,
                ["inspect-approval", "inspect-middle", "inspect-last"][i],
                button(("browse-approval", id), "Inspect", ACCENT),
            );
            panel = panel.child(
                row()
                    .py_1()
                    .px_2()
                    .rounded_md()
                    .bg(rgb(if active { 0x203558 } else { 0x141922 }))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .flex_1()
                            .min_w_0()
                            .child(
                                label(name(&origin.source))
                                    .truncate()
                                    .font_weight(gpui::FontWeight::SEMIBOLD),
                            )
                            .child(label(folder).text_xs().text_color(rgb(MUTED)).truncate())
                            .id(("approved-name", id))
                            .tooltip(crate::app::perf::tip(
                                origin.source.to_string_lossy().into_owned(),
                            )),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .min_w_0()
                            .max_w(px(150.))
                            .child(
                                label(format!("{} · r{}", origin.recipe, receipt.revision))
                                    .text_xs()
                                    .truncate(),
                            )
                            .child(
                                label(format!("{} · {}", receipt.branch, short(&receipt.commit)))
                                    .text_xs()
                                    .text_color(rgb(MUTED))
                                    .truncate(),
                            ),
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
                                    && Arc::ptr_eq(&s.token, &token)
                                    && s.visible().get(i) == Some(&entry)
                            })
                        {
                            return;
                        }
                        v.root = Some(root);
                        v.source = Some(entry.0.source.clone());
                        v.archive_only = true;
                        app.open_checked_approval(entry.clone(), forge::ApprovalScope::Catalog, cx);
                    }))),
            );
        }
        Some(panel)
    }

    pub(super) fn staged_list(&self, cx: &mut Context<Self>) -> Option<Div> {
        let shelf = self.editor.variants.shelf.as_ref()?;
        let entries = shelf.entries.as_ref()?;
        let token = shelf.token.clone();
        let reload =
            measure(self, "reload-staging", button("reload-staging", "Refresh", MUTED)).on_click(cx.listener(move |s, _, _, cx| {
                let Some(current) = s.editor.variants.shelf.as_ref() else {
                    return;
                };
                if s.tab != Tab::Forge
                    || !s.manual_writes()
                    || s.editor.variants.source.is_some()
                    || !Arc::ptr_eq(&current.token, &token)
                    || s.output_root().as_ref() != Some(&current.root)
                {
                    return;
                }
                s.load_forge_list(
                    current.root.clone(),
                    current.show_approved,
                    current.approved_page,
                    current.page,
                    current.anchor.clone(),
                    cx,
                );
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
        let shown = shelf.page;
        let mut head = row()
            .child(chip(format!("{} staged", entries.len()), ACCENT))
            .child(div().flex_1());
        for (id, title, show, forward) in [
            ("prev-staged", "Previous", shelf.page > 0, false),
            (
                "next-staged",
                "Next",
                (shelf.page + 1) * PER_PAGE < entries.len(),
                true,
            ),
        ] {
            if show {
                let token = shelf.token.clone();
                let next = if forward {
                    shown + 1
                } else {
                    shown.saturating_sub(1)
                };
                head = head.child(measure(self, id, button(id, title, ACCENT)).on_click(cx.listener(
                    move |s, _, _, cx| {
                        if let Some(current) = s.editor.variants.shelf.as_mut() {
                            current.turn(&token, false, shown, next);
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
            .skip(shelf.page * PER_PAGE)
            .take(PER_PAGE)
        {
            let path = origin.source.clone();
            let entry = (origin.clone(), *revision);
            let token = shelf.token.clone();
            let mut select = button(("staged-source", index), "Resume", ACCENT);
            if index == shelf.page * PER_PAGE {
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
                    .child(select.on_click(cx.listener(move |s, _, _, cx| {
                        let Some(current) = s.editor.variants.shelf.as_ref() else {
                            return;
                        };
                        if s.tab != Tab::Forge
                            || !s.manual_writes()
                            || s.editor.variants.source.is_some()
                            || !Arc::ptr_eq(&current.token, &token)
                            || current.page != shown
                            || s.output_root().as_ref() != Some(&current.root)
                        {
                            return;
                        }
                        s.load_variant_family(path.clone(), None, None, Some(entry.clone()), cx);
                    }))),
            );
        }
        Some(list)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn repeated_and_pre_refresh_clicks_cannot_leave_the_staged_queue_on_an_empty_page() {
        let source = forge::Origin {
            source: "Assets/lamp.glb".into(),
            sha256: "test".into(),
            recipe: "Copper".into(),
        };
        let mut shelf = Shelf {
            token: Arc::new(()),
            root: PathBuf::new(),
            approved: None,
            show_approved: false,
            approved_page: 0,
            anchor: None,
            entries: Some(Ok(vec![(source, 1); PER_PAGE + 1])),
            page: 0,
        };
        let old = shelf.token.clone();
        shelf.turn(&old, false, 0, 1);
        shelf.turn(&old, false, 0, 1);
        shelf.turn(&old, false, 1, 2);
        assert_eq!(shelf.page, 1);
        shelf.token = Arc::new(());
        shelf.turn(&old, false, 1, 0);
        assert_eq!(shelf.page, 1);
        let fresh = shelf.token.clone();
        shelf.turn(&fresh, false, 1, 0);
        assert_eq!(shelf.page, 0);
    }
}
