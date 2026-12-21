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
fn adjacent_half_millisecond_keys_stay_distinct_after_blend_and_roundtrip() -> Result<()> {
    let mut script = parse(TEXT)?;
    script.default_blend = 0.5;
    let authored = [key(0.1165, 1.), key(0.1175, 2.)];
    script.shots[1].camera_keys = authored.to_vec();
    let p = plan(&script, "demo")?;
    let clip = &p.shots[1];
    assert_eq!(
        clip.camera.keys,
        [key(0., 1.), key(0.617, 1.), key(0.618, 2.), key(2.5, 2.)]
    );
    assert_eq!(clip.project_camera_keys(&authored, 2.)?, clip.camera.keys);
    assert_eq!(parse(&to_toml(&script)?)?.shots[1].camera_keys, authored);
    Ok(())
}

#[test]
fn start_and_end_holds_contribute_only_distinct_clip_ticks() -> Result<()> {
    let mut script = parse(TEXT)?;
    for (first, last, expected) in [
        (0., 1., vec![0., 1.]),
        (0.1, 1., vec![0., 0.1, 1.]),
        (0., 0.9, vec![0., 0.9, 1.]),
        (0.1, 0.9, vec![0., 0.1, 0.9, 1.]),
        (0.0001, 0.9999, vec![0., 1.]),
    ] {
        script.shots[0].camera_keys = vec![key(first, 1.), key(last, 2.)];
        let p = plan(&script, "demo")?;
        let keys = &p.shots[0].camera.keys;
        assert_eq!(keys.iter().map(|k| k.t).collect::<Vec<_>>(), expected);
        assert_eq!(keys.first().unwrap().offset[0], 1.);
        assert_eq!(keys.last().unwrap().offset[0], 2.);
    }
    Ok(())
}

