use super::*;
use gpui::{point, Bounds, PathBuilder, Pixels};

const COLORS: [u32; 3] = [0xff7d7d, 0x81d793, 0x70b6ff];

fn sample(label: &'static str, q: Q, _draft: &field::Draft) -> gpui::Div {
    #[cfg(debug_assertions)]
    let paint = _draft.rotation_hits.clone();
    // Fixed orthographic view from (1,1,-1), identical for both rotations.
    let axis = axes(q);
    let chart = gpui::canvas(
        |_, _, _| {},
        move |bounds: Bounds<Pixels>, _, window, _| {
            let center = bounds.center();
            let scale = (f32::from(bounds.size.width).min(f32::from(bounds.size.height)) * 0.5
                - 4.)
                .max(0.);
            if scale < 4. {
                return;
            }
            #[cfg(debug_assertions)]
            let mut drawn = 0;
            for ([x, y, z], ink) in axis.into_iter().zip(COLORS) {
                let end = center
                    + point(
                        px((x + z) * std::f32::consts::FRAC_1_SQRT_2 * scale),
                        px((x - 2. * y - z) * scale / 6f32.sqrt()),
                    );
                let mut path = PathBuilder::stroke(px(1.8));
                path.move_to(center);
                path.line_to(end);
                if let Ok(path) = path.build() {
                    window.paint_path(path, rgb(ink));
                    #[cfg(debug_assertions)]
                    {
                        drawn += 1;
                    }
                }
                window.paint_quad(gpui::fill(
                    Bounds::new(end - point(px(2.), px(2.)), gpui::size(px(4.), px(4.))),
                    rgb(ink),
                ));
            }
            #[cfg(debug_assertions)]
            if let Some(positions) = &paint {
                let mask = window.content_mask().bounds;
                if drawn == 3
                    && scale >= 25.
                    && mask.contains(&bounds.origin)
                    && mask.contains(
                        &(bounds.origin
                            + point(bounds.size.width - px(1.), bounds.size.height - px(1.))),
                    )
                {
                    let mut hits = positions.get();
                    hits[usize::from(label == "Draft")] = Some((bounds, q));
                    positions.set(hits);
                }
            }
        },
    )
    .w_full()
    .h(px(62.));
    div()
        .flex()
        .flex_col()
        .flex_1()
        .min_w_0()
        .items_center()
        .child(shell::label(label))
        .child(chart)
}

pub(in crate::app::editor::components) fn comparison(
    draft: &field::Draft,
    cx: &mut Context<StudioApp>,
) -> Option<gpui::Div> {
    if draft.command["kind"] != KIND {
        return None;
    }
    let before = unit(&draft.command["value"])?;
    let input = draft.input.read(cx);
    let mut body = div()
        .flex()
        .flex_col()
        .gap_1()
        .rounded_md()
        .p_2()
        .bg(rgb(0x151b22));
    if input.composition_pending() {
        return Some(body.child(shell::label("Finish typing to preview the rotation.")));
    }
    let Some(q) = candidate(&input.text).ok().as_ref().and_then(unit) else {
        return Some(body.child(
            shell::label("Use an axis and degrees or a unit quaternion.").text_color(rgb(WARN)),
        ));
    };
    let mut info = shell::row().gap_2().text_xs();
    for (name, ink) in ["X", "Y", "Z"].into_iter().zip(COLORS) {
        info = info.child(div().text_color(rgb(ink)).child(name));
    }
    let change = if q == before.map(|v| -v) {
        "Same orientation · opposite sign".to_owned()
    } else {
        format!("{:.2}° change", difference(before, q))
    };
    body = body
        .child(
            shell::row()
                .child(sample("Original", before, draft))
                .child(sample("Draft", q, draft)),
        )
        .child(info.child(div().flex_1()).child(change));
    Some(body)
}
