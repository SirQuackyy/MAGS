//! Unity upgrade assistant + dependency update bot — the [`Studio`] side of
//! [`crate::upgrade`] / [`crate::deps_update`].
//!
//! Both run as Quick-Edit-style ideas, so every change lands on `studio/<idea>/integration`
//! and goes through Review changes (visual diff) → Apply / Discard. Their worktrees resolve
//! their own packages ([`worktree::isolate_package_cache`]) so Package Manager never rewrites
//! your project's `Library/PackageCache` for other versions.
//!
//! **Unity upgrade** (explicit click): integration worktree → `ProjectVersion.txt` + package
//! versions the target Editor bundles (commit) → one headless open with the target Editor and
//! `-accept-apiupdate` (API Updater + Editor migrations, commit) → a Unity Systems task fixes
//! what is left, compiles and runs EditMode/PlayMode tests with the target Editor (pinned for
//! that worktree via [`upgrade::EDITOR_OVERRIDE_FILE`]) → upgrade report.
//!
//! **Dependency updates**: a stored bundle (backlog item `deps-update: <id>`, or "Run now")
//! → manifest / packages.config edits (commit) → a Unity Systems task compiles, fixes fallout
//! and runs tests → the usual review/merge.

use super::{title_from, Studio};
use crate::blueprint::{FeatureBlueprint, GateState};
use crate::deps_update::{self as du, DepsCheck, DependencyUpdate};
use crate::events::{Level, StudioEvent};
use crate::roles::Role;
use crate::router::TaskKind;
use crate::upgrade::{self as up, AgentOutcome, UpgradeReport};
use crate::worktree;
use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashSet};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

const REPORT_KEY: &str = "unity-upgrade:";
const DEPS_RUN_KEY: &str = "deps-run:";
const DEPS_BUNDLE_KEY: &str = "deps-bundle:";
const DEPS_CHECK_KEY: &str = "deps:last-check";

/// Upgrades whose preparation (worktree, headless Editor, agent) runs in this process.
/// Keyed by (project root, idea): idea ids repeat across projects in a multi-project workspace.
static ACTIVE: Mutex<Option<HashSet<(PathBuf, String)>>> = Mutex::new(None);

fn active() -> std::sync::MutexGuard<'static, Option<HashSet<(PathBuf, String)>>> {
    ACTIVE.lock().unwrap_or_else(|e| e.into_inner())
}

/// What the app hands over for "Upgrade Unity…" (it owns Editor detection).
#[derive(Debug, Clone)]
pub struct UnityUpgradePlan {
    pub target_version: String,
    /// Changeset, when known (`m_EditorVersionWithRevision`); otherwise the Editor writes it.
    pub target_revision: Option<String>,
    pub editor_path: PathBuf,
    /// Packages the target Editor ships (`toolchain_manager::editor_bundled_packages`).
    pub bundled: BTreeMap<String, String>,
    pub editor_timeout: Duration,
}

/// One dependency-update feature: which updates, and how it went.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DepsRun {
    pub idea: String,
    pub bundle: Option<String>,
    pub started_ms: i64,
    pub finished_ms: Option<i64>,
    /// "agent", "ready", "failed".
    pub stage: String,
    pub updates: Vec<DependencyUpdate>,
    pub agent: AgentOutcome,
    pub error: Option<String>,
}

impl Studio {
    // ------------------------------------------------------------------ Unity upgrade

