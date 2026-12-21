//! Playback of the imported story in an attached Unity Editor.
use super::*;
use serde::Deserialize;

#[derive(Clone, Debug, Deserialize)]
pub struct Line {
    pub text: String,
    pub tags: Vec<String>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Page {
    pub path: String,
    pub session: String,
    pub revision: u32,
    pub lines: Vec<Line>,
    pub choices: Vec<String>,
    pub can_continue: bool,
}

#[derive(Clone, Copy)]
pub enum Action {
    Start,
    Continue,
    Choose(usize),
}

impl Studio {
    pub async fn narrative_playback(
        &self,
        path: &str,
        previous: Option<&Page>,
        action: Action,
    ) -> Result<Page> {
        let (expected_session, expected_revision, args) = match action {
            Action::Start => (None, 1, json!({"action": "start", "path": path})),
            Action::Continue | Action::Choose(_) => {
                let previous = previous
                    .filter(|page| page.path == path)
                    .context("Start the selected story first.")?;
                let revision = previous
                    .revision
                    .checked_add(1)
                    .context("Restart the story.")?;
                let mut args = json!({
                    "path": path, "session": previous.session, "revision": previous.revision,
                });
                match action {
                    Action::Continue if previous.can_continue => args["action"] = json!("continue"),
                    Action::Choose(index) if index < previous.choices.len() => {
                        args["action"] = json!("choose");
                        args["index"] = json!(index);
                    }
                    _ => bail!("Choose a branch displayed in the current preview."),
                }
                (Some(previous.session.as_str()), revision, args)
            }
        };

        let (bridge, options) = self.narrative_bridge();
        let options = CallOptions {
            timeout: Duration::from_secs(12),
            allow_batch: false,
            ..options
        };
        let response = bridge
            .call_live("editor_ink_preview", args, &options)
            .await?;
        let page: Page = serde_json::from_value(response.into_result()?)
            .context("Unity returned an unreadable Ink preview.")?;
        if page.path != path
            || page.revision != expected_revision
            || page.session.is_empty()
            || expected_session.is_some_and(|value| value != page.session)
        {
            bail!("Unity returned a different Ink preview. Restart the selected story.");
        }
        Ok(page)
    }
}
