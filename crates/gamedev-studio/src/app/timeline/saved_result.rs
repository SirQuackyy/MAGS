//! One selected, saved event per workspace. Never send its arguments to the
//! form, load paths from its transcript or re-run a tool to fill a gap.
use super::*;
use crate::app::{
    editor::{
        result_report::{recorded_result, recorded_tool, soak_run, Document, Request},
        routes,
        shortcuts::Command,
        MotionNotes, OutputScope,
    },
    Tab,
};
use std::{path::PathBuf, sync::Weak};
use studio_core::{
    engine::Studio, review::submission::SubmissionLink, tool_preview::{Kind as PreviewKind, Reference}, Role,
};

pub(super) struct Recorded {
    project: Weak<Studio>,
    controls: Weak<()>,
    thread: String,
    worktree: PathBuf,
    id: i64,
    role: Role,
    report: Result<Document, String>,
    preview: Option<Reference>,
    motion_notes: MotionNotes,
    preview_loading: bool,
    preview_error: bool,
    submission: Option<SubmissionLink>,
    submission_loading: bool,
    submission_error: bool,
    opened_tool: Option<(Tab, &'static str)>,
    soak_run: Option<String>,
}

impl Recorded {
    pub(super) fn retained(&self, before: &[TimelineEvent], after: &[TimelineEvent]) -> bool {
        crate::app::editor::result_report::retained(before, after, self.id, &self.thread)
    }

    fn current(&self, app: &StudioApp) -> bool {
        app.tab == Tab::Blueprint && self.same_recording(app)
    }

    fn same_recording(&self, app: &StudioApp) -> bool {
        let t = &app.timeline_ui;
        t.view.shows(self.id, EventKind::ToolCall)
            && t.thread.as_deref() == Some(self.thread.as_str())
            && t.view.current(&self.controls)
            && app.model.selected_idea.as_deref() == Some(t.idea.as_str())
            && t.threads.iter().any(|th| {
                th.thread_id == self.thread
                    && th.role == self.role
                    && th.cwd == self.worktree
                    && th.idea.as_ref() == Some(&t.idea)
            })
            && app.backend.studio().is_some_and(|s| {
                app.workspace_ui.owns_draft(&s)
                    && self.project.ptr_eq(&Arc::downgrade(&s))
                    && app
                        .backend
                        .engines
                        .active()
                        .is_some_and(|active| Arc::ptr_eq(&s, &active))
            })
    }
}

fn browse(app: &mut StudioApp, request: &Request, cx: &mut Context<StudioApp>) {
    if !app
        .timeline_ui
        .saved_result
        .as_ref()
        .is_some_and(|r| r.current(app))
    {
        return;
    }
    if app
        .timeline_ui
        .saved_result
        .as_mut()
        .and_then(|row| row.report.as_mut().ok())
        .is_some_and(|doc| doc.apply(request))
    {
        cx.notify();
    }
}

fn note(text: impl Into<SharedString>) -> gpui::Div {
    div()
        .p_2()
        .rounded_md()
        .bg(rgb(BG))
        .text_xs()
        .text_color(rgb(MUTED))
        .child(text.into())
}

fn result_button(id: &'static str, label: &'static str, color: u32) -> gpui::Stateful<Div> {
    button(id, label, color)
        .flex_none()
        .tab_index(0)
        .focus(|d| d.border_color(rgb(ACCENT)).bg(rgb(PANEL2)))
}

impl StudioApp {
    pub(in crate::app) fn recorded_motion_event_current(&self, event: &Weak<()>) -> bool {
        self.timeline_ui.saved_result.as_ref().is_some_and(|saved| {
            event.ptr_eq(&saved.controls)
                && saved.same_recording(self)
                && saved.preview.as_ref().is_some_and(|receipt| {
                    receipt.kind() == PreviewKind::MotionContactSheets
                })
        })
    }

    #[cfg(debug_assertions)]
    pub(in crate::app) fn lab_reset_motion_event_notes(&mut self) -> bool {
        let Some(saved) = self.timeline_ui.saved_result.as_mut().filter(|saved| {
            saved.preview.as_ref().is_some_and(|receipt| receipt.kind() == PreviewKind::MotionContactSheets)
        }) else { return false };
        saved.motion_notes = MotionNotes::default();
        true
    }

    #[cfg(debug_assertions)]
    pub(in crate::app) fn lab_shows_saved_shader_check(&self) -> bool {
        self.timeline_ui.saved_result.as_ref().is_some_and(|saved| {
            saved.current(self) && saved.report.as_ref().is_ok_and(Document::lab_shows_shader_check)
        })
    }

