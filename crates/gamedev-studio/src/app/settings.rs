//! Settings: everything in `%APPDATA%\gamedev-studio\config.toml`, editable in-app.

#[path = "shared_workflows.rs"]
mod shared_workflows;
#[path = "account.rs"]
mod account;
use super::StudioApp;
use crate::widgets::{button, primary, theme::*, TextInput};
use gpui::{div, prelude::*, rgb, Context, Entity, SharedString};
use studio_core::config::StudioConfig;
use studio_core::events::Level;

#[derive(Default, Clone)]
struct Connection {
    message: String,
    phone: String,
    head: String,
    route: String,
    jobs: String,
    receipt: String,
    tools: Vec<String>,
    cloud_flows: Vec<super::cloud_records::CloudFlow>,
    flow_error: bool,
    cloud_settings: Option<serde_json::Value>,
    cloud_edit: Option<serde_json::Value>,
    cloud_error: bool,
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
                ["MAGS_QUEUED", id] if id.starts_with("cloud-") && valid_workspace(id) =>
                    info(&format!("Submitted to cloud · {id}")),
                ["MAGS_HEAD", rev] => info(&format!("Checkpoint {}", rev.parse::<u64>().ok()?)),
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

pub struct SettingsForm {
    account: account::Overview,
    account_busy: bool,
    account_note: String,
    account_name: Entity<TextInput>,
    cloud_model: Entity<TextInput>,
    local_model: Entity<TextInput>,
    legacy_profiles: bool,
    workspace: Entity<TextInput>,
    workflow_prompt: Entity<TextInput>,
    cloud_choices: std::collections::HashMap<String,bool>,
    cloud_confirmation: Option<(std::path::PathBuf,String,String)>,
    cloud_action: Entity<TextInput>,
    cloud_request: Entity<TextInput>,
    connections: Connections,
    pub unity_path: Entity<TextInput>,
    pub build_dir: Entity<TextInput>,
    pub parallel: Entity<TextInput>,
    pub lease: Entity<TextInput>,
    pub retries: Entity<TextInput>,
    pub seed_gb: Entity<TextInput>,
    pub auto_approve: Entity<TextInput>,
    pub ap_parallel: Entity<TextInput>,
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
        Self {
            account: Default::default(), account_busy: false, account_note: String::new(),
            account_name: input(cx, "New project name", String::new()),
            cloud_model: input(cx, "Cloud model ID", String::new()),
            local_model: input(cx, "Local model ID or default", String::new()),
            legacy_profiles: false,
            synced: crate::backend::preferences::values(cfg),
            workflow_prompt: cx.new(|cx| TextInput::new(cx, "Feature request or review feedback", true)),
            cloud_choices: Default::default(),
            cloud_confirmation: None,
            workspace: input(cx, "Pairing name from your desktop or phone", String::new()),
            cloud_action: input(cx, "role/tool", "studio/codex".into()),
            cloud_request: cx.new(|cx| TextInput::new(cx, "Codex request or tool arguments as JSON", true)),
            connections: Default::default(),
            unity_path: input(cx, r"Auto-detect from Unity Hub", cfg.unity.editor_path.as_ref().map(|p| p.display().to_string()).unwrap_or_default()),
            build_dir: input(cx, "Build output folder (relative to project)", cfg.unity.build_output_dir.clone()),
            parallel: input(cx, "Max agents running at once", cfg.harness.max_parallel_agents.to_string()),
            lease: input(cx, "Stall lease (seconds)", cfg.harness.lease_secs.to_string()),
            retries: input(cx, "Retries per task", cfg.harness.max_task_retries.to_string()),
            seed_gb: input(cx, "Seed worktree Library up to N GB (0 = off)", cfg.harness.seed_library_max_gb.to_string()),
            auto_approve: input(cx, "Auto-approve sandbox escalations (regexes, comma separated)", cfg.harness.auto_approve_commands.join(", ")),
            ap_parallel: input(cx, "Workflows executing at once", cfg.autopilot.max_parallel_features.to_string()),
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
            if !connection.claim_resume(std::time::SystemTime::now()) { return; }
        }
        let marker = root.join(".mags-workspace.json");
        if std::fs::symlink_metadata(marker).is_ok_and(|m| m.is_file() && m.len() <= 4096)
            && studio.db.meta_get("mags-sync-paused").is_ok_and(|v| v.as_deref() != Some("yes"))
        {
            self.start_project_session(root, "watch", None, true);
        }
    }

