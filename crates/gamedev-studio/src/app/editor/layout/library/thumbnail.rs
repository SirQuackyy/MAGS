//! A diagram of saved dock preferences, never a capture of a project.
//! The active tool, media and selection do not travel with a layout.
use super::*;

const WIDTH: f32 = 66.;
const HEIGHT: f32 = 34.;
const SCENE: u32 = 0x497fdc;
const HIERARCHY: u32 = 0x9baac4;
const INSPECTOR: u32 = 0x7297b5;
const TOOLS: u32 = 0x57c3c4;
const LOWER: u32 = 0x546881;

#[derive(Debug, PartialEq)]
struct Tile(u32, f32, f32, f32, f32);

impl Snapshot {
    fn docked(&self, group: Group) -> bool {
        if let Some(index) = group.tool_index() {
            return self.tool.floating_tools[index].is_none();
        }
        match group.preview_index() {
            Some(i) => self.previews[i].is_none(),
            None => self.windows[group as usize].is_none(),
        }
    }

    fn tiles(&self) -> Vec<Tile> {
        let detached_tools = Group::TOOLS.into_iter().zip(tool_dock::tabs::TabGroup::EXTRA)
            .filter(|&(window, _)| !self.docked(window))
            .fold(0, |mask, (_, group)| mask | tool_dock::splits::Pane::from(group).bit());
        if let Some(root) = self.tool.topology.and_then(|tree| tree.view_without(self.tool_assets, detached_tools)) {
            return root.rectangles(WIDTH, HEIGHT).into_iter().enumerate()
                .map(|(index, rect)| ([SCENE, TOOLS, INSPECTOR, LOWER].get(index).copied().unwrap_or(TOOLS), rect))
                .filter_map(|(color, rect)| rect.map(|[x, y, w, h]| Tile(color, x, y, w, h)))
                .collect();
        }
        let mut boxes = Vec::with_capacity(7);
        let ratio = self.ratios;
        let hierarchy = self.docked(Group::Hierarchy);
        let inspector = self.docked(Group::Inspector);
        let lower = self.docked(Group::Assets);
        let bottom = (HEIGHT * ratio.bottom).round();
        let top = HEIGHT - bottom;
        let split = |fraction: f32| (WIDTH * fraction).round();
        match self.mode {
            Mode::Studio => {
                let wide = self.wide_assets && lower;
                let rail_height = if wide { top } else { HEIGHT };
                let left = if hierarchy { split(ratio.left) } else { 0. };
                let right = if inspector { split(ratio.right) } else { 0. };
                if hierarchy {
                    let x = if self.swapped { WIDTH - left } else { 0. };
                    let workspace = (rail_height * 0.21).round();
                    let tools = if self.stacked {
                        (rail_height * 0.295).round()
                    } else {
                        0.
                    };
                    boxes.push(Tile(
                        HIERARCHY,
                        x,
                        0.,
                        left,
                        rail_height - workspace - tools,
                    ));
                    if self.stacked {
                        boxes.push(Tile(TOOLS, x, rail_height - workspace - tools, left, tools));
                    }
                    boxes.push(Tile(LOWER, x, rail_height - workspace, left, workspace));
                }
                if inspector {
                    let x = if self.swapped { 0. } else { WIDTH - right };
                    let inspector_height = (rail_height * 0.65).round();
                    boxes.push(Tile(INSPECTOR, x, 0., right, inspector_height));
                    boxes.push(Tile(
                        LOWER,
                        x,
                        inspector_height,
                        right,
                        rail_height - inspector_height,
                    ));
                }
                let x = if self.swapped { right } else { left };
                let center = WIDTH - left - right;
                boxes.push(Tile(SCENE, x, 0., center, if lower { top } else { HEIGHT }));
                if lower {
                    boxes.push(if wide {
                        Tile(LOWER, 0., top, WIDTH, bottom)
                    } else {
                        Tile(LOWER, x, top, center, bottom)
                    });
                }
            }
            Mode::Playtest => {
                let rail = if hierarchy || inspector {
                    split(ratio.left)
                } else {
                    0.
                };
                let tree = if !hierarchy {
                    0.
                } else if inspector {
                    (top / 2.).round()
                } else {
                    top
                };
                if hierarchy {
                    boxes.push(Tile(HIERARCHY, 0., 0., rail, tree));
                }
                if inspector {
                    boxes.push(Tile(INSPECTOR, 0., tree, rail, top - tree));
                }
                let half = (WIDTH - rail) / 2.;
                boxes.push(Tile(SCENE, rail, 0., half, top));
                boxes.push(Tile(TOOLS, rail + half, 0., half, top));
                let codex = if lower { WIDTH / 2. } else { WIDTH };
                boxes.push(Tile(LOWER, 0., top, codex, bottom));
                if lower {
                    boxes.push(Tile(LOWER, codex, top, WIDTH - codex, bottom));
                }
            }
            // Full versus beside Scene is chosen from actual availability at
            // open. Show the saved orientation, not a promised live feed.
            Mode::Review if self.tool.below => {
                let h = (HEIGHT * self.tool.lower_fraction).round();
                boxes.push(Tile(
                    LOWER,
                    0.,
                    if self.tool.leading { h } else { 0. },
                    WIDTH,
                    HEIGHT - h,
                ));
                boxes.push(Tile(
                    TOOLS,
                    0.,
                    if self.tool.leading { 0. } else { HEIGHT - h },
                    WIDTH,
                    h,
                ));
            }
            Mode::Review => {
                let w = split(self.tool.side_fraction);
                boxes.push(Tile(
                    LOWER,
                    if self.tool.leading { w } else { 0. },
                    0.,
                    WIDTH - w,
                    HEIGHT,
                ));
                boxes.push(Tile(
                    TOOLS,
                    if self.tool.leading { 0. } else { WIDTH - w },
                    0.,
                    w,
                    HEIGHT,
                ));
            }
        }
        boxes
    }

