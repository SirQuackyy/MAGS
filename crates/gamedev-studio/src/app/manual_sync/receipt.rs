//! Facts about exactly one completed manual operation. A watch may already
//! have advanced (or still be behind) when the child exits. Keep both values.
use super::Outcome;

#[derive(Clone, Copy)]
pub(super) struct Receipt {
    pub before: Option<u64>,
    pub started: bool,
    pub succeeded: bool,
    pub acknowledged: bool,
}

pub(super) struct Summary {
    pub title: &'static str,
    pub caution: bool,
    pub observation: String,
    pub process: &'static str,
    pub next: &'static str,
}

pub(super) const LIMIT: &str =
    "The adapter supplies no service-accepted manifest digest, archive commit or device delivery receipt.";

pub(super) fn number(label: &str) -> Option<u64> {
    let digits = label.strip_prefix("Checkpoint ")?;
    let number: u64 = digits.parse().ok()?;
    (number.to_string() == digits).then_some(number)
}

impl Receipt {
    pub fn summary(
        self,
        outcome: Outcome,
        manual: Option<u64>,
        watch: Option<u64>,
        conflict: bool,
    ) -> Summary {
        use Outcome::*;
        let process = match (self.started, self.succeeded, self.acknowledged, outcome) {
            (false, ..) => "Adapter did not start",
            (_, _, _, SourceChanged) => "Conflicting adapter reports rejected",
            (_, false, true, _) => "Acknowledgement received, completion not verified",
            (_, false, false, _) => "No verified completion or acknowledgement",
            (_, true, false, _) => "Adapter finished without a sync acknowledgement",
            (_, true, true, Confirmed) => "Adapter finished and acknowledged sync",
            _ => "Adapter finished with an incomplete result",
        };
        let title = match outcome {
            NotStarted => "Sync paused",
            SourceChanged => "Conflicting reports",
            Unconfirmed => "Sync unconfirmed",
            Conflict => "Conflicting edits",
            Restricted => "Workflow status only",
            Confirmed if conflict => "Workspace reports a conflict",
            Confirmed if manual.is_none() => "Acknowledged without a checkpoint number",
            Confirmed if matches!((watch,manual),(Some(w),Some(m)) if w>m) => {
                "Last watch reported a newer checkpoint"
            }
            Confirmed if matches!((watch,manual),(Some(w),Some(m)) if w<m) => {
                "Last watch reported an older checkpoint"
            }
            Confirmed => "Adapter acknowledged sync",
        };
        // A report without the child's successful acknowledgement never
        // becomes a numbered receipt, including on partial exit or denial.
        let confirmed = outcome == Confirmed && self.started && self.succeeded && self.acknowledged;
        let manual = manual.filter(|_| confirmed);
        let caution =
            !confirmed || conflict || manual.is_none() || watch.is_some_and(|w| Some(w) != manual);
        let next = match outcome {
                Conflict => "Inspect the conflicting copies and preserve your edits before syncing again.",
                Confirmed if conflict => "Inspect the conflicting copies and preserve your edits before syncing again.",
                NotStarted => "Check the project binding and Unity state before starting a new sync.",
                Restricted => "Review file privacy and the project binding. Only workflow status was reported.",
                Unconfirmed | SourceChanged =>
                    "Verify the destination before another sync. Sending again could repeat a completed transfer.",
                Confirmed if caution => "Check the latest checkpoint at the destination before another sync.",
                Confirmed => "Check device delivery separately. This receipt covers only the manual adapter.",
        };
        let mut parts = vec![
            self.before
                .map_or_else(|| "Before unknown".into(), |n| format!("Before {n}")),
            manual.map_or_else(
                || "Manual checkpoint unverified".into(),
                |n| format!("Manual {n}"),
            ),
        ];
        if let Some(n) = watch {
            parts.push(format!("Last watch {n}"));
        }
        Summary {
            title,
            caution,
            process,
            observation: parts.join("  ·  "),
            next,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use Outcome::*;
    fn receipt() -> Receipt {
        Receipt {
            before: Some(7),
            started: true,
            succeeded: true,
            acknowledged: true,
        }
    }
    #[test]
    fn never_substitute_watch_head_for_missing_manual_report() {
        let s = receipt().summary(Confirmed, None, Some(11), false);
        assert!(s.caution && s.title.contains("without a checkpoint"));
        assert!(s.observation.contains("Last watch 11") && !s.observation.contains("Manual 11"));
        assert!(s.process.contains("acknowledged"));
        assert!(
            LIMIT.contains("no service-accepted")
                && LIMIT.contains("archive")
                && LIMIT.contains("device")
        );
    }
    #[test]
    fn independent_progress_in_both_directions_and_active_conflict() {
        for (n, word) in [(11, "newer"), (6, "older")] {
            let s = receipt().summary(Confirmed, Some(8), Some(n), false);
            assert!(s.caution && s.title.contains(word));
            assert_eq!(
                s.observation,
                format!("Before 7  ·  Manual 8  ·  Last watch {n}")
            );
            let conflict = receipt().summary(Confirmed, Some(8), Some(n), true);
            assert!(
                conflict.caution
                    && conflict.title.contains("conflict")
                    && conflict.next.contains("copies")
            );
        }
        for watch in [None, Some(8)] {
            let s = receipt().summary(Confirmed, Some(8), watch, false);
            assert!(!s.caution && s.next.contains("separately"));
        }
    }
    #[test]
    fn rejected_or_partial_results_never_reuse_a_report_as_a_receipt() {
        for outcome in [Conflict, Restricted, SourceChanged, Unconfirmed, NotStarted] {
            let s = receipt().summary(outcome, Some(888), Some(11), false);
            assert!(s.caution && !s.observation.contains("888"));
            assert!(!s.next.to_lowercase().contains("retry now"));
        }
        let lost = Receipt {
            succeeded: false,
            ..receipt()
        }
        .summary(Unconfirmed, Some(8), None, false);
        assert!(lost.process.contains("not verified") && lost.next.contains("could repeat"));
        let no_start = Receipt {
            started: false,
            ..receipt()
        }
        .summary(NotStarted, None, None, false);
        assert!(no_start.process.contains("did not start"));
    }
    #[test]
    fn only_read_canonical_numeric_adapter_labels() {
        assert_eq!(number("Checkpoint 0"), Some(0));
        assert_eq!(number("Checkpoint 18446744073709551615"), Some(u64::MAX));
        for input in [
            "",
            "0",
            "Checkpoint 0x2",
            "Checkpoint +1",
            "Checkpoint 002",
            "Checkpoint 4\n",
            "Checkpoint 18446744073709551616",
            "Checkpoint 2 extra",
        ] {
            assert!(number(input).is_none());
        }
    }
}
