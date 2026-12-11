//! Shader templates for the `shader_create` MCP tool (`shaders/<pipeline>/<kind>.shader`, with
//! partials `shaders/<pipeline>/_<name>.hlsl`). Rendering, lint and budgets live in
//! `studio_core::shader`; this module only embeds the raw text.

use include_dir::{include_dir, Dir};

static SHADERS: Dir<'static> = include_dir!("$CARGO_MANIFEST_DIR/shaders");

/// Template kinds (one `.shader` per kind and pipeline).
pub const KINDS: [&str; 7] = ["unlit", "lit", "toon", "dissolve", "outline", "water", "custom"];
/// Render pipelines with templates.
pub const PIPELINES: [&str; 2] = ["urp", "builtin"];

/// Raw template text for `pipeline` (`urp` | `builtin`) and `kind`.
pub fn template(pipeline: &str, kind: &str) -> Option<&'static str> {
    SHADERS.get_file(format!("{pipeline}/{kind}.shader")).and_then(|f| f.contents_utf8())
}

/// Raw partial (`{{> name}}` in a template) for `pipeline`.
pub fn partial(pipeline: &str, name: &str) -> Option<&'static str> {
    SHADERS.get_file(format!("{pipeline}/_{name}.hlsl")).and_then(|f| f.contents_utf8())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_kind_has_a_template_per_pipeline() {
        for p in PIPELINES {
            for k in KINDS {
                let t = template(p, k).unwrap_or_else(|| panic!("{p}/{k}"));
                assert!(t.contains("Shader \"{{NAME}}\""), "{p}/{k}");
                assert!(t.contains("{{CUSTOM}}") && t.contains("{{PROPERTIES}}"), "{p}/{k}");
                for line in t.lines().filter(|l| l.trim().starts_with("{{>")) {
                    let name = line.trim().trim_start_matches("{{>").trim_end_matches("}}").trim();
                    assert!(partial(p, name).is_some(), "{p}/{k} uses missing partial {name}");
                }
            }
        }
        assert!(template("hdrp", "lit").is_none());
    }
}
