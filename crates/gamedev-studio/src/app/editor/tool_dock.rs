//! One workspace, two independently sized surfaces. Only the split and its
//! orientation are saved. Reopening a project never restores a tool operation.
use super::*;
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub(super) struct Placement {
    pub below: bool,
    pub side_fraction: f32,
    pub lower_fraction: f32,
}
impl Default for Placement {
    fn default() -> Self {
        Self {
            below: false,
            side_fraction: 0.50,
            lower_fraction: 0.48,
        }
    }
}
impl Placement {
    pub(super) fn valid(self) -> bool {
        (0.30..=0.72).contains(&self.side_fraction) && (0.28..=0.68).contains(&self.lower_fraction)
    }
    pub(super) fn measure(self, width: f32, height: f32, rail: f32) -> Geometry {
        let space = (width - rail - 5.).max(1.);
        let below = self.below || space < 725.;
        let context = if below && space < 830. {
            0.
        } else if below {
            (width * 0.23).clamp(240., 380.)
        } else {
            0.
        };
        let tool_width = if below {
            space - context
        } else {
            (width * self.side_fraction).clamp(420., (space - 300.).max(420.))
        };
        Geometry {
            below,
            context,
            tool_width,
            scene_width: (space - if below { context } else { tool_width }).max(1.),
            tool_height: (height * self.lower_fraction).clamp(190., (height - 285.).max(190.)),
        }
    }
}

pub(super) struct Geometry {
    pub below: bool,
    pub context: f32,
    pub tool_width: f32,
    pub scene_width: f32,
    pub tool_height: f32,
}
impl Geometry {
    pub(super) fn inline_context_width(&self) -> f32 {
        (self.scene_width * 0.4).clamp(212., 285.)
    }
    pub(super) fn camera_width(&self) -> f32 {
        if self.below && self.context == 0. {
            self.scene_width - self.inline_context_width() - 5.
        } else {
            self.scene_width
        }
    }
}

#[derive(Default, Clone, Copy, PartialEq, Eq)]
pub(super) enum ContextTab {
    #[default]
    Inputs,
    Inspector,
    Agent,
}

#[derive(Default)]
pub(super) struct Dock {
    pub history: Vec<Tab>,
    pub context: ContextTab,
    pub tree: bool,
    pub scene_focus: bool,
    pub expanded: bool,
    pub(super) snap: Option<shell::snap::Pin>,
}
impl Dock {
    pub(super) fn visit(&mut self, tab: Tab) {
        if self.history.first() == Some(&tab) {
            return;
        }
        self.history.retain(|old| *old != tab);
        self.history.insert(0, tab);
        self.history.truncate(5);
        self.context = ContextTab::Inputs;
        self.scene_focus = false;
    }
    pub(super) fn select_scene(&mut self) {
        self.scene_focus = true;
        self.context = ContextTab::Inspector;
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn dock_preserves_scene_and_tool_at_compact_and_wide_sizes() {
        for width in [820., 960., 1180., 1360., 1920., 2560.] {
            for below in [false, true] {
                for side_fraction in [0.3, 0.5, 0.72] {
                    let p = Placement {
                        below,
                        side_fraction,
                        ..Default::default()
                    };
                    let rail = width * 0.19 + 5.;
                    let g = p.measure(width, 740., rail);
                    assert!(g.camera_width() >= 300. && g.tool_width >= 420.);
                    let used =
                        g.scene_width + rail + 5. + if g.below { g.context } else { g.tool_width };
                    assert!((used - width).abs() < 0.01);
                    if width < 900. {
                        assert!(g.below);
                    }
                    assert!(g.tool_height <= 455.);
                }
            }
        }
    }
    #[test]
    fn tabs_are_recent_unique_and_never_transfer_scene_focus_to_another_tool() {
        let mut d = Dock::default();
        d.visit(Tab::Lighting);
        d.select_scene();
        d.visit(Tab::Lighting);
        assert!(d.scene_focus);
        d.visit(Tab::Materials);
        assert!(!d.scene_focus);
        d.visit(Tab::Lighting);
        assert_eq!(d.history, vec![Tab::Lighting, Tab::Materials]);
    }
}
