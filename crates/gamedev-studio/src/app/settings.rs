//! Settings: everything in `%APPDATA%\gamedev-studio\config.toml`, editable in-app.

#[path = "shared_workflows.rs"]
mod shared_workflows;
#[path = "cloud_preferences.rs"]
mod cloud_preferences;
#[path = "cloud_submission.rs"]
mod cloud_submission;
#[path = "job_review.rs"]
mod job_review;
#[path = "checkpoint_report.rs"]
mod checkpoint_report;
#[path = "manual_sync.rs"]
mod manual_sync;
#[path = "workspace_status.rs"]
mod workspace_status;
use super::StudioApp;
use crate::widgets::{button, primary, theme::*, TextInput};
use gpui::{div, prelude::*, rgb, Context, Entity, SharedString};
use studio_core::config::StudioConfig;
use studio_core::events::Level;

#[derive(Default, Clone)]
struct Connection {
    report_owner: Option<std::sync::Weak<studio_core::engine::Studio>>,
    reports: workspace_status::Reports,
    manual: manual_sync::Ledger,
    conflicting: bool,
    message: String,
    phone: String,
    head: String,
    route: String,
    jobs: String,
    receipt: String,
    submitted: workspace_status::JournalSummary,
    repeat_job: Option<String>,
    checkpoint: checkpoint_report::Evidence,
    checkpoint_at: Option<std::time::Instant>,
    jobs_at: Option<std::time::Instant>,
    route_at: Option<std::time::Instant>,
    phone_at: Option<std::time::Instant>,
    tools: Vec<String>,
    cloud_flows: Vec<super::cloud_records::CloudFlow>,
    flow_error: bool,
    queue: cloud_preferences::Queue,
    queue_owner: std::sync::Weak<studio_core::engine::Studio>,
    job_session: Option<std::sync::Arc<()>>,
    connected: bool,
    resume_checked: bool,
    watch_open: bool,
    disconnected: bool,
    retry_at: Option<std::time::SystemTime>,
    failures: u8,
    activity_delayed: bool,
    sync_limited: bool,
    activity_limited: bool,
    linked_paused: bool,
    pending_pair: Option<(&'static str, String)>,
}
impl Connection {
    fn queue_live(&self, studio: &std::sync::Arc<studio_core::engine::Studio>) -> bool {
        self.connected && self.watch_open && !self.disconnected
            && self.queue_owner.ptr_eq(&std::sync::Arc::downgrade(studio))
    }
    fn close_queue(&mut self) {
        self.job_session = Some(std::sync::Arc::new(()));
        self.queue.close();
        self.queue_owner = Default::default();
    }

    // Use wall time for backoff so time asleep counts towards the deadline.
    fn claim_resume(&mut self, now: std::time::SystemTime) -> bool {
        if self.watch_open || self.disconnected || self.connected { return false; }
        if self.resume_checked && !self.retry_at.is_some_and(|at| now >= at) { return false; }
        self.resume_checked = true;
        self.retry_at = None;
        true
    }
    fn retry_later(&mut self, now: std::time::SystemTime) {
        if self.disconnected { return; }
        let delay = (5u64 << self.failures.min(4)).min(60);
        self.failures = self.failures.saturating_add(1);
        self.retry_at = Some(now + std::time::Duration::from_secs(delay));
        self.message = format!("Connection interrupted. Retrying in {delay}s…");
    }
}
type Connections = std::sync::Arc<std::sync::Mutex<std::collections::HashMap<std::path::PathBuf, Connection>>>;

fn valid_workspace(name: &str) -> bool {
    (3..=80).contains(&name.len()) && name.bytes().all(|c| c.is_ascii_alphanumeric() || b"-_".contains(&c))
}

// Reopening a project can create a new Studio at the same path. A retry
// belongs to the instance that started the adapter, including while queued.
fn retry_session<T>(owner: &std::sync::Arc<T>, current: Option<std::sync::Arc<T>>) -> Option<std::sync::Arc<T>> {
    current.filter(|active| std::sync::Arc::ptr_eq(owner, active))
}

// Only typed messages reach Activity. Ignore unknown output, including raw diagnostics.
fn session_message(line: &str) -> Option<(Level, String)> {
    let info = |s: &str| Some((Level::Info, s.to_owned()));
    let warn = |s: &str| Some((Level::Warn, s.to_owned()));
    match line {
        "MAGS_EXPORTED" => info("Phone profile saved. Send the new JSON to your iPhone and import it on the welcome screen."),
        "MAGS_NO_PHONE" => warn("This service profile needs a dedicated mobile client before it can export an iPhone profile."),
        "MAGS_PHONE_OK" => info("Both phone replies verified at test checkpoint 4."),
        "MAGS_IMPORTED" => info("Service profile saved. Test the connection before pairing."),
        "MAGS_CONNECTED" => info("Connected. Watching for changes."),
        "MAGS_VERIFIED" => info("Account, event feed and workspace verified."),
        "MAGS_EMPTY" => info("Access verified. No checkpoint yet. Start with Pair local first."),
        "MAGS_SYNCED" => info("Project checkpoint verified."),
        "MAGS_CONFLICT" => warn("Conflicting edits. Review both copies before resuming."),
        "MAGS_SYNC_LIMIT" | "MAGS_ACTIVITY_LIMIT" => warn("Cloud request limit reached. Local work continues. MAGS will retry automatically."),
        "MAGS_SYNC_RESTRICTED" => warn("Project files need a privacy review. Only workflow status was synced."),
        "MAGS_RETRY" => warn("Checkpoint incomplete. Keeping local edits and retrying."),
        "MAGS_ACTIVITY_DELAYED" => warn("Companion activity is delayed. Retrying automatically."),
        "MAGS_ACTIVITY_CURRENT" => info("Companion activity is up to date."),
        "MAGS_LINKED_PAUSED" => warn("A linked worktree needs its original pairing. Main project sync is still active."),
        "MAGS_LINKED_CURRENT" => info("Linked worktrees verified."),
        "MAGS_UNPAIRED" => warn("Enter a pairing name to connect this folder."),
        "MAGS_ACTIVE" => info("Session already active. Disconnect to retest or switch mode."),
        "MAGS_FIRST_PAIR" => warn("Pairing stopped before file transfer. Open a new empty project folder for this cloud workspace, or pair this folder with a new workspace of its own."),
        "MAGS_LOCKED" => warn("The project’s pairing file belongs to a different workspace or could not be verified. Open the folder linked to the intended workspace."),
        "MAGS_INVALID_PAIR" => warn("Check the saved folder, account and branch before reconnecting."),
        "MAGS_RESUME_UNAVAILABLE" => warn("Unlock the Mac Keychain to keep this project signed in after relaunch."),
        "MAGS_MISMATCH" => warn("This folder already has a different pairing. Use its original name."),
        "MAGS_STORAGE_UNAVAILABLE" => warn("Signed in. Git storage for this workspace is unavailable. Check the gateway’s GitHub connection, then retry pairing."),
        "MAGS_SIGNIN_FAILED" => warn("Sign-in did not finish. Retry and complete the browser sign-in for this service account."),
        "MAGS_NO_REMOTE" => warn("Cloud project missing. Check the name or pair local first."),
        _ => {
            let tokens: Vec<_> = line.split(' ').collect();
            match tokens.as_slice() {
                ["MAGS_PHONE", code] if code.len()==16 && code.bytes().all(|c| c.is_ascii_hexdigit()) =>
                    info(&format!("On iPhone, enter {code} in Sync → Test both directions.")),
                ["MAGS_QUEUED", id] if super::cloud_records::valid_job(id) =>
                    info(&format!("Submitted to cloud · {id}")),
                ["MAGS_HEAD", rev] => info(&format!("Checkpoint {}", checkpoint_report::parse(rev)?)),
                ["MAGS_JOBS", active, review] => info(&format!("{} active cloud jobs · {} cloud reviews",active.parse::<u32>().ok()?,review.parse::<u32>().ok()?)),
                ["MAGS_ROUTE", mode @ ("cloud" | "local"), name] if valid_workspace(name) =>
                    info(&format!("{} · {name}", if *mode == "cloud" { "Cloud project" } else { "Local first" })),
                _ => None,
            }
        }
    }
}

fn cloud_payload(action: &str, input: &str) -> Option<String> {
    let (role, tool) = action.split_once('/')?;
    if !valid_workspace(role) || !valid_workspace(tool) || input.trim().is_empty() { return None; }
    if action == "studio/codex" {
        if input.len() > 8192 { return None; }
    } else if !serde_json::from_str::<serde_json::Value>(input).ok()?.is_object() { return None; }
    let json = serde_json::json!({"action":action,"input":input}).to_string();
    (json.len() <= 65536).then_some(json)
}

fn adapter_fact(name: &str, value: &str, at: Option<std::time::Instant>, current: bool) -> String {
    if at.is_none() || value.is_empty() {
        return format!("{name}   ·   Unknown");
    }
    let source = if current { "Current adapter session" } else { "Last adapter report" };
    let age = super::workspace::sections::age(at);
    format!("{name}   ·   {value}   ·   {source}   ·   {age}")
}

fn service_facts(view: &Connection, live: bool, local: workspace_status::JournalSummary) -> gpui::Div {
    let (session, tone) = view.status(live);
    let (checkpoint, checkpoint_color) = view.checkpoint_line(live && view.connected);
    let route = adapter_fact("Adapter route", &view.route, view.route_at, live);
    let jobs = adapter_fact(
        "Adapter jobs", &view.jobs, view.jobs_at,
        live && !view.activity_delayed && !view.activity_limited,
    );
    let device = if view.phone.starts_with("Both phone replies verified") {
        format!("iPhone test   ·   Both replies verified   ·   {}", super::workspace::sections::age(view.phone_at))
    } else if view.phone.is_empty() { "iPhone test   ·   Not verified".to_owned() }
      else if view.phone.starts_with("Test incomplete") { "iPhone test   ·   Incomplete".to_owned() }
      else { "iPhone test   ·   Awaiting both verified replies".to_owned() };
    let (receipt, receipt_tone) = local.label();
    div().flex().flex_col().gap_1().p_2().rounded_md().bg(rgb(0x181b20)).text_xs()
        .child(div().text_color(rgb(tone)).child(session))
        .when(view.disconnected && session != "Disconnected", |d| d.child("Adapter connection   ·   Disconnected"))
        .child(route)
        .child(device)
        .child(div().text_color(rgb(checkpoint_color)).child(checkpoint))
        .child(jobs)
        .child(div().text_color(rgb(receipt_tone)).child(receipt))
        .child(div().text_color(rgb(MUTED)).child("Manifest digest and device acknowledgement unavailable from this adapter"))
}

pub struct SettingsForm {
    #[cfg(debug_assertions)]
    manual_lab: manual_sync::check::Lab,
    workspace_status: workspace_status::SessionUi,
    workspace: Entity<TextInput>,
    workflow_prompt: Entity<TextInput>,
    cloud_choices: std::collections::HashMap<String,bool>,
    cloud_confirmation: Option<(std::path::PathBuf,String,String)>,
    cloud_action: Entity<TextInput>,
    cloud_request: Entity<TextInput>,
    sync_review: Option<manual_sync::impact::Review>,
    job_review: Option<std::sync::Arc<job_review::Review>>,
    job_notice: Option<&'static str>,
    connections: Connections,
    pub unity_path: Entity<TextInput>,
    pub build_dir: Entity<TextInput>,
    pub parallel: Entity<TextInput>,
    pub lease: Entity<TextInput>,
    pub retries: Entity<TextInput>,
    pub seed_gb: Entity<TextInput>,
    pub auto_approve: Entity<TextInput>,
    pub ap_parallel: Entity<TextInput>,
    pub ap_scripts: Entity<TextInput>,
    pub ap_assets: Entity<TextInput>,
    pub lib_folders: Entity<TextInput>,
    pub lib_mb: Entity<TextInput>,
    pub update_repo: Entity<TextInput>,
    pub draft: StudioConfig,
    synced: crate::backend::preferences::Values,
}

fn input(cx: &mut Context<StudioApp>, placeholder: &str, value: String) -> Entity<TextInput> {
    cx.new(|cx| {
        let mut t = TextInput::new(cx, placeholder, false);
        t.text = value;
        t
    })
}

impl SettingsForm {
    pub fn new(cfg: &StudioConfig, cx: &mut Context<StudioApp>) -> Self {
        cx.observe_self(|app, _| {
            app.retire_job_review();
            app.retire_sync_review();
        }).detach();
        Self {
            sync_review: None,
            job_review: None,
            job_notice: None,
            synced: crate::backend::preferences::values(cfg),
            workflow_prompt: cx.new(|cx| TextInput::new(cx, "Feature request or review feedback", true)),
            cloud_choices: Default::default(),
            cloud_confirmation: None,
            workspace: input(cx, "Pairing name from your desktop or phone", String::new()),
            cloud_action: input(cx, "role/tool", "studio/codex".into()),
            cloud_request: cx.new(|cx| TextInput::new(cx, "Codex request or tool arguments as JSON", true)),
            connections: Default::default(),
            workspace_status: Default::default(),
            #[cfg(debug_assertions)]
            manual_lab: Default::default(),
            unity_path: input(cx, r"Auto-detect from Unity Hub", cfg.unity.editor_path.as_ref().map(|p| p.display().to_string()).unwrap_or_default()),
            build_dir: input(cx, "Build output folder (relative to project)", cfg.unity.build_output_dir.clone()),
            parallel: input(cx, "Max agents running at once", cfg.harness.max_parallel_agents.to_string()),
            lease: input(cx, "Stall lease (seconds)", cfg.harness.lease_secs.to_string()),
            retries: input(cx, "Retries per task", cfg.harness.max_task_retries.to_string()),
            seed_gb: input(cx, "Seed worktree Library up to N GB (0 = off)", cfg.harness.seed_library_max_gb.to_string()),
            auto_approve: input(cx, "Auto-approve sandbox escalations (regexes, comma separated)", cfg.harness.auto_approve_commands.join(", ")),
            ap_parallel: input(cx, "Workflows executing at once", cfg.autopilot.max_parallel_features.to_string()),
            ap_scripts: input(cx, "Auto-approve: max scripts", cfg.autopilot.max_scripts.to_string()),
            ap_assets: input(cx, "Auto-approve: max assets", cfg.autopilot.max_assets.to_string()),
            lib_folders: input(
                cx,
                r"Asset pack folders (Kenney, Quaternius, itch bundles…), separated by ;",
                cfg.asset_library.folders.iter().map(|p| p.display().to_string()).collect::<Vec<_>>().join("; "),
            ),
            lib_mb: input(cx, "Max download per fetch (MB)", cfg.asset_library.max_download_mb.to_string()),
            update_repo: input(cx, "Update repository (GitHub owner/name)", cfg.updates.repo.clone()),
            draft: cfg.clone(),
        }
    }
}

impl StudioApp {
    // Bind the control to the project it was rendered for, even during a project switch.
    pub(super) fn tool_mode_button(&self, id: &'static str, studio: std::sync::Arc<studio_core::engine::Studio>, cx: &mut Context<Self>) -> gpui::Stateful<gpui::Div> {
        let on = studio.auto_accept_tools();
        button(id, if on { "Auto-accept on · Turn off" } else { "Auto-accept all project tools" }, WARN)
            .on_click(cx.listener(move |this, _, _, cx| {
                if !this.backend.studio().is_some_and(|active| std::sync::Arc::ptr_eq(&active, &studio)) { return; }
                if let Err(error) = studio.set_auto_accept_tools(!on) {
                    this.backend.log(Level::Error, "tools", format!("Tool approval setting failed. {error:#}"));
                }
                cx.notify();
            }))
    }

