//! A rebuildable graph over the exact approved and proposed task edges. The
//! derived index can change priority but never authorizes execution or approval.
use super::*;
use crate::db::Db;
use anyhow::Result;
#[derive(Default, Debug, PartialEq, Serialize, Deserialize)]
pub struct ProjectImpact {
    pub affected: usize,
    pub workflows: BTreeSet<String>,
    pub cycle: Vec<String>,
    pub depends_on: BTreeSet<String>,
    pub focus: BTreeMap<String, usize>,
}
type Index = BTreeMap<String, ProjectImpact>;
fn split(key: &str) -> (&str, Option<&str>) {
    key.split_once('/')
        .map_or((key, None), |(w, t)| (w, Some(t)))
}
pub fn build(links: &BTreeSet<Link>) -> Index {
    let mut inputs = Edges::new();
    let mut users = Edges::new();
    let mut index = Index::new();
    for l in links {
        if matches!(
            l.kind,
            Requirement::Soft
                | Requirement::Optional
                | Requirement::Resource
                | Requirement::Conditional
        ) {
            continue;
        }
        let (child, _) = split(&l.consumer);
        let (parent, _) = split(&l.producer);
        if child != parent {
            index
                .entry(child.into())
                .or_default()
                .depends_on
                .insert(l.producer.clone());
        }
        inputs
            .entry(l.consumer.clone())
            .or_default()
            .push(l.producer.clone());
        users
            .entry(l.producer.clone())
            .or_default()
            .push(l.consumer.clone());
    }
    for group in cycles(&inputs) {
        for id in &group {
            index.entry(split(id).0.into()).or_default().cycle = group.clone();
        }
    }
    for (root, direct) in &users {
        let (owner, task) = split(root);
        // Tasks without cross-workflow consumers are ranked by local CPM.
        if task.is_some() && direct.iter().all(|node| split(node).0 == owner) {
            continue;
        }
        let mut reached = HashSet::new();
        let mut stack: Vec<_> = direct.iter().collect();
        let mut workflows = BTreeSet::new();
        while let Some(k) = stack.pop() {
            if !reached.insert(k) {
                continue;
            }
            let consumer = split(k).0;
            if consumer != owner {
                workflows.insert(consumer.to_owned());
            }
            if let Some(next) = users.get(k) {
                stack.extend(next);
            }
        }
        let row = index.entry(owner.into()).or_default();
        if let Some(t) = task {
            row.focus.insert(t.into(), workflows.len());
        } else {
            row.affected = reached.len();
            row.workflows = workflows;
        }
    }
    index
}
impl Db {
    pub fn project_impact(&self, id: &str) -> Result<ProjectImpact> {
        match self.meta_get(&format!("project-impact-v1:{id}"))? {
            Some(data) => Ok(serde_json::from_str(&data)?),
            None => Ok(ProjectImpact::default()),
        }
    }
    pub fn plan_links(&self, links: &BTreeSet<Link>) -> Result<()> {
        let json = serde_json::to_string(links)?;
        if self.meta_get("project-links-v1")?.as_deref() == Some(&json) {
            return Ok(());
        }
        let index = build(links);
        let values = index
            .into_iter()
            .map(|(id, row)| {
                Ok((
                    format!("project-impact-v1:{id}"),
                    serde_json::to_string(&row)?,
                ))
            })
            .collect::<Result<Vec<_>>>()?;
        self.with(|c| {
            let tx = c.unchecked_transaction()?;
            tx.execute(
                "INSERT OR REPLACE INTO meta VALUES('project-links-v1',?)",
                [json],
            )?;
            tx.execute("DELETE FROM meta WHERE key GLOB 'project-impact-v1:*'", [])?;
            for (key, value) in values {
                tx.execute("INSERT INTO meta VALUES(?1,?2)", [key, value])?;
            }
            tx.commit()
        })
    }
}
#[test]
fn project_impacts_distinguish_gate_task_only_and_soft_links() {
    use Requirement::*;
    let edge = |c: &str, p: &str, kind| Link {
        consumer: c.into(),
        producer: p.into(),
        kind,
    };
    let mut links = BTreeSet::from([
        edge("a/model", "a", Approval),
        edge("b", "a/model", Contract),
        edge("b/view", "b", Approval),
        edge("c", "b", Integration),
        edge("a", "c", Soft),
    ]);
    let i = build(&links);
    assert_eq!(i["a"].focus["model"], 2);
    assert_eq!(i["b"].depends_on, BTreeSet::from(["a/model".into()]));
    assert!(i["a"].cycle.is_empty());
    let db = Db::open_in_memory().unwrap();
    db.plan_links(&links).unwrap();
    assert_eq!(db.project_impact("a").unwrap(), i["a"]);
    links.insert(edge("a", "c", Integration));
    db.plan_links(&links).unwrap();
    assert_eq!(
        db.project_impact("b").unwrap().cycle,
        ["a", "a/model", "b", "c"]
    );
    db.plan_links(&Default::default()).unwrap();
    assert_eq!(db.project_impact("b").unwrap(), ProjectImpact::default());
}
