//! Feedback for a verified Unity rig pose. The Editor session can change
//! between visits. The rig, saved sources and exact key must match.
use super::*;
use crate::app::editor::review_notes;
use serde::Serialize;
use std::path::PathBuf;

#[derive(Clone, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub(super) struct Identity {
    clip: String,
    guid: String,
    local_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    dependency: Option<String>,
    clip_sha: String,
    clip_meta_sha: String,
    scene: String,
    scene_sha: String,
    scene_meta_sha: String,
    rig: String,
    key: usize,
    time_bits: u64,
}

impl Identity {
    pub(super) fn new(report: &Report, pose: &Pose) -> Self {
        Self {
            clip: report.path.clone(),
            guid: report.guid.clone(),
            local_id: report.local_id.clone(),
            dependency: report.dependency.clone(),
            clip_sha: report.sha256.clone(),
            clip_meta_sha: report.metadata_sha256.clone(),
            scene: pose.target.scene.clone(),
            scene_sha: pose.scene_sha256.clone(),
            scene_meta_sha: pose.scene_metadata_sha256.clone(),
            rig: pose.target.rig.clone(),
            key: pose.key,
            time_bits: report.keys[pose.key].time.to_bits(),
        }
    }

    fn valid(&self) -> bool {
        let time = f64::from_bits(self.time_bits);
        let hex = |s: &str, length| s.len() == length && s.bytes().all(|b| b.is_ascii_hexdigit());
        let clip = self.clip.to_ascii_lowercase();
        let valid_clip = match &self.dependency {
            Some(dependency) => {
                (clip.ends_with(".fbx") || clip.ends_with(".glb"))
                    && hex(dependency, 32)
                    && dependency != "00000000000000000000000000000000"
            }
            None => clip.ends_with(".anim"),
        };
        self.key < 512
            && (0. ..=86400.0001).contains(&time)
            && self.clip.starts_with("Assets/")
            && valid_clip
            && self.clip.len() <= 2048
            && self.scene.starts_with("Assets/")
            && self.scene.ends_with(".unity")
            && self.scene.len() <= 2048
            && self.rig.starts_with("GlobalObjectId_V1-")
            && self.rig.len() <= 128
            && self.local_id.parse::<i64>().is_ok_and(|id| id != 0)
            && hex(&self.guid, 32)
            && [
                &self.clip_sha,
                &self.clip_meta_sha,
                &self.scene_sha,
                &self.scene_meta_sha,
            ]
            .into_iter()
            .all(|sha| hex(sha, 64))
    }

    fn path(&self, root: &Path) -> Result<PathBuf> {
        review_notes::path(root, ("unity-rig-pose-v1", &self.guid, &self.local_id))
            .context("Local pose notes storage is unavailable.")
    }

    pub(super) fn load(&self, root: &Path) -> Result<Option<String>> {
        ensure!(self.valid(), "Invalid Unity pose note identity.");
        Ok(review_notes::load(&self.path(root)?, Identity::valid)?
            .into_iter()
            .find(|note| note.key == *self)
            .map(|note| note.text))
    }

    fn store(self, root: &Path, previous: Option<&str>, replacement: Option<String>) -> Result<()> {
        let clip = fingerprints(root, Path::new(&self.clip))?;
        let scene = fingerprints(root, Path::new(&self.scene))?;
        ensure!(
            clip.clip == self.clip_sha
                && clip.meta == self.clip_meta_sha
                && scene.clip == self.scene_sha
                && scene.meta == self.scene_meta_sha,
            "The saved rig or clip changed. Sample the pose again."
        );
        review_notes::update(
            &self.path(root)?,
            self,
            previous,
            replacement,
            Identity::valid,
        )
    }
}

pub(super) struct Draft {
    pub identity: Identity,
    input: Entity<TextInput>,
    previous: Option<String>,
    message: Option<String>,
    saving: bool,
    writable: bool,
}

impl Draft {
    pub(super) fn saving(&self) -> bool {
        self.saving
    }

    pub(super) fn new(
        identity: Identity,
        recovered: Result<Option<String>>,
        cx: &mut Context<StudioApp>,
    ) -> Self {
        let writable = recovered.is_ok();
        let (previous, message) = match recovered {
            Ok(Some(note)) => (Some(note), Some("Local pose note restored.".into())),
            Ok(None) => (None, None),
            Err(error) => (None, Some(error.to_string())),
        };
        let input = cx.new(|cx| {
            let mut input = TextInput::new(cx, "Feedback for this exact key…", false);
            if let Some(text) = &previous {
                input.text.clone_from(text);
            }
            input
        });
        Self {
            identity,
            input,
            previous,
            message,
            saving: false,
            writable,
        }
    }

    pub(super) fn render(
        &self,
        peek: &Peek,
        editor: &Editor,
        pose: &Arc<Pose>,
        cx: &mut Context<StudioApp>,
    ) -> Div {
        let shown_pose = Arc::downgrade(pose);
        let save = self.writable && !self.saving;
        col()
            .flex_none()
            .when(self.writable, |panel| panel.child(self.input.clone()))
            .children(peek.tool_link(
                editor, "project-save-unity-pose-note", "Save pose note",
                "Save local feedback for this exact clip, rig and key. Clear the text and save to remove it.",
                cx, move |app, root, _, _, cx| app.save_unity_pose_note(root, &shown_pose, cx),
            ).filter(|_| save))
            .children(self.saving.then(|| label("Saving pose note…")))
            .children(self.message.as_ref().map(|message| label(message.clone())))
    }
}

