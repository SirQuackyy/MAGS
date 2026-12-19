//! Cached compiler messages attached to a verified Unity material preview.
use super::*;

#[derive(Clone)]
pub(in crate::app::editor) struct Status {
    epoch: String,
    revision: u64,
    name: String,
    pipeline: String,
    graphics_api: String,
    supported: bool,
    error: bool,
    count: usize,
    messages: Vec<Message>,
}

#[derive(Clone)]
struct Message {
    error: bool,
    message: String,
    location: String,
}

fn text(v: &Value, n: usize) -> Option<String> {
    let s = v.as_str()?;
    (!s.is_empty() && s.chars().count() <= n && !s.chars().any(char::is_control))
        .then(|| s.to_owned())
}

impl Status {
    pub(in crate::app::editor) fn read(r: &Value, epoch: &str) -> Option<Self> {
        let rows = r["messages"].as_array()?;
        let count = usize::try_from(r["count"].as_u64()?).ok()?;
        if r["version"] != 1 || rows.len() != count.min(6) {
            return None;
        }
        let messages = rows
            .iter()
            .map(|row| {
                let file = text(&row["file"], 120)?;
                let line = row["line"].as_u64()?;
                let platform = text(&row["platform"], 60)?;
                let location = if file == "Unavailable" {
                    platform
                } else if line == 0 {
                    format!("{file} · {platform}")
                } else {
                    format!("{file}:{line} · {platform}")
                };
                Some(Message {
                    error: row["error"].as_bool()?,
                    message: text(&row["message"], 240)?,
                    location,
                })
            })
            .collect::<Option<Vec<_>>>()?;
        Some(Self {
            epoch: epoch.to_owned(),
            revision: r["assetRevision"].as_u64()?,
            name: text(&r["name"], 160)?,
            pipeline: text(&r["pipeline"], 120)?,
            graphics_api: text(&r["graphicsApi"], 60)?,
            supported: r["supported"].as_bool()?,
            error: r["error"].as_bool()?,
            count,
            messages,
        })
    }

    pub(in crate::app::editor) fn current(&self, connected: bool, state: &Value) -> bool {
        connected
            && state["epoch"] == self.epoch
            && state["playing"] == false
            && state["assetRevision"].as_u64() == Some(self.revision)
    }

    #[cfg(debug_assertions)]
    pub(super) fn lab_clean_urp_metal(&self) -> bool {
        self.pipeline == "UniversalRenderPipelineAsset"
            && self.graphics_api == "Metal"
            && self.supported
            && !self.error
    }

    pub(in crate::app::editor) fn summary(&self) -> (&'static str, u32) {
        if self.error {
            ("Shader errors", 0xffa4a2)
        } else if !self.supported {
            ("Shader unsupported", 0xf4c669)
        } else if self.count > 0 {
            ("Shader warnings", 0xf4c669)
        } else {
            ("Shader details", 0xa8c7ff)
        }
    }

    pub(in crate::app::editor) fn panel(&self, heading: bool) -> Div {
        let (title, tint) = self.summary();
        let mut panel = col()
            .gap_1()
            .text_xs()
            .when(heading, |d| d.child(label(title).text_color(rgb(tint))));
        if self.count == 0 {
            let text = if self.error {
                "Unity did not report compiler details"
            } else {
                "No cached compiler messages"
            };
            panel = panel.child(label(text));
        }
        for row in &self.messages {
            panel = panel.child(
                col()
                    .gap_0()
                    .child(label(row.message.clone()).text_color(rgb(if row.error {
                        0xffa4a2
                    } else {
                        0xf4c669
                    })))
                    .child(label(row.location.clone())),
            );
        }
        if self.count > self.messages.len() {
            panel = panel.child(label(format!(
                "{} more messages in Unity",
                self.count - self.messages.len()
            )));
        }
        panel
            .child(label(self.name.clone()))
            .child(label(format!("{} · {}", self.pipeline, self.graphics_api)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shader_report_expires_on_asset_or_editor_changes() {
        let report = Status::read(&json!({
            "version":1,"assetRevision":7,"pipeline":"UniversalRenderPipelineAsset",
            "graphicsApi":"Metal","name":"Fixture/Material", "supported":false,"error":true,"count":1,
            "messages":[{"error":true,"file":"Fixture.shader","platform":"Metal","line":9,"message":"Unknown identifier"}]
        }), "first").unwrap();
        let mut editor = Editor {
            connected: true,
            state: json!({"epoch":"first","assetRevision":7,"playing":false}),
            ..Default::default()
        };
        assert!(report.current(editor.connected, &editor.state));
        assert_eq!(report.summary().0, "Shader errors");
        editor.state["assetRevision"] = json!(8);
        assert!(!report.current(editor.connected, &editor.state));
        editor.state["assetRevision"] = json!(7);
        editor.state["epoch"] = json!("second");
        assert!(!report.current(editor.connected, &editor.state));
        editor.state["epoch"] = json!("first");
        editor.connected = false;
        assert!(!report.current(editor.connected, &editor.state));
    }
}
