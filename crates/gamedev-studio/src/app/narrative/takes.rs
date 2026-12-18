//! Keep existing voice assets in the dialogue workflow without requesting generation.
use super::*;
use crate::app::nav::Tab;
use std::sync::{Arc, Weak};
use studio_core::engine::Studio;
use studio_core::narrative::{lines::DialogueLine, voice::preview};
use studio_core::tool_preview::Asset;

#[derive(Default)]
pub(super) struct State {
    owner: Option<Weak<Studio>>,
    visit: Option<Arc<()>>,
    line: Option<DialogueLine>,
    takes: Option<anyhow::Result<Vec<preview::Take>>>,
    page: usize,
}

const TAKES_PER_PAGE: usize = 3;

impl StudioApp {
    fn owns_voice_take(&self, owner: &Weak<Studio>) -> bool {
        self.backend
            .studio()
            .is_some_and(|studio| owner.ptr_eq(&Arc::downgrade(&studio)))
    }

    pub(super) fn dialogue_voice_line(
        &self,
        line: &DialogueLine,
        cx: &mut Context<Self>,
    ) -> gpui::Div {
        let caption = format!(
            "{}{}{}{}",
            if line.kind == LineKind::Choice {
                "▸ "
            } else {
                ""
            },
            line.speaker
                .as_ref()
                .map(|s| format!("{s}: "))
                .unwrap_or_default(),
            line.text,
            line.id
                .as_ref()
                .map(|id| format!("   #id:{id}"))
                .unwrap_or_else(|| "   (no id)".into()),
        );
        let row = div().flex().items_center().gap_2().min_w_0().child(
            div()
                .flex_1()
                .min_w_0()
                .text_xs()
                .truncate()
                .text_color(rgb(if line.kind == LineKind::Choice {
                    ACCENT
                } else {
                    TEXT
                }))
                .child(caption),
        );
        if !self.editor_visible() || line.kind != LineKind::Line || line.id.is_none() {
            return row;
        }
        let Some(studio) = self.backend.studio() else {
            return row;
        };
        let line = line.clone();
        let owner = Arc::downgrade(&studio);
        row.child(
            button(
                SharedString::from(format!("nv-voice-takes:{}:{}", line.file, line.line)),
                "Find voice takes",
                ACCENT,
            )
            .flex_shrink_0()
            .tab_index(0)
            .on_click(cx.listener(move |app, _, window, cx| {
                if app.owns_voice_take(&owner) {
                    app.load_voice_takes(line.clone(), cx);
                    let visit = app.narrative_ui.voice_take.visit.clone();
                    cx.on_next_frame(window, move |app, window, cx| {
                        let current = app.narrative_ui.voice_take.visit.as_ref();
                        if app.tab == Tab::Narrative
                            && visit
                                .as_ref()
                                .zip(current)
                                .is_some_and(|(old, now)| Arc::ptr_eq(old, now))
                        {
                            if let Some(anchor) = app.nav.sections.anchor("Voice takes") {
                                anchor.scroll_to(window, cx);
                                cx.notify();
                            }
                        }
                    });
                }
            })),
        )
    }

    fn load_voice_takes(&mut self, line: DialogueLine, cx: &mut Context<Self>) {
        if self.tab != Tab::Narrative
            || self.narrative_ui.selected.as_deref() != Some(line.section.as_str())
        {
            return;
        }
        let Some(studio) = self.backend.studio() else {
            return;
        };
        let visit = Arc::new(());
        let owner = Arc::downgrade(&studio);
        self.narrative_ui.voice_take = State {
            owner: Some(owner.clone()),
            visit: Some(visit.clone()),
            line: Some(line.clone()),
            ..Default::default()
        };
        let root = studio.paths.root.clone();
        let work = self
            .backend
            .rt
            .spawn_blocking(move || preview::takes(&root, &line));
        cx.spawn(async move |this, cx| {
            let result = work.await.unwrap_or_else(|error| Err(error.into()));
            let _ = this.update(cx, |app, cx| {
                if !app.owns_voice_take(&owner) {
                    return;
                }
                let state = &mut app.narrative_ui.voice_take;
                if state.visit.as_ref().is_some_and(|v| Arc::ptr_eq(v, &visit)) {
                    state.takes = Some(result);
                    cx.notify();
                }
            });
        })
        .detach();
        cx.notify();
    }

