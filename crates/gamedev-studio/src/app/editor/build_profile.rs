//! Preview a player destination using the same target rules as the build.
//! A camera attached to a disposable lab does not grant a build workspace.
mod chooser;
mod diagnostics;
mod history;
mod locate;
mod order;
pub(super) use order::Order;
mod preflight;
#[cfg(all(debug_assertions, target_os = "macos"))]
pub(in crate::app) mod player_replay;
#[cfg(debug_assertions)]
mod run_last;
use super::*;
use gpui::{Div, FontWeight};
pub(super) use preflight::Profile;
use preflight::{Detail, Report};
use shell::{label, row};
use studio_core::build_targets::BuildTarget;

fn target_title(target: BuildTarget) -> String {
    let label = target.label();
    let unity = target.unity_build_target();
    if label.eq_ignore_ascii_case(unity) {
        label.to_owned()
    } else {
        format!("{label} ({unity})")
    }
}

fn destination(target: BuildTarget, folder: &std::path::Path, name: &str, bundle: bool) -> String {
    use std::path::Component;
    // The dock can be screen-shared. Avoid exposing a configured external path.
    let raw = folder.to_string_lossy();
    let external = raw.contains(':')
        || (!cfg!(windows) && raw.contains('\\'))
        || folder
            .components()
            .any(|part| !matches!(part, Component::Normal(_) | Component::CurDir));
    let base = if external {
        std::path::Path::new("External folder")
    } else {
        folder
    };
    target
        .output_path(base, name, bundle)
        .to_string_lossy()
        .replace('\\', "/")
}

fn field(title: &'static str, value: String, tint: u32) -> Div {
    row()
        .h(px(28.))
        .flex_none()
        .child(label(title).w(px(112.)).flex_none())
        .child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .id(title)
                .tooltip(crate::app::perf::tip(value.clone()))
                .text_color(rgb(tint))
                .child(value),
        )
}

fn measured(_e: &Editor, _name: &'static str, button: gpui::Stateful<Div>) -> gpui::Stateful<Div> {
    #[cfg(debug_assertions)]
    if _e.lab.is_some() {
        let targets = _e.lab_targets.clone();
        return button.relative().child(
            gpui::canvas(
                |_, _, _| {},
                move |bounds, _, _, _| {
                    targets.borrow_mut().insert(_name, bounds);
                },
            )
            .absolute()
            .top_0()
            .left_0()
            .size_full(),
        );
    }
    button
}

fn choice(id: &'static str, name: impl Into<SharedString>, selected: bool) -> gpui::Stateful<Div> {
    div()
        .id(id)
        .px_2()
        .py_1()
        .rounded_sm()
        .cursor_pointer()
        .bg(rgb(if selected { 0x2858c9 } else { 0x282d36 }))
        .hover(|d| d.bg(rgb(0x3b5081)))
        .child(name.into())
}

const PAGE_SIZE: usize = 4;
#[derive(PartialEq, Eq, Debug)]
struct Blocker(Detail, usize, String);
fn first_issue(report: &Report, target: BuildTarget) -> Option<Blocker> {
    if !report.host {
        return Some(Blocker(
            Detail::Support,
            0,
            "This export requires a Mac".into(),
        ));
    }
    if !report.module {
        return Some(Blocker(
            Detail::Support,
            0,
            format!("Add {} Build Support", target.label()),
        ));
    }
    if report.scenes.is_empty() {
        return Some(Blocker(
            Detail::Scenes,
            0,
            "Enable a scene in Unity Build Profiles".into(),
        ));
    }
    for (label, predicate) in [("Missing scene", false), ("Unsaved changes", true)] {
        if let Some((i, scene)) =
            report
                .scenes
                .iter()
                .enumerate()
                .find(|(_, s)| if predicate { s.dirty } else { !s.found })
        {
            let name = scene
                .path
                .rsplit('/')
                .next()
                .filter(|s| !s.is_empty())
                .unwrap_or("Unresolved path");
            return Some(Blocker(
                Detail::Scenes,
                i / PAGE_SIZE,
                format!("{label}  ·  #{i}  {name}"),
            ));
        }
    }
    None
}

