//! Inspect saved Timeline timing without evaluating Unity. Changes stay on
//! the existing trim Undo stack and only patch the selected timing tokens.
use super::*;
use anyhow::Context as _;
use camera::readback::{report, Request};
use cutscene::{CueReview, CueValues};

pub(super) const CHECKING: &str = "Checking the saved Unity cue…";
pub(super) const CHANGED: &str = "Unity changed. Go back and read the cue again.";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Side {
    Line,
    Voice,
}

pub(super) struct Pair {
    line: Arc<CueValues>,
    voice: Arc<CueValues>,
    selected: Option<Side>,
}

#[derive(Default, Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Part {
    #[default]
    Both,
    Start,
    Length,
}

// Only a complete incoming change may be narrowed. Validate the two
// alternatives once at comparison, never reparse a script while painting.
pub(super) struct Choices {
    selected: Part,
    start: bool,
    length: bool,
}

impl Choices {
    fn allowed(&self, part: Part) -> bool {
        match part {
            Part::Both => true,
            Part::Start => self.start,
            Part::Length => self.length,
        }
    }
}

impl Part {
    // A projection is only input to the local script planner. Keep the
    // complete, unmodified receipt through Undo/Redo and both Unity checks.
    fn project(self, v: &CueValues) -> std::borrow::Cow<'_, CueValues> {
        use std::borrow::Cow;
        if self == Self::Both {
            return Cow::Borrowed(v);
        }
        let mut projected = v.clone();
        match self {
            Self::Start => projected.clip_duration = None,
            // Source::times_from keeps the full-precision authored start
            // when the absolute Timeline time remains at the original.
            Self::Length => projected.time = v.original,
            Self::Both => unreachable!(),
        }
        Cow::Owned(projected)
    }
}

impl Timing {
    pub(super) fn modified(&self) -> bool {
        self.frame.delta != [0; 2]
            || self.frame.anchor != [None; 2]
            || self.frame.imported.is_some()
    }

    pub(super) fn times(&self) -> (f64, Option<f64>) {
        let projected = self
            .frame
            .imported
            .as_deref()
            .map(|v| self.frame.part.project(v));
        self.source
            .times_from(self.frame.delta, self.frame.anchor, projected.as_deref())
    }

    pub(super) fn resolved(&self) -> bool {
        self.pair.as_ref().is_none_or(|p| p.selected.is_some())
    }

    pub(super) fn choose_side(&mut self, side: Side) -> Result<()> {
        ensure!(!self.modified() && self.review.is_some(), CHANGED);
        let pair = self.pair.as_mut().context(CHANGED)?;
        pair.selected = Some(side);
        self.review = Some(match side {
            Side::Line => pair.line.clone(),
            Side::Voice => pair.voice.clone(),
        });
        self.read_watch = None;
        self.revision = Arc::new(());
        Ok(())
    }

    pub(super) fn display_times(&self) -> (f64, Option<f64>) {
        if !self.resolved() {
            return self.times();
        }
        let Some(v) = &self.review else {
            return self.times();
        };
        let (start, length) = self.source.times([0; 2]);
        let part = self.part();
        (
            if part == Part::Length || v.time == v.original {
                start
            } else {
                v.offset
            },
            if part == Part::Start {
                length
            } else {
                v.clip_duration.or(length)
            },
        )
    }

    fn part(&self) -> Part {
        self.choices.as_ref().map_or(Part::Both, |c| c.selected)
    }

    pub(super) fn choose_part(&mut self, part: Part) -> Result<()> {
        ensure!(!self.modified() && self.review.is_some(), CHANGED);
        let choices = self.choices.as_mut().context(CHANGED)?;
        ensure!(
            choices.allowed(part),
            "Keep this animation inside the shot and clear of other clips."
        );
        choices.selected = part;
        self.read_watch = None;
        self.revision = Arc::new(());
        Ok(())
    }

