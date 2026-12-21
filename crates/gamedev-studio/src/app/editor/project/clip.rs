//! Sampled local movies and timed GIF frames. Never start automatically.
use super::*;

pub(super) struct Clip {
    samples: Vec<outputs::Sample>,
    sha: String,
    frame: usize,
    deadline: Option<Instant>,
    movie: bool,
    truncated: bool,
    scrubbing: bool,
}
impl Clip {
    pub(super) fn load(root: &Path, rel: &Path, active: impl Fn() -> bool) -> Result<Self> {
        let (samples, truncated, sha) = outputs::project_samples(root, rel, active)?;
        Ok(Self {
            samples,
            sha,
            frame: 0,
            deadline: None,
            movie: !rel
                .extension()
                .unwrap_or_default()
                .eq_ignore_ascii_case("gif"),
            truncated,
            scrubbing: false,
        })
    }
    pub(super) fn position_for(&self, sha: &str) -> Option<usize> {
        (sha == self.sha).then_some(self.frame)
    }
    pub(super) fn restore(&mut self, sha: &str, frame: usize) {
        if self.position_for(sha).is_some() && frame < self.samples.len() {
            self.pause();
            self.frame = frame;
        }
    }
    pub(super) fn retire(self, cx: &mut Context<StudioApp>) {
        cx.defer(move |cx| {
            for sample in self.samples {
                cx.drop_image(sample.image, None);
            }
        });
    }
    pub(super) fn playable(&self) -> bool {
        self.samples.len() > 1
    }
    pub(super) fn pause(&mut self) {
        self.deadline = None;
        self.scrubbing = false;
    }
    pub(super) fn toggle(&mut self, now: Instant) {
        self.deadline = (self.playable() && self.deadline.is_none())
            .then(|| now + self.samples[self.frame].delay);
    }
    fn step(&mut self, next: bool) {
        self.pause();
        let n = self.samples.len();
        self.frame = (self.frame + if next { 1 } else { n - 1 }) % n;
    }
    pub(super) fn advance(&mut self, now: Instant) -> bool {
        if !self.deadline.is_some_and(|due| now >= due) {
            return false;
        }
        self.step(true);
        self.toggle(now);
        true
    }
    pub(super) fn caption(&self) -> String {
        let track = if self.movie {
            "Samples · Silent"
        } else if self.truncated {
            "GIF · Partial"
        } else {
            "GIF"
        };
        format!("{track}  ·  {:.2} s", self.samples[self.frame].seconds)
    }
    pub(super) fn end_scrub(&mut self) {
        self.scrubbing = false;
    }
    fn seek(&mut self, x: f32, bounds: (f32, f32)) {
        let (left, width) = bounds;
        if width > 0.0 && x.is_finite() {
            let fraction = ((x - left) / width).clamp(0., 1.);
            self.deadline = None;
            self.frame = (fraction * (self.samples.len() - 1) as f32).round() as usize;
        }
    }
    fn seek_bar(&self, request: &Arc<()>, cx: &mut Context<StudioApp>) -> impl IntoElement {
        use gpui::{Bounds, MouseDownEvent, MouseMoveEvent, Pixels};
        let bounds = std::rc::Rc::new(std::cell::Cell::new((0., 0.)));
        let paint = bounds.clone();
        let press = bounds.clone();
        let select = Arc::downgrade(request);
        let drag = select.clone();
        let fraction = self.frame as f32 / (self.samples.len() - 1) as f32;
        div()
            .id("clip-position")
            .relative()
            .w_full()
            .h(px(11.))
            .flex_none()
            .cursor_pointer()
            .child(
                gpui::canvas(
                    |_, _, _| {},
                    move |r: Bounds<Pixels>, _, _, _| {
                        paint.set((f32::from(r.origin.x), f32::from(r.size.width)));
                    },
                )
                .absolute()
                .size_full(),
            )
            .child(
                div()
                    .absolute()
                    .top(px(4.))
                    .h(px(3.))
                    .w_full()
                    .bg(rgb(0x394556))
                    .child(div().h_full().w(gpui::relative(fraction)).bg(rgb(0x5088ff))),
            )
            .child(
                div()
                    .absolute()
                    .top(px(2.))
                    .left(gpui::relative(fraction))
                    .ml(px(-3.))
                    .size(px(7.))
                    .rounded_full()
                    .bg(rgb(0xb7d2ff)),
            )
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |s, ev: &MouseDownEvent, _, cx| {
                    if let Some(c) = s
                        .editor
                        .project
                        .peek
                        .as_mut()
                        .filter(|p| p.current(&select))
                        .and_then(Peek::clip)
                    {
                        c.scrubbing = true;
                        c.seek(f32::from(ev.position.x), press.get());
                        cx.notify();
                    }
                }),
            )
            .on_mouse_move(cx.listener(move |s, ev: &MouseMoveEvent, _, cx| {
                if let Some(c) = s
                    .editor
                    .project
                    .peek
                    .as_mut()
                    .filter(|p| p.current(&drag))
                    .and_then(Peek::clip)
                    .filter(|c| c.scrubbing)
                {
                    if ev.pressed_button == Some(MouseButton::Left) {
                        c.seek(f32::from(ev.position.x), bounds.get());
                        cx.notify();
                    } else {
                        c.scrubbing = false;
                    }
                }
            }))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|s, _, _, _| s.editor.project.end_scrub()),
            )
            .on_mouse_up_out(
                MouseButton::Left,
                cx.listener(|s, _, _, _| s.editor.project.end_scrub()),
            )
    }
    pub(super) fn render(&self, body: Div, request: &Arc<()>, cx: &mut Context<StudioApp>) -> Div {
        let body = body.child(
            div().flex_1().min_h_0().relative().child(
                img(self.samples[self.frame].image.clone())
                    .absolute()
                    .inset_0()
                    .size_full()
                    .object_fit(ObjectFit::Contain),
            ),
        );
        if !self.playable() {
            return body;
        }
        let mut bar = row().h(px(23.)).flex_none().justify_center().text_xs();
        for (id, title, hint, action) in [
            ("clip-prev", "‹", "Previous sample", Some(false)),
            (
                "clip-toggle",
                if self.deadline.is_some() {
                    "Pause"
                } else {
                    "Play"
                },
                "Play or pause preview",
                None,
            ),
            ("clip-next", "›", "Next sample", Some(true)),
        ] {
            let token = Arc::downgrade(request);
            bar = bar.child(
                div()
                    .id(id)
                    .cursor_pointer()
                    .flex()
                    .justify_center()
                    .items_center()
                    .rounded_sm()
                    .bg(rgb(if action.is_none() { 0x294b87 } else { 0x2a3039 }))
                    .hover(|d| d.bg(rgb(0x345fc1)))
                    .h(px(21.))
                    .w(px(if action.is_none() { 48. } else { 25. }))
                    .tooltip(crate::app::perf::tip(hint))
                    .child(title)
                    .on_click(cx.listener(move |s, _, _, cx| {
                        let Some(clip) = s
                            .editor
                            .project
                            .peek
                            .as_mut()
                            .filter(|p| p.current(&token))
                            .and_then(Peek::clip)
                        else {
                            return;
                        };
                        if let Some(next) = action {
                            clip.step(next);
                        } else {
                            clip.toggle(Instant::now());
                        }
                        cx.notify();
                    })),
            );
        }
        body.child(self.seek_bar(request, cx)).child(
            bar.child(
                label(format!("{} / {}", self.frame + 1, self.samples.len()))
                    .w(px(51.))
                    .text_center()
                    .text_xs(),
            ),
        )
    }
    #[cfg(debug_assertions)]
    pub(super) fn sample(&self) -> (&'static str, f32, f32) {
        (
            "clip",
            self.frame as f32,
            u8::from(self.deadline.is_some()) as f32,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn fixture(count: u8) -> tempfile::TempDir {
        let root = tempfile::tempdir().unwrap();
        std::fs::create_dir(root.path().join("Assets")).unwrap();
        let file = std::fs::File::create(root.path().join("Assets/test.gif")).unwrap();
        let mut writer = image::codecs::gif::GifEncoder::new(file);
        for n in 1..=count {
            writer
                .encode_frame(image::Frame::from_parts(
                    image::RgbaImage::from_pixel(3, 3, image::Rgba([n, 0, 0, 255])),
                    0,
                    0,
                    image::Delay::from_numer_denom_ms(n as u32 * 40, 1),
                ))
                .unwrap();
        }
        root
    }
    #[test]
    fn gif_clock_honors_delays_pauses_and_steps_across_both_boundaries() {
        let root = fixture(3);
        let path = Path::new("Assets/test.gif");
        let bytes = std::fs::read(root.path().join(path)).unwrap();
        let mut clip = Clip::load(root.path(), path, || true).unwrap();
        assert!(clip.playable());
        assert_eq!(clip.samples.len(), 3);
        let now = Instant::now();
        assert!(!clip.advance(now));
        clip.toggle(now);
        assert!(!clip.advance(now + Duration::from_millis(39)));
        assert!(clip.advance(now + Duration::from_millis(40)));
        assert_eq!(clip.frame, 1);
        assert!(!clip.advance(now + Duration::from_millis(119)));
        assert!(clip.advance(now + Duration::from_millis(120)));
        assert!(clip.caption().contains("0.12 s"));
        clip.step(true);
        assert_eq!(clip.frame, 0);
        assert!(!clip.advance(now + Duration::from_secs(60)));
        clip.step(false);
        assert_eq!(clip.frame, 2);
        clip.toggle(now);
        clip.pause();
        assert!(!clip.advance(now + Duration::from_secs(1)));
        clip.toggle(now);
        clip.seek(59., (10., 100.));
        assert_eq!(clip.frame, 1);
        assert!(clip.deadline.is_none());
        clip.seek(-1., (10., 100.));
        assert_eq!(clip.frame, 0);
        clip.seek(155., (10., 100.));
        assert_eq!(clip.frame, 2);
        clip.seek(f32::NAN, (0., 0.));
        assert_eq!(clip.frame, 2);
        assert_eq!(bytes, std::fs::read(root.path().join(path)).unwrap());
    }
    #[test]
    fn review_position_is_bound_to_the_exact_source_and_sample_range() {
        let root = fixture(3);
        let path = Path::new("Assets/test.gif");
        let mut clip = Clip::load(root.path(), path, || true).unwrap();
        let sha = clip.sha.clone();
        clip.toggle(Instant::now());
        clip.restore("another-revision", 1);
        assert!(clip.position_for("another-revision").is_none());
        assert!(clip.deadline.is_some());
        clip.restore(&sha, 3);
        assert_eq!(clip.position_for(&sha), Some(0));
        clip.restore(&sha, 2);
        assert_eq!(clip.position_for(&sha), Some(2));
        assert!(clip.deadline.is_none());
    }
    #[test]
    fn gif_caps_frames_rejects_stale_decodes_and_disables_single_frame_play() {
        let root = fixture(181);
        let path = Path::new("Assets/test.gif");
        let partial = Clip::load(root.path(), path, || true).unwrap();
        assert_eq!(partial.samples.len(), 180);
        assert!(partial.caption().contains("Partial"));
        let calls = std::cell::Cell::new(0);
        assert!(Clip::load(root.path(), path, || {
            calls.set(calls.get() + 1);
            calls.get() <= 4
        })
        .is_err());
        let single = fixture(1);
        let mut still = Clip::load(single.path(), path, || true).unwrap();
        still.toggle(Instant::now());
        assert!(still.deadline.is_none());
    }
}
