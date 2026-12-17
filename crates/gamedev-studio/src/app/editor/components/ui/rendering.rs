//! Preview only. Each slot is a hover target, never a mask toggle.
mod data;
use super::*;
pub(super) use data::read;
use data::Preview;

impl Preview<'_> {
    pub(super) fn paint(&self, row_index: usize, _editor: &Editor) -> Div {
        let mut strip = row().w_full().gap_0().h(px(17.)).flex_none();
        for bit in 0..32 {
            let color = match (self.on(bit), self.named(bit)) {
                (true, true) => ACCENT,
                (true, false) => WARN,
                (false, true) => BORDER,
                (false, false) => BG,
            };
            let tile = div()
                .id(("rendering-layer", row_index * 32 + bit))
                .h_full()
                .flex_1()
                .min_w_0()
                .border_r_1()
                .border_color(rgb(PANEL))
                .bg(rgb(color))
                .hover(|d| d.border_b_2().border_color(rgb(TEXT)))
                .tooltip(tip(self.tip(bit)));
            strip = strip.child(tile);
        }
        stack()
            .w_full()
            .gap_0()
            .child(
                div()
                    .min_w_0()
                    .truncate()
                    .text_xs()
                    .text_color(rgb(TEXT))
                    .child(self.title()),
            )
            .child(strip)
            .child(
                div()
                    .id(("rendering-layer-label", row_index))
                    .tooltip(tip(
                        "Hover a bit for its rendering layer. Copy for all selected names.",
                    ))
                    .text_xs()
                    .min_w_0()
                    .truncate()
                    .child(self.description()),
            )
    }
}
