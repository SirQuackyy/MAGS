//! Dock previews can inspect local result state while another pane owns the
//! full tool controls. Every action is bound to the window and layout painted.
mod links;
use super::{Placement, tabs::TabGroup, *};
use gpui::{Div, Window};
use std::sync::Weak;
use studio_core::engine::Studio;

#[derive(Clone)]
pub(in crate::app) struct PreviewScope {
    group: TabGroup,
    tab: Tab,
    layout: layout::Layouts,
    window: gpui::AnyWindowHandle,
    viewport: gpui::Size<Pixels>,
    visit: Weak<()>,
    context: ContextTab,
    owner: Option<Weak<Studio>>,
}

impl PreviewScope {
    pub(in crate::app) fn visible(&self, app: &StudioApp) -> bool {
        let e = &app.editor;
        let placement = e.layouts.tools[e.mode as usize];
        Group::tool(self.group).filter(|&group| e.detached(group))
            .map_or(e.windows.main == Some(self.window), |group| e.owns_pane(group, self.window))
            && app.editor_unobstructed()
            && self.layout == e.layouts
            && self.context == e.dock.context
            && self.visit.ptr_eq(&Arc::downgrade(&e.dock.visit_token))
            && app.tab != self.tab
            && e.dock.page(e.mode, placement, self.group) == Some(self.tab)
            && match (&self.owner, app.backend.studio()) {
                (None, None) => true,
                (Some(old), Some(now)) => old.ptr_eq(&Arc::downgrade(&now)),
                _ => false,
            }
    }

    pub(in crate::app) fn current(&self, app: &StudioApp, w: &Window, cx: &gpui::App) -> bool {
        let e = &app.editor;
        self.window == w.window_handle()
            && self.viewport == w.viewport_size()
            && w.is_window_active() && cx.active_window() == Some(self.window)
            && !e.capture && e.drag.is_none() && e.camera_drag.is_none()
            && e.resizing.is_none() && e.dock.moving.is_none() && e.dock.moving_tab.is_none()
            && self.visible(app)
    }
}

impl StudioApp {
    pub(in crate::app::editor) fn dock_preview_panel(
        &self, placement: Placement, group: TabGroup, w: &Window, cx: &mut Context<Self>,
    ) -> Option<Div> {
        let e = &self.editor;
        let tab = e.dock.page(e.mode, placement, group)?;
        if self.tab == tab {
            return None;
        }
        let scope = PreviewScope {
            group, tab, context: e.dock.context, layout: e.layouts, window: w.window_handle(), viewport: w.viewport_size(),
            visit: Arc::downgrade(&e.dock.visit_token),
            owner: self.backend.studio().as_ref().map(Arc::downgrade),
        };
        let preview = match tab {
            Tab::Levels => Some(self.levels_dock_preview(&scope, cx)),
            Tab::Lighting => Some(self.lighting_dock_preview(&scope, cx)),
            Tab::Materials => Some(self.material_dock_preview(&scope, cx)),
            Tab::Vfx => Some(self.vfx_dock_preview(&scope, cx)),
            Tab::Cutscenes => Some(self.cutscene_dock_preview(&scope, cx)),
            Tab::Music => Some(self.music_dock_preview(&scope, cx)),
            Tab::SurfaceAudio => Some(self.surface_dock_preview(&scope, cx)),
            Tab::Terrain => Some(self.terrain_dock_preview(&scope, cx)),
            Tab::SceneDressing => Some(self.dressing_dock_preview(&scope, cx)),
            Tab::StoreKit => Some(self.store_kit_dock_preview(&scope, cx)),
            Tab::Golden => Some(self.golden_dock_preview(&scope, cx)),
            Tab::Accessibility => Some(self.accessibility_dock_preview(&scope, cx)),
            Tab::Heatmaps => Some(self.heatmap_dock_preview(&scope, cx)),
            Tab::Soak => Some(self.soak_dock_preview(&scope, cx)),
            Tab::Crashes => Some(self.crashes_dock_preview(&scope, cx)),
            Tab::Release => Some(self.release_dock_preview(&scope, cx)),
            Tab::GameCi => Some(self.game_ci_dock_preview(&scope, cx)),
            Tab::Licenses => Some(self.licenses_dock_preview(&scope, cx)),
            Tab::Ship => Some(self.build_profile_dock_preview(&scope, cx)),
            Tab::Coverage => Some(self.coverage_dock_preview(&scope, cx)),
            Tab::Upgrades => Some(self.upgrades_dock_preview(&scope, cx)),
            Tab::Localization => Some(self.localization_dock_preview(&scope, cx)),
            Tab::Playtests => Some(self.playtest_dock_preview(&scope, cx)),
            Tab::Devlog => Some(self.devlog_dock_preview(&scope, cx)),
            _ => None,
        };
        let links = links::panel(&scope, &e.tool_list, preview.is_none(), cx);
        let title = routes::title(tab);
        let open = div().id(("open-dock-tool", group as usize)).tab_index(0).px_2().py_1().rounded_md()
            .cursor_pointer().hover(|d| d.bg(rgb(0x354868))).child("Open controls")
            .on_click(cx.listener(move |app, _, w, cx| {
                if scope.current(app, w, cx) {
                    w.focus(&app.pane_focus(w), cx);
                    app.editor_command(Command::Page(tab), cx);
                }
            }));
        let panel = shell::col().flex_1().child(shell::strip().child(title).child(div().flex_1()).child(open))
            .child(div().id(("tool-dock-preview", group as usize)).flex_1().min_h_0()
                .overflow_y_scroll().p_2().children(preview).children(links));
        #[cfg(debug_assertions)]
        let panel = panel.relative().children(super::edges::mark(e, "secondary-preview-body"));
        Some(panel)
    }
}
