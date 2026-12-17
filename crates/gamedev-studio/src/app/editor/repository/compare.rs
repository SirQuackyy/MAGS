//! Workspace comparisons are opt-in. Only decode the selected index entry,
//! never log its contents, and discard late results after navigation.
mod align;
mod identities;
#[cfg(debug_assertions)]
mod input;
mod recovery;
mod resolve;
mod text;
mod transfer;
use super::*;
use align::Aligned;
use gpui::ObjectFit;
use studio_core::gitops::inspection::{
    compare_conflict_pair, CompareError, Comparison, Conflict, StagePreview,
};

const LINES: usize = 5;
const NAMES: [&str; 3] = ["Base", "Ours", "Theirs"];
const COLORS: [u32; 3] = [0xaab8cd, 0x8fb8ff, 0xc4acfa];

// Use the actual index IDs and modes. Equal excerpts do not prove equal
// versions, especially for long, filtered or binary data.
fn relation(target: &Conflict, side: usize) -> &'static str {
    let versions = target.stages();
    match (versions[0], versions[side]) {
        (_, None) => "Missing",
        (_, Some(_)) if side == 0 => "Common base",
        (None, Some(_)) => "Added",
        (Some(a), Some(b)) if a.id != b.id => "Changed",
        (Some(a), Some(b)) if a.mode != b.mode => "Mode changed",
        _ => "Unchanged",
    }
}

#[derive(Default)]
pub(super) struct Compare {
    loading: Option<Arc<()>>,
    result: Option<Result<Cards, CompareError>>,
    offset: usize,
    expanded: bool,
    recovery: recovery::Recovery,
    resolution: resolve::Resolution,
}

