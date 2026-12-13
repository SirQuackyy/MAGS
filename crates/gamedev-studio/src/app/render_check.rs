//! Opt-in native paint check for the bundled app. Never opens an existing project.
use super::*;
use std::sync::atomic::{AtomicUsize, Ordering};

const PAGES: &[Tab] = &[
    Tab::Home, Tab::Workflows, Tab::Blueprint, Tab::Review, Tab::Backlog,
    Tab::Activity, Tab::Tools, Tab::Workspace,
];

#[derive(Default)]
pub(super) struct Probe {
    painted: Arc<AtomicUsize>,
    index: usize,
    pages: Vec<Tab>,
}

impl StudioApp {
    pub(super) fn start_render_check(&mut self, cx: &mut Context<Self>) {
        let plan = studio_core::blueprint::quick_edit_blueprint("Adjust the movement speed");
        let mut nodes: Vec<_> = plan.to_dag().expect("test plan").nodes().cloned().collect();
        nodes[0].status = TaskStatus::Failed;
        let id = "sample-workflow".to_owned();
        self.model.ideas.insert(id.clone(), crate::state::IdeaView {
            title: plan.title.clone(), gate: Some(GateState::Approved), nodes,
            blueprint: Some(plan), ..Default::default()
        });
        self.model.selected_idea = Some(id);
        self.nav.show_graph = true;
        self.model.apply(studio_core::events::StudioEvent::log(Level::Warn, "test", "Example warning"));
        self.onboarding.whats_new = false;
        let pages = if std::env::var_os("MAGS_CHECK_MODULES").is_some() {
            self.nav.modules.toggle(Tab::Levels);
            self.nav.modules.toggle(Tab::Lighting);
            self.nav.modules.toggle(Tab::Playtests);
            nav::ALL.to_vec()
        } else {
            PAGES.to_vec()
        };
        self.tab = pages[0];
        self.render_check = Some(Probe { pages, ..Default::default() });
        self._tasks.push(cx.spawn(async move |this, cx| loop {
            cx.background_executor().timer(std::time::Duration::from_millis(140)).await;
            let result = this.update(cx, |app, cx| {
                let Some(probe) = &mut app.render_check else { return true };
                if probe.painted.load(Ordering::Acquire) == probe.index + 1 {
                    probe.index += 1;
                    if probe.index == probe.pages.len() {
                        cx.quit();
                        return true;
                    }
                    app.tab = probe.pages[probe.index];
                }
                cx.notify();
                false
            });
            if result.unwrap_or(true) { break; }
        }));
    }

    /// Mark a page only from its GPUI paint callback, after layout.
    pub(super) fn paint_marker(&self) -> Option<impl IntoElement> {
        let probe = self.render_check.as_ref()?;
        let index = probe.index;
        let tab = *probe.pages.get(index)?;
        if tab != self.tab { return None; }
        let painted = probe.painted.clone();
        Some(canvas(|_, _, _| {}, move |bounds: Bounds<Pixels>, _, _, _| {
            let width = f32::from(bounds.size.width);
            let height = f32::from(bounds.size.height);
            if width > 0. && height > 0. && painted.compare_exchange(index, index + 1, Ordering::AcqRel, Ordering::Acquire).is_ok() {
                println!("MAGS_PAINT {} {width:.0} {height:.0}", nav::meta(tab).id);
            }
        }).absolute().size_full())
    }
}
