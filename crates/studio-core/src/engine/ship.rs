//! Ship: multi-target player builds (desktop / Android / iOS / WebGL), publishing to itch.io
//! and Steam, and GitHub Issues/Projects sync — the [`Studio`] side of the app's Ship tab.

pub mod build_profile;
pub mod build_log;
mod run;

use super::Studio;
use crate::build_targets::BuildTarget;
use crate::events::{Level, StudioEvent};
use crate::github_sync::{self, Gh, IssueLink, Stage};
use crate::project_settings::ShipSettings;
use crate::publish::{self, MergedFeature, PublishCredentials, PublishPlan, PublishRequest};
use crate::unity::UnityBridge;
use anyhow::{bail, Context, Result};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

const LAST_TARGET: &str = "build-target";
const LAST_PUBLISH: &str = "publish-last";

/// Signing secrets for an Android build (from the OS secret store; never written anywhere).
#[derive(Clone, Default)]
pub struct AndroidSigning {
    pub keystore_pass: publish::Secret,
    pub keyalias_pass: publish::Secret,
}

fn nonempty_file(path: &Path) -> bool {
    path.symlink_metadata().is_ok_and(|metadata| metadata.is_file() && metadata.len() > 0)
}

fn has_build_file(folder: &Path, predicate: impl Fn(&Path) -> bool) -> bool {
    folder.read_dir().is_ok_and(|entries| entries.flatten().any(|entry| predicate(&entry.path())))
}

fn verified_build_output(report: &Value, target: BuildTarget, development: bool, out: &Path) -> Result<()> {
    if report["result"].as_str() != Some("Succeeded") {
        let result = report["result"].as_str().unwrap_or("has no result");
        let errs: Vec<&str> = report["errors"].as_array()
            .map(|list| list.iter().filter_map(Value::as_str).take(5).collect())
            .unwrap_or_default();
        bail!("{target} build {result}: {}", if errs.is_empty() { "see the Editor log".to_owned() } else { errs.join(" | ") });
    }
    // Older desktop builds return just the result and outputPath. Validate the
    // additional fields whenever the attached or batch bridge supplies them.
    let matches_output = report["outputPath"].as_str().is_some_and(|path| Path::new(path) == out);
    let matches_target = report.get("target").is_none_or(|value| value.as_str() == Some(target.id()));
    let matches_mode = report.get("development").is_none_or(|value| value.as_bool() == Some(development));
    let no_errors = report.get("totalErrors").is_none_or(|value| value.as_u64() == Some(0))
        && report.get("errors").is_none_or(|value| value.as_array().is_some_and(Vec::is_empty));
    if !(matches_output && matches_target && matches_mode && no_errors) {
        bail!("{target} build report does not confirm the requested player. See the Editor log.");
    }
    let playable = !out.is_symlink() && match target {
        BuildTarget::Macos => nonempty_file(&out.join("Contents/Info.plist"))
            && has_build_file(&out.join("Contents/MacOS"), nonempty_file),
        BuildTarget::Webgl => nonempty_file(&out.join("index.html")),
        BuildTarget::Ios => has_build_file(out, |project| {
            !project.is_symlink() && project.extension().is_some_and(|ext| ext == "xcodeproj")
                && nonempty_file(&project.join("project.pbxproj"))
        }),
        _ => nonempty_file(out),
    };
    if !playable {
        bail!("{target} build report is missing the expected player files.");
    }
    Ok(())
}

impl Studio {
    // ---------------------------------------------------------------- settings

    pub fn ship_settings(&self) -> ShipSettings {
        ShipSettings::load(&self.paths.root).unwrap_or_else(|e| {
            self.log(Level::Warn, "ship", format!("{e:#}"));
            ShipSettings::default()
        })
    }

    pub fn save_ship_settings(&self, s: &ShipSettings) -> Result<()> {
        s.save(&self.paths.root)?;
        self.log(Level::Info, "ship", "saved [publish]/[github]/[build] in .gamedev-agent/project.toml");
        Ok(())
    }

    // ------------------------------------------------------------------ builds