    pub(super) fn saved_tool_result(
        &mut self,
        e: &TimelineEvent,
        thread: Option<&ThreadInfo>,
        cx: &mut Context<Self>,
    ) -> gpui::Div {
        let t = &self.timeline_ui;
        let Some(project) = self.backend.studio().filter(|s| {
            self.workspace_ui.owns_draft(s)
                && t.recorded_by.ptr_eq(&Arc::downgrade(s))
                && self
                    .backend
                    .engines
                    .active()
                    .is_some_and(|active| Arc::ptr_eq(s, &active))
        }) else {
            return note("Reopen this project to inspect its recorded result.");
        };
        let Some(thread) = thread.filter(|th| {
            t.view.shows(e.id, EventKind::ToolCall)
                && th.thread_id == e.thread_id
                && t.thread.as_ref() == Some(&e.thread_id)
                && th.idea.as_ref() == Some(&t.idea)
                && self.model.selected_idea.as_ref() == Some(&t.idea)
        }) else {
            return note("Select the original tool event to inspect its recorded result.");
        };
        if !t.saved_result.as_ref().is_some_and(|r| r.current(self)) {
            // Decode once per selection. The stored timeline cap is 12 KiB.
            // Do not infer a successful job from the transport status.
            let tool = recorded_tool(&e.title, thread.role);
            let result = recorded_result(
                &e.title, &e.body, e.truncated, e.status.as_deref() == Some("completed"), thread.role,
            );
            let soak_run = if tool == Some("soak_report") {
                result.ok().and_then(soak_run)
            } else {
                None
            };
            let report = result.map_err(str::to_owned)
                .and_then(|body| Document::history(body, tool).map_err(|why| {
                    format!("Recorded text · {} bytes · {} lines. {why} Inputs and free text are hidden.",
                        body.len(), body.lines().count())
                }));
            self.timeline_ui.saved_result = Some(Recorded {
                project: Arc::downgrade(&project),
                controls: t.view.ticket(),
                thread: e.thread_id.clone(),
                worktree: thread.cwd.clone(),
                id: e.id,
                role: thread.role,
                report,
                preview: (e.status.as_deref() == Some("completed"))
                    .then(|| Reference::in_event(&e.body))
                    .flatten()
                    .filter(|receipt| {
                        recorded_tool(&e.title, thread.role) == Some(receipt.kind().tool())
                    }),
                motion_notes: MotionNotes::default(),
                preview_loading: false,
                preview_error: false,
                submission: (e.status.as_deref() == Some("completed")
                    && matches!(
                        recorded_tool(&e.title, thread.role),
                        Some("submit_for_review" | "model_from_image" | "extmodels_import")
                    ))
                .then(|| SubmissionLink::in_event(&e.body))
                .flatten(),
                submission_loading: false,
                submission_error: false,
                opened_tool: None,
                soak_run,
            });
        }
        match &self.timeline_ui.saved_result.as_ref().unwrap().report {
            Ok(document) => document.view(&self.nav.workflow_controls, browse, cx),
            Err(message) => note(message.clone()),
        }
    }