    /// Start an upgrade of this project to `plan.target_version` (explicit user action).
    /// Returns the idea id; progress shows in [`Self::upgrade_reports`] and the event log.
    pub fn start_unity_upgrade(self: &Arc<Self>, plan: UnityUpgradePlan) -> Result<String> {
        let root = self.paths.root.clone();
        if !crate::bootstrap::bundle_committed(&root) {
            bail!("commit the studio bundle first (Setup → \"Commit studio bundle\") — the upgrade worktree is checked out from HEAD");
        }
        let current = up::read_project_version(&root).context("ProjectSettings/ProjectVersion.txt is missing — is this a Unity project?")?;
        if !up::is_newer_editor(&current.editor_version, &plan.target_version) {
            bail!("Unity {} is not newer than the project's {} — pick a newer Editor", plan.target_version, current.editor_version);
        }
        if !plan.editor_path.is_file() {
            bail!("Unity {} is not installed at {}", plan.target_version, plan.editor_path.display());
        }
        if self.upgrade_reports().iter().any(|r| !matches!(r.stage.as_str(), "ready" | "failed") && self.upgrade_running(&r.idea)) {
            bail!("an upgrade is already running");
        }
        let dirty = crate::bootstrap::uncommitted_changes(&root);
        if dirty > 0 {
            self.log(Level::Warn, "upgrade", format!("{dirty} uncommitted change(s) are NOT part of the upgrade (it starts from your last commit) — Save point first if they matter"));
        }
        let from = current.editor_version.clone();
        let to = plan.target_version.clone();
        let title = format!("Upgrade Unity {from} → {to}");
        let idea = self.db.create_idea(&title, &title, TaskKind::QuickEdit.label(), Some(&format!("unity-upgrade:{to}")))?;
        self.db.meta_set(&format!("quick-edit:{idea}"), "1")?;
        let report = UpgradeReport { idea: idea.clone(), from, to, started_ms: crate::db::now_ms(), stage: "preparing".into(), ..Default::default() };
        self.save_upgrade_report(&report);
        active().get_or_insert_with(HashSet::new).insert((self.paths.root.clone(), idea.clone()));
        self.emit(StudioEvent::IdeaCreated { idea: idea.clone(), title: title_from(&title) });
        self.log(Level::Info, "upgrade", format!("{idea}: {title} — preparing the worktree"));
        let this = self.clone();
        tokio::spawn(async move {
            let id = report.idea.clone();
            let mut report = report;
            if let Err(e) = this.clone().run_unity_upgrade(&mut report, plan).await {
                report.stage = "failed".into();
                report.error = Some(format!("{e:#}"));
                report.finished_ms = Some(crate::db::now_ms());
                this.log(Level::Error, "upgrade", format!("{id}: {e:#}"));
                this.toast("Unity upgrade failed", &report.headline());
            }
            // final report first, then "not running" — readers that wait for !upgrade_running()
            // always find the finished report
            this.save_upgrade_report(&report);
            if let Some(s) = active().as_mut() {
                s.remove(&(this.paths.root.clone(), id.clone()));
            }
            this.emit(StudioEvent::BacklogChanged);
        });
        Ok(idea)
    }

