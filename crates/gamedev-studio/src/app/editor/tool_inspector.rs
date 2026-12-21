//! Display the installed role schemas and direct output handoffs. Looking up
//! a tool must never call it, change an account, or elevate a grant.
pub(super) mod contracts;
pub(super) mod form;
use super::shell::{col, label, row};
use super::*;
use crate::app::nav;
use gpui::{Div, FontWeight};
use std::sync::LazyLock;

#[derive(Debug)]
struct Schema {
    id: &'static str,
    roles: &'static str,
    required: &'static str,
    optional: &'static str,
}
static SCHEMAS: LazyLock<Vec<Schema>> = LazyLock::new(|| {
    include_str!("tool-inputs.tsv")
        .lines()
        .skip(1)
        .map(|line| {
            let mut fields = line.split('\t');
            Schema {
                id: fields.next().unwrap(),
                roles: fields.next().unwrap(),
                required: fields.next().unwrap(),
                optional: fields.next().unwrap(),
            }
        })
        .collect()
});

fn schema(tab: Tab, id: &str) -> Option<&'static Schema> {
    routes::route(tab)?
        .tools
        .split_ascii_whitespace()
        .find(|&name| name == id)?;
    SCHEMAS.iter().find(|item| item.id == id)
}

fn field(title: &'static str, text: &str) -> Div {
    let body = if text == "-" {
        "None".into()
    } else {
        text.replace(' ', "  ·  ")
    };
    div()
        .flex()
        .flex_col()
        .flex_none()
        .min_w_0()
        .gap_px()
        .child(label(title))
        .child(body)
}

fn reference(
    app: &StudioApp,
    tab: Tab,
    spec: &'static Schema,
    pinned: bool,
    cx: &mut Context<StudioApp>,
) -> Div {
    let name = spec.id;
    div()
        .flex()
        .flex_col()
        .gap_2()
        .p_2()
        .flex_none()
        .bg(rgb(0x191e28))
        .rounded_md()
        .child(
            row()
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_color(rgb(0x98baff))
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(if name == "shader_check" { "Shader Check" } else { name }),
                )
                .child(
                    div()
                        .id("close-schema")
                        .px_1()
                        .cursor_pointer()
                        .child("×")
                        .tooltip(crate::app::perf::tip("Close tool details"))
                        .on_click(cx.listener(move |app, _, w, cx| {
                            if app.tab == tab {
                                app.editor.tool_detail = None;
                            }
                            w.focus(&app.pane_focus(w), cx);
                            cx.notify()
                        })),
                ),
        )
        .child(routes::measure_tool(
            "pin",
            true,
            row()
                .id("favorite-tool")
                .h(px(24.))
                .px_1()
                .rounded_sm()
                .cursor_pointer()
                .hover(|d| d.bg(rgb(0x344564)))
                .text_color(rgb(if pinned { 0xf5c779 } else { 0x98baff }))
                .child(if pinned {
                    "★  Remove from favorites"
                } else {
                    "☆  Add to favorites"
                })
                .on_click(cx.listener(move |app, _, w, cx| {
                    if app.tab == tab && app.editor.tool_detail == Some((tab, name)) {
                        app.editor.remember_tool(name, true);
                        w.focus(&app.pane_focus(w), cx);
                        cx.notify();
                    }
                })),
            cx,
        ))
        // Keep the form controls reachable as the review text wraps in a narrow dock.
        .child(form::panel(app, spec, cx))
        .child(
            div()
                .flex_none()
                .min_w_0()
                .border_l_2()
                .border_color(rgb(0x477bea))
                .pl_2()
                .child(label("What to check"))
                .child(routes::review_tip(name)),
        )
        .child(field("Required", spec.required))
        .when(spec.optional != "-", |d| {
            d.child(field("Optional", spec.optional))
        })
        .child(field("Advertised roles", spec.roles))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PanelOutput {
    Material,
    Upscale,
    Vfx,
    StoreKit,
}

