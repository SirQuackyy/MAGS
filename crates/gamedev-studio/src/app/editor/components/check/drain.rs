//! A completed Inspector gesture can race the next status(componentOverview)
//! poll. Shut the request channel once, then let the original Tokio worker
//! receive its own response and the ordinary GPUI tick consume the update.
//! No filesystem cleanup or additional Unity requests.
use super::*;

const LIMIT: Duration = Duration::from_secs(8); // ordinary bridge reads time out at 6s

pub(in crate::app::editor) struct Owner {
    root: PathBuf,
    keys: Arc<AtomicU8>,
    pid: u32,
    epoch: String,
}

impl Owner {
    pub(in crate::app::editor) fn new(
        root: PathBuf,
        keys: Arc<AtomicU8>,
        pid: u32,
        epoch: String,
    ) -> Self {
        Self {
            root,
            keys,
            pid,
            epoch,
        }
    }

    fn link<'a>(&self, e: &'a Editor) -> Result<&'a Connection> {
        ensure!(
            e.lab.as_ref() == Some(&self.root)
                && Arc::ptr_eq(&e.keys, &self.keys)
                && e.connected
                && e.modern
                && e.peer.as_ref().is_some_and(|peer| peer.project == self.root
                    && peer.pid == self.pid
                    && peer.epoch.as_deref() == Some(self.epoch.as_str()))
                && e.state["epoch"] == self.epoch
                && e.state["activeScene"] == SCENE
                && e.state["playing"] == false,
            "Inspector owner or attached session changed"
        );
        e.link
            .as_ref()
            .filter(|l| l.root == self.root)
            .ok_or_else(|| anyhow::anyhow!("Inspector connection changed"))
    }

    pub(super) async fn finish(
        self,
        app: &WeakEntity<StudioApp>,
        cx: &mut AsyncApp,
    ) -> Result<u64> {
        self.finish_for(app, cx, marked).await
    }

    // Both attached Inspector replays use the same channel ownership proof,
    // but each must retain its own explicit disposable fixture markers.
    pub(in crate::app::editor) async fn finish_for(
        self,
        app: &WeakEntity<StudioApp>,
        cx: &mut AsyncApp,
        authorized: fn(&Path) -> bool,
    ) -> Result<u64> {
        let start = Instant::now();
        let mut closing = None;
        loop {
            ensure!(
                start.elapsed() <= LIMIT,
                "timed out awaiting the original Inspector worker"
            );
            let done = app.update(cx, |s, _| -> Result<bool> {
                ensure!(
                    s.backend.studio().is_none() && authorized(&self.root),
                    "Inspector lab retired"
                );
                let e = &s.editor;
                let link = self.link(e)?;
                if closing.is_none() {
                    // Never close over an explicit queued command. Its receipt,
                    // including any Undo snapshot, must complete normally.
                    if e.busy || e.components.pending || !link.send.is_empty() {
                        return Ok(false);
                    }
                    closing = Some(Closing::begin(link, &e.state)?);
                }
                closing.as_ref().unwrap().complete(link, &e.state)
            })??;
            if done {
                let elapsed = start.elapsed();
                ensure!(elapsed <= LIMIT, "Inspector shutdown exceeded its deadline");
                return Ok(elapsed.as_millis() as u64);
            }
            wait(cx, 25).await;
        }
    }
}

struct Closing {
    send: async_channel::Sender<(Operation, Instant)>,
    updates: async_channel::Receiver<Reply>,
    stamp: Value,
}

fn stamp(state: &Value) -> Value {
    json!([
        state["selection"]["id"],
        state["revision"],
        state["treeRevision"],
        state["dirty"]
    ])
}

impl Closing {
    fn begin(link: &Connection, state: &Value) -> Result<Self> {
        ensure!(
            !link.updates.is_closed() && link.send.is_empty() && link.send.close(),
            "queued command or retired Inspector worker"
        );
        Ok(Self {
            send: link.send.clone(),
            updates: link.updates.clone(),
            stamp: stamp(state),
        })
    }

