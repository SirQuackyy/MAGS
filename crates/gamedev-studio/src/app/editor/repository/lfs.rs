//! A local check and an explicit transfer have independent receipts.
use super::*;
mod outcomes;
use crate::widgets::{
    button,
    theme::{ACCENT, MUTED, WARN},
};
pub(super) use outcomes::Transfers;
use studio_core::gitops::lfs_fetch::{self, Failure, Plan};

#[derive(Default)]
pub(super) enum Download {
    #[default]
    Idle,
    Working(Arc<()>, bool),
    Review(
        Arc<Plan>,
        Option<std::sync::Weak<studio_core::engine::Studio>>,
    ),
    Failed(Failure),
    Saved,
}
impl Download {
    pub(super) fn busy(&self) -> bool {
        matches!(self, Self::Working(..))
    }
}

impl Browser {
    fn missing(&self, pointer: &Pointer) -> bool {
        self.view == 3
            && !self.lost_pointer
            && self.checking.is_none()
            && !self.transfers.pending()
            && self
                .checked
                .as_ref()
                .is_some_and(|(p, r, _)| p == pointer && *r == CacheCheck::Missing)
    }
}

impl StudioApp {
    pub(in crate::app::editor) fn lfs_transfer(
        &mut self,
        command: Command,
        cx: &mut Context<Self>,
    ) {
        let Some(root) = self.output_root() else {
            return;
        };
        let current = self.backend.studio();
        let owner = current.as_ref().map(Arc::downgrade);
        let backend = Arc::downgrade(&self.backend);
        let e = &mut self.editor;
        let b = &mut e.repo_browser;
        if self.tab != Tab::Workspace
            || b.archive.is_some()
            || e.repo_pending
            || e.repo_checked.is_none()
            || e.link.as_ref().is_none_or(|link| link.root != root)
            || b.transfer_busy()
        {
            return;
        }
        let Some(pointer) = e
            .repo
            .as_ref()
            .and_then(|repo| repo.details.as_ref())
            .and_then(|d| d.pointers.get(b.index))
            .cloned()
        else {
            return;
        };
        if !b.missing(&pointer) {
            return;
        }
        let plan = match (&b.download, command) {
            (Download::Idle, Command::ReviewLfs) => None,
            (Download::Review(plan, reviewed_owner), Command::FetchLfs)
                if plan.target() == &pointer =>
            {
                if !scene_dispatch::same_project(
                    &root,
                    e.lab.as_deref(),
                    reviewed_owner.as_ref(),
                    current.as_ref().map(|s| (s.paths.root.as_path(), s)),
                ) || !e.repo.as_ref().is_some_and(|repo| {
                    !repo.detached
                        && repo.branch.as_deref() == Some(plan.branch())
                        && repo.head.as_ref() == Some(&plan.head().to_string())
                        && pointer_index(repo, &pointer) == Some(b.index)
                }) {
                    b.checked = None;
                    b.download = Download::Failed(Failure::Changed);
                    cx.notify();
                    return;
                }
                Some(plan.clone())
            }
            _ => return,
        };
        let lab = e.lab.clone();
        let ticket = Arc::new(());
        let session = e.keys.clone();
        let fetch = plan.is_some();
        if let Some(plan) = &plan {
            if !b.transfers.begin(ticket.clone(), plan) {
                return;
            }
            // Consume the missing-cache evidence and consent together. A lost
            // receipt can never arm the previous button on return to this row.
            b.checked = None;
        }
        b.download = Download::Working(ticket.clone(), fetch);
        cx.notify();
        cx.spawn(async move |this, cx| {
            let reviewed = pointer.clone();
            let start = root.clone();
            let owner_at_dispatch = owner.clone();
            let (result, cache) = cx.background_executor().spawn(async move {
                let active = backend.upgrade().and_then(|b| b.studio());
                if !scene_dispatch::same_project(&start,lab.as_deref(),owner_at_dispatch.as_ref(),
                    active.as_ref().map(|s| (s.paths.root.as_path(),s))) {
                    return (Err(Failure::Changed), CacheCheck::Stale);
                }
                if lab.is_some() && (!start.join(".mags-disposable").is_file()
                    || !start.join(".git/mags-lfs-fixture").is_file()
                    || start.join("ProjectSettings").exists()) {
                    return (Err(Failure::Unsupported), CacheCheck::Unsupported);
                }
                if let Some(plan) = plan {
                    if lab.is_some() && !plan.is_local_fixture(&start) {
                        return (Err(Failure::Unsupported), CacheCheck::Unsupported);
                    }
                    let result = plan.fetch();
                    // A concurrent or interrupted install may have already
                    // populated the cache. Inspect it without repeating delivery.
                    let cache = if result.is_ok() {
                        CacheCheck::Matched // fetch() requires exact readback
                    } else {
                        studio_core::gitops::inspection::check_cached_pointer(&start, &reviewed)
                    };
                    (result.map(|_| None), cache)
                } else {
                    let plan = lfs_fetch::prepare(&start,&reviewed).and_then(|next| {
                        if lab.is_some() && !next.is_local_fixture(&start) {
                            return Err(Failure::Unsupported);
                        }
                        Ok(Some(Arc::new(next)))
                    });
                    (plan, CacheCheck::Missing)
                }
            }).await;
            let _ = this.update(cx, |app, cx| {
                if !Arc::ptr_eq(&session,&app.editor.keys) {
                    return;
                }
                let current=app.backend.studio();
                let same=app.output_root().as_ref()==Some(&root) &&
                    scene_dispatch::same_project(&root,app.editor.lab.as_deref(),owner.as_ref(),
                        current.as_ref().map(|s| (s.paths.root.as_path(),s)));
                let b = &mut app.editor.repo_browser;
                if !same {
                    if fetch { b.transfers = Default::default(); }
                    if matches!(&b.download, Download::Working(active,_) if Arc::ptr_eq(active,&ticket)) {
                        b.checked=None;
                        b.download=Download::Failed(Failure::Changed);
                    }
                    cx.notify();
                    return;
                }
                if fetch && !b.transfers.finish(&ticket, result.as_ref().err().copied(), cache) {
                    return;
                }
                if !matches!(&b.download,Download::Working(active,_) if Arc::ptr_eq(active,&ticket)) {
                    cx.notify();
                    return;
                }
                b.download = match result {
                    Ok(Some(plan)) => Download::Review(plan,owner),
                    Ok(None) => {
                        b.checked = Some((pointer, CacheCheck::Matched, Instant::now()));
                        Download::Saved
                    }
                    Err(err) => {
                        b.checked = None;
                        Download::Failed(err)
                    }
                };
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn lfs_panel(&self, panel: Div, pointer: &Pointer, cx: &mut Context<Self>) -> Div {
        // The confirmation must stay aligned with this exact pointer and
        // origin. Older per-object receipts must never push it off screen.
        let panel = self.lfs_controls(panel, pointer, cx);
        match &self.editor.repo {
            Some(repo) => self
                .editor
                .repo_browser
                .transfers
                .panel(panel, repo, pointer),
            None => panel,
        }
    }

    fn lfs_controls(&self, mut panel: Div, pointer: &Pointer, cx: &mut Context<Self>) -> Div {
        let b = &self.editor.repo_browser;
        if b.transfers.pending() && !b.download.busy() {
            return panel.child(label(
                "One cache transfer in progress · other downloads paused",
            ));
        }
        let (command, expected) = match &b.download {
            Download::Idle if b.missing(pointer) => (Command::ReviewLfs, None),
            Download::Idle => return panel,
            Download::Working(_, fetch) => {
                return panel.child(label(if *fetch {
                    "Downloading and verifying one object…"
                } else {
                    "Preparing an object preview…"
                }))
            }
            Download::Saved => {
                return panel.child(label(
                    "Verified in the Git LFS cache · Working files unchanged",
                ))
            }
            Download::Failed(err) => {
                return panel.child(label(err.to_string()).text_color(rgb(WARN)))
            }
            Download::Review(plan, _) if plan.target() == pointer => {
                let origin = plan.origin_id();
                let proof = format!("Origin URL SHA-256   {origin}\nReviewed commit   {}", plan.head());
                panel = panel.child(
                    col()
                        .gap_1()
                        .bg(rgb(0x182435))
                        .p_2()
                        .rounded_md()
                        .child(
                            div()
                                .id("lfs-reviewed-origin")
                                .tooltip(crate::app::perf::tip(proof))
                                .child(format!("origin · {} · {}", plan.label, short(&origin))),
                        )
                        .child(label(format!(
                            "{} · {} · {} bytes",
                            plan.branch(),
                            short(&plan.head().to_string()),
                            pointer.bytes
                        )))
                        .child(label(
                            "One object to cache only · No checkout or project edits",
                        )),
                );
                (Command::FetchLfs, Some(plan.clone()))
            }
            _ => return panel,
        };
        let p = pointer.clone();
        let mut actions = row().flex_wrap();
        if !self.editor.repo_pending {
            let action = button("lfs-action", shortcuts::label(command), ACCENT).on_click(
                cx.listener(move |app, _, w, cx| {
                    let b = &app.editor.repo_browser;
                    if !b.missing(&p)
                        || !match (&expected, &b.download) {
                            (None, Download::Idle) => true,
                            (Some(old), Download::Review(now, _)) => Arc::ptr_eq(old, now),
                            _ => false,
                        }
                    {
                        return;
                    }
                    #[cfg(debug_assertions)]
                    if command == Command::FetchLfs
                        && app.editor.lab.is_some()
                        && std::env::var_os("MAGS_LFS_PARTIAL").is_some()
                    {
                        println!("MAGS_LFS_CONFIRM index={}", b.index);
                    }
                    w.focus(&app.pane_focus(w), cx);
                    app.editor.dock.scene_focus = false;
                    app.editor_command(command, cx);
                }),
            );
            #[cfg(debug_assertions)]
            let action = if self.editor.lab.is_some()
                && matches!(
                    std::env::var("MAGS_CHECK_INPUT").as_deref(),
                    Ok("lfs-fetch" | "project-lfs")
                ) {
                let targets = self.editor.lab_targets.clone();
                action.relative().child(
                    gpui::canvas(
                        |_, _, _| {},
                        move |bounds, _, _, _| {
                            targets.borrow_mut().insert(
                                if command == Command::FetchLfs {
                                    "fetch-object"
                                } else {
                                    "review-object"
                                },
                                bounds,
                            );
                        },
                    )
                    .absolute()
                    .top_0()
                    .left_0()
                    .size_full(),
                )
            } else {
                action
            };
            actions = actions.child(action);
        }
        if let Download::Review(plan, _) = &b.download {
            let shown = plan.clone();
            actions = actions.child(button("lfs-cancel", "Cancel", MUTED).on_click(cx.listener(
                move |app, _, _, cx| {
                    let b = &mut app.editor.repo_browser;
                    if matches!(&b.download,Download::Review(plan,_) if Arc::ptr_eq(&shown,plan)) {
                        b.download = Download::Idle;
                        cx.notify();
                    }
                },
            )));
        }
        panel.child(actions)
    }
}

#[cfg(debug_assertions)]
impl StudioApp {
    pub(in crate::app::editor) fn check_lfs_transfer(&mut self, cx: &mut Context<Self>) {
        use gpui::{
            AppContext, Keystroke, MouseDownEvent, MouseMoveEvent, MouseUpEvent, PlatformInput,
        };
        self._tasks.push(cx.spawn(async move |this, cx| {
            let handle = cx.update(|cx| cx.windows()[0]);
            let project = std::env::var("MAGS_CHECK_INPUT").as_deref() == Ok("project-lfs");
            let partial = std::env::var("MAGS_LFS_PARTIAL").ok();
            let mut activations=0;
            let mut session=None;
            let steps: &[&str] = if partial.is_some() {
                &[
                    "ctrl-0", "right", "right", "right", "ctrl-alt-l",
                    "ctrl-shift-alt-l", "fetch-object", "down", "ctrl-alt-l",
                    "ctrl-shift-alt-l", "fetch-object", "hold-repair",
                    // Neither a failed nor a matched object can be fetched
                    // again from a prior check. Only review missing object 2.
                    "ctrl-shift-alt-l", "up", "ctrl-alt-l", "ctrl-shift-alt-l",
                    "down", "ctrl-alt-l", "ctrl-shift-alt-l", "fetch-object",
                    "ctrl-alt-l", "up", "ctrl-alt-l", "finish",
                ]
            } else if !project {
                &[
                    "ctrl-0",
                    "right",
                    "right",
                    "right",
                    "ctrl-shift-alt-l",
                    "ctrl-alt-l",
                    "ctrl-shift-alt-l",
                    "down",
                    "up",
                    "ctrl-shift-alt-l",
                    "fetch-object",
                    "ctrl-alt-l",
                    "finish",
                ]
            } else if std::env::var_os("MAGS_POINTER_REJECT").is_some() {
                &[
                    "ctrl-5",
                    "right",
                    "right",
                    "project-open-pointer",
                    "enter",
                    "finish",
                ]
            } else {
                &[
                    "ctrl-5",
                    "right",
                    "right",
                    "project-open-pointer",
                    "ctrl-shift-alt-l",
                    "ctrl-alt-l",
                    "ctrl-shift-alt-l",
                    "ctrl-1",
                    "ctrl-5",
                    "enter",
                    "ctrl-alt-l",
                    "ctrl-shift-alt-l",
                    "fetch-object",
                    "ctrl-alt-l",
                    "finish",
                ]
            };
            for (i, key) in steps.iter().copied().enumerate() {
                cx.background_executor()
                    .timer(Duration::from_millis(if i == 0 { 1200 } else { 420 }))
                    .await;
                let mut click = None;
                let mut observed = false;
                let mut requested=false;
                for attempt in 0..160 {
                    if partial.is_some() {
                        let focused = cx.update_window(handle, |_, w, cx| {
                            let eligible=this.update(cx,|app,_|{
                                let e=&app.editor;
                                let lab=e.lab.as_ref()?;
                                let marker=lab.join(".git/mags-lfs-partial");
                                let token=partial.as_ref()?;
                                if project || e.connected || app.backend.studio().is_some()
                                    || e.windows.main!=Some(handle) || w.window_handle()!=handle
                                    || token.len()!=32 || !token.bytes().all(|v|v.is_ascii_hexdigit())
                                    || !lab.join(".mags-disposable").is_file()
                                    || !lab.join(".git/mags-lfs-fixture").is_file()
                                    || lab.join("ProjectSettings").exists()
                                    || !marker.symlink_metadata().is_ok_and(|m|m.is_file()&&m.len()==32)
                                    || !std::fs::read(marker).is_ok_and(|s|s==token.as_bytes())
                                    || !Arc::ptr_eq(session.get_or_insert_with(||e.keys.clone()),&e.keys)
                                    || e.capture || e.drag.is_some() || !app.editor_unobstructed()
                                    || std::env::var("MAGS_DISABLE_STREAM").as_deref()!=Ok("1") {
                                    return None;
                                }
                                Some(app.focus.is_focused(w))
                            }).ok().flatten();
                            if !w.is_window_active() && eligible.is_some() && attempt>=4
                                && !requested && activations<4 {
                                activations+=1;
                                requested=true;
                                cx.activate(true);
                                w.activate_window();
                            }
                            w.is_window_active() && eligible==Some(true)
                        }).unwrap_or(false);
                        if !focused {
                            cx.background_executor().timer(Duration::from_millis(50)).await;
                            continue;
                        }
                    }
                    let ready = this
                        .update(cx, |app, _| {
                            let e = &app.editor;
                            let lab = e.lab.as_ref()?;
                            if e.connected
                                || app.backend.studio().is_some()
                                || !lab.join(".mags-disposable").is_file()
                                || !lab.join(".git/mags-lfs-fixture").is_file()
                                || lab.join("ProjectSettings").exists()
                            {
                                return None;
                            }
                            let b = &e.repo_browser;
                            if project
                                && (e.repo_pending
                                    || !b.ready_for_pointer()
                                    || e.files.len() != 2
                                    || key == "project-open-pointer" && !e.project.has_pointer())
                            {
                                return None;
                            }
                            if !project
                                && i > 0
                                && (app.tab != Tab::Workspace
                                    || e.repo_pending
                                    || b.checking.is_some()
                                    || b.transfer_busy()
                                    || e.repo.as_ref().is_none_or(|r| r.details.is_none()))
                            {
                                return None;
                            }
                            if matches!(key, "fetch-object" | "project-open-pointer") {
                                click = Some(e.lab_targets.borrow().get(key)?.center());
                            }
                            let status = match &b.download {
                                Download::Idle => "idle",
                                Download::Review(..) => "review",
                                Download::Failed(_) => "failed",
                                Download::Saved => "saved",
                                Download::Working(..) => "busy",
                            };
                            if partial.is_some() {
                                let target=e.repo.as_ref().and_then(|r|r.details.as_ref())
                                    .filter(|_|b.view==3).and_then(|d|d.pointers.get(b.index));
                                let receipts=e.repo.as_ref().map(|r|b.transfers.evidence(r)).unwrap_or_default();
                                let checked=b.checked.as_ref().filter(|v|Some(&v.0)==target).map(|v| format!("{:?}",v.1));
                                println!("MAGS_LFS_PARTIAL {}",json!({
                                    "i":i,"key":key,"view":b.view,"index":b.index,"status":status,
                                    "target":target.map(|p|&p.sha256),"check":checked,"receipts":receipts
                                }));
                                let _=std::io::Write::flush(&mut std::io::stdout());
                            }
                            if project {
                                let linked = b.from_project.as_ref();
                                let shown = e
                                    .repo
                                    .as_ref()
                                    .and_then(|r| r.details.as_ref())
                                    .and_then(|d| d.pointers.get(b.index));
                                println!(
                                    "MAGS_POINTER {}",
                                    json!({
                                        "step": key, "tab": format!("{:?}", app.tab),
                                        "selected": e.project.selected(),
                                        "linked": linked.map(|p| &p.path),
                                        "exact": linked.is_some() && shown == linked,
                                        "view": b.view, "index": b.index, "status": status,
                                        "check": b.checked.as_ref().map(|v| format!("{:?}", v.1)),
                                        "state": e.project.pointer_state()
                                    })
                                );
                            }
                            println!(
                                "MAGS_LFS_STEP {i} {key} {} {} {status} {:?}",
                                b.view,
                                b.index,
                                b.checked.as_ref().map(|v| v.1)
                            );
                            e.lab_targets.borrow_mut().clear();
                            Some(())
                        })
                        .ok()
                        .flatten()
                        .is_some();
                    if ready {
                        observed = true;
                        break;
                    }
                    cx.background_executor()
                        .timer(Duration::from_millis(50))
                        .await;
                }
                if !observed {
                    eprintln!("MAGS_LFS_GUARD step={i} key={key}");
                    break;
                }
                if key=="finish" {break;}
                if key=="hold-repair" {
                    let mut repaired=false;
                    for _ in 0..100 {
                        repaired=this.update(cx,|app,_| {
                            let Some(lab)=&app.editor.lab else {return false};
                            let marker=lab.join(".git/mags-lfs-repaired");
                            marker.symlink_metadata().is_ok_and(|m|m.is_file() && m.len()==32)
                                && partial.as_ref().is_some_and(|s|std::fs::read(marker).is_ok_and(|v|v==s.as_bytes()))
                        }).unwrap_or(false);
                        if repaired {break}
                        cx.background_executor().timer(Duration::from_millis(75)).await;
                    }
                    if !repaired {
                        eprintln!("MAGS_LFS_GUARD repair timeout");
                        break;
                    }
                    continue;
                }
                let _ = cx.update_window(handle, |_, w, cx| {
                    if partial.is_some() && !w.is_window_active() {
                        eprintln!("MAGS_LFS_GUARD inactive at step {i}");
                        return;
                    }
                    if let Some(position) = click {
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
                    } else {
                        w.dispatch_keystroke(Keystroke::parse(key).unwrap(), cx);
                    }
                });
            }
            cx.update(|cx| cx.quit());
        }));
    }
}
