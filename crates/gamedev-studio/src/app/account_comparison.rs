//! Private, on-demand projection for a superseded local answer. No private
//! output in the job list, serializable settings, Debug or error messages.
use super::{super::Overview, uuid, Desktop, Record, Value};
use serde::Deserialize;
use uuid::Uuid;

pub const MAX_BYTES: usize = 2_000_000;

#[derive(Clone, PartialEq, Eq)]
pub struct Session {
    owner: String,
    project: String,
    device: String,
    epoch: u64,
}

impl Session {
    // Bind the view to the current registered login seen by the list read.
    // Two different sign-ins to the same account must not share a comparison.
    pub(super) fn from_me(me: &Value, owner: &str, project: &str, epoch: u64) -> Option<Self> {
        if !uuid(owner)
            || !uuid(project)
            || me["accountId"] != owner
            || !me["projects"]
                .as_array()?
                .iter()
                .any(|p| p["projectId"] == project && p["status"] == "READY")
        {
            return None;
        }
        let mut current = me["devices"]
            .as_array()?
            .iter()
            .filter(|d| d["current"] == true);
        let device = current.next()?["id"].as_str()?;
        if !uuid(device) || current.next().is_some() {
            return None;
        }
        Some(Self {
            owner: owner.into(),
            project: project.into(),
            device: device.into(),
            epoch,
        })
    }
}

impl Record {
    pub fn can_compare(&self) -> bool {
        self.mode == "local"
            && self.kind == "codex"
            && uuid(&self.project_id)
            && self.check(&self.project_id).is_ok()
            && self.generation <= 9_007_199_254_740_991
            && self
                .retry_after_generation
                .is_some_and(|g| (1..self.generation).contains(&g))
            && (self.status != "COMPLETE" || self.device.is_some())
    }
}

#[derive(Clone, PartialEq, Eq)]
pub struct Scope {
    session: Session,
    row: Record,
}

impl Scope {
    pub fn current(account: &Overview, row: &Record, epoch: u64) -> Option<Self> {
        let session = account.jobs.comparison_session.as_ref()?;
        if !row.can_compare()
            || !account.signed_in
            || session.epoch != epoch
            || account.owner != session.owner
            || account.selected.as_ref() != Some(&session.project)
            || session.project != row.project_id
            || !account
                .projects
                .iter()
                .any(|p| p.id == session.project && p.status == "READY")
            || !account.jobs.checked
            || account.jobs.pending.is_some()
            || !account.jobs.rows.contains(row)
        {
            return None;
        }
        Some(Self {
            session: session.clone(),
            row: row.clone(),
        })
    }

    pub fn begin(&self, account: &mut Overview, epoch: u64) -> Option<Uuid> {
        if Self::current(account, &self.row, epoch).as_ref() != Some(self)
            || account
                .jobs
                .comparison
                .as_ref()
                .is_some_and(|panel| panel.scope == *self)
        {
            return None;
        }
        let ticket = Uuid::new_v4();
        account.jobs.confirm = None;
        account.jobs.offer = None;
        account.jobs.comparison = Some(Panel {
            ticket,
            scope: self.clone(),
            state: State::Pending,
            pages: [0; 4],
        });
        Some(ticket)
    }

    fn fetch(&self, me: &Value, get: impl FnOnce(&str) -> Option<String>) -> Option<Comparison> {
        let Session {
            owner,
            project,
            epoch,
            ..
        } = &self.session;
        if !self.row.can_compare()
            || &self.row.project_id != project
            || Session::from_me(me, owner, project, *epoch).as_ref() != Some(&self.session)
        {
            return None;
        }
        let raw = get(&format!(
            "projects/{project}/jobs/{}/comparison",
            self.row.job_id
        ))?;
        Comparison::parse(&self.row, &raw)
    }

