//! Access inspection is independent of the tool's local previews and of
//! Add to draft. Selecting a role here does not assign a task or change policy.
use super::access::{inspect, AccessClick, Facts, Status};
use super::*;
use studio_core::{ai_playtest, roles::ALL_ROLES, Role};

pub(super) fn facts(app: &StudioApp) -> Facts {
    // Only read in-memory state from the current workspace owner. Do not
    // rescan Setup, query the vault, hit disk or connect to an Editor here.
    let Some(studio) = app
        .backend
        .studio()
        .filter(|s| app.editor.lab.is_none() && app.workspace_ui.owns_draft(s))
    else {
        return Facts::default();
    };
    let root = &studio.paths.root;
    let config = studio.config();
    let peer = app.editor.peer.as_ref().filter(|p| {
        app.editor.connected
            && &p.project == root
            && app.editor.link.as_ref().is_some_and(|l| &l.root == root)
    });
    Facts {
        project: true,
        attached: peer.is_some(),
        screenshot: peer.is_some_and(|p| p.screenshot),
        library_online: config.asset_library.online,
        eval_cli: config.unity.eval_cli.is_some_and(|cmd| !cmd.is_empty()),
        batch: config.unity.allow_batch,
        qa_playtest: ai_playtest::running_in(root),
        paused: studio.budget.global_reason().is_some(),
        auto_accept: studio.auto_accept_tools(),
        setup: app.toolchain.as_ref().map(|s| s.core_ready()),
        blender: app
            .toolchain
            .as_ref()
            .and_then(|s| s.get("blender"))
            .map(|b| b.is_ready()),
    }
}

impl Form {
    pub(super) fn access_click(&self, app: &StudioApp) -> AccessClick {
        AccessClick::new(
            &app.nav.workflow_controls,
            &app.editor.dock.visit_token,
            &self.access_controls,
        )
    }

