use super::{StudioApp, cloud_payload};
use crate::widgets::{button, theme::*};
use gpui::{Context, div, prelude::*, rgb};
use studio_core::events::Level;

impl StudioApp {
    fn reveal_cloud_file(&self, root: std::path::PathBuf, source: String, path: String, hash: String, cx: &mut Context<Self>) {
        cx.spawn(async move |this,cx|{
            let checked=cx.background_executor().spawn(async move { super::super::cloud_records::reviewed_file(&root,&source,&path,&hash) }).await;
            let _=this.update(cx,|this,cx| match checked {
                Ok(file)=>cx.reveal_path(&file),
                Err(_)=>this.backend.log(Level::Warn,"sync","Sync this workspace to load the reviewed file."),
            });
        }).detach();
    }
    pub(in crate::app) fn shared_workflows(&self, cx: &mut Context<Self>) -> Option<gpui::Div> {
        let root = self.backend.studio()?.paths.root.clone();
        let view = self.settings.connections.lock().ok()?.get(&root)?.clone();
        if view.head.is_empty() {
            return None;
        }
        let mut panel = self.nav.sections.panel("Shared cloud workflows");
        if view.flow_error {
            return Some(
                panel.child("Could not read the synced workflow records. Sync the project again."),
            );
        }
        let request_root = root.clone();
        if view.connected {
            panel = panel.child(self.settings.workflow_prompt.clone()).child(
                button("shared-new", "Plan feature in cloud", ACCENT).on_click(cx.listener(
                    move |this, _, _, cx| {
                        let text = this.settings.workflow_prompt.read(cx).text.trim();
                        if !text.is_empty() {
                            if let Some(body) =
                                cloud_payload("studio/codex", &format!("feature: {text}"))
                            {
                                this.project_session(&request_root, "submit", Some(body.into()));
                            }
                        }
                    },
                )),
            );
        }
        for (i, flow) in view.cloud_flows.into_iter().enumerate() {
            let mut card = div()
                .flex()
                .flex_col()
                .gap_1()
                .child(
                    div()
                        .text_sm()
                        .text_color(rgb(TEXT))
                        .child(flow.blueprint.title.clone()),
                )
                .child(
                    div()
                        .text_xs()
                        .text_color(rgb(ACCENT))
                        .child(flow.gate.replace('-', " ")),
                )
                .child(div().text_xs().child(flow.blueprint.summary.clone()));
            for task in &flow.blueprint.tasks {
                let execution_task = flow
                    .execution
                    .as_ref()
                    .and_then(|e| e.tasks.iter().find(|t| t.id == task.id));
                let state = execution_task.map(|t| t.state.as_str())
                    .unwrap_or("planned");
                let deps = if task.deps.is_empty() {
                    String::new()
                } else {
                    format!(" · after {}", task.deps.join(", "))
                };
                card = card
                    .child(div().text_xs().child(format!(
                        "{} · {} · {}{}",
                        task.title, task.role, state, deps
                    )))
                    .child(
                        div()
                            .text_xs()
                            .text_color(rgb(MUTED))
                            .child(task.detail.clone()),
                    );
                if let Some(task) = execution_task {
                    if let Some(attempts) = task.attempts {
                        card = card.child(div().text_xs().child(format!("Attempts: {attempts}")));
                    }
                    if let Some(summary) = task.summary.as_deref().filter(|s| !s.is_empty()) {
                        card = card.child(div().text_xs().child(summary.to_owned()));
                    }
                }
            }
            if let Some(exec) = &flow.execution {
                if !exec.proposals.is_empty() {
                    let note = match flow.gate.as_str() {
                        "applied" => "Follow-ups saved with the result",
                        "discarded" => "Follow-ups discarded with the result",
                        _ => "Applying this workflow also saves these follow-ups",
                    };
                    card = card.child(div().text_sm().child(note));
                }
                for proposal in &exec.proposals {
                    let label = if proposal.kind=="memory" {
                        format!("Role memory · {} · {}",proposal.role,proposal.heading.as_deref().unwrap_or_default())
                    } else {
                        format!("Backlog · {} · Priority {}",proposal.role,proposal.priority.unwrap_or(5))
                    };
                    card = card.child(div().text_xs().child(label)).child(div().text_xs().child(proposal.text.clone()));
                }
                for (n, review) in exec.reviews.iter().enumerate() {
                    card = card.child(div().text_sm().child(format!("{} · revision {}", review.asset_id, review.revision)));
                    if !review.notes.is_empty() {
                        card = card.child(div().text_xs().child(review.notes.clone()));
                    }
                    for (k,file) in std::iter::once(&review.asset).chain(&review.previews).enumerate() {
                        let (dir,source,path,hash)=(root.clone(),flow.source.clone(),file.path.clone(),file.hash.clone());
                        card=card.child(button(format!("review-file-{i}-{n}-{k}"),format!("Show {}",file.path.rsplit('/').next().unwrap_or("file")),ACCENT)
                            .on_click(cx.listener(move |this,_,_,cx|this.reveal_cloud_file(dir.clone(),source.clone(),path.clone(),hash.clone(),cx))));
                    }
                    if view.connected && flow.gate == "awaiting-asset-review" {
                        let mut decisions = div().flex().flex_wrap().gap_2();
                        for (j, (verb, label)) in [("accept", "Accept asset"), ("send-back", "Send asset back"), ("reject", "Reject asset")].into_iter().enumerate() {
                            let item = review.id;
                            let source = flow.source.clone();
                            let digest = flow.digest.clone();
                            let root = root.clone();
                            let ticket = (root.clone(), digest.clone(), format!("{verb}-{item}"));
                            let label = if self.settings.cloud_confirmation.as_ref() == Some(&ticket) {format!("Confirm · {label}")} else {label.to_owned()};
                            decisions = decisions.child(button(format!("asset-{i}-{n}-{j}"), label, ACCENT)
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    let feedback = this.settings.workflow_prompt.read(cx).text.trim().to_owned();
                                    if verb != "accept" && feedback.is_empty() {
                                        this.backend.log(Level::Warn, "sync", "Enter feedback for this asset first.");
                                        return;
                                    }
                                    if this.settings.cloud_confirmation.as_ref() != Some(&ticket) {
                                        this.settings.cloud_confirmation = Some(ticket.clone());
                                    } else {
                                        this.settings.cloud_confirmation = None;
                                        let note = if verb == "accept" {String::new()} else {format!(": {feedback}")};
                                        if let Some(body) = cloud_payload("studio/codex", &format!("review asset {source} {digest} {item} {verb}{note}")) {
                                            this.project_session(&root, "submit", Some(body.into()));
                                        }
                                    }
                                    cx.notify();
                                })));
                        }
                        card = card.child(decisions);
                    }
                }
                for (k,change) in exec.changes.iter().enumerate() {
                    if let Some(hash)=change.after.clone() {
                        let (dir,source)=(root.clone(),flow.source.clone());
                        let path=format!("_Staging/Workflows/{source}/{}",change.path);
                        card=card.child(button(format!("workflow-file-{i}-{k}"),change.path.clone(),ACCENT).on_click(cx.listener(move |this,_,_,cx|{
                            this.reveal_cloud_file(dir.clone(),source.clone(),path.clone(),hash.clone(),cx);
                        })));
                    } else {
                        card=card.child(div().text_xs().child(format!("{} · removed",change.path)));
                    }
                }
            }
            let choices: &[(&str, &str)] = match (view.connected, flow.gate.as_str()) {
                (true, "awaiting-approval") => &[
                    ("approve", "Accept blueprint"),
                    ("revise", "Request revision"),
                    ("reject", "Reject blueprint"),
                ],
                (true, "failed") if flow.execution.as_ref().is_some_and(|e|
                    e.tasks.iter().any(|t| t.state == "failed") &&
                    e.tasks.iter().all(|t| matches!(t.state.as_str(), "failed" | "done" | "cancelled"))
                ) => &[("retry", "Retry failed tasks")],
                (true, "ready-for-review") => {
                    &[("apply", "Apply changes"), ("discard", "Discard changes")]
                }
                _ => &[],
            };
            let mut actions = div().flex().flex_wrap().gap_2();
            for (j, &(verb, label)) in choices.iter().enumerate() {
                let root = root.clone();
                let source = flow.source.clone();
                let digest = flow.digest.clone();
                let blueprint = flow.blueprint_digest.clone();
                let ticket = (root.clone(), digest.clone(), verb.to_owned());
                let armed = self.settings.cloud_confirmation.as_ref() == Some(&ticket);
                let label = if armed {
                    format!("Confirm · {label}")
                } else {
                    label.to_string()
                };
                actions = actions.child(
                    button(("shared-decision", (i * 4 + j) as u64), label, ACCENT)
                        .on_click(cx.listener(move |this, _, _, cx| {
                        if this.settings.cloud_confirmation.as_ref() != Some(&ticket) {
                            this.settings.cloud_confirmation = Some(ticket.clone());
                            cx.notify();
                            return;
                        }
                        this.settings.cloud_confirmation = None;
                        let note = this.settings.workflow_prompt.read(cx).text.trim();
                        let command = match verb {
                            "apply" | "discard" | "retry" => format!("{verb} workflow {source} {digest}"),
                            "approve" => format!(
                                "approve feature {source} {blueprint}: Accept and queue workflow"
                            ),
                            _ if !note.is_empty() => {
                                format!("{verb} feature {source} {blueprint}: {note}")
                            }
                            _ => {
                                this.backend.log(
                                    Level::Warn,
                                    "sync",
                                    "Enter feedback for this blueprint first.",
                                );
                                cx.notify();
                                return;
                            }
                        };
                        if let Some(body) = cloud_payload("studio/codex", &command) {
                            this.project_session(&root, "submit", Some(body.into()));
                        }
                        cx.notify();
                    })),
                );
            }
            panel = panel.child(card.child(actions));
        }
        Some(panel)
    }
}
