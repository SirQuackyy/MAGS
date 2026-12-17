use super::*;

const TEXT: &str = r#"# Pier
name = "pier"
default_blend = 0.375
[[shot]]
id = "a"
duration = 1.0
camera = "dolly-in"
subject = "Lantern"
[[shot]]
id = 'b'  # hero
duration = 2.0
position = [5.0, 1.0, -3.0]
look_at = "Player"
[[shot.triggers]]
at = 0.25
target = "Player"
trigger = "Look"
"#;
fn key(t: f64, x: f64) -> CameraKey {
    CameraKey {
        t,
        offset: [x, 1.25, -2.0],
    }
}

#[test]
fn edits_preserve_director_cues_markdown_and_crlf() -> Result<()> {
    let text = format!("# Notes\n\n\u{60}\u{60}\u{60}toml\n{TEXT}\u{60}\u{60}\u{60}\n\n後記")
        .replace('\n', "\r\n");
    let keys = [key(0.25, 0.125), key(1.5, -3.25)];
    let edit = patch_camera_keys(&text, 1, &keys)?;
    assert_eq!(
        edit.replace(&format!("camera_keys = {}\r\n", inline(&keys)), ""),
        text
    );
    let script = parse(&edit)?;
    assert_eq!(editable_camera_keys(&script, 1)?, keys);
    let p = plan(&script, "demo")?;
    assert_eq!(p.shots[1].camera.space, "world");
    assert_eq!(
        p.shots[1].camera.keys,
        vec![
            key(0.0, 0.125),
            key(0.625, 0.125),
            key(1.875, -3.25),
            key(2.375, -3.25)
        ]
    );
    assert_eq!(p.signals, plan(&parse(TEXT)?, "demo")?.signals);
    assert_eq!(p.signals[0].time, 1.25);
    let changed = patch_camera_keys(&edit, 1, &[key(1.0, 9.0)])?;
    assert_eq!(changed.matches("camera_keys =").count(), 1);
    assert_eq!(parse(&patch_camera_keys(&changed, 1, &[])?)?, parse(TEXT)?);
    Ok(())
}

#[test]
fn single_key_holds_and_resets_do_not_change_presets() -> Result<()> {
    let s = parse(TEXT)?;
    assert_eq!(
        editable_camera_keys(&s, 0)?,
        plan(&s, "demo")?.shots[0].camera.keys
    );
    let source = patch_camera_keys(TEXT, 0, &[key(0.0, 1.0)])?;
    let script = parse(&source)?;
    let p = plan(&script, "demo")?;
    assert_eq!(p.shots[0].camera.space, "subject");
    assert_eq!(p.shots[0].camera.keys, [key(0.0, 1.0), key(1.0, 1.0)]);
    assert_eq!(p.shots[1], plan(&s, "demo")?.shots[1]);
    assert_eq!(parse(&patch_camera_keys(&source, 0, &[])?)?, s);
    Ok(())
}

#[test]
fn reject_invalid_or_unrepresentable_key_sequences() {
    for ks in [
        vec![key(0.0, 1.0); MAX_CAMERA_KEYS + 1],
        vec![key(0.5, 0.0), key(0.5003, 1.0)],
        vec![key(0.5, 0.0), key(0.2, 1.0)],
        vec![key(f64::NAN, 1.0)],
        vec![key(0.0, f64::INFINITY)],
        vec![key(0.0, 1001.0)],
        vec![key(1.001, 2.0)],
        vec![key(-0.02, 2.0)],
    ] {
        assert!(patch_camera_keys(TEXT, 0, &ks).is_err());
    }
    let tracking = TEXT.replace("dolly-in", "tracking");
    assert!(editable_camera_keys(&parse(&tracking).unwrap(), 0).is_err());
    assert!(patch_camera_keys(&tracking, 0, &[key(0.0, 0.0)]).is_err());
    assert!(patch_camera_keys(TEXT, 2, &[key(1.0, 1.0)]).is_err());
}

#[test]
fn new_scripts_are_reeditable_and_preserve_full_precision() -> Result<()> {
    let mut script = parse(TEXT)?;
    script.shots[0].camera_keys = vec![key(1.0 / 30.0, 0.000000125), key(1.0, 0.1234567890123)];
    script.shots[1].camera_keys = vec![key(0.0, 2.0), key(2.0, 4.0)];
    let text = to_toml(&script)?;
    assert_eq!(parse(&text)?, script);
    assert_eq!(
        parse(&patch_camera_keys(&text, 0, &[])?)?.shots[1],
        script.shots[1]
    );
    let shot = &plan(&script, "demo")?.shots[1];
    assert_eq!(
        shot.camera.keys,
        [key(0.0, 2.0), key(0.375, 2.0), key(2.375, 4.0)]
    );
    Ok(())
}

#[test]
fn refuse_loss_of_authored_comments_or_unknown_fields() {
    let text = TEXT.replace(
        "id = 'b'",
        "camera_keys = [ # camera move\n{ t = 0.0, offset = [1.0,2.0,3.0] } ]\nid = 'b'",
    );
    assert!(parse(&text).is_ok());
    assert!(patch_camera_keys(&text, 1, &[key(0.0, 3.0)]).is_err());
    assert!(parse(&text.replace("offset =", "ease = 0.0, offset =")).is_err());
}

#[test]
fn animator_cues_roundtrip_quotes_and_do_not_retime_camera_keys() -> Result<()> {
    let keyed = patch_camera_keys(TEXT, 0, &[key(0.0, 4.0), key(0.75, 6.0)])?;
    let mut trigger = ShotTrigger {
        target: "Stage/Lamp \"A\"".into(),
        trigger: "Dim".into(),
        at: 0.375,
    };
    let staged = patch_shot_triggers(&keyed, 0, &[trigger.clone()])?;
    let p = plan(&parse(&staged)?, "demo")?;
    assert_eq!(p.shots, plan(&parse(&keyed)?, "demo")?.shots);
    assert_eq!(p.signals[0].time, 0.375);
    assert_eq!(p.signals[0].target.as_ref(), Some(&trigger.target));
    trigger.at = 0.725;
    let moved = patch_shot_triggers(&staged, 0, &[trigger.clone()])?;
    assert_eq!(parse(&moved)?.shots[0].triggers, vec![trigger.clone()]);
    assert_eq!(
        parse(&patch_shot_triggers(&moved, 0, &[])?)?,
        parse(&keyed)?
    );
    assert!(moved.ends_with(&TEXT[TEXT.find("[[shot.triggers]]").unwrap()..]));
    trigger.at = 2.0;
    assert!(patch_shot_triggers(&keyed, 0, &[trigger]).is_err());
    Ok(())
}
