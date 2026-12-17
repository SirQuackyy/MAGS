//! A saved Unity clip uses a blend-relative clock. Import position values
//! only when every source key and boundary hold can be reconstructed without
//! changing the shot's script clock. Never approximate or discard extra keys.
use super::*;
use crate::cutscene::{editable_camera_keys, keyframes, round3, CameraKey, ShotPlan};
use crate::editor_session::EditorSession;
use serde::Deserialize;

const UNSUPPORTED: &str =
    "Unity key times or boundary holds differ. Only matching XYZ positions can be imported.";

#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CameraValues {
    pub epoch: String,
    pub revision: String,
    pub scene_path: String,
    pub plan_sha256: String,
    pub shot: String,
    /// After validation these are the original shot-local times, not the
    /// quantized clip times or additional pre-roll keys returned by Unity.
    pub keys: Vec<CameraKey>,
}

fn restore(script: &str, shot: &ShotPlan, clip: &[CameraKey]) -> Result<Vec<CameraKey>> {
    let mut parsed = parse(script)?;
    let mut keys = editable_camera_keys(&parsed, shot.index)?;
    let source = &mut parsed.shots[shot.index];
    ensure!(
        source.id == shot.id
            && clip.len() == shot.camera.keys.len()
            && clip.iter().zip(&shot.camera.keys).all(|(a, b)| a.t == b.t)
            && !keys.is_empty(),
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
    for (key, sample) in keys.iter_mut().zip(samples) {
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
                    "shot": shot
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
}
