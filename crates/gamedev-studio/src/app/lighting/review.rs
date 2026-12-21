//! The previous RenderSettings live only in the Editor that applied the
//! preset. A late callback or an old bridge never supplies writable settings.
use super::*;
use anyhow::{ensure, Context as _};
use studio_core::editor_session::EditorSession;

const APPLY: &str = "lighting_apply_reviewed";
const RESTORE: &str = "lighting_restore_reviewed";

#[derive(Clone, Debug)]
pub(super) struct Review {
    epoch: String,
    scene: String,
    ticket: String,
    settings: Value,
}

fn ticket(v: &Value) -> Result<String> {
    let t = v.as_str().context("No lighting receipt returned.")?;
    ensure!(
        t.len() == 32
            && t.bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)),
        "Invalid lighting receipt."
    );
    Ok(t.to_owned())
}

impl Review {
    fn start(epoch: &str, v: &Value) -> Result<Self> {
        let scene = v["scene"].as_str().context("No matching scene.")?;
        ensure!(
            !epoch.is_empty()
                && v["epoch"] == epoch
                && v["settings"].is_object()
                && v["settings"]["ambientMode"].is_string()
                && v["settings"]["fog"].is_boolean()
                && v["settings"]["reflectionIntensity"].is_number()
                && scene.starts_with("Assets/")
                && scene.ends_with(".unity")
                && !scene.contains(['\\', ':'])
                && scene.split('/').all(|p| !matches!(p, "" | "." | "..")),
            "Scene changed. Inspect Unity before applying the preset."
        );
        Ok(Self {
            epoch: epoch.into(),
            scene: scene.into(),
            ticket: ticket(&v["ticket"])?,
            settings: v["settings"].clone(),
        })
    }

    fn matches(&self, v: &Value) -> bool {
        v["epoch"] == self.epoch && v["scene"] == self.scene && v["ticket"] == self.ticket
    }

    fn applied(self, v: &Value) -> Result<Self> {
        ensure!(
            self.matches(v) && v["saved"] == true,
            "Save unconfirmed. Check Unity before continuing."
        );
        let next = ticket(&v["restoreTicket"])?;
        ensure!(next != self.ticket, "The restore receipt is missing.");
        Ok(Self {
            ticket: next,
            ..self
        })
    }

    fn restored(&self, v: &Value) -> Result<()> {
        ensure!(
            self.matches(v)
                && v["saved"] == false
                && v["restored"] == true
                && self.settings == v["settings"],
            "Restore unconfirmed. Check the scene in Unity."
        );
        Ok(())
    }

