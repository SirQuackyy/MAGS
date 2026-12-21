//! A saved schedule uses recorded time and deadline status, without replaying the tool.
use gpui::{div, prelude::*, rgb, Div};
use serde::Deserialize;
use serde_json::Value;
use studio_core::{build_targets::BuildTarget, jam::default_milestones};

use crate::widgets::theme::{ACCENT, MUTED};

pub(super) struct SavedSchedule(Option<Schedule>);

struct Schedule {
    hours_left: f64,
    platforms: Vec<BuildTarget>,
    milestones: Vec<String>,
    elapsed: usize,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Milestone {
    name: String,
    deadline_ms: i64,
    passed: bool,
}

impl SavedSchedule {
    pub(super) fn read(result: &Value) -> Option<Self> {
        if !result.get("active")?.as_bool()? {
            return result.get("jam").is_none().then_some(Self(None));
        }
        let jam = result.get("jam")?;
        let hours_left = jam.get("hoursLeft")?.as_f64()?;
        let platforms = Vec::<BuildTarget>::deserialize(jam.get("platforms")?).ok()?;
        let rows = jam.get("milestones")?.as_array()?;
        if !(0.0..=336.0).contains(&hours_left)
            || platforms.is_empty()
            || platforms.len() > BuildTarget::ALL.len()
            || !(2..=100).contains(&rows.len())
        {
            return None;
        }
        let milestones: Vec<_> = rows
            .iter()
            .map(|row| Milestone::deserialize(row).ok())
            .collect::<Option<_>>()?;
        let elapsed = milestones.iter().take_while(|row| row.passed).count();
        let current = elapsed.min(milestones.len() - 1);
        if milestones[elapsed..].iter().any(|row| row.passed)
            || milestones
                .windows(2)
                .any(|pair| pair[0].deadline_ms >= pair[1].deadline_ms)
            || jam.get("current")?.as_str()? != milestones[current].name
        {
            return None;
        }
        let standard = default_milestones();
        let milestones = milestones
            .into_iter()
            .enumerate()
            .map(|(index, row)| {
                standard
                    .iter()
                    .find(|item| item.name == row.name)
                    .map(|item| item.name.clone())
                    .unwrap_or_else(|| format!("Milestone {}", index + 1))
            })
            .collect();
        Some(Self(Some(Schedule {
            hours_left,
            platforms,
            milestones,
            elapsed,
        })))
    }

    pub(super) fn view(&self) -> Div {
        let card = div()
            .flex()
            .flex_col()
            .gap_1()
            .p_2()
            .rounded_md()
            .bg(rgb(0x191e28))
            .child(
                div()
                    .text_color(rgb(ACCENT))
                    .child("Game Jam · Saved schedule"),
            );
        let Some(schedule) = &self.0 else {
            return card.child("No active jam when checked.");
        };
        let count = schedule.milestones.len();
        let start = schedule
            .elapsed
            .saturating_sub(2)
            .min(count.saturating_sub(5));
        card.child(format!(
            "{:.1} hours left when checked",
            schedule.hours_left
        ))
        .child(
            div().text_color(rgb(MUTED)).child(
                schedule
                    .platforms
                    .iter()
                    .map(|target| target.label())
                    .collect::<Vec<_>>()
                    .join(" · "),
            ),
        )
        .when(count > 5, |card| {
            card.child(format!("Milestones {}–{} of {count}", start + 1, start + 5))
        })
        .children(
            schedule
                .milestones
                .iter()
                .enumerate()
                .skip(start)
                .take(5)
                .map(|(index, label)| {
                    let (status, color) = match index.cmp(&schedule.elapsed) {
                        std::cmp::Ordering::Less => ("Deadline passed", MUTED),
                        std::cmp::Ordering::Equal => ("Next deadline", ACCENT),
                        std::cmp::Ordering::Greater => ("Upcoming", MUTED),
                    };
                    div()
                        .text_color(rgb(color))
                        .child(format!("{label} · {status}"))
                }),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn reads_the_recorded_deadline_order_without_echoing_private_text() {
        let mut result = json!({"active": true, "jam": {
            "hoursLeft": 12.5, "platforms": ["macos", "webgl"],
            "theme": "Private title", "constraints": "Private constraints",
            "current": "/Users/Private/project", "milestones": [
                {"name": "Concept", "deadlineMs": 10, "passed": true},
                {"name": "/Users/Private/project", "deadlineMs": 20, "passed": false},
                {"name": "Submit", "deadlineMs": 30, "passed": false},
            ]
        }});
        let schedule = SavedSchedule::read(&result).unwrap().0.unwrap();
        assert_eq!(schedule.milestones, ["Concept", "Milestone 2", "Submit"]);
        assert_eq!(schedule.platforms, [BuildTarget::Macos, BuildTarget::Webgl]);
        assert_eq!(schedule.elapsed, 1);
        result["jam"]["milestones"][2]["passed"] = true.into();
        assert!(SavedSchedule::read(&result).is_none());
        result["jam"]["milestones"][2]["passed"] = false.into();
        result["jam"]["current"] = "Submit".into();
        assert!(SavedSchedule::read(&result).is_none());
        assert!(SavedSchedule::read(&json!({"active": false}))
            .unwrap()
            .0
            .is_none());
    }
}
