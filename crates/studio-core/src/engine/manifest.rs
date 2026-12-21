//! Approved plans and exact delivery receipts. Metadata is local to the
//! harness. Workers cannot add dependencies through their final response.
mod rehearsal;
mod retained;
mod evidence_retry;
mod inbox;
pub(super) use inbox::requested as inbox_handoff;
mod repair_draft;
#[cfg(test)]
pub(super) use repair_draft::draft as review_repair_fixture;
mod continuity;
pub(crate) use continuity::{can_reconcile, capture_legacy_cards, check_completion, is_bound};
pub(super) use continuity::HOLD as PLAN_HOLD;
pub(super) use continuity::owners::REVIEW as OWNER_REVIEW;
mod dispatch_context;
pub(super) use dispatch_context::{DispatchHold, Frozen};
mod overlap;
mod typed;
mod prepared;
pub(super) use prepared::{Preparing, SourceLease};
use super::*;
use crate::{dag::TaskNode, db::ReviewItem};
use anyhow::ensure;
use git2::{Oid, Repository};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use worktree::git;

mod inspect;

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(tag = "mode", rename_all = "kebab-case", deny_unknown_fields)]
enum Fallback {
    Optional,
    ApprovedPlaceholder {
        path: String,
        sha256: String,
        importer_sha256: String,
    },
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub(super) struct Plan {
    base: String,
    revision: String,
    // Read only from the committed project before execution, never model output.
    fallbacks: BTreeMap<String, Fallback>,
}
pub(crate) fn output_reference(id: &str, task: &str, commit: &str) -> Result<String> {
    Ok(format!("refs/mags/outputs/{}", planning::digest(&(id, task, commit))?))
}

impl Plan {
    pub(super) fn matches_start(&self, base: &str, revision: &str) -> bool {
        self.base == base && self.revision == revision
    }
}
#[derive(Debug, Serialize, Deserialize, PartialEq)]
struct Input {
    plan: Plan,
    task: String,
    role: Role,
    predecessors: BTreeMap<String, String>,
    assets: BTreeMap<String, Value>,
    snapshot: String,
    #[serde(default,skip_serializing_if="Option::is_none")]
    retained: Option<crate::db::retained::RetainedSource>,
    scope: blueprint::TaskContract,
    outputs: Vec<String>,
}

fn approved_task<'a>(
    bp: &'a FeatureBlueprint,
    plan: &Plan,
    task: &TaskNode,
) -> Result<&'a blueprint::BlueprintTask> {
    ensure!(
        planning::digest(bp)? == plan.revision,
        "Blueprint changed since approval. Revalidate the plan."
    );
    let spec = bp.tasks.iter().find(|t| t.id == task.id)
        .context("Task missing from approved plan")?;
    let approved = bp.to_dag()?;
    let original = approved.get(&task.id).context("Missing approved task")?;
    ensure!(
        original.deps == task.deps
            && original.role == task.role
            && original.consumes_assets == task.consumes_assets,
        "Task edges or capabilities changed since approval"
    );
    Ok(spec)
}
#[derive(Debug, Serialize, Deserialize)]
pub(super) struct Delivery {
    input: Input,
    pub commit: String,
    tree: String,
    changes: BTreeMap<String, Option<String>>,
    assets: BTreeMap<String, Value>,
    result: String,
    #[serde(default, skip_serializing_if="Option::is_none")]
    handoff: Option<inbox::Proof>,
    runs: Vec<verification::Run>,
}
impl Delivery {
    pub(super) fn isolated_audit_base(&self) -> Option<&str> {
        self.input.retained.as_ref().map(|_| self.input.snapshot.as_str())
    }
    pub(super) fn predecessors(&self) -> &BTreeMap<String, String> {
        &self.input.predecessors
    }
}
fn blob(repo: &Repository, commit: Oid, path: &str) -> Result<(String, String)> {
    use sha2::{Digest, Sha256};
    let tree = repo.find_commit(commit)?.tree()?;
    let e = tree
        .get_path(Path::new(path))
        .with_context(|| format!("Missing declared output {path}"))?;
    ensure!(
        matches!(e.filemode(), 0o100644 | 0o100755),
        "Expected a regular artifact at {path}"
    );
    let b = repo.find_blob(e.id())?;
    ensure!(b.size() > 0, "Empty artifact {path}");
    let hash = if b
        .content()
        .starts_with(b"version https://git-lfs.github.com/spec/v1\n")
    {
        let pointer = std::str::from_utf8(b.content())?;
        let hash = pointer
            .lines()
            .find_map(|s| s.strip_prefix("oid sha256:"))
            .context("Invalid LFS pointer")?;
        ensure!(
            hash.len() == 64 && hash.bytes().all(|c| c.is_ascii_hexdigit()),
            "Invalid LFS hash"
        );
        hash.to_owned()
    } else {
        Sha256::digest(b.content())
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect()
    };
    Ok((e.id().to_string(), hash))
}
// Older workflows can legitimately hand off an imported asset outside the
// producer's staging directory. Authorize only the exact reviewed file and
// its importer at the pinned checkpoint, never its directory or siblings.
pub(super) fn reviewed_input(
    repo: &Repository, pin: Oid, r: &ReviewItem, path: &str,
) -> Result<bool> {
    let Some(dest) = r.destination.as_deref() else { return Ok(false) };
    if !matches!(r.status, ReviewStatus::Imported | ReviewStatus::Accepted)
        || (path != dest && path.strip_suffix(".meta") != Some(dest)) {
        return Ok(false);
    }
    asset(repo, pin, r)?;
    Ok(true)
}
fn asset(repo: &Repository, commit: Oid, r: &ReviewItem) -> Result<Value> {
    ensure!(
        matches!(r.status, ReviewStatus::Accepted | ReviewStatus::Imported),
        "Asset #{} has no accepted revision",
        r.id
    );
    let dest = r
        .destination
        .as_deref()
        .context("Accepted asset has no import destination")?;
    let tree = repo.find_commit(commit)?.tree()?;
    crate::review::blobs::verify(repo, &tree, dest, &r.sha256, None)
        .with_context(|| format!("Accepted asset changed: {dest}. Review the new revision."))?;
    let object = tree.get_path(Path::new(dest))?.id().to_string();
    let sha = &r.sha256;
    let meta = blob(repo, commit, &format!("{dest}.meta"))?;
    // Only explicitly reviewed attachments can appear on the receipt.
    let mut companions = BTreeMap::new();
    for f in crate::review::included_files(r)? {
        let path = Path::new(dest).with_file_name(&f.name);
        let path = path
            .to_str()
            .context("Invalid reviewed companion")?
            .replace('\\', "/");
        crate::review::blobs::verify(repo, &tree, &path, &f.sha256, Some(f.bytes))
            .with_context(|| format!("Reviewed companion changed: {path}"))?;
        if !path.ends_with(".meta") {
            let object = tree.get_path(Path::new(&path))?.id().to_string();
            let importer = blob(repo, commit, &format!("{path}.meta"))?;
            companions.insert(path, ((object, f.sha256), importer));
        }
    }
    Ok(
        json!({"review":r.id,"revision":r.revision,"object":object,"sha256":sha,"source":r.path,
        "destination":dest,"importer":meta,"companions":companions,"recipe":planning::digest(&r.auto_report)?}),
    )
}

fn fallback(repo: &Repository, plan: &Plan, id: &str) -> Result<Value> {
    match plan.fallbacks.get(id).with_context(|| {
        format!("Required asset {id} was rejected. A replacement needs approval.")
    })? {
        Fallback::Optional => Ok(json!({"optional":true})),
        Fallback::ApprovedPlaceholder {
            path,
            sha256,
            importer_sha256,
        } => {
            ensure!(
                path.starts_with("Assets/")
                    && blob(repo, plan.base.parse()?, path)?.1 == *sha256
                    && blob(repo, plan.base.parse()?, &format!("{path}.meta"))?.1
                        == *importer_sha256,
                "Placeholder or import settings changed for {id}"
            );
            Ok(json!({"placeholder":path,"sha256":sha256,"importer":importer_sha256}))
        }
    }
}
impl Studio {
    pub(super) fn task_doc_checkout(&self, idea: &str, node: &TaskNode) -> bool {
        use crate::coordination::admission::{approved_doc_checkout, needs_doc_checkout};
        if node.role != Role::Orchestrator {
            return false;
        }
        if matches!(self.execution_plan(idea), Ok(Some(_))) {
            if let Ok(Some(row)) = self.db.idea(idea) {
                if let Some(spec) = row.blueprint.as_ref()
                    .and_then(|bp| bp.tasks.iter().find(|task| task.id == node.id))
                {
                    return !spec.contract.read_only
                        && (approved_doc_checkout(node, &spec.contract) || needs_doc_checkout(node));
                }
            }
        }
        needs_doc_checkout(node)
    }

    pub(super) fn bind_plan(&self, id: &str, bp: &FeatureBlueprint) -> Result<()> {
        let repo = Repository::open(&self.paths.root)?;
        let original =
            repo.refname_to_id(&format!("refs/heads/{}", worktree::integration_branch(id)))?;
        let base = if let Some(prepared) = self.db.meta_get(&format!("prepared-input:{id}"))? {
            let oid = prepared.parse()?;
            ensure!(
                repo.graph_descendant_of(oid, original)?,
                "Prepared revision is not based on this project"
            );
            oid
        } else {
            original
        };
        if let Some(pin) = bp.execution_base() {
            // A linked repair starts from its separately verified producer commit.
            ensure!(pin == base.to_string() || self.db.meta_get(&format!("repair-draft-link:{id}"))?.is_some(),
                "The execution checkout differs from the approved starting revision");
        }
        let revision = planning::digest(bp)?;
        let tree = repo.find_commit(base)?.tree()?;
        let fallbacks = match tree.get_path(Path::new(".gamedev-agent/asset-fallbacks.json")) {
            Ok(e) => {
                let policies: BTreeMap<String, BTreeMap<String, Fallback>> =
                    serde_json::from_slice(repo.find_blob(e.id())?.content())?;
                policies.get(id).cloned().unwrap_or_default()
            }
            Err(e) if e.code() == git2::ErrorCode::NotFound => BTreeMap::new(),
            Err(e) => return Err(e.into()),
        };
        let plan = Plan {
            base: base.to_string(),
            revision,
            fallbacks,
        };
        for asset in plan.fallbacks.keys() {
            ensure!(
                bp.assets.iter().any(|a| a.id == *asset),
                "Unknown fallback asset"
            );
            fallback(&repo, &plan, asset)?;
        }
        continuity::bind(self, id, plan)
    }
    pub(super) fn execution_plan(&self, id: &str) -> Result<Option<Plan>> {
        continuity::read(self, id)
    }