    pub(super) async fn restore(self, root: PathBuf) -> Result<()> {
        let editor = EditorSession::attach(&root).await?;
        ensure!(
            editor.supports(RESTORE) && editor.epoch.as_ref() == Some(&self.epoch),
            "The Editor changed. Inspect the open scene in Unity."
        );
        let v = editor
            .request(RESTORE, json!({"ticket": self.ticket}))
            .await?;
        self.restored(&v)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum RendererPost {
    Assigned,
    Missing,
    TileOnly,
    Unknown,
}

impl RendererPost {
    fn read(frame: &Value) -> Self {
        match frame["rendererPostData"].as_str() {
            Some("assigned") => Self::Assigned,
            Some("missing") => Self::Missing,
            Some("tileOnly") => Self::TileOnly,
            _ => Self::Unknown,
        }
    }
}

pub(super) struct Matched {
    pub frames: (image::RgbaImage, image::RgbaImage),
    pub view: String,
    pub selected: bool,
    pub source_post: [bool; 2],
    pub renderer_post: [RendererPost; 2],
}

pub(super) struct Output {
    pub matched: Option<Matched>,
    pub frames: Option<(image::RgbaImage, image::RgbaImage)>,
    pub after: Option<Value>,
    pub result: Value,
    pub restore: Option<Review>,
}

// Older peers would edit an existing profile in place. Allow their
// explicit fresh-preset path only, and recheck directly before dispatch.
fn legacy_profile_guard(root: &Path, plan: &Value) -> Result<()> {
    if plan["volume"]["enabled"] == false {
        return Ok(());
    }
    let path = plan["volume"]["profilePath"]
        .as_str()
        .context("Missing volume profile.")?;
    let name = path
        .strip_prefix("Assets/_Project/Lighting/")
        .context("Unexpected lighting directory.")?;
    ensure!(
        !name.contains(['/', '\\', ':']) && name.ends_with("_Volume.asset"),
        "Invalid lighting profile."
    );
    let mut dir = root.canonicalize()?;
    for part in ["Assets", "_Project", "Lighting"] {
        dir.push(part);
        match dir.symlink_metadata() {
            Ok(m) => ensure!(
                m.is_dir() && dir.canonicalize()? == dir,
                "Linked lighting directory."
            ),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
            Err(e) => return Err(e.into()),
        }
    }
    for asset in [dir.join(name), dir.join(format!("{name}.meta"))] {
        ensure!(
            matches!(asset.symlink_metadata(), Err(e) if e.kind() == std::io::ErrorKind::NotFound),
            "This bridge cannot isolate an existing profile. Save a new preset name or refresh AgentBridge."
        );
    }
    Ok(())
}

fn pair_identity(initial: &Review, before: &Value, applied: &Review, after: &Value) -> Result<()> {
    let camera = before["camera"].as_str().context("Missing camera.")?;
    ensure!(
        initial.matches(before)
            && applied.matches(after)
            && initial.epoch == applied.epoch
            && initial.scene == applied.scene
            && initial.ticket != applied.ticket
            && before["side"] == "before"
            && after["side"] == "after"
            && before.get("path").is_none()
            && after.get("path").is_none()
            && study::hex(camera, 64)
            && after["camera"] == camera,
        "Lighting camera or scene changed."
    );
    Ok(())
}

fn verified_pair(
    root: &Path,
    initial: &Review,
    before: &Value,
    applied: &Review,
    after: &Value,
) -> Result<(image::RgbaImage, image::RgbaImage)> {
    pair_identity(initial, before, applied, after)?;
    Ok((
        study::verified_png(
            root,
            &initial.ticket,
            "before",
            before["sha256"].as_str().unwrap_or(""),
        )?,
        study::verified_png(
            root,
            &applied.ticket,
            "after",
            after["sha256"].as_str().unwrap_or(""),
        )?,
    ))
}

// Only offer a fixed-exposure comparison alongside a verified as-applied
// pair. Never infer camera equivalence from display names or image size.
fn verified_matched(
    root: &Path,
    initial: &Review,
    before: &Value,
    applied: &Review,
    after: &Value,
) -> Result<Matched> {
    pair_identity(initial, before, applied, after)?;
    let a = &before["matched"];
    let b = &after["matched"];
    let view = a["view"].as_str().context("Missing camera name.")?;
    let selected = a["selected"].as_bool().context("Missing camera origin.")?;
    ensure!(
        !view.trim().is_empty()
            && view.len() <= 512
            && !view.chars().any(char::is_control)
            && b["view"] == view
            && b["selected"] == selected
            && study::hex(a["projection"].as_str().unwrap_or(""), 64)
            && b["projection"] == a["projection"],
        "Matched camera or projection changed."
    );
    for frame in [a, b] {
        ensure!(
            frame["version"].as_u64() == Some(1)
                && frame["pipeline"] == "URP"
                && frame["camera"] == before["camera"]
                && frame["postProcessing"] == false
                && frame["postExposure"].as_i64() == Some(0)
                && frame.get("path").is_none(),
            "No verified fixed-exposure view."
        );
    }
    let source_post = [
        a["sourcePost"]
            .as_bool()
            .context("Missing source effects.")?,
        b["sourcePost"]
            .as_bool()
            .context("Missing result effects.")?,
    ];
    Ok(Matched {
        view: view.to_owned(),
        selected,
        source_post,
        renderer_post: [RendererPost::read(a), RendererPost::read(b)],
        frames: (
            study::verified_png(
                root,
                &initial.ticket,
                "fixed-before",
                a["sha256"].as_str().unwrap_or(""),
            )?,
            study::verified_png(
                root,
                &applied.ticket,
                "fixed-after",
                b["sha256"].as_str().unwrap_or(""),
            )?,
        ),
    })
}

// Preserve the exact request shape of older attached bridges.
fn frame_request(side: &str, ticket: &str, fixed: bool) -> Value {
    let mut v = json!({"reviewFrame":side,"ticket":ticket});
    if fixed {
        v["includeMatchedExposure"] = json!(true);
    }
    v
}

// Protocol-1 still provides its light list. Never use its image paths.
async fn legacy_audit(editor: &EditorSession, result: &Value) -> Option<Value> {
    let v = editor
        .request(
            "lighting_snapshot",
            json!({"views":1,"size":256,"label":"audit"}),
        )
        .await
        .ok()?;
    (result["scene"].is_string() && v["scene"] == result["scene"]).then_some(v)
}

pub(super) async fn apply(root: &Path, mut plan: Value) -> Result<Output> {
    let editor = EditorSession::attach(root).await?;
    plan["save"] = json!(true);
    let review = if editor.supports(APPLY) || editor.supports(RESTORE) {
        ensure!(
            editor.supports(APPLY) && editor.supports(RESTORE),
            "Incomplete lighting bridge. Refresh Unity."
        );
        let epoch = editor
            .epoch
            .as_deref()
            .context("Reconnect Unity before applying.")?;
        let v = editor
            .request("lighting_snapshot", json!({"reviewPlan":plan}))
            .await?;
        Some((
            Review::start(epoch, &v)?,
            v["isolatedProfiles"] == true,
            v["matchedExposureVersion"].as_u64() == Some(1),
        ))
    } else {
        None
    };
    if let Some((review, isolated, fixed)) = review {
        let before = if isolated {
            editor
                .request(
                    "lighting_snapshot",
                    frame_request("before", &review.ticket, fixed),
                )
                .await
                .ok()
        } else {
            legacy_profile_guard(root, &plan)?;
            None
        };
        if let Some(frame) = &before {
            ensure!(
                review.matches(frame),
                "The active scene or lighting receipt changed before Apply."
            );
        }
        let result = editor
            .request(APPLY, json!({"ticket":review.ticket}))
            .await?;
        let restore = review.clone().applied(&result)?;
        // No failure after a confirmed save can consume the restore receipt.
        let after = if isolated {
            editor
                .request(
                    "lighting_snapshot",
                    frame_request("after", &restore.ticket, fixed),
                )
                .await
                .ok()
                .filter(|v| restore.matches(v))
        } else {
            legacy_audit(&editor, &result).await
        };
        let frames = before
            .as_ref()
            .zip(after.as_ref())
            .and_then(|(a, b)| verified_pair(root, &review, a, &restore, b).ok());
        let matched = before
            .as_ref()
            .zip(after.as_ref())
            .filter(|_| fixed && frames.is_some())
            .and_then(|(a, b)| verified_matched(root, &review, a, &restore, b).ok());
        return Ok(Output {
            frames,
            matched,
            after,
            result,
            restore: Some(restore),
        });
    }
    // Legacy peers have no verified screenshot or restore receipt.
    legacy_profile_guard(root, &plan)?;
    let result = editor.request("lighting_apply", plan).await?;
    ensure!(
        result["saved"] == true,
        "Scene save unconfirmed. Check Unity before continuing."
    );
    Ok(Output {
        matched: None,
        frames: None,
        after: legacy_audit(&editor, &result).await,
        result,
        restore: None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn renderer_state_is_never_inferred_from_the_camera_flag_or_unknown_values() {
        for (value, expected) in [
            (json!("assigned"), RendererPost::Assigned),
            (json!("missing"), RendererPost::Missing),
            (json!("tileOnly"), RendererPost::TileOnly),
            (json!(true), RendererPost::Unknown),
            (json!("new-mode"), RendererPost::Unknown),
            (Value::Null, RendererPost::Unknown),
        ] {
            for enabled in [true, false] {
                let v = json!({"sourcePost": enabled, "rendererPostData":value});
                assert_eq!(RendererPost::read(&v), expected);
            }
        }
    }

    #[test]
    fn old_peers_cannot_overwrite_a_profile_or_its_metadata() {
        let project = tempfile::tempdir().unwrap();
        let root = project.path();
        let rel = "Assets/_Project/Lighting/Night_Volume.asset";
        let mut plan = json!({"volume":{"enabled":true,"profilePath":rel}});
        legacy_profile_guard(root, &plan).unwrap();
        let file = root.join(rel);
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        legacy_profile_guard(root, &plan).unwrap();
        std::fs::write(root.join(format!("{rel}.meta")), "old metadata").unwrap();
        assert!(legacy_profile_guard(root, &plan).is_err());
        std::fs::remove_file(root.join(format!("{rel}.meta"))).unwrap();
        std::fs::write(&file, "existing").unwrap();
        assert!(legacy_profile_guard(root, &plan).is_err());
        assert_eq!(std::fs::read(&file).unwrap(), b"existing");
        plan["volume"]["profilePath"] = json!("Assets/_Project/Lighting/../Other_Volume.asset");
        assert!(legacy_profile_guard(root, &plan).is_err());
        plan["volume"]["enabled"] = json!(false);
        legacy_profile_guard(root, &plan).unwrap();
    }

    #[test]
    fn legacy_snapshot_shape_is_unchanged_without_a_matched_exposure_capability() {
        let mut v = json!({"reviewFrame":"before","ticket":"q"});
        assert_eq!(frame_request("before", "q", false), v);
        v["includeMatchedExposure"] = json!(true);
        assert_eq!(frame_request("before", "q", true), v);
    }

    #[test]
    fn verified_frames_bind_both_actions_scene_and_camera_and_cannot_consume_restore() {
        let project = tempfile::tempdir().unwrap();
        let root = project.path();
        let dir = root.join("Library/AgentBridge/shots");
        std::fs::create_dir_all(&dir).unwrap();
        let v = json!({"epoch":"e","scene":"Assets/Level.unity","ticket":"a".repeat(32),
            "restoreTicket":"b".repeat(32),"saved":true,
            "settings":{"ambientMode":"Trilight","fog":true,"reflectionIntensity":0.5}});
        let review = Review::start("e", &v).unwrap();
        let restore = review.clone().applied(&v).unwrap();
        let make = |r: &Review, side: &str, gray: u8| {
            let path = dir.join(format!("{}-{side}.png", r.ticket));
            image::RgbaImage::from_pixel(960, 540, image::Rgba([gray, gray, gray, 255]))
                .save(&path)
                .unwrap();
            json!({"epoch":r.epoch,"scene":r.scene,"ticket":r.ticket,"side":side,"camera":"f".repeat(64),
                "sha256":studio_core::golden::sha256_hex(&std::fs::read(&path).unwrap())})
        };
        let mut before = make(&review, "before", 15);
        let mut after = make(&restore, "after", 240);
        let read = |a: &Value, b: &Value| verified_pair(root, &review, a, &restore, b);
        let (a, b) = read(&before, &after).unwrap();
        assert_eq!((a[(0, 0)][0], b[(0, 0)][0]), (15, 240));
        for (field, value) in [
            ("side", json!("before")),
            ("ticket", json!(review.ticket)),
            ("epoch", json!("other")),
            ("scene", json!("Assets/Another.unity")),
            ("camera", json!("e".repeat(64))),
            ("sha256", before["sha256"].clone()),
        ] {
            let mut modified = after.clone();
            modified[field] = value;
            assert!(read(&before, &modified).is_err());
        }
        let fixed = |a: &Value, b: &Value| verified_matched(root, &review, a, &restore, b);
        assert!(fixed(&before, &after).is_err());
        let view = |frame: Value, post: bool| {
            json!({"version":1,"pipeline":"URP",
            "camera":frame["camera"],"projection":"4".repeat(64),"postProcessing":false,
            "postExposure":0,"selected":true,"view":"Harbour/Camera","sourcePost":post,
            "sha256":frame["sha256"]})
        };
        before["matched"] = view(make(&review, "fixed-before", 15), false);
        after["matched"] = view(make(&restore, "fixed-after", 120), true);
        let verified = fixed(&before, &after).unwrap();
        assert_eq!(verified.source_post, [false, true]);
        assert_eq!(verified.renderer_post, [RendererPost::Unknown; 2]);
        before["matched"]["rendererPostData"] = json!("assigned");
        after["matched"]["rendererPostData"] = json!("missing");
        let no_post = fixed(&before, &after).unwrap();
        assert_eq!(no_post.source_post, [false, true]);
        assert_eq!(
            no_post.renderer_post,
            [RendererPost::Assigned, RendererPost::Missing]
        );
        assert!(verified.selected);
        assert_eq!(verified.view, "Harbour/Camera");
        assert_eq!(verified.frames.0[(0, 0)][0], 15);
        assert_eq!(verified.frames.1[(0, 0)][0], 120);
        for (field, value) in [
            ("version", json!(2)),
            ("pipeline", json!("HDRP")),
            ("view", json!("Other camera")),
            ("camera", json!("e".repeat(64))),
            ("projection", json!("5".repeat(64))),
            ("postProcessing", json!(true)),
            ("postExposure", json!(1)),
            ("selected", json!(false)),
            ("sourcePost", Value::Null),
            ("path", json!("secret.png")),
            ("sha256", after["sha256"].clone()),
        ] {
            let mut modified = after.clone();
            modified["matched"][field] = value;
            assert!(fixed(&before, &modified).is_err(), "{field}");
        }
        std::fs::write(
            dir.join(format!("{}-fixed-after.png", restore.ticket)),
            b"changed",
        )
        .unwrap();
        assert!(fixed(&before, &after).is_err());
        assert!(read(&before, &after).is_ok());
        std::fs::write(
            dir.join(format!("{}-after.png", restore.ticket)),
            b"changed",
        )
        .unwrap();
        assert!(read(&before, &after).is_err());
        assert_eq!(b[(0, 0)][0], 240);
        let reply = json!({"ticket":restore.ticket,"scene":restore.scene,"epoch":restore.epoch,
            "restored":true,"saved":false,"settings":restore.settings});
        restore.restored(&reply).unwrap();
    }

    #[test]
    fn rollback_binds_the_originating_epoch_scene_and_two_distinct_receipts() {
        let mut v = json!({"epoch":"e","scene":"Assets/Level.unity","ticket":"a".repeat(32),
            "restoreTicket":"b".repeat(32),"saved":true,
            "settings":{"ambientMode":"Trilight","fog":true,"reflectionIntensity":0.1234567}});
        let review = Review::start("e", &v).unwrap();
        assert!(Review::start("another", &v).is_err());
        let restore = review.clone().applied(&v).unwrap();
        for (field, value) in [
            ("ticket", json!("b".repeat(32))),
            ("scene", json!("Assets/Other.unity")),
            ("epoch", json!("other")),
            ("saved", json!(false)),
            ("restoreTicket", json!("a".repeat(32))),
            ("restoreTicket", Value::Null),
        ] {
            let mut changed = v.clone();
            changed[field] = value;
            assert!(review.clone().applied(&changed).is_err());
        }
        v["restored"] = json!(true);
        v["saved"] = json!(false);
        assert!(restore.restored(&v).is_err());
        v["ticket"] = v["restoreTicket"].clone();
        restore.restored(&v).unwrap();
        v["settings"]["reflectionIntensity"] = json!(0.1235);
        assert!(restore.restored(&v).is_err());
        v["settings"]["reflectionIntensity"] = json!(0.1234567);
        v["saved"] = json!(true);
        assert!(restore.restored(&v).is_err());
    }
}
