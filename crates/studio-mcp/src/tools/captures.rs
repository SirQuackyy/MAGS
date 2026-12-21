//! One-shot camera survey. The bridge owns filenames, never the caller.
use super::*;
use anyhow::ensure;
use std::collections::BTreeSet;

pub(super) fn schema() -> Value {
    let triple = json!({"type":"array","minItems":3,"maxItems":3,"items":{"type":"number"}});
    json!({"type":"array","minItems":1,"maxItems":80,
        "description":"Batch only. Provide id alone for the saved camera, or id, position, forward, up and verticalFov. Optional roots map unique scene root names to world yaw around the origin followed by translation. Transforms reset after each PNG.",
        "items":{"type":"object","required":["id"],"additionalProperties":false,
        "properties":{"id":{"type":"string","pattern":"^[A-Za-z0-9_+-]{1,96}$"},
         "position":triple,"forward":triple,"up":triple,"verticalFov":{"type":"number","minimum":1,"maximum":170},
         "roots":{"type":"object","maxProperties":16,"additionalProperties":{"type":"object","required":["translation","yaw"],
              "properties":{"translation":triple,"yaw":{"type":"number","minimum":-360,"maximum":360}},"additionalProperties":false}}}}})
}

fn vector(v: &Value) -> Result<[f64; 3]> {
    let a: [f64; 3] =
        serde_json::from_value(v.clone()).context("Expected a three-component vector")?;
    ensure!(
        a.iter().all(|x| x.abs() <= 100000.),
        "Capture coordinate outside limits"
    );
    Ok(a)
}

pub(super) fn validate(args: &Value) -> Result<()> {
    let Some(shots) = args.get("captures") else {
        return Ok(());
    };
    ensure!(
        args["view"] == "camera" && args["scenePath"].is_string(),
        "captures requires a saved scene and view=camera"
    );
    let shots = shots.as_array().context("Expected a capture list")?;
    let w = args["width"].as_u64().unwrap_or(0);
    let h = args["height"].as_u64().unwrap_or(0);
    ensure!(
        (1..=80).contains(&shots.len())
            && (16..=4096).contains(&w)
            && (16..=4096).contains(&h)
            && w * h * shots.len() as u64 <= 180_000_000,
        "Use 1-80 captures with 16-4096 pixels per side and up to 180 million total pixels"
    );
    let mut ids = BTreeSet::new();
    for shot in shots {
        let id = shot["id"].as_str().context("Missing capture id")?;
        ensure!(
            (1..=96).contains(&id.len())
                && id
                    .bytes()
                    .all(|c| c.is_ascii_alphanumeric() || b"+-_".contains(&c))
                && ids.insert(id.to_ascii_lowercase()),
            "Invalid or duplicate capture id"
        );
        let fields = shot.as_object().context("Expected capture object")?.len();
        if fields == 1 {
            continue;
        }
        ensure!(
            fields == 5 + usize::from(shot.get("roots").is_some())
                && shot["verticalFov"]
                    .as_f64()
                    .is_some_and(|v| (1.0..=170.0).contains(&v)),
            "Expected a complete pose with verticalFov 1-170"
        );
        vector(&shot["position"])?;
        let (f, u) = (vector(&shot["forward"])?, vector(&shot["up"])?);
        let dot = |a: [f64; 3], b: [f64; 3]| a.into_iter().zip(b).map(|(x, y)| x * y).sum::<f64>();
        ensure!(
            (dot(f, f) - 1.).abs() <= 0.001
                && (dot(u, u) - 1.).abs() <= 0.001
                && dot(f, u).abs() <= 0.001,
            "Expected orthonormal forward and up"
        );
        if let Some(roots) = shot.get("roots") {
            let roots = roots.as_object().context("Expected a root map")?;
            ensure!(roots.len() <= 16, "Too many capture roots");
            for (key, movement) in roots {
                ensure!(
                    !key.trim().is_empty()
                        && key.len() <= 256
                        && !key.contains('/')
                        && movement.as_object().is_some_and(|v| v.len() == 2)
                        && movement["yaw"].as_f64().is_some_and(|v| v.abs() <= 360.),
                    "Expected a scene root with translation and yaw"
                );
                vector(&movement["translation"])?;
            }
        }
    }
    Ok(())
}

