//! Display a frozen, digest-verified proposal. No Git operations or merge
//! actions belong here. The caller still owns the approval transaction.
use super::{
    diff_view::{split_row, unified_row},
    StudioApp,
};
use crate::widgets::{button, chip, theme::*};
use gpui::{div, prelude::*, px, rgb, Context, SharedString};
use studio_core::{
    engine::RepairView,
    review_diff::{self as rd, DiffLine, Hunk, LineKind},
};

fn range(text: &str, prefix: char) -> Option<(u32, u32)> {
    let text = text.strip_prefix(prefix)?;
    let (start, count) = text.split_once(',').unwrap_or((text, "1"));
    let (start, count) = (start.parse::<u32>().ok()?, count.parse::<u32>().ok()?);
    start.checked_add(count)?;
    (start > 0 || count == 0).then_some((start, count))
}
fn parse(patch: &str) -> Option<Vec<Hunk>> {
    let mut hunks = Vec::<Hunk>::new();
    let (mut old, mut new) = (0, 0);
    for text in patch.lines() {
        if let Some(header) = text.strip_prefix("@@ ") {
            let (coords, context) = header.split_once(" @@")?;
            let (left, right) = coords.split_once(' ')?;
            let (old_start, old_lines) = range(left, '-')?;
            let (new_start, new_lines) = range(right, '+')?;
            old = old_start;
            new = new_start;
            hunks.push(Hunk {
                old_start,
                new_start,
                old_lines,
                new_lines,
                header: context.trim().to_owned(),
                lines: vec![],
            });
            continue;
        }
        let Some(h) = hunks.last_mut() else {
            if ![
                "diff --git ",
                "index ",
                "--- ",
                "+++ ",
                "new file ",
                "deleted file ",
            ]
            .iter()
            .any(|s| text.starts_with(s))
            {
                return None;
            }
            continue;
        };
        if text == r"\ No newline at end of file" {
            h.lines
                .last_mut()?
                .text
                .push_str("   ⏎ No trailing newline");
            continue;
        }
        let kind = match text.as_bytes().first()? {
            b'+' => LineKind::Added,
            b'-' => LineKind::Removed,
            b' ' => LineKind::Context,
            _ => return None,
        };
        let old_no = (kind != LineKind::Added).then_some(old);
        let new_no = (kind != LineKind::Removed).then_some(new);
        if old_no.is_some() {
            old = old.checked_add(1)?
        }
        if new_no.is_some() {
            new = new.checked_add(1)?
        }
        if old > h.old_start + h.old_lines || new > h.new_start + h.new_lines {
            return None;
        }
        h.lines.push(DiffLine {
            kind,
            old_no,
            new_no,
            text: text[1..].into(),
            spans: vec![],
        });
    }
    for h in &mut hunks {
        if h.lines.iter().filter(|l| l.old_no.is_some()).count() != h.old_lines as usize
            || h.lines.iter().filter(|l| l.new_no.is_some()).count() != h.new_lines as usize
        {
            return None;
        }
        rd::pair_word_diffs(h);
    }
    (!hunks.is_empty()).then_some(hunks)
}

struct File {
    path: String,
    why: String,
    raw: String,
    hunks: Option<Vec<Hunk>>,
    added: usize,
    removed: usize,
}
pub(super) struct Preview {
    idea: String,
    digest: String,
    baseline: String,
    files: Vec<File>,
    index: usize,
    split: bool,
    block: Option<usize>,
}
impl Preview {
    #[cfg(debug_assertions)]
    pub(super) fn sample(patch: &str) -> Option<Self> {
        let hunks = parse(patch)?;
        let count = |kind| {
            hunks
                .iter()
                .flat_map(|h| &h.lines)
                .filter(|l| l.kind == kind)
                .count()
        };
        Some(Self {
            idea: String::new(),
            digest: "offline-example".into(),
            baseline: "Offline example".into(),
            files: vec![File {
                path: "Assets/Lighting/PierLight.cs".into(),
                why: "Read-only sample".into(),
                raw: patch.into(),
                added: count(LineKind::Added),
                removed: count(LineKind::Removed),
                hunks: Some(hunks),
            }],
            index: 0,
            split: false,
            block: None,
        })
    }

