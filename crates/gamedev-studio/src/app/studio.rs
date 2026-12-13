//! Project controls, request composer and workflow views.
use super::*;
use workflow::Filter as RunFilter;

fn card() -> gpui::Div {
    div().flex().flex_col().gap_2().p_3().rounded_lg().bg(rgb(PANEL)).border_1().border_color(rgb(BORDER))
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

impl StudioApp {
    pub(super) fn top_bar(&mut self, cx: &mut Context<Self>) -> impl IntoElement {
        use palette::Cmd;
        let project = self.workspace_switcher(cx);
        let open = self.backend.studio().is_some();
        let wide = self.nav.window_width >= 960.;
        let paused = self.model.paused_until_ms.is_some();
        div().flex().flex_none().items_center().flex_wrap().gap_2().px_3().py_2()
            .bg(rgb(PANEL)).border_b_1().border_color(rgb(BORDER))
            .child(div().text_base().font_weight(gpui::FontWeight::BOLD).text_color(rgb(ACCENT)).child("MAGS"))
            .child(project)
            .child(button("search-tools", format!("Search   {}+K", palette::MOD_LABEL), MUTED)
                .on_click(cx.listener(|this, _, window, cx| this.open_palette(window, cx))))
            .child(div().flex_1())
            .when(open && wide, |d| d.child(command("open-unity", "Open Unity", Cmd::OpenUnity, cx))
                .child(command("build", "Build", Cmd::Build, cx))
                .when(self.model.build_output.is_some(), |d| d.child(command("run-game", "Run", Cmd::RunGame, cx))))
            .when_some(self.model.paused_until_ms.filter(|_| open && wide), |d, until| {
                let remaining = ((until - studio_core::db::now_ms()) / 1000).max(0);
                let reason = if until == i64::MAX { "Paused".to_owned() } else { format!("Resumes in {}m {:02}s", remaining / 60, remaining % 60) };
                d.child(chip(reason, WARN))
            })
            .when(open, |d| d.child(button("pause", if paused { "Resume" } else { "Pause all" }, if paused { WARN } else { MUTED })
                .on_click(cx.listener(move |this, _, _, cx| this.run_cmd(if paused { Cmd::ResumeAll } else { Cmd::PauseAll }, cx)))))
            .when(open && self.tab != Tab::Home, |d| d.child(primary("new-request", "+ Request", ACCENT)
                .on_click(cx.listener(|this, _, window, cx| {
                    this.go_tab(Tab::Home);
                    window.focus(&this.prompt.read(cx).focus_handle(), cx);
                    cx.notify();
                }))))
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
        let mut form = card().child(title("What do you want to build?"))
            .child(self.prompt.clone());
        if !self.attachments.is_empty() {
            form = form.child(div().flex().flex_wrap().gap_1().children(self.attachments.iter().enumerate().map(|(i, path)| {
                let file = path.file_name().unwrap_or_default().to_string_lossy().into_owned();
                let path = path.clone();
                button(("ref", i as u64), format!("{file}  ×"), ACCENT).on_click(cx.listener(move |this, _, _, cx| {
                    this.attachments.retain(|p| *p != path);
                    cx.notify();
                }))
            })));
        }
        form.child(div().flex().flex_wrap().items_center().gap_2()
            .child(primary("send", "Start request", ACCENT).on_click(cx.listener(|this, _, _, cx| this.run_cmd(Cmd::Send, cx))))
            .when(self.attachments.is_empty(), |d| d.child(command("quick", "Quick edit", Cmd::QuickEdit, cx)))
            .child(command("queue", "Save to backlog", Cmd::Enqueue, cx))
            .child(div().flex_1()).child(mic))
            .child(hint(if self.attachments.is_empty() {
                "Enter to start  ·  Shift+Enter for a new line  ·  Drop images for reference  ·  Quick edit skips planning"
            } else { "Images are included with your request. Click a filename to remove it." }))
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
            .child(command("ap", if self.backend.config().autopilot.enabled { "Autopilot on" } else { "Autopilot off" }, Cmd::Tab(Tab::Backlog), cx))
    }

    fn run_row(&self, id: &str, v: &crate::state::IdeaView, status: workflow::Status, cx: &mut Context<Self>) -> gpui::Div {
        let color = match status.group {
            RunFilter::Attention if status.retry => ERR,
            RunFilter::Attention => WARN,
            RunFilter::History => MUTED,
            _ => ACCENT,
        };
        let (done, running, total) = self.model.status_counts(id);
        let task = v.nodes.iter().find(|n| n.status == TaskStatus::Failed);
        let mut detail = id.to_owned();
        if total > 0 { detail.push_str(&format!("   ·   {done} of {total} done")); }
        if running > 0 { detail.push_str(&format!("   ·   {running} running")); }
        let target = id.to_owned();
        let summary = div().id(SharedString::from(format!("open-{id}")))
            .flex_1().min_w(px(214.)).flex().flex_col().gap_1().cursor_pointer()
            .hover(|d| d.text_color(rgb(ACCENT)))
            .child(div().flex().items_center().flex_wrap().gap_2()
                .child(chip(status.label, color))
                .child(div().text_sm().font_weight(gpui::FontWeight::SEMIBOLD).child(if v.title.is_empty() { id.to_owned() } else { v.title.clone() })))
            .child(hint(detail))
            .when(total > 0, |d| d.child(div().h(px(4.)).w(px(180.)).rounded_sm().bg(rgb(BORDER))
                .child(div().h(px(4.)).rounded_sm().bg(rgb(if done == total { OK } else { ACCENT })).w(gpui::relative(done as f32 / total as f32)))))
            .when_some(task.filter(|_| status.group == RunFilter::Attention), |d, task|
                d.child(div().text_xs().text_color(rgb(ERR)).child(format!("{} · {}", task.role.display_name(), task.title))))
            .on_click(cx.listener(move |this, _, _, cx| {
                this.model.selected_idea = Some(target.clone());
                this.nav.show_graph = false;
                this.go_tab(Tab::Blueprint);
                cx.notify();
            }));
        let retry_id = id.to_owned();
        let open_id = id.to_owned();
        let mut row = div().flex().items_center().gap_3().p_3().bg(rgb(PANEL)).rounded_md().border_1().border_color(rgb(BORDER));
        if self.nav.window_width < 800. { row = row.flex_wrap(); }
        row.child(summary).child(div().flex().items_center().flex_wrap().gap_2()
            .when(status.retry, |d| d.child(button(SharedString::from(format!("retry-{id}")), "Retry failed tasks", WARN)
                .on_click(cx.listener(move |this, _, _, cx| {
                    if let Some(studio) = this.backend.studio() {
                        this.backend.spawn("retry", studio.retry_failed(retry_id.clone()));
                    }
                    cx.notify();
                }))))
            .when(v.nodes.iter().any(|n| n.status == TaskStatus::AwaitingReview), |d| {
                d.child(button(SharedString::from(format!("review-{id}")), "Review", ACCENT)
                    .on_click(cx.listener(|this, _, _, cx| { this.go_tab(Tab::Review); cx.notify(); })))
            })
            .when(self.tab != Tab::Blueprint, |d| d.child(button(SharedString::from(format!("detail-{id}")), "Open  ›", ACCENT)
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.model.selected_idea = Some(open_id.clone());
                    this.nav.show_graph = false;
                    this.go_tab(Tab::Blueprint);
                    cx.notify();
                })))))
    }

    pub(super) fn workflows(&self, preview: bool, cx: &mut Context<Self>) -> gpui::Div {
        use RunFilter::*;
        let filter = if preview { All } else { self.nav.filter };
        let runs = workflow::ordered(self.model.ideas.iter(), filter);
        let mut list = div().flex().flex_col().gap_2();
        if preview {
            list = list.child(div().flex().items_center().gap_2().child(title("Workflows"))
                .child(div().flex_1()).child(button("view-all", format!("View all ({})", runs.len()), ACCENT)
                .on_click(cx.listener(|this, _, _, cx| {
                    this.nav.filter = All;
                    this.go_tab(Tab::Workflows);
                    cx.notify();
                }))));
        } else {
            if !self.model.ideation.is_empty() {
                list = list.child(command("replies", "View ideation replies and pitches", palette::Cmd::Tab(Tab::Pitches), cx));
            }
            let mut filters = div().flex().flex_wrap().gap_2();
            for (i, (group, name)) in [(All, "All"), (Attention, "Needs attention"), (Active, "In progress"), (History, "History")].into_iter().enumerate() {
                let count = self.model.ideas.values().filter(|v| group == All || workflow::status(v).group == group).count();
                filters = filters.child(button(("filter", i as u64), format!("{name}  {count}"), if filter == group { ACCENT } else { MUTED })
                    .on_click(cx.listener(move |this, _, _, cx| { this.nav.filter = group; cx.notify(); })));
            }
            list = list.child(filters);
        }
        if runs.is_empty() {
            return list.child(card().child(hint(if self.model.ideas.is_empty() {
                "No workflows yet. Start a request from Home to follow its progress here."
            } else { "No workflows match this filter." })));
        }
        if !preview && runs.iter().any(|(_, _, s)| s.retry) {
            list = list.child(hint("Retry restarts failed tasks and their blocked dependents. Completed tasks stay intact."));
        }
        let limit = if preview { 3 } else { runs.len() };
        list.children(runs.into_iter().take(limit).map(|(id, v, s)| self.run_row(id, v, s, cx)))
    }

    pub(super) fn workflow_header(&mut self, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(id) = self.model.selected_idea.as_ref() else {
            return self.workflows(false, cx);
        };
        let Some(v) = self.model.ideas.get(id) else { return self.workflows(false, cx) };
        let mut out = div().flex().flex_col().gap_2().child(self.run_row(id, v, workflow::status(v), cx));
        if !v.nodes.is_empty() {
            out = out.child(div().flex().flex_wrap().gap_2()
                .child(button("graph-toggle", if self.nav.show_graph { "Hide dependencies" } else { "Show dependencies" }, ACCENT)
                    .on_click(cx.listener(|this, _, _, cx| { this.nav.show_graph = !this.nav.show_graph; cx.notify(); })))
                .child(command("activity", "Open activity", palette::Cmd::Tab(Tab::Activity), cx)));
            if self.nav.show_graph { out = out.child(self.dag_view(cx)); }
        }
        out
    }
}
