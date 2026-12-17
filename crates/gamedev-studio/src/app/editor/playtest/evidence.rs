//! An event samples the latest received packets, never a future response to
//! the input. The journal owns small, read-only copies independent of the live
//! canvases. No file writes, bridge requests or pixel work on key-up.
use super::*;

#[cfg(debug_assertions)]
pub(super) mod reload;
#[cfg(debug_assertions)]
pub(in crate::app::editor) mod replay;
#[cfg(test)]
mod tests;

const W: u32 = 160;
const H: u32 = 90;
// Two pairs of 720p sources at most, including the worker (~14 MiB).
// 64 pairs of finished BGRA thumbnails total ~7 MiB, plus GPU atlas space.
const MAX_JOBS: usize = 2;
type Images = [Option<Arc<RenderImage>>; 2];

#[derive(Default)]
pub(super) struct Work {
    session: u64,
    boundary: ownership::Boundary,
    active: Option<Arc<()>>,
    // Only finished thumbnails can have atlas entries. The tick drains
    // these before dispatching any more resize work, even when hidden.
    retired: Vec<Arc<RenderImage>>,
}

#[derive(Default)]
pub(super) struct Frames {
    session: u64,
    generation: u64,
    observed: u64,
    slots: [Slot; 2], // final Game, Scene camera
}

#[derive(Default)]
struct Slot {
    stamp: Option<Stamp>,
    image: Image,
}

#[derive(Debug, PartialEq)]
struct Stamp {
    stream: u64,
    seq: u64,
    capture: u64,
    held: bool,
}

#[derive(Default)]
enum Image {
    #[default]
    NoFrame,
    Missing(&'static str),
    Queued(Arc<RenderImage>),
    Working,
    Ready(Arc<RenderImage>),
}

impl Slot {
    fn missing(reason: &'static str) -> Self {
        Self {
            stamp: None,
            image: Image::Missing(reason),
        }
    }

    fn at(p: &Picture, observed: u64, held: bool, room: bool) -> Self {
        if p.capture == 0 || p.capture > observed {
            return Self::missing("Invalid frame time");
        }
        Self {
            stamp: Some(Stamp {
                stream: p.stream,
                seq: p.seq,
                capture: p.capture,
                held,
            }),
            image: if room {
                Image::Queued(p.image.clone())
            } else {
                Image::Missing("Queue full")
            },
        }
    }
}

impl Frames {
    fn observe(e: &Editor, at: u64, room: bool) -> Self {
        let slot = |frame: &Picture, held: bool| {
            if !e.journal.frames.boundary.accepts(frame.capture) {
                Slot::missing("Earlier view")
            } else {
                Slot::at(frame, at, held, room)
            }
        };
        let game = if !e.connected {
            Slot::missing("Unity offline")
        } else if e.state["playing"] != true {
            Slot::missing("Outside Play")
        } else if e.link.as_ref().is_none_or(|l| l.game.is_closed()) {
            Slot::missing("No Game stream")
        } else if let Some(frame) = e.game_status(at).frame {
            slot(frame, e.state["paused"] == true)
        } else {
            Slot::missing("No final frame")
        };
        let scene = if !e.connected {
            Slot::missing("Unity offline")
        } else if e.showing_reference() {
            Slot::missing("Still selected")
        } else if e.link.as_ref().is_none_or(|l| l.frames.is_closed()) {
            Slot::missing("No camera stream")
        } else if let Some(frame) = e.picture.as_ref().filter(|p| {
            e.preview_gate.accepts(p.capture)
                && e.game.as_ref().is_none_or(|g| g.stream <= p.stream)
        }) {
            slot(frame, false)
        } else {
            Slot::missing("No camera frame")
        };
        Self {
            session: e.journal.frames.session,
            generation: e.journal.frames.boundary.generation,
            observed: at,
            slots: [game, scene],
        }
    }

    fn queued(&self) -> bool {
        self.slots
            .iter()
            .any(|slot| matches!(slot.image, Image::Queued(_)))
    }

    fn take(&mut self) -> Images {
        self.slots.each_mut().map(|slot| {
            if !matches!(slot.image, Image::Queued(_)) {
                return None;
            }
            match std::mem::replace(&mut slot.image, Image::Working) {
                Image::Queued(image) => Some(image),
                _ => None,
            }
        })
    }