    async fn run_unity_upgrade(self: Arc<Self>, report: &mut UpgradeReport, plan: UnityUpgradePlan) -> Result<()> {
        let idea = report.idea.clone();
        let (from, to) = (report.from.clone(), report.to.clone());
        let integ = self.worktrees.candidate(&idea)?;
        worktree::isolate_package_cache(&integ.path)?;
        let wt = integ.path.clone();
        self.db.meta_set(&format!("upgrade-editor:{idea}"),&crate::review::sha256_file(&plan.editor_path)?)?;

        // 1. ProjectVersion.txt + package versions the target Editor ships
        let pv_path = wt.join(up::PROJECT_VERSION_FILE);
        let pv = std::fs::read_to_string(&pv_path).with_context(|| format!("reading {}", pv_path.display()))?;
        std::fs::write(&pv_path, up::rewrite_project_version(&pv, &to, plan.target_revision.as_deref()))?;
        let manifest_path = wt.join(du::MANIFEST);
        if let Ok(m) = std::fs::read_to_string(&manifest_path) {
            let deps = up::manifest_dependencies(&m)?;
            report.packages = up::bundled_bumps(&deps, &plan.bundled, &to);
            if !report.packages.is_empty() {
                let set: BTreeMap<String, String> = report.packages.iter().map(|p| (p.name.clone(), p.to.clone())).collect();
                std::fs::write(&manifest_path, up::manifest_set_versions(&m, &set)?)?;
            }
        }
        worktree::commit_all(&wt, &format!("Upgrade Unity {from} → {to}: ProjectVersion + packages bundled with {to}"))?;
        self.log(Level::Info, "upgrade", format!("{idea}: ProjectVersion → {to}, {} package version(s) bumped", report.packages.len()));

        // 2. one headless open with the target Editor: API Updater + Editor migrations
        report.stage = "editor".into();
        self.save_upgrade_report(report);
        let log_dir = self.paths.studio_dir().join("upgrades");
        std::fs::create_dir_all(&log_dir)?;
        let log_path = log_dir.join(format!("{idea}.Editor.log"));
        report.editor_log = Some(log_path.clone());
        self.log(Level::Info, "upgrade", format!("{idea}: opening the project headless with Unity {to} (API Updater; the first import can take a while)…"));
        let mut cmd = studio_proc::tokio_command(&plan.editor_path);
        cmd.args(up::editor_open_args(&wt, &log_path)).kill_on_drop(true);
        let status = match tokio::time::timeout(plan.editor_timeout, cmd.status()).await {
            Ok(s) => s.with_context(|| format!("starting {}", plan.editor_path.display()))?,
            Err(_) => bail!("the headless Unity {to} open did not finish within {} min (killed); see {}", plan.editor_timeout.as_secs() / 60, log_path.display()),
        };
        report.editor_exit = status.code();
        let log_text = std::fs::read_to_string(&log_path).unwrap_or_default();
        report.log = up::parse_editor_log(&log_text);
        if let Some(l) = &report.log.license_error {
            bail!("Unity {to} could not start: {l} — activate a licence in Unity Hub, then try again");
        }
        let porcelain = worktree::git(&wt, &["status", "--porcelain", "--untracked-files=all"])?;
        report.editor_changes = up::classify_editor_changes(&porcelain);
        worktree::commit_all(&wt, &format!("Upgrade Unity {from} → {to}: API Updater + Editor migrations (headless open)"))?;
        self.log(
            Level::Info,
            "upgrade",
            format!(
                "{idea}: Unity {to} exited {:?} — {} script(s) updated by the API Updater, {} compile error(s) left",
                report.editor_exit,
                report.editor_changes.scripts.len(),
                report.log.errors.len()
            ),
        );

        // 3. the Unity Systems agent finishes it with the target Editor
        let role_wt = self.worktrees.ensure(Role::UnitySystems, &idea)?;
        worktree::isolate_package_cache(&role_wt.path)?;
        up::write_editor_override(&role_wt.path, &plan.editor_path, &to)?;
        up::write_editor_override(&wt, &plan.editor_path, &to)?;
        let bp = up::upgrade_blueprint(&from, &to, &report.log, &report.editor_changes, &report.packages);
        report.stage = "agent".into();
        self.save_upgrade_report(report);
        self.launch_single_task(&idea, bp)?;
        self.clone().execute(idea.clone()).await;

        // 4. report
        report.agent = self.task_outcome(&idea, up::UPGRADE_TASK);
        let merged = self.verified(&idea).is_ok();
        report.stage = if merged { "ready" } else { "failed" }.into();
        if !merged {
            report.error = self.db.meta_get(&format!("merge-blocked:{idea}"))?.or(report.agent.blocked.clone()).or_else(||Some("The upgrade task did not finish. See the feature card.".into()));
        }
        report.finished_ms = Some(crate::db::now_ms());
        self.save_upgrade_report(report);
        if merged {
            self.toast("Unity upgrade ready", &format!("{} — Review changes, then Apply", report.headline()));
        } else {
            self.toast("Unity upgrade needs you", &report.headline());
        }
        Ok(())
    }

    /// Blueprint + tasks + approved gate for an idea whose worktree is already prepared.
    fn launch_single_task(&self, idea: &str, bp: FeatureBlueprint) -> Result<()> {
        let candidate=self.worktrees.candidate(idea)?;
        let role=self.worktrees.ensure(Role::UnitySystems,idea)?;
        let start=worktree::git(&role.path,&["rev-parse","HEAD"])?;
        let now=worktree::git(&candidate.path,&["rev-parse","HEAD"])?;
        let original=worktree::git(&self.paths.root,&["rev-parse",&worktree::integration_branch(idea)])?;
        anyhow::ensure!(original.trim()==start.trim()&&original.trim()!=now.trim(),"Unexpected upgrade base or no prepared changes");
        super::evidence::advance(&role.path,&role.branch,start.trim(),now.trim())?;
        self.db.meta_set(&format!("prepared-input:{idea}"),now.trim())?;
        self.db.set_blueprint(idea, &bp)?;
        self.bind_plan(idea,&bp)?;
        let nodes: Vec<_> = bp.to_dag()?.nodes().cloned().collect();
        self.db.upsert_tasks(idea, &nodes)?;
        self.set_gate(idea, GateState::Approved)?;
        self.emit(StudioEvent::BlueprintReady { idea: idea.into(), blueprint: Box::new(bp) });
        self.emit(StudioEvent::Dag { idea: idea.into(), nodes });
        Ok(())
    }

    fn task_outcome(&self, idea: &str, task: &str) -> AgentOutcome {
        self.db
            .tasks(idea)
            .unwrap_or_default()
            .into_iter()
            .find(|(n, _, _)| n.id == task)
            .and_then(|(_, _, summary)| summary)
            .map(|s| up::parse_agent_summary(&s))
            .unwrap_or_default()
    }

