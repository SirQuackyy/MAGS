//! Keep image dimensions stable as the reviewer alternates commits.
use super::*;

#[derive(Clone, Copy, Default, PartialEq, Eq, Debug)]
pub(super) enum Mode {
    #[default]
    Compare,
    Before,
    After,
    Changed,
}

fn tile(label: &str, image: &Arc<RenderImage>, height: f32) -> gpui::Div {
    div()
        .flex_1()
        .min_w_0()
        .flex()
        .flex_col()
        .gap_1()
        .child(
            div()
                .text_xs()
                .text_color(rgb(MUTED))
                .child(label.to_owned()),
        )
        .child(
            div()
                .w_full()
                .flex()
                .flex_none()
                .items_center()
                .justify_center()
                .overflow_hidden()
                .h(px(height))
                .bg(rgb(0x303846))
                .rounded_md()
                .p_1()
                .child(
                    img(image.clone())
                        .w_full()
                        .h(px(height - 8.))
                        .object_fit(gpui::ObjectFit::Contain),
                ),
        )
}

pub(super) fn render(
    app: &StudioApp,
    rv: &ReviewUi,
    v: &AssetView,
    cx: &mut Context<StudioApp>,
) -> gpui::Div {
    let AssetView::Image {
        old,
        new,
        heat,
        stats,
    } = v
    else {
        return div();
    };
    let mut controls = div().flex().flex_wrap().gap_1().items_center();
    let generation = rv.generation;
    let selection = rv.sel;
    let pair = old.is_some() && new.is_some();
    let mode = if !pair {
        if old.is_some() {
            Mode::Before
        } else {
            Mode::After
        }
    } else {
        rv.image_mode
    };
    if pair {
        for (value, id, label) in [
            (Mode::Compare, "rv-pair", "Compare"),
            (Mode::Before, "rv-before", "Before"),
            (Mode::After, "rv-after", "After"),
            (Mode::Changed, "rv-heat", "Changed pixels"),
        ] {
            if value == Mode::Changed && heat.is_none() {
                continue;
            }
            let action = if value == mode {
                primary(id, label, ACCENT)
            } else {
                button(id, label, MUTED)
            };
            controls = controls.child(measure_review(app, id, action).on_click(cx.listener(
                move |this, _, _, cx| {
                    if let Some(r) = this
                        .diff_review
                        .as_mut()
                        .filter(|r| r.generation == generation && r.sel == selection)
                    {
                        r.image_mode = value;
                        cx.notify();
                    }
                },
            )));
        }
    }
    let height = if rv.full_width { 336. } else { 218. };
    let mut stage = div().flex().w_full().min_w_0().gap_2();
    if matches!(mode, Mode::Compare | Mode::Before) {
        if let Some(im) = old {
            stage = stage.child(tile("Before", im, height));
        }
    }
    if matches!(mode, Mode::Compare | Mode::After) {
        if let Some(im) = new {
            stage = stage.child(tile("After", im, height));
        }
    }
    if mode == Mode::Changed {
        if let Some(im) = heat {
            stage = stage.child(tile("Difference between the two revisions", im, height));
        }
    }
    div()
        .flex()
        .flex_col()
        .gap_2()
        .min_w_0()
        .child(controls)
        .child(div().text_xs().text_color(rgb(TEXT)).child(stats.clone()))
        .child(stage)
}