    pub(in crate::app) fn recorded_result_bar(&self, cx: &mut Context<Self>) -> Option<Div> {
        if !self.editor_visible() || self.tab != Tab::Blueprint {
            return None;
        }
        let timeline = &self.timeline_ui;
        let recorded = timeline.saved_result.as_ref().filter(|r| r.current(self))?;
        let anchor = timeline.result_anchor.clone()?;
        let event = timeline.events.iter().find(|e| e.id == recorded.id)?;
        let title = event.title.clone();
        let project = recorded.project.upgrade()?;
        let route = recorded_tool(&title, recorded.role).and_then(routes::lookup);
        let id = recorded.id;
        let ticket = recorded.controls.clone();
        let capture = recorded.preview.clone().map(|receipt| {
            let id = recorded.id;
            let ticket = recorded.controls.clone();
            let idea = timeline.idea.clone();
            let worktree = recorded.worktree.clone();
            let role = recorded.role;
            let root = project.paths.root.clone();
            let title = match (recorded.preview_loading, receipt.kind()) {
                (true, PreviewKind::Sprite) => "Opening sprite preview…",
                (false, PreviewKind::Sprite) => "Inspect sprite output",
                (true, PreviewKind::AnimationSheet) => "Opening animation sheet…",
                (false, PreviewKind::AnimationSheet) => "Inspect animation sheet",
                (true, PreviewKind::AnimationFrames) => "Opening animation frames…",
                (false, PreviewKind::AnimationFrames) => "Inspect animation frames",
                (true, PreviewKind::TextureUpscale) => "Opening texture comparisons…",
                (false, PreviewKind::TextureUpscale) => "Inspect texture comparisons",
                (true, PreviewKind::TextureTileable) => "Verifying texture comparison…",
                (false, PreviewKind::TextureTileable) => "Compare texture repeats",
                (true, PreviewKind::MotionContactSheets) => "Verifying motion contact sheets…",
                (false, PreviewKind::MotionContactSheets) => "Inspect motion contact sheets",
                (true, PreviewKind::TerrainGenerate) => "Verifying terrain map…",
                (false, PreviewKind::TerrainGenerate) => "Inspect terrain map",
                (true, PreviewKind::AccessibilityAudit) => "Verifying color vision comparison…",
                (false, PreviewKind::AccessibilityAudit) => "Inspect color vision comparison",
                (true, PreviewKind::LevelGenerate) => "Verifying generated level…",
                (false, PreviewKind::LevelGenerate) => "Inspect generated level",
                (true, PreviewKind::ImageGenerate) => "Verifying generated variants…",
                (false, PreviewKind::ImageGenerate) => "Inspect generated variants",
                (true, PreviewKind::SfxGenerate) => "Verifying sound takes…",
                (false, PreviewKind::SfxGenerate) => "Audition sound takes",
                (true, PreviewKind::LevelSketch) => "Verifying level sketch comparison…",
                (false, PreviewKind::LevelSketch) => "Inspect source and mapped tiles",
                (true, PreviewKind::UiResolutionMatrix | PreviewKind::UiScreenPreview) => "Verifying UI wireframes…",
                (false, PreviewKind::UiResolutionMatrix) => "Inspect UI resolution wireframes",
                (true, PreviewKind::GoldenCompare) => "Opening Golden comparison…",
                (false, PreviewKind::UiScreenPreview) => "Inspect proposed UI screen",
                (false, PreviewKind::GoldenCompare) => "Inspect Golden comparison",
                (true, _) => "Opening capture…",
                (false, _) => "Inspect saved capture",
            };
            let button = result_button("recorded-open-capture", title, ACCENT);
            #[cfg(debug_assertions)]
            let button =
                crate::app::studio::tasks::mark_replay_target("recorded-open-capture", button, cx);
            button.on_click(cx.listener(move |app, _, w, cx| {
                if w.pending_input().is_some()
                    || !w.is_window_active()
                    || cx.active_window() != Some(w.window_handle())
                    || !app.editor_unobstructed()
                    || app.output_root().as_ref() != Some(&root)
                {
                    return;
                }
                let Some(scope) = OutputScope::capture(app) else {
                    return;
                };
                let Some(recorded) = app.timeline_ui.saved_result.as_ref().filter(|r| {
                    r.id == id && ticket.ptr_eq(&r.controls) && r.current(app) && !r.preview_loading
                }) else {
                    return;
                };
                let ticket = recorded.controls.clone();
                let receipt = receipt.clone();
                let source = receipt.kind().source();
                let notes = recorded.motion_notes.clone();
                let thread = recorded.thread.clone();
                let sprite_owner = receipt.kind().submission_kind(role).is_some()
                    .then(|| (recorded.project.clone(), recorded.thread.clone()));
                let (root, worktree, idea) = (root.clone(), worktree.clone(), idea.clone());
                if let Some(recorded) = app.timeline_ui.saved_result.as_mut() {
                    recorded.preview_loading = true;
                    recorded.preview_error = false;
                }
                cx.spawn_in(w, async move |app, cx| {
                    let result = cx
                        .background_executor()
                        .spawn(async move {
                            let assets = receipt.resolve(&root, &worktree, &idea, role)?;
                            let is_atlas = receipt.is_atlas();
                            let layout = receipt.atlas_layout(&root, &worktree, &idea, role);
                            let atlas = if receipt.kind() == PreviewKind::AnimationSheet {
                                Some(layout?.ok_or_else(|| anyhow::anyhow!("Missing animation sheet layout"))?)
                            } else {
                                layout.ok().flatten()
                            };
                            let sprite = sprite_owner.filter(|_| !is_atlas || atlas.is_some()).and_then(|(project, thread)| {
                                project.upgrade()?.recorded_sprite_task(&idea, &thread, id).ok()
                            });
                            let vfx_times = receipt.vfx_frame_times(&assets);
                            let motion = receipt.recorded_motion(&root, &worktree, &idea, role)?;
                            let saved = (!motion.layouts.is_empty()).then(|| {
                                MotionNotes::load_saved(&root, ("workflow", &idea, &thread, id, role))
                            }).flatten();
                            Ok::<_, anyhow::Error>((assets, sprite, is_atlas, atlas, vfx_times, motion, saved))
                        })
                        .await;
                    let _ = cx.update(|window, cx| app.update(cx, |app, cx| {
                        if !app.timeline_ui.saved_result.as_ref().is_some_and(|r| {
                            r.id == id && ticket.ptr_eq(&r.controls) && r.current(app)
                        }) {
                            return;
                        }
                        if let Some(recorded) = app.timeline_ui.saved_result.as_mut() {
                            recorded.preview_loading = false;
                            recorded.preview_error = result.is_err();
                        }
                        if scope.current(app)
                            && app.editor_unobstructed()
                            && window.is_window_active()
                            && cx.active_window() == Some(window.window_handle())
                        {
                            if let Ok((assets, sprite, is_atlas, atlas, vfx_times, motion, saved)) = result {
                                window.focus(&app.focus, cx);
                                app.inspect_saved_capture(assets, source, cx);
                                app.set_saved_vfx_times(vfx_times, cx);
                                let notes = match motion.glb_sha256 {
                                    Some(sha) => notes.for_model(sha),
                                    None => notes,
                                };
                                app.set_saved_motion_layouts(motion.layouts, notes.with_saved(saved), cx);
                                if app.recorded_motion_event_current(&ticket) {
                                    app.set_recorded_motion_event(ticket);
                                }
                                if is_atlas {
                                    app.set_output_atlas(atlas, cx);
                                }
                                app.set_recorded_sprite_task(sprite, cx);
                            }
                        }
                        cx.notify();
                    }));
                })
                .detach();
                cx.notify();
            }))
        });
        let preview_error = recorded.preview_error;
        let submission = recorded.submission.clone().map(|link| {
            let ticket = recorded.controls.clone();
            let idea = timeline.idea.clone();
            let worktree = recorded.worktree.clone();
            let role = recorded.role;
            let db = project.db.clone();
            let title = if recorded.submission_loading {
                "Verifying submission…"
            } else {
                "Open submitted asset"
            };
            let button = result_button("recorded-open-submission", title, ACCENT);
            #[cfg(debug_assertions)]
            let button = crate::app::studio::tasks::mark_replay_target(
                "recorded-open-submission",
                button,
                cx,
            );
            button.on_click(cx.listener(move |app, _, w, cx| {
                if w.pending_input().is_some()
                    || !w.is_window_active()
                    || cx.active_window() != Some(w.window_handle())
                    || !app.editor_unobstructed()
                {
                    return;
                }
                let Some(scope) = OutputScope::capture(app) else {
                    return;
                };
                if !app.timeline_ui.saved_result.as_ref().is_some_and(|r| {
                    r.id == id
                        && ticket.ptr_eq(&r.controls)
                        && r.current(app)
                        && !r.submission_loading
                }) {
                    return;
                }
                if let Some(recorded) = app.timeline_ui.saved_result.as_mut() {
                    recorded.submission_loading = true;
                    recorded.submission_error = false;
                }
                let (link, idea, worktree, db, ticket) = (
                    link.clone(),
                    idea.clone(),
                    worktree.clone(),
                    db.clone(),
                    ticket.clone(),
                );
                cx.spawn_in(w, async move |app, cx| {
                    let result = cx
                        .background_executor()
                        .spawn(async move { link.resolve(&db, &idea, role, &worktree) })
                        .await;
                    let _ = cx.update(|window, cx| app.update(cx, |app, cx| {
                        if !app.timeline_ui.saved_result.as_ref().is_some_and(|r| {
                            r.id == id && ticket.ptr_eq(&r.controls) && r.current(app)
                        }) {
                            return;
                        }
                        if let Some(recorded) = app.timeline_ui.saved_result.as_mut() {
                            recorded.submission_loading = false;
                            recorded.submission_error = result.is_err();
                        }
                        if scope.current(app)
                            && app.editor_unobstructed()
                            && window.is_window_active()
                            && cx.active_window() == Some(window.window_handle())
                        {
                            if let Ok(item) = result {
                                window.focus(&app.focus, cx);
                                app.inspect_submission(item, cx);
                            }
                        }
                        cx.notify();
                    }));
                })
                .detach();
                cx.notify();
            }))
        });
        let open_tool =
            route.map(|(tab, tool)| {
                let ticket = ticket.clone();
                let exact_soak = recorded.soak_run.clone();
                let label = if exact_soak.is_some() { "Open recorded Soak run" } else { "Open tool" };
                let button = result_button("recorded-open-tool", label, MUTED);
                #[cfg(debug_assertions)]
                let button =
                    crate::app::studio::tasks::mark_replay_target("recorded-open-tool", button, cx);
                button.on_click(cx.listener(move |app, _, w, cx| {
                    if w.pending_input().is_some()
                        || !app.editor_unobstructed()
                        || exact_soak.is_some() && (!w.is_window_active() || cx.active_window() != Some(w.window_handle()))
                        || !app.timeline_ui.saved_result.as_ref().is_some_and(|r| {
                            r.id == id && ticket.ptr_eq(&r.controls) && r.current(app)
                        })
                    {
                        return;
                    }
                    w.focus(&app.focus, cx);
                    app.editor_command(Command::Locate(tab, tool), cx);
                    if app.tool_is_open(tab, tool) {
                        if let Some(run) = exact_soak.as_deref() {
                            app.select_recorded_soak(run, cx);
                        }
                        if let Some(recorded) = &mut app.timeline_ui.saved_result {
                            recorded.opened_tool = Some((tab, tool));
                        }
                    }
                    cx.notify();
                }))
            });
        let details = result_button("recorded-details", "Result details", MUTED);
        #[cfg(debug_assertions)]
        let details = crate::app::studio::tasks::mark_replay_target("recorded-details", details, cx);
        let details = details.on_click(cx.listener(move |app, _, w, cx| {
                if !w.is_window_active()
                    || cx.active_window() != Some(w.window_handle())
                    || w.pending_input().is_some()
                    || !app.editor_unobstructed()
                    || !app.timeline_ui.saved_result.as_ref().is_some_and(|r| {
                        r.id == id && ticket.ptr_eq(&r.controls) && r.current(app)
                    })
                {
                    return;
                }
                anchor.scroll_to(w, cx);
                cx.notify();
            }));
        Some(div()
            .flex_none()
            .flex()
            .flex_col()
            .gap_1()
            .px_3()
            .py_1()
            .border_b_1()
            .border_color(rgb(BORDER))
            .bg(rgb(PANEL))
            .child(div().text_xs().text_color(rgb(MUTED)).truncate().child(title))
            .child(div()
                .flex()
                .flex_wrap()
                .gap_1()
                .children(submission)
                .children(capture)
                .children(open_tool)
                .child(details))
            .when(recorded.submission_error, |row| {
                row.child(note("This revision is unavailable or superseded. Open the current submission from its task."))
            })
            .when(preview_error, |row| {
                let message = if recorded.preview.as_ref().is_some_and(|r| r.kind() == PreviewKind::Sprite) {
                    "This saved sprite preview is unavailable or belongs to a different workspace."
                } else {
                    "This capture is unavailable or belongs to a different workspace."
                };
                row.child(note(message))
            }))
    }

