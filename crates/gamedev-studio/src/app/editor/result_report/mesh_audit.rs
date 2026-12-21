//! Read-only measurements from a completed managed mesh audit. Recorded model
//! paths, material names and diagnostic text can contain private project data.
use gpui::{Div, div, prelude::*, rgb};
use serde_json::Value;

use crate::widgets::theme::{ACCENT, MUTED, OK, WARN};

#[derive(Debug, PartialEq, Eq)]
struct Measurement {
    value: Option<u64>,
    limit: Option<u64>,
}

#[derive(Debug, PartialEq, Eq)]
pub(super) struct MeshAudit {
    format: &'static str,
    tier: &'static str,
    passed: bool,
    resources: [Measurement; 4],
    texture_count: usize,
    clips: usize,
    pivot_ok: bool,
    errors: usize,
    warnings: usize,
    findings: Vec<(bool, &'static str)>,
}

const RESOURCE_FIELDS: [(&str, &str); 4] = [
    ("Triangles", "maxTris"),
    ("Material slots", "maxMaterials"),
    ("Largest texture side (px)", "maxTexturePx"),
    ("Bones", "maxBones"),
];

impl MeshAudit {
    pub(super) fn read(result: &Value) -> Option<Self> {
        let format = match result["format"].as_str()? {
            "gltf" => "glTF",
            "glb" => "GLB",
            "fbx" => "FBX",
            _ => return None,
        };
        let budget = result["budget"].as_object()?;
        let tier = match budget.get("tier").and_then(Value::as_str) {
            Some("prop") => "Prop",
            Some("character") => "Character",
            Some("hero") => "Hero",
            Some("environment") => "Environment",
            Some("animation") => "Animation",
            _ => "Custom",
        };
        let textures = result["textures"].as_array()?;
        let largest_texture = textures.iter().try_fold(0_u64, |largest, texture| {
            let width = texture["width"].as_u64()?;
            let height = texture["height"].as_u64()?;
            (width > 0 && height > 0).then_some(largest.max(width.max(height)))
        });
        let values = [
            Some(result["triangles"].as_u64()?),
            Some(result["materials"].as_array()?.len() as u64),
            largest_texture,
            Some(result["bones"].as_u64()?),
        ];
        let mut resources = values.map(|value| Measurement { value, limit: None });
        for (resource, (_, key)) in resources.iter_mut().zip(RESOURCE_FIELDS) {
            if let Some(limit) = budget.get(key).filter(|limit| !limit.is_null()) {
                resource.limit = Some(limit.as_u64()?);
            }
        }

        let mut errors = 0;
        let mut warnings = 0;
        let mut findings = Vec::new();
        for issue in result["issues"].as_array()? {
            let error = match issue["severity"].as_str()? {
                "error" => {
                    errors += 1;
                    true
                }
                "warning" => {
                    warnings += 1;
                    false
                }
                "info" => continue,
                _ => return None,
            };
            let line = finding(issue["code"].as_str()?);
            if !findings.contains(&(error, line)) {
                findings.push((error, line));
            }
        }
        findings.sort_by_key(|(error, _)| !error);
        let passed = result["pass"].as_bool()?;
        if passed != (errors == 0) {
            return None;
        }
        Some(Self {
            format,
            tier,
            passed,
            resources,
            texture_count: textures.len(),
            clips: result["clips"].as_array()?.len(),
            pivot_ok: result["pivot"]["ok"].as_bool()?,
            errors,
            warnings,
            findings,
        })
    }

