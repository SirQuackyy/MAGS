//! A signed-looking native uint and a sparse rendering table. Bit 31 has no
//! name and is preserved. On refresh two distinct named slots read "Bloom".
use super::*;

const BEFORE: u32 = 0x80000001;
const AFTER: u32 = BEFORE | (1 << 5);

pub(super) fn marked(root: &Path, nonce: &str) -> bool {
    let marker = root.join(".mags-render-edit-fixture");
    std::env::var("MAGS_RENDERING_EDIT").as_deref() == Ok("1")
        && [
            "MAGS_LAYER_MASK",
            "MAGS_SCRIPT_FLAGS",
            "MAGS_CURVE_VIEW",
            "MAGS_COLOR_VIEW",
            "MAGS_GRADIENT_VIEW",
            "MAGS_RENDERING_VIEW",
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

fn table(fresh: bool, mask: u32) -> Value {
    let mut slots = vec![""; 32];
    slots[0] = "World";
    slots[5] = if fresh { "Bloom" } else { "Glow" };
    slots[13] = "Bloom";
    json!({"version":1,"slots":slots,"mask":mask})
}

pub(super) fn picker(i: usize, command: Option<&Value>) -> bool {
    if !matches!(i, 3..=6 | 8..=11 | 14..=15) {
        return command.is_none();
    }
    command.is_some_and(|cmd| {
        cmd["op"] == "edit"
            && cmd["key"] == KEY
            && cmd["path"] == "m_RenderingLayerMask"
            && cmd["kind"] == render_mask::KIND
            && cmd["value"] == "0"
            && cmd["renderingReview"] == table(i >= 14, BEFORE)
            && cmd["previousMask"].is_null()
            && cmd["layerTable"].is_null()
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
        && render_mask::current(field).is_some()
        && field["renderingMaskPreview"] == table(i >= 13, if i == 16 { AFTER } else { BEFORE })
        && legacy["path"] == "effects"
        && legacy["label"] == field["label"]
        && ui::renderer_bits(legacy) == Some(0u32)
        && ui::summary_edit(legacy).is_none()
}

#[test]
fn stale_renderer_mask_can_never_retarget_a_duplicate_layer_name_or_culling_table() {
    let mut cmd = json!({"op":"edit","key":KEY,"path":"m_RenderingLayerMask","kind":render_mask::KIND,
        "value":"0","renderingReview":table(false, BEFORE)});
    assert!(picker(10, Some(&cmd)));
    assert!(!picker(14, Some(&cmd)));
    cmd["renderingReview"] = table(true, BEFORE);
    assert!(picker(14, Some(&cmd)));
    assert!(!picker(10, Some(&cmd)));
    cmd["layerTable"] = cmd["renderingReview"]["slots"].clone();
    assert!(!picker(14, Some(&cmd)));
    cmd.as_object_mut().unwrap().remove("layerTable");
    cmd["renderingReview"]["mask"] = json!(1);
    assert!(!picker(14, Some(&cmd)));
}
