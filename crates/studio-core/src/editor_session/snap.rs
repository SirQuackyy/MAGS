//! A geometry reply is meaningful only for the painted frame and the selected
//! object which issued the query. Never synthesize a hit from a partial reply.
use super::*;

pub(super) struct Query(Value);

fn guid(value: &Value) -> bool {
    value
        .as_str()
        .is_some_and(|s| s.len() == 32 && s.bytes().all(|b| b.is_ascii_hexdigit()))
}

impl Query {
    pub(super) fn checked(q: &Value) -> Result<Self> {
        ensure!(
            q["editorEpoch"].as_str().is_some_and(|s| !s.is_empty())
                && guid(&q["session"])
                && guid(&q["gesture"])
                && q["id"]
                    .as_str()
                    .is_some_and(|s| s.starts_with("GlobalObjectId_"))
                && q["scene"]
                    .as_str()
                    .is_some_and(|s| s.starts_with("Assets/") && s.ends_with(".unity"))
                && [
                    "projection",
                    "revision",
                    "treeRevision",
                    "sequence",
                    "capturedMs",
                    "issuedMs"
                ]
                .iter()
                .all(|k| q[*k].as_u64().is_some_and(|v| v > 0))
                && q["axis"].as_u64().is_some_and(|n| n < 3)
                && q["ack"].is_u64()
                && matches!(
                    q["kind"].as_str(),
                    Some("sourceVertex" | "targetVertex" | "surface")
                )
                && ["x", "y"]
                    .iter()
                    .all(|k| q[*k].as_f64().is_some_and(|v| (0.0..=1.0).contains(&v))),
            "A fresh painted Scene frame and a current Move gesture are required."
        );
        let release = q["action"] == "snapCommit";
        if let Some(free) = q.get("snapFree") {
            ensure!(
                q["axis"] == 0
                    && matches!((free.as_u64(), q["kind"].as_str()),
                        (Some(1), Some("sourceVertex" | "targetVertex"))
                        | (Some(2), Some("sourceVertex" | "surface"))),
                "A free Move requires matching geometry and a compatible gesture."
            );
        }
        if release || q.get("planMove").is_some() {
            ensure!(
                q["planMove"].as_u64() == Some(1)
                    && matches!(q["kind"].as_str(), Some("surface" | "targetVertex")),
                "Only a destination can request a Move candidate."
            );
        }
        if release {
            ensure!(
                ["value", "position", "point", "source", "target", "global"]
                    .iter()
                    .all(|field| q.get(*field).is_none()),
                "Unity must calculate the snap pose."
            );
        }
        let age = q["issuedMs"]
            .as_u64()
            .unwrap()
            .checked_sub(q["capturedMs"].as_u64().unwrap());
        ensure!(age.is_some_and(|n| n <= 250), "Scene image expired.");
        Ok(Self(q.clone()))
    }