    #[cfg(any(windows, target_os = "linux", target_os = "macos"))]
    pub fn load(&self) -> Option<Comparison> {
        use super::super::{call_text, epoch};
        let s = &self.session;
        let (access, me) = super::read_session(&s.owner, &s.project, s.epoch).ok()?;
        self.fetch(&me, |path| {
            if epoch() != s.epoch {
                return None;
            }
            let raw = call_text(&access, path, None).ok()?;
            (epoch() == s.epoch).then_some(raw)
        })
    }
    #[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
    pub fn load(&self) -> Option<Comparison> {
        None
    }
}

pub struct Panel {
    pub ticket: Uuid,
    pub scope: Scope,
    pub state: State,
    pub pages: [usize; 4],
}
pub enum State {
    Pending,
    Unavailable,
    Loaded(Comparison),
}
impl Panel {
    pub fn valid(&self, account: &Overview, epoch: u64) -> bool {
        Scope::current(account, &self.scope.row, epoch).as_ref() == Some(&self.scope)
    }

    pub fn finish(account: &mut Overview, epoch: u64, ticket: Uuid, result: Option<Comparison>) {
        let Some(panel) = &account.jobs.comparison else {
            return;
        };
        if panel.ticket != ticket || !matches!(panel.state, State::Pending) {
            return;
        }
        if !panel.valid(account, epoch) {
            account.jobs.comparison = None;
        } else if let Some(panel) = &mut account.jobs.comparison {
            panel.state = result.map_or(State::Unavailable, State::Loaded);
        }
    }
    pub fn close(account: &mut Overview, ticket: Uuid) {
        if account
            .jobs
            .comparison
            .as_ref()
            .is_some_and(|p| p.ticket == ticket)
        {
            account.jobs.comparison = None;
        }
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Answer {
    pub generation: u64,
    device: String,
    text: String,
    #[serde(skip)]
    breaks: Vec<usize>,
}
impl Answer {
    fn valid(&self) -> bool {
        uuid(&self.device)
            && self.generation > 0
            && !self.text.trim().is_empty()
            && self.text.chars().count() <= 96_000
            && !self
                .text
                .chars()
                .any(|c| c.is_control() && !matches!(c, '\r' | '\n' | '\t'))
            && serde_json::to_vec(&self.text).is_ok_and(|bytes| bytes.len() < 149_500)
    }

    // Bound the visible Unicode text on each render, even for a long line.
    fn paginate(&mut self) {
        self.breaks = self
            .text
            .char_indices()
            .step_by(4096)
            .map(|(i, _)| i)
            .collect();
        self.breaks.push(self.text.len());
    }
    pub fn page(&self, n: usize) -> Option<(&str, usize)> {
        let bounds = self.breaks.windows(2).nth(n)?;
        Some((&self.text[bounds[0]..bounds[1]], self.breaks.len() - 1))
    }
    pub fn desktop(&self, scope: &Scope, targets: &[Desktop]) -> String {
        let s = &scope.session;
        targets
            .iter()
            .find_map(|t| t.label_for(&s.owner, &s.project, &self.device))
            .map(str::to_owned)
            .unwrap_or_else(|| format!("Desktop {}", self.device))
    }
}

// Omission is not equivalent to an explicit null from the service.
fn required_nullable<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Option<Answer>, D::Error> {
    Option::<Answer>::deserialize(d)
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct Comparison {
    project_id: String,
    job_id: String,
    #[serde(deserialize_with = "required_nullable")]
    pub accepted: Option<Answer>,
    pub earlier: Vec<Answer>,
}

impl Comparison {
    fn parse(row: &Record, raw: &str) -> Option<Self> {
        if raw.len() >= MAX_BYTES || !row.can_compare() {
            return None;
        }
        // Deserialize directly. Going through Value would discard duplicate
        // JSON fields, including duplicate job or answer identities.
        let mut body: Self = serde_json::from_str(raw).ok()?;
        if body.project_id != row.project_id
            || body.job_id != row.job_id
            || body.earlier.len() > 3
            || body.accepted.is_some() != (row.status == "COMPLETE")
        {
            return None;
        }
        if let Some(a) = &body.accepted {
            if !a.valid()
                || a.generation != row.generation
                || Some(&a.device) != row.device.as_ref()
            {
                return None;
            }
        }
        let mut previous = row.generation;
        for answer in &body.earlier {
            if !answer.valid()
                || answer.generation >= previous
                || answer.generation > row.retry_after_generation?
            {
                return None;
            }
            previous = answer.generation;
        }
        for answer in body.accepted.iter_mut().chain(&mut body.earlier) {
            answer.paginate();
        }
        Some(body)
    }
}

#[cfg(test)]
mod tests {
    use super::super::{super::Project, exchange, Request};
    use super::*;
    use serde_json::json;
    const OWNER: &str = "11111111-1111-4111-8111-111111111111";
    const DEVICE: &str = "22222222-2222-4222-8222-222222222222";
    const PROJECT: &str = "33333333-3333-4333-8333-333333333333";
    const JOB: &str = "44444444-4444-4444-8444-444444444444";
    const EARLIER: &str = "aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa";
    const EPOCH: u64 = 23;

    fn me() -> Value {
        json!({"accountId":OWNER,"projects":[{"projectId":PROJECT,"status":"READY"}],
            "devices":[{"id":DEVICE,"name":"Current","current":true},
                {"id":EARLIER,"name":"Original","localProject":PROJECT}]})
    }
    fn job() -> Value {
        json!({"projectId":PROJECT,"jobId":JOB,"mode":"local","kind":"codex",
            "generation":6,"retryAfterGeneration":4,"device":DEVICE,"status":"COMPLETE"})
    }
    fn row() -> Record {
        serde_json::from_value(job()).unwrap()
    }
    fn answer(generation: u64) -> Value {
        json!({"device":EARLIER,"generation":generation,"text":"### no links\n<tag>\t🚀"})
    }
    fn wire() -> Value {
        json!({"projectId":PROJECT,"jobId":JOB,
            "accepted":{"generation":6,"device":DEVICE,"text":"accepted"},
            "earlier":[answer(4),answer(3),answer(1)]})
    }
    fn overview() -> Overview {
        let mut account = Overview {
            owner: OWNER.into(),
            signed_in: true,
            selected: Some(PROJECT.into()),
            projects: vec![Project {
                id: PROJECT.into(),
                name: "fixture".into(),
                repo: "owner/project".into(),
                status: "READY".into(),
            }],
            ..Default::default()
        };
        account.jobs.checked = true;
        account.jobs.rows = vec![row()];
        account.jobs.comparison_session = Session::from_me(&me(), OWNER, PROJECT, EPOCH);
        account
    }

    #[test]
    fn only_the_explicit_comparison_reads_private_answers_from_the_original_session() {
        let mut calls = 0;
        exchange(
            PROJECT,
            Request::List {
                attention: false,
                cursor: None,
            },
            |path, body| {
                calls += 1;
                assert_eq!(path, format!("projects/{PROJECT}/jobs/page"));
                assert!(body.is_some());
                Ok(json!({"jobs":[job()]}))
            },
        )
        .unwrap();
        exchange(PROJECT, Request::Status(row()), |path, body| {
            calls += 1;
            assert_eq!(path, format!("projects/{PROJECT}/jobs/{JOB}/status"));
            assert!(body.is_none());
            Ok(job())
        })
        .unwrap();
        let scope = Scope::current(&overview(), &row(), EPOCH).unwrap();
        for changed in [
            json!({"accountId":EARLIER}),
            json!({"devices":[]}),
            json!({"devices":[{"id":EARLIER,"current":true}]}),
            json!({"devices":[{"id":EARLIER,"current":true},{"id":DEVICE,"current":true}]}),
            json!({"projects":[{"projectId":PROJECT,"status":"CREATING"}]}),
        ] {
            let mut altered = me();
            altered
                .as_object_mut()
                .unwrap()
                .extend(changed.as_object().unwrap().clone());
            assert!(scope
                .fetch(&altered, |_| panic!("read despite changed session"))
                .is_none());
        }
        assert_eq!(calls, 2);
        let result = scope
            .fetch(&me(), |path| {
                calls += 1;
                assert_eq!(path, format!("projects/{PROJECT}/jobs/{JOB}/comparison"));
                Some(wire().to_string())
            })
            .unwrap();
        assert_eq!(calls, 3);
        let targets = super::super::offers::targets(&me(), OWNER, PROJECT);
        assert_eq!(
            result.earlier[0].desktop(&scope, &targets),
            "Original · aaaaaaaa"
        );
        assert_eq!(
            result.accepted.as_ref().unwrap().desktop(&scope, &targets),
            format!("Desktop {DEVICE}")
        );
        assert_eq!(
            result.earlier[0].page(0).unwrap().0,
            "### no links\n<tag>\t🚀"
        );
        assert!(result.earlier[0].page(1).is_none());
    }

    #[test]
    fn changing_context_closing_or_reopening_cannot_resurrect_private_output() {
        for change in [
            "epoch",
            "owner",
            "signed-out",
            "session",
            "project",
            "unready",
            "unchecked",
            "job",
            "generation",
            "pending",
        ] {
            let mut account = overview();
            let scope = Scope::current(&account, &row(), EPOCH).unwrap();
            let ticket = scope.begin(&mut account, EPOCH).unwrap();
            assert!(scope.begin(&mut account, EPOCH).is_none());
            let mut epoch = EPOCH;
            match change {
                "epoch" => epoch += 1,
                "owner" => account.owner = EARLIER.into(),
                "signed-out" => account.signed_in = false,
                "session" => {
                    account.jobs.comparison_session.as_mut().unwrap().device = EARLIER.into()
                }
                "project" => account.selected = Some(EARLIER.into()),
                "unready" => account.projects[0].status = "CREATING".into(),
                "unchecked" => account.jobs.checked = false,
                "job" => account.jobs.rows[0].job_id = EARLIER.into(),
                "generation" => account.jobs.rows[0].generation += 1,
                "pending" => account.jobs.pending = Some(Uuid::new_v4()),
                _ => unreachable!(),
            }
            assert!(!account
                .jobs
                .comparison
                .as_ref()
                .unwrap()
                .valid(&account, epoch));
            Panel::finish(
                &mut account,
                epoch,
                ticket,
                Comparison::parse(&row(), &wire().to_string()),
            );
            assert!(account.jobs.comparison.is_none(), "{change}");
        }
        let mut account = overview();
        let scope = Scope::current(&account, &row(), EPOCH).unwrap();
        let first = scope.begin(&mut account, EPOCH).unwrap();
        Panel::close(&mut account, first);
        let second = scope.begin(&mut account, EPOCH).unwrap();
        Panel::finish(
            &mut account,
            EPOCH,
            first,
            Comparison::parse(&row(), &wire().to_string()),
        );
        Panel::close(&mut account, first);
        assert!(matches!(
            account.jobs.comparison.as_ref().unwrap().state,
            State::Pending
        ));
        Panel::finish(&mut account, EPOCH, second, None);
        assert!(matches!(
            account.jobs.comparison.as_ref().unwrap().state,
            State::Unavailable
        ));
        Panel::close(&mut account, second);
        let last = scope.begin(&mut account, EPOCH).unwrap();
        Panel::finish(
            &mut account,
            EPOCH,
            last,
            Comparison::parse(&row(), &wire().to_string()),
        );
        assert!(matches!(
            account.jobs.comparison.as_ref().unwrap().state,
            State::Loaded(_)
        ));
        Panel::close(&mut account, last);
        assert!(account.jobs.comparison.is_none());
    }

    #[test]
    fn wrong_job_ambiguous_acceptance_or_out_of_order_results_are_rejected() {
        for (path, value) in [
            ("/projectId", json!(OWNER)),
            ("/jobId", json!(DEVICE)),
            ("/accepted", Value::Null),
            ("/accepted/generation", json!(5)),
            ("/accepted/device", json!(EARLIER)),
            ("/earlier/0/device", json!(EARLIER.to_uppercase())),
            ("/earlier/0/generation", json!(5)),
            ("/earlier/1/generation", json!(4)),
            ("/earlier/2/generation", json!(0)),
            (
                "/earlier",
                json!([answer(4), answer(3), answer(2), answer(1)]),
            ),
            ("/earlier", json!([answer(1), answer(3)])),
            ("/earlier/1/text", json!(" \n\t")),
            ("/earlier/0/text", json!("a\u{7f}")),
            ("/earlier/0/text", json!("r".repeat(96_001))),
            ("/earlier/0/text", json!("🚀".repeat(38_000))),
        ] {
            let mut body = wire();
            *body.pointer_mut(path).unwrap() = value;
            assert!(
                Comparison::parse(&row(), &body.to_string()).is_none(),
                "{path}"
            );
        }
        let mut pending = row();
        pending.status = "RUNNING".into();
        assert!(Comparison::parse(&pending, &wire().to_string()).is_none());
        let mut empty = wire();
        empty["accepted"] = Value::Null;
        empty["earlier"] = json!([]);
        assert!(Comparison::parse(&pending, &empty.to_string()).is_some());
        empty.as_object_mut().unwrap().remove("accepted");
        assert!(Comparison::parse(&pending, &empty.to_string()).is_none());
        let mut body = wire();
        body["accepted"]["claimId"] = json!(DEVICE);
        assert!(Comparison::parse(&row(), &body.to_string()).is_none());
        let duplicate = wire()
            .to_string()
            .replacen('{', &format!(r#"{{"jobId":"{JOB}","#), 1);
        assert!(Comparison::parse(&row(), &duplicate).is_none());
        assert!(Comparison::parse(&row(), &" ".repeat(MAX_BYTES)).is_none());
        for (key, value) in [
            ("mode", json!("api")),
            ("kind", json!("other")),
            ("retryAfterGeneration", json!(0)),
            ("retryAfterGeneration", json!(6)),
            ("generation", json!(9_007_199_254_740_992u64)),
        ] {
            let mut record = job();
            record[key] = value;
            assert!(!serde_json::from_value::<Record>(record)
                .unwrap()
                .can_compare());
        }
        let mut before = row();
        before.retry_after_generation = None;
        assert!(!before.can_compare());
    }

    #[test]
    fn paginated_results_preserve_unicode_and_the_last_character() {
        let mut body = wire();
        let text = format!("{}🪐{}", "x".repeat(4095), "ä".repeat(45_000));
        body["accepted"]["text"] = json!(text);
        let accepted = Comparison::parse(&row(), &body.to_string())
            .unwrap()
            .accepted
            .unwrap();
        let (_, count) = accepted.page(0).unwrap();
        let joined: String = (0..count).map(|i| accepted.page(i).unwrap().0).collect();
        assert_eq!(joined, text);
        assert!(accepted.page(count).is_none());
    }

    #[test]
    fn account_comparison_wire_from_production_handler() {
        let Some(file) = std::env::var_os("MAGS_TEST_COMPARISON_WIRE") else {
            return;
        };
        let wire: Value = serde_json::from_slice(&std::fs::read(file).unwrap()).unwrap();
        for key in ["empty", "pending", "complete"] {
            let item = &wire[key];
            let record: Record = serde_json::from_value(item["status"].clone()).unwrap();
            let comparison = Comparison::parse(&record, &item["comparison"].to_string())
                .expect("invalid service comparison fixture");
            assert_eq!(comparison.accepted.is_some(), key == "complete");
            assert_eq!(comparison.earlier.is_empty(), key == "empty");
            if key != "empty" {
                assert!(comparison.earlier.iter().any(|entry| entry.generation
                    == wire["receipt"]["generation"].as_u64().unwrap()
                    && wire["receipt"]["device"] == entry.device));
            }
        }
    }
}
