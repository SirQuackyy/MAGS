//! Bind exactly the data rendered into a worker's prompt to its launch.
//! Never hold a SQLite transaction across Git, remote sync or an agent turn.
use super::*;
use rusqlite::{params, Connection, OptionalExtension, Transaction, TransactionBehavior};

#[derive(Debug, thiserror::Error)]
#[error("Waiting for prerequisite {0}. Resume or finish it to continue from the saved checkout.")]
pub(in crate::engine) struct DispatchHold(pub(super) String);

pub(in crate::engine) struct Frozen {
    input: Input,
    stored: String,
    attempt: u32,
    producers: Vec<(TaskNode, Delivery)>,
    branch: String,
    tip: Oid,
}

fn meta(tx: &Connection, key: &str) -> rusqlite::Result<Option<String>> {
    tx.query_row("SELECT value FROM meta WHERE key=?", [key], |row| {
        row.get(0)
    })
    .optional()
}

pub(super) fn ready(tx: &Connection, id: &str, producer: &str) -> rusqlite::Result<bool> {
    tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM tasks WHERE idea_id=?1 AND task_id=?2
          AND status='done' AND NOT EXISTS(SELECT 1 FROM meta WHERE key IN (
            'mags-pause:'||?1||'/'||?2,'mags-drain:'||?1||'/'||?2)))",
        params![id, producer],
        |r| r.get(0),
    )
}

fn same_plan(tx: &Connection, id: &str, expected: &Plan) -> Result<()> {
    ensure!(continuity::resolve(tx, id, false)?.as_ref()==Some(expected),
            "Approved plan changed during checkout preparation. Keep the checkout and revalidate the plan before resuming.");
    Ok(())
}

impl Frozen {
    #[allow(clippy::too_many_arguments)]
    pub(super) fn capture(
        studio: &Studio,
        id: &str,
        node: &TaskNode,
        input: Input,
        previous: Option<String>,
        refreshed_review: bool,
        producers: Vec<(TaskNode, Delivery)>,
        repo: &Repository,
        branch: String,
    ) -> Result<Self> {
        let tip = repo.head()?.peel_to_commit()?.id();
        let key = format!("inputs-v1:{id}:{}", input.task);
        let stored = match (&previous, refreshed_review) {
            (Some(old), false) => old.clone(),
            _ => serde_json::to_string(&input)?,
        };
        let history = if input.retained.is_some() { "retained" } else { "review" };
        let archive = previous.as_ref().filter(|_| refreshed_review)
            .map(|old| planning::digest(old).map(|digest| format!("{history}-input-history-v1:{id}:{}:{digest}", input.task)))
            .transpose()?;
        // A prior receipt belongs to interrupted work. Never overwrite it,
        // even if a second writer arrived after we composed the checkout.
        studio.db.with(|db| {
            let tx = db.unchecked_transaction()?;
            if let Err(e) = same_plan(&tx, id, &input.plan) { return Ok(Err(e)); }
            let matched = if let Some(old) = &previous {
                if let Some(archive) = &archive {
                    let changed = tx.execute("UPDATE meta SET value=?3 WHERE key=?1 AND value=?2",
                        params![key, old, stored])? == 1;
                    if changed {
                        tx.execute("INSERT OR IGNORE INTO meta(key,value) VALUES(?,?)",
                            params![archive, old])?;
                        if meta(&tx, archive)?.as_ref() != Some(old) {
                            return Ok(Err(anyhow::anyhow!("Conflicting saved input history. Preserve both checkouts.")));
                        }
                    }
                    changed
                } else {
                    meta(&tx, &key)?.as_ref() == Some(old)
                }
            } else {
                tx.execute("INSERT OR IGNORE INTO meta(key,value) VALUES(?,?)", params![key,stored])? == 1
            };
            tx.commit()?;
            Ok(if matched { Ok(()) } else { Err(anyhow::anyhow!(
                "Another worker changed the saved input. Revalidate this task before resuming. Its checkout was preserved.")) })
        })??;
        Ok(Self {
            input,
            stored,
            attempt: node.attempts,
            producers,
            branch,
            tip,
        })
    }

