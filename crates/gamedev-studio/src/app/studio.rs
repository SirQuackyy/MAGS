//! Project controls, request composer and workflow views.
mod confirmation;
pub(super) mod request_preview;
pub(in crate::app) use confirmation::Confirmation;
pub(super) mod patch;
pub(super) mod tasks;
pub(super) use patch::PatchPages;
use super::*;
use crate::icons::Icon;
use workflow::Filter as RunFilter;

fn card() -> gpui::Div {
    div().flex().flex_col().gap_3().p_4().rounded_lg().bg(rgb(PANEL)).border_1().border_color(rgb(BORDER))
}

fn title(text: impl Into<SharedString>) -> gpui::Div {
    div().text_base().font_weight(gpui::FontWeight::SEMIBOLD).child(text.into())
}

fn hint(text: impl Into<SharedString>) -> gpui::Div {
    div().text_xs().text_color(rgb(MUTED)).child(text.into())
}

fn command(id: &'static str, label: impl Into<SharedString>, cmd: palette::Cmd, cx: &mut Context<StudioApp>) -> gpui::Stateful<gpui::Div> {
    button(id, label, MUTED).on_click(cx.listener(move |this, _, _, cx| this.run_cmd(cmd.clone(), cx)))
}

pub(super) fn request_image_path(path: &std::path::Path) -> bool {
    let ext = path
        .extension()
        .and_then(|value| value.to_str())
        .unwrap_or_default();
    matches!(
        ext.to_ascii_lowercase().as_str(),
        "png" | "jpg" | "jpeg" | "webp" | "tga" | "psd" | "gif" | "bmp"
    )
}

#[derive(Clone, Copy)]
pub(super) enum ReferenceUse {
    Request,
    Forge,
}

impl StudioApp {
    pub(super) fn request_image_button(
        &self,
        reference_use: ReferenceUse,
        cx: &mut Context<Self>,
    ) -> Option<gpui::Stateful<gpui::Div>> {
        let owner = self
            .backend
            .studio()
            .filter(|owner| self.workspace_ui.owns_draft(owner))?;
        let owner = Arc::downgrade(&owner);
        let keyboard_owner = owner.clone();
        let picking = self.workspace_ui.request_image_picker.is_some();
        let label = if picking { "Choosing images…" } else { "Add images" };
        let (id, tooltip) = match reference_use {
            ReferenceUse::Request => ("pick-request-images", "Choose reference images to include with this request"),
            ReferenceUse::Forge => ("pick-forge-images", "Choose reference images to guide asset generation"),
        };
        Some(
            button(id, label, MUTED)
                .tab_index(0)
                .focus(|style| style.border_color(rgb(TEXT)))
                .tooltip(super::perf::tip(tooltip))
                .on_click(cx.listener(move |app, _, window, cx| {
                    app.pick_request_images(&owner, window, cx);
                }))
                .on_key_down(cx.listener(move |app, event: &gpui::KeyDownEvent, window, cx| {
                    if event.keystroke.key == "enter"
                        && event.keystroke.modifiers == Default::default()
                        && !event.prefer_character_input
                        && window.pending_input().is_none()
                    {
                        cx.stop_propagation();
                        if !event.is_held {
                            app.pick_request_images(&keyboard_owner, window, cx);
                        }
                    }
                })),
        )
    }

    fn pick_request_images(
        &mut self,
        expected_owner: &std::sync::Weak<studio_core::engine::Studio>,
        window: &gpui::Window,
        cx: &mut Context<Self>,
    ) {
        if !window.is_window_active()
            || cx.active_window() != Some(window.window_handle())
            || window.pending_input().is_some()
            || self.workspace_ui.request_image_picker.is_some()
            || (self.editor_visible() && !self.editor_unobstructed())
        {
            return;
        }
        let Some(studio) = self.backend.studio().filter(|s| self.workspace_ui.owns_draft(s))
        else {
            return;
        };
        let owner = Arc::downgrade(&studio);
        if !expected_owner.ptr_eq(&owner) {
            return;
        }
        let picker = Arc::new(());
        self.workspace_ui.request_image_picker = Some(picker.clone());
        let result = cx.prompt_for_paths(gpui::PathPromptOptions {
            files: true,
            directories: false,
            multiple: true,
            prompt: Some("Add reference images".into()),
        });
        cx.spawn(async move |this, cx| {
            let result = result.await;
            let _ = this.update(cx, move |app, cx| {
                if !app
                    .workspace_ui
                    .request_image_picker
                    .as_ref()
                    .is_some_and(|active| Arc::ptr_eq(active, &picker))
                {
                    return;
                }
                app.workspace_ui.request_image_picker = None;
                cx.notify();
                if !app.backend.studio().is_some_and(|s| {
                    owner.ptr_eq(&Arc::downgrade(&s)) && app.workspace_ui.owns_draft(&s)
                }) {
                    return;
                }
                match result {
                    Ok(Ok(Some(paths))) => {
                        let mut ignored = 0;
                        for path in paths {
                            if !request_image_path(&path) {
                                ignored += 1;
                            } else if !app.attachments.contains(&path) {
                                app.attachments.push(path);
                            }
                        }
                        if ignored > 0 {
                            app.backend.log(Level::Warn, "request", format!(
                                "{ignored} selected file(s) were skipped. Choose PNG, JPEG, WebP, TGA, PSD, GIF or BMP."
                            ));
                        }
                    }
                    Ok(Ok(None)) => {}
                    _ => app.backend.log(Level::Warn, "request", "Could not open the image chooser."),
                }
            });
        })
        .detach();
        cx.notify();
    }

    pub(super) fn top_bar(&mut self, cx: &mut Context<Self>) -> impl IntoElement {
        use palette::Cmd;
        let project = self.workspace_switcher(cx);
        let open = self.backend.studio().is_some();
        let wide = self.nav.window_width >= 960.;
        let paused = self.model.paused_until_ms.is_some();
        div().flex().flex_none().items_center().flex_wrap().gap_2().px_3().py_2()
            .bg(rgb(RAIL)).border_b_1().border_color(rgb(BORDER))
            .child(div().flex().items_center().gap_2().px_1().text_base().font_weight(gpui::FontWeight::BOLD).child(Icon::Mark.draw(ACCENT, 26.)).child("MAGS"))
            .child(project)
            .when(open, |d| d.child(button("top-project-sync", self.sync_label(), ACCENT)
                .on_click(cx.listener(|this, _, _, cx| {
                    this.go_tab(Tab::Workspace);
                    cx.notify();
                }))))
            .child(button("search-tools", format!("Search   {}+K", palette::MOD_LABEL), MUTED)
                .on_click(cx.listener(|this, _, window, cx| this.open_palette(window, cx))))
            .child(div().flex_1())
            .when(open && wide, |d| d.child(command("open-unity", "Open Unity", Cmd::OpenUnity, cx))
                .child(command("build", "Build", Cmd::Build, cx))
                .when(self.model.build_output.is_some(), |d| d.child(command("run-game", "Run", Cmd::RunGame, cx))))
            .when_some(self.model.paused_until_ms.filter(|_| open && wide), |d, until| {
                let remaining = ((until - studio_core::db::now_ms()) / 1000).max(0);
                let reason = if until == i64::MAX { "Paused".to_owned() }
                    else if remaining == 0 { "Checking capacity…".to_owned() }
                    else if remaining >= 3600 { format!("Retry in {}h {:02}m", remaining / 3600, remaining / 60 % 60) }
                    else { format!("Retry in {}m {:02}s", remaining / 60, remaining % 60) };
                d.child(chip(reason, WARN))
            })
            .when_some(self.backend.studio().filter(|s| s.auto_accept_tools()), |d, studio| {
                d.child(self.tool_mode_button("top-tool-mode", studio, cx))
            })
            .when(open, |d| d.child(button("pause", if paused { "Resume" } else { "Pause all" }, if paused { WARN } else { MUTED })
                .on_click(cx.listener(move |this, _, _, cx| this.run_cmd(if paused { Cmd::ResumeAll } else { Cmd::PauseAll }, cx)))))
            .when(open && self.tab != Tab::Home && self.nav.modules.steps().is_empty(), |d| d.child(primary("new-request", "+ Request", ACCENT)
                .on_click(cx.listener(|this, _, window, cx| {
                    this.go_tab(Tab::Home);
                    window.focus(&this.prompt.read(cx).focus_handle(), cx);
                    cx.notify();
                }))))
            .when_some(self.backend.studio().and_then(|s| s.storage_notice()), |d, notice| {
                d.child(div().w_full().text_xs().text_color(rgb(WARN)).child(notice))
            })
    }

