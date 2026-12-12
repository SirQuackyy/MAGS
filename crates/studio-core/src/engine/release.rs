//! Release tab backend: version get/set (bridge `release_version`, or ProjectSettings.asset
//! while Unity is closed), the go/no-go checklist with "Run now", release notes since the last
//! tag, the local release branch + annotated tag, the release build matrix, and hotfix branches.
//! Publishing itself stays in the Ship tab's confirmed flow.

use super::*;
use crate::release::{self, checks, Checklist, HotfixPlan, PlayerVersion, ReleasePlan, ReleaseSettings};

impl Studio {
    pub fn release_settings(&self) -> ReleaseSettings {
        ReleaseSettings::load(&self.paths.root)
    }

    pub fn release_save_settings(&self, s: &ReleaseSettings) -> Result<()> {
        s.save(&self.paths.root)
    }

    fn release_bridge(&self, timeout_s: u64) -> (UnityBridge, CallOptions) {
        let cfg = self.config();
        let b = UnityBridge::new(&self.paths.root, cfg.unity.editor_path.clone());
        (b, CallOptions { timeout: Duration::from_secs(timeout_s), role: "studio".into(), allow_batch: cfg.unity.allow_batch })
    }

    /// The player version: from the open Editor when the bridge is online, else ProjectSettings.asset.
    pub async fn release_version(&self) -> PlayerVersion {
        let (b, mut o) = self.release_bridge(30);
        if b.is_online() {
            o.allow_batch = false;
            if let Ok(r) = b.call("release_version", json!({"action": "get"}), &o).await.and_then(|r| r.into_result()) {
                if let Ok(v) = serde_json::from_value::<PlayerVersion>(r) {
                    return v;
                }
            }
        }
        release::read_player_version(&self.paths.root)
    }

    /// Set the version fields (`None` = unchanged). With the Editor open the bridge sets
    /// PlayerSettings (Unity owns the file then); otherwise ProjectSettings.asset is edited.
    pub async fn release_set_version(&self, v: &PlayerVersion) -> Result<String> {
        let (b, mut o) = self.release_bridge(60);
        if b.is_online() {
            o.allow_batch = false;
            let args = json!({"action": "set", "version": v.bundle_version, "androidVersionCode": v.android_version_code, "iosBuildNumber": v.ios_build_number});
            b.call("release_version", args, &o).await?.into_result()?;
            self.log(Level::Info, "release", format!("version set in the Editor: {}", v.bundle_version.clone().unwrap_or_default()));
            return Ok("set in the open Unity Editor (saved to ProjectSettings)".into());
        }
        let path = self.paths.root.join("ProjectSettings/ProjectSettings.asset");
        let text = std::fs::read_to_string(&path).context("reading ProjectSettings/ProjectSettings.asset — open the project in Unity once")?;
        let new = release::write_player_version(&text, v)?;
        crate::unity::atomic_write(&path, new.as_bytes())?;
        self.log(Level::Info, "release", format!("version written to ProjectSettings.asset: {}", v.bundle_version.clone().unwrap_or_default()));
        Ok("written to ProjectSettings.asset (Unity was closed)".into())
    }

    /// The go/no-go checklist from recorded / cached results (cheap; no Unity).
    pub fn release_checklist(&self) -> Checklist {
        let version = release::read_player_version(&self.paths.root).bundle_version;
        let inputs = checks::gather(&self.paths.root, &self.db, version);
        release::evaluate(&inputs, &self.release_settings())
    }

    /// Refresh one checklist item now. Offline checks run in the background thread pool;
    /// tests / compile / localization need Unity (open Editor, or batch mode when allowed).
    pub async fn release_run_check(&self, id: &str) -> Result<()> {
        match id {
            "tests" => {
                let (b, o) = self.release_bridge(1800);
                for mode in ["EditMode", "PlayMode"] {
                    let r = b.call("run_tests", json!({"mode": mode}), &o).await?.into_result()?;
                    checks::record_tests(&self.db, None, None, mode, &r);
                    if r.get("failed").and_then(Value::as_u64).unwrap_or(0) > 0 {
                        break;
                    }
                }
                Ok(())
            }
            "compile" => {
                let (b, o) = self.release_bridge(600);
                let r = b.call("compile", json!({"timeoutSec": 300}), &o).await?.into_result()?;
                checks::record_compile(&self.db, None, None, &r);
                Ok(())
            }
            "localization" => {
                let st = crate::l10n::L10nSettings::load(&self.paths.root);
                let tables = self.l10n_export().await?;
                let state = checks::localization_state(&tables, &st.source, &st.locales);
                checks::store_cached(&self.db, "localization", &state)
            }
            other if checks::OFFLINE_CHECKS.contains(&other) => {
                let (root, db, id) = (self.paths.root.clone(), self.db.clone(), other.to_owned());
                tokio::task::spawn_blocking(move || checks::run_offline(&root, &db, &id)).await?
            }
            other => bail!("`{other}` can't be refreshed from here — open its tab"),
        }
    }

