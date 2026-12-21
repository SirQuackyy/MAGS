use super::*;

fn source(action: &str) -> Value {
    json!({"action":action,"expectedEpoch":"shown","sceneDocuments":1,"sceneSet":"a".repeat(32),
        "activeScene":"Assets/North Pier.unity","id":null,"revision":8,"treeRevision":3})
}

fn outcome(action: &str, result: &str, path: &str) -> Value {
    json!({"epoch":"shown","sceneDocuments":1,"sceneSet":"b".repeat(32),"sourceSceneSet":"a".repeat(32),
        "revision":9,"treeRevision":4,"playing":false,"activeScene":path,
        "documentAction":action,"documentOutcome":result,"rows":[],"limited":false})
}

#[test]
fn scene_documents_require_negotiated_current_scope_and_no_supplied_path() {
    let valid = source("openScene");
    check_request(&valid, "shown").unwrap();
    assert!(check_request(&valid, "restarted").is_err());
    for (key, value) in [
        ("action", json!("saveAs")),
        ("sceneDocuments", Value::Null),
        ("sceneSet", json!("")),
        ("treeRevision", json!(-1)),
        ("revision", json!(0)),
        ("path", json!("Assets/dont-open.unity")),
        ("discard", json!(true)),
    ] {
        let mut args = valid.clone();
        args[key] = value;
        assert!(check_request(&args, "shown").is_err(), "{key}");
    }
}

#[test]
fn scene_documents_validate_both_readbacks_and_explicit_outcome() {
    let args = source("openScene");
    let good = outcome("openScene", "opened", "Assets/Piers/West.unity");
    assert!(verified_outcome(&args, &good, &good, &good).unwrap().1);
    for (key, value) in [
        ("epoch", json!("reloaded")),
        ("sceneDocuments", json!(2)),
        ("sceneSet", json!("a".repeat(32))),
        ("activeScene", json!("Assets/../Other.unity")),
        ("playing", json!(true)),
        ("treeRevision", json!(3)),
        ("revision", json!(7)),
    ] {
        let mut wrong = good.clone();
        wrong[key] = value;
        assert!(
            verified_outcome(&args, &wrong, &good, &good).is_err(),
            "{key}"
        );
        assert!(
            verified_outcome(&args, &good, &wrong, &good).is_err(),
            "{key}"
        );
        assert!(
            verified_outcome(&args, &good, &good, &wrong).is_err(),
            "{key}"
        );
    }
    for path in [
        "",
        "Other/Level.unity",
        "Assets/../P.unity",
        "Assets/X.prefab",
        "Assets/.unity",
    ] {
        let bad = outcome("openScene", "opened", path);
        assert!(verified_outcome(&args, &bad, &bad, &bad).is_err());
    }
    let new = outcome("newScene", "created", "");
    assert!(
        verified_outcome(&source("newScene"), &new, &new, &new)
            .unwrap()
            .1
    );
    assert!(verified_outcome(&args, &new, &new, &new).is_err());
    for state in ["invalid", "cancelled", "stale"] {
        let cancel = outcome("openScene", state, "Assets/North Pier.unity");
        assert!(
            !verified_outcome(&args, &cancel, &cancel, &cancel)
                .unwrap()
                .1
        );
    }
}

#[tokio::test]
async fn scene_documents_one_submission_and_only_reads_after_cancel_or_lost_receipt() {
    for lost in [false, true] {
        let temp = tempfile::tempdir().unwrap();
        let session = EditorSession {
            bridge: UnityBridge::new(temp.path().canonicalize().unwrap(), None),
            pid: 73,
            epoch: Some("shown".into()),
            version: "fixture".into(),
            commands: BTreeSet::from(["editor_objects".into()]),
            stream_owner: String::new(),
        };
        let mailbox = session.bridge.mailbox();
        let inbox = mailbox.join("inbox");
        std::fs::create_dir_all(&mailbox).unwrap();
        let pulse = || {
            let h = json!({"protocol":PROTOCOL,"pid":73,"unityVersion":"fixture",
                "projectPath":temp.path(),"utcMs":crate::db::now_ms()});
            std::fs::write(mailbox.join("heartbeat.json"), h.to_string()).unwrap();
        };
        pulse();
        assert!(session
            .request("editor_objects", source("openScene"))
            .await
            .is_err());
        assert!(!inbox.exists());
        let peer = async {
            let actions = if lost {
                vec!["openScene", "status"]
            } else {
                vec!["openScene", "status", "snapshot"]
            };
            for action in actions {
                let path = loop {
                    tokio::time::sleep(Duration::from_millis(10)).await;
                    if let Some(path) = std::fs::read_dir(&inbox).ok().and_then(|mut it| it.next())
                    {
                        break path.unwrap().path();
                    }
                    if action == "status" {
                        pulse();
                    }
                };
                let req: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
                assert_eq!(req["command"], "editor_objects");
                assert_eq!(req["role"], "studio");
                assert_eq!(req["args"]["action"], action);
                assert_eq!(req["args"]["editorEpoch"], "shown");
                if action == "openScene" {
                    assert!(req["args"]["issuedMs"].is_number());
                    assert!(req["args"].get("path").is_none());
                    assert_eq!(req["args"]["expectedEpoch"], "shown");
                } else {
                    assert_eq!(req["args"], json!({"action":action,"editorEpoch":"shown"}));
                }
                std::fs::remove_file(&path).unwrap();
                let reply = json!({"protocol":PROTOCOL, "id":req["id"],"ok":true,
                    "result":outcome("openScene","cancelled","Assets/North Pier.unity")});
                let response = if lost && action == "openScene" {
                    "truncated".into()
                } else {
                    reply.to_string()
                };
                std::fs::write(
                    mailbox.join("outbox").join(path.file_name().unwrap()),
                    response,
                )
                .unwrap();
            }
        };
        let (result, ()) = tokio::time::timeout(Duration::from_secs(5), async {
            tokio::join!(session.change_scene(source("openScene")), peer)
        })
        .await
        .unwrap();
        if lost {
            assert!(result.is_err());
        } else {
            let (_, label, changed) = result.unwrap();
            assert_eq!(label, "Open Scene cancelled");
            assert!(!changed);
        }
        assert_eq!(std::fs::read_dir(&inbox).unwrap().count(), 0);
    }
}
