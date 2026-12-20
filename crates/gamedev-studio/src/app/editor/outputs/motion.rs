//! Read-only views into the exact decoded motion sheet beside Scene.
mod notes;
mod path;
use super::*;
use crate::app::editor::project::RecordedAnimationKey;
pub(in crate::app) use notes::MotionNotes;
use std::{cell::Cell, rc::Rc, sync::Weak};
use studio_core::tool_preview::MotionLayout;

const RULER_HEIGHT: f32 = 20.;
const RULER_INSET: f32 = 8.;
const NOTE_MARK: u32 = 0xffbe75;

pub(super) fn hydrate_notes(browser: &Browser, cx: &mut Context<StudioApp>) {
    notes::hydrate(browser, cx);
}

#[derive(Default)]
pub(super) struct State {
    pub layouts: Vec<MotionLayout>,
    pub(super) selection: Option<(usize, usize)>,
    pub(super) press: Option<gpui::Point<Pixels>>,
    comparison: Comparison,
    playback: Option<Playback>,
    show_root_path: bool,
    scrub: Option<gpui::Subscription>,
    pub(super) notes: MotionNotes,
    pub(super) project_request: Option<Weak<()>>,
    workflow_event: Option<Weak<()>>,
}

pub(in crate::app::editor) struct RecordedMotionReturn {
    event: Weak<()>,
    root: PathBuf,
    files: Vec<Item>,
    chosen: Item,
    layouts: Vec<MotionLayout>,
    notes: MotionNotes,
    selection: (usize, usize),
    comparison: Comparison,
    show_root_path: bool,
    with_scene: bool,
}

impl RecordedMotionReturn {
    fn capture(app: &StudioApp) -> Option<Self> {
        let browser = &app.editor.outputs;
        let event = browser.motion.workflow_event.as_ref()?;
        if !app.recorded_motion_event_current(event) || browser.return_tab() != Tab::Blueprint {
            return None;
        }
        Some(Self {
            event: event.clone(),
            root: browser.root.clone()?,
            chosen: browser.chosen.clone()?,
            layouts: sheets(browser)?.to_vec(),
            files: browser.files.clone(),
            notes: browser.motion.notes.clone(),
            selection: browser.motion.selection?,
            comparison: browser.motion.comparison,
            show_root_path: browser.motion.show_root_path,
            with_scene: app.editor.review_with_scene(),
        })
    }

    pub(in crate::app::editor) fn current(&self, app: &StudioApp) -> bool {
        app.tab != Tab::Review && app.recorded_motion_event_current(&self.event)
    }

    pub(in crate::app::editor) fn reopen(self, app: &mut StudioApp, cx: &mut Context<StudioApp>) {
        app.tab = Tab::Blueprint;
        // Open by expected digest through the same decoder as the initial
        // Workflow preview, so a changed capture cannot reuse a cached pose.
        app.open_tool_set(self.root, self.files, self.chosen, cx);
        app.set_saved_motion_layouts(self.layouts, self.notes, cx);
        app.set_recorded_motion_event(self.event);
        let browser = &mut app.editor.outputs;
        browser.motion.seek(Some(self.selection));
        browser.motion.comparison = self.comparison;
        browser.motion.show_root_path = self.show_root_path;
        browser.present(self.with_scene);
    }
}

impl StudioApp {
    pub(in crate::app) fn set_recorded_motion_event(&mut self, event: Weak<()>) {
        self.editor.outputs.motion.workflow_event = Some(event);
    }
}

struct Playback {
    window: gpui::AnyWindowHandle,
    start: Instant,
    source_time: f64,
}

