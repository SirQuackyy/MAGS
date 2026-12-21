//! Presentation rules shared by Home, Workflows and the workflow inspector.
use crate::state::IdeaView;
use studio_core::{blueprint::GateState, dag::TaskStatus};

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(super) enum Filter {
    #[default]
    All,
    Attention,
    Active,
    History,
}

#[derive(Clone, Copy, Debug)]
pub(super) struct Status {
    pub group: Filter,
    pub label: &'static str,
    pub retry: bool,
}

pub(super) fn status(v: &IdeaView) -> Status {
    use Filter::*;
    let any = |status| v.nodes.iter().any(|n| n.status == status);
    let settled = !v.nodes.is_empty() && v.nodes.iter().all(|n| n.status.is_terminal());
    let failed = any(TaskStatus::Failed);
    let (group, label) = if v.cancelled {
        (History, "Cancelled")
    } else if v.planning_failed {
        (Attention,"Failed")
    } else if v.discarded {
        (History, "Discarded")
    } else if v.merge_revert.is_some() {
        (History, "Merge reverted")
    } else if v.merged_commit.is_some() {
        (History, "Merged")
    } else if v.gate == Some(GateState::Rejected) {
        (History, "Rejected")
    } else if v.phase_v2 == "adopted" {
        (History, "Returned to parent")
    } else if v.phase_v2 == "return-pending" {
        (Active, "Waiting for parent")
    } else if v.phase_v2=="rechecking" {
        (Active, "Checking merge")
    } else if v.phase_v2=="architecture" && v.nodes.iter().all(|n|n.status==TaskStatus::Done) && !matches!(v.merge,Some((_,true))) {
        (Attention,"Architecture check blocked")
    } else if v.gate==Some(GateState::AwaitingApproval) && v.phase_v2=="dependency" {
        (Attention,"Waiting for dependencies")
    } else if v.gate == Some(GateState::AwaitingApproval) {
        (Attention, "Approve plan")
    } else if any(TaskStatus::AwaitingReview) {
        (Attention, "Review assets")
    } else if failed {
        (Attention, "Failed")
    } else if any(TaskStatus::Paused) {
        (Attention, "Paused")
    } else if matches!(v.merge, Some((_, false))) || matches!(v.main_merge, Some((false, _))) {
        (Attention, "Merge blocked")
    } else if matches!(v.merge, Some((_, true))) {
        (Attention, "Review changes")
    } else if settled && any(TaskStatus::Cancelled) {
        (History, "Cancelled")
    } else if settled {
        (History, "Tasks complete")
    } else if any(TaskStatus::Running) {
        (Active, "Running")
    } else if v.gate == Some(GateState::Approved) || v.quick {
        (Active, "Queued")
    } else {
        (Active, "Planning")
    };
    Status {
        group,
        label,
        retry: group == Attention && failed && settled && v.gate == Some(GateState::Approved),
    }
}

pub(super) fn ordered<'a>(
    ideas: impl DoubleEndedIterator<Item = (&'a String, &'a IdeaView)>,
    filter: Filter,
) -> Vec<(&'a String, &'a IdeaView, Status)> {
    let mut runs = ideas.rev().filter_map(|(id, v)| {
        let s = status(v);
        (filter == Filter::All || s.group == filter).then_some((id, v, s))
    }).collect::<Vec<_>>();
    // Stable sort keeps the newest workflow first within each section.
    runs.sort_by_key(|(_, _, s)| match s.group {
        Filter::Attention => 0,
        Filter::Active => 1,
        _ => 2,
    });
    runs
}

#[cfg(test)]
mod tests {
    use super::*;
    use studio_core::{dag::TaskNode, Role};
    fn run(states: &[TaskStatus]) -> IdeaView {
        let mut v = IdeaView { gate: Some(GateState::Approved), ..Default::default() };
        for &status in states {
            v.nodes.push(TaskNode { status, id: String::new(), title: String::new(), role: Role::QaTelemetry,
                detail: String::new(), deps: vec![], consumes_assets: vec![], attempts: 0 });
        }
        v
    }
    #[test]
    fn repair_returns_take_precedence_over_a_stale_merge_event() {
        let mut v = run(&[TaskStatus::Done, TaskStatus::Done]);
        v.merge = Some(("Passed".into(), true));
        v.phase_v2 = "return-pending".into();
        assert_eq!(status(&v).group, Filter::Active);
        v.phase_v2 = "adopted".into();
        assert_eq!(status(&v).group, Filter::History);
        assert_eq!(status(&v).label, "Returned to parent");
        assert!(!status(&v).retry);
    }
    #[test]
    fn retry_only_for_settled_unmerged_approved_failures() {
        use TaskStatus::*;
        let mut v = run(&[Done, Failed, Cancelled]);
        assert!(status(&v).retry);
        v.gate = Some(GateState::AwaitingApproval);
        assert!(!status(&v).retry);
        v.gate = Some(GateState::Approved);
        v.discarded = true;
        assert!(!status(&v).retry);
        v.discarded = false;
        v.merged_commit = Some("merged".into());
        assert!(!status(&v).retry);
        for t in [Running, Ready, Pending, AwaitingReview, Paused] {
            assert!(!status(&run(&[Failed, t])).retry);
        }
    }
    #[test]
    fn reverted_workflow_stays_in_history_even_with_a_late_queue_event() {
        use crate::state::Model;
        use studio_core::events::StudioEvent;

        let id = "fixture".to_owned();
        let mut v = run(&[TaskStatus::Done]);
        v.merge = Some(("Integration checks passed".into(), true));
        v.merged_commit = Some("merge".into());
        let mut model = Model::default();
        model.ideas.insert(id.clone(), v);
        model.apply(StudioEvent::MainMerge {
            idea: id.clone(),
            ok: true,
            message: "Merge reverted".into(),
            commit: Some("revert".into()),
            undone: true,
        });
        model.apply(StudioEvent::MergeQueue {
            idea: id.clone(),
            message: "Late queue event".into(),
            ok: true,
        });
        let v = &model.ideas[&id];
        assert!(v.merged_commit.is_none());
        assert!(v.merge.is_none());
        assert_eq!(status(v).group, Filter::History);
        assert_eq!(status(v).label, "Merge reverted");
        assert!(!status(v).retry);
    }

    #[test]
    fn an_old_failure_stays_visible_and_history_has_no_cutoff() {
        let mut ideas = std::collections::BTreeMap::new();
        ideas.insert("000".to_owned(), run(&[TaskStatus::Failed]));
        for i in 1..=32 {
            ideas.insert(format!("{i:03}"), run(&[TaskStatus::Done]));
        }
        ideas.insert("033".into(), run(&[TaskStatus::Running]));
        let all = ordered(ideas.iter(), Filter::All);
        assert_eq!(all.len(), 34);
        assert_eq!(all[0].0, "000");
        assert_eq!(all[1].0, "033");
        assert_eq!(all[2].0, "032");
        assert_eq!(ordered(ideas.iter(), Filter::History).len(), 32);
        assert_eq!(ordered(ideas.iter(), Filter::Attention).len(), 1);
    }
}
