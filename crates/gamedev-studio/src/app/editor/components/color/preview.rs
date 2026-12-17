use super::*;

// Each swatch has an opaque RGB half and a transparent half over a checker.
// Display normalized stored values without inferring the project's color space.
pub(in crate::app::editor::components) fn chip(swatch: Swatch, size: f32) -> gpui::Div {
    let unit = size / 2.;
    let cell = |light: bool| {
        div()
            .size(px(unit))
            .bg(rgb(if light { 0xe0e2e6 } else { 0x454b56 }))
            .child(div().size_full().bg(gpui::rgba(swatch.packed)))
    };
    let stripe = |first| div().flex().child(cell(first)).child(cell(!first));
    div()
        .flex()
        .flex_none()
        .rounded_sm()
        .overflow_hidden()
        .child(div().size(px(size)).bg(rgb(swatch.packed >> 8)))
        .child(
            div()
                .flex()
                .flex_col()
                .child(stripe(true))
                .child(stripe(false)),
        )
}

impl Swatch {
    pub(in crate::app::editor::components) fn help(self) -> String {
        format!(
            "Stored RGB and alpha over checks · #{:08X} · Alpha {} · 8-bit preview{}",
            self.packed,
            self.alpha,
            if self.clipped {
                " clipped to 0–1"
            } else {
                ""
            }
        )
    }
}

fn strip(title: &'static str, sample: Swatch, _draft: &field::Draft) -> gpui::Div {
    let tile = chip(sample, 20.);
    #[cfg(debug_assertions)]
    let tile = if let Some(hits) = _draft.color_hits.clone() {
        let index = usize::from(title == "Draft");
        tile.relative().child(
            gpui::canvas(
                |_, _, _| {},
                move |bounds, _, window, _| {
                    let mask = window.content_mask().bounds;
                    if mask.contains(&bounds.center())
                        && bounds.size.width >= px(39.)
                        && bounds.size.height >= px(19.)
                    {
                        let mut values = hits.get();
                        values[index] = Some((bounds, sample.packed, sample.clipped));
                        hits.set(values);
                    }
                },
            )
            .absolute()
            .inset_0(),
        )
    } else {
        tile
    };
    shell::row()
        .flex_none()
        .gap_2()
        .text_xs()
        .child(shell::label(title).w(px(48.)).flex_none())
        .child(tile)
        .child(format!("#{:08X}", sample.packed))
        .child(
            shell::label(format!("α {}", sample.alpha))
                .min_w_0()
                .truncate(),
        )
        .when(sample.clipped, |d| {
            d.child(div().flex_none().text_color(rgb(WARN)).child("Clipped"))
        })
}

pub(in crate::app::editor::components) fn comparison(
    draft: &field::Draft,
    cx: &mut Context<StudioApp>,
) -> Option<gpui::Div> {
    if draft.command["kind"] != "color" {
        return None;
    }
    let original = &draft.command["value"];
    let input = draft.input.read(cx);
    let before = display(original)?;
    let mut body = div()
        .flex()
        .flex_col()
        .gap_1()
        .p_2()
        .rounded_md()
        .bg(rgb(0x151b22))
        .child(strip("Original", before, draft));
    if input.composition_pending() {
        body = body.child(shell::label("Finish typing to preview the color.").text_xs());
    } else if let Some(next) = candidate(original, &input.text)
        .ok()
        .as_ref()
        .and_then(display)
    {
        body = body.child(strip("Draft", next, draft));
    } else {
        body = body.child(
            shell::label("Enter four numbers or a six or eight digit hex color.")
                .text_xs()
                .text_color(rgb(WARN)),
        );
    }
    Some(
        body.child(
            shell::label("8-bit preview of stored channels · #RRGGBB keeps alpha").text_xs(),
        ),
    )
}
