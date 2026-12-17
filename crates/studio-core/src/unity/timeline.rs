//! Preserve the public role-scoped tool name. Versioned internal commands
//! prevent queued requests being silently accepted by a downgraded bridge.
use super::{BridgeResponse, UnityBridge};
use crate::cutscene::CutscenePlan;
use anyhow::{ensure, Context, Result};
use serde_json::Value;
use std::path::Path;

pub(super) fn command<'a>(original: &'a str, args: &Value) -> Result<&'a str> {
    let mapped = match original {
        "cutscene_build" | "cutscene_build_curves" | "cutscene_build_verified" => {
            "cutscene_build_verified"
        }
        "cutscene_preview" | "cutscene_preview_verified" => "cutscene_preview_verified",
        _ => return Ok(original),
    };
    if args.get("planSha256").is_none() && original != mapped {
        return Ok(original);
    }
    let digest = args["planSha256"]
        .as_str()
        .context("Missing Timeline plan digest")?;
    ensure!(
        digest.len() == 64
            && digest
                .bytes()
                .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase()),
        "Invalid Timeline plan digest"
    );
    if mapped == "cutscene_build_verified" {
        let body = args
            .get("plan")
            .filter(|p| p.is_object())
            .context("Missing reviewed Timeline plan")?;
        ensure!(
            digest == CutscenePlan::wire_digest(body.clone())?,
            "Reviewed Timeline plan changed before dispatch."
        );
    } else {
        ensure!(
            args["timelinePath"]
                .as_str()
                .is_some_and(|p| p.starts_with("Assets/")
                    && p.ends_with(".playable")
                    && !p.contains('\\')
                    && p.split('/').all(|s| !matches!(s, "" | "." | ".."))),
            "Missing generated Timeline path"
        );
    }
    Ok(mapped)
}

pub(super) fn verified(name: &str) -> bool {
    matches!(
        name,
        "cutscene_build_verified" | "cutscene_preview_verified"
    )
}

pub(super) fn verify_reply(
    project: &Path,
    command: &str,
    args: &Value,
    reply: &BridgeResponse,
) -> Result<()> {
    if !reply.ok || !verified(command) {
        return Ok(());
    }
    ensure!(reply.error.is_none() && reply.result["error"].is_null()
        && reply.result["planVerified"]==true && reply.result["planSha256"]==args["planSha256"],
        "Unity did not verify this Timeline revision. Inspect the result in Unity before issuing another request.");
    // The reviewed plan digest alone does not cover an explicit scene
    // override or attest that Unity actually saved the requested output.
    let build = command == "cutscene_build_verified";
    let result = &reply.result;
    let plan = &args["plan"];
    let timeline = if build {
        &plan["timelinePath"]
    } else {
        &args["timelinePath"]
    };
    let root = if build {
        &plan["rootName"]
    } else {
        &args["root"]
    };
    let expected_scene = args["scenePath"]
        .as_str()
        .or_else(|| plan["scene"].as_str());
    let save = build && args["save"].as_bool().unwrap_or(true);
    ensure!(
        timeline.as_str().is_some_and(|s| !s.is_empty()) && result["timeline"] == *timeline
            && root.as_str().is_some_and(|s| !s.is_empty()) && result["root"] == *root,
        "Unity returned a different Timeline or director. Inspect the result in Unity before retrying."
    );
    let scene = result["scene"]
        .as_str()
        .context("Missing Timeline scene identity.")?;
    ensure!(
        expected_scene.is_none_or(|expected| expected == scene)
            && ((!save && scene.is_empty())
                || (scene.starts_with("Assets/")
                    && scene.ends_with(".unity")
                    && !scene.contains('\\')
                    && scene
                        .split('/')
                        .all(|part| !matches!(part, "" | "." | ".."))
                    && crate::guard::resolve_in_root(project, scene)
                        .is_ok_and(|(_, rel)| rel == scene))),
        "Unity returned an unexpected Timeline scene. Inspect the scene in Unity before retrying."
    );
    if build {
        ensure!(!save || result["saved"] == true,
            "Timeline built, but Unity did not confirm saving the scene. Inspect the open scene before retrying.");
        ensure!(save || result["saved"] != true,
            "Unity saved the scene despite a request to leave it open unsaved. Inspect the scene before retrying.");
        // The role merge gate consumes these paths. The bridge can only emit
        // the reviewed playable and its immediate SignalAsset children.
        let assets = result["assets"]
            .as_array()
            .context("Missing Timeline output list.")?;
        let signals = plan["signalsDir"]
            .as_str()
            .context("Missing reviewed signal directory.")?;
        ensure!(assets.first() == Some(timeline)
            && assets.iter().skip(1).all(|value| value.as_str().is_some_and(|path|
                path.rsplit_once('/').is_some_and(|(dir, file)| dir == signals
                    && !file.contains('\\') && file.len() > ".signal".len() && file.ends_with(".signal"))
                && crate::guard::resolve_in_root(project,path).is_ok_and(|(_, rel)| rel == path))),
            "Unity reported unrelated Timeline outputs. Inspect the generated assets before retrying.");
    } else {
        verify_frames(project, args, reply)?;
    }
    Ok(())
}

