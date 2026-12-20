//! A selected Project asset can seed an input draft with an explicit click.
use super::*;
use std::path::{Component, Path};

pub(super) fn argument(tool: &str, field: &str, path: &Path) -> Option<String> {
    let ext: &[&str] = match (tool, field) {
        ("mesh_budget_and_rig_auditor", "path") => &["glb", "gltf", "fbx"],
        ("animation_contact_sheet_renderer", "path") => &["glb", "gltf", "fbx"],
        ("model_postprocess", "input") => &["glb", "gltf", "fbx", "obj"],
        ("texture_tileable" | "unity_sprite_slice", "path")
        | ("spritesheet_import", "sheet") => &["png"],
        ("texture_upscale", "input") => &["png", "jpg", "jpeg", "tga", "bmp"],
        ("material_from_textures", "albedo" | "ao" | "height" | "metallic" | "normal" | "roughness") => {
            &["png", "jpg", "jpeg"]
        }
        ("shader_check", "path") | ("shader_preview", "shader") => &["shader"],
        ("shader_preview", "material") => &["mat"],
        _ => return None,
    };
    let suffix = path.extension()?.to_str()?;
    if !path.starts_with("Assets") || !ext.iter().any(|kind| suffix.eq_ignore_ascii_case(kind)) {
        return None;
    }
    let mut result = String::new();
    for component in path.components() {
        let Component::Normal(name) = component else { return None };
        let name = name.to_str()?;
        if name.starts_with('.') || name.contains('\\') || name.chars().any(char::is_control) {
            return None;
        }
        if !result.is_empty() {
            result.push('/');
        }
        result.push_str(name);
    }
    Some(result)
}

impl Form {
    pub(super) fn project_file(
        &self,
        app: &StudioApp,
        index: usize,
        entry: &Entry,
        cx: &mut Context<StudioApp>,
    ) -> Option<gpui::Stateful<gpui::Div>> {
        let root = self.scope.root.as_ref()?;
        let link = app.editor.link.as_ref()?;
        let input = entry.input.read(cx);
        let shader_material = self.scope.tool == "shader_preview" && entry.name == "material";
        if &link.root != root || (!shader_material && !input.text.is_empty())
            || input.composition_pending() || !self.scope.current(app)
        {
            return None;
        }
        let (path, request) = app.editor.project.tool_selection()?;
        let tool = self.scope.tool;
        let field = entry.name;
        let value = argument(tool, field, path)?;
        let name = path.file_name()?.to_str()?;
        if input.text == value {
            return None;
        }
        let expected = input.text.clone();
        let caption = if expected.is_empty() { "Use selected Project file" } else { "Use selected material instead" };
        let key = Arc::downgrade(&self.key);
        Some(
            routes::measure_tool(
                if shader_material { "form-shader-material" } else { "project-file" },
                index == 0 || shader_material,
                button(("tool-project-file", index), caption, MUTED),
                cx,
            )
                .tooltip(crate::app::perf::tip(format!("Set {field} to {name}")))
                .on_click(cx.listener(move |app, _, window, cx| {
                    let Some(current) = Self::current(app, &key) else { return };
                    let Some(root) = current.scope.root.as_ref() else { return };
                    let Some(path) = app.editor.project.current_tool_selection(root, &request) else { return };
                    if app.editor.link.as_ref().is_none_or(|link| &link.root != root)
                        || argument(tool, field, path).as_ref() != Some(&value)
                    {
                        return;
                    }
                    let input = current.fields[index].input.clone();
                    input.update(cx, |input, cx| {
                        if input.replace_from_picker(&expected, &value, window, cx) {
                            window.focus(&input.focus_handle(), cx);
                        }
                    });
                })),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_supported_project_inputs_can_take_the_selected_asset() {
        let cases = [
            ("shader_check", "path", "Assets/Ärt/Hero.SHADER", Some("Assets/Ärt/Hero.SHADER")),
            ("texture_tileable", "path", "Assets/Art/Lake.png", Some("Assets/Art/Lake.png")),
            ("animation_contact_sheet_renderer", "path", "Assets/Rigs/Walk.GLTF", Some("Assets/Rigs/Walk.GLTF")),
            ("animation_contact_sheet_renderer", "path", "Assets/Rigs/Walk.bin", None),
            ("animation_contact_sheet_renderer", "clips", "Assets/Rigs/Walk.GLTF", None),
            ("texture_tileable", "output", "Assets/Art/Lake.png", None),
            ("shader_check", "path", "Assets/Art/Lake.png", None),
            ("shader_check", "path", "Assets/../Other/Lake.shader", None),
            ("shader_check", "path", "/Assets/Lake.shader", None),
            ("shader_check", "path", "Assets/.hidden/Lake.shader", None),
            ("shader_check", "path", "Assets/Art/Sea\nLake.shader", None),
        ];
        for (tool, field, path, expected) in cases {
            assert_eq!(argument(tool, field, Path::new(path)).as_deref(), expected);
        }
    }
}
