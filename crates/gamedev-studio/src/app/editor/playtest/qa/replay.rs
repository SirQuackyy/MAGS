//! Synthetic receipts, genuine GPUI hit-testing. The disconnected lab never
//! creates a bridge client. Only a disposable Git checkout is inspected.
use super::*;
use gpui::{
    AppContext, Div, MouseDownEvent, MouseMoveEvent, MouseUpEvent, PlatformInput, Stateful,
};

pub(in crate::app::editor) fn enabled() -> bool {
    std::env::var("MAGS_CHECK_INPUT").as_deref() == Ok("playtest-qa")
}

fn fixture(root: &Path) -> bool {
    enabled()
        && std::env::var("MAGS_DISABLE_STREAM").as_deref() == Ok("1")
        && root.canonicalize().ok().as_deref() == Some(root)
        && root.file_name().is_some_and(|name| name == "Lab")
        && root
            .join(".git")
            .symlink_metadata()
            .is_ok_and(|m| m.is_dir())
        && [".mags-disposable", ".mags-qa-offline"].iter().all(|name| {
            root.join(name)
                .symlink_metadata()
                .is_ok_and(|m| m.is_file() && m.len() == 0)
        })
        && ["ProjectSettings", "Packages", "Library"]
            .iter()
            .all(|name| {
                root.join(name)
                    .symlink_metadata()
                    .is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound)
            })
}

pub(in crate::app::editor) fn measure(
    name: &'static str,
    view: Stateful<Div>,
    cx: &mut Context<StudioApp>,
) -> Stateful<Div> {
    if !enabled() {
        return view;
    }
    let weak = cx.entity().downgrade();
    view.relative().child(
        gpui::canvas(
            |_, _, _| {},
            move |bounds, _, _, cx| {
                if let Some(app) = weak.upgrade() {
                    app.read(cx)
                        .editor
                        .lab_targets
                        .borrow_mut()
                        .insert(name, bounds);
                }
            },
        )
        .absolute()
        .top_0()
        .left_0()
        .size_full(),
    )
}

// Build observations in a detached model, never by impersonating a live
// project or a connected peer in the running application.
fn examples(root: &Path, head: &str, prior: &str) -> Journal {
    let mut e = Editor {
        mode: Mode::Playtest,
        peer: Some(Peer {
            project: root.to_owned(),
            pid: std::process::id(),
            version: "Offline fixture".into(),
            epoch: None,
            screenshot: false,
            shader_preview: false,
            shader_scene_mesh: false,
        }),
        state: json!({"activeScene":"Assets/Fixture.unity","playing":false,"dirty":false}),
        ..Default::default()
    };
    let clean = Pin::Clean(head.to_owned());
    e.record_play(Event::Sent);
    e.received(Reply::Measured(
        Operation::Play("enter"),
        Ok(json!({"isPlaying":true})),
        Instant::now(),
        clean.clone(),
    ));
    e.state["playing"] = json!(true);
    e.record_play(Event::Input(1, true));
    e.received(Reply::Measured(
        Operation::Play("exit"),
        Ok(json!({"isPlaying":false})),
        Instant::now(),
        clean.clone(),
    ));
    e.state["playing"] = json!(false);
    e.journal.selected = Some(3);
    for (name, after) in [
        ("Fixture.LightEnabled", clean.clone()),
        ("Fixture.ChangedCheckout", Pin::Clean(prior.into())),
    ] {
        e.qa_request();
        let result = json!({"mode":"EditMode","passed":7,"failed":1,"skipped":0,"inconclusive":0,
            "failures":[{"name":name,"message":"omit fixture details","stack":"omit fixture frames"}]});
        e.received(Reply::Measured(
            Operation::Tests,
            Ok(result),
            Instant::now(),
            bracket(clean.clone(), after),
        ));
    }
    e.journal.selected = None;
    e.journal
}

