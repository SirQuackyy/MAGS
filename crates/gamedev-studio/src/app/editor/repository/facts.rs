//! Local status never asserts that a pointer is hydrated, uploaded or present
//! in the checkpoint archive. A bounded scan reports only what it saw.
use super::RepositoryStatus;

fn index(repo: &RepositoryStatus) -> String {
    match repo.pointers {
        Some(n) if repo.inspected < repo.total => format!(
            "LFS partial · {n} found in {}/{}",
            repo.inspected, repo.total
        ),
        Some(n) => format!("{n} LFS pointers"),
        None => "LFS count unknown".to_owned(),
    }
}

pub(super) fn pointer_rows(repo: &RepositoryStatus, shown: usize) -> String {
    match repo.pointers {
        None => "LFS pointer inspection unavailable".into(),
        Some(_) if repo.inspected < repo.total => {
            format!("{} entries · {shown} shown", index(repo))
        }
        Some(n) => format!("{shown} of {n} pointers · {} entries scanned", repo.total),
    }
}

pub(super) fn labels(
    repo: &RepositoryStatus,
    branch: &str,
    age: &str,
    pending: bool,
) -> (String, String) {
    let changes = repo
        .details
        .as_ref()
        .and_then(|d| d.changes.as_ref())
        .map_or_else(
            || "changes unknown".to_owned(),
            |(n, _)| format!("{n} changed"),
        );
    let freshness = if pending {
        format!("Refreshing · last check {age}")
    } else {
        format!("Local Git · {age}")
    };
    (
        format!("{branch} · {changes}"),
        format!(
            "{freshness} · {} · Cached refs · Separate from checkpoints",
            index(repo)
        ),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn partial_and_interrupted_scans_never_claim_complete_zero_or_cache_coverage() {
        for (n, scanned, total) in [(0, 4096, 4097), (0, 0, 53), (3, 22, 88)] {
            let repo = RepositoryStatus {
                pointers: Some(n),
                inspected: scanned,
                total,
                ..Default::default()
            };
            let (branch, detail) = labels(&repo, "pier", "4s ago", true);
            assert_eq!(branch, "pier · changes unknown");
            for line in [pointer_rows(&repo, 0), detail.clone()] {
                assert!(line.contains("partial"));
                assert!(line.contains(&format!("{n} found in {scanned}/{total}")));
                assert!(!line.contains(&format!("{n} LFS pointers")));
            }
            assert!(detail.contains("Refreshing · last check 4s ago"));
            assert!(detail.contains("Separate from checkpoints"));
        }
    }

    #[test]
    fn complete_and_unknown_scans_do_not_collapse_dirty_or_count_statuses() {
        let mut repo = RepositoryStatus::default();
        repo.details = Some(Default::default());
        repo.details.as_mut().unwrap().changes = Some((2, vec![]));
        let (branch, line) = labels(&repo, "pier", "3s ago", false);
        assert!(line.contains("LFS count unknown"));
        assert_eq!(branch, "pier · 2 changed");
        repo.pointers = Some(0);
        let (_, line) = labels(&repo, "pier", "3s ago", false);
        assert!(line.contains("Local Git · 3s ago · 0 LFS pointers · Cached refs"));
        assert_eq!(
            pointer_rows(&repo, 0),
            "0 of 0 pointers · 0 entries scanned"
        );
    }
}