    pub(super) fn resume_paired_folder(&self) {
        let Some(studio) = self.backend.studio() else { return };
        let root = &studio.paths.root;
        {
            let Ok(mut connections) = self.settings.connections.lock() else { return };
            let connection = connections.entry(root.clone()).or_default();
            connection.bind_reports(&studio);
            if !connection.claim_resume(std::time::SystemTime::now()) { return; }
            connection.submitted.observe_resume(workspace_status::ReadStamp::begin(),cloud_submission::checked_counts(&studio.db).ok());
        }
        let marker = root.join(".mags-workspace.json");
        if std::fs::symlink_metadata(marker).is_ok_and(|m| m.is_file() && m.len() <= 4096)
            && studio.db.meta_get("mags-sync-paused").is_ok_and(|v| v.as_deref() != Some("yes"))
        {
            self.start_project_session(root, "watch", None, true, None);
        }
    }

    fn project_session(&self, root: &std::path::Path, action: &'static str, argument: Option<std::ffi::OsString>) {
        self.start_project_session(root,action,argument,false,None);
    }

    fn start_project_session(&self, root: &std::path::Path, action: &'static str, argument: Option<std::ffi::OsString>, automatic: bool, repeat: Option<&str>) {
        self.start_bound_session(root, action, argument, automatic, repeat, None);
    }

    fn start_bound_session(&self, root: &std::path::Path, action: &'static str, argument: Option<std::ffi::OsString>, automatic: bool, repeat: Option<&str>, review: Option<std::sync::Arc<job_review::Review>>) {
        self.start_checked_session(root, action, argument, automatic, repeat, review, None);
    }

    fn manual_sync_gate(&self) -> Option<manual_sync::Gate> {
        self.editor_visible().then(||manual_sync::Gate::capture(self.manual_sync_state()))
    }

