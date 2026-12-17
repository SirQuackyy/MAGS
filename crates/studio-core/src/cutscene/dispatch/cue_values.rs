//! Read timing for one uniquely identifiable saved Timeline cue. Indices
//! belong to the immutable source plan, never the currently sorted UI rows.
use super::*;
use crate::cutscene::{cue_time, round3};
use crate::editor_session::EditorSession;
use serde::Deserialize;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CueSource {
    Signal(usize),
    Animation(usize),
}

#[derive(Clone, Debug, PartialEq)]
pub struct CueValues {
    pub epoch: String,
    pub revision: String,
    pub scene_path: String,
    pub plan_sha256: String,
    pub source: CueSource,
    pub shot: String,
    pub original: f64,
    pub marker: Option<f64>,
    pub clip: Option<f64>,
    /// A changed, supported right edge on the saved animation.
    pub clip_duration: Option<f64>,
    /// Present only when importing a first explicit trim from the source asset.
    pub source_duration: Option<f64>,
    pub time: f64,
    pub offset: f64,
}

/// A diverged voice pair has no implicit winner. Each candidate retains
/// both exact Unity times and the same immutable scene/asset receipt.
#[derive(Clone, Debug, PartialEq)]
pub enum CueReview {
    Single(CueValues),
    Diverged { line: CueValues, voice: CueValues },
}

impl CueReview {
    fn unambiguous(self) -> Result<CueValues> {
        match self {
            Self::Single(v) => Ok(v),
            Self::Diverged { .. } => anyhow::bail!(
                "The voice and line moved to different times. Choose one in the cue review or align them in Unity."
            ),
        }
    }

