//! A script name can resolve to a different document between review and
//! publication. Keep one immutable plan, and only use later reads as guards.
use super::{find, list, parse, plan, plan_digest, preview_times, CutscenePlan, SCRIPTS_DIR};
use crate::unity::{CallOptions, UnityBridge};
use anyhow::{ensure, Context, Result};
use serde_json::{json, Value};
use std::{
    fs,
    path::{Path, PathBuf},
    sync::Arc,
};

mod camera_values;
mod cue_values;
pub use cue_values::{CueReview, CueSource, CueValues};
pub use camera_values::{CameraCurveRead, CameraValues};

const STALE: &str = "The saved cutscene changed. Refresh and review it before continuing.";

pub struct ReviewedCutscene {
    root: PathBuf,
    rel: String,
    lookup: String,
    bytes: Arc<str>,
    plan: CutscenePlan,
}

fn local_file(root: &Path, rel: &str) -> Result<PathBuf> {
    let name = Path::new(rel)
        .file_name()
        .and_then(|n| n.to_str())
        .context(STALE)?;
    ensure!(
        rel == format!("{SCRIPTS_DIR}/{name}")
            && !name.starts_with('.')
            && (name.ends_with(".toml") || name.ends_with(".md")),
        "Choose a saved script directly under Design/cutscenes."
    );
    let file = root.join(rel);
    ensure!(
        file.is_file() && file.canonicalize()? == file,
        "Choose an unlinked cutscene script."
    );
    Ok(file)
}

// Scene and generated output paths come from both script and tool inputs.
// Reject linked destinations, including a dangling link in a not-yet-created
// output tree. Unity interprets these as AssetDatabase paths in this project.
fn check_destination(root: &Path, rel: &str) -> Result<()> {
    ensure!(
        rel.starts_with("Assets/")
            && !rel.contains('\\')
            && rel.split('/').all(|part| !matches!(part, "" | "." | "..")),
        "Choose a Timeline destination under Assets."
    );
    let (_, normalized) = crate::guard::resolve_in_root(root, rel)?;
    let mut path = root.to_owned();
    ensure!(
        normalized == rel
            && rel.split('/').all(|part| {
                path.push(part);
                !path.is_symlink()
            }),
        "Choose an unlinked Timeline destination inside this project."
    );
    Ok(())
}

impl ReviewedCutscene {
    /// Bind a desktop action to the document shown, including source comments,
    /// file extension and fallback name. Never plan from a refreshed index.
    pub fn new(root: &Path, rel: &str, bytes: Arc<str>, lookup: &str) -> Result<Self> {
        let root = root.canonicalize()?;
        let file = local_file(&root, rel)?;
        let stem = file.file_stem().and_then(|s| s.to_str()).context(STALE)?;
        let plan = plan(&parse(&bytes)?, stem)?;
        ensure!(lookup == plan.name || lookup == stem, STALE);
        let reviewed = Self {
            root,
            rel: rel.into(),
            lookup: lookup.into(),
            bytes,
            plan,
        };
        reviewed.check_dispatch(&reviewed.root, || Ok(()))?;
        Ok(reviewed)
    }

    pub fn named(root: &Path, name: &str) -> Result<Self> {
        let entry = find(root, name)?;
        let path = local_file(&root.canonicalize()?, &entry.path)?;
        let bytes = fs::read_to_string(path)?;
        ensure!(entry.script.as_ref() == Some(&parse(&bytes)?), STALE);
        Self::new(root, &entry.path, bytes.into(), name)
    }

    pub fn plan(&self) -> &CutscenePlan {
        &self.plan
    }

