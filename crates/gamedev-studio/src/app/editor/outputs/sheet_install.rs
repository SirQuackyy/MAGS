//! A Tier 2 approval can propose Unity clips after its exact commit is integrated.
use super::*;
use serde::Deserialize;

#[derive(Deserialize)]
struct Clip {
    path: String,
    frames: usize,
    fps: f32,
}

#[derive(Deserialize)]
struct Plan {
    token: String,
    sprites: usize,
    clips: Vec<Clip>,
    controller: Option<String>,
}

enum ResultView {
    Plan(Plan),
    Installed(usize),
}

#[derive(Default)]
pub(super) struct State {
    plan: Option<(bool, Plan)>,
    message: Option<String>,
    installed: bool,
}

impl StudioApp {
    fn run_role_sheet_install(
        &mut self,
        selection: &std::sync::Weak<()>,
        controller: bool,
        expected: Option<String>,
        cx: &mut Context<Self>,
    ) {
        let Some(studio) = self.backend.studio().filter(|_| self.editor.connected) else {
            return;
        };
        let Some(scope) = OutputScope::capture(self) else {
            return;
        };
        let b = &mut self.editor.outputs;
        if !selection.ptr_eq(&Arc::downgrade(&b.decision_visit))
            || !b.atlas.has_animation()
            || b.loading
            || b.pending.is_some()
            || b.confirm
            || b.sheet_install.installed
            || expected.as_ref().is_some_and(|token| {
                b.sheet_install
                    .plan
                    .as_ref()
                    .is_none_or(|(choice, plan)| *choice != controller || &plan.token != token)
            })
        {
            return;
        }
        let Some(r) = b.chosen.as_ref().and_then(|item| item.review.as_ref()) else {
            return;
        };
        if r.status != ReviewStatus::Imported || b.media_current {
            return;
        }
        let (id, revision) = (r.id, r.revision);
        let applying = expected.is_some();
        let flight = Arc::new(());
        let selection = selection.clone();
        b.sheet_install = State::default();
        b.pending = Some(flight.clone());
        let task = self.backend.rt.spawn(async move {
            let value = studio
                .anim2d_role_sheet_install(id, revision, controller, expected)
                .await?;
            if applying {
                let clips = value["clips"]
                    .as_array()
                    .context("Unity returned no clip receipt")?;
                Ok::<_, anyhow::Error>(ResultView::Installed(clips.len()))
            } else {
                let plan: Plan = serde_json::from_value(value)?;
                ensure!(
                    !plan.token.is_empty() && !plan.clips.is_empty(),
                    "Unity returned an incomplete clip plan"
                );
                Ok(ResultView::Plan(plan))
            }
        });
        cx.spawn(async move |this, cx| {
            let result = task.await.unwrap_or_else(|error| Err(error.into()));
            let _ = this.update(cx, |app, cx| {
                if !scope.current(app) {
                    return;
                }
                let b = &mut app.editor.outputs;
                if !b
                    .pending
                    .as_ref()
                    .is_some_and(|active| Arc::ptr_eq(active, &flight))
                {
                    return;
                }
                b.pending = None;
                if selection.ptr_eq(&Arc::downgrade(&b.decision_visit)) {
                    match result {
                        Ok(ResultView::Plan(plan)) => {
                            b.sheet_install.plan = Some((controller, plan))
                        }
                        Ok(ResultView::Installed(clips)) => {
                            b.sheet_install.installed = true;
                            b.sheet_install.message =
                                Some(format!("Installed {clips} {} in Unity.", if clips == 1 { "clip" } else { "clips" }));
                            app.editor.refresh_project(cx);
                        }
                        Err(error) => {
                            let prefix = if applying {
                                "Check Unity before making another change. "
                            } else {
                                ""
                            };
                            b.sheet_install.message = Some(format!("{prefix}{error}"));
                        }
                    }
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    pub(super) fn role_sheet_install_controls(
        b: &Browser,
        connected: bool,
        item: &Item,
        scope: &Option<OutputScope>,
        cx: &mut Context<Self>,
    ) -> Option<Div> {
        let r = item.review.as_ref()?;
        if r.status != ReviewStatus::Imported || !b.atlas.has_animation() || b.media_current {
            return None;
        }
        let mut panel = col()
            .gap_1()
            .p_2()
            .rounded_md()
            .bg(rgb(0x191e28))
            .child(section("UNITY ANIMATION"));
        let state = &b.sheet_install;
        if let Some(message) = &state.message {
            panel = panel.child(label(message.clone()).text_color(rgb(if state.installed {
                OK
            } else {
                WARN
            })));
        }
        if state.installed {
            return Some(panel);
        }
        if !connected {
            return Some(panel.child(label(
                "Connect Unity to review clips on the integrated branch.",
            )));
        }
        if b.pending.is_some() {
            return Some(panel.child(label("Waiting for the current action…")));
        }
        let visit = Arc::downgrade(&b.decision_visit);
        if let Some((controller, plan)) = &state.plan {
            let controller = *controller;
            let token = plan.token.clone();
            panel = panel.child(label(format!(
                "{} {} · {} {}",
                plan.sprites,
                if plan.sprites == 1 { "sprite" } else { "sprites" },
                plan.clips.len(),
                if plan.clips.len() == 1 { "clip" } else { "clips" }
            )));
            for clip in &plan.clips {
                let name = Path::new(&clip.path)
                    .file_name()
                    .unwrap_or_default()
                    .to_string_lossy();
                panel = panel.child(label(format!(
                    "{name} · {} ticks at {} fps",
                    clip.frames, clip.fps
                )));
            }
            if let Some(controller) = &plan.controller {
                let name = Path::new(controller)
                    .file_name()
                    .unwrap_or_default()
                    .to_string_lossy();
                panel = panel.child(label(format!("Animator · {name}")));
            }
            let original = visit.clone();
            return Some(
                panel.child(
                    row()
                        .gap_1()
                        .flex_wrap()
                        .child(
                            tool("tier2-sheet-install", "Install in Unity", true).on_click(
                                OutputScope::click(scope, cx, move |s, _, cx| {
                                    s.run_role_sheet_install(
                                        &visit,
                                        controller,
                                        Some(token.clone()),
                                        cx,
                                    )
                                }),
                            ),
                        )
                        .child(tool("tier2-sheet-cancel", "Cancel", false).on_click(
                            OutputScope::click(scope, cx, move |s, _, cx| {
                                let b = &mut s.editor.outputs;
                                if original.ptr_eq(&Arc::downgrade(&b.decision_visit)) {
                                    b.sheet_install.plan = None;
                                    cx.notify();
                                }
                            }),
                        )),
                ),
            );
        }
        Some(panel.child(row().gap_1().flex_wrap().children(
            [(false, "Review clips"), (true, "Review with Animator")].map(|(controller, text)| {
                let visit = visit.clone();
                tool(
                    if controller {
                        "tier2-sheet-animator"
                    } else {
                        "tier2-sheet-clips"
                    },
                    text,
                    false,
                )
                .on_click(OutputScope::click(scope, cx, move |s, _, cx| {
                    s.run_role_sheet_install(&visit, controller, None, cx)
                }))
            }),
        )))
    }
}
