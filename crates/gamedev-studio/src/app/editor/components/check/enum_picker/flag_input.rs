//! A private script-flags peer renames the middle bit while its picker
//! is open. Unlisted bit 3 must remain set through the reviewed edit.
use super::*;

const BEFORE: i32 = i32::MIN | 9;
const AFTER: i32 = BEFORE | (1 << 5);

pub(super) fn marked(root: &Path, nonce: &str) -> bool {
    let marker = root.join(".mags-flags-fixture");
    std::env::var("MAGS_SCRIPT_FLAGS").as_deref() == Ok("1")
        && [
            "MAGS_LAYER_MASK",
            "MAGS_CURVE_VIEW",
            "MAGS_COLOR_VIEW",
            "MAGS_GRADIENT_VIEW",
            "MAGS_RENDERING_VIEW",
            "MAGS_HANDOFF_VIEW",
            "MAGS_ATTACHED_FILTERS",
        ]
        .iter()
        .all(|name| std::env::var_os(name).is_none())
        && marker.is_file()
        && !marker.is_symlink()
        && std::fs::read_to_string(marker).as_deref().ok() == Some(nonce)
}

fn table(fresh: bool, bits: i32) -> Value {
    let mut slots = vec![""; 32];
    slots[0] = "Local";
    slots[5] = if fresh { "Guest" } else { "Remote" };
    slots[31] = "High";
    json!({"version":1, "type":"Fixture.Access, Assembly-CSharp", "slots":slots, "bits":bits})
}

pub(super) fn picker(i: usize, command: Option<&Value>) -> bool {
    if !matches!(i, 3..=6 | 8..=11 | 14..=15) {
        return command.is_none();
    }
    command.is_some_and(|cmd| {
        cmd["op"] == "edit"
            && cmd["key"] == KEY
            && cmd["path"] == "audience"
            && cmd["kind"] == flags::KIND
            && cmd["value"] == "0, 31"
            && cmd["flagEdit"] == table(i >= 14, BEFORE)
    })
}

pub(super) fn detail(i: usize, card: &Value) -> bool {
    let Some(fields) = card["properties"].as_array() else {
        return false;
    };
    let [field, legacy] = fields.as_slice() else {
        return false;
    };
    card["key"] == KEY
        && field["path"] == "audience"
        && flags::current(field).is_some()
        && field["flagEdit"] == table(i >= 13, if i == 16 { AFTER } else { BEFORE })
        && legacy["path"] == "legacyFlags"
        && legacy["kind"] == "summary"
        && legacy["editable"] == false
        && legacy["flagEdit"].is_null()
        && ui::summary_edit(legacy).is_none()
}

#[test]
fn renamed_bit_or_dropped_unlisted_value_invalidates_the_picker() {
    let mut cmd = json!({"op":"edit","key":KEY,"path":"audience","kind":"ScriptFlags",
        "value":"0, 31","flagEdit":table(false, BEFORE)});
    assert!(picker(10, Some(&cmd)));
    assert!(!picker(14, Some(&cmd)));
    cmd["flagEdit"] = table(true, BEFORE);
    assert!(!picker(10, Some(&cmd)));
    assert!(picker(14, Some(&cmd)));
    cmd["flagEdit"] = table(true, BEFORE ^ 8);
    assert!(!picker(14, Some(&cmd)));
}