fn timed_sample(times: &[f32], position: f64) -> usize {
    times.partition_point(|time| f64::from(*time) <= position).saturating_sub(1)
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum Comparison {
    #[default]
    Off,
    LoopEnds,
    Pinned(usize),
}

impl State {
    pub(super) fn comparing(&self) -> bool {
        self.comparison != Comparison::Off
    }

    // Keep the same camera on both sides. Only the right pose follows the playhead.
    fn reference(&self, layout: &MotionLayout) -> Option<(usize, [u32; 4])> {
        let (angle, sample) = self.selection?;
        if !can_compare(layout) {
            return None;
        }
        layout.cell(angle, sample)?;
        let reference = match self.comparison {
            Comparison::Off => return None,
            Comparison::LoopEnds => 0,
            Comparison::Pinned(sample) => sample,
        };
        Some((reference, layout.cell(angle, reference)?))
    }

    #[cfg(any(test, debug_assertions))]
    pub(super) fn start_cell(&self, layout: &MotionLayout) -> Option<[u32; 4]> {
        self.reference(layout).map(|(_, cell)| cell)
    }

    fn toggle_start(&mut self, layout: &MotionLayout) {
        if !can_compare(layout) {
            return;
        }
        self.playback = None;
        self.comparison = if self.comparison == Comparison::LoopEnds {
            Comparison::Off
        } else {
            let angle = self.selection.map_or(0, |(angle, _)| angle);
            self.selection = Some((angle, layout.times_s.len() - 1));
            Comparison::LoopEnds
        };
        self.scrub = None;
    }

    fn toggle_pin(&mut self, layout: &MotionLayout) {
        if !can_compare(layout) {
            return;
        }
        let Some((angle, sample)) = self.selection else {
            return;
        };
        if layout.cell(angle, sample).is_none() {
            return;
        }
        self.playback = None;
        self.comparison = if matches!(self.comparison, Comparison::Pinned(_)) {
            Comparison::Off
        } else {
            Comparison::Pinned(sample)
        };
        self.scrub = None;
    }

    pub(super) fn seek(&mut self, selection: Option<(usize, usize)>) {
        self.playback = None;
        self.selection = selection;
    }

    pub(super) fn reset(&mut self) {
        self.seek(None);
        self.comparison = Comparison::Off;
        self.show_root_path = false;
        self.press = None;
        self.scrub = None;
    }
}

fn can_compare(layout: &MotionLayout) -> bool {
    layout.clip.is_some()
        && layout.extent().is_some()
        && layout.times_s.first() < layout.times_s.last()
}

// Only a one-to-one motion set can replace the generic output list. Keep
// file identity and selection independent of the (possibly repeated) clip name.
pub(super) fn sheets(browser: &Browser) -> Option<&[MotionLayout]> {
    let layouts = &browser.motion.layouts;
    if !browser.tool_set
        || browser.filter != 0
        || layouts.is_empty()
        || layouts.len() != browser.files.len()
        || browser
            .files
            .iter()
            .any(|item| item.review.is_some() || item.expected_sha.is_none())
        || layouts.iter().any(|layout| layout.extent().is_none())
    {
        return None;
    }
    Some(layouts)
}

pub(super) fn model_revision(browser: &Browser) -> Option<&str> {
    let photo = browser.loaded.as_ref()?.photo.as_ref()?;
    layout(browser, photo)?;
    browser.motion.notes.model_revision()
}

fn recorded_key(browser: &Browser) -> Option<RecordedAnimationKey> {
    if browser.loading || browser.error.is_some() || browser.motion.playback.is_some() {
        return None;
    }
    let photo = browser.loaded.as_ref()?.photo.as_ref()?;
    let (angle, sample) = browser.motion.selection?;
    let layout = layout(browser, photo)?;
    layout.cell(angle, sample)?;
    let name = layout.clip.as_ref()?;
    // The GLB reader supplies clip_<index> for unnamed animations.
    if name.trim().is_empty()
        || name.strip_prefix("clip_").is_some_and(|index| index.parse::<usize>().is_ok())
        || browser.motion.layouts.iter().filter(|sheet| sheet.clip.as_ref() == Some(name)).count() != 1
    {
        return None;
    }
    Some(RecordedAnimationKey {
        name: name.clone(),
        model_sha: browser.motion.notes.model_revision()?.to_owned(),
        time: *layout.times_s.get(sample)?,
        duration: *layout.times_s.last()?,
    })
}

pub(super) fn unity_key_action(
    app: &StudioApp,
    browser: &Browser,
    scope: &Option<OutputScope>,
    cx: &mut Context<StudioApp>,
) -> Option<gpui::Stateful<Div>> {
    let key = recorded_key(browser)?;
    let root = browser.root.as_ref()?.clone();
    let from_project = browser.motion.project_request.is_some();
    let title = if from_project { "Inspect Unity key" } else { "Compare to Unity key" };
    let candidate = app.recorded_animation_candidate(
        &root, &key.model_sha, browser.motion.project_request.as_ref(),
    );
    let Some((path, request)) = candidate else {
        return (!from_project).then(|| {
            label(title)
                .id("recorded-unity-key-unavailable")
                .flex_none()
                .mx_2()
                .tooltip(crate::app::perf::tip(
                    "Attach Unity in Edit Mode and select the matching source model in Project before reopening this sheet",
                ))
        });
    };
    let hint = if from_project {
        "Look for this exact clip and sample time in the attached Editor".into()
    } else {
        format!("Look for this exact clip and time on the selected Project model · {}", path.display())
    };
    Some(inspect_control(tool("open-recorded-unity-key", title, false), true)
        .flex_none()
        .tooltip(crate::app::perf::tip(hint))
        .on_click(OutputScope::inspect(scope, browser, cx, move |app, w, cx| {
            if !w.is_window_active() || !app.editor_unobstructed()
                || recorded_key(&app.editor.outputs).as_ref() != Some(&key)
            {
                return;
            }
            let Some(source) = app.recorded_animation_source(&root, &request) else { return };
            if source != path {
                return;
            }
            let return_to_sheet = RecordedMotionReturn::capture(app);
            app.tab = app.editor.outputs.return_tab();
            app.retire_output_browser(cx);
            app.editor_command(Command::Panel(Panel::Project), cx);
            w.focus(&app.pane_focus(w), cx);
            app.read_recorded_animation_key(&root, &source, key.clone(), return_to_sheet, cx);
        })))
}

pub(super) fn title(index: usize, layout: &MotionLayout) -> String {
    let name = layout.clip.as_deref().unwrap_or("Turntable");
    format!("{:02}  {}", index + 1, name.trim())
}

pub(super) fn summary(layout: &MotionLayout) -> String {
    let angles = layout.angles.len();
    let suffix = if angles == 1 { "" } else { "s" };
    if layout.clip.is_none() {
        return format!("{angles} angle{suffix}");
    }
    let samples = layout.times_s.len();
    let plural = if samples == 1 { "" } else { "s" };
    format!("{angles} angle{suffix} · {samples} sample{plural}")
}

fn layout<'a>(browser: &'a Browser, photo: &Photo) -> Option<&'a MotionLayout> {
    layout_entry(browser, photo).map(|(_, sheet)| sheet)
}