    fn start_checked_session(&self, root: &std::path::Path, action: &'static str, argument: Option<std::ffi::OsString>, automatic: bool, repeat: Option<&str>, review: Option<std::sync::Arc<job_review::Review>>, sync_scope: Option<&manual_sync::Scope>) {
        let Some(studio) = self.backend.studio().filter(|s| s.paths.root == root) else { return };
        if review.as_ref().is_some_and(|r| !r.owns(&studio)) { return; }
        let watch = matches!(action, "watch" | "pair-cloud" | "pair-local");
        let state = self.settings.connections.clone();
        state.lock().unwrap().entry(root.to_owned()).or_default().bind_reports(&studio);
        if action == "stop" {
            let mut map = state.lock().unwrap();
            let view = map.entry(root.to_owned()).or_default();
            view.disconnected = true;
            view.reset_reports();
            view.close_queue();
            view.retry_at = None;
            if let Err(error) = studio.db.meta_set("mags-sync-paused","yes") {
                self.backend.log(Level::Warn,"sync",format!("Could not save the disconnect preference: {error}"));
            }
        }
        let cfg = self.backend.config();
        let adapter=studio_core::config::studio_config_dir().and_then(|dir|{
            if let Some(path)=&cfg.harness.studio_mcp_exe {
                return trusted_adapter(path,&dir).then(||path.clone());
            }
            // Older desktop versions can save the config without the paired adapter field.
            let mut installed=std::fs::read_dir(&dir).ok()?.flatten().map(|e|e.path()).filter(|p|trusted_adapter(p,&dir));
            let first=installed.next()?;
            installed.next().is_none().then_some(first)
        });
        let Some(adapter)=adapter else {
            let msg = "Install the MAGS service adapter and restart the app to connect.";
            state.lock().unwrap().entry(root.to_owned()).or_default().message = msg.into();
            self.backend.log(Level::Warn, "sync", msg);
            return;
        };
        #[cfg(target_os = "macos")]
        if matches!(action,"tool-library"|"repository") {
            let result = std::env::current_exe().and_then(|exe|
                std::process::Command::new(exe.with_file_name("mags-workspace"))
                    .arg(&adapter).arg(root).arg(std::process::id().to_string()).arg(action).spawn());
            if let Err(e) = result { self.backend.log(Level::Error, "tools", format!("Could not open the tool library. {e}")); }
            return;
        }
        let submission = if action == "submit" {
            use cloud_submission::Decision;
            // Preserve the existing SQL claim. Fence a reviewed request at
            // its admission boundary, including a reopen at the same path.
            let guard = if let Some(r) = &review {
                let mut map = state.lock().unwrap();
                let view = map.entry(root.to_owned()).or_default();
                if retry_session(&studio,self.backend.studio()).is_none()
                    || !r.matches_connection(&studio,view,true) || repeat != r.repeat.as_deref() {
                    view.message = "Cloud context changed. Review the request again.".into();
                    return;
                }
                Some(map)
            } else { None };
            let decision = argument.as_deref().and_then(|s|s.to_str())
                .and_then(|body| cloud_submission::claim(&studio.db, body, repeat).ok());
            drop(guard);
            let observed = workspace_status::ReadStamp::begin();
            let counts = cloud_submission::counts(&studio.db).ok();
            let mut map = state.lock().unwrap();
            let view = map.entry(root.to_owned()).or_default();
            if view.reports_for(&studio) { view.submitted.observe(observed, counts); }
            view.repeat_job = None;
            view.receipt.clear();
            match decision {
                Some(Decision::Send(ticket)) => Some(ticket),
                Some(Decision::Known(id)) => {
                    view.message = "This task already has a receipt. No second job was sent.".into();
                    view.receipt = format!("Existing job · {id}");
                    view.repeat_job = Some(id);
                    return;
                }
                Some(Decision::Uncertain) => {
                    view.message = "This request is pending or its outcome is unknown. Check the original job feed. Resubmission blocked.".into();
                    return;
                }
                None => {
                    view.message = "Could not verify the local submission record. Nothing sent.".into();
                    return;
                }
            }
        } else {None};
        let root = root.to_owned();
        if watch {
            let mut map = state.lock().unwrap();
            let view = map.entry(root.clone()).or_default();
            if view.watch_open || (automatic && view.disconnected) { return; }
            view.reset_reports();
            view.queue.close();
            view.queue_owner = std::sync::Arc::downgrade(&studio);
            view.watch_open = true;
            view.resume_checked = true;
            view.disconnected = false;
            view.retry_at = None;
        }
        let b = self.backend.clone();
        let start = if action == "stop" { "Disconnecting…" } else { "Checking connection. Complete browser sign-in if requested." };
        let sync_scene = if action=="sync" { self.manual_sync_scene(&root) } else { None };
        let scene_gate = if action=="sync" { self.manual_sync_gate() } else { None };
        let impact = sync_scope.and_then(|v| v.review.clone());
        if action=="sync" && self.editor_visible() && impact.is_none() { return; }
        let mut once = None;
        let mut report = {
            let mut map = state.lock().unwrap();
            let view = map.entry(root.clone()).or_default();
            if action == "sync" {
                if !view.reports_for(&studio) { return; }
                if view.manual.pending() || view.checkpoint.rejected.is_some() {return;}
                if !sync_scope.is_some_and(|scope|scope.matches(view)) {
                    view.message = "Checkpoint context changed. Check the selected folder again.".into();
                    return;
                }
                if let Some((issue,true)) = sync_scene {
                    view.message = issue.into();
                    return;
                }
                view.pending_pair=None;
                let Some(request) = view.reserve_sync() else { return; };
                once = Some(request);
            }
            if action == "phone-test" {
                view.phone.clear();
                view.phone_at=None;
            }
            view.message=start.into();
            view.reports.issue(action)
        };
        b.log(Level::Info, "sync", start);
        self.backend.spawn("sync", async move {
            use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
            use std::process::Stdio;
            let mut reported_error = false;
            let mut needs_user = false;
            let mut watching = false;
            let mut started = false;
            let mut acknowledged = false;
            let result: anyhow::Result<()> = async {
                if let Some(r) = &review {
                    let valid = retry_session(&studio,b.studio()).is_some()
                        && state.lock().unwrap().get(&root).is_some_and(|v| r.matches_connection(&studio,v,false));
                    // No adapter has started. The existing never_started path
                    // releases this exact local claim without any retry.
                    anyhow::ensure!(valid, "Cloud context changed before submission.");
                }
                let mut argument = argument;
                let input = if action=="submit" { argument.take().and_then(|s| s.into_string().ok()) } else { None };
                let reviews = matches!(action, "watch" | "pair-cloud" | "pair-local");
                let mut command = studio_proc::tokio_command(&adapter);
                command.env("MAGS_ELEVEN_V4", if reviews { "1" } else { "0" })
                    .env("MAGS_COMPOSER_V2", if reviews { "1" } else { "0" })
                    .env("MAGS_DEVLOG_V1", if reviews { "1" } else { "0" })
                    .env("MAGS_PAUSE_V1", if reviews { "1" } else { "0" })
                    .env("MAGS_HANDOFF_V1", if reviews { "1" } else { "0" })
                    .env("MAGS_DESKTOP_REVIEW_V2", if reviews { "1" } else { "0" })
                    .env("MAGS_DESKTOP_RUN_V1","1").env("MAGS_DESKTOP_RETRY_V1","1").env("MAGS_RESUME_PAIRING",if automatic { "1" } else { "0" }).args(["--mags-session", action]).arg(&root).arg(std::process::id().to_string()).args(argument)
                    .current_dir(adapter.parent().unwrap()).stdin(if input.is_some() || reviews { Stdio::piped() } else { Stdio::null() }).stdout(Stdio::piped()).stderr(Stdio::null())
                    // A watch observes this PID and parks unfinished attempts
                    // before exiting. Other one-shot children die with the UI.
                    .kill_on_drop(!reviews);
                let mut child = if let Some(request) = &mut once {
                    if let Some(gate) = scene_gate {
                        request.guard_checkpoint();
                        // A read-only, same-session scene check. No lock spans
                        // Unity I/O and no adapter has been started at this point.
                        let valid = state.lock().unwrap().get(&root).is_some_and(|v| v.reports_for(&studio)
                            && request.current(v, &report, &studio, b.studio().as_ref()) && request.ready(v));
                        anyhow::ensure!(valid, "Project or checkpoint changed before manual sync.");
                        if !request.check_scenes(gate, &root).await { return Ok(()); }
                    }
                    if let Some(plan)=impact {
                        // Recheck local refs and the binding outside every UI
                        // lock. A slow check may also expire the Unity guard.
                        if !request.recheck_files(plan,&root).await {return Ok(());}
                    }
                    // Serialize the final check with both project activation and
                    // binding changes. No lock crosses an await or child wait.
                    let map = state.lock().unwrap();
                    let active = b.studio.lock().unwrap();
                    let valid = map.get(&root).is_some_and(|v| v.reports_for(&studio)
                        && request.current(v, &report, &studio, active.as_ref()) && request.ready(v));
                    anyhow::ensure!(valid, "Project or checkpoint changed before manual sync.");
                    if !request.scenes_fresh() { return Ok(()); }
                    command.spawn()?
                } else { command.spawn()? };
                started = true;
                if let Some(input) = input {
                    let mut stdin = child.stdin.take().unwrap();
                    stdin.write_all(input.as_bytes()).await?;
                    stdin.shutdown().await?;
                }
                let mut review_pipe = child.stdin.take();
                // Collect public per-project reports off the approval path. A slow
                // history query must never prevent a live tool decision.
                let mut report_job:Option<tokio::task::JoinHandle<serde_json::Value>>=None;
                let mut next_report=std::time::Instant::now();
                let mut sync_failures = crate::backend::preferences::Values::new();
                let mut lines = BufReader::new(child.stdout.take().unwrap()).lines();
                while let Some(line) = lines.next_line().await? {
                    if let Some(request) = &mut once {
                        // Drain a retired process without replaying it or accepting
                        // progress, commands or receipts in another Studio.
                        if !state.lock().unwrap().get(&root).is_some_and(|v| v.reports_for(&studio)
                            && request.current(v, &report, &studio, b.studio().as_ref())) {continue;}
                        if !request.observe(&line) { continue; }
                        // A later conflict or failed exit overrides the acknowledgement.
                        if line == "MAGS_SYNCED" { continue; }
                    }
                    if matches!(line.as_str(), "MAGS_LOCKED" | "MAGS_UNPAIRED" | "MAGS_MISMATCH" |
                        "MAGS_FIRST_PAIR" | "MAGS_SIGNIN_FAILED" | "MAGS_NO_REMOTE" | "MAGS_INVALID_PAIR") {
                        needs_user = true;
                        reported_error = true;
                    }
                    if line == "MAGS_CONNECTED" {
                        let mut map = state.lock().unwrap();
                        let entry = map.entry(root.clone()).or_default();
                        if !watch || !entry.reports_for(&studio) || !entry.reports.current(&report) {continue;}
                        if entry.disconnected { return Ok(()); }
                        entry.failures = 0;
                        watching = true;
                        if let Err(error) = studio.db.meta_set("mags-sync-paused","no") {
                            b.log(Level::Warn,"sync",format!("Could not save the reconnect preference: {error}"));
                        }
                    }
                    if let Some(raw)=line.strip_prefix("MAGS_CLOUD_PREFS ") {
                        if reviews && watching {
                            let active = b.studio().is_some_and(|s| std::sync::Arc::ptr_eq(&s, &studio));
                            let mut map = state.lock().unwrap();
                            if let Some(view) = map.get_mut(&root).filter(|v| v.queue_live(&studio)) {
                                if active { view.queue.receive(raw); } else { view.queue.suspend(); }
                            }
                        }
                        continue;
                    }
                    if let Some(raw) = line.strip_prefix("MAGS_SETTINGS ") {
                        if reviews && watching && raw.len()<=8192 && b.studio().is_some_and(|s|s.paths.root==root && std::sync::Arc::ptr_eq(&s,&studio)) {
                            sync_failures=b.receive_settings(raw);
                        }
                        continue;
                    }
                    if let Some(nonce) = line.strip_prefix("MAGS_DESKTOP_REVIEW ") {
                        // Transient, adapter-initiated exchange. Tool arguments must
                        // never become a project file, database entry, or log line.
                        if nonce.len() == 36 && nonce.bytes().all(|c| c.is_ascii_hexdigit() || c == b'-') {
                            if let Some(pipe) = review_pipe.as_mut() {
                                let mut response = serde_json::json!({"nonce":nonce, "tool":null});
                                if let Some(active) = b.studio().filter(|s| s.paths.root == root && std::sync::Arc::ptr_eq(s, &studio)) {
                                    response["cloudEdit"] = serde_json::Value::Null;
                                    response["preferences"]=serde_json::json!(crate::backend::preferences::values(&b.config()));
                                    response["settingsFailed"]=serde_json::json!(&sync_failures);
                                    if report_job.as_ref().is_some_and(|h|h.is_finished()) {
                                        if let Some(done)=report_job.take(){
                                            if let Ok(report)=done.await { response["projectReports"]=report; }
                                        }
                                    }
                                    if report_job.is_none()&&std::time::Instant::now()>=next_report {
                                        let owner=active.clone();
                                        report_job=Some(tokio::task::spawn_blocking(move||owner.companion_reports()));
                                        next_report=std::time::Instant::now()+std::time::Duration::from_secs(60);
                                    }
                                    let live=active.clone();
                                    if let Ok((assets,merges,repairs))=tokio::task::spawn_blocking(move||(studio_core::phone_assets::pending(&live.paths.root,&live.db),live.phone_merges(),live.phone_repairs())).await {
                                        response["repairs"]=repairs;
                                        response["merges"]=merges;
                                        response["assets"]=assets;
                                    }
                                    if let Some(pending) = active.pending_tool() {
                                        response["tool"] = match pending.companion_view() {
                                            Some((id, body)) => serde_json::json!({"id":id, "body":body}),
                                            None => serde_json::json!({"local":true}),
                                        };
                                    }
                                }
                                // Revalidate after the asynchronous report reads, just before delivery.
                                if reviews && watching {
                                    let active = b.studio().is_some_and(|s| std::sync::Arc::ptr_eq(&s, &studio));
                                    let mut map = state.lock().unwrap();
                                    if let Some(view) = map.get_mut(&root).filter(|v| v.queue_live(&studio)) {
                                        if active && response.get("cloudEdit").is_some() {
                                            response["cloudEdit"] = view.queue.dispatch().unwrap_or_default();
                                        } else {
                                            view.queue.suspend();
                                        }
                                    }
                                }
                                let mut bytes = serde_json::to_vec(&response)?;
                                bytes.push(b'\n');
                                if !matches!(tokio::time::timeout(std::time::Duration::from_secs(2), pipe.write_all(&bytes)).await, Ok(Ok(()))) {
                                    review_pipe = None;
                                    if reviews && watching {
                                        let mut map = state.lock().unwrap();
                                        if let Some(view) = map.get_mut(&root).filter(|v| v.queue_live(&studio)) {
                                            view.close_queue();
                                        }
                                    }
                                }
                            }
                        }
                        continue;
                    }
                    if let Some(raw)=line.strip_prefix("MAGS_CLOUD_FILM "){
                        if watching && raw.len()<=1024 {
                            if let (Some(active),Ok(v))=(b.studio().filter(|s|s.paths.root==root && std::sync::Arc::ptr_eq(s,&studio)),serde_json::from_str::<serde_json::Value>(raw)){
                                let _=crate::backend::film::cloud_receipt(&active,&v);
                            }
                        }
                        continue;
                    }
                    if let Some(raw) = line.strip_prefix("MAGS_DEVLOG ") {
                        if watching && raw.len()<=32768 {
                            if let (Some(active),Ok(v))=(b.studio().filter(|s|s.paths.root==root && std::sync::Arc::ptr_eq(s,&studio)),serde_json::from_str::<serde_json::Value>(raw)) {
                                let field=|k:&str|v[k].as_str().unwrap_or("").to_owned();
                                b.film(active,field("idea"),field("id"),field("mode"),field("previous"),v["options"].clone(),false);
                            }
                        }
                        continue;
                    }
                    if let Some(raw) = line.strip_prefix("MAGS_DESKTOP_RUN ") {
                        if raw.len() <= 52000 {
                            if let Ok(v) = serde_json::from_str::<serde_json::Value>(raw) {
                                let field = |k: &str| v[k].as_str().unwrap_or_default().to_owned();
                                let id = field("id");
                                let valid = id.len()==36 && id.bytes().all(|c| c.is_ascii_hexdigit() || c==b'-');
                                if let Some(active) = b.studio().filter(|s| valid && s.paths.root == root && std::sync::Arc::ptr_eq(s,&studio)) {
                                    b.spawn("phone workflow",active.companion_request(id,field("op"),field("prompt"),field("idea"),field("revision")));
                                }
                            }
                        }
                        continue;
                    }
                    if let Some(raw) = line.strip_prefix("MAGS_DESKTOP_RETRY ") {
                        let fields: Vec<_> = raw.split(' ').collect();
                        if let [id, idea, rev] = fields.as_slice() {
                            let valid = id.len()==36 && id.bytes().all(|c| c.is_ascii_hexdigit() || c==b'-')
                                && !idea.is_empty() && idea.len()<=128 && idea.bytes().all(|c| c.is_ascii_alphanumeric() || c==b'-' || c==b'_')
                                && rev.len()==64 && rev.bytes().all(|c| c.is_ascii_hexdigit());
                            let current = b.studio().filter(|s| valid && s.paths.root == root);
                            if let Some(active) = retry_session(&studio, current) {
                                let backend = b.clone();
                                let idea = (*idea).to_owned();
                                let ticket = ((*id).to_owned(), (*rev).to_owned());
                                b.spawn("retry", async move {
                                    let Some(owner) = retry_session(&active, backend.studio()) else { return Ok(()) };
                                    owner.retry_failed_request(idea, Some(ticket)).await
                                });
                            }
                        }
                        continue;
                    }
                    if let Some(raw)=line.strip_prefix("MAGS_TOOLS ") {
                        let tools:Vec<&str>=raw.split(',').filter(|t| !t.is_empty()).collect();
                        if tools.len()<=512 && tools.iter().all(|t| t.split_once('/').is_some_and(|(r,n)|valid_workspace(r)&&valid_workspace(n))) {
                            let mut map=state.lock().unwrap();
                            if let Some(view)=map.get_mut(&root).filter(|v|watch && v.reports_for(&studio) && v.reports.current(&report)) {
                                view.tools=tools.into_iter().map(str::to_owned).collect();
                            }
                        }
                        continue;
                    }
                    if let Some((level, text)) = session_message(&line) {
                        if matches!(line.as_str(), "MAGS_STORAGE_UNAVAILABLE" | "MAGS_SIGNIN_FAILED") { reported_error = true; }
                        // Validate before reading records and again after awaiting that read.
                        // Submission acknowledgements always reach their original database
                        // claim first, even when their UI is no longer active.
                        if !line.starts_with("MAGS_QUEUED ") && !state.lock().unwrap().get(&root).is_some_and(|v|
                            v.reports_for(&studio) && v.reports.current(&report)
                            && workspace_status::scoped_line(action,v.watch_open,&line)) {continue;}
                        let mut reports = if line.starts_with("MAGS_HEAD ") {
                            let path=root.clone();
                            Some(tokio::task::spawn_blocking(move || super::cloud_records::read(&path)).await?)
                        } else {None};
                        if let Some(id) = line.strip_prefix("MAGS_QUEUED ") {
                            let Some(ticket) = submission.as_ref() else {continue};
                            if acknowledged { continue; }
                            ticket.acknowledge(&studio.db, id)?;
                            acknowledged = true;
                        }
                        let mut map = state.lock().unwrap();
                        let view = map.entry(root.clone()).or_default();
                        if !view.reports_for(&studio) || !view.reports.current(&report)
                            || !workspace_status::scoped_line(action,view.watch_open,&line) {continue;}
                        // The MAGS_HEAD read above may have outlived the owner.
                        if once.as_mut().is_some_and(|request|
                            !request.current(view, &report, &studio, b.studio().as_ref())) {continue;}
                        if line.starts_with("MAGS_HEAD ") && once.as_mut().is_some_and(|request|
                            request.hold_checkpoint_flows(&mut reports)) {continue;}
                        view.note_sync(action,&line);
                        if line=="MAGS_CONNECTED" {
                            if !view.connected { view.job_session=Some(std::sync::Arc::new(())); }
                            view.connected=!view.disconnected;
                        }
                        if line=="MAGS_SYNC_LIMIT" {view.sync_limited=true;}
                        if line=="MAGS_ACTIVITY_LIMIT" {view.activity_limited=true;}
                        if line=="MAGS_ACTIVITY_CURRENT" {view.activity_limited=false;}
                        if line=="MAGS_ACTIVITY_DELAYED" {view.activity_delayed=true;}
                        if line=="MAGS_ACTIVITY_CURRENT" {view.activity_delayed=false;}
                        if line=="MAGS_LINKED_PAUSED" {view.linked_paused=true;}
                        if line=="MAGS_LINKED_CURRENT" {view.linked_paused=false;}
                        if line.starts_with("MAGS_QUEUED ") {
                            view.receipt = text.clone();
                            view.message = "Follow the job from either device.".into();
                        } else if line.starts_with("MAGS_PHONE") {
                            view.phone_at = Some(std::time::Instant::now());
                            view.phone = text.clone();
                            if line != "MAGS_PHONE_OK" {
                                drop(map);
                                b.log(Level::Info, "sync", "Phone check ready. See Project sync for the code.");
                                continue;
                            }
                        } else if line.starts_with("MAGS_HEAD ") {
                            let Some(revision) = line.strip_prefix("MAGS_HEAD ").and_then(checkpoint_report::parse) else { continue; };
                            if !view.observe_checkpoint(revision, std::time::Instant::now(), true) {
                                let warning = "Older checkpoint ignored. Reconnect to check the workspace.";
                                view.message = warning.into();
                                drop(map);
                                b.log(Level::Warn, "sync", warning);
                                continue;
                            }
                            if let Some(reports)=reports {
                                view.flow_error=reports.is_err();
                                view.cloud_flows=reports.unwrap_or_default();
                            }

                            view.message = "Project checked".into();
                        } else if line.starts_with("MAGS_JOBS ") {
                            view.jobs_at = Some(std::time::Instant::now());
                            view.jobs = text.clone();
                        }
                        else if line.starts_with("MAGS_ROUTE ") {
                            if !view.route.is_empty() && view.route != text {
                                view.reset_reports();
                                view.conflicting=false;
                                view.queue.close();
                                report=view.reports.issue(action);
                            }
                            view.route_at = Some(std::time::Instant::now());
                            view.route = text.clone();
                        }
                        else { view.message = text.clone(); }
                        drop(map);
                        b.log(level, "sync", text);
                    }
                }
                anyhow::ensure!(child.wait().await?.success(), "Check pairing, browser sign-in, network and adapter version.");
                anyhow::ensure!(submission.is_none() || acknowledged, "No submission receipt. Check the original job feed.");
                let mut map = state.lock().unwrap();
                let view = map.entry(root.clone()).or_default();
                if !view.reports_for(&studio) || !view.reports.current(&report) {return Ok(())}
                if action=="stop" || watching {view.connected=false;}
                if action == "stop" || (watching && !view.message.starts_with("Conflicting")) {
                    view.message = "Disconnected".into();
                    view.jobs.clear();
                }
                Ok(())
            }.await;
            if let Some(mut request) = once {
                let message = state.lock().unwrap().get_mut(&root).and_then(|entry| {
                    let active = b.studio.lock().unwrap();
                    let current = entry.reports_for(&studio)
                        && request.current(entry, &report, &studio, active.as_ref());
                    request.finish(entry, current, started, result.is_ok())
                });
                // An obsolete child must not report success or a generic worker
                // error in the newly active project's Activity feed.
                let Some((level,line))=message else { return Ok(()) };
                b.log(level,"sync",line);
            }
            if let Some(ticket) = submission {
                let safe_failure = !started && ticket.never_started(&studio.db).is_ok();
                let observed = workspace_status::ReadStamp::begin();
                let counts = cloud_submission::counts(&studio.db).ok();
                let mut map = state.lock().unwrap();
                let entry = map.entry(root.clone()).or_default();
                if entry.reports_for(&studio) { entry.submitted.observe(observed, counts); }
                // Keep the durable submission result without repainting a different binding.
                if entry.reports_for(&studio) && entry.reports.current(&report) {
                    if safe_failure {
                        entry.message = "The service adapter did not start. No request was sent.".into();
                    } else if !acknowledged {
                        entry.message = "No verified job receipt. Check the original job feed. Resubmission blocked.".into();
                    }
                }
            }
            if result.is_err() {
                let mut map = state.lock().unwrap();
                let entry = map.entry(root.clone()).or_default();
                if entry.reports_for(&studio) && entry.reports.current(&report) {
                    if action=="watch" || action=="stop" || watching {entry.connected=false;}
                    if !reported_error { match action {
                        "phone-test" => entry.phone = "Test incomplete. Check pairing and sign-in, then try again.".into(),
                        "submit" | "sync" => {},
                        "export" => entry.message = "Pair this folder first and choose a folder without an existing phone profile.".into(),
                        _ => entry.message = "Connection failed. Check the adapter, trusted profile, sign-in and workspace.".into(),
                    }}
                }
            }
            // Retry interrupted startup too, including a short-lived lock from
            // the previous process. Never repeat pairing or submit an action.
            if watch {
                let mut map = state.lock().unwrap();
                let entry = map.entry(root.clone()).or_default();
                if !entry.reports_for(&studio) || !entry.reports.current(&report) {
                    // Disconnect or a reopened Studio retired these reports. Release just
                    // this watch slot on exit, leaving any newer connection untouched.
                    if entry.disconnected || entry.queue_owner.ptr_eq(&std::sync::Arc::downgrade(&studio)) {
                        entry.close_queue();
                        entry.watch_open=false;
                        entry.connected=false;
                    }
                    return result;
                }
                entry.close_queue();
                entry.reports=Default::default();
                if entry.phone.starts_with("On iPhone, enter ") {
                    entry.phone.clear();
                    entry.phone_at=None;
                }
                entry.watch_open = false;
                entry.connected = false;
                entry.linked_paused = false;
                entry.activity_delayed = false;
                entry.sync_limited = false;
                entry.activity_limited = false;
                // Keep the last revision as a floor for a later one-shot
                // report until another binding explicitly resets it.
                entry.job_session = Some(std::sync::Arc::new(()));
                entry.jobs.clear();
                if entry.disconnected {
                    entry.message = "Disconnected".into();
                } else if !needs_user && (watching || action=="watch") && !entry.conflicting && !entry.message.starts_with("Conflicting")
                    && studio.db.meta_get("mags-sync-paused").is_ok_and(|v| v.as_deref()!=Some("yes")) {
                    entry.retry_later(std::time::SystemTime::now());
                }
            }
            b.log(Level::Info, "sync", "Session request finished.");
            result
        });
    }

