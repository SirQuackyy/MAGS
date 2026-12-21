//! An EditMode receipt is its own event. A selected input is useful context
//! only if Play, Stop and that run all observed the same clean Git candidate.
//! Never infer causality, re-run tests, or borrow an unrelated workflow's QA.
use super::*;
use std::path::Path;
use std::sync::atomic::AtomicBool;
use studio_core::gitops::inspection::{playtest_revision, PlaytestRevision as Pin};

const MAX_FAILURES: usize = 16;

#[cfg(debug_assertions)]
pub(in crate::app::editor) mod replay;

pub(in crate::app::editor) fn measured(op: &Operation) -> bool {
    matches!(op, Operation::Tests | Operation::Play("enter" | "exit"))
}

pub(in crate::app::editor) async fn sample(root: &Path) -> Pin {
    // Skip attribution on a slow or unavailable checkout. Never queue an
    // unbounded series of status scans, or run one on the input/render path.
    static READING: AtomicBool = AtomicBool::new(false);
    if READING.swap(true, Ordering::AcqRel) {
        return Pin::Unverified;
    }
    let root = root.to_owned();
    let worker = tokio::task::spawn_blocking(move || {
        struct Release;
        impl Drop for Release {
            fn drop(&mut self) {
                READING.store(false, Ordering::Release);
            }
        }
        let _release = Release;
        playtest_revision(&root)
    });
    tokio::time::timeout(Duration::from_millis(350), worker)
        .await
        .ok()
        .and_then(|r| r.ok())
        .unwrap_or_default()
}