    pub(super) fn diagram(&self) -> gpui::Div {
        div()
            .relative()
            .flex_none()
            .bg(rgb(0x101822))
            .rounded_sm()
            .w(px(WIDTH + 1.))
            .h(px(HEIGHT + 1.))
            .children(self.tiles().into_iter().map(|Tile(color, x, y, w, h)| {
                div()
                    .absolute()
                    .left(px(x + 1.))
                    .top(px(y + 1.))
                    .w(px((w - 1.).max(0.)))
                    .h(px((h - 1.).max(0.)))
                    .bg(rgb(color))
            }))
    }

    pub(super) fn summary(&self) -> String {
        let layout = match self.mode {
            Mode::Studio if !self.docked(Group::Hierarchy) => "Hierarchy out",
            Mode::Studio => match (self.stacked, self.swapped) {
                (true, true) => "Tree + Tools right",
                (true, false) => "Tree + Tools left",
                (false, true) => "Tree right",
                (false, false) => "Tree left",
            },
            Mode::Playtest => "Scene + Game",
            Mode::Review => "Asset preview",
        };
        let orientation = match (self.tool.below, self.tool.leading) {
            (true, true) => "Above",
            (true, false) => "Below",
            (false, true) => "Left",
            (false, false) => "Beside",
        };
        let floating = self
            .windows
            .iter()
            .chain(self.previews.iter())
            .flatten()
            .count();
        let mut text = format!("{:?} · {layout} · {orientation}", self.mode);
        if self.wide_assets && self.docked(Group::Assets) {
            text.push_str(" · Full-width Project and Console");
        }
        if self.tool_assets && self.docked(Group::Assets) {
            text.push_str(if self.project_under_tool { " · Project under tool" } else { " · Project with tools" });
        }
        if self.console_front {
            text.push_str(" · Console selected");
        }
        if floating > 0 {
            text.push_str(&format!(" · {floating} floating"));
        }
        text
    }