    fn project_session(&self, root: &std::path::Path, action: &'static str, argument: Option<std::ffi::OsString>) {
        self.start_project_session(root,action,argument,false);
    }

    fn start_project_session(&self, root:&std::path::Path,action:&'static str,argument:Option<std::ffi::OsString>,automatic:bool){
        SessionHost{backend:self.backend.clone(),connections:self.settings.connections.clone()}.start_project_session(root,action,argument,automatic)
    }
    pub(super) fn sync_label(&self) -> String {
        let Some(studio) = self.backend.studio() else { return "Sync".into() };
        let map = self.settings.connections.lock().unwrap();
        let Some(view) = map.get(&studio.paths.root) else { return "Set up sync".into() };
        if view.retry_at.is_some() || view.message.starts_with("Checkpoint incomplete") { return "Reconnecting…".into(); }
        if view.message.starts_with("Conflicting") || view.message.starts_with("Connection failed") || view.message.starts_with("Sign-in did not finish") { return "Check sync".into(); }
        if view.connected && (view.sync_limited || view.activity_limited) { return "Cloud limit · retrying".into(); }
        if view.connected && view.activity_delayed { return "Activity delayed".into(); }
        if view.connected && view.linked_paused { return "Check worktree sync".into(); }
        if view.message.starts_with("Disconnected") { return "Reconnect".into(); }
        if view.head.is_empty() { return "Sync".into() }
        format!("Sync · {}", view.head)
    }