    /// Match the exact reviewed choice, including the *other* cue time.
    /// Equality of the chosen time alone is never evidence of freshness.
    pub fn matching(&self, expected: &CueValues) -> Option<&CueValues> {
        match self {
            Self::Single(v) if v == expected => Some(v),
            Self::Diverged { line, .. } if line == expected => Some(line),
            Self::Diverged { voice, .. } if voice == expected => Some(voice),
            _ => None,
        }
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Receipt {
    epoch: String,
    revision: String,
    scene_path: String,
    plan_sha256: String,
    cue: Value,
    marker: Option<f64>,
    clip: Option<f64>,
    clip_duration: Option<f64>,
    source_duration: Option<f64>,
}

const AMBIGUOUS: &str = "Use a unique marker name or animation clip per actor across the Timeline.";
const OUTSIDE: &str = "Keep the cue inside its original shot at a whole millisecond.";

impl ReviewedCutscene {
    fn cue_request(&self, source: CueSource) -> Result<Value> {
        let p = &self.plan;
        let request = match source {
            CueSource::Signal(i) => {
                let signal = p.signals.get(i).context(STALE)?;
                // The bridge trims dots in signal filenames. Never guess which
                // of several same-name emitters the artist moved.
                let name = signal.name.trim_matches('.');
                ensure!(
                    !name.is_empty()
                        && name == signal.name
                        && p.signals
                            .iter()
                            .filter(|s| s.name.trim_matches('.').eq_ignore_ascii_case(name))
                            .count()
                            == 1,
                    AMBIGUOUS
                );
                check_destination(&self.root, &format!("{}/{name}.signal", p.signals_dir))?;
                let audio = signal
                    .name
                    .strip_prefix("Line.")
                    .filter(|_| signal.kind == "line")
                    .and_then(|line| {
                        p.audio
                            .iter()
                            .find(|a| a.line == line && a.shot == signal.shot)
                    });
                if let Some(audio) = audio {
                    ensure!(
                        audio.time == signal.time && !audio.path.contains('#'),
                        STALE
                    );
                    check_destination(&self.root, &audio.path)?;
                }
                json!({"signal":signal,"audio":audio})
            }
            CueSource::Animation(i) => {
                let a = p.animations.get(i).context(STALE)?;
                ensure!(
                    p.animations
                        .iter()
                        .filter(|b| b.target == a.target && b.clip == a.clip)
                        .count()
                        == 1,
                    AMBIGUOUS
                );
                check_destination(&self.root, a.clip.split('#').next().context(STALE)?)?;
                json!({"animation":a})
            }
        };
        Ok(request)
    }

    fn verify_cue_review(&self, source: CueSource, epoch: &str, raw: Value) -> Result<CueReview> {
        let receipt: Receipt =
            serde_json::from_value(raw).context("Unity returned an incomplete cue inspection.")?;
        let Receipt {
            epoch: session,
            revision,
            scene_path,
            plan_sha256,
            cue,
            marker,
            clip,
            clip_duration,
            source_duration,
        } = receipt;
        let expected = self.cue_request(source)?;
        ensure!(
            !epoch.is_empty()
                && session == epoch
                && cue == expected
                && plan_sha256 == plan_digest(&self.plan)?
                && revision.len() == 64
                && revision
                    .bytes()
                    .all(|v| v.is_ascii_digit() || matches!(v, b'a'..=b'f'))
                && scene_path.len() <= 512
                && scene_path.ends_with(".unity")
                && !scene_path.contains([':', '#'])
                && !scene_path.chars().any(char::is_control)
                && self.plan.scene.as_ref().is_none_or(|s| s == &scene_path)
                && (source_duration.is_none() || clip_duration.is_some())
                && marker.is_some() == cue["signal"].is_object()
                && clip.is_some() == (cue["audio"].is_object() || cue["animation"].is_object()),
            "The Editor, scene or selected cue changed. Read the cue again."
        );
        check_destination(&self.root, &scene_path)?;
        let (shot, original) = match source {
            CueSource::Signal(i) => {
                let s = &self.plan.signals[i];
                (&s.shot, s.time)
            }
            CueSource::Animation(i) => {
                let a = &self.plan.animations[i];
                (&a.shot, a.time)
            }
        };
        for value in [marker, clip].into_iter().flatten() {
            ensure!(value.is_finite() && value == round3(value), OUTSIDE);
        }
        let moved_line = marker.filter(|&t| t != original);
        let moved_clip = clip.filter(|&t| t != original);
        let time = moved_line.or(moved_clip).unwrap_or(original);
        ensure!(
            time != original || clip_duration.is_some(),
            "Saved Unity timing already matches this cue."
        );
        let sc = parse(&self.bytes)?;
        let index = sc.shots.iter().position(|s| s.id == *shot).context(STALE)?;
        let cut = sc.shots[..index].iter().map(|s| s.duration).sum::<f64>();
        let mut offset = (time - cut).clamp(0., sc.shots[index].duration);
        if let Some(length) = clip_duration {
            let CueSource::Animation(i) = source else {
                anyhow::bail!("Only a scripted animation clip can import a length.")
            };
            let a = &self.plan.animations[i];
            let scripted = match (a.duration, source_duration) {
                (Some(authored), None) => authored,
                (None, Some(asset)) => {
                    ensure!(
                        asset.is_finite()
                            && (0.0..=10_000_000.0).contains(&asset)
                            && length < asset.min(self.plan.duration - time) - 1e-6,
                        "Only a shorter trim from a verified animation source can add a duration."
                    );
                    asset
                }
                _ => anyhow::bail!("Read the original animation length again in Unity."),
            };
            if time == original {
                // An unchanged left edge may have more precision in the
                // source than Unity's millisecond plan. Preserve its token.
                offset = sc.shots[index]
                    .animations
                    .iter()
                    .find(|item| item.target == a.target && item.clip == a.clip)
                    .context(STALE)?
                    .at;
            }
            ensure!(
                length.is_finite()
                    && length == round3(length)
                    && length >= 0.05
                    && length != scripted
                    && length + offset <= sc.shots[index].duration + 1e-9
                    && time + length <= self.plan.shots[index].end + 1e-9,
                "Keep the animation at least 50 ms long and inside its original shot."
            );
            ensure!(
                !self
                    .plan
                    .animations
                    .iter()
                    .enumerate()
                    .any(|(j, other)| i != j
                        && other.target == a.target
                        && other.time < time + length - 1e-9
                        && (other.time >= time
                            || other.duration.is_some_and(|n| other.time + n > time + 1e-9))),
                "The new animation would overlap another clip on this actor."
            );
        }
        ensure!(cue_time(&sc, index, offset)? == time, OUTSIDE);
        let values = CueValues {
            epoch: session,
            revision,
            scene_path,
            plan_sha256,
            source,
            shot: shot.clone(),
            original,
            marker,
            clip,
            clip_duration,
            source_duration,
            time,
            offset,
        };
        if let Some(voice) = moved_clip.filter(|&t| t != time) {
            // A single authored "at" token drives both cues. Validate BOTH
            // candidates before offering either, using the unrounded cut.
            let at = (voice - cut).clamp(0., sc.shots[index].duration);
            ensure!(cue_time(&sc, index, at)? == voice, OUTSIDE);
            return Ok(CueReview::Diverged {
                voice: CueValues {
                    time: voice,
                    offset: at,
                    ..values.clone()
                },
                line: values,
            });
        }
        Ok(CueReview::Single(values))
    }

    /// Callers without an explicit resolution UI must decline a split pair.
    pub async fn cue_values(&self, source: CueSource) -> Result<CueValues> {
        self.cue_review(source).await?.unambiguous()
    }

    /// Read only from the attached desktop. A new capability keeps older
    /// Editors on the manual edit path with no fallback build or batch launch.
    pub async fn cue_review(&self, source: CueSource) -> Result<CueReview> {
        let cue = self.cue_request(source)?;
        let editor = EditorSession::attach(&self.root)
            .await
            .context("Open the project in Unity to read saved cue timing.")?;
        ensure!(
            editor.supports("cutscene_cue_read"),
            "Update AgentBridge to read cue timing, or edit the start manually."
        );
        let epoch = editor
            .epoch
            .as_deref()
            .filter(|e| !e.is_empty())
            .context("Reconnect to Unity before reading cue timing.")?;
        ensure!(
            !editor.validate()?.is_playing,
            "Stop Play Mode to read cue timing."
        );
        self.check_dispatch(&self.root, || Ok(()))?;
        let result = editor
            .request(
                "cutscene_cue_read",
                json!({
                    "scenePath": self.plan.scene, "root": self.plan.root_name,
                    "timelinePath": self.plan.timeline_path, "planSha256": plan_digest(&self.plan)?,
                    "duration": self.plan.duration, "cue":cue,
                    "readDuration": matches!(source, CueSource::Animation(_)),
                    "readSourceDuration": matches!(source, CueSource::Animation(i) if self.plan.animations[i].duration.is_none())
                }),
            )
            .await?;
        ensure!(
            !editor.validate()?.is_playing,
            "Play Mode changed. Read the cue again."
        );
        self.check_dispatch(&self.root, || Ok(()))?;
        self.verify_cue_review(source, epoch, result)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    impl ReviewedCutscene {
        fn verify_cue(&self, source: CueSource, epoch: &str, raw: Value) -> Result<CueValues> {
            self.verify_cue_review(source, epoch, raw)?.unambiguous()
        }
    }

    const BODY: &str = r#"name="Pier"
scene="Assets/Pier.unity"
[[shot]]
id="approach"
duration=1.0004
subject="Tower"
[[shot]]
id="close"
duration=3.0
blend=0.3
subject="Tower"
dialogue=[{line="Hello",at=0.117,audio="Assets/Reply.wav"}]
animations=[{target="Tower",clip="Assets/Hero.fbx#Nod",at=0.3,duration=1.0}]
signals=[{name="Flash",at=0.5}]
"#;

    fn fixture(text: &str) -> (tempfile::TempDir, ReviewedCutscene) {
        let dir = tempfile::tempdir().unwrap();
        fs::create_dir_all(dir.path().join(SCRIPTS_DIR)).unwrap();
        fs::create_dir_all(dir.path().join("Assets")).unwrap();
        fs::write(dir.path().join("Design/cutscenes/Pier.toml"), text).unwrap();
        let r = ReviewedCutscene::named(dir.path(), "Pier").unwrap();
        (dir, r)
    }

    fn receipt(
        r: &ReviewedCutscene,
        source: CueSource,
        marker: Option<f64>,
        clip: Option<f64>,
    ) -> Value {
        json!({"cue":r.cue_request(source).unwrap(),"epoch":"session","scenePath":"Assets/Pier.unity",
            "revision":"a".repeat(64),"planSha256":plan_digest(r.plan()).unwrap(),"marker":marker,"clip":clip})
    }

    #[test]
    fn aligns_a_moved_voice_or_marker_and_detects_conflicting_retimes() {
        let (_dir, r) = fixture(BODY);
        let s = CueSource::Signal(0);
        let read =
            |marker, clip| r.verify_cue(s, "session", receipt(&r, s, Some(marker), Some(clip)));
        for (marker, clip) in [(1.117, 1.125), (1.125, 1.117), (1.125, 1.125)] {
            let v = read(marker, clip).unwrap();
            assert_eq!(v.time, 1.125);
            assert!((v.offset - 0.1246).abs() < 1e-9);
        }
        for (marker, clip) in [
            (1.125, 1.126),
            (1.117, 1.117),
            (1.1255, 1.117),
            (0.999, 1.117),
            (4.001, 1.117),
        ] {
            assert!(read(marker, clip).is_err());
        }
        assert!(r
            .verify_cue(s, "session", receipt(&r, s, Some(1.125), None))
            .is_err());
    }

    #[test]
    fn diverged_line_and_voice_keep_both_times_and_the_unrounded_shot_cut() {
        let (_dir, r) = fixture(BODY);
        let s = CueSource::Signal(0);
        let inspect = |m, v| r.verify_cue_review(s, "session", receipt(&r, s, Some(m), Some(v)));
        let pair = inspect(1.125, 1.325).unwrap();
        let CueReview::Diverged { line, voice } = &pair else {
            panic!()
        };
        assert_eq!((line.time, voice.time), (1.125, 1.325));
        assert!((line.offset - 0.1246).abs() < 1e-9 && (voice.offset - 0.3246).abs() < 1e-9);
        for candidate in [line, voice] {
            assert_eq!(
                (candidate.marker, candidate.clip),
                (Some(1.125), Some(1.325))
            );
            assert_eq!(pair.matching(candidate), Some(candidate));
            assert_eq!(inspect(1.126, 1.325).unwrap().matching(candidate), None);
            assert_eq!(inspect(1.125, 1.326).unwrap().matching(candidate), None);
            assert_eq!(inspect(1.125, 1.125).unwrap().matching(candidate), None);
        }
        assert!(pair.unambiguous().is_err());
        for invalid in [0.999, 1.1173, 4.001] {
            assert!(inspect(invalid, 1.325).is_err());
            assert!(inspect(1.125, invalid).is_err());
        }
    }

    #[test]
    fn accepts_only_original_motion_or_signal_identity_and_receipt() {
        let (_dir, r) = fixture(BODY);
        for (s, marker, clip) in [
            (CueSource::Animation(0), None, Some(1.5)),
            (CueSource::Signal(1), Some(4.), None),
        ] {
            let body = receipt(&r, s, marker, clip);
            assert!(r.verify_cue(s, "session", body.clone()).is_ok());
            assert!(r.verify_cue(s, "other", body.clone()).is_err());
            for (key, value) in [
                ("cue", json!({})),
                ("scenePath", json!("Assets/Other.unity")),
                ("revision", json!("bad")),
                ("planSha256", json!("b".repeat(64))),
            ] {
                let mut changed = body.clone();
                changed[key] = value;
                assert!(r.verify_cue(s, "session", changed).is_err());
            }
        }
    }

    #[test]
    fn explicit_clip_end_preserves_the_source_start_and_refuses_unrepresentable_lengths() {
        let text = BODY.replace("at=0.3,duration", "at=0.2998,duration");
        let (_dir, r) = fixture(&text);
        let source = CueSource::Animation(0);
        let read = |time, seconds| {
            let mut raw = receipt(&r, source, None, Some(time));
            raw["clipDuration"] = json!(seconds);
            r.verify_cue(source, "session", raw)
        };
        let only = read(1.3, 0.825).unwrap();
        assert_eq!(only.offset, 0.2998);
        assert_eq!(only.time, only.original);
        assert_eq!(only.clip_duration, Some(0.825));
        let both = read(1.625, 0.5).unwrap();
        assert!((both.offset - 0.6246).abs() < 1e-9);
        for seconds in [0., -1., 0.049, 1., 0.70001, 2.701] {
            assert!(read(1.3, seconds).is_err());
        }
        let audio = CueSource::Signal(0);
        let mut bad = receipt(&r, audio, Some(1.117), Some(1.125));
        bad["clipDuration"] = json!(0.5);
        assert!(r.verify_cue(audio, "session", bad).is_err());
        for text in [
            BODY.replace(",duration=1.0}", "}"),
            BODY.replace(
                "duration=1.0}]",
                "duration=1.0},{target=\"Tower\",clip=\"Assets/Other.anim\",at=0.5,duration=0.2}]",
            ),
        ] {
            let (_dir, r) = fixture(&text);
            let mut bad = receipt(&r, source, None, Some(1.3));
            bad["clipDuration"] = json!(0.825);
            assert!(r.verify_cue(source, "session", bad).is_err());
        }
    }

    #[test]
    fn first_animation_trim_requires_the_source_length_and_an_exact_shorter_clip() {
        let text = BODY.replace("at=0.3,duration=1.0", "at=0.2998");
        let (_dir, r) = fixture(&text);
        let source = CueSource::Animation(0);
        let read = |time, length: Option<f64>, asset: Option<f64>| {
            let mut raw = receipt(&r, source, None, Some(time));
            raw["clipDuration"] = json!(length);
            raw["sourceDuration"] = json!(asset);
            r.verify_cue(source, "session", raw)
        };
        let trim = read(1.3, Some(0.75), Some(1.)).unwrap();
        assert_eq!((trim.original, trim.offset), (1.3, 0.2998));
        assert_eq!(trim.source_duration, Some(1.0));
        assert!(read(1.525, Some(0.75), Some(1.0)).is_ok());
        assert!(read(1.525, None, None).is_ok()); // A start-only read from a legacy bridge.
        for (length, asset) in [
            (Some(0.75), None),
            (None, Some(1.0)),
            (Some(0.75), Some(0.5)),
            (Some(0.75), Some(0.75)),
            (Some(0.75), Some(1e11)),
            (Some(0.049), Some(1.0)),
            (Some(0.5001), Some(1.0)),
        ] {
            assert!(read(1.525, length, asset).is_err());
        }
        // In a source-length clip a natural cap at the end is not a trim.
        assert!(read(3.5, Some(0.5), Some(2.)).is_err());
        let (_dir, r) = fixture(BODY);
        let mut claimed = receipt(&r, source, None, Some(1.3));
        claimed["clipDuration"] = json!(0.75);
        claimed["sourceDuration"] = json!(1.0);
        assert!(r.verify_cue(source, "session", claimed).is_err());
    }

    #[test]
    fn repeated_marker_across_shots_is_ambiguous() {
        let (_dir, r) = fixture(&BODY.replace(
            "duration=1.0004",
            "duration=1.0004\nsignals=[{name=\"line.HELLO\",at=0.4}]",
        ));
        assert!(r.cue_request(CueSource::Signal(1)).is_err());
    }
}