fn architecture(target: BuildTarget) -> &'static str {
    match target {
        BuildTarget::Windows64 | BuildTarget::Linux64 => "x86_64",
        BuildTarget::Ios => "Xcode project",
        BuildTarget::Webgl => "WebAssembly",
        BuildTarget::Android | BuildTarget::Macos => "Check Player Settings",
    }
}

fn select_detail(
    e: &Editor,
    id: &'static str,
    name: impl Into<SharedString>,
    detail: Detail,
    page: usize,
    cx: &mut Context<StudioApp>,
) -> impl IntoElement {
    measured(
        e,
        id,
        choice(id, name, e.profile_check.detail == detail && page == 0).on_click(cx.listener(
            move |s, _, _, cx| {
                s.editor.profile_check.show_detail(detail, page);
                cx.notify();
            },
        )),
    )
}

impl Editor {
    pub(in crate::app) fn invalidate_build_settings(&mut self) {
        self.profile_check.settings = None;
    }
}

impl StudioApp {
    fn profile_player_actions(
        &self,
        studio: &Arc<studio_core::engine::Studio>,
        target: BuildTarget,
        remote: bool,
        cx: &mut Context<Self>,
    ) -> Div {
        let owner = Arc::downgrade(studio);
        let root = studio.paths.root.clone();
        let busy = self.ship_building(studio);
        let output = self.model.build_output.as_ref()
            .filter(|value| std::path::Path::new(value.as_str()).starts_with(&root));
        if busy {
            return row().child(label("Build in progress"));
        }

        let mut actions = row().flex_wrap();
        for (development, id, name) in [
            (true, "profile-build-dev", if remote { "Build on runner (Dev)" } else { "Build (Dev)" }),
            (false, "profile-build-release", if remote { "Build on runner (Release)" } else { "Build (Release)" }),
        ] {
            let owner = owner.clone();
            let root = root.clone();
            actions = actions.child(measured(
                &self.editor, id, choice(id, name, development).on_click(cx.listener(move |app, _, window, cx| {
                    if app.owns_build_card(Some(&root), false, window)
                        && app.backend.studio().is_some_and(|s| owner.ptr_eq(&Arc::downgrade(&s)))
                        && app.ship.target == Some(target)
                    {
                        app.ship_build(None, development, cx);
                    }
                })),
            ));
        }
        if let Some(output) = output {
            let output = output.clone();
            actions = actions.child(measured(
                &self.editor, "profile-run-last", choice("profile-run-last", "Run last build", false)
                    .on_click(cx.listener(move |app, _, window, _| {
                        if app.owns_build_card(Some(&root), false, window)
                            && app.backend.studio().is_some_and(|s| owner.ptr_eq(&Arc::downgrade(&s)))
                            && app.model.build_output.as_ref() == Some(&output)
                        {
                            app.ship_run_output(&output);
                        }
                    })),
            ));
        }
        actions
    }