    /// Declared assets for the current task in the approved Blueprint revision.
    /// A legacy workflow without an approved plan has no verified output links.
    pub fn declared_task_outputs(&self, idea: &str, task: &TaskNode) -> Result<Vec<String>> {
        let Some(plan) = self.execution_plan(idea)? else {
            return Ok(Vec::new());
        };
        let bp = self.db.idea(idea)?
            .filter(|row| row.gate == GateState::Approved)
            .and_then(|row| row.blueprint)
            .context("No approved Blueprint for the saved plan")?;
        Ok(approved_task(&bp, &plan, task)?.produces_assets.clone())
    }
    pub(super) fn latest_assets(&self, id: &str) -> Result<BTreeMap<String, ReviewItem>> {
        Ok(self
            .db
            .review_items(None)?
            .into_iter()
            .filter(|r| r.idea_id == id && r.status != ReviewStatus::Superseded)
            .filter_map(|r| r.asset_id.clone().map(|a| (a, r)))
            .collect())
    }
    pub(super) fn waived(&self, id: &str, asset: &str) -> Result<bool> {
        let Some(plan) = self.execution_plan(id)? else {
            return Ok(false);
        };
        if !plan.fallbacks.contains_key(asset) {
            return Ok(false);
        }
        fallback(&Repository::open(&self.paths.root)?, &plan, asset)?;
        Ok(true)
    }
    pub(super) fn delivery(&self, id: &str, task: &str) -> Result<Option<Delivery>> {
        let Some(raw) = self.db.meta_get(&format!("output-v1:{id}:{task}"))? else {
            return Ok(None);
        };
        let d: Delivery = serde_json::from_str(&raw)?;
        self.db.with(|c| Ok(inbox::verify(c, id, &d)))??;
        let repo = Repository::open(&self.paths.root)?;
        ensure!(self.retained_source(id,task)? == d.input.retained, "Delivery source receipt changed");
        ensure!(
            d.input.task == task
                && self.execution_plan(id)?.as_ref() == Some(&d.input.plan)
                && repo.find_commit(d.commit.parse()?)?.tree_id().to_string() == d.tree,
            "Invalid output receipt for {task}"
        );
        ensure!(
            repo.refname_to_id(&output_reference(id, task, &d.commit)?)?
            .to_string()
                == d.commit,
            "Output pin changed for {task}"
        );
        // A restored commit and its ref can survive even when a required Git
        // or LFS object was omitted. Preserve the seal and hold its consumers.
        let tree = repo.find_tree(d.tree.parse()?)?;
        let required: BTreeSet<_> = d.input.scope.required_files.iter().map(String::as_str)
            .chain(d.input.scope.outputs.iter().map(|output| output.path.as_str())).collect();
        for path in required {
            let entry = tree.get_path(Path::new(path))
                .with_context(|| format!("Missing required output {path}"))?;
            ensure!(matches!(entry.filemode(), 0o100644 | 0o100755),
                "Invalid required output {path}");
            let object = repo.find_blob(entry.id())
                .with_context(|| format!("Missing output bytes: {path}"))?;
            ensure!(object.size() > 0, "Empty required output {path}");
            verification::cached_lfs(repo.commondir(), object.content(), path)
                .with_context(|| format!("Unavailable required LFS output {path}"))?;
        }
        let current = self.latest_assets(id)?;
        for (a, expected) in d.assets.iter().chain(&d.input.assets) {
            let rev = current.get(a).context("Asset approval missing")?;
            let actual = if rev.status == ReviewStatus::Rejected {
                fallback(&repo, &d.input.plan, a)?
            } else {
                asset(&repo, d.commit.parse()?, rev)?
            };
            ensure!(
                &actual == expected,
                "Asset {a} changed since {task} was verified. Revalidate its consumers."
            );
        }
        Ok(Some(d))
    }

    /// Only the output of a declared producer is an authorized side parent.
    /// A role worktree is a derived rollup, never a source of new task inputs.
    pub(super) fn check_rollups(&self, id: &str) -> Result<()> {
        let Some(plan) = self.execution_plan(id)? else {
            return Ok(());
        };
        let repo = Repository::open(&self.paths.root)?;
        let tasks = self.db.tasks(id)?;
        let mut declared: BTreeMap<Role, Vec<Oid>> = BTreeMap::new();
        for (node, _, _) in &tasks {
            let d = self
                .delivery(id, &node.id)?
                .context("Missing verified delivery")?;
            for (label,sha) in self.source_pins(id,&node.id)? {
                ensure!(d.input.predecessors.get(&label)==Some(&sha),"{} used a different workflow input {label}",node.id);
            }
            for dep in &node.deps {
                let current = self.delivery(id, dep)?.context("Missing predecessor")?;
                ensure!(
                    d.input.predecessors.get(dep) == Some(&current.commit),
                    "{} used an older output of {dep}. Revalidate only its affected dependents.",
                    node.id
                );
            }
            if node.role.needs_worktree()
                || self.task_doc_checkout(id, &node)
            {
                declared
                    .entry(node.role)
                    .or_default()
                    .push(d.commit.parse()?);
            }
        }
        for (role, outputs) in declared {
            let mut tip =
                repo.refname_to_id(&format!("refs/heads/{}", worktree::role_branch(id, role)))?;
            let start = tip;
            for output in &outputs {
                ensure!(
                    start == *output || repo.graph_descendant_of(start, *output)?,
                    "Missing {role} output in role integration"
                );
            }
            while tip.to_string() != plan.base && !outputs.contains(&tip) {
                let c = repo.find_commit(tip)?;
                ensure!(c.parent_count()==2 && outputs.contains(&c.parent_id(1)?),
                    "Unverified changes in {role} rollup at {tip}. The checked task outputs were preserved.");
                tip = c.parent_id(0)?;
            }
        }
        Ok(())
    }
    pub(super) fn verify_outputs_in_tree(&self, id: &str, head: &str) -> Result<()> {
        if self.execution_plan(id)?.is_none() {
            return Ok(());
        }
        self.check_rollups(id)?;
        let repo = Repository::open(&self.paths.root)?;
        let rev = head.parse()?;
        let reviews = self.latest_assets(id)?;
        for (node, _, _) in self.db.tasks(id)? {
            let d = self
                .delivery(id, &node.id)?
                .context("Missing verified delivery")?;
            if node.role.needs_worktree()
                || self.task_doc_checkout(id, &node)
            {
                ensure!(
                    d.commit == head || repo.graph_descendant_of(rev, d.commit.parse()?)?,
                    "Candidate omitted task {}",
                    node.id
                );
            }
            self.db.with(|c| Ok(continuity::check_input(c,id,&node.id,&d.input)))??;
            d.input.scope.verify_methods(&self.db,id,&node.id)?;
            typed::verify(&repo, d.input.snapshot.parse()?, rev, d.input.scope.typed_outputs())?;
            for p in &d.input.scope.required_files {
                blob(&repo, rev, p)?;
            }
            for (key, expected) in &d.assets {
                if expected.get("review").is_some() {
                    ensure!(
                        asset(
                            &repo,
                            rev,
                            reviews.get(key).context("Missing accepted revision")?
                        )? == *expected,
                        "Candidate changes approved asset {key}"
                    );
                } else if let Some(p) = expected["placeholder"].as_str() {
                    ensure!(
                        blob(&repo, rev, p)?.1 == expected["sha256"]
                            && blob(&repo, rev, &format!("{p}.meta"))?.1 == expected["importer"],
                        "Approved placeholder for {key} changed during integration"
                    );
                }
            }
        }
        Ok(())
    }

    /// Publish only approved writes. Read-only tasks carry dependency edges
    /// through to their producers without becoming repair targets.
    pub(super) fn isolation_handoff(&self, id: &str) -> Result<Option<Value>> {
        let dag = self.load_dag(id)?;
        let mut ancestors = BTreeMap::<String, BTreeSet<String>>::new();
        let mut deliveries = Vec::new();
        let mut dependencies = BTreeMap::new();
        for task in dag.topo_order() {
            let node = dag.get(&task).context("Missing workflow task")?;
            ensure!(
                node.status == TaskStatus::Done && !self.db.manually_paused(id, Some(&task))?,
                "Task {task} is not available for isolation"
            );
            let mut parents = BTreeSet::new();
            for dep in &node.deps {
                parents.extend(ancestors.get(dep).context("Invalid dependency order")?.iter().cloned());
            }
            let delivery = self.delivery(id, &task)?.context("Missing sealed delivery")?;
            if !delivery.changes.is_empty() {
                let pin = planning::digest(&(id, &task, &delivery.commit))?;
                deliveries.push(json!({
                    "task": task,
                    "tip": { "ref": format!("refs/mags/outputs/{pin}"), "commit": delivery.commit },
                    "baseline": delivery.input.snapshot,
                    "paths": delivery.changes.keys().collect::<Vec<_>>(),
                }));
                dependencies.insert(task.clone(), parents.clone());
                parents.insert(task.clone());
            }
            ancestors.insert(task, parents);
        }
        Ok((!deliveries.is_empty() && deliveries.len() <= 32).then(|| {
            json!({ "deliveries": deliveries, "dependencies": dependencies })
        }))
    }

    /// Display recorded evidence without performing a Git audit on the UI thread.
    /// This is never a grant to merge.
    pub fn task_evidence(&self, id: &str, task: &str) -> Result<Option<Vec<String>>> {
        let Some(raw) = self.db.meta_get(&format!("output-v1:{id}:{task}"))? else {
            return Ok(None);
        };
        let d: Delivery = serde_json::from_str(&raw)?;
        ensure!(d.input.task == task, "Mismatched receipt");
        let short = |s: &str| s.chars().take(10).collect::<String>();
        let mut lines = vec![format!(
            "Input {} · plan {}",
            short(&d.input.snapshot),
            short(&d.input.plan.revision)
        )];
        for (name, rev) in &d.input.predecessors {
            lines.push(format!("Uses {name} · {}", short(rev)));
        }
        lines.push(format!(
            "Output {} · {} paths · {} assets",
            short(&d.commit),
            d.changes.len(),
            d.assets.len()
        ));
        lines.extend(d.changes.keys().take(16).cloned());
        for (name, a) in &d.assets {
            lines.push(format!(
                "Asset {name} · {}",
                a.get("revision")
                    .map(|r| format!("revision {r}"))
                    .unwrap_or_else(|| "approved fallback".into())
            ));
        }
        if d.runs.is_empty() {
            lines.push("No Unity runs recorded for this task".into());
        }
        for run in d.runs {
            lines.push(format!("{} · {}", run.stage, run.result));
        }
        Ok(Some(lines))
    }

    #[cfg(test)]
    pub(super) fn snapshot(&self, id: &str, n: &TaskNode, bp: &FeatureBlueprint, plan: Plan) -> Result<PathBuf> {
        self.prepare_dispatch(id, n, bp, plan).map(|(path, _)| path)
    }