    pub(super) fn editor_checkpoint_label(&self) -> String {
        let unknown = "Checkpoint    Unknown".to_string();
        let Some(studio)=self.backend.studio() else { return unknown };
        let Ok(map)=self.settings.connections.lock() else { return unknown };
        let Some(view)=map.get(&studio.paths.root).filter(|v|v.reports_for(&studio) && !v.head.is_empty()) else {return unknown};
        if view.checkpoint.rejected.is_some() { return "Checkpoint out of order".into(); }
        format!("Last report   ·   {}",view.head)
    }

    pub(super) fn sync_label(&self) -> String {
        let Some(studio) = self.backend.studio() else { return "Sync".into() };
        let map = self.settings.connections.lock().unwrap();
        let Some(view) = map.get(&studio.paths.root).filter(|v| v.reports_for(&studio)) else { return "Set up sync".into() };
        if view.checkpoint.rejected.is_some() { return "Check sync".into(); }
        if view.retry_at.is_some() || view.message.starts_with("Checkpoint incomplete") { return "Reconnecting…".into(); }
        if view.conflicting || view.message.starts_with("Conflicting") || view.message.starts_with("Connection failed") || view.message.starts_with("Sign-in did not finish") { return "Check sync".into(); }
        if view.connected && (view.sync_limited || view.activity_limited) { return "Cloud limit · retrying".into(); }
        if view.connected && view.activity_delayed { return "Activity delayed".into(); }
        if view.connected && view.linked_paused { return "Check worktree sync".into(); }
        if view.message.starts_with("Disconnected") { return "Reconnect".into(); }
        if view.head.is_empty() { return "Sync".into() }
        if !view.connected { return format!("Last report · {}", view.head) }
        format!("Sync · {}", view.head)
    }

