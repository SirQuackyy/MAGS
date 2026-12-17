//! Cues are a read-only projection of the saved plan. Preserve the source
//! milliseconds independently of the 30 fps grid and keep simultaneous events.
use super::*;
use studio_media::audio::peaks::Peaks;

pub(super) const RULER: f32 = 24.;
const ROW: f32 = 19.;
pub(super) const GUTTER: f32 = 70.;
pub(super) const TRIGGER: u32 = 0xd6a4ff;

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
pub(super) enum Lane {
    Camera,
    Animation,
    Dialogue,
    Voice,
    Signal,
}
impl Lane {
    fn style(self) -> (&'static str, u32) {
        match self {
            Self::Camera => ("Camera", 0x80adff),
            Self::Animation => ("Animation", 0xbca1ef),
            Self::Dialogue => ("Dialogue", 0x7fd3e2),
            Self::Voice => ("Audio", 0x57dfaf),
            Self::Signal => ("Signals", 0xf0b869),
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub(super) struct Marker {
    pub time: f64,
    pub lane: Lane,
    pub(super) index: usize,
}

#[derive(Default)]
pub(super) struct Tracks {
    pub events: Vec<Marker>,
    lanes: Vec<Lane>,
}

impl Tracks {
    pub fn from_plan(p: &CutscenePlan) -> Self {
        let mut events = Vec::new();
        let mut add = |lane, time, index| events.push(Marker { time, lane, index });
        for (i, shot) in p.shots.iter().enumerate() {
            add(Lane::Camera, shot.start, i);
        }
        for (i, a) in p.animations.iter().enumerate() {
            add(Lane::Animation, a.time, i);
        }
        for (i, a) in p.audio.iter().enumerate() {
            add(Lane::Voice, a.time, i);
        }
        for (i, s) in p.signals.iter().enumerate() {
            add(
                if s.kind == "line" {
                    Lane::Dialogue
                } else {
                    Lane::Signal
                },
                s.time,
                i,
            );
        }
        events.sort_by(|a, b| a.time.total_cmp(&b.time).then(a.lane.cmp(&b.lane)));
        let lanes = [
            Lane::Camera,
            Lane::Animation,
            Lane::Dialogue,
            Lane::Voice,
            Lane::Signal,
        ]
        .into_iter()
        .filter(|lane| events.iter().any(|m| m.lane == *lane))
        .collect();
        Self { events, lanes }
    }

    pub fn height(&self) -> f32 {
        RULER + ROW * self.lanes.len() as f32
    }

    pub fn labels(&self, p: &CutscenePlan) -> Div {
        let triggers = p.signals.iter().any(|s| s.kind == "trigger");
        let mut labels = div().flex().flex_col().w(px(GUTTER)).flex_none().text_xs();
        for (lane, h) in
            std::iter::once((None, RULER)).chain(self.lanes.iter().map(|&lane| (Some(lane), ROW)))
        {
            let (label, color) = lane.map_or(("Time", MUTED), Lane::style);
            labels = labels.child(
                div()
                    .flex()
                    .items_center()
                    .h(px(h))
                    .text_color(rgb(color))
                    .child(label)
                    .when(triggers && lane == Some(Lane::Signal), |d| {
                        d.child(div().pl_1().text_color(rgb(TRIGGER)).child("◆"))
                    }),
            );
        }
        labels
    }

    pub fn row(&self, lane: Lane) -> f32 {
        RULER + self.lanes.iter().position(|l| *l == lane).unwrap() as f32 * ROW
    }

    // Snap only inside a lane. The top ruler always remains frame-accurate.
    pub fn near(&self, y: f32, seconds: f64, tolerance: f64) -> Option<usize> {
        if y < RULER || !y.is_finite() {
            return None;
        }
        let lane = *self.lanes.get(((y - RULER) / ROW) as usize)?;
        self.events
            .iter()
            .enumerate()
            .filter(|(_, m)| m.lane == lane && (m.time - seconds).abs() <= tolerance)
            .min_by(|(_, a), (_, b)| {
                (a.time - seconds)
                    .abs()
                    .total_cmp(&(b.time - seconds).abs())
            })
            .map(|(index, _)| index)
    }

    pub fn adjacent(&self, selected: Option<usize>, time: f64, previous: bool) -> Option<usize> {
        // When no marker is selected, include events at the current instant.
        // A second press steps through every event at the same timestamp.
        let i = match (selected, previous) {
            (Some(i), true) => i.checked_sub(1)?,
            (Some(i), false) => i + 1,
            (None, true) => self
                .events
                .partition_point(|m| m.time <= time)
                .checked_sub(1)?,
            (None, false) => self.events.partition_point(|m| m.time < time),
        };
        (i < self.events.len()).then_some(i)
    }

    pub fn paint(
        &self,
        p: &CutscenePlan,
        waves: &waves::Waves,
        selected: Option<usize>,
        width: f32,
        mut paint: impl FnMut(f32, f32, f32, f32, u32),
    ) {
        let x = |t: f64| (t / p.duration).clamp(0., 1.) as f32 * width;
        for (i, lane) in self.lanes.iter().enumerate() {
            paint(
                0.,
                self.row(*lane),
                width,
                ROW - 1.,
                if i % 2 == 0 { 0x1d2737 } else { 0x192130 },
            );
        }
        for (i, m) in self.events.iter().enumerate() {
            let mut color = m.lane.style().1;
            let y = self.row(m.lane);
            let start = x(m.time).min(width - 2.);
            let span = |duration: f64| (x(m.time + duration) - start).max(0.);
            match m.lane {
                Lane::Camera => {
                    let shot = &p.shots[m.index];
                    if shot.clip_start < shot.start {
                        paint(
                            x(shot.clip_start),
                            y + 9.,
                            start - x(shot.clip_start),
                            6.,
                            0xb7813e,
                        );
                    }
                    paint(
                        start,
                        y + 3.,
                        (x(shot.end) - start - 2.).max(1.),
                        7.,
                        0x345da9,
                    );
                    for k in &shot.camera.keys {
                        paint(x(shot.clip_start + k.t), y + 11., 1., 4., color);
                    }
                }
                Lane::Animation => {
                    if let Some(max) = p.animations[m.index].duration {
                        paint(start, y + 4., span(max), 10., 0x624d8c);
                    }
                }
                Lane::Voice => match waves.status(&p.audio[m.index].path) {
                    Ok(wave) => paint_wave(
                        wave,
                        start,
                        y,
                        width * (wave.duration / p.duration) as f32,
                        width,
                        &mut paint,
                    ),
                    Err(_) => color = 0xf0b869,
                },
                _ => {}
            }
            if Some(i) != selected && m.animator_signal(p).is_none() {
                paint(start, y + 2., 2., ROW - 5., color);
                paint((start - 1.).max(0.), y + 2., 4., 4., color);
            }
        }
        // Keep simultaneous ordinary signals in their original navigation
        // order. Draw the diamond's shoulders over their shared time pin.
        for (i, m) in self.events.iter().enumerate() {
            if m.animator_signal(p).is_some() && Some(i) != selected {
                diamond(x(m.time), self.row(m.lane), width, false, &mut paint);
            }
        }
        if let Some(m) = selected.and_then(|i| self.events.get(i)) {
            let y = self.row(m.lane);
            if m.animator_signal(p).is_some() {
                diamond(x(m.time), y, width, true, &mut paint);
                return;
            }
            paint(
                (x(m.time) - 4.).clamp(0., (width - 8.).max(0.)),
                y + 1.,
                8.,
                ROW - 3.,
                m.lane.style().1,
            );
        }
    }
}

// A stepped diamond remains legible on both sides of the playhead. Keep
// end markers entirely inside the row, even in a very narrow dock.
fn diamond(
    x: f32,
    y: f32,
    width: f32,
    selected: bool,
    paint: &mut impl FnMut(f32, f32, f32, f32, u32),
) {
    let radius: i32 = if selected { 7 } else { 5 };
    let half = (radius as f32).min(width / 2.);
    let center = x.clamp(half, width - half);
    for i in 0..radius {
        let r = ((radius - (i * 2 - radius + 1).abs()) as f32).min(half);
        paint(
            center - r,
            y + (9 - radius + 2 * i) as f32,
            2. * r,
            2.,
            TRIGGER,
        );
    }
}

fn paint_wave(
    wave: &Peaks,
    start: f32,
    y: f32,
    span: f32,
    width: f32,
    paint: &mut impl FnMut(f32, f32, f32, f32, u32),
) {
    paint(start, y + 2., span, ROW - 5., 0x19473f);
    let step = span / wave.envelope.len() as f32;
    // Max pool to display resolution, maintaining the original clock even
    // when a clip runs past the final frame.
    let stride = (1. / step).ceil().max(1.) as usize;
    for (i, bucket) in wave.envelope.chunks(stride).enumerate() {
        let x = start + (i * stride) as f32 * step;
        if x >= width {
            break;
        }
        let peak = bucket.iter().copied().fold(0., f32::max);
        let h = (peak * (ROW - 6.)).max(1.);
        paint(
            x,
            y + (ROW - h) / 2.,
            step * bucket.len() as f32,
            h,
            0x57dfaf,
        );
    }
}

#[derive(Debug, PartialEq)]
pub(super) struct Trigger<'a> {
    pub shot_index: usize,
    pub shot_id: &'a str,
    pub target: &'a str,
    pub parameter: &'a str,
    pub time: f64,
    pub offset: f64,
}

impl Marker {
    fn animator_signal<'a>(&self, p: &'a CutscenePlan) -> Option<&'a cutscene::SignalPlan> {
        if self.lane != Lane::Signal {
            return None;
        }
        p.signals.get(self.index).filter(|s| s.kind == "trigger")
    }

