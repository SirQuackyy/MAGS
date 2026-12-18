//! Discover pending and approved work by source without decoding every asset.
use super::*;
use studio_core::review::ImportReceipt;
type Approvals = Vec<(forge::Origin, ImportReceipt)>;
type Staged = (forge::Origin, forge::StagedRevision);

const PER_PAGE: usize = 3;

fn page_for<T>(entries: &[(forge::Origin, T)], page: usize, anchor: Option<&Path>) -> usize {
    anchor
        .and_then(|path| entries.iter().position(|(src, _)| src.source == path))
        .map(|index| index / PER_PAGE)
        .unwrap_or_else(|| page.min(entries.len().saturating_sub(1) / PER_PAGE))
}

// GPUI sends mouse, Enter and Space activations through one click listener.
// Keep the same token, revision and current-page checks on all three paths.
pub(super) fn nav_button(
    id: impl Into<gpui::ElementId>,
    title: impl Into<gpui::SharedString>,
    color: u32,
) -> gpui::Stateful<Div> {
    button(id, title, color)
        .tab_index(0)
        .focus(|s| s.border_color(rgb(0x95bbff)).bg(rgb(0x233f62)))
}

#[derive(Default)]
pub(super) struct Shelf {
    token: Arc<()>,
    root: PathBuf,
    approved: Option<Result<Approvals>>,
    show_approved: bool,
    approved_page: usize,
    anchor: Option<PathBuf>,
    entries: Option<Result<Vec<Staged>>>,
    staged_anchor: Option<Staged>,
    page: usize,
    #[cfg(debug_assertions)]
    pub(super) restore_focus: Option<gpui::FocusHandle>,
}

impl Shelf {
    fn staged_caption(&self, entry: &Staged) -> Option<(&'static str, u32)> {
        let remembered = self.staged_anchor.as_ref()?;
        if remembered.0.source != entry.0.source {
            None
        } else if remembered == entry {
            Some(("Last viewed", ACCENT))
        } else {
            Some(("New revision", WARN))
        }
    }

    pub(super) fn follows(&self, root: &Path, source: &Path) -> bool {
        self.root == root
            && self
                .staged_anchor
                .as_ref()
                .is_some_and(|(o, _)| o.source == source)
    }

