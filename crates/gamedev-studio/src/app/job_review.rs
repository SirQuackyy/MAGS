//! One-shot manual submission review. No prompts, argument names or values
//! enter this UI state. The existing journal still owns duplicate detection.
use super::*;
use crate::app::{Tab, cloud_records::valid_job, workspace::sections::Section};
use sha2::{Digest, Sha256};
use std::sync::{Arc, Weak};
use studio_core::engine::Studio;

#[derive(PartialEq, Eq)]
struct Draft {
    action: String,
    scope: String,
    digest: Vec<u8>,
}

fn draft(action: &str, request: &str, composing: bool) -> Option<Draft> {
    if composing {
        return None;
    }
    let (a, q) = (action.trim(), request.trim());
    cloud_payload(a, q)?;
    let scope = if a == "studio/codex" {
        format!("Codex prompt · {} characters", q.chars().count())
    } else {
        let parsed: serde_json::Value = serde_json::from_str(q).ok()?;
        format!(
            "JSON object · {} top-level fields · {} bytes",
            parsed.as_object()?.len(),
            q.len()
        )
    };
    let mut hash = Sha256::new();
    hash.update(action.len().to_le_bytes());
    hash.update(action.as_bytes());
    hash.update(request.as_bytes());
    Some(Draft {
        action: a.to_owned(),
        scope,
        digest: hash.finalize().to_vec(),
    })
}

struct Facts {
    route: String,
    head: String,
    epoch: Option<Arc<()>>,
    pause: Option<Arc<cloud_preferences::Field>>,
    flags: [bool; 8],
}

fn same<T>(a: &Option<Arc<T>>, b: &Option<Arc<T>>) -> bool {
    match (a, b) {
        (Some(a), Some(b)) => Arc::ptr_eq(a, b),
        (None, None) => true,
        _ => false,
    }
}

impl Facts {
    fn from_view(v: &Connection, live: bool) -> Self {
        Self {
            route: v.route.clone(),
            head: v.head.clone(),
            epoch: v.job_session.clone(),
            pause: live
                .then(|| v.queue.field(cloud_preferences::Key::Pause).cloned())
                .flatten(),
            flags: [
                v.connected,
                v.watch_open,
                v.disconnected,
                live,
                v.route_at.is_some(),
                v.checkpoint_at.is_some(),
                v.queue.waiting(),
                v.queue.warning,
            ],
        }
    }
    fn matches(&self, other: &Self) -> bool {
        self.route == other.route
            && self.head == other.head
            && self.flags == other.flags
            && same(&self.epoch, &other.epoch)
            && same(&self.pause, &other.pause)
    }
    fn route(&self) -> &str {
        if self.flags[4]
            && self.route.split_once(" · ").is_some_and(|(mode, name)| {
                matches!(mode, "Cloud project" | "Local first") && valid_workspace(name)
            })
        {
            &self.route
        } else {
            "Unknown"
        }
    }
    fn checkpoint(&self) -> &str {
        if self.flags[5]
            && self
                .head
                .strip_prefix("Checkpoint ")
                .is_some_and(|s| s.parse::<u64>().is_ok())
        {
            &self.head
        } else {
            "Unknown"
        }
    }
    fn queue(&self) -> (&'static str, u32) {
        if self.flags[6] || self.flags[7] {
            return ("Queue change unconfirmed", WARN);
        }
        match self.pause.as_ref().map(|v| v.value) {
            Some(1) => ("New jobs paused", WARN),
            Some(0) => ("New jobs enabled", OK),
            _ => ("Queue state unknown", WARN),
        }
    }
}

pub(super) struct Review<T = Studio> {
    owner: Weak<T>,
    tab: Tab,
    draft: Draft,
    facts: Facts,
    previous: Option<String>,
    pub(super) repeat: Option<String>,
}

impl<T> Review<T> {
    pub(super) fn owns(&self, active: &Arc<T>) -> bool {
        self.owner.ptr_eq(&Arc::downgrade(active))
    }
    fn valid(
        &self,
        active: &Arc<T>,
        tab: Tab,
        current: &Draft,
        facts: &Facts,
        old: Option<&str>,
    ) -> bool {
        self.owns(active)
            && self.tab == tab
            && self.draft == *current
            && self.facts.matches(facts)
            && self.previous.as_deref() == old
            && self
                .repeat
                .as_deref()
                .is_none_or(|id| Some(id) == old && valid_job(id))
    }
}