pub(in crate::app::editor) fn bracket(first: Pin, last: Pin) -> Pin {
    match (first, last) {
        (Pin::Clean(a), Pin::Clean(b)) if a == b => Pin::Clean(a),
        (Pin::Unverified, _) | (_, Pin::Unverified) => Pin::Unverified,
        (Pin::Dirty, _) | (_, Pin::Dirty) => Pin::Dirty,
        _ => Pin::Changed,
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Origin {
    root: PathBuf,
    pid: u32,
    scene: String,
}

impl Origin {
    fn from_editor(e: &Editor) -> Option<Self> {
        let peer = e.peer.as_ref()?;
        let scene = e.state["activeScene"].as_str()?;
        (peer.pid != 0 && scene.starts_with("Assets/") && scene.ends_with(".unity")).then(|| Self {
            root: peer.project.clone(),
            pid: peer.pid,
            scene: scene.to_owned(),
        })
    }
}

#[derive(Default)]
pub(super) struct ContextLink {
    playing: Option<Interval>,
    stopped: Option<Interval>,
    pending: Option<u64>,
}

struct Interval {
    origin: Origin,
    head: String,
    first: u64,
    last: u64,
}

impl ContextLink {
    fn close(&mut self, origin: Option<Origin>, pin: Pin, last: u64) {
        self.stopped = self
            .playing
            .take()
            .filter(|run| {
                origin.as_ref() == Some(&run.origin)
                    && matches!(&pin, Pin::Clean(head) if *head == run.head)
                    && last > run.first
            })
            .map(|mut run| {
                run.last = last;
                run
            });
    }

    fn resolve(&mut self, origin: Option<Origin>, pin: &Pin) -> Option<u64> {
        let id = self.pending.take()?;
        let run = self.stopped.as_ref()?;
        (run.first < id
            && id <= run.last
            && origin.as_ref() == Some(&run.origin)
            && matches!(pin, Pin::Clean(head) if *head == run.head))
        .then_some(id)
    }
}

impl Editor {
    pub(in crate::app) fn tweak_play_head(&self, root: &Path) -> Option<&str> {
        let run = self.journal.qa.stopped.as_ref()?;
        let origin = Origin::from_editor(self)?;
        (self.connected
            && self.state["playing"] == false
            && self.state["dirty"] == false
            && origin.root == root
            && origin == run.origin)
            .then_some(run.head.as_str())
    }

    pub(in crate::app::editor) fn check_play_origin(&mut self) {
        // A game can visit another scene and come back before Stop. Matching
        // only the endpoints would associate those inputs with the wrong scene.
        let qa = &self.journal.qa;
        let Some(run) = qa.playing.as_ref().or(qa.stopped.as_ref()) else {
            return;
        };
        if self
            .peer
            .as_ref()
            .is_none_or(|peer| peer.pid != run.origin.pid || peer.project != run.origin.root)
            || self.state["activeScene"].as_str() != Some(run.origin.scene.as_str())
        {
            self.journal.clear_context();
        }
    }

    pub(in crate::app::editor) fn qa_request(&mut self) {
        // Freeze selection on dispatch, not on receipt. No test is dispatched
        // from selection, seeking or an acknowledgement.
        let j = &mut self.journal;
        j.qa.pending = (self.mode == Mode::Playtest
            && !j.browsing
            && !self.maximized
            && self.state["dirty"] == false
            && self.state["playing"] == false)
            .then_some(j.selected)
            .flatten();
    }

    pub(in crate::app::editor) fn qa_receipt(
        &mut self,
        op: &Operation,
        value: Option<&Value>,
        pin: Pin,
    ) {
        let origin = Origin::from_editor(self);
        let j = &mut self.journal;
        match op {
            Operation::Play("enter")
                if value.is_some_and(|v| v["isPlaying"] == true)
                    && self.state["dirty"] == false
                    && self.state["playing"] == false =>
            {
                if let (Some(origin), Pin::Clean(head)) = (origin, pin) {
                    j.qa.playing = Some(Interval {
                        origin,
                        head,
                        first: j.next,
                        last: j.next,
                    });
                }
            }
            Operation::Play("exit") => {
                if value.is_some_and(|v| v["isPlaying"] == false) && self.state["playing"] == true {
                    j.qa.close(origin, pin, j.next);
                } else {
                    j.qa = ContextLink::default();
                }
            }
            Operation::Tests => {
                let context =
                    j.qa.resolve(origin, &pin)
                        .filter(|&id| j.entries.iter().take(HISTORY - 1).any(|r| r.0 == id));
                let report = Report::read(value, pin, context);
                self.last_tests = report.counts.map(|[passed, failed, skipped, unsure]| {
                    format!("EditMode   {passed} passed   {failed} failed   {skipped} skipped   {unsure} inconclusive")
                });
                j.push(Event::Qa(Box::new(report)), Frames::default());
            }
            _ => {}
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub(in crate::app::editor) struct Report {
    pin: Pin,
    context: Option<u64>,
    counts: Option<[u64; 4]>,
    names: Vec<String>,
}

fn failure_name(s: &str) -> String {
    s.chars()
        .take(240)
        .map(|c| match c {
            '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}' => '�',
            c if c.is_control() => ' ',
            c => c,
        })
        .collect()
}

impl Report {
    fn read(value: Option<&Value>, pin: Pin, context: Option<u64>) -> Self {
        let counts = value.and_then(|v| {
            if v["mode"] != "EditMode" {
                return None;
            }
            let counts = [
                v["passed"].as_u64()?,
                v["failed"].as_u64()?,
                v["skipped"].as_u64()?,
                v["inconclusive"].as_u64()?,
            ];
            // A contradictory or truncated wire shape is not a green run.
            if v["failures"].as_array()?.len() as u64 > counts[1] {
                return None;
            }
            counts
                .iter()
                .all(|n| *n <= u64::from(u32::MAX))
                .then_some(counts)
        });
        let names = match (value, counts) {
            (Some(v), Some([_, failed, _, _])) => v["failures"]
                .as_array()
                .into_iter()
                .flatten()
                .take(MAX_FAILURES.min(failed as usize))
                .filter_map(|f| f["name"].as_str().filter(|s| !s.trim().is_empty()))
                .map(failure_name)
                .collect(),
            _ => Vec::new(),
        };
        Self {
            pin,
            context: counts.filter(|n| n[0] + n[1] > 0).and(context),
            counts,
            names,
        }
    }

    pub(super) fn alert(&self) -> bool {
        !matches!(self.counts, Some([passed, 0, 0, 0]) if passed > 0)
    }

    fn candidate(&self) -> String {
        match &self.pin {
            Pin::Clean(id) => format!("Git {}", id.chars().take(12).collect::<String>()),
            Pin::Dirty => "Unpinned · local changes".into(),
            Pin::Changed => "Unpinned · Git changed".into(),
            Pin::Unverified => "Git unverified".into(),
        }
    }

    pub(super) fn description(&self) -> (&'static str, String, String) {
        let title = match self.counts {
            Some([_, n, _, _]) if n > 0 => format!("EditMode · {n} failed"),
            Some([0, ..]) => "EditMode · no passes".into(),
            Some([_, 0, 0, 0]) => "EditMode".into(),
            Some(_) => "EditMode · incomplete".into(),
            None => "EditMode · unconfirmed".into(),
        };
        ("QA", title, self.candidate())
    }

    pub(super) fn panel(&self) -> gpui::Div {
        let mut details = col()
            .id("playtest-qa-details")
            .flex_1()
            .min_h_0()
            .min_w_0()
            .max_w(px(360.))
            .overflow_y_scroll()
            .p_1()
            .gap_1()
            .text_xs();
        let candidate = match &self.pin {
            Pin::Clean(id) => format!("Git HEAD {id} · clean at both checks. Ignored files and runtime state are outside this check."),
            _ => format!("{} · No link to a Play event.", self.candidate()),
        };
        details = details.child(
            div()
                .id("playtest-qa-candidate")
                .flex_none()
                .truncate()
                .tooltip(crate::app::perf::tip(candidate.clone()))
                .child(candidate),
        );
        let Some([passed, failed, skipped, unsure]) = self.counts else {
            return div().flex_1().min_w_0().p_1().child(label(
                "No confirmed EditMode result. Check Unity before retrying.",
            ));
        };
        details = details.child(div().flex_none().child(format!(
            "{passed} passed · {failed} failed · {skipped} skipped · {unsure} inconclusive"
        )));
        for (i, name) in self.names.iter().enumerate() {
            details = details.child(
                div()
                    .id(("playtest-qa-failure", i))
                    .flex_none()
                    .text_color(rgb(WARN))
                    .truncate()
                    .tooltip(crate::app::perf::tip(name.clone()))
                    .child(name.clone()),
            );
        }
        if self.context.is_none() {
            details = details.child(label("No matching Play event selected").flex_none());
        }
        if failed > self.names.len() as u64 {
            details = details.child(label(format!(
                "{} more without a name here · see Unity Test Runner",
                failed - self.names.len() as u64
            )));
        }
        row()
            .flex_1()
            .min_h_0()
            .min_w_0()
            .items_stretch()
            .max_w(px(360.))
            .child(details)
    }
}

impl Journal {
    pub(super) fn play_candidate(&self, id: u64) -> Option<&str> {
        let run = self.qa.stopped.as_ref()?;
        (run.first < id && id <= run.last).then_some(run.head.as_str())
    }

    pub(super) fn counterpart(&self, id: u64) -> Option<(u64, String)> {
        let current = self.entries.iter().find(|r| r.0 == id)?;
        if let Event::Qa(report) = &current.2 {
            let link = report.context?;
            self.entries
                .iter()
                .any(|r| r.0 == link)
                .then(|| (link, format!("Event #{link}")))
        } else {
            self.entries.iter().find_map(|(other, _, event, _)| {
                let Event::Qa(report) = event else {
                    return None;
                };
                (report.context == Some(id)).then(|| (*other, format!("QA #{other}")))
            })
        }
    }
}

#[cfg(test)]
mod tests;