struct Cards {
    data: Comparison,
    commits: Option<Conflict>,
    local_risk: Option<(studio_core::gitops::inspection::TransferRisk, Instant)>,
    companion: Option<(Conflict, Box<Cards>)>,
    aligned: Option<Aligned>,
    ticket: Arc<()>,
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
        let aligned = if data
            .stages
            .iter()
            .all(|s| matches!(s, StagePreview::Text { .. } | StagePreview::Absent))
        {
            Aligned::new(data.stages.each_ref().map(|s| match s {
                StagePreview::Text { lines, .. } => lines.as_slice(),
                _ => &[],
            }))
        } else {
            None
        };
        Self {
            data,
            commits: None,
            local_risk: None,
            companion: None,
            pictures,
            aligned,
            ticket: Arc::new(()),
        }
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
        let accent = COLORS[idx];
        let name = NAMES[idx];
        let heading = row()
            .child(
                div()
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(rgb(accent))
                    .child(name),
            )
            .child(div().flex_1())
            .child(label(stage.map_or("Absent", |v| short(&v.id)).to_owned()).truncate());
        card = card.child(heading).child(label(relation(target, idx)));
        match &self.data.stages[idx] {
            StagePreview::Absent => card.child(label("No version at this path")),
            StagePreview::Image {
                width,
                height,
                bytes,
                ..
            } => card
                .child(
                    img(self.pictures[idx].as_ref().unwrap().clone())
                        .w_full()
                        .h(px(if idx == 0 { 46. } else { 72. }))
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
                    card = card.child(
                        row()
                            .rounded_sm()
                            .px_1()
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
        if self.editor.repo_browser.view == 4 {
            self.compare_transfer(cx);
            return;
        }
        let Some(root) = self.output_root() else {
            return;
        };
        if !self.workspace_ui.browsing_repository() {
            return;
        }
        let e = &mut self.editor;
        let b = &mut e.repo_browser;
        if self.tab != Tab::Workspace
            || b.archive.is_some()
            || b.view != 2
            || b.compare.loading.is_some()
            || b.compare.recovery_busy()
            || b.staging.is_some()
            || e.repo_pending
            || e.repo_checked.is_none()
            || e.drag.is_some()
        {
            return;
        }
        if e.link.as_ref().is_none_or(|link| link.root != root) {
            return;
        }
        let Some(repo) = e.repo.as_ref() else { return };
        let Some(items) = repo.details.as_ref().and_then(|d| d.conflicts.as_ref()) else {
            return;
        };
        let Some(target) = items.get(b.index).cloned() else {
            return;
        };
        let paired = target.companion_index(items).map(|i| items[i].clone());
        let branch = repo.branch.clone();
        let head = repo.head.clone();
        let ticket = Arc::new(());
        b.compare = Compare {
            loading: Some(ticket.clone()),
            ..Default::default()
        };
        let trace = e.lab.is_some();
        cx.spawn(async move |this, cx| {
            let here = root.clone();
            let result = cx
                .background_executor()
                .spawn(async move {
                    compare_conflict_pair(
                        &here,
                        branch.as_deref(),
                        head.as_deref(),
                        &target,
                        paired.as_ref(),
                    )
                    .map(|(primary, secondary)| {
                        let mut cards = Cards::new(primary);
                        cards.companion = paired
                            .zip(secondary)
                            .map(|(entry, data)| (entry, Box::new(Cards::new(data))));
                        cards
                    })
                })
                .await;
            let _ = this.update(cx, |s, cx| {
                let current = s.tab == Tab::Workspace
                    && s.workspace_ui.browsing_repository()
                    && s.output_root().as_ref() == Some(&root)
                    && s.editor.link.as_ref().is_some_and(|link| link.root == root);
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
                if !current {
                    cx.notify();
                    return;
                }
                if let Ok(cards) = &result {
                    b.compare.offset = cards
                        .aligned
                        .as_ref()
                        .and_then(|a| a.starts().next())
                        .unwrap_or_else(|| cards.data.first_difference.saturating_sub(1));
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

fn jump(
    cx: &mut Context<StudioApp>,
    name: &'static str,
    offset: usize,
    cards: &Cards,
) -> impl IntoElement {
    let receipt = cards.ticket.clone();
    let button = div()
        .id(name)
        .cursor_pointer()
        .px_1()
        .text_color(rgb(ACCENT))
        .child(name)
        .on_click(cx.listener(move |s, _, _, cx| {
            let compare = &mut s.editor.repo_browser.compare;
            if s.tab == Tab::Workspace
                && matches!(&compare.result,Some(Ok(live)) if Arc::ptr_eq(&receipt,&live.ticket))
            {
                compare.offset = offset;
                cx.notify();
            }
        }));
    measure(name, button, cx)
}

pub(super) fn measure(
    _name: &'static str,
    button: gpui::Stateful<Div>,
    _cx: &mut Context<StudioApp>,
) -> gpui::Stateful<Div> {
    #[cfg(debug_assertions)]
    if matches!(
        std::env::var("MAGS_CHECK_INPUT").as_deref(),
        Ok("conflict-review" | "conflict-recovery")
    ) {
        return input::measure(_name, button, _cx);
    }
    button
}

impl Compare {
    pub(super) fn loading_copy(&self) -> bool {
        self.loading.is_some()
    }
    pub(super) fn recovery_busy(&self) -> bool {
        self.recovery.busy() || self.resolution.busy()
    }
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
            let pair = conflicts[idx].clone();
            let source = target.clone();
            let button = div()
                .id("compare-pair")
                .cursor_pointer()
                .px_1()
                .text_color(rgb(ACCENT))
                .child(title)
                .on_click(cx.listener(move |s, _, w, cx| {
                    let e = &mut s.editor;
                    if s.tab != Tab::Workspace
                        || e.repo_pending
                        || e.drag.is_some()
                        || e.repo_browser.view != 2
                    {
                        return;
                    }
                    let Some(items) = e
                        .repo
                        .as_ref()
                        .and_then(|r| r.details.as_ref())
                        .and_then(|d| d.conflicts.as_ref())
                    else {
                        return;
                    };
                    if items.get(e.repo_browser.index) != Some(&source)
                        || items.get(idx) != Some(&pair)
                    {
                        return;
                    }
                    e.repo_browser.select(2, idx);
                    e.dock.scene_focus = false;
                    w.focus(&s.pane_focus(w), cx);
                    s.compare_git_versions(cx);
                }));
            bar = bar
                .child(div().flex_1())
                .child(measure("compare-pair", button, cx));
        }
        let mut panel = col().gap_1().flex_none().child(bar);
        if let Some(path) = target.exact_path() {
            panel = panel.child(
                div()
                    .min_w_0()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(path.to_owned()),
            );
            if let Some(idx) = target.companion_index(conflicts) {
                let pair = &conflicts[idx];
                let kind = if path.ends_with(".meta") {
                    "Asset"
                } else {
                    "Metadata"
                };
                panel = panel.child(label(format!(
                    "{kind} in index    ·    Ours {}    ·    Theirs {}",
                    relation(pair, 1).to_lowercase(),
                    relation(pair, 2).to_lowercase()
                )));
            }
        }
        match &self.result {
            None => panel,
            Some(Err(err)) => panel.child(label(match err {
                CompareError::Unsupported => "Unsupported index entry · inspect in Git",
                CompareError::Stale => "Branch or stage changed · check Workspace again",
                CompareError::Unavailable => "One or more local versions unavailable",
            })),
            Some(Ok(cards)) => {
                panel = panel.child(self.identities(cards, target, cx));
                panel = panel.child(self.resolution_controls(cards, target, cx));
                self.preview_body(
                    panel,
                    cards,
                    target,
                    "Git index snapshot   ·   Working files unchanged",
                    cx,
                )
            }
        }
    }

    fn preview_body(
        &self,
        mut panel: Div,
        cards: &Cards,
        target: &Conflict,
        footer: &'static str,
        cx: &mut Context<StudioApp>,
    ) -> Div {
        if let Some(aligned) = &cards.aligned {
            return cards
                .text_panel(panel, target, aligned, self.offset, cx)
                .child(label(footer));
        }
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
                        d.child(jump(
                            cx,
                            "Previous lines",
                            start.saturating_sub(LINES),
                            cards,
                        ))
                    })
                    .when(end < total, |d| d.child(jump(cx, "Next lines", end, cards))),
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
            .child(label(footer))
    }
}
