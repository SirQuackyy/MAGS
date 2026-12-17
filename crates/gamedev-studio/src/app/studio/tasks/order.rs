//! The graph only draws a reduced edge set. Navigation and QA use the complete
//! saved inputs, including any parent hidden by a transitive drawing shortcut.
use std::collections::BTreeSet;
use studio_core::{
    dag::{Dag, TaskNode, TaskStatus},
    Role,
};

pub(in crate::app::studio) fn priority(status: TaskStatus) -> u8 {
    match status {
        TaskStatus::AwaitingReview | TaskStatus::Failed => 0,
        TaskStatus::Running => 1,
        TaskStatus::Done | TaskStatus::Cancelled => 3,
        _ => 2,
    }
}

pub(super) struct Rows {
    pub dag: Dag,
    pub order: Vec<String>,
}

pub(super) struct Gate<'a> {
    pub qa: Option<&'a TaskNode>,
    pub warning: bool,
    pub text: String,
}

impl Rows {
    pub fn new(nodes: Vec<TaskNode>) -> Option<Self> {
        let dag = Dag::from_nodes(nodes).ok()?;
        let mut ids = dag.nodes().collect::<Vec<_>>();
        if ids.is_empty() {
            return None;
        }
        ids.sort_by_key(|node| priority(node.status));
        let order = ids.into_iter().map(|node| node.id.clone()).collect();
        Some(Self { dag, order })
    }

    pub fn gate(&self) -> Gate<'_> {
        let mut candidates = self.dag.nodes().filter(|n| n.role == Role::QaTelemetry);
        let Some(qa) = candidates.next() else {
            return Gate {
                qa: None,
                warning: true,
                text: "No final QA task is recorded".into(),
            };
        };
        if candidates.next().is_some() {
            return Gate {
                qa: None,
                warning: true,
                text: "Several QA tasks · final gate is ambiguous".into(),
            };
        }
        let mut inputs = BTreeSet::new();
        let mut pending = qa.deps.iter().map(String::as_str).collect::<Vec<_>>();
        while let Some(id) = pending.pop() {
            if inputs.insert(id) {
                pending.extend(self.dag.get(id).unwrap().deps.iter().map(String::as_str));
            }
        }
        let total = self.order.len() - 1;
        let covered = inputs.len();
        let complete = inputs
            .iter()
            .filter(|id| self.dag.get(id).unwrap().status == TaskStatus::Done)
            .count();
        let blocked = complete < covered;
        let has_started = matches!(
            qa.status,
            TaskStatus::Running | TaskStatus::Done | TaskStatus::AwaitingReview
        );
        let text = if total == 0 {
            "QA only · no implementation dependencies".into()
        } else if covered != total {
            format!("QA does not cover every task · {covered} of {total} linked")
        } else if blocked && has_started {
            format!("QA needs rechecking · {complete} of {total} prerequisites complete")
        } else {
            format!(
                "Final QA · {complete} of {total} prerequisites complete · {}",
                status(qa.status)
            )
        };
        Gate {
            qa: Some(qa),
            warning: covered != total
                || total == 0
                || (blocked && has_started)
                || matches!(qa.status, TaskStatus::Failed | TaskStatus::Cancelled),
            text,
        }
    }

    pub fn navigate(&self, selected: Option<&str>, key: &str) -> Option<&str> {
        let id = match key {
            "home" => return self.order.first().map(String::as_str),
            "end" => return self.order.last().map(String::as_str),
            "up" | "down" => {
                let index = match selected {
                    None if key == "up" => self.order.len() - 1,
                    None => 0,
                    Some(id) => {
                        let i = self.order.iter().position(|t| t == id)?;
                        if key == "up" {
                            i.saturating_sub(1)
                        } else {
                            (i + 1).min(self.order.len() - 1)
                        }
                    }
                };
                return Some(&self.order[index]);
            }
            "left" | "right" => selected?,
            _ => return None,
        };
        let n = self.dag.get(id)?;
        let choices = if key == "left" {
            &n.deps[..]
        } else {
            self.dag.dependents(&n.id)
        };
        choices
            .iter()
            .find(|k| {
                self.dag
                    .get(k)
                    .is_some_and(|p| p.status != TaskStatus::Done)
            })
            .or_else(|| choices.first())
            .map(String::as_str)
    }
}