fn layout_entry<'a>(browser: &'a Browser, photo: &Photo) -> Option<(usize, &'a MotionLayout)> {
    let chosen = browser.chosen.as_ref()?;
    let index = browser.files.iter().position(|item| item.same(chosen))?;
    let layout = browser.motion.layouts.get(index)?;
    (layout.extent()? == (photo.width, photo.height)).then_some((index, layout))
}

impl Browser {
    pub(in crate::app::editor) fn motion_transport_ready(&self) -> bool {
        !self.loading && self.pending.is_none() && !self.confirm
            && self.motion_layout_index().is_some()
    }

    fn motion_layout_index(&self) -> Option<usize> {
        let photo = self.loaded.as_ref()?.photo.as_ref()?;
        let (index, sheet) = layout_entry(self, photo)?;
        sheet.clip.is_some().then_some(index)
    }

    pub(in crate::app::editor) fn motion_command(
        &mut self,
        command: Command,
        window: gpui::AnyWindowHandle,
        now: Instant,
    ) -> bool {
        let Some(index) = self.motion_layout_index() else { return false };
        let times = &self.motion.layouts[index].times_s;
        let last = times.len() - 1;
        let (angle, sample) = self.motion.selection.unwrap_or_default();
        match command {
            Command::PreviewPlayback => {
                if self.motion.playback.take().is_none() && times[0] < times[last] {
                    let start = if sample >= last { 0 } else { sample };
                    self.motion.scrub = None;
                    self.motion.selection = Some((angle, start));
                    self.motion.playback = Some(Playback {
                        window, start: now, source_time: f64::from(times[start]),
                    });
                }
            }
            Command::Branch(next) => {
                let sample = match self.motion.selection {
                    None => 0,
                    Some(_) if next => (sample + 1).min(last),
                    Some(_) => sample.saturating_sub(1),
                };
                self.motion.scrub = None;
                self.motion.seek(Some((angle, sample)));
            }
            _ => return false,
        }
        true
    }

    pub(super) fn animate_motion(
        &mut self,
        active: Option<gpui::AnyWindowHandle>,
        now: Instant,
    ) -> bool {
        let Some(playback) = self.motion.playback.as_ref() else { return false };
        if active != Some(playback.window) || self.pending.is_some() || self.confirm || self.loading {
            self.motion.playback = None;
            return true;
        }
        let Some(index) = self.motion_layout_index() else {
            self.motion.playback = None;
            return true;
        };
        let times = &self.motion.layouts[index].times_s;
        let position = playback.source_time + now.saturating_duration_since(playback.start).as_secs_f64();
        let sample = timed_sample(times, position);
        let next = Some((self.motion.selection.map_or(0, |(angle, _)| angle), sample));
        let changed = self.motion.selection != next;
        self.motion.selection = next;
        if sample + 1 == times.len() {
            self.motion.playback = None;
            return true;
        }
        changed
    }
}

pub(super) struct Region {
    grid: repeat::Grid,
    layout: MotionLayout,
}

impl Region {
    pub(super) fn new(browser: &Browser, photo: &Photo, area: (f32, f32)) -> Option<Self> {
        let layout = layout(browser, photo)?;
        let size = photo.image.size(0);
        if browser.motion.selection.is_some()
            || browser.reference_photo(photo).is_some()
            || browser.repeat_for(photo) != repeat::Repeat::Single
            || u32::from(size.width) != photo.width
            || u32::from(size.height) != photo.height
        {
            return None;
        }
        Some(Self {
            grid: repeat::Grid::new(
                photo,
                area,
                browser.zoom,
                browser.offset,
                repeat::Repeat::Single,
            )?,
            layout: layout.clone(),
        })
    }

    pub(super) fn sample(&self, point: (f32, f32)) -> Option<(usize, usize)> {
        sample_at(&self.layout, self.grid.pixel(point)?)
    }
}

