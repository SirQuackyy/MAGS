//! A desktop submission runs the installed role tool's ordinary Tier 2 gate.
use super::*;
use crate::{
    blueprint::AssetKind,
    db::ReviewItem,
    review::submission::SubmissionLink,
    timeline::{self, EventKind},
    tool_preview::{Reference, SpriteSelection},
};
use anyhow::ensure;
use std::process::Stdio;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SpriteTask {
    idea: String,
    thread: String,
    event: i64,
    checkout: PathBuf,
    branch: String,
    receipt: Reference,
    sources: Vec<Option<String>>,
    assets: Vec<(String, String)>,
}

impl SpriteTask {
    pub fn assets(&self) -> &[(String, String)] {
        &self.assets
    }

    pub fn source(&self, index: usize) -> Option<&str> {
        self.sources.get(index)?.as_deref()
    }
}

impl Studio {
    pub fn recorded_sprite_task(&self, idea: &str, thread: &str, event: i64) -> Result<SpriteTask> {
        ensure!(
            !self
                .shutting_down
                .load(std::sync::atomic::Ordering::Acquire),
            "Project is closing"
        );
        let bp = self
            .db
            .idea(idea)?
            .filter(|row| row.gate == GateState::Approved)
            .and_then(|row| row.blueprint)
            .context("The workflow requires an approved blueprint")?;
        let role = Role::UiDesign2d;
        let owner = self
            .timeline_threads(idea)?
            .into_iter()
            .find(|row| row.thread_id == thread && row.role == role && !row.retired)
            .context("The producing 2D task is unavailable")?;
        let (task, _, _) = self
            .db
            .tasks(idea)?
            .into_iter()
            .find(|(task, current, _)| {
                Some(task.id.as_str()) == owner.task.as_deref()
                    && task.role == role
                    && current.as_deref() == Some(thread)
            })
            .context("The producing task changed")?;
        ensure!(
            matches!(task.status, TaskStatus::Paused | TaskStatus::AwaitingReview),
            "Pause the producing task or wait for its review handoff"
        );
        let assignment = bp
            .tasks
            .iter()
            .find(|node| node.id == task.id && node.role == role)
            .context("The task is outside the approved plan")?;
        let assets: Vec<_> = bp
            .assets
            .iter()
            .filter(|asset| {
                asset.kind == AssetKind::Sprite && assignment.produces_assets.contains(&asset.id)
            })
            .map(|asset| (asset.id.clone(), asset.name.clone()))
            .collect();
        ensure!(!assets.is_empty(), "The task has no assigned sprite assets");
        let (checkout, branch) = self.task_checkout(idea, &task)?;
        let checkout = crate::guard::dunce_canonical(&checkout);
        ensure!(
            checkout.is_dir() && checkout == crate::guard::dunce_canonical(&owner.cwd),
            "The producing checkout is unavailable"
        );
        let receipt = timeline::events(&self.db, thread)?
            .into_iter()
            .find(|entry| {
                entry.id == event
                    && entry.kind == EventKind::ToolCall
                    && entry.status.as_deref() == Some("completed")
                    && entry.title == "⚙ gamedev-studio.sprite_tool"
            })
            .and_then(|entry| Reference::in_event(&entry.body))
            .context("The recorded sprite result is unavailable")?;
        let sources = SpriteSelection::sources(&receipt, &self.paths.root, &checkout, idea, role)?;
        Ok(SpriteTask {
            idea: idea.into(),
            thread: thread.into(),
            event,
            checkout,
            branch,
            receipt,
            sources,
            assets,
        })
    }

