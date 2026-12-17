use super::*;
use std::fs;

const ACTIVE: &str = "Assets/Active.unity";
const OTHER: &str = "Assets/Unsaved elsewhere.unity";

fn status() -> Value {
    json!({"epoch":"a".repeat(32), "sceneSet":"b".repeat(32), "sceneDocuments":1,
           "revision":17, "activeScene":ACTIVE, "playing":false, "paused":false,
           "dirty":false, "selection":{"scene":ACTIVE, "dirty":false}})
}

fn graph() -> Value {
    json!({"source":"loadedScenes","truncated":false,
           "scenes":[{"path":ACTIVE,"isActive":true,"isDirty":false},
                     {"path":OTHER,"isActive":false,"isDirty":false}],
           "roots":[{"scene":ACTIVE,"truncated":true},{"scene":OTHER}]})
}

#[test]
fn additive_scene_without_selection_or_roots_still_blocks_when_dirty() {
    let scope = Stamp::read(&status()).unwrap();
    let mut sample = graph();
    assert_eq!(scope.inspect(&sample), Ok(2));
    sample["roots"] = json!([]);
    assert_eq!(scope.inspect(&sample), Ok(2));
    sample["scenes"][1]["isDirty"] = json!(true);
    assert_eq!(scope.inspect(&sample), Err(Block::Dirty));
}

#[test]
fn incomplete_or_ambiguous_loaded_scene_lists_never_grant_a_receipt() {
    let scope = Stamp::read(&status()).unwrap();
    for (field, value) in [
        ("/truncated", json!(true)),
        ("/truncated", Value::Null),
        ("/source", json!("scene:Assets/Active.unity")),
        ("/scenes", json!([])),
        ("/scenes", Value::Null),
        ("/scenes/0/isActive", json!(false)),
        ("/scenes/1/isActive", json!(true)),
        ("/scenes/1/isDirty", Value::Null),
        ("/scenes/1/isDirty", json!(0)),
        ("/scenes/1/path", json!("")),
        ("/scenes/1/path", json!("Assets/../foreign.unity")),
        ("/scenes/1/path", json!(ACTIVE)),
        ("/roots", Value::Null),
        ("/roots/1/scene", json!("Assets/Omitted.unity")),
    ] {
        let mut sample = graph();
        *sample.pointer_mut(field).unwrap() = value;
        assert_eq!(scope.inspect(&sample), Err(Block::Unknown), "{field}");
    }
    let mut sample = graph();
    sample["sceneCount"] = json!(3);
    assert_eq!(scope.inspect(&sample), Err(Block::Unknown));
    let mut sample = graph();
    sample["scenes"].as_array_mut().unwrap().pop();
    assert_eq!(scope.inspect(&sample), Err(Block::Unknown));
    let mut single = status();
    single["selection"]["scene"] = json!(OTHER);
    sample["roots"].as_array_mut().unwrap().pop();
    assert_eq!(
        Stamp::read(&single).unwrap().inspect(&sample),
        Err(Block::Unknown)
    );
}

#[test]
fn displayed_document_scope_and_idle_state_must_survive_both_reads() {
    let before = status();
    let scope = Stamp::read(&before).unwrap();
    for (field, value) in [
        ("epoch", json!("d".repeat(32))),
        ("sceneSet", json!("c".repeat(32))),
        ("activeScene", json!(OTHER)),
        ("revision", json!(18)),
        ("revision", json!(16)),
        ("sceneDocuments", Value::Null),
        ("sceneSet", json!("")),
        ("playing", json!(true)),
        ("paused", Value::Null),
        ("dirty", json!(true)),
        (
            "selectionGroup",
            json!({"members":[{"scene":OTHER,"dirty":true}]}),
        ),
    ] {
        let mut updated = before.clone();
        updated[field] = value;
        assert!(scope.matches(&updated).is_err(), "{field}");
        assert!(Gate::capture(Some(&before)) != Gate::capture(Some(&updated)));
    }
    assert!(Gate::capture(Some(&before)) != Gate::capture(None));
    let mut proof = Ok(Evidence {
        checked: Instant::now() - FRESH - Duration::from_millis(1),
        loaded: Some((2, 17)),
    });
    assert!(!fresh(&mut proof));
    assert_eq!(proof, Err(Block::Changed));
}

