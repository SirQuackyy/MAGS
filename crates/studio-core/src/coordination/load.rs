//! Local pressure affects new admissions only. Do not hold a queue lock
//! while sampling, or start a separate monitoring thread for each job.
#[cfg(not(test))]
use std::path::Path;
#[cfg(not(test))]
use sysinfo::{Disks, System};
#[cfg(not(test))]
pub(crate) struct Meter {
    system: System,
    disks: Disks,
    consecutive: u8,
}
#[cfg(not(test))]
impl Meter {
    pub(crate) fn new() -> Self {
        let mut system = System::new();
        system.refresh_cpu_usage();
        Self {
            system,
            disks: Disks::new_with_refreshed_list(),
            consecutive: 0,
        }
    }
    pub(crate) fn overloaded(&mut self, root: &Path) -> bool {
        self.system.refresh_cpu_usage();
        self.system.refresh_memory();
        let low = self
            .disks
            .list_mut()
            .iter_mut()
            .filter(|d| root.starts_with(d.mount_point()))
            .max_by_key(|d| d.mount_point().components().count())
            .is_some_and(|disk| {
                disk.refresh()
                    && disk.total_space() > 0
                    && disk.available_space() < 2 * 1024 * 1024 * 1024
            });
        let memory = self.system.total_memory() > 0
            && self.system.available_memory() < self.system.total_memory() / 16;
        sustained(
            &mut self.consecutive,
            low || memory || self.system.global_cpu_usage() > 94.,
        )
    }
}
fn sustained(count: &mut u8, high: bool) -> bool {
    if !high {
        *count = 0;
        return false;
    }
    *count = count.saturating_add(1);
    *count >= 3
}
#[test]
fn spikes_do_not_throttle_the_pool() {
    let mut n = 0;
    for high in [true, true, false, true, true] {
        assert!(!sustained(&mut n, high))
    }
    assert!(sustained(&mut n, true));
    assert!(!sustained(&mut n, false));
}
