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
                        .child(name),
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
        .child(form::panel(app, spec, cx))
        .child(field("Required", spec.required))
        .when(spec.optional != "-", |d| {
            d.child(field("Optional", spec.optional))
        })
        .child(field("Advertised roles", spec.roles))
}

impl StudioApp {
    // A project switch can race a tool finishing. Never show a path from a
    // different root or follow a relative traversal into another project.
    fn panel_outputs(&self, tab: Tab) -> Vec<PathBuf> {
        let Some(root) = self.editor.link.as_ref().map(|link| &link.root) else {
            return vec![];
        };
        let mut files = vec![];
        match tab {
            Tab::Materials => {
                if let Some(set) = self
                    .materials
                    .preview
                    .as_ref()
                    .filter(|_| self.editor.tool_detail != Some((tab, "texture_upscale")))
                {
                    files.push(set.preview.clone());
                    files.extend(set.files.iter().map(|(_, p)| p.clone()));
                } else {
                    for (source, result, _) in self.upscale_ui.results.iter().take(32) {
                        files.push(source.clone());
                        files.push(result.clone());
                    }
                }
            }
            Tab::StoreKit => files.extend(self.store_kit.outputs.iter().take(128).cloned()),
            Tab::Vfx => files.extend(self.vfx_ui.preview_files()),
            _ => (),
        }
        files.retain(|p| {
            p.strip_prefix(root).ok().is_some_and(|r| {
                !r.as_os_str().is_empty()
                    && r.components()
                        .all(|part| matches!(part, std::path::Component::Normal(_)))
            })
        });
        files.dedup();
        files
    }

    pub(super) fn tool_inspector(&self, cx: &mut Context<Self>) -> Option<Div> {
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
        let active_tool = self.editor.tool_detail;
        let music = origin
            .as_deref()
            .filter(|_| tab == Tab::Music)
            .and_then(|root| self.music_ui.review_sources(root));
        let files = self.panel_outputs(tab);
        let selected =
            if tab == Tab::Materials && self.editor.tool_detail != Some((tab, "texture_upscale")) {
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
            contents = contents.child(reference(
                self,
                tab,
                spec,
                self.editor.tool_list.pinned(spec.id),
                cx,
            ))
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
                .child(if linked {
                    "Inspect source audio  ↗".to_owned()
                } else if files.is_empty() {
                    "Browse project previews  ↗".to_owned()
                } else {
                    format!("Inspect {} output files  ↗", files.len())
                })
                .on_click(cx.listener(move |app, _, _, cx| {
                    if app.tab != tab
                        || app.output_root() != origin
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
                    if files.is_empty() {
                        app.show_outputs(None, cx)
                    } else if app.panel_outputs(tab) == files
                        && (tab != Tab::Materials
                            || active_tool == Some((tab, "texture_upscale"))
                            || selected == app.current_material_channel())
                    {
                        app.inspect_tool_files_at(files.clone(), selected, cx)
                    }
                })),
            cx,
        ));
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
                    .tooltip(crate::app::perf::tip(format!("Inspect {id}")))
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
