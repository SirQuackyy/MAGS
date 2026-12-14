//! First-run Setup: an ordered checklist of everything the studio needs, what
//! you must provide, where to get it, exact file locations, and one-click
//! actions — plus New Game Project / Initialize existing project.

use super::{StudioApp, Tab};
use crate::widgets::{button, chip, dot, primary, section, theme::*};
use gpui::{div, prelude::*, rgb, Context, PathPromptOptions, SharedString};
use std::path::PathBuf;
use studio_core::codex::protocol::{AccountState, WindowsSandboxReadiness};
use studio_core::events::Level;
use toolchain_manager::{SetupAction, ToolStatus};

fn status_color(s: &ToolStatus) -> u32 {
    match s {
        ToolStatus::Ready => OK,
        ToolStatus::Missing => ERR,
        ToolStatus::NeedsManualStep(_) => WARN,
        ToolStatus::Unknown => MUTED,
    }
}

impl StudioApp {
    fn run_setup_action(&mut self, action: SetupAction, cx: &mut Context<Self>) {
        match action {
            SetupAction::Install(r) | SetupAction::EnableBlenderAddon(r) => self.backend.run_install(r),
            SetupAction::CodexSignIn => self.backend.codex_sign_in(),
            SetupAction::CodexWindowsSandbox => self.backend.codex_setup_sandbox(false),
            SetupAction::InstallUnityEditor { hub, version, modules } => {
                let mods: Vec<&str> = modules.iter().map(String::as_str).collect();
                self.backend.run_install(toolchain_manager::install_unity_editor_recipe(&hub, &version, &mods));
            }
            SetupAction::CreateUnityProject => {
                self.backend.log(Level::Info, "setup", "enter a folder under NEW GAME PROJECT below and click Create");
            }
            SetupAction::LaunchBlenderWithMcp { blender } => {
                if let Err(e) = toolchain_manager::launch_blender_with_mcp(&blender) {
                    self.backend.log(Level::Error, "blender", format!("{e:#}"));
                }
            }
            SetupAction::SaveSecret { name } => {
                self.secret_name = name;
                self.tab = Tab::Toolchain;
            }
            SetupAction::OpenUrl(url) => cx.open_url(&url),
            SetupAction::GhAuthLogin => {
                // Interactive device login needs a visible console: the hidden `cmd` opens one via `start`.
                if let Err(e) = studio_proc::std_command(if cfg!(windows) { "cmd" } else { "sh" })
                    .args(if cfg!(windows) { vec!["/C", "start", "", "gh", "auth", "login", "--web"] } else { vec!["-c", "gh auth login --web"] })
                    .spawn()
                {
                    self.backend.log(Level::Error, "gh", format!("{e:#}"));
                }
            }
        }
        cx.notify();
    }

    fn browse_folder(&mut self, target: &'static str, cx: &mut Context<Self>) {
        let rx = cx.prompt_for_paths(PathPromptOptions { files: false, directories: true, multiple: false, prompt: Some("Select folder".into()) });
        cx.spawn(async move |this, cx| {
            if let Ok(Ok(Some(paths))) = rx.await {
                if let Some(p) = paths.into_iter().next() {
                    let _ = this.update(cx, |app, cx| {
                        let text = p.display().to_string();
                        let input = if target == "new" { app.new_project_path.clone() } else { app.project_path.clone() };
                        input.update(cx, |i, _| i.text = text);
                        cx.notify();
                    });
                }
            }
        })
        .detach();
    }

