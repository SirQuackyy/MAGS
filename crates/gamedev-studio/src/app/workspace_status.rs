//! Service evidence is independent of branch freshness and device delivery.
//! A job ID acknowledges a submission. It does not establish its outcome.
use super::*;
use crate::app::workspace::sections::age;
use std::{
    path::PathBuf,
    sync::{Arc, Weak},
    time::Instant,
};
use studio_core::engine::Studio;

#[cfg(debug_assertions)]
#[path = "workspace_status/journal_check.rs"]
mod journal_check;

fn receipt_button(
    id: &'static str,
    text: &'static str,
    tone: u32,
    _cx: &Context<StudioApp>,
) -> gpui::Stateful<gpui::Div> {
    let control = button(id, text, tone);
    #[cfg(debug_assertions)]
    let control = StudioApp::journal_lab_button(id, control, _cx);
    control
}

#[derive(Default)]
pub(super) struct SessionUi {
    drafts: std::collections::HashMap<PathBuf, [String; 4]>,
    request: Option<(Weak<Studio>, Arc<()>)>,
    page: Option<ReceiptPage<Studio>>,
    first: usize,
}

const PAGE: usize = 6;

// Counts may be refreshed on a worker while the panel is reading rows.
// Use read admission order, never callback arrival order or wall time.
// Instant can repeat on hosts with a coarse timer.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) struct ReadStamp {
    serial: u64,
    started: Instant,
    journal: Option<[u8; 32]>,
}

impl ReadStamp {
    pub(super) fn begin() -> Self {
        use std::sync::atomic::{AtomicU64, Ordering};
        static NEXT: AtomicU64 = AtomicU64::new(0);
        Self {
            serial: NEXT.fetch_add(1, Ordering::Relaxed),
            journal: None,
            started: Instant::now(),
        }
    }
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(super) struct JournalSummary {
    read: Option<ReadStamp>,
    totals: Option<(usize, usize)>,
}

impl JournalSummary {
    pub(super) fn observe(&mut self, read: ReadStamp, totals: Option<(usize, usize)>) {
        if self.read.is_none_or(|old| old.serial < read.serial) {
            *self = Self {
                read: Some(read),
                totals,
            };
        }
    }

    pub(super) fn observe_resume(&mut self, mut read: ReadStamp, result: Option<((usize, usize), [u8; 32])>) {
        let totals = result.map(|(counts, digest)| {
            read.journal = Some(digest);
            counts
        });
        self.observe(read, totals);
    }

    fn latest<T>(mut self, owner: &Arc<T>, page: Option<&ReceiptPage<T>>) -> Self {
        if let Some(page) = page.filter(|p| p.owned(owner)) {
            // An automatic folder resume can finish just after someone opens
            // the journal. Preserve paging only for an identical full SQL
            // snapshot. Keep the newer watermark in Connection so a late
            // callback cannot supersede it. Claims and failed reads invalidate.
            if self.read.is_some_and(|r| r.serial > page.read.serial
                && r.journal.is_some() && r.journal == page.read.journal)
                && page.totals.is_some() && self.totals == page.totals
            {
                self.read = Some(page.read);
            } else {
                self.observe(page.read, page.totals);
            }
        }
        self
    }

    pub(super) fn has_observation(self) -> bool {
        self.read.is_some()
    }

    pub(super) fn label(self) -> (String, u32) {
        let Some(read) = self.read else {
            return ("Local journal   ·   Not checked".into(), MUTED);
        };
        let when = age(Some(read.started));
        match self.totals {
            Some((known,unknown)) => (format!("Local journal   ·   {known} with job IDs   ·   {unknown} awaiting confirmation   ·   checked {when}"), if unknown>0 {WARN}else{MUTED}),
            None => (format!("Local journal unavailable   ·   checked {when}   ·   Do not resubmit"),WARN),
        }
    }
}

struct ReceiptPage<T> {
    owner: Weak<T>,
    read: ReadStamp,
    totals: Option<(usize, usize)>,
    rows: Vec<cloud_submission::Receipt>,
}

impl<T> ReceiptPage<T> {
    fn new(
        owner: Weak<T>,
        read: ReadStamp,
        result: Option<Vec<cloud_submission::Receipt>>,
    ) -> Self {
        let totals = result.as_ref().map(|rows| {
            let known = rows.iter().filter(|r| r.id.is_some()).count();
            (known, rows.len() - known)
        });
        Self {
            owner,
            read,
            totals,
            rows: result.unwrap_or_default(),
        }
    }

