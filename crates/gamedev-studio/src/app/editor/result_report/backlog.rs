//! Read-only summaries of the list response and add receipt.
use gpui::{div, prelude::*, rgb, Div};
use serde::Deserialize;
use serde_json::Value;
use std::collections::HashSet;
use studio_core::db::BacklogStatus;

use crate::widgets::theme::{ACCENT, MUTED};

const PREVIEW_ROWS: usize = 4;

#[derive(Deserialize)]
#[serde(rename_all = "lowercase")]
pub(super) enum Kind {
    Feature,
    Quick,
    Bug,
}

#[derive(Deserialize)]
pub(super) struct SavedItem {
    id: i64,
    status: BacklogStatus,
    priority: i64,
}

pub(super) enum SavedBacklog {
    List(Vec<SavedItem>),
    Queued { id: i64, kind: Kind },
}

impl SavedBacklog {
    pub(super) fn read(result: &Value) -> Option<Self> {
        if let Some(items) = result.get("items") {
            if items.as_array()?.len() > 100
                || ["queued", "backlogId", "kind"]
                    .iter()
                    .any(|key| result.get(key).is_some())
            {
                return None;
            }
            let items = Vec::<SavedItem>::deserialize(items).ok()?;
            let mut ids = HashSet::with_capacity(items.len());
            return items
                .iter()
                .all(|row| row.id > 0 && ids.insert(row.id))
                .then_some(Self::List(items));
        }

        let id = result.get("backlogId")?.as_i64()?;
        let kind = Kind::deserialize(result.get("kind")?).ok()?;
        (result.get("queued")?.as_bool()? && id > 0).then_some(Self::Queued { id, kind })
    }

    pub(super) fn view(&self) -> Div {
        let title = match self {
            Self::List(_) => "Backlog · Saved list",
            Self::Queued { .. } => "Backlog · Queue receipt",
        };
        let card = div()
            .flex()
            .flex_col()
            .flex_none()
            .gap_2()
            .p_2()
            .rounded_md()
            .bg(rgb(0x191e28))
            .child(div().text_color(rgb(ACCENT)).child(title));

        match self {
            Self::List(items) if items.is_empty() => {
                card.child("No items returned for this query.")
            }
            Self::List(items) => {
                let count = items.len();
                card.child(format!(
                    "{count} recorded {} · Returned order",
                    if count == 1 { "item" } else { "items" }
                ))
                .children(items.iter().take(PREVIEW_ROWS).map(|item| {
                    let status = match item.status {
                        BacklogStatus::Queued => "Queued",
                        BacklogStatus::Running => "Running",
                        BacklogStatus::Done => "Done",
                        BacklogStatus::Failed => "Failed",
                        BacklogStatus::Skipped => "Skipped",
                    };
                    div().text_color(rgb(MUTED)).child(format!(
                        "#{} · {status} · Priority {}",
                        item.id, item.priority
                    ))
                }))
                .when(count > PREVIEW_ROWS, |card| {
                    card.child(
                        div()
                            .text_color(rgb(MUTED))
                            .child("Browse all returned rows in Items below."),
                    )
                })
            }
            Self::Queued { id, kind } => {
                let kind = match kind {
                    Kind::Feature => "Feature",
                    Kind::Quick => "Quick Edit",
                    Kind::Bug => "Bug",
                };
                card.child(format!("#{id} · {kind} · Queued when recorded"))
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn list_preserves_returned_order_and_rejects_duplicate_or_invalid_rows() {
        let first = json!({"id": 7, "status": "running", "priority": 9, "item": "Private title"});
        let mut second = json!({"id": 2, "status": "failed", "priority": 1});
        let report = json!({"items": [first, second]});
        let Some(SavedBacklog::List(items)) = SavedBacklog::read(&report) else {
            panic!("expected saved list")
        };
        assert_eq!(items.iter().map(|item| item.id).collect::<Vec<_>>(), [7, 2]);
        assert_eq!(items[0].status, BacklogStatus::Running);
        assert!(SavedBacklog::read(&json!({"items": [first, first]})).is_none());
        second["status"] = "approved".into();
        assert!(SavedBacklog::read(&json!({"items": [first, second]})).is_none());
        assert!(
            matches!(SavedBacklog::read(&json!({"items": []})), Some(SavedBacklog::List(items)) if items.is_empty())
        );
    }

    #[test]
    fn queue_receipt_requires_positive_id_supported_kind_and_success() {
        let mut receipt =
            json!({"queued": true, "backlogId": 7, "kind": "quick", "message": "Private text"});
        assert!(matches!(
            SavedBacklog::read(&receipt),
            Some(SavedBacklog::Queued {
                id: 7,
                kind: Kind::Quick
            })
        ));
        receipt["items"] = json!([]);
        assert!(SavedBacklog::read(&receipt).is_none());
        for (field, invalid) in [
            ("queued", json!(false)),
            ("kind", json!("merge")),
            ("backlogId", json!(0)),
        ] {
            let mut bad = json!({"queued": true, "backlogId": 7, "kind": "quick"});
            bad[field] = invalid;
            assert!(SavedBacklog::read(&bad).is_none());
        }
    }
}
