//! Native module pages. Section links follow the controls actually rendered this frame.
use super::{StudioApp, Tab, nav::meta, path};
use crate::widgets::{TextInput, button, theme::*};
use gpui::{
    Context, Div, Entity, ScrollAnchor, ScrollHandle, SharedString, div, prelude::*, px, rgb,
};
use std::{cell::RefCell, collections::BTreeMap, rc::Rc};

pub(super) type Notes = BTreeMap<&'static str, Entity<TextInput>>;

/// The route followed through related tool links, ending at the active tool.
#[derive(Default)]
pub(super) struct RelatedTools(Vec<Tab>);

impl RelatedTools {
    pub(super) fn clear(&mut self) {
        self.0.clear();
    }

    pub(super) fn retain_at(&mut self, current: Tab) {
        if self.0.last() != Some(&current) {
            self.clear();
        }
    }

    fn previous(&self) -> Option<Tab> {
        self.0.iter().rev().nth(1).copied()
    }

    fn visit(&mut self, from: Tab, to: Tab) {
        self.retain_at(from);
        if self.0.is_empty() {
            self.0.push(from);
        }
        if let Some(index) = self.0.iter().position(|tab| *tab == to) {
            self.0.truncate(index + 1);
        } else {
            self.0.push(to);
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Link {
    Related,
    Back,
    Module,
}

#[derive(Clone, Default)]
pub(super) struct Sections {
    pub scroll: ScrollHandle,
    links: Rc<RefCell<Vec<(&'static str, ScrollAnchor)>>>,
}

impl Sections {
    pub fn begin(&mut self, reset: bool) {
        if reset {
            self.scroll = ScrollHandle::default();
        }
        self.links.borrow_mut().clear();
    }

    pub fn mark(&self, label: &'static str) -> ScrollAnchor {
        let anchor = ScrollAnchor::for_handle(self.scroll.clone());
        self.links.borrow_mut().push((label, anchor.clone()));
        anchor
    }

    pub fn heading(
        &self,
        label: &'static str,
        title: impl Into<SharedString>,
    ) -> gpui::Stateful<Div> {
        let anchor = self.mark(label);
        div()
            .pt_1()
            .pb_1()
            .text_sm()
            .text_color(rgb(TEXT))
            .font_weight(gpui::FontWeight::SEMIBOLD)
            .child(title.into())
            .id(("desk-anchor", self.links.borrow().len() as u64))
            .anchor_scroll(Some(anchor))
    }

    /// A settings link may refer only to a section populated on this page.
    pub fn anchor(&self, label: &'static str) -> Option<ScrollAnchor> {
        self.links.borrow().iter().find(|(name, _)| *name == label).map(|(_, anchor)| anchor.clone())
    }

    pub fn panel(&self, label: &'static str) -> Div {
        div()
            .flex()
            .flex_col()
            .gap_2()
            .min_w_0()
            .p_3()
            .rounded_md()
            .bg(rgb(PANEL))
            .child(self.heading(label, label))
    }

    pub fn links(&self, cx: &mut Context<StudioApp>) -> Option<gpui::Stateful<Div>> {
        let links = self.links.borrow();
        if links.len() < 2 {
            return None;
        }
        let handle = self.scroll.clone();
        let mut bar = div()
            .id("desk-sections")
            .flex_none()
            .flex()
            .flex_wrap()
            .max_h(px(88.))
            .overflow_y_scroll()
            .items_center()
            .gap_1()
            .px_3()
            .py_1()
            .border_b_1()
            .border_color(rgb(BORDER))
            .child(
                button("desk-top", "Top", MUTED).on_click(cx.listener(move |_, _, _, cx| {
                    handle.set_offset(Default::default());
                    cx.notify();
                })),
            );
        for (i, (name, anchor)) in links.iter().enumerate() {
            let anchor = anchor.clone();
            bar = bar.child(
                div()
                    .id(("desk-section", i as u64))
                    .cursor_pointer()
                    .px_2()
                    .py_1()
                    .rounded_sm()
                    .text_xs()
                    .text_color(rgb(MUTED))
                    .hover(|d| d.text_color(rgb(TEXT)).bg(rgb(PANEL2)))
                    .child(*name)
                    .on_click(cx.listener(move |_, _, window, cx| {
                        anchor.scroll_to(window, cx);
                        cx.notify();
                    })),
            );
        }
        Some(bar)
    }
}

pub(super) fn field(label: &'static str, input: Entity<TextInput>) -> Div {
    div()
        .flex()
        .flex_col()
        .gap_1()
        .flex_1()
        .min_w(px(152.))
        .child(div().text_xs().text_color(rgb(MUTED)).child(label))
        .child(input)
}

// Shortcuts open another module without sending the draft or changing tool settings.
pub(super) fn related(t: Tab) -> Option<[Tab; 2]> {
    use Tab::*;
    Some(match t {
        Pitches => [DesignDoc, Backlog],
        DesignDoc => [Knowledge, Backlog],
        Knowledge => [DesignDoc, Chat],
        Chat => [Knowledge, Backlog],
        Jam => [Backlog, Release],
        Narrative => [Localization, Cutscenes],
        Progression => [Abilities, Difficulty],
        UiFlow => [Accessibility, Localization],
        Tutorial => [Playtests, Heatmaps],
        Balance => [Items, Difficulty],
        Items => [Balance, Progression],
        Abilities => [Progression, Balance],
        Difficulty => [Playtests, Balance],
        Checkpoints => [Workspace, Upgrades],
        CodeHealth => [Architecture, Coverage],
        Architecture => [CodeHealth, Coverage],
        Coverage => [CodeHealth, Playtests],
        Upgrades => [Checkpoints, CodeHealth],
        Tweak => [FeelTuner, Playtests],
        FeelTuner => [Tweak, Cameras],
        Review => [Forge, Workflows],
        Forge => [Materials, Animator],
        Materials => [SceneDressing, Lighting],
        Vfx => [Lighting, Performance],
        Animator => [Cutscenes, Playtests],
        Anim2d => [Animator, UiFlow],
        Cutscenes => [Cameras, Music],
        PhysicsFx => [Playtests, Performance],
        SceneDressing => [Lighting, Performance],
        Music => [SurfaceAudio, Cutscenes],
        SurfaceAudio => [Materials, Playtests],
        Levels => [SceneDressing, Lighting],
        SketchLevel => [Levels, Terrain],
        Terrain => [Environment, SceneDressing],
        Lighting => [Golden, Performance],
        Environment => [Lighting, SurfaceAudio],
        Vehicles => [Cameras, Playtests],
        Cameras => [Cutscenes, Playtests],
        EnemyAi => [Difficulty, Playtests],
        Playtests => [Heatmaps, Golden],
        Heatmaps => [Levels, Difficulty],
        Golden => [Playtests, Release],
        Soak => [Crashes, Performance],
        Crashes => [CodeHealth, Playtests],
        Performance => [Devices, Release],
        Accessibility => [UiFlow, Localization],
        Devices => [Crashes, Performance],
        Release => [Licenses, Ship],
        Ship => [Release, StoreKit],
        StoreKit => [Devlog, Ship],
        GameCi => [Release, Ship],
        Licenses => [Release, StoreKit],
        Devlog => [StoreKit, Ship],
        Localization => [Narrative, Accessibility],
        Workspace => [Setup, Checkpoints],
        Usage => [AgentReview, Settings],
        AgentReview => [Usage, Settings],
        Settings => [Toolchain, Usage],
        Setup => [Toolchain, Workspace],
        Toolchain => [Setup, Settings],
        Activity => [AgentReview, Workflows],
        Backlog => [Pitches, Workflows],
        Home | Tools | Workflows | Blueprint | Lane(_) => return None,
    })
}

impl StudioApp {
    pub(super) fn toggle_module(&mut self, t: Tab) {
        // Keep a removed step's instructions until the draft is sent or queued.
        // Only selected steps contribute to draft_request.
        self.nav.modules.toggle(t);
    }

    pub(super) fn draft_request(&self, goal: &str, cx: &Context<Self>) -> String {
        self.nav.modules.with_notes(goal, |tab| {
            self.nav
                .notes
                .get(meta(tab).id)
                .map(|field| field.read(cx).text.clone())
                .unwrap_or_default()
        })
    }

    // Only attach a preview of the choices the user can see. Never serialize a
    // whole form, credentials, or global settings into an agent request.
    fn settings_note(&self, cx: &Context<Self>) -> Option<String> {
        Some(match self.tab {
            Tab::Levels => {
                let ui = &self.levelgen;
                let p = ui.params();
                format!(
                    "{} · {}×{} · seed {} · {:?} pacing · enemy density {} · {}",
                    ui.kind.title(),
                    p.width,
                    p.height,
                    p.seed,
                    ui.curve,
                    ui.density,
                    ui.mode
                )
            }
            Tab::Lighting => {
                let p = &self.lighting.edit;
                format!(
                    "{} · sun pitch {:.1}° · sun {} · fog {}",
                    p.name, p.sun.pitch, p.sun.color, p.fog.enabled
                )
            }
            Tab::Terrain => {
                let p = &self.terrain.spec;
                format!(
                    "{} · seed {} · resolution {} · size {:?} m",
                    p.name, p.seed, p.resolution, p.size
                )
            }
            Tab::Forge => {
                let f = &self.forge;
                format!(
                    "{:?} · {} · {}",
                    f.kind,
                    f.name.read(cx).text,
                    f.desc.read(cx).text
                )
            }
            Tab::Materials => {
                let m = &self.materials;
                format!(
                    "{} · roughness {:.2} · metallic {:.2} · tiling {:.1}",
                    m.name.read(cx).text,
                    m.params.roughness,
                    m.params.metallic,
                    m.tiling
                )
            }
            _ => return None,
        })
    }

    pub(super) fn connections(&mut self, cx: &mut Context<Self>) -> Option<gpui::Stateful<Div>> {
        let t = self.tab;
        let editor = self.editor_visible();
        let route = editor.then(|| super::editor::routes::route(t)).flatten();
        let related = route.map(|r| r.next).or_else(|| related(t));
        let previous = editor.then(|| self.nav.related_tools.previous()).flatten();
        if related.is_none() && previous.is_none() {
            return None;
        }
        let steps = self.nav.modules.steps();
        let position = steps.iter().position(|step| *step == t);
        let mut links = div().flex().items_center().flex_wrap().gap_2();
        let jump = |target: Tab, label: String, link: Link, cx: &mut Context<Self>| {
            let prefix = if link == Link::Back { "desk-back" } else { "desk-link" };
            button(SharedString::from(format!("{prefix}-{}", meta(target).id)), label, MUTED)
            .on_click(cx.listener(move |this, _, _, cx| {
                if this.tab != t {
                    return;
                }
                if this.editor_visible() {
                    let active = this.backend.studio();
                    if !this.nav.section_project.owns(active.as_ref()) {
                        return;
                    }
                    if link == Link::Back && this.nav.related_tools.previous() != Some(target) {
                        return;
                    }
                    let mut trail = std::mem::take(&mut this.nav.related_tools);
                    this.editor_command(super::editor::shortcuts::Command::Page(target), cx);
                    if this.tab == target {
                        match link {
                            Link::Related | Link::Back => trail.visit(t, target),
                            Link::Module => trail.clear(),
                        }
                    }
                    trail.retain_at(this.tab);
                    this.nav.related_tools = trail;
                } else {
                    this.go_tab(target);
                }
                cx.notify();
            }))
        };
        let mut bar = div()
            .id("desk-route")
            .flex_none()
            .flex()
            .flex_col()
            .max_h(px(125.))
            .overflow_y_scroll()
            .gap_2()
            .px_3()
            .py_2()
            .border_b_1()
            .border_color(rgb(BORDER))
            .bg(rgb(RAIL));
        if let Some(from) = previous {
            links = links.child(jump(from, format!("Back to {}", meta(from).label), Link::Back, cx));
        }
        if let Some(i) = position {
            links = links.child(div().text_xs().text_color(rgb(ACCENT)).child(format!(
                "Step {} of {}",
                i + 1,
                steps.len()
            )));
            if i > 0 {
                links = links.child(jump(
                    steps[i - 1],
                    format!("‹  {}", meta(steps[i - 1]).label),
                    Link::Module,
                    cx,
                ));
            }
            if let Some(next) = steps.get(i + 1) {
                links = links.child(jump(*next, format!("{}  ›", meta(*next).label), Link::Module, cx));
            }
            links = links.child(jump(Tab::Tools, "Edit steps".into(), Link::Module, cx));
            if let Some(action) = path::handoff(t) {
                links = links.child(
                    div()
                        .text_xs()
                        .text_color(rgb(WARN))
                        .child(format!("Manual step · {action}")),
                );
            }
            let input = self
                .nav
                .notes
                .entry(meta(t).id)
                .or_insert_with(|| {
                    cx.new(|cx| {
                        TextInput::new(
                            cx,
                            "Optional instructions or output path for this step",
                            false,
                        )
                    })
                })
                .clone();
            if let Some(snapshot) = self.settings_note(cx) {
                let owner = input.downgrade();
                links = links.child(
                    button("desk-attach", "Copy settings to step", MUTED).on_click(cx.listener(
                        move |this, _, _, cx| {
                            if this.tab != t || !this.nav.modules.steps().contains(&t) { return; }
                            if let Some(field) = this.nav.notes.get(meta(t).id).filter(|f|
                                owner.upgrade().as_ref() == Some(*f)
                            ) {
                                field.update(cx, |input, cx| {
                                    if !input.text.ends_with(&snapshot) {
                                        if !input.text.is_empty() {
                                            input.text.push_str(" · ");
                                        }
                                        input.text.push_str(&snapshot);
                                        cx.notify();
                                    }
                                });
                            }
                        },
                    )),
                );
            }
            bar = bar.child(links).child(input);
        } else {
            links = links.child(div().text_xs().text_color(rgb(MUTED))
                .child(route.map(|r|format!("{}  /  Continue in", r.group)).unwrap_or_else(||"Related".into())));
            for next in related.into_iter().flatten() {
                if previous != Some(next) {
                    links = links.child(jump(next, meta(next).label.into(), Link::Related, cx));
                }
            }
            bar = bar.child(links);
        }
        Some(bar)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn related_tool_trail_retraces_multiple_steps_and_retires_on_an_unrelated_page() {
        let mut trail = RelatedTools::default();
        trail.visit(Tab::Terrain, Tab::Environment);
        trail.visit(Tab::Environment, Tab::Lighting);
        assert_eq!(trail.previous(), Some(Tab::Environment));

        trail.visit(Tab::Lighting, Tab::Environment);
        assert_eq!(trail.previous(), Some(Tab::Terrain));
        trail.visit(Tab::Environment, Tab::Terrain);
        assert_eq!(trail.previous(), None);

        trail.visit(Tab::Terrain, Tab::Environment);
        trail.visit(Tab::Environment, Tab::Lighting);
        trail.visit(Tab::Lighting, Tab::Terrain);
        assert_eq!(trail.previous(), None);
        trail.visit(Tab::Terrain, Tab::Environment);
        trail.retain_at(Tab::Home);
        assert!(trail.0.is_empty());
    }

    #[test]
    fn every_module_has_two_distinct_exits() {
        for &t in super::super::nav::ALL {
            assert_eq!(related(t).is_some(), path::available(t), "{t:?}");
            if let Some([a, b]) = related(t) {
                assert!(a != b && a != t && b != t);
            }
        }
    }
}

pub(super) fn caption(label: &'static str) -> Div {
    div().text_xs().text_color(rgb(MUTED)).child(label)
}

pub(super) fn pair(wide: bool, first: Div, second: Div) -> Div {
    div()
        .flex()
        .gap_3()
        .items_start()
        .when(!wide, |d| d.flex_col())
        .children(
            [first, second]
                .into_iter()
                .map(|panel| panel.when(wide, |d| d.flex_1()).when(!wide, |d| d.w_full())),
        )
}