    fn position(&mut self, rows: &[Staged]) {
        self.page = page_for(
            rows,
            self.page,
            self.staged_anchor.as_ref().map(|(o, _)| o.source.as_path()),
        );
    }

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
            self.staged_anchor = None;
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
        let paths = entries
            .iter()
            .skip(self.page * PER_PAGE)
            .take(PER_PAGE)
            .map(|(origin, _)| &origin.source)
            .collect::<Vec<_>>();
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
        self.editor.variants.shelf = Some(Shelf {
            root,
            #[cfg(debug_assertions)]
            restore_focus: (self.editor.lab.is_some()
                && std::env::var("MAGS_FORGE_TEST").as_deref() == Ok("catalog-restore"))
            .then(|| cx.focus_handle().tab_stop(true)),
            ..Default::default()
        });
        self.load_forge_list(cx);
    }

    pub(super) fn refresh_approvals(&mut self, anchor: Option<PathBuf>, cx: &mut Context<Self>) {
        let Some(root) = self.output_root() else {
            return;
        };
        if self.tab != Tab::Forge || !self.manual_writes() {
            return;
        }
        let v = &mut self.editor.variants;
        let Some(shelf) = v.shelf.as_mut().filter(|s| s.root == root) else {
            return;
        };
        shelf.show_approved = true;
        if anchor.is_some() {
            shelf.anchor = anchor;
        }
        self.return_to_forge_list(cx);
    }

    pub(super) fn return_to_forge_list(&mut self, cx: &mut Context<Self>) {
        let root = self.output_root();
        let keep = self.tab == Tab::Forge && self.manual_writes();
        let v = &mut self.editor.variants;
        let shelf = v
            .shelf
            .take()
            .filter(|s| keep && Some(&s.root) == root.as_ref());
        v.close(cx);
        v.shelf = shelf;
        self.load_forge_list(cx);
        cx.notify();
    }

    fn load_forge_list(&mut self, cx: &mut Context<Self>) {
        let Some(shelf) = self.editor.variants.shelf.as_mut() else {
            return;
        };
        let root = shelf.root.clone();
        let token = Arc::new(());
        shelf.token = token.clone();
        shelf.approved = None;
        shelf.entries = None;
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
                        current.position(rows);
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
            let token = shelf.token.clone();
            return Some(
                row()
                    .flex_wrap()
                    .child(label("Approval history unavailable").text_xs())
                    .child(
                        nav_button("retry-approvals", "Refresh", MUTED).on_click(cx.listener(
                            move |app, _, _, cx| {
                                if app
                                    .editor
                                    .variants
                                    .shelf
                                    .as_ref()
                                    .is_some_and(|s| Arc::ptr_eq(&s.token, &token))
                                {
                                    app.load_forge_list(cx);
                                    cx.notify();
                                }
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
        let toggle = shelf.token.clone();
        let mut header = row()
            .flex_wrap()
            .child(
                measure(
                    self,
                    "approved-list",
                    nav_button(
                        "approved-list",
                        if shelf.show_approved {
                            "Hide approvals".to_owned()
                        } else {
                            format!("Approved ({})", entries.len())
                        },
                        ACCENT,
                    ),
                )
                .on_click(cx.listener(move |app, _, _, cx| {
                    if let Some(shelf) = app
                        .editor
                        .variants
                        .shelf
                        .as_mut()
                        .filter(|s| Arc::ptr_eq(&s.token, &toggle))
                    {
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
                nav_button("refresh-list", "Refresh", MUTED),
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
                header = header.child(measure(self, id, nav_button(id, title, ACCENT)).on_click(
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
                nav_button(("browse-approval", id), "Inspect", ACCENT),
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
                        if let Some(shelf) = v.shelf.as_mut() {
                            shelf.anchor = Some(entry.0.source.clone());
                            shelf.token = Arc::new(());
                        }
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
        let reload = measure(
            self,
            "reload-staging",
            nav_button("reload-staging", "Refresh", MUTED),
        )
        .on_click(cx.listener(move |s, _, _, cx| {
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
            s.load_forge_list(cx);
            cx.notify();
        }));
        let Ok(entries) = entries else {
            return Some(
                row()
                    .child(label("Staging unavailable. Check the local queue."))
                    .child(reload),
            );
        };
        if entries.is_empty() && shelf.staged_anchor.is_none() {
            return None;
        }
        let shown = shelf.page;
        let mut head = row()
            .flex_wrap()
            .child(chip(format!("{} staged", entries.len()), ACCENT))
            .when(!entries.is_empty(), |d| {
                d.child(
                    label(format!(
                        "Page {} of {}",
                        shown + 1,
                        entries.len().div_ceil(PER_PAGE)
                    ))
                    .text_xs(),
                )
            })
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
                head = head.child(measure(self, id, nav_button(id, title, ACCENT)).on_click(
                    cx.listener(move |s, _, _, cx| {
                        if let Some(current) = s.editor.variants.shelf.as_mut() {
                            current.turn(&token, false, shown, next);
                            cx.notify();
                        }
                    }),
                ));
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
        if let Some((previous, revision)) = &shelf.staged_anchor {
            if !entries.iter().any(|(o, _)| o.source == previous.source) {
                list = list.child(measure(
                    self,
                    "staged-removed",
                    label(format!(
                        "{} · r{} is no longer staged.",
                        previous.source.display(),
                        revision.revision
                    ))
                    .text_xs()
                    .text_color(rgb(MUTED))
                    .id("staged-removed"),
                ));
            }
        }
        for (index, (origin, revision)) in entries
            .iter()
            .enumerate()
            .skip(shelf.page * PER_PAGE)
            .take(PER_PAGE)
        {
            let path = origin.source.clone();
            let entry = (origin.clone(), *revision);
            let token = shelf.token.clone();
            let caption = shelf.staged_caption(&entry);
            let folder = path
                .parent()
                .unwrap_or_else(|| Path::new("Assets"))
                .to_string_lossy()
                .into_owned();
            let mut select = nav_button(("staged-source", index), "Resume", ACCENT);
            if index == shelf.page * PER_PAGE {
                select = measure(self, "resume", select);
                #[cfg(debug_assertions)]
                if let Some(focus) = &shelf.restore_focus {
                    select = select.track_focus(focus);
                }
            } else if index == shelf.page * PER_PAGE + 2 {
                select = measure(self, "resume-last", select);
            }
            list = list.child(
                row()
                    .py_1()
                    .px_2()
                    .rounded_md()
                    .bg(rgb(if caption.is_some() {
                        0x203558
                    } else {
                        0x141922
                    }))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .flex_1()
                            .min_w_0()
                            .child(
                                label(name(&path))
                                    .truncate()
                                    .font_weight(gpui::FontWeight::SEMIBOLD),
                            )
                            .child(label(folder).text_xs().text_color(rgb(MUTED)).truncate())
                            .id(("staged-name", index))
                            .tooltip(crate::app::perf::tip(path.to_string_lossy().into_owned())),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .min_w_0()
                            .max_w(px(150.))
                            .child(
                                label(format!("{} · r{}", origin.recipe, revision.revision))
                                    .text_xs()
                                    .truncate(),
                            )
                            .when_some(caption, |d, (text, color)| {
                                let id = if text == "Last viewed" {
                                    "staged-viewed"
                                } else {
                                    "staged-updated"
                                };
                                d.child(measure(
                                    self,
                                    id,
                                    label(text).text_xs().text_color(rgb(color)).id(id),
                                ))
                            }),
                    )
                    .child(select.on_click(cx.listener(move |s, _, _, cx| {
                        let Some(current) = s.editor.variants.shelf.as_ref() else {
                            return;
                        };
                        if s.tab != Tab::Forge
                            || !s.manual_writes()
                            || s.editor.variants.source.is_some()
                            || !Arc::ptr_eq(&current.token, &token)
                            || current.page != shown
                            || current
                                .entries
                                .as_ref()
                                .and_then(|rows| rows.as_ref().ok())
                                .and_then(|rows| rows.get(index))
                                != Some(&entry)
                            || s.output_root().as_ref() != Some(&current.root)
                        {
                            return;
                        }
                        if let Some(shelf) = s.editor.variants.shelf.as_mut() {
                            shelf.staged_anchor = Some(entry.clone());
                            shelf.token = Arc::new(());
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

    fn staged(index: usize) -> Staged {
        (
            forge::Origin {
                source: format!("Assets/District-{index}/lamp.glb").into(),
                sha256: "same bytes".into(),
                recipe: "Copper".into(),
            },
            forge::StagedRevision { id: index as i64 + 1, revision: 1 },
        )
    }

    #[test]
    fn return_follows_the_exact_source_past_eight_pages_and_labels_replacements() {
        let mut rows = (0..31).map(staged).collect::<Vec<_>>();
        let saved = rows[26].clone();
        let mut shelf = Shelf {
            root: "checkout".into(),
            staged_anchor: Some(saved.clone()),
            ..Default::default()
        };
        assert!(shelf.follows(Path::new("checkout"), &saved.0.source));
        assert!(!shelf.follows(Path::new("another"), &saved.0.source));
        assert!(!shelf.follows(Path::new("checkout"), &rows[7].0.source));
        shelf.position(&rows);
        assert_eq!(shelf.page, 8);
        rows.insert(0, staged(31));
        shelf.position(&rows);
        assert_eq!(shelf.page, 9);
        assert_eq!(
            shelf.staged_caption(&rows[27]),
            Some(("Last viewed", ACCENT))
        );
        assert_eq!(shelf.staged_caption(&rows[26]), None);
        rows.swap(27, 1);
        rows[1].1.id += 200;
        shelf.position(&rows);
        assert_eq!(shelf.page, 0);
        assert_eq!(shelf.staged_caption(&rows[1]), Some(("New revision", WARN)));
        assert_eq!(shelf.staged_anchor.as_ref(), Some(&saved));
        rows.remove(1);
        shelf.page = 9;
        rows.truncate(4);
        shelf.position(&rows);
        assert_eq!(shelf.page, 1);
        assert!(rows
            .iter()
            .all(|entry| shelf.staged_caption(entry).is_none()));
        shelf.position(&[]);
        assert_eq!(shelf.page, 0);
    }

    #[test]
    fn explicit_page_turn_releases_the_anchor_but_an_obsolete_click_does_not() {
        let rows = (0..30).map(staged).collect::<Vec<_>>();
        let mut shelf = Shelf {
            page: 8,
            entries: Some(Ok(rows.clone())),
            staged_anchor: Some(rows[24].clone()),
            ..Default::default()
        };
        shelf.turn(&Arc::new(()), false, 8, 9);
        assert_eq!(shelf.page, 8);
        assert!(shelf.staged_anchor.is_some());
        let token = shelf.token.clone();
        shelf.turn(&token, false, 8, 9);
        assert!(shelf.staged_anchor.is_none());
        shelf.position(&rows);
        assert_eq!(shelf.page, 9);
    }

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
            staged_anchor: None,
            entries: Some(Ok(vec![(source, forge::StagedRevision { id: 1, revision: 1 }); PER_PAGE + 1])),
            page: 0,
            #[cfg(debug_assertions)]
            restore_focus: None,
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
