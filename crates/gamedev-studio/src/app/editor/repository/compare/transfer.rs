//! On-demand comparison of three committed trees. The existing Workspace
//! shortcut is shared, but no index export or staging controls apply here.
mod push;
mod safety;
use super::*;
use studio_core::gitops::inspection::BranchPreview;

fn impact(plan: &BranchPreview, incoming: bool) -> String {
    let total = if incoming {
        plan.incoming
    } else {
        plan.outgoing
    };
    let operation = if incoming { "Incoming" } else { "Outgoing" };
    let count = plan.files.iter().filter(|p| p.incoming == incoming).count();
    let risk = if incoming {
        plan.incoming_risk
    } else {
        plan.outgoing_risk
    };
    let scope = if total == count {
        "".to_owned()
    } else {
        format!("   ·   {count} shown")
    };
    format!("{operation}   ·   {total} paths{scope}   ·   {} deletions   ·   {} type changes   ·   {} edits",
        risk.deleted, risk.type_changed, risk.modified)
}

impl Compare {
    pub(in crate::app::editor::repository) fn push_scope_panel(
        repo: &RepositoryStatus,
        details: &Details,
        editor: &Editor,
    ) -> Div {
        let stale = editor.repo_pending
            || editor
                .repo_checked
                .is_none_or(|when| when.elapsed() > Duration::from_secs(15));
        let (text, warn) = push::summary(
            details
                .push_scope
                .as_ref()
                .map(|scope| scope.notices.as_slice()),
            repo.upstream.is_some(),
            stale,
        );
        label(text)
            .flex_none()
            .when(warn, |d| d.text_color(rgb(0xffbe75)))
    }