    pub(super) fn prepare_dispatch(
        &self,
        id: &str,
        n: &TaskNode,
        bp: &FeatureBlueprint,
        plan: Plan,
    ) -> Result<(PathBuf, Frozen)> {
        ensure!(
            planning::digest(bp)? == plan.revision,
            "Blueprint changed since approval. Revalidate the plan."
        );
        let repo = Repository::open(&self.paths.root)?;
        let spec = bp
            .tasks
            .iter()
            .find(|t| t.id == n.id)
            .context("Task missing from approved plan")?;
        let approved = bp.to_dag()?;
        let original = approved.get(&n.id).context("Missing approved task")?;
        ensure!(
            original.deps == n.deps
                && original.role == n.role
                && original.title == n.title
                && original.detail == n.detail
                && original.consumes_assets == n.consumes_assets,
            "Task definition changed since approval. Revalidate this task before resuming."
        );
        let external=self.source_pins(id,&n.id)?;
        let mut predecessors = external.clone();
        let mut assets = BTreeMap::new();
        let mut handoffs = Vec::with_capacity(n.deps.len());
        for dep in &n.deps {
            if !self.db.with(|tx| dispatch_context::ready(tx, id, dep))? {
                return Err(DispatchHold(dep.clone()).into());
            }
            let out = self.delivery(id, dep)?
                .with_context(|| format!("Missing immutable output from {dep}"))?;
            let producer = approved.get(dep).context("Missing approved producer")?;
            let spec = bp.tasks.iter().find(|t| t.id==*dep).context("Missing producer contract")?;
            ensure!(out.input.role == producer.role && out.input.scope == spec.contract
                    && out.input.outputs == spec.produces_assets && out.input.plan == plan,
                "Producer {dep} changed its task contract. Revalidate its saved delivery.");
            self.check_source_lineage(id, dep, out.predecessors())
                .map_err(|_| DispatchHold(dep.clone()))?;
            predecessors.insert(dep.clone(), out.commit.clone());
            for (a, r) in &out.assets {
                if n.consumes_assets.contains(a) {
                    ensure!(spec.produces_assets.contains(a) && !assets.contains_key(a),
                        "Input {a} needs one approved producer. Revalidate {dep}.");
                    assets.insert(a.clone(), r.clone());
                }
            }
            handoffs.push((producer.clone(), out));
        }
        ensure!(
            n.consumes_assets.iter().all(|a| assets.contains_key(a)),
            "No pinned producer for required input"
        );
        let isolated = bp.tasks.len() > 1 || !n.role.needs_worktree();
        let key = format!("inputs-v1:{id}:{}", n.id);
        let previous = self.db.meta_get(&key)?;
        let old: Option<Input> = previous.as_deref().map(serde_json::from_str)
            .transpose().context("The saved task input is unreadable. Preserve this checkout and restore its input receipt.")?;
        let retained = self.retained_source(id, &n.id)?;
        let mut checkout = n.id.clone();
        let mut initial = plan.base.clone();
        let mut refreshed_review = false;
        if let Some(op) = &retained {
            ensure!(isolated && assets.is_empty() && external.is_empty(), "Unexpected isolated repair inputs");
            initial = self.retained_snapshot(op, &repo, n, &plan, &handoffs, &predecessors)?;
            checkout = op.checkout(&n.id);
            if let Some(prior) = &old {
                ensure!(prior.plan == plan && prior.scope == spec.contract && prior.task == n.id
                    && prior.role == n.role && prior.predecessors == predecessors && prior.assets == assets
                    && prior.outputs == spec.produces_assets, "Retained input contract changed");
                if prior.retained.is_none() {
                    self.check_displaced_input(op, n, prior)?;
                    refreshed_review = true;
                } else {
                    ensure!(prior.retained == retained && prior.snapshot == initial, "Retained snapshot changed");
                }
            }
        } else {
            ensure!(old.as_ref().is_none_or(|p| p.retained.is_none()), "Restore the retained source receipt before dispatch");
        }
        let info = if isolated {
            let info = self
                .worktrees
                .ensure_task_at(n.role, id, &checkout, &initial)?;
            self.db
                .meta_set(&format!("task-tree:{id}:{}", n.id), &info.name)?;
            info
        } else {
            self.worktrees.ensure(n.role, id)?
        };
        let wt = info.path;
        let r = Repository::open(&wt)?;
        ensure!(
            r.is_worktree()
                && r.head()?.shorthand()? == info.branch
                && r.commondir().canonicalize()? == repo.commondir().canonicalize()?,
            "Unexpected task checkout"
        );
        let start = r.head()?.peel_to_commit()?.id();
        let snapshot = if retained.is_some() {
            let pin = initial.parse()?;
            if old.is_none() || refreshed_review {
                ensure!(start == pin && r.state() == git2::RepositoryState::Clean
                    && git(&wt,&["status","--porcelain","--untracked-files=all"])?.is_empty(),
                    "Unexpected existing work in the new isolated checkout");
            } else {
                ensure!(start == pin || r.graph_descendant_of(start,pin)?, "Isolated checkout moved");
            }
            initial
        } else if let Some(prior) = old {
            let pin: Oid = prior.snapshot.parse()
                .context("Invalid saved task snapshot. Restore the original input receipt before resuming.")?;
            let pinned = r.find_commit(pin)
                .context("The saved task snapshot is unavailable. Restore the task checkout before resuming.")?;
            ensure!(
                prior.task == n.id && prior.role == n.role
                    && prior.scope == spec.contract && prior.outputs == spec.produces_assets
                    && plan == prior.plan
                    && assets == prior.assets,
                "Inputs changed. Preserve this checkout and replan the affected task."
            );
            let pin = if predecessors != prior.predecessors {
                let producer = super::recovery::review_producer(bp, &n.id)
                    .filter(|_| prior.predecessors.len() == 1 && predecessors.len() == 1
                        && assets.is_empty() && prior.outputs.is_empty())
                    .context("Inputs changed. Preserve this checkout and replan the affected task.")?;
                let old_tip = prior.predecessors.get(producer).context("Missing reviewed predecessor")?;
                let new_tip = predecessors.get(producer).context("Missing repaired predecessor")?;
                let repair = self.db.meta_get(&format!("review-repair-v1:{id}:{}:{old_tip}", n.id))?
                    .context("No repair request for the previously reviewed revision")?;
                let repair: serde_json::Value = serde_json::from_str(&repair)?;
                let old_commit = r.find_commit(old_tip.parse()?)?;
                let new_commit = r.find_commit(new_tip.parse()?)?;
                ensure!(
                    repair["review"] == n.id && repair["producer"] == producer
                        && repair["commit"] == *old_tip && repair["plan"] == plan.revision
                        && repair["tree"] == old_commit.tree_id().to_string()
                        && pinned.tree_id() == old_commit.tree_id()
                        && r.graph_descendant_of(new_commit.id(), old_commit.id())?,
                    "Replacement output is not a descendant of the requested repair"
                );
                let signature = new_commit.committer();
                // Deterministic so a crash after moving Git but before committing
                // the receipt can retry the exact same compare-and-swap.
                let revised = r.commit(None, &signature, &signature,
                    &format!("Review repaired input {producer} for {}", n.id),
                    &new_commit.tree()?, &[&pinned, &new_commit])?;
                ensure!(
                    (start == pin || start == revised)
                        && git(&wt, &["status", "--porcelain", "--untracked-files=all"])?.is_empty(),
                    "Reviewer checkout changed. Save its files before checking the repair."
                );
                if start != revised {
                    super::evidence::advance(&wt, &info.branch, &pin.to_string(), &revised.to_string())?;
                }
                refreshed_review = true;
                revised
            } else {
                ensure!(
                    start == pin || r.graph_descendant_of(start, pin)?,
                    "Inputs changed. Preserve this checkout and replan the affected task."
                );
                pin
            };
            for source in std::iter::once(&plan.base).chain(predecessors.values()) {
                let source = source.parse()?;
                ensure!(source == pin || r.graph_descendant_of(pin, source)?,
                    "The saved task snapshot no longer contains every approved input. Restore the original snapshot before resuming.");
            }
            pin.to_string()
        } else {
            ensure!(
                start.to_string() == plan.base
                    && git(&wt, &["status", "--porcelain", "--untracked-files=all"])?.is_empty(),
                "Unexpected preexisting work in {}. Archive it before starting a clean snapshot.",
                n.id
            );
            // Compute the entire closure without touching the task checkout.
            // A conflicting final predecessor cannot leave a partial snapshot.
            let mut next = r.find_commit(start)?;
            let sig = git2::Signature::now("MAGS", "studio@localhost")?;
            let mut prior = format!("checkout@{}", &start.to_string()[..12]);
            for dep in n.deps.iter().chain(external.keys()) {
                let predecessor = r.find_commit(predecessors[dep].parse()?)?;
                if predecessor.id() == next.id()
                    || r.graph_descendant_of(next.id(), predecessor.id())?
                {
                    continue;
                }
                let mut index = r.merge_commits(&next, &predecessor, None)?;
                if index.has_conflicts() {
                    let allow = self.can_automate().is_ok_and(|p| p.auto_resolve_conflicts);
                    worktree::prepare_input(&wt, &r, &mut index, &next, &predecessor, allow,
                        (&n.id, dep, &prior))?;
                }
                prior = format!("{dep}@{}, {prior}", &predecessor.id().to_string()[..12]);
                let tree = r.find_tree(index.write_tree_to(&r)?)?;
                let oid = r.commit(
                    None,
                    &sig,
                    &sig,
                    &format!("Pinned input {dep} for {}", n.id),
                    &tree,
                    &[&next, &predecessor],
                )?;
                next = r.find_commit(oid)?;
            }
            let sha = next.id().to_string();
            if next.id() != start {
                super::evidence::advance(&wt, &info.branch, &plan.base, &sha)?;
            }
            sha
        };
        // Check the actual composed tree too. Another dependency may have
        // replaced the same artifact or importer.
        let reviews = self.latest_assets(id)?;
        for (name, expected) in &assets {
            if expected["review"].is_number() {
                ensure!(
                    asset(
                        &r,
                        snapshot.parse()?,
                        reviews.get(name).context("Missing review")?
                    )? == *expected,
                    "Composed input changed asset {name}"
                );
            }
        }
        let input = Input {
            plan,
            task: n.id.clone(),
            role: n.role,
            predecessors,
            assets,
            snapshot,
            retained,
            scope: spec.contract.clone(),
            outputs: spec.produces_assets.clone(),
        };
        let frozen = Frozen::capture(self, id, n, input, previous, refreshed_review, handoffs, &r, info.branch)?;
        self.bind_snapshot_sources(id, &n.id, &external)?;
        Ok((wt, frozen))
    }

    /// Record the exact edit request from a read-only review. This is evidence,
    /// not authorization to reopen a completed producer or reuse an approval.
    pub(super) fn record_review_repair(&self, id: &str, review: &str, producer: &str, reason: &str) -> Result<bool> {
        if self.db.manually_paused(id, None)? || self.db.manually_paused(id, Some(review))? {
            return Ok(false);
        }
        let input_key = format!("inputs-v1:{id}:{review}");
        let Some(raw) = self.db.meta_get(&input_key)? else { return Ok(false) };
        let input: Input = serde_json::from_str(&raw)?;
        let Some(delivery) = self.delivery(id, producer)? else { return Ok(false) };
        if !input.scope.read_only || input.task != review || input.plan != delivery.input.plan
            || input.predecessors.get(producer) != Some(&delivery.commit)
        {
            return Ok(false);
        }
        let scrub = crate::doctor::Redactor::from_env(
            self.secret_env.lock().iter().map(|(_, value)| value.clone()).collect::<Vec<_>>(),
        );
        let finding: String = scrub.redact(reason).chars().take(1500).collect();
        let key = format!("review-repair-v1:{id}:{review}:{}", delivery.commit);
        let mut row = serde_json::json!({
            "review": review, "producer": producer, "commit": delivery.commit,
            "tree": delivery.tree, "plan": input.plan.revision, "finding": finding,
        });
        let summary = format!("Producer repair requested for {producer} at {}.\n\n{finding}", delivery.commit);
        let recorded = self.db.with_durable_transaction(|tx| {
            let changed = tx.execute(
                "UPDATE tasks SET status='failed',summary=?3,updated_ms=?4
                 WHERE idea_id=?1 AND task_id=?2 AND status='running'
                 AND EXISTS(SELECT 1 FROM ideas WHERE id=?1 AND gate='approved')
                 AND EXISTS(SELECT 1 FROM tasks WHERE idea_id=?1 AND task_id=?5 AND status='done')
                 AND EXISTS(SELECT 1 FROM meta WHERE key=?6 AND value=?7)
                 AND EXISTS(SELECT 1 FROM meta WHERE key='output-v1:'||?1||':'||?5
                    AND json_extract(value,'$.commit')=?8 AND json_extract(value,'$.tree')=?9)
                 AND NOT EXISTS(SELECT 1 FROM meta WHERE key IN
                    ('mags-cancelled:'||?1,'mags-deleted:'||?1,'mags-pause:'||?1,
                     'mags-pause:'||?1||'/'||?2))",
                rusqlite::params![id, review, summary, crate::db::now_ms(), producer,
                    input_key, raw, delivery.commit, delivery.tree],
            )?;
            if changed == 0 {
                return Ok(None);
            }
            // Cancel only through unstarted nodes. The transition sequence
            // proves which cancellations belong to this repair rather than
            // a manual cancellation or another failed prerequisite.
            let children = {
                let mut update = tx.prepare(
                    "WITH RECURSIVE affected(id) AS (
                        SELECT ?2
                        UNION
                        SELECT t.task_id FROM tasks t, json_each(t.deps) d JOIN affected a ON a.id=d.value
                        WHERE t.idea_id=?1 AND t.status IN ('pending','ready') AND t.attempts=0
                          AND NOT EXISTS(SELECT 1 FROM meta WHERE key='mags-pause:'||?1||'/'||t.task_id)
                     )
                     UPDATE tasks SET status='cancelled',updated_ms=?3
                     WHERE idea_id=?1 AND task_id IN(SELECT id FROM affected WHERE id<>?2)
                       AND status IN ('pending','ready') AND attempts=0
                     RETURNING task_id")?;
                let rows = update.query_map(rusqlite::params![id, review, crate::db::now_ms()], |r| r.get::<_, String>(0))?;
                rows.collect::<rusqlite::Result<Vec<_>>>()?
            };
            let mut held = BTreeMap::new();
            for task in &children {
                let sequence: i64 = tx.query_row(
                    "SELECT seq FROM workflow_events WHERE idea=?1 AND task=?2 AND kind='task' AND state='cancelled' ORDER BY seq DESC LIMIT 1",
                    rusqlite::params![id, task], |r| r.get(0))?;
                held.insert(task.clone(), sequence);
            }
            row["heldDependents"] = serde_json::json!(held);
            let review_sequence: i64 = tx.query_row(
                "SELECT seq FROM workflow_events WHERE idea=?1 AND task=?2 AND kind='task' AND state='failed' ORDER BY seq DESC LIMIT 1",
                rusqlite::params![id, review], |r| r.get(0))?;
            row["reviewFailureSequence"] = serde_json::json!(review_sequence);
            let repair = row.to_string();
            let inserted = tx.execute("INSERT OR IGNORE INTO meta(key,value) VALUES(?1,?2)",
                rusqlite::params![key, repair])?;
            if inserted != 0 {
                tx.execute("INSERT INTO meta(key,value) VALUES(?1,?2)",
                    rusqlite::params![format!("repair-draft-queued-v1:{key}"), id])?;
            }
            crate::db::durable::terminal(tx, id, review, "repair-needed", &summary, Some(&repair))?;
            Ok(Some(children))
        })?;
        let Some(children) = recorded else { return Ok(false) };
        self.emit(StudioEvent::Task { idea: id.into(), task: review.into(), status: TaskStatus::Failed });
        for child in children {
            self.emit(StudioEvent::Task { idea: id.into(), task: child, status: TaskStatus::Cancelled });
        }
        self.log(Level::Warn, "review", format!("{id}/{review}: {summary}"));
        if let Err(error) = self.stage_review_repair_draft(id, &key, &row) {
            self.log(Level::Warn, "review", format!("Saved the finding. Repair draft unavailable: {error:#}"));
        }
        Ok(true)
    }

