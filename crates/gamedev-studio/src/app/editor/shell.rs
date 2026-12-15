use super::*;
use gpui::{Div, FontWeight, MouseDownEvent, MouseMoveEvent};
const COBALT: u32 = 0x2858c9;
const SURFACE: u32 = 0x202329;
const SEAM: u32 = 0x111318;
const BAR: u32 = 0x292c32;

fn image_rect(bounds: Bounds<Pixels>) -> [f32; 4] {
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
fn control(
    cx: &mut Context<StudioApp>,
    id: &'static str,
    name: impl Into<SharedString>,
    cmd: Command,
    selected: bool,
) -> impl IntoElement {
    div()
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
            w.focus(&app.pane_focus(w), cx);
            app.editor_command(cmd, cx);
        }))
}
fn divider(cx: &mut Context<StudioApp>, index: usize) -> impl IntoElement {
    div()
        .id(("editor-split", index))
        .flex_none()
        .bg(rgb(SEAM))
        .when(index == 1, |d| d.h(px(5.)).cursor_ns_resize())
        .when(index != 1, |d| d.w(px(5.)).cursor_ew_resize())
        .hover(|d| d.bg(rgb(COBALT)))
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(move |s, _, _, _| s.editor.resizing = Some(index)),
        )
}
fn pane(title: &'static str) -> Div {
    strip().child(div().px_2().font_weight(FontWeight::SEMIBOLD).child(title))
}

