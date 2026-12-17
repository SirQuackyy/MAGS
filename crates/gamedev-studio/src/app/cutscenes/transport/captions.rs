//! Local storyboard captions. Selecting a language never seeks, swaps the
//! recording, exports/imports translations or contacts the Unity Editor.
use super::*;
use crate::app::perf::tip;
use catalog::{Caption, Catalog};

mod catalog;
#[cfg(debug_assertions)]
pub(super) mod check;
#[cfg(test)]
mod tests;

const TOGGLE: usize = 0;
const PREVIOUS: usize = TOGGLE + 1;
const NEXT: usize = TOGGLE + 2;
const REFRESH: usize = TOGGLE + 3;

#[derive(Default)]
pub(super) struct State {
    request: Arc<()>,
    open: bool,
    catalog: Option<Result<Catalog, &'static str>>,
    locale: Option<String>,
    #[cfg(debug_assertions)]
    drawn: std::rc::Rc<std::cell::RefCell<Option<Caption>>>,
}

impl State {
    fn begin(&mut self) -> Arc<()> {
        self.open = true;
        self.request = Arc::new(());
        self.catalog = None;
        #[cfg(debug_assertions)]
        {
            self.drawn = Default::default();
        }
        self.request.clone()
    }

    fn receive(&mut self, token: &Arc<()>, data: Result<Catalog, &'static str>) -> bool {
        if !self.open || self.catalog.is_some() || !Arc::ptr_eq(&self.request, token) {
            return false;
        }
        // Preserve the named language over a refresh, never its column number.
        // If it disappeared, the card should explicitly say it is unavailable.
        self.catalog = Some(data);
        self.request = Arc::new(());
        true
    }

    fn step(&mut self, previous: bool) {
        let Some(Ok(table)) = &self.catalog else {
            return;
        };
        let codes = table.locales();
        if codes.is_empty() {
            self.locale = None;
            return;
        }
        let i = self
            .locale
            .as_ref()
            .and_then(|v| codes.iter().position(|c| c == v))
            .map_or(0, |i| i + 1);
        let next = (i + if previous { codes.len() } else { 1 }) % (1 + codes.len());
        self.locale = next.checked_sub(1).map(|index| codes[index].clone());
        self.request = Arc::new(());
    }
}

// The selected marker is authoritative at a cut, even if the current board
// is already for the next shot. A regular signal called "Line.X" is not speech.
fn spoken<'a>(
    plan: &'a CutscenePlan,
    selected: Option<&tracks::Marker>,
    shot: usize,
    at: f64,
) -> Result<(&'a str, &'a str, f64), &'static str> {
    use tracks::Lane;
    if let Some(m) = selected {
        match m.lane {
            Lane::Dialogue => {
                let signal = plan
                    .signals
                    .get(m.index)
                    .filter(|s| s.kind == "line" && s.time == m.time)
                    .ok_or("Dialogue changed")?;
                return Ok((
                    &signal.shot,
                    signal.name.strip_prefix("Line.").ok_or("Unknown line ID")?,
                    signal.time,
                ));
            }
            Lane::Voice => {
                let line = plan
                    .audio
                    .get(m.index)
                    .filter(|s| s.time == m.time)
                    .ok_or("Voice cue changed")?;
                return Ok((&line.shot, &line.line, line.time));
            }
            _ => (),
        }
    }
    let id = &plan.shots.get(shot).ok_or("Missing shot")?.id;
    let mut active = plan
        .signals
        .iter()
        .rev()
        .filter(|s| s.kind == "line" && s.shot == *id && s.time <= at);
    let current = active.next().ok_or("No line yet in this shot")?;
    if active.next().is_some_and(|s| s.time == current.time) {
        return Err("Select one simultaneous dialogue cue");
    }
    Ok((
        id,
        current
            .name
            .strip_prefix("Line.")
            .ok_or("Unknown line ID")?,
        current.time,
    ))
}