    pub(super) fn verify(&self, v: &Value) -> Result<()> {
        let q = &self.0;
        if q["action"] == "snapCommit" {
            ensure!(
                v["epoch"] == q["editorEpoch"]
                    && v["selection"]["id"] == q["id"]
                    && v["selection"]["scene"] == q["scene"]
                    && v["cameraFollow"]["session"] == q["session"]
                    && v["snappedSequence"] == q["sequence"]
                    && v["playing"] == false
                    && v["revision"].as_u64().zip(q["revision"].as_u64())
                        .is_some_and(|(actual, before)| actual > before),
                "Snap unconfirmed. Check the selected object in Unity."
            );
            return Ok(());
        }
        let result = &v["snap"];
        ensure!(
            v["epoch"] == q["editorEpoch"]
                && v["selection"]["id"] == q["id"]
                && v["selection"]["scene"] == q["scene"]
                && v["revision"] == q["revision"]
                && v["treeRevision"] == q["treeRevision"]
                && v["cameraFollow"]["session"] == q["session"]
                && v["cameraFollow"]["ack"] == q["ack"]
                && v["playing"] == false
                && ["kind", "projection", "sequence"]
                    .iter()
                    .all(|k| result[*k] == q[*k]),
            "Scene geometry reply is stale."
        );
        let valid = match result["hit"].as_bool() {
            Some(true) => {
                result["issue"] == ""
                    && result["point"].as_array().is_some_and(|a| {
                        a.len() == 3
                            && a.iter()
                                .all(|c| c.as_f64().is_some_and(|x| (x as f32).is_finite()))
                    })
                    && result["triangle"].is_u64()
                    && (q["kind"] == "surface" || result["vertex"].is_u64())
            }
            Some(false) => {
                result["issue"].as_str().is_some_and(|s| !s.is_empty())
                    && result["point"].is_null()
                    && result["triangle"].is_null()
                    && result["vertex"].is_null()
            }
            None => false,
        };
        ensure!(valid, "Unity returned an incomplete geometry result.");
        match (q.get("planMove"), result.get("moveCandidate")) {
            (None, None) => {}
            (Some(_), Some(plan)) => {
                let issue = plan["issue"]
                    .as_str()
                    .context("Missing snap candidate status.")?;
                let free = match q["snapFree"].as_u64() {
                    Some(1) => Some(("freeVertex", "freeSurface")),
                    Some(2) => Some(("freeSurface", "freeVertex")),
                    _ => None,
                };
                if let Some((marker, other)) = free {
                    ensure!(
                        plan[marker] == true
                            && plan.get(other).is_none()
                            && ["axis", "global", "value", "contact"]
                                .iter()
                                .all(|key| plan.get(*key).is_none()),
                        "Expected a matching free Move candidate."
                    );
                } else {
                    ensure!(
                        plan.get("freeVertex").is_none()
                            && plan.get("freeSurface").is_none()
                            && plan["axis"] == q["axis"]
                            && plan["global"].is_boolean()
                            && plan["global"] == v["handleModes"]["global"],
                        "Move basis changed."
                    );
                }
                if let Some(seq) = plan.get("sourceSequence") {
                    ensure!(
                        seq.as_u64()
                            .is_some_and(|n| n > 0 && n < q["sequence"].as_u64().unwrap()),
                        "Source must precede the destination."
                    );
                }
                if issue.is_empty() {
                    ensure!(
                        result["hit"] == true
                            && plan["sourceSequence"].is_u64()
                            && (free.is_some() || plan["value"].as_f64().is_some_and(|v| v.abs() <= 100_000.))
                            && plan["position"].as_array().is_some_and(|xyz| xyz.len() == 3
                                && xyz
                                    .iter()
                                    .all(|x| x.as_f64().is_some_and(|v| (v as f32).is_finite()))),
                        "Unity returned an invalid Move candidate."
                    );
                    if let Some(contact) = plan.get("contact") {
                        ensure!(
                            q["kind"] == "surface" && contact.as_array().is_some_and(|uv| {
                                uv.len() == 2 && uv.iter().all(|v| v.as_f64()
                                    .is_some_and(|n| (0.0..=1.0).contains(&n)))
                            }),
                            "Unity returned an invalid surface contact."
                        );
                    }
                } else {
                    ensure!(
                        plan.get("value").is_none() && plan.get("position").is_none()
                            && plan.get("contact").is_none(),
                        "Refused Move carried an unexpected transform."
                    );
                }
            }
            _ => anyhow::bail!("Unexpected or unavailable Move candidate."),
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn pair() -> (Value, Value) {
        let token = "0123456789abcdef0123456789abcdef";
        let q = json!({"editorEpoch":"e","session":token,"gesture":token,"id":"GlobalObjectId_1","scene":"Assets/Pier.unity","revision":1,"treeRevision":2,"sequence":32,"projection":3,"axis":0,"capturedMs":1000,"issuedMs":1100,"ack":0,"kind":"sourceVertex","x":0.0,"y":1.0});
        let v = json!({"epoch":"e","playing":false,"selection":{"id":q["id"],"scene":q["scene"]},"revision":1,"treeRevision":2,"cameraFollow":{"session":token,"ack":0},"snap":{"hit":true,"issue":"","kind":"sourceVertex","sequence":32,"projection":3,"point":[0.1,0.2,-3.0],"triangle":8,"vertex":0}});
        (q, v)
    }

    #[test]
    fn snap_release_requires_a_destination_and_confirms_one_exact_frame() {
        let (mut request, mut reply) = pair();
        request["action"] = json!("snapCommit");
        assert!(Query::checked(&request).is_err());
        request["kind"] = json!("surface");
        request["planMove"] = json!(1);
        let ticket = Query::checked(&request).unwrap();
        request["position"] = json!([1., 2., 3.]);
        assert!(Query::checked(&request).is_err());
        assert!(ticket.verify(&reply).is_err());
        reply["snappedSequence"] = json!(32);
        assert!(ticket.verify(&reply).is_err());
        reply["revision"] = json!(2);
        ticket.verify(&reply).unwrap();
        for path in ["/epoch", "/selection/id", "/selection/scene", "/cameraFollow/session", "/snappedSequence"] {
            let mut wrong = reply.clone();
            *wrong.pointer_mut(path).unwrap() = Value::Null;
            assert!(ticket.verify(&wrong).is_err(), "{path}");
        }
    }

    #[test]
    fn a_move_plan_cannot_restore_a_prior_hit_or_cross_coordinate_spaces() {
        let (mut q, mut v) = pair();
        q["planMove"] = json!(1);
        assert!(Query::checked(&q).is_err());
        q["kind"] = json!("targetVertex");
        v["snap"]["kind"] = q["kind"].clone();
        v["handleModes"] = json!({"global":false});
        let ticket = Query::checked(&q).unwrap();
        assert!(ticket.verify(&v).is_err());
        let plan = json!({"axis":0,"global":false,"sourceSequence":31,"issue":"","value":1.,"position":[1.,0.,0.]});
        v["snap"]["moveCandidate"] = plan.clone();
        ticket.verify(&v).unwrap();
        for (field, invalid) in [
            ("axis", json!(1)),
            ("global", json!(true)),
            ("sourceSequence", json!(32)),
            ("sourceSequence", json!(0)),
            ("value", json!(100001)),
            ("position", json!([0., 1.])),
            ("issue", json!("offAxis")),
        ] {
            let mut bad = v.clone();
            bad["snap"]["moveCandidate"][field] = invalid;
            assert!(ticket.verify(&bad).is_err(), "{field}");
        }
        v["snap"]["moveCandidate"] =
            json!({"axis":0,"global":false,"sourceSequence":31,"issue":"offAxis"});
        ticket.verify(&v).unwrap();
        q.as_object_mut().unwrap().remove("planMove");
        assert!(Query::checked(&q).unwrap().verify(&v).is_err());
    }

    #[test]
    fn free_surface_requires_a_surface_receipt_with_an_absolute_position() {
        let (mut q, mut v) = pair();
        q["snapFree"] = json!(2);
        q["planMove"] = json!(1);
        q["kind"] = json!("surface");
        v["snap"]["kind"] = q["kind"].clone();
        v["snap"].as_object_mut().unwrap().remove("vertex");
        v["snap"]["moveCandidate"] =
            json!({"freeSurface":true,"sourceSequence":31,"issue":"","position":[1.,2.,3.]});
        Query::checked(&q).unwrap().verify(&v).unwrap();
        v["snap"]["moveCandidate"]["freeVertex"] = json!(true);
        assert!(Query::checked(&q).unwrap().verify(&v).is_err());
        q["kind"] = json!("targetVertex");
        assert!(Query::checked(&q).is_err());
    }

    #[test]
    fn free_vertex_review_checks_a_distinct_receipt_without_an_axis_scalar() {
        let (mut q, mut v) = pair();
        q["snapFree"] = json!(1);
        q["planMove"] = json!(1);
        q["kind"] = json!("surface");
        assert!(Query::checked(&q).is_err());
        q["kind"] = json!("targetVertex");
        v["snap"]["kind"] = q["kind"].clone();
        let ticket = Query::checked(&q).unwrap();
        v["snap"]["moveCandidate"] =
            json!({"freeVertex":true,"sourceSequence":31,"issue":"","position":[1.,2.,3.]});
        ticket.verify(&v).unwrap();
        for (key, value) in [
            ("freeVertex", json!(false)),
            ("value", json!(1.)),
            ("axis", json!(0)),
            ("global", json!(false)),
            ("contact", json!([0.5,0.5])),
            ("position", json!([1.,2.])),
        ] {
            let mut incorrect = v.clone();
            incorrect["snap"]["moveCandidate"][key] = value;
            assert!(ticket.verify(&incorrect).is_err(), "{key}");
        }
        q["snapFree"] = json!(0);
        assert!(Query::checked(&q).is_err());
        q.as_object_mut().unwrap().remove("snapFree");
        assert!(Query::checked(&q).unwrap().verify(&v).is_err());
        q["snapFree"] = json!(1);
        v["snap"].as_object_mut().unwrap().remove("point");
        v["snap"].as_object_mut().unwrap().remove("triangle");
        v["snap"].as_object_mut().unwrap().remove("vertex");
        v["snap"]["hit"] = json!(false);
        v["snap"]["issue"] = json!("miss");
        v["snap"]["moveCandidate"] =
            json!({"freeVertex":true,"sourceSequence":31,"issue":"miss"});
        Query::checked(&q).unwrap().verify(&v).unwrap();
    }

    #[test]
    fn do_not_redirect_or_clamp_stale_geometry_queries() {
        let (q, v) = pair();
        let ticket = Query::checked(&q).unwrap();
        ticket.verify(&v).unwrap();
        for (field, value) in [
            ("issuedMs", json!(999)),
            ("issuedMs", json!(1251)),
            ("axis", json!(3)),
            ("gesture", json!("")),
            ("x", json!(-0.01)),
            ("y", json!(1.01)),
            ("kind", json!("other")),
        ] {
            let mut bad = q.clone();
            bad[field] = value;
            assert!(Query::checked(&bad).is_err(), "{field}");
        }
        for path in [
            "/playing",
            "/selection/id",
            "/selection/scene",
            "/epoch",
            "/cameraFollow/ack",
            "/cameraFollow/session",
            "/revision",
            "/treeRevision",
            "/snap/projection",
            "/snap/sequence",
            "/snap/vertex",
            "/snap/point/0",
            "/snap/triangle",
            "/snap/hit",
            "/snap/issue",
            "/snap/kind",
        ] {
            let mut bad = v.clone();
            *bad.pointer_mut(path).unwrap() = Value::Null;
            assert!(ticket.verify(&bad).is_err(), "{path}");
        }
    }

    #[test]
    fn a_miss_cannot_carry_over_the_previous_hit() {
        let (q, mut v) = pair();
        let ticket = Query::checked(&q).unwrap();
        v["snap"]["hit"] = json!(false);
        v["snap"]["issue"] = json!("miss");
        assert!(ticket.verify(&v).is_err());
        for field in ["point", "triangle", "vertex"] {
            v["snap"].as_object_mut().unwrap().remove(field);
        }
        ticket.verify(&v).unwrap();
    }
}
