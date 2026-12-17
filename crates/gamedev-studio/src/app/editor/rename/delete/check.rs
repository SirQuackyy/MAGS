//! GPUI input against a private, in-memory receiver. It is installed before
//! the first tick so no Editor worker, Unity project or asset is needed.
use super::*;
use gpui::{
    AppContext, KeyUpEvent, Keystroke, MouseDownEvent, MouseMoveEvent, MouseUpEvent, PlatformInput,
};

const SCENE: &str = "Assets/Offline fixture.unity";
const TOKEN: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";

fn snapshot() -> Value {
    json!({"epoch":"offline-delete","treeRevision":7,"revision":4,"playing":false,
    "activeScene":SCENE,"objectRename":true,"objectDeleteReview":1,"dirty":false,
    "selection":{"id":"second","name":"Lantern","scene":SCENE,"parent":"root","prefab":false},
    "rows":[
        {"id":"root","scene":SCENE,"name":"Pier","depth":0},
        {"id":"first","scene":SCENE,"name":"Lantern","depth":1},
        {"id":"second","scene":SCENE,"name":"Lantern","depth":1}
    ]})
}

fn isolated(app: &StudioApp) -> Option<PathBuf> {
    let root = app.editor.lab.as_ref()?;
    let file = root.join(".mags-offline-delete");
    (app.backend.studio().is_none()
        && root.join(".mags-disposable").is_file()
        && std::fs::read(file).ok()?.as_slice() == b"memory-only-v1"
        && !root.join("ProjectSettings").exists()
        && !root.join("Library/AgentBridge").exists()
        && !root.join(".git").exists()
        && std::env::var("MAGS_DISABLE_STREAM").as_deref() == Ok("1")
        && studio_core::config::studio_config_dir()
            == Some(root.join("Library/Preferences/gamedev-studio")))
    .then(|| root.clone())
}

async fn activate_fixture(
    this: &gpui::WeakEntity<StudioApp>,
    cx: &mut gpui::AsyncApp,
    root: &std::path::Path,
    send: &async_channel::Sender<(Operation, Instant)>,
) -> Result<()> {
    let started = Instant::now();
    let (window, focus) = loop {
        cx.background_executor()
            .timer(Duration::from_millis(100))
            .await;
        ensure!(
            started.elapsed() < Duration::from_secs(12),
            "no isolated window"
        );
        if let Some(window) = this.update(cx, |s, _| {
            let e = &s.editor;
            if isolated(s).as_deref() != Some(root)
                || !send.same_channel(&e.link.as_ref()?.send)
                || e.state["epoch"] != "offline-delete"
                || !e.connected
                || e.busy
            {
                return None;
            }
            Some((e.windows.main?, s.focus.clone()))
        })? {
            break window;
        }
    };
    cx.update_window(window, |_, w, cx| {
        cx.activate(true);
        w.activate_window();
        w.focus(&focus, cx);
    })?;
    let started = Instant::now();
    while !cx.update_window(window, |_, w, _| {
        w.is_window_active() && focus.is_focused(w)
    })? {
        ensure!(
            started.elapsed() < Duration::from_secs(5),
            "inactive fixture window"
        );
        cx.background_executor()
            .timer(Duration::from_millis(80))
            .await;
    }
    Ok(())
}

