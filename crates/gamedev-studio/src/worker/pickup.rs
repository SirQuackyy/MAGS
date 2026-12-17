//! One reviewed, foreground-initiated offer. The verified helper owns its
//! browser login, Codex login, claim and receipt. No credential enters this UI.
use serde::{Deserialize, Serialize};
use std::{
    fmt,
    io::{BufRead, BufReader, Read, Write},
    ops::ControlFlow::{self, Break, Continue},
    process::{Child, Command, Stdio},
    sync::{mpsc, Arc, Mutex},
    thread,
    time::{Duration, Instant},
};

const MAX_LINE: usize = 100 * 1024;

#[derive(Clone, PartialEq, Eq)]
pub enum State {
    SigningIn,
    CodexLogin,
    Waiting,
    Offer {
        job_id: String,
        generation: u64,
        retry_after_generation: Option<u64>,
        model: String,
        input: String,
    },
    Running,
    Completed,
    Retained,
    Declined,
    Expired,
    Failed,
    Unconfirmed,
}

impl fmt::Debug for State {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::SigningIn => "SigningIn",
            Self::CodexLogin => "CodexLogin",
            Self::Waiting => "Waiting",
            Self::Offer { .. } => "Offer(<redacted>)",
            Self::Running => "Running",
            Self::Completed => "Completed",
            Self::Retained => "Retained",
            Self::Declined => "Declined",
            Self::Expired => "Expired",
            Self::Failed => "Failed",
            Self::Unconfirmed => "Unconfirmed",
        })
    }
}

#[derive(Deserialize)]
#[serde(tag = "event", rename_all = "kebab-case", deny_unknown_fields)]
enum Event {
    SigningIn {},
    CodexLogin {},
    Waiting {},
    Offer {
        #[serde(rename = "jobId")]
        job_id: String,
        generation: u64,
        #[serde(
            default,
            rename = "retryAfterGeneration",
            deserialize_with = "retry_marker"
        )]
        retry_after_generation: Option<u64>,
        model: String,
        input: String,
    },
    Running {},
    Completed {},
    Retained {},
    Declined {},
    Expired {},
    Failed {},
    Unconfirmed {},
}

// Only an omitted field is a first attempt. A present null or malformed
// marker must not silently remove the duplicate-execution warning.
fn retry_marker<'de, D: serde::Deserializer<'de>>(de: D) -> Result<Option<u64>, D::Error> {
    u64::deserialize(de).map(Some)
}

#[derive(Serialize)]
struct Decision {
    #[serde(rename = "jobId")]
    job_id: String,
    generation: u64,
    accept: bool,
    #[serde(
        rename = "compareAfterTakeover",
        skip_serializing_if = "Option::is_none"
    )]
    compare_after_takeover: Option<bool>,
}

struct View {
    state: State,
    decision: Option<Decision>,
    closed: bool,
    finished: bool,
}

pub struct Session(Arc<Mutex<View>>);

impl Session {
    pub fn start(owner: String, project: String) -> Self {
        Self::launch(owner, project, super::adapter::pickup_command)
    }

    fn launch(
        owner: String,
        project: String,
        build: impl FnOnce() -> anyhow::Result<Command> + Send + 'static,
    ) -> Self {
        let view = Arc::new(Mutex::new(View {
            state: State::SigningIn,
            decision: None,
            closed: false,
            finished: false,
        }));
        let shared = view.clone();
        let spawned = thread::Builder::new()
            .name("mags-pickup".into())
            .spawn(move || {
                let result = if canonical_id(&owner) && canonical_id(&project) {
                    build()
                        .ok()
                        .and_then(|mut cmd| {
                            if shared.lock().ok()?.closed {
                                return None;
                            }
                            cmd.stdin(Stdio::piped())
                                .stdout(Stdio::piped())
                                .stderr(Stdio::null())
                                .spawn()
                                .ok()
                        })
                        .map(|child| drive(child, owner, project, &shared))
                } else {
                    None
                };
                if let Ok(mut v) = shared.lock() {
                    v.state = result.unwrap_or(State::Failed);
                    v.finished = true;
                }
            });
        if spawned.is_err() {
            let mut v = view.lock().unwrap();
            v.state = State::Failed;
            v.finished = true;
        }
        Self(view)
    }