    fn owned(&self, studio: &Arc<T>) -> bool {
        self.owner.ptr_eq(&Arc::downgrade(studio))
    }
}

impl SessionUi {
    pub(super) fn summary(&self, studio: &Arc<Studio>, view: &Connection) -> JournalSummary {
        let counts = if view.reports_for(studio) {
            view.submitted
        } else {
            JournalSummary::default()
        };
        counts.latest(studio, self.page.as_ref())
    }

    fn loading(&self, owner: &Weak<Studio>) -> bool {
        self.request
            .as_ref()
            .is_some_and(|(pending, _)| pending.ptr_eq(owner))
    }
}

#[derive(Clone)]
struct ReceiptAction {
    owner: Weak<Studio>,
    read: Option<ReadStamp>,
    first: usize,
}
// Responses belong to the Studio instance and connection that requested
// them. In particular Test connection can target an unrelated workspace.
// No adapter protocol fields or secrets are part of these local tickets.
#[derive(Default, Clone)]
pub(super) struct Reports {
    session: Arc<()>,
    latest: [Option<Arc<()>>; 3],
}

pub(super) struct Ticket {
    session: Arc<()>,
    latest: Option<(usize, Arc<()>)>,
}

impl Reports {
    pub(super) fn issue(&mut self, action: &str) -> Ticket {
        let kind = match action {
            "phone-test" => Some(0),
            "verify" => Some(1),
            "sync" => Some(2),
            _ => None,
        };
        let latest = kind.map(|i| {
            let token = Arc::new(());
            self.latest[i] = Some(token.clone());
            (i, token)
        });
        Ticket {
            session: self.session.clone(),
            latest,
        }
    }

    pub(super) fn current(&self, ticket: &Ticket) -> bool {
        Arc::ptr_eq(&ticket.session, &self.session)
            && ticket.latest.as_ref().is_none_or(|(i, ticket)| {
                self.latest[*i]
                    .as_ref()
                    .is_some_and(|active| Arc::ptr_eq(active, ticket))
            })
    }
}

// The paired watch owns the live route. A manual sync may report the
// folder's checkpoint if there is no watch. A Test connection result,
// even from a valid account, is never a new paired-project binding.
pub(super) fn scoped_line(action: &str, watch_open: bool, line: &str) -> bool {
    let watch = matches!(action, "watch" | "pair-local" | "pair-cloud");
    let sync = watch || (action == "sync" && !watch_open);
    match line.split(' ').next().unwrap_or_default() {
        "MAGS_HEAD"
        | "MAGS_ROUTE"
        | "MAGS_JOBS"
        | "MAGS_SYNC_LIMIT"
        | "MAGS_ACTIVITY_LIMIT"
        | "MAGS_ACTIVITY_CURRENT"
        | "MAGS_ACTIVITY_DELAYED"
        | "MAGS_LINKED_PAUSED"
        | "MAGS_LINKED_CURRENT" => sync,
        "MAGS_CONNECTED" | "MAGS_TOOLS" => watch,
        "MAGS_PHONE" | "MAGS_PHONE_OK" => action == "phone-test",
        "MAGS_CONFLICT" | "MAGS_SYNCED" | "MAGS_RETRY" | "MAGS_SYNC_RESTRICTED" => {
            watch || action == "sync"
        }
        _ => true,
    }
}

impl Connection {
    pub(super) fn bind_reports(&mut self, studio: &Arc<Studio>) {
        let next = Arc::downgrade(studio);
        if self
            .report_owner
            .as_ref()
            .is_some_and(|owner| !owner.ptr_eq(&next))
        {
            self.reset_reports();
            self.pending_pair = None;
            self.message.clear();
            self.submitted = JournalSummary::default();
            self.connected = false;
            self.queue.suspend();
            self.retry_at = None;
            self.resume_checked = false;
            self.conflicting = false;
            if self.watch_open {
                self.message =
                    "Previous session still open. Disconnect it before reconnecting this folder."
                        .into();
            }
        }
        self.report_owner = Some(next);
    }