impl PanelOutput {
    fn for_tool(tab: Tab, tool: Option<&str>) -> Option<Self> {
        match (tab, tool) {
            (Tab::Materials, None | Some("material_generate" | "material_from_textures")) => {
                Some(Self::Material)
            }
            (Tab::Materials, Some("texture_upscale")) => Some(Self::Upscale),
            (Tab::Vfx, None | Some("vfx_preview")) => Some(Self::Vfx),
            (Tab::StoreKit, None) => Some(Self::StoreKit),
            _ => None,
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::Material => "material maps",
            Self::Upscale => "upscale images",
            Self::Vfx => "VFX preview files",
            Self::StoreKit => "store kit files",
        }
    }
}

impl StudioApp {
    pub(in crate::app) fn tool_is_open(&self, tab: Tab, id: &str) -> bool {
        self.tab == tab && self.editor.tool_detail.is_some_and(|(owner, name)| owner == tab && name == id)
    }

    // A project switch can race a tool finishing. Never show a path from a
    // different root or follow a relative traversal into another project.
    fn panel_outputs(&self, source: PanelOutput) -> Vec<PathBuf> {
        let Some(root) = self.output_root() else {
            return vec![];
        };
        let mut files = vec![];
        match source {
            PanelOutput::Material => {
                if let Some(set) = &self.materials.preview {
                    files.push(set.preview.clone());
                    files.extend(set.files.iter().map(|(_, p)| p.clone()));
                }
            }
            PanelOutput::Upscale => files.extend(self.local_upscale_files().cloned()),
            PanelOutput::StoreKit => files.extend(self.store_kit.outputs.iter().take(128).cloned()),
            PanelOutput::Vfx => files.extend(self.vfx_ui.preview_files()),
        }
        files.retain(|p| {
            p.strip_prefix(&root).ok().is_some_and(|r| {
                !r.as_os_str().is_empty()
                    && r.components()
                        .all(|part| matches!(part, std::path::Component::Normal(_)))
            })
        });
        files.dedup();
        files
    }

    pub(super) fn shader_check_workspace(&self, cx: &mut Context<Self>) -> Option<Div> {
        if self.tab != Tab::Materials
            || self.editor.tool_detail != Some((Tab::Materials, "shader_check"))
        {
            return None;
        }
        let spec = schema(Tab::Materials, "shader_check")?;
        Some(
            col().flex_1().child(
                div()
                    .id("shader-check-workspace")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .p_2()
                    .child(reference(
                        self,
                        Tab::Materials,
                        spec,
                        self.editor.tool_list.pinned(spec.id),
                        cx,
                    )),
            ),
        )
    }

