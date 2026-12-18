//! Workflow dependencies are separate from the task DAG. A new checkout forks
//! from HEAD, so a finished integration alone cannot supply its prerequisites.
use super::*;
use std::collections::BTreeMap;
use std::sync::LazyLock;
static HEADER: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)^\s*([a-z][a-z0-9_]*-[0-9]{1,9})(?:\s*(?:—|–|:| - )|\s*$)").unwrap()
});
static CLAUSE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?im)(?:^|[.;!?]\s+|\b)(?:depends on\b\s*:?|dependencies\s*:|prerequisites\s*:)[ \t]*([^.;!\n]*)").unwrap()
});
static LIST_SEPARATOR: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)([a-z][a-z0-9_]*-[0-9]+)/([a-z][a-z0-9_]*-[0-9]+)\b").unwrap()
});
static REF: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)(?:\b([a-z][a-z0-9_]*-)([0-9]{1,9})\b(?:\s*(?:through|to|\.\.|–|—|-)\s*(?:([a-z][a-z0-9_]*-))?([0-9]{1,9})\b)?|#([0-9]+)\b)(?:/([a-z][a-z0-9-]{0,95})\b)?").unwrap()
});
fn header(text: &str) -> Option<String> {
    HEADER
        .captures(text.lines().next()?)
        .map(|c| c[1].to_ascii_uppercase())
}
fn references(text: &str) -> Result<BTreeSet<String>> {
    let mut out = BTreeSet::new();
    for clause in CLAUSE.captures_iter(text) {
        let s = clause[1].trim().to_lowercase();
        if matches!(
            s.as_str(),
            "none" | "none required" | "n/a" | "nothing" | "[]"
        ) {
            continue;
        }
        let s = LIST_SEPARATOR.replace_all(&s, "$1, $2");
        let mut found = false;
        if s.contains("previous workflow") || s.contains("previous blueprint") {
            out.insert("previous".into());
            found = true;
        }
        for r in REF.captures_iter(&s) {
            found = true;
            let task = r
                .get(6)
                .map(|m| format!("/{}", m.as_str()))
                .unwrap_or_default();
            if let Some(id) = r.get(5) {
                out.insert(format!("#{}{task}", id.as_str()));
                continue;
            }
            let prefix = r[1].to_ascii_uppercase();
            let a: u32 = r[2].parse()?;
            let b: u32 = r
                .get(4)
                .map(|m| m.as_str().parse())
                .transpose()?
                .unwrap_or(a);
            anyhow::ensure!(
                r.get(3)
                    .is_none_or(|p| p.as_str().eq_ignore_ascii_case(&prefix))
                    && b >= a
                    && b - a <= 256,
                "Invalid dependency range {}",
                &r[0]
            );
            anyhow::ensure!(a == b || task.is_empty(), "Name one producer per task edge");
            for n in a..=b {
                out.insert(format!("{prefix}{n:0width$}{task}", width = r[2].len()));
            }
        }
        anyhow::ensure!(
            found,
            "Name prerequisites by workflow key or queue number (#123)"
        );
    }
    Ok(out)
}