    fn complete(&self, link: &Connection, state: &Value) -> Result<bool> {
        ensure!(
            self.send.same_channel(&link.send)
                && self.updates.same_channel(&link.updates)
                && self.stamp == stamp(state),
            "Inspector connection, selection or revision changed during shutdown"
        );
        // In this stream-disabled lab the worker owns the only request receiver
        // and all update senders. An empty queue by itself proves neither exit
        // nor that a background response has been received.
        Ok(self.send.receiver_count() == 0
            && self.updates.sender_count() == 0
            && self.updates.is_empty())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture() -> (
        Connection,
        async_channel::Receiver<(Operation, Instant)>,
        async_channel::Sender<Reply>,
    ) {
        let (send, commands) = async_channel::bounded(1);
        let (replies, updates) = async_channel::bounded(8);
        let link = Connection {
            root: PathBuf::from("isolated"),
            send,
            updates,
            frames: async_channel::bounded(1).1,
            game: async_channel::bounded(1).1,
        };
        (link, commands, replies)
    }

    fn bell() -> Value {
        json!({"selection":{"id":"bell"}, "revision":3, "treeRevision":2, "dirty":false,
            "playing":false, "epoch":"first", "activeScene":SCENE,
            "inspector":{"detail":{"page":1,"key":"box"}}})
    }

    #[test]
    fn shutdown_waits_for_the_worker_and_for_gpui_to_consume_a_late_overview() {
        let (link, commands, replies) = fixture();
        let outer = replies.clone();
        let state = bell();
        let closing = Closing::begin(&link, &state).unwrap();
        assert!(commands.is_closed());
        assert!(link
            .send
            .try_send((
                Operation::Objects(json!({"action":"status"})),
                Instant::now()
            ))
            .is_err());
        assert!(!closing.complete(&link, &state).unwrap());
        let mut poll = state.clone();
        poll["inspector"] = json!({"components":[],"page":0,"slotSummary":[]});
        assert!(replies.try_send(Reply::Poll(poll.clone())).is_ok());
        drop(replies);
        drop(commands);
        assert!(!closing.complete(&link, &state).unwrap());
        drop(outer);
        assert!(!closing.complete(&link, &state).unwrap());
        // The shutdown check must not pull this away from the normal tick.
        let Reply::Poll(delivered) = link.updates.try_recv().unwrap() else {
            panic!()
        };
        assert_eq!(delivered, poll);
        assert!(closing.complete(&link, &delivered).unwrap());
        assert!(Closing::begin(&link, &state).is_err());
    }

    #[test]
    fn shutdown_refuses_a_queued_command_preclosed_channel_or_replacement() {
        let (link, commands, replies) = fixture();
        let state = bell();
        assert!(link
            .send
            .try_send((
                Operation::Objects(json!({"action":"inspect"})),
                Instant::now()
            ))
            .is_ok());
        assert!(Closing::begin(&link, &state).is_err());
        assert!(!commands.is_closed() && commands.try_recv().is_ok());
        let closing = Closing::begin(&link, &state).unwrap();
        let (other, other_commands, other_replies) = fixture();
        assert!(closing.complete(&other, &state).is_err());
        assert!(!other_commands.is_closed());
        drop(other_replies);
        assert!(Closing::begin(&other, &state).is_err());
        assert!(!other_commands.is_closed());
        drop(replies);
        assert!(!closing.complete(&link, &state).unwrap());
        drop(commands);
        assert!(closing.complete(&link, &state).unwrap());
        for (path, value) in [
            ("/selection/id", json!("other")),
            ("/dirty", json!(true)),
            ("/revision", json!(4)),
            ("/treeRevision", json!(3)),
        ] {
            let mut changed = state.clone();
            *changed.pointer_mut(path).unwrap() = value;
            assert!(closing.complete(&link, &changed).is_err(), "{path}");
        }
    }

    #[test]
    fn shutdown_only_targets_the_verified_session_and_project_instance() {
        let (link, commands, _replies) = fixture();
        let root = link.root.clone();
        let mut editor = Editor {
            connected: true,
            modern: true,
            state: bell(),
            lab: Some(root.clone()),
            link: Some(link),
            peer: Some(Peer {
                project: root.clone(),
                version: "6000.5.10f1".into(),
                pid: 8,
                epoch: Some("first".into()),
                screenshot: false,
                shader_preview: false,
                shader_scene_mesh: false,
            }),
            ..Default::default()
        };
        let owner = Owner::new(root, editor.keys.clone(), 8, "first".into());
        assert!(owner.link(&editor).is_ok());
        editor.peer.as_mut().unwrap().pid = 9;
        assert!(owner.link(&editor).is_err());
        editor.peer.as_mut().unwrap().pid = 8;
        editor.state["epoch"] = json!("second");
        assert!(owner.link(&editor).is_err());
        editor.state = bell();
        editor.keys = Arc::default();
        assert!(owner.link(&editor).is_err());
        assert!(!commands.is_closed());
    }
}