pub(super) fn status(s: TaskStatus) -> &'static str {
    match s {
        TaskStatus::Done => "Completed",
        TaskStatus::Failed => "Failed",
        TaskStatus::Cancelled => "Cancelled",
        TaskStatus::Paused => "Paused",
        TaskStatus::Ready => "Ready",
        TaskStatus::Running => "Working",
        TaskStatus::Pending => "Pending",
        TaskStatus::AwaitingReview => "Needs review",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use TaskStatus::*;

    fn node(id: &str, role: Role, status: TaskStatus, deps: &[&str]) -> TaskNode {
        TaskNode {
            id: id.into(),
            role,
            title: format!("Task {id}"),
            detail: String::new(),
            deps: deps.iter().map(|s| s.to_string()).collect(),
            consumes_assets: vec![],
            status,
            attempts: 0,
        }
    }

    fn workflow() -> Vec<TaskNode> {
        vec![
            node("base", Role::UnitySystems, Done, &[]),
            node("props", Role::Modeling3d, AwaitingReview, &["base"]),
            node("runtime", Role::UnitySystems, Pending, &["props", "base"]),
            node(
                "final",
                Role::QaTelemetry,
                Pending,
                &["base", "props", "runtime"],
            ),
        ]
    }

    #[test]
    fn collapsed_graph_edges_are_preserved_in_full_task_navigation() {
        let rows = Rows::new(workflow()).unwrap();
        assert_eq!(rows.order, ["props", "runtime", "final", "base"]);
        assert_eq!(rows.dag.display_edges()["final"], ["runtime"]);
        assert_eq!(rows.navigate(Some("final"), "left"), Some("props"));
        assert_eq!(rows.navigate(Some("props"), "right"), Some("runtime"));
        assert_eq!(rows.navigate(Some("base"), "left"), None);
        assert_eq!(rows.navigate(Some("final"), "right"), None);
        assert_eq!(rows.navigate(None, "up"), Some("base"));
        assert_eq!(rows.navigate(Some("props"), "up"), Some("props"));
        assert_eq!(rows.navigate(Some("props"), "down"), Some("runtime"));
        assert_eq!(rows.navigate(Some("base"), "home"), Some("props"));
        assert_eq!(rows.navigate(Some("props"), "end"), Some("base"));
        assert!(rows.navigate(Some("gone"), "down").is_none());
        assert!(rows.navigate(Some("props"), "enter").is_none());
    }

    #[test]
    fn final_qa_is_reachable_from_all_tasks_or_explicitly_marked_incomplete() {
        let mut data = workflow();
        data[3].deps = vec!["runtime".into()];
        let rows = Rows::new(data.clone()).unwrap();
        assert_eq!(
            rows.gate().text,
            "Final QA · 1 of 3 prerequisites complete · Pending"
        );
        data[3].status = Done;
        let rows = Rows::new(data.clone()).unwrap();
        assert!(rows.gate().warning && rows.gate().text.contains("rechecking"));
        data[1].status = Done;
        data[2].status = Done;
        let rows = Rows::new(data.clone()).unwrap();
        assert!(!rows.gate().warning);
        assert!(rows.gate().text.ends_with("Completed"));
        data[3].deps = vec!["props".into()];
        let rows = Rows::new(data).unwrap();
        assert!(rows.gate().warning && rows.gate().text.contains("2 of 3 linked"));
    }

    #[test]
    fn missing_or_duplicate_qa_and_invalid_graphs_never_imply_a_gate() {
        let mut data = workflow();
        let qa = data.pop().unwrap();
        assert!(Rows::new(data.clone()).unwrap().gate().qa.is_none());
        data.push(qa);
        data.push(node("other", Role::QaTelemetry, Done, &[]));
        assert!(Rows::new(data.clone()).unwrap().gate().qa.is_none());
        data[0].deps = vec!["final".into()];
        assert!(Rows::new(data).is_none());
        assert!(Rows::new(vec![]).is_none());
    }
}
