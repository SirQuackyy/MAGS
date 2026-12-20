pub(super) mod snap;
use super::tool_dock::{ContextTab, splits::Pane, tabs::TabGroup};
use super::*;
use crate::app::nav;
use gpui::{Div, FontWeight, MouseDownEvent, MouseMoveEvent};
const COBALT: u32 = 0x2858c9;
const SURFACE: u32 = 0x202329;
const SEAM: u32 = 0x111318;
const BAR: u32 = 0x292c32;

pub(super) fn image_rect(bounds: Bounds<Pixels>) -> [f32; 4] {
    let w = f32::from(bounds.size.width);
    let h = f32::from(bounds.size.height);
    let scale = (w / WIDTH as f32).min(h / HEIGHT as f32);
    let (iw, ih) = (WIDTH as f32 * scale, HEIGHT as f32 * scale);
    [
        f32::from(bounds.origin.x) + (w - iw) / 2.,
        f32::from(bounds.origin.y) + (h - ih) / 2.,
        iw,
        ih,
    ]
}

pub(super) fn pick_point(
    bounds: Bounds<Pixels>,
    position: gpui::Point<Pixels>,
) -> Option<(f32, f32)> {
    let [x, y, w, h] = image_rect(bounds);
    let u = (f32::from(position.x) - x) / w;
    let v = (f32::from(position.y) - y) / h;
    ((0.0..=1.).contains(&u) && (0.0..=1.).contains(&v)).then_some((u, v))
}

#[test]
fn camera_letterbox_does_not_pick() {
    let wide = gpui::Bounds::new(gpui::point(px(30.), px(10.)), gpui::size(px(200.), px(90.)));
    assert_eq!(pick_point(wide, gpui::point(px(35.), px(50.))), None);
    assert_eq!(
        pick_point(wide, gpui::point(px(130.), px(55.))),
        Some((0.5, 0.5))
    );
    let tall = gpui::Bounds::new(gpui::point(px(0.), px(0.)), gpui::size(px(160.), px(160.)));
    assert_eq!(pick_point(tall, gpui::point(px(75.), px(34.))), None);
    assert_eq!(
        pick_point(tall, gpui::point(px(0.), px(35.))),
        Some((0., 0.))
    );
}

pub(super) fn row() -> Div {
    div().flex().items_center().gap_1().min_w_0()
}
pub(super) fn col() -> Div {
    div()
        .flex()
        .flex_col()
        .min_h_0()
        .min_w_0()
        .overflow_hidden()
        .bg(rgb(SURFACE))
}
pub(super) fn strip() -> Div {
    row()
        .flex_none()
        .h(px(31.))
        .px_1()
        .bg(rgb(BAR))
        .border_b_1()
        .border_color(rgb(SEAM))
}
pub(super) fn label(s: impl Into<SharedString>) -> Div {
    div().text_color(rgb(MUTED)).child(s.into())
}
pub(super) fn control(
    cx: &mut Context<StudioApp>,
    id: &'static str,
    name: impl Into<SharedString>,
    cmd: Command,
    selected: bool,
) -> impl IntoElement {
    guarded_control(cx, id, name, cmd, selected, None)
}

fn guarded_control(
    cx: &mut Context<StudioApp>,
    id: &'static str,
    name: impl Into<SharedString>,
    cmd: Command,
    selected: bool,
    pin: Option<draft_context::PaintedPin>,
) -> impl IntoElement {
    let view = div()
        .id(id)
        .h(px(24.))
        .px_2()
        .flex()
        .items_center()
        .rounded_sm()
        .cursor_pointer()
        .when(selected, |d| d.bg(rgb(COBALT)))
        .hover(|d| d.bg(rgb(0x404858)))
        .tooltip(crate::app::perf::tip(shortcuts::label(cmd)))
        .child(name.into())
        .on_click(cx.listener(move |app, _, w, cx| {
            if let Some(pin) = &pin {
                if !w.is_window_active() || cx.active_window() != Some(w.window_handle())
                    || !app.editor_unobstructed() || app.prompt.read(cx).composition_pending()
                {
                    return;
                }
                if !pin.current(&app.editor, cmd) {
                    app.editor.message = "Context changed · Review the selection before pinning".into();
                    cx.notify();
                    return;
                }
                // Undo after a pin belongs to the draft, never the Scene.
                w.focus(&app.prompt.read(cx).focus_handle(), cx);
            } else {
                w.focus(&app.pane_focus(w), cx);
            }
            if matches!(cmd, Command::Follow | Command::HandleCenter | Command::HandleGlobal) || app.tab != Tab::Home && matches!(cmd, Command::Frame | Command::Tool(_)) {
                app.editor.dock.select_scene();
                app.editor.panel = Panel::Scene;
            }
            app.editor_command(cmd, cx);
        }));
    #[cfg(debug_assertions)]
    let view = if id == "still" {
        input_check::fallback::button("fallback-still",view,cx)
    } else if matches!(id, "pin-draft-scene" | "pin-draft-asset" | "pin-draft-check" | "editor-home" | "project" | "console") {
        StudioApp::home_lab_target(id, view, cx)
    } else {view};
    view
}
fn handle_control(
    e: &Editor,
    cx: &mut Context<StudioApp>,
    id: &'static str,
    cmd: Command,
) -> gpui::AnyElement {
    let active = e.handle_active(cmd);
    let title = match cmd {
        Command::HandleCenter if active => "Center",
        Command::HandleCenter => "Pivot",
        _ if e.rotation_needs_local() => "Use Local",
        _ if active => "Global",
        _ => "Local",
    };
    if let Some(issue) = e.handle_issue(cmd) {
        return div()
            .id(id)
            .h(px(24.))
            .px_2()
            .flex()
            .items_center()
            .text_color(rgb(MUTED))
            .child(title)
            .tooltip(crate::app::perf::tip(issue))
            .into_any_element();
    }
    control(cx, id, title, cmd, active).into_any_element()
}
fn dock_button(
    cx: &mut Context<StudioApp>,
    id: &'static str,
    title: &'static str,
    active: bool,
    action: impl Fn(&mut StudioApp) + 'static,
) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id)
        .cursor_pointer()
        .px_2()
        .flex_none()
        .h(px(24.))
        .flex()
        .items_center()
        .rounded_sm()
        .child(title)
        .when(active, |d| d.bg(rgb(COBALT)))
        .hover(|d| d.bg(rgb(0x404858)))
        .on_click(cx.listener(move |s, _, w, cx| {
            if s.editor.drag.is_some() {
                return;
            }
            w.focus(&s.pane_focus(w), cx);
            s.editor.release();
            s.editor.dock.leave_asset_row();
            action(s);
            cx.notify();
        }))
}
fn divider(cx: &mut Context<StudioApp>, index: usize) -> impl IntoElement {
    div()
        .id(("editor-split", index))
        .flex_none()
        .bg(rgb(SEAM))
        .when(matches!(index, 1 | 4), |d| d.h(px(5.)).cursor_ns_resize())
        .when(!matches!(index, 1 | 4), |d| d.w(px(5.)).cursor_ew_resize())
        .hover(|d| d.bg(rgb(COBALT)))
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(move |s, _, _, _| s.editor.resizing = Some(index)),
        )
}
// Keep the section controls reachable even if a tall custom component
// extends beyond the visible Inspector or the pointer is over a text field.
fn inspector_step(current: f32, height: f32, maximum: f32, down: bool) -> f32 {
    let page = (height - 36.).max(1.);
    (current + if down { -page } else { page }).clamp(-maximum.max(0.), 0.)
}

#[test]
fn inspector_pages_keep_context_and_stop_at_the_last_field() {
    assert_eq!(inspector_step(0., 240., 310., true), -204.);
    assert_eq!(inspector_step(-204., 240., 310., true), -310.);
    assert_eq!(inspector_step(-310., 240., 310., false), -106.);
    assert_eq!(inspector_step(-106., 240., 310., false), 0.);
    assert_eq!(inspector_step(-310., 240., 0., false), 0.);
}

fn inspector_page(
    scroll: &gpui::ScrollHandle,
    down: bool,
    cx: &mut Context<StudioApp>,
) -> impl IntoElement {
    let scroll = scroll.clone();
    let (id, title, help) = if down {
        ("inspector-down", "⌄", "Scroll down one page in Inspector")
    } else {
        ("inspector-up", "⌃", "Scroll up one page in Inspector")
    };
    div()
        .id(id)
        .flex()
        .items_center()
        .justify_center()
        .size(px(23.))
        .flex_none()
        .rounded_sm()
        .cursor_pointer()
        .hover(|d| d.bg(rgb(0x404858)))
        .tooltip(crate::app::perf::tip(help))
        .child(title)
        .on_click(cx.listener(move |_, _, _, cx| {
            let mut offset = scroll.offset();
            offset.y = px(inspector_step(
                offset.y.into(),
                scroll.bounds().size.height.into(),
                scroll.max_offset().y.into(),
                down,
            ));
            scroll.set_offset(offset);
            cx.notify();
        }))
}

fn pane(title: &'static str) -> Div {
    strip().child(div().px_2().font_weight(FontWeight::SEMIBOLD).child(title))
}

impl StudioApp {
    pub(in crate::app) fn request_window_ready(&self, w: &gpui::Window) -> bool {
        let e = &self.editor;
        e.windows.main == Some(w.window_handle()) && !e.capture && e.drag.is_none()
            && e.camera_drag.is_none() && e.delete_review.is_none() && e.dock.moving.is_none()
            && self.backend.studio().is_some_and(|s| s.pending_tool().is_none())
    }

    pub(in crate::app) fn request_context_visible(&self) -> bool {
        self.tab == Tab::Workspace && !self.editor.dock.scene_focus
            && self.editor.dock.context == ContextTab::Agent
    }

    pub(in crate::app) fn reveal_request_context(&mut self, cx: &mut Context<Self>) {
        self.editor_command(Command::Page(Tab::Workspace), cx);
        // Install the visit before setting the tab. A new tool normally resets it to Inputs.
        self.editor.dock.visit(Tab::Workspace);
        self.editor.dock.context = ContextTab::Agent;
        self.editor.dock.scene_focus = false;
    }

