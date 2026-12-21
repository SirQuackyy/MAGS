//! A saved Unity clip uses a blend-relative clock. Reconstruct the exact
//! source keys and holds before importing XYZ or synchronized interior times.
//! Never approximate times, move a cut or discard extra artist keys.
use super::*;
use crate::cutscene::{
    editable_camera_keys, keyframes, round3, CameraInterpolation, CameraKey, ShotPlan,
};
use crate::editor_session::EditorSession;
use serde::Deserialize;

const UNSUPPORTED: &str =
    "Keep the clip endpoints, boundary holds and key count unchanged. Use whole milliseconds for XYZ times.";

/// Read-only classification of all saved position channels. Unavailable
/// is reserved for legacy replies. Unknown future values fail closed.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum CameraCurveRead {
    #[default]
    #[serde(skip)]
    Unavailable,
    Auto,
    Linear,
    Hold,
    Custom,
}

impl CameraCurveRead {
    pub fn interpolation(self) -> Option<CameraInterpolation> {
        match self {
            Self::Auto => Some(CameraInterpolation::Auto),
            Self::Linear => Some(CameraInterpolation::Linear),
            Self::Hold => Some(CameraInterpolation::Hold),
            Self::Custom | Self::Unavailable => None,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CameraValues {
    pub epoch: String,
    pub revision: String,
    pub scene_path: String,
    pub plan_sha256: String,
    pub shot: String,
    #[serde(default)]
    pub position_curve: CameraCurveRead,
    /// Shot-local values with changed times translated from the blend clock.
    /// Untouched keys retain exact source precision. Generated holds are omitted.
    pub keys: Vec<CameraKey>,
}

fn restore(script: &str, shot: &ShotPlan, clip: &[CameraKey]) -> Result<Vec<CameraKey>> {
    let mut parsed = parse(script)?;
    let mut keys = editable_camera_keys(&parsed, shot.index)?;
    let source = &mut parsed.shots[shot.index];
    ensure!(
        source.id == shot.id
            && clip.len() == shot.camera.keys.len()
            && !keys.is_empty()
            && clip.len() >= 2
            && clip[0].t == shot.camera.keys[0].t
            && clip.last().unwrap().t == shot.camera.keys.last().unwrap().t
            && clip.iter().all(|k| k.t.is_finite() && k.t == round3(k.t))
            && clip.windows(2).all(|w| w[0].t < w[1].t),
        UNSUPPORTED
    );
    // A preset in a blend can move during pre-roll. Turning it into
    // shot-local authored keys would silently insert a new hold.
    ensure!(
        shot.project_camera_keys(&keys, source.duration)? == shot.camera.keys,
        "This procedural move has different blend timing. Edit its keys in Unity."
    );
    let first = usize::from(shot.start > shot.clip_start || round3(keys[0].t) > 0.);
    let samples = clip.get(first..first + keys.len()).context(UNSUPPORTED)?;
    let lead = round3(shot.start - shot.clip_start);
    for (i, (key, sample)) in keys.iter_mut().zip(samples).enumerate() {
        if sample.t != shot.camera.keys[first + i].t {
            // Only a changed source time adopts Unity's millisecond clock.
            // Negative pre-roll and collisions fail validation. Reprojection
            // below proves the result did not insert or remove a boundary hold.
            ensure!(sample.t >= lead, UNSUPPORTED);
            key.t = round3(sample.t - lead);
        }
        key.offset = sample.offset;
    }
    source.camera_keys = keys.clone();
    keyframes::validate_keys(source)?;
    ensure!(
        shot.project_camera_keys(&keys, source.duration)? == clip,
        UNSUPPORTED
    );
    Ok(keys)
}

impl ReviewedCutscene {
    fn verify_camera_values(
        &self,
        index: usize,
        epoch: &str,
        result: Value,
    ) -> Result<CameraValues> {
        let shot = self.plan.shots.get(index).context(STALE)?;
        let mut snapshot: CameraValues = serde_json::from_value(result)
            .context("Unity returned an incomplete camera inspection.")?;
        ensure!(
            !epoch.is_empty()
                && snapshot.epoch == epoch
                && snapshot.shot == shot.id
                && snapshot.plan_sha256 == plan_digest(&self.plan)?
                && snapshot.revision.len() == 64
                && snapshot
                    .revision
                    .bytes()
                    .all(|b| b.is_ascii_digit() || matches!(b, b'a'..=b'f'))
                && snapshot.scene_path.len() <= 512
                && snapshot.scene_path.ends_with(".unity")
                && !snapshot.scene_path.contains([':', '#'])
                && !snapshot.scene_path.chars().any(char::is_control)
                && self
                    .plan
                    .scene
                    .as_deref()
                    .is_none_or(|s| s == snapshot.scene_path),
            "The Editor, scene or camera source changed. Read the shot again."
        );
        check_destination(&self.root, &snapshot.scene_path)?;
        snapshot.keys = restore(&self.bytes, shot, &snapshot.keys)?;
        Ok(snapshot)
    }

    /// Local, read-only and attached only. Re-run and compare the complete
    /// result before accepting a previously reviewed candidate.
    pub async fn camera_values(&self, index: usize) -> Result<CameraValues> {
        let shot = self.plan.shots.get(index).context(STALE)?;
        restore(&self.bytes, shot, &shot.camera.keys)?;
        let editor = EditorSession::attach(&self.root)
            .await
            .context("Open the project in Unity to read saved camera keys.")?;
        ensure!(
            editor.supports("cutscene_camera_read"),
            "Update AgentBridge to read camera keys, or edit the positions manually."
        );
        let epoch = editor
            .epoch
            .as_deref()
            .filter(|e| !e.is_empty())
            .context("Reconnect to the attached Unity Editor before reading camera keys.")?;
        ensure!(
            !editor.validate()?.is_playing,
            "Stop Play Mode to read camera keys."
        );
        self.check_dispatch(&self.root, || Ok(()))?;
        let result = editor
            .request(
                "cutscene_camera_read",
                json!({
                    "scenePath": self.plan.scene, "root": self.plan.root_name,
                    "timelinePath": self.plan.timeline_path, "planSha256": plan_digest(&self.plan)?,
                    "shot": shot, "readKeyTimes": true, "readInterpolation": true
                }),
            )
            .await?;
        ensure!(
            !editor.validate()?.is_playing,
            "Play Mode changed. Read the shot again."
        );
        self.check_dispatch(&self.root, || Ok(()))?;
        self.verify_camera_values(index, epoch, result)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const BODY: &str = r#"name="Arrival"
scene="Assets/Pier.unity"
[[shot]]
id="first"
duration=2.0
subject="Lamp"
[[shot]]
id="close"
duration=3.0
subject="Lamp"
blend=0.4
camera_keys=[{t=0.117234,offset=[0,1,2]},{t=2.25,offset=[4,1,2]}]
camera_interpolation="linear"
"#;

    fn fixture() -> (tempfile::TempDir, ReviewedCutscene, Value) {
        let dir = tempfile::tempdir().unwrap();
        fs::create_dir_all(dir.path().join(SCRIPTS_DIR)).unwrap();
        fs::create_dir_all(dir.path().join("Assets")).unwrap();
        fs::write(dir.path().join("Design/cutscenes/Arrival.toml"), BODY).unwrap();
        let r = ReviewedCutscene::named(dir.path(), "Arrival").unwrap();
        let receipt = json!({
            "epoch":"editor", "scenePath":"Assets/Pier.unity", "shot":"close",
            "planSha256":plan_digest(r.plan()).unwrap(), "revision":"a".repeat(64),
            "keys":r.plan.shots[1].camera.keys
        });
        (dir, r, receipt)
    }

    #[test]
    fn retains_submillisecond_source_times_and_requires_consistent_blend_and_end_holds() {
        let (_dir, r, mut receipt) = fixture();
        assert_eq!(receipt["keys"].as_array().unwrap().len(), 4);
        for i in [0, 1] {
            receipt["keys"][i]["offset"][1] = json!(8.);
        }
        let snapshot = r
            .verify_camera_values(1, "editor", receipt.clone())
            .unwrap();
        assert_eq!(snapshot.keys.len(), 2);
        assert_eq!(
            snapshot.keys[0],
            CameraKey {
                t: 0.117234,
                offset: [0., 8., 2.]
            }
        );
        assert_eq!(snapshot.keys[1].t, 2.25);
        for i in [0, 3] {
            let mut bad = receipt.clone();
            bad["keys"][i]["offset"][0] = json!(9.);
            assert!(r.verify_camera_values(1, "editor", bad).is_err());
        }
    }

    #[test]
    fn rejects_wrong_session_plan_scene_shot_nonuniform_timing_and_invalid_values() {
        let (_dir, r, receipt) = fixture();
        assert!(r
            .verify_camera_values(0, "editor", receipt.clone())
            .is_err());
        assert!(r.verify_camera_values(1, "later", receipt.clone()).is_err());
        for (field, value) in [
            ("scenePath", json!("Assets/Dock.unity")),
            ("revision", json!("")),
            ("planSha256", json!("b".repeat(64))),
            ("keys", json!([])),
        ] {
            let mut bad = receipt.clone();
            bad[field] = value;
            assert!(r.verify_camera_values(1, "editor", bad).is_err());
        }
        let mut bad = receipt.clone();
        bad["keys"][1]["t"] = json!(0.5171);
        assert!(r.verify_camera_values(1, "editor", bad).is_err());
        let mut bad = receipt;
        for i in [0, 1] {
            bad["keys"][i]["offset"][0] = json!(1001.);
        }
        assert!(r.verify_camera_values(1, "editor", bad).is_err());
    }

    #[test]
    fn retimed_clip_keys_recover_local_time_without_quantizing_the_untouched_key() {
        let (_dir, r, mut data) = fixture();
        data["keys"][2]["t"] = json!(1.775);
        let read = r.verify_camera_values(1, "editor", data.clone()).unwrap();
        assert_eq!(read.keys[0].t, 0.117234);
        assert_eq!(read.keys[1].t, 1.375);
        let projected = r.plan.shots[1].project_camera_keys(&read.keys, 3.).unwrap();
        assert_eq!(serde_json::to_value(projected).unwrap(), data["keys"]);
        for (i, t) in [(0, 0.01), (1, 0.399), (2, 0.518), (2, 1.7751), (3, 3.3)] {
            let mut bad = data.clone();
            bad["keys"][i]["t"] = json!(t);
            assert!(
                r.verify_camera_values(1, "editor", bad).is_err(),
                "{i}: {t}"
            );
        }
    }

    #[test]
    fn key_retime_cannot_drop_a_hold_even_when_its_neighbor_has_the_same_position() {
        let (_dir, r, mut data) = fixture();
        data["keys"][1]["t"] = json!(0.400);
        let read = r.verify_camera_values(1, "editor", data.clone()).unwrap();
        assert_eq!(read.keys[0].t, 0.);
        data["keys"][2]["t"] = json!(3.4);
        assert!(r.verify_camera_values(1, "editor", data).is_err());
    }

    #[test]
    fn procedural_motion_is_importable_only_when_the_authored_clock_would_be_identical() {
        let text = BODY.split("camera_keys=").next().unwrap();
        let p = plan(&parse(text).unwrap(), "Arrival").unwrap();
        let first = &p.shots[0];
        assert_eq!(
            restore(text, first, &first.camera.keys).unwrap(),
            first.camera.keys
        );
        let last = &p.shots[1];
        assert!(restore(text, last, &last.camera.keys).is_err());
    }

    #[test]
    fn uniform_curve_receipts_are_distinct_from_custom_and_legacy_replies() {
        let (_dir, r, origin) = fixture();
        let legacy = r.verify_camera_values(1, "editor", origin.clone()).unwrap();
        assert_eq!(legacy.position_curve, CameraCurveRead::Unavailable);
        for (wire, expected) in [
            ("hold", Some(CameraInterpolation::Hold)),
            ("linear", Some(CameraInterpolation::Linear)),
            ("auto", Some(CameraInterpolation::Auto)),
            ("custom", None),
        ] {
            let mut receipt = origin.clone();
            receipt["positionCurve"] = json!(wire);
            let candidate = r.verify_camera_values(1, "editor", receipt).unwrap();
            assert_eq!(candidate.keys, legacy.keys);
            assert_eq!(candidate.position_curve.interpolation(), expected);
            assert_ne!(candidate, legacy);
        }
        for invalid in [
            Value::Null,
            json!(false),
            json!("unavailable"),
            json!("Linear"),
            json!(["hold"]),
        ] {
            let mut bad = origin.clone();
            bad["positionCurve"] = invalid;
            assert!(r.verify_camera_values(1, "editor", bad).is_err());
        }
    }
}
