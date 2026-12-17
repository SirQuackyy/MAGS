//! The keyboard picker previews a target. Only "Use target" changes the
//! saved build preference. The picker never builds, installs or publishes.
use super::*;
#[cfg(debug_assertions)]
mod replay;

#[derive(Clone)]
pub(super) struct Chooser {
    root: PathBuf,
    pub(super) target: BuildTarget,
    back: Tab,
}

fn adjacent<T: Copy + PartialEq>(choices: &[T], current: T, forward: bool) -> T {
    let n = choices
        .iter()
        .position(|item| *item == current)
        .unwrap_or(0);
    choices[(n + if forward { 1 } else { choices.len() - 1 }) % choices.len()]
}

fn section(detail: Detail, page: usize, count: usize, previous: bool) -> (Detail, usize) {
    let last = count.saturating_sub(1) / PAGE_SIZE;
    if detail == Detail::Scenes {
        if previous && page > 0 {
            return (detail, page.min(last).saturating_sub(1));
        }
        if !previous && page < last {
            return (detail, page + 1);
        }
    }
    let next = adjacent(
        &[
            Detail::Summary,
            Detail::Scenes,
            Detail::Support,
            Detail::Signing,
        ],
        detail,
        !previous,
    );
    (
        next,
        if previous && next == Detail::Scenes {
            last
        } else {
            0
        },
    )
}

impl Profile {
    // An explicit navigation choice always wins over the automatic jump
    // requested by an earlier Enter. Its read-only check may still finish.
    pub(super) fn show_detail(&mut self, detail: Detail, page: usize) {
        self.detail = detail;
        self.page = page;
        self.follow_issue = false;
    }

    pub(super) fn preview(&mut self, target: BuildTarget) {
        if let Some(mut chooser) = self.chooser.take() {
            if chooser.target == target {
                self.chooser = Some(chooser);
                return;
            }
            chooser.target = target;
            // Cancel ownership of a pending reply before changing the target.
            *self = Profile {
                chooser: Some(chooser),
                ..Profile::default()
            };
        }
    }
}

impl Editor {
    pub(in crate::app::editor) fn leave_build_picker(&mut self) {
        if self.profile_check.chooser.is_some() {
            self.profile_check = Profile::default();
        }
    }

    #[cfg(debug_assertions)]
    pub(in crate::app::editor) fn previewed_build_target(&self) -> Option<BuildTarget> {
        self.profile_check
            .chooser
            .as_ref()
            .map(|c| c.target)
            .or(self.lab_target)
    }
}

impl StudioApp {
    pub(in crate::app) fn build_picker_open(&self) -> bool {
        self.tab == Tab::Ship
            && self.editor_visible()
            && self
                .editor
                .profile_check
                .chooser
                .as_ref()
                .is_some_and(|c| self.output_root().as_ref() == Some(&c.root))
    }

    pub(super) fn owns_build_card(
        &self,
        root: Option<&std::path::Path>,
        picker: bool,
        window: &Window,
    ) -> bool {
        self.tab == Tab::Ship
            && self.editor_visible()
            && self.editor_unobstructed()
            && self.editor.windows.main == Some(window.window_handle())
            && root.is_some()
            && self.output_root().as_deref() == root
            && self.build_picker_open() == picker
    }

    pub(in crate::app::editor) fn build_picker_command(&self, cmd: Command) -> bool {
        self.build_picker_open()
            && !self.editor.dock.scene_focus
            && !self.editor.capture
            && self.editor.camera_drag.is_none()
            && self.editor.drag.is_none()
            && matches!(
                cmd,
                Command::Branch(_)
                    | Command::Row(_)
                    | Command::OpenAsset
                    | Command::UseBuildTarget
                    | Command::Cancel
            )
    }

