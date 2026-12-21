use super::*;
use std::io::{Seek, Write};
use std::process::Stdio;

pub(super) struct ReviewCopy {
    directory: tempfile::TempDir,
    file: PathBuf,
}

impl ReviewCopy {
    pub(super) fn prepare(
        item: &Item,
        original: &Path,
        bytes: u64,
        sha: &str,
        active: impl Fn() -> bool,
    ) -> Result<Self> {
        ensure!(item.extension() == "blend", "Select a Blender file");
        let mut snapshot = verified_snapshot(item, original, bytes, sha, &active)?;
        snapshot.file.rewind()?;
        let directory = tempfile::Builder::new()
            .prefix("mags-blend-review-")
            .tempdir()?;
        // Preserve the asset name in Blender's title without accepting a path from the asset.
        let file = directory
            .path()
            .join(original.file_name().context("Missing asset name")?);
        let mut output = File::create_new(&file)?;
        let mut hash = Sha256::new();
        let mut source = snapshot.file.take(bytes + 1);
        let mut copied = 0;
        let mut block = [0; 65536];
        loop {
            ensure!(active(), "Selection changed");
            let count = source.read(&mut block)?;
            if count == 0 {
                break;
            }
            copied += count as u64;
            ensure!(copied <= bytes, "Output changed while copying");
            output.write_all(&block[..count])?;
            hash.update(&block[..count]);
        }
        let digest: String = hash
            .finalize()
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect();
        ensure!(
            copied == bytes && digest == sha,
            "Output changed while copying"
        );
        output.sync_all()?;
        Ok(Self { directory, file })
    }

    pub(super) fn command(&self, executable: &Path) -> tokio::process::Command {
        let mut command = studio_proc::tokio_command(executable);
        let directory = self.directory.path();
        command
            .current_dir(directory)
            .env("TMPDIR", directory)
            .env("TMP", directory)
            .env("TEMP", directory)
            .env("BLENDER_USER_RESOURCES", directory.join("preferences"))
            .env_remove("BLENDER_USER_CONFIG")
            .env_remove("BLENDER_USER_SCRIPTS")
            .env_remove("BLENDER_USER_EXTENSIONS")
            .env_remove("BLENDER_USER_DATAFILES")
            .arg("--factory-startup")
            .arg("--disable-autoexec")
            .arg(&self.file)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        // The author can keep working in Blender after closing the report.
        command.kill_on_drop(false);
        command
    }
}
