//! Saved starter-kit folder observations, with labels from the local catalog.
use gpui::{Div, div, prelude::*, rgb};
use serde_json::Value;
use studio_core::{system_kits, unity_requests::starter_kit};

use crate::widgets::theme::{ACCENT, MUTED};

pub(super) struct KitList(Vec<Kit>);

struct Kit {
    id: &'static str,
    title: &'static str,
    folder_found: Option<bool>,
    requires: Vec<&'static str>,
}

impl KitList {
    pub(super) fn read(result: &Value) -> Option<Self> {
        let rows = result["kits"].as_array()?;
        if rows.is_empty() || rows.len() > system_kits::SYSTEM_KITS.len() {
            return None;
        }
        let mut kits: Vec<Kit> = Vec::with_capacity(rows.len());
        for row in rows {
            let spec = system_kits::system_kit(row["id"].as_str()?)?;
            if kits.iter().any(|entry| entry.id == spec.id) {
                return None;
            }
            let folder_found = match row.get("installed")? {
                Value::Bool(found) => Some(*found),
                Value::Null => None,
                _ => return None,
            };
            let mut requires = Vec::new();
            for id in row["requires"].as_array()? {
                let dependency = starter_kit(id.as_str()?)?;
                if dependency.id == spec.id || requires.contains(&dependency.title) {
                    return None;
                }
                requires.push(dependency.title);
            }
            kits.push(Kit {
                id: spec.id,
                title: spec.title,
                folder_found,
                requires,
            });
        }
        Some(Self(kits))
    }

    pub(super) fn view(&self) -> Div {
        div()
            .flex()
            .flex_col()
            .flex_none()
            .gap_2()
            .p_2()
            .rounded_md()
            .bg(rgb(0x191e28))
            .child(
                div()
                    .text_color(rgb(ACCENT))
                    .child("Starter kits · Saved check"),
            )
            .children(self.0.iter().map(|kit| {
                let status = match kit.folder_found {
                    Some(true) => "Folder found",
                    Some(false) => "Folder missing",
                    None => "Unchecked",
                };
                div()
                    .flex()
                    .flex_col()
                    .min_w_0()
                    .child(div().child(kit.title))
                    .child(div().text_color(rgb(MUTED)).child(status))
                    .when(!kit.requires.is_empty(), |row| {
                        row.child(
                            div()
                                .text_color(rgb(MUTED))
                                .child(format!("Requires {}", kit.requires.join(", "))),
                        )
                    })
            }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn kit_check_uses_known_names_and_observations_without_archived_paths() {
        let mut report = serde_json::json!({"kits": system_kits::list(None)});
        report["kits"][0]["title"] = "/Users/Private/workspace".into();
        report["kits"][0]["installed"] = true.into();
        let list = KitList::read(&report).unwrap();
        assert_eq!(list.0[0].title, system_kits::SYSTEM_KITS[0].title);
        assert_eq!(list.0[0].folder_found, Some(true));
        assert_eq!(list.0[1].folder_found, None);
        assert!(!list.0[1].requires.is_empty());
        report["kits"][1]["id"] = report["kits"][0]["id"].clone();
        assert!(KitList::read(&report).is_none());
    }
}