    pub(super) fn render(&self, frame: &TimingFrame) -> Result<(String, CutscenePlan)> {
        let Some(snapshot) = frame.imported.as_deref() else {
            return self.source.render_from(frame.delta, frame.anchor, None);
        };
        ensure!(
            snapshot.source == self.source.unity
                && snapshot.shot == self.source.key.shot
                && snapshot.offset.is_finite()
                && snapshot.time.is_finite(),
            CHANGED
        );
        if frame.part != Part::Both {
            ensure!(
                matches!(snapshot.source, cutscene::CueSource::Animation(_))
                    && snapshot.clip == Some(snapshot.time)
                    && snapshot.marker.is_none()
                    && snapshot.time != snapshot.original
                    && snapshot.clip_duration.is_some(),
                CHANGED
            );
        }
        let projected = frame.part.project(snapshot);
        let snapshot = projected.as_ref();
        let (text, plan) = self
            .source
            .render_from(frame.delta, frame.anchor, Some(snapshot))?;
        // Use the identity, not the old index. A retime can reorder clips.
        let tracks = Tracks::from_plan(&plan);
        let i = self.source.key.select(&plan, &tracks)?;
        let event = &tracks.events[i];
        ensure!(
            frame.anchor[0].is_some() || frame.delta[0] != 0 || event.time == snapshot.time,
            "This start cannot be represented exactly in the script."
        );
        if snapshot.clip_duration.is_some() || frame.part == Part::Start {
            ensure!(event.lane == Lane::Animation, CHANGED);
            let selected = &plan.animations[event.index];
            let actual = selected
                .duration
                .or(snapshot.source_duration)
                .context(CHANGED)?;
            if let Some(asset) = snapshot.source_duration {
                ensure!(
                    self.source.times([0; 2]).1.is_none() && actual <= asset,
                    CHANGED
                );
            }
            if frame.part != Part::Both || snapshot.source_duration.is_some() {
                let (offset, _) = self
                    .source
                    .times_from(frame.delta, frame.anchor, Some(snapshot));
                align::validate_motion(
                    &plan,
                    event.index,
                    selected.time,
                    actual,
                    offset,
                    self.source.shot_length,
                )?;
            }
            if let Some(duration) = snapshot.clip_duration {
                ensure!(
                    duration.is_finite()
                        && selected.duration.is_some()
                        && (frame.anchor[1].is_some() || frame.delta[1] != 0 || actual == duration),
                    "This length cannot be represented exactly in the script."
                );
            }
        }
        Ok((text, plan))
    }
}

impl Transport {
    pub(in crate::app::cutscenes::transport) fn park_cue_review(&mut self) {
        let Some(Draft {
            edit: Edit::Timing(d),
            stale,
        }) = &mut self.draft
        else {
            return;
        };
        d.read_watch = None;
        d.choices = None;
        d.pair = None;
        d.revision = Arc::new(());
        if (d.review.take().is_some() || self.notice.as_deref() == Some(CHECKING)) && !*stale {
            self.notice = Some(
                if d.frame.imported.is_some() {
                    "Timing draft kept. Recheck & save to verify Unity again."
                } else {
                    "Cue check closed. Read Unity timing to compare again."
                }
                .into(),
            );
        }
    }

    fn compare_cue(&mut self, values: CueValues) -> Result<()> {
        self.compare_review(CueReview::Single(values))
    }

    fn compare_review(&mut self, incoming: CueReview) -> Result<()> {
        let (values, alternate) = match incoming {
            CueReview::Single(v) => (v, None),
            CueReview::Diverged { line, voice } => (line, Some(voice)),
        };
        let plan = &self.source.as_ref().context(STALE)?.2;
        let Some(Draft {
            edit: Edit::Timing(d),
            stale: false,
        }) = &mut self.draft
        else {
            anyhow::bail!(STALE)
        };
        ensure!(
            !d.modified()
                && d.review.is_none()
                && values.plan_sha256 == cutscene::plan_digest(plan)?
                && (values.original != values.time || values.clip_duration.is_some()),
            CHANGED
        );
        let split = values
            .marker
            .zip(values.clip)
            .is_some_and(|(a, b)| a != b && a != values.original && b != values.original);
        ensure!(split == alternate.is_some(), CHANGED);
        let values = Arc::new(values);
        let pair = if let Some(voice) = alternate {
            ensure!(
                matches!(values.source, cutscene::CueSource::Signal(_))
                    && values.original == d.source.original
                    && values.marker == Some(values.time)
                    && values.clip == Some(voice.time)
                    && values.clip_duration.is_none()
                    && values.source_duration.is_none()
                    && CueValues {
                        time: values.time,
                        offset: values.offset,
                        ..voice.clone()
                    } == *values,
                CHANGED
            );
            let voice = Arc::new(voice);
            d.render(&TimingFrame {
                imported: Some(voice.clone()),
                ..Default::default()
            })?;
            Some(Pair {
                line: values.clone(),
                voice,
                selected: None,
            })
        } else {
            None
        };
        let valid = |part| {
            d.render(&TimingFrame {
                part,
                anchor: [None; 2],
                delta: [0; 2],
                imported: Some(values.clone()),
            })
        };
        valid(Part::Both)?;
        d.choices = if values.time != values.original && values.clip_duration.is_some() {
            Some(Choices {
                selected: Part::Both,
                start: valid(Part::Start).is_ok(),
                length: valid(Part::Length).is_ok(),
            })
        } else {
            None
        };
        d.pair = pair;
        d.review = Some(values);
        Ok(())
    }

    fn accept_cue(&mut self, fresh: &CueValues) -> Result<()> {
        let Some(Draft {
            edit: Edit::Timing(d),
            stale: false,
        }) = &self.draft
        else {
            anyhow::bail!(STALE)
        };
        ensure!(
            !d.modified() && d.resolved() && d.review.as_deref() == Some(fresh),
            CHANGED
        );
        let frame = TimingFrame {
            part: d.part(),
            anchor: [None; 2],
            delta: [0; 2],
            imported: d.review.clone(),
        };
        let what = match frame.part {
            Part::Both if d.pair.is_some() => "linked line and voice timing",
            Part::Both => "timing",
            Part::Start => "start only",
            Part::Length => "length only",
        };
        self.install_timing(frame, None)?;
        self.notice = Some(format!("Imported {what} · Undo restores timing. Save rechecks Unity and only changes this script."));
        Ok(())
    }

