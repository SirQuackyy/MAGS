//! Optional read-only Bell replay. Follow the exact FixedJoint dependency
//! and return via both input routes. Never confirm either component.
use super::*;

const JOINT: &str = "UnityEngine.FixedJoint";
const BODY: &str = "UnityEngine.Rigidbody";

fn check(test: &Replay, cx: &mut AsyncApp, step: &str, source: &Value, target: bool) -> Result<()> {
    test.clean(cx, |c| {
        let page = &c.catalog;
        let row = &page["items"][0];
        let joint = &source["items"][0];
        let expected = if target { BODY } else { JOINT };
        ensure!(
            c.field.is_none()
                && c.confirm.is_none()
                && !c.pending
                && c.notice.is_empty()
                && page["signature"]
                    .as_str()
                    .is_some_and(|s| s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit()))
                && page["signature"] == source["signature"]
                && page["page"] == 0
                && page["query"] == expected
                && row["type"]
                    .as_str()
                    .and_then(|s| s.split_once(','))
                    .map(|(name, _)| name)
                    == Some(expected),
            "Unexpected prerequisite page at {step}"
        );
        if target {
            ensure!(
                row["type"] == joint["prerequisite"]
                    && row["reason"] == ""
                    && row["prerequisite"].is_null(),
                "Wrong or unavailable required component at {step}"
            );
        } else {
            ensure!(
                source == page
                    && row["reason"].as_str().is_some_and(|s| !s.is_empty())
                    && row["prerequisite"]
                        .as_str()
                        .is_some_and(|s| s.starts_with("UnityEngine.Rigidbody,")),
                "Missing or stale FixedJoint prerequisite at {step}"
            );
        }
        println!(
            "MAGS_REQUIRED_PAGE {}",
            json!({"step":step, "revision":test.revision, "query":expected,
            "signature":page["signature"], "eligible":target})
        );
        Ok(())
    })
}

pub(super) async fn run(test: &Replay, cx: &mut AsyncApp) -> Result<()> {
    test.search(cx, Some(JOINT)).await?;
    let source = test.clean(cx, |c| Ok(c.catalog.clone()))?;
    check(test, cx, "source", &source, false)?;
    test.picker_key(cx, Spot::Row(0), "key-required", "enter")
        .await?;
    check(test, cx, "keyboard", &source, true)?;
    test.picker_key(cx, Spot::Row(0), "key-required-back", "backspace")
        .await?;
    check(test, cx, "key-back", &source, false)?;
    test.press(cx, "component-required-rigidbody").await?;
    check(test, cx, "pointer", &source, true)?;
    test.press(cx, "component-required-back").await?;
    check(test, cx, "button-back", &source, false)?;
    test.picker_key(cx, Spot::Row(0), "key-required-close", "escape")
        .await?;
    test.clean(cx, |c| {
        ensure!(c.catalog.is_null() && c.confirm.is_none() && c.field.is_none());
        Ok(())
    })
}