fn sample_at(layout: &MotionLayout, (x, y): (usize, usize)) -> Option<(usize, usize)> {
    let (width, height) = layout.extent()?;
    if x >= width as usize || y >= height as usize {
        return None;
    }
    let col = x / layout.cell_width as usize;
    let row = y.checked_sub(layout.header_height as usize)? / layout.cell_height as usize;
    Some(if layout.clip.is_some() {
        (row, col)
    } else {
        (col, 0)
    })
}

#[derive(Clone)]
struct Ruler {
    scope: OutputScope,
    visit: Weak<()>,
    times: Rc<[f32]>,
    noted_samples: Rc<[bool]>,
    bounds: Rc<Cell<Option<Bounds<Pixels>>>>,
}

impl Ruler {
    fn current(&self, app: &StudioApp, window: &Window) -> bool {
        let b = &app.editor.outputs;
        window.is_window_active()
            && app.editor_unobstructed()
            && self.scope.reviewing(app)
            && self.visit.ptr_eq(&Arc::downgrade(&b.decision_visit))
            && !b.confirm
            && b.pending.is_none()
    }

    fn select(&self, app: &mut StudioApp, x: Pixels, cx: &mut Context<StudioApp>) {
        let Some(bounds) = self.bounds.get() else {
            return;
        };
        let width = f32::from(bounds.size.width) - 2. * RULER_INSET;
        if width <= 0. {
            return;
        }
        let fraction = (f32::from(x - bounds.origin.x) - RULER_INSET) / width;
        let state = &mut app.editor.outputs.motion;
        let angle = state.selection.map_or(0, |(angle, _)| angle);
        let next = Some((angle, nearest_sample(&self.times, fraction)));
        if state.selection != next || state.playback.is_some() {
            state.seek(next);
            cx.notify();
        }
    }

    fn view(&self, selected: Option<usize>, cx: &mut Context<StudioApp>) -> gpui::Stateful<Div> {
        let paint = self.clone();
        let begin = self.clone();
        let drag = self.clone();
        let release = self.clone();
        let ruler = div()
            .id("motion-time-ruler")
            .relative()
            .mx_1()
            .h(px(RULER_HEIGHT))
            .flex_none()
            .bg(rgb(BG))
            .cursor_pointer()
            .tooltip(crate::app::perf::tip(
                "Drag to scrub captured poses. Amber marks show notes for this camera. Use the time buttons with the keyboard.",
            ))
            .child(
                canvas(
                    |_, _, _| (),
                    move |bounds, (), w, _| {
                        paint.bounds.set(Some(bounds));
                        let bar = |x, y, width, height, color| {
                            gpui::fill(
                                Bounds::new(
                                    bounds.origin + point(px(x), px(y)),
                                    gpui::size(px(width), px(height)),
                                ),
                                rgb(color),
                            )
                        };
                        let width = (f32::from(bounds.size.width) - 2. * RULER_INSET).max(0.);
                        w.paint_quad(bar(RULER_INSET, 9., width, 2., PANEL2));
                        let start = paint.times[0];
                        let duration = paint.times[paint.times.len() - 1] - start;
                        let position = |time| RULER_INSET + width * ((time - start) / duration);
                        for &time in paint.times.iter() {
                            let x = position(time);
                            w.paint_quad(bar(x - 0.5, 6., 1., 8., MUTED));
                        }
                        if let Some(&time) = selected.and_then(|index| paint.times.get(index)) {
                            w.paint_quad(bar(position(time) - 2., 3., 4., 14., ACCENT));
                        }
                        for (&time, &noted) in paint.times.iter().zip(paint.noted_samples.iter()) {
                            if noted {
                                w.paint_quad(bar(position(time) - 2., 0., 4., 3., NOTE_MARK));
                            }
                        }
                    },
                )
                .absolute()
                .size_full(),
            )
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |app, ev: &MouseDownEvent, w, cx| {
                    if !ev.first_mouse
                        && ev.modifiers == gpui::Modifiers::default()
                        && begin.current(app, w)
                    {
                        // The ruler consumes the pointer event. Give Review the
                        // same focus that its surrounding dock would claim.
                        app.editor.dock.scene_focus = false;
                        app.editor.dock.leave_asset_row();
                        w.focus(&app.pane_focus(w), cx);
                        app.editor.outputs.motion.scrub =
                            Some(cx.observe_window_activation(w, |app, w, _| {
                                if !w.is_window_active() {
                                    app.editor.outputs.motion.scrub = None;
                                }
                            }));
                        begin.select(app, ev.position.x, cx);
                        cx.stop_propagation();
                    }
                }),
            )
            .on_mouse_move(cx.listener(move |app, ev: &MouseMoveEvent, w, cx| {
                if app.editor.outputs.motion.scrub.is_none() {
                    return;
                }
                if ev.dragging()
                    && ev.modifiers == gpui::Modifiers::default()
                    && drag.current(app, w)
                {
                    drag.select(app, ev.position.x, cx);
                    cx.stop_propagation();
                } else {
                    app.editor.outputs.motion.scrub = None;
                }
            }))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(move |app, ev: &gpui::MouseUpEvent, w, cx| {
                    if app.editor.outputs.motion.scrub.take().is_some()
                        && ev.modifiers == gpui::Modifiers::default()
                        && release.current(app, w)
                    {
                        release.select(app, ev.position.x, cx);
                        cx.stop_propagation();
                    }
                }),
            )
            .on_mouse_up_out(
                MouseButton::Left,
                cx.listener(|app, _, _, _| {
                    app.editor.outputs.motion.scrub = None;
                }),
            );
        routes::measure_tool("motion-time-ruler", true, ruler, cx)
    }
}

