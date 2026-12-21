//! Typed, read-only projection of a completed managed Shader Check. The
//! compiler can echo source, private include paths and arbitrary text.
use gpui::{Div, div, prelude::*, rgb};
use serde_json::Value;
use studio_core::shader::Platform;

use crate::widgets::theme::{ACCENT, MUTED, OK, WARN};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Compiler {
    Clean,
    Errors,
    Skipped,
    Failed,
    Unknown,
}

#[derive(Debug, PartialEq, Eq)]
struct Location {
    error: bool,
    platform: &'static str,
    line: Option<u64>,
}

#[derive(Debug, PartialEq, Eq)]
pub(super) struct ShaderCheck {
    lint: bool,
    passes: u64,
    variants: u64,
    samples: u64,
    estimates: Vec<(Platform, bool)>,
    compiler: Compiler,
    supported: Option<bool>,
    totals: [usize; 2],
    locations: Vec<Location>,
}

impl ShaderCheck {
    pub(super) fn read(result: &Value) -> Option<Self> {
        let budget = &result["budget"];
        let compile = &result["compile"];
        let mut estimates = Vec::new();
        for row in budget["platforms"].as_array()? {
            let platform: Platform = row["platform"].as_str()?.parse().ok()?;
            let pass = row["pass"].as_bool()?;
            if let Some((_, previous)) = estimates.iter().find(|(target, _)| *target == platform) {
                if *previous != pass {
                    return None;
                }
            } else {
                estimates.push((platform, pass));
            }
        }
        let mut locations = Vec::new();
        let mut totals = [0; 2];
        for (index, field) in ["errors", "warnings"].into_iter().enumerate() {
            let Some(rows) = compile[field].as_array() else {
                continue;
            };
            totals[index] = rows.len();
            locations.extend(rows.iter().take(6).map(|row| Location {
                error: index == 0,
                platform: match row["platform"].as_str() {
                    Some("Metal") => "Metal",
                    Some("D3D11") => "Direct3D 11",
                    Some("D3D12") => "Direct3D 12",
                    Some("Vulkan") => "Vulkan",
                    Some("GLES3x") => "OpenGL ES",
                    Some("GLCore") => "OpenGL Core",
                    Some("WebGPU") => "WebGPU",
                    _ => "Platform unspecified",
                },
                line: row["line"].as_u64().filter(|&line| line > 0),
            }));
        }
        let compiler = if compile.get("error").is_some() {
            Compiler::Failed
        } else if totals[0] > 0 || compile["hasError"] == true {
            Compiler::Errors
        } else if compile.get("skipped").is_some() {
            Compiler::Skipped
        } else if compile["hasError"] == false {
            Compiler::Clean
        } else {
            Compiler::Unknown
        };
        Some(Self {
            lint: result["lint"]["ok"].as_bool()?,
            passes: budget["passes"].as_u64()?,
            variants: budget["variants"].as_u64()?,
            samples: budget["textureSamples"].as_u64()?,
            estimates,
            compiler,
            supported: compile["isSupported"].as_bool(),
            totals,
            locations,
        })
    }

    #[cfg(debug_assertions)]
    pub(super) fn matches_lab_fixture(&self) -> bool {
        self.compiler == Compiler::Skipped
            && self.lint
            && self.estimates == [(Platform::Mobile, false), (Platform::Desktop, true)]
    }

    pub(super) fn view(&self) -> Div {
        let (compiler_label, color) = match self.compiler {
            Compiler::Clean => ("Unity reported no compiler errors", OK),
            Compiler::Errors => ("Unity reported compiler errors", WARN),
            Compiler::Skipped => ("Unity compiler unchecked · skipped", MUTED),
            Compiler::Failed => (
                "Unity compiler result unavailable · check returned an error",
                WARN,
            ),
            Compiler::Unknown => ("Unity compiler unchecked · outcome unavailable", MUTED),
        };
        let line = |text: String, color| div().text_color(rgb(color)).child(text);
        let mut card = div()
            .flex()
            .flex_col()
            .flex_none()
            .gap_1()
            .p_2()
            .rounded_md()
            .bg(rgb(0x191e28))
            .child(line("Shader Check · Saved report".into(), ACCENT))
            .child(line(compiler_label.into(), color))
            .child(line(
                if self.lint {
                    "Source lint passed"
                } else {
                    "Source lint found errors"
                }
                .into(),
                if self.lint { OK } else { WARN },
            ))
            .child(line(
                format!(
                    "{} passes · {} estimated variants · {} texture samples per program",
                    self.passes, self.variants, self.samples,
                ),
                MUTED,
            ));
        for (target, pass) in &self.estimates {
            let target = match target {
                Platform::Mobile => "Mobile",
                Platform::Desktop => "Desktop",
            };
            let verdict = if *pass {
                "within budget estimate"
            } else {
                "over budget estimate"
            };
            card = card.child(line(
                format!("{target} · {verdict}"),
                if *pass { OK } else { WARN },
            ));
        }
        if self.supported == Some(false) {
            card = card.child(line(
                "The Editor reported no support for this shader.".into(),
                WARN,
            ));
        }
        if self.totals != [0; 2] {
            card = card.child(line(
                format!(
                    "{} compiler errors · {} warnings",
                    self.totals[0], self.totals[1]
                ),
                MUTED,
            ));
        }
        for row in &self.locations {
            let severity = if row.error { "Error" } else { "Warning" };
            let mut caption = format!("{severity} · {}", row.platform);
            if let Some(line_number) = row.line {
                caption.push_str(&format!(" · line {line_number}"));
            }
            card = card.child(line(caption, if row.error { WARN } else { MUTED }));
        }
        let extra = self.totals.iter().sum::<usize>() - self.locations.len();
        if extra > 0 {
            card = card.child(line(format!("{extra} more compiler messages"), MUTED));
        }
        card.child(line(
            "Open the Unity Console for full messages. Unity can compile other variants when they render.".into(),
            MUTED,
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn recorded_status_distinguishes_static_checks_and_actual_compiler_results() {
        let mut result = json!({
            "pass":true,"lint":{"ok":true},
            "budget":{"passes":1,"textureSamples":4,"variants":6,"platforms":[
                {"platform":"mobile","pass":false},{"platform":"desktop","pass":true}
            ]}
        });
        for (compile, expected) in [
            (json!({"skipped":"Unity unavailable"}), Compiler::Skipped),
            (json!({"error":"private path"}), Compiler::Failed),
            (json!({"hasError":false,"errors":[]}), Compiler::Clean),
            (json!({"hasError":true}), Compiler::Errors),
            (json!({}), Compiler::Unknown),
        ] {
            result["compile"] = compile;
            let report = ShaderCheck::read(&result).unwrap();
            assert_eq!(report.compiler, expected);
            assert_eq!(
                report.estimates,
                vec![(Platform::Mobile, false), (Platform::Desktop, true)]
            );
        }
        result["compile"] = json!({"hasError":false,"errors":[
            {"message":"private source","file":"/Users/private/secret.shader","line":12,"platform":"Metal"},
            {"platform":"private custom backend","line":0}
        ]});
        let report = ShaderCheck::read(&result).unwrap();
        assert_eq!(report.compiler, Compiler::Errors);
        assert_eq!(report.totals, [2, 0]);
        assert_eq!(
            report.locations,
            vec![
                Location {
                    error: true,
                    platform: "Metal",
                    line: Some(12)
                },
                Location {
                    error: true,
                    platform: "Platform unspecified",
                    line: None
                }
            ]
        );
        let debug = format!("{report:?}");
        assert!(!debug.contains("private") && !debug.contains("secret.shader"));
    }
}