    fn save_upgrade_report(&self, r: &UpgradeReport) {
        if let Ok(j) = serde_json::to_string(r) {
            let _ = self.db.meta_set(&format!("{REPORT_KEY}{}", r.idea), &j);
        }
        let dir = self.paths.studio_dir().join("upgrades");
        if std::fs::create_dir_all(&dir).is_ok() {
            let _ = std::fs::write(dir.join(format!("{}.md", r.idea)), r.render_markdown());
        }
        self.emit(StudioEvent::log(Level::Debug, "upgrade", r.headline()));
    }

    /// Every upgrade this project ran (newest first).
    pub fn upgrade_reports(&self) -> Vec<UpgradeReport> {
        let mut v: Vec<UpgradeReport> = self.db.meta_prefixed(REPORT_KEY).unwrap_or_default().into_iter().filter_map(|(_, j)| serde_json::from_str(&j).ok()).collect();
        v.sort_by_key(|r| std::cmp::Reverse(r.started_ms));
        v
    }

    /// The Markdown report written next to the studio database.
    pub fn upgrade_report_path(&self, idea: &str) -> PathBuf {
        self.paths.studio_dir().join("upgrades").join(format!("{idea}.md"))
    }

    /// Still preparing / running in this process (a report stuck in a non-final stage that is
    /// not running was interrupted by an app restart — Discard it and start again).
    pub fn upgrade_running(&self, idea: &str) -> bool {
        active().as_ref().is_some_and(|s| s.contains(&(self.paths.root.clone(), idea.to_owned())))
    }

    // ------------------------------------------------------------------ dependency updates

    pub fn save_deps_check(&self, c: &DepsCheck) -> Result<()> {
        self.db.meta_set(DEPS_CHECK_KEY, &serde_json::to_string(c)?)
    }

    pub fn last_deps_check(&self) -> Option<DepsCheck> {
        serde_json::from_str(&self.db.meta_get(DEPS_CHECK_KEY).ok()??).ok()
    }

    /// Store `updates` as a bundle and queue it on the backlog (the autopilot runs it like any
    /// other item). Returns the backlog id.
    pub fn queue_dependency_updates(&self, updates: Vec<DependencyUpdate>) -> Result<i64> {
        if updates.is_empty() {
            bail!("no updates selected");
        }
        let queued = self.queued_update_ids();
        let fresh: Vec<DependencyUpdate> = updates.into_iter().filter(|u| !queued.contains(&u.id)).collect();
        if fresh.is_empty() {
            bail!("these updates are already queued or running");
        }
        let id = uuid::Uuid::now_v7().simple().to_string()[..16].to_owned();
        self.db.meta_set(&format!("{DEPS_BUNDLE_KEY}{id}"), &serde_json::to_string(&fresh)?)?;
        let labels = vec!["deps".to_string()];
        self.enqueue(&du::backlog_prompt(&id, &fresh), &labels, &[], 3)
    }

    /// Update ids already in a queued/running backlog bundle or an unfinished run.
    pub fn queued_update_ids(&self) -> HashSet<String> {
        let mut ids = HashSet::new();
        for item in self.db.backlog_items().unwrap_or_default() {
            if item.status.is_terminal() {
                continue;
            }
            if let Some(b) = du::backlog_marker(&item.prompt) {
                for u in self.bundle(b) {
                    ids.insert(u.id);
                }
            }
        }
        for r in self.dependency_runs() {
            if r.stage == "agent" {
                ids.extend(r.updates.into_iter().map(|u| u.id));
            }
        }
        ids
    }

    fn bundle(&self, id: &str) -> Vec<DependencyUpdate> {
        self.db.meta_get(&format!("{DEPS_BUNDLE_KEY}{id}")).ok().flatten().and_then(|j| serde_json::from_str(&j).ok()).unwrap_or_default()
    }

    /// Backlog entry point (`deps-update: <bundle>`).
    pub(crate) fn start_dependency_bundle(self: &Arc<Self>, bundle: &str) -> Result<String> {
        let updates = self.bundle(bundle);
        if updates.is_empty() {
            bail!("dependency bundle {bundle} not found (it was removed) — run the check again");
        }
        self.start_dependency_update(updates, Some(bundle.to_owned()))
    }

