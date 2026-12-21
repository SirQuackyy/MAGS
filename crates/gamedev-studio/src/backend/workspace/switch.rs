//! The Projects dock can reuse a running Studio. Never silently reopen a
//! different instance when a previously open project has gone away.
use super::*;
use anyhow::ensure;
use std::sync::{atomic::AtomicU64, Weak};
use studio_core::{engine::Studio, workspace::BackgroundPolicy};

pub(crate) struct LoadedSwitch<T = Studio> {
    from: Weak<T>,
    to: Weak<T>,
    root: PathBuf,
    generation: u64,
    policy: (BackgroundPolicy, usize),
}

impl<T> Clone for LoadedSwitch<T> {
    fn clone(&self) -> Self {
        Self {
            from: self.from.clone(),
            to: self.to.clone(),
            root: self.root.clone(),
            generation: self.generation,
            policy: self.policy,
        }
    }
}
impl<T> LoadedSwitch<T> {
    fn matches(&self, from: &Arc<T>, to: &Arc<T>, policy: (BackgroundPolicy, usize)) -> bool {
        !Arc::ptr_eq(from, to)
            && self.from.ptr_eq(&Arc::downgrade(from))
            && self.to.ptr_eq(&Arc::downgrade(to))
            && self.policy == policy
    }

    fn claim(&self, generation: &AtomicU64) -> Option<u64> {
        let next = self.generation.wrapping_add(1);
        generation
            .compare_exchange(self.generation, next, Ordering::AcqRel, Ordering::Acquire)
            .ok()
            .map(|_| next)
    }
}

fn intact(s: &Studio) -> bool {
    let root = &s.paths.root;
    let db = s.db.path();
    db == s.paths.db_path()
        && root.is_dir()
        && db.is_file()
        && studio_core::guard::dunce_canonical(root) == *root
        && studio_core::guard::dunce_canonical(db) == db
}

impl Backend {
    pub(crate) fn loaded_switch(&self, owner: &Arc<Studio>, root: &Path) -> Option<LoadedSwitch> {
        let target = self.engines.get(root)?;
        let cfg = self.config.lock().ok()?;
        if Arc::ptr_eq(owner, &target)
            || target.paths.root != root
            || !cfg.projects.iter().any(|p| p.path == root)
        {
            return None;
        }
        Some(LoadedSwitch {
            from: Arc::downgrade(owner),
            to: Arc::downgrade(&target),
            root: root.to_owned(),
            generation: self.open_generation.load(Ordering::Acquire),
            policy: (cfg.workspace.background, cfg.workspace.max_background),
        })
    }

    fn checked_switch(&self, ticket: &LoadedSwitch) -> Option<Arc<Studio>> {
        let from = self.studio()?;
        let to = self.engines.get(&ticket.root)?;
        let cfg = self.config.lock().ok()?;
        let policy = (cfg.workspace.background, cfg.workspace.max_background);
        (self
            .engines
            .active()
            .is_some_and(|active| Arc::ptr_eq(&active, &from))
            && cfg.projects.iter().any(|p| p.path == ticket.root)
            && ticket.matches(&from, &to, policy))
        .then_some(to)
    }

    pub(crate) fn switch_loaded(self: &Arc<Self>, ticket: &LoadedSwitch) -> bool {
        if self.checked_switch(ticket).is_none() {
            return false;
        }
        let Some(generation) = ticket.claim(&self.open_generation) else {
            return false;
        };
        let b = self.clone();
        let ticket = ticket.clone();
        self.spawn("workspace", async move {
            let _publication = b.switch_publish.lock().await;
            let target = b
                .checked_switch(&ticket)
                .context("Open project changed. Refresh Projects before switching.")?;
            ensure!(
                intact(&target),
                "The open project's folder or history moved. Reopen it before switching."
            );
            if b.open_generation.load(Ordering::Acquire) != generation {
                return Ok(());
            }
            let (policy, limit) = ticket.policy;
            // The destination was already running. Do not start a scheduler, ask
            // for credentials, or replay resume_incomplete on a switch.
            let (active, sw) = b
                .engines
                .activate(&ticket.root, policy, limit, |_| async {
                    bail!("Project closed. Return to Projects and review the current list.")
                })
                .await?;
            ensure!(
                sw.reused && Arc::ptr_eq(&active, &target),
                "The open project changed. Check Projects."
            );
            *b.studio.lock().unwrap() = Some(active);
            b.log_switch(&sw);
            let _ = b.tx.try_send(StudioEvent::SetupChanged);
            // Only the last-project preference changes. Read it under the config
            // lock so settings edited while switching are preserved.
            let mut cfg = b.config.lock().unwrap();
            let mut next = cfg.clone();
            next.last_project = Some(ticket.root);
            b.persist_locked(&mut cfg, next)
                .context("Switched projects. Could not remember it for the next launch.")?;
            Ok(())
        });
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn switch(from: &Arc<String>, to: &Arc<String>) -> LoadedSwitch<String> {
        LoadedSwitch {
            from: Arc::downgrade(from),
            to: Arc::downgrade(to),
            root: "target/Pier".into(),
            generation: 4,
            policy: (BackgroundPolicy::KeepRunning, 2),
        }
    }
    #[test]
    fn switch_only_accepts_both_painted_instances_and_the_same_background_policy() {
        let [a, b, reopened] = std::array::from_fn::<_, 3, _>(|_| Arc::new("Pier".to_owned()));
        let ticket = switch(&a, &b);
        assert!(ticket.matches(&a, &b, ticket.policy));
        assert!(!ticket.matches(&reopened, &b, ticket.policy));
        assert!(!ticket.matches(&a, &reopened, ticket.policy));
        assert!(!ticket.matches(&a, &a, ticket.policy));
        assert!(!ticket.matches(&a, &b, (BackgroundPolicy::Close, 2)));
        assert!(!ticket.matches(&a, &b, (BackgroundPolicy::KeepRunning, 0)));
    }
    #[test]
    fn duplicate_or_superseded_switch_does_not_cancel_a_later_request() {
        let ticket = switch(&Arc::new("A".into()), &Arc::new("B".into()));
        let generation = AtomicU64::new(4);
        assert_eq!(ticket.claim(&generation), Some(5));
        assert_eq!(ticket.claim(&generation), None);
        generation.store(10, Ordering::Release);
        assert_eq!(ticket.claim(&generation), None);
        assert_eq!(generation.load(Ordering::Acquire), 10);
    }
}
