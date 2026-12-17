//! Read-only three-column excerpts. Rows always refer to original stage
//! line numbers, even after an addition or removal on just one side.
use super::*;
use align::{change, Change};

impl Cards {
    pub(super) fn text_panel(
        &self,
        mut panel: Div,
        target: &Conflict,
        aligned: &Aligned,
        start: usize,
        cx: &mut Context<StudioApp>,
    ) -> Div {
        let total = aligned.rows.len();
        let end = (start + LINES).min(total);
        let previous = aligned.starts().rev().find(|&n| n < start);
        let next = aligned.starts().find(|&n| n > start);
        let limited = self
            .data
            .stages
            .iter()
            .any(|s| matches!(s, StagePreview::Text { clipped: true, .. }));
        let summary = match aligned.blocks.len() {
            0 if limited => "No visible edits in excerpt".to_owned(),
            0 => "No visible text edits".to_owned(),
            1 => "1 change group".to_owned(),
            n => format!("{n} change groups"),
        };
        panel = panel.child(
            row()
                .flex_wrap()
                .child(label(summary))
                .child(div().flex_1())
                .when_some(previous, |d, n| {
                    d.child(jump(cx, "Previous change", n, self))
                })
                .when_some(next, |d, n| d.child(jump(cx, "Next change", n, self))),
        );
        // Keep both paging controls beside the group navigation. Appending
        // them below the grid can strand them outside a short dock's viewport.
        if total > LINES {
            panel = panel.child(
                row()
                    .flex_wrap()
                    .child(label(format!("Rows {}–{end} of {total}", start + 1)))
                    .child(div().flex_1())
                    .when(start > 0, |d| {
                        d.child(jump(
                            cx,
                            "Previous lines",
                            start.saturating_sub(LINES),
                            self,
                        ))
                    })
                    .when(end < total, |d| d.child(jump(cx, "Next lines", end, self))),
            );
        }
        if limited {
            panel = panel.child(
                label("Limited or sanitized excerpts · compare full blobs in Git")
                    .text_color(rgb(0xffc784)),
            );
        }
        let mut stages = row().items_start();
        for (side, stage) in target.stages().into_iter().enumerate() {
            let mut head = col()
                .flex_1()
                .min_w_0()
                .px_1()
                .child(
                    row()
                        .child(
                            div()
                                .text_color(rgb(COLORS[side]))
                                .font_weight(FontWeight::SEMIBOLD)
                                .child(NAMES[side]),
                        )
                        .child(div().flex_1())
                        .child(
                            label(stage.map_or("—", |s| short(&s.id)).to_owned())
                                .min_w_0()
                                .truncate(),
                        ),
                )
                .child(label(relation(target, side)));
            if side != 0 && stage.is_some() {
                let [add, remove, edit] = aligned.counts[side - 1];
                head = head.child(label(format!("+{add}    −{remove}    ~{edit}")));
            } else if side == 0 {
                head = head.child(label("Added · Removed · Edited").text_xs().truncate());
            }
            stages = stages.child(head);
        }
        panel = panel.child(stages);
        for index in start..end {
            let line = aligned.rows[index];
            let base = line[0].map(|i| &self.lines(0)[i]);
            let mut cells = row();
            for side in 0..3 {
                let text = line[side].map(|i| &self.lines(side)[i]);
                let (symbol, background, ink) = match change(base, text) {
                    Change::Same => ("", 0x191d25, 0xb9c2d0),
                    Change::Added => ("+", 0x153a34, 0x8ce2c0),
                    Change::Removed => ("−", 0x42292f, 0xf5b1ac),
                    Change::Replaced => (
                        "~",
                        if side == 1 { 0x253e64 } else { 0x41305f },
                        COLORS[side],
                    ),
                };
                let number = line[side].map_or_else(String::new, |n| (n + 1).to_string());
                let raw = text.map(String::as_str).unwrap_or(if symbol == "−" {
                    "Removed"
                } else {
                    "—"
                });
                let title = if raw.is_empty() { "Empty line" } else { raw };
                let cell = row()
                    .id(("comparison-line", index * 3 + side))
                    .flex_1()
                    .min_w_0()
                    .h(px(23.))
                    .px_1()
                    .rounded_sm()
                    .bg(rgb(background))
                    .text_color(rgb(ink))
                    .tooltip(crate::app::perf::tip(format!(
                        "{}  {number}  {title}",
                        NAMES[side]
                    )))
                    .child(label(format!("{symbol}{number}")).flex_none())
                    .child(div().flex_1().min_w_0().truncate().child(raw.to_owned()));
                cells = cells.child(cell);
            }
            panel = panel.child(cells);
        }
        panel
    }
}
