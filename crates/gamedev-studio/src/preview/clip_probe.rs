//! Debug-only measurements of the rendered mesh and the real playback controls.
//! No clocks or animation state are supplied by this probe.
use super::*;
use std::{cell::RefCell, collections::BTreeMap, rc::Rc};

type Rects = Rc<RefCell<BTreeMap<&'static str, [f32; 4]>>>;
type Button = gpui::Stateful<gpui::Div>;

#[derive(Default)]
pub(super) struct Probe {
    hits: Rects,
    pub(super) stale_clip: usize,
    pub(super) stale_source: usize,
}

fn enabled() -> bool {
    std::env::var("MAGS_CHECK_INPUT").as_deref() == Ok("outputs")
        && std::env::var("MAGS_CHECK_CLIP_GRID").as_deref() == Ok("1")
}

fn record(hits: &Rects, tag: &'static str, b: Bounds<Pixels>, window: &Window) {
    let mask = window.content_mask().bounds;
    if b.size.width >= px(9.)
        && b.size.height >= px(9.)
        && mask.contains(&b.origin)
        && mask.contains(&(b.bottom_right() - point(px(0.1), px(0.1))))
    {
        hits.borrow_mut().insert(
            tag,
            [
                b.origin.x.into(),
                b.origin.y.into(),
                b.size.width.into(),
                b.size.height.into(),
            ],
        );
    }
}

impl Probe {
    pub(super) fn targets(
        &self,
        clips: Vec<Button>,
        controls: Vec<Button>,
    ) -> (Vec<Button>, Vec<Button>) {
        if !enabled() || clips.len() != 2 || controls.len() != 8 {
            return (clips, controls);
        }
        self.hits.borrow_mut().clear();
        let bind = |buttons: Vec<Button>, names: &[&'static str]| {
            buttons
                .into_iter()
                .zip(names)
                .map(|(button, &name)| {
                    let hits = self.hits.clone();
                    button.relative().child(
                        canvas(
                            |_, _, _| {},
                            move |b, _, window, _| {
                                record(&hits, name, b, window);
                            },
                        )
                        .absolute()
                        .inset_0()
                        .size_full(),
                    )
                })
                .collect()
        };
        (
            bind(clips, &["lift", "settle"]),
            bind(
                controls,
                &[
                    "play", "prev", "next", "home", "quarter", "mid", "late", "end",
                ],
            ),
        )
    }
}

impl AssetPreview {
    pub(super) fn scrub_hit(&self, b: Bounds<Pixels>, window: &Window) {
        if enabled() {
            if let Content::Mesh(m) = &self.content {
                record(&m.probe.hits, "scrub", b, window);
            }
        }
    }

    pub(crate) fn clip_clock(&self) -> Option<Value> {
        let Content::Mesh(m) = &self.content else {
            return None;
        };
        if !enabled()
            || m.uv.showing_map()
            || m.params.root_motion
            || m.scene.nodes.len() != 2
            || m.scene.nodes[1].name != "Carriage"
            || m.scene.clips.len() != 2
        {
            return None;
        }
        Some(serde_json::json!({
            "generation": self.generation, "index": m.params.clip?, "time": m.params.time_s,
            "playing":m.playing, "ticking":m.last_tick.is_some(),
            "clipGuard":m.probe.stale_clip, "sourceGuard":m.probe.stale_source
        }))
    }

    pub(crate) fn clip_observation(&self) -> Option<Value> {
        let clock = self.clip_clock()?;
        let Content::Mesh(m) = &self.content else {
            return None;
        };
        if m.dirty || m.drag_from.is_some() || m.probe.hits.borrow().len() != 11 {
            return None;
        }
        let bytes = m.image.as_ref()?.as_bytes(0)?;
        let clip = m.scene.clips.get(m.params.clip?)?;
        let grid = clip_grid::Grid::new(clip.duration_s, clip.fps)?;
        let pose = studio_mesh::sample_pose(
            &m.scene,
            m.params.clip,
            m.params.time_s,
            m.params.root_motion,
        );
        Some(serde_json::json!({
            "clock":clock,"world":pose.node_position(1).to_array(),"duration":clip.duration_s,
            "fps":clip.fps,"name":clip.name,"label":grid.label(m.params.time_s),
            "pixels":studio_core::golden::sha256_hex(bytes),"hits":&*m.probe.hits.borrow(),
            "size":[m.params.width,m.params.height]
        }))
    }
}
