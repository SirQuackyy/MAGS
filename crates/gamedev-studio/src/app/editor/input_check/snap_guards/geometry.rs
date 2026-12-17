//! Opt-in, cancel-only proof for PierLab.CreateSnap. Never send a proposal,
//! Transform sample, commit, Undo, save, or retry on a missing receipt.
use super::*;
use anyhow::Context as _;

pub(super) fn allowed(op: &Operation) -> bool {
    matches!(op,Operation::Objects(a) if matches!(a["action"].as_str(),
        Some("select"|"snapshot"|"cancel"|"snapQuery")) ||
        (a["action"]=="begin" && a["snapProbe"]==1 && a["tool"]==1 && a["projection"].is_u64()))
}

struct Harness<'a> {
    lab: &'a Lab,
    this: &'a gpui::WeakEntity<StudioApp>,
    window: gpui::AnyWindowHandle,
    pane: &'a gpui::FocusHandle,
    plan: bool,
}

impl Harness<'_> {
    fn check(&self, cx: &mut gpui::AsyncApp) -> Result<()> {
        cx.update_window(self.window, |_, w, _| focused(w, self.pane))??;
        Ok(())
    }

    async fn wait(&self, cx: &mut gpui::AsyncApp, action: &str) -> Result<Value> {
        let start = Instant::now();
        loop {
            ensure!(start.elapsed() < Duration::from_secs(5));
            cx.background_executor()
                .timer(Duration::from_millis(23))
                .await;
            self.check(cx)?;
            let reply = self.this.update(cx, |s, _| -> Result<_> {
                let e = self.lab.editor(s)?;
                ensure!(
                    e.drag.is_none() && !e.vertex_held && e.tool == 1 && e.panel == Panel::Scene
                );
                if e.busy {
                    return Ok(None);
                }
                let (kind, v) = s
                    .editor
                    .lab_probe_reply
                    .take()
                    .context("Missing geometry receipt")?;
                ensure!(
                    kind == action
                        && v["selection"]["id"] == self.lab.id
                        && position(&v["selection"])
                );
                Ok(Some(v))
            })??;
            if let Some(v) = reply {
                return Ok(v);
            }
        }
    }

    async fn projected(
        &self,
        cx: &mut gpui::AsyncApp,
        baseline: &Value,
        after: u64,
        mut args: Value,
    ) -> Result<Value> {
        let start = Instant::now();
        let action = if args["snapProbe"] == 1 {
            "begin"
        } else {
            "snapQuery"
        };
        loop {
            ensure!(start.elapsed() < Duration::from_secs(3));
            cx.background_executor()
                .timer(Duration::from_millis(24))
                .await;
            self.check(cx)?;
            let sent = self.this.update(cx, |s, _| -> Result<bool> {
                let e = self.lab.editor(s)?;
                ensure!(e.panel == Panel::Scene && e.tool == 1 && !e.busy && e.drag.is_none());
                let issued = now();
                let Ok(view) = e.align_request(issued) else {
                    return Ok(false);
                };
                if view.sequence <= after {
                    return Ok(false);
                }
                ensure!(
                    view.stream == self.lab.stream
                        && view.ack == 0
                        && e.state["selection"] == baseline["selection"]
                        && e.state["revision"] == baseline["revision"]
                        && e.state["treeRevision"] == baseline["treeRevision"]
                        && e.state["cameraFollow"]["session"]
                            == baseline["cameraFollow"]["session"]
                        && baseline["handleModes"]["projection"] == view.projection
                        && e.lab_probe_reply.is_none()
                );
                args["session"] = baseline["cameraFollow"]["session"].clone();
                args["projection"] = json!(view.projection);
                args["treeRevision"] = baseline["treeRevision"].clone();
                args["scene"] = json!(SCENE);
                args["stream"] = json!(view.stream);
                args["axis"] = json!(if self.plan { 1 } else { 0 });
                if action == "snapQuery" {
                    args["capturedMs"] = json!(view.captured);
                    args["issuedMs"] = json!(issued);
                    args["sequence"] = json!(view.sequence);
                    args["ack"] = json!(view.ack);
                }
                s.editor.object(action, args.take());
                ensure!(s.editor.busy);
                Ok(true)
            })??;
            if sent {
                break;
            }
        }
        self.wait(cx, action).await
    }
}

