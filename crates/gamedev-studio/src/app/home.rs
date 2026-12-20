//! Home dashboard (the default tab): project status, "Needs you", suggested next steps and
//! recent activity. [`next_actions`] is pure and unit-tested; [`StudioApp::home_inputs`]
//! gathers its inputs from state the app already has (plus a cached release checklist).

use super::nav::Tab;
use super::StudioApp;
use crate::widgets::{button, chip, dot, section, theme::*};
use gpui::{div, prelude::*, rgb, Context, SharedString};
use studio_core::blueprint::GateState;
use studio_core::events::LaneState;
use studio_core::health::Probe;
use studio_core::Role;

/// A service's state as Home shows it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Svc {
    Online,
    Offline,
    Missing,
    #[default]
    Unknown,
}

impl From<Probe> for Svc {
    fn from(p: Probe) -> Self {
        match p {
            Probe::Online => Svc::Online,
            Probe::Offline => Svc::Offline,
            Probe::Missing => Svc::Missing,
            Probe::Unknown => Svc::Unknown,
        }
    }
}

/// Everything [`next_actions`] looks at.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct HomeInputs {
    pub project: Option<String>,
    pub signed_in: bool,
    pub unity: Svc,
    pub codex: Svc,
    pub blender: Svc,
    pub bundle_committed: bool,
    pub setup_todo: usize,
    pub running_agents: usize,
    pub stalled: Vec<Role>,
    pub paused: Option<String>,
    /// (idea id, title) waiting at the Tier-1 gate.
    pub gates_waiting: Vec<(String, String)>,
    pub review_pending: usize,
    pub review_passing: usize,
    pub scene_conflicts: usize,
    /// (idea id, title) ready to merge into your project.
    pub merge_ready: Vec<(String, String)>,
    /// Failing release checks (None = checklist not loaded / no project).
    pub release_failing: Option<usize>,
    pub uncommitted: usize,
    pub backlog_queued: usize,
    pub autopilot_on: bool,
}

/// Where a Home action jumps to.
#[derive(Clone, Debug, PartialEq)]
pub enum Jump {
    Tab(Tab),
    Idea(String),
    OpenUnity,
    RunDoctor,
    CommitBundle,
    SignIn,
    SceneConflicts,
    SavePoint,
}

#[derive(Clone, Debug, PartialEq)]
pub struct NextAction {
    /// 0 = do this first.
    pub priority: u8,
    /// It waits on *you* (an approval or decision), vs. a suggestion.
    pub needs_you: bool,
    pub label: String,
    pub detail: String,
    pub jump: Jump,
}

fn plural(n: usize, one: &str, many: &str) -> String {
    if n == 1 {
        format!("1 {one}")
    } else {
        format!("{n} {many}")
    }
}

