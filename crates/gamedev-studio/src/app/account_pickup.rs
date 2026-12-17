//! One foreground pickup, kept separate from the background workflow host.
//! Only the exact displayed offer can reach the helper's accept path.
use super::{account, StudioApp};
use crate::widgets::{button, theme::*};
use crate::worker::pickup::{Session, State};
use gpui::{div, prelude::*, rgb, Context};
use uuid::Uuid;

pub(super) struct Pickup {
    ticket: Uuid,
    epoch: u64,
    owner: String,
    project: String,
    session: Session,
    last: State,
    committed: bool,
}

impl Pickup {
    fn visible(&self, account: &account::Overview) -> bool {
        self.epoch == account::epoch()
            && account.signed_in
            && account.owner == self.owner
            && account.selected.as_ref() == Some(&self.project)
            && account
                .projects
                .iter()
                .any(|p| p.id == self.project && p.status == "READY")
    }
}

// Preserve every character in the reviewed input. Mask invisible direction
// overrides so a prompt cannot visually reorder the confirmation controls.
pub(super) fn preview(text: &str) -> String {
    let mut result = String::with_capacity(text.len());
    for ch in text.chars() {
        if (ch.is_control() && ch != '\n')
            || matches!(ch,'\u{061c}'|'\u{200b}'..='\u{200f}'|'\u{202a}'..='\u{202e}'|'\u{2066}'..='\u{2069}'|'\u{feff}')
        {
            result.extend(ch.escape_unicode());
        } else {
            result.push(ch);
        }
    }
    result
}

fn explanation(state: &State) -> &'static str {
    match state{
        State::SigningIn=>"Sign in to the same MAGS account in your browser. This one-time session is separate from workflow sync.",
        State::CodexLogin=>"Finish Codex sign-in in your browser. Your normal desktop login stays separate.",
        State::Waiting=>"Choose this computer’s Local Codex entry in Account jobs or Companion. Other requests can proceed while an earlier result is unconfirmed.",
        State::Offer{retry_after_generation:Some(_),..}=>"Review this retry carefully. A previous attempt may already have changed files or used paid services.",
        State::Offer{..}=>"Review the complete request below. Accepting runs Codex in a read-only scratch folder and sends the text result to the project. Your Codex usage limits apply.",
        State::Running=>"Running your approved request. Keep MAGS open until the result syncs.",
        State::Completed=>"Result synced. Check the project’s job history on either device.",
        State::Retained=>"Another attempt took over. This result was saved for comparison only. Open Account jobs → All jobs → Compare results. The accepted result is unchanged.",
        State::Declined=>"Request declined. You can select another desktop in Companion.",
        State::Expired=>"The pickup window closed. Start another session when you’re ready.",
        State::Failed=>"Couldn’t complete pickup. Check this computer’s Codex CLI, browser login and project access. Refresh the job before trying again.",
        State::Unconfirmed=>"A previous run has no confirmed result. Check Account jobs and the saved result on the original desktop. Open pickup here again to check for a match and continue with other requests.",
    }
}

impl StudioApp {
    pub(super) fn pickup_tick(&mut self, cx: &mut Context<Self>) {
        let s = &mut self.settings;
        let Some(pickup) = s.pickup.as_mut() else {
            return;
        };
        if !pickup.visible(&s.account) {
            // Dropping the foreground handle only cancels listening. An
            // already approved execution owns its own completion handshake.
            s.pickup = None;
            cx.notify();
            return;
        }
        let next = pickup.session.state();
        if next == pickup.last {
            return;
        }
        let message = match &next {
            State::Offer { .. } => Some("Review the request under MAGS account before it can run."),
            State::Completed | State::Retained | State::Unconfirmed | State::Failed => {
                Some(explanation(&next))
            }
            _ => None,
        };
        let refresh = matches!(
            &next,
            State::Completed
                | State::Retained
                | State::Unconfirmed
                | State::Declined
                | State::Expired
        ) || (!pickup.committed && matches!(next, State::Waiting));
        pickup.last = next;
        if let Some(text) = message {
            self.model
                .toasts
                .push_back(("Local Codex pickup".into(), text.into()));
        }
        if refresh {
            let attention = !s.account.jobs.all;
            self.job_request(
                account::recovery::Request::List {
                    attention,
                    cursor: None,
                },
                cx,
            );
        }
        cx.notify();
    }