impl Review {
    pub(super) fn matches_connection(
        &self,
        owner: &Arc<Studio>,
        v: &Connection,
        before_claim: bool,
    ) -> bool {
        self.owns(owner)
            && v.checkpoint.rejected.is_none()
            && self
                .facts
                .matches(&Facts::from_view(v, v.queue_live(owner)))
            && (!before_claim || self.previous == v.repeat_job)
    }
}

fn review_route(tab: Tab, section: Section) -> bool {
    matches!(tab, Tab::Settings | Tab::Setup) || (tab == Tab::Workspace && section == Section::Jobs)
}

impl StudioApp {
    fn manual_job_surface(&self, owner: &Arc<Studio>) -> bool {
        self.editor_visible()
            && review_route(self.tab, self.workspace_ui.section)
            && self.output_root().as_ref() == Some(&owner.paths.root)
            && retry_session(owner, self.backend.studio()).is_some()
    }

    pub(super) fn retire_job_review(&mut self) {
        if self.settings.job_review.as_ref().is_some_and(|r| {
            self.tab != r.tab
                || !r
                    .owner
                    .upgrade()
                    .is_some_and(|s| self.manual_job_surface(&s))
        }) {
            self.settings.job_review = None;
            self.settings.job_notice = None;
        }
    }

    fn manual_draft(&self, cx: &gpui::App) -> Option<Draft> {
        let a = self.settings.cloud_action.read(cx);
        let q = self.settings.cloud_request.read(cx);
        draft(
            &a.text,
            &q.text,
            a.composition_pending() || q.composition_pending(),
        )
    }

    fn begin_manual_review(
        &mut self,
        owner: &Arc<Studio>,
        tab: Tab,
        repeat: Option<String>,
        cx: &mut Context<Self>,
    ) {
        if self.tab != tab || !self.manual_job_surface(owner) || self.settings.job_review.is_some()
        {
            return;
        }
        cx.notify();
        let Some(draft) = self.manual_draft(cx) else {
            self.settings.job_notice =
                Some("Finish typing a Codex prompt or enter role/tool and a JSON object.");
            return;
        };
        let Some(view) = self
            .settings
            .connections
            .lock()
            .ok()
            .map(|m| m.get(&owner.paths.root).cloned().unwrap_or_default())
        else {
            return;
        };
        if view.checkpoint.rejected.is_some() {
            self.settings.job_notice = Some("Check the out-of-order checkpoint before reviewing this request.");
            return;
        }
        if repeat
            .as_ref()
            .is_some_and(|id| !valid_job(id) || Some(id) != view.repeat_job.as_ref())
        {
            self.settings.job_notice = Some("The earlier receipt changed. Check the task again.");
            return;
        }
        self.settings.job_notice = None;
        self.settings.job_review = Some(Arc::new(Review {
            owner: Arc::downgrade(owner),
            tab,
            draft,
            facts: Facts::from_view(&view, view.queue_live(owner)),
            previous: view.repeat_job,
            repeat,
        }));
    }

    fn finish_manual_review(&mut self, r: &Arc<Review>, confirm: bool, cx: &mut Context<Self>) {
        if !self
            .settings
            .job_review
            .as_ref()
            .is_some_and(|current| Arc::ptr_eq(current, r))
        {
            return;
        }
        self.settings.job_review = None;
        cx.notify();
        if !confirm {
            return;
        }
        let Some(owner) = r.owner.upgrade().filter(|s| self.manual_job_surface(s)) else {
            return;
        };
        let current = self.manual_draft(cx);
        let allowed = current.is_some_and(|d| {
            self.settings.connections.lock().is_ok_and(|m| {
                let view = m.get(&owner.paths.root).cloned().unwrap_or_default();
                r.valid(
                    &owner,
                    self.tab,
                    &d,
                    &Facts::from_view(&view, view.queue_live(&owner)),
                    view.repeat_job.as_deref(),
                )
            })
        });
        if !allowed {
            self.settings.job_notice = Some(
                "The draft or cloud session changed. Review the latest details before submitting.",
            );
            return;
        }
        let Some(body) = cloud_payload(
            self.settings.cloud_action.read(cx).text.trim(),
            self.settings.cloud_request.read(cx).text.trim(),
        ) else {
            return;
        };
        self.start_bound_session(
            &owner.paths.root,
            "submit",
            Some(body.into()),
            false,
            r.repeat.as_deref(),
            Some(r.clone()),
        );
        self.refresh_receipt_history(cx);
    }

