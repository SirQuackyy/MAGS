//! One bounded queue per project writer. Synchronous callers keep their own
//! borrowed parameters, never heap-queue an unbounded set of write closures.
//! A checked-out connection returns its place even on unwind or rollback.
use parking_lot::{Condvar, FairMutex, FairMutexGuard, Mutex};
use rusqlite::{Connection, OpenFlags};
use std::ops::{Deref, DerefMut};
use std::path::Path;
use std::time::Duration;

const CAPACITY: usize = 32;

pub(super) struct Lane {
    connection: FairMutex<Connection>,
    available: Mutex<usize>,
    space: Condvar,
}

impl Lane {
    pub(super) fn new(connection: Connection) -> Self {
        Self {
            connection: FairMutex::new(connection),
            available: Mutex::new(CAPACITY),
            space: Condvar::new(),
        }
    }

    pub(super) fn lock(&self) -> Guard<'_> {
        let mut free = self.available.lock();
        while *free == 0 {
            self.space.wait(&mut free);
        }
        *free -= 1;
        drop(free);
        Guard { connection: self.connection.lock(), _ticket: Ticket(self) }
    }

    /// A scheduler must yield immediately on contention. It may not jump
    /// ahead of a queued owner decision or hold a worker permit while waiting.
    pub(super) fn try_lock(&self) -> Option<Guard<'_>> {
        let mut free = self.available.try_lock()?;
        if *free != CAPACITY { return None; }
        let connection = self.connection.try_lock()?;
        *free -= 1;
        Some(Guard { connection, _ticket: Ticket(self) })
    }

    pub(super) fn reader(path: &Path) -> rusqlite::Result<Self> {
        let db = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
        db.busy_timeout(Duration::from_millis(150))?;
        db.pragma_update(None, "query_only", "ON")?;
        db.pragma_update(None, "trusted_schema", "OFF")?;
        Ok(Self::new(db))
    }
}

struct Ticket<'a>(&'a Lane);
impl Drop for Ticket<'_> {
    fn drop(&mut self) {
        *self.0.available.lock() += 1;
        self.0.space.notify_one();
    }
}

// Field order releases the connection before notifying a blocked caller.
pub(super) struct Guard<'a> {
    connection: FairMutexGuard<'a, Connection>,
    _ticket: Ticket<'a>,
}
impl Deref for Guard<'_> {
    type Target = Connection;
    fn deref(&self) -> &Connection { &self.connection }
}
impl DerefMut for Guard<'_> {
    fn deref_mut(&mut self) -> &mut Connection { &mut self.connection }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::Db;

    #[test]
    fn wal_reader_never_exposes_partial_checkpoint_or_writes() -> anyhow::Result<()> {
        let temp = tempfile::tempdir()?;
        let db = Db::open(&temp.path().join("test.db"))?;
        db.meta_set("test", "committed")?;
        let lane = db.snapshot_reader.as_ref().unwrap();
        let mut writer = db.conn.lock();
        let tx = writer.transaction()?;
        tx.execute("UPDATE meta SET value='partial' WHERE key='test'", [])?;
        let reader = lane.lock();
        assert!(reader.execute("DELETE FROM meta", []).is_err());
        assert!(db.conn.try_lock().is_none());
        let read = || reader.query_row("SELECT value FROM meta WHERE key='test'", [], |r| r.get::<_,String>(0));
        assert_eq!(read()?, "committed");
        tx.rollback()?;
        drop(writer);
        assert!(db.conn.try_lock().is_some());
        db.meta_set("test", "next")?;
        assert_eq!(read()?, "next");
        Ok(())
    }

    #[test]
    fn capacity_returns_after_saturation() -> anyhow::Result<()> {
        let db = Db::open_in_memory()?;
        db.meta_set("count", "0")?;
        std::thread::scope(|scope| {
            let barrier = std::sync::Arc::new(std::sync::Barrier::new(CAPACITY + 4));
            for _ in 0..CAPACITY+4 {
                let db = db.clone();
                let start = barrier.clone();
                scope.spawn(move || {
                    start.wait();
                    db.with(|c| c.execute("UPDATE meta SET value=CAST(value AS INTEGER)+1 WHERE key='count'", [])).unwrap();
                });
            }
        });
        assert_eq!(db.meta_get("count")?, Some((CAPACITY+4).to_string()));
        assert_eq!(*db.conn.available.lock(), CAPACITY);
        Ok(())
    }
}