    pub(in crate::app::editor::repository) fn transfer_panel(
        &self,
        plan: &BranchPreview,
        index: usize,
        repo: &RepositoryStatus,
        editor: &Editor,
        cx: &mut Context<StudioApp>,
    ) -> Div {
        let reference = plan
            .tracked_ref
            .as_deref()
            .unwrap_or("Unknown tracking branch");
        let head = repo.head.as_deref().unwrap_or("Unknown");
        let proof = format!(
            "Base   {}\nLocal   {}\n{reference}   {}",
            plan.base, head, plan.upstream
        );
        let mut panel = col()
            .gap_1()
            .flex_none()
            .child(
                div()
                    .id("transfer-ref-proof")
                    .tooltip(crate::app::perf::tip(proof))
                    .child(format!(
                        "Base {}   ·   Local {}   ·   {} {}",
                        short(&plan.base),
                        short(head),
                        reference,
                        short(&plan.upstream)
                    )),
            )
            .child(label(
                "Cached changes since the shared base. This preview runs no Fetch, Pull or Push.",
            ))
            .child(label(impact(plan, true)).when(
                plan.incoming_risk.deleted + plan.incoming_risk.type_changed > 0,
                |d| d.text_color(rgb(0xffbe75)),
            ))
            .child(label(impact(plan, false)).when(
                plan.outgoing_risk.deleted + plan.outgoing_risk.type_changed > 0,
                |d| d.text_color(rgb(0xffbe75)),
            ))
            .child(safety::warnings(repo, editor));
        let Some(file) = plan.files.get(index) else {
            return panel;
        };
        let direction = if file.incoming {
            "Incoming"
        } else {
            "Outgoing"
        };
        panel = panel.child(
            label(format!("{direction}   ·   {}", file.change))
                .when(matches!(file.change, "Deleted" | "Type changed"), |d| {
                    d.text_color(rgb(0xffbe75))
                }),
        );
        if !file.can_compare() || plan.tracked_ref.is_none() {
            return panel.child(label(
                "This file or tracking reference needs inspection in Git.",
            ));
        }
        let cmd = Command::CompareConflict;
        let control = if self.loading.is_some() {
            row().child(label("Reading committed versions…"))
        } else {
            let shown = file.clone();
            let revisions = (
                repo.branch.clone(),
                repo.head.clone(),
                plan.tracked_ref.clone(),
                plan.upstream.clone(),
                plan.base.clone(),
                repo.details.as_ref().and_then(|d| d.push_scope.clone()),
            );
            row().child(
                div()
                    .id("transfer-compare")
                    .cursor_pointer()
                    .text_color(rgb(ACCENT))
                    .child(shortcuts::label(cmd))
                    .on_click(cx.listener(move |s, _, w, cx| {
                        if !s.editor_unobstructed()
                            || !w.is_window_active()
                            || s.editor.windows.main != Some(w.window_handle())
                            || s.tab != Tab::Workspace
                            || !s.workspace_ui.browsing_repository()
                        {
                            return;
                        }
                        let e = &s.editor;
                        let Some(repo) = &e.repo else { return };
                        let Some(plan) = repo.details.as_ref().and_then(|d| d.transfer.as_ref())
                        else {
                            return;
                        };
                        if e.repo_browser.view != 4
                            || e.repo_browser.index != index
                            || plan.files.get(index) != Some(&shown)
                            || repo.branch != revisions.0
                            || repo.head != revisions.1
                            || plan.tracked_ref != revisions.2
                            || plan.upstream != revisions.3
                            || plan.base != revisions.4
                            || repo.details.as_ref().and_then(|d| d.push_scope.as_ref())
                                != revisions.5.as_ref()
                        {
                            return;
                        }
                        w.focus(&s.pane_focus(w), cx);
                        s.editor.dock.scene_focus = false;
                        s.editor_command(cmd, cx);
                    })),
            )
        };
        panel = panel.child(control).child(
            div()
                .min_w_0()
                .font_weight(FontWeight::SEMIBOLD)
                .child(file.path.clone()),
        );
        match &self.result {
            None => panel,
            Some(Err(error)) => panel.child(
                label(match error {
                    CompareError::Stale => {
                        "Branch, upstream or Git settings changed. Check Workspace again."
                    }
                    CompareError::Unsupported => {
                        "Unsupported file, link or reference. Inspect it in Git."
                    }
                    CompareError::Unavailable => {
                        "A commit or object is unavailable in this local repository."
                    }
                })
                .text_color(rgb(0xffbe75)),
            ),
            Some(Ok(cards)) => {
                let Some(target) = cards
                    .commits
                    .as_ref()
                    .filter(|t| t.exact_path() == Some(file.path.as_str()))
                else {
                    return panel;
                };
                panel = panel.child(safety::local_warning(cards.local_risk, &file.path));
                let [base, ours, theirs] = target.stages();
                if base != ours && base != theirs && ours != theirs {
                    panel = panel.child(
                        label("Both sides changed this file. Review both before integrating.")
                            .text_color(rgb(0xffbe75)),
                    );
                }
                panel = panel.child(self.identities(cards, target, cx));
                self.preview_body(panel,cards,target,"Ours is the local commit. Theirs is the cached upstream. Staged and working changes are excluded.",cx)
            }
        }
    }
}

