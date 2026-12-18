//! Keep custody of the Editor child when the desktop exits during a hosted check.
use super::recovery::{self, StopWitness};
use anyhow::{bail, ensure, Context, Result};
use serde::{Deserialize, Serialize};
use std::{
    ffi::OsString,
    fmt,
    path::{Path, PathBuf},
    process::{ExitStatus, Stdio},
};
use tokio::{
    io::{AsyncBufRead, AsyncBufReadExt, AsyncWrite, AsyncWriteExt, BufReader, Lines},
    process::{Child, ChildStdin, ChildStdout, Command},
};

pub const HOSTED_UNITY_GUARDIAN_ARG: &str = "--mags-hosted-unity-guardian";

#[derive(Deserialize, Serialize)]
struct EditorCommand {
    program: OsString,
    args: Vec<OsString>,
    cwd: PathBuf,
    env: Vec<(OsString, Option<OsString>)>,
}

#[derive(Deserialize, Serialize)]
pub(in crate::engine::verification) struct EditorExit {
    success: bool,
    code: Option<i32>,
}

impl EditorExit {
    pub fn success(&self) -> bool {
        self.success
    }
    pub fn code(&self) -> Option<i32> {
        self.code
    }
}

impl From<ExitStatus> for EditorExit {
    fn from(status: ExitStatus) -> Self {
        Self {
            success: status.success(),
            code: status.code(),
        }
    }
}

impl fmt::Display for EditorExit {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.code {
            Some(code) => write!(f, "exit code {code}"),
            None => f.write_str("terminated without an exit code"),
        }
    }
}

pub(in crate::engine::verification) struct Guardian {
    process: Child,
    input: Option<ChildStdin>,
    output: Lines<BufReader<ChildStdout>>,
}

async fn send(writer: &mut (impl AsyncWrite + Unpin), value: &impl Serialize) -> Result<()> {
    let mut bytes = serde_json::to_vec(value)?;
    ensure!(
        bytes.len() <= 128 * 1024,
        "Hosted Unity guardian command is too large"
    );
    bytes.push(b'\n');
    writer.write_all(&bytes).await?;
    writer.flush().await?;
    Ok(())
}

pub async fn run_hosted_unity_guardian() -> Result<()> {
    let mut input = BufReader::new(tokio::io::stdin()).lines();
    let first = input
        .next_line()
        .await?
        .context("Missing hosted Unity stop witness")?;
    ensure!(
        first.len() <= 8192,
        "Hosted Unity stop witness is too large"
    );
    let witness: StopWitness = serde_json::from_str(&first)?;
    let root = recovery::directory(witness.account, witness.project)?;
    run(witness, &root, input, tokio::io::stdout()).await
}

async fn run(
    witness: StopWitness,
    root: &Path,
    mut input: Lines<impl AsyncBufRead + Unpin>,
    mut output: impl AsyncWrite + Unpin,
) -> Result<()> {
    while let Some(line) = input.next_line().await? {
        ensure!(
            line.len() <= 128 * 1024,
            "Hosted Unity guardian command is too large"
        );
        let request: EditorCommand = serde_json::from_str(&line)?;
        let mut command = studio_proc::tokio_command(request.program);
        command
            .args(request.args)
            .current_dir(request.cwd)
            .kill_on_drop(true)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        for (name, value) in request.env {
            match value {
                Some(value) => {
                    command.env(name, value);
                }
                None => {
                    command.env_remove(name);
                }
            }
        }
        let result = match command.spawn() {
            Ok(mut child) => {
                tokio::select! {
                    biased;
                    message = input.next_line() => {
                        child.kill().await.context("Could not reap the hosted Unity Editor")?;
                        witness.publish(root)?;
                        ensure!(message?.is_none(), "Received another command while Unity was running");
                        return Ok(());
                    }
                    status = child.wait() => Ok(EditorExit::from(status?)),
                }
            }
            Err(error) => Err(error.to_string()),
        };
        if send(&mut output, &result).await.is_err() {
            // The reader is gone. The last launch either failed or the Editor was reaped.
            return witness.publish(root);
        }
    }
    witness.publish(root)
}

impl Guardian {
    pub(super) async fn spawn(witness: StopWitness) -> Result<Self> {
        // Closing this pipe, including on desktop SIGKILL, transfers cleanup to the guardian.
        let mut process = studio_proc::tokio_command(std::env::current_exe()?)
            .arg(HOSTED_UNITY_GUARDIAN_ARG)
            .kill_on_drop(false)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()?;
        let mut input = process
            .stdin
            .take()
            .context("Missing hosted guardian input")?;
        let output = BufReader::new(
            process
                .stdout
                .take()
                .context("Missing hosted guardian output")?,
        )
        .lines();
        send(&mut input, &witness).await?;
        Ok(Self {
            process,
            input: Some(input),
            output,
        })
    }