    pub(super) fn cloud_panel(&self, cx: &mut Context<Self>) -> gpui::Div {
        use super::workspace::sections::Section;
        let in_workspace = self.tab == super::Tab::Workspace && self.editor_visible();
        let jobs_only = in_workspace && self.workspace_ui.section == Section::Jobs;
        let panel = self.nav.sections.panel(if jobs_only { "Cloud jobs" } else { "Project sync" });
        let Some(studio) = self.backend.studio() else {
            if in_workspace {
                #[cfg(debug_assertions)]
                if !jobs_only && self.manual_fixture_only() {
                    return panel.child(self.manual_lab_controls(cx));
                }
                return panel.child(self.workspace_offline_services(jobs_only, cx));
            }
            return panel.child(div().text_sm().text_color(rgb(MUTED)).child("Open or create the desktop project, then connect it here. Use the same pairing name on iPhone."));
        };
        let root = studio.paths.root.clone();
        if in_workspace && self.output_root().as_ref()!=Some(&root) {
            return panel.child("Service controls are unavailable for this folder.");
        }
        let view = self.settings.connections.lock().unwrap().get(&root).filter(|v|v.reports_for(&studio)).cloned().unwrap_or_default();
        let live = view.queue_live(&studio);
        let sync_scope_at_render=manual_sync::Scope::new(&view);
        let rendered_tab=self.tab;
        let review_mode=self.editor_visible();
        let action = |id: &'static str, label: &'static str, verb: &'static str, cx: &mut Context<Self>| {
            let path = root.clone();
            let action_owner=studio.clone();
            let sync_scope=(verb=="sync").then(||sync_scope_at_render.clone());
            let shown_gate=if verb=="sync" { self.manual_sync_gate() } else { None };
            button(id, label, if verb == "watch" { ACCENT } else { MUTED }).on_click(cx.listener(move |this, _, _, cx| {
                if retry_session(&action_owner,this.backend.studio()).is_none() {return}
                if let Some(scope)=&sync_scope {
                    // A stale attached button must never take the offline route.
                    if shown_gate != this.manual_sync_gate() { cx.notify(); return; }
                    if review_mode {
                        this.review_sync(&action_owner,rendered_tab,scope,cx);
                        return;
                    }
                    this.start_checked_session(&path,"sync",None,false,None,None,Some(scope));
                    cx.notify();
                    return;
                }
                let name = this.settings.workspace.read(cx).text.trim().to_string();
                let arg = if verb.starts_with("pair-") || (verb == "verify" && !name.is_empty()) {
                    if !valid_workspace(&name) {
                        this.settings.connections.lock().unwrap().entry(path.clone()).or_default().message =
                            "Use 3–80 letters, numbers, underscores or hyphens.".into();
                        cx.notify();
                        return;
                    }
                    if verb.starts_with("pair-") {
                        this.settings.connections.lock().unwrap().entry(path.clone()).or_default().pending_pair = Some((verb, name));
                        cx.notify();
                        return;
                    }
                    Some(name.into())
                } else { None };
                this.settings.connections.lock().unwrap().entry(path.clone()).or_default().pending_pair = None;
                this.project_session(&path, verb, arg);
            }))
        };
        let panel = if view.connected || view.queue.warning {
            use cloud_preferences::Key::{self, Films, Parallel, Pause};
            let mut row = div().flex().flex_wrap().gap_2().items_center().child("Cloud queue");
            let live = view.queue_live(&studio);
            let field = |key| view.queue.field(key).filter(|_| live);
            let pause = field(Pause);
            let films = field(Films);
            let count = field(Parallel);
            row = row
                .child(match pause.map(|f| f.value) {
                    Some(1) => "New jobs · paused", Some(0) => "New jobs · enabled", _ => "New jobs · unknown",
                })
                .child(match films.map(|f| f.value) {
                    Some(1) => "New videos · allowed", Some(0) => "New videos · disabled", _ => "New videos · unknown",
                })
                .child(match count.map(|f| f.value) {
                    Some(0) => "Concurrency · service default".to_owned(),
                    Some(n) => format!("Concurrency · {n}"),
                    None => "Concurrency · unknown".to_owned(),
                });
            let change = |id: &'static str, label: &'static str, key: Key, original: &std::sync::Arc<cloud_preferences::Field>, value: u64, cx: &mut Context<Self>| {
                let owner = studio.clone();
                let original = original.clone();
                button(id, label, ACCENT).on_click(cx.listener(move |this, _, _, cx| {
                    if !this.backend.studio().is_some_and(|s| std::sync::Arc::ptr_eq(&s, &owner)) { return; }
                    let mut map = this.settings.connections.lock().unwrap();
                    if let Some(c) = map.get_mut(&owner.paths.root).filter(|c| c.queue_live(&owner)) {
                        c.queue.stage(key, &original, value);
                    }
                    cx.notify();
                }))
            };
            if live && view.queue.waiting() {
                row = row.child("Awaiting confirmation · reconnect if delayed");
            } else {
                if let Some(f) = pause {
                    row = row.child(change("cloud-freeze", if f.value == 1 { "Resume new jobs" } else { "Pause new jobs" }, Pause, f, 1 - f.value, cx));
                }
                if let Some(f) = films {
                    row = row.child(change("cloud-films", if f.value == 1 { "Disable new videos" } else { "Allow new videos" }, Films, f, 1 - f.value, cx));
                }
                if let Some(f) = count {
                    if f.value > 0 { row = row.child(change("cloud-less", "−", Parallel, f, f.value - 1, cx)); }
                    if f.value < 32 { row = row.child(change("cloud-more", "+", Parallel, f, f.value + 1, cx)); }
                }
            }
            if view.queue.warning {
                row = row.child(div().text_color(rgb(WARN)).child("Cloud settings unconfirmed. Check the latest values before editing again."));
            }
            panel.child(row).child(div().text_xs().text_color(rgb(MUTED)).child("Shared with Companion for this workspace. Running jobs continue."))
        } else { panel };
        let sync_scene=self.manual_sync_scene(&root);
        let import_root = root.clone();
        let import_owner = studio.clone();
        let export_root = root.clone();
        let export_owner = studio.clone();
        let repeat_root = root.clone();
        let manual = (self.editor_visible() && (!in_workspace || jobs_only))
            .then(|| self.manual_job_controls(&studio, &view, cx));
        let local = self.settings.workspace_status.summary(&studio, &view);
        let panel = panel.when(self.editor_visible(), |d|d.child(service_facts(&view, live, local)));
        let panel = if jobs_only {
            panel.child(self.receipt_history(&studio, local, cx))
                .when(!view.message.is_empty(), |d|d.child(div().text_xs().text_color(rgb(MUTED)).child(view.message.clone())))
        } else {
        panel
            .when(in_workspace, |d|d.child(div().text_xs().text_color(rgb(MUTED)).child(
                "Checkpoints use a separate GitHub and LFS snapshot archive. Branch history, checkpoint acceptance and device delivery are independent.")))
            .child(div().text_sm().text_color(rgb(TEXT)).child(format!("Active folder · {}", root.display())))
            .child(div().text_xs().text_color(rgb(MUTED)).child("Paired projects reconnect after wake and when reopened. Disconnect stops automatic sync until you reconnect."))
            .child(div().flex().gap_2().items_center()
                .child(button("sync-import", "Import profile…", ACCENT).on_click(cx.listener(move |_, _, _, cx| {
                    let folder = import_root.clone();
                    let owner = import_owner.clone();
                    let rx = cx.prompt_for_paths(gpui::PathPromptOptions { files: true, directories: false, multiple: false, prompt: Some("Select trusted service JSON".into()) });
                    cx.spawn(async move |this, cx| {
                        if let Ok(Ok(Some(paths))) = rx.await {
                            if let Some(path) = paths.into_iter().next().filter(|p| p.extension().is_some_and(|s| s == "json")) {
                                let _ = this.update(cx, |app, _| {
                                    if retry_session(&owner,app.backend.studio()).is_some() {
                                        app.project_session(&folder, "import", Some(path.into_os_string()));
                                    }
                                });
                            }
                        }
                    }).detach();
                })))
                .child(div().flex_1().child(self.settings.workspace.clone()))
                .child(action("sync-test","Test connection","verify",cx)))
            .child(div().text_xs().text_color(rgb(MUTED)).child("Local first uses desktop tools when available. Cloud pairing opens an existing workspace. For a first download, choose an empty folder or an exact copy of its files. Use a new workspace to upload an existing game."))
            .child(div().flex().flex_wrap().gap_2()
                .child(action("sync-local","Pair local first","pair-local",cx))
                .child(action("sync-cloud","Pair cloud project","pair-cloud",cx))
                .child(action("sync-start","Reconnect","watch",cx))
                .when(!review_mode || self.settings.sync_review.is_none(), |d|d.child(view.manual.control(
                    view.checkpoint.rejected.is_some() || sync_scene.is_some_and(|(_,block)|block)
                        || (review_mode && view.pending_pair.is_some()),
                    ||action("sync-once",if review_mode {"Review sync once…"} else {"Sync once"},"sync",cx))))
                .child(action("sync-stop","Disconnect","stop",cx)))
            .children(self.sync_impact_panel(cx))
            .children(self.manual_receipt(&studio, &view, in_workspace, cx))
            .when_some(sync_scene, |p,(message,block)|p.child(div().text_xs().text_color(rgb(if block {WARN} else {MUTED})).child(message)))
            .when_some(view.pending_pair.clone(), |panel, (verb, name)| {
                let folder = root.clone();
                let cancel_folder = root.clone();
                let pair_owner=studio.clone();
                let cancel_owner=studio.clone();
                let label = if verb == "pair-cloud" { "cloud first" } else { "local first" };
                panel.child(div().flex().flex_col().gap_1()
                    .child(format!("Pair {} with {} ({label})?", root.display(), name))
                    .child("This links the folder to that workspace and starts two-way file sync.")
                    .child(div().flex().gap_2()
                        .child(button("confirm-project-pair", "Confirm pairing", ACCENT).on_click(cx.listener(move |this, _, _, cx| {
                            if retry_session(&pair_owner,this.backend.studio()).is_none() {return}
                            let pending = this.settings.connections.lock().unwrap().entry(folder.clone()).or_default().pending_pair.take();
                            if pending.as_ref().is_some_and(|(v, n)| *v == verb && n == &name)
                                && this.settings.workspace.read(cx).text.trim() == name {
                                this.project_session(&folder, verb, Some(name.clone().into()));
                            }
                            cx.notify();
                        })))
                        .child(button("cancel-project-pair", "Cancel", MUTED).on_click(cx.listener(move |this, _, _, cx| {
                            if retry_session(&cancel_owner,this.backend.studio()).is_none() {return}
                            this.settings.connections.lock().unwrap().entry(cancel_folder.clone()).or_default().pending_pair = None;
                            cx.notify();
                        })))))
            })
            .child(div().flex().gap_2().flex_wrap()
                .child(button("sync-phone-profile", "Export iPhone profile…", ACCENT).on_click(cx.listener(move |_, _, _, cx| {
                    let folder = export_root.clone();
                    let owner = export_owner.clone();
                    let rx = cx.prompt_for_paths(gpui::PathPromptOptions { files: false, directories: true, multiple: false, prompt: Some("Save iPhone profile here".into()) });
                    cx.spawn(async move |this, cx| {
                        if let Ok(Ok(Some(paths))) = rx.await {
                            if let Some(path) = paths.into_iter().next() {
                                let _ = this.update(cx, |app, _| {
                                    if retry_session(&owner,app.backend.studio()).is_some() {
                                        app.project_session(&folder, "export", Some(path.into_os_string()));
                                    }
                                });
                            }
                        }
                    }).detach();
                })))
                .child(action("sync-phone","Test iPhone","phone-test",cx)))
            .when(!view.phone.is_empty(), |d| d.child(div().text_sm().text_color(rgb(ACCENT)).child(view.phone)))
            .when(view.linked_paused, |p| p.child(div().text_sm().text_color(rgb(WARN)).child("A linked worktree has a different pairing. Its files are paused. Main project sync remains active.")))
            .child(div().text_sm().text_color(rgb(TEXT)).child(if view.message.is_empty() { "Ready to check access".into() } else {view.message}))
            .when(!in_workspace,|d|d.child(div().text_xs().text_color(rgb(ACCENT)).child([view.route,view.head,view.jobs].into_iter().filter(|s| !s.is_empty()).collect::<Vec<_>>().join(" · "))))
        };
        if in_workspace && !jobs_only { return panel; }
        if self.settings.job_review.is_some() && manual.is_some() {
            return panel.child(manual.unwrap());
        }
        let mut tools=div().flex().flex_wrap().gap_2();
        for (index, tool) in view.tools.iter().enumerate() {
            let selected=self.settings.cloud_action.read(cx).text==*tool;
            let id=tool.clone();
            tools=tools.child(button(("choose-cloud-tool",index as u64), tool.clone(), if selected { ACCENT } else { MUTED })
                .on_click(cx.listener(move |this,_,_,cx|{
                    this.settings.cloud_action.update(cx,|field,cx|{field.text=id.clone();cx.notify();});
                })));
        }
        let panel = panel
            .child(div().text_sm().text_color(rgb(TEXT)).child("Independent cloud task"))
            .when(view.connected,|panel|panel.child(action("refresh-cloud-tools","Refresh available tools","catalog",cx)))
            .when(cfg!(target_os = "macos") && view.connected, |panel| panel.child(action("workspace-tool-library", "Browse cloud tool library", "tool-library", cx)).child(action("workspace-repository", "Open repository", "repository", cx)))
            .when(!cfg!(target_os = "macos"), |panel| panel.child(tools))
            .child(div().text_xs().text_color(rgb(MUTED)).child("Uses the last synced version. Choose studio/codex with a prompt or enter an enabled role/tool with JSON arguments. The cloud may change files and consume credits. Keep this connection open until you see a receipt."))
            .child(self.settings.cloud_action.clone())
            .child(self.settings.cloud_request.clone());
        if let Some(review) = manual { return panel.child(review); }
        panel.child(button("cloud-submit", "Run on cloud checkpoint", ACCENT).on_click(cx.listener(move |this, _, _, cx| {
                let action = this.settings.cloud_action.read(cx).text.trim();
                let request = this.settings.cloud_request.read(cx).text.trim();
                if let Some(body) = cloud_payload(action, request) {
                    this.project_session(&root, "submit", Some(body.into()));
                    this.refresh_receipt_history(cx);
                } else {
                    this.backend.log(Level::Warn,"sync","Enter studio/codex and a prompt or role/tool and a JSON object.");
                }
            })))
            .when(!view.receipt.is_empty(), |d| d.child(div().text_xs().text_color(rgb(ACCENT)).child(view.receipt)))
            .when_some(view.repeat_job, |d,job| {
                d.child(button("cloud-separate-job", "Submit the same task as a separate job", WARN)
                    .on_click(cx.listener(move |this,_,_,cx| {
                        let action = this.settings.cloud_action.read(cx).text.trim();
                        let request = this.settings.cloud_request.read(cx).text.trim();
                        if let Some(body) = cloud_payload(action, request) {
                            this.start_project_session(&repeat_root, "submit", Some(body.into()), false, Some(&job));
                            this.refresh_receipt_history(cx);
                            cx.notify();
                        }
                    })))
            })
    }

