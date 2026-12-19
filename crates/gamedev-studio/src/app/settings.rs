//! Settings: everything in `%APPDATA%\gamedev-studio\config.toml`, editable in-app.

#[path = "account.rs"]
pub(super) mod account;
#[path = "account_comparison_ui.rs"]
mod comparison_ui;
#[path = "account_pickup.rs"]
mod pickup;
#[path = "sync_health.rs"]
mod sync_health;
#[cfg(any(target_os="macos",target_os="linux",windows))]
#[path = "task_admission.rs"]
mod task_admission;
#[cfg(any(target_os="macos",target_os="linux",windows))]
#[path = "merge_wire.rs"]
mod merge_wire;
#[cfg(all(test,any(target_os="macos",target_os="linux",windows)))]
#[path = "merge_wire_tests.rs"]
mod merge_wire_tests;
use sync_health::SyncHealth;
use super::StudioApp;
use crate::backend::reconnect::Backoff;
use crate::widgets::{button, primary, theme::*, TextInput};
use gpui::{div, prelude::*, rgb, Context, Entity, SharedString};
use studio_core::config::{SourceScheduling, StudioConfig};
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
    adapter_unavailable: bool,
    watch_open: bool,
    verification: Option<std::time::SystemTime>,
    owner: Option<(String,String)>,
    owner_epoch: u64,
    probe: Option<uuid::Uuid>,
    adapter_id: Option<uuid::Uuid>,
    #[cfg(any(target_os="macos",target_os="linux",windows))]
    admission: task_admission::Admission,
    #[cfg(any(target_os="macos",target_os="linux",windows))]
    warned_hold: bool,
    last_tick: Option<std::time::SystemTime>,
    #[cfg(any(target_os="macos",target_os="linux",windows))]
    companion_open: bool,
    #[cfg(any(target_os="macos",target_os="linux",windows))]
    companion_retry: Option<std::time::Instant>,
    disconnected: bool,
    retry_at: Option<std::time::SystemTime>,
    failures: u8,
    health: SyncHealth,
    pending_pair: Option<(&'static str, String)>,
}
impl Connection {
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
        "MAGS_FILES_ISOLATED" => warn("Some files are held on this Mac for privacy review. Other files can still sync."),
        "MAGS_SYNC_RESTRICTED" => warn("Project files need a privacy review. Only workflow status was synced."),
        "MAGS_RETRY" => warn("Checkpoint incomplete. Keeping local edits and retrying."),
        "MAGS_ACTIVITY_DELAYED" => warn("Companion activity is delayed. Retrying automatically."),
        "MAGS_ACTIVITY_CURRENT" => info("Companion activity is up to date."),
        "MAGS_ACTIVITY_PREVIEW" => warn("Companion activity is available as a preview. The cloud service needs an update to verify totals and deletions."),
        "MAGS_LINKED_PAUSED" => warn("A linked worktree needs its original pairing. Main project sync is still active."),
        "MAGS_LINKED_CURRENT" => info("Linked worktrees verified."),
        "MAGS_UNPAIRED" => warn("Enter a pairing name to connect this folder."),
        "MAGS_ACTIVE" => info("Session already active. Disconnect to retest or switch mode."),
        "MAGS_FIRST_PAIR" => warn("Pairing stopped before file transfer. Open a new empty project folder for this cloud workspace, or pair this folder with a new workspace of its own."),
        "MAGS_LOCKED" => warn("The project’s pairing file belongs to a different workspace or could not be verified. Open the folder linked to the intended workspace."),
        "MAGS_INVALID_PAIR" => warn("Check the saved folder, account and branch before reconnecting."),
        "MAGS_RESUME_UNAVAILABLE" => warn("Unlock your desktop credential store to reconnect after relaunch."),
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

fn restore_account_project(data:&mut account::Overview,previous:&account::Overview,bound:Option<(String,String)>){
    if !data.signed_in || data.selected.is_some() {return}
    let ready=|id:&String|data.projects.iter().any(|p|p.id==*id && p.status=="READY");
    // An explicit cloud selection wins across same-account refreshes. On
    // reopen, use only a verified binding for the current local folder.
    let remembered=previous.selected.as_ref().filter(|id|previous.owner==data.owner && ready(id)).cloned();
    data.selected=remembered.or_else(||bound.and_then(|(owner,id)|(owner==data.owner && ready(&id)).then_some(id)));
}

pub(crate) fn account_epoch() -> u64 { account::epoch() }

struct AccountResume {
    epoch: u64,
    pending: Option<Backoff>,
    // The account may finish loading before the foreground engine is published.
    selection: Option<std::path::PathBuf>,
}
impl AccountResume {
    fn take(&mut self, now: std::time::SystemTime, epoch: u64) -> Option<Backoff> {
        if self.epoch != epoch {
            self.cancel();
        }
        self.pending.take_if(|retry| retry.due(now))
    }
    fn cancel(&mut self) {
        self.pending = None;
        self.selection = None;
    }
}

pub struct SettingsForm {
    resume: AccountResume,
    email: Entity<TextInput>,
    password: Entity<TextInput>,
    code: Entity<TextInput>,
    step: account::Step,
    pending_create: Option<(String,String,String)>,
    account: account::Overview,
    pickup: Option<pickup::Pickup>,
    account_busy: bool,
    account_note: String,
    account_name: Entity<TextInput>,
    cloud_model: Entity<TextInput>,
    local_model: Entity<TextInput>,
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
    fn require_sign_in(&mut self) {
        self.resume.cancel();
        if self.account.signed_in {
            self.step = account::Step::SignIn;
        }
        self.account.signed_in = false;
        self.account_note = account::SignInRequired.to_string();
    }

