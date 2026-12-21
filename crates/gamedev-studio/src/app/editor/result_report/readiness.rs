//! Readiness summary for a completed, managed Doctor Quick result.
use gpui::{Div, div, prelude::*, rgb};
use serde_json::Value;
use studio_core::doctor::Status;

use crate::widgets::theme::{ACCENT, ERR, MUTED, OK, WARN};

const CHECKS: [(&str, &str, &str); 4] = [
    (
        "project",
        "Project setup",
        "Check project initialization and commit the Studio bundle.",
    ),
    (
        "unity bridge",
        "Unity connection",
        "Check the bridge installation and open this project in Unity.",
    ),
    (
        "git",
        "Git and Git LFS",
        "Check the Git and Git LFS installations.",
    ),
    (
        "disk",
        "Project disk space",
        "Check free space on the project drive before importing or building.",
    ),
];

#[derive(Debug, Eq, PartialEq)]
pub(super) struct Readiness([Status; 4]);

impl Readiness {
    pub(super) fn read(result: &Value) -> Option<Self> {
        let checks = result["checks"].as_array()?;
        if checks.len() != CHECKS.len() {
            return None;
        }
        let mut statuses = [None; CHECKS.len()];
        for check in checks {
            let name = check["check"].as_str()?;
            let index = CHECKS.iter().position(|(known, _, _)| *known == name)?;
            let status = match check["status"].as_str()? {
                "pass" => Status::Pass,
                "warn" => Status::Warn,
                "fail" => Status::Fail,
                "skip" => Status::Skip,
                _ => return None,
            };
            if statuses[index].replace(status).is_some() {
                return None;
            }
        }
        let [project, unity, git, disk] = statuses;
        Some(Self([project?, unity?, git?, disk?]))
    }

    pub(super) fn view(&self) -> Div {
        let mut card = div()
            .flex()
            .flex_col()
            .flex_none()
            .gap_1()
            .p_2()
            .rounded_md()
            .bg(rgb(0x191e28))
            .child(
                div()
                    .text_color(rgb(ACCENT))
                    .child("Setup readiness · Saved check"),
            );
        for ((_, label, action), status) in CHECKS.into_iter().zip(self.0) {
            let (outcome, color) = match status {
                Status::Pass => ("Passed", OK),
                Status::Warn => ("Needs attention", WARN),
                Status::Fail => ("Failed", ERR),
                Status::Skip => ("Skipped", MUTED),
            };
            card = card.child(
                div()
                    .flex()
                    .flex_col()
                    .min_w_0()
                    .child(
                        div()
                            .text_color(rgb(color))
                            .child(format!("{label} · {outcome}")),
                    )
                    .when(matches!(status, Status::Warn | Status::Fail), |row| {
                        row.child(div().text_color(rgb(MUTED)).child(action))
                    }),
            );
        }
        card
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn saved_readiness_requires_one_known_status_per_check() {
        let mut report = json!({"checks": [
            {"check": "git", "status": "pass"},
            {"check": "disk", "status": "warn"},
            {"check": "project", "status": "fail", "detail": "/Users/Private/project"},
            {"check": "unity bridge", "status": "skip"}
        ]});
        let ready = Readiness::read(&report).unwrap();
        assert_eq!(
            ready.0,
            [Status::Fail, Status::Skip, Status::Pass, Status::Warn]
        );
        assert!(!format!("{ready:?}").contains("Private"));
        report["checks"][0]["check"] = "disk".into();
        assert_eq!(Readiness::read(&report), None);
        report["checks"][0]["check"] = "git".into();
        report["checks"][0]["status"] = "ready".into();
        assert_eq!(Readiness::read(&report), None);
    }
}
