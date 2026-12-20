//! Read-only native pointer replay for two disposable Ink stories and an optional lint handoff.
use super::*;
use crate::app::nav::Tab;
use gpui::{
    canvas, AppContext, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, PlatformInput,
};
use std::time::Duration;

fn eligible(app: &StudioApp) -> bool {
    if std::env::var("MAGS_CHECK_DIALOGUE_BRANCHES").as_deref() != Ok("1")
        || std::env::var("MAGS_DISABLE_STREAM").as_deref() != Ok("1")
    {
        return false;
    }
    let Some(root) = crate::app::editor::lab() else {
        return false;
    };
    root.join(".mags-dialogue-branches").is_file()
        && app.backend.studio().is_some_and(|s| s.paths.root == root)
}

fn target(group: &str, index: usize) -> Option<&'static str> {
    match (group, index) {
        ("story", 1) => Some("dialogue-primary"),
        ("branch", 0) => Some("dialogue-first-edge"),
        ("branch", 2) => Some("dialogue-third-edge"),
        ("finding", 0) => Some("dialogue-finding"),
        ("start", 0) => Some("dialogue-start"),
        _ => None,
    }
}

pub(super) fn measure(
    button: gpui::Stateful<gpui::Div>,
    group: &str,
    index: usize,
    cx: &mut Context<StudioApp>,
) -> gpui::Stateful<gpui::Div> {
    let Some(key) = target(group, index) else {
        return button;
    };
    let owner = cx.entity().downgrade();
    button.relative().child(
        canvas(
            |_, _, _| {},
            move |bounds, _, _, app| {
                if let Some(entity) = owner.upgrade() {
                    let app = entity.read(app);
                    if eligible(app) {
                        app.editor.lab_targets.borrow_mut().insert(key, bounds);
                    }
                }
            },
        )
        .absolute()
        .top_0()
        .left_0()
        .size_full(),
    )
}

impl StudioApp {
    pub(super) fn check_dialogue_branches(&mut self, cx: &mut Context<Self>) {
        if self.narrative_ui.replay_started || !eligible(self) {
            return;
        }
        self.narrative_ui.replay_started = true;
        self._tasks.push(cx.spawn(async move |this, cx| {
            use Duration as D;
            let show_finding = crate::app::editor::lab()
                .is_some_and(|root| root.join(".mags-dialogue-finding").is_file());
            let mut expected = vec![
                ("Alternate", "(root)", "The salvage run starts.", Some("dialogue-first-edge")),
                ("Alternate", "harbor", "The salvage ship is early.", Some("dialogue-primary")),
                ("Primary", "(root)", "The expedition starts.", Some("dialogue-first-edge")),
                ("Primary", "harbor", "Meet at the lantern.", Some("dialogue-third-edge")),
                ("Primary", "vault", "The vault door is sealed.", Some("dialogue-start")),
                ("Primary", "(root)", "The expedition starts.", show_finding.then_some("dialogue-finding")),
            ];
            if show_finding {
                expected.push(("Alternate", "harbor", "The salvage ship is early.", None));
            }
            'steps: for (step, (folder, node, line, next)) in expected.into_iter().enumerate() {
                for _ in 0..32 {
                    cx.background_executor().timer(D::from_millis(170)).await;
                    let Ok(Some((window, anchor, scroll, scene))) = this.update(cx, |app, cx| {
                        if !eligible(app) || app.tab != Tab::Narrative {
                            return None;
                        }
                        let (window, scene) = app.dialogue_replay_scene(cx)?;
                        let section = if next == Some("dialogue-finding") { "Findings" } else { "Dialogue graph" };
                        Some((window, app.nav.sections.anchor(section), app.nav.sections.scroll.clone(), scene))
                    }) else { continue };
                    let Some(anchor) = anchor else { continue };
                    let _ = this.update(cx, |app, _| app.editor.lab_targets.borrow_mut().clear());
                    let _ = cx.update_window(window, |_, w, a| {
                        anchor.scroll_to(w, a);
                        w.refresh();
                        w.draw(a).clear(a);
                    });
                    // Scroll anchors update on the next frame. Measure the new layout before input.
                    cx.background_executor().timer(D::from_millis(90)).await;
                    let _ = cx.update_window(window, |_, w, a| {
                        w.refresh();
                        w.draw(a).clear(a);
                    });
                    let Ok(Some(hit)) = this.update(cx, |app, _| {
                        let ui = &app.narrative_ui;
                        let report = ui.report.as_ref()?;
                        let story = report.stories.get(ui.story)?;
                        if !scene || !story.main_file.contains(folder) || ui.selected.as_deref() != Some(node)
                            || !dialogue_lines(report, story, node).any(|entry| entry.text == line)
                            || dialogue_lines(report, story, node).any(|entry| !entry.file.contains(folder))
                        { return None; }
                        let finding_location = if step == 6 && show_finding {
                            let finding = ui.selected_finding.as_ref()?;
                            let exact_choice = dialogue_lines(report, story, node).any(|entry| {
                                Some(entry.line) == finding.line
                                    && Some(&entry.file) == finding.file.as_ref()
                                    && entry.text.contains("Inspect missing cargo")
                            });
                            if !exact_choice || finding.kind != "unknown-target"
                                || !finding.message.contains("MissingCargo")
                            {
                                return None;
                            }
                            Some(finding.location())
                        } else {
                            None
                        };
                        let position = match next {
                            Some(key) => {
                                let center = app.editor.lab_targets.borrow_mut().remove(key)?.center();
                                if !scroll.bounds().contains(&center) {
                                    return None;
                                }
                                Some(center)
                            }
                            None => None,
                        };
                        println!("MAGS_DIALOGUE {}", serde_json::json!({"story":folder,"node":node,"line":line,"savedScene":scene,"findingLocation":finding_location}));
                        Some(position)
                    }) else { continue };
                    if folder == "Primary" && node == "harbor" {
                        cx.background_executor().timer(D::from_millis(4500)).await;
                    }
                    if step == 6 && show_finding {
                        cx.background_executor().timer(D::from_secs(5)).await;
                    }
                    if let Some(position) = hit {
                        let _ = cx.update_window(window, |_, w, a| {
                            let button = MouseButton::Left;
                            println!("MAGS_DIALOGUE_INPUT {next:?} {position:?}");
                            w.dispatch_event(PlatformInput::MouseMove(MouseMoveEvent {position, pressed_button:None, modifiers:Default::default()}), a);
                            w.refresh();
                            w.draw(a).clear(a);
                            w.dispatch_event(PlatformInput::MouseDown(MouseDownEvent {position, button, modifiers:Default::default(), click_count:1, first_mouse:false}), a);
                            w.dispatch_event(PlatformInput::MouseUp(MouseUpEvent {position, button, modifiers:Default::default(), click_count:1}), a);
                        });
                    }
                    continue 'steps;
                }
                eprintln!("Dialogue replay could not verify {folder} / {node}");
                break;
            }
            cx.update(|app| app.quit());
        }));
    }
}
