//! Task lease & stall watchdog: detects loops with no progress for longer
//! than the lease (default 3 min) or the same compiler error set repeated
//! twice in a row, and produces a diagnostic nudge.

use regex::Regex;
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
use std::sync::OnceLock;
use std::time::{Duration, Instant};

pub const DEFAULT_LEASE: Duration = Duration::from_secs(180);

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "kebab-case")]
pub enum StallReason {
    NoProgress { idle_secs: u64 },
    RepeatedCompilerError { errors: Vec<String>, times: u32 },
}

impl StallReason {
    pub fn summary(&self) -> String {
        match self {
            StallReason::NoProgress { idle_secs } => format!("no progress for {idle_secs}s"),
            StallReason::RepeatedCompilerError { errors, times } => {
                format!("same compiler error {times}× — {}", errors.first().cloned().unwrap_or_default())
            }
        }
    }

    /// Diagnostic nudge injected into the agent's thread (`turn/steer`).
    pub fn nudge(&self) -> String {
        match self {
            StallReason::NoProgress { idle_secs } => format!(
                "HARNESS WATCHDOG: no observable progress for {idle_secs}s. Stop and state in two sentences what \
                 you are blocked on. If you are waiting on Unity, call unity_scene_graph or unity_live_eval to check \
                 Editor state instead of polling. Then take the smallest next step, or finish the turn with a \
                 BLOCKED summary."
            ),
            StallReason::RepeatedCompilerError { errors, times } => format!(
                "HARNESS WATCHDOG: the identical compiler error has now appeared {times} times:\n{}\n\
                 Your last fix did not change it. Do not retry the same edit. Re-read the referenced file and line, \
                 check the assembly definition references and namespaces with gdd_and_symbol_indexer, then try a \
                 different approach. If two different approaches fail, finish the turn with a BLOCKED summary.",
                errors.iter().map(|e| format!("  - {e}")).collect::<Vec<_>>().join("\n")
            ),
        }
    }
}

fn compiler_error_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    // `Assets/X.cs(12,5): error CS0103: The name 'foo' does not exist`  and bare `error CS1002: ; expected`
    RE.get_or_init(|| Regex::new(r"(?m)(?:([^\s:()]+\.cs)\((\d+),(\d+)\):\s*)?error (CS\d{4}):\s*([^\r\n]+)").unwrap())
}

/// Normalised set of C# compiler errors found in tool/command output.
pub fn extract_compiler_errors(output: &str) -> BTreeSet<String> {
    compiler_error_re()
        .captures_iter(output)
        .map(|c| {
            let file = c.get(1).map(|m| m.as_str().replace('\\', "/")).unwrap_or_default();
            let line = c.get(2).map(|m| m.as_str()).unwrap_or("");
            format!(
                "{}{} {}: {}",
                file,
                if line.is_empty() { String::new() } else { format!("({line})") },
                &c[4],
                c[5].trim()
            )
            .trim()
            .to_owned()
        })
        .collect()
}

#[derive(Debug)]
pub struct Watchdog {
    lease: Duration,
    last_progress: Instant,
    last_errors: BTreeSet<String>,
    repeat: u32,
    nudged: bool,
}

impl Watchdog {
    pub fn new(lease: Duration) -> Self {
        Self { lease, last_progress: Instant::now(), last_errors: BTreeSet::new(), repeat: 0, nudged: false }
    }

    /// Renew the lease (any streamed delta, completed item or tool call).
    pub fn progress(&mut self) {
        self.last_progress = Instant::now();
        self.nudged = false;
    }

    pub fn idle(&self) -> Duration {
        self.last_progress.elapsed()
    }

    /// Feed command / tool output. Returns a stall when the same non-empty
    /// error set is seen twice consecutively.
    pub fn observe_output(&mut self, output: &str) -> Option<StallReason> {
        let errs = extract_compiler_errors(output);
        if errs.is_empty() {
            if output.contains("Build succeeded") || output.contains("0 Error(s)") {
                self.last_errors.clear();
                self.repeat = 0;
            }
            return None;
        }
        if errs == self.last_errors {
            self.repeat += 1;
        } else {
            self.last_errors = errs.clone();
            self.repeat = 1;
        }
        (self.repeat >= 2).then(|| StallReason::RepeatedCompilerError { errors: errs.into_iter().collect(), times: self.repeat })
    }

    /// Lease check; yields at most one NoProgress per idle period.
    pub fn check(&mut self) -> Option<StallReason> {
        let idle = self.last_progress.elapsed();
        if idle >= self.lease && !self.nudged {
            self.nudged = true;
            return Some(StallReason::NoProgress { idle_secs: idle.as_secs() });
        }
        None
    }

    /// True when a nudge was sent and the agent stayed idle for another full lease.
    pub fn expired_after_nudge(&self) -> bool {
        self.nudged && self.last_progress.elapsed() >= self.lease * 2
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn repeated_identical_compiler_error_stalls() {
        let out = "Assets/_Project/Scripts/Dash.cs(12,5): error CS0103: The name 'velocty' does not exist in the current context\n";
        let mut w = Watchdog::new(DEFAULT_LEASE);
        assert_eq!(w.observe_output(out), None);
        let stall = w.observe_output(out).unwrap();
        assert!(matches!(stall, StallReason::RepeatedCompilerError { times: 2, .. }));
        assert!(stall.nudge().contains("CS0103"));
        // different error resets the counter
        assert_eq!(w.observe_output("error CS1002: ; expected"), None);
    }

    #[test]
    fn lease_expiry_fires_once() {
        let mut w = Watchdog::new(Duration::from_millis(10));
        std::thread::sleep(Duration::from_millis(15));
        assert!(matches!(w.check(), Some(StallReason::NoProgress { .. })));
        assert_eq!(w.check(), None);
        w.progress();
        assert_eq!(w.check(), None);
    }

    #[test]
    fn extracts_windows_paths() {
        let e = extract_compiler_errors(r"Assets\Game\A.cs(3,1): error CS0246: The type or namespace name 'Foo' could not be found");
        assert_eq!(e.into_iter().next().unwrap(), "Assets/Game/A.cs(3) CS0246: The type or namespace name 'Foo' could not be found");
    }
}