    pub fn new(cfg: &StudioConfig, sessions: &SessionPool, foreground: bool, cx: &mut Context<StudioApp>) -> Self {
        Self {
            email:input(cx,"Email",String::new()),
            password:cx.new(|cx|TextInput::new(cx,"Password",false).masked()),
            code:cx.new(|cx|TextInput::new(cx,"Verification code",false).masked()),
            step:Default::default(),
            resume: AccountResume {
                epoch: account::epoch(),
                pending: (foreground && std::env::var_os("MAGS_CHECK_DRAW").is_none()).then(Backoff::default),
                selection: cfg.last_project.as_ref().map(|p| studio_core::config::ProjectPaths::new(p).root),
            },
            pending_create:None, pickup:None, account: Default::default(), account_busy: false, account_note: String::new(),
            account_name: input(cx, "New project name", String::new()),
            cloud_model: input(cx, "Cloud model ID", String::new()),
            local_model: input(cx, "Local model ID or default", String::new()),
            synced: crate::backend::preferences::values(cfg),
            connections: sessions.0.clone(),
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

    pub(super) fn account_tick(&mut self,cx:&mut Context<Self>){
        let s = &mut self.settings;
        if !s.account_busy && s.account.signed_in && account::sign_in_required() {
            s.require_sign_in();
            cx.notify();
        }
        if s.account.jobs.comparison.as_ref().is_some_and(|p| {
            !matches!(self.tab,super::Tab::Setup | super::Tab::Workspace | super::Tab::Settings)
                || s.account_busy || !p.valid(&s.account,account::epoch())
        }) {
            s.account.jobs.comparison=None;
            cx.notify();
        }
        if !s.account_busy && !s.account.signed_in {
            if let Some(retry) = s.resume.take(std::time::SystemTime::now(), account::epoch()) {
                if s.email.read(cx).text.is_empty() && s.password.read(cx).text.is_empty() {
                    self.run_account_action(account::Action::Resume, Some(retry), cx);
                } else {
                    s.resume.cancel();
                }
            }
        } else if !s.account_busy && s.resume.selection.is_some() {
            if let Some(engine) = self.backend.studio() {
                let root = &engine.paths.root;
                if s.resume.selection.take().as_ref() == Some(root) && s.account.selected.is_none()
                    && s.resume.epoch == account::epoch() && !studio_core::config::account_migration_held(root)
                {
                    restore_account_project(&mut s.account, &Default::default(), account::binding(root));
                    if s.account.selected.is_some() {
                        self.job_request(account::recovery::Request::List{attention:true,cursor:None},cx);
                    }
                }
            }
        }
        self.pickup_tick(cx);
        // The host owns synchronization, including when no window renders.
    }
    pub(super) fn sync_label(&self)->String{
        if !self.settings.account.signed_in {
            if self.settings.account_busy {return "Checking account…".into()}
            if self.settings.resume.pending.is_some_and(Backoff::retrying) {
                return "Offline · retrying".into()
            }
            return "Sign in".into()
        }
        let Some(studio)=self.backend.studio() else{return "Projects".into()};
        if let Some((a,id))=account::binding(&studio.paths.root){
            if a!=self.settings.account.owner{return "Different account".into()}
            let map=self.settings.connections.lock().unwrap();
            let Some(state)=map.get(&studio.paths.root) else{return "Connecting…".into()};
            if state.owner.as_ref()!=Some(&(a,id)) || state.owner_epoch!=account::epoch(){
                return "Checking account…".into()
            }
            return state.delivery_label(std::time::SystemTime::now()).into()
        }
        "Select project".into()
    }
    fn change_form(&mut self,step:account::Step,cx:&mut Context<Self>){
        let s=&mut self.settings;
        if s.account_busy{return}
        s.resume.cancel();
        self.backend.cancel_restore();
        s.step=step;s.account_note.clear();
        for field in [&s.password,&s.code] {field.update(cx,|t,cx|{t.text.clear();cx.notify()});}
        cx.notify();
    }
    fn submit_auth(&mut self,resend:bool,cx:&mut Context<Self>){
        let s=&mut self.settings;
        if s.account_busy{return}
        s.resume.cancel();
        self.backend.cancel_restore();
        let stage=s.step.clone();
        let email=s.email.read(cx).text.clone();
        let password=s.password.update(cx,|f,cx|{cx.notify();f.take()});
        let code=s.code.update(cx,|f,cx|{cx.notify();f.take()});
        s.account_busy=true;s.account_note="Checking with Cognito…".into();cx.notify();
        cx.spawn(async move|this,cx|{
            let result=cx.background_executor().spawn(async move{account::native(stage,email,password,code,resend)}).await;
            let _=this.update(cx,|app,cx|{
                app.settings.account_busy=false;
                match result {
                    Ok(account::Next::Form(step,note))=>{app.change_form(step,cx);app.settings.account_note=note.into();}
                    Ok(account::Next::SignedIn(login))=>{app.change_form(account::Step::SignIn,cx);app.account_action(account::Action::Login(login),cx);}
                    Err(error)=>app.settings.account_note=match error.to_string().as_str(){
                        "invalid-code"=>"That code is incorrect or expired. Try a fresh code.",
                        "throttled"=>"Too many attempts. Wait a few minutes and try again.",
                        "policy"=>"Use at least 12 characters with upper and lowercase letters, a number and a symbol.",
                        _=>"Couldn’t verify this request. Check your details and connection, or start sign-in again."
                    }.into()
                }
                cx.notify()
            });
        }).detach();
    }
    fn job_request(&mut self,request:account::recovery::Request,cx:&mut Context<Self>){
        use account::recovery::Request;
        let settings=&mut self.settings;
        if settings.account_busy || !settings.account.signed_in {return}
        let Some(project)=settings.account.selected.clone() else{return};
        let owner=settings.account.owner.clone();
        let state=&mut settings.account.jobs;
        let more=matches!(&request,Request::List{cursor:Some(_),..});
        if state.pending.is_some() {return}
        if let Request::List{attention,cursor}= &request {
            if cursor.is_some() && (cursor!=&state.next || state.all==*attention || !state.checked){return}
            if state.all==*attention {*state=account::recovery::View{all:!*attention,..Default::default()};}
        }
        if let Request::Status(row)= &request {
            if !state.checked || !state.rows.contains(row){return}
        }
        if let Request::Offer(offer) = &request {
            if !state.confirms(offer,&owner,&project) {return}
        } else {
            state.offer=None;
        }
        if let Request::Repair(row,op)= &request {
            if !state.checked || state.confirm.as_ref()!=Some(&(row.job_id.clone(),*op)) || !state.rows.contains(row){return}
        }
        let epoch=account::epoch();
        let key=uuid::Uuid::new_v4();
        state.comparison=None;
        state.pending=Some(key);state.confirm=None;state.message=None;
        cx.notify();
        cx.spawn(async move |this,cx|{
            let target=project.clone();
            let subject=owner.clone();
            let reply=cx.background_executor().spawn(async move{account::recovery::run(&subject,&target,epoch,request)}).await;
            let _=this.update(cx,|app,cx|{
                let active=&mut app.settings.account;
                if active.owner!=owner || active.selected.as_ref()!=Some(&project) || active.jobs.pending!=Some(key){return}
                if account::epoch()==epoch && active.signed_in {active.jobs.accept(key,more,reply);}
                else {active.jobs=Default::default();}
                cx.notify();
            });
        }).detach();
    }
    fn job_panel(&self,cx:&mut Context<Self>)->gpui::Div{
        use account::recovery::{Request,Repair};
        let jobs=&self.settings.account.jobs;
        let all=jobs.all;
        let enabled=jobs.pending.is_none() && !self.settings.account_busy;
        let mut header=div().flex().flex_wrap().items_center().gap_2()
            .child(div().text_sm().child("Account jobs"));
        if enabled {
            for (title,attention) in [("Needs attention",true),("All jobs",false)] {
                header=header.child(button(title,title,if all!=attention {ACCENT}else{MUTED})
                    .on_click(cx.listener(move|app,_,_,cx|app.job_request(Request::List{attention,cursor:None},cx))));
            }
            header=header.child(button("refresh-account-jobs","Refresh",ACCENT)
                .on_click(cx.listener(move|app,_,_,cx|app.job_request(Request::List{attention:!all,cursor:None},cx))));
        }else if jobs.pending.is_some(){header=header.child(div().text_xs().child("Checking job status…"))}
        let mut pane=div().flex().flex_col().gap_2().p_2().child(header);
        if let Some(message)=jobs.message {
            pane=pane.child(div().text_sm().text_color(rgb(if jobs.checked {MUTED}else{WARN})).child(message));
        }
        if jobs.checked && enabled && jobs.rows.is_empty(){
            let text=if jobs.next.is_some(){"More jobs are available to check."}else if all{"No account jobs."}else{"No jobs need attention."};
            pane=pane.child(div().text_xs().text_color(rgb(MUTED)).child(text));
        }
        if !jobs.checked && !jobs.rows.is_empty(){pane=pane.child(div().text_xs().text_color(rgb(WARN)).child("Last verified records · refresh before taking action"));}
        for (index,row) in jobs.rows.iter().enumerate() {
            let mut card=div().flex().flex_col().p_2().gap_1().rounded_md().bg(rgb(PANEL2))
                .child(div().text_sm().child(row.summary()));
            for issue in &row.recovery_issues {
                card=card.child(div().text_xs().text_color(rgb(WARN)).child(issue.detail()));
            }
            if enabled && jobs.checked {
                if row.can_compare() {
                    card=card.child(self.comparison_panel(index,row,cx));
                }
                if !row.recovery_issues.is_empty() || jobs.unconfirmed_offers.contains(&row.job_id) {
                    let record=row.clone();
                    card=card.child(button(("check-account-job",index as u64),"Check status",ACCENT)
                        .on_click(cx.listener(move|this,_,_,cx|this.job_request(Request::Status(record.clone()),cx))));
                }
                if jobs.eligible(row) {
                    card=self.pickup_targets(index,row,card,cx);
                }
                for op in [Repair::Cleanup,Repair::Delivery] {
                    if !row.can_repair(op){continue}
                    let record=row.clone();
                    let confirmed=jobs.confirm.as_ref()==Some(&(row.job_id.clone(),op));
                    let mut actions=div().flex().items_center().gap_2().flex_wrap();
                    if confirmed {
                        let warning=match op {
                            Repair::Cleanup=>"Retire expired worker resources. Saved results will stay intact.",
                            Repair::Delivery=>"Resend the original queued job. Its worker can use your compute budget.",
                        };
                        actions=actions.child(div().text_xs().child(warning))
                            .child(button(("confirm-repair",index as u64),"Confirm",WARN)
                                .on_click(cx.listener(move|this,_,_,cx|this.job_request(Request::Repair(record.clone(),op),cx))))
                            .child(button(("cancel-repair",index as u64),"Cancel",MUTED)
                                .on_click(cx.listener(|this,_,_,cx|{this.settings.account.jobs.confirm=None;cx.notify()})));
                    }else{
                        actions=actions.child(button((op.label(),index as u64),op.label(),ACCENT)
                            .on_click(cx.listener(move|this,_,_,cx|{
                                let state=&mut this.settings.account.jobs;
                                if state.pending.is_none() && state.checked && state.rows.contains(&record) {
                                    state.comparison=None;state.offer=None;state.confirm=Some((record.job_id.clone(),op));cx.notify();
                                }
                            })));
                    }
                    card=card.child(actions);
                }
            }
            pane=pane.child(card);
        }
        if let Some(next)=jobs.next.clone().filter(|_|enabled && jobs.checked){
            pane=pane.child(button("more-account-jobs","More jobs",ACCENT)
                .on_click(cx.listener(move|app,_,_,cx|app.job_request(Request::List{attention:!all,cursor:Some(next.clone())},cx))));
        }
        pane
    }
    fn account_action(&mut self, action:account::Action, cx:&mut Context<Self>){
        if self.settings.account_busy {return}
        // Pressing Resume during backoff brings the read forward, without
        // repeating the original registration if its response was lost.
        if matches!(&action, account::Action::Resume) && !self.settings.account.signed_in
            && self.settings.resume.epoch == account::epoch()
        {
            if let Some(retry) = self.settings.resume.pending.take() {
                self.run_account_action(action, Some(retry), cx);
                return;
            }
        }
        self.settings.resume.cancel();
        if matches!(&action, account::Action::Login(_) | account::Action::Logout |
            account::Action::Select(..) | account::Action::Create(..) | account::Action::Retry(..)) {
            self.backend.cancel_restore();
        }
        self.run_account_action(action, None, cx);
    }
    fn run_account_action(&mut self, action:account::Action, automatic:Option<Backoff>, cx:&mut Context<Self>){
        let signing_out=matches!(&action,account::Action::Logout);
        if signing_out {self.settings.pickup=None;}
        let creating=matches!(&action,account::Action::Create(..));
        let silent = automatic.is_some();
        let model_edit=match &action {account::Action::SaveModel(mode,..)=>Some(*mode),_=>None};
        self.settings.account.jobs.comparison=None;
        self.settings.account_busy=true;
        self.settings.account_note="Connecting securely…".into();

        cx.notify();
        cx.spawn(async move |this,cx|{
            let result=cx.background_executor().spawn(async move{
                // Only the initial resume may register this device. A dropped
                // response can never replay registration or any user action.
                if automatic.is_some_and(Backoff::retrying) {account::recover_overview()}
                else {account::perform(action)}
            }).await;
            let _=this.update(cx,|app,cx|{
                let s=&mut app.settings;
                s.account_busy=false;
                if let Some(mut retry) = automatic {
                    if s.resume.epoch != account::epoch() {
                        s.resume.cancel();
                        s.account_note.clear();
                        cx.notify();
                        return;
                    }
                    if result.as_ref().is_err_and(account::transient) {
                        let seconds=retry.defer(std::time::SystemTime::now());
                        s.resume.pending=Some(retry);
                        s.account_note=format!("Account unavailable. Retrying in {seconds}s.");
                        cx.notify();
                        return;
                    }
                }
                let mut refresh_jobs=false;
                if signing_out {
                    for (root,engine,_,_) in app.backend.engines.loaded(){
                        if account::has_binding(&root){engine.set_session_ready(false);}
                    }
                    s.account=Default::default();s.pending_create=None;s.connections.lock().unwrap().clear();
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
                        if data.owner!=s.account.owner || creating {s.pending_create=None;}
                        let bound=app.backend.studio().and_then(|v|account::binding(&v.paths.root));
                        restore_account_project(&mut data,&s.account,bound);
                        if data.owner==s.account.owner && data.selected.is_some() && data.selected==s.account.selected {
                            data.jobs=std::mem::take(&mut s.account.jobs);
                            data.jobs.pending=None;data.jobs.confirm=None;data.jobs.offer=None;data.jobs.checked=false;
                        }
                        refresh_jobs=data.signed_in && data.selected.is_some();
                        s.account=data;
                        s.account_note.clear();
                        if signing_out||creating {s.account_name.update(cx,|t,cx|{t.text.clear();cx.notify()});}
                    },
                    Err(error) if !signing_out && error.is::<account::SignInRequired>() => {
                        s.require_sign_in();
                    }
                    Err(error) if silent => {
                        if let Some(status) = error.downcast_ref::<ureq::Error>()
                            .and_then(|e| match e {
                                ureq::Error::StatusCode(status) => Some(status),
                                _ => None,
                            })
                        {
                            s.account_note = format!("Couldn’t restore your MAGS session (HTTP {status}). Try signing in again.");
                        } else {
                            s.account_note.clear();
                        }
                    }
                    Err(_)=>s.account_note=if signing_out {"Couldn’t confirm sign-out. Remove this device from another session."}else if model_edit.is_some(){"Couldn’t save the model. Refresh to review recent changes and check the model ID."}else{"Couldn’t sync this account. Check your connection or sign in again."}.into(),
                }
                if refresh_jobs {
                    let attention=!app.settings.account.jobs.all;
                    app.job_request(account::recovery::Request::List{attention,cursor:None},cx);
                }
                cx.notify();
            });
        }).detach();
    }
    pub(super) fn cloud_panel(&self, cx: &mut Context<Self>) -> gpui::Div {
        let s=&self.settings;
        let mut panel = self.nav.sections.panel("MAGS account");
        if s.account.signed_in {
            let current=self.backend.studio();
            let bound=current.as_ref().and_then(|v|account::binding(&v.paths.root));
            panel=panel.child(div().text_sm().text_color(rgb(ACCENT)).child("Your projects"));
            if s.account.projects.is_empty(){panel=panel.child(div().text_sm().text_color(rgb(MUTED)).child("Create your first private project below."));}
            for (i,project) in s.account.projects.iter().enumerate(){
                let id=project.id.clone();let owner=s.account.owner.clone();
                let ready=project.status=="READY";
                let selected=s.account.selected.as_ref()==Some(&id);
                let linked=bound.as_ref()==Some(&(owner.clone(),id.clone()));
                let label=if ready{if selected{"Selected"}else{"Open"}}else{"Finish setup"};
                let (select,subject)=(id.clone(),owner.clone());
                let mut row=div().flex().items_center().flex_wrap().gap_2().p_2().rounded_md().bg(rgb(PANEL))
                    .child(div().flex_1().child(project.name.clone()).child(div().text_xs().text_color(rgb(MUTED)).child(format!("{} · {}",&id[..8],if linked{"Connected to this folder"}else if ready{"Private on GitHub"}else{"Needs setup"}))))
                    .child(button(("account-project",i as u64),label,if selected{OK}else{ACCENT}).on_click(cx.listener(move|this,_,_,cx|{
                        this.account_action(if ready{account::Action::Select(select.clone(),subject.clone())}else{account::Action::Retry(select.clone(),subject.clone())},cx)
                    })));
                if selected && ready{
                    let repo=project.repo.clone();
                    row=row.child(button(("project-repo",i as u64),"GitHub",ACCENT).on_click(cx.listener(move|_,_,_,cx|cx.open_url(&format!("https://github.com/{repo}")))));
                    if let Some(studio)=&current {
                        let root=studio.paths.root.clone();
                        if linked || bound.is_none(){
                            let caption=if linked{"Disconnect folder".to_string()}else{format!("Sync workflows from {}",root.file_name().unwrap_or_default().to_string_lossy())};
                            row=row.child(button(("account-bind",i as u64),caption,if linked{MUTED}else{ACCENT}).on_click(cx.listener(move |this,_,_,cx|{
                                if this.settings.account_busy || this.settings.account.owner!=owner || this.settings.account.selected.as_ref()!=Some(&id){return}
                                let Some(engine)=this.backend.studio().filter(|s|s.paths.root==root) else {return};
                                // Serialize the explicit binding change with the last authenticated
                                // inspection. A reply from an old probe must not re-enroll this folder.
                                let mut map=this.settings.connections.lock().unwrap();
                                let result=if linked {
                                    engine.unlink_dispatch_authorizer(&owner,&id)
                                } else {
                                    engine.set_session_ready(false);
                                    let saved=account::bind(&root,&owner,&id);
                                    if saved.is_err() && !account::has_binding(&root) && !engine.requires_dispatch_authorizer(){
                                        engine.use_local_session();
                                    }
                                    saved
                                };
                                if result.is_ok(){map.remove(&root);}
                                drop(map);
                                if result.is_ok(){
                                    this.backend.cancel_restore();
                                    this.settings.resume.cancel();
                                }
                                this.settings.account_note=if result.is_err(){"Could not change this folder connection. Refresh first."}else if linked{"Disconnected. Local files are unchanged."}else{"Connecting your workflow history…"}.into();
                                cx.notify()
                            })));
                        }
                    }
                }
                panel=panel.child(row);
                if selected{
                    if ready {panel=panel.child(self.pickup_panel(cx));}
                    panel=panel.child(self.job_panel(cx));
                }
            }
            panel=panel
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
                .child(div().text_sm().child(format!("Devices · {}",s.account.devices.join("  ·  "))))
                .child(div().text_sm().text_color(rgb(MUTED)).child(s.account.github.as_ref().map(|u|format!("New private repositories belong to @{u} on GitHub.")).unwrap_or_else(||"Sign in to your own GitHub in the account portal, then refresh.".into())))
                .when(s.account.github.is_some(),|panel|panel.child(div().flex().gap_2().child(div().flex_1().child(s.account_name.clone()))
                    .child(button("account-new","Create private project",ACCENT).on_click(cx.listener(|this,_,_,cx|{
                        let name=this.settings.account_name.read(cx).text.trim().to_owned();
                        if !name.is_empty(){
                            let owner=this.settings.account.owner.clone();
                            let id=this.settings.pending_create.as_ref().filter(|(a,n,_)|a==&owner && n==&name).map(|v|v.2.clone()).unwrap_or_else(||uuid::Uuid::new_v4().to_string());
                            this.settings.pending_create=Some((owner.clone(),name.clone(),id.clone()));
                            this.account_action(account::Action::Create(name,id,owner),cx)
                        }
                    })))))
                .child(div().flex().flex_wrap().gap_2()
                    .child(button("account-refresh","Refresh",ACCENT).on_click(cx.listener(|this,_,_,cx|this.account_action(account::Action::Resume,cx))))
                    .child(button("account-portal",if s.account.github.is_none(){"Sign in to GitHub"}else{"Manage account"},ACCENT).on_click(cx.listener(|_,_,_,cx|cx.open_url(&format!("{}/login",account::API)))))
                    .child(button("account-exit","Sign out",MUTED).on_click(cx.listener(|this,_,_,cx|this.account_action(account::Action::Logout,cx)))));
        } else {
            use account::Step::*;
            let title=match &s.step{SignIn=>"Sign in",SignUp=>"Create account",Verify(_)=>"Verify email",Forgot=>"Send reset code",Reset(_)=>"Reset password",Challenge{..}=>"Verify sign-in"};
            panel=panel.child(div().text_lg().child(title));
            if matches!(s.step,SignIn|SignUp|Forgot){panel=panel.child(s.email.clone());}
            if matches!(s.step,SignUp|Reset(_)){panel=panel.child(div().text_sm().text_color(rgb(MUTED)).child("Use 12 or more characters with upper and lowercase letters, a number and a symbol."));}
            if matches!(s.step,SignIn|SignUp|Reset(_)){panel=panel.child(s.password.clone());}
            if let Challenge{secret:Some(secret),..}=&s.step{
                panel=panel.child(div().text_sm().child(format!("Authenticator setup key · {secret}")));
            }
            if matches!(s.step,Verify(_)|Reset(_)|Challenge{..}){panel=panel.child(s.code.clone());}
            let mut controls=div().flex().flex_wrap().gap_2()
                .child(primary("native-login",if s.account_busy{"Please wait…"}else{title},ACCENT).on_click(cx.listener(|app,_,_,cx|app.submit_auth(false,cx))));
            if matches!(s.step,SignIn){
                controls=controls.child(button("new-account","Create account",ACCENT).on_click(cx.listener(|app,_,_,cx|app.change_form(SignUp,cx))))
                    .child(button("reset-password","Forgot password?",MUTED).on_click(cx.listener(|app,_,_,cx|app.change_form(Forgot,cx))))
                    .child(button("account-resume","Resume session",MUTED).on_click(cx.listener(|app,_,_,cx|app.account_action(account::Action::Resume,cx))));
            }else{
                controls=controls.child(button("back-login","Back to sign in",MUTED).on_click(cx.listener(|app,_,_,cx|app.change_form(SignIn,cx))));
                if matches!(s.step,Verify(_)){controls=controls.child(button("resend","Resend code",ACCENT).on_click(cx.listener(|app,_,_,cx|app.submit_auth(true,cx))));}
            }
            panel=panel.child(controls);
        }
        if !s.account_note.is_empty(){panel=panel.child(div().text_sm().text_color(rgb(MUTED)).child(s.account_note.clone()));}
        panel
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
        let source_mode = d.harness.source_scheduling;
        let source_options = vec![
            toggle("source-strict", "Strict", source_mode == SourceScheduling::Strict, |c| c.harness.source_scheduling = SourceScheduling::Strict),
            toggle("source-balanced", "Balanced", source_mode == SourceScheduling::Balanced, |c| c.harness.source_scheduling = SourceScheduling::Balanced),
            toggle("source-accelerated", "Accelerated", source_mode == SourceScheduling::Accelerated, |c| c.harness.source_scheduling = SourceScheduling::Accelerated),
        ];
        let source_help = match source_mode {
            SourceScheduling::Strict => "Wait for all producer checks before starting dependent work.",
            SourceScheduling::Balanced => "Start eligible coding tasks after the producer compiles, while its tests run.",
            SourceScheduling::Accelerated => "Start eligible coding tasks as soon as source files are checked and pinned. A failed check may require rework.",
        };
        let ap_toggles = vec![
            if self.backend.studio().is_some_and(|s|account::has_binding(&s.paths.root)) {
                button("s-ap-project", "Manage project Autopilot in Backlog", ACCENT).on_click(cx.listener(|this,_,_,cx| {this.tab=super::Tab::Backlog;cx.notify();}))
            } else {
                toggle("s-ap-on", "Autopilot enabled (works through the Backlog)", d.autopilot.enabled, |c| c.autopilot.enabled = !c.autopilot.enabled)
            },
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
            .child(sections.panel("Source dependencies")
                .child(div().flex().flex_wrap().gap_2().children(source_options))
                .child(div().text_sm().text_color(rgb(TEXT)).child(source_help))
                .child(div().text_xs().text_color(rgb(MUTED)).child("Applies to declared source inputs on this desktop. Delivery and merge still require all checks and approvals.")))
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
    fn job_history_reopens_only_for_an_authorized_ready_project(){
        let mut data=account::Overview{owner:"owner".into(),signed_in:true,..Default::default()};
        for (id,state) in [("bound","READY"),("chosen","READY"),("pending","PENDING")]{
            data.projects.push(account::Project{id:id.into(),name:id.into(),status:state.into(),repo:String::new()});
        }
        let mut old=account::Overview{owner:"other".into(),selected:Some("chosen".into()),..Default::default()};
        for (owner,id) in [("other","bound"),("owner","pending"),("owner","deleted")]{
            restore_account_project(&mut data,&old,Some((owner.into(),id.into())));
            assert!(data.selected.is_none());
        }
        let binding=Some(("owner".into(),"bound".into()));
        restore_account_project(&mut data,&old,binding.clone());
        assert_eq!(data.selected.as_deref(),Some("bound"));
        data.selected=None;old.owner="owner".into();
        restore_account_project(&mut data,&old,binding);
        assert_eq!(data.selected.as_deref(),Some("chosen"));
    }
    #[test]
    fn reconnect_retries_cold_start_after_sleep_without_duplicate_watches() {
        use std::time::{Duration, SystemTime};
        let mut resume = AccountResume {
            epoch: 5,
            pending: Some(Backoff::default()),
            selection: Some("last-project".into()),
        };
        let start = SystemTime::now();
        let mut attempt = resume.take(start, 5).unwrap();
        assert!(!attempt.retrying(), "only the first attempt may register a device");
        assert!(resume.take(start, 5).is_none());
        assert_eq!(attempt.defer(start), 5);
        resume.pending = Some(attempt);
        assert!(resume.take(start + Duration::from_secs(4), 5).is_none());
        let wake = start + Duration::from_secs(3600);
        assert!(resume.take(wake, 5).unwrap().retrying());
        assert!(resume.take(wake, 5).is_none());
        for seconds in [10, 20, 40, 60, 60] {
            assert_eq!(attempt.defer(wake), seconds);
        }
        assert!(attempt.due(start), "wall clock rollback cannot strand a retry");
        resume.pending = Some(attempt);
        assert!(resume.take(wake + Duration::from_secs(60), 6).is_none());
        assert!(resume.selection.is_none());
        assert!(resume.take(wake + Duration::from_secs(61), 5).is_none());
        resume.pending = Some(attempt);
        resume.cancel();
        assert!(resume.take(wake + Duration::from_secs(62), 5).is_none());
    }

    #[test]
    fn reconnect_loaded_session_backoff_respects_disconnect() {
        let now = std::time::SystemTime::now();
        let mut session = Connection::default();
        for _ in 0..12 { session.retry_later(now); }
        let due = Some(now + std::time::Duration::from_secs(60));
        assert_eq!(session.retry_at, due);
        session.disconnected = true;
        session.retry_later(now + std::time::Duration::from_secs(61));
        assert_eq!(session.retry_at, due);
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
    pub(super) fn shared_workflows(&self,_:&mut Context<Self>)->Option<gpui::Div>{None}
    pub(super) fn movie_cloud_sources(&self)->(bool,Vec<super::cloud_records::CloudFlow>){
        let Some(s)=self.backend.studio() else{return Default::default()};
        self.settings.connections.lock().ok().and_then(|m|m.get(&s.paths.root).map(|v|(v.connected,v.cloud_flows.clone()))).unwrap_or_default()
    }
}

impl Connection {
    fn delivery_label(&self, now: std::time::SystemTime) -> &'static str {
        if self.disconnected { return "Disconnected"; }
        if !self.connected {
            return if self.retry_at.is_some() { "Offline · retrying" } else { "Connecting…" };
        }
        if self.last_tick.is_none_or(|t| crate::worker::needs_recheck(t, now))
            || self.verification.is_none_or(|t| !now.duration_since(t).is_ok_and(|age| age < std::time::Duration::from_secs(90))) {
            return "Checking account…";
        }
        if self.adapter_unavailable { return "Status only · adapter unavailable"; }
        #[cfg(any(target_os="macos",target_os="linux",windows))]
        if !self.companion_open {
            return if self.companion_retry.is_some() { "Sync retrying…" } else { "Connecting…" };
        }
        self.health.label(now)
    }

    #[cfg(any(target_os="macos",target_os="linux",windows))]
    fn owns_adapter(&self, id: uuid::Uuid, epoch: u64, expected: &(String, String)) -> bool {
        self.connected && !self.disconnected && self.companion_open
            && self.adapter_id == Some(id) && self.owner_epoch == epoch
            && self.owner.as_ref() == Some(expected)
    }
}

#[derive(Default)]
pub(crate) struct SessionPool(Connections);
impl SessionPool {
    pub(crate) fn connected(&self,root:&std::path::Path)->bool {
        self.0.lock().is_ok_and(|map|map.get(root).is_some_and(|v|v.connected))
    }
    pub(crate) fn start(backend:&std::sync::Arc<crate::backend::Backend>){
        let weak=std::sync::Arc::downgrade(backend);
        backend.rt.spawn(async move {
            loop {
                {
                    let Some(b)=weak.upgrade() else {return};
                    let host=SessionHost{backend:b.clone(),connections:b.sessions.0.clone()};
                    let loaded=b.engines.loaded();
                    for (root,studio,_,_) in &loaded {
                        if !studio.draining() {host.tick(root);}
                    }
                    if let Ok(mut state)=host.connections.lock(){
                        state.retain(|root,_|loaded.iter().any(|(p,_,_,_)|p==root));
                    };
                }
                tokio::time::sleep(std::time::Duration::from_secs(1)).await;
            }
        });
    }
}

/// Both foreground and background owners use the same verified project.
pub(crate) struct SessionHost {
    backend:std::sync::Arc<crate::backend::Backend>,
    connections:Connections,
}
impl SessionHost {
    pub(crate) fn requires_sign_in(error: &anyhow::Error) -> bool {
        error.is::<account::SignInRequired>()
    }
    #[cfg(any(target_os="macos",target_os="linux",windows))]
    pub(crate) fn inventory(paths:&[std::path::PathBuf])->anyhow::Result<Vec<std::path::PathBuf>>{
        account::inventory(paths)
    }
    #[cfg(any(target_os="macos",target_os="linux",windows))]
    pub(crate) fn activity_grant(root: &std::path::Path, identity: &(String, String)) -> anyhow::Result<serde_json::Value> {
        account::companion_grant(root, identity)
    }
    pub(crate) fn identity(root:&std::path::Path)->Option<(String,String)>{account::binding(root)}
    #[cfg(any(target_os="macos", windows))]
    pub(crate) fn install_verifier_key(root:&std::path::Path,account:uuid::Uuid,project:uuid::Uuid,
                                       feed:uuid::Uuid,record:&[u8])->anyhow::Result<()> {
        account::install_verifier_key(root,account,project,feed,record)
    }
    pub(crate) fn bound(root:&std::path::Path)->bool{account::has_binding(root)}
    #[cfg(any(target_os="macos",target_os="linux",windows))]
    pub(crate) fn connect(root:&std::path::Path,expected:&str,project:&str)->anyhow::Result<()> {
        use anyhow::ensure;
        ensure!(root.is_absolute() && root.join(".gamedev-studio/studio.db").is_file());
        let data=account::perform(account::Action::Resume)?;
        ensure!(data.owner==expected && data.github.is_some(),"Different account. No folder was connected.");
        ensure!(data.projects.iter().any(|p|p.id==project && p.status=="READY"));
        let checked=account::perform(account::Action::Select(project.into(),data.owner))?;
        ensure!(checked.selected.as_deref()==Some(project));
        if !account::has_binding(root){account::bind(root,expected,project)?;}
        ensure!(account::binding(root)==Some((expected.into(),project.into())));
        account::verify(root)?;
        println!("Cognito, GitHub, jobs and project verified. The scheduler is unchanged.");
        Ok(())
    }
    pub(crate) fn preflight(root:&std::path::Path)->anyhow::Result<()>{
        if account::has_binding(root) || root.join(".mags-workspace.json").exists(){account::verify(root)?;}
        Ok(())
    }
    pub(crate) fn tick(&self,root:&std::path::Path){
        let Some(studio)=self.backend.engines.get(root).filter(|s|s.paths.root==root && !s.draining()) else{return};
        let mut map=self.connections.lock().unwrap();
        let Some(identity)=account::binding(root) else {
            let removed = map.remove(root);
            if account::has_binding(root) || removed.is_some() || studio.requires_dispatch_authorizer() {
                // A missing binding file is not permission to fall back to
                // offline execution. Explicit disconnect resets local policy.
                studio.set_session_ready(false);
                #[cfg(any(target_os="macos",target_os="linux",windows))]
                if let Some(mut old)=removed {old.admission.ended(&studio);}
            }
            return
        };
        let now=std::time::SystemTime::now();
        let epoch=account::epoch();
        let view=map.entry(root.to_owned()).or_default();
        let reset=view.owner.as_ref()!=Some(&identity) || view.owner_epoch!=epoch
            || view.last_tick.is_some_and(|stamp|crate::worker::needs_recheck(stamp,now));
        if reset {
            #[cfg(any(target_os="macos",target_os="linux",windows))]
            view.admission.ended(&studio);
            *view=Connection{owner:Some(identity.clone()),owner_epoch:epoch,..Default::default()};
            studio.set_session_ready(false);
        }
        view.last_tick=Some(now);
        #[cfg(any(target_os="macos",target_os="linux",windows))]
        view.admission.expire(&studio);
        if view.disconnected || studio_core::config::account_migration_held(root) {
            studio.set_session_ready(false);
            view.connected=false;
            #[cfg(any(target_os="macos",target_os="linux",windows))]
            view.admission.observed(&studio,None);
            return;
        }
        if view.verification.is_some_and(|t|!now.duration_since(t).is_ok_and(|d|d<std::time::Duration::from_secs(90))) {
            studio.set_session_ready(false);
            view.connected=false;
            #[cfg(any(target_os="macos",target_os="linux",windows))]
            view.admission.observed(&studio,None);
        }
        let start=!view.watch_open && !view.retry_at.is_some_and(|t|t>now);
        let probe=uuid::Uuid::new_v4();
        if start {view.watch_open=true;view.probe=Some(probe);}
        drop(map);
        #[cfg(any(target_os="macos",target_os="linux",windows))]
        self.companion(root);
        if !start {return}
        let path=root.to_owned();
        let state=self.connections.clone();
        let handle=self.backend.rt.handle().clone();
        #[cfg(any(target_os="macos",target_os="linux",windows))]
        let backend=self.backend.clone();
        self.backend.rt.spawn_blocking(move||{
            let current=||account::epoch()==epoch && account::binding(&path).as_ref()==Some(&identity)
                && !studio_core::config::account_migration_held(&path) && !studio.draining();
            let ok=account::sync(studio.clone(),handle, |inspection,proof| {
                let mut map=state.lock().unwrap();
                anyhow::ensure!(current(), "Project session changed");
                let Some(v)=map.get_mut(&path).filter(|v|v.probe==Some(probe)
                    && v.owner_epoch==epoch && v.owner.as_ref()==Some(&identity) && !v.disconnected)
                    else {anyhow::bail!("Account inspection superseded")};
                let ready=account::task_authority(inspection,studio.requires_dispatch_authorizer(),
                    studio.requires_durable_dispatch_authorizer(),|durable| if durable {
                        studio.enroll_durable_dispatch_authorizer(&identity.0,&identity.1)
                    } else {
                        studio.enroll_dispatch_authorizer(&identity.0,&identity.1)
                    })?;
                #[cfg(any(target_os="macos",target_os="linux",windows))]
                v.admission.observed(&studio,proof.filter(|p|ready || p.durable));
                Ok(())
            }).is_ok() && current();
            #[cfg(any(target_os="macos",target_os="linux",windows))]
            let (mut flush,mut warn_hold)=(false,false);
            if let Some(v)=state.lock().unwrap().get_mut(&path).filter(|v|v.probe==Some(probe)
                && v.owner_epoch==epoch && v.owner.as_ref()==Some(&identity)){
                v.watch_open=false;
                v.connected=ok && !v.disconnected;
                let now=std::time::SystemTime::now();
                #[cfg(any(target_os="macos",target_os="linux",windows))]
                if !v.connected {v.admission.observed(&studio,None);}
                studio.set_session_ready(v.connected);
                if v.connected {
                    v.verification=Some(now);v.failures=0;
                    v.retry_at=Some(now+std::time::Duration::from_secs(12));
                    #[cfg(any(target_os="macos",target_os="linux",windows))]
                    {
                        if let Some(adapter)=v.adapter_id.filter(|&id|v.owns_adapter(id,epoch,&identity)) {
                            flush=v.admission.refresh_drain(&studio,&state,adapter,&identity,epoch);
                        }
                        let blocked=v.admission.needs_drain_recovery();
                        warn_hold=blocked && !v.warned_hold;
                        v.warned_hold=blocked;
                    }
                }else {v.retry_later(now);}
            }
            #[cfg(any(target_os="macos",target_os="linux",windows))]
            if flush {studio.flush_dispatch_settlements();}
            #[cfg(any(target_os="macos",target_os="linux",windows))]
            if warn_hold {
                backend.log(Level::Warn,"sync","This desktop lost its verified session during handoff. If task results are waiting here, ask the operator to abort the handoff and reconnect the original desktop. Verify the results before retrying.");
            }
        });
    }
}

#[cfg(any(target_os="macos",target_os="linux",windows))]
impl SessionHost {
    fn companion(&self,root:&std::path::Path) {
        use anyhow::Context;
        let Some(studio)=self.backend.engines.get(root).filter(|s|s.paths.root==root && !s.draining()) else{return};
        let Some(expected)=account::binding(root) else{return};
        let Ok(exe)=std::env::current_exe() else{return};
        let Ok((node,adapter))=crate::worker::companion_paths(&exe) else{
            if let Some(view)=self.connections.lock().unwrap().get_mut(root) {view.adapter_unavailable=true;}
            return
        };
        let Some(config)=studio_core::config::studio_config_dir() else{return};
        let epoch=account::epoch();
        let adapter_id=uuid::Uuid::new_v4();
        let state=self.connections.clone();
        let root=root.to_owned();
        {
            let mut map=state.lock().unwrap();
            let Some(view)=map.get_mut(&root) else{return};
            if !view.connected || view.disconnected || view.owner_epoch!=epoch || view.owner.as_ref()!=Some(&expected)
                || view.companion_open || view.companion_retry.is_some_and(|t|t>std::time::Instant::now()) {return}
            view.health=SyncHealth::default();
            view.companion_retry=None;
            view.companion_open=true;
            view.adapter_id=Some(adapter_id);
        }
        let b=self.backend.clone();
        self.backend.spawn("account companion",async move{
            use std::process::Stdio;
            use tokio::io::{AsyncBufReadExt,AsyncWriteExt,BufReader};
            let result:anyhow::Result<()>=async {
                let (runtime,script)=(node.clone(),adapter.clone());
                let verified=tokio::task::spawn_blocking(move||crate::worker::verify_companion(&runtime,&script)).await?;
                {
                    let mut map=state.lock().unwrap();
                    let Some(view)=map.get_mut(&root).filter(|v|v.owns_adapter(adapter_id,epoch,&expected)) else{return Ok(())};
                    view.adapter_unavailable=verified.is_err();
                }
                verified?;
                let mut child=studio_proc::tokio_command(&node)
                    .arg(&adapter).arg(crate::worker::companion_project(&root)?).current_dir(adapter.parent().unwrap())
                    .env_clear().envs(crate::worker::companion_env()?)
                    .env("MAGS_CONFIG_DIR",config)
                    .env("MAGS_ELEVEN_V4","1").env("MAGS_COMPOSER_V2","1")
                    .env("MAGS_DEVLOG_V1","1").env("MAGS_PAUSE_V1","1").env("MAGS_MESSAGE_V1","1").env("MAGS_STEP_CONTRACT_V1","1").env("MAGS_HANDOFF_V1","1")
                    .env("MAGS_DESKTOP_REVIEW_V2","1").env("MAGS_DESKTOP_RUN_V1","1").env("MAGS_DESKTOP_RETRY_V1","1")
                    // Advertise support so late enrollment needs no process
                    // restart. Only the service inspection can opt in.
                    .env("MAGS_TASK_ADMIT_V1","1").env("MAGS_PHONE_INTAKE_V1","1").env("MAGS_PHONE_QUEUE_HINT_V1","1")
                    .stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null()).kill_on_drop(true).spawn()?;
                let mut watching=false;
                let mut review_pipe=child.stdin.take();
                let mut report_job:Option<tokio::task::JoinHandle<serde_json::Value>>=None;
                let mut next_report=std::time::Instant::now();
                let mut reviews=merge_wire::Reviews::default();
                let mut next_receipts=std::time::Instant::now();
                let mut receipt_requests=Vec::new();
                let mut sync_failures=crate::backend::preferences::Values::new();
                let mut verifier=studio_core::engine::HostedSession::new(root.clone());
                let mut lines=BufReader::new(child.stdout.take().unwrap()).lines();
                loop {
                    let line=tokio::time::timeout(std::time::Duration::from_secs(3),lines.next_line()).await;
                    anyhow::ensure!(account::epoch()==epoch && account::binding(&root).as_ref()==Some(&expected)
                        && !studio_core::config::account_migration_held(&root)
                        && b.engines.get(&root).is_some_and(|v|std::sync::Arc::ptr_eq(&v,&studio)&&!v.draining())
                        && state.lock().unwrap().get(&root).is_some_and(|v|v.owns_adapter(adapter_id,epoch,&expected)));
                    verifier.configure(&studio.config().unity);
                    let Ok(line)=line else{continue};
                    let Some(line)=line? else{break};
                    if line.starts_with("MAGS_TASK_OWNER") {
                        let mut map=state.lock().unwrap();
                        let Some(view)=map.get_mut(&root).filter(|v|v.owns_adapter(adapter_id,epoch,&expected))
                            else {return Ok(())};
                        anyhow::ensure!(view.admission.pulse(&studio,&state,adapter_id,&expected,epoch,&line),
                            "Desktop writer changed");
                        // Never call back into the scheduler while holding the
                        // adapter map. A receipt uses the same live checks.
                        let flush=view.admission.confirmed_durable();
                        let phone = if line.starts_with("MAGS_TASK_OWNER {") {view.admission.phone_poll()} else {None};
                        drop(map);
                        if flush {studio.flush_dispatch_settlements();}
                        if let Some((poll,probe_delivery)) = phone { b.spawn("phone workflow", poll(probe_delivery)); }
                        continue;
                    }
                    if let Some(nonce)=line.strip_prefix("MAGS_ACCOUNT_TOKEN "){
                        anyhow::ensure!(nonce.len()==36&&nonce.bytes().all(|v|v.is_ascii_hexdigit()||v==b'-'));
                        let key=expected.clone();
                        let folder=root.clone();
                        let mut grant=tokio::task::spawn_blocking(move||account::companion_grant(&folder,&key)).await??;
                        anyhow::ensure!(account::epoch()==epoch && studio.session_ready() && !studio.draining()
                            && state.lock().unwrap().get(&root).is_some_and(|v|v.owns_adapter(adapter_id,epoch,&expected)));
                        let repository=grant.as_object_mut().and_then(|row|row.remove("repository"))
                            .context("Missing authorized project repository")?;
                        verifier.authorize_repository(repository.as_str().context("Invalid authorized project repository")?)?;
                        #[cfg(any(target_os = "macos", windows))]
                        verifier.authorize_signer(expected.0.parse()?,expected.1.parse()?,account::read_verifier_key);
                        grant["request"]=serde_json::Value::String(nonce.into());
                        let mut bytes=serde_json::to_vec(&grant)?;
                        bytes.push(b'\n');
                        review_pipe.as_mut().ok_or_else(||anyhow::anyhow!("adapter closed"))?.write_all(&bytes).await?;
                        continue;
                    }
                    if line == "MAGS_CONNECTED" {
                        // The account probe alone controls execution and its retry budget.
                        if !state.lock().unwrap().get(&root).is_some_and(|v|v.owns_adapter(adapter_id,epoch,&expected)) {return Ok(())}
                        watching = true;
                        if let Err(error) = studio.db.meta_set("mags-sync-paused","no") {
                            b.log(Level::Warn,"sync",format!("Could not save the reconnect preference: {error}"));
                        }
                    }
                    if let Some(raw)=line.strip_prefix("MAGS_CLOUD_PREFS ") {
                        if watching && raw.len()<4096 {
                            if let Ok(doc)=serde_json::from_str::<serde_json::Value>(raw) {
                                let mut map=state.lock().unwrap();
                                let Some(view)=map.get_mut(&root).filter(|v|v.owns_adapter(adapter_id,epoch,&expected)) else{return Ok(())};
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
                        if watching && raw.len()<=8192 && b.engines.get(&root).is_some_and(|s|s.paths.root==root && std::sync::Arc::ptr_eq(&s,&studio)) {
                            sync_failures=b.receive_settings(raw);
                        }
                        continue;
                    }
                    if let Some(raw)=line.strip_prefix("MAGS_VERIFICATION_STORAGE ") {
                        if watching && raw.len()<=512 {
                            if let Ok(value)=serde_json::from_str::<serde_json::Value>(raw) {
                                if let (Some(job), Some(bytes))=(value["job"].as_str(),value["additionalBytes"].as_u64()) {
                                    if !job.is_empty() && job.len()<=96 && bytes>0
                                        && job.bytes().all(|c|c.is_ascii_alphanumeric()||b"_.-".contains(&c)) {
                                        let mib=bytes.div_ceil(1024*1024);
                                        b.log(Level::Warn,"verification",format!(
                                            "Verification for {job} is waiting for storage. Free at least {mib} MiB on this Mac to continue."
                                        ));
                                    }
                                }
                            }
                        }
                        continue;
                    }
                    if let Some(raw) = line.strip_prefix("MAGS_HOSTED_RECEIPT ") {
                        if watching && raw.len() <= 8192 {
                            let owner = studio.clone();
                            let wire = raw.to_owned();
                            let live = state.clone();
                            let path = root.clone();
                            let identity = expected.clone();
                            if matches!(tokio::task::spawn_blocking(move || owner.record_hosted_verification_if(&wire, || {
                                account::epoch()==epoch && account::binding(&path).as_ref()==Some(&identity)
                                    && owner.session_ready() && !owner.draining()
                                    && !studio_core::config::account_migration_held(&path)
                                    && live.lock().is_ok_and(|map| map.get(&path)
                                        .is_some_and(|v| v.owns_adapter(adapter_id,epoch,&identity)))
                            })).await, Ok(Ok(true))) {
                                next_receipts = std::time::Instant::now();
                                b.log(Level::Info, "verification", "Recorded verified Unity evidence for the current workflow.");
                            }
                        }
                        continue;
                    }
                    if line.starts_with("MAGS_VERIFICATION_") {
                        if watching && verifier.handle_message(&line).await.is_err() {
                            b.log(Level::Warn,"verification","Hosted verification command could not be applied.");
                        }
                        continue;
                    }
                    if let Some(nonce) = line.strip_prefix("MAGS_DESKTOP_REVIEW ") {
                        // Transient, adapter-initiated exchange. Tool arguments must
                        // never become a project file, database entry, or log line.
                        if nonce.len() == 36 && nonce.bytes().all(|c| c.is_ascii_hexdigit() || c == b'-') {
                            if let Some(pipe) = review_pipe.as_mut() {
                                let mut response = serde_json::json!({"nonce":nonce, "tool":null});
                                if let Some(active) = b.engines.get(&root).filter(|s| s.paths.root == root && std::sync::Arc::ptr_eq(s, &studio)) {
                                    if watching {
                                        #[cfg(any(target_os = "macos", windows))]
                                        if let Some(ready)=verifier.status().await {response["verification"]=ready;}
                                        if std::time::Instant::now() >= next_receipts {
                                            let owner = active.clone();
                                            receipt_requests = match tokio::task::spawn_blocking(move || owner.hosted_verification_requests()).await {
                                                Ok(Ok(requests)) => requests,
                                                _ => Vec::new(),
                                            };
                                            next_receipts = std::time::Instant::now() + std::time::Duration::from_secs(15);
                                        }
                                        response["verificationReceipts"] = serde_json::json!(receipt_requests);
                                    }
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
                                    reviews.collect(&active, &mut response).await;
                                    if let Some(pending) = active.pending_tool() {
                                        response["tool"] = match pending.companion_view() {
                                            Some((id, body)) => serde_json::json!({"id":id, "body":body}),
                                            None => serde_json::json!({"local":true}),
                                        };
                                    }
                                }
                                // A sign-out, handoff or wake can supersede this adapter during collection.
                                anyhow::ensure!(account::epoch()==epoch && account::binding(&root).as_ref()==Some(&expected)
                                    && !studio_core::config::account_migration_held(&root)
                                    && b.engines.get(&root).is_some_and(|s| std::sync::Arc::ptr_eq(&s,&studio) && !s.draining())
                                    && state.lock().unwrap().get(&root).is_some_and(|v|v.owns_adapter(adapter_id,epoch,&expected)));
                                let bytes = merge_wire::encode(&response)?;
                                if !matches!(tokio::time::timeout(std::time::Duration::from_secs(2), pipe.write_all(&bytes)).await, Ok(Ok(()))) {
                                    review_pipe = None;
                                }
                            }
                        }
                        continue;
                    }
                    if let Some(raw)=line.strip_prefix("MAGS_CLOUD_FILM "){
                        if watching && raw.len()<=1024 {
                            if let (Some(active),Ok(v))=(b.engines.get(&root).filter(|s|s.paths.root==root && std::sync::Arc::ptr_eq(s,&studio)),serde_json::from_str::<serde_json::Value>(raw)){
                                let _=crate::backend::film::cloud_receipt(&active,&v);
                            }
                        }
                        continue;
                    }
                    if let Some(raw) = line.strip_prefix("MAGS_DEVLOG ") {
                        if watching && raw.len()<=32768 {
                            if let (Some(active),Ok(v))=(b.engines.get(&root).filter(|s|s.paths.root==root && std::sync::Arc::ptr_eq(s,&studio)),serde_json::from_str::<serde_json::Value>(raw)) {
                                let field=|k:&str|v[k].as_str().unwrap_or("").to_owned();
                                b.film(active,field("idea"),field("id"),field("mode"),field("previous"),v["options"].clone(),false);
                            }
                        }
                        continue;
                    }
                    if let Some(raw) = line.strip_prefix("MAGS_DESKTOP_RUN ") {
                        anyhow::ensure!(watching);
                        if raw.len() <= 52000 {
                            if let Ok(v) = serde_json::from_str::<serde_json::Value>(raw) {
                                let field = |k: &str| v[k].as_str().unwrap_or_default().to_owned();
                                let id = field("id");
                                let valid = id.len()==36 && id.bytes().all(|c| c.is_ascii_hexdigit() || c==b'-');
                                if let Some(active) = b.engines.get(&root).filter(|s| valid && s.paths.root == root && std::sync::Arc::ptr_eq(s,&studio)) {
                                    b.spawn("phone workflow",active.companion_request(id,field("op"),field("prompt"),field("idea"),field("revision")));
                                }
                            }
                        }
                        continue;
                    }
                    if let Some(raw) = line.strip_prefix("MAGS_DESKTOP_RETRY ") {
                        anyhow::ensure!(watching);
                        let fields: Vec<_> = raw.split(' ').collect();
                        if let [id, idea, rev] = fields.as_slice() {
                            let valid = id.len()==36 && id.bytes().all(|c| c.is_ascii_hexdigit() || c==b'-')
                                && !idea.is_empty() && idea.len()<=128 && idea.bytes().all(|c| c.is_ascii_alphanumeric() || c==b'-' || c==b'_')
                                && rev.len()==64 && rev.bytes().all(|c| c.is_ascii_hexdigit());
                            if let Some(studio)=b.engines.get(&root).filter(|s| valid && s.paths.root==root) {
                                b.spawn("retry",studio.retry_failed_request((*idea).to_owned(),Some(((*id).to_owned(),(*rev).to_owned()))));
                            }
                        }
                        continue;
                    }
                    if let Some(raw)=line.strip_prefix("MAGS_TOOLS ") {
                        let tools:Vec<&str>=raw.split(',').filter(|t| !t.is_empty()).collect();
                        if tools.len()<=512 && tools.iter().all(|t| t.split_once('/').is_some_and(|(r,n)|valid_workspace(r)&&valid_workspace(n))) {
                            let mut map=state.lock().unwrap();
                            let Some(view)=map.get_mut(&root).filter(|v|v.owns_adapter(adapter_id,epoch,&expected)) else{return Ok(())};
                            view.tools=tools.into_iter().map(str::to_owned).collect();
                        }
                        continue;
                    }
                    if let Some((level, text)) = session_message(&line) {

                        let reports = if line.starts_with("MAGS_HEAD ") {
                            let path=root.clone();
                            Some(tokio::task::spawn_blocking(move || super::cloud_records::read(&path)).await?)
                        } else {None};
                        let mut map = state.lock().unwrap();
                        // A background read may have outlived this account or adapter.
                        let Some(view)=map.get_mut(&root).filter(|v|v.owns_adapter(adapter_id,epoch,&expected)) else{return Ok(())};
                        if !view.health.refresh(&line, std::time::SystemTime::now()) {continue}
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

                // EOF ends writer confirmation immediately, even if a helper
                // is still waiting for input or a network callback to finish.
                if let Some(v)=state.lock().unwrap().get_mut(&root).filter(|v|v.adapter_id==Some(adapter_id)) {
                    v.admission.ended(&studio);
                }
                drop(verifier);
                drop(review_pipe);
                anyhow::ensure!(tokio::time::timeout(std::time::Duration::from_secs(3),child.wait()).await??.success());
                Ok(())
            }.await;
            if let Some(v)=state.lock().unwrap().get_mut(&root).filter(|v|v.owner_epoch==epoch && v.owner.as_ref()==Some(&expected) && v.adapter_id==Some(adapter_id)) {
                v.admission.ended(&studio);
                v.companion_open=false;
                v.adapter_id=None;
                v.health=SyncHealth::default();
                v.companion_retry=Some(std::time::Instant::now()+std::time::Duration::from_secs(12));
            }
            if result.is_err(){b.log(Level::Warn,"sync","Companion sync interrupted. Waiting for a verified project session.");}
            Ok(())
        });
    }
}