    /// Apply `updates` in a fresh worktree and start the verify task (no human gate — the
    /// result is a diff you Apply or Discard, like a Quick Edit).
    pub fn start_dependency_update(self: &Arc<Self>, updates: Vec<DependencyUpdate>, bundle: Option<String>) -> Result<String> {
        if updates.is_empty() {
            bail!("no updates selected");
        }
        if !crate::bootstrap::bundle_committed(&self.paths.root) {
            bail!("commit the studio bundle first (Setup → \"Commit studio bundle\")");
        }
        let bp = du::update_blueprint(&updates);
        let idea = self.db.create_idea(&bp.title, &bp.summary, TaskKind::QuickEdit.label(), Some(&format!("deps-update:{}", bundle.as_deref().unwrap_or("manual"))))?;
        self.db.meta_set(&format!("quick-edit:{idea}"), "1")?;
        self.emit(StudioEvent::IdeaCreated { idea: idea.clone(), title: bp.title.clone() });
        let mut run = DepsRun { idea: idea.clone(), bundle, started_ms: crate::db::now_ms(), stage: "agent".into(), updates: updates.clone(), ..Default::default() };
        let prepared = (|| -> Result<()> {
            let integ = self.worktrees.candidate(&idea)?;
            worktree::isolate_package_cache(&integ.path)?;
            du::apply_updates(&integ.path, &updates)?;
            let msg = format!("{}\n\n{}", bp.title, updates.iter().map(|u| format!("- {}", u.summary())).collect::<Vec<_>>().join("\n"));
            worktree::commit_all(&integ.path, &msg)?;
            let role_wt = self.worktrees.ensure(Role::UnitySystems, &idea)?;
            worktree::isolate_package_cache(&role_wt.path)?;
            self.launch_single_task(&idea, bp.clone())
        })();
        if let Err(e) = prepared {
            run.stage = "failed".into();
            run.error = Some(format!("{e:#}"));
            self.save_deps_run(&run);
            return Err(e);
        }
        self.save_deps_run(&run);
        self.log(Level::Info, "deps", format!("{idea}: {} — Unity Systems verifies it", bp.title));
        let this = self.clone();
        let id = idea.clone();
        tokio::spawn(async move {
            let idea = id;
            this.clone().execute(idea.clone()).await;
            run.agent = this.task_outcome(&idea, du::UPDATE_TASK);
            let merged = this.verified(&idea).is_ok();
            run.stage = if merged { "ready" } else { "failed" }.into();
            if !merged {
                run.error = this.db.meta_get(&format!("merge-blocked:{idea}")).ok().flatten().or(run.agent.blocked.clone()).or_else(||Some("The update task did not finish. See the feature card.".into()));
            }
            run.finished_ms = Some(crate::db::now_ms());
            this.save_deps_run(&run);
            this.emit(StudioEvent::BacklogChanged);
        });
        Ok(idea)
    }

    fn save_deps_run(&self, r: &DepsRun) {
        if let Ok(j) = serde_json::to_string(r) {
            let _ = self.db.meta_set(&format!("{DEPS_RUN_KEY}{}", r.idea), &j);
        }
    }

    /// Dependency-update features (newest first).
    pub fn dependency_runs(&self) -> Vec<DepsRun> {
        let mut v: Vec<DepsRun> = self.db.meta_prefixed(DEPS_RUN_KEY).unwrap_or_default().into_iter().filter_map(|(_, j)| serde_json::from_str(&j).ok()).collect();
        v.sort_by_key(|r| std::cmp::Reverse(r.started_ms));
        v
    }
}

#[cfg(test)]
mod tests {
    use super::Studio;
    use crate::codex::client::fake::{pair, FakeServer};
    use crate::config::StudioConfig;
    use crate::deps_update::{BumpKind, DependencyUpdate, UpdateSource};
    use serde_json::json;
    use std::path::{Path, PathBuf};
    use std::sync::Arc;
    use std::time::Duration;

