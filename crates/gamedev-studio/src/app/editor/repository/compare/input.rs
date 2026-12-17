//! Native input in an explicitly marked, disconnected Git fixture. Logs
//! row numbers and change categories, never file text, names or full IDs.
use super::*;
use gpui::{AppContext, Keystroke, MouseDownEvent, MouseMoveEvent, MouseUpEvent, PlatformInput};

pub(super) fn measure(
    name: &'static str,
    button: gpui::Stateful<Div>,
    cx: &mut Context<StudioApp>,
) -> gpui::Stateful<Div> {
    let owner = cx.entity().downgrade();
    button.relative().child(
        gpui::canvas(
            |_, _, _| {},
            move |bounds, _, _, cx| {
                if let Some(entity) = owner.upgrade() {
                    let s = entity.read(cx);
                    if s.editor.lab.is_some() && s.backend.studio().is_none() {
                        s.editor.lab_targets.borrow_mut().insert(name, bounds);
                    }
                }
            },
        )
        .absolute()
        .top_0()
        .left_0()
        .size_full(),
    )
}

impl StudioApp {
    pub(in crate::app::editor) fn check_conflict_review(&mut self, cx: &mut Context<Self>) {
        self._tasks.push(cx.spawn(async move |this,cx|{
            let mut handle=None;
            let mode=std::env::var("MAGS_CONFLICT_RESOLVE").ok();
            let resolving=matches!(mode.as_deref(), Some("ours"|"theirs"|"stale"|"reopen"|"merge"));
            let mut activated=false;
            let recover=std::env::var("MAGS_CHECK_INPUT").as_deref()==Ok("conflict-recovery");
            let stale=std::env::var_os("MAGS_CONFLICT_STALE").is_some();
            let history=recover && std::env::var_os("MAGS_CONFLICT_HISTORY").is_some();
            let both=recover && std::env::var("MAGS_CONFLICT_BOTH").as_deref()==Ok("1");
            let paired=!recover && std::env::var("MAGS_CONFLICT_PAIR").as_deref()==Ok("1");
            let reopen=mode.as_deref()==Some("reopen");
            let merged=mode.as_deref()==Some("merge");
            let archived=merged && std::env::var("MAGS_CONFLICT_MERGED_ARCHIVE").as_deref()==Ok("1");
            let steps:&[&str]=if archived {
                &["ctrl-0","right","right","ctrl-alt-i","resolve-review","resolve-merge","resolve-cancel",
                  "resolve-review","resolve-merge","hold-stage","resolve-confirm","recovery-history",
                  "down","down","down","hold-damage","recovery-recheck","up","up","up",
                  "down","down","down","escape","finish"]
            } else if merged {
                &["ctrl-0","right","right","ctrl-alt-i","resolve-review","resolve-merge","resolve-cancel",
                  "resolve-review","resolve-merge","hold-stage","resolve-confirm","finish"]
            } else if reopen {
                &["ctrl-0","right","right","ctrl-alt-i","resolve-review","resolve-cancel",
                  "resolve-review","hold-stage","resolve-confirm","resolve-reopen","resolve-review",
                  "resolve-cancel","finish"]
            } else if resolving {
                &["ctrl-0","right","right","ctrl-alt-i","resolve-review","resolve-cancel",
                  "resolve-review","hold-stage","resolve-confirm","finish"]
            } else if paired {
                &["ctrl-0","right","right","down","ctrl-alt-i","compare-identities","compare-identities",
                "compare-pair","compare-identities","compare-identities","compare-pair","finish"]
            } else if both {
                &["ctrl-0","right","right","down","ctrl-alt-i","recovery-review","recovery-save",
                  "recovery-inspect","down","down","down","down","recovery-back","finish"]
            } else if history {
                &["ctrl-0","right","right","down","ctrl-alt-i","recovery-review","recovery-save",
                    "recovery-history","down","recovery-back","recovery-history","hold-damage",
                    "recovery-recheck","escape","finish"]
            } else if recover && stale {
                &["ctrl-0","right","right","down","ctrl-alt-i","recovery-review","hold-review","recovery-save","finish"]
            } else if recover {
                &["ctrl-0","right","right","down","ctrl-alt-i","recovery-review","recovery-cancel",
                "recovery-review","recovery-save","recovery-verify","down","ctrl-alt-i","finish"]
            } else {&[
                "ctrl-0","right","right","ctrl-alt-i","Next change","Next change",
                "Previous change","Previous lines","Next lines","down","ctrl-alt-i",
                "compare-pair","compare-pair","down","down","ctrl-alt-i",
                "down","ctrl-alt-i","ctrl-1","ctrl-alt-i","finish",
            ]};
            for (i,key) in steps.iter().copied().enumerate() {
                cx.background_executor().timer(Duration::from_millis(if i==0 {960} else {350})).await;
                let mut click=None;
                let mut ready=false;
                for _ in 0..80 {
                    ready=this.update(cx,|app,ctx|{
                        let e=&app.editor;
                        let lab=e.lab.as_ref()?;
                        if app.backend.studio().is_some() || e.connected || !lab.join(".mags-disposable").is_file()
                            || !lab.join(".git/mags-conflict-fixture").is_file() || lab.join("ProjectSettings").exists() {
                            return None;
                        }
                        if resolving && (!super::resolve::fixture(lab) || e.capture || e.drag.is_some()
                            || e.camera_drag.is_some() || !app.editor_unobstructed()) {return None}
                        if archived && !lab.join(".git/mags-archive-fixture").symlink_metadata().is_ok_and(|m|m.is_file()) {
                            return None;
                        }
                        if handle.is_some() && handle!=e.windows.main {return None}
                        handle=Some(e.windows.main?);
                        let b=&e.repo_browser;
                        let c=&b.compare;
                        let entries=e.repo.as_ref().and_then(|r|r.details.as_ref()).and_then(|d|d.conflicts.as_ref());
                        let expected=if reopen && i>=10 {6}
                            else if archived && i>=11 {4}
                            else if matches!(mode.as_deref(),Some("ours"|"theirs"|"merge")) && key=="finish" {4}else{5};
                        if c.loading.is_some() || c.recovery_busy() || b.staging.is_some() || e.repo_pending
                            || (i>0 && (i<19 || archived) && entries.is_none_or(|v|v.len()!=expected)) {
                            return None;
                        }
                        let archive=match &b.archive {
                            Some(h)=>Some(h.sample()?),
                            None=>None,
                        };
                        if (history || archived) && key=="recovery-recheck" && !lab.join(".git/mags-copy-damaged").is_file() {return None;}
                        if stale && key=="recovery-save" && !lab.join(".git/mags-index-shifted").is_file() {return None;}
                        if key=="resolve-confirm" && !lab.join(".git/mags-stage-reviewed").is_file() {return None}
                        if key.starts_with("resolve-") || key.contains(' ') || key=="compare-identities" || key=="compare-pair" || key.starts_with("recovery-") {
                            click=Some(e.lab_targets.borrow().get(key)?.center());
                        }
                        let target=entries.and_then(|entries|entries.get(b.index));
                        let receipt=c.result.as_ref().and_then(|r|r.as_ref().ok());
                        let aligned=receipt.and_then(|cards| cards.aligned.as_ref());
                        let pair=entries.and_then(|v|target?.companion_index(v));
                        let kinds=receipt.map(|cards|cards.data.stages.each_ref().map(|stage|match stage {
                            StagePreview::Absent=>"absent",StagePreview::Binary{..}=>"binary",
                            StagePreview::Image{..}=>"image",StagePreview::Lfs{..}=>"lfs",
                            StagePreview::Text{..}=>"text",StagePreview::Oversize{..}=>"oversize",
                        }));
                        println!("MAGS_CONFLICT {}",json!({
                            "step":key, "tab": format!("{:?}",app.tab),
                            "recovery":c.recovery.sample(), "archive":archive,
                            "preserved":b.archive.as_ref().filter(|_|both).and_then(|history|history.verified_pair()),
                            "savedPreview":b.archive.as_ref().filter(|_|archived).and_then(|history|history.selected_proof()),
                            "resolution":c.resolution.sample(),
                            "versions":receipt.filter(|_|reopen || merged).map(|v|&v.data.blob_sha256),
                            "proposal":match &c.resolution {
                                super::resolve::Resolution::Ready(plan) if merged =>Some([plan.blob(),plan.sha256()]),
                                _=>None,
                            },
                            "staged":b.staged.as_ref().map(|p|[&p.blob,&p.index,&p.receipt]),
                            "conflicts":entries.map(Vec::len),
                            "view":b.view, "index":b.index, "offset":c.offset,
                            "pair":pair, "stages":kinds, "receipt":receipt.is_some(),
                            "expanded":c.expanded,
                            "reviewed":receipt.map(|cards| {
                                let count=|data:&Comparison|data.blob_sha256.iter().flatten().count();
                                [count(&cards.data),cards.companion.as_ref().map_or(0,|(_,other)|count(&other.data))]
                            }),
                            "status":target.map(|t|[relation(t,0),relation(t,1),relation(t,2)]),
                            "counts":aligned.map(|a|a.counts), "groups":aligned.map(|a|&a.blocks),
                        }));
                        e.lab_targets.borrow_mut().clear();
                        if resolving {
                            use std::io::Write;
                            std::io::stdout().flush().ok()?;
                            ctx.notify();
                        }
                        Some(())
                    }).ok().flatten().is_some();
                    if ready {break;}
                    cx.background_executor().timer(Duration::from_millis(55)).await;
                }
                if !ready || key=="finish" {break;}
                if paired && (key=="compare-identities" || key=="compare-pair") {
                    cx.background_executor().timer(Duration::from_millis(450)).await;
                }
                if key=="hold-review" || key=="hold-damage" || key=="hold-stage" {continue;}
                let Some(handle)=handle else {break};
                if resolving || recover {
                    for n in 0..30 {
                        let active=cx.update_window(handle,|_,w,cx|{
                            if !w.is_window_active() && n==3 && !activated {
                                activated=true;
                                cx.activate(true);
                                w.activate_window();
                            }
                            w.is_window_active()
                        }).unwrap_or(false);
                        if active {break}
                        cx.background_executor().timer(Duration::from_millis(75)).await;
                    }
                }
                let sent=cx.update_window(handle,|_,w,cx| {
                    if (resolving || recover) && !w.is_window_active() {return false}
                    if let Some(position)=click {
                        let button=MouseButton::Left;
                        w.dispatch_event(PlatformInput::MouseMove(MouseMoveEvent {
                            position,pressed_button:None,modifiers:Default::default()
                        }),cx);
                        w.dispatch_event(PlatformInput::MouseDown(MouseDownEvent{
                            position,button,click_count:1,first_mouse:false,modifiers:Default::default()
                        }),cx);
                        w.dispatch_event(PlatformInput::MouseUp(MouseUpEvent {
                            position,button,click_count:1,modifiers:Default::default()
                        }),cx);
                    } else {
                        w.dispatch_keystroke(Keystroke::parse(key).unwrap(),cx);
                    }
                    true
                });
                if !matches!(sent,Ok(true)) {break}
            }
            cx.update(|cx|cx.quit());
        }));
    }
}