    pub(in crate::app::editor) fn open_build_picker(
        &mut self,
        prerequisites: bool,
        cx: &mut Context<Self>,
    ) {
        let Some(root) = self.output_root() else {
            return;
        };
        if !self.editor_visible()
            || !self.editor_unobstructed()
            || self.editor.capture
            || self.editor.drag.is_some()
        {
            return;
        }
        if !self.build_picker_open() {
            let target = if let Some(studio) = self.backend.studio() {
                if self.editor.lab.is_some() || studio.paths.root != root {
                    return;
                }
                self.ship
                    .target
                    .filter(|_| self.ship.loaded_for.as_ref() == Some(&root))
                    .unwrap_or_else(|| studio.last_build_target())
            } else {
                self.editor.lab_target.unwrap_or_else(BuildTarget::host)
            };
            self.editor.profile_check.chooser = Some(Chooser {
                root,
                target,
                back: self.tab,
            });
        }
        self.editor.dock.scene_focus = false;
        self.editor.dock.tree = false;
        self.editor.dock.context = tool_dock::ContextTab::Inputs;
        self.editor.tool_detail = None;
        self.editor.maximized = false;
        self.tab = Tab::Ship;
        if prerequisites {
            self.reveal_build_issue(cx);
        } else {
            self.editor.profile_check.show_detail(Detail::Summary, 0);
        }
        cx.notify();
    }

    fn checked_profile(&self) -> Option<&Report> {
        let p = &self.editor.profile_check;
        let scope = self.current_profile_scope()?;
        p.report
            .as_ref()
            .filter(|_| p.scope.as_ref() == Some(&scope))
    }

    pub(super) fn reveal_build_issue(&mut self, cx: &mut Context<Self>) {
        let Some(chooser) = self.editor.profile_check.chooser.as_ref() else {
            return;
        };
        let report = self.checked_profile();
        let studio = self.backend.studio();
        let remote = studio.as_ref().is_some_and(|s| s.build_runner().is_some());
        let signing = studio.is_some()
            && !self.ship.keystore.read(cx).text.trim().is_empty()
            && (remote || self.ship.key_alias.read(cx).text.trim().is_empty());
        let (detail, page) = if signing && chooser.target == BuildTarget::Android {
            (Detail::Signing, 0)
        } else if let Some(report) = report {
            first_issue(report, chooser.target).map_or((Detail::Summary, 0), |b| (b.0, b.1))
        } else {
            (Detail::Support, 0)
        };
        self.editor.profile_check.detail = detail;
        self.editor.profile_check.page = page;
    }

    pub(in crate::app::editor) fn navigate_build_picker(
        &mut self,
        cmd: Command,
        cx: &mut Context<Self>,
    ) {
        if !self.build_picker_command(cmd) || !self.editor_unobstructed() {
            return;
        }
        let Some(chooser) = self.editor.profile_check.chooser.clone() else {
            return;
        };
        match cmd {
            Command::Branch(next) => {
                let target = adjacent(&BuildTarget::ALL, chooser.target, next);
                self.editor.profile_check.preview(target);
            }
            Command::Row(previous) => {
                let count = self.checked_profile().map_or(0, |r| r.scenes.len());
                let p = &mut self.editor.profile_check;
                let (detail, page) = section(p.detail, p.page, count, previous);
                p.show_detail(detail, page);
            }
            Command::OpenAsset => {
                if self.checked_profile().is_some() {
                    self.reveal_build_issue(cx);
                } else if let Some(scope) = self.current_profile_scope() {
                    self.inspect_profile(&scope, true, cx);
                } else {
                    self.reveal_build_issue(cx);
                }
            }
            Command::Cancel => {
                self.editor.leave_build_picker();
                self.tab = chooser.back;
            }
            Command::UseBuildTarget => {
                if self.editor.profile_check.request.is_some() {
                    return;
                }
                if let Some(studio) = self.backend.studio() {
                    if self.editor.lab.is_some()
                        || self.ship.loaded_for.as_ref() != Some(&chooser.root)
                        || studio.paths.root != chooser.root
                    {
                        return;
                    }
                    self.ship.target = Some(chooser.target);
                    studio.set_last_build_target(chooser.target);
                    self.ship.confirm_tool = None;
                    self.ship.confirm_publish = false;
                } else if self.editor.lab.as_ref() == Some(&chooser.root) {
                    self.editor.lab_target = Some(chooser.target);
                } else {
                    return;
                }
                self.editor.profile_check.chooser = None;
            }
            _ => return,
        }
        cx.notify();
    }

