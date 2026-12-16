//! Keep the orbit view and the UV inspection on the same exact take.
use super::*;
use studio_mesh::topology::{self, Statistics};

pub(super) struct Geometry {
    pub maps: Vec<Channel>,
    skipped: bool,
}
pub(super) struct Channel {
    pub number: u32,
    pub stats: Statistics,
    atlas: Option<Arc<RenderImage>>,
    issues: Option<Arc<RenderImage>>,
}
impl Geometry {
    pub fn new(review: topology::UvReview) -> Self {
        Self {
            maps: review
                .maps
                .into_iter()
                .map(|(number, r)| Channel {
                    number,
                    stats: r.stats,
                    atlas: r.atlas.map(recipe::image),
                    issues: r.issues.map(recipe::image),
                })
                .collect(),
            skipped: review.skipped,
        }
    }
    pub fn channel(&self, number: u32) -> &Channel {
        self.maps
            .iter()
            .find(|c| c.number == number)
            .unwrap_or(&self.maps[0])
    }
    pub fn release(&self, cx: &mut Context<StudioApp>) {
        for map in &self.maps {
            for image in map.atlas.iter().chain(&map.issues) {
                cx.drop_image(image.clone(), None);
            }
        }
    }
}
impl Channel {
    pub fn has_issues(&self) -> bool {
        self.issues.is_some()
    }
}

#[derive(Default)]
pub(super) struct View {
    pub open: bool,
    pub flags: bool,
    pub large: bool,
    pub channel: u32,
}

impl StudioApp {
    pub(super) fn geometry_view(&self, maps: &Geometry, cx: &mut Context<Self>) -> Div {
        let view = &self.editor.variants.geometry;
        let g = maps.channel(view.channel);
        let flags = view.flags && g.has_issues();
        let r = &g.stats;
        let mut controls = row().flex_wrap();
        for channel in &maps.maps {
            let num = channel.number;
            let (id, title) = [
                ("uv-0", "UV 0"),
                ("uv-1", "UV 1"),
                ("uv-2", "UV 2"),
                ("uv-3", "UV 3"),
            ][num as usize];
            if num == g.number {
                controls = controls.child(chip(title, ACCENT));
            } else {
                controls = controls.child(measure(self, id, button(id, title, MUTED)).on_click(
                    cx.listener(move |s, _, _, cx| {
                        let view = &mut s.editor.variants.geometry;
                        view.channel = num;
                        view.flags = false;
                        cx.notify();
                    }),
                ));
            }
        }
        controls = controls
            .child(label(format!("{} / {} faces mapped", r.mapped, r.faces)).text_xs())
            .child(div().flex_1());
        if g.has_issues() {
            controls = controls.child(
                measure(
                    self,
                    "uv-flags",
                    button(
                        "uv-flags",
                        if flags { "Show all" } else { "Only flagged" },
                        ACCENT,
                    ),
                )
                .on_click(cx.listener(|s, _, _, cx| {
                    let v = &mut s.editor.variants.geometry;
                    v.flags = !v.flags;
                    cx.notify()
                })),
            );
        }
        if g.atlas.is_some() {
            controls = controls.child(
                measure(
                    self,
                    "uv-size",
                    button(
                        "uv-size",
                        if view.large { "Compact" } else { "Enlarge" },
                        MUTED,
                    ),
                )
                .on_click(cx.listener(|s, _, _, cx| {
                    let v = &mut s.editor.variants.geometry;
                    v.large = !v.large;
                    cx.notify()
                })),
            );
        }
        let mut body = row().flex_wrap().items_start().gap_2();
        let map = if flags {
            g.issues.as_ref()
        } else {
            g.atlas.as_ref()
        };
        if let Some(map) = map {
            body = body.child(
                div()
                    .when(view.large, |d| d.w_full())
                    .when(!view.large, |d| d.w(px(184.)))
                    .h(px(if view.large { 366. } else { 184. }))
                    .max_w_full()
                    .overflow_hidden()
                    .rounded_md()
                    .child(
                        img(map.clone())
                            .size_full()
                            .object_fit(gpui::ObjectFit::Contain),
                    ),
            );
        }
        let mut stats = div().flex().flex_col().min_w(px(194.)).flex_1().gap_1();
        if maps.skipped {
            stats = stats.child(
                label("Some UV data exceeds the preview limits · sets 0–3")
                    .text_xs()
                    .text_color(rgb(WARN)),
            );
        }
        if r.partial {
            stats = stats.child(
                label("Partial mesh check · inspection limit or incomplete faces")
                    .text_xs()
                    .text_color(rgb(WARN)),
            )
        }
        if map.is_none() {
            stats = stats.child(
                label(if r.faces == 0 {
                    "UV preview unavailable".to_owned()
                } else {
                    format!("No complete UV {} faces", g.number)
                })
                .text_xs()
                .text_color(rgb(WARN)),
            )
        }
        if r.invalid_geometry > 0 {
            stats = stats.child(inspect::check(
                "Invalid faces",
                r.invalid_geometry.to_string(),
                true,
            ))
        }
        for (label, count, warn) in [
            ("Collapsed faces", r.flat_faces, true),
            ("Unusable preview normals", r.missing_normals, true),
            ("Open index edges", r.boundary_edges, false),
            ("Edges on 3+ faces", r.shared_by_many, true),
        ] {
            stats = stats.child(inspect::check(label, count.to_string(), warn && count > 0))
        }
        if map.is_some() {
            for (text, count, color) in [
                ("Outside 0–1", r.tiled, 0xfeb157),
                ("Collapsed UVs", r.collapsed, 0xff6c86),
            ] {
                stats = stats.child(
                    row()
                        .child(div().size(px(8.)).rounded_full().bg(rgb(color)))
                        .child(label(text).text_xs())
                        .child(div().flex_1())
                        .child(div().text_xs().child(count.to_string())),
                );
            }
        }
        stats = stats.child(label("Split vertices count as separate edges.").text_xs());
        if r.tiled > 0 {
            stats = stats.child(label("Tiling can be intentional.").text_xs())
        }
        div()
            .flex()
            .flex_col()
            .flex_none()
            .gap_2()
            .p_2()
            .bg(rgb(0x171d29))
            .rounded_md()
            .child(controls)
            .child(body.child(stats))
    }
}
