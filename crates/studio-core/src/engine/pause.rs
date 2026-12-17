//! Manual holds apply to the current project and survive process replacement.
use super::*;

impl Studio {
    pub async fn set_paused(
        self: Arc<Self>,
        idea: String,
        task: Option<String>,
        pause: bool,
    ) -> Result<()> {
        self.pause_checked(&idea, task.as_deref(), pause, None)
    }

    pub(super) fn pause_checked(
        self: &Arc<Self>,
        idea: &str,
        task: Option<&str>,
        pause: bool,
        request: Option<(&str, &str)>,
    ) -> Result<()> {
        anyhow::ensure!(pause || !crate::config::account_migration_held(&self.paths.root),
                        "Project migration in progress");
        let mut channels = self.pause_signals.lock();
        let Some(drain) = self.db.change_pause(idea, task, pause, request)? else {
            if let Some((ticket, _)) = request {
                self.db.with(|c| {
                    c.execute("INSERT OR IGNORE INTO meta VALUES(?,'stale')", [ticket])
                })?;
                return Ok(());
            }
            bail!("The task or workflow changed. Refresh its status before trying again.")
        };
        for id in drain {
            if let Some(tx) = channels.get_mut(&(idea.to_owned(), id)) {
                tx.send_replace(true);
            }
        }
        drop(channels);
        let dag = self.load_dag(idea)?;
        self.emit(StudioEvent::Dag {
            idea: idea.to_owned(),
            nodes: dag.nodes().cloned().collect(),
        });
        self.log(
            Level::Info,
            "scheduler",
            format!(
                "{} {idea}{}",
                if pause {
                    "Pause requested for"
                } else {
                    "Resuming"
                },
                task.map(|t| format!("/{t}")).unwrap_or_default()
            ),
        );
        self.wake.notify_waiters();
        if !pause && !self.db.manually_paused(idea, None)? {
            tokio::spawn(self.clone().execute(idea.to_owned()));
        }
        Ok(())
    }
}

impl Studio {
    pub async fn end_workflow(self: Arc<Self>, idea: String, remove: bool) -> Result<()> {
        self.end_checked(&idea, remove, None)
    }
    pub(super) fn end_checked(
        &self,
        idea: &str,
        remove: bool,
        request: Option<(&str, &str)>,
    ) -> Result<()> {
        let mut channels = self.pause_signals.lock();
        let busy = remove
            && (self.executing.lock().contains(idea) || channels.keys().any(|(i, _)| i == idea));
        let Some(workers) = (if busy {
            None
        } else {
            self.db.end_workflow(idea, remove, request)?
        }) else {
            if let Some((ticket, _)) = request {
                self.db.with(|c| {
                    c.execute("INSERT OR IGNORE INTO meta VALUES(?,'stale')", [ticket])
                })?;
                return Ok(());
            }
            bail!("Workflow changed or is still stopping. Refresh and try again.")
        };
        for id in workers {
            if let Some(tx) = channels.get_mut(&(idea.to_owned(), id)) {
                tx.send_replace(true);
            }
        }
        drop(channels);
        if !remove {
            self.emit(StudioEvent::Gate {
                idea: idea.into(),
                state: GateState::Rejected,
            });
            self.emit(StudioEvent::Dag {
                idea: idea.into(),
                nodes: self.load_dag(idea)?.nodes().cloned().collect(),
            });
        }
        // Refresh the desktop list even when a phone removed the last row.
        self.emit(StudioEvent::ReviewQueueChanged);
        self.log(
            Level::Info,
            "scheduler",
            format!(
                "{} {idea}",
                if remove {
                    "Removed workflow from history"
                } else {
                    "Cancelled workflow"
                }
            ),
        );
        self.wake.notify_waiters();
        Ok(())
    }
}

#[cfg(test)]
mod dispatch_hold_tests {
    use super::*;

    #[tokio::test]
    async fn pre_start_companion_hold_drains_the_claimed_worker_once() -> Result<()> {
        let dir = crate::worktree::tests::init_repo();
        let (events, _) = crate::events::channel();
        let studio = Studio::open(dir.path(), StudioConfig::default(), events).await?;
        let db = &studio.db;
        let idea = db.create_idea("game", "test", "feature", None)?;
        db.set_gate(&idea, GateState::Approved)?;
        let dag = blueprint::quick_edit_blueprint("edit").to_dag()?;
        let task = dag.nodes().next().unwrap().clone();
        db.upsert_tasks(&idea, std::slice::from_ref(&task))?;
        db.meta_set("mags-authorized-dispatch-v1", "owner/project")?;
        let stamp = db.dispatch_stamp(&idea)?;
        let nonce = uuid::Uuid::new_v4().to_string();
        let request = uuid::Uuid::new_v4().to_string();
        let (sender, mut drain) = tokio::sync::watch::channel(false);
        {
            let mut signals = studio.pause_signals.lock();
            assert!(db.reserve_authorized(
                &idea,
                &task.id,
                &db.scheduler_view(&idea)?.version,
                &stamp,
                &nonce,
                "owner/project",
                task.attempts,
                || true,
            )?);
            signals.insert((idea.clone(), task.id.clone()), sender);
        }
        db.set_task_thread(&idea, &task.id, "session", Some("turn"))?;
        let pause = || {
            studio.clone().companion_request(
                request.clone(),
                "pause-task".into(),
                task.id.clone(),
                idea.clone(),
                stamp.clone(),
            )
        };
        pause().await?;
        assert!(drain.has_changed()? && *drain.borrow_and_update());
        pause().await?;
        assert!(!drain.has_changed()?);
        assert_eq!(
            db.meta_get(&format!("mags-desktop-run:{request}"))?
                .as_deref(),
            Some("started")
        );
        assert!(db.settle_pause(&idea, &task.id, false)?);
        assert_eq!(db.tasks(&idea)?[0].0.status, TaskStatus::Paused);
        studio.pause_signals.lock().remove(&(idea, task.id));
        studio.shutdown().await;
        Ok(())
    }
}