#[derive(Default)]
pub(super) struct Graph {
    // Each node is keyed by its permanent queue id or the standalone idea id.
    nodes: BTreeMap<String, Node>,
    by_idea: HashMap<String, String>,
    aliases: HashMap<String, Vec<String>>,
}
struct Node {
    idea: Option<String>,
    title: String,
    status: Option<BacklogStatus>,
    parents: std::result::Result<BTreeSet<String>, String>,
}
#[derive(Default)]
pub(super) struct Dependencies {
    pub(super) waits: Vec<String>,
    pub(super) inputs: Vec<(String, String)>,
    pub(super) messages: Vec<String>,
    pub(super) partial: Vec<(String, String, String)>,
    pub(super) owners: BTreeMap<String, String>,
    pub(super) context: Vec<String>,
}
impl Dependencies {
    pub(super) fn require_ready(&self) -> Result<()> {
        anyhow::ensure!(
            self.waits.is_empty(),
            "Waiting for {}",
            self.waits.join(", ")
        );
        Ok(())
    }
}
impl Graph {
    pub(super) fn load(s: &Studio, items: &[BacklogItem]) -> Result<Self> {
        let mut g = Graph::default();
        for it in items {
            g.add(
                format!("#{}", it.id),
                it.idea_id.clone(),
                &it.prompt,
                Some(it.status),
            );
        }
        for row in s.db.ideas()? {
            if !g.by_idea.contains_key(&row.id) {
                g.add(row.id.clone(), Some(row.id), &row.prompt, None);
            }
        }
        // An agent's bug report can name the feature that owns the fix.
        // It must remain addressable by its permanent queue number without
        // overwriting a pre-existing feature alias. Never infer this from
        // title similarity, queue position, completion or approval alone.
        let by_number: HashMap<_,_> = items.iter().map(|it| (format!("#{}", it.id),it)).collect();
        for (alias, candidates) in &mut g.aliases {
            if candidates.len() < 2 { continue; }
            let is_report = |key: &String| by_number.get(key).is_some_and(|it|
                it.labels.iter().any(|s| s == "agent")
                && it.labels.iter().any(|s| s.starts_with("from:"))
                && it.labels.iter().any(|s| s == "bug")
                && it.labels.iter().any(|s| s.eq_ignore_ascii_case(alias)));
            let mut originals = candidates.iter().filter(|key| !is_report(key));
            let Some(original) = originals.next() else { continue };
            let Some(owner) = by_number.get(original) else { continue };
            if originals.next().is_none() && candidates.iter().filter(|k| is_report(k))
                .all(|k| by_number[k].id > owner.id && by_number[k].created_ms >= owner.created_ms) {
                *candidates = vec![original.clone()];
            }
        }
        Ok(g)
    }
    // Durable union of project dependencies, task graphs and artifact gates.
    // Keep raw edges even if the display graph is transitively reduced.
    // Advisory only. Recompute from verified inputs instead of treating a
    // stored wait edge or a status label as proof for an approval.
    pub(super) fn record_holds(&self,s:&Studio)->Result<()> {
        let mut edges=BTreeSet::new();
        for (key,node) in &self.nodes {
            let Some(id)=&node.idea else {continue};
            if !s.db.idea(id)?.is_some_and(|r|r.gate==GateState::AwaitingApproval){continue}
            let Ok(deps)=self.inspect(s,key) else{continue};
            for (tag,parent) in deps.owners{
                if !deps.inputs.iter().any(|(k,_)|k==&tag) {
                    if let Some(p)=self.nodes.get(&parent).and_then(|n|n.idea.as_ref()){
                        edges.insert((id.clone(),p.clone()));
                    }
                }
            }
        }
        s.db.with(|c|{
            let old=c.prepare("SELECT consumer,producer FROM holds_v2")?.query_map([],|r|Ok((r.get::<_,String>(0)?,r.get::<_,String>(1)?)))?.collect::<rusqlite::Result<BTreeSet<_>>>()?;
            if old!=edges{
                let tx=c.unchecked_transaction()?;
                for (a,b) in old.difference(&edges){tx.execute("DELETE FROM holds_v2 WHERE consumer=?1 AND producer=?2",[a,b])?;}
                for (a,b) in edges.difference(&old){tx.execute("INSERT OR IGNORE INTO holds_v2 VALUES(?1,?2)",[a,b])?;}
                tx.commit()?;
            }
            Ok(())
        })
    }
    pub(super) fn project_links(&self,s:&Studio)->Result<BTreeSet<crate::coordination::Link>>{
        use crate::coordination::{Link,Requirement as K};
        let mut out=BTreeSet::new();
        for (key,node) in &self.nodes{
            let name=node.idea.as_ref().unwrap_or(key);
            if let Ok(parents)=&node.parents{
                for r in parents{
                    let resolved=self.resolve(key,r).ok();
                    let producer=resolved.as_ref().and_then(|k|self.nodes.get(k)?.idea.as_ref()).unwrap_or_else(||resolved.as_ref().unwrap_or(r));
                    let (source,kind)=if let Some((_,t))=r.split_once('/') {(format!("{producer}/{t}"),K::Contract)}
                        else{(producer.clone(),K::Integration)};
                    out.insert(Link{consumer:name.clone(),producer:source,kind});
                }
            }
        }
        for row in s.db.ideas()?{
            out.extend(s.cross_project_links(&row.id)?);
            let Some(bp)=row.blueprint else{continue};
            let Ok(dag)=bp.to_dag() else{continue};
            for task in &bp.tasks{
                for id in &task.produces_assets{
                    out.insert(Link{consumer:format!("{}/asset/{id}",row.id),producer:format!("{}/{}",row.id,task.id),kind:K::Artifact});
                }
            }
            for n in dag.nodes(){
                let id=format!("{}/{}",row.id,n.id);
                out.insert(Link{consumer:id.clone(),producer:row.id.clone(),kind:K::Approval});
                for d in &n.deps{
                    out.insert(Link{consumer:id.clone(),producer:format!("{}/{d}",row.id),kind:if n.role==Role::QaTelemetry{K::Validation}else{K::Task}});
                }
                for asset in &n.consumes_assets{
                    out.insert(Link{consumer:id.clone(),producer:format!("{}/asset/{asset}",row.id),kind:K::Artifact});
                }
                out.insert(Link{consumer:id,producer:format!("pool/{}",crate::coordination::admission::pool(n)),kind:K::Resource});
            }
        }
        Ok(out)
    }
    fn add(
        &mut self,
        key: String,
        idea: Option<String>,
        text: &str,
        status: Option<BacklogStatus>,
    ) {
        if let Some(i) = &idea {
            self.by_idea.insert(i.clone(), key.clone());
        }
        if let Some(h) = header(text) {
            self.aliases.entry(h).or_default().push(key.clone());
        }
        let parents = references(text).map_err(|e| e.to_string());
        self.nodes.insert(
            key,
            Node {
                idea,
                status,
                parents,
                title: text
                    .lines()
                    .next()
                    .unwrap_or("")
                    .chars()
                    .take(112)
                    .collect(),
            },
        );
    }
    pub(super) fn key(&self, id: &str) -> String {
        self.by_idea
            .get(id)
            .cloned()
            .unwrap_or_else(|| id.to_string())
    }
    fn resolve(&self, child: &str, name: &str) -> Result<String> {
        let name = name.split('/').next().unwrap_or(name);
        if name == "previous" {
            if let Some(id) = child.strip_prefix('#') {
                let n = id.parse::<i64>()? - 1;
                let k = format!("#{n}");
                anyhow::ensure!(self.nodes.contains_key(&k), "Missing previous item {k}");
                return Ok(k);
            }
            let seq = child
                .split('-')
                .nth(1)
                .context("Missing previous idea")?
                .parse::<i64>()?
                - 1;
            let prefix = format!("idea-{seq:04}-");
            return self
                .by_idea
                .iter()
                .find(|(id, _)| id.starts_with(&prefix))
                .map(|(_, k)| k.clone())
                .context("Missing previous workflow");
        }
        if name.starts_with('#') && self.nodes.contains_key(name) {
            return Ok(name.to_string());
        }
        let options = self
            .aliases
            .get(name)
            .with_context(|| format!("Missing dependency {name}"))?;
        anyhow::ensure!(
            options.len() == 1,
            "Ambiguous dependency {name}. Use a queue number."
        );
        Ok(options[0].clone())
    }
    fn visit(
        &self,
        key: &str,
        path: &mut HashSet<String>,
        done: &mut HashSet<String>,
    ) -> Result<()> {
        if done.contains(key) {
            return Ok(());
        }
        anyhow::ensure!(
            path.len() < 256 && path.insert(key.to_string()),
            "Dependency cycle at {key}"
        );
        let n = self.nodes.get(key).context("Missing workflow")?;
        for name in n.parents.as_ref().map_err(|s| anyhow::anyhow!("{s}"))? {
            self.visit(&self.resolve(key, name)?, path, done)?;
        }
        path.remove(key);
        done.insert(key.to_string());
        Ok(())
    }
    pub(super) fn inspect(&self, s: &Studio, key: &str) -> Result<Dependencies> {
        let mut d = Dependencies::default();
        let mut all = HashSet::new();
        self.visit(key, &mut HashSet::new(), &mut all)?;
        let node = &self.nodes[key];
        d.messages =
            s.db.meta_prefixed(&format!("blueprint-note:{key}:"))?
                .into_iter()
                .map(|(_, v)| v)
                .take(12)
                .collect();
        for name in node.parents.as_ref().unwrap() {
            let k = self.resolve(key, name)?;
            let n = &self.nodes[&k];
            let tag = if name == "previous" {
                k.clone()
            } else {
                name.clone()
            };
            d.owners.insert(tag.clone(), k.clone());
            let mut state = "waiting".to_owned();
            if let Some(id) = n.idea.as_deref() {
                if let Some(commit) = s.main_merge_commit(id) {
                    if let Some((_, task)) = name.split_once('/') {
                        ensure!(
                            s.db.tasks(id)?
                                .iter()
                                .any(|(n, _, _)| n.id == task && n.status == TaskStatus::Done),
                            "Producer did not finish {name}"
                        );
                    }
                    let repo = git2::Repository::open(&s.paths.root)?;
                    let head = repo.head()?.peel_to_commit()?.id();
                    let oid = git2::Oid::from_str(&commit)?;
                    if (head == oid || repo.graph_descendant_of(head, oid)?)
                        && s.db.meta_get(&format!("main-merge-undone:{id}"))?.is_none()
                        && s.db.meta_get(&format!("merge-blocked:{id}"))?.is_none()
                    {
                        d.inputs.push((tag.clone(), commit));
                        state = "merged".into();
                    } else {
                        state = "merge missing from current branch".into()
                    }
                } else if let Some((_, task)) = name.split_once('/') {
                    match s.task_input(id, task) {
                        Ok(pin) => {
                            d.inputs.push((tag.clone(), pin.clone()));
                            d.partial.push((id.to_owned(), task.into(), pin));
                            state = "done".into()
                        }
                        Err(e) => state = e.to_string(),
                    }
                } else if s.db.meta_get(&format!("merge-done:{id}"))?.is_some() {
                    state = "awaiting project merge".into()
                } else if s.db.manually_paused(id, None)? {
                    state = "paused".into()
                } else if s.db.meta_get(&format!("merge-blocked:{id}"))?.is_some() {
                    state = "merge blocked".into()
                } else if s.db.meta_get(&format!("mags-cancelled:{id}"))?.is_some()
                    || s.db.meta_get(&format!("mags-deleted:{id}"))?.is_some()
                {
                    state = "cancelled".into()
                }
            } else if n.status == Some(BacklogStatus::Done) && !name.contains('/') {
                // A non-feature job has no branch. Only an actual successful terminal job counts.
                d.inputs.push((tag.clone(), k.clone()));
                state = "done".into()
            }
            if !matches!(state.as_str(), "merged" | "done") {
                if state == "waiting" {
                    state = match n.status {
                        Some(BacklogStatus::Failed) => "upstream failed".into(),
                        Some(BacklogStatus::Skipped) => "upstream skipped".into(),
                        _ => state,
                    };
                }
                d.waits.push(format!("{tag} ({state})"));
            }
            d.context.push(format!("{tag}: {} [{state}]", n.title));
        }
        Ok(d)
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn workflow_ranges_and_task_references() {
        let refs=references("Owner: QA. Depends on HJB-01, HJB-03 through HJB-06 and HJB-08. See HJB-13 in examples.").unwrap();
        assert_eq!(
            refs.into_iter().collect::<Vec<_>>(),
            ["HJB-01", "HJB-03", "HJB-04", "HJB-05", "HJB-06", "HJB-08"]
        );
        assert_eq!(references("Depends on proven HJB-04/HJB-05 geometry, HJB-06 content and HJB-09 screen layouts.").unwrap().into_iter().collect::<Vec<_>>(),["HJB-04","HJB-05","HJB-06","HJB-09"]);
        assert_eq!(
            references("Depends on: #1/api, HJB-04/ready-model")
                .unwrap()
                .into_iter()
                .collect::<Vec<_>>(),
            ["#1/api", "HJB-04/ready-model"]
        );
        assert!(references("Depends on JOB-01 through JOB-5000").is_err());
        assert!(references("Depends on unavailable data").is_err());
        assert!(references("Reference example HJB-04").unwrap().is_empty());
        assert_eq!(header("HJB-01 • Add separate evidence"), None);
    }
    #[test]
    fn cycles_ambiguity_and_missing_edges_are_local() {
        let mut g = Graph::default();
        g.add("#1".into(), None, "A-01 — Base\nDepends on B-02", None);
        g.add("#2".into(), None, "B-02 — UI\nDepends on A-01", None);
        g.add("#3".into(), None, "C-03 — Sound", None);
        assert!(g
            .visit("#1", &mut HashSet::new(), &mut HashSet::new())
            .unwrap_err()
            .to_string()
            .contains("cycle"));
        assert!(g
            .visit("#3", &mut HashSet::new(), &mut HashSet::new())
            .is_ok());
        assert!(g.resolve("#3", "MISSING-01").is_err());
        g.add("#4".into(), None, "A-01 — Duplicate", None);
        assert!(g.resolve("#3", "A-01").is_err());
    }
}

impl Graph {
    pub(super) fn workflow_edges(&self)->HashMap<String,Vec<(String,Option<String>)>>{
        let mut out=HashMap::<String,Vec<_>>::new();
        for (key,node) in &self.nodes {
            let (Some(id),Ok(parents))=(&node.idea,&node.parents) else{continue};
            for name in parents{
                let Ok(parent)=self.resolve(key,name) else{continue};
                let Some(producer)=self.nodes.get(&parent).and_then(|n|n.idea.as_ref()) else{continue};
                out.entry(id.clone()).or_default().push((producer.clone(),name.split_once('/').map(|(_,t)|t.to_owned())));
            }
        }
        out
    }
}
