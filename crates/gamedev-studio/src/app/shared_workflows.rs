use super::{StudioApp, cloud_payload};
use super::super::cloud_records;
use crate::widgets::{button, theme::*};
use gpui::{Context, SharedString, div, prelude::*, rgb};
use studio_core::events::Level;

impl StudioApp {
    fn reveal_cloud_file(&self, root: std::path::PathBuf, source: String, path: String, hash: String, cx: &mut Context<Self>) {
        cx.spawn(async move |this,cx|{
            let checked=cx.background_executor().spawn(async move { cloud_records::reviewed_file(&root,&source,&path,&hash) }).await;
            let _=this.update(cx,|this,cx| match checked {
                Ok(file)=>cx.reveal_path(&file),
                Err(_)=>this.backend.log(Level::Warn,"sync","Sync this workspace to load the reviewed file."),
            });
        }).detach();
    }
    fn reveal_current_file(&self,root:std::path::PathBuf,path:String,hash:String,cx:&mut Context<Self>){
        cx.spawn(async move |this,cx|{
            let checked=cx.background_executor().spawn(async move {cloud_records::current_file(&root,&path,&hash)}).await;
            let _=this.update(cx,|this,cx|match checked{
                Ok(file)=>cx.reveal_path(&file),
                Err(_)=>this.backend.log(Level::Warn,"sync","This file changed. Sync and review the latest copy."),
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
                .child(div().text_xs().child(flow.blueprint.summary.clone()))
                .child(self.film_controls(&flow.source,cx));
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
                let pair=(flow.source.clone(),task.id.clone());
                let selected=self.nav.task_detail.as_ref()==Some(&pair);
                card=card.child(button(SharedString::from(format!("cloud-task-{i}-{}",task.id)),
                    format!("{} {} · {} · {}{}",if selected {"⌄"}else{"›"},task.title,task.role,state,deps),if selected {ACCENT}else{MUTED})
                    .on_click(cx.listener(move |this,_,_,cx|{
                        this.nav.task_detail=if selected{None}else{Some(pair.clone())};
                        cx.notify();
                    })));
                if !selected {continue;}
                card=card.child(div().text_xs().text_color(rgb(MUTED)).child(task.detail.clone()));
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
                if let Some(decision)=&exec.resolution{
                    card=card.child(div().text_xs().child(format!("{} files published · {} kept in the project",decision.published,decision.preserved.len())));
                    for f in &decision.preserved {
                        card=card.child(div().text_xs().text_color(rgb(WARN)).child(format!("Kept current · {f}")));
                    }
                }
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
                if let Some(review)=&flow.review {
                    if !review.conflicts.is_empty() {
                        card=card.child(div().text_sm().text_color(rgb(WARN)).child(format!(
                            "{} conflicts · Choose a version for each group. Unity assets stay with their metadata. Run QA on the combined result.",
                            review.conflicts.len())));
                    }
                }
                let mut marked=std::collections::BTreeSet::new();
                for (k,change) in exec.changes.iter().enumerate() {
                    let group=cloud_records::group_key(&change.path);
                    if let Some(review)=&flow.review {
                        if let Some(locked)=review.conflicts.get(group) {
                            card=card.child(div().text_xs().text_color(rgb(WARN)).child(change.path.clone()));
                            if let Some(Some(hash))=review.current.get(k) {
                                let (dir,path,pin)=(root.clone(),change.path.clone(),hash.clone());
                                card=card.child(button(format!("workflow-current-{i}-{k}"),format!("Show current · {}",&hash[..10]),ACCENT)
                                    .on_click(cx.listener(move |this,_,_,cx|this.reveal_current_file(dir.clone(),path.clone(),pin.clone(),cx))));
                            } else {
                                card=card.child(div().text_xs().child("Absent from current project"));
                            }
                            if marked.insert(group.to_owned()){
                                if *locked {
                                    card=card.child(div().text_xs().child("The paired asset or metadata changed outside the proposal. Keep the current pair and request a new edit."));
                                }
                                let mut options=div().flex().flex_wrap().gap_2();
                                for (take,label) in [(false,"Keep project"),(true,"Use workflow")] {
                                    if take && *locked {continue}
                                    let key=review.choice_key(&flow.digest,group);
                                    let active=self.settings.cloud_choices.get(&key)==Some(&take);
                                    let label=if active {format!("Selected · {label}")}else{label.to_owned()};
                                    options=options.child(button(format!("workflow-pick-{i}-{k}-{take}"),label,if active{ACCENT}else{MUTED})
                                        .on_click(cx.listener(move |this,_,_,cx|{
                                            this.settings.cloud_choices.insert(key.clone(),take);
                                            this.settings.cloud_confirmation=None;
                                            cx.notify();
                                        })));
                                }
                                card=card.child(options);
                            }
                        }
                    }
                    if let Some(hash)=change.after.clone() {
                        let (dir,source)=(root.clone(),flow.source.clone());
                        let path=format!("_Staging/Workflows/{source}/{}",change.path);
                        let label=if flow.review.as_ref().is_some_and(|r|r.conflicts.contains_key(group)){
                            format!("Show workflow · {}",hash.chars().take(10).collect::<String>())
                        }else{change.path.clone()};
                        card=card.child(button(format!("workflow-file-{i}-{k}"),label,ACCENT).on_click(cx.listener(move |this,_,_,cx|{
                            this.reveal_cloud_file(dir.clone(),source.clone(),path.clone(),hash.clone(),cx);
                        })));
                    } else {
                        card=card.child(div().text_xs().child(format!("{} · removed",change.path)));
                    }
                }
            }
            if cloud_records::removable(&flow) {
                let digest=flow.digest.clone();
                let dir=root.clone();
                let review=crate::app::studio::Confirmation::SharedHistory(digest.clone());
                let confirming=self.nav.confirm_workflow.as_deref()==Some(&review);
                card=card.child(button(SharedString::from(format!("remove-cloud-{i}")),if confirming {"Confirm delete from shared history"}else{"Delete workflow"},ERR)
                    .on_click(self.workflow_click(cx,move |this,owner,cx|{
                        if owner.paths.root!=dir {return}
                        if confirming {
                            this.nav.confirm_workflow=None;
                            match cloud_records::remove_history(&dir,&digest) {
                                Ok(())=>if let Some(view)=this.settings.connections.lock().unwrap().get_mut(&dir){view.cloud_flows.retain(|f|f.digest!=digest);},
                                Err(e)=>this.backend.log(Level::Warn,"sync",format!("Could not remove workflow. {e}")),
                            }
                        } else {this.nav.confirm_workflow=Some(std::sync::Arc::new(review.clone()));}
                        cx.notify();
                    })));
                if confirming {card=card.child(div().text_xs().child("Project files and saved work are kept. A later retry will appear again."))
                    .child(button(SharedString::from(format!("keep-cloud-{i}")),"Keep workflow",MUTED).on_click(self.workflow_click(cx,|this,_,cx|{this.nav.confirm_workflow=None;cx.notify();})));}
            }
            let closeable = matches!(flow.gate.as_str(), "failed" | "merge-needs-review")
                && flow.standalone_asset.is_none()
                && flow.execution.as_ref().is_some_and(|e|e.reviews.is_empty() && e.closure.is_none());
            if closeable {
                let reason = if flow.gate == "failed" { "The workflow did not finish." } else { "The worker could not verify a complete merge." };
                card = card.child(div().text_xs().text_color(rgb(WARN)).child(format!(
                    "{reason} Closing preserves this report without applying changes. Return to backlog adds one priority 3 follow-up. Autopilot may start it automatically."
                )));
            } else if let Some(closure)=flow.execution.as_ref().and_then(|e|e.closure.as_ref()) {
                let outcome=closure.followup.as_ref().map(|id|format!("Closed without merging. Backlog follow-up {id}"))
                    .unwrap_or_else(||"Closed without merging. Report preserved.".to_owned());
                card=card.child(div().text_xs().text_color(rgb(ACCENT)).child(outcome));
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
                ) && closeable => &[("retry", "Retry failed tasks"), ("followup", "Return to backlog"), ("close", "Close without merging")],
                (true, _) if closeable => &[("followup", "Return to backlog"), ("close", "Close without merging")],
                (true, "ready-for-review") => {
                    &[("apply", "Apply changes"), ("discard", "Discard changes")]
                }
                _ => &[],
            };
            let suffix=flow.review.as_ref().and_then(|review|review.suffix(&flow.digest,flow.execution.as_ref().map(|e|e.changes.as_slice()).unwrap_or(&[]),&self.settings.cloud_choices));
            if flow.gate=="ready-for-review" && suffix.is_none() {
                let hint=if flow.review.is_none() {"Sync the project to verify all files before applying."}else{"Resolve every conflict to enable Apply changes."};
                card=card.child(div().text_xs().text_color(rgb(WARN)).child(hint));
            }
            let mut actions = div().flex().flex_wrap().gap_2();
            for (j, &(verb, label)) in choices.iter().enumerate() {
                let root = root.clone();
                let source = flow.source.clone();
                let digest = flow.digest.clone();
                let blueprint = flow.blueprint_digest.clone();
                if verb=="apply" && suffix.is_none(){continue}
                let selection=if verb=="apply"{suffix.clone().unwrap_or_default()}else{String::new()};
                let ticket = (root.clone(), digest.clone(), format!("{verb}{selection}"));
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
                            "followup" => format!("discard workflow {source} {digest} followup-v1"),
                            "close" => format!("discard workflow {source} {digest} close-v1"),
                            "apply" | "discard" | "retry" => format!("{verb} workflow {source} {digest}{selection}"),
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