impl StudioApp {
    fn save_unity_pose_note(
        &mut self,
        root: &Path,
        shown_pose: &std::sync::Weak<Pose>,
        cx: &mut Context<Self>,
    ) {
        let rig = Rig::selected(&self.editor);
        let Some(peek) = self.editor.project.peek.as_mut() else {
            return;
        };
        let selection = Arc::downgrade(&peek.request);
        let state = &mut peek.animation_keys.pose;
        let (Some(pose), Some(note)) = (state.result.as_ref(), state.note.as_mut()) else {
            return;
        };
        if !shown_pose.ptr_eq(&Arc::downgrade(pose))
            || Some(&pose.target) != rig.as_ref()
            || state.pending.is_some()
            || note.saving
            || !note.writable
        {
            return;
        }
        let text = note.input.read(cx).text.trim();
        let replacement = (!text.is_empty()).then(|| text.to_owned());
        if replacement
            .as_deref()
            .is_some_and(|text| !review_notes::valid_text(text))
        {
            note.message = Some("Enter a single line of up to 512 bytes.".into());
            cx.notify();
            return;
        }
        if replacement == note.previous {
            note.message = Some(
                if note.previous.is_some() {
                    "Pose note is already saved."
                } else {
                    "Enter feedback before saving."
                }
                .into(),
            );
            cx.notify();
            return;
        }
        let (identity, previous) = (note.identity.clone(), note.previous.clone());
        let (save_identity, save_text) = (identity.clone(), replacement.clone());
        let root = root.to_owned();
        note.saving = true;
        note.message = None;
        cx.spawn(async move |this, cx| {
            let saved = cx
                .background_executor()
                .spawn(async move { save_identity.store(&root, previous.as_deref(), save_text) })
                .await;
            let _ = this.update(cx, |app, cx| {
                if let Some(draft) = app
                    .editor
                    .project
                    .peek
                    .as_mut()
                    .filter(|peek| peek.current(&selection))
                    .and_then(|peek| peek.animation_keys.pose.note.as_mut())
                    .filter(|draft| draft.identity == identity && draft.saving)
                {
                    draft.saving = false;
                    draft.message = Some(match saved {
                        Ok(()) => {
                            draft.previous = replacement;
                            if draft.previous.is_some() {
                                "Pose note saved locally."
                            } else {
                                "Local pose note removed."
                            }
                            .into()
                        }
                        Err(error) => error.to_string(),
                    });
                    cx.notify();
                }
            });
        })
        .detach();
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn saved_feedback_requires_same_scene_clip_rig_and_exact_key() {
        let key = Identity {
            clip: "Assets/Contact.anim".into(),
            guid: "1".repeat(32),
            local_id: "7400000".into(),
            dependency: None,
            clip_sha: "a".repeat(64),
            clip_meta_sha: "b".repeat(64),
            scene: "Assets/Shot.unity".into(),
            scene_sha: "c".repeat(64),
            scene_meta_sha: "d".repeat(64),
            rig: "GlobalObjectId_V1-2-11111111111111111111111111111111-2-0".into(),
            key: 1,
            time_bits: 0.375f64.to_bits(),
        };
        let previous_format = serde_json::to_value(&key).unwrap();
        assert!(previous_format.get("dependency").is_none());
        assert!(serde_json::from_value::<Identity>(previous_format).unwrap() == key);
        let mut imported = key.clone();
        imported.clip = "Assets/Contact.glb".into();
        assert!(!imported.valid());
        imported.dependency = Some("1".repeat(32));
        assert!(imported.valid());
        let previous_import = imported.clone();
        imported.dependency = Some("2".repeat(32));
        assert!(imported.valid() && imported != previous_import);

        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("notes.json");
        review_notes::update(
            &path,
            key.clone(),
            None,
            Some("Check heel contact".into()),
            Identity::valid,
        )
        .unwrap();
        assert!(
            review_notes::update(
                &path,
                key.clone(),
                None,
                Some("Stale edit".into()),
                Identity::valid,
            )
            .is_err()
        );
        let stored = review_notes::load(&path, Identity::valid).unwrap();
        assert_eq!(
            &stored.iter().find(|note| note.key == key).unwrap().text,
            "Check heel contact"
        );
        let make_changes: [fn(&mut Identity); 6] = [
            |key| key.scene_sha = "e".repeat(64),
            |key| key.clip_sha = "e".repeat(64),
            |key| key.clip_meta_sha = "e".repeat(64),
            |key| key.rig.push('0'),
            |key| key.key += 1,
            |key| key.time_bits += 1,
        ];
        for change in make_changes {
            let mut different = key.clone();
            change(&mut different);
            assert!(different.valid() && stored.iter().all(|note| note.key != different));
        }
        review_notes::update(
            &path,
            key,
            Some("Check heel contact"),
            None,
            Identity::valid,
        )
        .unwrap();
        assert!(
            review_notes::load(&path, Identity::valid)
                .unwrap()
                .is_empty()
        );
    }
}