    /// Root of the per-target build folders. The default `Builds/Windows` setting (one folder
    /// per target is newer) maps to `Builds`, so Windows builds stay where they always were.
    pub fn build_root(&self, project: &Path) -> PathBuf {
        let dir = project.join(&self.config().unity.build_output_dir);
        match dir.file_name().map(|n| n.to_string_lossy().into_owned()) {
            Some(n) if BuildTarget::ALL.iter().any(|t| t.folder_name().eq_ignore_ascii_case(&n)) => dir.parent().map(Path::to_path_buf).unwrap_or(dir),
            _ => dir,
        }
    }

    /// The build target picked last in this project (defaults to this machine's desktop).
    pub fn last_build_target(&self) -> BuildTarget {
        self.db.meta_get(LAST_TARGET).ok().flatten().and_then(|v| BuildTarget::parse(&v)).unwrap_or_else(BuildTarget::host)
    }

    pub fn set_last_build_target(&self, t: BuildTarget) {
        let _ = self.db.meta_set(LAST_TARGET, t.id());
    }

    /// Build a player for `target` from an idea's integration worktree (or the main project).
    /// Android signing passwords (when a keystore is configured) go only to a batch-mode Unity.
    pub async fn build_for_target(self: Arc<Self>, idea: Option<String>, target: BuildTarget, development: bool, signing: Option<AndroidSigning>) -> Result<PathBuf> {
        let runner = self.build_runner();
        let mut attempt = build_log::Attempt::start(&self.db, target, development, runner.is_some(), idea.is_some());
        let result = self.clone().dispatch_profile(idea, target, development, signing, runner, &mut attempt).await;
        let output = result.as_ref().ok().cloned();
        // Filesystem evidence is best effort and advisory. It may never rerun or
        // convert the actual build result, even if inspection fails or is interrupted.
        let _ = tokio::task::spawn_blocking(move || attempt.finish(&self, output.as_deref())).await;
        result
    }

