//! Inspect the frame rectangles in the exact recorded atlas and Review revision.
use super::*;
use gpui::Point;
use studio_core::anim2d::SheetAnimation;
use studio_core::tool_preview::AtlasLayout;
use studio_media::sprite_ops::Rect;

#[derive(Default)]
pub(super) struct State {
    layout: Option<Arc<AtlasLayout>>,
    unavailable: bool,
    selected: usize,
    playback: Option<ClipPlayback>,
    pub(super) press: Option<Point<Pixels>>,
}

struct ClipPlayback {
    clip: usize,
    anchor_tick: f64,
    started: Option<Instant>,
    finished: bool,
}

impl ClipPlayback {
    fn sample(&mut self, clip: &SheetAnimation, now: Instant) -> f64 {
        let elapsed = self.started.map_or(0.0, |start| {
            now.saturating_duration_since(start).as_secs_f64()
        });
        let tick = self.anchor_tick + elapsed * f64::from(clip.fps);
        let end = clip.frames.len() as f64;
        if clip.looping {
            tick % end
        } else if tick >= end {
            self.finished = true;
            self.started = None;
            self.anchor_tick = end - 1.0;
            self.anchor_tick
        } else {
            tick
        }
    }

    fn toggle(&mut self, clip: &SheetAnimation, now: Instant) {
        if self.started.is_some() {
            self.anchor_tick = self.sample(clip, now);
            self.started = None;
        } else {
            if self.finished {
                self.anchor_tick = 0.0;
                self.finished = false;
            }
            self.started = Some(now);
        }
    }
}

impl State {
    pub(super) fn has_animation(&self) -> bool {
        self.layout.as_ref().is_some_and(|layout| layout.animation_sheet.is_some())
    }

    pub(super) fn new(layout: Option<AtlasLayout>) -> Self {
        Self {
            unavailable: layout.is_none(),
            layout: layout.map(Arc::new),
            ..Self::default()
        }
    }

    fn select(&mut self, index: usize) {
        self.selected = index;
        self.playback = None;
    }

    fn clip(&self, layout: &AtlasLayout) -> Option<(usize, usize)> {
        let sheet = layout.animation_sheet.as_ref()?;
        let frame = &layout.frames[self.selected];
        let first_tick =
            |clip: &SheetAnimation| clip.frames.iter().position(|name| name == &frame.filename);
        if let Some(playback) = &self.playback {
            return first_tick(&sheet.animations[playback.clip]).map(|tick| (playback.clip, tick));
        }
        sheet
            .animations
            .iter()
            .enumerate()
            .find_map(|(index, clip)| first_tick(clip).map(|tick| (index, tick)))
    }

    pub(super) fn command(&mut self, command: Command, now: Instant) -> bool {
        let Some(layout) = self.layout.as_ref() else {
            return false;
        };
        let Some(sheet) = layout.animation_sheet.as_ref() else {
            return false;
        };
        match command {
            Command::PreviewPlayback => {
                let Some((index, start)) = self.clip(layout) else {
                    return false;
                };
                let playback = self.playback.get_or_insert(ClipPlayback {
                    clip: index,
                    anchor_tick: start as f64,
                    started: None,
                    finished: false,
                });
                playback.toggle(&sheet.animations[index], now);
                self.apply_pose(now);
                true
            }
            Command::Branch(next) => {
                let index = if next {
                    (self.selected + 1 < layout.frames.len()).then_some(self.selected + 1)
                } else {
                    self.selected.checked_sub(1)
                };
                if let Some(index) = index {
                    self.select(index);
                }
                true
            }
            _ => false,
        }
    }

    pub(super) fn advance(&mut self, now: Instant) -> bool {
        self.playback
            .as_ref()
            .is_some_and(|playback| playback.started.is_some())
            && self.apply_pose(now)
    }

    fn apply_pose(&mut self, now: Instant) -> bool {
        let Some((layout, sheet, playback)) = self.layout.as_ref().and_then(|layout| {
            Some((
                layout,
                layout.animation_sheet.as_ref()?,
                self.playback.as_mut()?,
            ))
        }) else {
            return false;
        };
        let clip = &sheet.animations[playback.clip];
        let was_playing = playback.started.is_some();
        let tick = playback.sample(clip, now) as usize;
        let name = &clip.frames[tick];
        let mut changed = was_playing && playback.started.is_none();
        if layout.frames[self.selected].filename != *name {
            if let Some(index) = layout
                .frames
                .iter()
                .position(|frame| frame.filename == *name)
            {
                self.selected = index;
                changed = true;
            }
        }
        changed
    }