    fn account_action(&mut self, action:account::Action, cx:&mut Context<Self>){
        if self.settings.account_busy {return}
        let signing_out=matches!(&action,account::Action::Logout);
        let creating=matches!(&action,account::Action::Create(_));
        let model_edit=match &action {account::Action::SaveModel(mode,..)=>Some(*mode),_=>None};
        self.settings.account_busy=true;
        self.settings.account_note="Connecting securely…".into();
        if let account::Action::Login(ref flow)=action {cx.open_url(&flow.url)}
        cx.notify();
        cx.spawn(async move |this,cx|{
            let result=cx.background_executor().spawn(async move{account::perform(action)}).await;
            let _=this.update(cx,|app,cx|{
                let s=&mut app.settings;
                s.account_busy=false;
                if signing_out {
                    s.account=Default::default();
                    for field in [&s.cloud_model,&s.local_model,&s.account_name] {
                        field.update(cx,|t,cx|{t.text.clear();cx.notify()});
                    }
                }
                match result {
                    Ok(mut data)=>{
                        let reset = data.owner != s.account.owner || model_edit.is_none();
                        for (mode,field,previous,next) in [
                            ("api",&s.cloud_model,&s.account.cloud,&mut data.cloud),
                            ("local",&s.local_model,&s.account.local,&mut data.local),
                        ] {
                            if reset || model_edit==Some(mode) || field.read(cx).text==previous.model {
                                field.update(cx,|t,cx|{t.text=next.model.clone();cx.notify()});
                            } else {
                                // Keep the unsaved draft tied to its original server revision.
                                next.revision=previous.revision;
                                next.model=previous.model.clone();
                            }
                        }
                        s.account=data;
                        s.account_note.clear();
                        if signing_out||creating {s.account_name.update(cx,|t,cx|{t.text.clear();cx.notify()});}
                    },
                    Err(_)=>s.account_note=if signing_out {"Couldn’t confirm sign-out. Remove this device from another session."}else if model_edit.is_some(){"Couldn’t save the model. Refresh to review recent changes and check the model ID."}else{"Couldn’t sync this account. Check your connection or sign in again."}.into(),
                }
                cx.notify();
            });
        }).detach();
    }
    pub(super) fn cloud_panel(&self, cx: &mut Context<Self>) -> gpui::Div {
        let s=&self.settings;
        let mut panel = self.nav.sections.panel("MAGS account");
        if s.account.signed_in {
            panel=panel
                .child(div().text_sm().text_color(rgb(ACCENT)).child("Your studio"))
                .child(div().text_sm().child("Models for new jobs"))
                .child(div().text_sm().text_color(rgb(MUTED)).child("Enter a model ID available to your account. Use default for the local Codex default."))
                .child(div().flex().gap_2().child(div().flex_1().child(s.cloud_model.clone()))
                    .child(button("account-cloud-model","Save cloud model",ACCENT).on_click(cx.listener(|this,_,_,cx|{
                        let s=&this.settings;
                        let name=s.cloud_model.read(cx).text.trim().to_owned();
                        if !name.is_empty(){this.account_action(account::Action::SaveModel("api",name,s.account.cloud.revision,s.account.owner.clone()),cx)}
                    }))))
                .child(div().flex().gap_2().child(div().flex_1().child(s.local_model.clone()))
                    .child(button("account-local-model","Save local model",ACCENT).on_click(cx.listener(|this,_,_,cx|{
                        let s=&this.settings;
                        let name=s.local_model.read(cx).text.trim().to_owned();
                        if !name.is_empty(){this.account_action(account::Action::SaveModel("local",name,s.account.local.revision,s.account.owner.clone()),cx)}
                    }))))
                .child(div().text_sm().child(format!("Projects · {}",s.account.projects.join("  ·  "))))
                .child(div().text_sm().child(format!("Devices · {}",s.account.devices.join("  ·  "))))
                .child(div().text_sm().text_color(rgb(MUTED)).child(s.account.github.as_ref().map(|u|format!("New private repositories belong to @{u} on GitHub.")).unwrap_or_else(||"Sign in to your own GitHub in the account portal, then refresh.".into())))
                .when(s.account.github.is_some(),|panel|panel.child(div().flex().gap_2().child(div().flex_1().child(s.account_name.clone()))
                    .child(button("account-new","Create private project",ACCENT).on_click(cx.listener(|this,_,_,cx|{
                        let name=this.settings.account_name.read(cx).text.trim().to_owned();
                        if !name.is_empty(){this.account_action(account::Action::Create(name),cx)}
                    })))))
                .child(div().flex().flex_wrap().gap_2()
                    .child(button("account-refresh","Refresh",ACCENT).on_click(cx.listener(|this,_,_,cx|this.account_action(account::Action::Resume,cx))))
                    .child(button("account-portal",if s.account.github.is_none(){"Sign in to GitHub"}else{"Manage account"},ACCENT).on_click(cx.listener(|_,_,_,cx|cx.open_url(account::API))))
                    .child(button("account-exit","Sign out",MUTED).on_click(cx.listener(|this,_,_,cx|this.account_action(account::Action::Logout,cx)))));
        } else {
            let login=|id:&'static str,label:&'static str,create:bool,cx:&mut Context<Self>|button(id,label,if create{MUTED}else{ACCENT})
                .on_click(cx.listener(move|this,_,_,cx|{
                    if this.settings.account_busy{return}
                    match account::Login::begin(create){
                        Ok(flow)=>this.account_action(account::Action::Login(flow),cx),
                        Err(_)=>{this.settings.account_note="Close the other sign-in window and try again.".into();cx.notify();}
                    }
                }));
            panel=panel.child(div().text_sm().text_color(rgb(TEXT)).child("Your studio, anywhere"))
                .child(div().text_sm().text_color(rgb(MUTED)).child("Use one account on your computer and phone. Sign in securely in your browser."))
                .child(div().flex().flex_wrap().gap_2()
                    .child(login("account-login","Sign in",false,cx))
                    .child(login("account-signup","Create account",true,cx))
                    .child(button("account-resume","Resume session",MUTED).on_click(cx.listener(|this,_,_,cx|this.account_action(account::Action::Resume,cx)))));
        }
        if !s.account_note.is_empty(){panel=panel.child(div().text_sm().text_color(rgb(MUTED)).child(s.account_note.clone()));}
        let Some(studio) = self.backend.studio() else {return panel};
        panel=panel.child(button("existing-profile",if s.legacy_profiles{"Hide existing profiles"}else{"Existing service profiles"},MUTED)
            .on_click(cx.listener(|this,_,_,cx|{this.settings.legacy_profiles=!this.settings.legacy_profiles;cx.notify()})));
        if !s.legacy_profiles {return panel}
        let root = studio.paths.root.clone();
        let view = self.settings.connections.lock().unwrap().get(&root).cloned().unwrap_or_default();
        let action = |id: &'static str, label: &'static str, verb: &'static str, cx: &mut Context<Self>| {
            let path = root.clone();
            button(id, label, if verb == "watch" { ACCENT } else { MUTED }).on_click(cx.listener(move |this, _, _, cx| {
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
        let panel=if view.connected {
            let mut row=div().flex().flex_wrap().gap_2().items_center().child("Cloud queue");
            if let Some(doc)=&view.cloud_settings {
                let field=|name:&str|doc["fields"][name]["value"].as_u64().unwrap_or_default();
                let pause=field("pauseQueue");
                let films=field("allowFilms");
                let count=field("parallelJobs");
                let change=|id:&'static str,label:&'static str,name:&'static str,value:u64,cx:&mut Context<Self>| {
                    let path=root.clone();
                    let data=serde_json::json!({"scope":doc["scope"],"name":name,"value":value,
                        "version":doc["fields"][name]["version"],"ticket":format!("{:?}",std::time::SystemTime::now())});
                    button(id,label,ACCENT).on_click(cx.listener(move|this,_,_,cx|{
                        let mut map=this.settings.connections.lock().unwrap();
                        let c=map.entry(path.clone()).or_default();
                        if c.connected && c.cloud_edit.is_none(){c.cloud_edit=Some(data.clone());c.cloud_error=false;}
                        cx.notify();
                    }))
                };
                if view.cloud_edit.is_some() {row=row.child("Saving cloud settings…");}
                else {
                    row=row.child(change("cloud-freeze",if pause==1 {"Resume new jobs"} else {"Pause new jobs"},"pauseQueue",u64::from(pause==0),cx))
                        .child(change("cloud-films",if films==1 {"Disable new videos"} else {"Allow new videos"},"allowFilms",u64::from(films==0),cx))
                        .child(if count==0 {"Concurrency · service default".to_owned()}else{format!("Concurrency · {count}")});
                    if count>0 {row=row.child(change("cloud-less","−","parallelJobs",count-1,cx))}
                    if count<32 {row=row.child(change("cloud-more","+","parallelJobs",count+1,cx))}
                }
            } else {row=row.child("Reading cloud settings…")}
            if view.cloud_error {row=row.child(div().text_color(rgb(WARN)).child("Couldn’t confirm this change. Check the latest settings."));}
            panel.child(row).child(div().text_xs().text_color(rgb(MUTED)).child("Shared with Companion for this workspace. Running jobs continue."))
        } else {panel};
        let import_root = root.clone();
        let export_root = root.clone();
        let panel = panel
            .child(div().text_sm().text_color(rgb(TEXT)).child(format!("Active folder · {}", root.display())))
            .child(div().text_xs().text_color(rgb(MUTED)).child("Paired projects reconnect after wake and when reopened. Disconnect stops automatic sync until you reconnect."))
            .child(div().flex().gap_2().items_center()
                .child(button("sync-import", "Import profile…", ACCENT).on_click(cx.listener(move |_, _, _, cx| {
                    let folder = import_root.clone();
                    let rx = cx.prompt_for_paths(gpui::PathPromptOptions { files: true, directories: false, multiple: false, prompt: Some("Select trusted service JSON".into()) });
                    cx.spawn(async move |this, cx| {
                        if let Ok(Ok(Some(paths))) = rx.await {
                            if let Some(path) = paths.into_iter().next().filter(|p| p.extension().is_some_and(|s| s == "json")) {
                                let _ = this.update(cx, |app, _| app.project_session(&folder, "import", Some(path.into_os_string())));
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
                .child(action("sync-once","Sync once","sync",cx))
                .child(action("sync-stop","Disconnect","stop",cx)))
            .when_some(view.pending_pair.clone(), |panel, (verb, name)| {
                let folder = root.clone();
                let cancel_folder = root.clone();
                let label = if verb == "pair-cloud" { "cloud first" } else { "local first" };
                panel.child(div().flex().flex_col().gap_1()
                    .child(format!("Pair {} with {} ({label})?", root.display(), name))
                    .child("This links the folder to that workspace and starts two-way file sync.")
                    .child(div().flex().gap_2()
                        .child(button("confirm-project-pair", "Confirm pairing", ACCENT).on_click(cx.listener(move |this, _, _, cx| {
                            let pending = this.settings.connections.lock().unwrap().entry(folder.clone()).or_default().pending_pair.take();
                            if pending.as_ref().is_some_and(|(v, n)| *v == verb && n == &name)
                                && this.settings.workspace.read(cx).text.trim() == name {
                                this.project_session(&folder, verb, Some(name.clone().into()));
                            }
                            cx.notify();
                        })))
                        .child(button("cancel-project-pair", "Cancel", MUTED).on_click(cx.listener(move |this, _, _, cx| {
                            this.settings.connections.lock().unwrap().entry(cancel_folder.clone()).or_default().pending_pair = None;
                            cx.notify();
                        })))))
            })
            .child(div().flex().gap_2().flex_wrap()
                .child(button("sync-phone-profile", "Export iPhone profile…", ACCENT).on_click(cx.listener(move |_, _, _, cx| {
                    let folder = export_root.clone();
                    let rx = cx.prompt_for_paths(gpui::PathPromptOptions { files: false, directories: true, multiple: false, prompt: Some("Save iPhone profile here".into()) });
                    cx.spawn(async move |this, cx| {
                        if let Ok(Ok(Some(paths))) = rx.await {
                            if let Some(path) = paths.into_iter().next() {
                                let _ = this.update(cx, |app, _| app.project_session(&folder, "export", Some(path.into_os_string())));
                            }
                        }
                    }).detach();
                })))
                .child(action("sync-phone","Test iPhone","phone-test",cx)))
            .when(!view.phone.is_empty(), |d| d.child(div().text_sm().text_color(rgb(ACCENT)).child(view.phone)))
            .when(view.linked_paused, |p| p.child(div().text_sm().text_color(rgb(WARN)).child("A linked worktree has a different pairing. Its files are paused. Main project sync remains active.")))
            .child(div().text_sm().text_color(rgb(TEXT)).child(if view.message.is_empty() { "Ready to check access".into() } else {view.message}))
            .child(div().text_xs().text_color(rgb(ACCENT)).child([view.route,view.head,view.jobs].into_iter().filter(|s| !s.is_empty()).collect::<Vec<_>>().join(" · ")));
        let mut tools=div().flex().flex_wrap().gap_2();
        for (index, tool) in view.tools.iter().enumerate() {
            let selected=self.settings.cloud_action.read(cx).text==*tool;
            let id=tool.clone();
            tools=tools.child(button(("choose-cloud-tool",index as u64), tool.clone(), if selected { ACCENT } else { MUTED })
                .on_click(cx.listener(move |this,_,_,cx|{
                    this.settings.cloud_action.update(cx,|field,cx|{field.text=id.clone();cx.notify();});
                })));
        }
        panel
            .child(div().text_sm().text_color(rgb(TEXT)).child("Independent cloud task"))
            .when(view.connected,|panel|panel.child(action("refresh-cloud-tools","Refresh available tools","catalog",cx)))
            .when(cfg!(target_os = "macos") && view.connected, |panel| panel.child(action("workspace-tool-library", "Browse cloud tool library", "tool-library", cx)).child(action("workspace-repository", "Open repository", "repository", cx)))
            .when(!cfg!(target_os = "macos"), |panel| panel.child(tools))
            .child(div().text_xs().text_color(rgb(MUTED)).child("Uses the last synced version. Choose studio/codex with a prompt or enter an enabled role/tool with JSON arguments. The cloud may change files and consume credits. Keep this connection open until you see a receipt."))
            .child(self.settings.cloud_action.clone())
            .child(self.settings.cloud_request.clone())
            .child(button("cloud-submit", "Run on cloud checkpoint", ACCENT).on_click(cx.listener(move |this, _, _, cx| {
                let action = this.settings.cloud_action.read(cx).text.trim();
                let request = this.settings.cloud_request.read(cx).text.trim();
                if let Some(body) = cloud_payload(action, request) {
                    this.project_session(&root, "submit", Some(body.into()));
                } else {
                    this.backend.log(Level::Warn,"sync","Enter studio/codex and a prompt or role/tool and a JSON object.");
                }
            })))
            .when(!view.receipt.is_empty(), |d| d.child(div().text_xs().text_color(rgb(ACCENT)).child(view.receipt)))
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
                    "parallelFeatures"=>Some(&self.settings.ap_parallel),"downloadMB"=>Some(&self.settings.lib_mb),_=>None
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
            toggle("s-ap-approve", "Auto-approve blueprints of any size after dependency and review checks", d.autopilot.auto_approve_blueprints, |c| c.autopilot.auto_approve_blueprints = !c.autopilot.auto_approve_blueprints),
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
                .child(crate::app::desk::field("Parallel features", self.settings.ap_parallel.clone()))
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
        assert!(session_message("MAGS_QUEUED cloud-demo").is_some());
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
    pub(super) fn movie_cloud_sources(&self)->(bool,Vec<super::cloud_records::CloudFlow>){
        let Some(s)=self.backend.studio() else{return Default::default()};
        self.settings.connections.lock().ok().and_then(|m|m.get(&s.paths.root).map(|v|(v.connected,v.cloud_flows.clone()))).unwrap_or_default()
    }
}

/// Headless and desktop sessions use one parser, trust policy and command path.
pub(crate) struct SessionHost {
    backend:std::sync::Arc<crate::backend::Backend>,
    connections:Connections,
}
impl SessionHost {
    pub(crate) fn new(backend:std::sync::Arc<crate::backend::Backend>)->Self{Self{backend,connections:Default::default()}}
    pub(crate) fn tick(&self,root:&std::path::Path){
        let Some(s)=self.backend.studio() else{return};
        if !std::fs::symlink_metadata(root.join(".mags-workspace.json")).is_ok_and(|m|m.is_file()&&m.len()<=4096)
          || !s.db.meta_get("mags-sync-paused").is_ok_and(|v|v.as_deref()!=Some("yes")) {return}
        if !self.connections.lock().unwrap().entry(root.to_owned()).or_default().claim_resume(std::time::SystemTime::now()){return}
        self.start_project_session(root,"watch",None,true)
    }
    fn start_project_session(&self, root: &std::path::Path, action: &'static str, argument: Option<std::ffi::OsString>, automatic: bool) {
        let Some(studio) = self.backend.studio().filter(|s| s.paths.root == root) else { return };
        let watch = matches!(action, "watch" | "pair-cloud" | "pair-local");
        let state = self.connections.clone();
        if action == "stop" {
            let mut map = state.lock().unwrap();
            let view = map.entry(root.to_owned()).or_default();
            view.disconnected = true;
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
        let root = root.to_owned();
        if watch {
            let mut map = state.lock().unwrap();
            let view = map.entry(root.clone()).or_default();
            if view.watch_open || (automatic && view.disconnected) { return; }
            view.watch_open = true;
            view.resume_checked = true;
            view.disconnected = false;
            view.retry_at = None;
        }
        let b = self.backend.clone();
        let start = if action == "stop" { "Disconnecting…" } else { "Checking connection. Complete browser sign-in if requested." };
        state.lock().unwrap().entry(root.clone()).or_default().message = start.into();
        b.log(Level::Info, "sync", start);
        self.backend.spawn("sync", async move {
            use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
            use std::process::Stdio;
            let mut reported_error = false;
            let mut needs_user = false;
            let mut watching = false;
            let result: anyhow::Result<()> = async {
                let mut argument = argument;
                let input = if action=="submit" { argument.take().and_then(|s| s.into_string().ok()) } else { None };
                let reviews = matches!(action, "watch" | "pair-cloud" | "pair-local");
                let mut child = studio_proc::tokio_command(&adapter)
                    .env("MAGS_ELEVEN_V4", if reviews { "1" } else { "0" })
                    .env("MAGS_COMPOSER_V2", if reviews { "1" } else { "0" })
                    .env("MAGS_DEVLOG_V1", if reviews { "1" } else { "0" })
                    .env("MAGS_PAUSE_V1", if reviews { "1" } else { "0" })
                    .env("MAGS_HANDOFF_V1", if reviews { "1" } else { "0" })
                    .env("MAGS_DESKTOP_REVIEW_V2", if reviews { "1" } else { "0" })
                    .env("MAGS_DESKTOP_RUN_V1","1").env("MAGS_DESKTOP_RETRY_V1","1").env("MAGS_RESUME_PAIRING",if automatic { "1" } else { "0" }).args(["--mags-session", action]).arg(&root).arg(std::process::id().to_string()).args(argument)
                    .current_dir(adapter.parent().unwrap()).stdin(if input.is_some() || reviews { Stdio::piped() } else { Stdio::null() }).stdout(Stdio::piped()).stderr(Stdio::null())
                    // A watch observes this PID and parks unfinished attempts
                    // before exiting. Other one-shot children die with the UI.
                    .kill_on_drop(!reviews).spawn()?;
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
                    if matches!(line.as_str(), "MAGS_LOCKED" | "MAGS_UNPAIRED" | "MAGS_MISMATCH" |
                        "MAGS_FIRST_PAIR" | "MAGS_SIGNIN_FAILED" | "MAGS_NO_REMOTE" | "MAGS_INVALID_PAIR") {
                        needs_user = true;
                        reported_error = true;
                    }
                    if line == "MAGS_CONNECTED" {
                        let mut map = state.lock().unwrap();
                        let entry = map.entry(root.clone()).or_default();
                        if entry.disconnected { return Ok(()); }
                        entry.failures = 0;
                        watching = true;
                        if let Err(error) = studio.db.meta_set("mags-sync-paused","no") {
                            b.log(Level::Warn,"sync",format!("Could not save the reconnect preference: {error}"));
                        }
                    }
                    if let Some(raw)=line.strip_prefix("MAGS_CLOUD_PREFS ") {
                        if reviews && watching && raw.len()<4096 {
                            if let Ok(doc)=serde_json::from_str::<serde_json::Value>(raw) {
                                let mut map=state.lock().unwrap();
                                let view=map.entry(root.clone()).or_default();
                                if doc["fields"].is_object(){view.cloud_settings=Some(doc.clone());}
                                if doc["reply"].is_string() && view.cloud_edit.as_ref().is_some_and(|e|e["ticket"]==doc["reply"]){
                                    view.cloud_edit=None;
                                }
                                view.cloud_error=doc["error"]==true;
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
                                    response["cloudEdit"]=state.lock().unwrap().get(&root).and_then(|v|v.cloud_edit.clone()).unwrap_or_default();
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
                                let mut bytes = serde_json::to_vec(&response)?;
                                bytes.push(b'\n');
                                if !matches!(tokio::time::timeout(std::time::Duration::from_secs(2), pipe.write_all(&bytes)).await, Ok(Ok(()))) {
                                    review_pipe = None;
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
                            if let Some(studio)=b.studio().filter(|s| valid && s.paths.root==root) {
                                b.spawn("retry",studio.retry_failed_request((*idea).to_owned(),Some(((*id).to_owned(),(*rev).to_owned()))));
                            }
                        }
                        continue;
                    }
                    if let Some(raw)=line.strip_prefix("MAGS_TOOLS ") {
                        let tools:Vec<&str>=raw.split(',').filter(|t| !t.is_empty()).collect();
                        if tools.len()<=512 && tools.iter().all(|t| t.split_once('/').is_some_and(|(r,n)|valid_workspace(r)&&valid_workspace(n))) {
                            state.lock().unwrap().entry(root.clone()).or_default().tools=tools.into_iter().map(str::to_owned).collect();
                        }
                        continue;
                    }
                    if let Some((level, text)) = session_message(&line) {
                        if matches!(line.as_str(), "MAGS_STORAGE_UNAVAILABLE" | "MAGS_SIGNIN_FAILED") { reported_error = true; }
                        let reports = if line.starts_with("MAGS_HEAD ") {
                            let path=root.clone();
                            Some(tokio::task::spawn_blocking(move || super::cloud_records::read(&path)).await?)
                        } else {None};
                        let mut map = state.lock().unwrap();
                        let view = map.entry(root.clone()).or_default();
                        if line=="MAGS_CONNECTED" {view.connected=!view.disconnected;}
                        if line=="MAGS_SYNC_LIMIT" {view.sync_limited=true;}
                        if line=="MAGS_ACTIVITY_LIMIT" {view.activity_limited=true;}
                        if line.starts_with("MAGS_HEAD ") {view.sync_limited=false;}
                        if line=="MAGS_ACTIVITY_CURRENT" {view.activity_limited=false;}
                        if line=="MAGS_ACTIVITY_DELAYED" {view.activity_delayed=true;}
                        if line=="MAGS_ACTIVITY_CURRENT" {view.activity_delayed=false;}
                        if line=="MAGS_LINKED_PAUSED" {view.linked_paused=true;}
                        if line=="MAGS_LINKED_CURRENT" {view.linked_paused=false;}
                        if line.starts_with("MAGS_QUEUED ") {
                            view.receipt = text.clone();
                            view.message = "Follow the job from either device.".into();
                        } else if line.starts_with("MAGS_PHONE") {
                            view.phone = text.clone();
                            if line != "MAGS_PHONE_OK" {
                                drop(map);
                                b.log(Level::Info, "sync", "Phone check ready. See Project sync for the code.");
                                continue;
                            }
                        } else if line.starts_with("MAGS_HEAD ") {
                            view.head = text.clone();
                            if let Some(reports)=reports {
                                view.flow_error=reports.is_err();
                                view.cloud_flows=reports.unwrap_or_default();
                            }

                            view.message = "Project checked".into();
                        } else if line.starts_with("MAGS_JOBS ") { view.jobs = text.clone(); }
                        else if line.starts_with("MAGS_ROUTE ") { view.route = text.clone(); }
                        else { view.message = text.clone(); }
                        drop(map);
                        b.log(level, "sync", text);
                    }
                }
                anyhow::ensure!(child.wait().await?.success(), "Check pairing, browser sign-in, network and adapter version.");
                let mut map = state.lock().unwrap();
                let view = map.entry(root.clone()).or_default();
                if action=="stop" || watching {view.connected=false;}
                if action == "stop" || (watching && !view.message.starts_with("Conflicting")) {
                    view.message = "Disconnected".into();
                    view.jobs.clear();
                }
                Ok(())
            }.await;
            if result.is_err() {
                let mut map = state.lock().unwrap();
                let entry = map.entry(root.clone()).or_default();
                if action=="watch" || action=="stop" || watching {entry.connected=false;}
                if !reported_error { match action {
                    "phone-test" => entry.phone = "Test incomplete. Check pairing and sign-in, then try again.".into(),
                    "submit" => entry.message = "Check the project connection, enabled cloud tools and job feed before retrying.".into(),
                    "export" => entry.message = "Pair this folder first and choose a folder without an existing phone profile.".into(),
                    _ => entry.message = "Connection failed. Check the adapter, trusted profile, sign-in and workspace.".into(),
                }}
            }
            // Retry interrupted startup too, including a short-lived lock from
            // the previous process. Never repeat pairing or submit an action.
            if watch {
                let mut map = state.lock().unwrap();
                let entry = map.entry(root.clone()).or_default();
                entry.watch_open = false;
                entry.connected = false;
                entry.linked_paused = false;
                entry.activity_delayed = false;
                entry.sync_limited = false;
                entry.activity_limited = false;
                entry.head.clear();
                entry.jobs.clear();
                if entry.disconnected {
                    entry.message = "Disconnected".into();
                } else if !needs_user && (watching || action=="watch") && !entry.message.starts_with("Conflicting")
                    && studio.db.meta_get("mags-sync-paused").is_ok_and(|v| v.as_deref()!=Some("yes")) {
                    entry.retry_later(std::time::SystemTime::now());
                }
            }
            b.log(Level::Info, "sync", "Session request finished.");
            result
        });
    }

}