    pub(super) fn settings_tab(&mut self, cx: &mut Context<Self>) -> impl IntoElement {
        let sections = self.nav.sections.clone();
        let models: Vec<String> = self.backend.codex.lock().unwrap().models.iter().map(|m| m.model.clone()).collect();
        // Refresh untouched controls without discarding local form edits.
        let live=crate::backend::preferences::values(&self.backend.config());
        if self.settings.synced!=live {
            let draft=crate::backend::preferences::values(&self.settings.draft);
            for (name,value) in &live {
                let previous=self.settings.synced.get(name);
                if previous==Some(value){continue}
                let field=match name.as_str(){
                    "parallel"=>Some(&self.settings.parallel),"retries"=>Some(&self.settings.retries),
                    "parallelFeatures"=>Some(&self.settings.ap_parallel),"scriptLimit"=>Some(&self.settings.ap_scripts),
                    "assetLimit"=>Some(&self.settings.ap_assets),"downloadMB"=>Some(&self.settings.lib_mb),_=>None
                };
                if let Some(field)=field {
                    if field.read(cx).text.trim().parse::<u64>().ok().as_ref()==previous {
                        field.update(cx,|t,_| t.text=value.to_string());
                    }
                }
                if draft.get(name)==previous {let _=crate::backend::preferences::set(&mut self.settings.draft,name,*value);}
            }
            self.settings.synced=live;
        }
        let d = self.settings.draft.clone();
        let toggle = |id: &'static str, label: &'static str, on: bool, f: fn(&mut StudioConfig)| {
            button(id, format!("{}{label}", if on { "● " } else { "○ " }), if on { ACCENT } else { MUTED }).on_click(cx.listener(move |this, _, _, cx| {
                f(&mut this.settings.draft);
                cx.notify();
            }))
        };
        let toggles = vec![
            toggle("s-notif", "Windows notifications", d.harness.notifications, |c| c.harness.notifications = !c.harness.notifications),
            toggle("s-batch", "Allow Unity batch mode when the Editor is closed", d.unity.allow_batch, |c| c.unity.allow_batch = !c.unity.allow_batch),
            toggle("s-presets", "Auto-apply import presets on Accept", d.harness.auto_import_presets, |c| c.harness.auto_import_presets = !c.harness.auto_import_presets),
            toggle("s-pr", "Open PR automatically when QA passes", d.harness.auto_open_pr, |c| c.harness.auto_open_pr = !c.harness.auto_open_pr),
        ];
        let ap_toggles = vec![
            toggle("s-ap-on", "Autopilot enabled (works through the Backlog)", d.autopilot.enabled, |c| c.autopilot.enabled = !c.autopilot.enabled),
            toggle("s-ap-ahead", "Prepare blueprints while other workflows run", d.autopilot.plan_ahead, |c| c.autopilot.plan_ahead = !c.autopilot.plan_ahead),
            toggle("s-ap-approve", "Auto-approve ready blueprints after dependency, review and scope checks", d.autopilot.auto_approve_blueprints, |c| c.autopilot.auto_approve_blueprints = !c.autopilot.auto_approve_blueprints),
            toggle("s-ap-accept", "Auto-accept assets that passed with zero warnings", d.autopilot.auto_accept_passing_assets, |c| c.autopilot.auto_accept_passing_assets = !c.autopilot.auto_accept_passing_assets),
            toggle("s-ap-resolve", "Auto-resolve new merge conflicts · back up local work, test Unity drafts and accept verified repairs", d.autopilot.auto_resolve_conflicts, |c| c.autopilot.auto_resolve_conflicts = !c.autopilot.auto_resolve_conflicts),
            toggle("s-ap-draft-qa", "Also run Unity compilation and tests on manual drafts before review", d.autopilot.validate_unity_drafts, |c| c.autopilot.validate_unity_drafts = !c.autopilot.validate_unity_drafts),
            toggle("s-ap-merge", "Auto-merge into my project when QA passed and the tree is clean", d.autopilot.auto_merge_to_main, |c| c.autopilot.auto_merge_to_main = !c.autopilot.auto_merge_to_main),
            toggle("s-ap-quick", "Route small tweaks to Quick Edit automatically", d.autopilot.quick_edit_auto, |c| c.autopilot.quick_edit_auto = !c.autopilot.quick_edit_auto),
            toggle("s-ap-stop", "Stop the autopilot after the first failure", d.autopilot.stop_on_failure, |c| c.autopilot.stop_on_failure = !c.autopilot.stop_on_failure),
        ];
        let lib_toggles = vec![
            toggle("s-lib-online", "Search & download free CC0 assets (Poly Haven, ambientCG)", d.asset_library.online, |c| c.asset_library.online = !c.asset_library.online),
            toggle(
                "s-lib-defaults",
                "Also search the Unity Asset Store cache, ~/GameAssets and ~/Downloads",
                d.asset_library.include_default_folders,
                |c| c.asset_library.include_default_folders = !c.asset_library.include_default_folders,
            ),
        ];
        let mut resolutions = vec![];
        for r in ["1k", "2k", "4k"] {
            let on = d.asset_library.default_resolution.eq_ignore_ascii_case(r);
            resolutions.push(button(SharedString::from(format!("res-{r}")), r, if on { ACCENT } else { MUTED }).on_click(cx.listener(move |this, _, _, cx| {
                this.settings.draft.asset_library.default_resolution = r.to_string();
                cx.notify();
            })));
        }
        let capabilities = self.capabilities_section(cx);
        let updates = self.updates_section(cx);
        let budgets = self.budget_section(cx);
        let plugins = self.plugins_section(cx);
        let voice = self.voice_settings_section(cx);
        let runners = self.runners_section(cx);
        let local_models = self.local_models_section(cx);
        let effort_opts = ["default", "low", "medium", "high"];
        let mut efforts = vec![];
        for e in effort_opts {
            let on = d.codex.effort.as_deref().unwrap_or("default") == e;
            efforts.push(button(SharedString::from(format!("eff-{e}")), e, if on { ACCENT } else { MUTED }).on_click(cx.listener(move |this, _, _, cx| {
                this.settings.draft.codex.effort = if e == "default" { None } else { Some(e.to_string()) };
                cx.notify();
            })));
        }
        let mut default_models = vec![];
        for m in std::iter::once("default".to_string()).chain(models.iter().cloned()) {
            let on = d.codex.model.clone().unwrap_or_else(|| "default".into()) == m;
            let mm = m.clone();
            default_models.push(button(SharedString::from(format!("dm-{m}")), m.clone(), if on { ACCENT } else { MUTED }).on_click(cx.listener(move |this, _, _, cx| {
                this.settings.draft.codex.model = if mm == "default" { None } else { Some(mm.clone()) };
                cx.notify();
            })));
        }
        let model_routes = self.models_section(cx);
        div()
            .flex()
            .flex_col()
            .gap_3()
            .child(div().text_xs().text_color(rgb(MUTED)).child(format!(
                "Configuration file · {}",
                StudioConfig::default_path().map(|p| p.display().to_string()).unwrap_or_default()
            )))
            .child(sections.panel("Save changes")
                .child(primary("s-save", "Save settings", OK).on_click(cx.listener(|this, _, _, cx| {
                let mut c = this.settings.draft.clone();
                let read = |e: &Entity<TextInput>, cx: &mut Context<Self>| e.read(cx).text.trim().to_owned();
                let up = read(&this.settings.unity_path, cx);
                c.unity.editor_path = if up.is_empty() { None } else { Some(up.into()) };
                c.unity.build_output_dir = read(&this.settings.build_dir, cx);
                if let Ok(n) = read(&this.settings.parallel, cx).parse() {
                    c.harness.max_parallel_agents = n;
                }
                if let Ok(n) = read(&this.settings.lease, cx).parse() {
                    c.harness.lease_secs = n;
                }
                if let Ok(n) = read(&this.settings.retries, cx).parse() {
                    c.harness.max_task_retries = n;
                }
                if let Ok(n) = read(&this.settings.seed_gb, cx).parse() {
                    c.harness.seed_library_max_gb = n;
                }
                c.harness.auto_approve_commands = read(&this.settings.auto_approve, cx).split(',').map(|s| s.trim().to_owned()).filter(|s| !s.is_empty()).collect();
                if let Ok(n) = read(&this.settings.ap_parallel, cx).parse::<usize>() {
                    c.autopilot.max_parallel_features = n.max(1);
                }
                if let Ok(n) = read(&this.settings.ap_scripts, cx).parse() {
                    c.autopilot.max_scripts = n;
                }
                if let Ok(n) = read(&this.settings.ap_assets, cx).parse() {
                    c.autopilot.max_assets = n;
                }
                c.asset_library.folders =
                    read(&this.settings.lib_folders, cx).split(';').map(|s| s.trim()).filter(|s| !s.is_empty()).map(std::path::PathBuf::from).collect();
                if let Ok(n) = read(&this.settings.lib_mb, cx).parse() {
                    c.asset_library.max_download_mb = n;
                }
                c.updates.repo = read(&this.settings.update_repo, cx);
                this.local_models_commit(&mut c, cx);
                match c.validate() {
                    Ok(()) => {
                        if let Err(e)=this.backend.save_settings(c.clone(),&this.settings.synced) {
                            this.backend.log(Level::Error,"settings",e.to_string());cx.notify();return;
                        }
                        this.settings.synced=crate::backend::preferences::values(&c);
                        this.settings.draft = c;
                        this.backend.log(Level::Info, "settings", "saved (max-parallel changes apply after reopening the project)");
                    }
                    Err(e) => this.backend.log(Level::Error, "settings", format!("{e:#}")),
                }
                cx.notify();
            }))))
            .when_some(self.backend.studio(), |d, studio| d.child(sections.panel("Tool approvals")
                .child(div().text_sm().text_color(rgb(TEXT)).child(format!("Current project · {}", studio.paths.root.display())))
                .child(div().text_xs().text_color(rgb(WARN)).child("Applies immediately to pending and future MCP calls, including edits, code execution and tools that use provider credits. Only enable this for a trusted project."))
                .child(div().flex().child(self.tool_mode_button("settings-tool-mode", studio, cx)))
                .child(div().text_xs().text_color(rgb(MUTED)).child("Saved on this device. Sign-ins, sandbox permissions and budget stops stay separate. Configure plan, asset and merge rules under Automation."))))
            .child(self.cloud_panel(cx))
            .child(sections.panel("Default model")
                .child(div().flex().flex_wrap().gap_1().children(default_models))
                .when(models.is_empty(), |d| d.child(div().text_xs().text_color(rgb(MUTED)).child("Sign in (Setup tab) to load the models your subscription offers."))))
            .child(sections.panel("Reasoning")
                .child(div().flex().flex_wrap().gap_2().children(efforts)))
            .child(sections.panel("Agent models")
                .child(model_routes))
            .child(sections.panel("Local models")
                .child(local_models))
            .child(sections.panel("Unity")
                .child(crate::app::desk::field("Unity editor path", self.settings.unity_path.clone()))
                .child(crate::app::desk::field("Build output folder", self.settings.build_dir.clone())))
            .child(sections.panel("Execution limits")
                .child(div().flex().flex_wrap().gap_2().child(crate::app::desk::field("Concurrent agents", self.settings.parallel.clone())).child(crate::app::desk::field("Stall timeout (seconds)", self.settings.lease.clone())).child(crate::app::desk::field("Retries per task", self.settings.retries.clone())))
                .child(crate::app::desk::field("Worktree cache limit (GB)", self.settings.seed_gb.clone()))
                .child(crate::app::desk::field("Auto-approval patterns", self.settings.auto_approve.clone()))
                .child(div().flex().flex_col().gap_1().children(toggles)))
            .child(sections.panel("Automation")
                .child(div().text_xs().text_color(rgb(MUTED)).child("Saved changes sync with Companion on paired workspaces. These settings apply to every project on this desktop."))
                .child(div().flex().flex_wrap().gap_2().child(crate::app::desk::field("Parallel features", self.settings.ap_parallel.clone())).child(crate::app::desk::field("Script limit", self.settings.ap_scripts.clone())).child(crate::app::desk::field("Asset limit", self.settings.ap_assets.clone())))
                .child(div().flex().flex_col().gap_1().children(ap_toggles)))
            .child(sections.panel("Budget")
                .child(budgets))
            .child(sections.panel("Capabilities")
                .child(capabilities))
            .child(sections.panel("Plugins")
                .child(plugins))
            .child(sections.panel("Voice")
                .child(voice))
            .child(sections.panel("Asset library")
                .child(crate::app::desk::field("Asset folders", self.settings.lib_folders.clone()))
                .child(div().flex().items_center().gap_1().child(crate::app::desk::field("Download limit (MB)", self.settings.lib_mb.clone())).child(div().text_xs().text_color(rgb(MUTED)).child("default resolution")).children(resolutions))
                .child(div().flex().flex_col().gap_1().children(lib_toggles)))
            .child(sections.panel("Runners")
                .child(runners))
            .child(sections.panel("Updates")
                .child(updates))
    }
}