    pub async fn submit_recorded_sprite(
        &self,
        shown: &SpriteTask,
        index: usize,
        asset: &str,
        expected_preview: (&Path, &str),
    ) -> Result<ReviewItem> {
        self.check_sprite_task(shown)?;
        let source = shown
            .source(index)
            .context("The selected output has no verified staging source")?;
        ensure!(
            shown.assets.iter().any(|(id, _)| id == asset),
            "The chosen asset belongs to another task"
        );
        let role = Role::UiDesign2d;
        let selection = SpriteSelection {
            receipt: shown.receipt.clone(),
            index,
        };
        let verified =
            selection.verify(&self.paths.root, &shown.checkout, &shown.idea, role, source)?;
        ensure!(
            (verified.image.relative.as_path(), verified.image.sha256.as_str()) == expected_preview,
            "The selected preview changed"
        );
        let atlas = serde_json::to_value(&verified.atlas)?;
        let selection = serde_json::to_value(selection)?;
        let mut child = studio_proc::tokio_command(self.config().studio_mcp_exe())
            .arg("--project")
            .arg(&self.paths.root)
            .arg("--worktree")
            .arg(&shown.checkout)
            .args(["--role", role.dir(), "--idea", &shown.idea])
            .env_remove("STUDIO_PERSONA")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(true)
            .spawn()
            .context("Could not start the configured Studio tools")?;
        let mut input = child.stdin.take().context("Tool input unavailable")?;
        let mut output = BufReader::new(
            child
                .stdout
                .take()
                .context("Tool output unavailable")?
                .take(2 * 1024 * 1024),
        )
        .lines();
        let pending = tokio::time::timeout(Duration::from_secs(30), async {
            let schema = tool_rpc(&mut input, &mut output, 1, "tools/list", json!({})).await?;
            ensure!(
                schema["tools"]
                    .as_array()
                    .is_some_and(|tools| tools.iter().any(|tool| {
                        tool["name"] == "submit_for_review"
                            && tool
                                .pointer("/inputSchema/properties/spritePreview/properties/receipt")
                                .is_some()
                            && tool
                                .pointer("/inputSchema/properties/spritePreview/properties/index")
                                .is_some()
                    })),
                "Installed Studio tools do not support recorded sprite submission"
            );
            self.check_sprite_task(shown)?;
            let reply = tool_rpc(
                &mut input,
                &mut output,
                2,
                "tools/call",
                json!({
                    "name":"submit_for_review", "arguments":{
                        "kind":"sprite", "path":source, "assetId":asset, "spritePreview":selection
                    }
                }),
            )
            .await?;
            ensure!(
                reply["isError"] != true,
                "The role gate refused this sprite. Check the recorded source and task assignment."
            );
            let result = &reply["structuredContent"];
            ensure!(
                result["queued"] == true,
                "The sprite did not pass the automated review checks"
            );
            let link: SubmissionLink = serde_json::from_value(result["submissionReceipt"].clone())
                .context(
                    "Submission receipt unavailable. Retry the same selection to recover it.",
                )?;
            let item = link.resolve(&self.db, &shown.idea, role, &shown.checkout)?;
            ensure!(
                item.asset_id.as_deref() == Some(asset)
                    && item.path == source
                    && item.sha256 == verified.image.sha256
                    && item.auto_report["recordedSprite"] == selection
                    && item.auto_report["recordedSpriteAtlas"] == atlas,
                "Submission receipt does not match the selected sprite"
            );
            Ok(item)
        })
        .await;
        pending.context(
            "Review confirmation timed out. Retry the same selection to recover its receipt.",
        )?
    }

    fn check_sprite_task(&self, shown: &SpriteTask) -> Result<()> {
        ensure!(
            &self.recorded_sprite_task(&shown.idea, &shown.thread, shown.event)? == shown,
            "The task or asset assignment changed. Reopen the recorded result."
        );
        ensure!(
            worktree::git(&shown.checkout, &["symbolic-ref", "--short", "HEAD"])?.trim()
                == shown.branch,
            "The role checkout changed branches"
        );
        Ok(())
    }
}

async fn tool_rpc(
    input: &mut tokio::process::ChildStdin,
    output: &mut tokio::io::Lines<BufReader<tokio::io::Take<tokio::process::ChildStdout>>>,
    id: i64,
    method: &str,
    params: Value,
) -> Result<Value> {
    let request = json!({"jsonrpc":"2.0","id":id,"method":method,"params":params});
    input.write_all(format!("{request}\n").as_bytes()).await?;
    input.flush().await?;
    while let Some(line) = output.next_line().await? {
        if let Ok(message) = serde_json::from_str::<Value>(&line) {
            if message["id"] == id {
                ensure!(
                    message["error"].is_null(),
                    "The Studio tool rejected the request"
                );
                return message
                    .get("result")
                    .cloned()
                    .context("Missing Studio tool result");
            }
        }
    }
    bail!("Studio tools stopped before confirming the request")
}