    pub(super) fn check_dispatch(
        &self,
        root: &Path,
        owner: impl FnOnce() -> Result<()>,
    ) -> Result<()> {
        owner()?;
        ensure!(root.canonicalize()? == self.root, STALE);
        check_destination(&self.root, &self.plan.timeline_path)?;
        check_destination(&self.root, &self.plan.signals_dir)?;
        if let Some(scene) = self.plan.scene.as_deref() {
            check_destination(&self.root, scene)?;
        }
        // A different script can claim the same generated Timeline even if
        // the caller used a unique file stem. Check aliases, never select one.
        let entries = list(&self.root);
        ensure!(entries.iter().any(|e| e.path == self.rel), STALE);
        for other in entries.iter().filter(|e| e.path != self.rel) {
            let stem = Path::new(&other.path).file_stem().and_then(|s| s.to_str());
            ensure!(
                [self.lookup.as_str(), self.plan.name.as_str()]
                    .into_iter()
                    .all(|key| !other.name.eq_ignore_ascii_case(key)
                        && !stem.is_some_and(|s| s.eq_ignore_ascii_case(key))),
                "Ambiguous cutscene. Use a unique script name and file stem."
            );
        }
        let file = local_file(&self.root, &self.rel)?;
        ensure!(
            file.metadata()?.len() == self.bytes.len() as u64
                && fs::read(file)? == self.bytes.as_bytes(),
            STALE
        );
        Ok(())
    }

    // Role tools use the same reviewed source and late check as the desktop.
    // Keep the worktree, caller role and timeout. Only the already attached
    // Editor may consume a reviewed plan, even if batch is generally enabled.
    async fn send_attached(
        &self,
        bridge: &UnityBridge,
        mut opts: CallOptions,
        command: &str,
        mut args: Value,
        scene: Option<&str>,
    ) -> Result<Value> {
        ensure!(bridge.project.canonicalize()? == self.root, STALE);
        ensure!(
            bridge.is_online(),
            "Open this worktree in Unity to build or preview a Timeline."
        );
        opts.allow_batch = false;
        if let Some(path) = scene {
            ensure!(
                path.starts_with("Assets/")
                    && path.ends_with(".unity")
                    && !path.contains('\\')
                    && path.split('/').all(|part| !matches!(part, "" | "." | "..")),
                "Choose a Unity scene under Assets."
            );
            args["scenePath"] = json!(path);
        }
        bridge
            .call_live_checked(command, args, &opts, || {
                self.check_dispatch(&bridge.project, || {
                    if let Some(path) = scene {
                        check_destination(&self.root, path)?;
                    }
                    Ok(())
                })
            })
            .await?
            .into_result()
    }

    pub async fn build_attached(
        &self,
        bridge: &UnityBridge,
        opts: CallOptions,
        scene: Option<&str>,
        save: bool,
    ) -> Result<Value> {
        let mut args = self.build_args()?;
        args["save"] = json!(save);
        self.send_attached(bridge, opts, "cutscene_build", args, scene)
            .await
    }

    pub async fn preview_attached(
        &self,
        bridge: &UnityBridge,
        opts: CallOptions,
        scene: Option<&str>,
        count: usize,
        width: u32,
        height: u32,
    ) -> Result<Value> {
        let args = self.preview_args(count, width, height)?;
        self.send_attached(bridge, opts, "cutscene_preview", args, scene)
            .await
    }

    pub(super) fn build_args(&self) -> Result<Value> {
        let plan = &self.plan;
        Ok(json!({ "plan": plan, "planSha256": plan_digest(plan)?, "save": true }))
    }