    fn finish(&mut self, images: Images) {
        for (slot, image) in self.slots.iter_mut().zip(images) {
            if matches!(slot.image, Image::Working) {
                slot.image = image.map_or(Image::Missing("Invalid pixels"), Image::Ready);
            }
        }
    }
}

impl Work {
    pub(super) fn retire(&mut self, frames: Frames) {
        for slot in frames.slots {
            if let Image::Ready(image) = slot.image {
                self.retired.push(image);
            }
        }
    }

    fn release(&mut self, cx: &mut Context<StudioApp>) {
        for image in self.retired.drain(..) {
            cx.drop_image(image, None);
        }
    }
}

fn thumbnail(image: &RenderImage) -> Option<Arc<RenderImage>> {
    let size = image.size(0);
    let (w, h) = (usize::from(size.width), usize::from(size.height));
    if !matches!((w, h), (1280, 720) | (960, 540)) {
        return None;
    }
    let pixels = image.as_bytes(0)?;
    if pixels.len() != w * h * 4 {
        return None;
    }
    // GPUI already received top-down BGRA from convert(). Filter each
    // channel in place order without another image flip or RGBA swap.
    let source = image::ImageBuffer::<image::Rgba<u8>, _>::from_raw(w as u32, h as u32, pixels)?;
    let small = image::imageops::thumbnail(&source, W, H);
    Some(Arc::new(RenderImage::new(vec![image::Frame::new(small)])))
}

impl Editor {
    // Process every authoritative state transition. A scene can change and
    // return without any input or Play command in between.
    pub(in crate::app::editor) fn observe_play_origin(&mut self, at: u64) {
        self.check_play_origin();
        self.journal.frames.boundary.observe(
            self.state["activeScene"].as_str(),
            self.state["playing"].as_bool(),
            at,
        );
    }

    pub(in crate::app::editor) fn record_play(&mut self, event: Event) {
        self.check_play_origin();
        let room = self.journal.room();
        let frames = Frames::observe(self, now(), room);
        self.journal.push(event, frames);
        #[cfg(debug_assertions)]
        if self.lab.is_some() && self.journal.next == 4 && replay::enabled() {
            replay::source(&self.journal);
        }
    }
}

impl Journal {
    pub(in crate::app::editor) fn connected(&mut self, at: u64) {
        self.frames.session += 1;
        self.frames.boundary.reset(at);
    }

    fn room(&self) -> bool {
        self.entries.iter().filter(|row| row.3.queued()).count()
            + usize::from(self.frames.active.is_some())
            < MAX_JOBS
    }

    fn take_job(&mut self) -> Option<(u64, Arc<()>, Images)> {
        if self.frames.active.is_some() {
            return None;
        }
        let row = self.entries.iter_mut().rev().find(|r| r.3.queued())?;
        let ticket = Arc::new(());
        self.frames.active = Some(ticket.clone());
        Some((row.0, ticket, row.3.take()))
    }

    fn finish_job(&mut self, id: u64, ticket: &Arc<()>, images: Images) -> bool {
        if !self
            .frames
            .active
            .as_ref()
            .is_some_and(|active| Arc::ptr_eq(active, ticket))
        {
            return false; // a replacement project's journal may reuse event IDs
        }
        self.frames.active = None;
        let Some(row) = self.entries.iter_mut().find(|row| row.0 == id) else {
            return false; // new Play or eviction
        };
        row.3.finish(images);
        self.selected == Some(id)
    }

    pub(in crate::app::editor) fn frame_tick(&mut self, cx: &mut Context<StudioApp>) {
        self.frames.release(cx);
        let Some((id, ticket, sources)) = self.take_job() else {
            return;
        };
        cx.spawn(async move |app, cx| {
            let images = cx
                .background_executor()
                .spawn(async move { sources.map(|p| p.as_deref().and_then(thumbnail)) })
                .await;
            let _ = app.update(cx, |app, cx| {
                if app.editor.journal.finish_job(id, &ticket, images) {
                    cx.notify();
                }
            });
        })
        .detach();
    }