    pub(in crate::app) fn editor_visible(&self) -> bool {
        self.editor.enabled
            && !self.editor.legacy
            && (self.editor.lab.is_some() || self.backend.studio().is_some())
    }
    pub(in crate::app) fn editor_shell(&mut self, w: &mut Window, cx: &mut Context<Self>) -> Div {
        self.watch_scene_focus(w, cx);
        self.editor.windows.main = Some(w.window_handle());
        if !self.build_picker_open() {
            self.editor.leave_build_picker();
        }
        let body = self.editor_content(w, cx, None);
        body.relative().when_some(self.layout_overlay(w, cx), |d, overlay| d.child(overlay))
            .when_some(self.rename_overlay(w, cx), |d, overlay| d.child(overlay))
            .when_some(self.component_overlay(w, cx), |d, overlay| d.child(overlay))
    }
    pub(super) fn editor_content(
        &mut self,
        w: &mut Window,
        cx: &mut Context<Self>,
        floating: Option<Group>,
    ) -> Div {
        let main = floating.is_none();
        let pane_focus = self.pane_focus(w);
        let width = f32::from(w.viewport_size().width);
        let height = f32::from(w.viewport_size().height);
        let changes = main && self.diff_review.as_ref().is_some_and(|r| !r.full_width);
        let reviewing = main && (changes || self.tab == Tab::Review);
        let review_beside_scene = changes || reviewing && self.editor.review_with_scene();
        if reviewing && !review_beside_scene {
            // A disappearing automatic Scene must not own hidden shortcuts.
            self.editor.dock.scene_focus = false;
        }
        let docked = changes || main && self.tab != Tab::Home && (!reviewing || review_beside_scene);
        let rail = if review_beside_scene
            || (docked && self.editor.dock.expanded)
            || self.editor.detached(Group::Hierarchy)
        {
            0.
        } else {
            (width * self.editor.split).clamp(155., 390.) + 5.
        };
        let placement = self.editor.layouts.tools[self.editor.mode as usize];
        let tool_row = if docked && !reviewing {
            self.editor.tool_row_height(self.tab, width, height)
        } else {
            None
        };
        let detached = |group| Group::tool(group).is_some_and(|window| self.editor.detached(window));
        let floating_panes = TabGroup::EXTRA.into_iter().filter(|&group| detached(group))
            .fold(0, |hidden, group| hidden | Pane::from(group).bit());
        let active_group = placement.tab_group(self.tab);
        let detached_route = !changes && detached(active_group);
        let custom = placement.topology
            .filter(|_| docked && !reviewing && width >= 800. && height >= 600.)
            .and_then(|topology| {
                let root = topology.view_without(tool_row.is_some(), floating_panes)?.fit(width - rail, height - 64.)?;
                let sizes = root.sizes(width - rail, height - 64.);
                let draft = self.editor.dock.split_resize.as_ref()
                    .filter(|_| self.editor.resizing == Some(5))
                    .and_then(|drag| drag.draft(&self.editor, w))
                    .and_then(|tree| tree.view_without(tool_row.is_some(), floating_panes))
                    .and_then(|draft| draft.fit(width - rail, height - 64.))
                    .map(|draft| {
                        let sizes = draft.sizes(width - rail, height - 64.);
                        (draft, sizes)
                    });
                Some(draft.unwrap_or((root, sizes)))
            });
        let column = custom.is_none() && tool_row.is_some()
            && self.editor.layouts.column_for(self.tab, &placement.measure(width, height, rail));
        let active_in_lower = tool_row.is_some() && active_group == TabGroup::Lower;
        if main {
            self.editor.dock.show_asset_placement(tool_row.map(|_| self.tab), column);
        }
        let tool_window_height = if column {
            height
        } else {
            height - tool_row.map_or(0., |h| h + 5.)
        };
        let geometry = placement.measure(width, tool_window_height, rail);
        if docked && !changes {
            self.editor.dock.visit(self.tab);
            self.editor.dock.remember_page(self.editor.mode, placement, self.tab);
            if reviewing && std::mem::take(&mut self.editor.search.to_review) {
                w.focus(&pane_focus, cx);
            }
        }
        let marker = if main && (self.tab == Tab::Home || reviewing) {
            self.paint_marker().map(|m| m.into_any_element())
        } else {
            None
        };
        let active_in_context = docked && !changes
            && placement.tab_group(self.tab) == TabGroup::Context;
        let active_in_extra = custom.is_some() && active_group.extra() && !detached_route;
        let route_pane = if active_in_lower { Pane::Lower }
            else if active_in_context || active_in_extra { active_group.into() } else { Pane::Tool };
        let page_width = if let Some((page_width, _)) = custom.as_ref().and_then(|(_, sizes)| sizes[route_pane.index()]) {
            page_width
        } else if active_in_lower && !column {
            width
        } else if active_in_context {
            if geometry.below {
                if geometry.context > 0. { geometry.context } else { geometry.inline_context_width() }
            } else {
                geometry.scene_width
            }
        } else {
            geometry.tool_width
        };
        let page_height = custom.as_ref().and_then(|(_, sizes)| sizes[route_pane.index()])
            .map(|(_, height)| height)
            .or_else(|| tool_row.filter(|_| active_in_lower))
            .unwrap_or(if geometry.below && !active_in_context { geometry.tool_height } else { tool_window_height });
        let mut focused_tool_in_dock = false;
        let page = docked.then(|| {
            let outer = self.nav.window_width;
            self.nav.window_width = page_width;
            let page = if detached_route {
                div().p_3().child(label("Tool is open in a separate window")).into_any_element()
            } else if changes {
                div().relative().size_full().child(self.diff_review_overlay(true, cx)).into_any_element()
            } else if let Some(view) = self.repair_lens(cx) {
                div().relative().size_full().child(view).into_any_element()
            } else if reviewing {
                self.output_page(
                    page_width,
                    if geometry.below {
                        geometry.tool_height + 37.
                    } else {
                        height - 25.
                    },
                    cx,
                )
                .into_any_element()
            } else if let Some(tool) = self.shader_check_workspace(cx) {
                focused_tool_in_dock = true;
                tool.into_any_element()
            } else {
                self.workspace_content(cx, Some(page_height)).into_any_element()
            };
            self.nav.window_width = outer;
            page
        });
        let paired_preview = if docked && !reviewing && !changes {
            self.editor.dock.paired_page(self.editor.mode, placement, self.tab)
                .filter(|&(_, tab)| self.editor.dock.context == ContextTab::Preview(tab))
                .and_then(|(group, _)| self.dock_preview_panel(placement, group, w, cx))
        } else {
            None
        };
        let mut secondary: [Option<Div>; Pane::COUNT] = std::array::from_fn(|_| None);
        if docked && !reviewing {
            if let Some((_, sizes)) = custom.as_ref() {
                for group in [TabGroup::Tool].into_iter().chain(TabGroup::EXTRA) {
                    let pane = Pane::from(group);
                    if sizes[pane.index()].is_some() && (group != active_group || detached_route)
                        && (group != TabGroup::Tool || !active_in_context && !active_in_lower)
                    {
                        secondary[pane.index()] = self.dock_preview_panel(placement, group, w, cx);
                    }
                }
            }
        }
        let both_available = main
            && !reviewing
            && rail > 0.
            && self.editor.both_available(self.tab, height);
        let stacked = if main {
            self.editor.rail_setup(both_available, self.tab, w, &pane_focus, cx)
        } else {
            None
        };
        let tree = self.hierarchy_tree(
            w,
            cx,
            floating == Some(Group::Hierarchy)
                || (main
                    && (self.tab == Tab::Home || self.editor.dock.tree || stacked.is_some())
                    && !self.editor.detached(Group::Hierarchy)),
        );
        let mut tool_inspector = self.tool_inspector(focused_tool_in_dock, cx);
        let components = if self.editor.state["selectionGroup"].is_object() {
            self.group_inspector(cx)
        } else {
            self.inspector_components(cx)
        };
        if main && (self.palette_open || self.tab != Tab::Cutscenes) {
            self.cancel_storyboard_drag();
        }
        let pinned_inspector = self.pinned_inspector(cx);
        let pin_control = self.pin_inspector_control(cx);
        let checkpoint = self.editor_checkpoint_label();
        let draft_ticket = self.local_request_ticket(cx);
        let request_references = self.request_references(false, crate::app::studio::ReferenceUse::Request, cx);
        let request_preview = self.request_preview_panel(cx);
        let add_request_images = self.request_image_button(crate::app::studio::ReferenceUse::Request, cx);
        let vertex_context = main && self.movement_focused(w) && !reviewing;
        let e = &mut self.editor;
        if main {
            if e.dock.snap.is_some() { e.refresh_snap(self.backend.studio().as_ref()); }
            if reviewing
                || page.is_some()
                || !w.is_window_active()
                || !self.focus.is_focused(w)
                || !e.game_ready()
                || self.palette_open
            {
                e.release();
            }
            if self.tab != Tab::Home {
                e.keys.store(0, Ordering::Release);
            } else if e.mode == Mode::Playtest {
                e.keys.fetch_or(64, Ordering::AcqRel);
            }
            if !w.is_window_active()
                || !self.focus.is_focused(w)
                || self.palette_open
                || e.showing_reference()
                || e.state["playing"] != false
            {
                e.cancel_camera();
                if !w.is_window_active() || !self.focus.is_focused(w) || self.palette_open {
                    // GPUI emits blur listeners after painting. Never draw an
                    // actionable drop target on the first frame without focus.
                    e.dock.cancel_main_drag_from(w.window_handle());
                    e.release_vertex_key();
                    e.mesh_snap.vertex_latched = false;
                }
            }
            if !w.is_window_active() {
                e.main_focus_lost(e.detached(Group::Inspector));
                e.resizing = None;
                e.dock.split_resize = None;
            } else if vertex_context {
                e.snap_pointer_progress();
            } else {
                e.snap_pointer_end(None);
            }
        }
        let name = e
            .link
            .as_ref()
            .and_then(|l| l.root.file_name())
            .and_then(|n| n.to_str())
            .unwrap_or("Project")
            .to_string();
        let playing = e.state["playing"] == true;
        let paused = e.state["paused"] == true;
        let selected = &e.state["selection"];
        let active = selected["id"].as_str();
        let top = strip()
            .h(px(37.))
            .px_2()
            .gap_1()
            .child(
                div()
                    .font_weight(FontWeight::BOLD)
                    .text_color(rgb(0x91b2ff))
                    .child("◈  MAGS"),
            )
            .child(control(cx, "editor-home", format!("{}  ▾", name.chars().take(20).collect::<String>()), Command::ProjectPicker, false))
            .when(width > 1040., |d| {
                d.child(label(format!("⑂  {}", e.branch)).max_w(px(155.)).truncate())
            })
            .child(control(cx, "save", "Save", Command::Save, false))
            .child(control(cx, "undo", "↶ Undo", Command::Undo, false))
            .child(control(cx, "redo", "↷ Redo", Command::Redo, false))
            .child(div().flex_1())
            .child(control(
                cx,
                "play",
                if playing { "■ Stop" } else { "▶ Play" },
                Command::Play,
                true,
            ))
            .child(control(
                cx,
                "pause",
                if paused { "Resume" } else { "Ⅱ Pause" },
                Command::Pause,
                paused,
            ))
            .child(control(cx, "step", "▷│", Command::Step, false))
            .child(div().flex_1())
            .when(width > 920., |d| {
                d.child(control(
                    cx,
                    "outputs",
                    "▧   Preview",
                    Command::Page(Tab::Review),
                    reviewing,
                ))
            })
            .child(
                div()
                    .id("find-command")
                    .bg(rgb(SURFACE))
                    .rounded_md()
                    .px_3()
                    .py_1()
                    .cursor_pointer()
                    .child(format!("⌕   Find tool     {} K", palette::MOD_LABEL))
                    .on_click(cx.listener(|s, _, w, cx| s.open_palette(w, cx))),
            )
            .child(control(
                cx,
                "layout",
                format!("{:?}  ▾", e.mode),
                Command::ManageLayouts,
                false,
            ))
            .child(control(
                cx,
                "settings",
                "⚙",
                Command::Page(Tab::Settings),
                false,
            ));
        if reviewing && !review_beside_scene {
            if std::mem::take(&mut e.search.to_review) {
                w.focus(&pane_focus, cx);
            }
            let tabs = strip()
                .child(control(
                    cx,
                    "return-scene",
                    "◇   Scene",
                    Command::Panel(Panel::Scene),
                    false,
                ))
                .child(control(
                    cx,
                    "return-game",
                    "Game",
                    Command::Panel(Panel::Game),
                    false,
                ))
                .child(control(
                    cx,
                    "to-forge",
                    "Asset Forge",
                    Command::Page(Tab::Forge),
                    false,
                ))
                .child(control(
                    cx,
                    "asset-review",
                    "▧   Asset review",
                    Command::Page(Tab::Review),
                    true,
                ))
                .child(div().flex_1())
                .when(width > 940., |d| d.child(label("Preview before import")))
                .child(e.review_size_control(false, cx))
                .child(control(
                    cx,
                    "exit-preview",
                    "Close   ×",
                    Command::Cancel,
                    false,
                ));
            return col()
                .flex_1()
                .text_xs()
                .bg(rgb(SEAM))
                .children(marker)
                .child(top)
                .child(tabs)
                .child(if let Some(reference) = tool_inspector {
                    let side = (width * 0.25).clamp(230., 355.);
                    row()
                        .flex_1()
                        .min_h_0()
                        .items_stretch()
                        .child(self.output_page((width - side).max(320.), height, cx))
                        .child(reference.flex_none().w(px(side)))
                        .into_any_element()
                } else {
                    self.output_page(width, height, cx).into_any_element()
                });
        }
        let split = main && self.tab == Tab::Home && e.mode == Mode::Playtest && !e.maximized;
        let show_log = e.mode == Mode::Playtest && !e.journal.browsing && !e.maximized;
        let workspace = col()
            .flex_none()
            .border_t_1()
            .border_color(rgb(SEAM))
            .child(strip().child(control(
                cx,
                "workspace",
                "▤  Workspace   ↗",
                Command::Page(Tab::Workspace),
                false,
            )))
            .child(
                col()
                    .gap_2()
                    .p_3()
                    .child(div().truncate().child(format!("⑂   {}", e.branch)))
                    .child(label(checkpoint).truncate())
                    .child(label(if e.connected {
                        format!("Unity    {}", e.version)
                    } else {
                        "Unity    Offline".into()
                    }))
                    .child(label(if e.lab.is_some() {
                        "Codex    Lab offline"
                    } else {
                        "Codex    See Activity"
                    })),
            );
        let solo_left = floating == Some(Group::Hierarchy)
            || (e.maximized && e.panel == Panel::Hierarchy && page.is_none());
        let solo_right = floating == Some(Group::Inspector)
            || (e.maximized && e.panel == Panel::Inspector && page.is_none());
        let solo_bottom =
            e.maximized && matches!(e.panel, Panel::Project | Panel::Console) && page.is_none();
        let solo_view = e.maximized && !solo_left && !solo_right && !solo_bottom;
        let tools_open = main && page.is_some();
        let show_rail = tools_open && !e.dock.tree && stacked.is_none();
        let tree = if stacked.is_some() {
            e.rail_measure("rail-hierarchy", tree).on_mouse_down(MouseButton::Left, cx.listener(
                |s, _, _, _| s.editor.dock.tree = true,
            ))
        } else {
            tree
        };
        let workspace = if stacked.is_some() {
            e.rail_measure("rail-workspace", workspace)
        } else {
            workspace
        };
        let left = col()
            .when(split, |d| d.flex_1())
            .when(!split, |d| {
                d.w(px(if solo_left {
                    width
                } else {
                    (width * e.split).clamp(155., 390.)
                }))
                .flex_none()
            })
            .child(
                if both_available {
                    e.rail_header(self.tab, rail - 5., stacked.is_some(), cx)
                } else {
                    strip()
                    .when(tools_open, |d| {
                        d.child(dock_button(cx, "dock-tree", "Hierarchy", !show_rail, |s| {
                            s.editor.dock.tree = true;
                            s.editor.dock.select_scene();
                            s.editor.panel = Panel::Hierarchy;
                        }))
                        .child(dock_button(
                            cx,
                            "dock-tools",
                            "Tools",
                            show_rail,
                            |s| {
                                s.editor.dock.tree = false;
                                s.editor.dock.scene_focus = false;
                            },
                        ))
                    })
                    .when(!tools_open, |d| {
                        d.child(control(
                            cx,
                            "hierarchy",
                            "Hierarchy",
                            Command::Panel(Panel::Hierarchy),
                            e.panel == Panel::Hierarchy,
                        ))
                        .child(control(
                            cx,
                            "tools",
                            "Tools",
                            Command::Page(Tab::Tools),
                            false,
                        ))
                    })
                    .child(div().flex_1())
                }
                    .child(control(
                        cx,
                        "float-tree",
                        if main { "↗" } else { "Dock" },
                        Command::Float(Group::Hierarchy),
                        false,
                    )),
            )
            .when(show_rail, |d| {
                d.child(routes::rail(self.tab, e.open_family, &e.tool_list, None, cx))
            })
            .when(!show_rail, |d| d.child(tree))
            .when_some(stacked, |d, h| d.child(e.stacked_tools(self.tab, h, w, cx)))
            .when(!split, |d| d.child(workspace));
        if floating == Some(Group::Hierarchy) {
            return left.h_full();
        }
        let path = e.tree.selected_path(active);
        let title = if let Some(count) = e.state["selectionGroup"]["count"].as_u64() {
            format!("{count} objects selected")
        } else {
            path.as_deref()
                .and_then(|p| p.rsplit("  /  ").next())
                .or_else(|| selected["name"].as_str())
                .unwrap_or("Select an object")
                .to_owned()
        };
        let mut inspector = div()
            .flex()
            .flex_col()
            .min_w_0()
            .flex_none()
            .w_full()
            .gap_2()
            .p_2()
            .when(split, |d| d.gap_1().p_1())
            .child(
                row()
                    .id("object-path")
                    .map(|d| hierarchy::measured(e, if selected.is_null() {
                        "group-object-title"
                    } else {
                        "single-object-title"
                    }, d))
                    .gap_2()
                    .when_some(path, |d, path| d.tooltip(crate::app::perf::tip(path)))
                    .child("◇")
                    .child(
                        div()
                            .min_w_0()
                            .truncate()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(title),
                    ),
            );
        if !selected.is_null() {
            let target = components::scrub::Scrub::painted(e);
            inspector = inspector
                .child(label(if selected["prefab"] == true {
                    "Prefab instance  ·  Local"
                } else {
                    "Scene object  ·  Local"
                }))
                .child(div().h(px(1.)).bg(rgb(BORDER)))
                .child("⌖   Transform");
            for (index, field) in ["position", "rotation", "scale", "light"]
                .into_iter()
                .enumerate()
            {
                let light = field == "light";
                if light && (!selected["light"].is_number() || e.state["propertyEditing"] != true) {
                    continue;
                }
                let mut line = row().child(
                    div()
                        .w(px(55.))
                        .child(["Position", "Rotation", "Scale", "Light"][index]),
                );
                for (axis, letter) in ["X", "Y", "Z"].into_iter().enumerate() {
                    if light && axis != 0 {
                        continue;
                    }
                    let letter = if light { "Intensity" } else { letter };
                    let value = if light {
                        selected["light"].as_f64()
                    } else {
                        selected[field][axis].as_f64()
                    }
                    .unwrap_or_default();
                    let shown = e
                        .drag
                        .as_ref()
                        .filter(|d| d.field == field && d.axis == axis)
                        // A world or centered drag can affect multiple local components.
                        // Keep the confirmed pose here and show the drag delta in Scene.
                        .filter(|d| d.handle.is_none() || e.state.get("handleModes").is_none())
                        .map_or(value, |d| d.value);
                    let painted = target.clone();
                    line = line.child(
                        row()
                            .id(("axis", index * 3 + axis))
                            .flex_1()
                            .px_1()
                            .h(px(23.))
                            .rounded_sm()
                            .bg(rgb(SEAM))
                            .when(painted.is_some(), |d| {
                                d.cursor_ew_resize()
                                    .when(e.drag.is_none(), |d| d.hover(|d| d.bg(rgb(COBALT))))
                                    .when(
                                        e.drag.as_ref().is_some_and(|drag| {
                                            drag.axis == axis && drag.field == field
                                                && (drag.handle.is_none() || e.state.get("handleModes").is_none())
                                        }),
                                        |d| d.bg(rgb(COBALT)),
                                    )
                            })
                            .child(label(letter))
                            .child(format!("{shown:.2}"))
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |s, ev: &MouseDownEvent, w, cx| {
                                    if !w.is_window_active()
                                        || !s.editor_visible()
                                        || !s.editor_unobstructed()
                                        || !painted.as_ref().is_some_and(|t| {
                                            t.current(&s.editor, field, axis, value)
                                        })
                                    {
                                        return;
                                    }
                                    w.focus(&s.pane_focus(w), cx);
                                    let e = &mut s.editor;
                                    e.dock.select_scene();
                                    e.panel = Panel::Inspector;
                                    e.drag = Some(Drag {
                                        field,
                                        axis,
                                        origin: f32::from(ev.position.x),
                                        handle: None,
                                        initial: value,
                                        value,
                                        token: None,
                                        preview_since: None,
                                        finish: None,
                                    });
                                    e.object("begin", json!({}));
                                    if !e.busy {
                                        e.drag = None;
                                    }
                                    cx.notify();
                                }),
                            ),
                    );
                }
                inspector = inspector.child(line);
            }
            if let Some(issue) = selected["hierarchyIssue"].as_str() {
                inspector = inspector.child(label(issue.to_owned()).text_color(rgb(WARN)));
            } else if target.is_some() && !split {
                inspector = inspector.child(label("Drag a value   ·   Esc cancels"));
            }
            if let Some(light) = selected["light"]
                .as_f64()
                .filter(|_| e.state["propertyEditing"] != true)
            {
                inspector = inspector
                    .child(div().h(px(1.)).bg(rgb(BORDER)))
                    .child(format!("☀   Light        Intensity  {light:.2}"));
            }
        }
        // Give the scroll view two intrinsically sized children. A clipped
        // flex column hides lower fields and reports no overflow to GPUI.
        let cards = div()
            .flex()
            .flex_col()
            .min_w_0()
            .flex_none()
            .w_full()
            .px_2()
            .pb_2()
            .when(split, |d| d.px_1().pb_1())
            .child(components);
        let inspector = {
            col().flex_1().child(
                div()
                    .id("inspector-scroll")
                    .flex()
                    .flex_col()
                    .min_h_0()
                    .flex_1()
                    .track_scroll(&e.components.scroll)
                    .overflow_y_scroll()
                    .child(inspector)
                    .child(cards),
            )
        };
        // Home has no separate tool page. Show a requested tool in the same
        // Inspector slot (including when detached). Closing its reference
        // restores the existing object selection and component scroll.
        let home_tool = if self.tab == Tab::Home && page.is_none() {
            tool_inspector.take()
        } else {
            None
        };
        let home_inputs = home_tool.is_some();
        let object_pinned = pinned_inspector.is_some();
        let inspector = home_tool.or(pinned_inspector).unwrap_or(inspector);
        let previewing_reference = request_preview.is_some();
        let inspection = col()
            .flex_1()
            .child(
                pane(if previewing_reference { "Reference" } else if home_inputs { "Inputs" } else { "Inspector" })
                    .when(playing, |d| d.child(label("Read only")))
                    .child(div().flex_1())
                    .when(!previewing_reference && !home_inputs && !object_pinned && e.components.scroll.max_offset().y > px(0.), |header| {
                        header
                            .child(inspector_page(&e.components.scroll, false, cx))
                            .child(inspector_page(&e.components.scroll, true, cx))
                    })
                    .when_some(pin_control.filter(|_| !previewing_reference && !home_inputs), |header, pin| header.child(pin))
                    .child(control(
                        cx,
                        "float-inspector",
                        if main { "↗" } else { "Dock" },
                        Command::Float(Group::Inspector),
                        false,
                    )),
            )
            .child(if let Some(preview) = request_preview {
                div()
                    .id("docked-request-preview")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .p_2()
                    .child(preview)
                    .into_any_element()
            } else {
                inspector.into_any_element()
            });
        let mut agent = col().child(
            strip()
                .child(control(
                    cx,
                    "agent",
                    "Agent",
                    Command::Page(Tab::Activity),
                    false,
                ))
                .child(control(
                    cx,
                    "workflows",
                    "Workflows",
                    Command::Page(Tab::Workflows),
                    false,
                ))
                .child(control(
                    cx,
                    "reviews",
                    if split { "Approvals" } else { "Review" },
                    Command::Page(Tab::Review),
                    false,
                ))
                .when(width > 1240. || split, |d| {
                    d.child(control(
                        cx,
                        "blueprint",
                        "Blueprint",
                        Command::Page(Tab::Blueprint),
                        false,
                    ))
                }),
        );
        let idea = self
            .model
            .selected_idea
            .as_ref()
            .and_then(|key| self.model.ideas.get(key));
        let mut composer = col()
            .id("editor-request-composer")
            .overflow_y_scroll()
            .gap_2()
            .p_3()
            .flex_1();
        if split {
            if let Some(v) = idea {
                use studio_core::dag::TaskStatus;
                let count = |status| v.nodes.iter().filter(|n| n.status == status).count();
                let gate = if v.quick {
                    "Quick Edit".to_owned()
                } else {
                    v.gate
                        .as_ref()
                        .map(|g| format!("{g:?}"))
                        .unwrap_or_else(|| "No decision".into())
                };
                composer = composer
                    .child(
                        row()
                            .child(
                                div()
                                    .min_w_0()
                                    .truncate()
                                    .flex_1()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child(v.title.clone()),
                            )
                            .child(label(gate)),
                    )
                    .child(label(format!(
                        "{} of {} done     {} running     {} for review     {} failed",
                        count(TaskStatus::Done),
                        v.nodes.len(),
                        count(TaskStatus::Running),
                        count(TaskStatus::AwaitingReview),
                        count(TaskStatus::Failed)
                    )));
            } else {
                composer =
                    composer
                        .child("No workflow selected")
                        .child(label(if e.lab.is_some() {
                            "Codex is offline in this test project."
                        } else {
                            "Open Workflows to follow a task while you play."
                        }));
            }
        } else {
            composer =
                composer
                    .child(if e.lab.is_some() {"◈   Codex   ·   Offline"} else {"◈   Codex   ·   Orchestrator"})
                    .child(row().child(label("Pin"))
                        .child(guarded_control(cx, "pin-draft-scene", "Scene", Command::PinScene, false,
                            Some(draft_context::PaintedPin::capture(e, Command::PinScene))))
                        .child(guarded_control(cx, "pin-draft-asset", "Asset", Command::PinAsset, false,
                            Some(draft_context::PaintedPin::capture(e, Command::PinAsset))))
                        .child(guarded_control(cx, "pin-draft-check", "Log", Command::PinDiagnostics, false,
                            Some(draft_context::PaintedPin::capture(e, Command::PinDiagnostics)))));
        }
        let send = div()
            .id("send")
            .px_3()
            .py_1()
            .rounded_md()
            .bg(rgb(COBALT))
            .cursor_pointer()
            .child("Send   ↵")
            .on_click(cx.listener(|s, _, _, cx| s.run_cmd(palette::Cmd::Send, cx)));
        if !split || e.lab.is_none() {
            composer = composer
                .child(div().flex_1())
                .child({
                    let field = self.prompt.clone().into_any_element();
                    #[cfg(debug_assertions)]
                    let field = if e.lab.is_some() && std::env::var("MAGS_CHECK_INPUT").as_deref() == Ok("keyboard-guards") {
                        let targets = e.lab_targets.clone();
                        div().relative().child(field).child(canvas(|_,_,_| {}, move |bounds, _, _, _| {
                            targets.borrow_mut().insert("guard-prompt", bounds);
                        }).absolute().top_0().left_0().size_full()).into_any_element()
                    } else { field };
                    field
                })
                .children(request_references)
                .child(row().flex_wrap().children(add_request_images).child(div().flex_1())
                    .when_some(draft_ticket, |d, ticket| {
                        d.child(crate::widgets::button("save-local-draft", "Save draft", crate::widgets::theme::MUTED)
                            .tooltip(super::super::perf::tip("Save text and module notes on this computer"))
                            .on_click(cx.listener(move |s, _, w, cx| {
                                if w.is_window_active() && cx.active_window() == Some(w.window_handle())
                                    && w.pending_input().is_none() {
                                    s.run_cmd(palette::Cmd::SaveLocalDraft(ticket.clone()), cx);
                                }
                            })))
                    })
                    .child(send));
        } else {
            composer = composer.child(div().flex_1()).child(
                row()
                    .child(control(
                        cx,
                        "playtest-tools",
                        "Browse tools",
                        Command::Page(Tab::Tools),
                        false,
                    ))
                    .child(control(
                        cx,
                        "playtest-outputs",
                        "Inspect outputs",
                        Command::Page(Tab::Review),
                        false,
                    )),
            );
        }
        agent = agent.child(composer);
        if floating == Some(Group::Inspector) {
            let right = col().child(inspection).when(e.mode != Mode::Playtest, |d| {
                d.child(agent.h(px((height * 0.34).max(150.))))
            });
            return Self::editor_pointer(right.size_full(), width, height, rail, cx);
        }
        let nav_active = e.picture.as_ref().is_some_and(|p| e.navigable(p.stream));
        let mut bar = strip()
            .child(control(
                cx,
                "scene",
                "◇  Scene",
                Command::Panel(Panel::Scene),
                self.tab == Tab::Home && e.mode != Mode::Playtest,
            ))
            .child(control(
                cx,
                "game",
                "Game",
                Command::Panel(Panel::Game),
                self.tab == Tab::Home && e.mode == Mode::Playtest,
            ))
            .when(nav_active && !split, |d| {
                d.child(dock_button(cx, "home-camera", "Reset view", false, |s| {
                    s.editor.reset_camera()
                }))
            })
            .child(div().flex_1())
            .child(control(
                cx,
                "still",
                e.still_label(),
                Command::Still,
                false,
            ))
            .child(control(cx, "retry", "Retry", Command::Retry, false));
        let show_open = e.lab.is_none();
        #[cfg(debug_assertions)]
        let show_open = show_open || input_check::fallback::simulated_pid(e).is_some();
        if playing && e.mode == Mode::Playtest {
            bar = bar.child(control(
                cx,
                "focus-game",
                "Focus Unity Game",
                Command::FocusGame,
                false,
            ));
        } else if show_open {
            let open = div()
                .id("open-unity")
                .cursor_pointer()
                .child("Open in Unity ↗")
                .on_click(cx.listener(|s, _, _, cx| s.run_cmd(palette::Cmd::OpenUnity, cx)));
            #[cfg(debug_assertions)]
            let open = input_check::fallback::button("fallback-open",open,cx);
            bar = bar.child(open);
        }
        // A tool can be wider than the Scene. Budget the toolbar against
        // the actual image column, including the narrow lower-dock layout.
        let scene_width = if docked {
            geometry.camera_width()
        } else {
            width
                - rail
                - if e.detached(Group::Inspector) {
                    0.
                } else {
                    (width * e.right).clamp(240., 540.) + 5.
                }
        };
        let modes = e.state.get("handleModes").is_some() && (1..=3).contains(&e.tool);
        let two_rows = modes && scene_width < if e.mesh_snap_capable() { 640. } else { 525. };
        let mode_buttons = modes.then(|| {
            row()
                .flex_none()
                .child(handle_control(
                    e,
                    cx,
                    "handle-center",
                    Command::HandleCenter,
                ))
                .child(handle_control(
                    e,
                    cx,
                    "handle-global",
                    Command::HandleGlobal,
                ))
                .child(snap::control(e, self.backend.studio().as_ref(), cx))
                .children(mesh_snap::toolbar(e, cx))
        });
        let mut tools = strip();
        for (i, (id, icon)) in [
            ("view", "✥"),
            ("move", "↔"),
            ("rotate", "↻"),
            ("scale", "⤢"),
            ("rect", "□"),
            ("transform", "◇"),
        ]
        .into_iter()
        .enumerate()
        {
            let cmd = Command::Tool(i);
            let chord = shortcuts::key(cmd);
            let text = if chord.chars().count() == 1 {
                chord
            } else {
                icon.to_owned()
            };
            tools = tools.child(control(cx, id, text, cmd, e.tool == i));
        }
        let tool_name = [
            "View",
            "Move",
            "Rotate",
            "Scale",
            "Rect · Unity",
            "Transform",
        ][e.tool];
        let snap = snap::hint(e, scene_width >= if two_rows { 395. } else { 825. });
        let hint = if !modes {
            if snap.is_empty() {
                "Local".into()
            } else {
                format!("Local  ·  {snap}")
            }
        } else if let Some(d) = e.drag.as_ref().filter(|d| d.handle.is_some()) {
            let unit = match e.tool {
                2 => "°",
                3 => "×",
                _ => " m",
            };
            format!("Δ {:+.2}{unit}", d.value - d.initial)
        } else {
            snap
        };
        let mut second = None;
        if let Some(buttons) = mode_buttons {
            if two_rows {
                second = Some(
                    strip()
                        .child(buttons)
                        .child(div().flex_1())
                        .child(label(hint.clone()).min_w_0().truncate()),
                );
            } else {
                tools = tools.child(buttons);
            }
        }
        tools = tools
            .when(!modes || two_rows || scene_width >= 650., |d| {
                d.child(label(tool_name).min_w_0().truncate())
            })
            .child(div().flex_1())
            .when(scene_width >= 730. && e.state["handleModes"]["alignToView"] == 1, |d| {
                let cmd = Command::AlignSelection;
                if let Err(reason) = e.align_request(now()) {
                    d.child(div().id("scene-align").px_2().text_color(rgb(MUTED))
                        .child("Align to view").tooltip(crate::app::perf::tip(reason)))
                } else {
                    d.child(control(cx, "scene-align", "Align to view", cmd, false))
                }
            })
            .when_some(e.follow_state(), |d, locked| {
                d.child(control(
                    cx,
                    "scene-follow",
                    if locked { "Following" } else { "Follow" },
                    Command::Follow,
                    locked,
                ))
            })
            .when(
                !docked && width > 1040. && (!modes || scene_width >= 510.),
                |d| {
                    d.child(control(
                        cx,
                        "frame-selection",
                        "Frame",
                        Command::Frame,
                        false,
                    ))
                },
            )
            .when(scene_width >= if modes { 615. } else { 425. }, |d| {
                d.child(label(hint).min_w_0().truncate())
            });
        if e.connected && !e.modern {
            tools = strip().child(label(
                "Legacy AgentBridge   ·   Read-only hierarchy   ·   Use Still or open Unity",
            ));
        }
        let tools = col().flex_none().child(tools).children(second).children(mesh_snap::strip(e, cx));
        let mut viewport = col()
            .relative()
            .flex_1()
            .items_center()
            .justify_center()
            .bg(rgb(0x14171c))
            .when(e.still.is_some() || e.cached.is_some(), |surface| {
                surface.on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|app, _, w, cx| {
                        let focus = app.pane_focus(w);
                        w.focus(&focus, cx);
                        app.editor.dock.select_scene();
                        app.editor.panel = Panel::Scene;
                        cx.notify();
                    }),
                )
            });
        let single = if let Some(path) = &e.still {
            viewport = viewport.child(
                img(path.clone())
                    .size_full()
                    .object_fit(gpui::ObjectFit::Contain),
            );
            "Camera still".to_owned()
        } else if let Some(shot) = e.cached.as_ref() {
            viewport = viewport.child(
                img(shot.image.clone())
                    .size_full()
                    .object_fit(gpui::ObjectFit::Contain),
            );
            #[cfg(debug_assertions)]
            if reviewing && e.lab.is_some() && std::env::var_os("MAGS_CHECK_REVIEW_SCENE").is_some() {
                let hits = e.lab_targets.clone();
                viewport = viewport.child(canvas(|_, _, _| {}, move |bounds, _, _, _| {
                    hits.borrow_mut().insert("review-saved-scene", bounds);
                }).absolute().top_0().left_0().size_full());
            }
            viewport = viewport.children(tool_dock::edges::mark(e, "tool-drag-scene"));
            shot.label(e.connected)
        } else if let Some(frame) = &e.picture {
            let age = now().saturating_sub(frame.capture);
            let live = e.connected && age < 1000;
            let seq = frame.seq;
            let stream = frame.stream;
            let capture = frame.capture;
            let lab = e.lab.is_some();
            let camera_bounds = e.camera_bounds.clone();
            let paint_rate = e.paint_rate.clone();
            let ack = frame.camera_ack.unwrap_or_default();
            let gizmo = e.gizmo(frame);
            let outline = e.selection_outline(frame);
            let last_ack = e.last_camera_ack.clone();
            let aligned_image = e.align_paint.clone();
            let view = align::PaintedView::from_scene(e, frame);
            #[cfg(debug_assertions)]
            let comparison = (lab && matches!(std::env::var("MAGS_CHECK_INPUT").as_deref(), Ok("sweep" | "flight")))
                .then(|| (e.lab_pixels.clone(), frame.image.clone()));
            let fps = paint_rate
                .borrow()
                .read(stream, Instant::now())
                .filter(|_| live)
                .map(|f| format!("   {f:.1} fps"))
                .unwrap_or_default();
            let dock_trace = if lab && tools_open {
                match self.tab {
                    Tab::Lighting => Some("lighting"),
                    Tab::Materials => Some("materials"),
                    Tab::Review => Some("review"),
                    Tab::Cutscenes => Some("storyboard"),
                    _ => None,
                }
            } else {
                None
            };
            let activity = e.activity.clone();
            let snapping = e.mesh_snap.owns_input();
            let snap_marks = mesh_snap::markers(e);
            viewport = viewport
                .when(nav_active && !snapping, |d|camera::surface(d,stream,cx))
                .when(live && !playing && !snapping && e.modern && !e.showing_reference(), |d| {
                    d.cursor_pointer().on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |app, event: &MouseDownEvent, w, cx| {
                            let focus = app.pane_focus(w);
                            let e = &mut app.editor;
                            if e.busy
                                || e.drag.is_some()
                                || e.showing_reference()
                                || !e.connected
                                || now().saturating_sub(capture) >= 1000
                                || e.state["playing"] != false
                            {
                                return;
                            }
                            let Some((x, y)) = e
                                .camera_bounds
                                .get()
                                .and_then(|bounds| pick_point(bounds, event.position))
                            else {
                                return;
                            };
                            w.focus(&focus, cx);
                            e.release();
                            e.dock.select_scene();
                            e.panel = Panel::Scene;
                            if e.start_camera(stream,event,(x,y)) {cx.notify();return;}
                            if e.snap_pointer_down((x, y), event.modifiers) {
                                cx.stop_propagation();
                                cx.notify();
                                return;
                            }
                            if let (Some(overlay),Some(bounds))=(gizmo,e.camera_bounds.get()) {
                                if let Some(handle)=overlay.hit(bounds,event.position) {
                                    if handle.field == "position" && e.reject_unsupported_snap(event.modifiers) {
                                        cx.stop_propagation();
                                        cx.notify();
                                        return;
                                    }
                                    e.start_handle(handle,overlay.revision(),stream);
                                    cx.stop_propagation();
                                    cx.notify();
                                    return;
                                }
                            }
                            e.object(
                                "pick",
                                json!({"x":x,"y":y,"sequence":seq,"stream":stream,"treeRevision":e.tree_revision}),
                            );
                            cx.notify();
                        }),
                    )
                })
                .child(
                    img(frame.image.clone())
                        .size_full()
                        .object_fit(gpui::ObjectFit::Contain),
                )
                .child(
                    canvas(
                        |_, _, _| {},
                        move |bounds: Bounds<Pixels>, _, window, _| {
                            camera_bounds.set(Some(bounds));
                            if let Some(shape)=outline { shape.paint(bounds,window); }
                            if let Some(overlay)=gizmo { overlay.paint(bounds,window); }
                            snap_marks.paint(bounds,window);
                            if bounds.size.width > px(0.) && bounds.size.height > px(0.) {
                                aligned_image.set(view);
                                activity.mark(None);
                                paint_rate.borrow_mut().mark(stream,seq,Instant::now());
                                if let Some(name)=dock_trace {println!("MAGS_DOCK {name} {seq} {} {}",f32::from(bounds.size.width),f32::from(bounds.size.height));}
                                if !lab {
                                    return;
                                }
                                let stamp = now();
                                #[cfg(debug_assertions)]
                                if let Some((saved,image))=&comparison {
                                    let mut before=saved.borrow_mut();
                                    if before.as_ref().is_none_or(|(old,prior,_)| (*old,*prior)!=(stream,seq)) {
                                        let different=before.as_ref().is_some_and(|(old,_,last)|{
                                            *old==stream && last.as_bytes(0).zip(image.as_bytes(0)).is_some_and(|(a,b)|a!=b)
                                        });
                                        println!("MAGS_DELTA {stream} {seq} {}",u8::from(different));
                                        *before=Some((stream,seq,image.clone()));
                                    }
                                }
                                if ack>0 && last_ack.replace(ack)!=ack {
                                    println!("MAGS_VIEW {stream} {seq} {ack} {stamp}");
                                }
                                println!(
                                    "MAGS_FRAME {seq} {} {stamp}",
                                    stamp.saturating_sub(capture)
                                );
                            }
                        },
                    )
                    .absolute()
                    .size_full(),
                )
                .when(live && snapping, |d| mesh_snap::surface(d,cx));
            let kind = if !live {
                "Stale camera"
            } else if e.drag.is_some() {
                if frame.transform_preview
                    && e.drag
                        .as_ref()
                        .and_then(|d| d.preview_since.zip(frame.camera_ack))
                        .is_some_and(|(first, ack)| ack >= first)
                {
                    if tools_open { "Preview · release to apply" } else { "Mesh preview · release to apply" }
                } else {
                    "Updates on release"
                }
            } else if playing || tools_open {
                "Camera preview"
            } else {
                "Camera preview · Mesh / bounds"
            };
            let quality = if frame.size == PreviewSize::Compact { " · 540p" } else { "" };
            let dropped = frame.drops + e.missed;
            if let Some(fly) = e.camera_drag.as_ref().and_then(|d| d.fly_status(tools_open || scene_width < 630.)) {
                format!("{fly}{fps}")
            } else if tools_open {
                format!("{kind}{quality}{fps}  {age} ms  {dropped} drops")
            } else {
                let help = if nav_active && !split && width > 1060. {
                    "   ·   Hold right + WASD to fly"
                } else {
                    ""
                };
                format!("{kind}{quality}{fps}   #{seq}   {age} ms   {dropped} dropped{help}")
            }
        } else if e.connected && e.cache_request.is_some() {
            "Looking for a saved capture…".into()
        } else if e.connected && e.missing_capture {
            "No readable saved still · open this project in Unity".into()
        } else if e.connected && !e.can_capture_still() {
            "No frames · choose Saved still or open Unity".into()
        } else if e.connected {
            "No frames · choose Still or Retry".into()
        } else {
            let looking = e.cache_request.is_some();
            let message = if looking {
                "Looking for a saved capture…"
            } else if e.missing_capture {
                "No readable capture for this project"
            } else {
                "Connect Unity for a live Scene"
            };
            let actions = row()
                .flex_wrap()
                .justify_center()
                .child(control(cx, "scene-reconnect", "Retry", Command::Retry, false))
                .when(e.lab.is_none(), |d| {
                    d.child(control(cx, "scene-open-unity", "Open in Unity", Command::OpenUnity, true))
                })
                .child(control(
                    cx, "scene-open-still",
                    if looking { "Cancel" } else { "Show saved still" },
                    Command::Still, e.lab.is_some(),
                ));
            viewport = viewport.child(
                col()
                    .items_center()
                    .bg(rgb(0x14171c))
                    .gap_2()
                    .p_2()
                    .child(div().font_weight(FontWeight::SEMIBOLD).child(message))
                    .child(label("You can browse Project assets offline."))
                    .child(actions),
            );
            "Unity offline · Scene editing unavailable".into()
        };
        #[cfg(debug_assertions)]
        let viewport = input_check::fallback::surface(viewport, e, Some(&single));
        let mut bar = Some(bar);
        let scene = if split {
            col()
                .flex_1()
                .child(bar.take().unwrap())
                .child(viewport)
                .child(
                    row()
                        .h(px(23.))
                        .flex_none()
                        .px_2()
                        .child(label(single.clone()).truncate()),
                )
        } else {
            viewport
        };
        let views = row().flex_1().min_h_0().items_stretch().child(scene).when(
            self.tab==Tab::Home && e.mode == Mode::Playtest,
            |d| {
                let mut game = col()
                    .flex_1()
                    .bg(rgb(0x14171c))
                    .border_l_1()
                    .border_color(rgb(SEAM));
                let status = e.game_status(now());
                game = game.child(pane(status.title));
                if let Some(frame) = status.frame {
                    let seq = frame.seq;
                    let capture = frame.capture;
                    let trace = e.lab.is_some();
                    let activity = e.activity.clone();
                    let painted_bounds = e.game_bounds.clone();
                    let hit_bounds = painted_bounds.clone();
                    game = game
                        .child(
                            div()
                                .id("game-screen")
                                .min_h_0()
                                .flex_1()
                                .relative()
                                .when(e.game_ready() && !e.capture, |d| d.cursor_pointer())
                                .child(
                                    img(frame.image.clone())
                                        .size_full()
                                        .object_fit(gpui::ObjectFit::Contain),
                                )
                                .child(
                                    canvas(
                                        |_, _, _| {},
                                        move |bounds: Bounds<Pixels>, _, w, _| {
                                            painted_bounds.set(Some(bounds));
                                            if bounds.size.width > px(0.)
                                                && bounds.size.height > px(0.)
                                            {
                                                let stamp = now();
                                                let age = stamp.saturating_sub(capture);
                                                activity.mark(
                                                    (w.is_window_active() && age < 1000)
                                                        .then_some(seq),
                                                );
                                                if trace {
                                                    println!("MAGS_GAME_FRAME {seq} {age} {stamp}");
                                                }
                                            }
                                        },
                                    )
                                    .absolute()
                                    .top_0()
                                    .left_0()
                                    .size_full(),
                                )
                                .on_click(cx.listener(move |s, ev: &gpui::ClickEvent, w, cx| {
                                    let gpui::ClickEvent::Mouse(click) = ev else {
                                        return;
                                    };
                                    if s.editor.lab.is_some(){println!("MAGS_GAME_CLICK at={:?} bounds={:?} active={} ready={}",click.up.position,hit_bounds.get(),w.is_window_active(),s.editor.game_ready());}
                                    let Some(bounds) = hit_bounds.get() else {
                                        return;
                                    };
                                    if pick_point(bounds, click.down.position).is_none()
                                        || pick_point(bounds, click.up.position).is_none()
                                    {
                                        return;
                                    }
                                    if w.is_window_active()
                                        && s.editor.game_ready()
                                        && !s.editor.capture
                                    {
                                        w.focus(&s.pane_focus(w), cx);
                                        s.editor.record_play(playtest::Event::Capture(true));
                                        s.editor.capture = true;
                                        s.editor.keys.store(192, Ordering::Release);
                                        s.editor.panel = Panel::Game;
                                        cx.notify();
                                    }
                                })),
                        )
                        .child(
                            row().flex_none().h(px(23.)).px_2().bg(rgb(SURFACE)).child(
                                label(status.detail).min_w_0().truncate(),
                            ),
                        );
                } else {
                    game = game.child(div().p_3().child(label(status.detail)));
                }
                #[cfg(debug_assertions)]
                let game = input_check::fallback::surface(game, e, None);
                d.child(game)
            },
        );
        let bottom = if show_log {
            if e.journal.belongs_to(e.lab.as_deref(), self.backend.studio().as_ref()) {
                e.journal.panel(e, cx)
            } else {
                col().child(label("Waiting for this project’s Playtest events"))
            }
        } else {
            e.lower_page(
                floating == Some(Group::Assets)
                    || tool_row.is_some()
                    || (main
                        && self.tab == Tab::Home
                        && !e.detached(Group::Assets)
                        && !solo_view
                        && !solo_left
                        && !solo_right),
                &pane_focus,
                w,
                cx,
            )
        };
        let span = e.asset_row_height(self.tab, height);
        let lower = col()
            .child(
                strip()
                    .when(e.mode == Mode::Playtest, |d| {
                        d.child(control(
                            cx,
                            "playtest-log-tab",
                            "Playtests",
                            Command::Playtests,
                            show_log,
                        ))
                    })
                    .child(control(
                        cx,
                        "project",
                        "Project",
                        Command::Panel(Panel::Project),
                        !show_log && e.lower != Panel::Console,
                    ))
                    .when(e.mode != Mode::Playtest, |d| {
                        d.child(control(
                            cx,
                            "forge",
                            "Asset Forge",
                            Command::Page(Tab::Forge),
                            false,
                        ))
                    })
                    .child(control(
                        cx,
                        "console",
                        "Console",
                        Command::Console,
                        !show_log && e.lower == Panel::Console,
                    ))
                    .child(div().flex_1())
                    .when(tool_row.is_some(), |d| d.child(e.tool_column_control(self.tab, cx)))
                    .when(tool_row.is_some() && e.lower == Panel::Project, |d| {
                        d.child(dock_button(cx, "full-project", "Full Project", false, |s| {
                            if s.editor.tool_row_visible(s.tab) {
                                s.tab = Tab::Home;
                                s.editor.dock.leave_asset_row();
                                s.editor.panel = Panel::Project;
                                s.editor.tool_detail = None;
                            }
                        }).tooltip(crate::app::perf::tip("Open the full Project for renaming, moves and Git LFS review")))
                    })
                    .when(e.mode == Mode::Playtest, |d| {
                        d.child(control(
                            cx,
                            "test-workspace",
                            "Workspace",
                            Command::Page(Tab::Workspace),
                            false,
                        ))
                    })
                    .when(!show_log, |d| {
                        d.child(control(
                            cx,
                            "lower-find",
                            "⌕",
                            Command::FindBelow,
                            e.search.field.is_some(),
                        ))
                    })
                    .when(e.mode != Mode::Playtest, |d| {
                        d.child(control(cx, "edit-tests", "EditMode", Command::Tests, false))
                    })
                    .when(show_log && e.state["playing"] != true, |d| {
                        if e.connected && !e.busy && e.state["playing"] == false {
                            return d.child(control(cx, "edit-tests", "Run EditMode", Command::Tests, false));
                        }
                        let disabled = div().id("edit-tests-disabled").px_2().text_color(rgb(MUTED))
                            .tooltip(crate::app::perf::tip("Connect Unity and wait for Edit Mode before running tests.".to_owned()))
                            .child("EditMode");
                        #[cfg(debug_assertions)]
                        let disabled = playtest::qa::replay::measure("qa-disabled", disabled, cx);
                        d.child(disabled)
                    })
                    .when(main && (span.is_some() || scene_width >= 540.), |d| {
                        d.children(e.asset_span_control(self.tab, cx))
                    })
                    .child(control(
                        cx,
                        "float-bottom",
                        if main { "↗" } else { "Dock" },
                        Command::Float(Group::Assets),
                        false,
                    )),
            )
            .child(bottom);
        if floating == Some(Group::Assets) {
            return lower.size_full();
        }
        let body = if let Some(page) = page {
            let has_inputs = tool_inspector.is_some();
            let context = match e.dock.context {
                ContextTab::Preview(_) if paired_preview.is_none() => {
                    if has_inputs { ContextTab::Inputs } else { ContextTab::Inspector }
                }
                ContextTab::Inputs if !has_inputs => ContextTab::Inspector,
                t => t,
            };
            let tabs = strip()
                .when(has_inputs, |d| {
                    d.child(dock_button(
                        cx,
                        "dock-inputs",
                        "Inputs",
                        context == ContextTab::Inputs,
                        |s| {
                            s.editor.dock.context = ContextTab::Inputs;
                            s.editor.dock.scene_focus = false;
                        },
                    ))
                })
                .child(dock_button(
                    cx,
                    "dock-inspector",
                    "Inspector",
                    context == ContextTab::Inspector,
                    |s| {
                        s.editor.dock.select_scene();
                        s.editor.panel = Panel::Inspector;
                    },
                ))
                .child(dock_button(
                    cx,
                    "dock-agent",
                    "Codex",
                    context == ContextTab::Agent,
                    |s| {
                        s.editor.dock.context = ContextTab::Agent;
                        s.editor.dock.scene_focus = false;
                    },
                ));
            let details = if previewing_reference && !e.detached(Group::Inspector) {
                col().flex_1().child(inspection)
            } else {
                col().flex_1().child(tabs).child(match context {
                    ContextTab::Preview(_) => paired_preview.unwrap(),
                    ContextTab::Inputs => tool_inspector.unwrap(),
                    ContextTab::Agent => agent.flex_1(),
                    ContextTab::Inspector if e.detached(Group::Inspector) => {
                        col().p_2().child(control(
                            cx,
                            "bring-back",
                            "Dock Inspector",
                            Command::Float(Group::Inspector),
                            false,
                        ))
                    }
                    ContextTab::Inspector => inspection,
                })
            };
            let mut header = if detached_route {
                strip().child(label(routes::title(self.tab)))
            } else {
                strip().child(tool_dock::edges::grip(e, self.tab, self.backend.studio(), w, cx))
            };
            if let Some(owner) = Group::tool(active_group) {
                let tab = self.tab;
                header = header.child(div().id("tool-dock-window").cursor_pointer().px_2().py_1()
                    .rounded_md().hover(|d| d.bg(rgb(0x354868)))
                    .child(if detached_route { "Focus window" } else { "Open in window" })
                    .on_click(cx.listener(move |s, _, w, cx| {
                        if s.tab != tab || !s.editor_unobstructed() || !w.is_window_active()
                            || cx.active_window() != Some(w.window_handle())
                            || s.editor.windows.main != Some(w.window_handle())
                            || Group::tool(s.editor.layouts.tools[s.editor.mode as usize].tab_group(tab)) != Some(owner)
                        {
                            return;
                        }
                        if let Some(pane) = &s.editor.windows.panes[owner.index()] {
                            let focus = pane.focus.clone();
                            let handle = pane.handle;
                            let app = cx.weak_entity();
                            cx.defer(move |cx| {
                                if app.update(cx, |s, _| s.editor.owns_pane(owner, handle)).unwrap_or(false) {
                                    let _ = handle.update(cx, |_, w, cx| {
                                        w.activate_window();
                                        w.focus(&focus, cx);
                                    });
                                }
                            });
                        } else if s.editor.layouts.placement(s.editor.mode, owner).is_none() {
                            s.editor.toggle_window(owner);
                            cx.notify();
                        }
                    })));
            }
            for &tab in e
                .dock
                .history
                .iter()
                .skip(1)
                .filter(|t| !placement.has_tab(**t))
                .take(if (reviewing || e.mode == Mode::Studio) && geometry.tool_width < 550. { 0 }
                    else if geometry.tool_width > 695. { 2 } else { 1 })
            {
                let title = routes::title(tab);
                header = header.child(
                    div()
                        .id(SharedString::from(format!(
                            "tool-recent-{}",
                            nav::meta(tab).id
                        )))
                        .min_w_0()
                        .truncate()
                        .cursor_pointer()
                        .px_2()
                        .text_color(rgb(MUTED))
                        .hover(|d| d.text_color(rgb(TEXT)))
                        .child(title)
                        .on_click(cx.listener(move |s, _, w, cx| {
                            w.focus(&s.pane_focus(w), cx);
                            s.editor_command(Command::Page(tab), cx);
                        })),
                );
            }
            header = header
                .child(div().flex_1())
                .when(reviewing && !changes, |d| d.child(e.review_size_control(true, cx)))
                .when(!reviewing, |d| d.children(e.tool_row_toggle(self.tab, width, height, cx)))
                .when(custom.is_none() && placement.topology.is_some(), |d| {
                    let folded = (placement.extra_groups() & !floating_panes).count_ones();
                    d.child(label(if folded == 0 { "Split paused".into() }
                        else { format!("{folded} folded") })
                        .id("folded-docks-status")
                        .tooltip(crate::app::perf::tip(
                            "Scroll the dock tabs to reach folded panels. Widen or maximize the window to restore docks when they fit."
                        )))
                })
                .when(!detached_route && custom.is_none() && width - rail >= 730., |d| {
                    d.child(dock_button(
                        cx,
                        "tool-alignment",
                        match (geometry.below, placement.leading) {
                            (true, false) => "Beside",
                            (true, true) => "Left",
                            (false, false) => "Below",
                            (false, true) => "Above",
                        },
                        false,
                        |s| {
                            let e = &mut s.editor;
                            let p = &mut e.layouts.tools[e.mode as usize];
                            p.below = !p.below;
                            e.save_layout();
                        },
                    ))
                })
                .child(control(
                    cx,
                    "close-tool",
                    "Close  ×",
                    if reviewing {
                        Command::Cancel
                    } else {
                        Command::Panel(Panel::Scene)
                    },
                    false,
                ));
            let routed = col().when(!changes, |tool| tool.child(header)).child(
                div()
                    .flex()
                    .flex_col()
                    .min_h_0()
                    .flex_1()
                    .overflow_hidden()
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|s, _, _, _| {
                            s.editor.dock.scene_focus = false;
                            s.editor.dock.leave_asset_row();
                        }),
                    )
                    .child(page),
            );
            let camera_bar = strip()
                .child(
                    dock_button(cx, "focus-scene", "◇  Scene", e.dock.scene_focus, |s| {
                        s.editor.dock.select_scene();
                        s.editor.panel = Panel::Scene;
                    })
                    .relative()
                    .children(tool_dock::edges::mark(e, "tool-key-scene")),
                )
                .when(!reviewing && !e.detached(Group::Hierarchy), |d| {
                    d.child(dock_button(
                        cx,
                        "scene-solo",
                        if e.dock.expanded { "Restore" } else { "Expand" },
                        e.dock.expanded,
                        |s| s.editor.dock.expanded = !s.editor.dock.expanded,
                    ))
                })
                .child(div().flex_1())
                .when(nav_active && geometry.camera_width() >= 340., |d| {
                    d.child(dock_button(cx, "reset-dock", "Reset", false, |s| {
                        s.editor.reset_camera()
                    }))
                })
                .child(control(cx, "frame-dock", "Frame", Command::Frame, false))
                .child(control(
                    cx,
                    "camera-dock",
                    e.still_label(),
                    Command::Still,
                    false,
                ))
                .when(!e.connected, |d| {
                    d.child(control(cx, "dock-retry", "Retry", Command::Retry, false))
                });
            let camera = col().child(camera_bar).child(tools).child(views).child(
                row()
                    .h(px(23.))
                    .flex_none()
                    .px_2()
                    .child(label(single).truncate()),
            );
            let tabs = |group| {
                if changes {
                    None
                } else {
                    tool_dock::tabs::strip(
                        e, self.tab, group, group != TabGroup::Lower || tool_row.is_some(),
                        w, self.backend.studio(), cx,
                    )
                }
            };
            // Render the active route exactly once, in its saved pane. The
            // other pane shows the Inspector, Inputs or Codex context.
            #[cfg(debug_assertions)]
            let routed = routed.relative().children(tool_dock::edges::mark(e, "dock-routed-tool-body"));
            let (routed, mut extra_body) = if active_in_extra {
                (div(), Some(routed))
            } else {
                (routed, None)
            };
            let (tool_body, context_body, lower_body) = if active_in_lower {
                let project = lower.overflow_hidden()
                    .on_mouse_down(MouseButton::Left, cx.listener(|s, _, _, _| {
                        s.editor.focus_tool_row(s.tab);
                    }));
                (project, details, routed)
            } else if active_in_context {
                (details, routed, lower)
            } else {
                (routed, details, lower)
            };
            let folded_groups = placement.extra_groups() & !floating_panes;
            let folded_tabs = (custom.is_none() && folded_groups != 0).then(|| {
                // Keep the routed controls visible regardless of how many
                // pane rows the user saved. The original tree is untouched.
                col().id("folded-tool-docks")
                    .flex_none()
                    .max_h(px(62.))
                    .overflow_y_scroll()
                    .children(TabGroup::EXTRA.into_iter()
                        .filter(|&group| folded_groups & Pane::from(group).bit() != 0)
                        .filter_map(tabs))
            });
            let tool = col().children(tabs(TabGroup::Tool))
                .children(tool_row.is_none().then(|| tabs(TabGroup::Lower)).flatten())
                .children(folded_tabs)
                .child(secondary[Pane::Tool.index()].take().unwrap_or(tool_body).flex_1());
            let details = col().children(tabs(TabGroup::Context)).child(context_body.flex_1())
                .relative().children(tool_dock::edges::mark(e, "dock-context-panel"));
            #[cfg(debug_assertions)]
            let tool = tool.relative().children(e.asset_row_mark("tool-row-page"));
            #[cfg(debug_assertions)]
            let camera = camera.relative().children(e.asset_row_mark("tool-row-camera"));
            let can_offer_edges = width >= 800. && height >= 600. && (placement.topology.is_none() || custom.is_some());
            let pane_edges = |anchor| {
                can_offer_edges.then(|| tool_dock::edges::pane_overlay(e, self.tab, anchor, cx)).flatten()
            };
            let tab_edges = |anchor| {
                can_offer_edges.then(|| tool_dock::tabs::split_targets(
                    e, anchor, tool_row.is_some(), floating_panes, width - rail, height - 64., cx,
                )).flatten()
            };
            let tool = tool.relative().children(tool_dock::edges::mark(e, "tool-drag-panel"))
                .children(pane_edges(Pane::Tool)).children(tab_edges(Pane::Tool));
            let details = details.children(pane_edges(Pane::Context)).children(tab_edges(Pane::Context));
            let camera = camera.relative().children(tool_dock::edges::overlay(
                e, self.tab, width - rail >= 730., custom.is_some(), cx,
            )).children(tab_edges(Pane::Scene));
            let mut lower = tool_row.map(|height| {
                let lower = col().children(tabs(TabGroup::Lower)).child(lower_body.flex_1())
                    .relative().children(tool_dock::edges::mark(e, "dock-lower-panel"))
                    .children(pane_edges(Pane::Lower)).children(tab_edges(Pane::Lower));
                #[cfg(debug_assertions)]
                let lower = lower.relative().children(e.asset_row_mark("tool-row-lower"));
                lower.when(custom.is_none(), |d| d.h(px(height)).flex_none()).overflow_hidden()
                    .when(!active_in_lower, |lower| lower.on_mouse_down(MouseButton::Left, cx.listener(|s, _, _, _| {
                        s.editor.focus_tool_row(s.tab);
                    })))
            });
            // Bind only the upper surfaces. In column mode the Project row
            // now lives inside panes and must keep its own keyboard focus.
            let upper = |view: Div| view.when(tool_row.is_some(), |d| {
                d.on_mouse_down(MouseButton::Left, cx.listener(|s, _, _, _| {
                    s.editor.dock.leave_asset_row();
                }))
            });
            let tool = if active_in_lower { tool } else { upper(tool) };
            let (left, camera, details) = (upper(left), upper(camera), upper(details));
            let mut contents = std::array::from_fn(|_| None);
            if custom.is_some() {
                let docked = placement.extra_groups() & !floating_panes;
                for group in TabGroup::EXTRA {
                    if docked & Pane::from(group).bit() == 0 {
                        continue;
                    }
                    let pane = Pane::from(group);
                    let mut body = col().relative().children(tabs(group))
                        .children(pane_edges(pane)).children(tab_edges(pane));
                    if group == active_group {
                        body = body.children(extra_body.take().map(|view| view.flex_1()));
                    } else {
                        body = body.children(secondary[pane.index()].take());
                    }
                    #[cfg(debug_assertions)]
                    let body = if let TabGroup::Extra(id) = group {
                        body.relative().children(tool_dock::edges::mark(e, &id.names().debug_id))
                    } else {
                        body
                    };
                    contents[pane.index()] = Some(upper(body));
                }
            }
            let mut panes = row()
                .flex_1()
                .min_h_0()
                .gap_0()
                .items_stretch()
                .when(rail > 0., |d| d.child(left).child(divider(cx, 0)));
            if let Some((root, _)) = custom {
                contents[Pane::Scene.index()] = Some(camera);
                contents[Pane::Tool.index()] = Some(tool);
                contents[Pane::Context.index()] = Some(details);
                contents[Pane::Lower.index()] = lower.take();
                panes.child(div().min_w_0().min_h_0().flex_1()
                    .child(root.render(&mut contents, placement.topology.expect("custom layout has a topology"), e, cx)))
            } else {
                if geometry.below && geometry.context == 0. {
                    let context_width = geometry.inline_context_width();
                    let upper = row()
                        .flex_1()
                        .min_h_0()
                        .gap_0()
                        .items_stretch()
                        .child(camera.flex_1())
                        .child(div().w(px(5.)).flex_none().bg(rgb(SEAM)))
                        .child(col().w(px(context_width)).flex_none().child(details));
                    panes = panes.child(
                        col()
                            .flex_1()
                            .when(placement.leading, |d| d.flex_col_reverse())
                            .child(upper)
                            .child(divider(cx, 4))
                            .child(tool.h(px(geometry.tool_height)).flex_none()),
                    );
                } else if geometry.below {
                    panes = panes.child(
                        col()
                            .flex_1()
                            .when(placement.leading, |d| d.flex_col_reverse())
                            .child(camera.flex_1())
                            .child(divider(cx, 4))
                            .child(tool.h(px(geometry.tool_height)).flex_none()),
                    );
                    if geometry.context > 0. {
                        panes = panes
                            .child(div().w(px(5.)).bg(rgb(SEAM)))
                            .child(col().flex_none().w(px(geometry.context)).child(details));
                    }
                } else {
                    let scene = col()
                        .flex_1()
                        .child(
                            camera
                                .h(px((geometry.scene_width * 0.5625 + if two_rows { 116. } else { 85. })
                                    .min((tool_window_height - 255.).max(190.))))
                                .flex_none(),
                        )
                        .child(details);
                    #[cfg(debug_assertions)]
                    let scene = scene.relative().children(e.asset_row_mark("tool-row-context"));
                    let tool = if column {
                        col().child(tool.flex_1()).child(divider(cx, 1)).children(lower.take())
                    } else {
                        tool
                    };
                    let tool = tool.flex_none().w(px(geometry.tool_width));
                    panes = if placement.leading {
                        panes.child(tool).child(divider(cx, 3)).child(scene)
                    } else {
                        panes.child(scene).child(divider(cx, 3)).child(tool)
                    };
                }
                if let Some(lower) = lower {
                    col().flex_1().min_h_0().gap_0()
                        .child(panes)
                        .child(divider(cx, 1))
                        .child(lower)
                } else {
                    panes
                }
            }
        } else if split {
            let dock_tree = !e.detached(Group::Hierarchy);
            let dock_inspector = !e.detached(Group::Inspector);
            let upper = row()
                .items_stretch()
                .min_h_0()
                .flex_1()
                .gap_0()
                .when(dock_tree || dock_inspector, |d| {
                    d.child(
                        col()
                            .w(px((width * e.split).clamp(234., 390.)))
                            .flex_none()
                            .when(dock_tree, |d| d.child(left))
                            .when(dock_inspector, |d| d.child(inspection)),
                    )
                    .child(divider(cx, 0))
                })
                .child(views);
            let lower_row = row()
                .items_stretch()
                .gap_0()
                .h(px((height * e.bottom)
                    .max(158.)
                    .min((height - 260.).max(100.))))
                .flex_none()
                .child(agent.flex_1())
                .when(!e.detached(Group::Assets), |d| {
                    d.child(div().w(px(5.)).bg(rgb(SEAM))).child(lower.flex_1())
                });
            col()
                .flex_1()
                .bg(rgb(SEAM))
                .child(upper)
                .child(divider(cx, 1))
                .child(lower_row)
        } else {
            let right = col()
                .w(px(if solo_right {
                    width
                } else {
                    (width * e.right).clamp(240., 540.)
                }))
                .flex_none()
                .child(inspection)
                .child(agent.h(px((e.rail_height(self.tab, height) * 0.34).max(150.))).flex_none());
            #[cfg(debug_assertions)]
            let views = views.relative().children(e.asset_row_mark("asset-row-scene"));
            #[cfg(debug_assertions)]
            let lower = lower.relative().children(e.asset_row_mark("asset-row-pane"));
            let mut center = col()
                .flex_1()
                .children(bar)
                .when(self.tab == Tab::Home, |d| {
                    d.when(!solo_bottom, |d| {
                        d.child(tools)
                            .child(views)
                            .child(row().h(px(23.)).px_2().child(label(single)))
                    })
                });
            let mut spanning = None;
            if self.tab == Tab::Home && !solo_view && !e.detached(Group::Assets) {
                let lower = lower.h(px(span.unwrap_or_else(|| {
                    if solo_bottom { (height - 93.).max(60.) } else { height * e.bottom }
                }))).flex_none();
                if span.is_some() {
                    spanning = Some(lower);
                } else {
                    center = center.child(divider(cx, 1)).child(lower);
                }
            }
            #[cfg(debug_assertions)]
            let (left, right) = e.measure_layout_rails(left, right);
            let mut panes = Vec::with_capacity(5);
            if (!e.maximized || solo_left) && !e.detached(Group::Hierarchy) {
                panes.push(left.into_any_element());
                if !e.maximized { panes.push(divider(cx, 0).into_any_element()); }
            }
            if !solo_left && !solo_right { panes.push(center.into_any_element()); }
            if (!e.maximized || solo_right) && !e.detached(Group::Inspector) {
                if !e.maximized { panes.push(divider(cx, 2).into_any_element()); }
                panes.push(right.into_any_element());
            }
            if e.layouts.reversed(self.tab) { panes.reverse(); }
            let upper = row().flex_1().min_h_0().gap_0().items_stretch().children(panes);
            if let Some(lower) = spanning {
                col().flex_1().child(upper).child(divider(cx, 1)).child(lower)
            } else {
                upper
            }
        };
        let status = row()
            .h(px(25.))
            .px_2()
            .gap_3()
            .child(e.diagnostics.status(e.connected, &e.version, cx))
            .child(label(e.message.clone()))
            .child(div().flex_1())
            .when(playing, |d| d.child("Play Mode · temporary"))
            .when(
                e.state["selection"]["dirty"] == true || e.state["dirty"] == true,
                |d| d.child("● Unsaved"),
            )
            .child(control(cx, "old-shell", "Legacy", Command::Legacy, false));
        let root = col()
            .flex_1()
            .bg(rgb(SEAM))
            .text_xs()
            .relative()
            .children(marker)
            .child(top)
            .child(body)
            .when(e.diagnostics.open,|d|d.child(e.diagnostics.panel(e.busy,height,cx)))
            .child(status);
        Self::editor_pointer(root, width, height, rail, cx)
    }
    fn editor_pointer(root: Div, width: f32, height: f32, rail: f32, cx: &mut Context<Self>) -> Div {
        root.on_mouse_move(cx.listener(move |s, ev: &MouseMoveEvent, w, cx| {
            if s.editor.windows.main == Some(w.window_handle()) && s.editor.camera_drag.is_some() {
                let active = w.is_window_active() && s.focus.is_focused(w) && s.editor_unobstructed();
                if s.editor.mouse_look(ev, active) {
                    cx.stop_propagation();
                    return;
                }
            }
            let e = &mut s.editor;
            if ev.pressed_button != Some(MouseButton::Left) {
                return;
            }
            match e.resizing {
                Some(5) => {
                    if let Some(drag) = &mut e.dock.split_resize {
                        drag.update(ev.position);
                    }
                }
                Some(3) => e.layouts.tools[e.mode as usize].resize(false, ev.position.x.into(), width, rail),
                Some(4) => {
                    let tool_height = height - e.tool_row_height(s.tab,width,height)
                        .filter(|_|e.tool_row_visible(s.tab)).map_or(0., |h| h + 5.);
                    e.layouts.tools[e.mode as usize].resize(true, ev.position.y.into(), tool_height, 39.);
                }
                Some(0) => {
                    let x = e.layouts.rail_x(s.tab, ev.position.x.into(), width);
                    e.split = (x / width).clamp(0.12, 0.34_f32.min(0.68 - e.right))
                }
                Some(2) => {
                    let x = e.layouts.rail_x(s.tab, ev.position.x.into(), width);
                    e.right = (1. - x / width)
                        .clamp(0.17, 0.38_f32.min(0.68 - e.split))
                }
                Some(1) => {
                    let ratio = ((height - f32::from(ev.position.y) - 25.) / height).clamp(0.14, 0.55);
                    e.bottom = e.tool_row_split(s.tab, width, height, ratio);
                }
                _ => {
                    if e.moving_handle()
                        && e.reject_unsupported_snap(ev.modifiers)
                    {
                        cx.notify();
                        return;
                    }
                    if let Some(d) = &mut e.drag {
                        if d.finish.is_some() {
                            return;
                        }
                        let rotate = d.field == "rotation";
                        let value = d.initial
                            + if let Some(handle) = d.handle {
                                handle.delta(ev.position)
                            } else {
                                f64::from(f32::from(ev.position.x) - d.origin)
                                    * if rotate { 0.5 } else { 0.02 }
                            };
                        if !snap::update_drag(d, value, &e.state, ev.modifiers.control || ev.modifiers.platform) {
                            return;
                        }
                        e.preview_transform();
                        // A fresh stream already schedules one paint per new image.
                        // Pointer events can arrive hundreds of times a second.
                        if !e.showing_reference()
                            && e.picture.as_ref().is_some_and(|p| {
                                p.transform_preview && now().saturating_sub(p.capture) < 100
                            })
                        {
                            return;
                        }
                    } else {
                        return;
                    }
                }
            }
            cx.notify();
        }))
        .on_mouse_up(
            MouseButton::Left,
            cx.listener(move |s, ev: &gpui::MouseUpEvent, w, cx| {
                let target = (s.movement_focused(w) && s.editor.panel == Panel::Scene)
                    .then(|| s.editor.camera_bounds.get())
                    .flatten()
                    .and_then(|bounds| pick_point(bounds, ev.position));
                if s.editor.surface_modifiers_changed(ev.modifiers) || s.editor.snap_pointer_end(target) {
                    cx.stop_propagation();
                    cx.notify();
                    return;
                }
                if s.editor.moving_handle()
                    && s.editor.reject_unsupported_snap(ev.modifiers)
                {
                    cx.notify();
                    return;
                }
                let e = &mut s.editor;
                match e.resizing.take() {
                    Some(5) => {
                        let draft = e.dock.split_resize.take()
                            .filter(|_| w.is_window_active() && e.windows.main == Some(w.window_handle()))
                            .and_then(|drag| drag.draft(e, w))
                            .filter(|draft| draft.view(e.tool_row_visible(s.tab))
                                .and_then(|root| root.fit(width - rail, height - 64.))
                                .is_some());
                        if let Some(draft) = draft {
                            e.layouts.tools[e.mode as usize].topology = Some(draft);
                            e.save_layout();
                        }
                    }
                    Some(_) => e.save_layout(),
                    None => (),
                }
                s.editor.finish(true);
                cx.notify();
            }),
        )
        .on_mouse_up_out(
            MouseButton::Left,
            cx.listener(|s, _, _, cx| {
                s.editor.snap_pointer_end(None);
                s.editor.resizing = None;
                s.editor.dock.split_resize = None;
                s.editor.finish(false);
                cx.notify();
            }),
        )
    }
}
