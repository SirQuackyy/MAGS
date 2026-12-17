//! Bind the generated playable and its rendered contact sheet to the same
//! compact plan. TOML formatting and comments do not affect this value.
use super::CutscenePlan;
use anyhow::Result;
use serde_json::Value;

pub fn plan_digest(plan: &CutscenePlan) -> Result<String> {
    CutscenePlan::wire_digest(serde_json::to_value(plan)?)
}

impl CutscenePlan {
    // Desktop and standalone MCP builds can unify different serde_json features.
    // Canonicalize all object keys, including maps inside arrays. Never reorder
    // the actual shots, samples, keyframes or cues, or round their numbers here.
    pub(crate) fn wire_digest(mut value: Value) -> Result<String> {
        value.sort_all_objects();
        Ok(crate::golden::sha256_hex(&serde_json::to_vec(&value)?))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cutscene::{parse, plan};

    #[test]
    fn digest_is_identical_with_sorted_or_insertion_order_maps_and_keeps_array_order() {
        let sorted = r#"{"a":0,"shots":[{"offset":[1.125,2.25,3.5],"t":0.625}],"z":"last"}"#;
        let other = r#"{"z":"last","shots":[{"t":0.625,"offset":[1.125,2.25,3.5]}],"a":0}"#;
        let digest = |s: &str| CutscenePlan::wire_digest(serde_json::from_str(s).unwrap()).unwrap();
        assert_eq!(digest(other), crate::golden::sha256_hex(sorted.as_bytes()));
        assert_ne!(
            digest(sorted),
            digest(&other.replace("1.125,2.25", "2.25,1.125"))
        );
        assert_ne!(digest(sorted), digest(&other.replace("0.625", "0.62501")));
    }

    #[test]
    fn comments_are_inert_and_camera_or_controller_changes_require_a_fresh_contact_sheet() {
        let text = r#"[[shot]]
id = "beacon"
duration = 2.0
subject = "Pier/Beacon"
camera_keys = [{t=0.0,offset=[0,1,2]},{t=2.0,offset=[0,2,3]}]
triggers = [{target="Pier/Beacon",trigger="LightUp",at=0.625}]
"#;
        let digest = |s: &str| plan_digest(&plan(&parse(s).unwrap(), "lookout").unwrap()).unwrap();
        let expected = digest(text);
        assert_eq!(expected.len(), 64);
        assert_eq!(digest(&format!("# notes\n{text}")), expected);
        for edit in [
            text.replace("LightUp", "Open"),
            text.replace("0.625", "1.125"),
            text.replace("[0,1,2]", "[0,1.1,2]"),
            format!("{text}camera_interpolation=\"hold\"\n"),
        ] {
            assert_ne!(digest(&edit), expected);
        }
    }
}
