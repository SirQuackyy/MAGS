//! Only the cold-start account read and the saved folder's preflight can retry.
//! The normal open, takeover, engine activation and workflow calls stay one-shot.
use anyhow::Result;
use std::future::Future;
use std::path::Path;
use std::time::{Duration, SystemTime};
use studio_core::engine::ProjectLease;

pub(super) struct SavedProject {
    pub(super) binding: (String, String),
    pub(super) epoch: u64,
}

impl SavedProject {
    pub(super) fn requested(&self, cancelled: bool, epoch: u64) -> bool {
        !cancelled && self.epoch == epoch
    }

    pub(super) fn matches(
        &self,
        root: &Path,
        binding: Option<(String, String)>,
        held: bool,
    ) -> bool {
        !held && binding.as_ref() == Some(&self.binding)
            // A folder replaced while offline must not be initialized from scratch.
            && root.join(".gamedev-studio/studio.db").is_file()
    }
}

#[derive(Clone, Copy, Default)]
pub(crate) struct Backoff {
    failures: u8,
    waiting: Option<(SystemTime, Duration)>,
}

impl Backoff {
    pub(crate) fn retrying(self) -> bool {
        self.failures != 0
    }

    pub(crate) fn due(self, now: SystemTime) -> bool {
        // Count time asleep. A backwards adjustment cannot strand a request.
        self.waiting.is_none_or(|(since, delay)| {
            !now.duration_since(since)
                .is_ok_and(|elapsed| elapsed < delay)
        })
    }

    pub(crate) fn defer(&mut self, now: SystemTime) -> u64 {
        let seconds = (5u64 << self.failures.min(4)).min(60);
        self.failures = self.failures.saturating_add(1);
        self.waiting = Some((now, Duration::from_secs(seconds)));
        seconds
    }
}

/// A startup restore never asks an existing owner to drain. If a supervisor
/// acquires the project while offline, the foreground stays a monitor.
pub(super) async fn acquire<P: Future<Output = Result<()>>, W: Future<Output = ()>>(
    root: &Path,
    current: impl Fn() -> bool,
    mut preflight: impl FnMut() -> P,
    mut wait: impl FnMut(Backoff, u64) -> W,
) -> Result<Option<ProjectLease>> {
    let mut retry = Backoff::default();
    while current() {
        let Some(lease) = ProjectLease::try_acquire(root)? else {
            return Ok(None);
        };
        if !current() {
            return Ok(None);
        }
        let checked = preflight().await;
        if !current() {
            return Ok(None);
        }
        match checked {
            Ok(()) => return Ok(Some(lease)),
            Err(error) if crate::app::transient_account_error(&error) => {
                drop(lease);
                let seconds = retry.defer(SystemTime::now());
                wait(retry, seconds).await;
            }
            Err(_) => anyhow::bail!(
                "Could not verify the saved folder. Check your account and open it from Projects."
            ),
        }
    }
    Ok(None)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::{Cell, RefCell};
    use std::future::ready;

    #[test]
    fn a_saved_project_cannot_cross_accounts_projects_migration_holds_or_an_empty_folder() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let pin = SavedProject {
            binding: ("a".into(), "p".into()),
            epoch: 10,
        };
        assert!(pin.requested(false, 10));
        assert!(!pin.requested(true, 10));
        assert!(!pin.requested(false, 11));
        let expected = Some(pin.binding.clone());
        assert!(!pin.matches(root, expected.clone(), false));
        std::fs::create_dir(root.join(".gamedev-studio")).unwrap();
        std::fs::write(root.join(".gamedev-studio/studio.db"), []).unwrap();
        assert!(pin.matches(root, expected.clone(), false));
        assert!(!pin.matches(root, expected, true));
        assert!(!pin.matches(root, None, false));
        assert!(!pin.matches(root, Some(("b".into(), "p".into())), false));
        assert!(!pin.matches(root, Some(("a".into(), "q".into())), false));
    }

    #[tokio::test]
    async fn transient_preflight_drops_real_project_lease_before_backoff_and_returns_only_one() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let probes = Cell::new(0);
        let delays = RefCell::new(Vec::new());
        let lease = acquire(
            root,
            || true,
            || {
                assert!(ProjectLease::try_acquire(root).unwrap().is_none());
                let count = probes.get() + 1;
                probes.set(count);
                ready(match count {
                    1 => Err(ureq::Error::ConnectionFailed.into()),
                    2 => Err(ureq::Error::StatusCode(503).into()),
                    3 => Ok(()),
                    _ => panic!("successful preflight was replayed"),
                })
            },
            |_, delay| {
                assert!(ProjectLease::try_acquire(root).unwrap().is_some());
                delays.borrow_mut().push(delay);
                ready(())
            },
        )
        .await
        .unwrap()
        .unwrap();
        assert_eq!(probes.get(), 3);
        assert_eq!(*delays.borrow(), [5, 10]);
        assert!(ProjectLease::try_acquire(root).unwrap().is_none());
        drop(lease);
        assert!(ProjectLease::try_acquire(root).unwrap().is_some());
    }

    #[tokio::test]
    async fn a_new_owner_during_backoff_is_never_asked_to_yield_or_probed_again() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let owner = RefCell::new(None);
        let lease = acquire(
            root,
            || true,
            || {
                assert!(owner.borrow().is_none());
                ready(Err(ureq::Error::StatusCode(429).into()))
            },
            |_, _| {
                owner.replace(Some(ProjectLease::try_acquire(root).unwrap().unwrap()));
                ready(())
            },
        )
        .await
        .unwrap();
        assert!(owner.borrow().is_some() && lease.is_none());
    }

    #[tokio::test]
    async fn cancellation_during_a_probe_or_wait_discards_even_a_successful_verification() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        for cancelled_in_probe in [false, true] {
            let current = Cell::new(true);
            let lease = acquire(
                root,
                || current.get(),
                || {
                    assert!(current.get());
                    if cancelled_in_probe {
                        current.set(false);
                        ready(Ok(()))
                    } else {
                        ready(Err(ureq::Error::StatusCode(408).into()))
                    }
                },
                |_, _| {
                    assert!(!cancelled_in_probe);
                    current.set(false);
                    ready(())
                },
            )
            .await
            .unwrap();
            assert!(lease.is_none() && !current.get());
            assert!(ProjectLease::try_acquire(root).unwrap().is_some());
        }
    }

    #[tokio::test]
    async fn signed_out_or_mismatched_projects_are_never_retried() {
        let tmp = tempfile::tempdir().unwrap();
        for error in [
            anyhow::Error::from(ureq::Error::StatusCode(401)),
            ureq::Error::StatusCode(403).into(),
            anyhow::anyhow!("unknown owner"),
        ] {
            let mut error = Some(error);
            let result = acquire(
                tmp.path(),
                || true,
                || ready(Err(error.take().unwrap())),
                |_, _| async { panic!("unauthorized retry") },
            )
            .await;
            assert!(result.is_err() && error.is_none());
        }
    }
}
