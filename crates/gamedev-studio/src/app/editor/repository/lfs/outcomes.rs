//! One ticket spans a user-confirmed cache transfer even if the list is
//! refreshed, the selected row changes, or another browser view opens.
//! These receipts describe this session only. They never authorize a retry.
use super::*;

const LIMIT: usize = 100;

#[derive(Clone, PartialEq)]
struct Target {
    pointer: Pointer,
    branch: String,
    head: String,
}

impl Target {
    fn matches(&self, repo: &RepositoryStatus) -> bool {
        repo.branch.as_ref() == Some(&self.branch)
            && repo.head.as_ref() == Some(&self.head)
            && !repo.detached
    }
}

struct Receipt {
    target: Target,
    at: Instant,
    failure: Option<Failure>,
    cache: CacheCheck,
    attempts: usize,
}

impl Receipt {
    fn verified(&self) -> bool {
        self.failure.is_none() && self.cache == CacheCheck::Matched
    }

    fn label(&self) -> &'static str {
        if self.verified() {
            return "Verified in cache";
        }
        match self.cache {
            CacheCheck::Matched => "Transfer unconfirmed · cache matched · no retry needed",
            CacheCheck::Missing => {
                "Transfer incomplete · check cache again before reviewing a retry"
            }
            CacheCheck::Different => "Cache mismatch · existing object preserved",
            CacheCheck::Stale => "Pointer changed · refresh Workspace",
            _ => "Transfer unconfirmed · verify the local object first",
        }
    }
}

#[derive(Default)]
pub(in crate::app::editor::repository) struct Transfers {
    active: Option<(Arc<()>, Target)>,
    receipts: Vec<Receipt>,
}

impl Transfers {
    pub(in crate::app::editor::repository) fn pending(&self) -> bool {
        self.active.is_some()
    }

    pub(super) fn begin(&mut self, ticket: Arc<()>, plan: &Plan) -> bool {
        self.reserve(
            ticket,
            Target {
                pointer: plan.target().clone(),
                branch: plan.branch().to_owned(),
                head: plan.head().to_string(),
            },
        )
    }

    fn reserve(&mut self, ticket: Arc<()>, target: Target) -> bool {
        if self.pending() {
            return false;
        }
        self.active = Some((ticket, target));
        true
    }

    pub(super) fn finish(
        &mut self,
        ticket: &Arc<()>,
        failure: Option<Failure>,
        cache: CacheCheck,
    ) -> bool {
        let Some((_, target)) = self.active.take_if(|(id, _)| Arc::ptr_eq(id, ticket)) else {
            return false;
        };
        let mut attempts = 1;
        if let Some(index) = self.receipts.iter().position(|r| r.target == target) {
            attempts = self.receipts.remove(index).attempts.saturating_add(1);
        }
        self.receipts.insert(
            0,
            Receipt {
                target,
                at: Instant::now(),
                failure,
                cache,
                attempts,
            },
        );
        self.receipts.truncate(LIMIT);
        true
    }

    // Only count the exact current branch, head and indexed pointer tuple.
    fn visible<'a>(&'a self, repo: &'a RepositoryStatus) -> impl Iterator<Item = &'a Receipt> {
        self.receipts.iter().filter(move |r| {
            r.target.matches(repo) && pointer_index(repo, &r.target.pointer).is_some()
        })
    }

    pub(super) fn panel(&self, panel: Div, repo: &RepositoryStatus, pointer: &Pointer) -> Div {
        let total = self.visible(repo).count();
        if total == 0 {
            return panel;
        }
        let good = self.visible(repo).filter(|r| r.verified()).count();
        let item = self.visible(repo).find(|r| &r.target.pointer == pointer);
        let mut line = format!("Session downloads · {good}/{total} verified");
        if let Some(r) = item {
            line.push_str(&format!(
                " · {} · attempt {} · {}s ago",
                r.label(),
                r.attempts,
                r.at.elapsed().as_secs()
            ));
        }
        let color = if good == total { MUTED } else { WARN };
        panel.child(label(line).text_color(rgb(color)))
    }