impl StudioApp {
    pub(in crate::app) fn repository_panel(&self, cx: &mut Context<Self>) -> Div {
        let e = &self.editor;
        let mut panel = col().gap_2().p_3().rounded_md().child(
            row()
                .child(
                    div()
                        .font_weight(FontWeight::SEMIBOLD)
                        .child("Local repository"),
                )
                .child(div().flex_1())
                .child(
                    div()
                        .id("refresh-git")
                        .cursor_pointer()
                        .text_color(rgb(ACCENT))
                        .child(if e.repo_pending {
                            "Checking…"
                        } else {
                            "Check again"
                        })
                        .on_click(cx.listener(|s, _, _, cx| {
                            s.editor.repo_checked = None;
                            cx.notify();
                        })),
                ),
        );
        let root = e
            .lab
            .clone()
            .or_else(|| self.backend.studio().map(|s| s.paths.root.clone()));
        if e.repo_checked.is_none() || e.link.as_ref().map(|v| &v.root) != root.as_ref() {
            return panel.child(label("Checking the active folder…"));
        }
        let Some(repo) = &e.repo else {
            return panel.child(label(
                "No readable repository at this project root. Git LFS status unavailable.",
            ));
        };
        panel = panel
            .child(row().gap_2().child(label("Branch")).child(e.branch.clone()))
            .child(
                row().gap_2().child(label("HEAD")).child(
                    repo.head
                        .clone()
                        .unwrap_or_else(|| "No commit resolved".into()),
                ),
            )
            .child(label(match repo.upstream {
                Some((a, b)) => format!("Cached upstream   ·   {a} ahead   ·   {b} behind"),
                None => "Upstream comparison unavailable".into(),
            }))
            .child(label(
                repo.conflicts
                    .map_or("Index conflicts unknown".into(), |n| {
                        format!("{n} unresolved index conflicts")
                    }),
            ))
            .child(label(repo.pointers.map_or(
                "LFS pointer inspection unavailable".into(),
                |n| {
                    format!(
                        "Git LFS   ·   {n} pointers in {} of {} index entries",
                        repo.inspected, repo.total
                    )
                },
            )))
            .child(label(
                "Local refs only. Remote availability and downloaded LFS objects are unchecked.",
            ));
        panel
    }
    pub(in crate::app) fn editor_visible(&self) -> bool {
        self.editor.enabled
            && !self.editor.legacy
            && (self.editor.lab.is_some() || self.backend.studio().is_some())
    }
    pub(in crate::app) fn editor_shell(&mut self, w: &mut Window, cx: &mut Context<Self>) -> Div {
        self.editor.windows.main = Some(w.window_handle());
        self.editor_content(w, cx, None)
    }
    pub(super) fn editor_content(
        &mut self,
        w: &mut Window,
        cx: &mut Context<Self>,
        floating: Option<Group>,
    ) -> Div {
        let main = floating.is_none();
        let reviewing = main && self.tab == Tab::Review;
        let marker = if main && (self.tab == Tab::Home || reviewing) {
            self.paint_marker().map(|m| m.into_any_element())
        } else {
            None
        };
        let page = (main && !reviewing && self.tab != Tab::Home)
            .then(|| self.workspace_content(cx).into_any_element());
        let tree = self.hierarchy_tree(
            w,
            cx,
            floating == Some(Group::Hierarchy)
                || (main && self.tab == Tab::Home && !self.editor.detached(Group::Hierarchy)),
        );
        let tool_inspector = self.tool_inspector(cx);
        let checkpoint = self.editor_checkpoint_label();
        let e = &mut self.editor;
        if main {
            if reviewing
                || page.is_some()
                || !w.is_window_active()
                || !self.focus.is_focused(w)
                || !e.game_ready()
                || self.palette_open
            {
                e.release();
            }
            if e.mode == Mode::Playtest {
                e.keys.fetch_or(64, Ordering::AcqRel);
            }
            if !w.is_window_active() {
                if !e.detached(Group::Inspector) {
                    e.finish(false);
                }
                e.resizing = None;
            }
        }
        let width = f32::from(w.viewport_size().width);
        let height = f32::from(w.viewport_size().height);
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
            .child(control(cx, "editor-home", name, Command::Legacy, false))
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
                Command::Layout,
                false,
            ))
            .child(control(
                cx,
                "settings",
                "⚙",
                Command::Page(Tab::Settings),
                false,
            ));
        if reviewing {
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
                    .child(format!("⑂   {}", e.branch))
                    .child(label(checkpoint))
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
                strip()
                    .child(control(
                        cx,
                        "hierarchy",
                        "Hierarchy",
                        Command::Panel(Panel::Hierarchy),
                        !tools_open && e.panel == Panel::Hierarchy,
                    ))
                    .child(control(
                        cx,
                        "tools",
                        "Tools",
                        Command::Page(Tab::Tools),
                        tools_open,
                    ))
                    .child(div().flex_1())
                    .child(control(
                        cx,
                        "float-tree",
                        if main { "↗" } else { "Dock" },
                        Command::Float(Group::Hierarchy),
                        false,
                    )),
            )
            .when(tools_open, |d| {
                d.child(routes::rail(self.tab, e.open_family, cx))
            })
            .when(!tools_open, |d| {
                d.child(
                    strip()
                        .when_some(e.tree.search.clone(), |d, input| {
                            d.child(div().min_w_0().flex_1().child(input))
                                .child(control(cx, "end-find", "×", Command::Cancel, false))
                        })
                        .when(e.tree.search.is_none(), |d| {
                            d.child(
                                label(
                                    e.state["activeScene"]
                                        .as_str()
                                        .unwrap_or("Loaded scenes")
                                        .trim_start_matches("Assets/")
                                        .to_owned(),
                                )
                                .truncate()
                                .flex_1(),
                            )
                            .child(control(cx, "find-object", "⌕", Command::Find, false))
                            .child(control(
                                cx,
                                "refresh",
                                "↻",
                                Command::Refresh,
                                false,
                            ))
                        }),
                )
                .child(tree)
            })
            .when(!split, |d| d.child(workspace));
        if floating == Some(Group::Hierarchy) {
            return left.h_full();
        }
        let path = e.tree.selected_path(&e.rows, active);
        let title = path
            .as_deref()
            .and_then(|p| p.rsplit("  /  ").next())
            .or_else(|| selected["name"].as_str())
            .unwrap_or("Select an object")
            .to_owned();
        let mut inspector = col().gap_2().p_2().when(split, |d| d.gap_1().p_1()).child(
            row()
                .id("object-path")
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
                        .map_or(value, |d| d.value);
                    line = line.child(
                        row()
                            .id(("axis", index * 3 + axis))
                            .flex_1()
                            .px_1()
                            .h(px(23.))
                            .rounded_sm()
                            .bg(rgb(SEAM))
                            .when(!playing && e.connected && e.modern, |d| {
                                d.cursor_ew_resize().hover(|d| d.bg(rgb(COBALT)))
                            })
                            .child(label(letter))
                            .child(format!("{shown:.2}"))
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |s, ev: &MouseDownEvent, w, cx| {
                                    w.focus(&s.pane_focus(w), cx);
                                    let e = &mut s.editor;
                                    if e.busy
                                        || !e.connected
                                        || !e.modern
                                        || e.state["playing"] == true
                                        || e.drag.is_some()
                                    {
                                        return;
                                    }
                                    e.panel = Panel::Inspector;
                                    e.drag = Some(Drag {
                                        field,
                                        axis,
                                        origin: f32::from(ev.position.x),
                                        initial: value,
                                        value,
                                        token: None,
                                        finish: None,
                                    });
                                    e.object("begin", json!({}));
                                    cx.notify();
                                }),
                            ),
                    );
                }
                inspector = inspector.child(line);
            }
            if !playing && e.modern && e.connected && !split {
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
        let inspector = tool_inspector.unwrap_or_else(|| {
            col().flex_1().child(
                div()
                    .id("inspector-scroll")
                    .min_h_0()
                    .flex_1()
                    .overflow_y_scroll()
                    .child(inspector),
            )
        });
        let inspection = col()
            .flex_1()
            .child(
                pane("Inspector")
                    .when(playing, |d| d.child(label("Read only")))
                    .child(div().flex_1())
                    .child(control(
                        cx,
                        "float-inspector",
                        if main { "↗" } else { "Dock" },
                        Command::Float(Group::Inspector),
                        false,
                    )),
            )
            .child(inspector);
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
        let mut composer = col().gap_2().p_3().flex_1();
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
                    .child("◈   Codex   ·   Orchestrator")
                    .child(label(if e.lab.is_some() {
                        "Disconnected in disposable lab"
                    } else {
                        "Use Workflows for active tasks"
                    }));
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
                .child(self.prompt.clone())
                .child(row().child(div().flex_1()).child(send));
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
            return Self::editor_pointer(right.size_full(), width, height, cx);
        }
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
            .child(div().flex_1())
            .child(control(
                cx,
                "still",
                if e.still.is_some() { "Stream" } else { "Still" },
                Command::Still,
                false,
            ))
            .child(control(cx, "retry", "Retry", Command::Retry, false));
        if playing && e.mode == Mode::Playtest {
            bar = bar.child(control(
                cx,
                "focus-game",
                "Focus Unity Game",
                Command::FocusGame,
                false,
            ));
        } else if e.lab.is_none() {
            bar = bar.child(
                div()
                    .id("open-unity")
                    .cursor_pointer()
                    .child("Open in Unity ↗")
                    .on_click(cx.listener(|s, _, _, cx| s.run_cmd(palette::Cmd::OpenUnity, cx))),
            );
        }
        let mut tools = strip();
        for (i, (id, text)) in [
            ("view", "Q"),
            ("move", "W"),
            ("rotate", "E"),
            ("scale", "R"),
            ("rect", "T"),
            ("transform", "Y"),
        ]
        .into_iter()
        .enumerate()
        {
            tools = tools.child(control(cx, id, text, Command::Tool(i), e.tool == i));
        }
        tools = tools
            .child(label(
                [
                    "View",
                    "Move",
                    "Rotate",
                    "Scale",
                    "Rect · Unity",
                    "Transform",
                ][e.tool],
            ))
            .child(div().flex_1())
            .when(width > 1040., |d| {
                d.child(control(
                    cx,
                    "frame-selection",
                    "Frame",
                    Command::Frame,
                    false,
                ))
            })
            .child(label(match e.tool {
                2 => format!(
                    "Local  ·  {}°",
                    e.state["rotationSnap"].as_f64().unwrap_or(15.)
                ),
                1 => format!(
                    "Local  ·  {} m",
                    e.state["moveSnap"][0].as_f64().unwrap_or(0.5)
                ),
                3 => format!(
                    "Local  ·  {}×",
                    e.state["scaleSnap"].as_f64().unwrap_or(0.5)
                ),
                _ => "Local".to_string(),
            }));
        if e.connected && !e.modern {
            tools = strip().child(label(
                "Legacy AgentBridge   ·   Read-only hierarchy   ·   Use Still or open Unity",
            ));
        }
        let mut viewport = col()
            .relative()
            .flex_1()
            .items_center()
            .justify_center()
            .bg(rgb(0x14171c));
        let single = if let Some(path) = &e.still {
            viewport = viewport.child(
                img(path.clone())
                    .size_full()
                    .object_fit(gpui::ObjectFit::Contain),
            );
            "Camera still".to_owned()
        } else if let Some(frame) = &e.picture {
            let age = now().saturating_sub(frame.capture);
            let live = e.connected && age < 1000;
            let seq = frame.seq;
            let stream = frame.stream;
            let capture = frame.capture;
            let lab = e.lab.is_some();
            let camera_bounds = e.camera_bounds.clone();
            let activity = e.activity.clone();
            viewport = viewport
                .when(live && !playing && e.modern, |d| {
                    d.cursor_pointer().on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |app, event: &MouseDownEvent, w, cx| {
                            let focus = app.pane_focus(w);
                            let e = &mut app.editor;
                            if e.busy
                                || e.drag.is_some()
                                || e.still.is_some()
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
                            e.panel = Panel::Scene;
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
                        move |bounds: Bounds<Pixels>, _, _, _| {
                            camera_bounds.set(Some(bounds));
                            if bounds.size.width > px(0.) && bounds.size.height > px(0.) {
                                activity.mark(None);
                                if !lab {
                                    return;
                                }
                                let stamp = now();
                                println!(
                                    "MAGS_FRAME {seq} {} {stamp}",
                                    stamp.saturating_sub(capture)
                                );
                            }
                        },
                    )
                    .absolute()
                    .size_full(),
                );
            format!(
                "{}   #{seq}   {age} ms   {} dropped",
                if live {
                    if playing {
                        "Camera preview"
                    } else {
                        "Camera preview  ·  Mesh / bounds"
                    }
                } else {
                    "Stale camera"
                },
                frame.drops + e.missed
            )
        } else {
            "No frames · choose Still or Retry".into()
        };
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
            e.mode == Mode::Playtest,
            |d| {
                let mut game = col()
                    .flex_1()
                    .bg(rgb(0x14171c))
                    .border_l_1()
                    .border_color(rgb(SEAM));
                if let Some(frame) = &e.game {
                    let age = now().saturating_sub(frame.capture);
                    let seq = frame.seq;
                    let capture = frame.capture;
                    let trace = e.lab.is_some();
                    let activity = e.activity.clone();
                    let painted_bounds = e.game_bounds.clone();
                    let hit_bounds = painted_bounds.clone();
                    game = game
                        .child(pane(if paused {
                            "Game · paused"
                        } else if age > 1000 {
                            "Game · stale"
                        } else {
                            "Game · final frame"
                        }))
                        .child(
                            div()
                                .id("game-screen")
                                .min_h_0()
                                .flex_1()
                                .relative()
                                .cursor_pointer()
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
                                        s.editor.journal.capture(true);
                                        s.editor.capture = true;
                                        s.editor.keys.store(192, Ordering::Release);
                                        s.editor.panel = Panel::Game;
                                        cx.notify();
                                    }
                                })),
                        )
                        .child(
                            row().flex_none().h(px(23.)).px_2().bg(rgb(SURFACE)).child(
                                label(format!(
                                    "{age} ms   {}",
                                    if e.capture {
                                        "WASD · Esc releases"
                                    } else if e.game_ready() {
                                        "Click to capture WASD"
                                    } else {
                                        "Use Unity Game"
                                    }
                                ))
                                .truncate(),
                            ),
                        );
                } else {
                    game = game
                        .child(pane("Game"))
                        .child(div().p_3().child(label(if playing {
                            "Waiting for end of frame · show Unity Game"
                        } else {
                            "Enter Play to capture Game"
                        })));
                }
                d.child(game)
            },
        );
        let bottom = if show_log {
            e.journal.panel(cx).into_any_element()
        } else if e.lower == Panel::Console {
            col()
                .id("unity-console")
                .flex_1()
                .overflow_y_scroll()
                .p_2()
                .gap_1()
                .children(e.console.iter().cloned().map(label))
                .into_any_element()
        } else {
            row()
                .id("assets")
                .flex_1()
                .overflow_x_scroll()
                .px_2()
                .gap_2()
                .children(e.files.iter().enumerate().map(|(i, f)| {
                    let path = PathBuf::from("Assets").join(f);
                    col()
                        .id(("open-output", i))
                        .cursor_pointer()
                        .hover(|d| d.bg(rgb(COBALT)))
                        .on_click(
                            cx.listener(move |s, _, _, cx| s.show_outputs(Some(path.clone()), cx)),
                        )
                        .flex_none()
                        .rounded_md()
                        .w(px(96.))
                        .h(px(76.))
                        .items_center()
                        .justify_center()
                        .gap_2()
                        .bg(rgb(BAR))
                        .child(div().text_color(rgb(0x93b4ff)).text_xl().child(
                            if f.ends_with(".unity") {
                                "◫"
                            } else if f.ends_with(".prefab") {
                                "◇"
                            } else {
                                "▤"
                            },
                        ))
                        .child(div().max_w(px(88.)).truncate().child(f.clone()))
                }))
                .into_any_element()
        };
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
                    .when(e.mode == Mode::Playtest, |d| {
                        d.child(control(
                            cx,
                            "test-workspace",
                            "Workspace",
                            Command::Page(Tab::Workspace),
                            false,
                        ))
                    })
                    .when(e.mode != Mode::Playtest, |d| {
                        d.child(control(cx, "edit-tests", "EditMode", Command::Tests, false))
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
        let body = if split {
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
                .child(agent.h(px((height * 0.34).max(150.))).flex_none());
            let center = col()
                .flex_1()
                .children(bar)
                .when_some(page, |d, p| d.child(p))
                .when(self.tab == Tab::Home, |d| {
                    d.when(!solo_bottom, |d| {
                        d.child(tools)
                            .child(views)
                            .child(row().h(px(23.)).px_2().child(label(single)))
                    })
                    .when(!solo_view && !e.detached(Group::Assets), |d| {
                        d.child(divider(cx, 1)).child(
                            lower
                                .h(px(if solo_bottom {
                                    (height - 93.).max(60.)
                                } else {
                                    height * e.bottom
                                }))
                                .flex_none(),
                        )
                    })
                });
            row()
                .flex_1()
                .min_h_0()
                .gap_0()
                .items_stretch()
                .when(
                    (!e.maximized || solo_left) && !e.detached(Group::Hierarchy),
                    |d| d.child(left),
                )
                .when(!e.maximized && !e.detached(Group::Hierarchy), |d| {
                    d.child(divider(cx, 0))
                })
                .when(!solo_left && !solo_right, |d| d.child(center))
                .when(!e.maximized && !e.detached(Group::Inspector), |d| {
                    d.child(divider(cx, 2))
                })
                .when(
                    (!e.maximized || solo_right) && !e.detached(Group::Inspector),
                    |d| d.child(right),
                )
        };
        let status = row()
            .h(px(25.))
            .px_2()
            .gap_3()
            .child(
                div()
                    .text_color(rgb(if e.connected { OK } else { WARN }))
                    .child(if e.connected {
                        "●  Unity connected"
                    } else {
                        "○  Unity unavailable"
                    }),
            )
            .child(label(e.message.clone()))
            .child(div().flex_1())
            .when(playing, |d| d.child("Play Mode · temporary"))
            .when(selected["dirty"] == true || e.state["dirty"] == true, |d| {
                d.child("● Unsaved")
            })
            .child(control(cx, "old-shell", "Legacy", Command::Legacy, false));
        let root = col()
            .flex_1()
            .bg(rgb(SEAM))
            .text_xs()
            .relative()
            .children(marker)
            .child(top)
            .child(body)
            .child(status);
        Self::editor_pointer(root, width, height, cx)
    }
    fn editor_pointer(root: Div, width: f32, height: f32, cx: &mut Context<Self>) -> Div {
        root.on_mouse_move(cx.listener(move |s, ev: &MouseMoveEvent, _, cx| {
            let e = &mut s.editor;
            if ev.pressed_button != Some(MouseButton::Left) {
                return;
            }
            match e.resizing {
                Some(0) => {
                    e.split =
                        (f32::from(ev.position.x) / width).clamp(0.12, 0.34_f32.min(0.68 - e.right))
                }
                Some(2) => {
                    e.right = (1. - f32::from(ev.position.x) / width)
                        .clamp(0.17, 0.38_f32.min(0.68 - e.split))
                }
                Some(1) => {
                    e.bottom =
                        ((height - f32::from(ev.position.y) - 25.) / height).clamp(0.14, 0.55)
                }
                _ => {
                    if let Some(d) = &mut e.drag {
                        if d.finish.is_some() {
                            return;
                        }
                        let rotate = d.field == "rotation";
                        d.value = d.initial
                            + f64::from(f32::from(ev.position.x) - d.origin)
                                * if rotate { 0.5 } else { 0.02 };
                        if ev.modifiers.control || ev.modifiers.platform {
                            let increment = match d.field {
                                "rotation" => &e.state["rotationSnap"],
                                "scale" => &e.state["scaleSnap"],
                                _ => &e.state["moveSnap"][d.axis],
                            };
                            let snap = increment
                                .as_f64()
                                .filter(|s| s.is_finite() && *s > 0.)
                                .unwrap_or(if rotate { 15. } else { 0.5 });
                            d.value = (d.value / snap).round() * snap;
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
            cx.listener(|s, _, _, cx| {
                if s.editor.resizing.take().is_some() {
                    s.editor.save_layout();
                }
                s.editor.finish(true);
                cx.notify();
            }),
        )
        .on_mouse_up_out(
            MouseButton::Left,
            cx.listener(|s, _, _, cx| {
                s.editor.resizing = None;
                s.editor.finish(false);
                cx.notify();
            }),
        )
    }
}
