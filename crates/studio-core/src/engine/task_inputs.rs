//! Cross-workflow task inputs. The queue number is only a lookup key. Bind it
//! to a permanent idea at approval, then to the exact output at first use.
use super::*;
use anyhow::ensure;
use git2::{Oid, Repository};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Edge {
    queue: i64,
    producer: String,
    task: Option<String>,
    #[serde(default)]
    signal: bool,
    #[serde(default)]
    source: bool,
}
type Links = BTreeMap<String, Vec<Edge>>;
type Pins = BTreeMap<String, String>;
fn key(id: &str) -> String {
    format!("task-links-v1:{id}")
}
fn receipt(id: &str, task: &str) -> String {
    format!("cross-input-v1:{id}/{task}")
}
impl Edge {
    fn label(&self) -> String {
        match &self.task {
            Some(t) => format!("#{}/{t}", self.queue),
            None => format!("#{} (project merge)", self.queue),
        }
    }
}

// Recheck the source and checkout receipts inside the very transaction that
// marks the consumer Done. A concurrent rewind or pause must win this race.
pub(super) fn check_source_commit(
    tx: &rusqlite::Connection,
    id: &str,
    task: &str,
    contract: &blueprint::TaskContract,
    snapshot: &Pins,
) -> Result<()> {
    let mut requested = contract.wait_for.iter().filter_map(|s| s.strip_prefix("source:")).peekable();
    if requested.peek().is_none() {
        return Ok(());
    }
    let read = |key: String| tx.query_row("SELECT value FROM meta WHERE key=?", [key], |r| r.get::<_, String>(0));
    let links: Links = serde_json::from_str(&read(key(id))?)?;
    let checkout: Pins = serde_json::from_str(&read(receipt(id, task))?)?;
    for label in requested {
        let edge = links.get(task).into_iter().flatten()
            .find(|e| e.source && !e.signal && e.label() == label)
            .context("Source declaration lost its approved producer")?;
        let name = edge.task.as_deref().context("Missing source task")?;
        let expected = snapshot.get(label).context("Missing prepared source")?;
        let current: bool = tx.query_row(
            "SELECT EXISTS(
                SELECT 1 FROM backlog b JOIN tasks t ON b.idea_id=t.idea_id
                JOIN ideas i ON i.id=b.idea_id
                JOIN meta m ON m.key='output-v1:'||t.idea_id||':'||t.task_id
                WHERE b.id=?1 AND b.idea_id=?2 AND t.task_id=?3 AND t.status='done'
                  AND b.status!='skipped' AND i.gate='approved' AND json_extract(m.value,'$.commit')=?4
                  AND NOT EXISTS(SELECT 1 FROM meta WHERE key IN (
                    'mags-pause:'||?2,'mags-pause:'||?2||'/'||?3,'mags-drain:'||?2||'/'||?3,
                    'mags-deleted:'||?2,'mags-cancelled:'||?2,'discarded:'||?2,
                    'main-merge-undone:'||?2,'merge-blocked:'||?2)))",
            rusqlite::params![edge.queue, edge.producer, name, expected],
            |r| r.get(0),
        )?;
        if !current || checkout.get(label) != Some(expected) {
            return Err(InputChanged(format!("{label} verification changed before delivery")).into());
        }
    }
    Ok(())
}

