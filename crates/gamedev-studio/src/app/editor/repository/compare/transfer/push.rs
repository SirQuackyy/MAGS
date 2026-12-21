//! No URL, path or arbitrary configuration text is ever interpolated here.
use studio_core::gitops::inspection::PushNotice;

pub(super) fn summary(
    notices: Option<&[PushNotice]>,
    upstream: bool,
    stale: bool,
) -> (String, bool) {
    let Some(notices) = notices else {
        return (
            "Push settings unavailable. Verify the destination in Git.".into(),
            true,
        );
    };
    let mut parts = Vec::new();
    if stale {
        parts.push("previous settings need a fresh Git check");
    }
    for notice in notices {
        use PushNotice::*;
        parts.push(match notice {
            Mirror => "a mirror push can overwrite or delete remote refs",
            CustomRefs => "custom refspecs can change the target or scope",
            Matching => "matching mode can update multiple branches",
            MultipleDestinations => "multiple destination URLs",
            DifferentRemote => "separate push remote configured",
            PushUrl => "a push URL overrides the fetch URL",
            Rewrite => "URL rewrite rules may redirect the push",
            DifferentBranch => "the upstream branch has a different name",
            Local => "the selected remote is the local repository",
            FollowTags => "annotated tags may be included",
            NoDefault => "Git requires an explicit refspec",
            Unknown => "destination or scope unknown",
        });
    }
    if !upstream {
        parts.push("no verified cached upstream");
    }
    if parts.is_empty() {
        return (
            "Push destination unverified. Outgoing counts compare cached commits.".into(),
            false,
        );
    }
    (
        format!("Check Push in Git   ·   {}", parts.join("   ·   ")),
        true,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use PushNotice::*;

    #[test]
    fn matching_refs_never_approve_a_push_and_unavailable_settings_stay_visible() {
        let (text, _) = summary(Some(&[]), true, false);
        assert!(text.contains("unverified"));
        assert!(summary(Some(&[]), false, false).0.contains("no verified"));
        assert!(summary(None, true, false).1);
        let (previous, warning) = summary(Some(&[Mirror]), true, true);
        assert!(
            warning
                && previous.contains("fresh Git check")
                && previous.contains("delete remote refs")
        );
    }

    #[test]
    fn show_all_risks_even_when_the_cached_tips_match() {
        let (text, warn) = summary(
            Some(&[Mirror, DifferentRemote, PushUrl, MultipleDestinations]),
            true,
            false,
        );
        assert!(warn);
        for phrase in [
            "delete remote refs",
            "separate push remote",
            "push URL",
            "multiple destination",
        ] {
            assert!(text.contains(phrase));
        }
    }
}
