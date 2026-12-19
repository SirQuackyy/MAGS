//! Read run metadata and bounded sample data outside the GPUI render path.
use super::*;

#[derive(Clone, Default)]
pub(super) struct Selection {
    pub run: Option<String>,
    pub exact: bool,
    visit: Arc<()>,
}

impl Selection {
    pub fn matches(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.visit, &other.visit) && self.run == other.run
    }

    fn resolve(&self, runs: &[SoakRun], active: Option<String>) -> Option<String> {
        let present = |id: &String| runs.iter().any(|run| &run.id == id);
        if self.exact {
            return self.run.clone();
        }
        self.run
            .as_ref()
            .filter(|id| present(id))
            .cloned()
            .or_else(|| active.filter(present))
            .or_else(|| runs.first().map(|run| run.id.clone()))
    }
}

pub(super) fn adjacent_run<T>(
    runs: &[T],
    index: usize,
    older: bool,
) -> Option<&T> {
    let target = if older { index.checked_add(1) } else { index.checked_sub(1) }?;
    runs.get(target)
}

type Samples = (Vec<SoakSample>, Vec<SoakEvent>);

pub(super) struct History {
    runs: Vec<SoakRun>,
    selected: Option<String>,
    // Unchanged archived recordings keep their cached samples. Running
    // recordings and explicit selections always attempt a fresh read.
    samples: Option<Result<Samples, ()>>,
    stamp: Option<(String, i64)>,
}

impl History {
    pub fn read(studio: &Studio, selection: Selection, cached: Option<(String, i64)>) -> Self {
        let runs = studio.soak_runs();
        let active = soak::current_run_id_in(&studio.paths.root);
        let selected = selection.resolve(&runs, active);
        let run = selected
            .as_ref()
            .and_then(|id| runs.iter().find(|run| &run.id == id));
        let stamp = run.map(|run| (run.id.clone(), run.finished_ms.unwrap_or_default()));
        let samples = run
            .filter(|run| run.status == RunStatus::Running || stamp != cached)
            .map(|run| studio.soak_samples(run).map_err(|_| ()));
        Self {
            runs,
            selected,
            samples,
            stamp,
        }
    }
}

impl SoakUi {
    pub(super) fn select(&mut self, id: String, exact: bool) {
        self.selection = Selection {
            run: Some(id),
            exact,
            ..Selection::default()
        };
        self.loaded_ms = None;
        self.clear_samples();
    }

    fn clear_samples(&mut self) {
        self.samples_for = None;
        self.samples_available = false;
        self.samples.clear();
        self.events.clear();
        self.focused_finding = None;
    }

    pub(super) fn install_history(&mut self, history: History, read_at: i64) {
        if self.selection.run != history.selected || history.stamp.is_none() {
            self.clear_samples();
        }
        self.runs = history.runs;
        self.selection.run = history.selected;
        if let Some(samples) = history.samples {
            self.samples_available = samples.is_ok();
            (self.samples, self.events) = samples.unwrap_or_default();
            // Missing archives can be restored later. Keep attempting reads
            // at the normal refresh interval until samples become available.
            self.samples_for = if self.samples_available {
                history.stamp
            } else {
                None
            };
        }
        self.loaded_ms = Some(read_at);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn explicit_reselection_retires_the_old_read_and_never_substitutes_a_run() {
        let mut ui = SoakUi::default();
        ui.select("run-a".into(), true);
        let first = ui.selection.clone();
        ui.select("run-b".into(), false);
        ui.select("run-a".into(), true);
        assert!(!ui.selection.matches(&first));
        assert_eq!(
            ui.selection.resolve(&[], Some("run-b".into())).as_deref(),
            Some("run-a")
        );
        ui.select("run-a".into(), false);
        assert_eq!(ui.selection.resolve(&[], Some("run-b".into())), None);
    }

    #[test]
    fn missing_samples_can_be_restored_without_reselecting() {
        let mut ui = SoakUi::default();
        ui.select("run-a".into(), true);
        let receipt = |samples| History {
            runs: Vec::new(),
            selected: Some("run-a".into()),
            samples: Some(samples),
            stamp: Some(("run-a".into(), 20)),
        };
        ui.install_history(receipt(Err(())), 30);
        assert!(ui.samples_for.is_none());
        assert!(!ui.samples_available);
        ui.install_history(receipt(Ok((vec![SoakSample::default()], vec![]))), 40);
        assert!(ui.samples_available);
        assert_eq!(ui.samples.len(), 1);
        assert_eq!(ui.samples_for, Some(("run-a".into(), 20)));
        ui.select("run-b".into(), true);
        assert!(ui.samples.is_empty());
        assert!(ui.samples_for.is_none());
    }

    #[test]
    fn adjacent_run_navigation_follows_history_order_without_wrapping() {
        let runs = ["latest", "middle", "earliest"];
        assert_eq!(adjacent_run(&runs, 0, true), Some(&"middle"));
        assert_eq!(adjacent_run(&runs, 1, false), Some(&"latest"));
        assert_eq!(adjacent_run(&runs, 1, true), Some(&"earliest"));
        assert_eq!(adjacent_run(&runs, 2, true), None);
        assert_eq!(adjacent_run(&runs, 0, false), None);
    }
}