    async fn dispatch_profile(self: Arc<Self>, idea: Option<String>, target: BuildTarget, development: bool, signing: Option<AndroidSigning>, runner: Option<String>, attempt: &mut build_log::Attempt) -> Result<PathBuf> {
        let android = (target == BuildTarget::Android)
            .then(|| build_profile::android_for_build(&self.paths.root, runner.is_some()))
            .transpose()
            .inspect_err(|e| self.emit(StudioEvent::Build {
                ok: false, message: e.to_string(), output: None,
            }))?;
        if let Some(r) = runner {
            self.set_last_build_target(target);
            attempt.dispatched(None);
            return self.remote_build(r, idea, target, development).await;
        }
        if let Some(why) = target.host_restriction(cfg!(target_os = "macos")) {
            bail!("{why}");
        }
        self.set_last_build_target(target);
        let cfg = self.config();
        let project = match &idea {
            Some(i) => self.worktrees.ensure_integration(i)?.path,
            None => self.paths.root.clone(),
        };
        let name = self.paths.root.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "Game".into());
        let out = target.output_path(&self.build_root(&project), &name, android.as_ref().is_some_and(|a| a.app_bundle));
        let mut extra = json!({});
        let mut env = vec![];
        if let Some(a) = android.as_ref() {
            extra = json!({ "android": { "appBundle": a.app_bundle } });
            if !a.keystore.trim().is_empty() {
                let s = signing.unwrap_or_default();
                if s.keystore_pass.is_empty() || s.keyalias_pass.is_empty() {
                    let message = "Signed Android builds need ANDROID_KEYSTORE_PASS and ANDROID_KEYALIAS_PASS in Toolchain → Secrets vault.";
                    self.emit(StudioEvent::Build { ok: false, message: message.into(), output: None });
                    bail!(message);
                }
                extra["android"]["keystore"] = json!(a.keystore.trim());
                extra["android"]["keyAlias"] = json!(a.key_alias.trim());
                env.push(("STUDIO_ANDROID_KEYSTORE_PASS".to_owned(), s.keystore_pass.expose().to_owned()));
                env.push(("STUDIO_ANDROID_KEYALIAS_PASS".to_owned(), s.keyalias_pass.expose().to_owned()));
            }
        }
        let mut bridge = UnityBridge::new(&project, cfg.unity.editor_path.clone());
        bridge.eval_cli = cfg.unity.eval_cli.clone();
        self.emit(StudioEvent::Build { ok: true, message: format!("building {target} → {}…", out.display()), output: None });
        attempt.dispatched(Some(&project));
        match bridge.build_player_with(target.id(), &out, development, extra, &env, Duration::from_secs(3600)).await {
            Ok(v) => {
                attempt.unity_report(&v, &out);
                if let Err(error) = verified_build_output(&v, target, development, &out) {
                    self.emit(StudioEvent::Build { ok: false, message: error.to_string(), output: None });
                    return Err(error);
                }
                let _ = self.db.meta_set(&format!("build-out:{}", target.id()), &out.display().to_string());
                let hint = match target {
                    BuildTarget::Webgl => " — Preview WebGL opens it in your browser",
                    BuildTarget::Ios => " — open the Xcode project on this Mac to sign and run it",
                    BuildTarget::Android => " — install it with `adb install -r` or publish it",
                    _ => "",
                };
                self.emit(StudioEvent::Build { ok: true, message: format!("{target} build succeeded{hint}: {v}"), output: Some(out.display().to_string()) });
                Ok(out)
            }
            Err(e) => {
                self.emit(StudioEvent::Build { ok: false, message: format!("{e:#}"), output: None });
                Err(e)
            }
        }
    }

    /// Folder of the last WebGL build (for the loopback preview).
    pub fn webgl_build_dir(&self) -> PathBuf {
        BuildTarget::Webgl.folder(&self.build_root(&self.paths.root))
    }

    // -------------------------------------------------------------- publishing

    /// When the last publish happened (ms) and its version.
    pub fn last_publish(&self) -> Option<(i64, String)> {
        let v: Value = serde_json::from_str(&self.db.meta_get(LAST_PUBLISH).ok().flatten()?).ok()?;
        Some((v["at"].as_i64()?, v["version"].as_str().unwrap_or_default().to_owned()))
    }

    /// "1.2.0 on 2026-12-11 14:05" for the UI.
    pub fn last_publish_label(&self) -> Option<String> {
        let (at, v) = self.last_publish()?;
        let when = jiff::Timestamp::from_millisecond(at).map(|t| t.to_zoned_datetime(jiff::tz::TimeZone::system()).strftime("%Y-%m-%d %H:%M").to_string()).unwrap_or_default();
        Some(format!("{v} on {when}"))
    }

    /// Features merged into the project (by the studio) since the last publish.
    pub fn merged_since_last_publish(&self) -> Result<Vec<MergedFeature>> {
        let since = self.last_publish().map(|(at, _)| at).unwrap_or(0);
        let mut out = vec![];
        for (k, v) in self.db.meta_prefixed("main-merge:")? {
            let v: Value = serde_json::from_str(&v).unwrap_or_default();
            let at = v["at"].as_i64().unwrap_or(0);
            if at > since {
                let idea = k.trim_start_matches("main-merge:").to_owned();
                let title = v["title"].as_str().map(str::to_owned).unwrap_or_else(|| idea.clone());
                out.push(MergedFeature { idea, title, commit: v["commit"].as_str().unwrap_or_default().to_owned(), at_ms: at });
            }
        }
        out.sort_by_key(|f| f.at_ms);
        Ok(out)
    }

    /// Version to publish: `[publish] version`, else PlayerSettings bundleVersion, else 0.1.0.
    pub fn default_publish_version(&self) -> String {
        let s = self.ship_settings();
        Some(s.publish.version.trim().to_owned()).filter(|v| !v.is_empty()).or_else(|| publish::player_version(&self.paths.root)).unwrap_or_else(|| "0.1.0".into())
    }

    /// Editable release notes for `version`.
    pub fn draft_release_notes(&self, version: &str) -> Result<String> {
        let date = jiff::Timestamp::now().to_zoned_datetime(jiff::tz::TimeZone::system()).strftime("%Y-%m-%d").to_string();
        Ok(publish::release_notes(version, &date, &self.merged_since_last_publish()?))
    }

    /// Dry run (network-free, writes nothing): what would be uploaded where.
    pub fn publish_plan(&self, req: &PublishRequest, steam_user: Option<&str>) -> Result<PublishPlan> {
        let s = self.ship_settings();
        publish::make_plan(&s.publish, &self.build_root(&self.paths.root), &self.paths.studio_dir().join("steam"), req, steam_user)
    }

    /// Run a plan the user confirmed, then record the release and prepend the notes to
    /// `Docs/CHANGELOG.md`.
    pub async fn publish(self: Arc<Self>, plan: PublishPlan, butler: PathBuf, steamcmd: PathBuf, creds: PublishCredentials) -> Result<Vec<String>> {
        if plan.is_empty() {
            bail!("nothing to upload");
        }
        let tx = self.events.clone();
        let log = move |l: String| {
            let _ = tx.try_send(StudioEvent::log(Level::Info, "publish", l));
        };
        let done = publish::execute(&plan, &butler, &steamcmd, &creds, &log).await?;
        publish::prepend_changelog(&self.paths.root.join("Docs/CHANGELOG.md"), &plan.notes)?;
        self.db.meta_set(LAST_PUBLISH, &json!({"at": crate::db::now_ms(), "version": plan.version, "destinations": done}).to_string())?;
        self.toast("Published", &format!("{} → {}", plan.version, done.join(", ")));
        self.log(Level::Info, "publish", format!("published {} to {} — release notes prepended to Docs/CHANGELOG.md", plan.version, done.join(", ")));
        Ok(done)
    }

    // ------------------------------------------------------------ GitHub sync

    fn gh(&self) -> Result<(Gh, crate::project_settings::GithubSettings)> {
        let s = self.ship_settings().github;
        Ok((Gh::from_settings(&s, &self.paths.root)?, s))
    }

    /// Import open issues with the configured label as backlog items (explicit action; reads only).
    pub async fn github_import_issues(self: Arc<Self>) -> Result<usize> {
        let (gh, s) = self.gh()?;
        let label = s.label.clone();
        let issues = tokio::task::spawn_blocking(move || gh.list_labelled(&s.label)).await??;
        let known: std::collections::BTreeSet<u64> = self.db.meta_prefixed("gh-issue:")?.into_iter().filter_map(|(k, _)| k.trim_start_matches("gh-issue:").parse().ok()).collect();
        let mut n = 0;
        for i in github_sync::new_issues(&issues, &known) {
            // the sync label only selects issues; the others route the work (art, audio, bug…)
            let labels: Vec<String> = i.labels.iter().filter(|l| **l != label).cloned().collect();
            let id = self.db.backlog_add(&github_sync::issue_prompt(i), &labels, &[], 3)?;
            self.db.meta_set(&format!("gh-issue:{}", i.number), &id.to_string())?;
            self.db.meta_set(&format!("gh-backlog:{id}"), &serde_json::to_string(&IssueLink { number: i.number, url: i.url.clone() })?)?;
            n += 1;
        }
        self.emit(StudioEvent::BacklogChanged);
        self.wake.notify_waiters();
        self.log(Level::Info, "github", format!("imported {n} new issue(s) labelled `{label}` ({} open)", issues.len()));
        Ok(n)
    }

    /// The issue linked to a backlog item, if any.
    pub fn github_issue_for_backlog(&self, id: i64) -> Option<IssueLink> {
        serde_json::from_str(&self.db.meta_get(&format!("gh-backlog:{id}")).ok()??).ok()
    }

    /// "Create issue from backlog item" (explicit, outward-facing action).
    pub async fn github_create_issue(self: Arc<Self>, backlog_id: i64) -> Result<String> {
        if let Some(l) = self.github_issue_for_backlog(backlog_id) {
            bail!("backlog item #{backlog_id} is already linked to {}", l.url);
        }
        let item = self.db.backlog_item(backlog_id)?.context("backlog item not found")?;
        let (gh, s) = self.gh()?;
        let (title, body) = github_sync::issue_from_prompt(&item.prompt);
        let (number, url) = tokio::task::spawn_blocking(move || gh.create_issue(&title, &body, &s.label)).await??;
        self.db.meta_set(&format!("gh-issue:{number}"), &backlog_id.to_string())?;
        self.db.meta_set(&format!("gh-backlog:{backlog_id}"), &serde_json::to_string(&IssueLink { number, url: url.clone() })?)?;
        if let Some(idea) = &item.idea_id {
            self.db.meta_set(&format!("gh-idea:{idea}"), &serde_json::to_string(&IssueLink { number, url: url.clone() })?)?;
        }
        self.log(Level::Info, "github", format!("created issue #{number}: {url}"));
        self.emit(StudioEvent::BacklogChanged);
        Ok(url)
    }

    /// The synced issue behind an idea: started from an issue (`issue:#N`), or from a backlog
    /// item linked to one.
    pub fn github_issue_for_idea(&self, idea: &str) -> Option<IssueLink> {
        if let Some(l) = self.db.meta_get(&format!("gh-idea:{idea}")).ok().flatten().and_then(|v| serde_json::from_str(&v).ok()) {
            return Some(l);
        }
        let source = self.db.idea(idea).ok().flatten().and_then(|r| r.source);
        if let Some(n) = source.as_deref().and_then(|s| s.strip_prefix("issue:#")).and_then(|n| n.parse().ok()) {
            return Some(IssueLink { number: n, url: String::new() });
        }
        let item = self.db.backlog_items().ok()?.into_iter().find(|b| b.idea_id.as_deref() == Some(idea))?;
        self.github_issue_for_backlog(item.id)
    }

    /// Post progress for a synced issue — only while `[github] sync_issues` is enabled. Runs on
    /// a background thread; failures are logged, never fatal. Each stage is posted once.
    pub(crate) fn github_progress(&self, idea: &str, stage: Stage) {
        let s = self.ship_settings().github;
        if !s.sync_issues {
            return;
        }
        let Some(link) = self.github_issue_for_idea(idea) else { return };
        let done_key = format!("gh-progress:{idea}:{}", stage.key());
        if self.db.meta_get(&done_key).ok().flatten().is_some() {
            return;
        }
        let gh = match Gh::from_settings(&s, &self.paths.root) {
            Ok(g) => g,
            Err(e) => {
                self.log(Level::Warn, "github", format!("issue sync: {e:#}"));
                return;
            }
        };
        let (db, tx, idea) = (self.db.clone(), self.events.clone(), idea.to_owned());
        std::thread::spawn(move || {
            let log = |level: Level, m: String| {
                let _ = tx.try_send(StudioEvent::log(level, "github", m));
            };
            match github_sync::post_progress(&gh, &s, &link, &stage) {
                Ok(()) => {
                    let _ = db.meta_set(&done_key, &crate::db::now_ms().to_string());
                    log(Level::Info, format!("issue #{}: {} ({idea})", link.number, stage.key()));
                }
                Err(e) => log(Level::Warn, format!("issue #{} sync failed: {e:#}", link.number)),
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::StudioConfig;

    async fn studio_for_tests() -> (tempfile::TempDir, Arc<Studio>, crate::events::EventRx) {
        let repo = crate::worktree::tests::init_repo();
        let (tx, rx) = crate::events::channel();
        let studio = Studio::open(repo.path(), StudioConfig::default(), tx).await.unwrap();
        (repo, studio, rx)
    }

    #[tokio::test]
    async fn build_root_and_last_target() {
        let (_repo, studio, _rx) = studio_for_tests().await;
        let root = studio.paths.root.clone();
        assert_eq!(studio.build_root(&root), root.join("Builds"), "the default Builds/Windows maps to Builds");
        let mut cfg = studio.config();
        cfg.unity.build_output_dir = "Out".into();
        studio.set_config(cfg);
        assert_eq!(studio.build_root(&root), root.join("Out"));
        assert_eq!(studio.webgl_build_dir(), root.join("Out").join("WebGL"));
        assert_eq!(studio.last_build_target(), BuildTarget::host());
        studio.set_last_build_target(BuildTarget::Webgl);
        assert_eq!(studio.last_build_target(), BuildTarget::Webgl);
        let r = studio.clone().build_for_target(None, BuildTarget::Ios, true, None).await;
        if !cfg!(target_os = "macos") {
            assert!(format!("{:#}", r.unwrap_err()).contains("Mac"));
        }
        studio.shutdown().await;
    }

    #[tokio::test]
    async fn notes_come_from_merges_since_last_publish() {
        let (_repo, studio, _rx) = studio_for_tests().await;
        studio.db.meta_set("main-merge:idea-0001-a", &json!({"commit":"c1","at": 10, "title":"Grapple hook"}).to_string()).unwrap();
        studio.db.meta_set("main-merge:idea-0002-b", &json!({"commit":"c2","at": 20, "title":"Double jump"}).to_string()).unwrap();
        let f = studio.merged_since_last_publish().unwrap();
        assert_eq!(f.iter().map(|f| f.title.as_str()).collect::<Vec<_>>(), ["Grapple hook", "Double jump"]);
        studio.db.meta_set(LAST_PUBLISH, &json!({"at": 15, "version": "1.0"}).to_string()).unwrap();
        assert_eq!(studio.last_publish(), Some((15, "1.0".into())));
        let notes = studio.draft_release_notes("1.1").unwrap();
        assert!(notes.starts_with("## 1.1 — ") && notes.contains("- Double jump") && !notes.contains("Grapple"), "{notes}");
        assert_eq!(studio.default_publish_version(), "0.1.0");
        studio.shutdown().await;
    }

    #[tokio::test]
    async fn progress_is_silent_unless_sync_is_enabled() {
        let (_repo, studio, _rx) = studio_for_tests().await;
        let idea = studio.db.create_idea("Grapple", "grapple hook", "feature", Some("issue:#12")).unwrap();
        assert_eq!(studio.github_issue_for_idea(&idea).map(|l| l.number), Some(12));
        // sync off (default): nothing is posted and nothing recorded
        studio.github_progress(&idea, Stage::Approved { title: "Grapple".into() });
        assert!(studio.db.meta_get(&format!("gh-progress:{idea}:approved")).unwrap().is_none());
        // backlog-linked ideas resolve too
        let id = studio.db.backlog_add("x", &[], &[], 3).unwrap();
        studio.db.backlog_set_status(id, crate::db::BacklogStatus::Running, Some("idea-9"), None).unwrap();
        studio.db.meta_set(&format!("gh-backlog:{id}"), &serde_json::to_string(&IssueLink { number: 5, url: "u".into() }).unwrap()).unwrap();
        assert_eq!(studio.github_issue_for_idea("idea-9"), Some(IssueLink { number: 5, url: "u".into() }));
        studio.shutdown().await;
    }

}


#[cfg(test)]
mod player_receipt_tests {
    use super::*;

    #[test]
    fn requires_explicit_matching_success_and_real_player_files() -> Result<()> {
        let project = tempfile::tempdir()?;
        let app = project.path().join("Lab.app");
        let contents = app.join("Contents");
        let binary = contents.join("MacOS/Player");
        std::fs::create_dir_all(binary.parent().unwrap())?;
        std::fs::write(contents.join("Info.plist"), b"plist")?;
        let target = BuildTarget::Macos;
        let report = json!({
            "result": "Succeeded", "outputPath": app, "target": target.id(),
            "development": true, "totalErrors": 0, "errors": [],
        });
        assert!(verified_build_output(&report, target, true, &app).is_err());
        std::fs::write(binary, b"player")?;
        verified_build_output(&report, target, true, &app)?;

        for (key, value) in [
            ("result", json!(null)),
            ("target", json!("ios")),
            ("development", json!(false)),
            ("outputPath", json!(project.path().join("Foreign.app"))),
            ("totalErrors", json!(1)),
            ("errors", json!(["build failed"])),
        ] {
            let mut incorrect = report.clone();
            incorrect[key] = value;
            assert!(verified_build_output(&incorrect, target, true, &app).is_err(), "{key}");
        }

        let legacy = json!({"result": "Succeeded", "outputPath": app});
        verified_build_output(&legacy, target, false, &app)?;
        Ok(())
    }
}