/// Suggested next steps from the studio's state, most urgent first.
pub fn next_actions(i: &HomeInputs) -> Vec<NextAction> {
    let mut v = vec![];
    let mut add = |priority: u8, needs_you: bool, label: String, detail: &str, jump: Jump| v.push(NextAction { priority, needs_you, label, detail: detail.to_owned(), jump });
    if !i.signed_in || i.codex == Svc::Missing {
        add(0, false, "Sign in to Codex".into(), "The agents run on Codex — sign in with your ChatGPT account.", Jump::SignIn);
    }
    let Some(_) = &i.project else {
        add(0, false, "Open or create a Unity project".into(), "Setup → New Game Project, or open an existing project folder.", Jump::Tab(Tab::Setup));
        v.sort_by_key(|a| a.priority);
        return v;
    };
    if i.scene_conflicts > 0 {
        add(0, true, format!("Resolve {}", plural(i.scene_conflicts, "scene/prefab conflict", "scene/prefab conflicts")), "A merge is parked until you pick yours / theirs.", Jump::SceneConflicts);
    }
    if let Some((id, title)) = i.gates_waiting.first() {
        let more = if i.gates_waiting.len() > 1 { format!(" (+{} more)", i.gates_waiting.len() - 1) } else { String::new() };
        add(0, true, format!("Approve the blueprint for “{title}”{more}"), "Review the plan and risks. Approval starts the work.", Jump::Idea(id.clone()));
    }
    if i.review_pending > 0 {
        let detail = if i.review_passing > 0 { format!("{} passed the automated checks.", i.review_passing) } else { "Accept, reject or send back.".into() };
        v.push(NextAction { priority: 1, needs_you: true, label: format!("{} waiting for review", plural(i.review_pending, "asset", "assets")), detail, jump: Jump::Tab(Tab::Review) });
    }
    for (id, title) in i.merge_ready.iter().take(2) {
        v.push(NextAction { priority: 1, needs_you: true, label: format!("“{title}” is ready to merge"), detail: "Review changes, then merge into your project.".into(), jump: Jump::Idea(id.clone()) });
    }
    let mut add = |priority: u8, needs_you: bool, label: String, detail: &str, jump: Jump| v.push(NextAction { priority, needs_you, label, detail: detail.to_owned(), jump });
    if let Some(r) = i.stalled.first() {
        add(1, false, format!("{} looks stalled", r.display_name()), "Open its transcript to see what it is waiting for.", Jump::Tab(Tab::Lane(*r)));
    }
    if let Some(reason) = &i.paused {
        add(1, false, "Agents are paused".into(), reason, Jump::Tab(Tab::Usage));
    }
    if i.setup_todo > 0 {
        add(1, false, format!("Finish setup ({} to do)", i.setup_todo), "Required tools or sign-ins are missing.", Jump::Tab(Tab::Setup));
    }
    if !i.bundle_committed {
        add(1, false, "Commit the studio bundle".into(), "Agents work from your last commit and need .gamedev-agent/ in it.", Jump::CommitBundle);
    }
    match i.unity {
        Svc::Offline => add(2, false, "Open the project in Unity".into(), "Agents use the open Editor for scenes, tests and screenshots.", Jump::OpenUnity),
        Svc::Missing => add(2, false, "Install the Unity bridge".into(), "Setup installs com.studio.agentbridge into the project.", Jump::Tab(Tab::Setup)),
        _ => {}
    }
    if let Some(n) = i.release_failing.filter(|n| *n > 0) {
        add(2, false, format!("{n} release checks need attention"), "See what blocks a release.", Jump::Tab(Tab::Release));
    }
    if i.uncommitted > 0 {
        add(3, false, format!("Save point ({} uncommitted)", i.uncommitted), "Agents can't see changes you haven't committed.", Jump::SavePoint);
    }
    if i.blender == Svc::Missing {
        add(4, false, "Set up Blender (optional)".into(), "3D and animation agents use headless Blender.", Jump::RunDoctor);
    }
    let busy = i.running_agents > 0 || !i.gates_waiting.is_empty() || i.review_pending > 0 || i.backlog_queued > 0;
    if !busy {
        add(4, false, "Describe your next feature".into(), "Type it in the prompt box — the Orchestrator drafts a blueprint.", Jump::Tab(Tab::Home));
    } else if i.backlog_queued > 0 && !i.autopilot_on && i.running_agents == 0 {
        add(3, false, format!("{} queued — start autopilot?", plural(i.backlog_queued, "backlog item", "backlog items")), "Autopilot works through the backlog for you.", Jump::Tab(Tab::Backlog));
    }
    v.sort_by_key(|a| a.priority);
    v
}

#[derive(Default)]
pub struct HomeUi {
    /// (loaded at ms, failing checks) from the release checklist.
    release: Option<(i64, usize)>,
}

impl StudioApp {
    pub(super) fn home_inputs(&mut self) -> HomeInputs {
        let studio = self.backend.studio();
        let now = studio_core::db::now_ms();
        if studio.is_some() && self.home.release.is_none_or(|(t, _)| now - t > 60_000) {
            let failing = studio.as_ref().map(|s| s.release_checklist().count(studio_core::release::CheckStatus::Fail)).unwrap_or(0);
            self.home.release = Some((now, failing));
        }
        self.refresh_scene_sessions(false);
        let probe = |n: &str| self.model.health.get(n).map(|p| Svc::from(p.state)).unwrap_or_default();
        let ideas = &self.model.ideas;
        HomeInputs {
            project: studio.as_ref().map(|s| s.paths.root.display().to_string()),
            signed_in: self.wizard_ctx().signed_in,
            unity: probe("unity"),
            codex: probe("codex"),
            blender: probe("blender"),
            bundle_committed: self.bundle_committed,
            setup_todo: self.setup_steps.iter().filter(|s| s.required && !matches!(s.status, toolchain_manager::ToolStatus::Ready)).count(),
            running_agents: self.model.lanes.values().filter(|l| !matches!(l.state, LaneState::Idle | LaneState::Done | LaneState::Failed)).count(),
            stalled: self.model.lanes.values().filter(|l| l.state == LaneState::Stalled).map(|l| l.role).collect(),
            paused: self.model.paused_until_ms.map(|_| if self.model.pause_reason.is_empty() { "Rate limit or budget pause.".to_owned() } else { self.model.pause_reason.clone() }),
            gates_waiting: ideas.iter().filter(|(_, v)| v.gate == Some(GateState::AwaitingApproval) && !v.discarded).map(|(k, v)| (k.clone(), v.title.clone())).collect(),
            review_pending: self.review.iter().filter(|r| r.status == studio_core::db::ReviewStatus::Pending).count(),
            review_passing: self.review.iter().filter(|r| r.status == studio_core::db::ReviewStatus::Pending && r.auto_pass).count(),
            scene_conflicts: self.scene_merge.sessions.len(),
            merge_ready: ideas.iter().filter(|(_, v)| v.merge.as_ref().is_some_and(|m| m.1) && v.merged_commit.is_none() && v.merge_revert.is_none() && !v.discarded).map(|(k, v)| (k.clone(), v.title.clone())).collect(),
            release_failing: self.home.release.map(|r| r.1),
            uncommitted: self.uncommitted,
            backlog_queued: self.backlog.iter().filter(|i| i.status == studio_core::db::BacklogStatus::Queued).count(),
            autopilot_on: self.backend.config().autopilot.enabled,
        }
    }