    pub(super) fn request_references(&self, inline_preview: bool, reference_use: ReferenceUse, cx: &mut Context<Self>) -> Option<gpui::Div> {
        let studio = self.backend.studio()?;
        if self.attachments.is_empty() || !self.workspace_ui.owns_draft(&studio) {
            return None;
        }

        let mut owner = workspace::draft_owner::Owner::default();
        owner.bind(Some(&studio));
        let owner = std::rc::Rc::new(owner);
        let count = self.attachments.len();
        let (list_id, preview_id, remove_id) = match reference_use {
            ReferenceUse::Request => ("request-references", "preview-request-reference", "remove-request-reference"),
            ReferenceUse::Forge => ("forge-references", "preview-forge-reference", "remove-forge-reference"),
        };
        let cards = self.attachments.iter().enumerate().map(|(i, path)| {
            let relative = path.strip_prefix(&studio.paths.root).unwrap_or(path);
            let file = relative
                .file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .into_owned();
            let folder = relative
                .parent()
                .and_then(std::path::Path::file_name)
                .map(|name| name.to_string_lossy().into_owned());
            let remove_tip = format!("Remove {}", relative.display());
            let preview_tip = format!("Preview {}", relative.display());
            let path = path.clone();
            let owner = owner.clone();
            let preview_path = path.clone();
            let preview_owner = owner.clone();
            let keyboard_path = path.clone();
            let keyboard_owner = owner.clone();
            div()
                .flex()
                .flex_none()
                .w_full()
                .items_center()
                .gap_1()
                .rounded_md()
                .px_2()
                .border_1()
                .border_color(rgb(BORDER))
                .bg(rgb(PANEL))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .text_xs()
                        .child(div().truncate().child(file))
                        .when_some(folder, |d, folder| d.child(hint(folder).truncate())),
                )
                .child(
                    button((preview_id, i as u64), "Preview", MUTED)
                        .tab_index(0)
                        .focus(|style| style.border_color(rgb(TEXT)))
                        .tooltip(super::perf::tip(preview_tip))
                        .on_click(cx.listener(move |app, _, _, cx| {
                            app.select_request_preview(&preview_owner, preview_path.clone(), cx);
                        }))
                        .on_key_down(cx.listener(move |app, event: &gpui::KeyDownEvent, window, cx| {
                            if event.keystroke.key == "enter"
                                && event.keystroke.modifiers == Default::default()
                                && !event.prefer_character_input
                                && window.pending_input().is_none()
                            {
                                cx.stop_propagation();
                                if !event.is_held {
                                    app.select_request_preview(&keyboard_owner, keyboard_path.clone(), cx);
                                }
                            }
                        })),
                )
                .child(
                    button((remove_id, i as u64), "×", MUTED)
                        .tooltip(super::perf::tip(remove_tip))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            let active = this.backend.studio();
                            if owner.owns(active.as_ref())
                                && active.as_ref().is_some_and(|s| this.workspace_ui.owns_draft(s))
                            {
                                this.attachments.retain(|p| p != &path);
                                this.close_request_preview_for(&path, cx);
                                cx.notify();
                            }
                        })),
                )
        });
        let disclosure = match (reference_use, count) {
            (ReferenceUse::Request, 1) => "1 image will be sent with this request".to_owned(),
            (ReferenceUse::Request, n) => format!("{n} images will be sent with this request"),
            (ReferenceUse::Forge, 1) => "1 reference image selected".to_owned(),
            (ReferenceUse::Forge, n) => format!("{n} reference images selected"),
        };
        Some(
            div()
                .flex_none()
                .flex()
                .flex_col()
                .gap_1()
                .min_w_0()
                .child(hint(disclosure))
                .child(
                    div()
                        .id(list_id)
                        .min_w_0()
                        .max_h(px(90.))
                        .overflow_y_scroll()
                        .child(div().flex().flex_col().gap_1().children(cards)),
                )
                .children(inline_preview.then(|| self.request_preview_panel(cx)).flatten()),
        )
    }

    pub(super) fn composer(&mut self, cx: &mut Context<Self>) -> impl IntoElement {
        use palette::Cmd;
        if self.backend.studio().is_none() {
            return card().child(title("Choose a Unity project"))
                .child(hint("Drop a project folder here or open Setup to browse and initialize a game."))
                .child(div().flex().flex_wrap().gap_2()
                    .child(primary("setup-project", "Open or create a project", ACCENT).on_click(cx.listener(|this, _, _, cx| {
                        this.go_tab(Tab::Setup);
                        cx.notify();
                    })))
                    .child(command("choose-project", "Recent projects", Cmd::Tab(Tab::Workspace), cx)));
        }
        let mic = self.mic_button(cx);
        let manual = !self.nav.modules.steps().is_empty();
        let form = card().border_color(rgb(0x375553))
            .child(div().flex().items_center().flex_wrap().gap_2()
                .child(Icon::Plan.draw(ACCENT, 18.))
                .child(title("New request"))
                .child(div().flex_1())
                .child(command("choose-path", "+ Add modules", Cmd::Tab(Tab::Tools), cx)))
            .when(manual, |d| d.child(self.path_controls(cx))
                .children(self.nav.modules.steps().iter().filter_map(|t| {
                    let meta = nav::meta(t.tab);
                    let note = self.nav.notes.get(&t.id)?.read(cx).text.trim();
                    (!note.is_empty()).then(|| hint(format!("{} · {}", meta.label, note)))
                })))
            .child(self.prompt.clone());
        let form = form.children(self.request_references(true, ReferenceUse::Request, cx));
        form.child(div().flex().flex_wrap().items_center().gap_2()
            .child(primary("send", if manual { "Plan workflow" } else { "Start request" }, ACCENT).on_click(cx.listener(|this, _, _, cx| this.run_cmd(Cmd::Send, cx))))
            .when(!manual && self.attachments.is_empty(), |d| d.child(command("quick", "Quick edit", Cmd::QuickEdit, cx)))
            .children(self.request_image_button(ReferenceUse::Request, cx))
            .child(command("queue", "Save to backlog", Cmd::Enqueue, cx))
            .when_some(self.local_request_ticket(cx), |d, ticket| {
                d.child(command("save-local-draft", "Save draft", Cmd::SaveLocalDraft(ticket), cx)
                    .tooltip(super::perf::tip("Save text and module notes on this computer")))
            })
            .child(div().flex_1()).child(mic))
            .child(hint(if manual { "Select a step to edit its instructions. Move it earlier with ← or remove it with ×." } else if self.attachments.is_empty() {
                "AI chooses relevant modules. Quick edit skips planning. Drop images here for reference."
            } else { "Use the remove button on an image to leave it out of the request." }))
    }

    pub(super) fn project_actions(&mut self, cx: &mut Context<Self>) -> impl IntoElement {
        use palette::Cmd;
        div().flex().flex_wrap().gap_2().items_center()
            .child(command("save-point", format!("Save point ({})", self.uncommitted), Cmd::SavePoint, cx))
            .child(command("build-project", self.ship_build_label(), Cmd::Build, cx))
            .when(self.nav.window_width < 960., |d| d.child(command("open-editor", "Open Unity", Cmd::OpenUnity, cx))
                .when(self.model.build_output.is_some(), |d| d.child(command("run-output", "Run", Cmd::RunGame, cx))))
            .when(self.model.health.get("unity").is_some_and(|p| p.detail.contains("update to")), |d|
                d.child(command("update-bridge", "Update Unity bridge", Cmd::UpdateBridge, cx)))
            .child(command("issues-page", "Pitches & issues", Cmd::Tab(Tab::Pitches), cx))
            .child(command("ap", if self.project_auto_active() { "Autopilot on" } else { "Autopilot off" }, Cmd::Tab(Tab::Backlog), cx))
    }

    pub(in crate::app) fn film_controls(&self,id:&str,cx:&mut Context<Self>) -> gpui::Div {
        let mut panel=div().flex().flex_col().gap_2();
        let Some(s)=self.backend.studio() else{return panel};
        let open=self.nav.film_anchor==id;
        let target=id.to_owned();
        let local=crate::backend::film::state(&s,id);
        let remote=crate::backend::film::cloud_state(&s,id);
        let mut header=div().flex().flex_wrap().gap_2().items_center().child(
            button(SharedString::from(format!("movie-panel-{id}")),if open{"Close composer"}else{"Film devlog…"},ACCENT)
            .on_click(self.workflow_click(cx,move|this,_,cx|{
                this.nav.confirm_workflow=None;
                this.nav.film_sources.clear();
                this.nav.film_focus.clear();
                this.nav.film_anchor=if open{String::new()}else{target.clone()};
                if !open {this.nav.film_sources.insert(target.clone(),Default::default());}
                cx.notify();
            })));
        for (record,location) in [(&local,"Desktop"),(&remote,"Cloud")] {
            let key=record["id"].as_str().unwrap_or("").to_owned();
            let phase=record["state"].as_str().unwrap_or("");
            if phase=="ready" {
                header=header.child(button(SharedString::from(format!("watch-{location}-{id}")),format!("Show video · {location}"),ACCENT)
                    .on_click(cx.listener(move|_,_,_,cx|if let Some(p)=crate::backend::film::output(&key){cx.reveal_path(&p)})));
            }else if location=="Cloud" && phase=="rendering" && record["receipt"]=="unverified" {
                header=header.child(hint("Cloud video result could not be verified. MAGS will check this render again."));
            }else if !phase.is_empty(){
                header=header.child(hint(format!("{location} · {}",if phase=="submitting"{"waiting for sync"}else{phase})));
            }
        }
        panel=panel.child(header);
        if !open{return panel}
        let (connected,shared)=self.movie_cloud_sources();
        let lengths=[("short","Short · 45s","1,600"),("medium","Medium · 3m","4,000"),("long","Long · 8m","9,500"),("deep","In depth · 15m","18,000")];
        let styles=[("mixed","Mixed"),("technical","Diagrams"),("playful","Animation"),("studio","Studio art")];
        let mut row=div().flex().flex_wrap().gap_2().items_center();
        for (i,(_,label,_)) in lengths.iter().enumerate(){
            row=row.child(button(SharedString::from(format!("movie-time-{i}")),*label,if self.nav.film_length==i{ACCENT}else{MUTED})
                .on_click(self.workflow_click(cx,move|this,_,cx|{this.nav.film_length=i;this.nav.confirm_workflow=None;cx.notify();})));
        }
        panel=panel.child(row);
        let mut row=div().flex().flex_wrap().gap_2().items_center().child(hint("Generated visuals"));
        for (i,(_,label)) in styles.iter().enumerate(){
            row=row.child(button(SharedString::from(format!("movie-art-{i}")),*label,if self.nav.film_style==i{ACCENT}else{MUTED})
                .on_click(self.workflow_click(cx,move|this,_,cx|{this.nav.film_style=i;this.nav.confirm_workflow=None;cx.notify();})));
        }
        panel=panel.child(row);
        let voices=[("auto","Auto"),("liam","Liam · energetic"),("laura","Laura · playful"),("alice","Alice · clear"),("george","George · warm")];
        let mut row=div().flex().flex_wrap().gap_2().items_center().child(hint("ElevenLabs v4"));
        for (i,(_,label)) in voices.iter().enumerate(){
            row=row.child(button(SharedString::from(format!("movie-narrator-{i}")),*label,if self.nav.film_narrator==i{ACCENT}else{MUTED})
                .on_click(self.workflow_click(cx,move|this,_,cx|{this.nav.film_narrator=i;this.nav.confirm_workflow=None;cx.notify();})));
        }
        panel=panel.child(row).child(hint("Auto matches the narrator to the cut. Delivery changes with the story."))
            .child(hint("Select workflows. Open Tasks to focus on particular changes."));
        let mut sources=self.model.ideas.iter().map(|(k,v)|(k.clone(),v.title.clone(),v.nodes.iter().map(|n|(n.id.clone(),n.title.clone())).collect::<Vec<_>>())).collect::<Vec<_>>();
        for f in shared{sources.push((f.source,format!("Cloud · {}",f.blueprint.title),f.blueprint.tasks.into_iter().map(|n|(n.id,n.title)).collect()));}
        sources.sort_by_key(|(k,title,_)|(k!=id,title.clone()));
        let mut plan=Vec::new();
        let mut count=0;
        for (i,(k,title,nodes)) in sources.into_iter().enumerate(){
            let chosen=self.nav.film_sources.get(&k);
            let enabled=chosen.is_some();let key=k.clone();let focus=k.clone();let current=self.nav.film_focus==k;
            let mut row=div().flex().items_center().flex_wrap().gap_2();
            if let Some(pick)=chosen{
                count+=if pick.is_empty(){nodes.len()}else{pick.len()};
                plan.push(serde_json::json!({"idea":k,"tasks":pick}));
            }
            if k==id{row=row.child(hint("Included"))}else{
                row=row.child(button(SharedString::from(format!("movie-add-{i}")),if enabled{"Remove"}else{"Add"},if enabled{ACCENT}else{MUTED})
                    .on_click(self.workflow_click(cx,move|this,_,cx|{
                        if enabled{this.nav.film_sources.remove(&key);}else{this.nav.film_sources.insert(key.clone(),Default::default());}
                        this.nav.confirm_workflow=None;cx.notify();
                    })));
            }
            let label=chosen.filter(|v|!v.is_empty()).map(|v|format!("{} selected",v.len())).unwrap_or_else(||if enabled{"All tasks".into()}else{"Tasks".into()});
            row=row.child(button(SharedString::from(format!("movie-tasks-{i}")),label,MUTED)
                .on_click(self.workflow_click(cx,move|this,_,cx|{this.nav.film_focus=if current{String::new()}else{focus.clone()};cx.notify();}))).child(hint(title));
            panel=panel.child(row);
            if current {
                let mut steps=div().flex().flex_wrap().gap_2().pl_3();
                let all=k.clone();
                steps=steps.child(button("movie-all","Include all",ACCENT).on_click(self.workflow_click(cx,move|this,_,cx|{
                    this.nav.film_sources.insert(all.clone(),Default::default());this.nav.confirm_workflow=None;cx.notify();
                })));
                for (j,(tid,label)) in nodes.into_iter().enumerate(){
                    let key=k.clone();
                    let picked=chosen.is_some_and(|v|v.contains(&tid));
                    let text=format!("{} {}",if picked{"✓"}else{"+"},label);
                    steps=steps.child(button(SharedString::from(format!("movie-step-{j}")),text,if picked{ACCENT}else{MUTED})
                        .on_click(self.workflow_click(cx,move|this,_,cx|{
                            let ids=this.nav.film_sources.entry(key.clone()).or_default();
                            if !ids.insert(tid.clone()){ids.remove(&tid);}
                            this.nav.confirm_workflow=None;cx.notify();
                        })));
                }
                panel=panel.child(steps);
            }
        }
        let cloud=self.nav.film_cloud;
        let (length,_,limit)=lengths[self.nav.film_length];
        let mut row=div().flex().items_center().flex_wrap().gap_2();
        for (remote,label) in [(false,"This desktop"),(true,"Cloud")]{
            row=row.child(button(SharedString::from(format!("movie-on-{remote}")),label,if cloud==remote{ACCENT}else{MUTED})
                .on_click(self.workflow_click(cx,move|this,_,cx|{this.nav.film_cloud=remote;this.nav.confirm_workflow=None;cx.notify();})));
        }
        panel=panel.child(row.child(hint(format!("{} workflows · {count} tasks",plan.len()))));
        if cloud&&!connected{return panel.child(hint("Connect the project to submit this cloud render."))}
        if plan.len()>32||count>256||plan.len()!=self.nav.film_sources.len(){return panel.child(hint("Refresh selection or choose up to 32 workflows and 256 tasks."))}
        let include=!self.nav.film_without_media;
        panel=panel.child(div().flex().flex_wrap().items_center().gap_2().child(
            button("movie-unity",if include{"✓ Unity & game assets"}else{"Use Unity & game assets"},if include{ACCENT}else{MUTED})
                .on_click(self.workflow_click(cx,move|this,_,cx|{this.nav.film_without_media=include;this.nav.confirm_workflow=None;cx.notify();})))
            .child(hint("Play the feature in Unity before rendering to capture the Game view. Otherwise MAGS looks for saved playtests and relevant art.")));
        let opts=serde_json::json!({"length":length,"style":styles[self.nav.film_style].0,"sources":plan,"unity":include,"narrator":voices[self.nav.film_narrator].0});
        let film=if cloud{remote}else{local};
        if matches!(film["state"].as_str(),Some("submitting"|"queued"|"rendering")){return panel}
        let previous=film["id"].as_str().unwrap_or("").to_owned();
        let review=Confirmation::Film { idea:id.into(), previous:previous.clone(), options:opts.clone(), count, cloud };
        let video_confirm=self.nav.confirm_workflow.as_deref()==Some(&review);
        let mut row=div().flex().items_center().flex_wrap().gap_2();
        {
            let mode="narrate";
            let label=if video_confirm{"Confirm ElevenLabs credits"}else{"Render with ElevenLabs v4…"};
            let target=id.to_owned();let options=opts;
            row=row.child(button(SharedString::from(format!("film-{mode}-{id}")),label,ACCENT)
                .on_click(self.workflow_click(cx,move|this,s,cx|{
                    if this.nav.film_anchor!=target || this.nav.film_cloud!=cloud {return}
                    if !video_confirm {this.nav.confirm_workflow=Some(Arc::new(review.clone()));}
                    else {
                        this.nav.confirm_workflow=None;
                        this.backend.film(s,target.clone(),crate::backend::film::fresh(&target),mode.into(),previous.clone(),options.clone(),cloud);
                    }
                    cx.notify();
                })));
        }
        if cloud {panel=panel.child(hint("Selected notes and included media sync privately. Once queued, the movie can finish offline."))}
        if video_confirm {row=row.child(hint(format!("Send up to {limit} characters to ElevenLabs v4, including delivery cues. Voice credits apply.")))
            .child(button("movie-back","Back",MUTED).on_click(self.workflow_click(cx,|this,_,cx|{this.nav.confirm_workflow=None;cx.notify();})))}
        panel.child(row)
    }

    fn run_row(&self, id: &str, v: &crate::state::IdeaView, status: workflow::Status, cx: &mut Context<Self>) -> gpui::Div {
        let (symbol, color) = match status.group {
            RunFilter::Attention if status.label == "Failed" => (Icon::Alert, ERR),
            RunFilter::Attention => (Icon::Check, WARN),
            RunFilter::History if matches!(status.label, "Merged" | "Tasks complete") => (Icon::Done, OK),
            RunFilter::History => (Icon::Clock, MUTED),
            _ if status.label == "Running" => (Icon::Play, BLUE),
            _ => (Icon::Clock, LILAC),
        };
        let (done, running, total) = self.model.status_counts(id);
        let task = v.nodes.iter().find(|n| n.status == TaskStatus::Failed && status.group == RunFilter::Attention)
            .or_else(|| v.nodes.iter().find(|n| n.status == TaskStatus::Running && status.group == RunFilter::Active));
        let target = id.to_owned();
        let summary = div().id(SharedString::from(format!("open-{id}")))
            .flex_1().min_w(px(204.)).flex().flex_col().gap_2().cursor_pointer()
            .hover(|d| d.text_color(rgb(ACCENT)))
            .child(div().flex().items_center().flex_wrap().gap_2()
                .child(div().flex().items_center().gap_1().rounded_full().px_2().py(px(3.))
                    .bg(rgb(tint(color))).text_color(rgb(color)).text_xs()
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .child(symbol.draw(color, 14.)).child(status.label))
                .child(hint(id.to_owned()))
                .when(running > 1, |d| d.child(hint(format!("·  {running} active")))))
            .child(title(if v.title.is_empty() { id.to_owned() } else { v.title.clone() }))
            .when_some(task, |d, task|
                d.child(div().text_xs().text_color(rgb(if task.status == TaskStatus::Failed { ERR } else { MUTED }))
                    .child(format!("{}  ·  {}", task.role.display_name(), task.title))))
            .when(total > 0, |d| d.child(div().flex().items_center().flex_wrap().gap_2()
                .child(div().h(px(5.)).w(px(160.)).rounded_full().bg(rgb(BORDER))
                    .child(div().h(px(5.)).rounded_full().bg(rgb(color)).w(gpui::relative(done as f32 / total as f32))))
                .child(hint(format!("{done} of {total} tasks done")))))
            .on_click(cx.listener(move |this, _, _, cx| {
                this.model.selected_idea = Some(target.clone());
                this.nav.show_graph = false;
                this.go_tab(Tab::Blueprint);
                cx.notify();
            }));
        let held=self.backend.studio().is_some_and(|s|s.db.manually_paused(id,None).unwrap_or(false));
        let active=v.nodes.iter().any(|n|!n.status.is_terminal());
        let pause_id=id.to_owned();
        let end_id=id.to_owned();
        let remove=!active && v.gate!=Some(studio_core::blueprint::GateState::AwaitingApproval);
        let can_end=remove && (!v.nodes.is_empty() || v.gate==Some(studio_core::blueprint::GateState::Rejected) || status.label=="Failed")
            || !remove && matches!(v.gate,Some(studio_core::blueprint::GateState::Approved|studio_core::blueprint::GateState::AwaitingApproval));
        let end=Confirmation::End {idea:end_id.clone(),remove};
        let confirming=self.nav.confirm_workflow.as_deref()==Some(&end);
        let blocked = status.label == "Merge blocked" && done == total && total > 0;
        let repair = blocked && !held && self.backend.studio().is_some_and(|s| s.repair_view(id).is_ok());
        let check_id = id.to_owned();
        let open_id = id.to_owned();
        let row = div().flex().flex_col().gap_3().p_4()
            .bg(rgb(PANEL)).rounded_lg().border_1().border_color(rgb(BORDER))
            .hover(|d| d.border_color(rgb(0x506077)));
        let controls=div().flex().items_center().flex_wrap().gap_3().child(summary).child(div().flex().items_center().flex_wrap().gap_2()
            .child(self.film_controls(id,cx))
            .when(held || active && v.gate==Some(studio_core::blueprint::GateState::Approved), |d|d.child(
                button(SharedString::from(format!("pause-{id}")), if held {"Resume workflow"} else {"Pause workflow"}, ACCENT)
                .on_click(self.workflow_click(cx,move|this,s,cx|{
                    if s.db.manually_paused(&pause_id,None).ok()==Some(held) {
                        this.backend.spawn("workflow",s.set_paused(pause_id.clone(),None,!held));
                    }
                    cx.notify();
                }))))
            .when(can_end,|d|d.child(button(SharedString::from(format!("end-{id}")),
                match (confirming,remove) {(true,true)=>"Confirm delete from history",(true,false)=>"Confirm cancel",(false,true)=>"Delete",(false,false)=>"Cancel workflow"}, ERR)
                .on_click(self.workflow_click(cx,move|this,s,cx|{
                    if confirming {
                        this.nav.confirm_workflow=None;
                        this.backend.spawn("workflow",s.end_workflow(end_id.clone(),remove));
                    } else {this.nav.confirm_workflow=Some(Arc::new(end.clone()));}
                    cx.notify();
                }))))
            .when(confirming,|d|d.child(hint("Project files and commits are kept."))
                .child(button(SharedString::from(format!("keep-{id}")),"Keep",MUTED).on_click(self.workflow_click(cx,|this,_,cx|{this.nav.confirm_workflow=None;cx.notify();}))))
            .when(blocked && !held && !repair, |d| d.child(
                button(SharedString::from(format!("check-merge-{id}")), "Recheck merge", ACCENT)
                    .on_click(self.workflow_click(cx,move |this, studio, cx| {
                        if let Ok(plan) = studio.repair_view(&check_id) {
                            this.backend.spawn("merge recovery",studio.repair_command(check_id.clone(),"repair-recheck".into(),plan.digest(),String::new(),None));
                        } else {
                            studio.rerun_merge_queue(check_id.clone());
                        }
                        cx.notify();
                    }))))
            .when(status.retry, |d| d.child(tasks::retry::open(self,id,cx)))
            .when(v.nodes.iter().any(|n| n.status == TaskStatus::AwaitingReview), |d| {
                d.child(button(SharedString::from(format!("review-{id}")), "Review", ACCENT)
                    .on_click(cx.listener(|this, _, _, cx| { this.go_tab(Tab::Review); cx.notify(); })))
            })
            .when(self.tab != Tab::Blueprint, |d| d.child(button(SharedString::from(format!("detail-{id}")), "Details  ›", MUTED)
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.model.selected_idea = Some(open_id.clone());
                    this.nav.show_graph = false;
                    this.go_tab(Tab::Blueprint);
                    cx.notify();
                })))));
        row.child(controls).when(repair, |d| d.child(self.recovery_card(id, cx)))
            .when_some(tasks::retry::panel(self,id,status.retry,cx), |d,review|d.child(review))
    }

    fn recovery_card(&self, id: &str, cx: &mut Context<Self>) -> gpui::Div {
        let Some(studio) = self.backend.studio() else { return div() };
        let Ok(plan) = studio.repair_view(id) else { return div() };
        let digest = plan.digest();
        let pending = self.nav.repair_pending.get(id)
            .and_then(|(msg, token)| token.upgrade().map(|_| *msg));
        let reviewing = plan.stage == "review";
        let selected = plan.draft.as_ref().is_some_and(|d| d.user_selection);
        let total = plan.files.len();
        let selectable = plan.side_selection && plan.stage=="inspected"
            && plan.reason=="conflict" && (1..=256).contains(&total);
        let choices = self.nav.repair_selection.get(id, &digest, total);
        let picked = choices.iter().flatten().count();
        let expanded = self.nav.repair_open.as_ref().is_some_and(|(key,hash)|
            key == id && (hash == &digest || ((!reviewing || selected) && hash.is_empty())));
        let more = self.nav.repair_more.as_deref() == Some(id);
        let action = |op: &'static str, label: &'static str, main: bool, cx: &mut Context<Self>| {
            let (workflow, hash) = (id.to_string(), digest.clone());
            let key = SharedString::from(format!("{op}-{workflow}"));
            let control = if main { primary(key,label,ACCENT) } else { button(key,label,MUTED) };
            control.on_click(self.workflow_click(cx,move |this, owner, cx| {
                if this.nav.repair_pending.get(&workflow).is_some_and(|(_,p)| p.upgrade().is_some()) { return }
                if op=="repair-apply" && this.nav.repair_confirm.as_ref()!=Some(&(workflow.clone(),hash.clone())) {return}
                let note=if op=="draft-feedback" {
                    let Some((_,_,input))=this.nav.repair_note.as_ref().filter(|(k,d,_)|k==&workflow&&d==&hash) else{return};
                    let note=input.read(cx).text.trim().to_owned();
                    if note.is_empty() || note.len()>4000 {this.backend.log(Level::Warn,"merge","Enter up to 4 KB of feedback.");return;}
                    note
                }else if op=="repair-choose" {
                    let Some(sides)=this.nav.repair_selection.request(&workflow,&hash,total) else {
                        this.backend.log(Level::Warn,"merge","Choose a version for every file in this comparison.");
                        return;
                    };
                    sides
                }else{String::new()};
                let op=if op=="draft-feedback" {"repair-plan"} else {op};
                this.nav.repair_confirm=None;
                let message = match op {
                    "repair-inspect" => "Comparing local files with completed tasks…",
                    "repair-plan" => "Agent reviewing changes…",
                    "repair-choose" => "Preparing your selected versions for review…",
                    "repair-prepare" => "Preparing a backup plan…",
                    "repair-dismiss" => "Dismissing the plan…",
                    "repair-apply" => "Applying the reviewed plan and checking the merge…",
                    _ => "Checking the completed branches…",
                };
                let token = std::sync::Arc::new(());
                this.nav.repair_pending.insert(workflow.clone(), (message, std::sync::Arc::downgrade(&token)));
                this.nav.repair_more = None;
                this.nav.repair_open = matches!(op, "repair-inspect"|"repair-choose").then(|| (workflow.clone(), String::new()));
                let (key, revision, backend) = (workflow.clone(), hash.clone(), this.backend.clone());
                this.backend.spawn("merge recovery", async move {
                    let result = owner.repair_command(key,op.into(),revision,note,None).await;
                    drop(token);
                    if result.is_ok() {
                        backend.log(Level::Info, "merge", format!("{op} completed"));
                    }
                    result
                });
                cx.notify();
            }))
        };
        let busy = pending.is_some() || matches!(plan.stage.as_str(), "working" | "checking");
        let different = plan.files.iter().filter(|f| f.change != "same").count();
        let status = match plan.stage.as_str() {
            "working" => "Reviewing changes…",
            "checking" => "Checking the completed branches…",
            "interrupted" => "Interrupted. Inspect the files to continue.",
            "review" if selected => "Review your file choices",
            "manual" if plan.agent=="desktop" => "Resolve this check on the owning desktop",
            "review" if plan.agent=="patch" => "Agent edits ready for review",
            "manual" if plan.agent=="question" => "The agent needs your input",
            "review" if plan.agent=="resolve" => "Review the proposed file versions",
            "review" => "Review the backup plan",
            "remaining" => "A check still needs attention",
            "failed" => "Recovery stopped. Inspect again or open the merge log.",
            "manual" => "Agent review complete. Check the files that differ.",
            "inspected" => "Inspection complete",
            _ => "Review the merge blocker",
        };
        let mut panel = div().flex().flex_col().gap_2().pt_3().border_t_1().border_color(rgb(BORDER));
        let mut line = div().flex().items_center().gap_2().flex_wrap()
            .child(title(pending.unwrap_or(status)));
        if !busy && total>0 {
            let count = if plan.reason=="hosted-checks" {format!("{total} affected files")}
                else {format!("{total} files  ·  {different} differ")};
            line = line.child(chip(count,BLUE));
        }
        if plan.qa { line = line.child(chip("QA failed",WARN)); }
        panel=panel.child(line);
        if let Some(batch)=&plan.batch {
            panel=panel.child(hint(format!("One review for {} {} · {}",batch.tasks.len(),if plan.role=="integration" {"roles"}else{"tasks"},batch.tasks.iter().map(|t|t.0.as_str()).collect::<Vec<_>>().join(", "))));
        }
        for entry in &plan.validation {
            panel=panel.child(hint(entry.clone()));
        }
        if busy { return panel.child(hint("You can leave this view. Completed tasks stay saved.")); }
        panel=panel.child(hint(if reviewing {
            if plan.agent=="patch" {
                if plan.reason=="hosted-checks" {"Approval stages the reviewed patch and requests fresh Unity checks. Completed tasks stay done."}
                else if plan.reason=="edits" {"Compare the draft with the next task. Local files are backed up first. Approval updates the role branch only."}
                else if plan.role=="integration" {"Approval updates only the integration branch. All role commits are kept and the merge checks will run again."}
                else {"Compare the draft with the current role branch. Approval keeps both parents and rechecks the merge."}
            } else if plan.agent=="resolve" { "Check each proposed version. Both parent commits will be kept. Final merge requires separate approval." }
            else { "This sets every listed edit aside in a local Git backup. Only the completed task commits will be checked." }
        } else { plan.explanation() }));
        if plan.agent=="manual" {
            panel=panel.child(hint("Ask the agent to combine unique edits in a draft. You can review it before any files change."));
        }
        if let Some(draft)=&plan.draft {
            panel=panel.child(hint(draft.summary.clone()));
            if !draft.question.is_empty(){panel=panel.child(title(draft.question.clone()));}
            if expanded {
                for turn in &draft.dialogue {panel=panel.child(hint(turn.clone()));}
            }
        }
        if plan.advice.iter().any(|s|s=="revisionFailed") {panel=panel.child(chip("Could not revise. The previous proposal is still available.",WARN));}
        else if !plan.advice.is_empty(){panel=panel.child(hint(plan.advice.join(" · ")));}
        let mut buttons=div().flex().gap_2().flex_wrap().items_center();
        let manual = plan.agent=="question";
        let diagnostic = plan.agent=="desktop" || !matches!(plan.reason.as_str(),"conflict"|"edits"|"hosted-checks")
            || (total==0 && !matches!(plan.stage.as_str(),"blocked"|"failed"|"interrupted"));
        if diagnostic {
            buttons=buttons.child(action("repair-recheck","Recheck after resolving",true,cx));
        } else if !reviewing && !manual {
            buttons=buttons.child(if matches!(plan.stage.as_str(),"blocked"|"failed"|"interrupted") {
                action("repair-inspect",if plan.reason=="hosted-checks" {"Inspect failed check"} else {"Inspect conflicts"},true,cx)
            } else if plan.agent=="recheck" || (plan.stage=="remaining" && plan.reason=="rules" && total==0) {
                action("repair-recheck","Recheck merge",true,cx)
            } else { action("repair-plan","Fix with agent",true,cx) });
        }
        if total>0 {
            let (key,hash)=(id.to_owned(),digest.clone());
            let tag=SharedString::from(format!("changes-{id}"));
            let files=if reviewing && !expanded { primary(tag,if reviewing {"Review proposed changes"} else {"Review files"},ACCENT) }
                else { button(tag,if expanded {"Hide files"} else if selectable {"Choose versions"} else {"Compare files"},MUTED) };
            buttons=buttons.child(files.on_click(cx.listener(move |this,_,_,cx| {
                this.nav.repair_confirm=None;this.nav.patch_pages=Default::default();this.nav.repair_open=(!expanded).then(||(key.clone(),hash.clone()));cx.notify();
            })));
        }
        if reviewing && !selected && plan.agent=="patch" && plan.batch.is_none() && plan.role!="integration" {
            buttons=buttons.child(action("repair-plan","Rebuild with remaining tasks",false,cx));
        }
        let editor=self.nav.repair_note.as_ref().filter(|(k,d,_)|k==id && d==&digest);
        if plan.agent!="desktop" && total>0 && matches!(plan.reason.as_str(),"edits"|"conflict"|"hosted-checks") {
            let (idea,revision)=(id.to_string(),digest.clone());
            let tag=SharedString::from(format!("draft-note-{id}"));
            let show=editor.is_none();
            let toggle=if !show {button(tag,"Close feedback",MUTED)}else if manual {primary(tag,"Answer agent",ACCENT)}
                else {button(tag,if reviewing {"Ask or revise"}else{"Add context"},MUTED)};
            buttons=buttons.child(toggle.on_click(self.workflow_click(cx,move|this,_,cx|{
                this.nav.repair_note=show.then(||(idea.clone(),revision.clone(),cx.new(|cx|TextInput::new(cx,"Ask a question, answer the agent or describe what to change",true))));
                cx.notify();
            })));
        }
        let key=id.to_owned();
        if !diagnostic || reviewing { buttons=buttons.child(button(SharedString::from(format!("repair-more-{id}")),if more {"Fewer actions"} else {"More actions"},MUTED)
            .on_click(cx.listener(move|this,_,_,cx| {this.nav.repair_more=(!more).then(||key.clone());cx.notify();}))); }
        panel=panel.child(buttons);
        if let Some((_,_,input))=editor {
            panel=panel.child(input.clone()).child(hint("Send up to 4 KB to the reviewing agent. This won’t apply any changes."))
                .child(div().flex().child(action("draft-feedback","Send to agent",true,cx)));
        }
        if more {
            let mut extra=div().flex().flex_wrap().gap_2();
            if reviewing { extra=extra.child(action("repair-dismiss","Dismiss plan",false,cx)); }
            else if !diagnostic {
                if !matches!(plan.stage.as_str(),"blocked"|"failed"|"interrupted") {
                    extra=extra.child(action("repair-inspect","Inspect again",false,cx));
                } else { extra=extra.child(action("repair-plan","Fix with agent",false,cx)); }
                if manual {extra=extra.child(action("repair-plan","Ask the agent again",false,cx));}
                if total>0 && plan.reason=="edits" {extra=extra.child(action("repair-prepare","Prepare backup plan",false,cx));}
                if plan.agent!="desktop" && plan.agent!="recheck" {extra=extra.child(action("repair-recheck","Recheck merge",false,cx));}
            }
            panel=panel.child(extra);
        }
        if let Some(oid)=plan.backup {panel=panel.child(hint(format!("Saved Git backup  ·  {oid}")));}
        if expanded {
            if selectable {
                panel=panel.child(hint("Choose one version per file, or ask the agent to combine edits. Creating a draft leaves every branch unchanged."));
            }
            if reviewing && plan.agent=="patch" && !plan.draft.as_ref().is_some_and(|d|
                d.question.is_empty() && total>0 && d.rows.len()==total &&
                d.rows.iter().enumerate().all(|(i,row)|row.index==i && match row.choice.as_str() {
                    "combined"=>!row.diff.is_empty(),
                    "local"|"task"=>true,
                    _=>false,
                })) {
                return panel.child(hint("The draft no longer matches the file list. Inspect the conflict again."));
            }
            let files=patch::filter(self,&digest,plan.files.iter().map(|f|f.path.as_str()),cx);
            if total>1 {panel=panel.child(files.bar);}
            if files.matches.is_empty() && files.active {panel=panel.child(hint("No matching files."));}
            for i in files.matches {
                let file=&plan.files[i];
                if let Some(row)=plan.draft.as_ref().and_then(|d|d.rows.get(i)) {
                    let label=match row.choice.as_str(){
                        "combined"=>"Combined",
                        "local" if plan.reason=="conflict"=>"Keep current branch",
                        "local"=>"Keep local",
                        "task" if plan.reason=="edits" && file.local!=file.committed=>"Local edits to backup only",
                        "task"=>"Keep task",
                        _=>"Unknown choice"
                    };
                    panel=panel.child(div().flex().flex_wrap().gap_2()
                        .child(hint(format!("{} / {total}",i+1)))
                        .child(chip(label,if label=="Local edits to backup only" {WARN} else {BLUE}))
                        .child(hint(file.path.clone())))
                        .child(hint(row.why.clone()));
                    if !row.diff.is_empty(){
                        panel=panel.child(patch::view(self, Some(id), &digest, i, &row.diff, cx));
                    }
                    continue;
                }
                let choice=plan.choices.get(i).map(|v|format!("  ·  keep {v} version")).unwrap_or_default();
                panel=panel.child(div().flex().items_center().flex_wrap().gap_2()
                    .child(chip(file.change.clone(),if file.change=="same"{OK}else{WARN}))
                    .child(hint(format!("{}{choice}",file.path))));
                if selectable {
                    let mut row = div().flex().flex_wrap().items_center().gap_2();
                    if plan.whole_files.contains(&i) { row=row.child(chip("Whole file only",WARN)); }
                    for (side, name, blob) in [('L',"Local",&file.local), ('T',"Task",&file.committed)] {
                        let active = choices.get(i)==Some(&Some(side));
                        let text = match blob {
                            Some(oid)=>format!("{name} · {}",oid.chars().take(10).collect::<String>()),
                            None=>format!("{name} · Delete file"),
                        };
                        let tag=SharedString::from(format!("choose-{id}-{i}-{side}"));
                        let control=if active { primary(tag,format!("✓ {text}"),ACCENT) }
                            else {button(tag,text,MUTED)};
                        let (idea,revision)=(id.to_owned(),digest.clone());
                        row=row.child(control.on_click(cx.listener(move |this,_,_,cx| {
                            this.nav.repair_confirm=None;
                            this.nav.repair_selection.choose(&idea,&revision,total,i,side);
                            cx.notify();
                        })));
                    }
                    panel=panel.child(row);
                }
            }
            if selectable {
                let mut row=div().flex().flex_wrap().items_center().gap_2()
                    .child(hint(format!("{picked} of {total} versions chosen")));
                if picked==total { row=row.child(action("repair-choose","Preview selected versions",true,cx)); }
                panel=panel.child(row);
            }
            if reviewing && files.active {
                return panel.child(hint("Show all files to confirm the complete proposal."));
            }
            if reviewing {
                let key=(id.to_owned(),digest.clone());
                if self.nav.repair_confirm.as_ref()==Some(&key) {
                    let scope=if total==1 {"the reviewed file".to_string()}else{format!("all {total} files")};
                    panel=panel.child(hint(format!("Confirm {scope} on the role branch? The final project merge is a separate decision.")))
                        .child(div().flex().flex_wrap().gap_2().child(action("repair-apply","Confirm and recheck",true,cx))
                        .child(button(SharedString::from(format!("cancel-draft-{id}")),"Cancel",MUTED)
                        .on_click(self.workflow_click(cx,|this,_,cx|{this.nav.repair_confirm=None;this.nav.workflow_controls=Arc::new(());cx.notify();}))));
                }else{
                    let label=match plan.agent.as_str(){"patch" if selected=>"Apply selected versions…","patch"=>"Accept agent edits…","resolve"=>"Apply choices…",_=>"Back up edits…"};
                    panel=panel.child(div().flex().child(primary(SharedString::from(format!("confirm-draft-{id}")),label,ACCENT)
                        .on_click(self.workflow_click(cx,move |this,_,cx|{this.nav.repair_confirm=Some(key.clone());this.nav.workflow_controls=Arc::new(());cx.notify();}))));
                }
            }
        }
        panel
    }

    pub(super) fn workflows(&self, preview: bool, cx: &mut Context<Self>) -> gpui::Div {
        #[cfg(debug_assertions)]
        if !preview && self.editor.patch_sample && self.backend.studio().is_none() {
            return patch::sample(self, cx);
        }
        use RunFilter::*;
        let filter = if preview { All } else { self.nav.filter };
        let runs = workflow::ordered(self.model.ideas.iter(), filter);
        let mut list = div().flex().flex_col().gap_3();
        if preview {
            list = list.child(div().flex().items_center().gap_2().child(title("Workflows"))
                .child(div().flex_1()).child(button("view-all", format!("View all ({})", runs.len()), ACCENT)
                .on_click(cx.listener(|this, _, _, cx| {
                    this.nav.filter = All;
                    this.go_tab(Tab::Workflows);
                    cx.notify();
                }))));
        } else {
            if self.model.latest_ideation_reply.is_some() || !self.pitches.is_empty() {
                list = list.child(command("replies", "View ideation replies and pitches", palette::Cmd::Tab(Tab::Pitches), cx));
            }
            let mut filters = div().flex().flex_wrap().gap_2();
            for (i, (group, name)) in [(All, "All"), (Attention, "Needs attention"), (Active, "In progress"), (History, "History")].into_iter().enumerate() {
                let count = self.model.ideas.values().filter(|v| group == All || workflow::status(v).group == group).count();
                let (symbol, color) = match group {
                    All => (Icon::Flow, ACCENT),
                    Attention => (Icon::Alert, WARN),
                    Active => (Icon::Play, BLUE),
                    History => (Icon::Clock, MUTED),
                };
                let wide = self.nav.window_width >= 980.;
                let selected = filter == group;
                let control = div().id(("filter", i as u64)).flex().items_center().gap_2()
                    .rounded_md().cursor_pointer().border_1()
                    .bg(rgb(if selected { SELECTED } else { PANEL }))
                    .border_color(rgb(if selected { ACCENT } else { BORDER }))
                    .hover(|d| d.border_color(rgb(ACCENT)))
                    .when(wide, |d| d.flex_1().min_w(px(174.)).p_3().child(symbol.draw(color, 17.)))
                    .when(!wide, |d| d.px_2().py_2())
                    .child(div().text_xs().text_color(rgb(if selected { TEXT } else { MUTED })).child(name))
                    .when(wide, |d| d.child(div().flex_1()))
                    .child(div().when(wide, |d| d.text_lg()).when(!wide, |d| d.text_xs())
                        .font_weight(gpui::FontWeight::BOLD).text_color(rgb(color)).child(count.to_string()));
                filters = filters.child(control
                    .on_click(cx.listener(move |this, _, _, cx| { this.nav.filter = group; cx.notify(); })));
            }
            list = list.child(filters);
        }
        if !preview {
            if let Some(shared)=self.shared_workflows(cx) {
                list=list.child(shared);
                if runs.is_empty(){return list;}
            }
        }
        if runs.is_empty() {
            return list.child(card().child(hint(if self.model.ideas.is_empty() {
                "No workflows yet. Start a request from Home to follow its progress here."
            } else { "No workflows match this filter." })));
        }
        if !preview && runs.iter().any(|(_, _, s)| s.retry) {
            list = list.child(hint("Retry runs failed tasks and their blocked dependents. Completed work is preserved."));
        }
        let limit = if preview { 3 } else { runs.len() };
        list.children(runs.into_iter().take(limit).map(|(id, v, s)| self.run_row(id, v, s, cx)))
    }

    pub(super) fn workflow_header(&mut self, cx: &mut Context<Self>) -> impl IntoElement {
        let selected=self.model.selected_idea.clone(); let Some(id) = selected.as_ref() else {
            return self.workflows(false, cx);
        };
        let Some(v) = self.model.ideas.get(id) else { return self.workflows(false, cx) };
        let mut out = div().flex().flex_col().gap_2().child(self.run_row(id, v, workflow::status(v), cx));
        if v.nodes.iter().any(|n|n.status==TaskStatus::Failed) {
            if let Some((owner,plan))=self.backend.studio().and_then(|s|s.db.propose_reconciliation(id).ok().flatten().map(|p|(s,p))){
                let idea=id.to_owned();
                out=out.child(hint(format!("{} Affected tasks · {}",plan.explanation,plan.changed.join(", "))))
                   .child(button("accept-handoff-revision","Accept revised handoff",ACCENT).on_click(cx.listener(move|this,_,_,cx|{
                       if !this.backend.studio().is_some_and(|s|std::sync::Arc::ptr_eq(&s,&owner)){return}
                       match owner.db.accept_reconciliation(&idea,&plan.revision){
                           Ok(())=>this.backend.log(studio_core::events::Level::Info,"planning","Revised handoff saved. Retry unfinished work when ready."),
                           Err(e)=>this.backend.log(studio_core::events::Level::Warn,"planning",format!("Card changed. {e}")),
                       }
                       this.refresh_lists();cx.notify();
                   })));
            }
        }
        if v.nodes.iter().any(|n| matches!(n.status, TaskStatus::Pending | TaskStatus::Failed))
            && !v.nodes.iter().any(|n| n.status == TaskStatus::Running)
        {
            if let Some((owner, (revision, assignments))) = self.backend.studio().and_then(|s| {
                s.db.legacy_asset_owners(id).ok().flatten().map(|review| (s, review))
            }) {
                let idea = id.to_owned();
                out = out.child(hint(format!("Existing submission assignments · {assignments}")))
                    .child(hint("Confirming these owners lets queued work resume. Each asset still requires its own review."))
                    .child(button("confirm-asset-owners", "Confirm existing asset owners", ACCENT)
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if !this.backend.studio().is_some_and(|s| std::sync::Arc::ptr_eq(&s, &owner)) {
                                return;
                            }
                            match owner.db.confirm_legacy_asset_owners(&idea, &revision) {
                                Ok(()) => this.backend.log(studio_core::events::Level::Info, "planning",
                                    "Asset owners confirmed. Completed work is unchanged."),
                                Err(e) => this.backend.log(studio_core::events::Level::Warn, "planning",
                                    format!("Review the current assignments again. {e}")),
                            }
                            this.refresh_lists();
                            cx.notify();
                        })));
            }
        }
        if v.impact_v2.0>0 {
            out=out.child(div().child(format!("{} directly waiting · {} with no other known dependency · {} total downstream",v.impact_v2.0,v.impact_v2.1,v.impact_v2.2)));
        }
        if v.nodes.iter().any(|n| matches!(n.status,TaskStatus::Failed | TaskStatus::Pending | TaskStatus::Running)) {
            if let Some(tasks) = self.backend.studio().and_then(|s| s.db.tasks(id).ok()) {
                for (task, _, summary) in tasks.iter().filter(|(n, _, text)| n.status == TaskStatus::Failed ||
                    (n.status==TaskStatus::Pending && text.as_deref().is_some_and(|s|s.contains("Automatic retry"))) ||
                    (n.status==TaskStatus::Running && text.as_deref().is_some_and(|s|s.starts_with("Diagnosing failure")))) {
                    let reason = summary.as_deref().map(str::trim).filter(|s| !s.is_empty())
                        .unwrap_or("Open Activity for the last agent or setup error.");
                    let mut affected=std::collections::BTreeSet::from([task.id.clone()]);
                    loop {
                        let old=affected.len();
                        for (n,_,_) in &tasks {
                            if n.status!=TaskStatus::Done && n.deps.iter().any(|d|affected.contains(d)){affected.insert(n.id.clone());}
                        }
                        if old==affected.len(){break}
                    }
                    affected.remove(&task.id);
                    let label=match task.status {TaskStatus::Pending=>"Waiting to retry", TaskStatus::Running=>"Diagnosing", _=>"Why this stopped"};
                    let mut report=card().child(title(format!("{label} · {}", task.title)))
                        .child(hint(format!("{} · {} · {} recorded failures",task.id,task.role.display_name(),task.attempts)))
                        .child(div().text_sm().text_color(rgb(TEXT)).child(reason.to_owned()));
                    if !affected.is_empty(){report=report.child(hint(format!("Affected tasks · {}",affected.into_iter().collect::<Vec<_>>().join(", "))));}
                    if task.status==TaskStatus::Failed && workflow::status(v).retry
                        && tasks.iter().filter(|(n,_,_)| n.status==TaskStatus::Failed).nth(1).is_some() {
                        if let Some((owner,plan)) = self.backend.studio().and_then(|s|
                            s.db.branch_retry_plan(id,&task.id).ok().flatten().map(|p|(s,p))) {
                            let idea=id.clone();
                            let root=task.id.clone();
                            let revision=plan.revision;
                            report=report.child(hint(format!("Will retry only · {}",plan.tasks.join(", "))))
                                .child(button(SharedString::from(format!("retry-only-{id}-{}",task.id)), "Retry this branch", ACCENT)
                                    .on_click(cx.listener(move |this,_,_,cx| {
                                        if !this.backend.studio().is_some_and(|s|std::sync::Arc::ptr_eq(&s,&owner)){return}
                                        this.backend.spawn("retry",owner.clone().retry_branch(idea.clone(),root.clone(),revision.clone()));
                                        cx.notify();
                                    })));
                        }
                    }
                    out=out.child(report);
                }
            }
        }
        if !v.nodes.is_empty() {
            let quick = v.quick;
            if let Some(studio) = self.backend.studio().filter(|s|self.workspace_ui.owns_draft(s)) {
                let Ok(mut rows) = studio.db.tasks(id) else {
                    return out.child(hint("The saved task list is unavailable. Reopen the workflow to check it."));
                };
                let Some(view) = tasks::View::new(&studio, id, rows.iter().map(|(n,_,_)| n.clone()).collect()) else {
                    return out.child(hint("The saved task graph is empty or inconsistent. Review the blueprint before proceeding."));
                };
                out = out.child(div().flex().flex_wrap().gap_2()
                    .child(view.graph_toggle(self.nav.show_graph, cx))
                    .child(command("activity", "Open activity", palette::Cmd::Tab(Tab::Activity), cx)));
                if self.nav.show_graph { out = out.child(self.dag_view(Some(&view), cx)); }
                out = out.child(view.inspect_panel(self, &rows, quick, cx));
                let unresolved=studio.db.meta_prefixed(&format!("effect-v1:{id}:")).map(|records|
                    records.iter().filter(|(_,value)|!serde_json::from_str::<serde_json::Value>(value).is_ok_and(|r|r["state"]=="confirmed")).count());
                match unresolved {
                    Ok(0)=>{},
                    Ok(count)=>out=out.child(card().child(title("Waiting for provider confirmation"))
                        .child(hint(format!("{count} unconfirmed request(s). Check the provider’s history before requesting more output. Cancelling a workflow may leave a charge.")))),
                    Err(_)=>out=out.child(hint("Provider receipts unavailable. Verify previous requests before retrying.")),
                }
                let decisions=studio.db.decisions(id).unwrap_or_default();
                let schedule=studio_core::dag::Dag::from_nodes(rows.iter().map(|(n,_,_)|n.clone()).collect()).ok().map(|g|studio.simulate_workflow(&g));
                if let Some(s)=&schedule {
                    if !s.path.is_empty() {
                        out=out.child(hint(format!("Longest remaining path · {}",s.path.join(" → "))));
                    }
                    if let Some([p10,p50,p90])=s.forecast_minutes {
                        out=out.child(hint(format!("Estimated work · {p50} min ({p10}–{p90} min) · excludes queues and approvals")));
                    }
                    if self.nav.show_graph{
                        if let Ok(effect)=studio.db.project_impact(id){
                            if !effect.workflows.is_empty(){
                                out=out.child(hint(format!("{} other workflows depend on this work",effect.workflows.len())));
                            }
                            if !effect.cycle.is_empty(){
                                out=out.child(hint(format!("Dependency cycle · {}",effect.cycle.join(" · "))));
                            }
                        }
                        out=out.child(hint(format!("{} stages · up to {} parallel tasks · {} of {} links shown · {} possible file conflicts",s.longest,s.peak,s.visible,s.edges,s.conflicts.len())));
                    }
                }
                let flags=studio.db.meta_prefixed(&format!("mags-pause:{id}/")).unwrap_or_default();
                let draining=studio.db.meta_prefixed(&format!("mags-drain:{id}/")).unwrap_or_default();
                let finished=rows.iter().filter(|(n,_,_)|n.status==TaskStatus::Done).map(|(n,_,_)|n.id.clone()).collect::<std::collections::HashSet<_>>();
                let quota=match studio.gate.status(){
                    studio_core::resilience::GateStatus::Paused{until_ms,..} if until_ms!=i64::MAX=>Some(until_ms.to_string()),
                    _=>None
                };
                rows.sort_by_key(|(n,_,_)| tasks::priority(n.status));
                for (n,_,summary) in rows {
                    let expanded = view.active(self, &n.id);
                    let paused=flags.iter().any(|(k,_)|k==&format!("mags-pause:{id}/{}",n.id));
                    let stopping=draining.iter().any(|(k,_)|k==&format!("mags-drain:{id}/{}",n.id));
                    let receipt=if expanded && n.status==TaskStatus::Done{studio.task_evidence(id,&n.id).ok().flatten()}else{None};
                    let unmet=n.deps.iter().filter(|k|!finished.contains(*k)).cloned().collect::<Vec<_>>();
                    let label=if stopping {"Pausing".to_owned()}else if paused{"Paused".into()}else{match n.status{
                        TaskStatus::Running if quota.is_some() && studio.db.meta_get(&format!("codex-task-wait-v1:{id}:{}",n.id)).ok().flatten()==quota=>"Waiting for Codex · resumes automatically".into(),
                        TaskStatus::Running=>"Working".into(),TaskStatus::Done=>"Completed".into(),
                        TaskStatus::AwaitingReview=>"Needs you · review".into(),TaskStatus::Failed=>"Needs you · failed".into(),
                        TaskStatus::Pending|TaskStatus::Ready if !unmet.is_empty()=>format!("Waiting for {}",unmet.join(", ")),
                        TaskStatus::Pending|TaskStatus::Ready=>"Queued".into(),_=>format!("{:?}",n.status)
                    }};
                    let label = format!("{}  {}  ·  {label}", if expanded {"⌄"} else {"›"}, n.title);
                    let mut row = div().flex().items_center().gap_2()
                        .child(div().flex_1().child(view.summary(&n.id, label, expanded, cx)));
                    if paused || matches!(n.status,TaskStatus::Running|TaskStatus::Ready|TaskStatus::Pending) {
                        let (idea,task)=(id.clone(),n.id.clone());
                        let painted = view.clone();
                        row=row.child(button(SharedString::from(format!("hold-{id}-{}",n.id)),if paused {"Resume task"}else{"Pause task"},ACCENT)
                            .on_click(cx.listener(move|this,_,w,cx|{
                                if let Some(s)=painted.can_pause(this,w).filter(|s|
                                    s.db.manually_paused(&idea, Some(&task)).ok()==Some(paused)) {
                                    this.backend.spawn("task",s.set_paused(idea.clone(),Some(task.clone()),!paused));
                                }
                                cx.notify();
                            })));
                    }
                    let mut block=card().child(row);
                    if !paused && !stopping {
                        if let Some(reason)=decisions.get(&n.id){block=block.child(hint(reason.clone()));}
                    }
                    if expanded {
                        if let Some(lines)=receipt{
                            block=block.child(title("Recorded evidence"));
                            for line in lines {block=block.child(hint(line));}
                        } else if n.status == TaskStatus::Done {
                            block = block.child(hint("No readable output receipt. Completion alone does not verify the files."));
                        }
                        if let Some(stats)=&schedule{
                            block=block.child(hint(format!("{} · {} downstream tasks",studio_core::coordination::admission::pool(&n),stats.impacted.get(&n.id).copied().unwrap_or_default())));
                        }
                        let previous=n.attempts>0 && matches!(n.status,TaskStatus::Pending|TaskStatus::Ready|TaskStatus::Running)
                            && summary.as_deref().is_some_and(|v|!v.trim().is_empty() && !v.starts_with("Diagnosing failure") && !v.contains("Automatic retry"));
                        let result=summary.filter(|v|!v.trim().is_empty()).unwrap_or_else(||match n.status {
                            TaskStatus::Cancelled=>"Cancelled before completion.",TaskStatus::Paused=>"Paused. No result recorded yet.",
                            TaskStatus::Done|TaskStatus::Failed=>"No summary was saved for this task.",_=>"No result recorded yet."
                        }.into());
                        block=block.child(hint(format!("{} · {} · Recorded failures {} · Depends on {}",n.id,n.role.display_name(),n.attempts,if n.deps.is_empty(){"none".into()}else{n.deps.join(", ")})))
                            .child(n.detail);
                        let adopted = if n.status == TaskStatus::Done {
                            studio.adopted_task_summary(id, &n.id)
                        } else { Ok(None) };
                        let heading = match adopted {
                            Ok(Some(report)) => {
                                block = block.child(title("Accepted repair")).child(report);
                                "Before repair"
                            }
                            Err(_) => {
                                block = block.child(hint("The accepted repair report could not be verified."));
                                "Original attempt"
                            }
                            Ok(None) => match n.status {
                                TaskStatus::Done => "Completion summary",
                                TaskStatus::Failed => "Failure details",
                                _ if previous => "Previous attempt",
                                _ => "Latest result",
                            },
                        };
                        block=block.child(title(heading)).child(result);
                        for cp in self.checkpoints.iter().filter(|c|c.idea_id==*id && c.task_id==n.id).take(8) {
                            block=block.child(hint(format!("{} · {}",cp.label,cp.commit_oid.chars().take(10).collect::<String>())));
                        }
                    }
                    out=out.child(block);
                }
            } else if self.nav.show_graph {
                out = out.child(self.dag_view(None, cx));
            }
        }
        out
    }
}