    pub(super) fn build_profile_dock_preview(
        &self,
        dock: &PreviewScope,
        cx: &Context<Self>,
    ) -> Div {
        let Some(owner) = self
            .backend
            .studio()
            .filter(|owner| self.ship.loaded_for.as_ref() == Some(&owner.paths.root))
        else {
            return div().child(label(
                "Open Build Profiles controls to load this project's target.",
            ));
        };
        let Some(target) = self.ship.target else {
            return div().child(label("Choose a target in Build Profiles controls."));
        };
        let e = &self.editor;
        let profile = &e.profile_check;
        let facts = self.profile_facts(cx, target);
        let remote = facts.as_ref().is_some_and(diagnostics::Facts::remote);
        let scope = self.current_profile_scope();
        let report = profile
            .report
            .as_ref()
            .filter(|_| scope.is_some() && scope == profile.scope);
        let mut panel = div()
            .flex()
            .flex_col()
            .gap_2()
            .child(
                div()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(target_title(target)),
            )
            .child(label(if remote {
                "Configured runner · Last recorded probe"
            } else {
                "Local Unity"
            }));

        let (section, page) = profile.dock_view;
        let control = |id: &'static str, text: String, next: (Detail, usize), color: u32| {
            let dock = dock.clone();
            let expected = Arc::downgrade(&owner);
            let scope = scope.clone();
            let app = cx.weak_entity();
            crate::widgets::button(id, text, color).on_click(move |_, window, cx| {
                let _ = app.update(cx, |app, cx| {
                    if dock.current(app, window, cx)
                        && app.ship.target == Some(target)
                        && app.editor.profile_check.dock_view == (section, page)
                        && app
                            .backend
                            .studio()
                            .is_some_and(|studio| expected.ptr_eq(&Arc::downgrade(&studio)))
                        && scope == app.current_profile_scope()
                    {
                        app.editor.profile_check.dock_view = next;
                        cx.notify();
                    }
                });
            })
        };
        let issue = facts
            .as_ref()
            .and_then(|f| f.issue(target))
            .or_else(|| report.and_then(|report| first_issue(report, target)));
        if let Some(Blocker(detail, page, reason)) = issue {
            panel = panel.child(control("dock-build-blocker", reason, (detail, page), WARN));
        }