    pub fn release_suggested_version(&self) -> String {
        release::suggested_version(&self.paths.root)
    }

    pub fn release_draft_notes(&self, version: &str) -> String {
        release::draft_notes(&self.paths.root, &self.db, version, &crate::knowledge::today())
    }

    pub fn release_tags(&self) -> Vec<release::ReleaseTag> {
        release::release_tags(&self.paths.root)
    }

    /// Default release targets: [release] targets, else the last build target.
    pub fn release_targets(&self) -> Vec<String> {
        let s = self.release_settings();
        if s.targets.is_empty() {
            vec![self.last_build_target().id().to_owned()]
        } else {
            s.targets
        }
    }

    /// What creating the release would do (writes nothing).
    pub fn release_plan(&self, version: &str, targets: Vec<String>, notes: String) -> ReleasePlan {
        release::plan(&self.paths.root, version, targets, notes, &self.release_checklist())
    }

    /// The user confirmed: prepend the notes to Docs/CHANGELOG.md (committed alone), then create
    /// the release branch + annotated tag at that commit. Local only.
    pub fn release_create(&self, mut plan: ReleasePlan) -> Result<ReleasePlan> {
        if !plan.can_create() {
            bail!("{}", plan.errors.join("; "));
        }
        if !plan.notes.trim().is_empty() {
            crate::publish::prepend_changelog(&self.paths.root.join(release::CHANGELOG_MD), &plan.notes)?;
            if let Some(c) = gitops::commit_paths(&self.paths.root, &[release::CHANGELOG_MD], &format!("Release {}: changelog", plan.version))? {
                plan.commit = c;
            }
        }
        release::create(&self.paths.root, &plan)?;
        self.log(Level::Info, "release", format!("{} tagged on {} ({}) — build it, then publish from the Ship tab", plan.tag, plan.branch, &plan.commit[..plan.commit.len().min(10)]));
        Ok(plan)
    }

    /// Build every release target one after the other (release builds; stops at the first failure).
    pub async fn release_build(self: Arc<Self>, targets: Vec<String>) -> Result<Vec<(String, PathBuf)>> {
        let mut out = vec![];
        for t in targets {
            let Some(target) = crate::build_targets::BuildTarget::parse(&t) else { bail!("unknown build target `{t}`") };
            self.log(Level::Info, "release", format!("building {t}…"));
            let p = self.clone().build_for_target(None, target, false, None).await.with_context(|| format!("release build for {t}"))?;
            out.push((t, p));
        }
        Ok(out)
    }

    /// Commits on your branch after `tag` (cherry-pick candidates for a hotfix).
    pub fn release_hotfix_candidates(&self, tag: &str) -> Result<Vec<release::CommitInfo>> {
        release::commits_since(&self.paths.root, Some(tag), "HEAD", 200)
    }

    pub fn release_hotfix_plan(&self, tag: &str, picks: &[String]) -> Result<HotfixPlan> {
        let cands = self.release_hotfix_candidates(tag)?;
        Ok(release::hotfix_plan(&self.paths.root, tag, picks, &cands))
    }

    /// Create the hotfix branch (cherry-picks run in a throw-away worktree; your checkout is untouched).
    pub fn release_hotfix_create(&self, plan: &HotfixPlan) -> Result<String> {
        let tip = release::create_hotfix(&self.paths.root, plan)?;
        self.log(Level::Info, "release", format!("{} created from {} with {} fix(es) — check it out to build {}", plan.branch, plan.from_tag, plan.picks.len(), plan.version));
        Ok(tip)
    }
}