impl StudioApp {
    pub(in crate::app::editor) fn check_delete_review(&mut self, cx: &mut Context<Self>) {
        let Some(root) = isolated(self) else { return };
        if self.editor.link.is_some() || self.editor.connected {
            return;
        }
        let (send, rx) = async_channel::bounded(1);
        self.editor.link = Some(Connection {
            root: root.clone(),
            send: send.clone(),
            updates: async_channel::bounded(1).1,
            frames: async_channel::bounded(1).1,
            game: async_channel::bounded(1).1,
        });
        self.editor.received(Reply::Snapshot(snapshot()));
        self.editor.message = "Offline Delete input fixture · no Unity connection".into();
        self._tasks.push(cx.spawn(async move |this,cx| {
            if let Err(reason) = activate_fixture(&this, cx, &root, &send).await {
                println!("MAGS_DELETE_STOP {reason}");
                cx.update(|cx| cx.quit());
                return;
            }
            let steps=["ctrl-1","wrong-panel","ctrl-4","held-delete","ime-delete","review-key",
                "ack-cancel","enter","review-click","ack-escape","escape","review-action","ack-stale",
                "tab","switch-twin","enter","prefab","blocked","reset","ctrl-5","project-delete","ctrl-4","review-key","ack-confirm",
                "tab","held-enter","ime-enter","ctrl-z","enter","finish"];
            let key=if cfg!(target_os="macos") {"cmd-backspace"} else {"delete"};
            for (i,step) in steps.into_iter().enumerate(){
                cx.background_executor().timer(Duration::from_millis(if i==0 {1300} else {250})).await;
                let Ok(Some((handle,buttons,hit,mut row)))=this.update(cx,|s,cx|{
                    if isolated(s).as_ref()!=Some(&root) {return None}
                    let e=&mut s.editor;
                    if !send.same_channel(&e.link.as_ref()?.send) || e.link.as_ref()?.root!=root || !e.connected || !e.modern || e.drag.is_some() || e.capture {return None}
                    let mut action=None;
                    if let Ok((op,queued))=rx.try_recv(){
                        let Operation::Objects(args)=&op else {return None};
                        let name=args["action"].as_str()?.to_string();
                        let original=Target::from_state(&root,&snapshot())?;
                        if name=="reviewDelete" && step.starts_with("ack-") && *args==original.delete_request(None) {
                            let mut state=snapshot();
                            state["deleteReview"]=json!({"id":"second","parent":"root","parentName":"Pier","componentCount":2,"token":TOKEN});
                            e.received(Reply::Result(op,Ok(state),queued));
                        } else if name!="deleteObject" || step!="finish" || *args!=original.delete_request(Some(TOKEN)) {
                            return None
                        }
                        // Confirmation terminates at this receiver. Never execute or
                        // synthesize a successful deletion in the offline fixture.
                        action=Some(name);
                    }
                    match step {
                        "switch-twin"=>{
                            let mut next=snapshot();
                            next["selection"]["id"]=json!("first");
                            next["revision"]=json!(5);
                            e.received(Reply::Poll(next));
                        }
                        "prefab"=>{
                            let mut next=snapshot(); next["selection"]["prefab"]=json!(true);
                            e.received(Reply::Snapshot(next));
                        }
                        "reset"=>e.received(Reply::Snapshot(snapshot())),
                        _=>{}
                    }
                    let handle=e.windows.main?;
                    let hit=e.lab_targets.borrow().get("review-delete").map(|b|b.center());
                    let buttons=e.delete_review.as_ref().map(|d|(d.cancel.clone(),d.confirm.clone()));
                    let mut row=json!({"step":step,"i":i,"action":action,"panel":format!("{:?}",e.panel),
                        "selected":e.state["selection"]["id"],"prefab":e.state["selection"]["prefab"],
                        "path":e.delete_review.as_ref().map(|d|d.path.clone()),"busy":e.busy,
                        "projectBlocked":e.message.starts_with("Project Delete is disabled.")});
                    row["ready"]=s.delete_ready().into();
                    cx.notify();
                    Some((handle,buttons,hit,row))
                }) else {println!("MAGS_DELETE_STOP {step}"); break};
                let dispatched=cx.update_window(handle,|_,w,cx|{
                    if !w.is_window_active() {return false}
                    row["focus"]=match buttons {
                        Some((cancel,_)) if cancel.is_focused(w)=>"cancel",
                        Some((_,confirm)) if confirm.is_focused(w)=>"confirm",
                        Some(_)=>"other",
                        None=>"editor"
                    }.into();
                    println!("MAGS_DELETE_INPUT {row}");
                    match step {
                        "review-action"=>w.dispatch_action(Box::new(shortcuts::EditorAction(Command::ReviewDelete)),cx),
                        "review-click"=>{
                            let Some(position)=hit else{return false};
                            let button=MouseButton::Left;
                            w.dispatch_event(PlatformInput::MouseMove(MouseMoveEvent{position,pressed_button:None,modifiers:Default::default()}),cx);
                            w.dispatch_event(PlatformInput::MouseDown(MouseDownEvent{position,button,click_count:1,first_mouse:false,modifiers:Default::default()}),cx);
                            w.dispatch_event(PlatformInput::MouseUp(MouseUpEvent{position,button,click_count:1,modifiers:Default::default()}),cx);
                        }
                        "finish"|"switch-twin"|"prefab"|"reset"=>(),
                        other if other.starts_with("ack-")=>(),
                        other=>{
                            let chord=match other {
                                "wrong-panel"|"held-delete"|"ime-delete"|"review-key"|"blocked"|"project-delete"=>key,
                                "held-enter"|"ime-enter"=>"enter",
                                key=>key,
                            };
                            let keystroke=Keystroke::parse(chord).unwrap();
                            w.dispatch_event(PlatformInput::KeyDown(KeyDownEvent{
                                keystroke:keystroke.clone(),is_held:other.starts_with("held-"),prefer_character_input:other.starts_with("ime-")
                            }),cx);
                            w.dispatch_event(PlatformInput::KeyUp(KeyUpEvent{keystroke}),cx);
                        }
                    }
                    true
                });
                if !matches!(dispatched,Ok(true)){ println!("MAGS_DELETE_STOP window {step}");break; }
            }
            cx.update(|cx|cx.quit());
        }));
    }
}
