//! The supervised project worker is a separate process. Desktop and phone
//! settings saves can happen long after this worker's engines were opened.
use super::{Backend, Path, StudioConfig};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Limits {
    agents: usize,
    features: usize,
}

impl Limits {
    fn load(file: &Path) -> Option<Self> {
        if !file.is_file() {
            return None;
        }
        let saved = StudioConfig::load(file).ok()?;
        file.is_file().then_some(Self {
            agents: saved.harness.max_parallel_agents,
            features: saved.autopilot.max_parallel_features,
        })
    }

    fn update(self, config: &mut StudioConfig) -> bool {
        let before = (
            config.harness.max_parallel_agents,
            config.autopilot.max_parallel_features,
        );
        config.harness.max_parallel_agents = self.agents;
        config.autopilot.max_parallel_features = self.features;
        before != (self.agents, self.features)
    }
}

impl Backend {
    pub(crate) fn refresh_worker_limits(&self) {
        let Some(path) = self.config_path.as_deref() else {
            return;
        };
        let Ok(mut current) = self.config.try_lock() else {
            return;
        };
        let Some(limits) = Limits::load(path) else {
            return;
        };
        limits.update(&mut current);
        for (_, engine, _, _) in self.engines.loaded() {
            let mut config = engine.config();
            if limits.update(&mut config) {
                engine.set_config(config);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn worker_reads_only_saved_limits_and_keeps_local_settings() -> anyhow::Result<()> {
        let dir = tempfile::tempdir()?;
        let file = dir.path().join("settings.toml");
        let mut worker = StudioConfig::default();
        let mut desktop = worker.clone();
        desktop.autopilot.enabled = !worker.autopilot.enabled;
        assert!(Limits::load(&file).is_none());
        std::fs::write(&file, "[broken")?;
        assert!(Limits::load(&file).is_none());
        for (agents, features) in [(16, 8), (2, 1)] {
            desktop.harness.max_parallel_agents = agents;
            desktop.autopilot.max_parallel_features = features;
            desktop.save(&file)?;
            let limits = Limits::load(&file).unwrap();
            assert!(limits.update(&mut worker));
            assert_eq!(worker.harness.max_parallel_agents, agents);
            assert_eq!(worker.autopilot.max_parallel_features, features);
            assert_ne!(worker.autopilot.enabled, desktop.autopilot.enabled);
            assert!(!limits.update(&mut worker));
        }
        Ok(())
    }
}
