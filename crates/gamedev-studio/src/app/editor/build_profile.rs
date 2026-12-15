//! Preview a player destination using the same target rules as the build.
//! A camera attached to a disposable lab does not grant a build workspace.
use super::*;
use gpui::{Div, FontWeight};
use shell::{label, row};
use studio_core::build_targets::BuildTarget;

fn destination(target: BuildTarget, folder: &std::path::Path, name: &str, bundle: bool) -> String {
    use std::path::Component;
    // The dock can be screen-shared. Avoid exposing a configured external path.
    let external = folder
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
                .text_color(rgb(tint))
                .child(value),
        )
}

impl StudioApp {
    pub(in crate::app) fn build_profile_card(
        &self,
        selected: BuildTarget,
        cx: &mut Context<Self>,
    ) -> Div {
        let studio = self.backend.studio();
        let lab = studio.is_none();
        let selected = if lab {
            self.editor.lab_target.unwrap_or_else(BuildTarget::host)
        } else {
            selected
        };
        let remote = studio.as_ref().is_some_and(|s| s.build_runner().is_some());
        let e = &self.editor;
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
                            .child("Player output"),
                    )
                    .child(div().flex_1())
                    .child(label(if lab {
                        "Preview only"
                    } else if remote {
                        "Configured runner"
                    } else {
                        "Local Unity"
                    })),
            );
        if lab {
            let mut buttons = row().flex_wrap();
            for t in BuildTarget::ALL {
                #[cfg(debug_assertions)]
                let hit = e.lab_targets.clone();
                buttons = buttons.child(
                    div()
                        .id(("profile-target", t as usize))
                        .relative()
                        .px_2()
                        .py_1()
                        .rounded_sm()
                        .cursor_pointer()
                        .bg(rgb(if t == selected { 0x2858c9 } else { 0x282d36 }))
                        .hover(|d| d.bg(rgb(0x3b5081)))
                        .child(t.label())
                        .children({
                            #[cfg(debug_assertions)]
                            let measure = Some(
                                gpui::canvas(
                                    |_, _, _| {},
                                    move |bounds, _, _, _| {
                                        hit.borrow_mut().insert(t.id(), bounds);
                                    },
                                )
                                // A full-sized absolute child without an origin
                                // follows the label's static layout position.
                                .absolute()
                                .top_0()
                                .left_0()
                                .size_full()
                                .into_any_element(),
                            );
                            #[cfg(not(debug_assertions))]
                            let measure = None::<gpui::AnyElement>;
                            measure
                        })
                        .on_click(cx.listener(move |s, _, w, cx| {
                            if s.editor.lab.is_none() || s.backend.studio().is_some() {
                                return;
                            }
                            s.editor.lab_target = Some(t);
                            w.focus(&s.pane_focus(w), cx);
                            cx.notify();
                        })),
                );
            }
            card = card.child(buttons);
        }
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
            !lab && !remote && self.ship.app_bundle,
        );
        let scene = if e.connected {
            e.state["activeScene"]
                .as_str()
                .filter(|s| !s.is_empty())
                .unwrap_or("Unsaved scene")
        } else {
            "Unity disconnected"
        };
        let scene = if e.connected && e.state["dirty"] == true {
            format!("{scene} · Unsaved changes")
        } else {
            scene.to_owned()
        };
        card = card
            .child(
                div()
                    .rounded_sm()
                    .bg(rgb(0x12161c))
                    .p_2()
                    .child(label(if lab {
                        "Example destination"
                    } else {
                        "Expected destination"
                    }))
                    .child(div().text_color(rgb(0x9fbfff)).child(path)),
            )
            .child(field(
                "Unity target",
                selected.unity_build_target().to_string(),
                0xd5dce8,
            ))
            .child(field("Active scene", scene, 0xd5dce8))
            .child(field(
                "Scene inclusion",
                "Unverified · check Unity Build Profiles".into(),
                0xadb8c9,
            ));
        if lab {
            card=card.child(field("Build support","Unchecked".into(),0xadb8c9))
                .child(div().text_color(rgb(0xb4c0d1)).child("The lab lets you compare destinations. Building and publishing require a Studio project."));
        } else if remote {
            card = card.child(div().text_color(rgb(WARN)).child(
                "This runner builds committed HEAD. Unsaved and uncommitted changes are excluded.",
            ));
        }
        card.child(
            row()
                .flex_wrap()
                .child(
                    crate::widgets::button("profile-review-console", "Console", 0x92b5ff).on_click(
                        cx.listener(|s, _, _, cx| {
                            s.editor_command(Command::Console, cx);
                        }),
                    ),
                )
                .child(
                    crate::widgets::button("profile-review-scene", "Back to Scene", 0x92b5ff)
                        .on_click(cx.listener(|s, _, _, cx| {
                            s.editor_command(Command::Panel(Panel::Scene), cx);
                        })),
                ),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;
    #[test]
    fn destinations_use_the_builders_layout_and_hide_external_roots() {
        for t in BuildTarget::ALL {
            let expected = t.output_path(Path::new("Builds"), "Pier", false);
            assert_eq!(
                destination(t, Path::new("Builds"), "Pier", false),
                expected.to_string_lossy().replace('\\', "/")
            );
            assert!(!destination(t, Path::new("../private"), "Pier", false).contains("private"));
        }
        assert!(
            destination(BuildTarget::Android, Path::new("Builds"), "Pier", true).ends_with(".aab")
        );
        assert!(
            destination(BuildTarget::Webgl, Path::new("Builds"), "Pier", false).ends_with("/WebGL")
        );
    }
}