    /// A studio-initialized repo (bundle committed) with a scripted app-server.
    async fn fixture() -> (Arc<Studio>, PathBuf, tempfile::TempDir, FakeServer, crate::events::EventRx) {
        let repo = crate::worktree::tests::init_repo();
        let root = repo.path().to_path_buf();
        std::fs::write(root.join(".gitignore"), "/worktrees/\n/Library/\n/_Staging/\n/.gamedev-studio/\n").unwrap();
        std::fs::create_dir_all(root.join(".gamedev-agent")).unwrap();
        std::fs::write(root.join(".gamedev-agent/GLOBAL_RULES.md"), "rules").unwrap();
        std::fs::create_dir_all(root.join("Packages/com.studio.agentbridge")).unwrap();
        std::fs::write(root.join("Packages/com.studio.agentbridge/package.json"), "{}").unwrap();
        crate::worktree::commit_all(&root, "bundle").unwrap();
        let mut cfg = StudioConfig::default();
        cfg.harness.notifications = false;
        cfg.unity.version="fixture-runner".into();
        let (tx, rx) = crate::events::channel();
        let studio = Studio::open(&root, cfg, tx).await.unwrap();
        let (client, fake) = pair();
        studio.inject_server(client).await;
        (studio, root, repo, fake, rx)
    }

    async fn wait_for(fake: &mut FakeServer, want: &str) -> serde_json::Value {
        loop {
            let m = fake.recv().await;
            if m["method"] == want {
                return m;
            }
            if m.get("id").is_some() && m.get("method").is_some() {
                fake.reply(&m, json!({})).await;
            }
        }
    }

    /// Answer the agent's thread/start + turn/start and finish the turn with `summary`.
    async fn finish_turn(fake: &mut FakeServer, summary: &str) {
        let ts = tokio::time::timeout(Duration::from_secs(60), wait_for(fake, "thread/start")).await.expect("thread/start");
        fake.reply(&ts, json!({"thread":{"id":"th1"},"model":"m"})).await;
        let turn = tokio::time::timeout(Duration::from_secs(30), wait_for(fake, "turn/start")).await.expect("turn/start");
        fake.reply(&turn, json!({"turn":{"id":"u1","items":[],"status":"inProgress"}})).await;
        fake.send(json!({"method":"item/agentMessage/delta","params":{"threadId":"th1","turnId":"u1","itemId":"m","delta":summary}})).await;
        fake.send(json!({"method":"turn/completed","params":{"threadId":"th1","turn":{"id":"u1","items":[],"status":"completed"}}})).await;
    }