    pub(super) fn picker_controls(&self, target: BuildTarget, cx: &mut Context<Self>) -> Div {
        let e = &self.editor;
        let mut controls = row()
            .flex_wrap()
            .gap_1()
            .child(
                label(format!(
                    "{} {}  Target     {} {}  Details     Enter  Inspect",
                    shortcuts::key(Command::Branch(false)),
                    shortcuts::key(Command::Branch(true)),
                    shortcuts::key(Command::Row(true)),
                    shortcuts::key(Command::Row(false))
                ))
                .text_xs(),
            )
            .child(div().flex_1());
        for (id, name, action) in [
            ("profile-exit", "Esc  Back".to_string(), Command::Cancel),
            (
                "profile-use",
                format!("Use {}", target.label()),
                Command::UseBuildTarget,
            ),
        ] {
            let owner = e.profile_check.chooser.as_ref().map(|p| p.root.clone());
            let disabled = action == Command::UseBuildTarget && e.profile_check.request.is_some();
            controls = controls.child(measured(
                e,
                id,
                choice(id, name, false)
                    .when(disabled, |d| d.opacity(0.45).cursor_default())
                    .when(!disabled, |d| {
                        d.on_click(cx.listener(move |s, _, w, cx| {
                            if s.owns_build_card(owner.as_deref(), true, w)
                                && s.editor
                                    .profile_check
                                    .chooser
                                    .as_ref()
                                    .is_some_and(|p| p.target == target)
                            {
                                w.focus(&s.pane_focus(w), cx);
                                s.navigate_build_picker(action, cx);
                            }
                        }))
                    }),
            ));
        }
        controls
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn both_directions_cover_all_targets_and_wrap() {
        let mut selected = BuildTarget::Windows64;
        for target in BuildTarget::ALL {
            assert_eq!(selected, target);
            let next = adjacent(&BuildTarget::ALL, target, true);
            assert_eq!(adjacent(&BuildTarget::ALL, next, false), target);
            selected = next;
        }
        assert_eq!(selected, BuildTarget::Windows64);
    }

    #[test]
    fn keyboard_details_include_the_last_partial_scene_page_both_ways() {
        let route = [
            (Detail::Summary, 0),
            (Detail::Scenes, 0),
            (Detail::Scenes, 1),
            (Detail::Scenes, 2),
            (Detail::Support, 0),
            (Detail::Signing, 0),
            (Detail::Summary, 0),
        ];
        for pair in route.windows(2) {
            assert_eq!(section(pair[0].0, pair[0].1, 9, false), pair[1]);
            assert_eq!(section(pair[1].0, pair[1].1, 9, true), pair[0]);
        }
        assert_eq!(section(Detail::Scenes, 0, 0, false), (Detail::Support, 0));
        assert_eq!(section(Detail::Support, 0, 4, true), (Detail::Scenes, 0));
    }

    #[test]
    fn returning_to_summary_stops_auto_navigation_without_starting_another_check() {
        let token = Arc::new(());
        let mut p = Profile {
            request: Some(token.clone()),
            follow_issue: true,
            detail: Detail::Scenes,
            page: 1,
            ..Default::default()
        };
        p.show_detail(Detail::Summary, 0);
        assert!(!p.follow_issue);
        assert_eq!((p.detail, p.page), (Detail::Summary, 0));
        assert!(Arc::ptr_eq(p.request.as_ref().unwrap(), &token));
    }

    #[test]
    fn changing_preview_abandons_pending_check_and_never_reuses_report() {
        let mut p = Profile {
            chooser: Some(Chooser {
                root: "fixture".into(),
                target: BuildTarget::Webgl,
                back: Tab::Home,
            }),
            request: Some(Arc::new(())),
            report: Some(Report {
                stamp: None,
                module: true,
                host: true,
                disabled: 0,
                scenes: vec![],
            }),
            follow_issue: true,
            detail: Detail::Scenes,
            page: 1,
            ..Default::default()
        };
        p.preview(BuildTarget::Webgl);
        assert!(p.request.is_some());
        p.preview(BuildTarget::Android);
        assert!(p.request.is_none() && !p.follow_issue && p.report.is_none());
        assert_eq!(p.detail, Detail::Summary);
        assert_eq!(p.page, 0);
        assert_eq!(p.chooser.unwrap().target, BuildTarget::Android);
    }
}