pub(crate) fn trusted_adapter(path: &std::path::Path, dir: &std::path::Path) -> bool {
    let Some(name) = path.file_name().and_then(|n| n.to_str()) else { return false };
    let Some(id) = name.strip_prefix("mags-route-").and_then(|n| n.strip_suffix(std::env::consts::EXE_SUFFIX)) else { return false };
    path.is_absolute() && path.parent() == Some(dir) && id.len() == 12
        && id.bytes().all(|c| c.is_ascii_hexdigit())
        && path.symlink_metadata().is_ok_and(|m| m.is_file())
}

#[cfg(test)]
mod project_session_tests {
    use super::*;

    #[test]
    fn workspace_report_preserves_age_without_presenting_previous_data_as_live() {
        let now = std::time::Instant::now();
        let past = now - std::time::Duration::from_secs(125);
        assert_eq!(
            adapter_fact("Adapter jobs", "14 active", Some(past), false),
            "Adapter jobs   ·   14 active   ·   Last adapter report   ·   2m ago",
        );
        assert!(adapter_fact("Adapter route", "Local first", Some(now), true).contains("Current adapter session"));
        assert_eq!(adapter_fact("Adapter route", "Old route", None, true), "Adapter route   ·   Unknown");
    }

    #[test]
    fn companion_retry_rejects_same_path_reopen_before_or_after_queueing() {
        use std::sync::Arc;
        let owner = Arc::new(std::path::PathBuf::from("sample"));
        let reopened = Arc::new((*owner).clone());
        assert_eq!(owner, reopened);
        assert!(retry_session(&owner, None).is_none());
        assert!(retry_session(&owner, Some(reopened.clone())).is_none());
        let queued = retry_session(&owner, Some(owner.clone())).unwrap();
        assert!(retry_session(&queued, Some(reopened)).is_none());
        assert!(retry_session(&queued, Some(owner)).is_some());
    }

