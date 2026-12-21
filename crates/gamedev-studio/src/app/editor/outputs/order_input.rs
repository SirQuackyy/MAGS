//! Local input proof for the two adjacent files in the model review lab.
use super::*;
use gpui::{AppContext, Bounds, MouseUpEvent, PlatformInput};
use std::{cell::Cell, io::Write, rc::Rc};

#[derive(Default)]
pub(super) struct Hits(Rc<Cell<[Option<Bounds<Pixels>>; 4]>>);

impl Hits {
    pub(super) fn sound(&self) -> Option<Bounds<Pixels>> {
        self.0.get()[3]
    }

    pub(super) fn mark(&self, d: gpui::Stateful<Div>, i: usize) -> gpui::Stateful<Div> {
        if i > 3
            || (std::env::var_os("MAGS_CHECK_DEPENDENCY_ORDER").is_none()
                && std::env::var("MAGS_CHECK_AUDIO_SEAM").as_deref() != Ok("1"))
        {
            return d;
        }
        let stash = self.0.clone();
        d.relative().child(
            gpui::canvas(
                |_, _, _| {},
                move |bounds, _, _, _| {
                    let mut marks = stash.get();
                    marks[i] = Some(bounds);
                    stash.set(marks);
                },
            )
            .absolute()
            .top_0()
            .left_0()
            .size_full(),
        )
    }
}

fn safe(s: &StudioApp) -> bool {
    repeat_input::safe(s)
        && ["MAGS_REVIEW_FIXTURE", "MAGS_CHECK_DEPENDENCY_ORDER"]
            .iter()
            .all(|v| std::env::var(v).as_deref() == Ok("1"))
        && std::env::var("MAGS_CHECK_INPUT").as_deref() == Ok("outputs")
        && s.editor.lab.as_ref().is_some_and(|p| {
            p.join(".mags-order")
                .symlink_metadata()
                .is_ok_and(|m| m.is_file() && m.len() == 0)
        })
}

impl StudioApp {
    pub(super) fn check_dependency_order(&mut self, cx: &mut Context<Self>) {
        if !safe(self) {
            eprintln!("MAGS_ORDER_ABORT isolation");
            cx.quit();
            return;
        }
        self.show_outputs(None, cx);
        self._tasks.push(cx.spawn(async move |this, cx| {
            if let Err(error) = run(this, cx).await {
                eprintln!("MAGS_ORDER_ABORT {error}");
            }
            cx.update(|app| app.quit());
        }));
    }
}