pub(super) fn verify(args: &Value, response: &Value) -> Result<()> {
    let Some(shots) = args.get("captures").and_then(Value::as_array) else {
        return Ok(());
    };
    let files = response["captures"]
        .as_array()
        .context("No sequence returned. Use AgentBridge 0.10.5 or newer.")?;
    ensure!(files.len() == shots.len(), "Incomplete capture sequence");
    let mut paths = BTreeSet::new();
    for (shot, image) in shots.iter().zip(files) {
        let file = image["path"].as_str().context("Missing PNG path")?;
        ensure!(
            shot["id"] == image["id"]
                && file.ends_with(".png")
                && paths.insert(file)
                && image["width"] == args["width"]
                && image["height"] == args["height"]
                && image["view"] == "camera",
            "Unexpected capture result"
        );
        if shot.get("position").is_some() {
            for key in ["position", "forward", "up"] {
                let actual = vector(&image[key])?;
                let planned = vector(&shot[key])?;
                ensure!(
                    actual
                        .iter()
                        .zip(planned)
                        .all(|(a, p)| (a - p).abs() <= 0.001 + p.abs() * 1e-7),
                    "Camera {key} differs from requested pose"
                );
            }
            ensure!(
                (image["verticalFov"]
                    .as_f64()
                    .context("Missing camera FOV")?
                    - shot["verticalFov"]
                        .as_f64()
                        .context("Missing requested FOV")?)
                .abs()
                    < 0.001,
                "Camera field of view changed"
            );
            let roots = image["roots"]
                .as_object()
                .context("Missing transform receipt")?;
            ensure!(
                roots.len() == shot["roots"].as_object().map_or(0, |r| r.len())
                    && roots.keys().all(|k| shot["roots"].get(k).is_some()),
                "Unexpected posed roots"
            );
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn capture_sequences_require_distinct_complete_bounded_poses() {
        let one = json!({"id":"A_+0mm","position":[1,2,3],"forward":[0,0,1],"up":[0,1,0],"verticalFov":65,
            "roots":{"Marker":{"translation":[0,1,0],"yaw":90}}});
        let args = json!({"view":"camera","scenePath":"Assets/A.unity","width":1920,"height":1080,"captures":[{"id":"overview"},one]});
        validate(&args).unwrap();
        for (key, value) in [
            ("id", json!("../file")),
            ("id", json!("OVERVIEW")),
            ("forward", json!([0, 1, 0])),
            ("up", json!([0, 0, 0])),
            ("verticalFov", json!(181)),
            ("roots", json!({"Marker":{"yaw":12}})),
            ("extra", json!(true)),
        ] {
            let mut a = args.clone();
            a["captures"][1][key] = value;
            assert!(validate(&a).is_err());
        }
        for (key, value) in [
            ("scenePath", Value::Null),
            ("view", json!("game")),
            ("width", json!(8192)),
            ("captures", json!([])),
            ("captures", json!(vec![one; 81])),
        ] {
            let mut a = args.clone();
            a[key] = value;
            assert!(validate(&a).is_err());
        }
        assert!(verify(&args, &json!({"path":"old.png"})).is_err());
        let mut out = args.clone();
        for (n, r) in out["captures"]
            .as_array_mut()
            .unwrap()
            .iter_mut()
            .enumerate()
        {
            r["width"] = json!(1920);
            r["height"] = json!(1080);
            r["view"] = json!("camera");
            r["path"] = json!(format!("{n}.png"));
        }
        verify(&args, &out).unwrap();
        for (key, value) in [
            ("path", json!("0.png")),
            ("id", json!("Other")),
            ("position", json!([2, 2, 3])),
            ("roots", json!({})),
        ] {
            let mut altered = out.clone();
            altered["captures"][1][key] = value;
            assert!(verify(&args, &altered).is_err());
        }
    }
}
