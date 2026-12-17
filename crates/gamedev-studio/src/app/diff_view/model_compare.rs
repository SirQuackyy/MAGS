//! Keep the two Git revisions on the same camera even when a view fails to render.
use super::*;

type Frames = [Option<Arc<RenderImage>>; YAW.len()];

pub(super) fn dimensions(triangles: usize, min: [f32; 3], max: [f32; 3]) -> Option<String> {
    if triangles == 0 {
        return None;
    }
    let span: [f32; 3] = std::array::from_fn(|i| max[i] - min[i]);
    // The camera computes a center and a squared distance in f32.
    let safe = (0..3).all(|i| span[i] >= 0. && (min[i] + max[i]).is_finite());
    let squared = span.iter().map(|v| v * v).sum::<f32>();
    if !safe || squared <= 0. || !squared.is_finite() {
        return None;
    }
    let [x, y, z] = span;
    Some(format!(" · rest XYZ {x:.3} × {y:.3} × {z:.3} m"))
}

#[cfg(debug_assertions)]
pub(super) fn record_pixels(
    old: &[Option<image::RgbaImage>; YAW.len()],
    new: &[Option<image::RgbaImage>; YAW.len()],
) {
    use sha2::{Digest, Sha256};
    let proof = |frames: &[Option<image::RgbaImage>; YAW.len()]| {
        frames.each_ref().map(|entry| {
            entry.as_ref().map(|frame| {
                let first = frame.get_pixel(0, 0);
                serde_json::json!({"hash":format!("{:x}",Sha256::digest(frame.as_raw())),
                "size":frame.dimensions(),"different":frame.pixels().filter(|p|*p!=first).count()})
            })
        })
    };
    println!(
        "MAGS_MODEL_PIXELS {}",
        serde_json::json!({"before":proof(old),"after":proof(new)})
    );
}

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
    fn review_bounds_refuse_empty_and_unframeable_scenes() {
        assert!(dimensions(0, [0.; 3], [1.; 3]).is_none());
        assert!(dimensions(1, [0.; 3], [0.; 3]).is_none());
        assert!(dimensions(1, [1.; 3], [0.; 3]).is_none());
        assert!(dimensions(1, [0.; 3], [f32::NAN; 3]).is_none());
        assert!(dimensions(1, [0.; 3], [f32::MAX; 3]).is_none());
        assert!(dimensions(1, [0.; 3], [1., 1., 0.]).is_some());
        assert!(dimensions(1, [-0.54, -0.9, -0.54], [0.54, 0.96, 0.54])
            .unwrap()
            .contains("1.080 × 1.860 × 1.080 m"));
    }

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