fn verify_frames(project: &Path, args: &Value, reply: &BridgeResponse) -> Result<()> {
    let times = args["times"]
        .as_array()
        .context("Missing requested Timeline samples.")?;
    let frames = reply.result["frames"]
        .as_array()
        .context("Missing Timeline frames.")?;
    ensure!(
        (1..=crate::cutscene::MAX_SHOTS).contains(&times.len()) && times.len() == frames.len(),
        "Unity returned {} frames for {} requested Timeline samples.",
        frames.len(),
        times.len()
    );
    let width = args["width"]
        .as_u64()
        .filter(|n| (64..=1920).contains(n))
        .context("Invalid Timeline frame width.")?;
    let height = args["height"]
        .as_u64()
        .filter(|n| (36..=1080).contains(n))
        .context("Invalid Timeline frame height.")?;
    ensure!(
        reply.result["width"] == width && reply.result["height"] == height,
        "Unity returned a different Timeline preview size."
    );
    let shots = project.canonicalize()?.join("Library/AgentBridge/shots");
    for (i, (sample, frame)) in times.iter().zip(frames).enumerate() {
        let shot = sample["shot"]
            .as_str()
            .filter(|s| !s.is_empty())
            .context("Missing requested shot.")?;
        let at = sample["t"]
            .as_f64()
            .context("Missing requested Timeline time.")?;
        // The bridge reports Math.Round(t, 3). Allow up to half a millisecond
        // (plus representation noise), never an adjacent millisecond sample.
        ensure!(
            frame["error"].is_null()
                && frame["shot"].as_str() == Some(shot)
                && at.is_finite()
                && at >= 0.
                && frame["t"]
                    .as_f64()
                    .is_some_and(|t| t >= 0. && (t - at).abs() <= 0.000_500_001),
            "Timeline sample {} is missing, failed or belongs to another shot or time.",
            i + 1
        );
        let expected = shots.join(format!("{}_{i:02}.png", reply.id));
        let path = Path::new(
            frame["path"]
                .as_str()
                .context("Missing Timeline image path.")?,
        );
        ensure!(
            path.is_absolute() && !path.is_symlink()
                && path.canonicalize().is_ok_and(|file| file == expected)
                && path.metadata().is_ok_and(|m| m.is_file() && m.len() > 0)
                && image::image_dimensions(path).is_ok_and(|size| size == (width as u32, height as u32))
                // The contact sheet composer otherwise substitutes a blank tile for corrupt images.
                && image::open(path).is_ok(),
            "Missing or unrelated Timeline image for sample {}.",
            i + 1
        );
    }
    Ok(())
}