    pub(super) fn voice_take_review(&self, cx: &mut Context<Self>) -> Option<gpui::Div> {
        let state = &self.narrative_ui.voice_take;
        let line = state.line.as_ref()?;
        let owner = state.owner.as_ref()?;
        if !self.owns_voice_take(owner)
            || self.narrative_ui.selected.as_deref() != Some(line.section.as_str())
        {
            return None;
        }
        let visit = state.visit.as_ref()?.clone();
        let mut body = div()
            .flex()
            .flex_col()
            .gap_2()
            .p_2()
            .rounded_md()
            .bg(rgb(PANEL))
            .child(
                div()
                    .text_xs()
                    .text_color(rgb(MUTED))
                    .child(line.text.clone()),
            );
        let takes = match &state.takes {
            Some(Ok(takes)) if !takes.is_empty() => takes,
            Some(Ok(_)) => {
                return Some(
                    body.child(
                        div()
                            .text_xs()
                            .child("No inspectable local take for this line."),
                    ),
                );
            }
            Some(Err(error)) => {
                return Some(
                    body.child(
                        div()
                            .text_xs()
                            .text_color(rgb(WARN))
                            .child(error.to_string()),
                    ),
                );
            }
            None => return Some(body.child(div().text_xs().child("Looking for local takes…"))),
        };
        let page = state.page;
        let start = page * TAKES_PER_PAGE;
        for (index, take) in takes.iter().enumerate().skip(start).take(TAKES_PER_PAGE) {
            let current = visit.clone();
            let status = match take.status {
                preview::Match::CurrentText => "Matches line text",
                preview::Match::EarlierText => "Line text does not match",
                preview::Match::Unverified => "Text match unverified",
            };
            body = body.child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .min_w_0()
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .flex_1()
                            .min_w_0()
                            .child(
                                div()
                                    .text_xs()
                                    .truncate()
                                    .child(take.clip.path.to_string_lossy().into_owned()),
                            )
                            .child(div().text_xs().text_color(rgb(MUTED)).child(format!(
                                "{} · {status}",
                                if take.staged { "Staged" } else { "In Project" },
                            ))),
                    )
                    .child(
                        button(("nv-inspect-take", index), "Inspect and play", ACCENT)
                            .tab_index(0)
                            .on_click(cx.listener(move |app, _, _, cx| {
                                let state = &app.narrative_ui.voice_take;
                                if app.tab != Tab::Narrative
                                    || state
                                        .owner
                                        .as_ref()
                                        .is_none_or(|owner| !app.owns_voice_take(owner))
                                    || state.page != page
                                    || state
                                        .visit
                                        .as_ref()
                                        .is_none_or(|v| !Arc::ptr_eq(v, &current))
                                    || !state.line.as_ref().is_some_and(|line| {
                                        app.narrative_ui.selected.as_deref()
                                            == Some(line.section.as_str())
                                    })
                                {
                                    return;
                                }
                                if let Some(take) = state
                                    .takes
                                    .as_ref()
                                    .and_then(|r| r.as_ref().ok())
                                    .and_then(|t| t.get(index))
                                {
                                    let files = std::iter::once(&take.clip)
                                        .chain(take.provenance.as_ref())
                                        .map(|file| Asset {
                                            relative: file.path.clone(),
                                            sha256: file.sha256.clone(),
                                        })
                                        .collect();
                                    app.inspect_saved_capture(files, "Narrative voice take", cx);
                                }
                            })),
                    ),
            );
        }
        if takes.len() > TAKES_PER_PAGE {
            let mut paging = div()
                .flex()
                .gap_2()
                .items_center()
                .child(div().text_xs().child(format!(
                    "Page {} of {}",
                    page + 1,
                    takes.len().div_ceil(TAKES_PER_PAGE)
                )));
            for (id, title, next) in [
                ("nv-prev-takes", "Previous", page.checked_sub(1)),
                (
                    "nv-next-takes",
                    "Next",
                    (start + TAKES_PER_PAGE < takes.len()).then_some(page + 1),
                ),
            ] {
                if let Some(next) = next {
                    let current = visit.clone();
                    paging = paging.child(button(id, title, MUTED).tab_index(0).on_click(
                        cx.listener(move |app, _, _, cx| {
                            let state = &mut app.narrative_ui.voice_take;
                            if state.page == page
                                && state
                                    .visit
                                    .as_ref()
                                    .is_some_and(|v| Arc::ptr_eq(v, &current))
                            {
                                state.page = next;
                                cx.notify();
                            }
                        }),
                    ));
                }
            }
            body = body.child(paging);
        }
        Some(body)
    }
}
