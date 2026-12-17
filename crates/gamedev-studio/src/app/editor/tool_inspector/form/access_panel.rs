//! Access inspection is independent of the tool's local previews and of
//! Add to draft. Selecting a role here does not assign a task or change policy.
use super::access::{inspect, Facts, Status};
use super::*;
use studio_core::{ai_playtest, roles::ALL_ROLES, Role};

fn facts(app: &StudioApp) -> Facts {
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
    pub(super) fn access_button(&self, cx: &Context<StudioApp>) -> impl IntoElement {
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
        button("tool-access", caption, MUTED)
            .tooltip(crate::app::perf::tip(
                "Inspect all eight role grants, action limits and setup requirements",
            ))
            .on_click(cx.listener(move |app, _, w, cx| {
                if Self::current(app, &key).is_some_and(|f| f.access_role == open) {
                    if let Some(f) = app.editor.tool_form.as_mut() {
                        f.access_role = next;
                    }
                    w.focus(&app.pane_focus(w), cx);
                    cx.notify();
                }
            }))
    }

    pub(super) fn access_panel(
        &self,
        selected: Role,
        spec: &Schema,
        app: &StudioApp,
        cx: &Context<StudioApp>,
    ) -> Div {
        let environment = facts(app);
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
            roles = roles.child(
                button(
                    ("tool-role", index),
                    format!("{sign} {}", role.badge()),
                    if selected == role { ACCENT } else { MUTED },
                )
                .tooltip(crate::app::perf::tip(format!(
                    "{} · {}",
                    role.display_name(),
                    check.reason
                )))
                .on_click(cx.listener(move |app, _, w, cx| {
                    if Self::current(app, &key).is_some_and(|f| f.access_role == Some(selected)) {
                        if let Some(f) = app.editor.tool_form.as_mut() {
                            f.access_role = Some(role);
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
            .child(check.reason)
            .child(label(check.need.label()))
            .when_some(input, |p, why| {
                p.child(label(format!("Inputs incomplete · {why}")))
            })
            .child(label(format!("{scope}  ·  {mode}")))
            .child(label(
                "The router assigns roles. File rules, budgets and review gates still apply.",
            ))
    }
}