fn nearest_sample(times: &[f32], fraction: f32) -> usize {
    let start = f64::from(times[0]);
    let end = f64::from(times[times.len() - 1]);
    let time = start + f64::from(fraction.clamp(0., 1.)) * (end - start);
    times
        .iter()
        .enumerate()
        .min_by(|(_, a), (_, b)| {
            (f64::from(**a) - time)
                .abs()
                .total_cmp(&(f64::from(**b) - time).abs())
        })
        .map_or(0, |(index, _)| index)
}

pub(super) fn view(
    browser: &Browser,
    photo: &Photo,
    scope: &Option<OutputScope>,
    show_ruler: bool,
    cx: &mut Context<StudioApp>,
) -> Option<(Div, Option<Div>, f32)> {
    let layout = layout(browser, photo)?;
    let selected = browser.motion.selection;
    let (angle, sample) = selected.unwrap_or_default();
    let marks = notes::markers(browser);
    let button = |id: &'static str, name: String, next, active, cx: &mut Context<StudioApp>| {
        let action = tool(id, name, active)
            .flex_none()
            .tab_index(0)
            .focus(|d| d.bg(rgb(PANEL2)).border_color(rgb(ACCENT)))
            .on_click(OutputScope::inspect(
                scope,
                browser,
                cx,
                move |app, window, cx| {
                    let motion = &mut app.editor.outputs.motion;
                    let leaving_note = motion.selection != next
                        && motion.notes.focus_in_note(window, cx);
                    motion.scrub = None;
                    motion.seek(next);
                    if next.is_none() {
                        motion.comparison = Comparison::Off;
                    }
                    if leaving_note {
                        window.focus(&app.pane_focus(window), cx);
                    }
                    cx.notify();
                },
            ));
        routes::measure_tool(id, true, action, cx)
    };
    let mut angles = row().gap_1().child(button(
        "motion-full-sheet",
        "Full sheet".into(),
        None,
        selected.is_none(),
        cx,
    ));
    for (index, name) in layout.angles.iter().enumerate() {
        angles = angles.child(div().id(("motion-angle", index)).child(button(
            if index == 1 {
                "motion-angle-second"
            } else {
                "angle"
            },
            if marks.iter().any(|&(a, _)| a == index) {
                format!("• {name}")
            } else {
                name.clone()
            },
            Some((index, sample)),
            selected.is_some() && index == angle,
            cx,
        )));
    }
    let loop_toggle = can_compare(layout).then(|| {
        let compare = layout.clone();
        let toggle = tool(
            "motion-loop",
            if browser.motion.comparison == Comparison::LoopEnds {
                "Single pose"
            } else {
                "Loop ends"
            },
            browser.motion.comparison == Comparison::LoopEnds,
        )
        .flex_none()
        .w(px(84.))
        .justify_center()
        .tab_index(0)
        .focus(|d| d.bg(rgb(PANEL2)).border_color(rgb(ACCENT)))
        .tooltip(crate::app::perf::tip(
            "Compare the first and last recorded poses. Scrub to change the right pose.",
        ))
        .on_click(OutputScope::inspect(
            scope,
            browser,
            cx,
            move |app, window, cx| {
                let motion = &mut app.editor.outputs.motion;
                let previous = motion.selection;
                let note_focused = motion.notes.focus_in_note(window, cx);
                motion.toggle_start(&compare);
                if note_focused && motion.selection != previous {
                    window.focus(&app.pane_focus(window), cx);
                }
                cx.notify();
            },
        ));
        routes::measure_tool("motion-loop", true, toggle, cx)
    });
    let playback = (can_compare(layout) && scope.is_some()).then(|| {
        let playing = browser.motion.playback.is_some();
        let playback = inspect_control(
            tool("motion-sample-playback", if playing { "Pause" } else { "Play samples" }, playing),
            true,
        )
        .flex_none()
        .w(px(87.))
        .justify_center()
        .tooltip(crate::app::perf::tip(format!(
            "Play the recorded samples through to the final pose at their captured times · {}",
            shortcuts::key(Command::PreviewPlayback),
        )))
        .on_click(OutputScope::inspect(scope, browser, cx, |app, w, cx| {
            if w.is_window_active() && app.editor_unobstructed() {
                app.editor.dock.scene_focus = false;
                app.editor.dock.leave_asset_row();
                w.focus(&app.pane_focus(w), cx);
                app.editor.outputs.motion_command(
                    Command::PreviewPlayback, w.window_handle(), Instant::now(),
                );
                cx.notify();
            }
        }));
        routes::measure_tool("motion-sample-playback", true, playback, cx)
    });
    let angles_strip = row()
        .min_w_0()
        .gap_1()
        .p_1()
        .children(playback)
        .child(
            div()
                .id("motion-angles")
                .min_w_0()
                .flex_1()
                .overflow_x_scroll()
                .child(angles),
        )
        .children(loop_toggle);
    let mut controls = col()
        .flex_none()
        .bg(rgb(PANEL2))
        .child(angles_strip);
    let mut height = 33.;
    if layout.clip.is_some() {
        let mut samples = row().gap_1().px_1().pb_1();
        for (index, time) in layout.times_s.iter().enumerate() {
            samples = samples.child(div().id(("motion-sample", index)).child(button(
                if index == 3 {
                    "motion-sample-fourth"
                } else {
                    "sample"
                },
                if marks.contains(&(angle, index)) {
                    format!("• {time:.3} s")
                } else {
                    format!("{time:.3} s")
                },
                Some((angle, index)),
                selected.is_some() && index == sample,
                cx,
            )));
        }
        let mut sample_row = row().min_w_0().child(
            div()
                .id("motion-samples")
                .min_w_0()
                .flex_1()
                .overflow_x_scroll()
                .child(samples),
        );
        if can_compare(layout) && selected.is_some() {
            let pinned = matches!(browser.motion.comparison, Comparison::Pinned(_));
            let layout = layout.clone();
            let pin = inspect_control(
                tool("motion-pin-pose", if pinned { "Clear A" } else { "Pin as A" }, pinned),
                true,
            )
            .flex_none()
            .mr_1()
            .tooltip(crate::app::perf::tip(if pinned {
                "Return to the current pose without changing its recorded time."
            } else {
                "Keep this recorded time on the left while you scrub the pose on the right."
            }))
            .on_click(OutputScope::inspect(scope, browser, cx, move |app, _, cx| {
                app.editor.outputs.motion.toggle_pin(&layout);
                cx.notify();
            }));
            sample_row = sample_row.child(routes::measure_tool("motion-pin-pose", true, pin, cx));
        }
        controls = controls.child(sample_row);
        height = 62.;
        if let Some(scope) = scope
            .clone()
            .filter(|_| show_ruler && layout.times_s.first() < layout.times_s.last())
        {
            let ruler = Ruler {
                scope,
                visit: Arc::downgrade(&browser.decision_visit),
                times: Rc::from(layout.times_s.as_slice()),
                noted_samples: (0..layout.times_s.len())
                    .map(|index| marks.contains(&(angle, index)))
                    .collect(),
                bounds: Rc::new(Cell::new(None)),
            };
            controls = controls.child(ruler.view(selected.map(|(_, index)| index), cx));
            height += RULER_HEIGHT;
        }
    }
    if let Some((samples, index, [x, y, z])) = selected.and_then(|(_, index)| {
        let samples = layout.root_displacements_m.as_ref()?;
        Some((samples, index, *samples.get(index)?))
    }) {
        let displacement = label(format!("Root Δ · X {x:.3} · Y {y:.3} · Z {z:.3} m"))
            .id("motion-root-displacement")
            .px_2()
            .flex_1()
            .min_w_0()
            .truncate()
            .tooltip(crate::app::perf::tip(
                "Unpinned model-space root displacement from clip time zero at this recorded sample.",
            ));
        let displacement = routes::measure_tool(
            "motion-root-displacement",
            true,
            displacement,
            cx,
        );
        let show_path = browser.motion.show_root_path;
        let toggle = inspect_control(tool(
            "motion-root-path-toggle",
            if show_path { "Hide path" } else { "Show path" },
            show_path,
        ), true)
        .flex_none()
        .on_click(OutputScope::inspect(scope, browser, cx, move |app, _, cx| {
            app.editor.outputs.motion.show_root_path = !show_path;
            cx.notify();
        }));
        controls = controls.child(
            row()
                .h(px(27.))
                .px_1()
                .child(routes::measure_tool("motion-root-path-toggle", true, toggle, cx))
                .child(displacement),
        );
        height += 27.;
        if show_path {
            controls = controls.child(path::view(samples, index));
            height += path::HEIGHT;
        }
    }
    if browser.motion.comparison == Comparison::LoopEnds {
        if let Some(seam) = layout.loop_seam {
            let metric = label(format!(
                "In-place seam · {:.1} mm · {:.2}°",
                f64::from(seam.position_m) * 1000.,
                seam.rotation_deg,
            ))
            .id("motion-loop-seam")
            .px_2()
            .h(px(22.))
            .tooltip(crate::app::perf::tip(
                "Largest joint or node endpoint differences measured with horizontal root motion pinned.",
            ));
            controls = controls.child(routes::measure_tool("motion-loop-seam", true, metric, cx));
            height += 22.;
        }
    }
    if show_ruler && scope.is_some() {
        if browser.motion.playback.is_some() {
            controls = controls.child(label("Pause to leave feedback on a pose.").px_2().h(px(32.)));
            height += 32.;
        } else if let Some(notes) = notes::controls(browser, scope, cx) {
            controls = controls.child(notes);
            height += if notes::status_visible(browser) { 50. } else { 32. };
        }
    }
    let crop = selected.and_then(|(angle, sample)| {
        let source = layout.cell(angle, sample)?;
        if let Some((index, first)) = browser.motion.reference(layout) {
            let caption = if browser.motion.comparison == Comparison::LoopEnds {
                format!("Start · {:.3} s", layout.times_s[index])
            } else {
                format!("A · {:.3} s", layout.times_s[index])
            };
            let pane = |caption: String, cell| {
                col()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .bg(rgb(BG))
                    .child(label(caption).px_2().py_1().truncate())
                    .child(crop_view(photo, cell))
            };
            return Some(
                row()
                    .flex_1()
                    .min_h_0()
                    .gap_px()
                    .bg(rgb(PANEL2))
                    .child(pane(caption, first))
                    .child(pane(
                        format!("{} · {:.3} s", layout.angles[angle], layout.times_s[sample]),
                        source,
                    )),
            );
        }
        let title = match &layout.clip {
            Some(clip) => format!(
                "{clip} · {} · {:.3} s",
                layout.angles[angle], layout.times_s[sample]
            ),
            None => format!("Turntable · {}", layout.angles[angle]),
        };
        Some(
            col()
                .flex_1()
                .min_h_0()
                .bg(rgb(BG))
                .child(label(title).px_2().py_1().truncate())
                .child(crop_view(photo, source)),
        )
    });
    Some((controls, crop, height))
}