    #[cfg(debug_assertions)]
    pub(super) fn split_view(&self) -> bool {
        self.split
    }
    pub(super) fn new(plan: &RepairView, index: usize, split: bool) -> Option<Self> {
        let draft = plan.draft.as_ref()?;
        if plan.agent != "patch" || plan.stage != "review" {
            return None;
        }
        let mut files = vec![];
        let mut selected = None;
        for r in &draft.rows {
            if r.diff.is_empty() {
                continue;
            }
            if r.index == index {
                selected = Some(files.len())
            }
            let hunks = parse(&r.diff);
            let count = |kind| {
                hunks
                    .iter()
                    .flatten()
                    .flat_map(|h| h.lines.iter())
                    .filter(|l| l.kind == kind)
                    .count()
            };
            files.push(File {
                path: plan.files.get(r.index)?.path.clone(),
                why: r.why.clone(),
                raw: r.diff.clone(),
                added: count(LineKind::Added),
                removed: count(LineKind::Removed),
                hunks,
            });
        }
        let baseline = if plan.reason == "edits" && plan.batch.is_some() {
            "Task group".into()
        } else if plan.reason == "edits" {
            format!("Task · {:.8}", draft.incoming)
        } else {
            format!("Current · {:.8}", draft.parent)
        };
        Some(Self {
            idea: plan.id.clone(),
            digest: plan.digest(),
            baseline,
            files,
            index: selected?,
            split,
            block: None,
        })
    }
}
impl StudioApp {
    pub(super) fn repair_lens(&self, cx: &mut Context<Self>) -> Option<gpui::Div> {
        let p = self.nav.repair_preview.as_ref()?;
        let valid = self
            .backend
            .studio()
            .and_then(|s| s.repair_view(&p.idea).ok())
            .is_some_and(|v| v.digest() == p.digest);
        #[cfg(debug_assertions)]
        let valid = valid
            || (self.editor.patch_sample
                && self.backend.studio().is_none()
                && p.idea.is_empty()
                && p.digest == "offline-example");
        let f = &p.files[p.index];
        let wide = self.nav.window_width >= 930.;
        let split = p.split;
        let mut shell = div()
            .absolute()
            .top_0()
            .bottom_0()
            .left_0()
            .right_0()
            .occlude()
            .bg(rgb(BG))
            .p_3()
            .flex()
            .flex_col()
            .gap_2();
        let close = button("proposal-back", "Back to review", ACCENT).on_click(cx.listener(
            |this, _, _, cx| {
                this.nav.repair_preview = None;
                cx.notify()
            },
        ));
        if !valid {
            return Some(
                shell
                    .child(close)
                    .child("This draft changed. Return to review to see the latest edits."),
            );
        }
        let actions = div()
            .flex()
            .flex_wrap()
            .gap_2()
            .items_center()
            .child(close)
            .child(chip("Read only", MUTED))
            .child(div().flex_1())
            .child(
                button("proposal-prev", "‹ File", MUTED).on_click(cx.listener(|this, _, _, cx| {
                    if let Some(p) = this.nav.repair_preview.as_mut() {
                        p.index = (p.index + p.files.len() - 1) % p.files.len();
                        p.block = None
                    }
                    cx.notify()
                })),
            )
            .child(format!("{} / {}", p.index + 1, p.files.len()))
            .child(
                button("proposal-next", "File ›", MUTED).on_click(cx.listener(|this, _, _, cx| {
                    if let Some(p) = this.nav.repair_preview.as_mut() {
                        p.index = (p.index + 1) % p.files.len();
                        p.block = None
                    }
                    cx.notify()
                })),
            )
            .child(super::studio::patch::measure(
                self,
                button(
                    "proposal-layout",
                    if split { "Unified" } else { "Side by side" },
                    ACCENT,
                )
                .on_click(cx.listener(|this, _, _, cx| {
                    if let Some(p) = this.nav.repair_preview.as_mut() {
                        p.split = !p.split
                    }
                    cx.notify()
                })),
                "Swap comparison",
            ));
        shell = shell.child(actions);
        let mut body = div().flex_1().min_h_0().flex().gap_2();
        if wide {
            let mut list = div()
                .id("draft-paths")
                .flex_none()
                .w(px(235.))
                .overflow_y_scroll()
                .bg(rgb(PANEL))
                .rounded_md()
                .p_1()
                .child(
                    div()
                        .p_2()
                        .text_xs()
                        .text_color(rgb(MUTED))
                        .child("CHANGED FILES"),
                );
            for (i, file) in p.files.iter().enumerate() {
                let name = file
                    .path
                    .rsplit('/')
                    .next()
                    .unwrap_or(&file.path)
                    .to_string();
                list = list.child(
                    div()
                        .id(("draft-select", i))
                        .p_2()
                        .rounded_md()
                        .cursor_pointer()
                        .when(i == p.index, |d| d.bg(rgb(PANEL2)))
                        .hover(|d| d.bg(rgb(PANEL2)))
                        .child(
                            div()
                                .text_sm()
                                .truncate()
                                .text_color(rgb(if i == p.index { ACCENT } else { TEXT }))
                                .child(name),
                        )
                        .child(
                            div()
                                .flex()
                                .text_xs()
                                .gap_2()
                                .child(div().text_color(rgb(OK)).child(format!("+{}", file.added)))
                                .child(
                                    div()
                                        .text_color(rgb(ERR))
                                        .child(format!("−{}", file.removed)),
                                ),
                        )
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if let Some(p) = this.nav.repair_preview.as_mut() {
                                p.index = i;
                                p.block = None
                            }
                            cx.notify()
                        })),
                );
            }
            body = body.child(list);
        }
        let mut detail = div()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .flex()
            .flex_col()
            .gap_2()
            .child(div().text_sm().child(f.path.clone()))
            .child(div().text_xs().text_color(rgb(MUTED)).child(f.why.clone()));
        let mut bar = div()
            .flex()
            .items_center()
            .flex_wrap()
            .gap_2()
            .child(chip(p.baseline.clone(), MUTED))
            .child("→")
            .child(chip("Proposed", ACCENT))
            .child(chip(format!("+{}", f.added), OK))
            .child(chip(format!("−{}", f.removed), ERR));
        let mut viewport = div()
            .id(SharedString::from(format!(
                "draft-source-{}-{}-{:?}",
                p.digest, p.index, p.block
            )))
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .bg(rgb(PANEL))
            .rounded_md();
        if let Some(parts) = &f.hunks {
            let kind = rd::file_kind(&f.path);
            if parts.len() > 1 {
                bar = bar.child(div().flex_1()).child(
                    button(
                        "all-parts",
                        p.block
                            .map(|k| format!("Show all · {}/{}", k + 1, parts.len()))
                            .unwrap_or(format!("All {} hunks", parts.len())),
                        MUTED,
                    )
                    .on_click(cx.listener(|this, _, _, cx| {
                        if let Some(p) = this.nav.repair_preview.as_mut() {
                            p.block = None
                        }
                        cx.notify()
                    })),
                );
                for (back, label) in [(true, "‹ Hunk"), (false, "Hunk ›")] {
                    let len = parts.len();
                    bar = bar.child(button(label, label, ACCENT).on_click(cx.listener(
                        move |this, _, _, cx| {
                            if let Some(p) = this.nav.repair_preview.as_mut() {
                                p.block = Some(if back {
                                    (p.block.unwrap_or(0) + len - 1) % len
                                } else {
                                    (p.block.unwrap_or(len - 1) + 1) % len
                                })
                            }
                            cx.notify()
                        },
                    )));
                }
            }
            if split {
                viewport = viewport.child(
                    div()
                        .flex()
                        .gap_2()
                        .text_xs()
                        .text_color(rgb(MUTED))
                        .child(div().flex_1().p_2().child(p.baseline.clone()))
                        .child(div().flex_1().p_2().child("Proposed")),
                )
            }
            let mut code = div().font_family(MONO).text_xs().bg(rgb(BG));
            for (i, h) in parts.iter().enumerate() {
                if p.block.is_some_and(|n| n != i) {
                    continue;
                }
                code = code.child(
                    div()
                        .flex()
                        .gap_2()
                        .px_2()
                        .py_1()
                        .bg(rgb(PANEL2))
                        .text_color(rgb(ACCENT))
                        .child(format!(
                            "@@ −{},{} +{},{} @@",
                            h.old_start, h.old_lines, h.new_start, h.new_lines
                        ))
                        .child(div().min_w_0().truncate().child(h.header.clone())),
                );
                if split {
                    for (a, b) in h.side_by_side() {
                        code = code.child(split_row(
                            kind,
                            a.map(|x| &h.lines[x]),
                            b.map(|x| &h.lines[x]),
                        ))
                    }
                } else {
                    for l in &h.lines {
                        code = code.child(unified_row(kind, l))
                    }
                }
            }
            viewport = viewport.child(code);
        } else {
            viewport = viewport
                .child("Could not align this patch. Showing original diff.")
                .child(div().font_family(MONO).text_xs().child(f.raw.clone()));
        }
        detail = detail.child(bar).child(viewport);
        Some(shell.child(body.child(detail)))
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn parses_hunks_and_preserves_content() {
        let h=parse("diff --git a/F b/F\n--- a/F\n+++ b/F\n@@ -2,2 +2,2 @@ Member\n int π;\n---a\n+++b\n@@ -80,0 +81 @@\n+😀\n").unwrap();
        assert_eq!(h.len(), 2);
        assert_eq!(h[0].lines[1].old_no, Some(3));
        assert_eq!(h[0].lines[2].text, "++b");
        assert_eq!(h[1].lines[0].new_no, Some(81));
        assert!(!h[0].lines[1].spans.is_empty());
        assert!(parse("@@ -2,3 +3,2 @@\n-a\n+b\n").is_none());
        assert!(parse("@@ -0,0 +1 @@\n+a\n\\ No newline at end of file\n").is_some());
    }
}
