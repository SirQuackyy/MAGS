//! Exercise the real OS lock across independent processes, including an exit
//! that skips Rust destructors. No Studio instance or live project is needed.
use std::process::Command;
use studio_core::engine::ProjectLease;

#[test]
fn ownership_survives_contention_and_recovers_on_exit() {
    const ROOT: &str = "MAGS_TEST_ISOLATED_LEASE_ROOT";
    const EXPECT: &str = "MAGS_TEST_LEASE_EXPECT_ACQUIRED";
    if let Some(path) = std::env::var_os(ROOT) {
        let lease = ProjectLease::try_acquire(std::path::Path::new(&path)).unwrap();
        assert_eq!(lease.is_some(), std::env::var(EXPECT).unwrap() == "yes");
        std::process::exit(0);
    }
    let root = tempfile::tempdir().unwrap();
    let probe = |expect: &str| {
        let result = Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "ownership_survives_contention_and_recovers_on_exit"])
            .env(ROOT, root.path().join("."))
            .env(EXPECT, expect)
            .output()
            .unwrap();
        assert!(
            result.status.success(),
            "child failed: {} {}",
            String::from_utf8_lossy(&result.stdout),
            String::from_utf8_lossy(&result.stderr)
        );
    };
    let owner = ProjectLease::try_acquire(root.path()).unwrap().unwrap();
    probe("no");
    drop(owner);
    probe("yes");
    assert!(ProjectLease::try_acquire(root.path()).unwrap().is_some());
}
