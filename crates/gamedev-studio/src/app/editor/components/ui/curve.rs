//! Read-only AnimationCurve preview. Plot native samples in time order and
//! keep stepped discontinuities open instead of drawing a diagonal ramp.
mod data;
use super::*;
pub(super) use data::read;
use data::Preview;
use gpui::{point, Bounds, PathBuilder, Pixels};

impl Preview {
    pub(super) fn paint(&self, row_index: usize, _editor: &Editor) -> Div {
        let Self::Graph(graph) = self else {
            let info = self.copy_text();
            return div().child(
                div()
                    .id(("curve-summary", row_index))
                    .min_w_0()
                    .truncate()
                    .tooltip(tip(info.clone()))
                    .child(info),
            );
        };
        let positions: Vec<_> = graph.samples.iter().map(|&p| graph.project(p)).collect();
        let keys: Vec<_> = graph.keys.iter().map(|k| graph.project(k.point)).collect();
        let gaps: Vec<_> = graph
            .samples
            .windows(2)
            .map(|pair| graph.crossed_step(pair[0][0], pair[1][0]))
            .collect();
        #[cfg(debug_assertions)]
        let fixture = (_editor.lab.is_some()
            && _editor.state["curveFixture"] == true
            && std::env::var("MAGS_CURVE_VIEW").as_deref() == Ok("1"))
        .then(|| _editor.lab_targets.clone());
        #[cfg(debug_assertions)]
        let painted = fixture.clone();
        let plot = canvas(
            |_, _, _| {},
            move |bounds: Bounds<Pixels>, _, window, _| {
                let width = f32::from(bounds.size.width);
                let height = f32::from(bounds.size.height);
                if width < 10. || height < 10. {
                    return;
                }
                let xy = |[x, y]: [f32; 2]| {
                    bounds.origin + point(px(3. + (width - 6.) * x), px(3. + (height - 6.) * y))
                };
                let mut grid = PathBuilder::stroke(px(1.));
                for frac in [0., 0.5, 1.] {
                    grid.move_to(xy([0., frac]));
                    grid.line_to(xy([1., frac]));
                    grid.move_to(xy([frac, 0.]));
                    grid.line_to(xy([frac, 1.]));
                }
                if let Ok(path) = grid.build() {
                    window.paint_path(path, rgb(0x303944));
                }
                if gaps.iter().any(|gap| !gap) {
                    let mut line = PathBuilder::stroke(px(1.55));
                    for (pair, gap) in positions.windows(2).zip(&gaps) {
                        if !gap {
                            line.move_to(xy(pair[0]));
                            line.line_to(xy(pair[1]));
                        }
                    }
                    if let Ok(path) = line.build() {
                        window.paint_path(path, rgb(0x6ab8ff));
                        #[cfg(debug_assertions)]
                        if let Some(hits) = &painted {
                            let tag = if row_index == 0
                                && positions.len() == 33
                                && keys.len() == 3
                                && gaps.iter().all(|gap| !gap)
                            {
                                "curve-chart"
                            } else {
                                "curve-unexpected"
                            };
                            hits.borrow_mut().insert(tag, bounds);
                        }
                    }
                }
                for &k in &keys {
                    let center = xy(k);
                    for (size, ink) in [(6., 0x17243a), (4., 0xffcf74)] {
                        let half = px(size * 0.5);
                        window.paint_quad(gpui::fill(
                            Bounds::new(center - point(half, half), gpui::size(px(size), px(size))),
                            rgb(ink),
                        ));
                    }
                }
            },
        )
        .absolute()
        .inset_0();
        let count = graph.samples.len();
        let mut hits = row()
            .relative()
            .w_full()
            .h(px(40.))
            .px(px(3.))
            .gap_0()
            .overflow_hidden()
            .bg(rgb(0x151a21))
            .rounded_sm()
            .child(plot);
        for i in 0..count {
            // Each hit region is centred on its actual sample. The two
            // endpoint regions each cover half an interval.
            let fraction = if count == 1 {
                1.
            } else if i == 0 || i + 1 == count {
                0.5 / (count - 1) as f32
            } else {
                1. / (count - 1) as f32
            };
            let tile = div()
                .id(("curve-sample", row_index * 33 + i))
                .flex_none()
                .w(gpui::relative(fraction))
                .h_full()
                .hover(|d| d.bg(gpui::rgba(0x92c8ff44)))
                .tooltip(tip(graph.sample_tip(i)));
            #[cfg(debug_assertions)]
            let tile = if let Some(targets) = &fixture {
                let marker = match (row_index, i, graph.samples[i]) {
                    (0, 0, [0., 1.]) => Some("curve-left"),
                    (0, 16, [1., 4.]) => Some("curve-middle"),
                    (0, 32, [2., 1.]) => Some("curve-right"),
                    (0, 1..=15 | 17..=31, _) => None,
                    _ => Some("curve-unexpected"),
                };
                let targets = targets.clone();
                let hovered = targets.clone();
                tile.on_mouse_move(move |ev, _, _| {
                    let mut hits = hovered.borrow_mut();
                    if let Some(bounds) = marker
                        .and_then(|tag| hits.get(tag).copied())
                        .filter(|bounds| bounds.center() == ev.position)
                    {
                        hits.insert("curve-hover", bounds);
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
            hits = hits.child(tile);
        }
        stack().w_full().gap_0().child(hits).child(
            div()
                .id(("curve-keys", row_index))
                .text_xs()
                .text_color(rgb(MUTED))
                .min_w_0()
                .truncate()
                .tooltip(tip(self.copy_text()))
                .child(graph.title()),
        )
    }
}
