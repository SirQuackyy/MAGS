//! A single read ticket owns the chosen conflict and its exact companion.
//! Git blob IDs, blob SHA-256 and LFS object hashes are different identities.
use super::*;

impl Compare {
    pub(super) fn identities(
        &self,
        cards: &Cards,
        target: &Conflict,
        cx: &mut Context<StudioApp>,
    ) -> Div {
        let toggle = !self.expanded;
        let owner = cards.ticket.clone();
        let title = match (toggle, cards.companion.is_some()) {
            (false, _) => "Hide file details",
            (true, true) => "Inspect paired versions and hashes",
            (true, false) => "Inspect hashes",
        };
        let expand = row().id("compare-identities").cursor_pointer().px_1()
            .text_color(rgb(ACCENT)).tab_index(0).rounded_sm()
            .focus(|d| d.bg(rgb(0x234168))).hover(|d|d.bg(rgb(0x304768)))
            .child(title)
            .on_click(cx.listener(move |s,_,w,cx|{
                if s.tab!=Tab::Workspace || !s.workspace_ui.browsing_repository()
                    || s.editor.windows.main!=Some(w.window_handle())
                    || !s.editor_unobstructed() || s.editor.repo_pending {return;}
                let b=&mut s.editor.repo_browser;
                if matches!(b.view,2|4) && b.archive.is_none() && !b.compare.recovery_busy()
                    && matches!(&b.compare.result,Some(Ok(live)) if Arc::ptr_eq(&owner,&live.ticket)) {
                    b.compare.expanded=toggle;
                    w.focus(&s.focus,cx);
                    cx.notify();
                }
            }));
        let mut panel =
            col()
                .flex_none()
                .gap_1()
                .child(row().child(measure("compare-identities", expand, cx)));
        if self.expanded {
            panel = panel
                .child(label(
                    "Git object ID · SHA-256 of blob bytes · press a hash to copy",
                ))
                .child(cards.identity_rows(target, 0, &cards.ticket, cx));
            if let Some((paired, preview)) = &cards.companion {
                let mut samples = row().items_start();
                for i in 0..3 {
                    samples = samples.child(preview.sample_side(i));
                }
                panel = panel
                    .child(label(
                        paired.exact_path().unwrap_or("Paired file").to_owned(),
                    ))
                    .child(preview.identity_rows(paired, 1, &cards.ticket, cx))
                    .child(samples);
            }
        }
        panel
    }
}

impl Cards {
    fn identity_rows(
        &self,
        target: &Conflict,
        group: usize,
        owner: &Arc<()>,
        cx: &mut Context<StudioApp>,
    ) -> Div {
        let mut parts = col().flex_none();
        for (i, stage) in target.stages().into_iter().enumerate() {
            let mut line = row()
                .h(px(23.))
                .px_1()
                .flex_none()
                .child(div().w(px(48.)).text_color(rgb(COLORS[i])).child(NAMES[i]));
            if let Some(stage) = stage {
                for (kind, value) in [Some(&stage.id), self.data.blob_sha256[i].as_ref()]
                    .into_iter()
                    .enumerate()
                {
                    let Some(value) = value else {
                        line = line.child(label("Over limit · unchecked").truncate().flex_1());
                        continue;
                    };
                    let owner = owner.clone();
                    let full = value.clone();
                    let tip = format!(
                        "{} · {}\n{full}",
                        NAMES[i],
                        if kind == 0 {
                            "Git object ID"
                        } else {
                            "Blob SHA-256"
                        }
                    );
                    line=line.child(div().id(("blob-identity", 6*group+2*i+kind))
                        .min_w_0().flex_1().truncate().cursor_pointer().px_1().rounded_sm()
                        .tooltip(crate::app::perf::tip(tip)).hover(|d|d.bg(rgb(0x344560)))
                        .child(full.clone())
                        .on_click(cx.listener(move |s,_,w,cx|{
                            if s.tab==Tab::Workspace && s.workspace_ui.browsing_repository()
                                && w.is_window_active() && s.editor.windows.main==Some(w.window_handle())
                                && s.editor_unobstructed() && !s.editor.repo_pending
                                && matches!(&s.editor.repo_browser.compare.result,Some(Ok(live)) if Arc::ptr_eq(&owner,&live.ticket)) {
                                cx.write_to_clipboard(gpui::ClipboardItem::new_string(full.clone()));
                            }
                        })));
                }
            } else {
                line = line.child(label("Missing · no hash"));
            }
            parts = parts.child(line);
        }
        parts
    }

    fn sample_side(&self, i: usize) -> Div {
        let card = col()
            .gap_1()
            .flex_1()
            .p_1()
            .rounded_sm()
            .bg(rgb(0x181d26))
            .child(div().text_color(rgb(COLORS[i])).child(NAMES[i]));
        match &self.data.stages[i] {
            StagePreview::Text { lines, .. } => {
                let from = self
                    .data
                    .first_difference
                    .min(lines.len().saturating_sub(1));
                card.children(
                    lines
                        .iter()
                        .skip(from)
                        .take(2)
                        .map(|s| div().truncate().child(s.clone())),
                )
            }
            StagePreview::Image { width, height, .. } => card
                .child(
                    img(self.pictures[i].as_ref().unwrap().clone())
                        .h(px(60.))
                        .w_full()
                        .object_fit(ObjectFit::Contain),
                )
                .child(label(format!("{width} × {height}"))),
            StagePreview::Lfs { bytes, .. } => {
                card.child(label(format!("LFS pointer · {bytes} B referenced")))
            }
            StagePreview::Absent => card.child(label("No version")),
            StagePreview::Oversize { bytes } => {
                card.child(label(format!("{bytes} B · over limit")))
            }
            StagePreview::Binary { bytes, .. } => card.child(label(format!("{bytes} B · binary"))),
        }
    }
}
