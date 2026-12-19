//! Per-project, bounded request timings for the active interactive bridge.
use super::shell::{col, label, row, strip};
use super::*;
use gpui::{Div, Stateful};
use studio_core::editor_session::diagnostics::Record;

#[derive(Default)]
pub(super) struct Panel {
    pub(super) history: History,
    pub(super) open: bool,
    selected: Option<Instant>,
}

impl Operation {
    pub(super) fn title(&self) -> &'static str {
        match self {
            Self::Play(action) => action,
            Self::Tests => "EditMode",
            Self::BuildOrder(_) => "Build scene order",
            Self::Still => "Camera still",
            Self::Console => "Console",
            Self::Objects(v) => match v["action"].as_str() {
                Some("snapshot") => "Hierarchy",
                Some("inspect") => "Inspector",
                Some("begin") => "Start drag",
                Some("commit") => "Apply transform",
                Some("cancel") => "Cancel transform",
                Some("openScene") => "Open scene",
                Some("newScene") => "New scene",
                Some("save") => "Save",
                Some("saveAs") => "Save As",
                Some("undo") => "Undo",
                Some("redo") => "Redo",
                Some("pick" | "select") => "Select object",
                Some("deleteObject") => "Delete object",
                Some("hierarchyMove") => "Move Hierarchy object",
                Some("frame") => "Frame object",
                Some("rename") => "Rename object",
                _ => "Scene action",
            },
        }
    }
}

fn button(id: &'static str, title: impl Into<SharedString>, active: bool) -> Stateful<Div> {
    div()
        .id(id)
        .px_2()
        .h(px(22.))
        .flex_none()
        .flex()
        .items_center()
        .rounded_sm()
        .cursor_pointer()
        .when(active, |d| d.bg(rgb(0x2858c9)))
        .hover(|d| d.bg(rgb(0x394453)))
        .child(title.into())
}
fn utc(r: &Record) -> String {
    let t = r.utc_ms.rem_euclid(86_400_000);
    format!(
        "{:02}:{:02}:{:02}.{:03}",
        t / 3600000,
        t / 60000 % 60,
        t / 1000 % 60,
        t % 1000
    )
}

fn connection_status(connected: bool, open: bool, version: &str) -> (&'static str, u32) {
    // Offline peers identify their simulated Editor in the protocol-1 handshake.
    // A disposable project opened by an actual Editor still has a real version.
    let fixture = version.split_whitespace().any(|part| part.eq_ignore_ascii_case("fixture"));
    let text = match (connected, fixture, open) {
        (false, _, false) => "○  Unity unavailable  ▴",
        (false, _, true) => "○  Unity unavailable  ▾",
        (true, true, false) => "◇  Simulated bridge  ▴",
        (true, true, true) => "◇  Simulated bridge  ▾",
        (true, false, false) => "●  Unity connected  ▴",
        (true, false, true) => "●  Unity connected  ▾",
    };
    (text, if connected && !fixture { OK } else { WARN })
}

#[test]
fn distinguish_fixture_peers_from_attached_and_stale_editors() {
    for open in [false, true] {
        for version in ["Project move fixture", "Inspector enum fixture", "Fixture 1"] {
            let (label, color) = connection_status(true, open, version);
            assert!(label.contains("Simulated bridge"));
            assert_eq!(color, WARN);
            assert_eq!(label.ends_with('▾'), open);
            assert!(connection_status(false, open, version).0.contains("unavailable"));
        }
        assert!(connection_status(true, open, "6000.5.10f1").0.contains("Unity connected"));
        assert_eq!(connection_status(true, open, "6000.5.10f1").1, OK);
    }
}