    pub(in crate::engine) fn append_to(&self, notes: &mut Vec<String>) -> Result<()> {
        for (node, d) in &self.producers {
            let paths = d.changes.iter().take(32).collect::<BTreeMap<_, _>>();
            notes.push(serde_json::to_string(
                &json!({"task":node.id,"pinnedCommit":d.commit,
                "tree":d.tree,"changedObjects":paths,"totalPaths":d.changes.len(),
                "assets":d.assets,"actualRuns":d.runs}),
            )?);
        }
        if let Some(op)=&self.input.retained {
            notes.push(format!("The scheduler isolated this repair on approved source {} tree {}. Sealed predecessors from the destination are projected with their exact before and after blobs. Verify the saved source and work only in this checkout. The original task checkout and destination stay separate. Ordinary integration and QA are still required.",op.source,op.tree));
        }
        let mut accepted = Vec::new();
        let mut waived = Vec::new();
        for (name, asset) in &self.input.assets {
            if let Some(dest) = asset["destination"].as_str() {
                accepted.push(dest);
            } else if asset["optional"] == true || asset["placeholder"].is_string() {
                waived.push(name);
            }
        }
        if !accepted.is_empty() {
            notes.push(format!(
                "Preserve the verified asset bytes and importer settings for {}.",
                json!(accepted)
            ));
        }
        if !waived.is_empty() {
            notes.push(format!("Use only the pre-approved optional or placeholder inputs in the execution manifest for {}.", json!(waived)));
        }
        // Serialize the typed input that prepared this checkout. Do not
        // interpolate an arbitrary or subsequently modified metadata value.
        notes.push(format!("Approved input snapshot, outputs and effect constraints. Do not widen scope or import other branches. {}",serde_json::to_string(&self.input)?));
        Ok(())
    }

    fn verify_git(&self, studio: &Studio, id: &str, wt: &Path) -> Result<()> {
        let repo = Repository::open(wt)?;
        let head = repo.head()?;
        ensure!(repo.is_worktree()
                && repo.commondir().canonicalize()? == Repository::open(&studio.paths.root)?.commondir().canonicalize()?
                && head.shorthand()? == self.branch
                && head.peel_to_commit()?.id()==self.tip,
            "Task checkout moved during setup. Preserve your changes and resume from the reviewed branch.");
        let mut pins = studio.source_pins(id, &self.input.task)?;
        for (node, d) in &self.producers {
            let key = planning::digest(&(id, &node.id, &d.commit))?;
            ensure!(
                repo.refname_to_id(&format!("refs/mags/outputs/{key}")).ok()
                    == Some(d.commit.parse()?),
                "The output pin for {} changed before launch. Restore its saved delivery.",
                node.id
            );
            pins.insert(node.id.clone(), d.commit.clone());
        }
        ensure!(
            pins == self.input.predecessors,
            "Workflow prerequisites changed. Revalidate the saved inputs before resuming."
        );
        Ok(())
    }

    fn verify_rows(&self, tx: &Connection, id: &str) -> Result<()> {
        same_plan(tx, id, &self.input.plan)?;
        ensure!(crate::db::retained::RetainedSource::read(tx,id,&self.input.task)?==self.input.retained,
            "Isolated repair source changed before worker admission");
        ensure!(meta(tx,&format!("inputs-v1:{id}:{}",self.input.task))?.as_ref()==Some(&self.stored),
                "The input snapshot changed during agent setup. Restore or revalidate this checkout before resuming.");
        for (node, d) in &self.producers {
            let key = &node.id;
            let record = meta(tx, &format!("output-v1:{id}:{key}"))?;
            let supplied = meta(tx, &format!("inputs-v1:{id}:{key}"))?;
            ensure!(record.as_deref().and_then(|s|serde_json::from_str::<Value>(s).ok())==Some(serde_json::to_value(d)?)
                    && supplied.as_deref().and_then(|s|serde_json::from_str::<Input>(s).ok()).as_ref()==Some(&d.input)
                    && tx.query_row(
                        "SELECT EXISTS(SELECT 1 FROM tasks WHERE idea_id=? AND task_id=? AND role=?
                         AND title=? AND detail=? AND deps=? AND consumes=?)",
                        params![id,key,node.role.dir(),node.title,node.detail,json!(node.deps).to_string(),
                            json!(node.consumes_assets).to_string()], |r|r.get::<_,bool>(0))?,
                    "Producer {key} changed during setup. Revalidate its input and saved delivery before resuming.");
            for (asset, pin) in d.assets.iter().chain(&d.input.assets) {
                let review = latest(tx, id, asset)?
                    .with_context(|| format!("Restore the missing review for {asset}."))?;
                if pin["review"].is_number() {
                    ensure!(review.matches(pin) && (!d.assets.contains_key(asset) || review.role==node.role.dir()),
                           "Approval for {asset} changed. Review the current revision before resuming.");
                } else {
                    ensure!(review.state=="rejected" && self.input.plan.fallbacks.contains_key(asset),
                        "The approved fallback for {asset} changed. Recheck the asset before resuming.");
                }
            }
        }
        Ok(())
    }
}