    #[cfg(debug_assertions)]
    pub(super) fn evidence(&self, repo: &RepositoryStatus) -> Vec<Value> {
        self.visible(repo)
            .map(|r| {
                json!({
                    "index":pointer_index(repo,&r.target.pointer),
                    "digest":r.target.pointer.sha256,
                    "head":r.target.head,
                    "verified":r.verified(),
                    "error":r.failure.map(|f|format!("{f:?}")),
                    "cache":format!("{:?}",r.cache),
                    "attempts":r.attempts
                })
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn target(n: u8) -> Target {
        Target {
            pointer: Pointer {
                path: format!("Assets/{n}/Beacon.png"),
                sha256: format!("{n:064x}"),
                bytes: 11,
            },
            branch: "pier".into(),
            head: "a".repeat(40),
        }
    }

    fn repo() -> RepositoryStatus {
        RepositoryStatus {
            branch: Some("pier".into()),
            head: Some("a".repeat(40)),
            details: Some(Details {
                pointers: vec![target(1).pointer, target(2).pointer],
                ..Default::default()
            }),
            ..Default::default()
        }
    }

    #[test]
    fn navigation_and_refresh_cannot_release_an_in_flight_transfer_or_authorize_another() {
        let mut b = Browser::default();
        let ticket = Arc::new(());
        assert!(b.transfers.reserve(ticket.clone(), target(1)));
        b.download = Download::Working(ticket.clone(), true);
        b.select(3, 1);
        b.refresh(Some(&repo()));
        assert!(b.transfers.pending() && !b.ready_for_pointer());
        let other = Arc::new(());
        assert!(!b.transfers.reserve(other.clone(), target(2)));
        assert!(!b.transfers.finish(&other, None, CacheCheck::Matched));
        assert!(b.transfers.pending());
        assert!(b
            .transfers
            .finish(&ticket, Some(Failure::Download), CacheCheck::Missing));
        assert!(b.ready_for_pointer());
        assert!(!b.missing(&target(1).pointer));
        assert!(!b.transfers.finish(&ticket, None, CacheCheck::Matched));
    }

    #[test]
    fn retry_replaces_only_its_exact_result_and_never_claims_an_unacknowledged_success() {
        let mut receipts = Transfers::default();
        let live = repo();
        for (n, error, cache) in [
            (1, None, CacheCheck::Matched),
            (2, Some(Failure::Download), CacheCheck::Missing),
            (2, Some(Failure::Cache), CacheCheck::Matched),
            (2, None, CacheCheck::Matched),
        ] {
            let id = Arc::new(());
            assert!(receipts.reserve(id.clone(), target(n)));
            assert!(receipts.finish(&id, error, cache));
            let latest = receipts.visible(&live).next().unwrap();
            assert_eq!(latest.verified(), error.is_none());
            if error.is_some() && cache == CacheCheck::Matched {
                assert!(latest.label().contains("no retry needed"));
            }
        }
        assert_eq!(
            receipts
                .visible(&live)
                .map(|r| r.attempts)
                .collect::<Vec<_>>(),
            [3, 1]
        );
        assert!(receipts.visible(&live).all(Receipt::verified));
    }

    #[test]
    fn changed_or_ambiguous_pointer_branch_or_commit_hides_the_previous_receipt() {
        let mut receipts = Transfers::default();
        let id = Arc::new(());
        assert!(receipts.reserve(id.clone(), target(1)));
        assert!(receipts.finish(&id, None, CacheCheck::Matched));
        let mut sample = repo();
        assert_eq!(receipts.visible(&sample).count(), 1);
        sample.detached = true;
        assert_eq!(receipts.visible(&sample).count(), 0);
        sample = repo();
        sample.branch = Some("other".into());
        assert_eq!(receipts.visible(&sample).count(), 0);
        sample = repo();
        sample.head = Some("b".repeat(40));
        assert_eq!(receipts.visible(&sample).count(), 0);
        for variant in 0..4 {
            sample = repo();
            let pointers = &mut sample.details.as_mut().unwrap().pointers;
            match variant {
                0 => pointers[0].sha256 = "c".repeat(64),
                1 => pointers[0].bytes += 1,
                2 => pointers[0].path = "other/Beacon.png".into(),
                _ => pointers.push(target(1).pointer),
            }
            assert_eq!(receipts.visible(&sample).count(), 0);
        }
    }
}