// Explicit operator repair for an already approved, interrupted plan. Never
// accept this from a checkout or a worker's transcript.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Repair {
    root: PathBuf,
    queue: i64,
    idea: String,
    incident: String,
    failed_task: String,
    producers: BTreeMap<i64, String>,
    inputs: BTreeMap<String, Vec<String>>,
}
#[derive(Debug)]
pub(super) struct InputChanged(String);
impl std::fmt::Display for InputChanged {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Waiting for {}", self.0)
    }
}
impl std::error::Error for InputChanged {}
impl Studio {
    pub(super) fn check_live_inputs(&self, id: &str, task: &str) -> Result<Pins> {
        self.cross_inputs(id, task)
            .map_err(|e| InputChanged(e.to_string()).into())
    }
    pub(super) fn park_changed_input(&self, id: &str, task: &str, reason: &str) -> Result<()> {
        let changed=self.db.with(|c|{
            let tx=c.unchecked_transaction()?;
            let changed=tx.execute("UPDATE tasks SET status='pending',summary=?3||char(10)||COALESCE(summary,''),updated_ms=?4 WHERE idea_id=?1 AND task_id=?2 AND status='running'
                AND NOT EXISTS(SELECT 1 FROM meta WHERE key IN ('mags-pause:'||?1,'mags-pause:'||?1||'/'||?2,'mags-cancelled:'||?1,'mags-deleted:'||?1))",
                rusqlite::params![id,task,reason,crate::db::now_ms()])?;
            if changed==1{tx.execute("INSERT OR REPLACE INTO meta(key,value) VALUES(?1,'1')",[format!("mags-continue:{id}/{task}")])?;}
            tx.commit()?;Ok(changed)
        })?;
        if changed == 1 {
            self.emit(StudioEvent::Task {
                idea: id.into(),
                task: task.into(),
                status: TaskStatus::Pending,
            });
        }
        Ok(())
    }
    fn task_links(&self, id: &str) -> Result<Links> {
        Ok(self
            .db
            .meta_get(&key(id))?
            .map(|v| serde_json::from_str(&v))
            .transpose()?
            .unwrap_or_default())
    }
    fn resolve_links(
        &self,
        id: &str,
        bp: &FeatureBlueprint,
        requested: &BTreeMap<String, Vec<String>>,
    ) -> Result<Links> {
        let mut links = Links::new();
        for (consumer, refs) in requested {
            ensure!(
                bp.tasks.iter().any(|t| t.id == *consumer),
                "Unknown consuming task {consumer}"
            );
            ensure!(
                !refs.is_empty() && refs.len() <= 64,
                "Invalid prerequisite list for {consumer}"
            );
            for name in refs {
                // Some tasks need to compare an owner's approved contract
                // without inheriting a second implementation of shared files.
                let reference = name.strip_prefix("read:");
                let source = name.strip_prefix("source:");
                let spec = reference.or(source)
                    .unwrap_or(name)
                    .strip_prefix('#')
                    .context("Use #queue/task or #queue")?;
                let (q, t) = spec
                    .split_once('/')
                    .map_or((spec, None), |(q, t)| (q, Some(t)));
                ensure!(
                    (reference.is_none() && source.is_none()) || t.is_some(),
                    "A reference needs a specific task"
                );
                let queue = q.parse::<i64>()?;
                ensure!(
                    queue > 0 && queue.to_string() == q,
                    "Invalid queue reference {name}"
                );
                let producer = self
                    .db
                    .backlog_item(queue)?
                    .and_then(|b| b.idea_id)
                    .with_context(|| format!("Unknown workflow {name}"))?;
                ensure!(
                    producer != id,
                    "Use local task dependencies within the same workflow"
                );
                let row = self.db.idea(&producer)?.context("Missing input workflow")?;
                if let Some(t) = t {
                    ensure!(
                        !t.is_empty()
                            && row
                                .blueprint
                                .as_ref()
                                .is_some_and(|bp| bp.tasks.iter().any(|n| n.id == t)),
                        "Unknown producer task {name}"
                    );
                }
                let edge = Edge {
                    queue,
                    producer,
                    task: t.map(str::to_owned),
                    signal: reference.is_some(),
                    source: source.is_some(),
                };
                let v = links.entry(consumer.clone()).or_default();
                ensure!(
                    !v.iter()
                        .any(|old| old.label() == edge.label() && (old.signal != edge.signal || old.source != edge.source)),
                    "Choose either a reference or a checkout for {name}"
                );
                if !v.contains(&edge) {
                    v.push(edge);
                }
            }
        }
        self.check_task_cycles(id, bp, &links)?;
        Ok(links)
    }
    // Follow actual task edges, including the producer's local ancestors.
    // A wait for the entire workflow depends on every producer task.
    fn check_task_cycles(&self, id: &str, bp: &FeatureBlueprint, links: &Links) -> Result<()> {
        if links.is_empty() {
            return Ok(());
        }
        let upstream = self.declared_workflow_edges()?;
        let mut plans = HashMap::from([(id.to_owned(), (bp.clone(), links.clone()))]);
        let mut done = HashSet::new();
        let mut path = HashSet::new();
        let mut stack = links
            .keys()
            .map(|t| (id.to_owned(), Some(t.clone()), false))
            .collect::<Vec<_>>();
        while let Some((i, task, exit)) = stack.pop() {
            let node = (i.clone(), task.clone());
            if exit {
                path.remove(&node);
                done.insert(node);
                continue;
            }
            if done.contains(&node) {
                continue;
            }
            ensure!(
                path.len() < 512 && path.insert(node),
                "Dependency cycle at {i} / {task:?}"
            );
            if !plans.contains_key(&i) {
                let plan = self
                    .db
                    .idea(&i)?
                    .and_then(|r| r.blueprint)
                    .context("Missing upstream blueprint")?;
                plans.insert(i.clone(), (plan, self.task_links(&i)?));
            }
            let (plan, edges) = &plans[&i];
            stack.push((i.clone(), task.clone(), true));
            for (producer, up_task) in upstream.get(&i).into_iter().flatten() {
                stack.push((producer.clone(), up_task.clone(), false));
            }
            if let Some(t) = task {
                let n = plan
                    .tasks
                    .iter()
                    .find(|n| n.id == t)
                    .context("Changed prerequisite task")?;
                for d in &n.deps {
                    stack.push((i.clone(), Some(d.clone()), false));
                }
                for e in edges.get(&t).into_iter().flatten() {
                    stack.push((e.producer.clone(), e.task.clone(), false));
                }
            } else {
                for n in &plan.tasks {
                    stack.push((i.clone(), Some(n.id.clone()), false));
                }
            }
        }
        Ok(())
    }
    pub(super) fn bind_task_links(&self, id: &str, bp: &FeatureBlueprint) -> Result<()> {
        let inputs = bp
            .tasks
            .iter()
            .filter(|n| !n.contract.wait_for.is_empty())
            .map(|n| (n.id.clone(), n.contract.wait_for.clone()))
            .collect();
        let links = self.resolve_links(id, bp, &inputs)?;
        if links.is_empty() {
            self.db.meta_delete(&key(id))?;
        } else {
            self.db
                .meta_set(&key(id), &serde_json::to_string(&links)?)?;
        }
        Ok(())
    }

    fn dependency_display(&self, edge: &Edge) -> String {
        let label = edge.label();
        let title = self.db.idea(&edge.producer).ok().flatten()
            .map(|idea| idea.title.split_whitespace().collect::<Vec<_>>().join(" "))
            .unwrap_or_default();
        let title: String = title.chars().take(100).collect();
        if title.is_empty() { label } else { format!("{title} · {label}") }
    }

    fn check_edge_owner(&self, e: &Edge) -> Result<()> {
        let row = self.db.backlog_item(e.queue)?.context("workflow removed")?;
        ensure!(
            row.idea_id.as_ref() == Some(&e.producer),
            "workflow replaced"
        );
        ensure!(
            row.status != BacklogStatus::Skipped
                && (e.task.is_some() || row.status != BacklogStatus::Failed),
            "producer needs recovery"
        );
        self.ensure_open_workflow(&e.producer)?;
        ensure!(
            !self.db.manually_paused(&e.producer, None)?,
            "producer paused"
        );
        Ok(())
    }