    pub(super) fn manual_job_controls(
        &self,
        owner: &Arc<Studio>,
        view: &Connection,
        cx: &mut Context<Self>,
    ) -> gpui::Div {
        let mut panel = div()
            .flex()
            .flex_col()
            .gap_2()
            .text_xs()
            .text_color(rgb(TEXT));
        let Some(review) = &self.settings.job_review else {
            if view.checkpoint.rejected.is_some() {
                return panel.text_color(rgb(WARN)).child("Reconnect to check the checkpoint before reviewing a new request.");
            }
            let tab = self.tab;
            let open = |id: &'static str,
                        title: &'static str,
                        repeat: Option<String>,
                        cx: &mut Context<Self>| {
                let owner = owner.clone();
                button(id, title, if repeat.is_some() { WARN } else { ACCENT }).on_click(
                    cx.listener(move |app, _, _, cx| {
                        app.begin_manual_review(&owner, tab, repeat.clone(), cx);
                    }),
                )
            };
            if let Some(msg) = self.settings.job_notice {
                panel = panel.child(div().text_color(rgb(WARN)).child(msg));
            }
            panel = panel.child(open("cloud-submit", "Review cloud task…", None, cx));
            if !view.receipt.is_empty() {
                panel = panel.child(div().text_color(rgb(ACCENT)).child(view.receipt.clone()));
            }
            if let Some(id) = view.repeat_job.as_ref().filter(|id| valid_job(id)) {
                panel = panel.child(open(
                    "cloud-separate-job",
                    "Review as a separate job…",
                    Some(id.clone()),
                    cx,
                ));
            }
            return panel;
        };
        let cancel = review.clone();
        let back = button("cloud-job-cancel", "Back to draft", MUTED).on_click(cx.listener(
            move |app, _, _, cx| {
                app.finish_manual_review(&cancel, false, cx);
            },
        ));
        if !self.manual_job_surface(owner)
            || !self.manual_draft(cx).is_some_and(|d| {
                review.valid(
                    owner,
                    self.tab,
                    &d,
                    &Facts::from_view(view, view.queue_live(owner)),
                    view.repeat_job.as_deref(),
                )
            })
        {
            return panel
                .child(
                    div()
                        .text_color(rgb(WARN))
                        .child("The draft, connection or checkpoint changed. Review again."),
                )
                .child(back);
        }
        let facts = &review.facts;
        let (queue, tone) = facts.queue();
        let confirm = review.clone();
        let repeat = review.repeat.is_some();
        panel=panel.p_3().rounded_md().bg(rgb(0x181e28)).border_1().border_color(rgb(ACCENT))
            .child(div().text_sm().child(if repeat {"Review a separate cloud job"} else {"Review cloud task"}))
            .child(div().text_color(rgb(ACCENT)).child(review.draft.action.clone()))
            .child(review.draft.scope.clone())
            .child(format!("Last service checkpoint  ·  {}",facts.checkpoint()))
            .child(format!("Project route  ·  {}",facts.route()))
            .child(format!("Execution  ·  Cloud  ·  {}",view.status(view.queue_live(owner)).0))
            .child(div().text_color(rgb(tone)).child(queue))
            .child(div().text_color(rgb(WARN)).child("Budget unknown · This job may consume credits and change files."))
            .child(div().text_color(rgb(MUTED)).child("The service uses its latest synced files. Local unsynced edits are excluded. Keep this window open until a job ID arrives."));
        if let Some(id) = &review.repeat {
            panel = panel.child(
                div()
                    .text_color(rgb(WARN))
                    .child(format!("New submission for an existing task · {id}")),
            );
        }
        panel.child(
            div().flex().flex_wrap().gap_2().child(back).child(
                button(
                    "cloud-job-confirm",
                    if repeat {
                        "Submit separate job"
                    } else {
                        "Submit cloud task"
                    },
                    if repeat { WARN } else { ACCENT },
                )
                .on_click(
                    cx.listener(move |app, _, _, cx| app.finish_manual_review(&confirm, true, cx)),
                ),
            ),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Instant;

    const ID: &str = "cloud-12aabbcc-1122-4433-9abc-deadbeef1234";

    fn connection() -> Connection {
        let mut v = Connection {
            connected: true,
            watch_open: true,
            route: "Local first · ArtistLab".into(),
            head: "Checkpoint 17".into(),
            checkpoint_at: Some(Instant::now()),
            route_at: Some(Instant::now()),
            job_session: Some(Arc::new(())),
            repeat_job: Some(ID.into()),
            ..Default::default()
        };
        v.queue.receive(
            r#"{"scope":"test","revision":3,"fields":{"pauseQueue":{"value":1,"version":3}}}"#,
        );
        v
    }

    fn reviewed(owner: &Arc<()>, v: &Connection) -> Review<()> {
        Review {
            owner: Arc::downgrade(owner),
            tab: Tab::Workspace,
            draft: draft("studio/codex", "private prompt", false).unwrap(),
            facts: Facts::from_view(v, true),
            previous: v.repeat_job.clone(),
            repeat: v.repeat_job.clone(),
        }
    }

    #[test]
    fn job_review_never_projects_arguments_or_prompts_and_checks_ime() {
        let tool = draft(
            "artist/generate",
            "{\"secret\":\"value\",\"private\":123}",
            false,
        )
        .unwrap();
        assert_eq!(tool.action, "artist/generate");
        assert!(tool.scope.starts_with("JSON object · 2 top-level fields"));
        assert!(
            !tool.scope.contains("secret")
                && !tool.scope.contains("value")
                && !tool.scope.contains("private")
        );
        let prompt = draft("studio/codex", "private prompt", false).unwrap();
        assert_eq!(prompt.scope, "Codex prompt · 14 characters");
        for (a, b, ime) in [
            ("studio/codex", "text", true),
            ("studio/codex", " ", false),
            ("bad", "{}", false),
            ("artist/tool", "[1]", false),
            ("artist/task\nleak", "{}", false),
        ] {
            assert!(draft(a, b, ime).is_none());
        }
        let mut view = connection();
        view.head = "secret".into();
        view.route = "Local first · path/secret".into();
        let facts = Facts::from_view(&view, true);
        assert_eq!(facts.route(), "Unknown");
        assert_eq!(facts.checkpoint(), "Unknown");
    }

    #[test]
    fn job_review_is_reachable_on_every_surface_that_paints_the_form() {
        for section in [
            Section::Repository,
            Section::Sync,
            Section::Projects,
            Section::Jobs,
        ] {
            assert!(review_route(Tab::Setup, section));
            assert!(review_route(Tab::Settings, section));
            assert_eq!(
                review_route(Tab::Workspace, section),
                section == Section::Jobs
            );
            assert!(!review_route(Tab::Home, section));
        }
    }

    #[test]
    fn job_review_requires_the_same_owner_surface_raw_draft_and_receipt() {
        let active = Arc::new(());
        let v = connection();
        let r = reviewed(&active, &v);
        let facts = Facts::from_view(&v, true);
        assert!(r.valid(&active, Tab::Workspace, &r.draft, &facts, Some(ID)));
        assert!(!r.valid(&Arc::new(()), Tab::Workspace, &r.draft, &facts, Some(ID)));
        assert!(!r.valid(&active, Tab::Settings, &r.draft, &facts, Some(ID)));
        assert!(!r.valid(&active, Tab::Workspace, &r.draft, &facts, None));
        assert!(!r.valid(&active, Tab::Workspace, &r.draft, &facts, Some("other")));
        for changed in ["private prompt ", "private promPt", "other response"] {
            let next = draft("studio/codex", changed, false).unwrap();
            assert!(!r.valid(&active, Tab::Workspace, &next, &facts, Some(ID)));
        }
        let other = draft("studio/other", "{}", false).unwrap();
        assert!(!r.valid(&active, Tab::Workspace, &other, &facts, Some(ID)));
    }

    #[test]
    fn job_review_rejects_changed_checkpoint_route_queue_or_reconnected_same_workspace() {
        let v = connection();
        let initial = Facts::from_view(&v, true);
        assert_eq!(initial.queue(), ("New jobs paused", WARN));
        assert_eq!(initial.route(), "Local first · ArtistLab");
        assert_eq!(initial.checkpoint(), "Checkpoint 17");
        assert!(!initial.matches(&Facts::from_view(&v, false)));
        for i in 0..7 {
            let mut changed = v.clone();
            match i {
                0=>changed.head="Checkpoint 18".into(),
                1=>changed.route="Cloud project · ArtistLab".into(),
                2=>changed.disconnected=true,
                3=>changed.job_session=Some(Arc::new(())),
                4=>changed.queue.suspend(),
                5=>changed.queue.receive(r#"{"scope":"test","revision":4,"fields":{"pauseQueue":{"value":1,"version":4}}}"#),
                _=>changed.connected=false,
            }
            assert!(
                !initial.matches(&Facts::from_view(&changed, true)),
                "case {i}"
            );
        }
        let mut refreshed = v.clone();
        refreshed.checkpoint_at = Some(Instant::now());
        refreshed.jobs = "unrelated report".into();
        assert!(initial.matches(&Facts::from_view(&refreshed, true)));
        let offline = Connection::default();
        let unknown = Facts::from_view(&offline, false);
        assert_eq!(unknown.queue(), ("Queue state unknown", WARN));
        assert!(unknown.matches(&Facts::from_view(&offline, false)));
    }
}