struct Review {
    id: i64,
    revision: i64,
    sha: String,
    path: String,
    dest: Option<String>,
    state: String,
    role: String,
    report: String,
}
fn latest(tx: &Connection, id: &str, asset: &str) -> Result<Option<Review>> {
    Ok(tx
        .query_row(
            "SELECT id,revision,sha256,path,destination,status,role,auto_report FROM review_items
         WHERE idea_id=? AND asset_id=? ORDER BY id DESC LIMIT 1",
            params![id, asset],
            |r| {
                Ok(Review {
                    id: r.get(0)?,
                    revision: r.get(1)?,
                    sha: r.get(2)?,
                    path: r.get(3)?,
                    dest: r.get(4)?,
                    state: r.get(5)?,
                    role: r.get(6)?,
                    report: r.get(7)?,
                })
            },
        )
        .optional()?)
}
impl Review {
    fn matches(&self, pin: &Value) -> bool {
        matches!(self.state.as_str(), "accepted" | "imported")
            && pin["review"] == self.id
            && pin["revision"] == self.revision
            && pin["sha256"] == self.sha
            && pin["source"] == self.path
            && self.dest.is_some()
            && self.dest.as_deref() == pin["destination"].as_str()
            && serde_json::from_str::<Value>(&self.report)
                .ok()
                .and_then(|v| planning::digest(&v).ok())
                .is_some_and(|sum| pin["recipe"] == sum)
    }
}

impl Studio {
    pub(in crate::engine) fn legacy_asset_context(
        &self,
        id: &str,
        node: &TaskNode,
        upstream: &mut Vec<String>,
    ) -> Result<Vec<ReviewItem>> {
        let latest = self.latest_assets(id)?;
        let mut items = Vec::new();
        for name in &node.consumes_assets {
            let item = latest
                .get(name)
                .filter(|i| matches!(i.status, ReviewStatus::Accepted | ReviewStatus::Imported))
                .with_context(|| {
                    format!("Review the current revision of {name} before resuming.")
                })?;
            let dest = item
                .destination
                .as_deref()
                .context("Accepted asset has no destination")?;
            let preset = crate::unity_meta::import_preset(item.kind, dest, &item.auto_report)
                .map(|(p, _)| p)
                .unwrap_or_else(|| "none".into());
            upstream.push(format!("Accepted asset {}. Apply its import preset with unity_import_settings if the Editor was offline at acceptance.",json!({"destination":dest,"preset":preset})));
            items.push(item.clone());
        }
        Ok(items)
    }