    fn resolve_edge(&self, e: &Edge, consumer: Option<(&str, &str)>) -> Result<String> {
        self.check_edge_owner(e)?;
        if let Some(t) = &e.task {
            qa_hold::require_clear(&self.db.tasks(&e.producer)?)?;
            if e.source && !e.signal {
                if let Some((id, task)) = consumer {
                    if let Some(pin) = self.prepared_source(&e.producer, t, id, task, &e.label())? {
                        return Ok(pin);
                    }
                }
            }
            if e.source {
                ensure!(self.execution_plan(&e.producer)?.is_some(), "Source input requires an approved execution plan");
            }
            return self.task_input(&e.producer, t);
        }
        let Some(oid) = self.main_merge_commit(&e.producer) else {
            qa_hold::require_clear(&self.db.tasks(&e.producer)?)?;
            anyhow::bail!("awaiting verified project merge");
        };
        // Applied merges keep the original QA summary as history. Its hold
        // was handled at integration time. Check the applied commit below.
        let repo = Repository::open(&self.paths.root)?;
        let head = repo.head()?.peel_to_commit()?.id();
        let pin: Oid = oid.parse()?;
        ensure!(
            pin == head || repo.graph_descendant_of(head, pin)?,
            "not in the current project"
        );
        Ok(oid)
    }
    pub(super) fn cross_inputs(&self, id: &str, task: &str) -> Result<Pins> {
        let mut pins = Pins::new();
        let mut waits = vec![];
        for edge in self.task_links(id)?.get(task).into_iter().flatten() {
            match self.resolve_edge(edge, Some((id, task))) {
                Ok(sha) => {
                    pins.insert(edge.label(), sha);
                }
                Err(e) => waits.push(format!(
                    "{} ({})",
                    self.dependency_display(edge),
                    e.to_string().chars().take(78).collect::<String>()
                )),
            }
        }
        ensure!(waits.is_empty(), "{}", waits.join(", "));
        if let Some(raw) = self.db.meta_get(&receipt(id, task))? {
            let old: Pins = serde_json::from_str(&raw)?;
            ensure!(
                old.iter().all(|(k, v)| pins.get(k) == Some(v))
                    && self
                        .task_links(id)?
                        .get(task)
                        .into_iter()
                        .flatten()
                        .filter(|e| !e.signal)
                        .all(|e| old.contains_key(&e.label())),
                "updated prerequisite. Review the saved input revisions before continuing"
            );
        }
        Ok(pins)
    }
    pub(super) fn bind_snapshot_sources(&self, id: &str, task: &str, actual: &Pins) -> Result<()> {
        let links = self.task_links(id)?;
        if !links.get(task).is_some_and(|v| v.iter().any(|e| e.source)) {
            return Ok(());
        }
        let pins = self.check_live_inputs(id, task)?;
        if actual.iter().any(|(label, sha)| pins.get(label) != Some(sha)) {
            return Err(InputChanged("producer changed while building the source checkout".into()).into());
        }
        self.db.meta_set(&receipt(id, task), &serde_json::to_string(&pins)?)
    }

    // Traverse the actual recorded pins, not every task in every related
    // workflow. An invalidated source cannot ride through a sealed intermediary.
    pub(super) fn check_source_lineage(&self, id: &str, task: &str, pins: &Pins) -> Result<()> {
        let mut stack = vec![(id.to_owned(), task.to_owned(), pins.clone())];
        let mut seen = HashSet::new();
        while let Some((idea, name, inputs)) = stack.pop() {
            if !seen.insert((idea.clone(), name.clone())) { continue; }
            let links = self.task_links(&idea)?;
            if !links.values().flatten().any(|e| e.source) { continue; }
            for edge in links.get(&name).into_iter().flatten().filter(|e| e.source) {
                self.check_edge_owner(edge)?;
                let t = edge.task.as_deref().context("Source task missing")?;
                let current = self.direct_task_input(&edge.producer, t)?;
                ensure!(inputs.get(&edge.label()) == Some(&current),
                    "Source {} changed. Revalidate {name}.", edge.label());
                if let Some(delivery) = self.delivery(&edge.producer, t)? {
                    stack.push((edge.producer.clone(), t.to_owned(), delivery.predecessors().clone()));
                }
            }
            let dag = self.load_dag(&idea)?;
            for dep in &dag.get(&name).context("Missing source consumer")?.deps {
                let delivery = self.delivery(&idea, dep)?.context("Missing local source")?;
                ensure!(dag.get(dep).is_some_and(|n| n.status == TaskStatus::Done)
                    && !self.db.manually_paused(&idea, Some(dep))?
                    && inputs.get(dep) == Some(&delivery.commit), "Local source {dep} changed");
                stack.push((idea.clone(), dep.clone(), delivery.predecessors().clone()));
            }
        }
        Ok(())
    }

    // A consumer may write concurrently, but cannot seal, supply another
    // workflow or take an Editor slot before its own source inputs pass.
    fn sources_ready(&self, id: &str, task: &str, snapshot: &Pins) -> Result<bool> {
        let links = self.task_links(id)?;
        let mut ready = true;
        for e in links.get(task).into_iter().flatten().filter(|e| e.source) {
            let label = e.label();
            let pin = snapshot.get(&label).context("Missing source in the checkout receipt")?;
            let current = self.resolve_edge(e, Some((id, task)))?;
            ensure!(&current == pin, "{label} changed. Preserve the checkout and revalidate this task.");
            if self.resolve_edge(e, None).as_ref().ok() != Some(pin) {
                ready = false;
            }
        }
        if ready {
            self.check_source_lineage(id, task, snapshot)?;
        }
        Ok(ready)
    }

    pub(super) fn require_source_deliveries(&self, id: &str, task: &str, snapshot: &Pins) -> Result<()> {
        match self.sources_ready(id, task, snapshot) {
            Ok(true) => Ok(()),
            Ok(false) => Err(InputChanged("source verification".into()).into()),
            Err(err) => Err(InputChanged(err.to_string()).into()),
        }
    }

    pub(super) async fn await_source_deliveries(&self, id: &str, task: &str, snapshot: &Pins) -> Result<()> {
        let mut announced = false;
        loop {
            let notified = self.wake.notified();
            match self.sources_ready(id, task, snapshot) {
                Ok(true) => return Ok(()),
                Err(err) => return Err(InputChanged(err.to_string()).into()),
                Ok(false) => {}
            }
            if self.shutting_down.load(std::sync::atomic::Ordering::Acquire)
                || self.db.manually_paused(id, Some(task))? || self.ensure_open_workflow(id).is_err() {
                return Err(InputChanged("workflow paused during source verification".into()).into());
            }
            if !announced {
                self.log(Level::Info, "scheduler", format!("{id}/{task} saved. Waiting for the pinned source to finish verification."));
                announced = true;
            }
            tokio::select! {
                _ = notified => {},
                _ = tokio::time::sleep(Duration::from_secs(2)) => {},
            }
        }
    }