#[test]
fn loop_uses_last_index_and_matches_camera_without_losing_scrubbed_pose() {
    let mut state = State::default();
    let mut layout = MotionLayout {
        clip: Some("Step".into()),
        angles: vec!["front".into(), "side".into()],
        times_s: vec![0.25, 0.5, 1., 1.],
        cell_width: 32,
        cell_height: 16,
        header_height: 8,
        loop_seam: None,
        root_displacements_m: None,
    };
    state.selection = Some((1, 1));
    state.toggle_start(&layout);
    assert_eq!(state.selection, Some((1, 3)));
    assert_eq!(state.start_cell(&layout), Some([0, 24, 32, 16]));
    state.selection = Some((0, 2));
    assert_eq!(state.start_cell(&layout), Some([0, 8, 32, 16]));
    state.toggle_start(&layout);
    assert_eq!(state.selection, Some((0, 2)));
    assert_eq!(state.start_cell(&layout), None);
    state.toggle_start(&layout);
    state.reset();
    assert!(state.selection.is_none() && !state.comparing());
    for times in [vec![], vec![0.], vec![1., 1.], vec![1., 0.]] {
        layout.times_s = times;
        state.toggle_start(&layout);
        assert!(state.selection.is_none() && !state.comparing());
    }
    layout.clip = None;
    layout.times_s = vec![0.];
    assert!(!can_compare(&layout));
}

