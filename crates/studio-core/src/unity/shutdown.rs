//! A bridge reply can precede a hang in Application::CoreShutdown. Keep
//! the slot through a normal exit, but never replay or certify a hung run.
use super::{BridgeResponse, PROTOCOL};
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;
use std::time::{Duration, Instant, SystemTime};

type Stamp = (u64, SystemTime);

fn stamp(path: &Path) -> Option<Stamp> {
    let file = path.symlink_metadata().ok()?;
    file.is_file()
        .then_some((file.len(), file.modified().ok()?))
}

fn in_shutdown(log: &Path) -> bool {
    let Ok(mut file) = std::fs::File::open(log) else {
        return false;
    };
    let Ok(meta) = file.metadata() else {
        return false;
    };
    let mut tail = Vec::new();
    if file
        .seek(SeekFrom::Start(meta.len().saturating_sub(4096)))
        .is_err()
        || file.take(4096).read_to_end(&mut tail).is_err()
    {
        return false;
    }
    let text = String::from_utf8_lossy(&tail);
    let mut lines = text.lines().map(str::trim);
    if !lines.any(|line| line == "Cleanup mono")
        || lines.next() != Some("CodeReloadManager destroyed")
    {
        return false;
    }
    // The IL postprocessor can also emit a paired .NET host shutdown
    // notice. An incomplete notice or any new work resets the watchdog.
    while let Some(line) = lines.next() {
        if line == "info: Microsoft.Hosting.Lifetime[0]" {
            if lines.next() != Some("Application is shutting down...") {
                return false;
            }
        } else if !(line.is_empty()
            || line.starts_with("info: Unity.ILPP.")
            || (line.starts_with("ALC ILPP context ") && line.ends_with(" is unloading")))
        {
            return false;
        }
    }
    true
}

#[derive(Default)]
pub(super) struct Shutdown {
    seen: Option<(Stamp, Stamp, Instant)>,
}