    #[test]
    fn reconnect_retries_cold_start_after_sleep_without_duplicate_watches() {
        use std::time::{Duration, SystemTime};
        let mut c = Connection::default();
        let start = SystemTime::now();
        assert!(c.claim_resume(start));
        assert!(!c.claim_resume(start));
        c.retry_later(start);
        assert!(!c.claim_resume(start + Duration::from_secs(4)));
        let wake = start + Duration::from_secs(3600);
        assert!(c.claim_resume(wake));
        assert!(!c.claim_resume(wake));
        for _ in 0..12 { c.retry_later(wake); }
        assert_eq!(c.retry_at, Some(wake + Duration::from_secs(60)));
        c.watch_open = true;
        assert!(!c.claim_resume(wake + Duration::from_secs(61)));
        c.watch_open = false;
        c.disconnected = true;
        assert!(!c.claim_resume(wake + Duration::from_secs(61)));
    }
    #[test]
    fn desktop_status_never_relays_unstructured_text() {
        for line in ["Bearer test", "MAGS_HEAD -1", "MAGS_ROUTE local a/b", "MAGS_ROUTE cloud bad name", "MAGS_JOBS 1 key", "MAGS_HEAD 3 secret"] {
            assert!(session_message(line).is_none());
        }
        assert!(session_message("MAGS_PHONE abcdef0123456789").is_some());
        assert!(session_message("MAGS_PHONE secret").is_none());
        assert!(session_message("MAGS_HEAD 3").unwrap().1.contains('3'));
        assert!(session_message("MAGS_ROUTE local hello").is_some());
        assert!(session_message("MAGS_JOBS 0 5").is_some());
        assert!(!valid_workspace("hi") && !valid_workspace(&"z".repeat(81)));
    }
    #[test]
    fn typed_cloud_tasks_are_bounded_and_never_accept_a_command_path() {
        assert!(cloud_payload("studio/codex","Generate a C# movement script").is_some());
        assert!(cloud_payload("unity-systems/unity_compile", "{}").is_some());
        assert!(cloud_payload("../role/tool","{}").is_none());
        assert!(cloud_payload("studio/codex", &"x".repeat(8193)).is_none());
        assert!(cloud_payload("unity-systems/unity_compile", "untyped").is_none());
        assert!(session_message("MAGS_QUEUED cloud-demo").is_none());
        assert!(session_message("MAGS_QUEUED cloud-12aabbcc-1122-4433-9abc-deadbeef1234").is_some());
    }
    #[test]
    fn only_the_registered_user_adapter_is_a_session_target() {
        let dir = std::env::temp_dir().join(format!("mags-route-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join(format!("mags-route-012345abcdef{}", std::env::consts::EXE_SUFFIX));
        std::fs::write(&path, b"fixture").unwrap();
        assert!(trusted_adapter(&path, &dir));
        assert!(!trusted_adapter(&path, dir.parent().unwrap()));
        assert!(!trusted_adapter(&dir.join("unrelated"), &dir));
        std::fs::remove_file(path).unwrap();
        let _ = std::fs::remove_dir(dir);
    }
}

impl StudioApp {
    pub(super) fn workspace_ages_visible(&self) -> bool {
        use super::{workspace::sections::Section, Tab};
        let visible = matches!(self.tab, Tab::Settings | Tab::Setup)
            || (self.tab == Tab::Workspace && matches!(self.workspace_ui.section, Section::Sync | Section::Jobs));
        if !visible || !self.editor_visible() {
            return false;
        }
        let Some(studio) = self.backend.studio() else { return false };
        if self.output_root().as_ref() != Some(&studio.paths.root) {
            return false;
        }
        let Ok(connections) = self.settings.connections.lock() else { return false };
        let offline = Connection::default();
        let view = connections.get(&studio.paths.root).filter(|view| view.reports_for(&studio)).unwrap_or(&offline);
        view.route_at.is_some() || view.checkpoint_at.is_some() || view.jobs_at.is_some() || view.phone_at.is_some()
            || self.settings.workspace_status.summary(&studio, view).has_observation()
    }

    pub(super) fn movie_cloud_sources(&self)->(bool,Vec<super::cloud_records::CloudFlow>){
        let Some(s)=self.backend.studio() else{return Default::default()};
        self.settings.connections.lock().ok().and_then(|m|m.get(&s.paths.root).filter(|v|v.reports_for(&s)).map(|v|(v.queue_live(&s),v.cloud_flows.clone()))).unwrap_or_default()
    }
}