    pub(super) fn access_current<'a>(
        app: &'a StudioApp,
        key: &Weak<()>,
        click: &AccessClick,
    ) -> Option<&'a Self> {
        let form = Self::current(app, key)?;
        (app.editor_visible()
            && app.editor_unobstructed()
            && app.editor.dock.context == tool_dock::ContextTab::Inputs
            // Locate can return to the original tool without using the
            // Settings shortcut. Self::current already requires that tool's
            // open detail. A dormant return link must not block a fresh click.
            && click.matches(
                &app.nav.workflow_controls,
                &app.editor.dock.visit_token,
                &form.access_controls,
            )
            && app.backend.studio().is_none_or(|s| {
                app.workspace_ui.owns_draft(&s)
                    && app
                        .backend
                        .engines
                        .active()
                        .is_some_and(|active| Arc::ptr_eq(&s, &active))
            }))
        .then_some(form)
    }

    pub(super) fn access_button(
        &self,
        app: &StudioApp,
        cx: &Context<StudioApp>,
    ) -> impl IntoElement {
        let click = self.access_click(app);
        let grants: Vec<_> = ALL_ROLES
            .into_iter()
            .filter(|r| r.may_call(self.scope.tool))
            .collect();
        let open = self.access_role;
        let next = if open.is_none() {
            grants.first().copied().or(Some(Role::Orchestrator))
        } else {
            None
        };
        let key = Arc::downgrade(&self.key);
        let caption = if open.is_some() {
            "Hide access".to_owned()
        } else {
            format!("Access {}/8", grants.len())
        };
        let toggle = button("tool-access", caption, MUTED);
        #[cfg(debug_assertions)]
        let toggle = favorite_check::access::target("access-toggle", toggle, cx);
        toggle
            .tooltip(crate::app::perf::tip(
                "Inspect all eight role grants, action limits and setup requirements",
            ))
            .on_click(cx.listener(move |app, _, w, cx| {
                if Self::access_current(app, &key, &click).is_some_and(|f| f.access_role == open) {
                    if let Some(f) = app.editor.tool_form.as_mut() {
                        f.access_visit = None;
                        f.access_role = next;
                        f.access_controls = Arc::new(());
                    }
                    w.focus(&app.pane_focus(w), cx);
                    cx.notify();
                }
            }))
    }

    pub(super) fn access_arguments(&self, cx: &Context<StudioApp>) -> Value {
        // Only these contract selectors affect the preflight. Never include
        // prompts, filenames, provider tokens or arbitrary JSON in the report.
        let mut args = json!({});
        for entry in &self.fields {
            if matches!(
                entry.name,
                "action" | "source" | "type" | "kind" | "purpose" | "alignment" | "save" | "dryRun"
            ) {
                if let Ok(Some(value)) = self.read(entry, cx) {
                    args[entry.name] = value;
                }
            }
        }
        args
    }

    pub(super) fn access_panel(
        &self,
        selected: Role,
        spec: &Schema,
        app: &StudioApp,
        cx: &Context<StudioApp>,
    ) -> Div {
        let environment = facts(app);
        let args = self.access_arguments(cx);
        let mut roles = row().gap_1().flex_wrap();
        for (index, role) in ALL_ROLES.into_iter().enumerate() {
            let check = inspect(spec.id, spec.roles, role, &args, environment);
            let sign = if !check.grant {
                "×"
            } else if matches!(check.status, Status::Restricted | Status::Mismatch) {
                "!"
            } else {
                "+"
            };
            let key = Arc::downgrade(&self.key);
            let click = self.access_click(app);
            let control = button(
                ("tool-role", index),
                format!("{sign} {}", role.badge()),
                if selected == role { ACCENT } else { MUTED },
            );
            #[cfg(debug_assertions)]
            let control = favorite_check::access::target(role.dir(), control, cx);
            roles = roles.child(
                control
                    .tooltip(crate::app::perf::tip(format!(
                        "{} · {}",
                        role.display_name(),
                        check.reason
                    )))
                    .on_click(cx.listener(move |app, _, w, cx| {
                        if Self::access_current(app, &key, &click)
                            .is_some_and(|f| f.access_role == Some(selected))
                        {
                            if let Some(f) = app.editor.tool_form.as_mut() {
                                f.access_visit = None;
                                f.access_role = Some(role);
                                f.access_controls = Arc::new(());
                            }
                            w.focus(&app.pane_focus(w), cx);
                            cx.notify();
                        }
                    })),
            );
        }
        let check = inspect(spec.id, spec.roles, selected, &args, environment);
        let scope = if selected.needs_worktree() {
            "Role worktree"
        } else {
            "Project context"
        };
        let mode = if !environment.project {
            "Approval mode unavailable"
        } else if environment.auto_accept {
            "Tool auto-approval on"
        } else {
            "Manual tool approval"
        };
        let input = self.payload(cx).err();
        let reason = check.reason;
        #[cfg(debug_assertions)]
        let reason = if favorite_check::access::enabled() {
            favorite_check::access::target(
                check.status.label(),
                div().id("access-explanation").child(reason),
                cx,
            )
            .into_any_element()
        } else {
            reason.into_any_element()
        };
        col()
            .min_w_0()
            .flex_none()
            .gap_1()
            .rounded_md()
            .p_2()
            .bg(rgb(0x10141b))
            .child(label(
                "Inspect only   ·   + Grant    ! Restricted    × No grant",
            ))
            .child(roles)
            .child(
                div()
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(rgb(if matches!(check.status, Status::Conditional) {
                        OK
                    } else {
                        WARN
                    }))
                    .child(format!(
                        "{}  ·  {}",
                        selected.display_name(),
                        check.status.label()
                    )),
            )
            .child(reason)
            .child(label(check.need.label()))
            .when_some(input, |p, why| {
                p.child(label(format!("Inputs incomplete · {why}")))
            })
            .child(label(format!("{scope}  ·  {mode}")))
            .when_some(check.help, |panel, help| {
                panel.child(self.settings_link(help, check, selected, app, cx))
            })
            .child(label(
                "The router assigns roles. File rules, budgets and review gates still apply.",
            ))
    }

    #[cfg(debug_assertions)]
    pub(in crate::app::editor) fn access_receipt(
        &self,
        owner: &mut Option<Weak<()>>,
        app: &StudioApp,
        visiting: bool,
        cx: &Context<StudioApp>,
    ) -> Result<Value> {
        let id = owner.get_or_insert_with(|| Arc::downgrade(&self.key));
        let active = if visiting {
            self.access_visit.as_ref().is_some_and(|v| {
                v.help == access::Help::Runtime
                    && v.matches(self.access_role, &self.key, &app.editor.dock.visit_token)
                    && self.scope.same_project(app)
                    && id.ptr_eq(&Arc::downgrade(&self.key))
            })
        } else {
            Self::current(app, id).is_some() && self.access_visit.is_none()
        };
        ensure!(
            active && self.scope.tool == "ability_design" && self.sound.is_none(),
            "form owner changed"
        );
        let args = match self.payload(cx).as_deref() {
            Ok(r#"{"action":"template"}"#) => json!({"action":"template"}),
            Err(message) if message == "Provide toml or set"
                && self.access_arguments(cx) == json!({"action":"save"})
                && self.fields.iter().filter(|f| f.name != "action")
                    .all(|f| self.read(f, cx) == Ok(None)) => json!({"action":"save"}),
            _ => anyhow::bail!("unexpected or composing form"),
        };
        let spec = schema(self.scope.tab, self.scope.tool)
            .ok_or_else(|| anyhow::anyhow!("missing schema"))?;
        let access = self.access_role.map(|role| {
            let report = inspect(spec.id, spec.roles, role, &args, facts(app));
            json!({"role":role.dir(), "grant":report.grant, "status":report.status.label(),
                   "reason":report.reason, "worktree":role.needs_worktree()})
        });
        let comparison = self.comparison_state(cx);
        ensure!(
            self.shown.is_some() == comparison.is_some()
                && self.combat.is_some() == comparison.is_some(),
            "stale comparison"
        );
        Ok(json!({"action":args["action"], "access":access, "preview":comparison}))
    }
}