    pub(super) fn pickup_targets(
        &self,
        index: usize,
        row: &account::recovery::Record,
        mut card: gpui::Div,
        cx: &mut Context<Self>,
    ) -> gpui::Div {
        use account::recovery::Request;
        let account = &self.settings.account;
        let jobs = &account.jobs;
        let epoch = account::epoch();
        if let Some(choice) = jobs.offer.as_ref().filter(|choice| &choice.row == row) {
            let choice = choice.clone();
            let risky = row.uncertain_pickup();
            let label = if risky {
                "Send another attempt"
            } else {
                "Send offer"
            };
            card = card.child(
                div()
                    .text_sm()
                    .text_color(rgb(if risky { WARN } else { TEXT }))
                    .child(choice.warning()),
            );
            return card.child(
                div()
                    .flex()
                    .gap_2()
                    .flex_wrap()
                    .child(
                        button(
                            ("confirm-pickup", index as u64),
                            label,
                            if risky { WARN } else { ACCENT },
                        )
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if account::epoch() == epoch {
                                this.job_request(Request::Offer(choice.clone()), cx);
                            }
                        })),
                    )
                    .child(
                        button(("cancel-pickup", index as u64), "Cancel", MUTED).on_click(
                            cx.listener(|this, _, _, cx| {
                                if this.settings.account.jobs.pending.is_none() {
                                    this.settings.account.jobs.offer = None;
                                    cx.notify();
                                }
                            }),
                        ),
                    ),
            );
        }
        if jobs.targets.is_empty() {
            return card.child(div().text_xs().text_color(rgb(MUTED)).child(
                "No desktop is waiting. Choose “Wait for a request” on the computer you want, then refresh."
            ));
        }
        let mut actions = div().flex().flex_wrap().gap_2();
        for (number, target) in jobs.targets.iter().enumerate() {
            let target = target.clone();
            let record = row.clone();
            let label = format!("Offer to {}", target.label);
            actions = actions.child(
                button(
                    ("choose-pickup", ((index as u64) << 32) | number as u64),
                    label,
                    ACCENT,
                )
                .on_click(cx.listener(move |this, _, _, cx| {
                    if account::epoch() != epoch || this.settings.account_busy {
                        return;
                    }
                    this.settings.account.jobs.comparison = None;
                    this.settings.account.jobs.select_offer(&record, &target);
                    cx.notify();
                })),
            );
        }
        card.child(actions)
    }

    pub(super) fn pickup_panel(&self, cx: &mut Context<Self>) -> gpui::Div {
        let s = &self.settings;
        let mut panel = div()
            .flex()
            .flex_col()
            .gap_2()
            .p_2()
            .rounded_md()
            .bg(rgb(PANEL2))
            .child(div().text_sm().child("Local Codex pickup"));
        let Some(project) = s.account.selected.clone() else {
            return panel;
        };
        let owner = s.account.owner.clone();
        let epoch = account::epoch();
        let active = s.pickup.as_ref().filter(|p| p.visible(&s.account));
        let mut can_start = active.is_none();
        if let Some(p) = active {
            let ticket = p.ticket;
            let state = p.session.state();
            let pending = p.committed && matches!(state, State::Waiting);
            let note = if pending {
                "Confirming your choice…"
            } else {
                explanation(&state)
            };
            panel = panel.child(div().text_sm().child(note));
            if let State::Offer {
                job_id,
                generation,
                retry_after_generation,
                model,
                input,
            } = &state
            {
                let prompt = preview(input);
                panel = panel
                    .child(div().text_xs().text_color(rgb(MUTED)).child(format!(
                        "Model {} · Job {} · Attempt {}",
                        preview(model),
                        job_id,
                        generation
                    )))
                    .child(
                        div()
                            .id("pickup-input")
                            .overflow_y_scroll()
                            .max_h(gpui::px(280.))
                            .p_2()
                            .bg(rgb(BG))
                            .text_sm()
                            .child(prompt),
                    );
                let accept_label = if let Some(previous) = retry_after_generation {
                    panel = panel.child(div().text_sm().text_color(rgb(WARN)).child(format!(
                        "Attempt {previous} may have run. Check the original desktop first. Running this request again uses Codex and may duplicate work."
                    )));
                    "Run again and sync"
                } else {
                    "Run and sync result"
                };
                let mut actions = div().flex().gap_2().flex_wrap();
                // Consent is the specific button on this offer. There is no
                // checkbox or account preference to carry to a different job.
                let compare_label = if retry_after_generation.is_some() {
                    "Run again and allow late comparison"
                } else {
                    "Run and allow late comparison"
                };
                panel = panel.child(div().text_xs().text_color(rgb(MUTED)).child(
                    "Optional for this request only. If another attempt takes over, allow MAGS to save this result in the project for private comparison. It can’t replace the accepted result."
                ));
                for (accept, compare, label) in [
                    (true, false, accept_label),
                    (true, true, compare_label),
                    (false, false, "Decline"),
                ] {
                    let job_id = job_id.clone();
                    let generation = *generation;
                    actions = actions.child(
                        button(label, label, if accept { ACCENT } else { MUTED }).on_click(
                            cx.listener(move |this, _, _, cx| {
                                let s = &mut this.settings;
                                if s.account_busy {
                                    return;
                                }
                                if let Some(p) = s.pickup.as_mut().filter(|p| {
                                    p.ticket == ticket && p.visible(&s.account) && !p.committed
                                }) {
                                    let sent = if compare {
                                        p.session.accept_with_comparison(&job_id, generation)
                                    } else {
                                        p.session.decide(&job_id, generation, accept)
                                    };
                                    if sent {
                                        p.committed = true;
                                    }
                                }
                                cx.notify();
                            }),
                        ),
                    );
                }
                if !s.account_busy && !p.committed {
                    panel = panel.child(actions);
                }
            }
            can_start =
                p.session.finished() && !matches!(state, State::Offer { .. } | State::Running);
            if !p.committed
                && matches!(state, State::SigningIn | State::CodexLogin | State::Waiting)
            {
                panel = panel.child(button("stop-local-pickup", "Stop waiting", MUTED).on_click(
                    cx.listener(move |this, _, _, cx| {
                        let p = &mut this.settings.pickup;
                        if p.as_ref().is_some_and(|p| {
                            p.ticket == ticket
                                && !p.committed
                                && matches!(
                                    p.session.state(),
                                    State::SigningIn | State::CodexLogin | State::Waiting
                                )
                        }) {
                            *p = None;
                        }
                        cx.notify();
                    }),
                ));
            }
        }
        if can_start && !s.account_busy {
            panel=panel.child(div().text_xs().text_color(rgb(MUTED)).child("Check saved results for this project and wait for one request. Nothing runs until you accept it."))
                .child(button("start-local-pickup","Wait for a request",ACCENT).on_click(cx.listener(move|this,_,_,cx|{
                    let s=&mut this.settings;
                    if s.account_busy || !s.account.signed_in || s.account.owner!=owner || s.account.selected.as_ref()!=Some(&project)
                        || account::epoch()!=epoch || !s.account.projects.iter().any(|p|p.id==project && p.status=="READY")
                        || s.pickup.as_ref().is_some_and(|p|!p.session.finished()){return}
                    let session=Session::start(owner.clone(),project.clone());
                    s.pickup=Some(Pickup{ticket:Uuid::new_v4(),owner:owner.clone(),project:project.clone(),epoch,session,last:State::SigningIn,committed:false});
                    cx.notify();
                })));
        }
        panel
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn review_keeps_full_input_and_exposes_direction_controls() {
        let tail = "x".repeat(15990);
        let input = format!("a\u{202e}\r\n{tail}");
        assert_eq!(preview(&input), format!("a\\u{{202e}}\\u{{d}}\n{tail}"));
        assert!(explanation(&State::Unconfirmed).contains("saved result"));
        let retry = State::Offer {
            job_id: Uuid::new_v4().to_string(),
            generation: 3,
            retry_after_generation: Some(1),
            model: "default".into(),
            input: "secret prompt".into(),
        };
        assert!(explanation(&retry).contains("paid services"));
        assert!(!explanation(&retry).contains("secret"));
    }
}