impl Transport {
    fn active_caption(&self, plan: &CutscenePlan) -> Result<Caption, &'static str> {
        let db = self
            .captions
            .catalog
            .as_ref()
            .ok_or("Loading local subtitles…")?
            .as_ref()
            .map_err(|e| *e)?;
        let (id, line, time) = spoken(plan, self.selected_event(), self.shot(), self.position())?;
        Ok(db.preview(id, line, time, self.captions.locale.as_deref()))
    }

    fn caption_control(
        &self,
        slot: usize,
        title: &'static str,
        help: &'static str,
        enabled: bool,
        cx: &mut Context<StudioApp>,
    ) -> impl IntoElement {
        let token = self.captions.request.clone();
        let color = if !enabled {
            MUTED
        } else if slot == TOGGLE && self.captions.open {
            OK
        } else {
            ACCENT
        };
        button(("story-subtitles", slot), title, color)
            .tooltip(tip(help))
            .relative()
            .when(cfg!(debug_assertions), |b| {
                #[cfg(debug_assertions)]
                {
                    let mark = self.caption_targets[slot].clone();
                    return b.child(
                        gpui::canvas(|_, _, _| {}, move |bounds, _, _, _| mark.set(Some(bounds)))
                            .absolute()
                            .top_0()
                            .left_0()
                            .size_full(),
                    );
                }
                #[cfg(not(debug_assertions))]
                b
            })
            .when(enabled, |d| {
                d.on_click(cx.listener(move |app, _, w, cx| {
                    let ui = &app.cutscene_ui;
                    if app.tab != crate::app::Tab::Cutscenes
                        || !app.editor_unobstructed()
                        || app.build_picker_open()
                        || !w.is_window_active()
                        || ui.busy.is_some()
                        || ui.animator_link.is_some()
                        || !ui.same_engine(app.backend.studio().as_ref())
                        || ui.loaded_root != app.output_root()
                        || !Arc::ptr_eq(&ui.transport.captions.request, &token)
                        || ui
                            .editor
                            .as_ref()
                            .is_some_and(|e| e.field.read(cx).composition_pending())
                    {
                        return;
                    }
                    let Some(owner) = ui.revision.clone().filter(|o| {
                        ui.current(o)
                            && ui.transport.saved.as_ref() == Some(&o.bytes)
                            && ui
                                .transport
                                .source
                                .as_ref()
                                .is_some_and(|(_, path, _)| path == &o.rel)
                    }) else {
                        return;
                    };
                    w.focus(&app.focus, cx);
                    let t = &mut app.cutscene_ui.transport;
                    match slot {
                        TOGGLE if t.captions.open => t.captions = State::default(),
                        TOGGLE | REFRESH => t.load_captions(owner, cx),
                        PREVIOUS | NEXT => t.captions.step(slot == PREVIOUS),
                        _ => return,
                    }
                    cx.notify();
                }))
            })
            .when(!enabled, |d| d.opacity(0.5).cursor_default())
    }

    fn load_captions(&mut self, owner: Arc<Revision>, cx: &mut Context<StudioApp>) {
        let Some((root, _, _)) = &self.source else {
            return;
        };
        let root = root.clone();
        let token = self.captions.begin();
        cx.spawn(async move |app, cx| {
            let data = owner.clone();
            let loaded = cx
                .background_executor()
                .spawn(async move {
                    let script =
                        cutscene::parse(&data.bytes).map_err(|_| "Invalid subtitle source")?;
                    let catalog = Catalog::read(&root, script);
                    data.matches_disk()
                        .then_some(catalog)
                        .ok_or("Script changed · Refresh the storyboard")
                })
                .await;
            let _ = app.update(cx, |app, cx| {
                let ui = &mut app.cutscene_ui;
                if ui.current(&owner)
                    && ui.same_engine(app.backend.studio().as_ref())
                    && ui.transport.captions.receive(&token, loaded)
                {
                    cx.notify();
                }
            });
        })
        .detach();
    }

    pub(super) fn subtitle_toggle(&self, cx: &mut Context<StudioApp>) -> impl IntoElement {
        self.caption_control(TOGGLE, if self.captions.open {"×"} else {"CC"},
            if self.captions.open {"Close subtitles · Return to the shot details"} else {"Preview subtitles at the playhead · Saved script and local CSV exports · Voice stays unchanged"},true,cx)
    }

    pub(super) fn caption_card(
        &self,
        plan: &CutscenePlan,
        cx: &mut Context<StudioApp>,
    ) -> Option<Div> {
        let state = &self.captions;
        if !state.open {
            return None;
        }
        let available = state
            .catalog
            .as_ref()
            .and_then(|d| d.as_ref().ok())
            .is_some_and(|t| !t.locales().is_empty());
        let locale = state.locale.as_deref().unwrap_or("Script").to_owned();
        let readout = self.active_caption(plan);
        let line = |id: &'static str, text: String, color: u32| {
            div()
                .id(id)
                .text_xs()
                .text_color(rgb(color))
                .min_w_0()
                .truncate()
                .tooltip(tip(text.clone()))
                .child(text)
        };
        let mut panel = div()
            .flex()
            .flex_col()
            .flex_1()
            .min_w_0()
            .gap_1()
            .h(px(142.))
            .overflow_hidden()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_1()
                    .min_w_0()
                    .child(self.caption_control(
                        PREVIOUS,
                        "‹",
                        "Previous subtitle language",
                        available,
                        cx,
                    ))
                    .child(line("story-language", locale, TEXT).flex_1())
                    .child(self.caption_control(NEXT, "›", "Next subtitle language", available, cx))
                    .child(self.caption_control(
                        REFRESH,
                        "Reload",
                        "Read the saved script and local translation exports again",
                        state.catalog.is_some(),
                        cx,
                    ))
                    .child(self.subtitle_toggle(cx)),
            );
        match readout {
            Ok(c) => {
                let color = if c.warning { WARN } else { MUTED };
                #[cfg(debug_assertions)]
                if std::env::var_os("MAGS_STORY_SUBTITLES").is_some() {
                    let drawn = state.drawn.clone();
                    let captured = c.clone();
                    panel = panel.relative().child(
                        gpui::canvas(
                            |_, _, _| {},
                            move |bounds, _, _, _| {
                                if bounds.size.width > px(100.) && bounds.size.height >= px(100.) {
                                    *drawn.borrow_mut() = Some(captured.clone());
                                }
                            },
                        )
                        .absolute()
                        .size_full(),
                    );
                }
                panel = panel
                    .child(line("story-speaker", c.heading.clone(), ACCENT))
                    .child(
                        div()
                            .id(SharedString::from(format!(
                                "story-cc-{}-{:?}",
                                c.heading, state.locale
                            )))
                            .min_h_0()
                            .flex_1()
                            .overflow_y_scroll()
                            .text_sm()
                            .text_color(rgb(TEXT))
                            .child(c.text),
                    )
                    .child(line("story-attribution", c.source, color));
            }
            Err(text) => {
                panel = panel
                    .child(div().text_xs().text_color(rgb(MUTED)).child(text))
                    .child(
                        div()
                            .text_xs()
                            .text_color(rgb(MUTED))
                            .child("Scrub the Dialogue lane or select a voice cue."),
                    )
            }
        }
        Some(panel)
    }
}
