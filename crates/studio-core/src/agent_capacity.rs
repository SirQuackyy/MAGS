//! One resizable pool for agents, critics and resuming turns. A decrease
//! affects new admissions only. Existing permits stay attached to their turns.
use parking_lot::Mutex;
use std::sync::Arc;
use tokio::sync::Notify;

struct Occupancy {
    limit: usize,
    in_use: usize,
}

pub(crate) struct AgentCapacity {
    state: Mutex<Occupancy>,
    // Tokio's mutex queues callers in FIFO order. Only the first caller
    // waits for space, so a cancelled future cannot strand a reservation.
    queue: tokio::sync::Mutex<()>,
    space: Notify,
}

pub(crate) struct AgentPermit(Arc<AgentCapacity>);

impl AgentPermit {
    pub(crate) fn pool(&self) -> Arc<AgentCapacity> {
        self.0.clone()
    }
}

impl AgentCapacity {
    pub(crate) fn new(limit: usize) -> Self {
        Self {
            state: Mutex::new(Occupancy {
                limit: limit.max(1),
                in_use: 0,
            }),
            queue: tokio::sync::Mutex::new(()),
            space: Notify::new(),
        }
    }

    pub(crate) fn resize(&self, limit: usize) {
        let mut state = self.state.lock();
        let old = std::mem::replace(&mut state.limit, limit.max(1));
        if state.limit > old {
            drop(state);
            self.space.notify_one();
        }
    }

    pub(crate) fn available_permits(&self) -> usize {
        let state = self.state.lock();
        state.limit.saturating_sub(state.in_use)
    }

    pub(crate) fn idle(&self) -> bool {
        self.state.lock().in_use == 0
    }

    pub(crate) async fn acquire_owned(self: Arc<Self>) -> AgentPermit {
        let _first = self.queue.lock().await;
        loop {
            {
                let mut state = self.state.lock();
                if state.in_use < state.limit {
                    state.in_use += 1;
                    return AgentPermit(self.clone());
                }
            }
            // notify_one stores a permit across the check-to-sleep race.
            self.space.notified().await;
        }
    }
}

impl Drop for AgentPermit {
    fn drop(&mut self) {
        self.0.state.lock().in_use -= 1;
        self.0.space.notify_one();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;
    use tokio::time::timeout;

    #[tokio::test]
    async fn increase_wakes_waiters_and_shrink_preserves_every_live_owner() {
        let pool = Arc::new(AgentCapacity::new(1));
        let first = pool.clone().acquire_owned().await;
        let mut second = Box::pin(pool.clone().acquire_owned());
        let mut third = Box::pin(pool.clone().acquire_owned());
        let short = Duration::from_millis(20);
        assert!(timeout(short, &mut second).await.is_err());
        assert!(timeout(short, &mut third).await.is_err());
        pool.resize(2);
        let second = timeout(Duration::from_secs(2), second).await.unwrap();
        pool.resize(1);
        drop(first);
        assert_eq!(pool.available_permits(), 0);
        assert!(!pool.idle());
        assert!(timeout(short, &mut third).await.is_err());
        drop(second);
        let third = timeout(Duration::from_secs(2), third).await.unwrap();
        pool.resize(4);
        assert_eq!(pool.available_permits(), 3);
        drop(third);
        assert!(pool.idle());
        assert_eq!(pool.available_permits(), 4);
    }

    #[tokio::test]
    async fn cancelled_first_waiter_cannot_take_or_strand_capacity() {
        let pool = Arc::new(AgentCapacity::new(0));
        let held = pool.clone().acquire_owned().await;
        let mut front = Box::pin(pool.clone().acquire_owned());
        let mut next = Box::pin(pool.clone().acquire_owned());
        for waiter in [&mut front, &mut next] {
            assert!(timeout(Duration::from_millis(20), waiter).await.is_err());
        }
        drop(held);
        drop(front);
        drop(timeout(Duration::from_secs(2), next).await.unwrap());
        assert_eq!(pool.available_permits(), 1);
    }
}