    /// Publish the thread binding only if the same attempt still owns every
    /// input after session setup. Never fail or overwrite a newer generation.
    #[allow(clippy::too_many_arguments)]
    pub(in crate::engine) fn admit_task_turn(
        &self,
        id: &str,
        node: &TaskNode,
        bp: &FeatureBlueprint,
        wt: &Path,
        frozen: Option<&Frozen>,
        legacy: &[ReviewItem],
        prior_thread: Option<&str>,
        thread: &str,
    ) -> Result<bool> {
        if let Some(inputs) = frozen {
            if inputs.attempt != node.attempts || inputs.input.task != node.id {
                return Ok(false);
            }
            inputs.verify_git(self, id, wt)?;
        } else {
            let spec = bp.tasks.iter().find(|task| task.id == node.id).context(
                "The original task is missing. Restore the approved card before resuming.",
            )?;
            ensure!(spec.role==node.role && spec.consumes_assets==node.consumes_assets
                && legacy.len()==node.consumes_assets.len()
                && legacy.iter().zip(&node.consumes_assets).all(|(r,id)|r.asset_id.as_ref()==Some(id)),
                "Legacy asset assignments changed. Review the approved role and asset list before resuming.");
            self.check_live_inputs(id, &node.id)?;
        }
        self.db.with(|db| {
            // Acquire the writer before reading the ownership and approval
            // rows. A deferred WAL snapshot cannot upgrade after another
            // process writes, even with a busy timeout configured.
            let tx = Transaction::new_unchecked(db, TransactionBehavior::Immediate)?;
            let decision=(|| -> Result<bool> {
                let owned=tx.query_row("SELECT EXISTS(SELECT 1 FROM tasks WHERE idea_id=?1 AND task_id=?2
                    AND status='running' AND attempts=?3 AND thread_id IS ?4
                    AND NOT EXISTS(SELECT 1 FROM meta WHERE key IN ('mags-pause:'||?1,'mags-pause:'||?1||'/'||?2,
                      'mags-drain:'||?1||'/'||?2,'mags-cancelled:'||?1,'mags-deleted:'||?1,'discarded:'||?1)))",
                    params![id,node.id,node.attempts,prior_thread],|r|r.get::<_,bool>(0))?;
                if !owned { return Ok(false); }
                let current=crate::coordination::knowledge::approved_card(&tx,id,node)?;
                ensure!(current.as_deref().and_then(|s|serde_json::from_str::<FeatureBlueprint>(s).ok()).as_ref()==Some(bp),
                    "Task or blueprint changed during setup. Review the current plan before resuming.");
                for dep in &node.deps {
                    if !ready(&tx, id, dep)? {
                        return Err(DispatchHold(dep.clone()).into());
                    }
                }
                if let Some(inputs)=frozen {inputs.verify_rows(&tx,id)?;}
                else {
                    ensure!(!continuity::is_bound(&tx,id)?
                        && meta(&tx,&format!("inputs-v1:{id}:{}",node.id))?.is_none(),
                        "Unbound task has a saved plan or inputs. Restore its approved plan before resuming.");
                    for item in legacy {
                        let name=item.asset_id.as_deref().context("Missing asset identifier")?;
                        let pin=json!({"review":item.id,"revision":item.revision,"sha256":item.sha256,
                            "source":item.path,"destination":item.destination,"recipe":planning::digest(&item.auto_report)?});
                        ensure!(latest(&tx,id,name)?.is_some_and(|r|r.role==item.role.dir() && r.matches(&pin)),
                            "Review for {name} changed during setup. Resume with the current asset.");
                    }
                }
                Ok(tx.execute("UPDATE tasks SET thread_id=?3,updated_ms=?4 WHERE idea_id=?1 AND task_id=?2
                       AND status='running' AND attempts=?5 AND thread_id IS ?6",
                    params![id,node.id,thread,crate::db::now_ms(),node.attempts,prior_thread])?==1)
            })();
            if matches!(decision,Ok(true)){tx.commit()?;}
            Ok(decision)
        })?
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::worktree::{commit_all, tests::init_repo};

