//! Read-only AnimationCurve preview. Plot native samples in time order and
//! keep stepped discontinuities open instead of drawing a diagonal ramp.
mod data;
use super::*;
pub(super) use data::read;
use data::Preview;
use gpui::{point, Bounds, PathBuilder, Pixels};

impl Preview {
    pub(super) fn paint(&self, row_index: usize) -> Div {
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
            hits = hits.child(
                div()
                    .id(("curve-sample", row_index * 33 + i))
                    .flex_none()
                    .w(gpui::relative(fraction))
                    .h_full()
                    .hover(|d| d.bg(gpui::rgba(0x92c8ff44)))
                    .tooltip(tip(graph.sample_tip(i))),
            );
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