pub(super) async fn run(
    this: &gpui::WeakEntity<StudioApp>,
    cx: &mut gpui::AsyncApp,
    lab: &Lab,
    window: gpui::AnyWindowHandle,
    pane: &gpui::FocusHandle,
    files: [String; 2],
) -> Result<()> {
    let flag = lab.root.join(".mags-snap-geometry");
    let marker = b"static-north-pier-v1";
    ensure!(
        flag.canonicalize()? == flag
            && flag.metadata()?.len() == marker.len() as u64
            && std::fs::read(&flag)? == marker
    );
    let plan = std::env::var("MAGS_SNAP_PLAN").as_deref() == Ok("1");
    if plan {
        // Keep this opt-in extension off every unverified bridge.
        let marker = lab.root.join(".mags-snap-plan");
        ensure!(
            marker.canonicalize()? == marker
                && marker.metadata()?.len() == 7
                && std::fs::read(&marker)? == b"plan-v1"
        );
    }
    let h = Harness {
        plan,
        lab,
        this,
        window,
        pane,
    };
    let selected = h.wait(cx, "select").await?;
    ensure!(selected["selection"]["id"] == lab.id && selected["dirty"] == false);
    let begin = h
        .projected(cx, &selected, 0, json!({"snapProbe":1,"tool":1}))
        .await?;
    let token = begin["gesture"]
        .as_str()
        .filter(|t| t.len() == 32 && t.bytes().all(|b| b.is_ascii_hexdigit()))
        .context("Invalid gesture")?;
    let outcome: Result<()> = async {
        ensure!(begin["snapProbe"]==1);
        let mut sequence=begin["snapAfterSequence"].as_u64().context("Missing probe floor")?;
        println!("MAGS_GEOMETRY_START {sequence}");
        // Coordinates are projected from the original PierLab camera (16:9).
        // Use an exposed upper corner so dense trim around the other edge
        // cannot exhaust the vertex candidate budget.
        for (kind,x,y) in [
            ("sourceVertex",0.552646,0.395582),
            ("targetVertex",0.196039,0.731181),
            ("surface",0.474428,0.623015),
            ("surface",0.15,0.04),
        ] {
            let reply=h.projected(cx,&selected,sequence,json!({"kind":kind,"x":x,"y":y,"gesture":token})).await?;
            let snap=&reply["snap"];
            sequence=snap["sequence"].as_u64().context("Missing sequence")?;
            println!("MAGS_GEOMETRY_QUERY {}",json!({"kind":kind,"x":x,"y":y,"sequence":sequence,"hit":snap["hit"],"issue":snap["issue"],"point":snap["point"],"triangle":snap["triangle"],"vertex":snap["vertex"]}));
        }
        if plan {
            let (source_x, source_y) = (0.552646, 0.395582);
            for (kind,x,y,expected) in [
                ("targetVertex",0.196039,0.731181,"offAxis"),
                ("surface",0.5495986482474646,0.6258030918702095,""),
            ] {
                let source=h.projected(cx,&selected,sequence,json!({"kind":"sourceVertex","x":source_x,"y":source_y,"gesture":token})).await?;
                let src=&source["snap"];
                ensure!(src["hit"]==true);
                let from=src["sequence"].as_u64().context("Missing source frame")?;
                let reply=h.projected(cx,&selected,from,json!({"kind":kind,"x":x,"y":y,"gesture":token,"planMove":1})).await?;
                let dst=&reply["snap"];
                sequence=dst["sequence"].as_u64().context("Missing destination frame")?;
                let candidate=&dst["moveCandidate"];
                ensure!(candidate["sourceSequence"]==from && candidate["issue"]==expected && candidate["axis"]==1 && candidate["global"]==false);
                if expected.is_empty() {
                    let near=|v:&Value,t:f64|v.as_f64().is_some_and(|x|(x-t).abs()<0.00002);
                    let p=&candidate["position"];
                    ensure!(near(&candidate["value"],-2.24) && near(&p[0],0.) && near(&p[1],-2.24) && near(&p[2],0.));
                }
                println!("MAGS_GEOMETRY_PLAN {}",json!({
                    "source":src["point"], "target":dst["point"],
                    "sourceSequence":from, "sourceX":source_x, "sourceY":source_y,
                    "x":x, "y":y, "sequence":sequence,"kind":kind,"candidate":candidate
                }));
            }
        }
        Ok(())
    }
    .await;
    // A missing probe marker on an older bridge also comes through this
    // cleanup. Do not retry if the bridge is lost or the selection changed.
    this.update(cx, |s, _| -> Result<()> {
        let e = lab.editor(s)?;
        ensure!(!e.busy && e.drag.is_none() && e.state["selection"]["id"] == lab.id);
        s.editor.object("cancel", json!({"gesture":token}));
        ensure!(s.editor.busy);
        Ok(())
    })??;
    h.wait(cx, "cancel").await?;
    outcome?;
    this.update(cx, |s, _| s.editor.object("snapshot", json!({})))?;
    let after = h.wait(cx, "snapshot").await?;
    ensure!(
        after["selection"] == selected["selection"]
            && after["revision"] == selected["revision"]
            && after["treeRevision"] == selected["treeRevision"]
            && after["dirty"] == false
            && after.get("gesture").is_none()
            && fixture(&lab.root)? == files
            && !lab.session.validate()?.is_playing
    );
    println!("MAGS_GEOMETRY_END clean");
    Ok(())
}

#[test]
fn geometry_probe_cannot_submit_an_edit_or_open_an_ordinary_gesture() {
    for action in ["commit", "undo", "save", "begin", "inspect", "deleteObject"] {
        assert!(!allowed(&Operation::Objects(json!({"action":action}))));
    }
    assert!(allowed(&Operation::Objects(
        json!({"action":"begin","snapProbe":1,"tool":1,"projection":4})
    )));
    assert!(allowed(&Operation::Objects(json!({"action":"snapQuery"}))));
}