    pub(super) async fn seal_delivery(
        &self,
        id: &str,
        n: &TaskNode,
        wt: &Path,
        summary: &str,
    ) -> Result<()> {
        let Some(plan) = self.execution_plan(id)? else {
            return self.db.finish_delivery(id, &n.id, n.status, summary, None);
        };
        let expected = git(wt, &["rev-parse", "HEAD"])?.trim().to_owned();
        let input: Input = serde_json::from_str(
            &self
                .db
                .meta_get(&format!("inputs-v1:{id}:{}", n.id))?
                .context("Missing task input receipt")?,
        )?;
        ensure!(input.plan == plan, continuity::HOLD);
        self.db.with(|c| Ok(continuity::check_input(c,id,&n.id,&input)))??;
        self.await_source_deliveries(id, &n.id, &input.predecessors).await?;
        let lease = if self.can_prepare_source(n, &input) {
            let (checked, _) = self.inspect_delivery(id, n, wt, summary, &expected, vec![])?;
            self.prepare_source(id, n, &checked)?
        } else {
            None
        };
        let runs = self.verify_with_source(id, Some(&n.id), &input.snapshot, &expected, lease.as_ref(), &mut Vec::new()).await?;
        let (d, identities) = self.inspect_delivery(id, n, wt, summary, &expected, runs)?;
        ensure!(d.input == input, "Task inputs changed during verification");
        self.require_source_deliveries(id, &n.id, &input.predecessors)?;
        let r = Repository::open(wt)?;
        let head = r.find_commit(expected.parse()?)?;
        let key = planning::digest(&(id, &n.id, &d.commit))?;
        let pin = r
            .reference(
                &format!("refs/mags/outputs/{key}"),
                head.id(),
                false,
                "verified task output",
            )
            .or_else(|e| {
                if e.code() == git2::ErrorCode::Exists {
                    r.find_reference(&format!("refs/mags/outputs/{key}"))
                } else {
                    Err(e)
                }
            })?;
        ensure!(
            pin.target() == Some(head.id()),
            "The output reference changed during delivery"
        );
        self.db.finish_with_assets(
            id,
            &n.id,
            n.status,
            summary,
            Some(&serde_json::to_string(&d)?),
            &d.input.plan.base,&identities,
        )?;
        drop(lease);
        if let Err(e)=self.rehearse(id){
            self.log(Level::Warn,"preflight",format!("Preview unavailable for {id}. Full checks remain required. {e}"));
        }
        Ok(())
    }

    fn inspect_delivery(
        &self, id: &str, n: &TaskNode, wt: &Path, summary: &str,
        expected: &str, runs: Vec<verification::Run>,
    ) -> Result<(Delivery, Vec<(String, String)>)> {
        let input: Input = serde_json::from_str(
            &self.db.meta_get(&format!("inputs-v1:{id}:{}", n.id))?
                .context("Missing task input receipt")?,
        )?;
        let r = Repository::open(wt)?;
        let head = r.head()?.peel_to_commit()?;
        ensure!(
            head.id().to_string() == expected,
            "Task advanced during validation"
        );
        let base = r.find_commit(input.snapshot.parse()?)?;
        ensure!(
            r.head()?.shorthand()? == self.task_checkout(id, n)?.1
                && r.state() == git2::RepositoryState::Clean
                && git(wt, &["status", "--porcelain", "--untracked-files=all"])?.is_empty(),
            "Save work before certifying {}",
            n.id
        );
        let mut cur = head.clone();
        while cur.id() != base.id() {
            ensure!(
                cur.parent_count() == 1,
                "Unplanned history in {}. Review the new inputs before continuing.",
                n.id
            );
            cur = cur.parent(0)?;
        }
        let mut changes = BTreeMap::new();
        let approved = self.latest_assets(id)?;
        let mut assets = BTreeMap::new();
        for a in &input.outputs {
            let review = approved
                .get(a)
                .with_context(|| format!("Missing review for {a}"))?;
            ensure!(
                review.worktree == wt && review.role == n.role,
                "Wrong producer for {a}"
            );
            assets.insert(
                a.clone(),
                if review.status == ReviewStatus::Rejected {
                    fallback(&r, &input.plan, a)?
                } else {
                    asset(&r, head.id(), review)?
                },
            );
        }
        let guard = crate::guard::WriteGuard::new(n.role, Some(id));
        let mut paths = forge::bridge_paths(&self.db, id, n.role);
        paths.extend(
            assets
                .values()
                .filter_map(|a| a["destination"].as_str().map(str::to_owned)),
        );
        for a in assets.values() {
            if let Some(files) = a["companions"].as_object() {
                paths.extend(files.keys().cloned());
            }
        }
        let mut identities=Vec::new();
        let folder_meta = |path: &str| {
            path.strip_suffix(".meta").is_some_and(|dir| {
                paths
                    .iter()
                    .any(|file| file.starts_with(&format!("{dir}/")))
            })
        };
        for delta in r
            .diff_tree_to_tree(Some(&base.tree()?), Some(&head.tree()?), None)?
            .deltas()
        {
            let file = delta.new_file();
            let path = file
                .path()
                .and_then(Path::to_str)
                .context("Unverifiable task path")?;
            ensure!(
                (n.role.needs_worktree() || self.task_doc_checkout(id, n))
                    && forge::gate_allows(&guard, id, &paths, path)
                    && (input.scope.allows(path)
                        || (delta.old_file().id().is_zero() && folder_meta(path))
                        || path.starts_with(".gamedev-agent/")
                        || paths
                            .iter()
                            .any(|p| p == path || path.strip_suffix(".meta") == Some(p))),
                "Undeclared write {path} in {}. Review scope before continuing.",
                n.id
            );
            if path.starts_with("Assets/") && path.ends_with(".meta") && !file.id().is_zero(){
                let guid=|oid:Oid|->Result<String>{
                    let meta=r.find_blob(oid)?;
                    crate::index::parse_meta_guid(std::str::from_utf8(meta.content())?)
                      .map(|s|s.to_ascii_lowercase()).with_context(||format!("Missing Unity GUID for {path}"))
                };
                let new=guid(file.id())?;
                let previous=delta.old_file().id();
                ensure!(previous.is_zero() || guid(previous)?==new,"Unity identity changed at {path}. Preserve the original GUID and migrate references separately.");
                identities.push((path.to_owned(),new));
            }
            changes.insert(
                path.to_owned(),
                (!file.id().is_zero()).then(|| file.id().to_string()),
            );
        }
        ensure!(!input.scope.read_only || (changes.is_empty() && assets.is_empty()), "Read-only handoff review changed its inputs");
        input.scope.verify_methods(&self.db,id,&n.id)?;
        typed::verify(&r, base.id(), head.id(), input.scope.typed_outputs())?;
        for path in &input.scope.required_files {
            blob(&r, head.id(), path)?;
        }
        let prepared = self
            .db
            .meta_get(&format!("prepared-input:{id}"))?
            .as_deref()
            == Some(&input.plan.base);
        let handoff = if inbox::candidate(n.role, &n.detail)
            && input.scope == blueprint::TaskContract::default()
            && !n.deps.is_empty() && input.outputs.is_empty() && n.consumes_assets.is_empty()
        {
            ensure!(head.id() == base.id() && changes.is_empty() && assets.is_empty(),
                "An inbox-only design handoff changed the checkout or added assets");
            Some(self.db.with(|c| Ok(inbox::capture(c, id, &input, summary)))??)
        } else { None };
        if input.scope.checks.iter().any(|c| c == "changed-files")
            || !prepared
                && handoff.is_none()
                && !input.scope.read_only
                && (n.role.needs_worktree()
                    || self.task_doc_checkout(id, n))
                && n.role != Role::QaTelemetry
                && assets.is_empty()
                && runs.is_empty()
        {
            ensure!(
                changes
                    .keys()
                    .any(|p| !p.starts_with(".gamedev-agent/") && !p.ends_with(".meta")),
                "{} did not produce a deliverable",
                n.id
            );
        }
        ensure!(
            prepared
                || !changes.is_empty()
                || !assets.is_empty()
                || !runs.is_empty()
                || !summary.trim().is_empty(),
            "Missing task result"
        );
        let d = Delivery {
            input,
            runs,
            commit: head.id().to_string(),
            tree: head.tree_id().to_string(),
            changes,
            assets,
            result: planning::digest(&summary)?,
            handoff,
        };
        Ok((d, identities))
    }
}