    #[tokio::test]
    async fn a_changed_dispatch_cannot_replace_pinned_work_or_consume_a_new_generation(
    ) -> Result<()> {
        const FILE: &str = "Assets/_Project/Scripts/A.cs";
        let repo = init_repo();
        let (events, _rx) = crate::events::channel();
        let s = Studio::open(repo.path(), StudioConfig::default(), events).await?;
        let id =
            s.db.create_idea("Fixture", "Dispatch", "Full-Feature", None)?;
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
        let mut consumer = bp.tasks[0].clone();
        consumer.id = "inspect".into();
        consumer.role = Role::QaTelemetry;
        consumer.deps = vec!["core".into()];
        consumer.contract = blueprint::TaskContract {
            checks: vec!["compile".into(), "console".into()],
            read_only: true,
            ..Default::default()
        };
        bp.tasks.push(consumer);
        s.db.set_blueprint(&id, &bp)?;
        s.db.set_gate(&id, GateState::Approved)?;
        let dag = bp.to_dag()?;
        s.db.save_tasks(&id, &dag.nodes().cloned().collect::<Vec<_>>(), None)?;
        s.worktrees.ensure_integration_branch(&id)?;
        s.bind_plan(&id, &bp)?;
        let plan = s.execution_plan(&id)?.unwrap();
        let task = |name: &str| -> Result<TaskNode> {
            Ok(s.db
                .tasks(&id)?
                .into_iter()
                .find(|(n, _, _)| n.id == name)
                .unwrap()
                .0)
        };
        assert!(s.db.reserve_task(&id, "core")?);
        let core = task("core")?;
        let (a, producer) = s.prepare_dispatch(&id, &core, &bp, plan.clone())?;
        // A separate process can have a write in progress when admission
        // checks the approved rows and binds its worker thread.
        let db_path = s.db.path().to_owned();
        let (writer_ready, wait_for_writer) = std::sync::mpsc::channel();
        let writer = std::thread::spawn(move || -> Result<()> {
            let mut other = Connection::open(db_path)?;
            let tx = other.transaction_with_behavior(TransactionBehavior::Immediate)?;
            tx.execute("INSERT INTO meta(key,value) VALUES('contending-writer','saved')", [])?;
            writer_ready.send(())?;
            std::thread::sleep(std::time::Duration::from_millis(350));
            tx.commit()?;
            Ok(())
        });
        wait_for_writer.recv_timeout(std::time::Duration::from_secs(5))?;
        let admitted = s.admit_task_turn(
            &id,
            &core,
            &bp,
            &a,
            Some(&producer),
            &[],
            None,
            "core-thread"
        );
        writer.join().expect("contending writer panicked")?;
        assert!(admitted?);
        assert_eq!(s.db.meta_get("contending-writer")?.as_deref(), Some("saved"));
        std::fs::write(a.join(FILE), "class FrozenFixture {}\n")?;
        commit_all(&a, "deliver fixture")?;
        s.seal_delivery(&id, &core, &a, "One saved delivery")
            .await?;
        assert!(s.db.reserve_task(&id, "inspect")?);
        let use_it = task("inspect")?;
        let (path, frozen) = s.prepare_dispatch(&id, &use_it, &bp, plan.clone())?;
        let render = || -> Result<String> {
            let mut notes = Vec::new();
            frozen.append_to(&mut notes)?;
            Ok(notes.join("\n"))
        };
        let prompt = render()?;
        assert!(
            prompt.contains("pinnedCommit")
                && prompt.contains(FILE)
                && prompt.contains("readOnly")
                && prompt.contains("console")
        );
        let launch = || {
            s.admit_task_turn(
                &id,
                &use_it,
                &bp,
                &path,
                Some(&frozen),
                &[],
                None,
                "qa-thread",
            )
        };
        let current = format!("inputs-v1:{id}:inspect");
        let raw = s.db.meta_get(&current)?.unwrap();
        for key in [
            current.clone(),
            format!("inputs-v1:{id}:core"),
            format!("output-v1:{id}:core"),
            format!("plan-v1:{id}"),
        ] {
            let prior = s.db.meta_get(&key)?.unwrap();
            s.db.meta_set(&key, r#"{"untrusted":"unapproved override"}"#)?;
            assert_eq!(render()?, prompt);
            assert!(launch().is_err(), "accepted changed {key}");
            s.db.meta_set(&key, &prior)?;
        }
        for key in ["role", "task", "scope", "outputs", "snapshot"] {
            let mut altered: Value = serde_json::from_str(&raw)?;
            altered[key] = match key {
                "scope" => json!(bp.tasks[0].contract),
                "outputs" => json!(["undeclared"]),
                "role" => json!("audio-sound"),
                "snapshot" => json!("0".repeat(40)),
                _ => json!("other"),
            };
            s.db.meta_set(&current, &altered.to_string())?;
            assert!(s.prepare_dispatch(&id, &use_it, &bp, plan.clone()).is_err());
            assert_eq!(
                s.db.meta_get(&current)?.as_deref(),
                Some(altered.to_string().as_str())
            );
        }
        s.db.meta_set(&current, &raw)?;
        let hold = format!("mags-pause:{id}/core");
        s.db.meta_set(&hold, "1")?;
        let blocked = launch().unwrap_err();
        assert!(blocked.downcast_ref::<DispatchHold>().is_some());
        s.park_changed_input(&id, "inspect", &blocked.to_string())?;
        assert_eq!(task("inspect")?.status, TaskStatus::Pending);
        s.db.meta_delete(&hold)?;
        assert!(s.db.reserve_task(&id, "inspect")?);
        let scratch = path.join("partial.txt");
        std::fs::write(&scratch, "preserve this partial work")?;
        let (same, resumed) = s.prepare_dispatch(&id, &use_it, &bp, plan.clone())?;
        assert_eq!(same, path);
        assert_eq!(
            std::fs::read_to_string(&scratch)?,
            "preserve this partial work"
        );
        assert_eq!(s.db.meta_get(&current)?.unwrap(), raw);
        s.db.with(|c| {
            c.execute(
                "UPDATE tasks SET attempts=attempts+1 WHERE idea_id=? AND task_id='inspect'",
                [&id],
            )
        })?;
        assert!(!launch()?);
        let new = task("inspect")?;
        assert!(!s.admit_task_turn(
            &id,
            &new,
            &bp,
            &path,
            Some(&resumed),
            &[],
            None,
            "stale-generation"
        )?);
        let (_, resumed) = s.prepare_dispatch(&id, &new, &bp, plan)?;
        assert!(s.admit_task_turn(
            &id,
            &new,
            &bp,
            &path,
            Some(&resumed),
            &[],
            None,
            "new-owner"
        )?);
        assert!(!s.admit_task_turn(
            &id,
            &new,
            &bp,
            &path,
            Some(&resumed),
            &[],
            None,
            "late-owner"
        )?);
        assert_eq!(
            s.db.tasks(&id)?
                .into_iter()
                .find(|x| x.0.id == "inspect")
                .unwrap()
                .1
                .as_deref(),
            Some("new-owner")
        );
        assert_eq!(task("core")?.status, TaskStatus::Done);
        s.shutdown().await;
        Ok(())
    }

    #[tokio::test]
    async fn legacy_context_cannot_reuse_displaced_asset_or_orphan_input() -> Result<()> {
        let repo = init_repo();
        let (events, _rx) = crate::events::channel();
        let s = Studio::open(repo.path(), StudioConfig::default(), events).await?;
        let id = s.db.create_idea("Legacy", "review", "Full-Feature", None)?;
        let bp = crate::blueprint::tests::sample();
        let dag = bp.to_dag()?;
        let mut node = dag.get("wire").unwrap().clone();
        node.status = TaskStatus::Running;
        s.db.set_blueprint(&id, &bp)?;
        s.db.set_gate(&id, GateState::Approved)?;
        let mut nodes = dag.nodes().cloned().collect::<Vec<_>>();
        for task in &mut nodes {
            if node.deps.contains(&task.id) {
                task.status = TaskStatus::Done;
            }
            if task.id == node.id {
                task.status = TaskStatus::Running;
            }
        }
        s.db.seed_fixture_tasks(&id, &nodes)?;
        let insert = |file: &str| {
            s.db.insert_review_item(
                &id,
                Some("hook-model"),
                blueprint::AssetKind::Model,
                Role::Modeling3d,
                repo.path(),
                file,
                &json!({}),
                true,
                "",
                &[],
                &"b".repeat(64),
            )
        };
        let first = insert("old.glb")?;
        s.db.decide_review(first, ReviewStatus::Accepted, None, Some("Assets/old.glb"))?;
        let mut notes = Vec::new();
        let assets = s.legacy_asset_context(&id, &node, &mut notes)?;
        let admit =
            || s.admit_task_turn(&id, &node, &bp, repo.path(), None, &assets, None, "legacy");
        let key = format!("inputs-v1:{id}:{}", node.id);
        s.db.meta_set(&key, "orphaned")?;
        assert!(admit().is_err());
        s.db.meta_delete(&key)?;
        let next = insert("latest.glb")?;
        assert!(admit().is_err());
        notes.clear();
        assert!(s.legacy_asset_context(&id, &node, &mut notes).is_err());
        s.db.decide_review(next, ReviewStatus::Accepted, None, Some("Assets/new.glb"))?;
        let current = s.legacy_asset_context(&id, &node, &mut notes)?;
        assert!(
            notes.join("").contains("Assets/new.glb") && !notes.join("").contains("Assets/old.glb")
        );
        assert!(s.admit_task_turn(&id, &node, &bp, repo.path(), None, &current, None, "legacy")?);
        s.shutdown().await;
        Ok(())
    }
}