    pub(super) fn preview_args(&self, count: usize, width: u32, height: u32) -> Result<Value> {
        let plan = &self.plan;
        let times = preview_times(plan, count);
        Ok(json!({
            "root": plan.root_name,
            "scenePath": plan.scene,
            "timelinePath": plan.timeline_path,
            "planSha256": plan_digest(plan)?,
            "times": times.iter().map(|(t, s)| json!({"t": t, "shot": s})).collect::<Vec<_>>(),
            "width": width.clamp(64, 1920),
            "height": height.clamp(36, 1080),
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const REL: &str = "Design/cutscenes/review.toml";
    const TEXT: &str = r#"# reviewed take
name = "lantern"
scene = "Assets/Beacon.unity"
[[shot]]
id = "arrival"
duration = 2.0
subject = "Pier/Beacon"
triggers = [{target="Pier/Beacon", trigger="LightUp", at=0.625}]
"#;

    fn sample() -> (tempfile::TempDir, ReviewedCutscene) {
        let dir = tempfile::tempdir().unwrap();
        fs::create_dir_all(dir.path().join(SCRIPTS_DIR)).unwrap();
        fs::write(dir.path().join(REL), TEXT).unwrap();
        let reviewed = ReviewedCutscene::new(dir.path(), REL, TEXT.into(), "lantern").unwrap();
        (dir, reviewed)
    }

    #[test]
    fn build_and_contact_bind_the_same_exact_script_and_plan() {
        let (dir, reviewed) = sample();
        let build = reviewed.build_args().unwrap();
        let contact = reviewed.preview_args(0, 480, 270).unwrap();
        assert_eq!(build["planSha256"], plan_digest(reviewed.plan()).unwrap());
        assert_eq!(build["planSha256"], contact["planSha256"]);
        assert_eq!(build["plan"]["timelinePath"], contact["timelinePath"]);
        assert_eq!(contact["scenePath"], "Assets/Beacon.unity");
        assert_eq!(contact["times"], json!([{"t":1.0,"shot":"arrival"}]));
        assert_eq!(build["plan"]["signals"][0]["trigger"], "LightUp");
        for alias in ["lantern", "review"] {
            assert_eq!(
                ReviewedCutscene::named(dir.path(), alias)
                    .unwrap()
                    .build_args()
                    .unwrap(),
                build
            );
        }
        let md = "Design/cutscenes/other.md";
        let markdown = format!(
            "notes\n```toml\n{}```\n",
            TEXT.replace("name = \"lantern\"\n", "")
        );
        fs::write(dir.path().join(md), &markdown).unwrap();
        let other = ReviewedCutscene::new(dir.path(), md, markdown.into(), "other").unwrap();
        assert_eq!(other.plan().name, "other");
        assert!(ReviewedCutscene::new(dir.path(), REL, TEXT.into(), "other").is_err());
        assert!(
            ReviewedCutscene::new(dir.path(), "../review.toml", TEXT.into(), "review").is_err()
        );
    }

    #[test]
    fn aliases_cannot_redirect_to_a_second_script_even_when_the_file_stem_is_unique() {
        let (dir, reviewed) = sample();
        let root = dir.path();
        let sibling = root.join("Design/cutscenes/second.md");
        fs::write(&sibling, TEXT).unwrap();
        assert!(find(root, "lantern").is_err());
        assert!(ReviewedCutscene::named(root, "review").is_err());
        assert!(reviewed.check_dispatch(root, || Ok(())).is_err());
        fs::remove_file(sibling).unwrap();
        let collision = root.join("Design/cutscenes/lantern.md");
        fs::write(&collision, TEXT.replace("lantern", "alternate")).unwrap();
        assert!(find(root, "lantern").is_err());
        assert!(reviewed.check_dispatch(root, || Ok(())).is_err());
        fs::remove_file(collision).unwrap();
        let elsewhere = root.join("Design/cutscenes/renamed.md");
        fs::rename(root.join(REL), elsewhere).unwrap();
        assert!(reviewed.check_dispatch(root, || Ok(())).is_err());
    }

    #[test]
    fn different_project_owner_or_source_blocks_publication_even_for_the_same_plan() {
        let (dir, reviewed) = sample();
        let (other, _) = sample();
        let root = dir.path();
        assert!(reviewed.check_dispatch(other.path(), || Ok(())).is_err());
        assert!(reviewed
            .check_dispatch(root, || anyhow::bail!("closed"))
            .is_err());
        let alternate = TEXT.replace("reviewed take", "reverted take");
        assert_eq!(alternate.len(), TEXT.len());
        assert_eq!(parse(TEXT).unwrap(), parse(&alternate).unwrap());
        fs::write(root.join(REL), &alternate).unwrap();
        assert!(reviewed.check_dispatch(root, || Ok(())).is_err());
        assert!(ReviewedCutscene::new(root, REL, TEXT.into(), "lantern").is_err());
        assert_eq!(fs::read_to_string(root.join(REL)).unwrap(), alternate);
    }

    #[cfg(unix)]
    #[test]
    fn a_link_cannot_replace_the_reviewed_document_even_with_identical_contents() {
        let (dir, reviewed) = sample();
        let path = dir.path().join(REL);
        let other = dir.path().join("outside.toml");
        fs::rename(&path, &other).unwrap();
        std::os::unix::fs::symlink(&other, &path).unwrap();
        assert!(reviewed.check_dispatch(dir.path(), || Ok(())).is_err());
        assert!(ReviewedCutscene::named(dir.path(), "lantern").is_err());
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn scene_and_generated_destinations_cannot_be_redirected_after_review() {
        use std::os::unix::fs::symlink;
        let (dir, reviewed) = sample();
        let outside = tempfile::tempdir().unwrap();
        let root = dir.path();
        let assets = root.join("Assets");
        fs::create_dir_all(&assets).unwrap();
        for target in [assets.join("Beacon.unity"), assets.join("_Project")] {
            symlink(outside.path().join("not-created"), &target).unwrap();
            assert!(reviewed.check_dispatch(root, || Ok(())).is_err());
            fs::remove_file(&target).unwrap();
        }
        symlink(outside.path(), assets.join("Scenes")).unwrap();
        let bridge = UnityBridge::new(root, None);
        let mb = bridge.mailbox();
        fs::create_dir_all(&mb).unwrap();
        let hb = json!({"protocol":1,"pid":7,"projectPath":root,"cutsceneProvenance":1,"utcMs":crate::db::now_ms()});
        fs::write(mb.join("heartbeat.json"), hb.to_string()).unwrap();
        let opts = CallOptions {
            timeout: std::time::Duration::from_millis(100),
            ..Default::default()
        };
        let scene = Some("Assets/Scenes/External.unity");
        for result in [
            reviewed
                .build_attached(&bridge, opts.clone(), scene, true)
                .await,
            reviewed
                .preview_attached(&bridge, opts, scene, 0, 64, 36)
                .await,
        ] {
            let err = result.unwrap_err();
            assert!(
                matches!(err.downcast_ref::<crate::guard::PathError>(),
                    Some(crate::guard::PathError::Escapes(path)) if Some(path.as_str()) == scene),
                "Expected a scene path escape, got {err:#}"
            );
        }
        assert_eq!(fs::read_dir(mb.join("inbox")).unwrap().count(), 0);
        assert_eq!(fs::read_dir(outside.path()).unwrap().count(), 0);
    }

    #[tokio::test]
    async fn late_edits_block_both_real_mailbox_writes_before_a_request_appears() {
        let (dir, reviewed) = sample();
        let root = dir.path();
        let bridge = UnityBridge::new(root, None);
        let mailbox = bridge.mailbox();
        fs::create_dir_all(&mailbox).unwrap();
        let heartbeat = json!({"protocol":1, "pid":9, "projectPath":root, "cutsceneProvenance":1,
                               "utcMs":crate::db::now_ms()});
        fs::write(mailbox.join("heartbeat.json"), heartbeat.to_string()).unwrap();
        let opts = CallOptions {
            timeout: std::time::Duration::from_millis(100),
            allow_batch: false,
            ..Default::default()
        };
        for (command, args) in [
            ("cutscene_build", reviewed.build_args().unwrap()),
            (
                "cutscene_preview",
                reviewed.preview_args(0, 480, 270).unwrap(),
            ),
        ] {
            fs::write(root.join(REL), TEXT).unwrap();
            let result = bridge
                .call_live_checked(command, args, &opts, || {
                    // Inject the external edit after request serialization.
                    fs::write(root.join(REL), TEXT.replace("0.625", "0.875"))?;
                    reviewed.check_dispatch(root, || Ok(()))
                })
                .await;
            assert!(result
                .unwrap_err()
                .to_string()
                .contains("saved cutscene changed"));
            assert_eq!(fs::read_dir(mailbox.join("inbox")).unwrap().count(), 0);
        }
    }
}