impl UnityBridge {
    pub(super) fn require_timeline_proof(&self) -> Result<()> {
        let h = self.heartbeat().context(
            "Connect the correct Unity Editor before building or previewing a Timeline.",
        )?;
        ensure!(h.cutscene_provenance == Some(1),"Update AgentBridge in the attached project to protect edited Timeline tracks and verify preview frames.");
        self.require_ready_timeline(&h)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::unity::CallOptions;
    use serde_json::json;
    use std::{fs, time::Duration};

    #[test]
    fn guarded_wire_commands_bind_the_plan_and_require_the_matching_receipt() {
        let plan = json!({"shots":[{"id":"lamp"}], "rootName":"Cutscene_Lamp",
            "timelinePath":"Assets/Lamp.playable", "signalsDir":"Assets/Signals", "scene":"Assets/Pier.unity"});
        let digest = CutscenePlan::wire_digest(plan.clone()).unwrap();
        let mut args = json!({"plan":plan,"planSha256":digest});
        let build = command("cutscene_build", &args).unwrap();
        assert_eq!(build, "cutscene_build_verified");
        let mut resp: BridgeResponse = serde_json::from_value(
            json!({"id":"a","ok":true,"result":{"planSha256":digest,"planVerified":true,
                "timeline":"Assets/Lamp.playable", "root":"Cutscene_Lamp", "scene":"Assets/Pier.unity",
                "assets":["Assets/Lamp.playable","Assets/Signals/LightUp.signal"], "saved":true}}),
        )
        .unwrap();
        verify_reply(Path::new("."), build, &args, &resp).unwrap();
        for (key, value) in [
            ("root", json!("Cutscene_Wrong")),
            ("timeline", json!("Assets/Wrong.playable")),
            ("scene", json!("Assets/Other.unity")),
            ("scene", Value::Null),
            ("saved", json!(false)),
            ("saved", Value::Null),
            (
                "assets",
                json!(["Assets/Lamp.playable", "Assets/Other/LightUp.signal"]),
            ),
            (
                "assets",
                json!(["Assets/Lamp.playable", "Assets/Signals/../LightUp.signal"]),
            ),
            (
                "assets",
                json!(["Assets/Lamp.playable", "Assets/Signals/Other.unity"]),
            ),
            ("assets", json!([])),
        ] {
            let mut wrong = resp.clone();
            wrong.result[key] = value;
            assert!(
                verify_reply(Path::new("."), build, &args, &wrong).is_err(),
                "{key}"
            );
        }
        let mut overridden = args.clone();
        overridden["scenePath"] = json!("Assets/Other.unity");
        overridden["save"] = json!(false);
        assert!(verify_reply(Path::new("."), build, &overridden, &resp).is_err());
        let mut unsaved = resp.clone();
        unsaved.result["scene"] = json!("Assets/Other.unity");
        assert!(verify_reply(Path::new("."), build, &overridden, &unsaved).is_err());
        unsaved.result["saved"] = json!(false);
        verify_reply(Path::new("."), build, &overridden, &unsaved).unwrap();
        resp.result["planVerified"] = json!(false);
        assert!(verify_reply(Path::new("."), build, &args, &resp).is_err());
        resp.result["planVerified"] = json!(true);
        resp.result["planSha256"] = json!("f".repeat(64));
        assert!(verify_reply(Path::new("."), build, &args, &resp).is_err());
        args["plan"]["shots"][0]["id"] = json!("changed");
        assert!(command("cutscene_build", &args).is_err());
        assert!(command("cutscene_preview", &args).is_err());
        args["timelinePath"] = json!("Assets/Cutscenes/lamp.playable");
        assert_eq!(
            command("cutscene_preview", &args).unwrap(),
            "cutscene_preview_verified"
        );
        assert_eq!(
            command("cutscene_preview", &json!({})).unwrap(),
            "cutscene_preview"
        );
        assert!(command("cutscene_preview_verified", &json!({})).is_err());
    }

    #[test]
    fn protected_previews_match_all_one_hundred_samples_in_order_and_ignore_no_errors() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        let shots = root.join("Library/AgentBridge/shots");
        fs::create_dir_all(&shots).unwrap();
        let digest = "1".repeat(64);
        let mut times = vec![];
        let mut frames = vec![];
        for i in 0..100 {
            let time = i as f64 + 0.125;
            let shot = format!("shot{i}");
            let image = shots.join(format!("test_{i:02}.png"));
            image::RgbaImage::new(64, 36).save(&image).unwrap();
            times.push(json!({"shot":shot,"t":time}));
            frames.push(json!({"shot":shot,"t":time,"path":image}));
        }
        let args = json!({"planSha256":digest,"times":times,"width":64,"height":36,
            "root":"Cutscene_Lamp","timelinePath":"Assets/Lamp.playable","scenePath":"Assets/Pier.unity"});
        let good: BridgeResponse = serde_json::from_value(json!({
            "id":"test","ok":true,"result":{"planVerified":true,"planSha256":digest,"frames":frames,
            "root":"Cutscene_Lamp","timeline":"Assets/Lamp.playable","scene":"Assets/Pier.unity","width":64,"height":36}
        }))
        .unwrap();
        let check =
            |reply: &BridgeResponse| verify_reply(&root, "cutscene_preview_verified", &args, reply);
        check(&good).unwrap();
        for (key, value) in [
            ("root", json!("Cutscene_Drift")),
            ("scene", json!("Assets/Other.unity")),
            ("timeline", json!("Assets/Other.playable")),
            ("timeline", Value::Null),
            ("width", json!(128)),
            ("height", Value::Null),
        ] {
            let mut wrong = good.clone();
            wrong.result[key] = value;
            assert!(check(&wrong).is_err(), "{key}");
        }
        for (key, value) in [
            ("shot", json!("wrong")),
            ("t", json!(0.126)),
            ("t", Value::Null),
            ("error", json!("no camera")),
            ("path", frames[1]["path"].clone()),
            ("path", Value::Null),
        ] {
            let mut changed = good.clone();
            changed.result["frames"][0][key] = value;
            assert!(check(&changed).is_err(), "{key}");
        }
        let mut changed = good.clone();
        changed.result["frames"][0]["t"] = json!(0.12499999999999999);
        check(&changed).unwrap();
        changed.result["frames"]
            .as_array_mut()
            .unwrap()
            .push(frames[0].clone());
        assert!(check(&changed).is_err());
        changed.result["frames"]
            .as_array_mut()
            .unwrap()
            .truncate(64);
        assert!(check(&changed).is_err());
        fs::write(shots.join("test_00.png"), b"corrupt").unwrap();
        assert!(check(&good).is_err());
        image::RgbaImage::new(64, 36)
            .save(shots.join("test_00.png"))
            .unwrap();
        fs::remove_file(shots.join("test_99.png")).unwrap();
        assert!(check(&good).is_err());
    }

