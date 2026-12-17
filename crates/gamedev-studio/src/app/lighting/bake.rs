//! The attached Editor owns one bake proposal. Review is a pure read. A
//! confirmation consumes the proposal even if its acknowledgement is lost.
use super::*;
use crate::app::Tab;
use anyhow::{ensure, Context as _};
use gpui::Div;
use std::sync::Weak;
use studio_core::{editor_session::EditorSession, engine::Studio};

#[cfg(debug_assertions)]
mod check;
#[cfg(debug_assertions)]
pub(super) use check::Hits;
mod receipt;
use receipt::Review;
#[cfg(test)]
mod tests;

const COMMAND: &str = "lighting_bake_reviewed";
const STATUS: &str = "lighting_bake_status";

pub(super) struct Proposal {
    project: Weak<Studio>,
    session: Arc<EditorSession>,
    shown: Arc<Review>,
}

fn read_only_lab() -> bool {
    cfg!(debug_assertions) && std::env::var("MAGS_CHECK_INPUT").as_deref() == Ok("lighting-bake")
}

// The standalone lab needs bounds for the real controls, including disabled
// confirmation. No hit targets or child elements are added in normal use.
fn marked(_ui: &LightingUi, _slot: usize, button: gpui::Stateful<Div>) -> gpui::Stateful<Div> {
    #[cfg(debug_assertions)]
    if read_only_lab() {
        return button.relative().child(_ui.bake_hits.marker(_slot));
    }
    button
}

impl StudioApp {
    fn bake_idle(&self, owner: &Arc<()>) -> bool {
        self.tab == Tab::Lighting
            && !self.palette_open
            && self.owns_lighting(owner)
            && self.lighting.busy.is_none()
            && !self.lighting.baking
            && self.lighting.study.is_none()
    }

    fn review_bake(
        &mut self,
        owner: &Arc<()>,
        mode: BakeMode,
        quality: BakeQuality,
        cx: &mut Context<Self>,
    ) {
        let Some(project) = self.backend.studio() else {
            return;
        };
        if !self.bake_idle(owner)
            || mode == BakeMode::Realtime
            || mode != self.lighting.bake_mode
            || quality != self.lighting.bake_quality
        {
            return;
        }
        let root = project.paths.root.clone();
        let project = Arc::downgrade(&project);
        let owner = owner.clone();
        self.lighting.bake_project = Some(project.clone());
        self.lighting.bake_proposal = None;
        self.lighting.bake_notice = None;
        self.lighting.busy = Some("Inspecting saved lighting setup…".into());
        self.env_bg(
            async move {
                let session = Arc::new(EditorSession::attach(&root).await?);
                ensure!(
                    session.supports(COMMAND) && session.supports(STATUS),
                    "Older AgentBridge · Update the bridge or bake in Unity. Nothing was saved."
                );
                let epoch = session
                    .epoch
                    .as_deref()
                    .context("Reconnect the Editor before baking.")?;
                let plan = lighting::bake_settings(mode, quality);
                let value = session
                    .request(COMMAND, json!({"op":"review","plan":plan}))
                    .await?;
                let review = Arc::new(Review::parse(value, epoch, mode, quality)?);
                Ok((session, review))
            },
            cx,
            move |app, result, cx| {
                if !app.finish_lighting(&owner, cx)
                    || !app.sun_current(&project)
                    || app.tab != Tab::Lighting
                    || app.lighting.bake_mode != mode
                    || app.lighting.bake_quality != quality
                {
                    return;
                }
                match result {
                    Ok((session, shown)) => {
                        app.lighting.bake_proposal = Some(Proposal {
                            project,
                            session,
                            shown,
                        })
                    }
                    Err(e) => {
                        app.lighting.bake_notice =
                            Some((false, format!("Review unavailable · {e}")))
                    }
                }
            },
        );
        cx.notify();
    }