    pub(super) fn cue_review(
        &self,
        header: Div,
        d: &Timing,
        v: &CueValues,
        stale: bool,
        cx: &Context<StudioApp>,
    ) -> Div {
        let stale = stale || self.notice.as_deref() == Some(CHANGED);
        let description = match (v.marker, v.clip) {
            (Some(marker), Some(voice)) => format!(
                "Line {marker:.3} s  ·  Voice {voice:.3} s  →  Align both at {:.3} s",
                v.time
            ),
            (Some(marker), None) => {
                format!("Unity marker {marker:.3} s  ·  Receiver actions stay in Unity")
            }
            _ if v.clip_duration.is_some() => {
                let duration = v.clip_duration.unwrap();
                if let Some(asset) = v.source_duration {
                    format!(
                        "Source {asset:.3} s  ·  Add duration {duration:.3} s  ·  End {:.3} s",
                        v.time + duration
                    )
                } else {
                    let old = d.source.times([0; 2]).1.unwrap_or(duration);
                    format!(
                        "Length {old} → {duration} s  ·  End {:.3} s  ·  Same source animation",
                        v.time + duration
                    )
                }
            }
            _ => format!("Unity animation {:.3} s  ·  Keep clip and duration", v.time),
        };
        let mut buttons = div().flex().items_center().flex_wrap().gap_1();
        for (id, title, action, enabled) in [
            ("back", "Back", Act::Command(Command::Cancel), true),
            (
                "accept",
                "Recheck & use in draft",
                Act::ReadUnity(true),
                !stale && d.resolved(),
            ),
        ] {
            let ticket = d.revision.clone();
            buttons = buttons.child(
                button(
                    SharedString::from(format!("trim-review-{id}")),
                    title,
                    if id == "accept" { OK } else { MUTED },
                )
                .relative()
                .child(self.target(if id == "accept" { 27 } else { 6 }))
                .when(enabled, |b| {
                    b.on_click(cx.listener(move |s, _, w, cx| {
                        s.timeline_read_click(&ticket, action, w, cx);
                    }))
                })
                .when(!enabled, |b| b.opacity(0.45).cursor_default()),
            );
        }
        let panel = div()
            .flex()
            .flex_col()
            .gap_1()
            .text_xs()
            .text_color(rgb(TEXT))
            .child(header)
            .child(
                div()
                    .text_color(rgb(LILAC))
                    .truncate()
                    .child(format!("{}  ·  Shot {}", v.scene_path, v.shot)),
            );
        if let Some(pair) = &d.pair {
            let mut options = div().flex().items_center().gap_1().flex_wrap();
            for (slot, side, caption, at) in [
                (1, Side::Line, "Use line", pair.line.time),
                (2, Side::Voice, "Use voice", pair.voice.time),
            ] {
                let selected = pair.selected == Some(side);
                let ticket = d.revision.clone();
                options = options.child(
                    button(
                        ("trim-pair", slot as usize),
                        format!("{}{caption} · {at:.3} s", if selected { "✓ " } else { "" }),
                        if selected { ACCENT } else { MUTED },
                    )
                    .relative()
                    .child(self.target(slot))
                    .when(stale, |b| b.opacity(0.45).cursor_default())
                    .when(selected, |b| b.cursor_default())
                    .when(!stale && !selected, |b| {
                        b.on_click(cx.listener(move |s, _, w, cx| {
                            s.timeline_read_click(&ticket, Act::CueSide(side), w, cx);
                        }))
                    }),
                );
            }
            let preview = if d.resolved() {
                format!(
                    "Draft · Both at {:.3} s · +{:.6} s from cut",
                    v.time, v.offset
                )
            } else {
                "Choose which Unity time to use for both linked cues.".to_string()
            };
            return panel
                .child(div().text_color(rgb(WARN)).child(format!(
                    "Line and voice moved apart in Unity · Script {:.3} s",
                    v.original
                )))
                .child(options)
                .child(
                    div()
                        .text_color(rgb(if d.resolved() { OK } else { TEXT }))
                        .child(preview),
                )
                .child(
                    div()
                        .text_color(rgb(MUTED))
                        .child("Script only. Neither Unity track will move."),
                )
                .child(buttons);
        }
        if let Some(choices) = &d.choices {
            let mut options = div().flex().items_center().gap_1().flex_wrap();
            for (id, part, label, checked) in [
                (1, Part::Both, "Both", "✓ Both"),
                (2, Part::Start, "Start only", "✓ Start only"),
                (3, Part::Length, "Length only", "✓ Length only"),
            ] {
                let selected = choices.selected == part;
                let enabled = !stale && choices.allowed(part);
                let ticket = d.revision.clone();
                options = options.child(
                    button(
                        SharedString::from(format!("trim-review-part-{id}")),
                        if selected { checked } else { label },
                        if selected { ACCENT } else { MUTED },
                    )
                    .relative()
                    .child(self.target(id))
                    .when(enabled && !selected, |b| {
                        b.on_click(cx.listener(move |s, _, w, cx| {
                            s.timeline_read_click(&ticket, Act::CuePart(part), w, cx);
                        }))
                    })
                    .when(!enabled, |b| b.opacity(0.45).cursor_default())
                    .when(selected, |b| b.cursor_default()),
                );
            }
            let (offset, duration) = d.display_times();
            let length = duration.or(v.source_duration).unwrap();
            let start = if choices.selected == Part::Length {
                v.original
            } else {
                v.time
            };
            let kept = if duration.is_none() { " source" } else { "" };
            return panel
                .child(format!("Unity    Start {:.3} s    ·    Length {:.3} s", v.time, v.clip_duration.unwrap()))
                .child(options)
                .child(div().text_color(rgb(OK)).child(format!(
                    "Draft    {start:.3} → {:.3} s    ·    {length:.3} s{kept}    ·    +{offset:.6} s from cut",
                    start + length
                )))
                .child(div().text_color(rgb(MUTED)).child(
                    if !choices.start || !choices.length {
                        "Unavailable timing would cross a shot or actor clip. Script only."
                    } else {
                        "Script only. The Unity Timeline stays unchanged."
                    }
                ))
                .child(buttons);
        }
        panel
            .child(format!(
                "Timeline start    {:.3} → {:.3} s    ·    {:.6} s from cut",
                v.original, v.time, v.offset
            ))
            .child(description)
            .child(div().text_color(rgb(MUTED)).child(
                "Only script timing changes. The edited Timeline remains protected from rebuild.",
            ))
            .child(buttons)
    }
}