impl StudioApp {
    pub(super) fn compare_transfer(&mut self, cx: &mut Context<Self>) {
        let Some(root) = self.output_root() else {
            return;
        };
        if self.tab != Tab::Workspace
            || !self.workspace_ui.browsing_repository()
            || !self.editor_unobstructed()
        {
            return;
        }
        let e = &mut self.editor;
        let b = &mut e.repo_browser;
        if b.view != 4
            || b.archive.is_some()
            || b.staging.is_some()
            || !matches!(b.save, save_point::Save::Idle)
            || b.compare.loading.is_some()
            || b.compare.recovery_busy()
            || e.repo_pending
            || e.repo_checked.is_none()
            || e.drag.is_some()
            || e.capture
            || e.legacy
            || e.link.as_ref().is_none_or(|v| v.root != root)
        {
            return;
        }
        let Some(repo) = &e.repo else { return };
        let (Some(branch), Some(head), Some(plan)) = (
            repo.branch.clone(),
            repo.head.clone(),
            repo.details.as_ref().and_then(|d| d.transfer.clone()),
        ) else {
            return;
        };
        let index = b.index;
        if !plan.files.get(index).is_some_and(|f| f.can_compare()) || plan.tracked_ref.is_none() {
            return;
        }
        let ticket = Arc::new(());
        let session = e.keys.clone();
        b.compare = Compare {
            loading: Some(ticket.clone()),
            ..Default::default()
        };
        cx.notify();
        cx.spawn(async move |this, cx| {
            let here = root.clone();
            let result = cx
                .background_executor()
                .spawn(async move {
                    plan.compare_with_risk(&here, &branch, &head, index).map(
                        |(target, data, risk)| {
                            let mut cards = Cards::new(data);
                            cards.local_risk = Some((risk, Instant::now()));
                            cards.commits = Some(target);
                            cards
                        },
                    )
                })
                .await;
            let _ = this.update(cx, |s, cx| {
                if !Arc::ptr_eq(&session, &s.editor.keys) {
                    return;
                }
                let current = s.tab == Tab::Workspace
                    && s.workspace_ui.browsing_repository()
                    && s.output_root().as_ref() == Some(&root)
                    && s.editor.link.as_ref().is_some_and(|v| v.root == root);
                #[cfg(debug_assertions)]
                let unity = safety::UnityRisk::inspect(&s.editor);
                #[cfg(debug_assertions)]
                let scene_sample = if std::env::var_os("MAGS_TRANSFER_RISK_PEER").is_some() {
                    let v = &s.editor.state;
                    Some(json!({"revision":v["revision"],"dirty":v["dirty"],
                        "selection":v["selection"]["dirty"],"scope":v["sceneSet"].as_str().is_some_and(|v|!v.is_empty())}))
                } else {None};
                let b = &mut s.editor.repo_browser;
                if !b
                    .compare
                    .loading
                    .as_ref()
                    .is_some_and(|t| Arc::ptr_eq(t, &ticket))
                {
                    return;
                }
                b.compare.loading = None;
                if !current || b.view != 4 || b.index != index {
                    cx.notify();
                    return;
                }
                if let Ok(cards) = &result {
                    b.compare.offset = cards
                        .aligned
                        .as_ref()
                        .and_then(|a| a.starts().next())
                        .unwrap_or_else(|| cards.data.first_difference.saturating_sub(1));
                    #[cfg(debug_assertions)]
                    if s.editor.lab.is_some()
                        && std::env::var("MAGS_TRANSFER_COMPARE").as_deref() == Ok("1")
                    {
                        if std::env::var("MAGS_TRANSFER_RISK").as_deref() == Ok("1") {
                            if let Some((risk, _)) = cards.local_risk {
                                if let Some(sample) = &scene_sample {
                                    println!("MAGS_TRANSFER_SCENE {sample}");
                                }
                                println!(
                                    "MAGS_TRANSFER_RISK {}",
                                    json!({"index":index,
                                    "file":format!("{:?}",risk.file),
                                    "pair":risk.companion.map(|p|format!("{p:?}")),
                                    "operation":risk.operation,"unity":format!("{unity:?}")})
                                );
                                let _ = std::io::Write::flush(&mut std::io::stdout());
                            }
                        }
                        let kinds = cards.data.stages.each_ref().map(|v| match v {
                            StagePreview::Absent => "absent",
                            StagePreview::Text { .. } => "text",
                            StagePreview::Image { .. } => "image",
                            StagePreview::Lfs { .. } => "lfs",
                            StagePreview::Binary { .. } => "binary",
                            StagePreview::Oversize { .. } => "large",
                        });
                        println!(
                            "MAGS_TRANSFER_READ {}",
                            json!({"index":index,"kinds":kinds,"sha256":&cards.data.blob_sha256})
                        );
                    }
                }
                b.compare.result = Some(result);
                cx.notify();
            });
        })
        .detach();
    }
}