    #[tokio::test]
    async fn protected_requests_cannot_start_an_automatic_or_explicit_batch_editor() {
        let temp = tempfile::tempdir().unwrap();
        let b = UnityBridge::new(temp.path(), Some(temp.path().join("absent-editor")));
        let opts = CallOptions {
            allow_batch: true,
            ..Default::default()
        };
        let plan = json!({"shots":[{"t":1,"id":"arrival"}]});
        let hash = CutscenePlan::wire_digest(plan.clone()).unwrap();
        let build = json!({"plan":plan,"planSha256":hash});
        let preview = json!({"timelinePath":"Assets/Test.playable","planSha256":hash});
        for (command, args) in [("cutscene_build", build), ("cutscene_preview", preview)] {
            for result in [
                b.call(command, args.clone(), &opts).await,
                b.call_batch(command, args, &opts).await,
            ] {
                assert!(result
                    .unwrap_err()
                    .to_string()
                    .contains("attached Unity Editor"));
            }
        }
        assert!(!temp.path().join(".gamedev-studio").exists());
        assert!(!b.mailbox().exists());
    }

    #[tokio::test]
    async fn legacy_editor_and_post_wait_source_race_publish_no_message() {
        let temp = tempfile::tempdir().unwrap();
        let b = UnityBridge::new(temp.path(), None);
        let mb = b.mailbox();
        fs::create_dir_all(&mb).unwrap();
        let args = json!({"timelinePath":"Assets/Test.playable","planSha256":"a".repeat(64)});
        let mut hb =
            json!({"projectPath":temp.path(),"utcMs":crate::db::now_ms(),"pid":88,"protocol":1});
        let opts = CallOptions {
            timeout: Duration::from_millis(150),
            allow_batch: false,
            ..Default::default()
        };
        fs::write(mb.join("heartbeat.json"), hb.to_string()).unwrap();
        let err = b
            .call_live("cutscene_preview", args.clone(), &opts)
            .await
            .unwrap_err();
        assert!(err.to_string().contains("AgentBridge"));
        hb["cutsceneProvenance"] = json!(1);
        fs::write(mb.join("heartbeat.json"), hb.to_string()).unwrap();
        let err = b
            .call_live_checked("cutscene_preview", args, &opts, || {
                anyhow::bail!("source changed")
            })
            .await
            .unwrap_err();
        assert!(err.to_string().contains("source changed"));
        assert_eq!(fs::read_dir(mb.join("inbox")).unwrap().count(), 0);
    }
}
