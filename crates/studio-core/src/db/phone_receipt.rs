//! A failed SQLite commit can leave a verified Git import waiting for
//! confirmation. Keep the ticket association in SQLite, never in the checkout.
use crate::review::ImportReceipt;
use anyhow::{ensure, Result};
use rusqlite::{params, Connection, OptionalExtension, Transaction, TransactionBehavior};

fn key(id: i64) -> String {
    format!("review-phone-recovery-v1:{id}")
}

pub(super) fn park(conn: &Connection, ticket: &str, receipt: &ImportReceipt) -> Result<()> {
    let tx = Transaction::new_unchecked(conn, TransactionBehavior::Immediate)?;
    let confirmed: Option<String> = tx
        .query_row(
            "SELECT value FROM meta WHERE key=?1",
            [ImportReceipt::key(receipt.id)],
            |r| r.get(0),
        )
        .optional()?;
    // SQLite may already have committed, or another process may have
    // recovered the exact receipt before this writer reacquired its lock.
    if confirmed.as_ref().is_some_and(|raw| {
        serde_json::from_str::<ImportReceipt>(raw).ok().as_ref() == Some(receipt)
    }) {
        tx.execute(
            "INSERT OR IGNORE INTO meta(key,value) VALUES(?1,'started')",
            [ticket],
        )?;
    } else if tx.execute(
        "INSERT OR IGNORE INTO meta(key,value) VALUES(?1,'uncertain')",
        [ticket],
    )? == 1
    {
        tx.execute(
            "INSERT INTO meta(key,value) VALUES(?1,?2)",
            params![key(receipt.id), serde_json::to_string(&(ticket, receipt))?],
        )?;
    }
    tx.commit()?;
    Ok(())
}

// The SQL copy independently prevents replay if the filesystem journal
// becomes inaccessible. Only explicit recovery may consume this evidence.
pub(super) fn pending(tx: &Transaction<'_>, id: i64) -> Result<bool> {
    Ok(tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM meta WHERE key=?1)",
        [key(id)],
        |r| r.get(0),
    )?)
}

pub(super) fn reconcile(
    tx: &Transaction<'_>,
    id: i64,
    confirmed: Option<&ImportReceipt>,
) -> Result<()> {
    let Some(raw) = tx
        .query_row("SELECT value FROM meta WHERE key=?1", [key(id)], |r| {
            r.get::<_, String>(0)
        })
        .optional()?
    else {
        return Ok(());
    };
    let (ticket, expected): (String, ImportReceipt) = serde_json::from_str(&raw)?;
    ensure!(
        expected.id == id && confirmed == Some(&expected),
        "The pending phone import differs from this confirmation"
    );
    // A late confirmation must never create a new request or overwrite a
    // decision for a different operation. Only resolve this pending ticket.
    tx.execute(
        "UPDATE meta SET value='started' WHERE key=?1 AND value='uncertain'",
        [ticket],
    )?;
    tx.execute("DELETE FROM meta WHERE key=?1", [key(id)])?;
    Ok(())
}