        let mut views = row().flex_wrap();
        for (id, title, detail) in [
            ("dock-build-receipt", "Last build", Detail::Summary),
            ("dock-build-scenes", "Scenes", Detail::Scenes),
            ("dock-build-support", "Support", Detail::Support),
            ("dock-build-signing", "Signing", Detail::Signing),
        ] {
            views = views.child(control(
                id,
                title.into(),
                (detail, 0),
                if section == detail { ACCENT } else { MUTED },
            ));
        }
        let content = match section {
            Detail::Summary => div()
                .child(field("Player format", architecture(target).into(), 0xd5dce8))
                .child(self.dock_build_receipt(&owner, target, dock, cx)),
            Detail::Support => {
                let status = match report {
                    Some(report) if report.module => "Supported by attached Editor",
                    Some(_) => "Missing in attached Editor",
                    None => "Unchecked",
                };
                let details = div()
                    .child(field("Build support", status.into(), 0xd5dce8))
                    .child(field("License", "Unverified".into(), MUTED));
                match &facts {
                    Some(facts) => facts.support(details),
                    None => details,
                }
            }
            Detail::Signing if target == BuildTarget::Android => match &facts {
                Some(facts) => facts.signing(),
                None => div().child(label("Open Build Profiles controls to inspect saved signing settings.")),
            },
            Detail::Signing => div().child(field("Signing", "Unverified".into(), MUTED)),
            Detail::Scenes => match report {
                Some(report) => {
                    let last = report.scenes.len().saturating_sub(1) / PAGE_SIZE;
                    let page = page.min(last);
                    let mut content = div().child(label(format!(
                        "{} enabled · {} disabled · Last check", report.scenes.len(), report.disabled,
                    )));
                    for (index, scene) in report.scenes.iter().enumerate().skip(page * PAGE_SIZE).take(PAGE_SIZE) {
                        let status = if !scene.found { "Missing" } else if scene.dirty { "Unsaved" }
                            else if index == 0 { "Entry" } else { "Found" };
                        let path = if scene.path.is_empty() { "Unresolved scene" } else { &scene.path };
                        content = content.child(row().child(label(format!("#{index} · {status}")))
                            .child(div().min_w_0().truncate().child(path.to_owned())));
                    }
                    if last > 0 {
                        let mut pages = row().flex_wrap().child(label(format!("Page {} of {}", page + 1, last + 1)));
                        if page > 0 {
                            pages = pages.child(control("dock-build-prev", "Previous".into(), (Detail::Scenes, page - 1), MUTED));
                        }
                        if page < last {
                            pages = pages.child(control("dock-build-next", "Next".into(), (Detail::Scenes, page + 1), MUTED));
                        }
                        content = content.child(pages);
                    }
                    content
                }
                None => div().child(label(if remote {
                    "The runner builds committed scenes. Check the source and runner in Build Profiles."
                } else {
                    "Open Build Profiles controls and check the current scene order in Unity."
                })),
            },
        };
        panel.child(views).child(content)
    }

    pub(in crate::app) fn build_profile_card(
        &self,
        selected: BuildTarget,
        cx: &mut Context<Self>,
    ) -> Div {
        let studio = self.backend.studio();
        let lab = studio.is_none();
        let e = &self.editor;
        let picker = self.build_picker_open();
        let selected = if picker {
            e.profile_check
                .chooser
                .as_ref()
                .map_or(selected, |c| c.target)
        } else if lab {
            e.lab_target.unwrap_or_else(BuildTarget::host)
        } else {
            selected
        };
        let facts = self.profile_facts(cx, selected);
        let remote = facts.as_ref().is_some_and(diagnostics::Facts::remote);
        let android = facts.as_ref().and_then(|f| f.android);
        let root = studio
            .as_ref()
            .map(|s| s.paths.root.as_path())
            .or(e.lab.as_deref());
        let name = root
            .and_then(|p| p.file_name())
            .and_then(|s| s.to_str())
            .unwrap_or("Game");
        let folder = studio
            .as_ref()
            .map(|s| {
                let dir = s.build_root(&s.paths.root);
                dir.strip_prefix(&s.paths.root)
                    .map(std::path::Path::to_owned)
                    .unwrap_or(dir)
            })
            .unwrap_or_else(|| PathBuf::from("Builds"));
        let path = destination(
            selected,
            &folder,
            name,
            !remote && android.is_some_and(|a| a.bundle),
        );
        #[cfg(debug_assertions)]
        let fixture_extension = if path.ends_with(".aab") { "aab" } else if path.ends_with(".apk") { "apk" } else { "other" };
        let profile = &e.profile_check;
        let scope = root
            .filter(|_| !remote)
            .and_then(|p| e.profile_scope(p, selected));
        let current = scope.is_some() && scope == profile.scope;
        let pending = current && profile.request.is_some();
        let report = profile.report.as_ref().filter(|_| current);
        let issue = profile.issue.filter(|_| current);
        let mut card = div()
            .flex()
            .flex_col()
            .gap_2()
            .p_3()
            .bg(rgb(0x1c2027))
            .rounded_md()
            .border_1()
            .border_color(rgb(0x343a44))
            .child(
                row()
                    .child(
                        div()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(target_title(selected)),
                    )
                    .child(div().flex_1())
                    .child(label(if picker && remote {
                        "Target preview · Runner"
                    } else if !picker && lab && order::fixture(self) {
                        "Local test project"
                    } else if picker || lab {
                        "Preview only"
                    } else if remote {
                        "Configured runner"
                    } else {
                        "Local Unity"
                    })),
            );
        if picker {
            card = card.child(self.picker_controls(selected, cx));
        }
        let mut targets = row().flex_wrap();
        for target in BuildTarget::ALL {
            let owner = root.map(std::path::Path::to_owned);
            targets = targets.child(measured(
                e,
                target.id(),
                choice(target.id(), target.label(), target == selected).on_click(cx.listener(
                    move |s, _, w, cx| {
                        // A press can outlive the rendered project or switch
                        // from a temporary preview to the saved target card.
                        if !s.owns_build_card(owner.as_deref(), picker, w) {
                            return;
                        }
                        if picker {
                            s.editor.profile_check.preview(target);
                            w.focus(&s.pane_focus(w), cx);
                            cx.notify();
                            return;
                        }
                        if let Some(studio) = s.backend.studio() {
                            if s.editor.lab.is_some()
                                || lab
                                || s.ship.loaded_for.as_ref() != Some(&studio.paths.root)
                            {
                                return;
                            }
                            s.ship.target = Some(target);
                            studio.set_last_build_target(target);
                            if s.ship.confirm_tool == Some("module") {
                                s.ship.confirm_tool = None;
                            }
                        } else if lab && s.editor.lab.is_some() {
                            s.editor.lab_target = Some(target);
                        } else {
                            return;
                        }
                        s.editor.profile_check = Profile::default();
                        w.focus(&s.pane_focus(w), cx);
                        cx.notify();
                    },
                )),
            ));
        }
        card = card.child(targets).child(
            div()
                .rounded_sm()
                .bg(rgb(0x12161c))
                .p_2()
                .child(label(if lab && facts.is_none() {
                    "Example destination"
                } else if selected == BuildTarget::Android && android.is_none() {
                    "Destination unavailable"
                } else if remote {
                    "Expected return location"
                } else if selected == BuildTarget::Android {
                    if facts.as_ref().is_some_and(|f|f.checked) {
                        "Destination at last saved check"
                    } else {
                        "Draft destination · Build uses saved settings"
                    }
                } else {
                    "Expected destination"
                }))
                .child(div().text_color(rgb(0x9fbfff)).child(
                    if facts.is_some() && selected == BuildTarget::Android && android.is_none() {
                        "Check project.toml".to_owned()
                    } else { path }
                )),
        );

        if let Some(owner) = studio.as_ref().filter(|_| !picker) {
            card = card.child(self.profile_player_actions(owner, selected, remote, cx));
        }

        let first = facts.as_ref().and_then(|f| f.issue(selected))
            .or_else(|| report.and_then(|r| first_issue(r, selected)));
        let mut action = row().flex_wrap();
        if let Some(owner) = self.profile_owner().filter(|_| remote || selected == BuildTarget::Android) {
            action = action.child(self.settings_check_control(&owner, selected, picker, cx));
        }
        #[cfg(debug_assertions)]
        if let Some(lab) = diagnostics::replay::owner(self) {
            action = action.child(lab.draft_control(self, facts.as_ref(), fixture_extension, cx));
        }
        if let Some(expected) = scope
            .as_ref()
            .filter(|_| !pending && !e.busy && e.drag.is_none())
        {
            let expected = expected.clone();
            action = action.child(measured(
                e,
                "check-player",
                choice(
                    "check-player",
                    if report.is_some() {
                        "Recheck"
                    } else {
                        "Check in Unity"
                    },
                    true,
                )
                .on_click(cx.listener(move |s, _, w, cx| {
                    if s.owns_build_card(Some(&expected.root), picker, w) {
                        s.inspect_profile(&expected, false, cx);
                    }
                })),
            ));
        }
        if let Some(Blocker(detail, page, why)) = first {
            action = action.child(measured(
                e,
                "build-issue",
                row()
                    .id("build-issue")
                    .min_w_0()
                    .flex_1()
                    .rounded_sm()
                    .cursor_pointer()
                    .px_1()
                    .py_1()
                    .hover(|d| d.bg(rgb(0x423629)))
                    .text_color(rgb(WARN))
                    .tooltip(crate::app::perf::tip(why.clone()))
                    .child(div().min_w_0().flex_1().truncate().child(why))
                    .child("›")
                    .on_click(cx.listener(move |s, _, _, cx| {
                        s.editor.profile_check.show_detail(detail, page);
                        cx.notify();
                    })),
            ));
        } else {
            let hint = if remote {
                "Last probe only. Runner builds use committed HEAD."
            } else if pending {
                "Reading enabled scenes and player support…"
            } else if let Some(problem) = issue {
                problem.message()
            } else if report.is_some() {
                "Last check found the module and scenes. License and signing remain unverified."
            } else if !e.connected {
                "Attach Unity to check scene order and modules."
            } else if !e.modern {
                "Inspect Build Profiles in Unity or upgrade AgentBridge."
            } else if e.state["playing"] != false {
                "Stop Play to check this target."
            } else if e.drag.is_some() || e.busy {
                "Finish the active operation to inspect this target."
            } else if profile.scope.is_some() && !current {
                "The profile changed. Run a fresh check."
            } else {
                "Read scene order and installed support without building."
            };
            action = action.child(label(hint).min_w_0().flex_1());
        }
        card = card.child(action);
        let mut tabs = row().flex_wrap();
        for (id, name, view) in [
            ("build-summary", "Summary", Detail::Summary),
            ("build-scenes", "Scenes", Detail::Scenes),
            ("build-support", "Support", Detail::Support),
            ("build-signing", "Signing", Detail::Signing),
        ] {
            tabs = tabs.child(select_detail(e, id, name, view, 0, cx));
        }
        card = card.child(tabs);
        let active = e.state["activeScene"]
            .as_str()
            .filter(|v| !v.is_empty() && e.connected);
        let module = report
            .map(|r| {
                if r.module {
                    "Supported by attached Editor"
                } else {
                    "Missing in attached Editor"
                }
            })
            .unwrap_or("Unchecked");
        let summary = match profile.detail {
            Detail::Summary => {
                let scene = active.unwrap_or(if e.connected {
                    "Unsaved scene"
                } else {
                    "Unity disconnected"
                });
                let active_text = if e.connected && e.state["dirty"] == true {
                    format!("{scene}  ·  Unsaved")
                } else {
                    scene.to_owned()
                };
                let revision = e
                    .repo
                    .as_ref()
                    .and_then(|repo| repo.head.as_deref())
                    .filter(|s| s.len() >= 8 && s.bytes().all(|b| b.is_ascii_hexdigit()))
                    .map(|s| {
                        format!(
                            "{} · {}",
                            &s[..8],
                            if remote {
                                "Last local check · Runner uses committed HEAD"
                            } else {
                                "Working tree may differ"
                            }
                        )
                    })
                    .unwrap_or_else(|| "Unverified".into());
                div()
                    .child(field(
                        "Player format",
                        architecture(selected).into(),
                        0xd5dce8,
                    ))
                    .child(field("Active scene", active_text, 0xd5dce8))
                    .child(locate::summary(e, report, active, picker, cx))
                    .child(field("Build support", module.into(), 0xd5dce8))
                    .child(field("Git HEAD", revision, 0xadb8c9))
                    .when_some(self.build_log_owner(), |panel, owner| {
                        panel.child(self.build_log_review(&owner, selected, picker, cx))
                    })
            }
            Detail::Support => {
                let note = if remote {
                    "Check this target on the configured runner. Modules on this computer cannot verify the runner."
                } else if selected == BuildTarget::Ios {
                    "Use a Mac with Xcode and iOS Build Support. Signing happens in Xcode."
                } else if selected == BuildTarget::Android {
                    "Install Android Build Support, SDK, NDK and OpenJDK for the same Editor version."
                } else {
                    "Use Unity Hub → Installs → Add modules for the attached Editor. Check activation in Unity Hub."
                };
                let support = div()
                    .child(field("Module ID", selected.module_id().into(), 0xd5dce8))
                    .child(field("Player support", module.into(), 0xd5dce8))
                    .child(field("License", "Unverified".into(), 0xadb8c9))
                    .when(!remote, |d| d.child(label(note)));
                match &facts {
                    Some(facts) => facts.support(support),
                    None => support,
                }
            }
            Detail::Signing => if let (BuildTarget::Android, Some(facts)) = (selected, &facts) {
                let settings_link = (!picker && self.nav.sections.anchor("Android settings").is_some())
                    .then(|| OutputScope::capture(self)).flatten();
                facts.signing().when_some(settings_link, |panel, scope| {
                    panel.child(crate::widgets::button("build-edit-android", "Edit Android settings", 0x3769d7)
                        .on_click(cx.listener(move |app, _, window, cx| {
                            if app.tab == Tab::Ship && !app.build_picker_open()
                                && app.ship.target == Some(BuildTarget::Android) && scope.current(app)
                            {
                                if let Some(anchor) = app.nav.sections.anchor("Android settings") {
                                    anchor.scroll_to(window, cx);
                                    cx.notify();
                                }
                            }
                        })))
                })
            } else {
                let note=match selected{
                    BuildTarget::Android=>"Open a project to check the saved Android format and signing settings.",
                    BuildTarget::Ios=>"Unity exports an Xcode project. Choose a signing team and provisioning profile in Xcode.",
                    BuildTarget::Macos=>"Check Developer ID signing and notarization before distributing the app.",
                    BuildTarget::Windows64=>"Check the signing certificate before distributing an installer.",
                    BuildTarget::Linux64|BuildTarget::Webgl=>"Verify artifact integrity and publication settings separately.",
                };
                div().child(label(note)).child(field(
                    "Credentials",
                    "Not inspected".into(),
                    0xadb8c9,
                ))
            }
            Detail::Scenes => scene_list(e, report, active, !picker && !remote && (!lab || order::fixture(self)), cx),
        };
        card.child(summary).child(
            row()
                .flex_wrap()
                .child(
                    crate::widgets::button("profile-review-console", "Console", 0x92b5ff).on_click(
                        cx.listener(|s, _, _, cx| s.editor_command(Command::Console, cx)),
                    ),
                )
                .child(
                    crate::widgets::button("profile-review-scene", "Back to Scene", 0x92b5ff)
                        .on_click(cx.listener(|s, _, _, cx| {
                            s.editor_command(Command::Panel(Panel::Scene), cx)
                        })),
                ),
        )
    }
}