async fn run(this: gpui::WeakEntity<StudioApp>, cx: &mut gpui::AsyncApp) -> Result<()> {
    let mut owner: Option<(gpui::AnyWindowHandle, std::sync::Weak<()>)> = None;
    let mut manifest = None;
    for (step, impact, button) in [
        ("initial", false, 1),
        ("sorted", true, 0),
        ("restored", false, 1),
        ("open", true, 3),
        ("sound", true, 0),
        ("back", true, 0),
        ("finish", false, 4),
    ] {
        let start = Instant::now();
        loop {
            ensure!(
                start.elapsed() < Duration::from_secs(15),
                "Paint timeout at {step}"
            );
            cx.background_executor()
                .timer(Duration::from_millis(155))
                .await;
            let Some(window) = this.read_with(cx, |app, _| app.editor.windows.main)? else {
                continue;
            };
            let ready=cx.update_window(window,|_,w,cx|->Result<bool>{
                if !w.is_window_active() || cx.active_window()!=Some(window) || w.pending_input().is_some() || w.modifiers().modified() {
                    ensure!(owner.is_none(),"Lost keyboard ownership at {step}");return Ok(false);
                }
                let state=this.read_with(cx,|s,_|->Result<_>{
                    let b=&s.editor.outputs;
                    ensure!(safe(s)&&s.editor.windows.main==Some(window)&&b.pending.is_none()&&!b.confirm&&b.error.is_none()
                        &&s.editor_unobstructed()&&!s.editor.capture,"Unowned review");
                    if s.tab!=Tab::Review || b.scan || b.loading {return Ok(None)}
                    let Some((l,file))=b.loaded.as_ref().zip(b.chosen.as_ref()) else {return Ok(None)};
                    let c=l.comparison.as_ref().context("Expected staged comparison")?;
                    ensure!(file.root==*s.editor.lab.as_ref().unwrap() && c.plan.files.len()==3 && !b.media_current,"Wrong review root");
                    if let Some(plan)=&manifest {ensure!(plan==&c.plan,"Manifest changed")}else{manifest=Some(c.plan.clone());}
                    let visit=Arc::downgrade(&b.decision_visit);
                    if let Some((handle,token))=&owner {
                        ensure!(*handle==window && token.ptr_eq(&visit)==!matches!(step,"sound"|"back"),"Review visit changed");
                    }
                    if step=="sound" {
                        ensure!(file.parent_submission().is_some() && file.decision_target().is_none()
                            && file.name()=="Lantern_sound.wav" && c.selected().proposed.sha256==l.sha,"Wrong attachment");
                        let Some(back)=b.order_hits.0.get()[0] else {return Ok(None)};
                        let parent=file.parent_submission().unwrap();
                        let files=studio_core::review::included_files(parent.review.as_deref().unwrap())?;
                        let order=c.sibling_order(&files).context("Companions changed")?;
                        ensure!(c.impact_first && order==[1,0] && back.size.width>px(6.) && back.size.height>px(6.)
                            && back.origin.x>=px(0.) && back.origin.y>=px(0.) && back.right()<=w.viewport_size().width
                            && back.bottom()<=w.viewport_size().height,"No visible Back control or lost order");
                        owner=Some((window,visit));
                        println!("MAGS_ORDER {}",json!({"step":step,"sha":l.sha,"file":file.name(),"decision":false,
                            "impact":c.impact_first,"order":order}));
                        return Ok(Some(Some(back.center())));
                    }
                    ensure!(file.name()=="Lantern.glb" && c.selected().proposed.sha256==l.sha,"Wrong parent");
                    let (rows,order)=c.companions(&l.included).context("Unverified companions")?;
                    let marks=b.order_hits.0.get();
                    let Some([a,bounds,image,sound])=marks[0].zip(marks[1]).zip(marks[2].zip(marks[3]))
                        .map(|((a,b),(c,d))|[a,b,c,d]) else {return Ok(None)};
                    if c.impact_first!=impact || (sound.origin.y<image.origin.y)!=impact { return Ok(None); }
                    ensure!(rows[0].proposed.name=="Lantern_reference.png"&&rows[1].proposed.name=="Lantern_sound.wav" &&
                        order==if impact{[1,0]}else{[0,1]},"Wrong row order");
                    owner=Some((window,visit));
                    let screen=[a,bounds,image,sound];
                    ensure!(screen.iter().all(|m|m.origin.x>=px(0.) && m.origin.y>=px(0.) &&
                        m.size.width>=px(10.)&&m.size.height>=px(10.)&&m.right()<=w.viewport_size().width &&
                        m.bottom()<=w.viewport_size().height),"Clipped control");
                    let at=screen.get(button).map(|b|b.center());
                    println!("MAGS_ORDER {}",json!({"step":step,"impact":impact,"order":order,"sha":l.sha,
                        "imageY":f32::from(image.origin.y),"soundY":f32::from(sound.origin.y),"button":button,
                        "summary":c.summary(),"actions":[rows[0].action(),rows[1].action()]}));
                    Ok(Some(at))
                })??;
                let Some(at)=state else {return Ok(false)};
                if let Some(position)=at{
                    let button=MouseButton::Left;
                    w.dispatch_event(PlatformInput::MouseMove(MouseMoveEvent{position,pressed_button:None,modifiers:Default::default()}),cx);
                    w.dispatch_event(PlatformInput::MouseDown(MouseDownEvent{button,position,click_count:1,first_mouse:false,modifiers:Default::default()}),cx);
                    w.dispatch_event(PlatformInput::MouseUp(MouseUpEvent{button,position,click_count:1,modifiers:Default::default()}),cx);
                }
                Ok(true)
            })??;
            if ready {
                break;
            }
        }
        if step == "initial" {
            println!("MAGS_ORDER_CAPTURE sorted");
            std::io::stdout().flush()?;
            cx.background_executor()
                .timer(Duration::from_millis(3400))
                .await;
        }
    }
    println!("MAGS_ORDER_DONE");
    Ok(())
}
