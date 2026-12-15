//! Workspace comparisons are opt-in. Only decode the selected index entry,
//! never log its contents, and discard late results after navigation.
use super::*;
use gpui::ObjectFit;
use studio_core::gitops::inspection::{
    compare_conflict, CompareError, Comparison, Conflict, StagePreview,
};

const LINES: usize = 5;

#[derive(Default)]
pub(super) struct Compare {
    loading: Option<Arc<()>>,
    result: Option<Result<Cards, CompareError>>,
    offset: usize,
}

struct Cards {
    data: Comparison,
    pictures: [Option<Arc<RenderImage>>; 3],
}

fn digest_card(card: Div, kind: &str, bytes: u64, sha256: &str) -> Div {
    card.child(label(format!("{kind}   ·   {bytes} B")))
        .child(label("SHA-256"))
        .children(
            sha256
                .as_bytes()
                .chunks(16)
                .map(|part| label(String::from_utf8_lossy(part).into_owned())),
        )
}

impl Cards {
    fn new(mut data: Comparison) -> Self {
        let pictures = data.stages.each_mut().map(|stage| {
            if let StagePreview::Image { thumbnail, .. } = stage {
                let mut rgba = std::mem::take(thumbnail);
                for pixel in rgba.pixels_mut() {
                    pixel.0.swap(0, 2);
                }
                Some(Arc::new(RenderImage::new(vec![image::Frame::new(rgba)])))
            } else {
                None
            }
        });
        Self { data, pictures }
    }

    fn lines(&self, idx: usize) -> &[String] {
        match &self.data.stages[idx] {
            StagePreview::Text { lines, .. } => lines,
            _ => &[],
        }
    }

    fn card(&self, target: &Conflict, idx: usize, offset: usize) -> Div {
        let mut card = col().flex_1().rounded_sm().p_2().gap_1().bg(rgb(0x191d25));
        let stage = target.stages()[idx];
        let accent = [0xaab8cd, 0x8fb8ff, 0xc4acfa][idx];
        let name = ["Base", "Local", "Incoming"][idx];
        let heading = row()
            .child(
                div()
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(rgb(accent))
                    .child(name),
            )
            .child(div().flex_1())
            .child(label(stage.map_or("Absent", |v| short(&v.id)).to_owned()).truncate());
        card = card.child(heading);
        match &self.data.stages[idx] {
            StagePreview::Absent => card.child(label("No version in index")),
            StagePreview::Image {
                width,
                height,
                bytes,
                ..
            } => card
                .child(
                    img(self.pictures[idx].as_ref().unwrap().clone())
                        .w_full()
                        .h(px(if idx == 0 { 76. } else { 112. }))
                        .object_fit(ObjectFit::Contain),
                )
                .child(label(format!("{width} × {height}   ·   {bytes} B"))),
            StagePreview::Text {
                lines,
                clipped,
                bytes,
            } => {
                if lines.len() <= offset {
                    card = card.child(label("End of file"))
                }
                for (i, line) in lines.iter().enumerate().skip(offset).take(LINES) {
                    let changed = idx != 0 && self.lines(0).get(i) != Some(line);
                    card = card.child(
                        row()
                            .rounded_sm()
                            .px_1()
                            .when(changed, |d| {
                                d.bg(rgb(if idx == 1 { 0x253e64 } else { 0x41305f }))
                            })
                            .child(label(format!("{}", i + 1)).flex_none())
                            .child(
                                div()
                                    .min_w_0()
                                    .flex_1()
                                    .whitespace_normal()
                                    .child(line.clone()),
                            ),
                    );
                }
                if *clipped {
                    card = card.child(label("Limited or sanitized excerpt"));
                } else if *bytes == 0 {
                    card = card.child(label("Empty file"));
                }
                card
            }
            StagePreview::Lfs { sha256, bytes } => digest_card(card, "LFS pointer", *bytes, sha256),
            StagePreview::Binary { sha256, bytes } => {
                digest_card(card, "Binary", *bytes as u64, sha256)
            }
            StagePreview::Oversize { bytes } => {
                card.child(label(format!("{bytes} B   ·   Over 4 MiB preview limit")))
            }
        }
    }
}