    pub(super) fn inspector(
        &self,
        scope: &Option<OutputScope>,
        photo: Option<&Photo>,
        cx: &mut Context<StudioApp>,
    ) -> Option<Div> {
        if self.unavailable {
            return Some(
                col()
                    .gap_1()
                    .child(section("ATLAS FRAMES"))
                    .child(label("Verified rectangle manifest unavailable.")),
            );
        }
        let layout = self.layout.as_ref()?;
        let frame = &layout.frames[self.selected];
        let count = layout.frames.len();
        let rect = &frame.unity_rect;
        let heading = if layout.animation_sheet.is_some() {
            "ANIMATION FRAMES"
        } else {
            "ATLAS FRAMES"
        };
        let mut panel = col()
            .gap_2()
            .child(section(heading))
            .child(label(format!(
                "{} × {} px · {} sprites",
                layout.meta.size.w, layout.meta.size.h, count
            )))
            .child(div().truncate().child(frame.filename.clone()))
            .child(label(format!(
                "Unity (bottom-left) · x {} · y {} · {} × {} px",
                rect.x, rect.y, rect.w, rect.h
            )));
        if let Some(sheet) = &layout.animation_sheet {
            let [x, y] = sheet.frames[self.selected].pivot;
            panel = panel.child(label(format!("Pivot · x {x:.3} · y {y:.3}")));
            if let Some((index, start)) = self.clip(layout) {
                let clip = &sheet.animations[index];
                let playing = self
                    .playback
                    .as_ref()
                    .is_some_and(|clip| clip.started.is_some());
                let finished = self.playback.as_ref().is_some_and(|clip| clip.finished);
                let text = if playing {
                    "Pause clip"
                } else if finished {
                    "Replay clip"
                } else {
                    "Play clip"
                };
                let shown = Arc::downgrade(layout);
                let toggle = tool("atlas-play-clip", text, playing).on_click(OutputScope::click(
                    scope,
                    cx,
                    move |app, window, cx| {
                        let b = &mut app.editor.outputs;
                        if b.atlas
                            .layout
                            .as_ref()
                            .is_some_and(|layout| shown.ptr_eq(&Arc::downgrade(layout)))
                        {
                            window.focus(&app.focus, cx);
                            app.editor.outputs.playback(Command::PreviewPlayback);
                            cx.notify();
                        }
                    },
                ));
                let transport = row().gap_2().items_center().child(toggle);
                if let Some(photo) =
                    photo.filter(|p| (p.width, p.height) == (sheet.width, sheet.height))
                {
                    panel = panel.child(transport.child(sprite_pose(photo, &frame.frame)));
                } else {
                    panel = panel.child(transport);
                }
                let ticks = clip
                    .frames
                    .iter()
                    .filter(|name| *name == &frame.filename)
                    .count();
                let looping = if clip.looping { "Loop" } else { "Once" };
                panel = panel
                    .child(label(format!(
                        "{} · {} fps · {looping}",
                        clip.name, clip.fps
                    )))
                    .child(label(format!(
                        "First at {:.3} s · {ticks} {} · Clip {:.3} s",
                        start as f64 / f64::from(clip.fps),
                        if ticks == 1 { "tick" } else { "ticks" },
                        clip.frames.len() as f64 / f64::from(clip.fps),
                    )));
            }
        }
        if count > 1 {
            let mut nav = row().gap_1();
            for (id, title, index) in [
                ("atlas-previous", "Previous", self.selected.checked_sub(1)),
                (
                    "atlas-next",
                    "Next",
                    (self.selected + 1 < count).then_some(self.selected + 1),
                ),
            ] {
                if let Some(index) = index {
                    let shown = Arc::downgrade(layout);
                    nav = nav.child(tool(id, title, false).on_click(OutputScope::click(
                        scope,
                        cx,
                        move |app, _, cx| {
                            let state = &mut app.editor.outputs.atlas;
                            if state
                                .layout
                                .as_ref()
                                .is_some_and(|current| shown.ptr_eq(&Arc::downgrade(current)))
                            {
                                state.select(index);
                                cx.notify();
                            }
                        },
                    )));
                }
            }
            panel = panel
                .child(label(format!("Frame {} of {count}", self.selected + 1)))
                .child(nav)
                .child(label("Click a rectangle to inspect that sprite."));
        }
        Some(panel)
    }
}