impl StudioApp {
    pub(super) fn finish_cue_read(
        &mut self,
        request: Request,
        result: Result<CueReview>,
        cx: &mut Context<Self>,
    ) {
        let t = &mut self.cutscene_ui.transport;
        let Some(Draft {
            edit: Edit::Timing(d),
            stale: false,
        }) = &mut t.draft
        else {
            return;
        };
        d.revision = Arc::new(());
        let expected = match request {
            Request::Compare => None,
            Request::Accept => d.review.as_deref(),
            Request::Save => d.frame.imported.as_deref(),
        };
        let verified = expected
            .and_then(|v| result.as_ref().ok()?.matching(v))
            .cloned();
        t.notice = None;
        let outcome = match (request, result, verified) {
            (_, Err(e), _) => Err(e),
            (Request::Compare, Ok(CueReview::Single(v)), _) => t.compare_cue(v),
            (Request::Compare, Ok(snapshot), _) => t.compare_review(snapshot),
            (Request::Accept, _, Some(snapshot)) => t.accept_cue(&snapshot),
            (Request::Accept, _, None) => Err(anyhow::anyhow!(CHANGED)),
            (Request::Save, _, Some(snapshot)) => {
                self.cue_checked(Act::Command(Command::Save), None, Some(&snapshot), cx);
                return;
            }
            (Request::Save, _, None) => Err(anyhow::anyhow!(
                "Unity changed. Your draft was kept. Undo the import to read again."
            )),
        };
        if let Err(e) = outcome {
            t.notice = Some(report(e));
        }
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::{timeline, BODY};
    use super::*;
    use std::fs;

    fn snapshot(t: &Transport, time: f64) -> CueValues {
        let d = t.draft.as_ref().and_then(Draft::timing).unwrap();
        let p = &t.source.as_ref().unwrap().2;
        CueValues {
            epoch: "session".into(),
            revision: "a".repeat(64),
            scene_path: "Assets/Pier.unity".into(),
            plan_sha256: cutscene::plan_digest(p).unwrap(),
            source: d.source.unity,
            shot: "first".into(),
            original: t.selected_event().unwrap().time,
            marker: Some(0.117),
            clip: Some(time),
            clip_duration: None,
            source_duration: None,
            time,
            offset: time,
        }
    }

    fn distinct(t: &Transport, a: f64, b: f64) -> CueReview {
        let mut line = snapshot(t, b);
        line.marker = Some(a);
        let mut voice = line.clone();
        line.time = a;
        line.offset = a;
        voice.time = b;
        voice.offset = b;
        CueReview::Diverged { line, voice }
    }

    #[test]
    fn a_split_pair_requires_explicit_choice_then_one_undo_and_verified_script_only_save() {
        let body = BODY.replace(
            "line=\"Tone\",at=0.117,audio=\"Assets/Other.wav\"",
            "line=\"Other\",at=0.117,audio=\"Assets/Other.wav\"",
        );
        let text = format!("# keep artist notes\n{body}");
        for (lane, pick, at, token) in [
            (Lane::Voice, Side::Line, 0.553, "0.553"),
            (Lane::Dialogue, Side::Voice, 0.811, "0.811"),
        ] {
            let (dir, path, mut t) = timeline(&text, lane);
            t.arm(None).unwrap();
            let incoming = distinct(&t, 0.553, 0.811);
            let CueReview::Diverged { line, voice } = &incoming else {
                panic!()
            };
            assert!(t.compare_cue(line.clone()).is_err());
            t.compare_review(incoming.clone()).unwrap();
            assert_eq!(timing(&mut t).display_times(), (0.117, None));
            assert!(!timing(&mut t).resolved());
            assert!(t.accept_cue(line).is_err());
            assert!(t.accept_cue(voice).is_err());
            let revision = timing(&mut t).revision.clone();
            timing(&mut t).choose_side(Side::Voice).unwrap();
            assert!(!Arc::ptr_eq(&revision, &timing(&mut t).revision));
            assert_eq!(timing(&mut t).display_times(), (0.811, None));
            timing(&mut t).choose_side(pick).unwrap();
            assert_eq!(timing(&mut t).display_times(), (at, None));
            assert_eq!(t.position(), 0.117);
            assert!(timing(&mut t).undo.is_empty());
            let (selected, other) = if pick == Side::Line {
                (line, voice)
            } else {
                (voice, line)
            };
            assert!(t.accept_cue(other).is_err());
            let mut stale = selected.clone();
            if pick == Side::Line {
                stale.clip = Some(0.851)
            } else {
                stale.marker = Some(0.613)
            }
            assert!(t.accept_cue(&stale).is_err());
            t.accept_cue(incoming.matching(selected).unwrap()).unwrap();
            assert_eq!(timing(&mut t).undo.len(), 1);
            assert!(timing(&mut t).pair.is_none());
            assert!(timing(&mut t).choose_side(pick).is_err());
            let p = &t.source.as_ref().unwrap().2;
            assert_eq!(p.audio[0].time, at);
            assert!(p
                .signals
                .iter()
                .any(|s| s.name == "Line.Tone" && s.time == at));
            t.adjust(Command::Undo).unwrap();
            assert_eq!(t.position(), 0.117);
            t.adjust(Command::Redo).unwrap();
            assert_eq!(t.position(), at);
            assert_eq!(timing(&mut t).frame.imported.as_deref(), Some(selected));
            assert!(t.commit(dir.path(), None).is_err());
            assert!(t
                .commit_reviewed(dir.path(), None, None, Some(&stale))
                .is_err());
            assert_eq!(fs::read_to_string(&path).unwrap(), text);
            t.commit_reviewed(dir.path(), None, None, Some(selected))
                .unwrap();
            assert_eq!(
                fs::read_to_string(path).unwrap(),
                text.replacen("Tone\",at=0.117", &format!("Tone\",at={token}"), 1)
            );
        }
    }

    #[test]
    fn mismatched_or_unrepresentable_alternate_never_enters_review_and_parking_clears_both() {
        let (_dir, path, mut t) = timeline(BODY, Lane::Dialogue);
        t.arm(None).unwrap();
        for i in 0..4 {
            let mut pair = distinct(&t, 0.553, 0.811);
            let CueReview::Diverged { voice, .. } = &mut pair else {
                panic!()
            };
            match i {
                0 => voice.epoch = "second".into(),
                1 => voice.offset = 3.1,
                2 => voice.marker = Some(0.523),
                _ => voice.time = 0.9,
            }
            assert!(t.compare_review(pair).is_err());
            assert!(timing(&mut t).review.is_none());
            assert!(timing(&mut t).pair.is_none());
        }
        t.compare_review(distinct(&t, 0.553, 0.811)).unwrap();
        timing(&mut t).choose_side(Side::Line).unwrap();
        t.park_cue_review();
        assert!(timing(&mut t).pair.is_none());
        assert!(timing(&mut t).review.is_none());
        assert!(timing(&mut t).choose_side(Side::Voice).is_err());
        assert!(timing(&mut t).undo.is_empty());
        assert_eq!(fs::read_to_string(path).unwrap(), BODY);
    }

    #[test]
    fn aligned_voice_keeps_full_import_proof_and_refuses_changed_unity_timing() {
        let text = BODY.replace(
            "subject=\"Tower\"",
            "subject=\"Tower\"\ncamera_keys=[{t=1.125,offset=[0,1,2]}]",
        );
        let (dir, path, mut t) = timeline(&text, Lane::Voice);
        t.arm(None).unwrap();
        let s = snapshot(&t, 0.923);
        t.compare_cue(s.clone()).unwrap();
        assert!(t.align_cue(None).is_err());
        t.accept_cue(&s).unwrap();
        t.align_cue(None).unwrap();
        t.align_cue(Some(true)).unwrap();
        assert_eq!(t.position(), 1.125);
        t.adjust(Command::Undo).unwrap();
        assert_eq!(t.position(), 0.923);
        t.adjust(Command::Redo).unwrap();
        assert_eq!(timing(&mut t).frame.imported.as_deref(), Some(&s));
        let mut stale = s.clone();
        stale.time = 1.125;
        assert!(t.commit(dir.path(), None).is_err());
        assert!(t
            .commit_reviewed(dir.path(), None, None, Some(&stale))
            .is_err());
        assert_eq!(fs::read_to_string(&path).unwrap(), text);
        t.commit_reviewed(dir.path(), None, None, Some(&s)).unwrap();
        assert_eq!(
            fs::read_to_string(path).unwrap(),
            text.replacen("Tone\",at=0.117", "Tone\",at=1.125", 1)
        );
    }

    #[test]
    fn moved_voice_updates_both_lanes_in_one_reversible_verified_edit() {
        let text = BODY.replace(
            "line=\"Tone\",at=0.117,audio=\"Assets/Other.wav\"",
            "line=\"Other\",at=0.117,audio=\"Assets/Other.wav\"",
        );
        for lane in [Lane::Dialogue, Lane::Voice] {
            let (dir, path, mut t) = timeline(&text, lane);
            t.arm(None).unwrap();
            let s = snapshot(&t, 0.923);
            t.compare_cue(s.clone()).unwrap();
            assert_eq!(t.position(), 0.117);
            assert!(t.commit(dir.path(), None).is_err());
            let mut stale = s.clone();
            stale.revision = "b".repeat(64);
            assert!(t.accept_cue(&stale).is_err());
            t.accept_cue(&s).unwrap();
            let p = &t.source.as_ref().unwrap().2;
            assert_eq!(p.audio[0].time, 0.923);
            assert!(p
                .signals
                .iter()
                .any(|m| m.name == "Line.Tone" && m.time == 0.923));
            t.adjust(Command::Undo).unwrap();
            assert_eq!(t.position(), 0.117);
            t.adjust(Command::Redo).unwrap();
            assert_eq!(t.position(), 0.923);
            assert!(t.commit(dir.path(), None).is_err());
            assert!(t
                .commit_reviewed(dir.path(), None, None, Some(&stale))
                .is_err());
            assert_eq!(fs::read_to_string(&path).unwrap(), text);
            t.commit_reviewed(dir.path(), None, None, Some(&s)).unwrap();
            assert_eq!(
                fs::read_to_string(path).unwrap(),
                text.replace("Tone\",at=0.117", "Tone\",at=0.923")
            );
        }
    }

    #[test]
    fn importing_animation_edges_is_atomic_preserves_other_tokens_and_rechecks_the_trim() {
        let text = BODY.replace("at=0.9,", "at=0.90000001,");
        for (time, expected) in [(0.9, "0.90000001"), (0.825, "0.825")] {
            let (dir, path, mut t) = timeline(&text, Lane::Animation);
            t.arm(None).unwrap();
            let mut s = snapshot(&t, time);
            s.marker = None;
            s.clip_duration = Some(0.75);
            s.offset = if time == s.original { 0.90000001 } else { time };
            t.compare_cue(s.clone()).unwrap();
            assert_eq!(
                t.source.as_ref().unwrap().2.animations[0].duration,
                Some(1.3)
            );
            let mut stale = s.clone();
            stale.clip_duration = Some(0.5);
            assert!(t.accept_cue(&stale).is_err());
            t.accept_cue(&s).unwrap();
            let timing = t.draft.as_ref().and_then(Draft::timing).unwrap();
            assert_eq!(timing.times(), (s.offset, Some(0.75)));
            assert_eq!(timing.undo.len(), 1);
            t.adjust(Command::Undo).unwrap();
            assert_eq!(
                t.source.as_ref().unwrap().2.animations[0].duration,
                Some(1.3)
            );
            t.adjust(Command::Redo).unwrap();
            assert_eq!(
                t.source.as_ref().unwrap().2.animations[0].duration,
                Some(0.75)
            );
            assert!(t
                .commit_reviewed(dir.path(), None, None, Some(&stale))
                .is_err());
            assert_eq!(fs::read_to_string(&path).unwrap(), text);
            t.commit_reviewed(dir.path(), None, None, Some(&s)).unwrap();
            assert_eq!(
                fs::read_to_string(&path).unwrap(),
                text.replace(
                    "at=0.90000001, duration=1.3",
                    &format!("at={expected}, duration=0.75")
                )
            );
        }
    }

    #[test]
    fn first_animation_trim_preserves_source_comments_and_undo_removes_the_new_token() {
        let inline = BODY.replace("at=0.9, duration=1.3", "at=0.90000001");
        let table = BODY.replace(
            r#"animations=[{target="Tower", clip="Assets/Tower.fbx#Wave", at=0.9, duration=1.3}]
triggers=[{target="Tower",trigger="Wave",at=0.117}]"#,
            r#"triggers=[{target="Tower",trigger="Wave",at=0.117}]
[[shot.animations]]
  target = "Tower"
  clip = "Assets/Tower.fbx#Wave"
  at = 0.90000001 # hold this offset"#,
        );
        for (text, expected, time) in [
            (
                inline.clone(),
                inline.replace("at=0.90000001", "at=0.90000001, duration = 0.75"),
                0.9,
            ),
            (
                inline.clone(),
                inline.replace("at=0.90000001", "at=0.825, duration = 0.75"),
                0.825,
            ),
            (
                table.clone(),
                table.replace("  at = 0.90000001", "  duration = 0.75\n  at = 0.90000001"),
                0.9,
            ),
        ] {
            let md = |text: &str| {
                format!("# π\n```toml\n{text}\n```\nPreserve this note.").replace('\n', "\r\n")
            };
            let text = md(&text);
            let (dir, path, mut t) = timeline(&text, Lane::Animation);
            t.arm(None).unwrap();
            let mut s = snapshot(&t, time);
            s.marker = None;
            s.source_duration = Some(1.);
            s.clip_duration = Some(0.75);
            s.offset = if time == s.original { 0.90000001 } else { time };
            t.compare_cue(s.clone()).unwrap();
            assert_eq!(t.source.as_ref().unwrap().2.animations[0].duration, None);
            let mut stale = s.clone();
            stale.source_duration = Some(0.95);
            assert!(t.accept_cue(&stale).is_err());
            t.accept_cue(&s).unwrap();
            let Edit::Timing(d) = &mut t.draft.as_mut().unwrap().edit else {
                panic!()
            };
            assert_eq!(d.times(), (s.offset, Some(0.75)));
            d.length = true;
            t.adjust(Command::Undo).unwrap();
            let d = t.draft.as_ref().and_then(Draft::timing).unwrap();
            assert_eq!(d.times(), (0.90000001, None));
            assert!(!d.length);
            t.adjust(Command::Redo).unwrap();
            assert!(t
                .commit_reviewed(dir.path(), None, None, Some(&stale))
                .is_err());
            assert_eq!(fs::read_to_string(&path).unwrap(), text);
            t.commit_reviewed(dir.path(), None, None, Some(&s)).unwrap();
            assert_eq!(fs::read_to_string(&path).unwrap(), md(&expected));
        }
    }

    #[test]
    fn first_trim_refuses_an_unproven_length_or_a_later_nudge_beyond_the_asset() {
        let text = BODY.replace(", duration=1.3", "");
        let (_dir, _path, mut t) = timeline(&text, Lane::Animation);
        t.arm(None).unwrap();
        let mut s = snapshot(&t, 0.9);
        s.marker = None;
        s.clip_duration = Some(0.75);
        assert!(t.compare_cue(s.clone()).is_err());
        s.source_duration = Some(0.8);
        t.compare_cue(s.clone()).unwrap();
        t.accept_cue(&s).unwrap();
        let Edit::Timing(d) = &mut t.draft.as_mut().unwrap().edit else {
            panic!()
        };
        d.length = true;
        t.adjust(Command::Branch(true)).unwrap();
        let before = t.source.as_ref().unwrap().2.clone();
        assert!(t.adjust(Command::Branch(true)).is_err());
        assert_eq!(&t.source.as_ref().unwrap().2, &before);
        assert_eq!(
            t.draft.as_ref().and_then(Draft::timing).unwrap().undo.len(),
            2
        );
    }

    #[test]
    fn motion_import_keeps_clip_and_length_and_checks_again_after_manual_nudges() {
        let (dir, path, mut t) = timeline(BODY, Lane::Animation);
        t.arm(None).unwrap();
        let mut s = snapshot(&t, 1.117);
        s.marker = None;
        t.compare_cue(s.clone()).unwrap();
        t.accept_cue(&s).unwrap();
        t.adjust(Command::Branch(true)).unwrap();
        assert!(t.commit(dir.path(), None).is_err());
        t.commit_reviewed(dir.path(), None, None, Some(&s)).unwrap();
        assert_eq!(
            fs::read_to_string(path).unwrap(),
            BODY.replace("at=0.9,", "at=1.150333333,")
        );
    }

    fn timing(t: &mut Transport) -> &mut Timing {
        let Edit::Timing(d) = &mut t.draft.as_mut().unwrap().edit else {
            panic!()
        };
        d
    }

    fn moved_trim(t: &Transport, time: f64, length: f64) -> CueValues {
        let mut s = snapshot(t, time);
        s.marker = None;
        s.clip_duration = Some(length);
        s
    }

    #[test]
    fn selecting_one_animation_change_keeps_precision_history_and_the_full_unity_proof() {
        let text = BODY.replace("at=0.9,", "at=0.90000001,");
        for (part, expected, times) in [
            (
                Part::Start,
                text.replace("at=0.90000001,", "at=0.825,"),
                (0.825, Some(1.3)),
            ),
            (
                Part::Length,
                text.replace("duration=1.3", "duration=0.75"),
                (0.90000001, Some(0.75)),
            ),
        ] {
            let (dir, path, mut t) = timeline(&text, Lane::Animation);
            t.arm(None).unwrap();
            let s = moved_trim(&t, 0.825, 0.75);
            t.compare_cue(s.clone()).unwrap();
            let token = timing(&mut t).revision.clone();
            let d = timing(&mut t);
            d.choose_part(part).unwrap();
            assert!(!Arc::ptr_eq(&token, &d.revision));
            assert_eq!(d.display_times(), times);
            assert!(d.undo.is_empty() && d.redo.is_empty());
            assert_eq!(t.position(), 0.9);
            let mut stale = s.clone();
            if part == Part::Start {
                stale.clip_duration = Some(0.5);
            } else {
                stale.time = 0.7;
                stale.offset = 0.7;
                stale.clip = Some(0.7);
            }
            assert!(t.accept_cue(&stale).is_err());
            t.accept_cue(&s).unwrap();
            assert_eq!(timing(&mut t).undo.len(), 1);
            assert_eq!(timing(&mut t).times(), times);
            t.adjust(Command::Undo).unwrap();
            assert_eq!(timing(&mut t).times(), (0.90000001, Some(1.3)));
            t.adjust(Command::Redo).unwrap();
            assert_eq!(timing(&mut t).times(), times);
            assert!(t
                .commit_reviewed(dir.path(), None, None, Some(&stale))
                .is_err());
            assert_eq!(fs::read_to_string(&path).unwrap(), text);
            t.commit_reviewed(dir.path(), None, None, Some(&s)).unwrap();
            assert_eq!(fs::read_to_string(path).unwrap(), expected);
        }
    }

    #[test]
    fn partial_motion_must_fit_the_cut_and_avoid_other_clips_even_after_nudges() {
        let neighbor = BODY.replace(
            "duration=1.3}]",
            r#"duration=1.3},{target="Tower", clip="Assets/Still.anim", at=2.3, duration=0.4}]"#,
        );
        for (text, time, length, blocked) in [
            (BODY, 2.0, 0.75, Part::Start),
            (BODY, 0.1, 2.25, Part::Length),
            (neighbor.as_str(), 1.1, 0.75, Part::Start),
            (neighbor.as_str(), 0.1, 1.5, Part::Length),
        ] {
            let (_dir, path, mut t) = timeline(text, Lane::Animation);
            t.arm(None).unwrap();
            t.compare_cue(moved_trim(&t, time, length)).unwrap();
            let d = timing(&mut t);
            assert!(d.choose_part(blocked).is_err());
            assert_eq!(d.part(), Part::Both);
            assert_eq!(d.display_times(), (time, Some(length)));
            assert!(d.undo.is_empty());
            assert_eq!(fs::read_to_string(path).unwrap(), text);
        }
        let (_dir, _path, mut t) = timeline(&neighbor, Lane::Animation);
        t.arm(None).unwrap();
        let s = moved_trim(&t, 1.0, 0.75);
        t.compare_cue(s.clone()).unwrap();
        timing(&mut t).choose_part(Part::Start).unwrap();
        t.accept_cue(&s).unwrap();
        assert!(t.adjust(Command::Branch(true)).is_err());
        assert_eq!(timing(&mut t).times(), (1.0, Some(1.3)));
        assert_eq!(timing(&mut t).undo.len(), 1);
    }

    #[test]
    fn keeping_an_implicit_source_length_never_inserts_a_duration_or_hides_a_collision() {
        let text = BODY.replace(", duration=1.3", "");
        let (dir, path, mut t) = timeline(&text, Lane::Animation);
        t.arm(None).unwrap();
        let mut s = moved_trim(&t, 1.2, 0.75);
        s.source_duration = Some(2.);
        t.compare_cue(s.clone()).unwrap();
        assert!(timing(&mut t).choose_part(Part::Start).is_err());
        t.park_cue_review();
        s.source_duration = Some(1.);
        t.compare_cue(s.clone()).unwrap();
        timing(&mut t).choose_part(Part::Start).unwrap();
        assert_eq!(timing(&mut t).display_times(), (1.2, None));
        t.accept_cue(&s).unwrap();
        assert_eq!(timing(&mut t).times(), (1.2, None));
        t.commit_reviewed(dir.path(), None, None, Some(&s)).unwrap();
        assert_eq!(
            fs::read_to_string(path).unwrap(),
            text.replace("at=0.9", "at=1.2")
        );
    }

    #[test]
    fn one_changed_edge_or_a_marker_never_offers_partial_import() {
        for lane in [Lane::Animation, Lane::Signal] {
            let (_dir, _path, mut t) = timeline(BODY, lane);
            t.arm(None).unwrap();
            let mut s = snapshot(&t, 0.825);
            if lane == Lane::Animation {
                s.marker = None;
            } else {
                s.marker = Some(s.time);
                s.clip = None;
            }
            t.compare_cue(s.clone()).unwrap();
            assert!(timing(&mut t).choices.is_none());
            assert!(timing(&mut t).choose_part(Part::Start).is_err());
            t.accept_cue(&s).unwrap();
            assert_eq!(timing(&mut t).undo.len(), 1);
        }
    }

    #[test]
    fn closing_a_review_loses_no_work_and_invalidates_its_old_receipt() {
        let (dir, path, mut t) = timeline(BODY, Lane::Signal);
        t.arm(None).unwrap();
        let mut s = snapshot(&t, 0.703);
        s.marker = Some(s.time);
        s.clip = None;
        let mut bad = s.clone();
        bad.offset = 0.704;
        assert!(t.compare_cue(bad).is_err());
        t.compare_cue(s.clone()).unwrap();
        t.park_cue_review();
        assert!(t.accept_cue(&s).is_err());
        t.compare_cue(s.clone()).unwrap();
        t.accept_cue(&s).unwrap();
        fs::write(&path, format!("{BODY}# Changed elsewhere\n")).unwrap();
        assert!(t.commit_reviewed(dir.path(), None, None, Some(&s)).is_err());
        t.cancel_draft();
        assert!(fs::read_to_string(path)
            .unwrap()
            .ends_with("# Changed elsewhere\n"));
    }
}