    pub fn state(&self) -> State {
        self.0
            .lock()
            .map(|v| v.state.clone())
            .unwrap_or(State::Failed)
    }

    pub fn finished(&self) -> bool {
        self.0.lock().map_or(true, |v| v.finished)
    }

    // The UI never writes to a subprocess pipe. Take the offer out of view
    // under the same lock that reserves the single permitted response.
    pub fn decide(&self, job_id: &str, generation: u64, accept: bool) -> bool {
        self.answer(job_id, generation, accept, false)
    }

    pub fn accept_with_comparison(&self, job_id: &str, generation: u64) -> bool {
        self.answer(job_id, generation, true, true)
    }

    fn answer(&self, job_id: &str, generation: u64, accept: bool, compare: bool) -> bool {
        let Ok(mut v) = self.0.lock() else {
            return false;
        };
        if v.closed
            || v.finished
            || v.decision.is_some()
            || !matches!(&v.state,State::Offer{job_id:id,generation:g,..} if id==job_id && *g==generation)
        {
            return false;
        }
        v.decision = Some(Decision {
            job_id: job_id.into(),
            generation,
            accept,
            compare_after_takeover: (accept && compare).then_some(true),
        });
        v.state = State::Waiting;
        true
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        if let Ok(mut v) = self.0.lock() {
            v.closed = true;
        }
    }
}

fn canonical_id(value: &str) -> bool {
    value.len() == 36 && uuid::Uuid::parse_str(value).is_ok_and(|v| v.to_string() == value)
}

fn valid_model(value: &str) -> bool {
    value.len() <= 128
        && value
            .as_bytes()
            .first()
            .is_some_and(u8::is_ascii_alphanumeric)
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"_.:-".contains(&b))
}

fn receive(reader: &mut impl BufRead) -> Option<Event> {
    let mut line = Vec::new();
    // Bound allocation even if the pipe never supplies a newline.
    reader
        .take((MAX_LINE + 1) as u64)
        .read_until(b'\n', &mut line)
        .ok()?;
    if line.len() > MAX_LINE || line.last() != Some(&b'\n') {
        return None;
    }
    serde_json::from_slice(&line).ok()
}

