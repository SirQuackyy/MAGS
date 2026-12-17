//! Text shared by the Quick Edit inspector, its tooltip and the clipboard.
//! History is a different attempt. Never substitute it for a CheckedRun.
use studio_core::engine::QuickCompileHistory;

pub(super) fn label(history: &QuickCompileHistory) -> String {
    match history {
        QuickCompileHistory::Rejected { diagnostic, .. } => {
            format!("Earlier failure · {diagnostic}")
        }
        QuickCompileHistory::Unavailable => "Earlier log unavailable".into(),
    }
}

pub(super) fn details(history: &QuickCompileHistory) -> String {
    match history {
        QuickCompileHistory::Rejected { head, diagnostic, log_sha256 } => format!(
            "Earlier compile rejected · {diagnostic}\nRejected revision {head}\nRejected log SHA-256  {log_sha256}"
        ),
        QuickCompileHistory::Unavailable =>
            "The earlier log is missing or could not be verified. The current compile has its own receipt.".into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn earlier_revision_and_log_are_distinct_from_the_current_result() {
        let history = QuickCompileHistory::Rejected {
            head: "a".repeat(40),
            diagnostic: "CS0103".into(),
            log_sha256: "9".repeat(64),
        };
        let text = details(&history);
        assert_eq!(label(&history), "Earlier failure · CS0103");
        assert!(text.contains("Earlier compile rejected · CS0103"));
        assert!(text.contains(&format!("Rejected revision {}", "a".repeat(40))));
        assert!(text.contains(&format!("Rejected log SHA-256  {}", "9".repeat(64))));
        assert!(!text.contains("passed") && !text.contains("Apply") && !text.contains("Discard"));
    }

    #[test]
    fn unverifiable_log_has_no_code_or_hash() {
        let history = QuickCompileHistory::Unavailable;
        let text = details(&history);
        assert!(label(&history).contains("unavailable") && text.contains("could not be verified"));
        assert!(!text.contains("CS") && !text.contains("SHA-256") && !text.contains("rejected"));
    }
}
