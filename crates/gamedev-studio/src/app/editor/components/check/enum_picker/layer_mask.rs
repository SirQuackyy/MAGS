//! Strict extension of the isolated choice replay. The peer owns a single
//! in-memory Camera. A revision change renames slot 5 beneath an open draft.
use super::*;

const BEFORE: i32 = i32::MIN | 1;
const AFTER: i32 = BEFORE | (1 << 5);

pub(super) fn marked(root: &Path, nonce: &str) -> bool {
    let marker = root.join(".mags-layer-fixture");
    std::env::var("MAGS_LAYER_MASK").as_deref() == Ok("1")
        && std::env::var_os("MAGS_GRADIENT_VIEW").is_none()
        && std::env::var_os("MAGS_ATTACHED_FILTERS").is_none()
        && marker.is_file()
        && !marker.is_symlink()
        && std::fs::read_to_string(marker).as_deref().ok() == Some(nonce)
}

fn table(fresh: bool) -> Value {
    let mut names = vec![""; 32];
    names[0] = "Default";
    names[5] = if fresh { "Overlay" } else { "UI" };
    json!(names)
}

pub(super) fn picker(i: usize, command: Option<&Value>) -> bool {
    if !matches!(i, 3..=6 | 8..=11 | 14..=15) {
        return command.is_none();
    }
    command.is_some_and(|cmd| {
        cmd["op"] == "edit"
            && cmd["key"] == KEY
            && cmd["path"] == "m_CullingMask"
            && cmd["kind"] == "LayerMask"
            && cmd["value"] == "0, 31"
            && cmd["previousMask"] == BEFORE
            && cmd["layerTable"] == table(i >= 14)
    })
}

pub(super) fn detail(i: usize, card: &Value) -> bool {
    let Some(fields) = card["properties"].as_array() else {
        return false;
    };
    let [mask, legacy] = fields.as_slice() else {
        return false;
    };
    card["key"] == KEY
        && mask["path"] == "m_CullingMask"
        && layers::current(mask) == Some(if i == 16 { AFTER } else { BEFORE })
        && mask["layerTable"] == table(i >= 13)
        && legacy["path"] == "legacyMask"
        && legacy["kind"] == "summary"
        && legacy["value"] == "LayerMask"
        && legacy["editable"] == false
        && ui::summary_edit(legacy).is_none()
}

#[test]
fn stale_layer_draft_never_inherits_a_replacement_name() {
    let mut request = json!({"op":"edit","key":KEY,"path":"m_CullingMask","kind":"LayerMask",
        "value":"0, 31","previousMask":BEFORE,"layerTable":table(false)});
    assert!(picker(10, Some(&request)));
    assert!(!picker(14, Some(&request)));
    request["layerTable"] = table(true);
    assert!(!picker(10, Some(&request)));
    assert!(picker(14, Some(&request)));
    request["previousMask"] = json!(1);
    assert!(!picker(14, Some(&request)));
}