fn send(writer: &mut impl Write, message: &impl Serialize) -> bool {
    let Ok(mut bytes) = serde_json::to_vec(message) else {
        return false;
    };
    bytes.push(b'\n');
    bytes.len() <= 1024 && writer.write_all(&bytes).is_ok() && writer.flush().is_ok()
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Phase {
    Start,
    Login,
    Codex,
    Waiting,
    Offer,
    Accept,
    Decline,
    Running,
}

impl Phase {
    fn lost(self) -> State {
        if matches!(self, Self::Accept | Self::Running) {
            State::Unconfirmed
        } else {
            State::Failed
        }
    }

    fn apply(&mut self, event: Event) -> ControlFlow<State, State> {
        let (next, state) = match (*self, event) {
            (Self::Start, Event::SigningIn {}) => (Self::Login, State::SigningIn),
            (Self::Login, Event::CodexLogin {}) => (Self::Codex, State::CodexLogin),
            (Self::Codex, Event::Waiting {}) => (Self::Waiting, State::Waiting),
            (
                Self::Waiting,
                Event::Offer {
                    job_id,
                    generation,
                    retry_after_generation,
                    model,
                    input,
                },
            ) if canonical_id(&job_id)
                && (1..=9_007_199_254_740_991).contains(&generation)
                && retry_after_generation.is_none_or(|old| (1..generation).contains(&old))
                && valid_model(&model)
                && !input.is_empty()
                && input.chars().count() <= 16_000 =>
            {
                (
                    Self::Offer,
                    State::Offer {
                        job_id,
                        generation,
                        retry_after_generation,
                        model,
                        input,
                    },
                )
            }
            (Self::Accept, Event::Running {}) => (Self::Running, State::Running),
            (Self::Running, Event::Completed {}) => return Break(State::Completed),
            (Self::Running, Event::Retained {}) => return Break(State::Retained),
            (Self::Decline, Event::Declined {}) => return Break(State::Declined),
            (Self::Waiting | Self::Accept | Self::Running, Event::Unconfirmed {}) => {
                return Break(State::Unconfirmed);
            }
            (Self::Accept | Self::Running, Event::Expired {} | Event::Failed {}) => {
                return Break(State::Unconfirmed)
            }
            (_, Event::Expired {}) => return Break(State::Expired),
            (_, Event::Failed {}) => return Break(State::Failed),
            _ => return Break(self.lost()),
        };
        *self = next;
        Continue(state)
    }
}

fn drive(mut child: Child, owner: String, project: String, view: &Arc<Mutex<View>>) -> State {
    let mut phase = Phase::Start;
    let mut allow_retained = false;
    let result = (|| {
        let mut input = child.stdin.take()?;
        let mut output = BufReader::new(child.stdout.take()?);
        let (tx, rx) = mpsc::sync_channel(2);
        thread::Builder::new()
            .name("mags-pickup-reader".into())
            .spawn(move || {
                while let Some(event) = receive(&mut output) {
                    if tx.send(event).is_err() {
                        break;
                    }
                }
            })
            .ok()?;
        if !send(
            &mut input,
            &serde_json::json!({"owner":owner,"project":project}),
        ) {
            return None;
        }
        loop {
            let (closed, decision) = {
                let mut v = view.lock().ok()?;
                (v.closed, v.decision.take())
            };
            if let Some(answer) = decision {
                if phase != Phase::Offer {
                    return None;
                }
                allow_retained = answer.accept && answer.compare_after_takeover == Some(true);
                phase = if answer.accept {
                    Phase::Accept
                } else {
                    Phase::Decline
                };
                if !send(&mut input, &answer) {
                    return None;
                }
            }
            // Dropping the view cancels login and unapproved offers by EOF.
            // Once answered, keep the pipe alive through the final receipt.
            if closed && !matches!(phase, Phase::Accept | Phase::Decline | Phase::Running) {
                return None;
            }
            match rx.recv_timeout(Duration::from_millis(50)) {
                Ok(Event::Retained {}) if !allow_retained => return None,
                Ok(event) => match phase.apply(event) {
                    Continue(state) => view.lock().ok()?.state = state,
                    Break(terminal) => return Some(terminal),
                },
                Err(mpsc::RecvTimeoutError::Timeout) => continue,
                Err(mpsc::RecvTimeoutError::Disconnected) => return None,
            }
        }
    })()
    .unwrap_or_else(|| phase.lost());
    // stdin has closed. Allow the helper to release registration and remove
    // its temporary workspace. Do not terminate an accepted operation.
    // Publish terminal state and finished together when the child has been
    // reaped. Otherwise the UI can render a terminal state with no way to
    // start another session and receive no subsequent state-change event.
    let until = Instant::now() + Duration::from_secs(5);
    while child.try_wait().is_ok_and(|s| s.is_none()) {
        if Instant::now() >= until {
            if matches!(phase, Phase::Accept | Phase::Running) {
                // The outcome is already recorded or explicitly unconfirmed.
                // Reap without blocking the UI on a lingering helper.
                let _ = thread::Builder::new()
                    .name("mags-pickup-cleanup".into())
                    .spawn(move || {
                        let _ = child.wait();
                    });
                break;
            }
            let _ = child.kill();
            let _ = child.wait();
            break;
        }
        thread::sleep(Duration::from_millis(25));
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    const ACCOUNT: &str = "aaaaaaaa-1111-2222-3333-444444444444";
    const PROJECT: &str = "bbbbbbbb-1111-2222-3333-444444444444";
    const JOB: &str = "cccccccc-1111-2222-3333-444444444444";

    // Only an isolated Python process and fabricated IDs. The child never
    // imports the packaged helper, opens a browser or starts Codex.
    const FIXTURE: &str = r#"
import json, os, sys, threading
from pathlib import Path
def emit(event, **kw):
    print(json.dumps(dict(event=event, **kw)), flush=True)
mode = sys.argv[1]
assert json.loads(sys.stdin.readline()) == {
    "owner":"aaaaaaaa-1111-2222-3333-444444444444",
    "project":"bbbbbbbb-1111-2222-3333-444444444444"}
emit("signing-in")
emit("codex-login")
emit("waiting")
if mode == "oversize":
    print("x" * (101 * 1024), flush=True)
    sys.exit(1)
if mode == "premature":
    emit("running")
    sys.exit(1)
if mode == "expire":
    emit("expired")
    sys.exit(0)
job = "cccccccc-1111-2222-3333-444444444444"
emit("offer",jobId=job,generation=7,model="private-model",input="private\nrequest")
response=sys.stdin.readline()
if mode == "cancel":
    assert response==""
    Path("cancelled").write_text("EOF")
    sys.exit(0)
decision = {"jobId":job,"generation":7,"accept":mode != "decline"}
if mode in ("compare", "normal-win", "premature-retain"):
    decision["compareAfterTakeover"] = True
assert json.loads(response)==decision
if mode == "premature-retain":
    emit("retained")
    sys.exit(0)
if mode == "decline":
    emit("declined")
    sys.exit(0)
emit("running")
if mode in ("compare", "unexpected-retain"):
    emit("retained")
    sys.exit(0)
if mode == "lost":
    sys.exit(1)
if mode == "detach":
    eof=threading.Event()
    def watch():
        os.read(0,1)
        eof.set()
    threading.Thread(target=watch,daemon=True).start()
    assert not eof.wait(0.5)
    Path("receipt").write_text("saved")
emit("completed")
"#;

    fn fixture(mode: &'static str) -> (tempfile::TempDir, Session) {
        let dir = tempfile::tempdir().unwrap();
        let work = dir.path().to_owned();
        let session = Session::launch(ACCOUNT.into(), PROJECT.into(), move || {
            let mut cmd =
                studio_proc::std_command(if cfg!(windows) { "python" } else { "python3" });
            cmd.args(["-I", "-u", "-c", FIXTURE, mode])
                .current_dir(work);
            Ok(cmd)
        });
        (dir, session)
    }

    fn until(mut ok: impl FnMut() -> bool) {
        let start = Instant::now();
        while !ok() {
            assert!(
                start.elapsed() < Duration::from_secs(12),
                "fixture did not settle"
            );
            thread::sleep(Duration::from_millis(10));
        }
    }

    fn offer(session: &Session) {
        until(|| matches!(session.state(), State::Offer { .. }) || session.finished());
        assert!(
            matches!(session.state(),State::Offer{generation:7,model,input,..}
            if model=="private-model" && input=="private\nrequest")
        );
        assert_eq!(format!("{:?}", session.state()), "Offer(<redacted>)");
    }

    #[test]
    fn prior_execution_requires_a_valid_generation_and_stays_redacted() {
        let mut line = serde_json::json!({"event":"offer","jobId":JOB,"generation":4,
            "model":"default","input":"private answer","retryAfterGeneration":2});
        let valid = serde_json::from_value::<Event>(line.clone()).unwrap();
        assert!(matches!(
            Phase::Waiting.apply(valid),
            Continue(State::Offer {
                retry_after_generation: Some(2),
                ..
            })
        ));
        for bad in [
            serde_json::json!(null),
            serde_json::json!(true),
            serde_json::json!(0),
            serde_json::json!(4),
            serde_json::json!(5),
        ] {
            line["retryAfterGeneration"] = bad;
            if let Ok(event) = serde_json::from_value::<Event>(line.clone()) {
                assert_eq!(Phase::Waiting.apply(event), Break(State::Failed));
            }
        }
        assert_eq!(
            Phase::Waiting.apply(Event::Unconfirmed {}),
            Break(State::Unconfirmed)
        );
        assert_eq!(
            Phase::Running.apply(Event::Failed {}),
            Break(State::Unconfirmed)
        );
    }

    #[test]
    fn exact_offer_responds_once_and_only_a_receipt_completes() {
        for (mode, accept, state) in [
            ("complete", true, State::Completed),
            ("decline", false, State::Declined),
            ("lost", true, State::Unconfirmed),
        ] {
            let (_dir, session) = fixture(mode);
            offer(&session);
            assert!(!session.decide(ACCOUNT, 7, true));
            assert!(!session.decide(JOB, 8, true));
            assert!(session.decide(JOB, 7, accept));
            assert!(!session.decide(JOB, 7, !accept));
            until(|| session.finished());
            assert_eq!(session.state(), state);
            assert!(!session.decide(JOB, 7, true));
        }
    }

    #[test]
    fn comparison_consent_is_one_exact_offer_and_retention_never_means_completion() {
        for (mode, opt_in, state) in [
            ("compare", true, State::Retained),
            ("unexpected-retain", false, State::Unconfirmed),
            ("premature-retain", true, State::Unconfirmed),
            ("normal-win", true, State::Completed),
            ("complete", false, State::Completed),
        ] {
            let (_dir, session) = fixture(mode);
            offer(&session);
            assert!(!session.accept_with_comparison(ACCOUNT, 7));
            assert!(!session.accept_with_comparison(JOB, 8));
            if opt_in {
                assert!(session.accept_with_comparison(JOB, 7));
            } else {
                assert!(session.decide(JOB, 7, true));
            }
            assert!(!session.accept_with_comparison(JOB, 7));
            assert!(!session.decide(JOB, 7, false));
            until(|| session.finished());
            assert_eq!(session.state(), state);
        }
        assert!(serde_json::from_str::<Event>(r#"{"event":"retained","text":"private"}"#).is_err());
    }

    #[test]
    fn dropping_an_unanswered_session_closes_its_pipe_but_running_work_keeps_it() {
        let (dir, session) = fixture("cancel");
        offer(&session);
        drop(session);
        until(|| dir.path().join("cancelled").is_file());
        let (dir, session) = fixture("detach");
        offer(&session);
        assert!(session.decide(JOB, 7, true));
        until(|| session.state() == State::Running || session.finished());
        drop(session);
        until(|| dir.path().join("receipt").is_file());
    }

    #[test]
    fn protocol_errors_expiry_and_invalid_identity_never_approve() {
        for (mode, state) in [
            ("oversize", State::Failed),
            ("premature", State::Failed),
            ("expire", State::Expired),
        ] {
            let (_dir, session) = fixture(mode);
            until(|| session.finished());
            assert_eq!(session.state(), state);
            assert!(!session.decide(JOB, 7, true));
        }
        let invalid = Session::launch(ACCOUNT.to_uppercase(), PROJECT.into(), || {
            panic!("unexpected launch")
        });
        until(|| invalid.finished());
        assert_eq!(invalid.state(), State::Failed);
    }

    #[test]
    fn malformed_or_unbounded_wire_data_is_rejected() {
        for line in [
            b"{\"event\":\"waiting\",\"token\":\"secret\"}\n".as_slice(),
            b"{\"event\":\"waiting\"}",
            b"{\"event\":\"waiting\",\"event\":\"completed\"}\n",
        ] {
            assert!(receive(&mut line.as_ref()).is_none());
        }
        for (id, generation, model, input) in [
            (JOB, 0, "default", "some".into()),
            (JOB, 9_007_199_254_740_992, "default", "some".into()),
            ("relative", 1, "default", "some".into()),
            (JOB, 1, "--arg", "some".into()),
            (JOB, 1, "default", "".into()),
            (JOB, 1, "default", "x".repeat(16_001)),
        ] {
            let mut phase = Phase::Waiting;
            assert_eq!(
                phase.apply(Event::Offer {
                    job_id: id.into(),
                    generation,
                    retry_after_generation: None,
                    model: model.into(),
                    input
                }),
                Break(State::Failed)
            );
        }
    }
}
