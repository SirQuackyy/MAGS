//! Keep the two Git revisions on the same camera even when a view fails to render.
use super::*;

type Frames = [Option<Arc<RenderImage>>; YAW.len()];

#[derive(Clone, Copy, Default, Debug, PartialEq, Eq)]
pub(super) enum Side {
    #[default]
    Compare,
    Before,
    After,
}

#[derive(Clone, Copy, Default, Debug, PartialEq, Eq)]
pub(super) struct View {
    side: Side,
    angle: Option<usize>,
}

impl View {
    fn orbit(self, direction: i32) -> Self {
        let n = YAW.len() as i32;
        let index = self
            .angle
            .map(|i| i as i32)
            .unwrap_or(if direction > 0 { -1 } else { 0 });
        Self {
            angle: Some((index + direction).rem_euclid(n) as usize),
            ..self
        }
    }

    #[cfg(debug_assertions)]
    pub(super) fn trace(self, old: &Frames, new: &Frames) -> serde_json::Value {
        serde_json::json!({"angle":self.angle.map(|i|YAW[i]),"side":format!("{:?}",self.side),
            "before":old.each_ref().map(Option::is_some),"after":new.each_ref().map(Option::is_some)})
    }
}

fn tile(frame: &Option<Arc<RenderImage>>, angle: usize, height: f32) -> gpui::Div {
    let area = div()
        .flex()
        .w_full()
        .items_center()
        .justify_center()
        .bg(rgb(BG))
        .rounded_md()
        .h(px(height))
        .overflow_hidden();
    let area = if let Some(frame) = frame {
        area.child(
            img(frame.clone())
                .w_full()
                .h(px(height))
                .object_fit(gpui::ObjectFit::Contain),
        )
    } else {
        area.child(
            div()
                .text_xs()
                .text_color(rgb(MUTED))
                .child("View unavailable"),
        )
    };
    div()
        .flex()
        .flex_col()
        .flex_1()
        .min_w_0()
        .gap_1()
        .child(area)
        .child(
            div()
                .text_xs()
                .text_color(rgb(MUTED))
                .child(format!("{}°", YAW[angle])),
        )
}

pub(super) fn render(
    app: &StudioApp,
    rv: &ReviewUi,
    asset: &AssetView,
    cx: &mut Context<StudioApp>,
) -> gpui::Div {
    let AssetView::Model {
        old,
        new,
        old_stats,
        new_stats,
    } = asset
    else {
        return div();
    };
    let view = rv.model_view;
    let selection = rv.sel;
    let generation = rv.generation;
    let pair = old.iter().any(Option::is_some) && new.iter().any(Option::is_some);
    let mut controls = div().flex().items_center().flex_wrap().gap_1();
    for (id, label, next, active) in [
        (
            "rv-model-all",
            "All angles",
            View {
                angle: None,
                ..view
            },
            view.angle.is_none(),
        ),
        ("rv-model-prev", "Orbit −90°", view.orbit(-1), false),
        ("rv-model-next", "Orbit +90°", view.orbit(1), false),
        (
            "rv-model-compare",
            "Compare",
            View {
                side: Side::Compare,
                ..view
            },
            view.side == Side::Compare,
        ),
        (
            "rv-model-before",
            "Before",
            View {
                side: Side::Before,
                ..view
            },
            view.side == Side::Before,
        ),
        (
            "rv-model-after",
            "After",
            View {
                side: Side::After,
                ..view
            },
            view.side == Side::After,
        ),
    ] {
        if !pair && id == "rv-model-compare" {
            break;
        }
        let action = if active {
            primary(id, label, ACCENT)
        } else {
            button(id, label, MUTED)
        };
        controls = controls.child(measure_review(app, id, action).on_click(cx.listener(
            move |this, _, _, cx| {
                if let Some(r) = this.diff_review.as_mut().filter(|r| {
                    r.generation == generation && r.sel == selection && r.model_view == view
                }) {
                    r.model_view = next;
                    cx.notify();
                }
            },
        )));
    }
    let mut card = div().flex().flex_col().gap_2().min_w_0();
    if old.iter().chain(new.iter()).any(Option::is_some) {
        card = card.child(controls);
    }
    let mut panels = div().flex().gap_2().min_w_0();
    if view.angle.is_none() {
        panels = panels.flex_col();
    }
    for (which, label, frames, stats) in [
        (Side::Before, "Before", old, old_stats),
        (Side::After, "After", new, new_stats),
    ] {
        if pair && view.side != Side::Compare && view.side != which {
            continue;
        }
        let mut column = div().flex().flex_col().gap_1().min_w_0().child(
            div()
                .text_xs()
                .text_color(rgb(TEXT))
                .child(format!("{label} · {stats}")),
        );
        if view.angle.is_some() {
            column = column.flex_1();
        }
        if frames.iter().any(Option::is_some) {
            if let Some(i) = view.angle {
                column = column.child(tile(
                    &frames[i],
                    i,
                    if view.side == Side::Compare {
                        215.
                    } else {
                        286.
                    },
                ));
            } else {
                column = column.child(
                    div()
                        .flex()
                        .min_w_0()
                        .gap_1()
                        .children(frames.iter().enumerate().map(|(i, f)| tile(f, i, 125.))),
                );
            }
        } else if stats != "—" {
            column = column.child(
                div()
                    .text_xs()
                    .text_color(rgb(WARN))
                    .child("3D preview unavailable · inspect the source in Unity"),
            );
        }
        panels = panels.child(column);
    }
    card.child(panels).child(
        div()
            .text_xs()
            .text_color(rgb(MUTED))
            .child("Each model is fitted independently. Use the dimensions to compare scale."),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn review_orbit_preserves_side_and_visits_all_angles_in_both_directions() {
        for side in [Side::Before, Side::After, Side::Compare] {
            let initial = View { side, angle: None };
            let mut next = initial;
            for i in [0, 1, 2, 3, 0] {
                next = next.orbit(1);
                assert_eq!(
                    next,
                    View {
                        side,
                        angle: Some(i)
                    }
                );
            }
            assert_eq!(initial.orbit(-1), next.orbit(-1));
            assert_eq!(initial.orbit(-1).angle, Some(3));
        }
    }
}