fn sprite_pose(photo: &Photo, rect: &Rect) -> Div {
    let image = photo.image.clone();
    let (width, height) = (photo.width as f32, photo.height as f32);
    let (x, y, w, h) = (rect.x as f32, rect.y as f32, rect.w as f32, rect.h as f32);
    div().size(px(64.)).flex_none().bg(rgb(0x171a21)).child(
        canvas(
            |_, _, _| {},
            move |bounds: Bounds<Pixels>, _, window, _| {
                let scale = (56.0 / w).min(56.0 / h);
                let crop = Bounds::new(
                    bounds.origin
                        + point(px((64.0 - w * scale) / 2.0), px((64.0 - h * scale) / 2.0)),
                    gpui::size(px(w * scale), px(h * scale)),
                );
                let image_bounds = Bounds::new(
                    crop.origin - point(px(x * scale), px(y * scale)),
                    gpui::size(px(width * scale), px(height * scale)),
                );
                let _ = window.paint_image(
                    crop,
                    image_bounds,
                    Default::default(),
                    image.clone(),
                    0,
                    false,
                );
            },
        )
        .size_full(),
    )
}

pub(super) struct Region {
    layout: Arc<AtlasLayout>,
    grid: repeat::Grid,
    area: (f32, f32),
    proposed_left: f32,
}

impl Region {
    pub(super) fn for_photo(
        browser: &Browser,
        photo: &Photo,
        area: (f32, f32),
        repeat: repeat::Repeat,
        compare: bool,
    ) -> Option<Self> {
        let layout = browser.atlas.layout.as_ref()?;
        let proposed_left = if compare { browser.split * area.0 } else { 0. };
        if browser.media_current
            || proposed_left >= area.0
            || (photo.width, photo.height) != (layout.meta.size.w, layout.meta.size.h)
        {
            return None;
        }
        let grid = repeat::Grid::new(photo, area, browser.zoom, browser.offset, repeat)?;
        Some(Self {
            layout: layout.clone(),
            grid,
            area,
            proposed_left,
        })
    }

    pub(super) fn select(&self, state: &mut State, point: (f32, f32)) {
        if point.0 < self.proposed_left
            || !state
                .layout
                .as_ref()
                .is_some_and(|current| Arc::ptr_eq(current, &self.layout))
        {
            return;
        }
        let (xs, ys) = self.grid.edges();
        let coordinate = |value: f32, edges: &[f32], size: u32| {
            edges.windows(2).find_map(|pair| {
                let (a, b) = (pair[0], pair[1]);
                (a..b)
                    .contains(&value)
                    .then(|| ((value - a) * size as f32 / (b - a)) as u32)
            })
        };
        let (Some(x), Some(y)) = (
            coordinate(point.0, xs, self.layout.meta.size.w),
            coordinate(point.1, ys, self.layout.meta.size.h),
        ) else {
            return;
        };
        if let Some(index) = self.layout.frames.iter().position(|frame| {
            let Rect {
                x: left,
                y: top,
                w,
                h,
            } = frame.frame;
            (left..left + w).contains(&x) && (top..top + h).contains(&y)
        }) {
            state.select(index);
        }
    }