    pub(super) fn require_local_delivery(&self, id: &str, dep: &str) -> Result<()> {
        self.delivery(id, dep)?.with_context(|| format!("Missing verified output from {dep}"))?;
        Ok(())
    }

    pub(super) fn require_local_deliveries(&self, id: &str, deps: &[String]) -> Result<()> {
        if deps.is_empty() || self.execution_plan(id)?.is_none() {
            return Ok(());
        }
        for dep in deps {
            self.require_local_delivery(id, dep)?;
        }
        Ok(())
    }

    pub(super) fn input_wait(&self, id: &str, task: &str) -> Option<String> {
        self.cross_inputs(id, task)
            .err()
            .map(|e| format!("Waiting for {e}"))
    }
    pub(super) fn attach_inputs(
        &self,
        id: &str,
        task: &str,
        wt: &Path,
        legacy: bool,
        checked_out: bool,
    ) -> Result<Vec<String>> {
        let pins = self.check_live_inputs(id, task)?;
        if pins.is_empty() {
            return Ok(vec![]);
        }
        if legacy && checked_out {
            let _guard = self.checkout_lock.lock();
            let r = Repository::open(wt)?;
            ensure!(
                r.is_worktree()
                    && r.commondir().canonicalize()?
                        == Repository::open(&self.paths.root)?
                            .commondir()
                            .canonicalize()?,
                "Unexpected task repository"
            );
            let head = r.head()?;
            let branch = head.shorthand().context("Missing checkout branch")?;
            let mut next = head.peel_to_commit()?;
            let start = next.id();
            let sig = git2::Signature::now("MAGS", "studio@localhost")?;
            let mut prior = format!("checkout@{}", &start.to_string()[..12]);
            for (label, sha) in &self.source_pins(id, task)? {
                let input = r.find_commit(sha.parse()?)?;
                if next.id() == input.id() || r.graph_descendant_of(next.id(), input.id())? {
                    continue;
                }
                let mut index = r.merge_commits(&next, &input, None)?;
                if index.has_conflicts() {
                    let allow = self.can_automate().is_ok_and(|p| p.auto_resolve_conflicts);
                    worktree::prepare_input(wt, &r, &mut index, &next, &input, allow,
                        (task, label, &prior))?;
                }
                prior = format!("{label}@{}, {prior}", &input.id().to_string()[..12]);
                let tree = r.find_tree(index.write_tree_to(&r)?)?;
                let oid = r.commit(
                    None,
                    &sig,
                    &sig,
                    &format!("Verified input {label} for {task}"),
                    &tree,
                    &[&next, &input],
                )?;
                next = r.find_commit(oid)?;
            }
            if start != next.id() {
                ensure!(
                    self.cross_inputs(id, task)? == pins,
                    "Producer changed during preparation"
                );
                super::evidence::advance(wt, branch, &start.to_string(), &next.id().to_string())?;
            }
        }
        self.db
            .meta_set(&receipt(id, task), &serde_json::to_string(&pins)?)?;
        let links = self.task_links(id)?;
        let edges = links.get(task).context("Missing task inputs")?;
        Ok(pins.into_iter().map(|(tag,sha)|{
            let usage=if edges.iter().any(|e|e.signal && e.label()==tag){
                "Read-only contract. Use git show at this revision to compare the owner's fields, layout and tests. Preserve both owners' requirements. Do not import the competing implementation. Report any incompatible behavior before publication."
            }else{
                "Use this exact input revision. Preserve the producer's ownership."
            };
            if edges.iter().any(|e| e.source && e.label() == tag) {
                format!("Source input {tag} pinned at {sha}. Verification may still be running. Work only in your declared scope. Delivery waits for this exact revision to pass. Do not merge branches.")
            } else {
                format!("Verified prerequisite {tag} at {sha}. {usage} Do not merge branches. Reuse completed checks and assets.")
            }
        }).collect())
    }
    pub(super) fn require_cross_merges(&self, id: &str) -> Result<()> {
        let links = self.task_links(id)?;
        if links.is_empty() {
            return Ok(());
        }
        let r = Repository::open(&self.paths.root)?;
        let head = r.head()?.peel_to_commit()?.id();
        for (task, edges) in links {
            ensure!(
                self.db.meta_get(&receipt(id, &task))?.is_some(),
                "Missing input receipt for {task}"
            );
            let pins = self.cross_inputs(id, &task)?;
            if edges.iter().any(|edge| edge.source) {
                let out = self.delivery(id, &task)?.context("Missing source consumer delivery")?;
                self.require_source_deliveries(id, &task, out.predecessors())?;
                ensure!(edges.iter().filter(|e| e.source).all(|e| out.predecessors().get(&e.label()) == pins.get(&e.label())),
                    "Checkout and source receipts disagree");
            }
            ensure!(
                self.db.meta_get(&receipt(id, &task))?.as_deref()
                    == Some(&serde_json::to_string(&pins)?),
                "Stale prerequisite receipt"
            );
            for edge in edges {
                let merged: Oid = self
                    .main_merge_commit(&edge.producer)
                    .with_context(|| format!("Waiting for project merge of {}", self.dependency_display(&edge)))?
                    .parse()?;
                let input: Oid = pins[&edge.label()].parse()?;
                ensure!(
                    (merged == head || r.graph_descendant_of(head, merged)?)
                        && (input == merged || r.graph_descendant_of(merged, input)?),
                    "{} changed. Recheck the producer.",
                    edge.label()
                );
            }
        }
        Ok(())
    }