    pub(super) fn view(&self) -> Div {
        let line = |text: String, color| div().text_color(rgb(color)).child(text);
        let mut card = div()
            .flex()
            .flex_col()
            .flex_none()
            .gap_1()
            .p_2()
            .rounded_md()
            .bg(rgb(0x191e28))
            .child(line(
                "Mesh Budget & Rig Audit · Saved report".into(),
                ACCENT,
            ))
            .child(line(
                format!("{} · {} budget", self.format, self.tier),
                MUTED,
            ))
            .child(line(
                if self.passed {
                    "Source audit passed"
                } else {
                    "Source audit found errors"
                }
                .into(),
                if self.passed { OK } else { WARN },
            ));
        for ((label, _), measure) in RESOURCE_FIELDS.into_iter().zip(&self.resources) {
            let observed = match measure.value {
                Some(0) if label == RESOURCE_FIELDS[2].0 => "none".to_owned(),
                Some(value) => value.to_string(),
                None => "unknown".to_owned(),
            };
            let caption = match measure.limit {
                Some(limit) => format!("{label} · {observed} / {limit} limit"),
                None => format!("{label} · {observed}"),
            };
            let color = if measure
                .value
                .zip(measure.limit)
                .is_some_and(|(value, limit)| value > limit)
            {
                WARN
            } else {
                MUTED
            };
            card = card.child(line(caption, color));
        }
        card = card
            .child(line(
                format!(
                    "{} textures · {} clips · {}",
                    self.texture_count,
                    self.clips,
                    if self.pivot_ok {
                        "Pivot within tolerance"
                    } else {
                        "Check bottom-center pivot"
                    }
                ),
                MUTED,
            ))
            .child(line(
                format!("{} errors · {} warnings", self.errors, self.warnings),
                MUTED,
            ));
        for &(error, caption) in self.findings.iter().take(5) {
            card = card.child(line(
                format!("{} · {caption}", if error { "Error" } else { "Warning" }),
                WARN,
            ));
        }
        if self.findings.len() > 5 {
            card = card.child(line(
                format!("{} more kinds of findings", self.findings.len() - 5),
                MUTED,
            ));
        }
        card.child(line(
            "Recorded source measurements · Unity import unchecked".into(),
            MUTED,
        ))
    }
}

fn finding(code: &str) -> &'static str {
    match code {
        "tri_budget_exceeded" => "Triangle count exceeds budget",
        "material_budget_exceeded" => "Material slots exceed budget",
        "texture_budget_exceeded" => "Texture size exceeds budget",
        "bone_budget_exceeded" => "Bone count exceeds budget",
        "texture_unreadable" => "A source texture could not be read",
        "texture_not_pot" => "A source texture is not power of two",
        "degenerate_triangles" => "Zero-area triangles",
        "no_geometry" => "No triangle meshes",
        "missing_uv0" => "Meshes are missing primary UVs",
        "uv_outside_0_1" => "UV coordinates extend outside 0–1",
        "not_humanoid" => "Rig did not match a humanoid skeleton",
        "non_unit_scale" => "Transforms have non-unit scale",
        "pivot_not_bottom_center" => "Pivot differs from bottom center",
        "suspicious_size" => "Check exported units",
        "unweighted_vertices" => "Vertices without skin weights",
        "empty_clip" => "Clip has zero duration",
        "unexpected_fps" => "Unexpected clip frame rate",
        "no_clips" => "Animation file has no clips",
        _ => "Other source finding",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn saved_mesh_audit_reports_limits_and_hides_private_diagnostics() {
        let mut result = json!({
            "format":"gltf","budget":{"tier":"prop","maxTris":3000,"maxMaterials":2,"maxTexturePx":1024},
            "triangles":384,"materials":["Private material", "Glass"],"bones":0,
            "textures":[{"width":2048,"height":128,"source":"/Users/example/secret.png"}],
            "clips":[{}],"pivot":{"ok":true},
            "issues":[
                {"severity":"warning","code":"unexpected_fps","message":"Private clip"},
                {"severity":"error","code":"texture_budget_exceeded","message":"Private texture"}
            ],
            "pass":false
        });
        let report = MeshAudit::read(&result).unwrap();
        assert_eq!(
            report.resources[2],
            Measurement {
                value: Some(2048),
                limit: Some(1024)
            }
        );
        assert_eq!(
            report.findings,
            [
                (true, "Texture size exceeds budget"),
                (false, "Unexpected clip frame rate")
            ]
        );
        assert!(!format!("{report:?}").contains("Private"));
        result["textures"][0]["height"] = json!(0);
        assert_eq!(MeshAudit::read(&result).unwrap().resources[2].value, None);
        result["textures"] = json!([]);
        assert_eq!(
            MeshAudit::read(&result).unwrap().resources[2].value,
            Some(0)
        );
        result["budget"]["maxTexturePx"] = json!("1024");
        assert!(MeshAudit::read(&result).is_none());
        result["budget"]["maxTexturePx"] = json!(1024);
        result["pass"] = json!(true);
        assert!(MeshAudit::read(&result).is_none());
    }
}