    fn confirm_bake(&mut self, owner: &Arc<()>, ticket: &str, cx: &mut Context<Self>) {
        if read_only_lab() {
            return;
        }
        let ui = &self.lighting;
        let Some(p) = ui.bake_proposal.as_ref() else {
            return;
        };
        if !self.bake_idle(owner)
            || !self.sun_current(&p.project)
            || !p.shown.ready(ui.bake_mode, ui.bake_quality, ticket)
        {
            return;
        }
        let Proposal {
            project,
            session,
            shown,
        } = self.lighting.bake_proposal.take().unwrap();
        self.lighting.bake_notice = None;
        self.lighting.baking = true;
        self.lighting.bake_progress = None;
        self.lighting.bake_started = Some(std::time::Instant::now());
        let owner = owner.clone();
        let (poll_owner, poll_project, poll_session, poll_review) = (
            owner.clone(),
            project.clone(),
            session.clone(),
            shown.clone(),
        );
        self.env_bg(
            async move {
                let result = session
                    .request(COMMAND, json!({"op":"start","review":shown.raw}))
                    .await?;
                shown.outcome(result)
            },
            cx,
            move |app, result, cx| {
                if !app.finish_lighting(&owner, cx) || !app.sun_current(&project) {
                    return;
                }
                app.lighting.bake_notice = Some(match result {
                    Ok(text) => {
                        if let Some(outcome) = &mut app.lighting.outcome {
                            outcome.restore = None;
                        }
                        (true, text)
                    }
                    Err(e) => (false, format!(
                        "Bake unconfirmed · {e} Setup or files may remain. Check Unity before continuing. No automatic retry."
                    )),
                });
            },
        );
        let backend = self.backend.clone();
        cx.spawn(async move |this, cx| loop {
            cx.background_executor()
                .timer(Duration::from_millis(1500))
                .await;
            let running = this
                .update(cx, |app, _| {
                    app.owns_lighting(&poll_owner)
                        && app.sun_current(&poll_project)
                        && app.lighting.baking
                })
                .unwrap_or(false);
            if !running {
                break;
            }
            let session = poll_session.clone();
            let receipt = poll_review.clone();
            let task = backend.rt.spawn(async move {
                let status = session
                    .request(STATUS, json!({"ticket":receipt.ticket}))
                    .await
                    .ok()?;
                receipt.progress(&status)
            });
            let progress = task.await.ok().flatten();
            let _ = this.update(cx, |app, cx| {
                if app.owns_lighting(&poll_owner)
                    && app.sun_current(&poll_project)
                    && app.lighting.baking
                {
                    app.lighting.bake_progress = progress;
                    cx.notify();
                }
            });
        })
        .detach();
        cx.notify();
    }

