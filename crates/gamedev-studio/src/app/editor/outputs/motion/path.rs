use super::*;

pub(super) const HEIGHT: f32 = 80.;

pub(super) fn view(offsets: &[[f32; 3]], selected: usize) -> gpui::Stateful<Div> {
    let samples: Vec<[f64; 2]> = offsets
        .iter()
        .map(|&[x, _, z]| [f64::from(x), f64::from(z)])
        .collect();
    let stationary = samples.windows(2).all(|pair| pair[0] == pair[1]);
    col()
        .id("motion-root-path")
        .h(px(HEIGHT))
        .flex_none()
        .mx_1()
        .bg(rgb(BG))
        .tooltip(crate::app::perf::tip(
            "Top-down model-space path at the recorded samples. X points right and Z points up. Scrub to move the current marker.",
        ))
        .child(
            label(if stationary {
                "Root path · No sampled X/Z travel"
            } else {
                "Root path · X/Z · Recorded samples"
            })
            .px_2()
            .truncate(),
        )
        .child(
            canvas(
                |_, _, _| (),
                move |bounds: Bounds<Pixels>, (), w, _| {
                    let [width, height] = [
                        f32::from(bounds.size.width),
                        f32::from(bounds.size.height),
                    ];
                    let positions = project(&samples, width, height);
                    let at = |[x, y]: [f32; 2]| bounds.origin + point(px(x), px(y));
                    let mark = |[x, y]: [f32; 2], size: f32, color| {
                        gpui::fill(
                            Bounds::new(
                                at([x - size / 2., y - size / 2.]),
                                gpui::size(px(size), px(size)),
                            ),
                            rgb(color),
                        )
                    };
                    let Some((&start, rest)) = positions.split_first() else {
                        return;
                    };
                    if !stationary {
                        let mut path = gpui::PathBuilder::stroke(px(1.5));
                        path.move_to(at(start));
                        for &position in rest {
                            path.line_to(at(position));
                        }
                        if let Ok(path) = path.build() {
                            w.paint_path(path, rgb(ACCENT));
                        }
                        for &position in rest {
                            w.paint_quad(mark(position, 3., MUTED));
                        }
                    }
                    w.paint_quad(mark(start, 10., MUTED));
                    w.paint_quad(mark(start, 8., BG));
                    if let Some(&current) = positions.get(selected) {
                        w.paint_quad(mark(current, 6., NOTE_MARK));
                    }
                },
            )
            .flex_1()
            .w_full()
            .min_h_0(),
        )
}

fn project(samples: &[[f64; 2]], width: f32, height: f32) -> Vec<[f32; 2]> {
    let Some((&first, rest)) = samples.split_first() else {
        return Vec::new();
    };
    if width <= 16. || height <= 16. {
        return Vec::new();
    }
    let ([left, bottom], [right, top]) =
        rest.iter()
            .fold((first, first), |([left, bottom], [right, top]), &[x, z]| {
                ([left.min(x), bottom.min(z)], [right.max(x), top.max(z)])
            });
    let x = f64::from(width) / 2.;
    let y = f64::from(height) / 2.;
    let scale = match ((right - left) / (2. * x - 16.)).max((top - bottom) / (2. * y - 16.)) {
        0. => 0.,
        span => span.recip(),
    };
    let center_x = (left + right) / 2.;
    let center_z = (bottom + top) / 2.;
    samples
        .iter()
        .map(|&[dx, dz]| {
            [
                (x + (dx - center_x) * scale) as f32,
                (y - (dz - center_z) * scale) as f32,
            ]
        })
        .collect()
}

#[test]
fn projection_keeps_equal_axis_scale_and_centers_stationary_samples() {
    assert_eq!(
        project(&[[-1., 0.], [0., 1.], [1., 0.], [-1., 0.]], 120., 56.),
        [[20., 48.], [60., 8.], [100., 48.], [20., 48.]],
    );
    assert_eq!(project(&[[0., 0.]; 2], 120., 56.), [[60., 28.]; 2]);
    assert!(project(&[[0., 0.]], 8., 56.).is_empty());
}