    pub(super) fn description(&self) -> String {
        let mut lines = vec![self.name.clone(), self.summary()];
        if self.mode == Mode::Review {
            lines.push("Review opens full width when Scene is unavailable.".into());
        } else if self.mode == Mode::Studio && self.stacked && self.docked(Group::Hierarchy) {
            lines.push("Hierarchy and Tools use tabs below 580 px tall.".into());
        }
        if self.tool_assets && self.project_under_tool {
            lines.push("Project and Console sit under a side tool at least 580 px wide. They use a full row in narrower or stacked layouts when space allows.".into());
        } else if self.tool_assets {
            lines.push("Show Project and Console below Scene and tools when the row fits and is docked.".into());
        }
        if self.wide_assets && !self.docked(Group::Assets) {
            lines.push("Project and Console return below all panels when docked.".into());
        }
        for (name, tabs) in [("Tool dock", self.tool.tabs), ("Context dock", self.tool.context_tabs), ("Lower dock", self.tool.lower_tabs)] {
            if !tabs.is_empty() {
                lines.push(format!(
                    "{name} · {}",
                    tabs.iter().map(routes::title).collect::<Vec<_>>().join(", ")
                ));
            }
        }
        let floating: Vec<_> = [
            (Group::Hierarchy, "Hierarchy"),
            (Group::Inspector, "Inspector"),
            (Group::Assets, "Project and Console"),
            (Group::ScenePreview, "Scene preview"),
            (Group::GamePreview, "Game preview"),
        ]
        .into_iter()
        .filter_map(|(g, name)| (!self.docked(g)).then_some(name))
        .collect();
        if !floating.is_empty() {
            lines.push(format!("Separate windows · {}", floating.join(", ")));
        }
        lines.join("\n")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn each_diagram_is_a_partition_and_floating_tiles_are_omitted() {
        for active in [Mode::Studio, Mode::Playtest, Mode::Review] {
            for mask in 0..128 {
                let mut snap = Snapshot::new(
                    "Level design".into(),
                    Layouts {
                        active,
                        ..Default::default()
                    },
                );
                snap.swapped = mask & 8 != 0;
                snap.stacked = mask & 16 != 0;
                snap.tool.below = mask & 32 != 0;
                snap.wide_assets = active == Mode::Studio && mask & 64 != 0;
                if snap.wide_assets {
                    snap.ratios.bottom = 0.55;
                }
                for (i, pane) in snap.windows.iter_mut().enumerate() {
                    *pane = (mask & (1 << i) != 0).then(floating::Placement::centered);
                }
                let boxes = snap.tiles();
                let mut area = 0.;
                for (i, &Tile(_, x, y, w, h)) in boxes.iter().enumerate() {
                    assert!(
                        x >= 0. && y >= 0. && w > 1. && h > 1. && x + w <= WIDTH && y + h <= HEIGHT
                    );
                    assert!(boxes[..i].iter().all(|&Tile(_, a, b, c, d)| a + c <= x
                        || x + w <= a
                        || b + d <= y
                        || y + h <= b));
                    area += w * h;
                }
                assert_eq!(area, WIDTH * HEIGHT);
                if active == Mode::Studio {
                    if snap.wide_assets && snap.docked(Group::Assets) {
                        let shelf = boxes.iter().find(|t| t.0 == LOWER && t.3 == WIDTH).unwrap();
                        assert_eq!(shelf.1, 0.);
                        assert_eq!(shelf.2 + shelf.4, HEIGHT);
                        assert!(boxes
                            .iter()
                            .all(|tile| tile == shelf || tile.2 + tile.4 <= shelf.2));
                    }
                    let tree = boxes.iter().find(|rect| rect.0 == HIERARCHY);
                    assert_eq!(tree.is_some(), snap.docked(Group::Hierarchy));
                    if let Some(rect) = tree {
                        assert_eq!(rect.1 > 0., snap.swapped);
                        assert_eq!(boxes.iter().any(|rect| rect.0 == TOOLS), snap.stacked);
                    }
                }
                assert_eq!(
                    snap.description().contains("Separate windows"),
                    mask & 7 != 0
                );
            }
        }
    }
}