impl Panel {
    pub(super) fn reconnect(&self) -> Self {
        Self {
            history: self.history.reconnect(),
            open: self.open,
            selected: None,
        }
    }
    pub(super) fn received(&self, reply: &Reply) {
        match reply {
            Reply::SaveReceipt { start, .. }
            | Reply::SceneReady { start, .. }
            | Reply::Result(_, _, start) => self.history.delivered(Some(*start)),
            Reply::Snapshot(_) | Reply::Legacy(..) | Reply::SaveReady { .. } | Reply::Lost(_) => {
                self.history.delivered(None)
            }
            Reply::Connected(_) => {
                if let Some(r) = self.history.rows().iter().find(|r| r.title == "Connect") {
                    self.history.delivered(Some(r.start));
                }
            }
            _ => {}
        }
    }
    pub(super) fn status(&self, connected: bool, version: &str, cx: &mut Context<StudioApp>) -> impl IntoElement {
        let (label, color) = connection_status(connected, self.open, version);
        let view = button("unity-connection", label, false)
            .text_color(rgb(color))
            .when(!self.open, |d| {
                d.tooltip(crate::app::perf::tip(
                    "Unity connection and request history",
                ))
            })
            .on_click(cx.listener(|app, _, _, cx| {
                app.editor.diagnostics.open = !app.editor.diagnostics.open;
                cx.notify();
            }));
        #[cfg(debug_assertions)]
        let view = measure("unity-connection", view, cx);
        view
    }
    pub(super) fn panel(&self, busy: bool, height: f32, cx: &mut Context<StudioApp>) -> Div {
        let records = self.history.rows();
        let selected = records
            .iter()
            .find(|r| Some(r.start) == self.selected)
            .or(records.first());
        let mut list = col()
            .id("unity-requests")
            .overflow_y_scroll()
            .w(px(340.))
            .flex_none()
            .py_1();
        for (i, rec) in records.iter().enumerate() {
            let start = rec.start;
            let result = rec.issue.map(str::to_owned).unwrap_or_else(|| {
                rec.desktop_ms
                    .map(|ms| format!("{ms} ms"))
                    .unwrap_or_else(|| "Waiting…".into())
            });
            list = list.child(
                row()
                    .id(("unity-request", i))
                    .px_2()
                    .h(px(26.))
                    .flex_none()
                    .gap_2()
                    .when(selected.is_some_and(|r| r.start == start), |d| {
                        d.bg(rgb(0x234887))
                    })
                    .cursor_pointer()
                    .hover(|d| d.bg(rgb(0x394453)))
                    .child(label(utc(rec)))
                    .child(rec.title)
                    .child(div().flex_1())
                    .child(
                        div()
                            .when(rec.issue.is_some(), |d| d.text_color(rgb(WARN)))
                            .child(result),
                    )
                    .on_click(cx.listener(move |s, _, _, cx| {
                        s.editor.diagnostics.selected = Some(start);
                        cx.notify();
                    })),
            );
        }
        let mut detail = col()
            .id("unity-request-steps")
            .overflow_y_scroll()
            .flex_1()
            .px_3()
            .py_1()
            .gap_1();
        if let Some(r) = selected {
            let last = r.steps.last().map_or("Requested", |(_, s)| *s);
            let id =
                r.id.map(|v| format!("  ·  …{}", &v.simple().to_string()[24..]))
                    .unwrap_or_default();
            detail = detail.child(
                row()
                    .gap_2()
                    .child(r.title)
                    .child(label(format!("{} UTC{id}", utc(r))))
                    .when_some(r.editor_ms, |d, ms| {
                        d.child(label(format!("Unity {ms} ms")))
                    })
                    .when_some(r.desktop_ms, |d, ms| {
                        d.child(label(format!("Desktop {ms} ms")))
                    }),
            );
            if let Some(problem) = r.issue {
                detail = detail.child(
                    div()
                        .text_color(rgb(WARN))
                        .child(format!("{problem}  ·  Last confirmed step — {last}")),
                );
            }
            for &(ms, step) in &r.steps {
                detail = detail.child(
                    row()
                        .flex_none()
                        .child(label(format!("+{ms} ms")).w(px(84.)))
                        .child(step),
                );
            }
            if let Some(ms) = r.desktop_ms {
                detail = detail.child(
                    row()
                        .child(label(format!("+{ms} ms")).w(px(84.)))
                        .child("Received by MAGS"),
                );
            }
        } else {
            detail = detail.child(label("Open a project to inspect Unity requests."));
        }
        let retry = button("unity-check-again", "Reconnect", false)
            .when(busy, |d| d.opacity(0.45))
            .on_click(cx.listener(|app, _, _, cx| {
                if !app.editor.busy {
                    app.editor_command(Command::Retry, cx);
                }
            }));
        #[cfg(debug_assertions)]
        let retry = measure("unity-check-again", retry, cx);
        col()
            .h(px((height * 0.29).clamp(130., 245.)))
            .flex_none()
            .child(
                strip()
                    .gap_2()
                    .child("Unity connection")
                    .child(label("Recent requests · UTC"))
                    .child(div().flex_1())
                    .child(retry)
                    .child(
                        button("close-unity-requests", "Close", false).on_click(cx.listener(
                            |s, _, _, cx| {
                                s.editor.diagnostics.open = false;
                                cx.notify();
                            },
                        )),
                    ),
            )
            .child(
                row()
                    .items_stretch()
                    .min_h_0()
                    .flex_1()
                    .child(list)
                    .child(div().w(px(1.)).bg(rgb(0x111318)))
                    .child(detail),
            )
    }
}
#[cfg(debug_assertions)]
fn measure(name: &'static str, view: Stateful<Div>, cx: &mut Context<StudioApp>) -> Stateful<Div> {
    if std::env::var("MAGS_CHECK_INPUT").as_deref() != Ok("connection-history") {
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

#[cfg(debug_assertions)]
mod check {
    use super::*;
    use gpui::{
        AppContext, Keystroke, MouseDownEvent, MouseMoveEvent, MouseUpEvent, PlatformInput,
    };
    impl StudioApp {
        pub(in crate::app::editor) fn check_connection_history(&mut self, cx: &mut Context<Self>) {
            let Some(root) = self.editor.lab.clone() else {
                return;
            };
            if self.backend.studio().is_some()
                || root.join("ProjectSettings").exists()
                || !root.join(".mags-connection-fixture").is_file()
                || std::env::var("MAGS_DISABLE_STREAM").as_deref() != Ok("1")
            {
                return;
            }
            self._tasks.push(cx.spawn(async move |this,cx| {
                let result: Result<()> = async {
                    let test=std::env::var("MAGS_CONNECTION_CASE")?;
                    let key=match test.as_str() {
                        "unsupported"=>Some("ctrl-shift-c"),
                        "receipt"|"timeout"|"conflict"=>Some("ctrl-z"),
                        "busy"|"stale"|"wrong"|"reload"|"restart"=>None,
                        _=>anyhow::bail!("Invalid lab case"),
                    };
                    let began=Instant::now();
                    let mut opened=false;
                    let mut dispatched=false;
                    let mut activated=false;
                    let mut report=false;
                    let mut retry=false;
                    loop {
                        cx.background_executor().timer(Duration::from_millis(125)).await;
                        ensure!(began.elapsed()<Duration::from_secs(30),"input timed out");
                        let Some((window,focus,connected,busy,open,button,records))=this.update(cx,|s,_|{
                            let e=&s.editor;
                            if s.backend.studio().is_some() || e.link.as_ref()?.root!=root || root.join("ProjectSettings").exists(){return None;}
                            let name=if opened {"unity-check-again"}else{"unity-connection"};
                            let hit=e.lab_targets.borrow().get(name).map(|b|b.center());
                            Some((e.windows.main?,s.focus.clone(),e.connected,e.busy,e.diagnostics.open,hit,e.diagnostics.history.rows()))
                        })? else {continue};
                        if !activated {
                            cx.update_window(window,|_,w,cx| {cx.activate(true);w.activate_window();w.focus(&focus,cx);})?;
                            activated=true;
                            continue;
                        }
                        if !cx.update_window(window,|_,w,_|w.is_window_active())? {continue;}
                        if !opened || (report && !retry && root.join(".retry").is_file()) {
                            let Some(position)=button else {continue};
                            cx.update_window(window,|_,w,cx|{
                                let button=MouseButton::Left;
                                w.dispatch_event(PlatformInput::MouseMove(MouseMoveEvent{position,pressed_button:None,modifiers:Default::default()}),cx);
                                w.dispatch_event(PlatformInput::MouseDown(MouseDownEvent{position,button,click_count:1,first_mouse:false,modifiers:Default::default()}),cx);
                                w.dispatch_event(PlatformInput::MouseUp(MouseUpEvent{position,button,click_count:1,modifiers:Default::default()}),cx);
                            })?;
                            retry=opened;
                            opened=true;
                            continue;
                        }
                        if !open||busy{continue;}
                        if connected && !dispatched && key.is_some() {
                            cx.update_window(window,|_,w,cx|{
                                w.focus(&focus,cx);
                                w.dispatch_event(PlatformInput::KeyDown(KeyDownEvent{
                                    keystroke:Keystroke::parse(key.unwrap()).unwrap(),is_held:false,prefer_character_input:false
                                }),cx);
                            })?;
                            dispatched=true;
                            continue;
                        }
                        if connected && matches!(test.as_str(),"reload"|"restart") && !dispatched {
                            std::fs::write(root.join(".reload"),"")?;
                            dispatched=true;
                        }
                        let Some(r)=records.first() else {continue};
                        if !report && test == "conflict" && connected { continue; }
                        if !report && ((r.issue.is_some() && r.desktop_ms.is_some()) ||
                                (matches!(test.as_str(),"reload"|"restart")&&dispatched&&!connected)) {
                            let data=json!({"title":r.title,"steps":r.steps,"issue":r.issue,"desktop":r.desktop_ms,
                                "editor":r.editor_ms,"id":r.id.map(|i|i.to_string()),"connected":connected,"open":open});
                            std::fs::write(root.join("report.json"),data.to_string())?;
                            report=true;
                        }
                        if retry && connected && records.iter().filter(|r|r.title=="Connect").count()==2 {
                            let rows=records.iter().map(|r|json!({"title":r.title,"steps":r.steps,"issue":r.issue})).collect::<Vec<_>>();
                            std::fs::write(root.join("recovered.json"),json!(rows).to_string())?;
                            break;
                        }
                    }
                    Ok(())
                }.await;
                if let Err(err)=result{eprintln!("MAGS_CONNECTION_FAILED {err}");}
                cx.update(|app|app.quit());
            }));
        }
    }
}