impl StudioApp {
    pub(in crate::app::editor) fn compare_git_versions(&mut self, cx: &mut Context<Self>) {
        let e = &mut self.editor;
        let b = &mut e.repo_browser;
        if b.view != 2
            || b.compare.loading.is_some()
            || e.repo_pending
            || e.repo_checked.is_none()
            || e.drag.is_some()
        {
            return;
        }
        let Some(root) = e.link.as_ref().map(|link| link.root.clone()) else {
            return;
        };
        let Some(repo) = e.repo.as_ref() else { return };
        let Some(target) = repo
            .details
            .as_ref()
            .and_then(|d| d.conflicts.as_ref())
            .and_then(|v| v.get(b.index))
            .cloned()
        else {
            return;
        };
        let branch = repo.branch.clone();
        let head = repo.head.clone();
        let ticket = Arc::new(());
        b.compare = Compare {
            loading: Some(ticket.clone()),
            ..Default::default()
        };
        let trace = e.lab.is_some();
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    compare_conflict(&root, branch.as_deref(), head.as_deref(), &target)
                        .map(Cards::new)
                })
                .await;
            let _ = this.update(cx, |s, cx| {
                let b = &mut s.editor.repo_browser;
                if !b
                    .compare
                    .loading
                    .as_ref()
                    .is_some_and(|t| Arc::ptr_eq(&ticket, t))
                {
                    return;
                }
                b.compare.loading = None;
                if let Ok(cards) = &result {
                    b.compare.offset = cards.data.first_difference.saturating_sub(1);
                    if trace {
                        let kind = cards.data.stages.each_ref().map(|p| match p {
                            StagePreview::Text { .. } => "text",
                            StagePreview::Image { .. } => "image",
                            StagePreview::Binary { .. } => "binary",
                            StagePreview::Lfs { .. } => "pointer",
                            StagePreview::Oversize { .. } => "large",
                            StagePreview::Absent => "absent",
                        });
                        println!(
                            "MAGS_GIT_COMPARE {} offset={}",
                            kind.join("/"),
                            b.compare.offset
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

fn jump(cx: &mut Context<StudioApp>, name: &'static str, offset: usize) -> impl IntoElement {
    div()
        .id(name)
        .cursor_pointer()
        .px_1()
        .text_color(rgb(ACCENT))
        .child(name)
        .on_click(cx.listener(move |s, _, _, cx| {
            s.editor.repo_browser.compare.offset = offset;
            cx.notify();
        }))
}

impl Compare {
    pub(super) fn visible(&self) -> bool {
        self.result.is_some()
    }

    pub(super) fn panel(
        &self,
        cx: &mut Context<StudioApp>,
        target: &Conflict,
        conflicts: &[Conflict],
    ) -> Div {
        let mut bar = row().flex_wrap();
        let cmd = Command::CompareConflict;
        if self.loading.is_some() {
            bar = bar.child(label("Reading index versions…"));
        } else if target.exact_path().is_some() {
            bar = bar.child(
                div()
                    .id("compare-stages")
                    .cursor_pointer()
                    .text_color(rgb(ACCENT))
                    .child(shortcuts::label(cmd))
                    .on_click(cx.listener(move |s, _, w, cx| {
                        w.focus(&s.pane_focus(w), cx);
                        s.editor.dock.scene_focus = false;
                        s.editor_command(cmd, cx);
                    })),
            );
        } else {
            bar = bar.child(label("Review renamed files, links or unusual paths in Git"));
        }
        if let Some(idx) = target.companion_index(conflicts) {
            let title = if target.exact_path().unwrap().ends_with(".meta") {
                "Show paired asset"
            } else {
                "Show paired .meta"
            };
            bar = bar.child(div().flex_1()).child(choice(
                cx,
                "compare-pair",
                2,
                idx,
                title,
                None,
                false,
            ));
        }
        let mut panel = col().gap_1().flex_none().child(bar);
        match &self.result {
            None => panel,
            Some(Err(err)) => panel.child(label(match err {
                CompareError::Unsupported => "Unsupported index entry · inspect in Git",
                CompareError::Stale => "Branch or stage changed · check Workspace again",
                CompareError::Unavailable => "One or more local versions unavailable",
            })),
            Some(Ok(cards)) => {
                let total = (0..3)
                    .map(|i| cards.lines(i).len())
                    .max()
                    .unwrap_or_default();
                let start = self.offset;
                if total > LINES {
                    let end = (start + LINES).min(total);
                    panel = panel.child(
                        row()
                            .child(label(format!("Lines {}–{end} of {total}", start + 1)))
                            .child(div().flex_1())
                            .when(start > 0, |d| {
                                d.child(jump(cx, "Previous lines", start.saturating_sub(LINES)))
                            })
                            .when(end < total, |d| d.child(jump(cx, "Next lines", end))),
                    );
                }
                panel
                    .child(cards.card(target, 0, start).flex_none())
                    .child(
                        row()
                            .items_start()
                            .child(cards.card(target, 1, start))
                            .child(cards.card(target, 2, start)),
                    )
                    .child(label("Git index snapshot   ·   No files changed"))
            }
        }
    }
}