    pub(super) fn trigger<'a>(&self, p: &'a CutscenePlan) -> Option<Trigger<'a>> {
        let signal = self.animator_signal(p)?;
        // A cue at a shot's end still belongs to that shot, even if the
        // storyboard frame at that instant is the next camera's first.
        let (shot_index, shot) = p
            .shots
            .iter()
            .enumerate()
            .find(|(_, s)| s.id == signal.shot)?;
        let ms = |t: f64| (t * 1000.).round() as i64;
        Some(Trigger {
            shot_index,
            shot_id: &shot.id,
            target: signal.target.as_deref()?,
            parameter: signal.trigger.as_deref()?,
            time: signal.time,
            offset: (ms(signal.time) - ms(shot.start)) as f64 / 1000.,
        })
    }

    pub fn details(&self, p: &CutscenePlan, waves: &waves::Waves) -> String {
        match self.lane {
            Lane::Camera => {
                let s = &p.shots[self.index];
                format!(
                    "{}  ·  {}  ·  {} keys",
                    s.id,
                    s.camera.preset.name(),
                    s.camera.keys.len()
                )
            }
            Lane::Animation => {
                let a = &p.animations[self.index];
                format!(
                    "{}  ·  {}  ·  {}",
                    a.target,
                    a.clip,
                    a.duration
                        .map_or_else(|| "Clip length".to_owned(), |d| format!("Up to {d:.3} s"))
                )
            }
            Lane::Voice => {
                let a = &p.audio[self.index];
                let status = waves.status(&a.path).map_or_else(str::to_owned, |wave| {
                    format!("{:.3} s  ·  {} Hz", wave.duration, wave.sample_rate)
                });
                format!("{status}  ·  {}", a.path)
            }
            Lane::Dialogue | Lane::Signal => {
                let s = &p.signals[self.index];
                format!("{}  ·  {}", s.target.as_deref().unwrap_or(&s.shot), s.name)
            }
        }
    }
    pub fn title(&self, p: &CutscenePlan) -> String {
        match self.lane {
            Lane::Camera => p.shots[self.index].id.clone(),
            Lane::Animation => p.animations[self.index].target.clone(),
            Lane::Voice => p.audio[self.index].line.clone(),
            Lane::Dialogue | Lane::Signal => match self.trigger(p) {
                Some(cue) => format!("Trigger · {} · {}", cue.parameter, cue.target),
                None => p.signals[self.index].name.clone(),
            },
        }
    }
    pub fn style(&self) -> (&'static str, u32) {
        self.lane.style()
    }
}