    pub(super) fn tool_inspector(
        &self,
        focused_tool_in_dock: bool,
        cx: &mut Context<Self>,
    ) -> Option<Div> {
        let tab = self.tab;
        let route = routes::route(tab)?;
        let detail = self
            .editor
            .tool_detail
            .and_then(|(t, id)| (t == tab).then(|| schema(tab, id)).flatten());
        let back = form::back_to_form(self, cx);
        if route.tools.is_empty() {
            return back.map(|card| col().p_2().child(card));
        }
        if matches!(tab, Tab::Review | Tab::Home) && detail.is_none() {
            return None;
        }
        let origin = self.output_root();
        let output_scope = OutputScope::capture(self);
        let active_tool = self.editor.tool_detail;
        let music = origin
            .as_deref()
            .filter(|_| tab == Tab::Music)
            .and_then(|root| self.music_ui.review_sources(root));
        let source = PanelOutput::for_tool(tab, detail.map(|s| s.id));
        let files = source.map_or_else(Vec::new, |source| self.panel_outputs(source));
        let selected = if source == Some(PanelOutput::Material) {
            self.current_material_channel()
        } else {
            None
        };
        let mut contents = div()
            .id(SharedString::from(format!(
                "tool-details-{}",
                nav::meta(tab).id
            )))
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .gap_2()
            .p_2()
            .children(back)
            .children(self.back_to_recorded_tool_result(cx))
            .child(
                row()
                    .flex_none()
                    .child(
                        div()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(routes::title(tab)),
                    )
                    .child(div().flex_1())
                    .child(label(route.group)),
            );
        if tab == Tab::Forge && detail.is_none() {
            if let Some(report) = self.variant_report(cx) {
                contents = contents.child(report);
            }
        }
        if let Some(spec) = detail {
            if let Some((comparison, scroll)) = form::comparison(self, cx) {
                contents = contents
                    .when_some(scroll.as_ref(), |d, scroll| d.track_scroll(scroll))
                    .child(comparison);
            }
            if spec.id == "texture_tileable" {
                let path = self
                    .editor
                    .project
                    .selected()
                    .filter(|p| p.extension().is_some_and(|e| e.eq_ignore_ascii_case("png")))
                    .map(std::path::Path::to_owned);
                let root = self.output_root();
                if let Some(path) = path.filter(|_| root.is_some()) {
                    contents = contents.child(
                        crate::widgets::button("inspect-tile", "Inspect 2 × 2 repeat", 0x3769d7)
                            .on_click(cx.listener(move |app, _, _, cx| {
                                if app.tab == tab
                                    && app.editor.tool_detail == Some((tab, "texture_tileable"))
                                    && root == app.output_root()
                                    && app.editor.project.selected() == Some(path.as_path())
                                {
                                    app.open_variant_family(path.clone(), Some(true), None, cx);
                                }
                            })),
                    );
                }
                contents=contents.child(label("Select an opaque PNG in Project, 8–2048 px per side. Compare seam repairs locally before staging."));
            }
            if spec.id == "mesh_budget_and_rig_auditor" {
                contents = contents.child(self.audit_link(cx));
            }
            if !focused_tool_in_dock {
                contents = contents.child(reference(
                    self,
                    tab,
                    spec,
                    self.editor.tool_list.pinned(spec.id),
                    cx,
                ));
            }
        }
        if let Some(stems) = music.as_ref() {
            contents = contents.child(
                div()
                    .flex_none()
                    .p_2()
                    .rounded_md()
                    .bg(rgb(0x191e28))
                    .child(label("Source audio"))
                    .child(div().min_w_0().text_sm().child(stems.caption.clone())),
            );
        }
        let linked = music.as_ref().is_some_and(|s| s.focus.is_some());
        if let Some(output_scope) = output_scope {
            let preview_label = if linked {
                "Inspect source audio  ↗".to_owned()
            } else if let Some(source) = source.filter(|_| !files.is_empty()) {
                format!("Inspect {} {}  ↗", files.len(), source.label())
            } else {
                "Browse project previews  ↗".to_owned()
            };
            contents = contents.child(routes::measure_tool(
                "inspect-output",
                tab == Tab::Music,
                div()
                    .id("panel-inspect-files")
                    .px_2()
                    .py_1()
                    .rounded_sm()
                    .flex_none()
                    .bg(rgb(if !linked && files.is_empty() {
                        0x343e50
                    } else {
                        0x2858c9
                    }))
                    .cursor_pointer()
                    .hover(|d| d.bg(rgb(0x3769d7)))
                    .child(preview_label)
                    .on_click(cx.listener(move |app, _, _, cx| {
                        if app.tab != tab
                            || !output_scope.current(app)
                            || app.editor.tool_detail != active_tool
                        {
                            return;
                        }
                        if tab == Tab::Music {
                            let current = origin
                                .as_deref()
                                .and_then(|root| app.music_ui.review_sources(root));
                            if current != music
                                || app.music_ui.confirm.is_some()
                                || app.music_ui.editing.is_some()
                            {
                                return;
                            }
                            if let Some(sources) = current.filter(|s| s.focus.is_some()) {
                                app.inspect_music_source(&sources, cx);
                                return;
                            }
                            app.music_stop();
                        }
                        if let Some(source) = source.filter(|_| !files.is_empty()) {
                            if app.panel_outputs(source) == files
                                && (source != PanelOutput::Material
                                    || selected == app.current_material_channel())
                            {
                                app.inspect_tool_files_at(files.clone(), selected, source.label(), cx)
                            }
                        } else {
                            app.show_outputs(None, cx)
                        }
                    })),
                cx,
            ));
        } else {
            contents = contents.child(label("Open a project to browse previews.").flex_none());
        }
        contents = contents.child(label("Tool inputs and roles").flex_none());
        for (i, id) in route.tools.split_ascii_whitespace().enumerate() {
            let active = detail.is_some_and(|s| s.id == id);
            contents = contents.child(
                row()
                    .id(("inspect-schema", i))
                    .flex_none()
                    .h(px(25.))
                    .px_1()
                    .cursor_pointer()
                    .rounded_sm()
                    .when(active, |d| d.bg(rgb(0x284e9c)))
                    .hover(|d| d.bg(rgb(0x3c4b62)))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .child(id.replace('_', " ")),
                    )
                    .child(if active { "⌃" } else { "›" })
                    .tooltip(crate::app::perf::tip(routes::tool_hint(tab, id)))
                    .on_click(cx.listener(move |s, _, w, cx| {
                        if s.tab != tab {
                            return;
                        }
                        w.focus(&s.pane_focus(w), cx);
                        s.editor.tool_detail = (!active).then_some((tab, id));
                        if !active {
                            s.editor.remember_tool(id, false);
                        }
                        cx.notify();
                    })),
            );
        }
        Some(col().flex_1().child(contents))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeSet;
    #[test]
    fn panel_outputs_belong_to_the_current_tool() {
        let cases = [
            (Tab::Materials, None, Some(PanelOutput::Material)),
            (Tab::Materials, Some("material_generate"), Some(PanelOutput::Material)),
            (Tab::Materials, Some("material_from_textures"), Some(PanelOutput::Material)),
            (Tab::Materials, Some("texture_upscale"), Some(PanelOutput::Upscale)),
            (Tab::Materials, Some("shader_check"), None),
            (Tab::Materials, Some("unity_create_material"), None),
            (Tab::Vfx, None, Some(PanelOutput::Vfx)),
            (Tab::Vfx, Some("vfx_preview"), Some(PanelOutput::Vfx)),
            (Tab::Vfx, Some("vfx_build"), None),
            (Tab::StoreKit, None, Some(PanelOutput::StoreKit)),
            (Tab::Forge, Some("material_generate"), None),
        ];
        for (tab, tool, expected) in cases {
            assert_eq!(PanelOutput::for_tool(tab, tool), expected, "{tool:?}");
        }
    }

    #[test]
    fn only_the_owning_panel_shows_a_tool_and_its_advertised_grants() {
        let expected: Value = serde_json::from_str(include_str!(
            "../../../../../docs/editor/role-inventory.json"
        ))
        .unwrap();
        let mut observed = BTreeSet::new();
        for spec in SCHEMAS.iter() {
            assert!(observed.insert(spec.id));
            let homes: Vec<_> = nav::ALL
                .iter()
                .filter(|&&tab| schema(tab, spec.id).is_some())
                .collect();
            assert_eq!(homes.len(), 1);
            let grants = expected["tools"][spec.id]
                .as_object()
                .unwrap()
                .keys()
                .map(String::as_str)
                .collect::<BTreeSet<_>>();
            assert_eq!(grants, spec.roles.split_ascii_whitespace().collect());
        }
        assert_eq!(observed.len(), expected["tools"].as_object().unwrap().len());
        assert_eq!(
            schema(Tab::Materials, "material_generate")
                .unwrap()
                .required,
            "name prompt"
        );
        assert!(schema(Tab::Lighting, "material_generate").is_none());
        assert!(schema(Tab::Materials, "not_a_tool").is_none());
    }
}