    pub(in crate::app) fn back_to_recorded_tool_result(
        &self,
        cx: &mut Context<Self>,
    ) -> Option<gpui::Stateful<gpui::Div>> {
        let recorded = self.timeline_ui.saved_result.as_ref()?;
        let (tab, tool) = recorded.opened_tool?;
        if !self.tool_is_open(tab, tool) || !recorded.same_recording(self) {
            return None;
        }
        let id = recorded.id;
        let ticket = recorded.controls.clone();
        let back = crate::widgets::button("tool-back-to-history", "Back to recorded result", MUTED);
        #[cfg(debug_assertions)]
        let back = crate::app::studio::tasks::mark_replay_target("tool-back-to-history", back, cx);
        Some(back.on_click(cx.listener(move |app, _, w, cx| {
            if w.pending_input().is_some()
                || !app.editor_unobstructed()
                || !app.tool_is_open(tab, tool)
                || !app.timeline_ui.saved_result.as_ref().is_some_and(|r| {
                    r.id == id
                        && ticket.ptr_eq(&r.controls)
                        && r.opened_tool == Some((tab, tool))
                        && r.same_recording(app)
                })
            {
                return;
            }
            if let Some(recorded) = &mut app.timeline_ui.saved_result {
                recorded.opened_tool = None;
            }
            app.editor_command(Command::Page(Tab::Blueprint), cx);
            cx.notify();
        })))
    }
}