    fn home_jump(&mut self, j: Jump, cx: &mut Context<Self>) {
        match j {
            Jump::Tab(t) => self.go_tab(t),
            Jump::Idea(id) => {
                self.model.selected_idea = Some(id);
                self.go_tab(Tab::Blueprint);
            }
            Jump::OpenUnity => self.run_cmd(super::palette::Cmd::OpenUnity, cx),
            Jump::RunDoctor => self.run_cmd(super::palette::Cmd::RunDoctor, cx),
            Jump::CommitBundle => self.run_cmd(super::palette::Cmd::CommitBundle, cx),
            Jump::SceneConflicts => self.run_cmd(super::palette::Cmd::SceneConflicts, cx),
            Jump::SavePoint => self.run_cmd(super::palette::Cmd::SavePoint, cx),
            Jump::SignIn => {
                self.backend.codex_sign_in();
            }
        }
    }

    pub(super) fn home_tab(&mut self, cx: &mut Context<Self>) -> impl IntoElement {
        let inputs = self.home_inputs();
        let actions = next_actions(&inputs);
        let (needs, next): (Vec<_>, Vec<_>) = actions.into_iter()
            .filter(|a| !matches!(a.jump, Jump::Tab(Tab::Home)) && !(inputs.project.is_none() && matches!(a.jump, Jump::Tab(Tab::Setup))))
            .partition(|a| a.needs_you);
        let svc_chip = |name: &str, s: Svc| {
            let (c, t) = match s {
                Svc::Online => (OK, "online"),
                Svc::Offline => (WARN, "offline"),
                Svc::Missing => (ERR, "missing"),
                Svc::Unknown => (MUTED, "…"),
            };
            div().flex().items_center().gap_1().child(dot(c)).child(div().text_xs().text_color(rgb(TEXT)).child(format!("{name} {t}")))
        };
        let action_row = |i: usize, a: NextAction, cx: &mut Context<Self>| {
            let jump = a.jump.clone();
            let color = if a.needs_you { WARN } else if a.priority == 0 { ACCENT } else { MUTED };
            div()
                .id(SharedString::from(format!("home-act-{}-{i}", a.needs_you)))
                .flex()
                .items_center()
                .gap_2()
                .p_2()
                .rounded_md()
                .bg(rgb(PANEL))
                .border_l_4()
                .border_color(rgb(color))
                .cursor_pointer()
                .hover(|d| d.bg(rgb(PANEL2)))
                .child(div().flex_1().min_w_0().flex().flex_col().child(div().text_sm().text_color(rgb(TEXT)).child(a.label)).child(div().text_xs().text_color(rgb(MUTED)).child(a.detail)))
                .child(div().text_xs().text_color(rgb(ACCENT)).child("→"))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.home_jump(jump.clone(), cx);
                    cx.notify();
                }))
                .into_any_element()
        };
        let mut needs_rows = vec![];
        for (i, a) in needs.into_iter().enumerate() {
            needs_rows.push(action_row(i, a, cx));
        }
        let mut next_rows = vec![];
        for (i, a) in next.into_iter().take(6).enumerate() {
            next_rows.push(action_row(i, a, cx));
        }
        let project = inputs.project.is_some();
        div().flex().flex_col().gap_3()
            .child(self.composer(cx))
            .when(project, |d| d.child(div().flex().flex_wrap().items_center().gap_3()
                .child(svc_chip("Codex", if inputs.signed_in && inputs.codex == Svc::Unknown { Svc::Online } else { inputs.codex }))
                .child(svc_chip("Unity", inputs.unity)).child(svc_chip("Blender", inputs.blender))
                .child(chip(plural(inputs.running_agents, "active agent", "active agents"), MUTED))
                .when_some(inputs.paused.clone(), |d, p| d.child(div().text_xs().text_color(rgb(WARN)).child(p)))
                .child(div().flex_1())
                .child(button("view-activity", "Activity  ›", MUTED).on_click(cx.listener(|this, _, _, cx| {
                    this.go_tab(Tab::Activity);
                    cx.notify();
                })))))
            .when(self.model.latest_ideation_reply.is_some() || !self.pitches.is_empty(), |d| d.child(button("see-pitches", "View ideation replies and pitches", ACCENT).on_click(cx.listener(|this, _, _, cx| { this.go_tab(Tab::Pitches); cx.notify(); }))))
            .when(!needs_rows.is_empty(), |d| d.child(section("NEEDS YOUR REVIEW")).children(needs_rows))
            .when(project, |d| d.child(self.workflows(true, cx)))
            .when(!next_rows.is_empty(), |d| d.child(section("NEXT STEPS")).children(next_rows))
            .when(project, |d| d.child(section("PROJECT ACTIONS")).child(self.project_actions(cx)))
            .child(div().flex().gap_2().child(button("home-tour", "Studio tour", MUTED).on_click(cx.listener(|this, _, _, cx| {
                this.open_wizard();
                cx.notify();
            }))))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ready() -> HomeInputs {
        HomeInputs { project: Some("/games/sky".into()), signed_in: true, unity: Svc::Online, codex: Svc::Online, blender: Svc::Online, bundle_committed: true, ..Default::default() }
    }

    #[test]
    fn no_project_or_sign_in_comes_first() {
        let a = next_actions(&HomeInputs::default());
        assert_eq!(a[0].jump, Jump::SignIn);
        assert!(a.iter().any(|x| x.jump == Jump::Tab(Tab::Setup)));
        assert_eq!(a.len(), 2, "nothing else matters without a project");
        let mut i = HomeInputs { signed_in: true, codex: Svc::Online, ..Default::default() };
        i.project = None;
        assert_eq!(next_actions(&i)[0].label, "Open or create a Unity project");
    }

    #[test]
    fn idle_ready_project_suggests_a_feature() {
        let a = next_actions(&ready());
        assert_eq!(a.len(), 1);
        assert_eq!(a[0].jump, Jump::Tab(Tab::Home));
        assert!(!a[0].needs_you);
    }

    #[test]
    fn decisions_waiting_on_you_are_flagged_and_ordered() {
        let mut i = ready();
        i.gates_waiting = vec![("idea-1".into(), "Double jump".into()), ("idea-2".into(), "Shop".into())];
        i.review_pending = 3;
        i.review_passing = 2;
        i.scene_conflicts = 1;
        i.merge_ready = vec![("idea-3".into(), "Dash".into())];
        i.unity = Svc::Offline;
        i.release_failing = Some(2);
        i.uncommitted = 4;
        let a = next_actions(&i);
        let needs: Vec<&NextAction> = a.iter().filter(|x| x.needs_you).collect();
        assert_eq!(needs.len(), 4, "conflicts, gate, review, merge");
        assert!(a[0].priority == 0 && a[1].priority == 0);
        assert!(a.iter().any(|x| x.label.contains("Double jump") && x.label.contains("+1 more") && x.jump == Jump::Idea("idea-1".into())));
        assert!(a.iter().any(|x| x.label == "3 assets waiting for review" && x.detail.starts_with("2 passed")));
        assert!(a.iter().any(|x| x.jump == Jump::OpenUnity));
        assert!(a.iter().any(|x| x.label == "2 release checks need attention" && x.jump == Jump::Tab(Tab::Release)));
        assert!(a.iter().any(|x| x.jump == Jump::SavePoint));
        assert!(!a.iter().any(|x| x.label == "Describe your next feature"), "busy studio");
        assert!(a.windows(2).all(|w| w[0].priority <= w[1].priority), "sorted by priority");
    }

    #[test]
    fn setup_bundle_pauses_stalls_and_backlog() {
        let mut i = ready();
        i.setup_todo = 2;
        i.bundle_committed = false;
        i.paused = Some("Daily budget reached".into());
        i.stalled = vec![Role::QaTelemetry];
        i.backlog_queued = 3;
        i.unity = Svc::Missing;
        i.blender = Svc::Missing;
        let a = next_actions(&i);
        assert!(a.iter().any(|x| x.label == "Finish setup (2 to do)"));
        assert!(a.iter().any(|x| x.jump == Jump::CommitBundle));
        assert!(a.iter().any(|x| x.detail == "Daily budget reached" && x.jump == Jump::Tab(Tab::Usage)));
        assert!(a.iter().any(|x| x.jump == Jump::Tab(Tab::Lane(Role::QaTelemetry))));
        assert!(a.iter().any(|x| x.label.contains("3 backlog items queued")));
        assert!(a.iter().any(|x| x.label == "Install the Unity bridge"));
        assert!(a.iter().any(|x| x.jump == Jump::RunDoctor), "optional Blender");
        i.autopilot_on = true;
        assert!(!next_actions(&i).iter().any(|x| x.label.contains("start autopilot")));
    }
}