    pub(super) fn setup_tab(&mut self, cx: &mut Context<Self>) -> impl IntoElement {
        let sections = self.nav.sections.clone();
        let wide = self.nav.window_width >= 1200.;
        let codex = self.backend.codex.lock().unwrap().clone();
        let steps = self.setup_steps.clone();
        let required_total = steps.iter().filter(|s| s.required).count();
        let required_done = steps.iter().filter(|s| s.required && matches!(s.status, ToolStatus::Ready)).count();
        let project = self.backend.studio().map(|s| s.paths.root.clone());
        let install_all = self.toolchain.as_ref().and_then(|st| toolchain_manager::install_all_missing(st, &self.backend.toolchain_cfg.lock().unwrap()));
        let confirm_all = self.confirm_install.as_deref() == Some("__all__");
        let pipeline = self.pipeline;
        let use_lfs = self.use_lfs;
        let starter_choices: [(&'static str, Option<(&'static str, &'static str)>); 6] = [
            ("Empty", None),
            ("Third-person 3D", Some(("third-person", "third-person"))),
            ("First-person 3D", Some(("first-person", "first-person"))),
            ("Top-down 3D", Some(("top-down", "top-down-3d"))),
            ("Platformer 2D", Some(("platformer-2d", "platformer-2d"))),
            ("Top-down 2D", Some(("top-down", "top-down-2d"))),
        ];

        let account_line = match &codex.account {
            Some(AccountState::ChatGpt { email, plan }) => (OK, format!("Signed in with ChatGPT{}{}", email.as_ref().map(|e| format!(" as {e}")).unwrap_or_default(), if plan.is_empty() { String::new() } else { format!(" ({plan})") })),
            Some(AccountState::ApiKey) => (WARN, "Using an API key — sign in with ChatGPT to use your subscription instead".into()),
            Some(AccountState::SignedOut) => (ERR, "Not signed in".into()),
            Some(AccountState::Other(o)) => (WARN, format!("Signed in via {o}")),
            None => (MUTED, codex.error.clone().unwrap_or_else(|| "checking…".into())),
        };
        let sandbox_line = match codex.sandbox {
            Some(WindowsSandboxReadiness::Ready) => Some((OK, "Windows sandbox ready")),
            Some(WindowsSandboxReadiness::NotConfigured) => Some((ERR, "Windows sandbox not set up")),
            Some(WindowsSandboxReadiness::UpdateRequired) => Some((WARN, "Windows sandbox needs an update")),
            None => None,
        };

        let mut step_cards = vec![];
        for (i, st) in steps.into_iter().enumerate() {
            let c = status_color(&st.status);
            let status_text = match &st.status {
                ToolStatus::Ready => "done".to_string(),
                ToolStatus::Missing => "missing".to_string(),
                ToolStatus::NeedsManualStep(m) => m.clone(),
                ToolStatus::Unknown => "unknown".to_string(),
            };
            let done = matches!(st.status, ToolStatus::Ready);
            let action = st.action.clone();
            let confirming = self.confirm_install.as_deref() == Some(st.id.as_str());
            let needs_confirm = matches!(action, Some(SetupAction::Install(_)) | Some(SetupAction::EnableBlenderAddon(_)) | Some(SetupAction::InstallUnityEditor { .. }));
            let id = st.id.clone();
            let action_label = match &action {
                Some(SetupAction::Install(_)) => "Install",
                Some(SetupAction::EnableBlenderAddon(_)) => "Enable add-on",
                Some(SetupAction::CodexSignIn) => "Sign in with ChatGPT",
                Some(SetupAction::CodexWindowsSandbox) => "Set up sandbox",
                Some(SetupAction::InstallUnityEditor { .. }) => "Install Editor",
                Some(SetupAction::CreateUnityProject) => "New project ↓",
                Some(SetupAction::LaunchBlenderWithMcp { .. }) => "Launch Blender + MCP",
                Some(SetupAction::SaveSecret { .. }) => "Enter key",
                Some(SetupAction::OpenUrl(_)) => "Open",
                Some(SetupAction::GhAuthLogin) => "Log in",
                None => "",
            };
            step_cards.push(
                div()
                    .p_2()
                    .rounded_md()
                    .border_1()
                    .border_color(rgb(if done { BORDER } else { c }))
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(dot(c))
                            .child(div().text_sm().text_color(rgb(TEXT)).child(format!("{}. {}", i + 1, st.title)))
                            .child(chip(if st.required { "required" } else { "optional" }, if st.required { ACCENT } else { MUTED }))
                            .child(div().flex_1().text_xs().text_color(rgb(c)).truncate().child(status_text))
                            .when_some(action.clone().filter(|_| !done && !action_label.is_empty() && !confirming), |d, a| {
                                let id2 = id.clone();
                                d.child(primary(SharedString::from(format!("act-{id}")), action_label, OK).on_click(cx.listener(move |this, _, _, cx| {
                                    if needs_confirm {
                                        this.confirm_install = Some(id2.clone());
                                        cx.notify();
                                    } else {
                                        this.run_setup_action(a.clone(), cx);
                                    }
                                })))
                            }),
                    )
                    .child(div().text_xs().text_color(rgb(TEXT)).child(st.summary.clone()))
                    .when(!st.you_provide.is_empty(), |d| {
                        d.child(div().text_xs().text_color(rgb(WARN)).child("You provide:")).children(st.you_provide.iter().map(|y| div().pl_2().text_xs().text_color(rgb(TEXT)).child(format!("• {y}"))))
                    })
                    .when(!st.get_it.is_empty(), |d| {
                        d.child(div().flex().flex_wrap().gap_1().child(div().text_xs().text_color(rgb(MUTED)).child("Get it:")).children(st.get_it.iter().enumerate().map(|(j, l)| {
                            let url = l.url.clone();
                            button(SharedString::from(format!("link-{id}-{j}")), format!("↗ {}", l.label), ACCENT).on_click(cx.listener(move |_, _, _, cx| {
                                if url.starts_with("http") {
                                    cx.open_url(&url);
                                }
                            }))
                        })))
                    })
                    .when(!st.locations.is_empty(), |d| {
                        d.children(st.locations.iter().enumerate().map(|(j, l)| {
                            let path = l.path.clone();
                            div()
                                .id(SharedString::from(format!("loc-{id}-{j}")))
                                .flex()
                                .gap_1()
                                .cursor_pointer()
                                .child(div().text_xs().text_color(rgb(if l.exists { OK } else { MUTED })).child(if l.exists { "✓" } else { "·" }))
                                .child(div().text_xs().text_color(rgb(MUTED)).child(format!("{}:", l.label)))
                                .child(div().flex_1().font_family(MONO).text_xs().text_color(rgb(TEXT)).truncate().child(l.path.display().to_string()))
                                .on_click(cx.listener(move |_, _, _, cx| {
                                    let target = if path.exists() { path.clone() } else { path.parent().map(|p| p.to_path_buf()).unwrap_or_else(|| path.clone()) };
                                    cx.reveal_path(&target);
                                }))
                        }))
                    })
                    .children(st.manual_steps.iter().map(|m| div().text_xs().text_color(rgb(WARN)).child(format!("→ {m}"))))
                    .when(st.id == "homebrew" && !st.manual_steps.is_empty(), |d| {
                        d.child(button("brew-copy", "Copy install command", ACCENT).on_click(cx.listener(|this, _, _, cx| {
                            cx.write_to_clipboard(gpui::ClipboardItem::new_string(toolchain_manager::HOMEBREW_INSTALL_COMMAND.to_owned()));
                            this.backend.log(Level::Info, "setup", "Homebrew install command copied — paste it into Terminal, then press Rescan");
                        })))
                    })
                    .when(confirming, |d| {
                        let a = action.clone().unwrap();
                        let lines: Vec<String> = match &a {
                            SetupAction::Install(r) | SetupAction::EnableBlenderAddon(r) => r.steps.iter().map(|s| format!("{s:?}")).collect(),
                            SetupAction::InstallUnityEditor { hub, version, modules } => {
                                let mods: Vec<&str> = modules.iter().map(String::as_str).collect();
                                toolchain_manager::install_unity_editor_recipe(hub, version, &mods).steps.iter().map(|s| format!("{s:?}")).collect()
                            }
                            _ => vec![],
                        };
                        d.child(div().text_xs().text_color(rgb(TEXT)).child("This will run:"))
                            .children(lines.into_iter().map(|l| div().pl_2().font_family(MONO).text_xs().text_color(rgb(MUTED)).child(l)))
                            .child(
                                div()
                                    .flex()
                                    .gap_1()
                                    .child(primary(SharedString::from(format!("go-{id}")), "Confirm", OK).on_click(cx.listener(move |this, _, _, cx| {
                                        this.confirm_install = None;
                                        this.run_setup_action(a.clone(), cx);
                                    })))
                                    .child(button(SharedString::from(format!("no-{id}")), "Cancel", MUTED).on_click(cx.listener(|this, _, _, cx| {
                                        this.confirm_install = None;
                                        cx.notify();
                                    }))),
                            )
                    }),
            );
        }

        let locations = toolchain_manager::locations(project.as_deref());
        div()
            .flex()
            .flex_col()
            .gap_2()
            .child(crate::app::desk::pair(wide,
                sections.panel("Open project")
                .child(div().flex().gap_1().child(div().flex_1().child(self.project_path.clone())).child(button("browse-ex", "Browse…", ACCENT).on_click(cx.listener(|this, _, _, cx| this.browse_folder("existing", cx)))))
                .child(
                div()
                    .flex().flex_wrap()
                    .gap_1()
                    .child(button("open2", "Open", ACCENT).on_click(cx.listener(|this, _, _, cx| {
                        let p = this.project_path.read(cx).text.trim().to_owned();
                        if !p.is_empty() {
                            this.backend.open_project(&PathBuf::from(p));
                        }
                    })))
                    .child(primary("init2", "Initialize Game Project", OK).on_click(cx.listener(|this, _, _, cx| {
                        let p = this.project_path.read(cx).text.trim().to_owned();
                        let root = if p.is_empty() { this.backend.studio().map(|s| s.paths.root.clone()) } else { Some(PathBuf::from(p)) };
                        match root {
                            Some(r) => this.backend.initialize_project(&r, this.use_lfs),
                            None => this.backend.log(Level::Warn, "init", "enter or browse to your Unity project folder first"),
                        }
                    })))
                    .when_some(project.clone(), |d, root| {
                        let pl = pipeline.to_string();
                        d.child(button("cfg-unity", "Configure Unity project (pipeline, Input System, folders, Main scene)", ACCENT).on_click(cx.listener(move |this, _, _, _| {
                            let (b, root, pl) = (this.backend.clone(), root.clone(), pl.clone());
                            this.backend.spawn("unity", async move { b.configure_unity_project(&root, &pl).await });
                        })))
                    }),
            )
                .child(div().text_xs().text_color(rgb(MUTED)).child("You can also drop a Unity project folder anywhere in this window.")),
                sections.panel("New project")
                .child(div().flex().gap_1().child(div().flex_1().child(self.new_project_path.clone())).child(button("browse-new", "Browse…", ACCENT).on_click(cx.listener(|this, _, _, cx| this.browse_folder("new", cx)))))
                .child(
                div()
                    .flex().flex_wrap()
                    .gap_1()
                    .children(["URP", "HDRP", "Builtin"].into_iter().map(|p| {
                        button(SharedString::from(format!("pl-{p}")), p, if p == pipeline { ACCENT } else { MUTED }).on_click(cx.listener(move |this, _, _, cx| {
                            this.pipeline = p;
                            cx.notify();
                        }))
                    }))
                    .child(button("lfs", if use_lfs { "● Git LFS for binaries" } else { "○ Git LFS for binaries" }, ACCENT).on_click(cx.listener(|this, _, _, cx| {
                        this.use_lfs = !this.use_lfs;
                        cx.notify();
                    })))
                    .child(primary("create", "Create project", OK).on_click(cx.listener(|this, _, _, cx| {
                        let p = this.new_project_path.read(cx).text.trim().to_owned();
                        if p.is_empty() {
                            this.backend.log(Level::Warn, "new-project", "enter or browse to a folder first");
                            return;
                        }
                        let starter = this.starter.map(|(k, s)| (k.to_string(), s.to_string()));
                        this.backend.create_new_project(PathBuf::from(p), this.pipeline.to_string(), this.use_lfs, starter);
                    }))),
            )
                .child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap_1()
                    .child(div().text_xs().text_color(rgb(MUTED)).child("Start playable with:"))
                    .children(starter_choices.iter().map(|&(label, choice)| {
                        let on = self.starter == choice;
                        button(SharedString::from(format!("st-{label}")), label, if on { ACCENT } else { MUTED }).on_click(cx.listener(move |this, _, _, cx| {
                            this.starter = choice;
                            cx.notify();
                        }))
                    })),
            )))
            .child(self.cloud_panel(cx))
            .child(sections.panel("Connections")
                .child(div().text_xs().text_color(rgb(MUTED)).child(format!(
                "{required_done} of {required_total} required steps done. Follow the arrows for steps that need your input."
            )))
                .child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap_1()
                    .when_some(install_all.clone().filter(|_| !confirm_all), |d, _| {
                        d.child(primary("all", "Install everything missing", OK).on_click(cx.listener(|this, _, _, cx| {
                            this.confirm_install = Some("__all__".into());
                            cx.notify();
                        })))
                    })
                    .child(button("rescan2", "Rescan", ACCENT).on_click(cx.listener(|this, _, _, cx| {
                        this.scan_toolchain();
                        this.backend.refresh_codex();
                        cx.notify();
                    })))
                    .child(button("diag", "Copy diagnostics", MUTED).on_click(cx.listener(|this, _, _, cx| {
                        if let Some(st) = &this.toolchain {
                            let project = this.backend.studio().map(|s| s.paths.root.clone());
                            let text = toolchain_manager::diagnostics(st, &this.backend.toolchain_cfg.lock().unwrap(), project.as_deref());
                            cx.write_to_clipboard(gpui::ClipboardItem::new_string(text));
                            this.backend.log(Level::Info, "setup", "diagnostics copied to the clipboard (secrets redacted)");
                        }
                    }))),
            )
                .when_some(install_all.filter(|_| confirm_all), |d, r| {
                d.child(div().text_xs().text_color(rgb(TEXT)).child(format!("{} — will run:", r.title)))
                    .children(r.steps.iter().map(|s| div().pl_2().font_family(MONO).text_xs().text_color(rgb(MUTED)).child(format!("{s:?}"))))
                    .child(
                        div()
                            .flex()
                            .gap_1()
                            .child(primary("all-go", "Confirm and install", OK).on_click(cx.listener(move |this, _, _, cx| {
                                this.confirm_install = None;
                                this.backend.run_install(r.clone());
                                cx.notify();
                            })))
                            .child(button("all-no", "Cancel", MUTED).on_click(cx.listener(|this, _, _, cx| {
                                this.confirm_install = None;
                                cx.notify();
                            }))),
                    )
            })
                .child(self.doctor_panel(cx)))
            .child(sections.panel("Codex account")
                .child(div().flex().items_center().gap_2().child(dot(account_line.0)).child(div().text_xs().text_color(rgb(TEXT)).child(account_line.1)).when(
                !matches!(codex.account, Some(AccountState::ChatGpt { .. })),
                |d| {
                    d.child(primary("signin", if codex.signing_in { "Waiting for browser…" } else { "Sign in with ChatGPT" }, OK).on_click(cx.listener(|this, _, _, cx| {
                        this.backend.codex_sign_in();
                        cx.notify();
                    })))
                },
            ))
                .when_some(sandbox_line, |d, (c, t)| {
                d.child(div().flex().items_center().gap_2().child(dot(c)).child(div().text_xs().text_color(rgb(TEXT)).child(t)).when(c != OK, |d| {
                    d.child(button("sbx", "Set up (no admin)", OK).on_click(cx.listener(|this, _, _, _| this.backend.codex_setup_sandbox(false))))
                        .child(button("sbx-e", "Set up (admin, stronger)", ACCENT).on_click(cx.listener(|this, _, _, _| this.backend.codex_setup_sandbox(true))))
                }))
            }))
            .child(sections.panel("Checklist")
                .children(step_cards)
                .when_some(project.clone(), |d, root| {
                d.child(section("STARTER KITS (tested C# you own: controllers, save, audio, scenes, pause menu — no agent cost)")).children(
                    studio_core::unity_requests::starter_kits().iter().map(|k| {
                        let mut row = div()
                            .flex()
                            .items_center()
                            .gap_1()
                            .child(div().w(gpui::px(150.)).flex_none().text_xs().text_color(rgb(TEXT)).child(k.title))
                            .child(div().flex_1().text_xs().text_color(rgb(MUTED)).truncate().child(k.description));
                        let id = k.id;
                        let r = root.clone();
                        row = row.child(button(SharedString::from(format!("kit-{id}")), "Install", ACCENT).on_click(cx.listener(move |this, _, _, _| {
                            let (b, r) = (this.backend.clone(), r.clone());
                            this.backend.spawn("starter", async move { b.install_starter(&r, id, None).await });
                        })));
                        if studio_core::system_kits::system_kit(id).is_some_and(|s| !s.components.is_empty()) {
                            let r = root.clone();
                            row = row.child(primary(SharedString::from(format!("kit-hook-{id}")), "Add to scene", OK).on_click(cx.listener(move |this, _, _, _| {
                                let (b, r) = (this.backend.clone(), r.clone());
                                this.backend.spawn("starter", async move { b.system_kit_hookup(&r, id).await });
                            })));
                        }
                        for &scene in k.scenes {
                            let r = root.clone();
                            row = row.child(primary(SharedString::from(format!("kits-{scene}")), format!("Install + {scene} scene"), OK).on_click(cx.listener(move |this, _, _, _| {
                                let (b, r) = (this.backend.clone(), r.clone());
                                this.backend.spawn("starter", async move { b.install_starter(&r, id, Some(scene)).await });
                            })));
                        }
                        row
                    }),
                )
            }))
            .child(sections.panel("Folders")
                .children(locations.into_iter().enumerate().map(|(j, l)| {
                let path = l.path.clone();
                div()
                    .id(("where", j as u64))
                    .flex()
                    .gap_1()
                    .cursor_pointer()
                    .child(div().text_xs().text_color(rgb(if l.exists { OK } else { MUTED })).child(if l.exists { "✓" } else { "·" }))
                    .child(div().w(gpui::px(170.)).flex_none().text_xs().text_color(rgb(MUTED)).truncate().child(l.label.clone()))
                    .child(div().flex_1().font_family(MONO).text_xs().text_color(rgb(TEXT)).truncate().child(l.path.display().to_string()))
                    .on_click(cx.listener(move |_, _, _, cx| {
                        let target = if path.exists() { path.clone() } else { path.parent().map(|p| p.to_path_buf()).unwrap_or_else(|| path.clone()) };
                        cx.reveal_path(&target);
                    }))
            })))
    }
}