#[test]
fn pinned_pose_keeps_its_time_and_follows_the_current_camera() {
    let mut state = State::default();
    let layout = MotionLayout {
        clip: Some("Step".into()),
        angles: vec!["front".into(), "side".into()],
        times_s: vec![0., 0.25, 0.5, 1.],
        cell_width: 32,
        cell_height: 16,
        header_height: 8,
        loop_seam: None,
        root_displacements_m: None,
    };
    state.toggle_pin(&layout);
    assert!(!state.comparing());
    state.selection = Some((0, 1));
    state.toggle_pin(&layout);
    state.selection = Some((0, 2));
    assert_eq!(state.reference(&layout), Some((1, [32, 8, 32, 16])));
    state.selection = Some((1, 3));
    assert_eq!(state.reference(&layout), Some((1, [32, 24, 32, 16])));
    state.toggle_pin(&layout);
    assert_eq!(state.selection, Some((1, 3)));
    assert!(!state.comparing());
    state.toggle_pin(&layout);
    state.toggle_start(&layout);
    assert_eq!(state.reference(&layout), Some((0, [0, 24, 32, 16])));
    state.toggle_pin(&layout);
    assert_eq!(state.reference(&layout), Some((3, [96, 24, 32, 16])));
    state.reset();
    assert!(!state.comparing());
    assert!(state.reference(&layout).is_none());
}