    pub(super) fn recover_task_inputs(self: &Arc<Self>, items: &[BacklogItem]) -> Result<()> {
        if !items.iter().any(|b| b.status == BacklogStatus::Failed) {
            return Ok(());
        }
        let Some(folder) = crate::config::studio_config_dir() else {
            return Ok(());
        };
        let path = folder.join("task-input-recovery.json");
        if !path.try_exists()? {
            return Ok(());
        }
        let requests: Vec<Repair> = serde_json::from_slice(&std::fs::read(path)?)?;
        self.install_repairs(items, requests)
    }
    fn install_repairs(
        self: &Arc<Self>,
        items: &[BacklogItem],
        requests: Vec<Repair>,
    ) -> Result<()> {
        for req in requests {
            if req.root != self.paths.root
                || !items.iter().any(|b| {
                    b.id == req.queue
                        && b.status == BacklogStatus::Failed
                        && b.idea_id.as_ref() == Some(&req.idea)
                })
            {
                continue;
            }
            let id = req.idea.as_str();
            if self.executing.lock().contains(id)
                || self.running.lock().iter().any(|(i, _)| i == id)
                || self.budget.blocks_idea(id)
                || self.ensure_open_workflow(id).is_err()
            {
                continue;
            }
            if self.check_declared_dependencies(id).is_err() {
                continue;
            }
            let incident = format!("incident:{id}/{}", req.failed_task);
            if self.db.meta_get(&incident)?.as_ref() != Some(&req.incident) {
                continue;
            }
            let bp = self
                .db
                .idea(id)?
                .and_then(|r| r.blueprint)
                .context("Unknown recovery blueprint")?;
            let nodes = self.db.tasks(id)?;
            let Some((_, _, Some(summary))) = nodes
                .iter()
                .find(|(n, _, _)| n.id == req.failed_task && n.status == TaskStatus::Failed)
            else {
                continue;
            };
            ensure!(
                req.inputs.contains_key(&req.failed_task)
                    && req
                        .inputs
                        .keys()
                        .all(|k| nodes.iter().any(|(n, _, _)| &n.id == k
                            && matches!(n.status, TaskStatus::Failed | TaskStatus::Cancelled))),
                "Repair may only target unfinished descendants"
            );
            let links = self.resolve_links(id, &bp, &req.inputs)?;
            ensure!(
                links
                    .values()
                    .flatten()
                    .all(|e| req.producers.get(&e.queue) == Some(&e.producer)),
                "Changed producer identity"
            );
            if !self.task_links(id)?.is_empty() {
                continue;
            }
            let raw = serde_json::to_string(&links)?;
            if self.db.claim_recovered_with_inputs(
                id,
                &[(req.failed_task.clone(), summary.clone())],
                req.queue,
                &req.incident,
                Some((&incident, &raw)),
            )? {
                self.emit(StudioEvent::BacklogChanged);
                self.toast(
                    "Waiting for prerequisites",
                    &format!(
                        "#{} · {}",
                        req.queue,
                        req.inputs[&req.failed_task].join(", ")
                    ),
                );
                tokio::spawn(self.clone().execute(req.idea));
                self.wake.notify_waiters();
            }
        }
        Ok(())
    }
}

impl Studio {
    // A late request can wait for a named, approved producer. It is a read-only
    // handoff, never a grant to merge new code into a partially edited checkout.
    pub(super) fn source_pins(&self, id: &str, task: &str) -> Result<Pins> {
        let mut pins = self.check_live_inputs(id, task)?;
        if !pins.is_empty() {
            for e in self
                .task_links(id)?
                .get(task)
                .into_iter()
                .flatten()
                .filter(|e| e.signal)
            {
                pins.remove(&e.label());
            }
        }
        Ok(pins)
    }

    pub(super) fn park_input_request(
        &self,
        id: &str,
        task: &str,
        reason: &str,
        report: &str,
    ) -> Result<bool> {
        let Some(spec) = reason.trim().strip_prefix("WAIT_FOR:") else {
            return Ok(false);
        };
        if !self.can_automate().is_ok_and(|p| !p.stop_on_failure) {
            return Ok(false);
        }
        let _guard = self.checkout_lock.lock();
        let bp = self
            .db
            .idea(id)?
            .and_then(|i| i.blueprint)
            .context("Missing approved plan")?;
        let n = bp
            .tasks
            .iter()
            .find(|n| n.id == task)
            .context("Missing approved task")?;
        let refs = spec
            .split(',')
            .map(|s| s.trim().to_string())
            .collect::<Vec<_>>();
        if refs.len() > 16 || refs.iter().any(|r| !r.contains('/')) {
            return Ok(false);
        }
        let Ok(mut requested) =
            self.resolve_links(id, &bp, &BTreeMap::from([(task.to_owned(), refs)]))
        else {
            return Ok(false);
        };
        let mut links = self.task_links(id)?;
        let original = self.db.meta_get(&key(id))?;
        let group = links.entry(task.to_string()).or_default();
        let before = group.len();
        for mut e in requested.remove(task).unwrap_or_default() {
            if group.iter().any(|p| p.label() == e.label()) {
                continue;
            }
            // No fuzzy name matching or untrusted lookup of unrelated work.
            if !Regex::new(&format!(r"#{}\b", e.queue))?.is_match(&n.detail) {
                return Ok(false);
            }
            if self
                .db
                .idea(&e.producer)?
                .is_none_or(|p| p.gate != GateState::Approved)
            {
                return Ok(false);
            }
            e.signal = true;
            e.source = false;
            group.push(e);
        }
        if before == group.len() || group.len() > 64 {
            return Ok(false);
        }
        let labels = group
            .iter()
            .map(|e| self.dependency_display(e))
            .collect::<Vec<_>>()
            .join(", ");
        self.check_task_cycles(id, &bp, &links)?;
        let raw = serde_json::to_string(&links)?;
        let text = format!(
            "Waiting for {labels}. Checkpoint saved.\n{}",
            tail(report, 1500)
        );
        let parked=self.db.with(|c|{
            let tx=c.unchecked_transaction()?;
            let updated=tx.execute("UPDATE tasks SET status='pending',summary=?3,updated_ms=?4 WHERE idea_id=?1 AND task_id=?2 AND status='running'
            AND (SELECT value FROM meta WHERE key=?5) IS ?6
            AND NOT EXISTS(SELECT 1 FROM meta WHERE key IN ('mags-pause:'||?1,'mags-pause:'||?1||'/'||?2,'mags-cancelled:'||?1,'mags-deleted:'||?1,'discarded:'||?1))",
                rusqlite::params![id,task,text,crate::db::now_ms(),key(id),original])?;
            if updated==1{
                tx.execute("INSERT OR REPLACE INTO meta(key,value) VALUES(?1,?2)",rusqlite::params![key(id),raw])?;
                tx.execute("INSERT OR REPLACE INTO meta(key,value) VALUES(?1,'1')",[format!("mags-continue:{id}/{task}")])?;
            }
            tx.commit()?;
            Ok(updated==1)
        })?;
        if parked {
            self.emit(StudioEvent::Task {
                idea: id.into(),
                task: task.into(),
                status: TaskStatus::Pending,
            });
            self.toast(
                "Task waiting for prerequisites",
                &format!("{task} · {labels}"),
            );
        }
        Ok(parked)
    }