impl Shutdown {
    pub(super) fn stalled(&mut self, log: &Path, response: &Path, id: &str, now: Instant) -> bool {
        let Some((a, b)) = stamp(response).zip(stamp(log)) else {
            self.seen = None;
            return false;
        };
        let since = match self.seen {
            Some((x, y, t)) if (x, y) == (a, b) => t,
            _ => {
                self.seen = Some((a, b, now));
                return false;
            }
        };
        if now.duration_since(since) < Duration::from_secs(90) || !in_shutdown(log) {
            return false;
        }
        // Never treat an unrelated, partial or malformed file as completion.
        std::fs::File::open(response)
            .ok()
            .and_then(|f| {
                serde_json::from_reader::<_, BridgeResponse>(std::io::BufReader::new(f)).ok()
            })
            .is_some_and(|r| r.id == id && r.protocol == PROTOCOL)
            && stamp(response).zip(stamp(log)) == Some((a, b))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn requires_a_matching_reply_and_an_idle_terminal_log() -> anyhow::Result<()> {
        let dir = tempfile::tempdir()?;
        let log = dir.path().join("replay.log");
        let response = dir.path().join("replay.response.json");
        let mut watch = Shutdown::default();
        let start = Instant::now();
        let at = |s| start + Duration::from_secs(s);
        let terminal = "Cleanup mono\r\nCodeReloadManager destroyed\r\ninfo: Unity.ILPP.Runner.PostProcessingAssemblyLoadContext[0]\n      ALC ILPP context 1 is unloading\n";
        std::fs::write(&log, terminal)?;
        assert!(!watch.stalled(&log, &response, "r", at(0)));
        std::fs::write(&response, "{")?;
        assert!(!watch.stalled(&log, &response, "r", at(1)));
        assert!(!watch.stalled(&log, &response, "r", at(200)));
        std::fs::write(
            &response,
            format!(r#"{{"id":"r","protocol":{PROTOCOL},"ok":true}}"#),
        )?;
        assert!(!watch.stalled(&log, &response, "r", at(201)));
        assert!(!watch.stalled(&log, &response, "r", at(290)));
        assert!(!watch.stalled(&log, &response, "other", at(291)));
        assert!(watch.stalled(&log, &response, "r", at(291)));
        std::fs::write(&log, format!("{terminal}Importing assets\n"))?;
        assert!(!watch.stalled(&log, &response, "r", at(300)));
        assert!(!watch.stalled(&log, &response, "r", at(700)));
        std::fs::write(&log, "Cleanup mono\nCodeReloadManager destroyed\n")?;
        assert!(!watch.stalled(&log, &response, "r", at(701)));
        assert!(watch.stalled(&log, &response, "r", at(791)));
        std::fs::remove_file(&response)?;
        assert!(!watch.stalled(&log, &response, "r", at(792)));
        Ok(())
    }
    #[test]
    fn recognizes_brassback_host_shutdown_only_after_a_complete_idle_notice() -> anyhow::Result<()>
    {
        let dir = tempfile::tempdir()?;
        let log = dir.path().join("run.log");
        let response = dir.path().join("run.response.json");
        let mut watch = Shutdown::default();
        let start = Instant::now();
        let at = |s| start + Duration::from_secs(s);
        let prefix =
            "Cleanup mono\nCodeReloadManager destroyed\ninfo: Microsoft.Hosting.Lifetime[0]\n";
        let terminal = format!("{prefix}      Application is shutting down...\ninfo: Unity.ILPP.Runner.PostProcessingAssemblyLoadContext[0]\n      ALC ILPP context 1 is unloading\n");
        std::fs::write(
            &response,
            format!(r#"{{"id":"run","protocol":{PROTOCOL},"ok":true}}"#),
        )?;
        for (i, extra) in [
            "",
            "Application started\n",
            "Application is shutting down...\nImporting assets\n",
        ]
        .into_iter()
        .enumerate()
        {
            std::fs::write(&log, format!("{prefix}{extra}"))?;
            let t = i as u64 * 200;
            assert!(!watch.stalled(&log, &response, "run", at(t)));
            assert!(!watch.stalled(&log, &response, "run", at(t + 120)));
        }
        std::fs::write(&log, terminal)?;
        assert!(!watch.stalled(&log, &response, "run", at(600)));
        assert!(!watch.stalled(&log, &response, "run", at(689)));
        assert!(!watch.stalled(&log, &response, "wrong", at(690)));
        assert!(watch.stalled(&log, &response, "run", at(690)));
        Ok(())
    }

    #[cfg(unix)]
    #[tokio::test]
    #[ignore = "real shutdown grace interval; run with a private XDG_DATA_HOME"]
    async fn stalled_input_replay_releases_the_slot_without_passing_or_replaying(
    ) -> anyhow::Result<()> {
        use crate::unity::{CallOptions, UnityBridge};
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir()?;
        let root = dir.path();
        let script = root.join("Unity");
        std::fs::write(
            &script,
            r#"#!/bin/sh
set -eu
while [ "$#" -gt 0 ]; do
  case "$1" in
    -logFile) log="$2" ;;
    -agentbridgeResponse) response="$2" ;;
    -projectPath) root="$2" ;;
  esac
  shift
done
echo "$$" >> "$root/attempts"
id=$(basename "$response" .response.json)
printf '{"id":"%s","protocol":1,"ok":true,"result":{}}' "$id" > "$response"
if [ -e "$root/recovered" ]; then exit 0; fi
printf 'Cleanup mono\nCodeReloadManager destroyed\ninfo: Microsoft.Hosting.Lifetime[0]\n      Application is shutting down...\ninfo: Unity.ILPP.Runner.PostProcessingAssemblyLoadContext[0]\n      ALC ILPP context 1 is unloading\n' > "$log"
exec sleep 150
"#,
        )?;
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o700))?;
        let bridge = UnityBridge::new(root, Some(script));
        let opts = CallOptions::default();
        let elapsed = Instant::now();
        let err = bridge
            .call_batch("input_replay", serde_json::json!({}), &opts)
            .await
            .unwrap_err();
        assert!(
            err.to_string().contains("stalled in Mono shutdown"),
            "{err}"
        );
        assert!(elapsed.elapsed() >= Duration::from_secs(90));
        assert_eq!(
            std::fs::read_to_string(root.join("attempts"))?
                .lines()
                .count(),
            1
        );
        assert!(std::fs::read_dir(root.join(".gamedev-studio/batch"))?
            .flatten()
            .any(|entry| entry
                .file_name()
                .to_string_lossy()
                .ends_with(".response.json")));
        std::fs::write(root.join("recovered"), "")?;
        assert!(
            tokio::time::timeout(
                Duration::from_secs(10),
                bridge.call_batch("compile", serde_json::json!({}), &opts)
            )
            .await??
            .ok
        );
        Ok(())
    }
}