#[test]
fn playback_selects_only_elapsed_samples_and_holds_the_final_pose() {
    let times = [0.125, 0.25, 0.25, 0.625, 1.5];
    for (elapsed, index) in [
        (0.125, 0), (0.249, 0), (0.25, 2), (0.6, 2), (0.625, 3), (2.0, 4),
    ] {
        assert_eq!(timed_sample(&times, elapsed), index);
    }
}

#[test]
fn time_ruler_uses_recorded_times_and_prefers_the_first_equal_sample() {
    let times = [0.25, 0.375, 0.375, 1.25];
    assert_eq!(nearest_sample(&times, -0.25), 0);
    assert_eq!(nearest_sample(&times, 0.0625), 0);
    assert_eq!(nearest_sample(&times, 0.125), 1);
    assert_eq!(nearest_sample(&times, 0.50), 1);
    assert_eq!(nearest_sample(&times, 0.75), 3);
    assert_eq!(nearest_sample(&times, 1.50), 3);
}

#[test]
fn sheet_clicks_exclude_headers_and_use_half_open_cells() {
    let mut layout = MotionLayout {
        clip: Some("Run".into()),
        angles: vec!["Side".into(), "Front".into()],
        times_s: vec![0., 0.5, 1.],
        cell_width: 32,
        cell_height: 16,
        header_height: 8,
        loop_seam: None,
        root_displacements_m: None,
    };
    assert_eq!(sample_at(&layout, (31, 7)), None);
    assert_eq!(sample_at(&layout, (31, 23)), Some((0, 0)));
    assert_eq!(sample_at(&layout, (32, 24)), Some((1, 1)));
    assert_eq!(sample_at(&layout, (95, 39)), Some((1, 2)));
    assert_eq!(sample_at(&layout, (96, 40)), None);
    layout.clip = None;
    layout.times_s = vec![0.];
    assert_eq!(sample_at(&layout, (32, 8)), Some((1, 0)));
    assert_eq!(sample_at(&layout, (0, 24)), None);
}

fn crop_view(photo: &Photo, [x, y, width, height]: [u32; 4]) -> impl IntoElement {
    let image = photo.image.clone();
    let sheet = (photo.width as f32, photo.height as f32);
    let (x, y, width, height) = (x as f32, y as f32, width as f32, height as f32);
    canvas(
        |_, _, _| (),
        move |bounds: Bounds<Pixels>, (), window, _| {
            let scale =
                (f32::from(bounds.size.width) / width).min(f32::from(bounds.size.height) / height);
            let extent = gpui::size(px(width * scale), px(height * scale));
            let crop = Bounds::new(
                bounds.origin
                    + point(
                        (bounds.size.width - extent.width) / 2.,
                        (bounds.size.height - extent.height) / 2.,
                    ),
                extent,
            );
            let image_bounds = Bounds::new(
                crop.origin - point(px(x * scale), px(y * scale)),
                gpui::size(px(sheet.0 * scale), px(sheet.1 * scale)),
            );
            let _ = window.paint_image(crop, image_bounds, Default::default(), image, 0, false);
        },
    )
    .flex_1()
    .w_full()
    .min_h_0()
}

#[test]
fn clip_labels_require_complete_motion_sets_and_preserve_distinct_rows() {
    let layout = MotionLayout {
        clip: Some("Walk slow".into()),
        angles: vec!["front".into(), "side".into()],
        times_s: vec![0.0, 0.5, 1.0],
        cell_width: 16,
        cell_height: 16,
        header_height: 0,
        loop_seam: None,
        root_displacements_m: None,
    };
    let mut browser = Browser::default();
    browser.tool_set = true;
    browser.motion.layouts = vec![layout.clone(), layout];
    for i in 0..2 {
        assert!(sheets(&browser).is_none());
        browser.files.push(Item {
            root: "lab".into(),
            rel: format!("sheet-{i}.png").into(),
            source: "Project motion snapshot",
            review: None,
            expected_sha: Some(format!("{i:064x}")),
        });
    }
    let list = sheets(&browser).unwrap();
    assert_eq!(title(0, &list[0]), "01  Walk slow");
    assert_eq!(title(1, &list[1]), "02  Walk slow");
    assert_eq!(summary(&list[1]), "2 angles · 3 samples");
    browser.motion.layouts[1].clip = None;
    assert!(sheets(&browser).is_none());
    browser.motion.layouts[1].times_s = vec![0.0];
    let turntable = &sheets(&browser).unwrap()[1];
    assert_eq!(title(1, turntable), "02  Turntable");
    assert_eq!(summary(turntable), "2 angles");
    browser.filter = 1;
    assert!(sheets(&browser).is_none());
    browser.filter = 0;
    browser.files[0].expected_sha = None;
    assert!(sheets(&browser).is_none());
}
