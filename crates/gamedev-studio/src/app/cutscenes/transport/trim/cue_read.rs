//! Inspect saved Timeline timing without evaluating Unity. Changes stay on
//! the existing trim Undo stack and only patch the selected timing tokens.
use super::*;
use anyhow::Context as _;
use camera::readback::{report, Request};
use cutscene::CueValues;

pub(super) const CHECKING: &str = "Checking the saved Unity cue…";
pub(super) const CHANGED: &str = "Unity changed. Go back and read the cue again.";

impl Timing {
    pub(super) fn modified(&self) -> bool {
        self.frame.delta != [0; 2] || self.frame.imported.is_some()
    }

    pub(super) fn times(&self) -> (f64, Option<f64>) {
        self.source
            .times_from(self.frame.delta, self.frame.imported.as_deref())
    }

    pub(super) fn render(&self, frame: &TimingFrame) -> Result<(String, CutscenePlan)> {
        let Some(snapshot) = frame.imported.as_deref() else {
            return self.source.render(frame.delta);
        };
        ensure!(
            snapshot.source == self.source.unity
                && snapshot.shot == self.source.key.shot
                && snapshot.offset.is_finite()
                && snapshot.time.is_finite(),
            CHANGED
        );
        let (text, plan) = self.source.render_from(frame.delta, Some(snapshot))?;
        // Use the identity, not the old index. A retime can reorder clips.
        let tracks = Tracks::from_plan(&plan);
        let i = self.source.key.select(&plan, &tracks)?;
        let event = &tracks.events[i];
        ensure!(
            frame.delta[0] != 0 || event.time == snapshot.time,
            "This start cannot be represented exactly in the script."
        );
        if let Some(duration) = snapshot.clip_duration {
            ensure!(
                event.lane == Lane::Animation && duration.is_finite(),
                CHANGED
            );
            let selected = &plan.animations[event.index];
            let actual = selected.duration.context(CHANGED)?;
            if let Some(asset) = snapshot.source_duration {
                ensure!(
                    self.source.times([0; 2]).1.is_none()
                        && actual <= asset
                        && plan.shots.iter().any(
                            |s| s.id == selected.shot && selected.time + actual <= s.end + 1e-9
                        )
                        && !plan
                            .animations
                            .iter()
                            .enumerate()
                            .any(|(i, a)| i != event.index
                                && selected.target == a.target
                                && a.time < selected.time + actual - 1e-9
                                && a.duration.is_none_or(|n| a.time + n > selected.time + 1e-9)),
                    "Keep the trim inside the shot and clear of other clips on this actor."
                );
            }
            ensure!(
                frame.delta[1] != 0 || actual == duration,
                "This length cannot be represented exactly in the script."
            );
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
        let values = Arc::new(values);
        d.render(&TimingFrame {
            delta: [0; 2],
            imported: Some(values.clone()),
        })?;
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
        ensure!(!d.modified() && d.review.as_deref() == Some(fresh), CHANGED);
        let frame = TimingFrame {
            delta: [0; 2],
            imported: d.review.clone(),
        };
        self.install_timing(frame, None)?;
        self.notice = Some("Imported timing · Undo to restore timing. Save rechecks Unity and only changes this script.".into());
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
                !stale,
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
        div()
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
            )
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
        result: Result<CueValues>,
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
        let verified = result
            .as_ref()
            .is_ok_and(|s| d.frame.imported.as_deref() == Some(s));
        t.notice = None;
        let outcome = match (request, result) {
            (_, Err(e)) => Err(e),
            (Request::Compare, Ok(snapshot)) => t.compare_cue(snapshot),
            (Request::Accept, Ok(snapshot)) => t.accept_cue(&snapshot),
            (Request::Save, Ok(snapshot)) if verified => {
                self.cue_checked(Act::Command(Command::Save), None, Some(&snapshot), cx);
                return;
            }
            (Request::Save, _) => Err(anyhow::anyhow!(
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
