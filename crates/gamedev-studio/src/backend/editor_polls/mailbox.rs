// A temporary protocol-1 mailbox and the real interactive client. No OS
// process, SDK, project assets or executable Unity installation is used.
use super::*;
use serde_json::{json, Value};
use std::{
    fs,
    path::{Path, PathBuf},
};
use studio_core::editor_session::{diagnostics::History, EditorSession};

async fn take(mail: &Path, command: &str) -> (PathBuf, Value) {
    loop {
        let entry = fs::read_dir(mail.join("inbox"))
            .ok()
            .and_then(|mut it| it.next());
        if let Some(Ok(entry)) = entry {
            let bytes = fs::read(entry.path()).unwrap();
            let request: Value = serde_json::from_slice(&bytes).unwrap();
            assert_eq!(
                request["command"], command,
                "unexpected or repeated command"
            );
            assert_eq!(request["protocol"], 1);
            assert_eq!(
                entry.file_name().to_str().unwrap(),
                format!("{}.json", request["id"].as_str().unwrap())
            );
            fs::remove_file(entry.path()).unwrap();
            return (mail.join("outbox").join(entry.file_name()), request);
        }
        tokio::time::sleep(Duration::from_millis(1)).await;
    }
}

async fn exercise(wrong_id: bool) {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().canonicalize().unwrap();
    let mail = root.join("Library/AgentBridge");
    fs::create_dir_all(&mail).unwrap();
    let heartbeat = json!({"protocol":1,"projectPath":root,"pid":71,"unityVersion":"fixture",
        "utcMs":studio_core::db::now_ms(),"isPlaying":false,"isUpdating":false,"isCompiling":false});
    fs::write(mail.join("heartbeat.json"), heartbeat.to_string()).unwrap();
    let (session, ()) = tokio::join!(EditorSession::attach(&root), async {
        let (out, ping) = take(&mail, "ping").await;
        let reply = json!({"protocol":1,"id":ping["id"],"ok":true,"result":{
            "projectPath":root,"pid":71,"epoch":"fixture-editor","unityVersion":"fixture",
            "commands":["editor_objects"]}});
        fs::write(out, reply.to_string()).unwrap();
    });
    let session = session.unwrap();
    let foreign_id = "00000000-1234-4567-8901-000000000001";
    let foreign = mail.join(format!("outbox/{foreign_id}.json"));
    let ticket = mail.join(format!("studio-receipts/{foreign_id}.pending"));
    fs::create_dir_all(ticket.parent().unwrap()).unwrap();
    fs::write(&ticket, b"existing write").unwrap();
    fs::write(&foreign, b"other caller").unwrap();

    let polls = EditorPolls::default();
    let history = History::default();
    let poll = polls.monitor(history.monitor(session.request(
        "editor_objects",
        json!({"action":"status","componentOverview":true}),
    )));
    let (reply, (out, shutdown)) = tokio::join!(poll, async {
        let (out, request) = take(&mail, "editor_objects").await;
        assert_eq!(
            request["args"],
            json!({"editorEpoch":"fixture-editor","action":"status","componentOverview":true})
        );
        let closing = polls.retire();
        assert_eq!(closing.0.borrow().pending, 1);
        let id = if wrong_id {
            foreign_id
        } else {
            request["id"].as_str().unwrap()
        };
        let reply = json!({"protocol":1,"id":id,"ok":true,"result":{"epoch":"fixture-editor","revision":97}});
        fs::write(&out, reply.to_string()).unwrap();
        (
            out,
            closing
                .observe(tokio::time::sleep(Duration::from_secs(1)))
                .await,
        )
    });
    assert_eq!(shutdown.pending, 0);
    assert_eq!(shutdown.failed, usize::from(wrong_id));
    if wrong_id {
        assert!(reply.unwrap().is_err());
        assert!(out.is_file(), "do not claim a mismatched response");
    } else {
        assert_eq!(reply.unwrap().unwrap()["revision"], 97);
        assert!(!out.exists());
    }
    assert_eq!(fs::read(foreign).unwrap(), b"other caller");
    assert_eq!(fs::read(ticket).unwrap(), b"existing write");
    assert_eq!(fs::read_dir(mail.join("inbox")).unwrap().count(), 0);
}

#[tokio::test]
async fn quit_waits_for_the_matching_overview_and_leaves_unrelated_receipts_alone() {
    tokio::time::timeout(Duration::from_secs(5), async {
        exercise(false).await;
        exercise(true).await;
    })
    .await
    .unwrap();
}