    pub async fn start(&mut self, command: &Command) -> Result<()> {
        let command = command.as_std();
        let request = EditorCommand {
            program: command.get_program().into(),
            args: command.get_args().map(OsString::from).collect(),
            cwd: command
                .get_current_dir()
                .context("Missing isolated Unity project")?
                .to_owned(),
            env: command
                .get_envs()
                .map(|(name, value)| (name.into(), value.map(OsString::from)))
                .collect(),
        };
        send(
            self.input
                .as_mut()
                .context("Hosted Unity guardian is closed")?,
            &request,
        )
        .await
    }

    pub async fn wait(&mut self) -> Result<EditorExit> {
        let line = self
            .output
            .next_line()
            .await?
            .context("Hosted Unity guardian exited without an Editor result")?;
        let result: Result<EditorExit, String> = serde_json::from_str(&line)?;
        result.map_err(|error| anyhow::anyhow!("Could not start the hosted Unity Editor: {error}"))
    }

    pub async fn close(&mut self) -> Result<()> {
        drop(self.input.take());
        if !self.process.wait().await?.success() {
            bail!("Hosted Unity guardian could not confirm Editor termination");
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::verification::hosted::{CandidateLease, VerifierKey};
    use std::time::Duration;
    use uuid::Uuid;

    #[test]
    fn editor_process() -> Result<()> {
        let Some(marker) = std::env::var_os("MAGS_GUARDIAN_TEST_EDITOR_MARKER") else {
            return Ok(());
        };
        std::fs::write(marker, std::process::id().to_string())?;
        std::thread::sleep(Duration::from_secs(60));
        bail!("Fixture Editor should have been stopped");
    }

    #[tokio::test]
    async fn abandoned_editor_is_reaped_before_the_witness_is_published() -> Result<()> {
        let scratch = tempfile::tempdir()?;
        let lease: CandidateLease = serde_json::from_value(serde_json::json!({
            "candidate": "a".repeat(64), "commit": "b".repeat(40), "generation": 7,
            "fence": "c".repeat(64), "scratch": 1, "checks": {},
        }))?;
        let request = Uuid::new_v4();
        let signing_key = [7u8; 32];
        let read_key = |_: Uuid| {
            VerifierKey::from_record(&[1u64.to_be_bytes().as_slice(), &signing_key].concat()).ok()
        };
        let root = scratch.path().join("journal");
        let record = recovery::Record::begin(request, Uuid::new_v4(), "fixture".into(), &lease)?;
        record.write(&root, &signing_key, false)?;
        let witness = record.witness(Uuid::new_v4(), Uuid::new_v4(), &signing_key)?;
        let marker = scratch.path().join("editor-pid");
        let (pipe, mut desktop) = tokio::io::duplex(8192);
        let (input, output) = tokio::io::split(pipe);
        let guardian_root = root.clone();
        let guardian = tokio::spawn(async move {
            run(
                witness,
                &guardian_root,
                BufReader::new(input).lines(),
                output,
            )
            .await
        });
        send(
            &mut desktop,
            &EditorCommand {
                program: std::env::current_exe()?.into(),
                args: vec![
                    "--exact".into(),
                    "engine::verification::hosted::guardian::tests::editor_process".into(),
                ],
                cwd: scratch.path().to_owned(),
                env: vec![(
                    "MAGS_GUARDIAN_TEST_EDITOR_MARKER".into(),
                    Some(marker.clone().into()),
                )],
            },
        )
        .await?;
        tokio::time::timeout(Duration::from_secs(10), async {
            while !marker.exists() {
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await
        .context("Fixture Editor did not launch")?;
        assert!(recovery::stopped_records(&root, read_key).is_empty());
        drop(desktop);
        tokio::time::timeout(Duration::from_secs(10), guardian).await???;
        let stopped = recovery::stopped_records(&root, read_key);
        assert_eq!(stopped.len(), 1);
        assert_eq!(stopped[0].0.request, request);
        assert_eq!(stopped[0].0.generation, lease.generation);
        recovery::forget(&root, request);
        assert!(recovery::stopped_records(&root, read_key).is_empty());
        Ok(())
    }
}