    pub(super) fn reports_for(&self, studio: &Arc<Studio>) -> bool {
        self.report_owner
            .as_ref()
            .is_some_and(|owner| owner.ptr_eq(&Arc::downgrade(studio)))
    }

    pub(super) fn note_sync(&mut self, action: &str, line: &str) {
        match line {
            "MAGS_CONFLICT" => self.conflicting = true,
            // A concurrent one-shot response can predate a conflict already
            // observed by the live watch. Only the active source can clear it.
            "MAGS_SYNCED" if action != "sync" || !self.watch_open => self.conflicting = false,
            _ => {}
        }
    }
}

impl Connection {
    pub(super) fn status(&self, live: bool) -> (&'static str, u32) {
        if self.conflicting || self.message.starts_with("Conflicting") {
            ("Conflict · review copies", WARN)
        } else if self.checkpoint.rejected.is_some() {
            ("Checkpoint out of order", WARN)
        } else if self.disconnected {
            ("Disconnected", MUTED)
        } else if self.retry_at.is_some() {
            ("Reconnecting", WARN)
        } else if !live {
            if self.watch_open {
                ("Connecting", MUTED)
            } else if self.message.starts_with("Enter a pairing name") {
                ("Unpaired", MUTED)
            } else {
                ("No live session", MUTED)
            }
        } else if self.sync_limited {
            ("Sync rate limited", WARN)
        } else if self.linked_paused {
            ("Worktree paused", WARN)
        } else {
            ("Session connected", OK)
        }
    }

    fn job_status(&self, live: bool, local: JournalSummary) -> String {
        if local.read.is_some() && local.totals.is_none() {
            return "Journal unavailable".into();
        }
        if let Some((_, n)) = local.totals.filter(|(_, n)| *n > 0) {
            return format!("{n} unconfirmed");
        }
        if !live {
            return "No live report".into();
        }
        if self.activity_limited {
            return "Activity rate limited".into();
        }
        if self.activity_delayed {
            return "Activity delayed".into();
        }
        match self.jobs_at {
            Some(_) if !self.jobs.is_empty() => self.jobs.replace(" cloud", ""),
            _ => "Awaiting report".into(),
        }
    }

    // A new watch or binding must not display the earlier workspace's
    // checkpoint, action catalog, device proof, or cloud review choices.
    pub(super) fn reset_reports(&mut self) {
        self.reports = Reports::default();
        self.manual.reset();
        self.pending_pair = None;
        self.job_session = Some(Arc::new(()));
        self.head.clear();
        self.jobs.clear();
        self.route.clear();
        self.phone.clear();
        self.tools.clear();
        self.cloud_flows.clear();
        self.receipt.clear();
        self.repeat_job = None;
        self.flow_error = false;
        self.activity_delayed = false;
        self.activity_limited = false;
        self.sync_limited = false;
        self.linked_paused = false;
        self.checkpoint = Default::default();
        self.checkpoint_at = None;
        self.jobs_at = None;
        self.phone_at = None;
        self.route_at = None;
    }
}

impl StudioApp {
    pub(in crate::app) fn reset_service_draft(&mut self, cx: &mut Context<Self>) {
        let old = self.workspace_ui.previous_root();
        let current = self.backend.studio().map(|s| s.paths.root.clone());
        let f = &mut self.settings;
        let fields = [
            &f.workspace,
            &f.cloud_action,
            &f.cloud_request,
            &f.workflow_prompt,
        ];
        let mut values = current
            .as_ref()
            .and_then(|r| f.workspace_status.drafts.remove(r))
            .unwrap_or_else(|| {
                [
                    String::new(),
                    "studio/codex".into(),
                    String::new(),
                    String::new(),
                ]
            });
        for (field, value) in fields.into_iter().zip(values.iter_mut()) {
            field.update(cx, |input, cx| {
                std::mem::swap(&mut input.text, value);
                cx.notify();
            });
        }
        if let Some(root) = old {
            f.workspace_status.drafts.insert(root.clone(), values);
            if let Ok(mut map) = f.connections.lock() {
                if let Some(view) = map.get_mut(&root) {
                    view.pending_pair = None;
                    view.repeat_job = None;
                    view.manual.leave_project();
                    if view.manual.pending() && view.message.starts_with("Checking connection") {
                        view.message =
                            "Project changed. Check the checkpoint before another sync.".into();
                    }
                }
            }
        }
        f.cloud_choices.clear();
        f.cloud_confirmation = None;
        f.job_review = None;
        f.job_notice = None;
        f.workspace_status.page = None;
        f.workspace_status.request = None;
        f.workspace_status.first = 0;
    }

