//! A single previous local attempt, never a chain of receipts or a launch grant.
//! The previous output may already be overwritten. Its measurements are a
//! historical record. Only the current output can be re-measured at inspection.
use super::*;
use rusqlite::{OptionalExtension, Transaction, TransactionBehavior};

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Previous {
    target: BuildTarget,
    development: bool,
    integration: bool,
    checkout: String,
    path_hash: String,
    head: String,
    ended_ms: i64,
    output: Footprint,
}

#[derive(Debug, PartialEq, Eq)]
pub struct FootprintChange<'a> {
    pub previous_head: &'a str,
    pub previous_bytes: u64,
    pub previous_files: usize,
    pub bytes: i64,
    pub files: i64,
    pub manifest_changed: bool,
}

fn full_hash(value: &str) -> bool {
    value.len() == 64 && valid_sha(value) && value.bytes().any(|b| b != b'0')
}

fn measured(value: &Footprint) -> bool {
    (1..=HASH_LIMIT).contains(&value.bytes)
        && (1..=ENTRY_LIMIT).contains(&value.files)
        && value.sha256.as_deref().is_some_and(full_hash)
}

impl Previous {
    fn record(row: &Receipt) -> Option<Self> {
        if row.runner
            || row.outcome != Outcome::Succeeded
            || row.errors != Some(0)
            || row.started_ms <= 0
        {
            return None;
        }
        let (start, end) = (row.start.as_ref()?, row.end.as_ref()?);
        let path_hash = row.path_hash.as_deref()?;
        let head = row.head()?;
        let output = row.output.as_ref()?;
        if !start.clean
            || !end.clean
            || start.head != end.head
            || start.checkout != end.checkout
            || head.bytes().all(|b| b == b'0')
            || !full_hash(&start.checkout)
            || !full_hash(path_hash)
            || !measured(output)
        {
            return None;
        }
        Some(Self {
            target: row.target,
            development: row.development,
            integration: row.integration,
            checkout: start.checkout.clone(),
            path_hash: path_hash.to_owned(),
            head: head.to_owned(),
            ended_ms: row
                .started_ms
                .checked_add(i64::try_from(row.elapsed_ms?).ok()?)?,
            output: output.clone(),
        })
    }

    pub(super) fn comparable(&self, row: &Receipt) -> bool {
        let Some(now) = Self::record(row) else {
            return false;
        };
        // The manifest encoding includes each path, size and byte.
        let consistent = self.output.sha256 != now.output.sha256 || self.output == now.output;
        self.target == now.target
            && self.development == now.development
            && self.integration == now.integration
            && self.checkout == now.checkout
            && self.path_hash == now.path_hash
            && valid_sha(&self.head)
            && self.head.bytes().any(|b| b != b'0')
            && (1..=row.started_ms).contains(&self.ended_ms)
            && measured(&self.output)
            && consistent
    }
}

impl Receipt {
    /// Compare recorded output, never Unity's uncorrelated report size. Dirty,
    /// moved, unverified and nonlocal outputs never inherit a green comparison.
    pub fn footprint_change(&self, evidence: Evidence) -> Option<FootprintChange<'_>> {
        if evidence != Evidence::Matched {
            return None;
        }
        let old = self.previous.as_ref().filter(|old| old.comparable(self))?;
        let new = self.output.as_ref()?;
        Some(FootprintChange {
            previous_head: &old.head,
            previous_bytes: old.output.bytes,
            previous_files: old.output.files,
            bytes: i64::try_from(new.bytes).ok()? - i64::try_from(old.output.bytes).ok()?,
            files: i64::try_from(new.files).ok()? - i64::try_from(old.output.files).ok()?,
            manifest_changed: new.sha256 != old.output.sha256,
        })
    }
}

// Acquire the writer before reading the previous row. The replacement and
// baseline selection must not straddle another desktop's queued attempt.
pub(super) fn replace(db: &Db, row: &Receipt) -> Result<(String, Option<Previous>)> {
    let initial = serde_json::to_string(row)?;
    let key = row.key();
    let prior = db.with(|c| {
        let tx = Transaction::new_unchecked(c, TransactionBehavior::Immediate)?;
        let prior: Option<Vec<u8>> = tx
            .query_row(
                "SELECT CAST(value AS BLOB) FROM meta WHERE key=?1 AND length(CAST(value AS BLOB))<8192",
                [&key],
                |r| r.get(0),
            )
            .optional()?;
        tx.execute(
            "INSERT INTO meta(key,value) VALUES(?1,?2) ON CONFLICT(key) DO UPDATE SET value=excluded.value",
            [&key, &initial],
        )?;
        tx.commit()?;
        Ok(prior)
    })?;
    let baseline = prior
        .and_then(|bytes| serde_json::from_slice::<Receipt>(&bytes).ok())
        .and_then(|row| Previous::record(&row));
    Ok((initial, baseline))
}

#[cfg(test)]
mod tests;
