//! Cues are a read-only projection of the saved plan. Preserve the source
//! milliseconds independently of the 30 fps grid and keep simultaneous events.
use super::*;
use studio_media::audio::peaks::Peaks;

pub(super) const RULER: f32 = 24.;
const ROW: f32 = 19.;
pub(super) const GUTTER: f32 = 70.;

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

    pub fn labels(&self) -> Div {
        let mut labels = div().flex().flex_col().w(px(GUTTER)).flex_none().text_xs();
        for (lane, h) in std::iter::once((("Time", MUTED), RULER))
            .chain(self.lanes.iter().map(|lane| (lane.style(), ROW)))
        {
            labels = labels.child(
                div()
                    .flex()
                    .items_center()
                    .h(px(h))
                    .text_color(rgb(lane.1))
                    .child(lane.0),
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
            if Some(i) != selected {
                paint(start, y + 2., 2., ROW - 5., color);
                paint((start - 1.).max(0.), y + 2., 4., 4., color);
            }
        }
        if let Some(m) = selected.map(|i| self.events[i]) {
            let y = self.row(m.lane);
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

impl Marker {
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
            Lane::Dialogue | Lane::Signal => p.signals[self.index].name.clone(),
        }
    }
    pub fn style(&self) -> (&'static str, u32) {
        self.lane.style()
    }
}

impl Transport {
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
}