    pub(in crate::app::editor) fn drop_frames(&mut self, cx: &mut Context<StudioApp>) {
        for (_, _, _, old) in self.entries.drain(..) {
            self.frames.retire(old);
        }
        self.frames.active = None;
        self.frames.release(cx);
    }
}

impl Frames {
    pub(super) fn label(&self, e: &Editor) -> &'static str {
        if self.session != e.journal.frames.session {
            "Recorded · prior connection"
        } else if !e.connected {
            "Recorded · Unity offline"
        } else if self.generation != e.journal.frames.boundary.generation {
            "Recorded · earlier view"
        } else if self.slots[0].stamp.is_some() && e.link.as_ref().is_none_or(|l| l.game.is_closed()) {
            "Recorded · Game lost"
        } else if self.slots[1].stamp.is_some() && e.link.as_ref().is_none_or(|l| l.frames.is_closed()) {
            "Recorded · camera lost"
        } else {
            "Recorded"
        }
    }

    pub(super) fn panel(
        &self,
        history: &HistoryToken,
        id: u64,
        enlarged: Option<usize>,
        cx: &mut Context<StudioApp>,
    ) -> gpui::Div {
        let mut cards = row()
            .flex_1()
            .min_h_0()
            .items_stretch()
            .max_w(px(360.))
            .p_1();
        for (side, slot) in self.slots.iter().enumerate() {
            if enlarged.is_some_and(|chosen| chosen != side) {
                continue;
            }
            let source = if side == 0 {
                "Final Game"
            } else {
                "Scene camera"
            };
            let mut title = source.to_owned();
            let mut tip = format!("Recorded event #{id} · {source} · connection {} · in memory", self.session);
            let mut subtitle = "Unavailable".to_owned();
            if let Some(stamp) = &slot.stamp {
                let age = self.observed - stamp.capture;
                let qualifier = if stamp.held {
                    " · held"
                } else if age >= 1000 {
                    " · stale"
                } else {
                    ""
                };
                title = format!("{source} #{}", stamp.seq);
                subtitle = format!("{age} ms before{qualifier}");
                tip.push_str(&format!(
                    " · stream {} · frame #{} · captured {} ms UTC · {age} ms before event",
                    stamp.stream, stamp.seq, stamp.capture
                ));
            }
            let mut body = div()
                .flex_1()
                .min_h_0()
                .w_full()
                .bg(rgb(0x13161b))
                .flex()
                .items_center()
                .justify_center()
                .overflow_hidden();
            body = match &slot.image {
                Image::Ready(image) => body.child(
                    img(image.clone())
                        .size_full()
                        .object_fit(gpui::ObjectFit::Contain),
                ),
                Image::Working | Image::Queued(_) => body.child(label("Preparing…")),
                Image::Missing(why) => body.child(label(*why).truncate()),
                Image::NoFrame => body.child(label("No frame")),
            };
            #[cfg(debug_assertions)]
            let body = if matches!(slot.image, Image::Ready(_)) || reload::enabled() {
                replay::measure(body, id, side, enlarged, cx)
            } else {
                body
            };
            tip.push_str(if enlarged.is_some() {
                " · Click for both"
            } else {
                " · Click to enlarge"
            });
            let history = history.clone();
            let observed = self.observed;
            cards = cards.child(
                col()
                    .id(("event-frame", side))
                    .flex_1()
                    .cursor_pointer()
                    .text_xs()
                    .hover(|d| d.bg(rgb(0x374154)))
                    .tooltip(crate::app::perf::tip(tip))
                    .child(div().flex_none().truncate().child(title))
                    .child(body)
                    .child(label(subtitle).flex_none().truncate())
                    .on_click(cx.listener(move |app, _, w, cx| {
                        let journal = &app.editor.journal;
                        if journal.selected != Some(id)
                            || journal.enlarged != enlarged
                            || !journal
                                .entries
                                .iter()
                                .any(|r| r.0 == id && r.3.observed == observed)
                        {
                            return;
                        }
                        if !app.inspect_play_event(&history, id, false, w, cx) {
                            return;
                        }
                        let journal = &mut app.editor.journal;
                        if journal.selected == Some(id) {
                            journal.enlarged = (enlarged != Some(side)).then_some(side);
                        }
                    })),
            );
        }
        cards
    }
}