pub(in crate::app::editor::playtest) fn offline(app: &StudioApp, root: &Path) -> bool {
    let e = &app.editor;
    app.backend.studio().is_none()
        && app.editor_visible()
        && app.editor_unobstructed()
        && app.tab == Tab::Home
        && e.lab.as_deref() == Some(root)
        && !e.connected
        && e.peer.is_none()
        && !e.busy
        && !e.capture
        && e.picture.is_none()
        && e.game.is_none()
        && e.link
            .as_ref()
            .is_some_and(|link| link.root == root && link.send.is_closed())
}

impl StudioApp {
    pub(in crate::app::editor) fn check_playtest_qa(&mut self, cx: &mut Context<Self>) {
        let Some(root) = self.editor.lab.clone() else {
            return;
        };
        if self.backend.studio().is_some() || !fixture(&root) {
            return;
        }
        self._tasks.push(cx.spawn(async move |this, cx| {
            if run(&this, cx, root).await.is_err() {
                eprintln!("MAGS_QA_FAILED offline replay");
            }
            cx.update(|app| app.quit());
        }));
    }
}

async fn run(
    this: &gpui::WeakEntity<StudioApp>,
    cx: &mut gpui::AsyncApp,
    root: PathBuf,
) -> Result<()> {
    let expected = std::env::var("MAGS_QA_HEAD")?;
    let prior = std::env::var("MAGS_QA_PRIOR")?;
    ensure!(
        prior.len() == 40 && prior.bytes().all(|b| b.is_ascii_hexdigit()) && prior != expected,
        "bad fixture identities"
    );
    let path = root.clone();
    let actual = cx
        .background_executor()
        .spawn(async move { playtest_revision(&path) })
        .await;
    ensure!(
        actual == Pin::Clean(expected.clone()),
        "unverified checkout"
    );
    let start = Instant::now();
    let (window, focus, owner) = loop {
        cx.background_executor()
            .timer(Duration::from_millis(85))
            .await;
        ensure!(start.elapsed() < Duration::from_secs(12), "not ready");
        if let Some(setup) = this.update(cx, |s, cx| {
            if !offline(s, &root) {
                return None;
            }
            let window = s.editor.windows.main?;
            let e = &mut s.editor;
            e.journal = examples(&root, &expected, &prior);
            e.journal.bind_project(&root, None);
            if evidence::reload::enabled() {
                evidence::reload::seed(&mut e.journal, &root)?;
            }
            e.mode = Mode::Playtest;
            e.maximized = false;
            e.message = if evidence::reload::enabled() {
                "Offline QA fixture · synthetic frames and test results"
            } else {
                "Offline QA fixture · simulated EditMode receipts"
            }
            .into();
            e.lab_targets.borrow_mut().clear();
            cx.notify();
            Some((window, s.focus.clone(), e.keys.clone()))
        })? {
            break setup;
        }
    };
    cx.update_window(window, |_, w, cx| {
        cx.activate(true);
        w.activate_window();
        w.focus(&focus, cx);
    })?;
    let started = Instant::now();
    while !cx.update_window(window, |_, w, _| w.is_window_active())? {
        ensure!(
            started.elapsed() < Duration::from_secs(4),
            "inactive window"
        );
        cx.background_executor()
            .timer(Duration::from_millis(90))
            .await;
    }
    for (stage, selected, target) in [
        ("disabled", None, "qa-disabled"),
        ("stale", None, "qa-stale"),
        ("linked", Some(6), "qa-linked"),
        ("event", Some(5), "qa-link"),
        ("return", Some(3), "qa-link"),
        ("done", Some(5), "qa-link"),
    ] {
        let start = Instant::now();
        let (position, proof) = loop {
            cx.background_executor()
                .timer(Duration::from_millis(145))
                .await;
            ensure!(start.elapsed() < Duration::from_secs(5), "no target");
            if let Some(sample)=this.update(cx,|s,_| {
                let e=&s.editor;
                let j=&e.journal;
                if !offline(s,&root) || e.windows.main!=Some(window) || !Arc::ptr_eq(&e.keys,&owner)
                    || e.mode!=Mode::Playtest || j.selected!=selected || j.entries.len()!=6 {
                    return None;
                }
                let mut hits=e.lab_targets.borrow_mut();
                let hit=*hits.get(target)?;
                let link=selected.and_then(|id|j.counterpart(id).map(|c|c.0));
                if hit.size.width<px(12.) || hit.size.height<px(8.) || !hits.contains_key("qa-disabled")
                    || hits.contains_key("qa-link")!=link.is_some(){return None}
                let detail=selected.and_then(|id| j.entries.iter().find(|r|r.0==id)).map(|r|{
                    match &r.2 {
                        Event::Qa(report) => json!({"names":report.names,"counts":report.counts,"alert":report.alert(),
                            "candidate":report.candidate(),"head":match &report.pin {Pin::Clean(id)=>Some(id), _=>None}}),
                        Event::Input(1,true) => json!({"key":"W","down":true,"head":j.play_candidate(3)}),
                        _=>Value::Null,
                    }
                });
                let position=hit.center();
                let proof=json!({"stage":stage,"before":selected,"target":target,"link":link,"detail":detail,
                    "events":j.entries.len(),"connected":e.connected,"busy":e.busy,"capture":e.capture,
                    "click":stage!="done","center":[f32::from(position.x),f32::from(position.y)],
                    "size":[f32::from(hit.size.width),f32::from(hit.size.height)]});
                hits.clear();
                Some((position,proof))
            })? {break sample}
        };
        println!("MAGS_QA_INPUT {proof}");
        if matches!(stage, "linked" | "done") {
            cx.background_executor()
                .timer(Duration::from_millis(2000))
                .await;
        }
        cx.update_window(window, |_, w, cx| -> Result<()> {
            ensure!(w.is_window_active(), "focus lost");
            if stage != "done" {
                let button = MouseButton::Left;
                w.dispatch_event(
                    PlatformInput::MouseMove(MouseMoveEvent {
                        position,
                        pressed_button: None,
                        modifiers: Default::default(),
                    }),
                    cx,
                );
                w.dispatch_event(
                    PlatformInput::MouseDown(MouseDownEvent {
                        position,
                        button,
                        click_count: 1,
                        first_mouse: false,
                        modifiers: Default::default(),
                    }),
                    cx,
                );
                w.dispatch_event(
                    PlatformInput::MouseUp(MouseUpEvent {
                        position,
                        button,
                        click_count: 1,
                        modifiers: Default::default(),
                    }),
                    cx,
                );
            }
            Ok(())
        })??;
    }
    if evidence::reload::enabled() {
        ensure!(fixture(&root), "fixture changed");
        evidence::reload::run(this, cx, &root, window, owner).await?;
    }
    ensure!(fixture(&root), "fixture changed");
    println!("MAGS_QA_DONE");
    Ok(())
}

#[test]
fn playtest_qa_offline_sample_links_only_the_matching_run() {
    let head = "a".repeat(40);
    let j = examples(Path::new("offline"), &head, &"b".repeat(40));
    assert_eq!(j.entries.len(), 6);
    assert_eq!(j.selected, None);
    assert_eq!(j.counterpart(3), Some((5, "QA #5".into())));
    assert_eq!(j.counterpart(5), Some((3, "Event #3".into())));
    assert_eq!(j.counterpart(6), None);
    for (i, expected) in [(0, Pin::Changed), (1, Pin::Clean(head))] {
        let Event::Qa(report) = &j.entries[i].2 else {
            panic!("missing EditMode observation")
        };
        assert_eq!(report.pin, expected);
        assert_eq!(report.counts, Some([7, 1, 0, 0]));
        assert!(report.alert());
    }
}
