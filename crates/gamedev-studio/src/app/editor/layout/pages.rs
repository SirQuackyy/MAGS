//! Front pages are hints captured on layout edits only. Never dispatch a
//! command, restore a session or write preferences just to visit a tab.
use super::*;
use crate::app::nav;
use crate::app::editor::dock_id::{self, DockId};
use tool_dock::tabs::TabGroup;

const LEGACY_COUNT: usize = TabGroup::BASE.len() + DockId::LEGACY_COUNT;
const GROUPS: usize = TabGroup::ALL.len();
const MODES: [Mode; 3] = [Mode::Studio, Mode::Playtest, Mode::Review];

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct FrontTabs(pub(super) [Option<Tab>; GROUPS]);

impl FrontTabs {
    pub(super) fn is_empty(&self) -> bool {
        self.0.iter().all(Option::is_none)
    }
}

impl Default for FrontTabs {
    fn default() -> Self {
        Self([None; GROUPS])
    }
}

pub(super) fn empty(pages: &[FrontTabs; 3]) -> bool {
    pages.iter().all(FrontTabs::is_empty)
}

impl Serialize for FrontTabs {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let length = self.0.iter().rposition(Option::is_some).map_or(0, |i| i + 1)
            .max(LEGACY_COUNT);
        serializer.collect_seq(self.0[..length].iter().map(|page| page.map(|t| nav::meta(t).id)))
    }
}

impl<'de> Deserialize<'de> for FrontTabs {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let ids: [Option<String>; GROUPS] = dock_id::read_slots(deserializer, LEGACY_COUNT)?;
        Ok(Self(ids.map(|id| id.as_deref().and_then(nav::parse))))
    }
}

impl Layouts {
    pub(super) fn capture_dock_pages(&mut self, dock: &tool_dock::Dock, active_drop: Option<Tab>) {
        for mode in MODES {
            let index = mode as usize;
            let placement = self.tools[index];
            let mut pages = dock.remembered_pages(mode, placement);
            if let Some(tab) = active_drop.filter(|&t| mode == self.active && placement.has_tab(t))
            {
                pages[placement.tab_group(tab).index()] = Some(tab);
            }
            // The first tab is already the fallback for an empty hint.
            self.front_tabs[index] = FrontTabs(TabGroup::ALL.map(|group| {
                let first = placement.tab_list(group).iter().next();
                pages[group.index()].filter(|&t| Some(t) != first)
            }));
        }
    }

    pub(in crate::app::editor) fn restore_dock_pages(&self, dock: &mut tool_dock::Dock) {
        for mode in MODES {
            let index = mode as usize;
            dock.restore_pages(mode, self.tools[index], self.front_tabs[index].0);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dropping_an_inactive_tab_ahead_of_the_default_front_keeps_the_visible_page() {
        let mut prefs = Layouts::default();
        let mode = prefs.active;
        let index = mode as usize;
        let mut placement = prefs.tools[index];
        assert!(placement.tabs.set(Tab::Vfx, true));
        assert!(placement.context_tabs.set(Tab::Lighting, true));
        assert!(placement.context_tabs.set(Tab::Materials, true));
        let mut dock = tool_dock::Dock::default();

        // The first tab of this dock was showing with no persisted hint.
        dock.remember_visible_pages(mode, placement);
        let moved = placement.place_tab(Tab::Vfx, TabGroup::Context, Some(0)).unwrap();
        prefs.tools[index] = moved;
        prefs.capture_dock_pages(&dock, None);

        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("layouts.json");
        prefs.write(&path, false).unwrap();
        let saved = Layouts::load(&path);
        let mut reopened = tool_dock::Dock::default();
        saved.restore_dock_pages(&mut reopened);
        assert_eq!(
            saved.tools[index].tab_list(TabGroup::Context).iter().collect::<Vec<_>>(),
            vec![Tab::Vfx, Tab::Lighting, Tab::Materials],
        );
        assert_eq!(
            reopened.remembered_pages(mode, moved)[TabGroup::Context.index()],
            Some(Tab::Lighting),
        );
    }

    #[test]
    fn cold_restore_keeps_non_default_pages_by_mode_and_dock() {
        let mut prefs = Layouts::default();
        let mut dock = tool_dock::Dock::default();
        for mode in MODES {
            let placement = &mut prefs.tools[mode as usize];
            placement.tabs.set(Tab::Lighting, true);
            placement.tabs.set(Tab::Materials, true);
            placement.context_tabs.set(Tab::Music, true);
            placement.context_tabs.set(Tab::Vfx, true);
            if mode == Mode::Playtest {
                dock.remember_page(mode, *placement, Tab::Vfx);
            }
        }
        prefs.capture_dock_pages(&dock, Some(Tab::Materials));
        let path = tempfile::tempdir().unwrap();
        let file = path.path().join("layouts.json");
        prefs.write(&file, false).unwrap();
        let bytes = std::fs::read(&file).unwrap();
        let saved = Layouts::load(&file);
        assert_eq!(saved, prefs);
        dock.remember_page(Mode::Review, prefs.tools[2], Tab::Materials);
        saved.restore_dock_pages(&mut dock);
        assert_eq!(
            dock.remembered_pages(Mode::Studio, saved.tools[0])[0],
            Some(Tab::Materials)
        );
        assert_eq!(
            dock.remembered_pages(Mode::Playtest, saved.tools[1])[1],
            Some(Tab::Vfx)
        );
        assert_eq!(
            dock.remembered_pages(Mode::Review, saved.tools[2]),
            [None; GROUPS]
        );
        assert_eq!(std::fs::read(&file).unwrap(), bytes);
    }

    #[test]
    fn old_layouts_missing_tools_and_moved_tabs_fall_back_without_routing() {
        let mut prefs = Layouts::default();
        prefs.tools[0].tabs.set(Tab::Lighting, true);
        prefs.tools[0].tabs.set(Tab::Materials, true);
        let mut json = serde_json::to_value(prefs).unwrap();
        assert!(json.get("frontTabs").is_none());
        let mut dock = tool_dock::Dock::default();
        dock.remember_page(Mode::Studio, prefs.tools[0], Tab::Materials);
        serde_json::from_value::<Layouts>(json.clone())
            .unwrap()
            .restore_dock_pages(&mut dock);
        assert_eq!(
            dock.remembered_pages(Mode::Studio, prefs.tools[0]),
            [None; GROUPS]
        );
        json["frontTabs"] = serde_json::to_value([[None::<&str>; LEGACY_COUNT]; 3]).unwrap();
        json["frontTabs"][0][0] = "retired-tool".into();
        json["frontTabs"][0][1] = "materials".into();
        let mut loaded: Layouts = serde_json::from_value(json).unwrap();
        loaded.restore_dock_pages(&mut dock);
        assert_eq!(
            dock.remembered_pages(Mode::Studio, loaded.tools[0]),
            [None; GROUPS]
        );
        loaded.capture_dock_pages(&dock, None);
        assert!(
            serde_json::to_value(loaded)
                .unwrap()
                .get("frontTabs")
                .is_none()
        );
    }
}