    pub(super) fn bake_controls(&self, can: bool, cx: &Context<Self>) -> Div {
        let ui = &self.lighting;
        let mode = ui.bake_mode;
        let quality = ui.bake_quality;
        let row = || div().flex().flex_wrap().gap_1().items_center();
        let note = |text: String, color| div().text_xs().text_color(rgb(color)).child(text);
        let mut selectors = row();
        #[cfg(debug_assertions)]
        if read_only_lab() {
            ui.bake_hits.reset();
            let label = if check::relay() {
                "Unity via test relay · Bake disabled"
            } else {
                "Offline fixture · Bake disabled"
            };
            selectors = selectors.child(chip(label, WARN));
        }
        for (slot, (m, label)) in [
            (BakeMode::Realtime, "Realtime"),
            (BakeMode::Mixed, "Mixed"),
            (BakeMode::Baked, "Fully baked"),
        ]
        .into_iter()
        .enumerate()
        {
            let owner = ui.owner.clone();
            selectors = selectors.child(
                marked(
                    ui,
                    slot,
                    button(
                        SharedString::from(format!("lt-bm-{label}")),
                        label,
                        if mode == m { ACCENT } else { MUTED },
                    ),
                )
                .when(can, |b| {
                    b.on_click(cx.listener(move |app, _, _, cx| {
                        if app.bake_idle(&owner) && app.lighting.bake_mode != m {
                            app.lighting.bake_mode = m;
                            app.lighting.bake_proposal = None;
                            app.lighting.bake_notice = None;
                            cx.notify();
                        }
                    }))
                })
                .when(!can, |b| b.opacity(0.55).cursor_default()),
            );
        }
        let mut panel = div().flex().flex_col().gap_1().child(selectors);
        if mode == BakeMode::Realtime {
            return panel.child(note("Realtime uses no lightmaps. Change individual lights in Unity or choose a baking mode.".into(),MUTED));
        }
        let mut sizes = row();
        for (slot, (q, label)) in [
            (BakeQuality::Draft, "Draft"),
            (BakeQuality::Medium, "Medium"),
            (BakeQuality::High, "High"),
        ]
        .into_iter()
        .enumerate()
        {
            let owner = ui.owner.clone();
            sizes = sizes.child(
                marked(
                    ui,
                    slot + 3,
                    button(
                        SharedString::from(format!("lt-bq-{label}")),
                        label,
                        if quality == q { ACCENT } else { MUTED },
                    ),
                )
                .when(can, |b| {
                    b.on_click(cx.listener(move |app, _, _, cx| {
                        if app.bake_idle(&owner) && app.lighting.bake_quality != q {
                            app.lighting.bake_quality = q;
                            app.lighting.bake_proposal = None;
                            app.lighting.bake_notice = None;
                            cx.notify();
                        }
                    }))
                })
                .when(!can, |b| b.opacity(0.55).cursor_default()),
            );
        }
        let plan = lighting::bake_settings(mode, quality);
        panel = panel.child(sizes).child(note(
            format!(
                "{} texels/unit · {} px atlas · {} direct / {} indirect samples",
                plan["lightmapResolution"],
                plan["lightmapMaxSize"],
                plan["directSampleCount"],
                plan["indirectSampleCount"]
            ),
            MUTED,
        ));
        if ui.baking {
            if ui.bake_project.is_none() {
                return panel.child(note(
                    "A previous session was baking. Check that Editor before starting another bake.".into(),
                    WARN,
                ));
            }
            let secs = ui
                .bake_started
                .map(|instant| instant.elapsed().as_secs())
                .unwrap_or(0);
            return panel.child(match ui.bake_progress {
                None => note(
                    format!("Waiting for verified bake progress · {secs} s"),
                    MUTED,
                ),
                Some(p) => row()
                    .child(
                        div()
                            .w(px(160.))
                            .h(px(6.))
                            .rounded_sm()
                            .bg(rgb(BORDER))
                            .child(div().h_full().w(px(160. * p)).rounded_sm().bg(rgb(OK))),
                    )
                    .child(note(
                        format!("Baking in Unity · {:.0}% · {secs} s", p * 100.),
                        ACCENT,
                    )),
            });
        }
        if let Some((ok, msg)) = &ui.bake_notice {
            panel = panel.child(note(msg.clone(), if *ok { OK } else { WARN }));
        }
        if !can {
            return panel;
        }
        let owner = ui.owner.clone();
        let mut actions = row();
        if let Some(p) = &ui.bake_proposal {
            let r = &p.shown;
            panel = panel.child(note(
                format!(
                    "{} · {} GI meshes · {} light mode changes",
                    r.scene, r.meshes, r.changed
                ),
                TEXT,
            ));
            if r.ready(mode, quality, &r.ticket) {
                let operation = if r.copy {
                    "Copy settings to a new asset"
                } else {
                    "Create a settings asset"
                };
                panel = panel.child(note(
                    format!(
                        "{operation}, save the scene and bake to {}. Unity Undo covers light modes and settings assignment. Generated files remain.",
                        r.raw["output"].as_str().unwrap_or("")
                    ),
                    WARN,
                ));
                if ui.outcome.as_ref().is_some_and(|o| o.restore.is_some()) {
                    panel = panel.child(note(
                        "Saving the setup invalidates the previous preset restore.".into(),
                        WARN,
                    ));
                }
                let ticket = r.ticket.clone();
                let token = owner.clone();
                actions = actions.child(
                    marked(ui, 8, primary("lt-bake-start", "Save setup & bake", WARN))
                        .when(read_only_lab(), |b| b.opacity(0.55).cursor_default())
                        .when(!read_only_lab(), |b| {
                            b.on_click(cx.listener(move |app, ev: &gpui::ClickEvent, w, cx| {
                                if w.is_window_active() && ev.click_count() <= 1 {
                                    app.confirm_bake(&token, &ticket, cx)
                                }
                            }))
                        }),
                );
            } else {
                panel = panel.child(note(r.blocker.clone(), WARN));
            }
            let token = owner.clone();
            let ticket = r.ticket.clone();
            actions = actions.child(
                marked(ui, 7, button("lt-bake-cancel", "Dismiss", MUTED)).on_click(cx.listener(
                    move |app, _, _, cx| {
                        if app.bake_idle(&token)
                            && app
                                .lighting
                                .bake_proposal
                                .as_ref()
                                .is_some_and(|p| p.shown.ticket == ticket)
                        {
                            app.lighting.bake_proposal = None;
                            cx.notify();
                        }
                    },
                )),
            );
        }
        actions = actions.child(
            marked(ui, 6, button("lt-bake", "Review bake", ACCENT)).on_click(cx.listener(
                move |app, _, _, cx| {
                    app.review_bake(&owner, mode, quality, cx);
                },
            )),
        );
        panel.child(actions)
    }
}