    pub(super) fn workflow_task_catalog(&self, id: &str, source: &str) -> Result<String> {
        let mut out = String::new();
        for reference in Regex::new(r"#([0-9]+)\b")?.captures_iter(source).take(24) {
            let Ok(q) = reference[1].parse::<i64>() else {
                continue;
            };
            let Some(i) = self.db.backlog_item(q)?.and_then(|b| b.idea_id) else {
                continue;
            };
            if i == id {
                continue;
            }
            let Some(bp) = self.db.idea(&i)?.and_then(|i| i.blueprint) else {
                continue;
            };
            for t in bp.tasks {
                if out.len() > 6000 {
                    return Ok(out);
                }
                out.push_str(&format!(
                    "\n#{q}/{} — {}",
                    t.id,
                    t.title.chars().take(88).collect::<String>()
                ));
            }
        }
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::blueprint::tests::sample;
    use crate::worktree::tests::init_repo;

    mod source;

    async fn fixture() -> (tempfile::TempDir, Arc<Studio>) {
        let dir = init_repo();
        let (tx, _) = crate::events::channel();
        let s = Studio::open(dir.path(), StudioConfig::default(), tx)
            .await
            .unwrap();
        for j in s.background.lock().drain(..) {
            j.abort()
        }
        let mut c = s.cfg.write();
        c.autopilot.enabled = true;
        c.autopilot.stop_on_failure = false;
        drop(c);
        (dir, s)
    }
    fn add(s: &Studio, name: &str, bp: &FeatureBlueprint) -> Result<(i64, String)> {
        let q = s.db.backlog_add(name, &[], &[], 1)?;
        let i = s.db.create_idea(name, name, "Full-Feature", None)?;
        s.db.set_blueprint(&i, bp)?;
        s.db.set_gate(&i, GateState::Approved)?;
        s.db.backlog_set_status(q, BacklogStatus::Running, Some(&i), None)?;
        s.db.upsert_tasks(&i, &bp.to_dag()?.nodes().cloned().collect::<Vec<_>>())?;
        s.worktrees.ensure_integration_branch(&i)?;
        Ok((q, i))
    }
    fn release(s: &Studio, id: &str, name: &str) -> Result<String> {
        let path = format!("Assets/_Project/Scripts/Shared/{name}.cs");
        let wt = s.worktrees.ensure(Role::UnitySystems, id)?.path;
        std::fs::create_dir_all(wt.join(&path).parent().unwrap())?;
        std::fs::write(wt.join(&path), format!("class {name} {{}}"))?;
        let pin = worktree::commit_all(&wt, "delivered")?.unwrap();
        checkpoint::create(
            &s.db,
            &wt,
            id,
            "core",
            "after Solver",
            None,
            &json!({"status":"Completed"}),
        )?;
        s.db.set_task_status(id, "core", TaskStatus::Done)?;
        std::fs::write(wt.join(&path), "unrelated sibling")?;
        worktree::commit_all(&wt, "later unrelated work")?;
        Ok(pin)
    }
    #[tokio::test]
    async fn wait_for_both_owners_but_only_materialize_the_implementation() -> Result<()> {
        let (_dir, s) = fixture().await;
        let mut producer = sample();
        producer.title = "Contract owner".into();
        let (qa, a) = add(&s, "Design the interface", &producer)?;
        let (qb, b) = add(&s, "Implementation owner", &sample())?;
        let mut bp = sample();
        let contract = format!("#{qa}/core");
        let code = format!("#{qb}/core");
        bp.tasks[0].contract.wait_for = vec![format!("read:{contract}"), code.clone()];
        let (_, id) = add(&s, "Compare", &bp)?;
        s.bind_task_links(&id, &bp)?;
        let binary = release(&s, &b, "Owner")?;
        let waiting = s.input_wait(&id, "core").unwrap();
        assert!(waiting.contains(&format!("Contract owner · {contract}")));
        let revision = release(&s, &a, "Reference")?;
        let pins = s.cross_inputs(&id, "core")?;
        assert_eq!(pins[&contract], revision);
        assert_eq!(s.source_pins(&id, "core")?, Pins::from([(code, binary)]));
        let wt = s.worktrees.ensure(Role::UnitySystems, &id)?.path;
        let prompts = s.attach_inputs(&id, "core", &wt, true, true)?;
        assert!(prompts
            .iter()
            .any(|n| n.contains("Read-only contract") && n.contains(&revision)));
        assert!(!wt
            .join("Assets/_Project/Scripts/Shared/Reference.cs")
            .exists());
        assert!(wt.join("Assets/_Project/Scripts/Shared/Owner.cs").is_file());
        assert_eq!(
            serde_json::from_str::<Pins>(&s.db.meta_get(&receipt(&id, "core"))?.unwrap())?,
            pins
        );
        assert!(s.require_cross_merges(&id).is_err());
        bp.tasks[0].contract.wait_for.push(contract);
        assert!(s.bind_task_links(&id, &bp).is_err());
        bp.tasks[0].contract.wait_for = vec![format!("read:#{qa}")];
        assert!(s.bind_task_links(&id, &bp).is_err());
        Ok(())
    }
    #[tokio::test]
    async fn two_producers_release_one_consumer_using_only_verified_snapshots() -> Result<()> {
        let (_dir, s) = fixture().await;
        let (qa, a) = add(&s, "Alpha", &sample())?;
        let (qb, b) = add(&s, "Beta", &sample())?;
        let mut bp = sample();
        bp.tasks[0].contract.wait_for = vec![format!("#{qa}/core"), format!("#{qb}/core")];
        let (_, id) = add(&s, "Consumer", &bp)?;
        s.bind_plan(&id, &bp)?;
        s.bind_task_links(&id, &bp)?;
        let wait = s.input_wait(&id, "core").unwrap();
        assert!(wait.contains(&format!("#{qa}/core")) && wait.contains(&format!("#{qb}/core")));
        assert!(s.input_wait(&id, "hook").is_none());
        let dag = s.load_dag(&id)?;
        assert!(s
            .dispatch_order(&id, &dag, vec!["core".into()], &BTreeSet::new(), false)
            .is_empty());
        assert!(s.db.decisions(&id)?["core"].contains(&format!("#{qa}/core")));
        // Independent art can still use a slot. As soon as it finishes, the
        // blocked implementation must yield the workflow slot as well.
        assert_eq!(s.active_features()?, 3);
        let mut art = dag.get("hook").unwrap().clone();
        art.status = TaskStatus::Done;
        s.db.seed_fixture_tasks(&id, &[art])?;
        assert_eq!(s.active_features()?, 2);
        let first = release(&s, &a, "First")?;
        assert!(s
            .input_wait(&id, "core")
            .unwrap()
            .contains(&format!("#{qb}/core")));
        s.db.set_task_status(&b, "core", TaskStatus::Done)?;
        assert!(
            s.input_wait(&id, "core").is_some(),
            "a missing checkpoint cannot release work"
        );
        let second = release(&s, &b, "Second")?;
        assert!(s.input_wait(&id, "core").is_none());
        let pins = s.cross_inputs(&id, "core")?;
        assert_eq!(pins[&format!("#{qa}/core")], first);
        assert_eq!(pins[&format!("#{qb}/core")], second);
        assert!(s
            .dispatch_order(&id, &dag, vec!["core".into()], &BTreeSet::new(), false)
            .contains(&"core".to_owned()));
        let wt = s.worktrees.ensure(Role::UnitySystems, &id)?.path;
        s.attach_inputs(&id, "core", &wt, true, true)?;
        for n in ["First", "Second"] {
            assert_eq!(
                std::fs::read_to_string(wt.join(format!("Assets/_Project/Scripts/Shared/{n}.cs")))?,
                format!("class {n} {{}}")
            );
        }
        assert!(s.require_upstream_merges(&id).is_err());
        s.db.meta_set(&format!("merge-blocked:{a}"), "Hold integration")?;
        assert!(s.input_wait(&id, "core").is_some());
        s.db.set_task_status(&id, "core", TaskStatus::Running)?;
        let changed = s.check_live_inputs(&id, "core").unwrap_err();
        assert!(changed.downcast_ref::<InputChanged>().is_some());
        s.park_changed_input(&id, "core", &changed.to_string())?;
        assert_eq!(
            s.load_dag(&id)?.get("core").unwrap().status,
            TaskStatus::Pending
        );
        s.db.meta_delete(&format!("merge-blocked:{a}"))?;
        assert!(s.input_wait(&id, "core").is_none());
        s.db.backlog_set_status(qa, BacklogStatus::Running, Some(&b), None)?;
        assert!(s.input_wait(&id, "core").is_some());
        Ok(())
    }
    #[tokio::test]
    async fn applied_merge_satisfies_dependency_after_a_historical_qa_hold() -> Result<()> {
        let (_dir, s) = fixture().await;
        let (queue, id) = add(&s, "Producer", &sample())?;
        s.db.set_task_status(&id, "qa", TaskStatus::Done)?;
        s.db.set_task_summary(&id, "qa", "QA result: failed")?;
        let edge = Edge { queue, producer: id.clone(), task: None, signal: false, source: false };

        assert!(s.resolve_edge(&edge, None).unwrap_err().to_string().contains("QA held"));
        let repo = Repository::open(&s.paths.root)?;
        let head = repo.head()?.peel_to_commit()?.id().to_string();
        let key = format!("main-merge:{id}");
        s.db.meta_set(&key, &json!({"commit": "1111111111111111111111111111111111111111"}).to_string())?;
        assert!(s.resolve_edge(&edge, None).is_err());
        s.db.meta_set(&key, &json!({"commit": head}).to_string())?;
        assert_eq!(s.resolve_edge(&edge, None)?, head);
        let task_edge = Edge { task: Some("core".into()), ..edge.clone() };
        assert!(s.resolve_edge(&task_edge, None).unwrap_err().to_string().contains("QA held"));
        s.db.meta_set(&format!("main-merge-undone:{id}"), "1")?;
        assert!(s.resolve_edge(&edge, None).is_err());
        Ok(())
    }

    #[tokio::test]
    async fn discovery_parks_once_preserves_attempts_and_rejects_cycles() -> Result<()> {
        let (_d, s) = fixture().await;
        let (q, a) = add(&s, "Producer", &sample())?;
        let mut bp = sample();
        bp.tasks[0].detail = format!("Use the released #{q} contract");
        let (qc, c) = add(&s, "Consumer", &bp)?;
        s.db.set_task_status(&c, "core", TaskStatus::Running)?;
        let reason = format!("WAIT_FOR: #{q}/core");
        assert!(!s.park_input_request(&c, "core", "WAIT_FOR: #99999/core", "")?);
        assert!(!s.park_input_request(&c, "core", "Compilation failed", "")?);
        assert!(s.park_input_request(&c, "core", &reason, "saved evidence")?);
        assert!(!s.park_input_request(&c, "core", &reason, "duplicate")?);
        let dag = s.load_dag(&c)?;
        assert_eq!(dag.get("core").unwrap().status, TaskStatus::Pending);
        assert_eq!(dag.get("core").unwrap().attempts, 0);
        assert!(dag.nodes().all(|n| n.status != TaskStatus::Cancelled));
        assert!(s.input_wait(&c, "core").is_some());
        let mut reverse = sample();
        reverse.tasks[0].contract.wait_for = vec![format!("#{qc}/core")];
        assert!(s
            .bind_task_links(&a, &reverse)
            .unwrap_err()
            .to_string()
            .contains("cycle"));
        release(&s, &a, "Stable")?;
        assert!(s.input_wait(&c, "core").is_none());
        assert!(s.source_pins(&c, "core")?.is_empty());
        assert_eq!(s.cross_inputs(&c, "core")?.len(), 1);
        Ok(())
    }
    #[tokio::test]
    async fn incident_recovery_is_atomic_and_preserves_independent_results() -> Result<()> {
        let (_d, s) = fixture().await;
        let (q, i) = add(&s, "Consumer", &sample())?;
        s.db.backlog_set_status(q, BacklogStatus::Failed, Some(&i), Some("blocked"))?;
        for (n, st) in [
            ("core", TaskStatus::Failed),
            ("hook", TaskStatus::Done),
            ("wire", TaskStatus::Cancelled),
            ("qa", TaskStatus::Cancelled),
        ] {
            s.db.set_task_status(&i, n, st)?;
        }
        let incident = format!("incident:{i}/core");
        s.db.meta_set(&incident, "current")?;
        let claim = |stamp: &str| {
            s.db.claim_recovered_with_inputs(
                &i,
                &[("core".into(), String::new())],
                q,
                stamp,
                Some((&incident, "{}")),
            )
        };
        assert!(!claim("stale")?);
        let hold = format!("mags-pause:{i}");
        s.db.meta_set(&hold, "1")?;
        assert!(!claim("current")?);
        assert!(s.db.meta_get(&key(&i))?.is_none());
        s.db.meta_delete(&hold)?;
        assert!(claim("current")?);
        assert!(!claim("current")?);
        let dag = s.load_dag(&i)?;
        assert_eq!(dag.get("hook").unwrap().status, TaskStatus::Done);
        for id in ["core", "wire", "qa"] {
            assert_eq!(dag.get(id).unwrap().status, TaskStatus::Pending);
        }
        Ok(())
    }
    // Optional replay against exported, read-only card fixtures. No project
    // database, providers, editor or worker service is opened.
    #[tokio::test]
    async fn recovery_replays_existing_cards_and_preserves_ready_work() -> Result<()> {
        let Some(folder) = std::env::var_os("MAGS_RECOVERY_FIXTURES").map(PathBuf::from) else {
            return Ok(());
        };
        let (_d, s) = fixture().await;
        let cards: Vec<Value> =
            serde_json::from_slice(&std::fs::read(folder.join("fixtures.json"))?)?;
        let mut reqs: Vec<Repair> =
            serde_json::from_slice(&std::fs::read(folder.join("repair.json"))?)?;
        let req = &mut reqs[0];
        let mut mapping = BTreeMap::new();
        for card in cards {
            let bp: FeatureBlueprint = serde_json::from_value(card["blueprint"].clone())?;
            let (q, i) = add(&s, &bp.title, &bp)?;
            let old = card["queue"].as_i64().unwrap();
            mapping.insert(old, (q, i.clone()));
            for t in card["tasks"].as_array().unwrap() {
                let status = serde_json::from_value(t["status"].clone())?;
                s.db.set_task_status(&i, t["id"].as_str().unwrap(), status)?;
            }
        }
        req.root = s.paths.root.clone();
        (req.queue, req.idea) = mapping[&req.queue].clone();
        req.producers = req.producers.keys().map(|q| mapping[q].clone()).collect();
        for input in req.inputs.values_mut().flatten() {
            let prefix = if input.starts_with("read:") {
                "read:"
            } else {
                ""
            };
            let input_id = &input[prefix.len() + 1..];
            let (q, suffix) = input_id
                .split_once('/')
                .map_or((input_id, String::new()), |(q, t)| (q, format!("/{t}")));
            *input = format!("{prefix}#{}{suffix}", mapping[&q.parse::<i64>()?].0);
        }
        let id = req.idea.clone();
        let task = req.failed_task.clone();
        let labels = req.inputs[&task].clone();
        s.db.set_task_summary(&id, &task, "original saved checkpoint")?;
        s.db.meta_set(&format!("incident:{id}/{task}"), &req.incident)?;
        s.db.backlog_set_status(req.queue, BacklogStatus::Failed, Some(&id), Some("waiting"))?;
        let count = s.active_features()?;
        let before = s.db.backlog_items()?;
        let blocked = s.input_wait(&id, &task);
        assert!(blocked.is_none());
        s.install_repairs(&before, reqs)?;
        let why = s.input_wait(&id, &task).unwrap();
        assert!(labels
            .iter()
            .all(|tag| why.contains(tag.trim_start_matches("read:"))));
        let rows = s.db.tasks(&id)?;
        assert!(rows.iter().all(|(n, _, _)| n.status == TaskStatus::Pending));
        assert_eq!(
            rows.iter()
                .find(|(n, _, _)| n.id == task)
                .unwrap()
                .2
                .as_deref(),
            Some("original saved checkpoint")
        );
        assert_eq!(count, s.active_features()?);
        let dag = s.load_dag(&id)?;
        assert!(s
            .dispatch_order(&id, &dag, vec![task.clone()], &BTreeSet::new(), false)
            .is_empty());
        println!(
            "Recovered {} tasks. No worker reserved. {}",
            rows.len(),
            s.db.decisions(&id)?[&task]
        );
        Ok(())
    }
}

impl Studio {
    pub(super) fn cross_project_links(&self, id: &str) -> Result<Vec<crate::coordination::Link>> {
        use crate::coordination::{Link, Requirement};
        let mut result = vec![];
        for (consumer, edges) in self.task_links(id)? {
            for e in edges {
                let (producer, kind) = match e.task {
                    Some(t) => (format!("{}/{t}", e.producer), Requirement::Contract),
                    None => (e.producer, Requirement::Integration),
                };
                result.push(Link {
                    consumer: format!("{id}/{consumer}"),
                    producer,
                    kind,
                });
            }
        }
        Ok(result)
    }
}
