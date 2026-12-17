//! Bind the generated playable and its rendered contact sheet to the same
//! compact plan. TOML formatting and comments do not affect this value.
use super::CutscenePlan;
use anyhow::Result;
use sha2::{Digest, Sha256};

pub fn plan_digest(plan: &CutscenePlan) -> Result<String> {
    // Hash the same JSON object that travels inside the request envelope.
    let encoded = serde_json::to_vec(&serde_json::to_value(plan)?)?;
    Ok(format!("{:x}", Sha256::digest(encoded)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cutscene::{parse, plan};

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