    pub(super) fn overlay(&self, state: &State) -> Div {
        let (xs, ys) = self.grid.edges();
        let mut outlines = Vec::new();
        let (w, h) = (
            self.layout.meta.size.w as f32,
            self.layout.meta.size.h as f32,
        );
        for x in xs.windows(2) {
            for y in ys.windows(2) {
                if x[1] <= self.proposed_left
                    || x[0] >= self.area.0
                    || y[1] <= 0.
                    || y[0] >= self.area.1
                {
                    continue;
                }
                let sx = (x[1] - x[0]) / w;
                let sy = (y[1] - y[0]) / h;
                for (index, frame) in self.layout.frames.iter().enumerate() {
                    let r = &frame.frame;
                    let selected = index == state.selected;
                    outlines.push((
                        x[0] + r.x as f32 * sx,
                        y[0] + r.y as f32 * sy,
                        r.w as f32 * sx,
                        r.h as f32 * sy,
                        selected,
                        self.layout
                            .animation_sheet
                            .as_ref()
                            .filter(|_| selected)
                            .map(|sheet| sheet.frames[index].pivot),
                    ));
                }
            }
        }
        div().absolute().top_0().left_0().size_full().child(
            canvas(
                |_, _, _| {},
                move |bounds: Bounds<Pixels>, _, window, _| {
                    for &(x, y, w, h, selected, pivot) in &outlines {
                        let color = rgb(if selected { 0xffdf85 } else { 0x68b6ff });
                        let border = if selected { 2_f32 } else { 1_f32 }.min(w).min(h);
                        for (x, y, w, h) in [
                            (x, y, w, border),
                            (x, y + h - border, w, border),
                            (x, y, border, h),
                            (x + w - border, y, border, h),
                        ] {
                            window.paint_quad(gpui::fill(
                                Bounds::new(
                                    bounds.origin + point(px(x), px(y)),
                                    gpui::size(px(w), px(h)),
                                ),
                                color,
                            ));
                        }
                        if let Some([pivot_x, pivot_y]) = pivot {
                            let x = x + pivot_x * w;
                            let y = y + (1.0 - pivot_y) * h;
                            for (x, y, w, h) in
                                [(x - 5., y - 0.5, 10., 1.), (x - 0.5, y - 5., 1., 10.)]
                            {
                                window.paint_quad(gpui::fill(
                                    Bounds::new(
                                        bounds.origin + point(px(x), px(y)),
                                        gpui::size(px(w), px(h)),
                                    ),
                                    color,
                                ));
                            }
                        }
                    }
                },
            )
            .absolute()
            .top_0()
            .left_0()
            .size_full(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn clip(looping: bool) -> SheetAnimation {
        SheetAnimation {
            name: "idle".into(),
            fps: 12.0,
            looping,
            frames: ["idle_01", "idle_01", "idle_01", "idle_02"]
                .into_iter()
                .map(str::to_owned)
                .collect(),
        }
    }

    fn playback(start: Instant) -> ClipPlayback {
        ClipPlayback {
            clip: 0,
            anchor_tick: 0.0,
            started: Some(start),
            finished: false,
        }
    }

    #[test]
    fn one_shot_uses_expanded_holds_and_keeps_its_last_sprite_until_replay() {
        let clip = clip(false);
        let start = Instant::now();
        let mut player = playback(start);
        let at = |ms| start + Duration::from_millis(ms);
        assert_eq!(player.sample(&clip, at(249)) as usize, 2);
        assert_eq!(player.sample(&clip, at(250)) as usize, 3);
        assert_eq!(player.sample(&clip, at(333)) as usize, 3);
        assert!(player.started.is_some());
        assert_eq!(player.sample(&clip, at(334)) as usize, 3);
        assert!(player.finished && player.started.is_none());
        assert_eq!(player.sample(&clip, at(400)) as usize, 3);
        player.toggle(&clip, at(500));
        assert_eq!(player.sample(&clip, at(500)) as usize, 0);
    }

    #[test]
    fn loop_skips_late_ticks_without_drift_and_resumes_after_a_fractional_hold() {
        let clip = clip(true);
        let start = Instant::now();
        let mut player = playback(start);
        let at = |ms| start + Duration::from_millis(ms);
        assert_eq!(player.sample(&clip, at(1250)) as usize, 3);
        assert_eq!(player.sample(&clip, at(1334)) as usize, 0);
        player.toggle(&clip, at(1458));
        let stopped = player.sample(&clip, at(6000));
        assert!((1.49..1.50).contains(&stopped));
        player.toggle(&clip, at(8000));
        assert_eq!(player.sample(&clip, at(8125)) as usize, 2);
        assert_eq!(player.sample(&clip, at(8126)) as usize, 3);
    }
}
