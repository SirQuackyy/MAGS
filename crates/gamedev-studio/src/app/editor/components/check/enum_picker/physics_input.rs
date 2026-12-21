//! The collider's two overrides initially have identical bits. Only the
//! Exclude mask and priority change while Include is being edited.
use super::*;

const INCLUDE: &str = "m_IncludeLayers";
const EXCLUDE: &str = "m_ExcludeLayers";
const BEFORE: i32 = i32::MIN | 1;
const AFTER: i32 = BEFORE | 32;

pub(super) fn marked(root: &Path, nonce: &str) -> bool {
    let marker = root.join(".mags-physics-edit-fixture");
    std::env::var("MAGS_PHYSICS_EDIT").as_deref() == Ok("1")
        && [
            "MAGS_LAYER_MASK",
            "MAGS_SCRIPT_FLAGS",
            "MAGS_CURVE_VIEW",
            "MAGS_COLOR_VIEW",
            "MAGS_GRADIENT_VIEW",
            "MAGS_RENDERING_VIEW",
            "MAGS_RENDERING_EDIT",
            "MAGS_ROTATION_VIEW",
            "MAGS_HANDOFF_VIEW",
            "MAGS_ATTACHED_FILTERS",
        ]
        .iter()
        .all(|name| std::env::var_os(name).is_none())
        && marker.is_file()
        && !marker.is_symlink()
        && std::fs::read_to_string(marker).as_deref().ok() == Some(nonce)
}

fn table() -> Value {
    let mut names = vec![""; 32];
    names[0] = "Default";
    names[5] = "UI";
    json!(names)
}

fn pair(path: &str, revision: u8) -> Value {
    json!({"version":1,"path":path,"include":if revision==3 {AFTER}else{BEFORE},
        "exclude":if revision>=2 {AFTER}else{BEFORE},"priority":if revision>=2 {7}else{3}})
}

pub(super) fn picker(i: usize, command: Option<&Value>) -> bool {
    if !matches!(i, 3..=6 | 8..=11 | 14..=15) {
        return command.is_none();
    }
    command.is_some_and(|cmd| {
        cmd["op"] == "edit"
            && cmd["key"] == KEY
            && cmd["path"] == INCLUDE
            && cmd["kind"] == layers::KIND
            && cmd["value"] == "0, 31"
            && cmd["previousMask"] == BEFORE
            && cmd["layerTable"] == table()
            && cmd["physicsOverride"] == pair(INCLUDE, if i >= 14 { 2 } else { 1 })
            && cmd["renderingReview"].is_null()
    })
}

pub(super) fn detail(i: usize, panel: &Value) -> bool {
    let detail = &panel["detail"];
    let Some(fields) = detail["properties"].as_array() else {
        return false;
    };
    let [include, exclude, priority] = fields.as_slice() else {
        return false;
    };
    let revision = if i == 16 {
        3
    } else if i >= 13 {
        2
    } else {
        1
    };
    detail["key"] == KEY
        && priority["path"] == "m_LayerOverridePriority"
        && include["physicsOverride"] == pair(INCLUDE, revision)
        && exclude["physicsOverride"] == pair(EXCLUDE, revision)
        && include["layerTable"] == table()
        && layers::matching_pair(panel, include)
        && layers::matching_pair(panel, exclude)
}

#[test]
fn unchanged_include_does_not_authorize_a_different_exclude_or_priority() {
    let mut cmd = json!({"op":"edit","key":KEY,"path":INCLUDE,"kind":layers::KIND,
        "value":"0, 31","previousMask":BEFORE,"layerTable":table(),"physicsOverride":pair(INCLUDE,1)});
    assert!(picker(10, Some(&cmd)));
    assert!(!picker(14, Some(&cmd)));
    cmd["physicsOverride"]["priority"] = json!(7);
    assert!(!picker(14, Some(&cmd)));
    cmd["physicsOverride"]["exclude"] = json!(AFTER);
    assert!(picker(14, Some(&cmd)));
    cmd["physicsOverride"]["path"] = json!(EXCLUDE);
    assert!(!picker(14, Some(&cmd)));
}
