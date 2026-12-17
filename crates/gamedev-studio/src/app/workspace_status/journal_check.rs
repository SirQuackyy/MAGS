//! Read-only observations for the debug two-Studio receipt harness. No queue,
//! adapter, submission or retry entry point is exposed here.
use super::*;
use anyhow::{ensure, Result};

impl StudioApp {
    pub(in crate::app) fn inspect_journal_lab(
        &self,
        studio: &Arc<Studio>,
        first: usize,
        pending: usize,
    ) -> Result<Option<u64>> {
        ensure!(
            self.workspace_section_key() == "Cloud jobs"
                && self.output_root().as_ref() == Some(&studio.paths.root)
                && self
                    .backend
                    .studio()
                    .is_some_and(|v| Arc::ptr_eq(&v, studio)),
            "Inactive journal"
        );
        let state = &self.settings.workspace_status;
        if state.loading(&Arc::downgrade(studio)) {
            return Ok(None);
        }
        let page = state
            .page
            .as_ref()
            .filter(|p| p.owned(studio))
            .ok_or_else(|| anyhow::anyhow!("No owned receipt page"))?;
        let totals = Some((7 - pending, pending));
        ensure!(
            state.first == first
                && page.totals == totals
                && page.rows == cloud_submission::receipts(&studio.db)?,
            "Receipt range or contents changed"
        );
        {
            let map = self.settings.connections.lock().unwrap();
            let offline = Connection::default();
            let view = map.get(&studio.paths.root).unwrap_or(&offline);
            let local = state.summary(studio, view);
            ensure!(
                !view.queue_live(studio)
                    && !view.connected
                    && !view.watch_open
                    && view.jobs_at.is_none()
                    && local.read == Some(page.read)
                    && local.totals == totals
                    && local.label().0.contains("checked"),
                "Local acknowledgements and adapter report were conflated"
            );
        }
        let (service, rail) = self.workspace_service_labels();
        let expected = if pending > 0 {
            format!("{pending} unconfirmed")
        } else {
            "No live report".to_owned()
        };
        ensure!(
            rail == expected && service == "No live session",
            "Wrong local receipt or service state"
        );
        let targets = self.editor.lab_targets.borrow();
        let navigation = if first == 0 {
            "thread-journal-next"
        } else {
            "thread-journal-prev"
        };
        let row = if page.rows[first].id.is_some() {
            "thread-journal-ack"
        } else {
            "thread-journal-pending"
        };
        Ok(["thread-journal-reload", navigation, row]
            .iter()
            .all(|name| targets.contains_key(*name))
            .then_some(page.read.serial))
    }

    pub(in crate::app) fn refuse_stale_journal_lab(
        &mut self,
        foreign: &Arc<Studio>,
        cx: &mut Context<Self>,
    ) -> Result<()> {
        // Make every other fact match. A stale painted callback for an
        // identically sized page must still be refused by owner alone.
        let state = &self.settings.workspace_status;
        let page = state
            .page
            .as_ref()
            .ok_or_else(|| anyhow::anyhow!("Missing page"))?;
        ensure!(!page.owned(foreign) && state.first == 0 && state.request.is_none());
        let stale = ReceiptAction {
            owner: Arc::downgrade(foreign),
            read: Some(page.read),
            first: 0,
        };
        self.receipt_action(&stale, Some(PAGE), cx);
        self.receipt_action(&stale, None, cx);
        let state = &self.settings.workspace_status;
        ensure!(
            state.first == 0 && state.request.is_none(),
            "Stale page action accepted"
        );
        Ok(())
    }
}