fn scene_list(
    e: &Editor,
    report: Option<&Report>,
    active: Option<&str>,
    writable: bool,
    cx: &mut Context<StudioApp>,
) -> Div {
    let Some(r) = report else {
        return div().child(label(
            "Check in Unity to read the enabled order. The active scene can be excluded.",
        ));
    };
    let inventory = r.inventory.as_ref().filter(|i| !i.slots.is_empty() && e.profile_check.chooser.is_none());
    if inventory.is_some() {
        if let Some(list) = order::slots_list(e, r, active, writable, cx) {
            return list;
        }
    }
    let header = row().child(label(format!(
        "{} enabled  ·  {} disabled  ·  Last check",
        r.scenes.len(),
        r.disabled
    ))).child(div().flex_1())
        .when(inventory.is_some() && e.profile_check.review.is_none(), |d| d.child(order::slots_toggle(e, r, cx)));
    let mut list = div().child(header);
    if r.scenes.is_empty() {
        return list.child(label(
            if inventory.is_some() {
                "Open All slots to inspect scenes excluded from this build."
            } else {
                "Add a scene in Unity → File → Build Profiles → Scene List."
            },
        ));
    }
    let ready=writable && !e.busy && e.drag.is_none() && e.state["dirty"]==false && e.profile_check.request.is_none()
        && !e.capture && e.camera_drag.is_none() && !e.save_unconfirmed && r.stamp.is_some()
        && r.inventory.as_ref().is_none_or(|i| i.stamp.is_some()) && r.scenes.iter().all(|s|s.found && !s.dirty);
    if let Some(notice)=e.profile_check.notice {list=list.child(label(notice));}
    if let Some(review)=e.profile_check.review.as_ref().filter(|_|ready) {
        list=list.child(order::review(e,review,cx));
    } else if writable && !ready {
        let issue = r.inventory.as_ref().and_then(|i| i.reason).unwrap_or_else(|| {
            if r.scenes.len() == 1 {
                "One scene is enabled. Inspect the full list in Unity or All slots."
            } else {
                "Shared order requires a compatible, idle Unity Editor and saved scenes. Profile overrides stay in Unity."
            }
        });
        list=list.child(label(issue));
    }
    let last = (r.scenes.len() - 1) / PAGE_SIZE;
    let page = e.profile_check.page.min(last);
    for (i, scene) in r
        .scenes
        .iter()
        .enumerate()
        .skip(page * PAGE_SIZE)
        .take(PAGE_SIZE)
    {
        let path = if scene.path.is_empty() {
            "Unresolved scene"
        } else {
            &scene.path
        };
        let status = if !scene.found {
            "Missing"
        } else if scene.dirty {
            "Unsaved"
        } else if active == Some(path) && i == 0 {
            "Entry · Active"
        } else if active == Some(path) {
            "Active"
        } else if i == 0 {
            "Entry"
        } else {
            "Found"
        };
        list = list.child(
            row()
                .id(("build-scene", i))
                .h(px(26.))
                .tooltip(crate::app::perf::tip(path.to_owned()))
                .child(label(format!("#{i}")).w(px(30.)).flex_none())
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .child(path.trim_start_matches("Assets/").to_owned()),
                )
                .child(
                    div()
                        .text_color(rgb(if scene.dirty || !scene.found {
                            WARN
                        } else {
                            0x9fbfff
                        }))
                        .child(status),
                )
                .when(ready && e.profile_check.review.is_none(), |v| v.child(order::controls(e,r,i,cx))),
        );
    }
    if last > 0 {
        let mut nav = row().child(label(format!("Page {} / {}", page + 1, last + 1)));
        if page > 0 {
            nav = nav.child(select_detail(
                e,
                "build-prev",
                "Previous",
                Detail::Scenes,
                page - 1,
                cx,
            ));
        }
        if page < last {
            nav = nav.child(select_detail(
                e,
                "build-next",
                "Next",
                Detail::Scenes,
                page + 1,
                cx,
            ));
        }
        list = list.child(nav);
    }
    list
}
#[cfg(debug_assertions)]
impl Editor {
    pub(super) fn profile_pending(&self) -> bool {
        self.profile_check.request.is_some()
    }
    pub(super) fn trace_profile(&self, step: &str, tab: Tab) {
        let profile = &self.profile_check;
        let selected = self
            .previewed_build_target()
            .unwrap_or_else(BuildTarget::host);
        let expected = self
            .lab
            .as_ref()
            .and_then(|root| self.profile_scope(root, selected));
        let current = expected.is_some() && profile.scope == expected;
        let report = profile.report.as_ref().filter(|_| current);
        println!(
            "MAGS_BUILD_PROFILE {}",
            json!({
                "step":step,"tab":format!("{tab:?}"),"target":selected.id(),
                "chooser":profile.chooser.is_some(),"saved":self.lab_target.map(|t|t.id()),
                "detail":format!("{:?}",profile.detail),"page":profile.page,
                "pending":self.profile_pending(),"checked":report.is_some(),
                "issue":profile.issue.map(|problem|format!("{problem:?}")),
                "blocker":report.and_then(|r|first_issue(r,selected)).map(|b|format!("{:?}",b.0)),
                "count":report.map(|r|r.scenes.len()),"disabled":report.map(|r|r.disabled),
                "missing":report.and_then(|r|r.scenes.iter().position(|scene|!scene.found)),
                "dirty":report.and_then(|r|r.scenes.iter().position(|scene|scene.dirty))
            })
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;
    #[test]
    fn headings_keep_only_distinct_unity_identifiers() {
        assert_eq!(
            BuildTarget::ALL.map(target_title),
            [
                "Windows (Win64)",
                "macOS (OSXUniversal)",
                "Linux (Linux64)",
                "Android",
                "iOS",
                "WebGL"
            ]
        );
    }

    #[test]
    fn destinations_use_the_builders_layout_and_hide_external_roots() {
        for t in BuildTarget::ALL {
            let expected = t.output_path(Path::new("Builds"), "Pier", false);
            assert_eq!(
                destination(t, Path::new("Builds"), "Pier", false),
                expected.to_string_lossy().replace('\\', "/")
            );
            for outside in [
                "../private",
                "/private/user",
                r"C:\private\user",
                r"\\private\share",
            ] {
                assert!(!destination(t, Path::new(outside), "Pier", false).contains("private"));
            }
        }
        assert!(
            destination(BuildTarget::Android, Path::new("Builds"), "Pier", true).ends_with(".aab")
        );
        assert!(
            destination(BuildTarget::Webgl, Path::new("Builds"), "Pier", false).ends_with("/WebGL")
        );
    }
}