    async fn wait_until(mut f: impl FnMut() -> bool, what: &str) {
        for _ in 0..600 {
            if f() {
                return;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        panic!("timed out waiting for {what}");
    }

    fn update(name: &str, from: &str, to: &str) -> DependencyUpdate {
        DependencyUpdate {
            id: format!("upm:{name}@{to}"),
            source: UpdateSource::UnityRegistry,
            name: name.into(),
            current: from.into(),
            candidate: to.into(),
            new_value: to.into(),
            bump: BumpKind::Minor,
            auto: true,
            changelog_url: None,
            notes: None,
            file: crate::deps_update::MANIFEST.into(),
        }
    }

    const SUMMARY: &str = "Done.\nCOMPILE: 0 errors\nTESTS EditMode: 12 passed, 0 failed\nTESTS PlayMode: 3 passed, 0 failed\nMANUAL FIXES NEEDED:\n- none\nNOTES: nothing broke\n";

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn dependency_update_runs_in_an_isolated_worktree_and_produces_a_diff() {
        let (studio, root, _repo, mut fake, _rx) = fixture().await;
        std::fs::write(root.join("Packages/manifest.json"), "{\n  \"dependencies\": {\n    \"com.unity.inputsystem\": \"1.14.0\"\n  }\n}\n").unwrap();
        std::fs::create_dir_all(root.join("ProjectSettings")).unwrap();
        std::fs::write(root.join("ProjectSettings/ProjectVersion.txt"),"m_EditorVersion: 6000.3.30f1\n").unwrap();
        crate::worktree::commit_all(&root, "manifest").unwrap();

        let bid = studio.queue_dependency_updates(vec![update("com.unity.inputsystem", "1.14.0", "1.19.0")]).unwrap();
        assert!(studio.queue_dependency_updates(vec![update("com.unity.inputsystem", "1.14.0", "1.19.0")]).is_err(), "no duplicate bundles");
        let item = studio.backlog().unwrap().into_iter().find(|i| i.id == bid).unwrap();
        assert_eq!(item.labels, ["deps"]);
        let bundle = crate::deps_update::backlog_marker(&item.prompt).unwrap().to_owned();

        let idea = studio.start_dependency_bundle(&bundle).unwrap();
        let integ = studio.worktrees.path_for(&format!("candidate-{idea}"));
        let m = std::fs::read_to_string(integ.join("Packages/manifest.json")).unwrap();
        assert!(m.contains("\"com.unity.inputsystem\": \"1.19.0\""), "{m}");
        assert!(integ.join(crate::worktree::ISOLATED_PACKAGE_CACHE_MARKER).is_file());
        let role = studio.worktrees.path_for(&format!("{}-{idea}", crate::roles::Role::UnitySystems.dir()));
        assert!(role.join(crate::worktree::ISOLATED_PACKAGE_CACHE_MARKER).is_file());
        assert!(std::fs::read_to_string(root.join("Packages/manifest.json")).unwrap().contains("1.14.0"), "your project is untouched until Apply");
        assert!(studio.is_quick_edit(&idea));

        finish_turn(&mut fake, SUMMARY).await;
        wait_until(|| studio.dependency_runs().iter().any(|r| r.idea == idea && r.stage != "agent"), "dependency run").await;
        let run = studio.dependency_runs().into_iter().find(|r| r.idea == idea).unwrap();
        assert_eq!(run.stage, "ready", "{run:?}");
        assert_eq!(run.agent.edit_mode.as_ref().map(|t| t.passed), Some(12));
        let diff = studio.feature_diff(&idea).unwrap();
        assert!(diff.files.iter().any(|f| f.path == "Packages/manifest.json"), "{diff:?}");
        assert!(studio.start_dependency_bundle("nope").is_err());
        studio.shutdown().await;
    }

    #[tokio::test]
    async fn upgrade_refuses_downgrades_and_missing_editors() {
        let (studio, root, _repo, _fake, _rx) = fixture().await;
        std::fs::create_dir_all(root.join("ProjectSettings")).unwrap();
        std::fs::write(root.join("ProjectSettings/ProjectVersion.txt"), "m_EditorVersion: 6000.3.30f1\n").unwrap();
        crate::worktree::commit_all(&root, "pv").unwrap();
        let plan = |v: &str, p: &Path| super::UnityUpgradePlan {
            target_version: v.into(),
            target_revision: None,
            editor_path: p.to_path_buf(),
            bundled: Default::default(),
            editor_timeout: Duration::from_secs(60),
        };
        let e = studio.start_unity_upgrade(plan("6000.0.1f1", &root.join("x"))).unwrap_err().to_string();
        assert!(e.contains("not newer"), "{e}");
        let e = studio.start_unity_upgrade(plan("6000.7.0f1", &root.join("missing-unity"))).unwrap_err().to_string();
        assert!(e.contains("not installed"), "{e}");
        assert!(studio.upgrade_reports().is_empty());
        studio.shutdown().await;
    }

    /// The whole flow with a fake Editor: a shell script that rewrites a script like the API
    /// Updater would, rewrites ProjectVersion.txt, writes an Editor.log with one compile error
    /// left and exits 1 — then the (scripted) agent finishes and the report is written.
    #[cfg(unix)]
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn unity_upgrade_end_to_end_with_a_fake_editor() {
        use std::os::unix::fs::PermissionsExt;
        let (studio, root, _repo, mut fake, _rx) = fixture().await;
        std::fs::create_dir_all(root.join("ProjectSettings")).unwrap();
        std::fs::write(root.join("ProjectSettings/ProjectVersion.txt"), "m_EditorVersion: 2022.3.62f3\nm_EditorVersionWithRevision: 2022.3.62f3 (96770f904ca7)\n").unwrap();
        std::fs::write(root.join("Packages/manifest.json"), "{\n  \"dependencies\": {\n    \"com.unity.inputsystem\": \"1.19.0\",\n    \"com.unity.ugui\": \"1.0.0\"\n  }\n}\n").unwrap();
        std::fs::write(root.join("Assets/_Project/Scripts/Spawner.cs"), "class Spawner { void A() { var e = Object.FindObjectsOfType<Enemy>(); } }\n").unwrap();
        crate::worktree::commit_all(&root, "project").unwrap();

        let bin = tempfile::tempdir().unwrap();
        let fake_unity = bin.path().join("Unity");
        std::fs::write(
            &fake_unity,
            r#"#!/bin/sh
[ -n "$FAKE_PROBE" ] && exit 0
while [ $# -gt 0 ]; do
  case "$1" in
    -projectPath) proj="$2"; shift ;;
    -logFile) log="$2"; shift ;;
  esac
  shift
done
f="$proj/Assets/_Project/Scripts/Spawner.cs"
sed 's/FindObjectsOfType<Enemy>()/FindObjectsByType<Enemy>(FindObjectsSortMode.None)/' "$f" > "$f.tmp" && mv "$f.tmp" "$f"
printf 'm_EditorVersion: 6000.7.0f1\nm_EditorVersionWithRevision: 6000.7.0f1 (abc123def456)\n' > "$proj/ProjectSettings/ProjectVersion.txt"
cat > "$log" <<'EOF'
[API Updater] Update finished with success (1 files updated).
Assets/_Project/Scripts/Save/SaveIds.cs(12,20): error CS0619: 'Object.GetInstanceID()' is obsolete: 'Use GetEntityId instead.'
Scripts have compiler errors.
EOF
exit 1
"#,
        )
        .unwrap();
        std::fs::set_permissions(&fake_unity, std::fs::Permissions::from_mode(0o755)).unwrap();
        // another test thread forking while the script was open for writing → ETXTBSY for a moment
        for _ in 0..100 {
            if std::process::Command::new(&fake_unity).env("FAKE_PROBE", "1").status().is_ok() {
                break;
            }
            std::thread::sleep(Duration::from_millis(20));
        }

        let bundled = [("com.unity.inputsystem".to_string(), "1.20.2".to_string()), ("com.unity.ugui".to_string(), "2.0.0".to_string())].into_iter().collect();
        let plan = super::UnityUpgradePlan { target_version: "6000.7.0f1".into(), target_revision: None, editor_path: fake_unity.clone(), bundled, editor_timeout: Duration::from_secs(60) };
        let idea = studio.start_unity_upgrade(plan.clone()).unwrap();
        assert!(studio.upgrade_running(&idea));
        assert!(studio.start_unity_upgrade(plan).is_err(), "one upgrade at a time");

        finish_turn(&mut fake, SUMMARY).await;
        wait_until(|| studio.upgrade_reports().iter().any(|r| r.idea == idea && matches!(r.stage.as_str(), "ready" | "failed")), "upgrade report").await;
        let report = studio.upgrade_reports().into_iter().find(|r| r.idea == idea).unwrap();
        assert_eq!(report.stage, "ready", "{report:#?}");
        assert_eq!(report.from, "2022.3.62f3");
        assert_eq!(report.editor_exit, Some(1));
        assert_eq!(report.log.errors.len(), 1);
        assert_eq!(report.editor_changes.scripts, ["Assets/_Project/Scripts/Spawner.cs"]);
        assert_eq!(report.packages.len(), 2);
        assert_eq!(report.agent.compile_errors, Some(0));
        wait_until(|| !studio.upgrade_running(&idea), "upgrade finished").await;

        let integ = studio.worktrees.path_for(&format!("candidate-{idea}"));
        let m = std::fs::read_to_string(integ.join("Packages/manifest.json")).unwrap();
        assert!(m.contains("\"com.unity.inputsystem\": \"1.20.2\"") && m.contains("\"com.unity.ugui\": \"2.0.0\""), "{m}");
        assert!(std::fs::read_to_string(integ.join("ProjectSettings/ProjectVersion.txt")).unwrap().contains("6000.7.0f1 (abc123def456)"));
        // the agent's worktree compiles with the target Editor
        let role = studio.worktrees.path_for(&format!("{}-{idea}", crate::roles::Role::UnitySystems.dir()));
        assert_eq!(crate::unity::UnityBridge::new(&role, None).unity_exe.as_deref(), Some(fake_unity.as_path()));
        // the agent got the remaining error and the hint
        let bp = studio.db.idea(&idea).unwrap().unwrap().blueprint.unwrap();
        assert!(bp.tasks[0].detail.contains("SaveIds.cs(12,20)") && bp.tasks[0].detail.contains("GetEntityId"), "{}", bp.tasks[0].detail);
        // report on disk; your project untouched until Apply
        let md = std::fs::read_to_string(studio.upgrade_report_path(&idea)).unwrap();
        assert!(md.contains("# Unity upgrade 2022.3.62f3 → 6000.7.0f1"));
        assert!(std::fs::read_to_string(root.join("ProjectSettings/ProjectVersion.txt")).unwrap().contains("2022.3.62f3"));
        let diff = studio.feature_diff(&idea).unwrap();
        assert!(diff.files.iter().any(|f| f.path == "Assets/_Project/Scripts/Spawner.cs"), "{diff:?}");
        assert!(diff.files.iter().any(|f| f.path == "ProjectSettings/ProjectVersion.txt"), "{diff:?}");
        studio.shutdown().await;
    }
}
