//! Only display a pending submission and its hash-checked destination. All
//! comparisons run on the existing decode worker. No importer assumptions.
use super::*;
mod measure;
#[cfg(debug_assertions)]
pub(super) mod input;
use measure::{Changes, Size};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Snapshot {
    size: Size,
    alpha: Option<bool>,
}
impl Snapshot {
    fn from(p: &Photo) -> Self {
        let decoded = p.image.size(0);
        let full = (p.width as usize, p.height as usize)
            == (usize::from(decoded.width), usize::from(decoded.height));
        Self {
            size: Size(p.width, p.height),
            alpha: full.then_some(p.alpha),
        }
    }

    fn label(self) -> String {
        let alpha = match self.alpha {
            Some(true) => "alpha",
            Some(false) => "opaque",
            None => "scaled",
        };
        format!("{} × {} · {alpha}", self.size.0, self.size.1)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Prior {
    New,
    Unavailable,
    Loaded(Snapshot),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Report {
    prior: Prior,
    next: Snapshot,
    changes: Option<Changes>,
}

fn bytes(n: u128) -> String {
    if n < 1024 {
        return format!("{n} B");
    }
    if n < 1048576 {
        return format!("{:.1} KiB", n as f64 / 1024.);
    }
    format!("{:.2} MiB", n as f64 / 1048576.)
}

impl Report {
    pub(super) fn read(
        new: &Loaded,
        exists: bool,
        current: Option<&Photo>,
        active: &impl Fn() -> bool,
    ) -> Option<Self> {
        let proposed = new.photo.as_ref()?;
        if !matches!(proposed.source, PixelSource::Image) || !new.sequence.is_empty() {
            return None;
        }
        let next = Snapshot::from(proposed);
        let prior = match current {
            Some(p) if matches!(p.source, PixelSource::Image) => Prior::Loaded(Snapshot::from(p)),
            _ if !exists => Prior::New,
            _ => Prior::Unavailable,
        };
        let changes = current.and_then(|old| {
            let Prior::Loaded(before) = prior else {
                return None;
            };
            if before.size != next.size || before.alpha.is_none() || next.alpha.is_none() {
                return None;
            }
            measure::measure(
                next.size,
                old.image.as_bytes(0)?,
                proposed.image.as_bytes(0)?,
                active,
            )
        });
        Some(Self {
            prior,
            next,
            changes,
        })
    }

    fn cost(self, mips: bool) -> String {
        let after = self.next.size.bytes(mips);
        let old = match self.prior {
            Prior::New => 0,
            Prior::Unavailable => return format!("{} · prior unknown", bytes(after)),
            Prior::Loaded(p) => p.size.bytes(mips),
        };
        let sign = match after.cmp(&old) {
            std::cmp::Ordering::Equal => return format!("{} · unchanged", bytes(after)),
            std::cmp::Ordering::Greater => "+",
            std::cmp::Ordering::Less => "−",
        };
        format!("{} · {sign}{}", bytes(after), bytes(after.abs_diff(old)))
    }

    fn description(self) -> String {
        if let Some(c) = self.changes {
            return if c.pixels == 0 {
                "No visible RGBA8 change".to_owned()
            } else {
                format!("{} changed pixels · {} alpha", c.pixels, c.opacity)
            };
        }
        match self.prior {
            Prior::New => "New destination".into(),
            Prior::Unavailable => "Current image unavailable".into(),
            Prior::Loaded(p) if p.size != self.next.size => {
                "Different dimensions · no pixel count".into()
            }
            Prior::Loaded(_) => "Scaled preview · no pixel count".into(),
        }
    }

    fn focus(
        self,
        b: &mut Browser,
        ids: (gpui::ImageId, Option<gpui::ImageId>),
        area: (f32, f32),
    ) -> bool {
        if b.loading
            || b.drag.is_some()
            || b.pick_sources() != Some(ids)
            || ids.1.is_none()
            || b.loaded
                .as_ref()
                .and_then(|l| l.comparison.as_ref()?.texture)
                != Some(self)
        {
            return false;
        }
        let Some(rect) = self.changes.and_then(|d| d.bounds) else {
            return false;
        };
        let Some((zoom, pan)) = measure::frame(self.next.size, rect, area, texels::MAX_ZOOM) else {
            return false;
        };
        b.select_repeat(repeat::Repeat::Single);
        b.reset();
        b.zoom = zoom;
        b.offset = pan;
        b.crisp = true;
        true
    }

    pub(super) fn panel(self, b: &Browser, area: (f32, f32), cx: &mut Context<StudioApp>) -> Div {
        let mut body = col()
            .flex_none()
            .gap_1()
            .p_2()
            .bg(rgb(0x1c2936))
            .rounded_md()
            .child(
                row()
                    .child(
                        div()
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .child("Texture estimate"),
                    )
                    .child(div().flex_1())
                    .child(label("RGBA8")),
            );
        if let Prior::Loaded(before) = self.prior {
            body = body.child(label(format!("Current  {}", before.label())));
        }
        body = body.child(format!("Proposed  {}", self.next.label()));
        for (title, mips) in [("Base", false), ("Full mips", true)] {
            body = body.child(
                row()
                    .child(label(title))
                    .child(div().flex_1())
                    .child(self.cost(mips)),
            );
        }
        body = body
            .child(label("Uncompressed · before Unity import"))
            .child(self.description());
        if let Some(ids) = b
            .pick_sources()
            .filter(|_| self.changes.is_some_and(|v| v.pixels > 0))
        {
            let frame=tool("texture-frame", "Frame changed area",false)
                .tooltip(crate::app::perf::tip("Center the wipe on changed RGBA8 pixels. Excludes RGB hidden by zero alpha on both sides.".to_owned()))
                .on_click(cx.listener(move |s,_,w,cx|{
                    if w.is_window_active() && cx.active_window()==Some(w.window_handle()) && w.pending_input().is_none()
                        && s.tab==Tab::Review && s.editor_unobstructed() && self.focus(&mut s.editor.outputs,ids,area) {
                        cx.notify();
                    }
                }));
            body = body.child(repeat::measure("texture-frame", frame, cx));
        }
        body
    }
}