    pub(in crate::app) fn workspace_service_labels(&self) -> (String, String) {
        let unknown = || ("No live session".to_owned(), "No live report".to_owned());
        let Some(studio) = self.backend.studio() else {
            return unknown();
        };
        if self.output_root().as_ref() != Some(&studio.paths.root) {
            return unknown();
        }
        let Ok(map) = self.settings.connections.lock() else {
            return unknown();
        };
        let offline = Connection::default();
        let view = map
            .get(&studio.paths.root)
            .filter(|v| v.reports_for(&studio))
            .unwrap_or(&offline);
        let live = view.queue_live(&studio);
        let local = self.settings.workspace_status.summary(&studio, view);
        (view.status(live).0.to_owned(), view.job_status(live, local))
    }

    pub(in crate::app) fn refresh_receipt_history(&mut self, cx: &mut Context<Self>) {
        let Some(studio) = self.backend.studio() else {
            return;
        };
        if self.output_root().as_ref() != Some(&studio.paths.root) {
            return;
        }
        let state = &mut self.settings.workspace_status;

        let owner = Arc::downgrade(&studio);
        if state.loading(&owner) {
            return;
        }
        let ticket = Arc::new(());
        state.request = Some((owner.clone(), ticket.clone()));
        let read = ReadStamp::begin();
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { cloud_submission::checked_receipts(&studio.db) })
                .await;
            let _ = this.update(cx, move |app, cx| {
                let current = app.backend.studio().is_some_and(|s| {
                    owner.ptr_eq(&Arc::downgrade(&s))
                        && app.output_root().as_ref() == Some(&s.paths.root)
                });
                let state = &mut app.settings.workspace_status;
                if !state
                    .request
                    .as_ref()
                    .is_some_and(|(_, v)| Arc::ptr_eq(v, &ticket))
                {
                    return;
                }
                state.request = None;
                if current {
                    state.first = 0;
                    let mut read = read;
                    let rows = result.ok().map(|(rows, digest)| {
                        read.journal = Some(digest);
                        rows
                    });
                    state.page = Some(ReceiptPage::new(owner, read, rows));
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn receipt_action(
        &mut self,
        action: &ReceiptAction,
        next: Option<usize>,
        cx: &mut Context<Self>,
    ) {
        use crate::app::workspace::sections::Section;
        let Some(studio) = self.backend.studio() else {
            return;
        };
        let state = &self.settings.workspace_status;
        if !self.editor_visible()
            || self.tab != crate::app::Tab::Workspace
            || self.workspace_ui.section != Section::Jobs
            || self.output_root().as_ref() != Some(&studio.paths.root)
            || !action.owner.ptr_eq(&Arc::downgrade(&studio))
            || state.loading(&action.owner)
            || state.first != action.first
        {
            return;
        }
        {
            let Ok(map) = self.settings.connections.lock() else {
                return;
            };
            let offline = Connection::default();
            let view = map.get(&studio.paths.root).unwrap_or(&offline);
            if state.summary(&studio, view).read != action.read {
                return;
            }
        }
        if let Some(offset) = next {
            self.settings.workspace_status.first = offset;
            cx.notify();
        } else {
            self.refresh_receipt_history(cx);
        }
    }

    pub(super) fn receipt_history(
        &self,
        studio: &Arc<Studio>,
        local: JournalSummary,
        cx: &mut Context<Self>,
    ) -> gpui::Div {
        let state = &self.settings.workspace_status;
        let owner = Arc::downgrade(studio);
        let loading = state.loading(&owner);
        let action = ReceiptAction {
            owner,
            first: state.first,
            read: local.read,
        };
        let reload = action.clone();
        let mut panel=div().flex().flex_col().gap_1().p_2().rounded_md().bg(rgb(0x181e28)).text_xs()
            .child(div().flex().items_center().gap_2()
                .child(div().flex_1().text_color(rgb(TEXT)).child("Local submission receipts"))
                .child(receipt_button("receipt-reload",if loading{"Reading…"}else{"Refresh receipts"},ACCENT,cx)
                    .on_click(cx.listener(move |app,_,_,cx|app.receipt_action(&reload,None,cx)))))
            .child(div().text_color(rgb(MUTED)).child("Stored on this desktop. A job ID confirms submission only. Check its outcome in the original job feed. Unconfirmed requests stay blocked."));
        let Some(page) = state.page.as_ref().filter(|page| page.owned(studio)) else {
            return panel.child(if loading {
                "Reading this project’s local journal…"
            } else {
                "Refresh receipts to read this project’s local journal."
            });
        };
        if Some(page.read) != local.read {
            return panel
                .child("Local requests may have changed. Refresh receipts to see current rows.");
        }
        if page.totals.is_none() {
            return panel.child("Could not read the local journal. Do not resubmit.");
        }
        let rows = &page.rows;
        let at = &page.read.started;
        let prev = action.clone();
        if rows.is_empty() {
            return panel.child(format!("No local submissions · checked {}", age(Some(*at))));
        }
        let first = state.first.min((rows.len() - 1) / PAGE * PAGE);
        let end = (first + PAGE).min(rows.len());
        panel = panel.child(
            div()
                .flex()
                .items_center()
                .gap_2()
                .when(first > 0, |d| {
                    d.child(
                        receipt_button("receipt-prev", "Previous", MUTED, cx).on_click(
                            cx.listener(move |a, _, _, cx| {
                                a.receipt_action(&prev, Some(first.saturating_sub(PAGE)), cx);
                            }),
                        ),
                    )
                })
                .child(format!(
                    "{}–{end} of {} · checked {}",
                    first + 1,
                    rows.len(),
                    age(Some(*at))
                ))
                .when(end < rows.len(), |d| {
                    d.child(receipt_button("receipt-next", "Next", MUTED, cx).on_click(
                        cx.listener(move |a, _, _, cx| {
                            a.receipt_action(&action, Some(end), cx);
                        }),
                    ))
                }),
        );
        for entry in &rows[first..end] {
            let row = div()
                .flex()
                .flex_wrap()
                .gap_2()
                .child(
                    div()
                        .text_color(rgb(MUTED))
                        .child(format!("Request {}", entry.prefix)),
                )
                .child(
                    div()
                        .text_color(rgb(if entry.id.is_some() { TEXT } else { WARN }))
                        .child(
                            entry
                                .id
                                .clone()
                                .unwrap_or_else(|| "No acknowledgement · do not resubmit".into()),
                        ),
                );
            #[cfg(debug_assertions)]
            let row = if std::ptr::eq(entry, &rows[first]) {
                Self::journal_lab_row(row, entry.id.is_some(), cx)
            } else {
                row
            };
            panel = panel.child(row);
        }
        panel
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn journal_page(owner: &Arc<()>, acknowledged: bool) -> ReceiptPage<()> {
        ReceiptPage::new(
            Arc::downgrade(owner),
            ReadStamp::begin(),
            Some(vec![cloud_submission::Receipt {
                prefix: "0123456789ab".into(),
                id: acknowledged.then(|| "fixture-job".into()),
            }]),
        )
    }

    #[test]
    fn equal_journal_resume_keeps_the_exact_painted_page_and_rejects_old_counts() {
        let owner = Arc::new(());
        let mut page = journal_page(&owner, false);
        page.read.journal = Some([7; 32]);
        let mut counts = JournalSummary::default();
        let late = ReadStamp::begin();
        let newest = ReadStamp::begin();
        counts.observe_resume(newest, Some(((0, 1), [7; 32])));
        assert_eq!(counts.latest(&owner, Some(&page)).read, Some(page.read));
        counts.observe(late, Some((1, 0)));
        assert_eq!(counts.read.unwrap().serial, newest.serial);
        assert_eq!(counts.latest(&owner, Some(&page)).read, Some(page.read));
        assert_ne!(counts.latest(&Arc::new(()), Some(&page)).read, Some(page.read));
        counts.observe_resume(ReadStamp::begin(), Some(((0, 1), [8; 32])));
        assert_ne!(counts.latest(&owner, Some(&page)).read, Some(page.read));
        counts.observe_resume(ReadStamp::begin(), None);
        assert_eq!(counts.latest(&owner, Some(&page)).totals, None);
        counts.observe(ReadStamp::begin(), page.totals);
        assert_ne!(counts.latest(&owner, Some(&page)).read, Some(page.read));
    }

    #[test]
    fn local_journal_refreshed_acknowledgement_replaces_the_rail_warning_not_adapter_state() {
        let owner = Arc::new(());
        let mut c = Connection::default();
        c.jobs = "2 active cloud jobs".into();
        c.jobs_at = Some(Instant::now());
        c.submitted.observe(ReadStamp::begin(), Some((0, 1)));
        let current = journal_page(&owner, true);
        let local = c.submitted.latest(&owner, Some(&current));
        assert_eq!(local.totals, Some((1, 0)));
        assert_eq!(local.read, Some(current.read));
        assert!(local.label().0.contains("1 with job IDs"));
        assert!(local.label().0.contains("checked"));
        assert_eq!(c.job_status(false, local), "No live report");
        assert_eq!(c.job_status(true, local), "2 active jobs");
        assert_eq!(c.jobs, "2 active cloud jobs");
    }

    #[test]
    fn local_only_journal_does_not_carry_into_a_new_instance_or_invent_an_empty_history() {
        let owner = Arc::new(());
        let reopened = Arc::new(());
        let mut page = journal_page(&owner, false);
        let c = Connection::default();
        let pending = c.submitted.latest(&owner, Some(&page));
        assert_eq!(c.job_status(false, pending), "1 unconfirmed");
        assert_eq!(pending.label().1, WARN);
        assert_eq!(
            c.submitted.latest(&reopened, Some(&page)),
            JournalSummary::default()
        );
        page = ReceiptPage::new(Arc::downgrade(&owner), ReadStamp::begin(), Some(vec![]));
        assert_eq!(c.submitted.latest(&owner, Some(&page)).totals, Some((0, 0)));
        assert!(c
            .submitted
            .latest(&reopened, Some(&page))
            .label()
            .0
            .contains("Not checked"));
    }

    #[test]
    fn local_journal_earlier_page_or_count_cannot_overwrite_a_new_claim_even_on_a_clock_tie() {
        let owner = Arc::new(());
        let old = journal_page(&owner, true);
        let mut count = JournalSummary::default();
        let latest = ReadStamp {
            started: old.read.started,
            ..ReadStamp::begin()
        };
        count.observe(latest, Some((0, 1)));
        count.observe(old.read, Some((1, 0)));
        let local = count.latest(&owner, Some(&old));
        assert_ne!(local.read, Some(old.read));
        assert_eq!(local.totals, Some((0, 1)));
        assert_eq!(
            Connection::default().job_status(false, local),
            "1 unconfirmed"
        );
    }

    #[test]
    fn local_journal_reads_fail_closed_and_can_recover_without_a_cloud_report() {
        let owner = Arc::new(());
        let mut count = JournalSummary::default();
        count.observe(ReadStamp::begin(), Some((1, 0)));
        let failed = ReceiptPage::new(Arc::downgrade(&owner), ReadStamp::begin(), None);
        let local = count.latest(&owner, Some(&failed));
        assert_eq!(local.totals, None);
        assert_eq!(local.label().1, WARN);
        assert!(local.label().0.contains("Do not resubmit"));
        assert_eq!(
            Connection::default().job_status(false, local),
            "Journal unavailable"
        );
        let current = journal_page(&owner, false);
        count.observe(ReadStamp::begin(), None);
        assert_eq!(count.latest(&owner, Some(&current)).totals, None);
        let recovered = journal_page(&owner, true);
        assert_eq!(count.latest(&owner, Some(&recovered)).totals, Some((1, 0)));
    }

    #[test]
    fn connectivity_never_proves_device_or_job_delivery() {
        let mut c = Connection::default();
        assert_eq!(c.status(false).0, "No live session");
        c.jobs = "1 active cloud jobs · 0 cloud reviews".into();
        c.jobs_at = Some(Instant::now());
        assert_eq!(c.job_status(false, c.submitted), "No live report");
        assert!(c.job_status(true, c.submitted).starts_with("1 active"));
        c.activity_delayed = true;
        assert_eq!(c.job_status(true, c.submitted), "Activity delayed");
        assert_eq!(c.status(true).0, "Session connected");
        c.sync_limited = true;
        assert_eq!(c.status(true).0, "Sync rate limited");
        c.submitted.observe(ReadStamp::begin(), Some((3, 2)));
        assert_eq!(c.job_status(false, c.submitted), "2 unconfirmed");
        c.message = "Conflicting edits".into();
        assert_eq!(c.status(true).0, "Conflict · review copies");
    }
    #[test]
    fn rebinding_drops_old_facts_without_clearing_submission_protection() {
        let mut c = Connection {
            route: "previous".into(),
            head: "Checkpoint 81".into(),
            jobs: "1 active".into(),
            phone: "phone code".into(),
            repeat_job: Some("previous".into()),
            checkpoint_at: Some(Instant::now()),
            submitted: JournalSummary {
                read: Some(ReadStamp::begin()),
                totals: Some((3, 1)),
            },
            tools: vec!["previous".into()],
            ..Default::default()
        };
        c.reset_reports();
        assert!(c.route.is_empty() && c.head.is_empty() && c.jobs.is_empty() && c.phone.is_empty());
        assert!(c.checkpoint_at.is_none() && c.tools.is_empty() && c.repeat_job.is_none());
        assert_eq!(c.submitted.totals, Some((3, 1)));
    }
    #[test]
    fn a_new_check_supersedes_only_the_same_kind_and_new_binding_retires_all_checks() {
        let mut c = Connection::default();
        let watch = c.reports.issue("watch");
        let phone = c.reports.issue("phone-test");
        let verify = c.reports.issue("verify");
        let sync = c.reports.issue("sync");
        assert!(
            c.reports.current(&phone) && c.reports.current(&verify) && c.reports.current(&sync)
        );
        let later = c.reports.issue("phone-test");
        assert!(!c.reports.current(&phone));
        assert!(
            c.reports.current(&later) && c.reports.current(&verify) && c.reports.current(&watch)
        );
        c.reset_reports();
        for old in [watch, phone, verify, sync, later] {
            assert!(!c.reports.current(&old));
        }
    }

    #[test]
    fn a_test_for_another_workspace_cannot_overwrite_the_live_checkpoint() {
        for line in [
            "MAGS_HEAD 3",
            "MAGS_ROUTE local External",
            "MAGS_JOBS 2 1",
            "MAGS_CONNECTED",
            "MAGS_TOOLS lead/tool",
        ] {
            for one_shot in ["verify", "phone-test", "submit", "export", "sync"] {
                assert!(!scoped_line(one_shot, true, line));
            }
            for watch in ["watch", "pair-cloud", "pair-local"] {
                assert!(scoped_line(watch, true, line));
            }
        }
        assert!(scoped_line("sync", false, "MAGS_HEAD 4"));
        assert!(!scoped_line("verify", false, "MAGS_HEAD 4"));
        assert!(scoped_line("verify", true, "MAGS_VERIFIED"));
        assert!(scoped_line("phone-test", true, "MAGS_PHONE_OK"));
        assert!(!scoped_line("watch", true, "MAGS_PHONE_OK"));
    }

    #[test]
    fn job_and_device_reports_cannot_dismiss_a_sync_conflict() {
        let mut c = Connection::default();
        c.note_sync("watch", "MAGS_CONFLICT");
        for line in [
            "MAGS_PHONE_OK",
            "MAGS_HEAD 3",
            "MAGS_JOBS 0 0",
            "MAGS_CONNECTED",
            "MAGS_ACTIVITY_CURRENT",
        ] {
            c.message = "Project checked".into();
            c.note_sync("watch", line);
            assert_eq!(c.status(true).0, "Conflict · review copies");
        }
        c.watch_open = true;
        c.note_sync("sync", "MAGS_SYNCED");
        assert_eq!(c.status(true).0, "Conflict · review copies");
        c.note_sync("watch", "MAGS_SYNCED");
        assert_eq!(c.status(true).0, "Session connected");
    }
}