#[test]
fn fractional_cuts_use_the_published_clip_length_and_refuse_collapsed_neighbors() -> Result<()> {
    let mut s = parse(TEXT)?;
    s.shots[0].duration = 0.1006;
    s.shots[1].duration = 0.1006;
    s.shots[1].triggers.clear();
    s.default_blend = 0.05;
    s.shots[1].camera_keys = vec![key(0., 1.), key(0.1006, 2.)];
    let p = plan(&s, "demo")?;
    let shot = &p.shots[1];
    assert_eq!(
        (shot.clip_start, shot.start, shot.end),
        (0.051, 0.101, 0.201)
    );
    assert_eq!(
        shot.camera.keys,
        [key(0., 1.), key(0.05, 1.), key(0.15, 2.)]
    );
    // Local 100 and 101 ms cannot both occupy the end of this 100 ms shot.
    let collision = [key(0.0996, 1.), key(0.1006, 2.)];
    assert!(shot.project_camera_keys(&collision, 0.1006).is_err());
    s.shots[1].camera_keys = collision.to_vec();
    assert!(validate(&s, "demo")
        .iter()
        .any(|p| p.contains("millisecond clock")));
    assert!(plan(&s, "demo").is_err());
    Ok(())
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

fn cue(target: &str, trigger: &str, at: f64) -> ShotTrigger {
    ShotTrigger {
        target: target.into(),
        trigger: trigger.into(),
        at,
    }
}

#[test]
fn generated_trigger_tables_support_add_edit_remove_and_reopen() -> Result<()> {
    let first = cue("Stage/Lamp #1", "Light", 0.125);
    let last = cue("Stage/Lamp #2", "Dim", 0.95);
    for with_camera in [false, true] {
        let mut middle = cue("Stage/灯 #3 \"director's\" lamp", "Turn", 0.375);
        let mut script = parse(TEXT)?;
        script.shots[0].triggers = vec![first.clone(), last.clone()];
        if with_camera {
            script.shots[0].camera_keys = vec![key(0.125, 1.0), key(0.75, 2.5)];
        }
        let generated = to_toml(&script)?;
        assert_eq!(generated.matches("[[shot.triggers]]").count(), 3);
        let mut cues = vec![first.clone(), middle.clone(), last.clone()];
        let inserted = patch_shot_triggers(&generated, 0, &cues)?;
        assert_eq!(parse(&inserted)?.shots[0].triggers, cues);
        assert_eq!(patch_shot_triggers(&inserted, 0, &cues)?, inserted);
        middle.at = 13.0 / 30.0;
        middle.target = "Stage/\"North\" #4".into();
        cues[1] = middle.clone();
        let edited = patch_shot_triggers(&inserted, 0, &cues)?;
        let plan = plan(&parse(&edited)?, "demo")?;
        assert_eq!(plan.signals[1].time, 0.433);
        assert_eq!(plan.signals[1].target.as_ref(), Some(&middle.target));
        assert_eq!(parse(&edited)?.shots[0].triggers, cues);
        // Removing the one inserted table must restore the original bytes.
        let removed = patch_shot_triggers(&edited, 0, &script.shots[0].triggers)?;
        assert_eq!(removed, generated);
        let empty = patch_shot_triggers(&removed, 0, &[])?;
        let again = patch_shot_triggers(&empty, 0, &script.shots[0].triggers)?;
        assert_eq!(parse(&again)?, script);
        assert_eq!(
            parse(&patch_shot_triggers(&again, 0, &[])?)?.shots[1],
            script.shots[1]
        );
    }
    Ok(())
}

#[test]
fn nested_cues_preserve_interleaved_tables_markdown_and_line_endings() -> Result<()> {
    let first = "[[shot.triggers]]\nat = 0.25\ntarget = \"Player\"\ntrigger = \"Look\"\n";
    let last = "  [[shot.triggers]]\n  trigger = 'Wave'\n  target = 'Player #2'\n";
    let between =
        "\n# Keep this dialogue exactly.\n[[shot.dialogue]]\nline = 'Hello'\nat = 0.5\n\n";
    let after = "\n[[shot.signals]]\nname = 'Action'\nat = 1.0\n";
    let source = format!("前書き\n```toml\n{TEXT}{between}{last}{after}```\n# 尾声");
    for eol in ["\n", "\r\n"] {
        let text = source.replace('\n', eol);
        let cues = [cue("Player", "Look", 0.25), cue("Player #2", "Wave", 0.75)];
        let changed = patch_shot_triggers(&text, 1, &cues)?;
        assert!(changed.contains(&format!("{first}{between}").replace('\n', eol)));
        assert!(changed.ends_with(&format!("{after}```\n# 尾声").replace('\n', eol)));
        assert_eq!(parse(&changed)?.shots[1].triggers, cues);
        if eol == "\r\n" {
            assert!(!changed.replace(eol, "").contains('\n'));
        }
        assert_eq!(
            patch_shot_triggers(&text, 1, &[])?,
            source
                .replace(first, "")
                .replace(last, "")
                .replace('\n', eol)
        );
    }
    Ok(())
}

#[test]
fn nested_append_and_replace_preserve_missing_final_newline() -> Result<()> {
    let text = TEXT.trim_end_matches('\n');
    let mut cues = parse(text)?.shots[1].triggers.clone();
    cues.push(cue("Player #3", "Wave", 1.0));
    let added = patch_shot_triggers(text, 1, &cues)?;
    assert!(added.starts_with(text) && !added.ends_with('\n'));
    cues[1].at = 1.125;
    let edited = patch_shot_triggers(&added, 1, &cues)?;
    assert!(!edited.ends_with('\n'));
    assert_eq!(parse(&edited)?.shots[1].triggers, cues);
    Ok(())
}

#[test]
fn quoted_hashes_are_data_but_real_trigger_comments_are_never_erased() -> Result<()> {
    let a = cue("Stage/Actor's \"Lamp #3\"", "Dim", 0.25);
    let b = cue("Stage/灯 #4", "Bright", 0.75);
    let inline = patch_shot_triggers(TEXT, 0, std::slice::from_ref(&a))?;
    let changed = patch_shot_triggers(&inline, 0, std::slice::from_ref(&b))?;
    assert_eq!(parse(&changed)?.shots[0].triggers, [b.clone()]);
    let trailing = changed.replace("}]\n", "}] # keep outside array\n");
    assert!(patch_shot_triggers(&trailing, 0, &[])?.contains("triggers = [] # keep outside array"));
    for (text, index) in [
        (inline.replace("triggers = [", "triggers = [ # hold\n"), 0),
        (
            TEXT.replace("[[shot.triggers]]", "[[shot.triggers]] # director"),
            1,
        ),
        (TEXT.replace("at = 0.25", "at = 0.25\n# keep this"), 1),
        (
            TEXT.replace("trigger = \"Look\"", "trigger = \"Look\" # last field"),
            1,
        ),
    ] {
        let original = parse(&text)?;
        assert_eq!(
            patch_shot_triggers(&text, index, &original.shots[index].triggers)?,
            text
        );
        for edit in [vec![], vec![b.clone()]] {
            assert!(patch_shot_triggers(&text, index, &edit)
                .unwrap_err()
                .to_string()
                .contains("commented"));
        }
    }
    Ok(())
}

#[test]
fn generated_trigger_edits_reject_invalid_objects_parameters_and_times() -> Result<()> {
    let generated = to_toml(&parse(TEXT)?)?;
    for bad in [
        cue("Player", "Wave", -0.1),
        cue("Player", "Wave", 2.01),
        cue("Player", "Wave", f64::NAN),
        cue("Player", "Wave", f64::INFINITY),
        cue(" Player", "Wave", 0.5),
        cue("Player\nLamp", "Wave", 0.5),
        cue("Stage/../Player", "Wave", 0.5),
        cue("Stage/./Player", "Wave", 0.5),
        cue("Stage//Player", "Wave", 0.5),
        cue("Player", "", 0.5),
        cue("Player", "Not a token", 0.5),
    ] {
        assert!(patch_shot_triggers(&generated, 1, &[bad]).is_err());
    }
    assert!(patch_shot_triggers(&generated, 2, &[]).is_err());
    assert!(patch_shot_triggers(
        &generated,
        1,
        &vec![cue("Lamp", "Look", 0.5); MAX_SIGNALS + 1]
    )
    .is_err());
    Ok(())
}

#[test]
fn changing_one_nested_timestamp_replaces_only_its_number() -> Result<()> {
    let text = TEXT
        .replace("at = 0.25", "    at  =  0.25000  ")
        .replace("target = \"Player\"", "target  =  'Player #2'")
        .replace("trigger = \"Look\"", "trigger='Look'")
        .replace('\n', "\r\n");
    let moved = patch_shot_triggers(&text, 1, &[cue("Player #2", "Look", 0.625)])?;
    assert_eq!(moved, text.replace("0.25000", "0.625"));
    let replacement = cue("Stage/New \"hero\" #3", "TurnAround", 1.875);
    let edited = patch_shot_triggers(&moved, 1, std::slice::from_ref(&replacement))?;
    assert_eq!(parse(&edited)?.shots[1].triggers, [replacement]);
    assert!(edited.contains("    at  =  1.875  \r\n"));
    Ok(())
}

#[test]
fn auto_reproduces_the_legacy_plan_bytes_and_accepts_missing_fields() -> Result<()> {
    const LEGACY: &str = concat!(
        r#"{"version":1,"name":"demo","title":"demo","scene":null,"duration":1.0,"letterbox":0.0,"#,
        r#""assetDir":"Assets/_Project/Cutscenes/demo","timelinePath":"Assets/_Project/Cutscenes/demo/demo.playable","#,
        r#""signalsDir":"Assets/_Project/Cutscenes/demo/Signals","rootName":"Cutscene_demo","#,
        r#""shots":[{"id":"a","index":0,"start":0.0,"end":1.0,"clipStart":0.0,"blendIn":0.0,"#,
        r#""camera":{"preset":"medium","fov":40.0,"space":"subject","subject":"Lamp","lookAt":null,"#,
        r#""lookHeight":1.4,"lookForward":false,"follow":false,"keys":[{"t":0.0,"offset":[0.0,1.6,3.5]},"#,
        r#"{"t":1.0,"offset":[0.0,1.6,3.5]}]},"description":""}],"fadeKeys":[],"audio":[],"#,
        r#""animations":[],"signals":[],"warnings":[]}"#
    );
    let decoded: CutscenePlan = serde_json::from_str(LEGACY)?;
    assert_eq!(
        decoded.shots[0].camera_interpolation,
        CameraInterpolation::Auto
    );
    let source = "[[shot]]\nid = 'a'\nduration = 1.0\nsubject = 'Lamp'\n";
    for suffix in ["", "camera_interpolation = 'auto'\n"] {
        let script = parse(&format!("{source}{suffix}"))?;
        assert!(!to_toml(&script)?.contains("camera_interpolation"));
        let p = plan(&script, "demo")?;
        assert_eq!(p, decoded);
        assert_eq!(serde_json::to_string(&p)?, LEGACY);
    }
    Ok(())
}

#[test]
fn camera_interpolation_is_shot_local_and_does_not_change_projection_or_cues() -> Result<()> {
    use CameraInterpolation::{Auto, Hold, Linear};
    let keys = [key(0.25, 0.125), key(1.5, -3.25)];
    let auto = patch_camera_keys(TEXT, 1, &keys)?;
    let reference = plan(&parse(&auto)?, "demo")?;
    let mut text = TEXT.to_owned();
    for mode in [Linear, Hold] {
        text = patch_camera_motion(&text, 1, &keys, mode)?;
        let script = parse(&text)?;
        assert_eq!(parse(&to_toml(&script)?)?, script);
        let mut p = plan(&script, "demo")?;
        let wire = serde_json::to_value(&p)?;
        assert!(wire["shots"][0].get("cameraInterpolation").is_none());
        assert_eq!(wire["shots"][1]["cameraInterpolation"], mode.name());
        assert!(wire["shots"][1]["camera"]
            .get("cameraInterpolation")
            .is_none());
        assert_eq!(serde_json::from_value::<CutscenePlan>(wire)?, p);
        assert_eq!(p.shots[1].camera_interpolation, mode);
        p.shots[1].camera_interpolation = Auto;
        assert_eq!(p, reference);
        assert_eq!(patch_camera_motion(&text, 1, &keys, mode)?, text);
        assert_eq!(patch_camera_motion(&text, 1, &keys, Auto)?, auto);
        let changed = patch_camera_keys(&text, 1, &[key(1., 4.)])?;
        assert_eq!(parse(&changed)?.shots[1].camera_interpolation, mode);
        assert_eq!(patch_camera_keys(&changed, 1, &[])?, TEXT);
    }
    Ok(())
}

#[test]
fn interpolation_and_keys_reset_together_without_disturbing_the_document() -> Result<()> {
    use CameraInterpolation::{Auto, Hold, Linear};
    let text = format!("前書き\n\u{60}\u{60}\u{60}toml\n{TEXT}\u{60}\u{60}\u{60}\n後記")
        .replace("id = 'b'", "  id = 'b'")
        .replace('\n', "\r\n");
    let first = [key(0.125, 1.0), key(0.75, 2.5)];
    let draft = patch_camera_motion(&text, 1, &first, Linear)?;
    assert!(draft.contains("\r\n  camera_interpolation = \"linear\"\r\n  id = 'b'"));
    assert!(!draft.replace("\r\n", "").contains('\n'));
    let replacement = [key(1. / 30., 0.000000125)];
    let changed = patch_camera_motion(&draft, 1, &replacement, Hold)?;
    assert_eq!(parse(&changed)?.shots[1].camera_keys, replacement);
    assert_eq!(patch_camera_motion(&changed, 1, &[], Auto)?, text);
    Ok(())
}

#[test]
fn changing_only_interpolation_preserves_annotated_keys_and_field_comments() -> Result<()> {
    use CameraInterpolation::{Auto, Hold, Linear};
    let text = TEXT.replace(
        "id = 'b'",
        "camera_interpolation  =  'linear' # director's note\ncamera_keys = [ # mark\n{t=0.25,offset=[1.0,2.0,3.0]}]\nid = 'b'",
    );
    let script = parse(&text)?;
    let keys = &script.shots[1].camera_keys;
    assert_eq!(patch_camera_motion(&text, 1, keys, Linear)?, text);
    let held = patch_camera_motion(&text, 1, keys, Hold)?;
    assert_eq!(held, text.replace("'linear'", "\"hold\""));
    let auto = patch_camera_motion(&held, 1, keys, Auto)?;
    assert_eq!(auto, text.replace("'linear'", "\"auto\""));
    assert!(patch_camera_motion(&held, 1, &[], Auto).is_err());
    assert!(patch_camera_motion(&held, 1, &[key(0., 1.)], Linear).is_err());
    Ok(())
}

#[test]
fn invalid_interpolation_never_builds_or_partially_updates_camera_keys() -> Result<()> {
    use CameraInterpolation::{Hold, Linear};
    let bad = TEXT.replace("id = 'b'", "camera_interpolation = 'hold'\nid = 'b'");
    assert!(parse(&bad.replace("'hold'", "'smooth'")).is_err());
    let s = parse(&bad)?;
    assert!(plan(&s, "demo")
        .unwrap_err()
        .to_string()
        .contains("camera_keys"));
    assert!(to_toml(&s).is_err());
    assert!(patch_camera_motion(&bad, 1, &[], Hold).is_err());
    let tracking = TEXT.replace("dolly-in", "tracking");
    for mode in [Linear, Hold] {
        assert!(patch_camera_motion(TEXT, 0, &[], mode).is_err());
        assert!(patch_camera_motion(&tracking, 0, &[key(0., 1.)], mode).is_err());
        assert!(patch_camera_motion(TEXT, 0, &[key(2., 1.)], mode).is_err());
        assert!(patch_camera_motion(TEXT, 2, &[key(0., 1.)], mode).is_err());
    }
    Ok(())
}
