//! Review the attached Editor's plan before it creates anything from a Forge receipt.
use super::*;
use anyhow::Context as _;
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

enum Outcome {
    Reviewed(Plan),
    Installed(usize),
}

#[derive(Default)]
pub(super) struct State {
    controller: bool,
    plan: Option<Plan>,
    notice: Option<String>,
    installed: bool,
}

impl StudioApp {
    fn approved_sheet_state(
        &mut self,
        displayed: &Revision,
        controller: bool,
    ) -> Option<&mut State> {
        let v = &mut self.editor.variants;
        if self.tab != Tab::Forge || !v.archived() {
            return None;
        }
        let archive = v.archive.as_mut()?;
        let state = archive.install.as_mut()?;
        (&archive.displayed == displayed && state.controller == controller).then_some(state)
    }

    fn run_approved_sheet(
        &mut self,
        displayed: Revision,
        controller: bool,
        expected: Option<String>,
        cx: &mut Context<Self>,
    ) {
        let Some(studio) = self.backend.studio() else {
            return;
        };
        let v = &self.editor.variants;
        if v.busy.is_some()
            || !self.manual_writes()
            || !self.editor.connected
            || v.root.as_ref() != self.output_root().as_ref()
        {
            return;
        }
        let Some(state) = self.approved_sheet_state(&displayed, controller) else {
            return;
        };
        if state.installed
            || expected
                .as_ref()
                .is_some_and(|token| state.plan.as_ref().is_none_or(|plan| &plan.token != token))
        {
            return;
        }
        state.plan = None;
        state.notice = None;
        let visit = Arc::new(());
        self.editor.variants.busy = Some(visit.clone());
        let applying = expected.is_some();
        let (origin, receipt) = displayed.clone();
        let work = self.backend.rt.spawn(async move {
            let response = studio
                .anim2d_reviewed_install(origin, receipt, controller, expected)
                .await?;
            if applying {
                let clips = response["clips"]
                    .as_array()
                    .context("Unity returned no clip receipt")?;
                return anyhow::Ok(Outcome::Installed(clips.len()));
            }
            anyhow::Ok(Outcome::Reviewed(serde_json::from_value(response)?))
        });
        cx.spawn(async move |this, cx| {
            let result = work.await.unwrap_or_else(|err| Err(err.into()));
            let _ = this.update(cx, |app, cx| {
                if !app.editor.variants.is_current(&visit) {
                    return;
                }
                app.editor.variants.busy = None;
                let Some(state) = app.approved_sheet_state(&displayed, controller) else {
                    cx.notify();
                    return;
                };
                match result {
                    Ok(Outcome::Reviewed(plan)) => state.plan = Some(plan),
                    Ok(Outcome::Installed(clips)) => {
                        state.installed = true;
                        state.notice = Some(format!("Installed {clips} animation clips in Unity."));
                        app.editor.refresh_project(cx);
                    }
                    Err(error) => state.notice = Some(error.to_string()),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    pub(in crate::app::editor) fn approved_sheet_controls(
        &self,
        cx: &mut Context<Self>,
    ) -> Option<Div> {
        let v = &self.editor.variants;
        let archive = v.archive.as_ref().filter(|_| v.archived())?;
        let state = archive.install.as_ref()?;
        let displayed = archive.displayed.clone();
        let mut body = div()
            .flex()
            .flex_col()
            .gap_1()
            .p_2()
            .rounded_md()
            .bg(rgb(0x191e28));
        if let Some(notice) = &state.notice {
            body = body.child(
                label(notice.clone())
                    .text_xs()
                    .text_color(rgb(if state.installed { OK } else { WARN })),
            );
        }
        if state.installed {
            return Some(body);
        }
        if !self.editor.connected {
            return Some(
                body.child(
                    label("Open this project in Unity to install animation clips.").text_xs(),
                ),
            );
        }
        if v.busy.is_some() {
            return Some(body.child(label("Waiting for Unity…").text_xs()));
        }
        let controller = state.controller;
        if let Some(plan) = &state.plan {
            let paths = plan
                .clips
                .iter()
                .map(|clip| {
                    let filename = Path::new(&clip.path)
                        .file_name()
                        .unwrap_or_default()
                        .to_string_lossy();
                    format!("{filename} · {} steps at {} fps", clip.frames, clip.fps)
                })
                .collect::<Vec<_>>();
            let description = format!(
                "{} sprites · {} clips{}",
                plan.sprites,
                plan.clips.len(),
                if plan.controller.is_some() {
                    " · Animator controller"
                } else {
                    ""
                },
            );
            let token = plan.token.clone();
            let change = displayed.clone();
            return Some(
                body.child(label(description).text_xs())
                    .children(
                        paths
                            .iter()
                            .take(4)
                            .cloned()
                            .map(|row| label(row).text_xs()),
                    )
                    .when(paths.len() > 4, |body| {
                        body.child(
                            label(format!("{} more clips", paths.len() - 4))
                                .text_xs()
                                .id("more-reviewed-sprite-clips")
                                .tooltip(crate::app::perf::tip(paths.join("\n"))),
                        )
                    })
                    .child(
                        row()
                            .flex_wrap()
                            .justify_end()
                            .child(
                                shelf::nav_button("cancel-sheet-install", "Cancel", MUTED)
                                    .on_click(cx.listener(move |app, _, _, cx| {
                                        if let Some(state) =
                                            app.approved_sheet_state(&change, controller)
                                        {
                                            state.plan = None;
                                            cx.notify();
                                        }
                                    })),
                            )
                            .child(
                                shelf::nav_button(
                                    "apply-sheet-install",
                                    "Install in Unity",
                                    ACCENT,
                                )
                                .on_click(cx.listener(
                                    move |app, _, _, cx| {
                                        app.run_approved_sheet(
                                            displayed.clone(),
                                            controller,
                                            Some(token.clone()),
                                            cx,
                                        );
                                    },
                                )),
                            ),
                    ),
            );
        }
        let change = displayed.clone();
        Some(
            body.child(
                row()
                    .flex_wrap()
                    .child(
                        shelf::nav_button(
                            "sheet-animator-option",
                            if controller {
                                "Animator controller on"
                            } else {
                                "Animator controller off"
                            },
                            MUTED,
                        )
                        .on_click(cx.listener(move |app, _, _, cx| {
                            if let Some(state) = app.approved_sheet_state(&change, controller) {
                                state.controller = !controller;
                                state.notice = None;
                                cx.notify();
                            }
                        })),
                    )
                    .child(
                        shelf::nav_button("review-sheet-install", "Review Unity clips", ACCENT)
                            .on_click(cx.listener(move |app, _, _, cx| {
                                app.run_approved_sheet(displayed.clone(), controller, None, cx);
                            })),
                    ),
            ),
        )
    }
}
