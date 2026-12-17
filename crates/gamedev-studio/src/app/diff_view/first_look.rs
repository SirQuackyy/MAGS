//! A preliminary diff is useful during compiler evidence checks but can
//! never authorize a decision. Only an identical, re-read diff is promoted.
use super::{Arc, ReviewDiff};

pub(super) struct Progress {
    pub label: &'static str,
    pub preview: Option<Arc<ReviewDiff>>,
}

pub(super) fn same_diff(first: Option<&ReviewDiff>, checked: &ReviewDiff) -> Result<(), String> {
    if first.is_some_and(|diff| diff != checked) {
        return Err(
            "The candidate changed during verification. Refresh to inspect the new revision."
                .into(),
        );
    }
    Ok(())
}

#[cfg(debug_assertions)]
pub(super) fn observe_preview() -> bool {
    std::env::var("MAGS_CHECK_INPUT").as_deref() == Ok("merge-recheck")
        && std::env::var("MAGS_REVIEW_SCENARIO").as_deref() == Ok("apply")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_diff_is_never_promoted_by_head_or_counts_alone() {
        let checked = ReviewDiff {
            head: "candidate".into(),
            base: "project".into(),
            insertions: 1,
            ..Default::default()
        };
        assert!(same_diff(Some(&checked), &checked).is_ok());
        assert!(same_diff(None, &checked).is_ok());
        for changed in [
            ReviewDiff {
                head: "new".into(),
                ..checked.clone()
            },
            ReviewDiff {
                base: "moved".into(),
                ..checked.clone()
            },
            ReviewDiff {
                deletions: 1,
                ..checked.clone()
            },
        ] {
            assert!(same_diff(Some(&changed), &checked).is_err());
        }
    }
}
