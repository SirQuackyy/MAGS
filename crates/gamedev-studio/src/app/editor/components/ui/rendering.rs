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
                // Reserve this border even when idle. Adding it only on
                // hover shifts the slot's content and hit center by one pixel.
                .border_b_2()
                .border_color(rgb(PANEL))
                .bg(rgb(color))
                .hover(|d| d.border_color(rgb(TEXT)))
                .tooltip(tip(self.tip(bit)));
            #[cfg(debug_assertions)]
            let tile = if _editor.lab.is_some()
                && _editor.state["renderingFixture"] == true
                && std::env::var("MAGS_RENDERING_VIEW").as_deref() == Ok("1")
            {
                // Require the actual sparse slot, incoming bit and visible color.
                // An off-by-one name lookup or a malformed second row must fail.
                let marker = match (row_index, bit, self.bits, self.tip(bit), color) {
                    (0, 0, 0x80008001, tip, ACCENT)
                        if tip.starts_with("Rendering layer #0  World · On\n") =>
                    {
                        Some("rendering-left")
                    }
                    (0, 15, 0x80008001, tip, ACCENT)
                        if tip.starts_with("Rendering layer #15  Rim · On\n") =>
                    {
                        Some("rendering-middle")
                    }
                    (0, 31, 0x80008001, tip, WARN)
                        if tip.starts_with("Rendering layer #31  Unnamed · On\n") =>
                    {
                        Some("rendering-right")
                    }
                    (0, 1..=14 | 16..=30, 0x80008001, _, _) => None,
                    _ => Some("rendering-unexpected"),
                };
                let targets = _editor.lab_targets.clone();
                let hovered = targets.clone();
                tile.on_mouse_move(move |ev, _, _| {
                    let mut hits = hovered.borrow_mut();
                    if let Some(bounds) = marker
                        .and_then(|tag| hits.get(tag).copied())
                        .filter(|bounds| bounds.center() == ev.position)
                    {
                        hits.insert("rendering-hover", bounds);
                    }
                })
                .relative()
                .child(
                    canvas(
                        |_, _, _| {},
                        move |bounds, _, w, _| {
                            if let Some(tag) = marker {
                                if w.content_mask().bounds.contains(&bounds.center()) {
                                    targets.borrow_mut().insert(tag, bounds);
                                }
                            }
                        },
                    )
                    .absolute()
                    .inset_0(),
                )
            } else {
                tile
            };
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