#[test]
fn offline_requires_no_install_and_never_opens_a_mailbox_or_ignores_a_live_project_lock() {
    let project = tempfile::tempdir().unwrap();
    let root = project.path();
    assert!(offline(root).unwrap().loaded.is_none());
    assert!(!root.join("Library").exists());
    fs::create_dir(root.join("Temp")).unwrap();
    let lock = root.join("Temp/UnityLockfile");
    fs::write(&lock, b"").unwrap();
    assert_eq!(offline(root), Err(Block::Reconnect));
    fs::remove_file(&lock).unwrap();
    let mailbox = root.join("Library/AgentBridge");
    fs::create_dir_all(&mailbox).unwrap();
    let beat = mailbox.join("heartbeat.json");
    fs::write(&beat, b"bad heartbeat").unwrap();
    assert_eq!(offline(root), Err(Block::Reconnect));
    fs::write(
        &beat,
        json!({"utcMs":studio_core::db::now_ms()}).to_string(),
    )
    .unwrap();
    assert_eq!(offline(root), Err(Block::Reconnect));
    fs::write(
        &beat,
        json!({"utcMs":studio_core::db::now_ms()-600000}).to_string(),
    )
    .unwrap();
    assert!(offline(root).unwrap().loaded.is_none());
    assert!(!mailbox.join("inbox").exists());
}

#[tokio::test]
async fn live_only_mailbox_preflight_brackets_the_scene_list_and_never_requests_edits() {
    use super::super::{Connection, Outcome};
    // A local in-process peer. No Unity process, installed adapter or service.
    for expected in [
        None,
        Some(Block::Dirty),
        Some(Block::Changed),
        Some(Block::Unknown),
    ] {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().canonicalize().unwrap();
        let mailbox = root.join("Library/AgentBridge");
        let inbox = mailbox.join("inbox");
        fs::create_dir_all(&inbox).unwrap();
        let ping = json!({"protocol":1,"pid":99,"unityVersion":"fixture","projectPath":root,
            "isPlaying":false, "epoch":"a".repeat(32), "utcMs":studio_core::db::now_ms(),
            "commands":["scene_graph","editor_objects"]});
        fs::write(mailbox.join("heartbeat.json"), ping.to_string()).unwrap();
        let mut view = Connection::default();
        let mut request = view.reserve_sync().unwrap();
        let gate = Gate::capture(Some(&status()));
        let peer = async {
            let mut list = graph();
            let mut end = status();
            match expected {
                Some(Block::Dirty) => list["scenes"][1]["isDirty"] = json!(true),
                Some(Block::Unknown) => list["truncated"] = json!(true),
                Some(Block::Changed) => end["sceneSet"] = json!("e".repeat(32)),
                _ => {}
            }
            let mut replies = vec![
                ("ping", ping),
                ("editor_objects", status()),
                ("scene_graph", list),
            ];
            if matches!(expected, None | Some(Block::Changed)) {
                replies.push(("editor_objects", end));
            }
            for (cmd, result) in replies {
                let path = loop {
                    if let Some(p) = fs::read_dir(&inbox)
                        .unwrap()
                        .flatten()
                        .map(|f| f.path())
                        .find(|p| p.extension().is_some_and(|ext| ext == "json"))
                    {
                        break p;
                    }
                    tokio::time::sleep(Duration::from_millis(3)).await;
                };
                let request: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
                assert_eq!(request["command"], cmd);
                let epoch = "a".repeat(32);
                let args = match cmd {
                    "ping" => json!({}),
                    "editor_objects" => json!({"action":"status","editorEpoch":epoch}),
                    _ => {
                        json!({"includeComponents":false,"includeFields":false,"maxDepth":0,"maxNodes":2048,"editorEpoch":epoch})
                    }
                };
                assert_eq!(request["args"], args);
                fs::remove_file(&path).unwrap();
                let reply = json!({"protocol":1,"id":request["id"],"ok":true,"result":result});
                fs::write(
                    mailbox.join("outbox").join(path.file_name().unwrap()),
                    reply.to_string(),
                )
                .unwrap();
            }
        };
        let (passed, ()) = tokio::time::timeout(Duration::from_secs(4), async {
            tokio::join!(request.check_scenes(gate, &root), peer)
        })
        .await
        .unwrap();
        assert_eq!(passed, expected.is_none());
        assert_eq!(request.scenes_fresh(), passed);
        assert!(view.reserve_sync().is_none());
        // Deliberately no adapter, even on success. A clean scene check
        // must not create a checkpoint confirmation.
        let (_, message) = request.finish(&mut view, true, false, true).unwrap();
        assert_eq!(view.manual.last.unwrap().0, Outcome::NotStarted);
        match expected {
            Some(issue) => {
                assert_eq!(message, issue.message());
                assert_eq!(view.manual.scenes, Some(Err(issue)));
            }
            None => {
                let proof = view.manual.scenes.unwrap().unwrap();
                assert_eq!(proof.loaded, Some((2, 17)));
                assert!(!proof.label().contains("Assets/"));
            }
        }
        assert!(!view.manual.pending());
        assert_eq!(fs::read_dir(&inbox).unwrap().count(), 0);
        view.manual.reset();
        assert_eq!(view.manual.scenes, None);
    }
}