impl Transport {
    pub(super) fn find_trigger_shot(&mut self, expected: &Arc<CutscenePlan>, event: usize) -> bool {
        if self.trim_active()
            || self.selected != Some(event)
            || !self
                .source
                .as_ref()
                .is_some_and(|(_, _, p)| Arc::ptr_eq(p, expected))
        {
            return false;
        }
        let Some(cue) = self.selected_event().and_then(|m| m.trigger(expected)) else {
            return false;
        };
        let Some(index) = self
            .tracks
            .events
            .iter()
            .position(|m| m.lane == Lane::Camera && m.index == cue.shot_index)
        else {
            return false;
        };
        self.select(index);
        true
    }

    pub(super) fn select(&mut self, index: usize) {
        let Some(marker) = self.tracks.events.get(index) else {
            return;
        };
        self.seek((marker.time * RATE + 1e-8).floor() as u64);
        self.selected = Some(index);
    }
    pub(super) fn step_event(&mut self, previous: bool) {
        if let Some(i) = self
            .tracks
            .adjacent(self.selected, self.position(), previous)
        {
            self.select(i);
        }
    }
    pub(super) fn selected_event(&self) -> Option<&Marker> {
        self.tracks.events.get(self.selected?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cues() -> Transport {
        let source = TEMPLATE.replace("NAME", "test").replace(
            r#"at = 0.5, speaker"#,
            r#"at = 0.517, audio = "Assets/Line.wav", speaker"#,
        ) + r#"
animations = [{ target = "Lamp", at = 0.517, clip = "Assets/Motion.fbx#Pulse" }]
signals = [{ name = "Power", at = 0.517 }, { name = "Finish", at = 3.0 }]
"#;
        let plan = cutscene::plan(&cutscene::parse(&source).unwrap(), "test").unwrap();
        let t = Transport {
            tracks: Arc::new(Tracks::from_plan(&plan)),
            source: Some((".".into(), "test.toml".into(), Arc::new(plan))),
            ..Default::default()
        };
        t.ruler.set(Some(Bounds::new(
            point(px(20.), px(10.)),
            size(px(700.), px(t.tracks.height())),
        )));
        t
    }

    #[test]
    fn pointer_snaps_only_in_its_row_and_keys_keep_all_simultaneous_cues() {
        let mut t = cues();
        assert_eq!(t.tracks.lanes.len(), 5);
        t.scrub(473., 14.);
        assert_eq!((t.frame, t.selected), (135, None));
        t.scrub(473., 10. + t.tracks.row(Lane::Voice) + 3.);
        assert_eq!(t.position(), 4.517);
        assert_eq!(t.selected_event().unwrap().lane, Lane::Voice);
        for (prev, lane) in [
            (true, Lane::Dialogue),
            (true, Lane::Animation),
            (false, Lane::Dialogue),
            (false, Lane::Voice),
            (false, Lane::Signal),
        ] {
            t.drive(Command::Row(prev), Instant::now());
            assert_eq!(t.selected_event().unwrap().lane, lane);
            assert_eq!(
                (t.frame, t.position(), t.shot(), t.dragging),
                (135, 4.517, 1, false)
            );
        }
        t.drive(Command::Row(false), Instant::now());
        assert_eq!((t.position(), t.frame), (7., 209));
        assert!(t.tracks.adjacent(t.selected, t.position(), false).is_none());
        t.drive(Command::Branch(false), Instant::now());
        assert_eq!((t.frame, t.selected), (209, None));
        t.drive(Command::PreviewPlayback, Instant::now());
        assert_eq!(t.position(), 0.);
    }

    #[test]
    fn subframe_play_and_step_keep_the_saved_clock_without_rewriting_the_plan() {
        let mut t = cues();
        let plan = t.source.clone();
        let now = Instant::now();
        t.scrub(472., 10. + t.tracks.row(Lane::Signal) + 5.);
        let id = t.selected.unwrap();
        t.drive(Command::Branch(true), now);
        assert_eq!((t.frame, t.selected), (136, None));
        t.select(id);
        t.drive(Command::Branch(false), now);
        assert_eq!((t.frame, t.selected), (135, None));
        t.select(id);
        t.drive(Command::PreviewPlayback, now);
        assert!(!t.tick(now + std::time::Duration::from_millis(14)));
        assert!(t.tick(now + std::time::Duration::from_millis(17)));
        assert_eq!((t.frame, t.selected), (136, None));
        assert_eq!(t.source, plan);
        t.load(Path::new("."), None);
        assert!(t.tracks.events.is_empty() && t.selected.is_none());
    }

    fn with_trigger(text: &str) -> Transport {
        let plan = cutscene::plan(&cutscene::parse(text).unwrap(), "test").unwrap();
        Transport {
            tracks: Arc::new(Tracks::from_plan(&plan)),
            source: Some((".".into(), "test.toml".into(), Arc::new(plan))),
            ..Default::default()
        }
    }

    #[test]
    fn same_time_and_name_do_not_merge_a_signal_with_an_animator_trigger() {
        let text = TEMPLATE
            .replace("NAME", "test")
            .replace("duration = 4.0", "duration = 4.017")
            .replace(
                "at = 0.5, speaker",
                "at = 0.517, audio = \"Assets/Voice.wav\", speaker",
            )
            + r#"
animations = [{target="Lamp", at=0.517, clip="Assets/Lamp.anim"}]
signals = [{name="Gate.Open", at=0.517}]
triggers = [{target="Harbor/West/Gate", trigger="Open", at=0.517}]
"#;
        let mut t = with_trigger(&text);
        let p = t.source.as_ref().unwrap().2.clone();
        assert_eq!(p.shots[1].clip_start, 3.517);
        assert_eq!(t.tracks.lanes.len(), 5);
        assert_eq!(t.selected, None);
        let now = Instant::now();
        for (lane, name) in [
            (Lane::Camera, "establish"),
            (Lane::Camera, "closeup"),
            (Lane::Animation, "Lamp"),
            (Lane::Dialogue, "Line.intro_01"),
            (Lane::Voice, "intro_01"),
            (Lane::Signal, "Gate.Open"),
        ] {
            t.drive(Command::Row(false), now);
            let marker = t.selected_event().unwrap();
            assert_eq!(marker.lane, lane);
            assert_eq!(marker.title(&p), name);
            assert!(marker.trigger(&p).is_none());
        }
        let ordinary = t.selected.unwrap();
        assert_eq!(t.position(), 4.534);
        assert_eq!(
            t.tracks
                .near(t.tracks.row(Lane::Signal) + 8., t.position(), 0.005),
            Some(ordinary)
        );
        assert!(!t.find_trigger_shot(&p, ordinary));
        t.drive(Command::Row(false), now);
        let trigger = t.selected.unwrap();
        let m = t.selected_event().unwrap();
        assert_eq!(m.title(&p), "Trigger · Open · Harbor/West/Gate");
        assert_eq!(
            m.trigger(&p),
            Some(Trigger {
                shot_index: 1,
                shot_id: "closeup",
                target: "Harbor/West/Gate",
                parameter: "Open",
                time: 4.534,
                offset: 0.517,
            })
        );
        t.drive(Command::Row(true), now);
        assert_eq!(t.selected, Some(ordinary));
        assert!(!t.find_trigger_shot(&p, trigger));
        t.drive(Command::Row(false), now);
        let replacement = Arc::new((*p).clone());
        assert!(!t.find_trigger_shot(&replacement, trigger));
        assert!(t.find_trigger_shot(&p, trigger));
        assert_eq!(t.selected_event().unwrap().lane, Lane::Camera);
        assert_eq!((t.position(), t.frame, t.shot()), (4.017, 120, 1));
        assert!(t.selected_event().unwrap().trigger(&p).is_none());
        assert!(!t.find_trigger_shot(&p, trigger));
    }

    #[test]
    fn trigger_at_a_cut_finds_the_originating_shot_even_after_the_preview_switches() {
        let source = TEMPLATE.replace("NAME", "test").replacen(
            "id = \"establish\"",
            "id = \"establish\"\ntriggers = [{ target = 'Lamp', trigger = 'Off', at = 4.0 }]",
            1,
        );
        let mut t = with_trigger(&source);
        let p = t.source.as_ref().unwrap().2.clone();
        let i = t
            .tracks
            .events
            .iter()
            .position(|m| m.trigger(&p).is_some())
            .unwrap();
        t.select(i);
        assert_eq!((t.position(), t.shot()), (4., 1));
        let cue = t.selected_event().unwrap().trigger(&p).unwrap();
        assert_eq!(
            (cue.shot_id, cue.shot_index, cue.offset),
            ("establish", 0, 4.)
        );
        assert!(t.find_trigger_shot(&p, i));
        assert_eq!((t.position(), t.shot()), (0., 0));
    }

    #[test]
    fn diamonds_are_distinct_and_clipped_at_both_edges_of_a_narrow_ruler() {
        for (active, widths) in [
            (false, vec![2., 6., 10., 6., 2.]),
            (true, vec![2., 6., 10., 14., 10., 6., 2.]),
        ] {
            for width in [2., 6., 17., 150.] {
                for x in [0., width / 2., width] {
                    let mut painted = Vec::new();
                    diamond(x, 24., width, active, &mut |left, top, w, h, color| {
                        assert_eq!(color, TRIGGER);
                        assert!(left >= 0. && left + w <= width);
                        assert!(top >= 24. && top + h < 24. + ROW);
                        painted.push(w);
                    });
                    assert_eq!(
                        painted,
                        widths
                            .iter()
                            .map(|w: &f32| w.min(width))
                            .collect::<Vec<_>>()
                    );
                }
            }
        }
    }
}
