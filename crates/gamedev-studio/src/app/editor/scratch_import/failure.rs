use std::{
    fs::{self, File},
    io::{self, Read, Seek, SeekFrom},
    path::Path,
};

pub(in crate::app::editor) const STORAGE_FULL_MESSAGE: &str =
    "The Unity import check ran out of disk space. Free space and run the check again.";
const LOG_TAIL_BYTES: u64 = 128 * 1024;
const LMDB_STORAGE_FULL: &[u8] = b"No space left on device [28]";

#[derive(Debug)]
struct ImportDiskFull;

impl std::fmt::Display for ImportDiskFull {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(STORAGE_FULL_MESSAGE)
    }
}

pub(in crate::app::editor) fn is_storage_full(error: &anyhow::Error) -> bool {
    error.is::<ImportDiskFull>()
        || error.chain().any(|cause| {
            cause
                .downcast_ref::<io::Error>()
                .is_some_and(|io| io.kind() == io::ErrorKind::StorageFull)
        })
}

pub(super) fn classify(error: anyhow::Error, scratch: &Path) -> anyhow::Error {
    if batch_log_reports_full(scratch).unwrap_or(false) {
        return error.context(ImportDiskFull);
    }
    error
}

fn batch_log_reports_full(scratch: &Path) -> io::Result<bool> {
    // Read the private batch log before the scratch project is removed.
    // The isolated import writes one log and the result never includes its contents.
    let entries = fs::read_dir(scratch.join(".gamedev-studio").join("batch"))?;
    for entry in entries {
        let entry = entry?;
        let path = entry.path();
        let log_name = path.extension().is_some_and(|ext| ext == "log")
            && path
                .file_stem()
                .and_then(|stem| stem.to_str())
                .is_some_and(|stem| uuid::Uuid::parse_str(stem).is_ok());
        if !log_name || !entry.file_type()?.is_file() {
            continue;
        }
        let mut file = File::open(path)?;
        let length = file.metadata()?.len();
        file.seek(SeekFrom::Start(length.saturating_sub(LOG_TAIL_BYTES)))?;
        let mut tail = Vec::new();
        file.take(LOG_TAIL_BYTES).read_to_end(&mut tail)?;
        return Ok(tail
            .windows(LMDB_STORAGE_FULL.len())
            .any(|window| window == LMDB_STORAGE_FULL));
    }
    Ok(false)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reports_scratch_storage_failure_without_forwarding_log_text() {
        let scratch = tempfile::tempdir().unwrap();
        let batch = scratch.path().join(".gamedev-studio/batch");
        fs::create_dir_all(&batch).unwrap();
        let log = batch.join("018ec1b4-c70f-7dd7-ba48-f09fa63e69e0.log");
        fs::write(batch.join("unrelated.log"), LMDB_STORAGE_FULL).unwrap();
        fs::write(&log, "Unity import failed for a different reason").unwrap();
        let error = || anyhow::anyhow!("missing Unity reply");
        assert!(!is_storage_full(&classify(error(), scratch.path())));

        let mut data = vec![b' '; LOG_TAIL_BYTES as usize + 64];
        data[..LMDB_STORAGE_FULL.len()].copy_from_slice(LMDB_STORAGE_FULL);
        fs::write(&log, &data).unwrap();
        assert!(!is_storage_full(&classify(error(), scratch.path())));

        data.extend_from_slice(b"LMDB_Transaction: failed writing a private path: ");
        data.extend_from_slice(LMDB_STORAGE_FULL);
        fs::write(log, data).unwrap();
        let failure = classify(error(), scratch.path());
        assert!(is_storage_full(&failure));
        assert_eq!(failure.to_string(), STORAGE_FULL_MESSAGE);
        assert!(!format!("{failure:#}").contains("private path"));

        let local_error = anyhow::Error::from(io::Error::from(io::ErrorKind::StorageFull))
            .context("creating temporary input");
        assert!(is_storage_full(&local_error));
    }
}