#[cfg(test)]
pub(super) use tests::{parked_hosted_workflow, parked_hosted_workflow_with_source};
#[cfg(test)]
pub(super) use tests::live_hosted_fixture::{prepare_hosted_fixture, verify_hosted_fixture, NAMED_CASE};
#[cfg(all(test, target_os = "macos"))]
pub(super) use tests::live_hosted_fixture::broker_with_timeout;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::worktree::{commit_all, tests::init_repo};
    use std::fs;
    const FILE: &str = "Assets/_Project/Scripts/A.cs";
    const EXTRA: &str = "Assets/_Project/Scripts/Extra.cs";
    pub(in crate::engine) async fn parked_hosted_workflow(
        dir: &Path, label: &str, edit_mode_test: Option<&str>,
    ) -> Result<(Arc<Studio>, String, Value)> {
        let reviewed_code = if edit_mode_test.is_some() {
            "public static class Reviewed { public static int Value() => 42; }\n"
        } else {
            "class Reviewed {}\n"
        };
        parked_hosted_workflow_with_source(dir, label, edit_mode_test, "Hosted verification", reviewed_code, None).await
    }

    pub(in crate::engine) async fn parked_hosted_workflow_with_source(
        dir: &Path, label: &str, edit_mode_test: Option<&str>, request: &str, reviewed_code: &str,
        config: Option<StudioConfig>,
    ) -> Result<(Arc<Studio>, String, Value)> {
        let (tx, _rx) = crate::events::channel();
        let mut cfg = config.unwrap_or_default();
        cfg.unity.allow_batch = false;
        let studio = Studio::open(dir, cfg, tx).await?;
        let id = studio.db.create_idea(label, request, "Full-Feature", None)?;
        let mut bp = crate::blueprint::tests::sample();
        bp.assets.clear();
        bp.test_plan.clear();
        if let Some(name) = edit_mode_test {
            bp.test_plan.push(blueprint::TestSpec {
                name: name.into(), kind: "edit-mode".into(), asserts: "The pinned implementation returns 42".into(),
            });
        }
        bp.tasks.truncate(1);
        bp.tasks[0].contract = blueprint::TaskContract {
            targets: vec![FILE.into()],
            required_files: vec![FILE.into()],
            checks: vec!["changed-files".into()],
            ..Default::default()
        };
        studio.db.set_blueprint(&id, &bp)?;
        studio.db.set_gate(&id, GateState::Approved)?;
        let dag = bp.to_dag()?;
        studio.db.save_tasks(&id, &dag.nodes().cloned().collect::<Vec<_>>(), None)?;
        studio.worktrees.ensure_integration_branch(&id)?;
        studio.bind_plan(&id, &bp)?;
        let mut task = dag.get("core").context("Missing task")?.clone();
        assert!(studio.db.reserve_task(&id, &task.id)?);
        task.status = TaskStatus::Running;
        let checkout = studio.snapshot(&id, &task, &bp, studio.execution_plan(&id)?.unwrap())?;
        fs::write(checkout.join(FILE), reviewed_code)?;
        commit_all(&checkout, "Reviewed task output")?;
        studio.seal_delivery(&id, &task, &checkout, "Ready").await?;
        let base = git(dir, &["rev-parse", "HEAD"])?;
        studio.clone().merge_queue(&id, false).await;

        let file = dir.join(".git/mags-verification").join(format!("{id}.json"));
        let raw = fs::read_to_string(&file).with_context(|| format!(
            "No hosted handoff. Merge status: {:?}", studio.db.meta_get(&format!("merge-blocked:{id}"))
        ))?;
        let result: Value = serde_json::from_str(&raw)?;
        let branch = format!("refs/heads/studio/{id}/candidate");
        assert_eq!(result["source"], branch);
        assert_eq!(result["destination"]["commit"], base.trim());
        assert_eq!(result["commit"], git(dir, &["rev-parse", &branch])?.trim());
        assert_eq!(result["stages"], if edit_mode_test.is_some() {
            serde_json::json!(["compile", "edit-mode"])
        } else {
            serde_json::json!(["compile"])
        });
        Ok((studio, id, result))
    }

    #[tokio::test]
    async fn parked_native_candidate_records_exact_workflow_handoff() -> Result<()> {
        let dir = init_repo();
        let settings = dir.path().join("ProjectSettings");
        fs::create_dir(&settings)?;
        fs::write(settings.join("ProjectVersion.txt"), "m_EditorVersion: 6000.5.10f1\n")?;
        commit_all(dir.path(), "Pin Unity project version")?;
        let (studio, id, result) = parked_hosted_workflow(dir.path(), "Receipt", None).await?;
        let plan = studio.isolation_handoff(&id)?.context("Missing isolation inputs")?;
        let delivery = &plan["deliveries"][0];
        assert_eq!(delivery["task"], "core");
        assert_eq!(delivery["paths"], json!([FILE]));
        assert_eq!(plan["dependencies"], json!({"core": []}));
        let pin = delivery["tip"]["ref"].as_str().context("Missing output ref")?;
        assert_eq!(delivery["tip"]["commit"], git(dir.path(), &["rev-parse", pin])?.trim());
        let base = git(dir.path(), &["rev-parse", "HEAD"])?;
        let file = dir.path().join(".git/mags-verification").join(format!("{id}.json"));
        let job = format!("native-{id}");
        let requests = studio.hosted_verification_requests()?;
        assert_eq!(requests[0]["job"], job);
        let mut receipt = serde_json::json!({
            "job": job, "generation": 2, "candidate": "a".repeat(64),
            "commit": result["commit"], "base": base.trim(), "tree": result["tree"],
            "inputDigest": result["inputDigest"], "evidence": "b".repeat(64),
            "attempt": "c".repeat(64), "source": "unity-native-attestation-v1",
            "checks": {"compile":{
                "kind":"unity-compile", "environment":"d".repeat(64),
                "candidate":"a".repeat(64), "commit":result["commit"],
                "artifact":"e".repeat(64), "passed":true
            }}
        });
        let mut stale = receipt.clone();
        stale["inputDigest"] = "f".repeat(64).into();
        assert!(studio.record_hosted_verification(&stale.to_string()).is_err());
        stale = receipt.clone();
        stale["checks"]["compile"]["passed"] = false.into();
        assert!(studio.record_hosted_verification(&stale.to_string()).is_err());
        let checks = std::cell::Cell::new(0);
        assert!(studio.record_hosted_verification_if(&receipt.to_string(), || {
            checks.set(checks.get()+1);
            checks.get()==1
        }).is_err());
        assert!(studio.db.meta_get(&format!("hosted-verification-receipt:{id}"))?.is_none());
        let attempts = studio.db.tasks(&id)?.into_iter()
            .map(|(task, _, _)| (task.id, task.attempts)).collect::<Vec<_>>();
        assert!(studio.record_hosted_verification(&receipt.to_string())?);
        assert!(!studio.record_hosted_verification(&receipt.to_string())?);
        assert!(studio.hosted_verification_requests()?.is_empty());
        receipt["generation"] = 1.into();
        assert!(studio.record_hosted_verification(&receipt.to_string()).is_err());
        assert_eq!(git(dir.path(), &["rev-parse", "HEAD"])?, base);
        assert!(studio.db.meta_get(&format!("merge-done:{id}"))?.is_none());
        assert!(studio.can_resume_hosted_wait(&id)?);
        studio.cfg.write().unity.allow_batch = true;
        assert!(!studio.can_resume_hosted_wait(&id)?);
        studio.cfg.write().unity.allow_batch = false;

        let pause = format!("mags-pause:{id}");
        studio.db.meta_set(&pause, "1")?;
        assert!(!studio.resume_recorded_hosted_verification().await?);
        studio.db.meta_delete(&pause)?;
        assert!(studio.resume_recorded_hosted_verification().await?);
        let proof = studio.verified(&id)?;
        assert!(proof.hosted.is_some() && proof.runs.is_empty());
        assert_eq!(proof.head, result["commit"].as_str().unwrap());
        assert_eq!(git(dir.path(), &["rev-parse", "HEAD"])?, base);
        assert!(studio.executable_wait(&id)?.is_none() && !file.exists());
        assert!(!studio.resume_recorded_hosted_verification().await?);
        assert_eq!(studio.db.tasks(&id)?.into_iter()
            .map(|(task, _, _)| (task.id, task.attempts)).collect::<Vec<_>>(), attempts);

        let proof_key = format!("hosted-verification-receipt:{id}");
        let saved = studio.db.meta_get(&proof_key)?.unwrap();
        let mut altered: Value = serde_json::from_str(&saved)?;
        altered["checks"]["compile"]["artifact"] = "9".repeat(64).into();
        studio.db.meta_set(&proof_key, &altered.to_string())?;
        assert!(!studio.has_current_proof(&id));
        studio.db.meta_set(&proof_key, &saved)?;
        assert!(studio.has_current_proof(&id));
        studio.shutdown().await;
        Ok(())
    }

    pub(super) mod live_hosted_fixture;

    #[tokio::test]
    async fn clean_read_only_review_adopts_only_a_requested_repair() -> Result<()> {
        exercise_review_repair(false, false, false).await
    }

    #[tokio::test]
    async fn verified_return_resumes_only_its_cancelled_dependents() -> Result<()> {
        exercise_review_repair(true, false, false).await
    }

    #[tokio::test]
    async fn restart_checks_an_adopted_repair_with_no_tasks_left() -> Result<()> {
        exercise_review_repair(true, true, false).await
    }

    #[tokio::test]
    async fn cloud_repair_adoption_replays_a_lost_receipt_without_restarting_the_review() -> Result<()> {
        exercise_review_repair(true, false, true).await
    }

    const REPAIR_ACCOUNT: &str = "11111111-1111-4111-8111-111111111111/22222222-2222-4222-8222-222222222222";

    fn claim_repair_fixture(s: &Studio, idea: &str, task: &str, cloud: bool) -> Result<bool> {
        if !cloud {
            return s.db.reserve_task(idea, task);
        }
        let view = s.db.scheduler_view(idea)?;
        let mut claim = DispatchIntent {
            id: uuid::Uuid::new_v4().to_string(), idea: idea.into(), task: task.into(),
            attempt: view.dag.get(task).unwrap().attempts, durable: None,
            version: crate::db::durable::version_digest(&view.version), stamp: s.db.dispatch_stamp(idea)?,
        };
        s.db.prepare_durable_dispatch(&mut claim, REPAIR_ACCOUNT)?;
        s.db.reserve_authorized(idea, task, &view.version, &claim.stamp, &claim.id, REPAIR_ACCOUNT, claim.attempt, || true)
    }

    async fn exercise_review_repair(adopt: bool, terminal: bool, cloud: bool) -> Result<()> {
        let dir = init_repo();
        let (tx, _rx) = crate::events::channel();
        let s = Studio::open(dir.path(), StudioConfig::default(), tx).await?;
        let id = s.db.create_idea("Repair", "Snapshot", "Full-Feature", None)?;
        let mut bp = crate::blueprint::tests::sample();
        bp.assets.clear();
        bp.test_plan.clear();
        bp.tasks.truncate(1);
        bp.tasks[0].contract = blueprint::TaskContract {
            targets: vec![FILE.into()],
            required_files: vec![FILE.into()],
            checks: vec!["changed-files".into()],
            ..Default::default()
        };
        let mut review = bp.tasks[0].clone();
        review.id = "review-core".into();
        review.deps = vec!["core".into()];
        review.contract = blueprint::TaskContract { read_only: true, ..Default::default() };
        let mut dependent = bp.tasks[0].clone();
        dependent.id = "after-review".into();
        dependent.deps = vec![review.id.clone()];
        let mut cancelled = dependent.clone();
        cancelled.id = "already-cancelled".into();
        let mut still_blocked = dependent.clone();
        still_blocked.id = "another-blocker".into();
        still_blocked.deps.push(cancelled.id.clone());
        bp.tasks.push(review);
        if !terminal {
            bp.tasks.extend([dependent, cancelled, still_blocked]);
        }
        s.db.set_blueprint(&id, &bp)?;
        s.db.set_gate(&id, GateState::Approved)?;
        let dag = bp.to_dag()?;
        s.db.save_tasks(&id, &dag.nodes().cloned().collect::<Vec<_>>(), None)?;
        s.worktrees.ensure_integration_branch(&id)?;
        s.bind_plan(&id, &bp)?;
        if !terminal {
            s.db.set_task_status(&id, "already-cancelled", TaskStatus::Cancelled)?;
        }
        if cloud {
            let path = crate::config::account_binding_path(dir.path()).context("Missing fixture binding path")?;
            fs::create_dir_all(path.parent().unwrap())?;
            fs::write(path, REPAIR_ACCOUNT)?;
            let (account, project) = REPAIR_ACCOUNT.split_once('/').unwrap();
            s.enroll_durable_dispatch_authorizer(account, project)?;
            s.set_session_ready(true);
            s.set_dispatch_authorizer(Some(Arc::new(|_| Box::pin(async { Ok(()) }))));
            s.db.cache_registration_policy(REPAIR_ACCOUNT, Some(&crate::engine::cloud_dispatch::RegistrationPolicy {
                policy: "a".repeat(64), binding: "b".repeat(64), scope: "c".repeat(40),
                sources: vec!["desktop".into()], approvals: vec!["reviewed".into()],
                max_tasks: 2, expires: crate::db::now_ms()/1000+3600,
            }))?;
        }
        let plan = s.execution_plan(&id)?.unwrap();
        let mut producer = dag.get("core").unwrap().clone();
        let mut reviewer = dag.get("review-core").unwrap().clone();
        producer.status = TaskStatus::Running;
        reviewer.status = TaskStatus::Running;
        assert!(claim_repair_fixture(&s, &id, "core", cloud)?);
        let implementation = s.snapshot(&id, &producer, &bp, plan.clone())?;
        fs::write(implementation.join(FILE), "class Initial {}\n")?;
        commit_all(&implementation, "initial delivery")?;
        s.seal_delivery(&id, &producer, &implementation, "Initial delivery").await?;

        assert!(claim_repair_fixture(&s, &id, "review-core", cloud)?);
        let checkout = s.snapshot(&id, &reviewer, &bp, plan.clone())?;
        let before = s.db.meta_get(&format!("inputs-v1:{id}:review-core"))?.unwrap();
        if !adopt {
            s.db.meta_set("account-auto-hold", "yes")?;
        }
        assert!(s.record_review_repair(&id, "review-core", "core", "Fix the demonstrated failure")?);
        let original = s.delivery(&id, "core")?.unwrap();
        let request = format!("review-repair-v1:{id}:review-core:{}", original.commit);
        if !adopt {
            assert!(s.db.meta_get(&format!("repair-draft-for:{request}"))?.is_none());
            s.db.meta_delete("account-auto-hold")?;
            s.stage_pending_review_repairs()?;
        }
        let repair_id = s.db.meta_get(&format!("repair-draft-for:{request}"))?.unwrap();
        assert!(s.db.meta_get(&format!("repair-draft-queued-v1:{request}"))?.is_none());
        assert_ne!(repair_id, id);
        let repair_row = s.db.idea(&repair_id)?.unwrap();
        assert_eq!(repair_row.gate, GateState::AwaitingApproval);
        let repair_card = repair_row.blueprint.unwrap();
        assert!(s.seed_review_repair(&repair_id, true, &repair_card).is_err());
        assert!(s.seed_review_repair(&repair_id, false, &repair_card)?);
        assert_eq!(
            Repository::open(dir.path())?.refname_to_id(&format!("refs/heads/{}", worktree::integration_branch(&repair_id)))?.to_string(),
            original.commit
        );
        assert!(s.require_upstream_merges(&repair_id).is_err());
        assert!(s.db.tasks(&repair_id)?.is_empty());
        assert!(s.record_verified_repair_return(&repair_id).is_err());
        let repair_dag = repair_card.to_dag()?;
        s.bind_plan(&repair_id, &repair_card)?;
        let revision = planning::digest(&repair_card)?;
        let approval = format!("desktop-approved:{repair_id}:{revision}");
        s.db.save_tasks(&repair_id, &repair_dag.nodes().cloned().collect::<Vec<_>>(),
            Some((&approval, &revision)))?;
        if cloud {
            let request = s.db.pending_registration(&repair_id)?.context("Missing cloud repair registration")?;
            let generation = s.db.registration_generation(&repair_id)?.unwrap();
            assert!(s.db.confirm_registration(REPAIR_ACCOUNT, &request, &generation)?);
        }
        let repair_plan = s.execution_plan(&repair_id)?.unwrap();
        for task in ["core", "review-core"] {
            let mut node = repair_dag.get(task).unwrap().clone();
            assert!(claim_repair_fixture(&s, &repair_id, task, cloud)?);
            node.status = TaskStatus::Running;
            let wt = s.snapshot(&repair_id, &node, &repair_card, repair_plan.clone())?;
            if task == "core" {
                fs::write(wt.join(FILE), "class LinkedRepair {}\n")?;
                commit_all(&wt, "verified linked repair")?;
            }
            s.seal_delivery(&repair_id, &node, &wt, "Reviewed linked work").await?;
        }
        s.clone().merge_queue(&repair_id, false).await;
        let returns = s.db.meta_prefixed(&format!("repair-return-v1:{repair_id}:"))?;
        assert_eq!(returns.len(), 1, "{:?}", s.db.meta_get(&format!("merge-blocked:{repair_id}"))?);
        let returned: Value = serde_json::from_str(&returns[0].1)?;
        assert_eq!(returned["heldDependents"]["after-review"].is_i64(), !terminal);
        assert!(returned["heldDependents"]["already-cancelled"].is_null());
        let parent_receipt: Delivery = serde_json::from_value(returned["parentDeliveries"]["producer"].clone())?;
        let review_receipt: Delivery = serde_json::from_value(returned["parentDeliveries"]["review"].clone())?;
        assert_eq!(parent_receipt.input.plan, plan);
        assert_eq!(parent_receipt.input.snapshot, original.input.snapshot);
        assert_eq!(parent_receipt.input.predecessors, original.input.predecessors);
        assert!(parent_receipt.changes.contains_key(FILE));
        assert_eq!(review_receipt.input.predecessors.get("core"), Some(&parent_receipt.commit));
        assert_eq!(review_receipt.tree, parent_receipt.tree);
        assert_eq!(s.delivery(&id, "core")?.unwrap().commit, original.commit);
        assert_eq!(s.db.meta_get(&format!("inputs-v1:{id}:review-core"))?, Some(before.clone()));
        assert!(!s.record_verified_repair_return(&repair_id)?);
        if cloud {
            assert!(!s.adopt_verified_repair_return(&repair_id)?);
            assert!(s.db.meta_get(&format!("repair-cloud-outbox-v1:{repair_id}"))?.is_none());
            let settlements = s.db.pending_durable_settlements(REPAIR_ACCOUNT, 8)?;
            assert_eq!(settlements.len(), 4);
            for receipt in &settlements {
                assert!(s.db.acknowledge_durable_settlement(receipt, REPAIR_ACCOUNT)?);
            }
            let attempts = Arc::new(Mutex::new(Vec::new()));
            let seen = attempts.clone();
            let adopter: Arc<ReviewRepairAdopter> = Arc::new(move |request| {
                let mut entries = seen.lock();
                entries.push(request);
                let first = entries.len() == 1;
                Box::pin(async move {
                    if first { Err(DispatchError::Unavailable) } else { Ok("d".repeat(64)) }
                })
            });
            s.set_review_repair_adopter(adopter.clone());
            assert!(!s.service_cloud_repair_returns().await?);
            assert_eq!(s.load_dag(&id)?.get("review-core").unwrap().status, TaskStatus::Failed);
            assert_eq!(s.load_dag(&id)?.get("after-review").unwrap().status, TaskStatus::Cancelled);
            let outbox_key = format!("repair-cloud-outbox-v1:{repair_id}");
            let outbox = s.db.meta_get(&outbox_key)?.context("Missing saved repair request")?;
            s.shutdown().await;
            drop(s);
            let (tx, _rx) = crate::events::channel();
            let s = Studio::open(dir.path(), StudioConfig::default(), tx).await?;
            s.set_session_ready(true);
            s.set_dispatch_authorizer(Some(Arc::new(|_| Box::pin(async { Ok(()) }))));
            s.set_review_repair_adopter(adopter);
            assert_eq!(s.db.meta_get(&outbox_key)?.as_ref(), Some(&outbox));
            s.service_integrations().await?;
            let graph = s.load_dag(&id)?;
            assert_eq!(graph.get("review-core").unwrap().status, TaskStatus::Done);
            assert_eq!(graph.get("review-core").unwrap().attempts, 0);
            assert_eq!(graph.get("after-review").unwrap().status, TaskStatus::Pending);
            assert_eq!(graph.get("another-blocker").unwrap().status, TaskStatus::Cancelled);
            assert!(!s.service_cloud_repair_returns().await?);
            let observed = attempts.lock().clone();
            assert_eq!(observed.len(), 2);
            assert_eq!(observed[0], observed[1]);
            let receipt: Value = serde_json::from_str(&s.db.meta_get(&format!("repair-cloud-receipt-v1:{repair_id}"))?.unwrap())?;
            assert_eq!(receipt["receipt"], "d".repeat(64));
            assert_eq!(receipt["outbox_digest"], crate::phone_assets::digest(&outbox));
            assert!(s.db.pending_durable_settlements(REPAIR_ACCOUNT, 8)?.is_empty());
            s.shutdown().await;
            return Ok(());
        }
        if terminal {
            let phase = || s.db.with(|c| c.query_row(
                "SELECT phase FROM workflow_state_v2 WHERE idea=?1", [&repair_id],
                |r| r.get::<_,String>(0)));
            assert_eq!(phase()?, "return-pending");
            assert!(!s.integration_candidates("merge-done")?.contains(&repair_id));
            let attempts: Vec<_> = s.db.tasks(&id)?.into_iter().map(|(node, _, _)| node.attempts).collect();
            assert!(s.adopt_verified_repair_return(&repair_id)?);
            assert_eq!(phase()?, "adopted");
            assert!(s.clone().check_finished_merge(&repair_id).await.is_err());
            assert!(s.db.meta_get(&format!("merge-done:{repair_id}"))?.is_some());
            assert!(s.db.meta_get(&format!("main-merge:{repair_id}"))?.is_none());
            for task in ["core", "review-core"] {
                assert_eq!(s.adopted_task_summary(&id, task)?.as_deref(), Some("Reviewed linked work"));
            }
            assert!(s.adopted_task_summary(&id, "after-review")?.is_none());
            let key = format!("repair-adopted-v1:{repair_id}");
            let target = s.db.meta_get(&key)?.unwrap();
            s.db.meta_set(&key, "repair-return-v1:other:invalid")?;
            assert!(s.adopted_task_summary(&id, "core").is_err());
            assert_eq!(phase()?, "return-pending");
            s.db.meta_set(&key, &target)?;
            s.db.with(|c| c.execute_batch("DROP VIEW workflow_state_v2;
                CREATE VIEW workflow_state_v2 AS SELECT id idea,'verifying' phase FROM ideas;"))?;
            assert_eq!(phase()?, "verifying");
            assert!(s.db.meta_get(&format!("repair-adoption-recheck-v1:{id}"))?.is_some());
            assert!(s.db.meta_get(&format!("merge-done:{id}"))?.is_none());
            s.shutdown().await;
            drop(s);
            let (tx, _rx) = crate::events::channel();
            let s = Studio::open(dir.path(), StudioConfig::default(), tx).await?;
            assert_eq!(s.db.with(|c| c.query_row(
                "SELECT phase FROM workflow_state_v2 WHERE idea=?1", [&repair_id],
                |r| r.get::<_,String>(0)))?, "adopted");
            assert_eq!(s.adopted_task_summary(&id, "review-core")?.as_deref(), Some("Reviewed linked work"));
            assert_eq!(s.resume_incomplete()?, 1);
            tokio::time::timeout(Duration::from_secs(10), async {
                loop {
                    if let Some(reason) = s.db.meta_get(&format!("merge-blocked:{id}"))? {
                        anyhow::bail!("Recovered integration was blocked: {reason}");
                    }
                    if s.db.meta_get(&format!("merge-done:{id}"))?.is_some() {
                        return Ok::<(), anyhow::Error>(());
                    }
                    tokio::time::sleep(Duration::from_millis(20)).await;
                }
            }).await??;
            let tasks = s.db.tasks(&id)?;
            assert_eq!(tasks.len(), 2);
            assert!(tasks.iter().all(|(node, _, _)| node.status == TaskStatus::Done));
            assert_eq!(tasks.iter().map(|(node, _, _)| node.attempts).collect::<Vec<_>>(), attempts);
            s.shutdown().await;
            return Ok(());
        }
        if adopt {
            let old_path = implementation.join(FILE);
            let original_attempts = s.load_dag(&id)?.get("core").unwrap().attempts;
            assert_eq!(s.pending_repair_returns()?, vec![(repair_id.clone(), id.clone())]);
            assert!(s.reserve_execution(&id));
            let busy = s.executing_reservation(&id);
            assert!(!s.service_repair_returns()?);
            assert_eq!(s.pending_repair_returns()?, vec![(repair_id.clone(), id.clone())]);
            drop(busy);
            s.db.meta_set(&format!("mags-pause:{id}"), "yes")?;
            assert!(s.pending_repair_returns()?.is_empty());
            assert!(!s.service_repair_returns()?);
            s.shutdown().await;
            drop(s);
            let (tx, _rx) = crate::events::channel();
            let s = Studio::open(dir.path(), StudioConfig::default(), tx).await?;
            assert!(s.pending_repair_returns()?.is_empty());
            s.db.meta_delete(&format!("mags-pause:{id}"))?;
            assert_eq!(s.pending_repair_returns()?, vec![(repair_id.clone(), id.clone())]);
            s.db.meta_set("account-auto-hold", "yes")?;
            assert!(!s.service_repair_returns()?);
            s.db.meta_delete("account-auto-hold")?;
            assert!(s.service_repair_returns()?);
            assert!(!s.adopt_verified_repair_return(&repair_id)?);
            assert!(s.pending_repair_returns()?.is_empty());
            let graph = s.load_dag(&id)?;
            assert_eq!(graph.get("review-core").unwrap().status, TaskStatus::Done);
            assert_eq!(graph.get("after-review").unwrap().status, TaskStatus::Pending);
            assert_eq!(graph.get("already-cancelled").unwrap().status, TaskStatus::Cancelled);
            assert_eq!(graph.get("another-blocker").unwrap().status, TaskStatus::Cancelled);
            assert_eq!(graph.get("core").unwrap().attempts, original_attempts);
            assert_eq!(fs::read_to_string(old_path)?, "class Initial {}\n");
            let adopted = s.delivery(&id, "core")?.unwrap();
            assert_eq!(adopted.commit, parent_receipt.commit);
            let output = s.db.meta_get(&format!("repair-prior-output-v1:{repair_id}:core"))?.unwrap();
            assert_eq!(serde_json::from_str::<Delivery>(&output)?.commit, original.commit);
            let task = graph.get("after-review").unwrap();
            let work = s.snapshot(&id, task, &bp, plan)?;
            assert_eq!(fs::read_to_string(work.join(FILE))?, "class LinkedRepair {}\n");
            s.shutdown().await;
            return Ok(());
        }
        // Simulate an authorized producer repair. The reviewer must keep its
        // original pin until the repaired producer has delivered again.
        s.db.set_task_status(&id, "core", TaskStatus::Pending)?;
        assert!(s.db.reserve_task(&id, "core")?);
        fs::write(implementation.join(FILE), "class Repaired {}\n")?;
        commit_all(&implementation, "repair delivery")?;
        s.seal_delivery(&id, &producer, &implementation, "Repaired delivery").await?;
        s.db.set_task_status(&id, "review-core", TaskStatus::Pending)?;
        assert!(s.db.reserve_task(&id, "review-core")?);
        assert_eq!(s.snapshot(&id, &reviewer, &bp, plan)?, checkout);
        assert_eq!(fs::read_to_string(checkout.join(FILE))?, "class Repaired {}\n");
        let history = format!("review-input-history-v1:{id}:review-core:{}", planning::digest(&before)?);
        assert_eq!(s.db.meta_get(&history)?, Some(before));
        s.seal_delivery(&id, &reviewer, &checkout, "Rechecked and passed").await?;
        s.shutdown().await;
        Ok(())
    }

    #[tokio::test]
    async fn declared_output_links_require_the_approved_plan_and_matching_task() -> Result<()> {
        let dir = init_repo();
        let (tx, _rx) = crate::events::channel();
        let studio = Studio::open(dir.path(), StudioConfig::default(), tx).await?;
        let idea = studio.db.create_idea("Hook", "Fixture", "Full-Feature", None)?;
        let mut bp = crate::blueprint::tests::sample();
        bp.tasks[1].produces_assets = vec!["hook-model".into()];
        let graph = bp.to_dag()?;
        let producer = graph.get("hook").unwrap();
        let consumer = graph.get("wire").unwrap();
        assert!(studio.declared_task_outputs(&idea, producer)?.is_empty());
        studio.db.set_blueprint(&idea, &bp)?;
        assert!(studio.declared_task_outputs(&idea, producer).is_err());
        studio.worktrees.ensure_integration_branch(&idea)?;
        studio.bind_plan(&idea, &bp)?;
        assert!(studio.declared_task_outputs(&idea, producer).is_err());
        studio.db.set_gate(&idea, GateState::Approved)?;
        assert_eq!(studio.declared_task_outputs(&idea, producer)?, ["hook-model"]);
        assert!(studio.declared_task_outputs(&idea, consumer)?.is_empty());
        let mut changed_task = producer.clone();
        changed_task.deps.push("core".into());
        assert!(studio.declared_task_outputs(&idea, &changed_task).is_err());
        bp.summary.push_str(" Revised");
        studio.db.set_blueprint(&idea, &bp)?;
        studio.db.set_gate(&idea, GateState::Approved)?;
        assert!(studio.declared_task_outputs(&idea, producer).is_err());
        Ok(())
    }

    #[tokio::test]
    async fn evidence_repair_preserves_the_rejected_pin_and_rechecks_the_replacement() -> Result<()> {
        let dir = init_repo();
        let (tx, _rx) = crate::events::channel();
        let s = Studio::open(dir.path(), StudioConfig::default(), tx).await?;
        let id = s.db.create_idea("Evidence", "JSON", "Full-Feature", None)?;
        let mut bp = crate::blueprint::tests::sample();
        bp.assets.clear();
        bp.test_plan.clear();
        bp.tasks.truncate(1);
        let folder = format!("_Staging/{id}/audio/evidence/core/");
        let file = format!("{folder}events.json");
        bp.tasks[0].role = Role::AudioSound;
        bp.tasks[0].contract = blueprint::TaskContract {
            targets: vec![folder.clone()],
            required_files: vec![file.clone()],
            checks: vec!["changed-files".into()],
            ..Default::default()
        };
        let mut review = bp.tasks[0].clone();
        review.id = "review-core".into();
        review.deps = vec!["core".into()];
        review.contract = blueprint::TaskContract { read_only: true, ..Default::default() };
        bp.tasks.push(review);
        s.db.set_blueprint(&id, &bp)?;
        s.db.set_gate(&id, GateState::Approved)?;
        let dag = bp.to_dag()?;
        s.db.save_tasks(&id, &dag.nodes().cloned().collect::<Vec<_>>(), None)?;
        s.worktrees.ensure_integration_branch(&id)?;
        s.bind_plan(&id, &bp)?;
        let plan = s.execution_plan(&id)?.unwrap();
        let mut producer = dag.get("core").unwrap().clone();
        let mut reviewer = dag.get("review-core").unwrap().clone();
        producer.status = TaskStatus::Running;
        reviewer.status = TaskStatus::Running;
        assert!(s.db.reserve_task(&id, "core")?);
        let work = s.snapshot(&id, &producer, &bp, plan.clone())?;
        fs::create_dir_all(work.join(folder))?;
        fs::write(work.join(&file), "[24]")?;
        git(&work, &["add", "-f", "--", &file])?;
        commit_all(&work, "initial evidence")?;
        s.seal_delivery(&id, &producer, &work, "Initial").await?;
        let old = s.delivery(&id,"core")?.unwrap();
        assert!(s.db.reserve_task(&id, "review-core")?);
        let check = s.snapshot(&id, &reviewer, &bp, plan.clone())?;
        let finding = "NEEDS_REPAIR for core — measure the second interval independently";
        s.db.with(|c| {
            c.execute("UPDATE tasks SET thread_id='fixture',status='failed',summary=?2 WHERE idea_id=?1 AND task_id='review-core'",
                rusqlite::params![id,finding])?;
            c.execute("INSERT INTO thread_events(thread_id,kind,title,body,ts_ms) VALUES('fixture','agent-message','Review',?,1)",
                [format!("STATUS: BLOCKED\nNOTES: {finding}")])
        })?;
        let repo = Repository::open(dir.path())?;
        let run = |apply| s.db.retry_evidence_review(&repo,&id,"review-core",apply);
        let preview = run(None)?;
        assert!(run(Some(("retry","stale"))).is_err());
        assert_eq!(s.delivery(&id,"core")?.unwrap().commit,old.commit);
        let digest = preview["revision"].as_str().unwrap();
        assert_eq!(run(Some(("retry",digest)))?,preview);
        assert!(run(Some(("retry",digest))).is_err());
        assert!(s.delivery(&id,"core")?.is_none());
        assert!(s.db.meta_get(&format!("evidence-repair-history-v1:{id}:core:{}",old.commit))?.is_some());
        assert!(s.db.reserve_task(&id, "core")?);
        assert_eq!(s.snapshot(&id, &producer, &bp, plan.clone())?,work);
        fs::write(work.join(&file), "[36]")?;
        commit_all(&work, "corrected interval")?;
        s.seal_delivery(&id, &producer, &work, "Corrected").await?;
        assert!(s.db.reserve_task(&id, "review-core")?);
        assert_eq!(s.snapshot(&id, &reviewer, &bp, plan)?,check);
        assert_eq!(fs::read_to_string(check.join(file))?, "[36]");
        s.seal_delivery(&id, &reviewer,&check,"Rechecked").await?;
        s.shutdown().await;
        Ok(())
    }

    #[tokio::test]
    async fn inbox_handoff_requires_a_complete_pinned_report_and_its_own_peer_note() -> Result<()> {
        let dir = init_repo();
        let (tx, _rx) = crate::events::channel();
        let s = Studio::open(dir.path(), StudioConfig::default(), tx).await?;
        let id = s.db.create_idea("Design", "Design handoff", "Full-Feature", None)?;
        let mut bp = crate::blueprint::tests::sample();
        bp.assets.clear();
        bp.test_plan.clear();
        bp.tasks.truncate(1);
        let mut design = bp.tasks[0].clone();
        design.id = "design".into();
        design.role = Role::UiDesign2d;
        design.detail = "Deliver to implementation through the summary and peer inbox. No production files, generators or paid requests.".into();
        design.deps = vec!["core".into()];
        design.contract = Default::default();
        assert!(inbox_handoff(&design));
        let mut must_write = design.clone();
        must_write.contract.checks.push("changed-files".into());
        assert!(!inbox_handoff(&must_write));
        must_write.contract = Default::default();
        must_write.produces_assets.push("asset".into());
        assert!(!inbox_handoff(&must_write));
        bp.tasks.push(design);
        s.db.set_blueprint(&id, &bp)?;
        s.db.set_gate(&id, GateState::Approved)?;
        let dag = bp.to_dag()?;
        s.db.save_tasks(&id, &dag.nodes().cloned().collect::<Vec<_>>(), None)?;
        s.worktrees.ensure_integration_branch(&id)?;
        s.bind_plan(&id, &bp)?;
        let plan = s.execution_plan(&id)?.unwrap();
        let mut producer = dag.get("core").unwrap().clone();
        let mut node = dag.get("design").unwrap().clone();
        producer.status = TaskStatus::Running;
        node.status = TaskStatus::Running;
        assert!(s.db.reserve_task(&id, "core")?);
        let work = s.snapshot(&id, &producer, &bp, plan.clone())?;
        fs::create_dir_all(work.join(FILE).parent().unwrap())?;
        fs::write(work.join(FILE), "class DesignInputs {}")?;
        commit_all(&work, "inputs")?;
        s.seal_delivery(&id, &producer, &work, "Inputs").await?;
        assert!(s.db.reserve_task(&id, "design")?);
        let checkout = s.snapshot(&id, &node, &bp, plan)?;
        let head = git(&checkout, &["rev-parse", "HEAD"])?;
        let pin = head.trim();
        let summary = format!("Design for {pin}\n{}\nSTATUS: DONE", "Detailed specification. ".repeat(380));
        let inspect = |text:&str| s.inspect_delivery(&id,&node,&checkout,text,pin,vec![]);
        assert!(inspect(&summary).is_err());
        s.db.publish_note(&id,"design",&format!("Incorrect revision {pin}abc"))?;
        assert!(inspect(&summary).is_err());
        s.db.publish_note(&id,"design",&format!("To implementation, sightline findings at {pin}"))?;
        assert!(inspect("STATUS: DONE").is_err());
        assert!(inspect(&format!("{summary}\nSTATUS: NEEDS_REPAIR")).is_err());
        assert!(inspect(&format!("{summary}\nSTATUS: BLOCKED")).is_err());
        s.seal_delivery(&id,&node,&checkout,&summary).await?;
        let mut d = s.delivery(&id,"design")?.unwrap();
        assert!(d.changes.is_empty() && d.handoff.is_some());
        d.handoff = None;
        assert!(s.db.with(|c|Ok(inbox::verify(c,&id,&d)))?.is_err());
        s.db.set_task_summary(&id,"design","shortened")?;
        assert!(s.delivery(&id,"design").is_err());
        s.db.set_task_summary(&id,"design",&summary)?;
        assert!(s.delivery(&id,"design")?.is_some());
        s.db.with(|c|c.execute("UPDATE team_messages SET body=body||' edited' WHERE sender=?",[&id]))?;
        assert!(s.delivery(&id,"design").is_err());
        s.shutdown().await;
        Ok(())
    }

    #[tokio::test]
    async fn retry_after_interrupted_editor_reuses_saved_output_only() -> Result<()> {
        let dir = init_repo();
        fs::create_dir_all(dir.path().join("ProjectSettings"))?;
        fs::write(dir.path().join("ProjectSettings/ProjectVersion.txt"), "m_EditorVersion: 6000.0.0f1")?;
        commit_all(dir.path(), "fixture project")?;
        let (tx, _rx) = crate::events::channel();
        let mut cfg = StudioConfig::default();
        cfg.unity.version = "fixture-runner".into();
        cfg.unity.allow_batch = false;
        let s = Studio::open(dir.path(), cfg, tx).await?;
        let id = s.db.create_idea("Receipt", "Snapshot", "Full-Feature", None)?;
        let mut bp = crate::blueprint::tests::sample();
        bp.assets.clear();
        bp.test_plan.clear();
        bp.tasks.truncate(1);
        bp.tasks[0].contract = blueprint::TaskContract {
            targets: vec![FILE.into()],
            required_files: vec![FILE.into()],
            checks: vec!["changed-files".into(), "compile".into()],
            ..Default::default()
        };
        s.db.set_blueprint(&id, &bp)?;
        s.db.set_gate(&id, GateState::Approved)?;
        let dag = bp.to_dag()?;
        s.db.save_tasks(&id, &dag.nodes().cloned().collect::<Vec<_>>(), None)?;
        s.worktrees.ensure_integration_branch(&id)?;
        s.bind_plan(&id, &bp)?;
        let mut node = dag.get("core").unwrap().clone();
        assert!(s.db.reserve_task(&id, &node.id)?);
        node.status = TaskStatus::Running;
        let wt = s.snapshot(&id, &node, &bp, s.execution_plan(&id)?.unwrap())?;
        fs::write(wt.join(FILE), "class Declared {}\n")?;
        let commit = commit_all(&wt, "delivered before interruption")?.unwrap();
        let key = format!("saved-verification-v1:{id}:core");
        let error = s.finish_or_wait_for_verification(&id, &node, &wt, "Ready").await.unwrap_err();
        assert!(matches!(error.downcast_ref::<verification::Interrupted>(), Some(verification::Interrupted::BatchDisabled)));
        let saved = s.db.meta_get(&key)?.context("Lost saved verification")?;
        s.handle_interrupted_check(&id, "core", &error).await?;
        let (failed, _, report) = s.db.tasks(&id)?.remove(0);
        assert_eq!(failed.status, TaskStatus::Failed);
        assert!(report.unwrap().contains("resumes verification at the saved commit"));
        assert!(s.delivery(&id, "core")?.is_none());
        assert_eq!(s.db.retry_failed_tasks(&id)?, 1);
        assert!(s.db.reserve_task(&id, "core")?);
        s.cfg.write().unity.allow_batch = true;
        fs::write(wt.join(FILE), "altered")?;
        assert!(s.resume_saved_verification(&id, &node).await.is_err());
        assert_eq!(s.db.meta_get(&key)?, Some(saved));
        fs::write(wt.join(FILE), "class Declared {}\n")?;
        assert_eq!(s.resume_saved_verification(&id, &node).await?, Some(TaskStatus::Done));
        assert_eq!(s.delivery(&id, "core")?.unwrap().commit, commit);
        assert!(s.db.meta_get(&key)?.is_none());
        s.shutdown().await;
        Ok(())
    }

    #[tokio::test]
    async fn task_receipts_exclude_unrelated_role_work_and_reject_missing_deliverables(
    ) -> Result<()> {
        let dir = init_repo();
        let (tx, _rx) = crate::events::channel();
        let s = Studio::open(dir.path(), StudioConfig::default(), tx).await?;
        let id =
            s.db.create_idea("Receipt", "Snapshot", "Full-Feature", None)?;
        let mut bp = crate::blueprint::tests::sample();
        bp.assets.clear();
        bp.test_plan.clear();
        bp.tasks.truncate(1);
        bp.tasks[0].contract = blueprint::TaskContract {
            targets: vec![FILE.into()],
            required_files: vec![FILE.into()],
            checks: vec!["changed-files".into()],
            ..Default::default()
        };
        let mut later = bp.tasks[0].clone();
        later.id = "later".into();
        later.deps = vec!["core".into()];
        later.contract.targets = vec![EXTRA.into()];
        later.contract.required_files = vec![EXTRA.into()];
        let mut consumer = later.clone();
        consumer.id = "consumer".into();
        consumer.role = Role::QaTelemetry;
        bp.tasks.extend([later, consumer]);
        s.db.set_blueprint(&id, &bp)?;
        s.db.set_gate(&id, GateState::Approved)?;
        let dag = bp.to_dag()?;
        s.db.save_tasks(&id, &dag.nodes().cloned().collect::<Vec<_>>(), None)?;
        s.worktrees.ensure_integration_branch(&id)?;
        s.bind_plan(&id, &bp)?;
        let plan = s.execution_plan(&id)?.unwrap();
        let mut running = dag.get("core").unwrap().clone();
        assert!(s.db.reserve_task(&id, &running.id)?);
        running.status = TaskStatus::Running;
        let first = &running;
        let a = s.snapshot(&id, first, &bp, plan.clone())?;
        assert!(s.seal_delivery(&id, first, &a, "All done").await.is_err());
        fs::write(a.join(FILE), "class Declared {}\n")?;
        let output = commit_all(&a, "deliver core")?.unwrap();
        let key = format!("saved-verification-v1:{id}:core");
        let input = s.db.meta_get(&format!("inputs-v1:{id}:core"))?.unwrap();
        let resume = json!({
            "head": output,
            "input": crate::phone_assets::digest(&input),
            "summary": "Ready"
        });
        s.db.meta_set(&key, &resume.to_string())?;
        let hold = crate::engine::verification::storage::Hold { needed: 4 * 1024 * 1024 * 1024 };
        assert!(s.db.defer_active_worker(&id, "core", &hold.to_string(), crate::db::now_ms() - 60_000,
            TaskStatus::Running)?.is_some());
        assert_eq!(s.db.tasks(&id)?[0].0.status, TaskStatus::Pending);
        assert!(s.db.reserve_task(&id, "core")?);
        fs::write(a.join(FILE), "class Unreviewed {}\n")?;
        assert!(s.resume_saved_verification(&id, first).await.is_err());
        assert!(s.db.meta_get(&key)?.is_some());
        fs::write(a.join(FILE), "class Declared {}\n")?;
        assert_eq!(s.resume_saved_verification(&id, first).await?, Some(TaskStatus::Done));
        assert!(s.db.meta_get(&key)?.is_none());
        assert!(s.db.worker_resource(&id, "core")?.is_none());
        let saved = s.db.tasks(&id)?;
        assert_eq!(saved[0].0.status, TaskStatus::Done);
        assert_eq!(saved[0].2.as_deref(), Some("Ready"));
        assert!(s
            .db
            .finish_delivery(
                &id,
                "core",
                TaskStatus::Running,
                "late write",
                Some("stale")
            )
            .is_err());
        let original = s.delivery(&id, "core")?.unwrap().commit;
        let role = s.worktrees.ensure(first.role, &id)?;
        fs::write(role.path.join(FILE), "class WrongVersion {}\n")?;
        fs::write(role.path.join(EXTRA), "class Unrelated {}\n")?;
        commit_all(&role.path, "later role work")?;
        let peer = dag.get("later").unwrap();
        let b = s.snapshot(&id, peer, &bp, plan.clone())?;
        assert!(s
            .seal_delivery(&id, peer, &b, "I produced Extra.cs")
            .await
            .is_err());
        let use_it = dag.get("consumer").unwrap();
        let c = s.snapshot(&id, use_it, &bp, plan.clone())?;
        assert_eq!(fs::read_to_string(c.join(FILE))?, "class Declared {}\n");
        assert!(!c.join(EXTRA).exists());
        assert_eq!(s.task_input(&id, "core")?, original);
        // The read-only inspector must follow the exact delivery even after
        // another checkout owned by the same role has moved independently.
        let report = s.inspect_task_inputs(&id, "consumer")?;
        assert!(report.iter().any(|line| line.starts_with(&format!("core · {original} merged as "))));
        let input_key = format!("inputs-v1:{id}:consumer");
        let saved_input = s.db.meta_get(&input_key)?.unwrap();
        let mut altered: Input = serde_json::from_str(&saved_input)?;
        altered.predecessors.insert("core".into(), plan.base.clone());
        s.db.meta_set(&input_key, &serde_json::to_string(&altered)?)?;
        assert!(s.inspect_task_inputs(&id, "consumer").is_err());
        s.db.meta_set(&input_key, &saved_input)?;
        assert_eq!(s.inspect_task_inputs(&id, "consumer")?, report);
        let mut changed = use_it.clone();
        changed.deps.clear();
        assert!(s.snapshot(&id, &changed, &bp, plan.clone()).is_err());
        fs::write(b.join(EXTRA), "class Real {}\n")?;
        fs::write(b.join(FILE), "class Undeclared {}\n")?;
        commit_all(&b, "outside scope")?;
        assert!(s.seal_delivery(&id, peer, &b, "ready").await.is_err());
        assert_eq!(s.snapshot(&id, use_it, &bp, plan)?, c);
        s.shutdown().await;
        Ok(())
    }
    #[test]
    fn approved_bytes_metadata_and_companions_are_bound() -> Result<()> {
        let tmp = init_repo();
        let root = tmp.path();
        let db = crate::db::Db::open_in_memory()?;
        let repo = Repository::open(root)?;
        let idea = "idea-0003-crate";
        let path = format!("_Staging/{idea}/models/props/crate.glb");
        fs::create_dir_all(root.join(&path).parent().unwrap())?;
        fs::write(root.join(&path), b"model")?;
        fs::write(
            root.join(path.replace("crate.glb", "crate_base.png")),
            b"texture",
        )?;
        let id = db.insert_review_item(
            idea,
            Some("crate"),
            blueprint::AssetKind::Model,
            Role::Modeling3d,
            root,
            &path,
            &json!({}),
            true,
            "",
            &[],
            &review::sha256_file(&root.join(&path))?,
        )?;
        let (item, dest) = review::accept(&db, id)?;
        let read = || asset(&repo, repo.head()?.peel_to_commit()?.id(), &item);
        let approved = read()?;
        let pin = repo.head()?.peel_to_commit()?.id();
        assert!(reviewed_input(&repo, pin, &item, &dest)?);
        assert!(reviewed_input(&repo, pin, &item, &format!("{dest}.meta"))?);
        assert!(!reviewed_input(&repo, pin, &item, &format!("{dest}/extra"))?);
        let mut rejected = item.clone();
        rejected.status = ReviewStatus::Rejected;
        assert!(!reviewed_input(&repo, pin, &rejected, &dest)?);
        assert_eq!(approved["companions"].as_object().unwrap().len(), 1);
        fs::write(root.join(dest.replace("crate.glb", "crate_extra.png")), b"unreviewed")?;
        commit_all(root, "another same-prefix file")?;
        assert_eq!(approved, read()?, "a prefix match must never become an approved output");
        fs::write(
            root.join(dest.replace("crate.glb", "crate_base.png")),
            b"replacement",
        )?;
        commit_all(root, "texture changed")?;
        assert!(read().is_err(), "changed sidecar cannot seed a fresh receipt");
        fs::remove_file(root.join(dest.replace("crate.glb", "crate_base.png")))?;
        commit_all(root, "texture removed")?;
        assert!(read().is_err(), "missing sidecar cannot seed a fresh receipt");
        fs::write(root.join(dest.replace("crate.glb", "crate_base.png")), b"texture")?;
        fs::write(root.join(format!("{dest}.meta")), "different settings")?;
        commit_all(root, "import changed")?;
        assert_ne!(approved, read()?);
        fs::write(root.join(&dest), b"different model")?;
        commit_all(root, "unapproved revision")?;
        assert!(read().is_err());
        assert!(reviewed_input(&repo, repo.head()?.peel_to_commit()?.id(), &item, &dest).is_err());
        assert!(reviewed_input(&repo, pin, &item, &dest)?);
        Ok(())
    }
    #[test]
    fn rejection_needs_explicit_fallback_and_placeholder_importer() -> Result<()> {
        let tmp = init_repo();
        let root = tmp.path();
        fs::write(root.join(format!("{FILE}.meta")), "settings")?;
        let base = commit_all(root, "approved settings")?.unwrap();
        let repo = Repository::open(root)?;
        let mut p = Plan {
            base: base.clone(),
            revision: "one".into(),
            fallbacks: Default::default(),
        };
        assert!(fallback(&repo, &p, "rig").is_err());
        p.fallbacks.insert("sound".into(), Fallback::Optional);
        assert_eq!(fallback(&repo, &p, "sound")?["optional"], true);
        let mut a = Fallback::ApprovedPlaceholder {
            path: FILE.into(),
            sha256: blob(&repo, base.parse()?, FILE)?.1,
            importer_sha256: blob(&repo, base.parse()?, &format!("{FILE}.meta"))?.1,
        };
        p.fallbacks.insert("rig".into(), a.clone());
        assert!(fallback(&repo, &p, "rig").is_ok());
        if let Fallback::ApprovedPlaceholder {
            importer_sha256, ..
        } = &mut a
        {
            importer_sha256.clear();
        }
        p.fallbacks.insert("rig".into(), a);
        assert!(fallback(&repo, &p, "rig").is_err());
        Ok(())
    }
}
