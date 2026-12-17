//! Optional scene inventory. Slots include disabled scenes, unlike player
//! indices. Only an exact, stamped list can produce an inclusion request.
use super::*;
use serde::Deserialize;
use std::collections::HashSet;

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub(in crate::app::editor::build_profile) struct Slot {
    pub slot: usize,
    pub path: String,
    pub guid: String,
    pub enabled: bool,
    pub found: bool,
    pub dirty: bool,
}

#[derive(Debug)]
pub(in crate::app::editor::build_profile) struct Inventory {
    pub slots: Vec<Slot>,
    pub stamp: Option<String>,
    pub reason: Option<&'static str>,
}

fn hex(v: &str, length: usize) -> bool {
    v.len() == length
        && v.bytes()
            .all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c))
}

impl Inventory {
    pub(in crate::app::editor::build_profile) fn read(
        value: &Value,
        enabled: &[preflight::Scene],
        disabled: usize,
    ) -> Option<Self> {
        let entries = value["slots"].as_array()?;
        if value["schema"] != 1
            || entries.len() > 256
            || enabled.len().checked_add(disabled)? != entries.len()
        {
            return None;
        }
        let reason = match value.get("blocked")? {
            Value::Null => None,
            Value::String(s) => Some(match s.as_str() {
                "profile" => "This profile owns its scene list. Edit it in Unity.",
                "busy" => "Wait for the player build to finish, then check again.",
                "dirty" => "Save all open scenes in Unity, then check again.",
                "unresolved" => "Resolve missing or package scenes in Unity, then check again.",
                "ambiguous" => "Resolve duplicate or changed scene IDs in Unity, then check again.",
                _ => return None,
            }),
            _ => return None,
        };
        let stamp = match (reason, value.get("stamp")?) {
            (None, Value::String(stamp)) if hex(stamp, 64) => Some(stamp.clone()),
            (Some(_), Value::Null) => None,
            _ => return None,
        };
        let mut slots = Vec::with_capacity(entries.len());
        let mut paths = HashSet::new();
        let mut ids = HashSet::new();
        let mut current = enabled.iter();
        for entry in entries {
            let slot: Slot = serde_json::from_value(entry.clone()).ok()?;
            if slot.slot != slots.len()
                || (!preflight::project_scene(&slot.path) && (!slot.path.is_empty() || slot.found))
                || (!slot.guid.is_empty() && !hex(&slot.guid, 32))
                || (slot.dirty && !slot.found)
            {
                return None;
            }
            if stamp.is_some()
                && (!slot.found
                    || slot.dirty
                    || !slot.path.starts_with("Assets/")
                    || !hex(&slot.guid, 32)
                    || slot.guid.bytes().all(|c| c == b'0')
                    || !ids.insert(slot.guid.clone())
                    || !paths.insert(slot.path.to_lowercase()))
            {
                return None;
            }
            if slot.enabled {
                let row = current.next()?;
                if row.path != slot.path || row.found != slot.found || row.dirty != slot.dirty {
                    return None;
                }
            }
            slots.push(slot);
        }
        current.next().is_none().then_some(Self {
            slots,
            stamp,
            reason,
        })
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Inclusion {
    pub slot: usize,
    pub before: Vec<Slot>,
}

impl Inclusion {
    pub(super) fn new(report: &Report, slot: usize) -> Option<Self> {
        let inventory = report.inventory.as_ref()?;
        inventory.stamp.as_ref()?;
        let entry = inventory.slots.get(slot)?;
        if entry.enabled && report.scenes.len() <= 1 {
            return None;
        }
        Some(Self {
            slot,
            before: inventory.slots.clone(),
        })
    }

    pub(super) fn args(&self, target: &str, stamp: &str) -> Value {
        let selected = &self.before[self.slot];
        json!({"target":target,"stamp":stamp,"op":"setEnabled","slot":self.slot,
            "guid":selected.guid,"enabled":!selected.enabled})
    }

    pub(super) fn matches(&self, report: &Report) -> bool {
        let Some(inventory) = &report.inventory else {
            return false;
        };
        let mut expected = self.before.clone();
        expected[self.slot].enabled = !expected[self.slot].enabled;
        inventory.slots == expected
    }

    pub(super) fn impact(&self) -> (String, Option<&str>) {
        let index = self.before[..self.slot]
            .iter()
            .filter(|s| s.enabled)
            .count();
        let shifted = self.before[self.slot + 1..]
            .iter()
            .filter(|s| s.enabled)
            .count();
        let removing = self.before[self.slot].enabled;
        let verb = if removing { "Exclude" } else { "Include" };
        let offset = if removing { "earlier" } else { "later" };
        let action = match shifted {
            0 => format!("{verb} at #{index} · no other indices change"),
            1 => format!("{verb} at #{index} · 1 scene moves {offset}"),
            _ => format!("{verb} at #{index} · {shifted} scenes move {offset}"),
        };
        let entry = if index > 0 {
            None
        } else if removing {
            self.before[self.slot + 1..]
                .iter()
                .find(|s| s.enabled)
                .map(|s| s.path.as_str())
        } else {
            Some(self.before[self.slot].path.as_str())
        };
        (action, entry)
    }
}

#[cfg(test)]
mod tests;
