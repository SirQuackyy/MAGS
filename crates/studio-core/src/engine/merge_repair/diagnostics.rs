//! The merge log may contain absolute paths, plugin stderr, project contents,
//! account names and tokens. Only fixed, actionable messages cross devices.
use super::*;

pub(super) fn explain(raw: &str) -> Option<&'static str> {
    let msg = raw.to_ascii_lowercase();
    let any = |terms: &[&str]| terms.iter().any(|t| msg.contains(t));
    Some(
        if any(&[
            "destination changed",
            "branch changed",
            "changed branches",
            "changed at publication",
            "candidate moved",
            "candidate changed",
            "stale base",
            "could not verify revisions",
            "missing its project base",
        ]) {
            "The target or one of the task branches moved. Rebuild the combined candidate and review its new checks."
        } else if any(&["lfs", "large file storage"]) {
            "The repository is missing verified Git LFS bytes. Restore the pinned object on the owning desktop before checking again."
        } else if any(&[
            "missing declared output",
            "required output",
            "missing verified delivery",
            "output receipt",
            "changed since",
            "output pin",
            "output reference",
            "unchanged from the input",
            "missing predecessor",
        ]) {
            "An output or its receipt is missing or changed. Verify the producer’s saved files and pinned revision before retrying integration."
        } else if any(&[
            "configure a trusted qa runner",
            "no trusted runner",
            "qa trust directory",
        ]) {
            "The owning desktop needs a trusted QA runner for this check. Configure its public key outside the project. Completed work is saved."
        } else if any(&[
            "signer is not trusted",
            "invalid qa signature",
            "signed qa evidence changed",
        ]) {
            "A QA signature changed or lost trust. Verify the runner identity and obtain a fresh signature for this candidate before approving."
        } else if any(&[
            "linked or invalid qa",
            "qa receipt changed",
            "qa challenge changed",
            "changed suite evidence",
            "archived compile.log",
        ]) {
            "The saved QA evidence changed or is no longer a regular file. Restore the original results or recheck this candidate before approving."
        } else if any(&["invalid console evidence", "invalid rendering evidence"]) {
            "Waiting for signed QA results from the console or rendering runner. With automatic recovery enabled, MAGS rechecks this candidate when the results arrive."
        } else if any(&[
            "independent-peers",
            "invalid host evidence",
            "invalid guest evidence",
        ]) {
            "Independent multiplayer evidence is missing. Supply both signed observations for this exact candidate and session, then recheck."
        } else if any(&[
            "required test",
            "no unity test executed",
            "required qa evidence",
            "skipped",
            "inconclusive",
            "missing editmode",
            "missing playmode",
            "qa held integration",
        ]) {
            "QA is missing a required pass or has an active hold. Review the named checks and restore the missing test or evidence."
        } else if any(&[
            "compiler failure",
            "compile failed",
            "compiler errors",
            "error cs",
        ]) {
            "Compilation failed. Open the compiler diagnostics on the owning desktop and fix the failing assembly before rechecking."
        } else if any(&[
            "unity rewrote",
            "unity generated",
            "unity removed",
            "import failed",
            "deserialization",
            "asset import",
            "project integrity",
        ]) {
            "Unity import or reference validation failed. Restore the affected asset and its original metadata through the editor."
        } else if any(&[
            "playmode failed",
            "editmode failed",
            "verification incomplete",
            "required executable checks",
        ]) {
            "An executable Unity check stopped. Inspect the test results and restore any required fixtures before checking the candidate again."
        } else if any(&["provider", "rate limit", "quota", "billing"]) {
            "A provider did not confirm the operation. Check the saved receipt and account status before submitting any paid work again."
        } else if any(&[
            "approval",
            "review authority",
            "asset review",
            "permission denied",
            "owner review",
            "access denied",
        ]) {
            "Review authority or a required approval is missing. Ask the authorized reviewer to decide on the current version."
        } else if any(&[
            "semantic",
            "assembly boundary",
            "architecture:",
            "architectural",
        ]) {
            "An architecture or symbol check blocked integration. Inspect the assembly dependencies and target configuration on the desktop."
        } else {
            return None;
        },
    )
}

pub(super) fn note_assets(view: &mut RepairView) {
    if view.reason != "conflict" {
        return;
    }
    let count = view
        .files
        .iter()
        .filter(|f| draft::whole_only(&f.path))
        .count();
    if count > 0 {
        view.validation.push(format!("{count} whole-file decisions. Compare the local and task revisions by object ID. Binary and Unity assets cannot be combined as text."));
    } else if view.files.is_empty() {
        view.validation.push("Git found no current conflicting paths. Refresh the task and target revisions, then recheck the candidate. No file decision was applied.".into());
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn diagnostics_are_stage_specific_and_never_echo_private_details() {
        for (cause, detail) in [
            ("destination changed", "target"),
            ("Missing cached LFS content", "LFS"),
            ("Invalid output receipt", "receipt"),
            ("Unity rewrote", "import"),
            ("error CS1234", "Compilation"),
            ("Required test was Skipped", "QA"),
            ("independent-peers", "multiplayer"),
            (
                "Required QA evidence missing. Configure a trusted QA runner",
                "public key",
            ),
            (
                "Required QA evidence missing. Invalid QA signature",
                "signature",
            ),
            ("Linked or invalid QA directory", "original results"),
            ("Missing or invalid rendering evidence", "rendering runner"),
            ("provider quota", "provider"),
            ("approval required", "approval"),
            ("architecture:", "assembly"),
        ] {
            let line = explain(&format!("{cause} token=private /Users/project")).unwrap();
            assert!(line.contains(detail), "{line}");
            assert!(!line.contains("private") && !line.contains("/Users"));
        }
        assert!(explain("untrusted plugin noise").is_none());
    }
}
