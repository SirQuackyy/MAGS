//! Localization tab → "Localization QA": every UI screen × locale captured with the
//! translations; a grid with issue badges, source vs. locale side by side with the issue boxes
//! drawn over the capture, and actions per issue (shorter translation → review queue, widen
//! element / add fallback font → quick task).

use super::StudioApp;
use crate::widgets::{button, chip, primary, section, theme::*};
use gpui::{div, img, prelude::*, px, rgb, Context, Div, SharedString};
use std::collections::BTreeSet;
use std::path::Path;
use studio_core::engine::l10n_qa::l10n_qa_running;
use studio_core::l10n_qa::{self, Issue, IssueKind, Mode, QaAction, QaRun, RunRequest, Severity};

#[derive(Default)]
pub struct L10nQaUi {
    run: Option<QaRun>,
    loaded_ms: i64,
    pseudo: bool,
    /// Selected cell (screen path, locale).
    sel: Option<(String, String)>,
    picked: BTreeSet<String>,
    last: Option<String>,
}

/// Display width of a capture in the side-by-side view.
const SHOT_W: f32 = 420.0;

fn res_dims(label: &str) -> (f32, f32) {
    l10n_qa::parse_resolution(label).map(|(w, h)| (w as f32, h as f32)).unwrap_or((1920.0, 1080.0))
}

/// Issue box in display pixels for a capture shown `SHOT_W` wide.
pub fn overlay_box(rect: [f32; 4], resolution: &str) -> Option<[f32; 4]> {
    let (w, _) = res_dims(resolution);
    let k = SHOT_W / w.max(1.0);
    (rect[2] > 0.0 && rect[3] > 0.0).then(|| [rect[0] * k, rect[1] * k, (rect[2] * k).max(2.0), (rect[3] * k).max(2.0)])
}

/// Actions at least one picked issue supports (each action is applied to the issues it fits).
pub fn common_actions(issues: &[&Issue]) -> Vec<QaAction> {
    [QaAction::Shorten, QaAction::Widen, QaAction::FontFallback].into_iter().filter(|a| !issues.is_empty() && issues.iter().any(|i| i.kind.actions().contains(a))).collect()
}

fn kind_color(k: IssueKind) -> u32 {
    match k {
        IssueKind::Overflow | IssueKind::MissingGlyphs => ERR,
        IssueKind::Truncated | IssueKind::Clipped => WARN,
        IssueKind::Rtl => ACCENT,
    }
}

impl StudioApp {
    fn refresh_l10n_qa(&mut self, force: bool) {
        let now = studio_core::db::now_ms();
        if !force && now - self.l10n_qa_ui.loaded_ms < 4000 {
            return;
        }
        self.l10n_qa_ui.loaded_ms = now;
        if let Some(s) = self.backend.studio() {
            self.l10n_qa_ui.run = s.l10n_qa_latest();
        }
    }

    fn start_l10n_qa(&mut self, offline: bool, cx: &mut Context<Self>) {
        let Some(s) = self.backend.studio() else { return };
        if l10n_qa_running() {
            return;
        }
        let req = RunRequest { pseudo: self.l10n_qa_ui.pseudo, offline, ..Default::default() };
        self.run_bg("l10n-qa", s.l10n_qa_run(req), cx, |app, run: QaRun| {
            app.l10n_qa_ui.sel = None;
            app.l10n_qa_ui.picked.clear();
            app.l10n_qa_ui.run = Some(run);
        });
    }

    fn l10n_qa_act_picked(&mut self, action: QaAction, cx: &mut Context<Self>) {
        let (Some(s), Some(run)) = (self.backend.studio(), self.l10n_qa_ui.run.clone()) else { return };
        let ids: Vec<String> = self.l10n_qa_ui.picked.iter().cloned().collect();
        self.l10n_qa_ui.last = Some(format!("{} …", action.label()));
        self.run_bg("l10n-qa", async move { s.l10n_qa_act(&run.id, &ids, action).await }, cx, |app, msg: String| {
            app.l10n_qa_ui.last = Some(msg);
            app.l10n_qa_ui.picked.clear();
            app.l10n_ui_reload();
        });
    }

    fn l10n_ui_reload(&mut self) {
        // the translation review list above picks up shortened proposals on its next refresh
        self.l10n_qa_ui.loaded_ms = 0;
    }

    pub(super) fn l10n_qa_section(&mut self, cx: &mut Context<Self>) -> impl IntoElement {
        self.refresh_l10n_qa(false);
        let ui = &self.l10n_qa_ui;
        let running = l10n_qa_running();
        let online = self.backend.studio().map(|s| studio_core::unity::UnityBridge::new(&s.paths.root, None).is_online()).unwrap_or(false);
        let root = self.backend.studio().map(|s| s.paths.root.clone());
        let mut out = div()
            .flex()
            .flex_col()
            .gap_1()
            .child(section("LOCALIZATION QA (every screen × locale)"))
            .child(div().text_xs().text_color(rgb(MUTED)).child(
                "Renders each UI screen (UI flow screens, UXML under Assets/_Project/UI, scenes listed in [l10n_qa]) in every locale with its translations and flags text that overflows or is cut off (…), characters the font cannot draw, right-to-left text without RTL shaping, and elements pushed out of their parent. With the Unity Editor open it captures in Play Mode (real fonts); otherwise it estimates with the studio's layout and your .ttf/.otf files.",
            ))
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap_1()
                    .child(primary("l10nqa-run", if running { "Checking…".to_string() } else if online { "Run in Unity".into() } else { "Run (offline estimate)".into() }, if running { MUTED } else { OK }).on_click(cx.listener(|this, _, _, cx| {
                        this.start_l10n_qa(false, cx);
                        cx.notify();
                    })))
                    .when(online, |d| {
                        d.child(button("l10nqa-off", "Offline estimate", MUTED).on_click(cx.listener(|this, _, _, cx| {
                            this.start_l10n_qa(true, cx);
                            cx.notify();
                        })))
                    })
                    .child(button("l10nqa-pseudo", format!("{} include {} pseudo-locale", if ui.pseudo { "●" } else { "○" }, l10n_qa_pseudo()), if ui.pseudo { ACCENT } else { MUTED }).on_click(cx.listener(|this, _, _, cx| {
                        this.l10n_qa_ui.pseudo = !this.l10n_qa_ui.pseudo;
                        cx.notify();
                    })))
                    .child(button("l10nqa-refresh", "Refresh", MUTED).on_click(cx.listener(|this, _, _, cx| {
                        this.refresh_l10n_qa(true);
                        cx.notify();
                    })))
                    .when_some(ui.last.clone(), |d, m| d.child(div().text_xs().text_color(rgb(MUTED)).child(m))),
            );
        let Some(run) = ui.run.clone() else {
            return out.child(div().text_xs().text_color(rgb(MUTED)).child("No run yet. Tip: turn on the pseudo-locale to catch tight layouts before anything is translated."));
        };
        let s = l10n_qa::summarize(&run);
        out = out.child(
            div()
                .flex()
                .flex_wrap()
                .gap_1()
                .child(chip(format!("{} error(s)", s.errors), if s.errors > 0 { ERR } else { OK }))
                .child(chip(format!("{} warning(s)", s.warnings), if s.warnings > 0 { WARN } else { MUTED }))
                .child(chip(match run.mode {
                    Mode::Unity => "captured in Unity",
                    Mode::Offline => "offline estimate",
                }, MUTED))
                .child(chip(format!("{} · {}", run.id, run.resolutions.join(" / ")), MUTED))
                .children(s.worst_locales.iter().take(4).map(|(l, n)| chip(format!("{l}: {n}"), ERR)))
                .children(run.untranslated.iter().take(4).map(|(l, n)| chip(format!("{l}: {n} untranslated"), WARN))),
        );
        for w in run.warnings.iter().take(4) {
            out = out.child(div().text_xs().text_color(rgb(WARN)).child(format!("⚠ {w}")));
        }

        // grid: screens (rows) × locales (columns)
        let mut grid = div().flex().flex_col().gap_1().p_1().rounded_md().bg(rgb(PANEL2));
        grid = grid.child(
            div()
                .flex()
                .gap_1()
                .child(div().w(px(170.)).text_xs().text_color(rgb(MUTED)).child("screen"))
                .children(run.locales.iter().map(|l| div().w(px(78.)).text_xs().text_color(rgb(MUTED)).child(l.clone()))),
        );
        for (si, sc) in run.screens.iter().enumerate() {
            let mut row = div().flex().gap_1().items_center().child(div().w(px(170.)).text_xs().text_color(rgb(TEXT)).truncate().child(sc.title.clone()));
            for (li, l) in run.locales.iter().enumerate() {
                let c = s.cells.get(&sc.path).and_then(|r| r.get(l)).cloned().unwrap_or_default();
                let selected = ui.sel.as_ref().is_some_and(|(p, x)| p == &sc.path && x == l);
                let (label, color) = if c.errors > 0 {
                    (format!("✖ {}", c.errors + c.warnings), ERR)
                } else if c.warnings > 0 {
                    (format!("⚠ {}", c.warnings), WARN)
                } else {
                    ("✓".to_string(), OK)
                };
                let (p, lc) = (sc.path.clone(), l.clone());
                row = row.child(
                    div()
                        .id(("l10nqa-cell", (si * 1000 + li) as u64))
                        .w(px(78.))
                        .px_1()
                        .rounded_sm()
                        .cursor_pointer()
                        .when(selected, |d| d.bg(rgb(BORDER)))
                        .hover(|d| d.bg(rgb(BORDER)))
                        .text_xs()
                        .text_color(rgb(color))
                        .child(label)
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.l10n_qa_ui.sel = Some((p.clone(), lc.clone()));
                            this.l10n_qa_ui.picked.clear();
                            cx.notify();
                        })),
                );
            }
            grid = grid.child(row);
        }
        out = out.child(grid);

        // detail for the selected cell
        let Some((screen, locale)) = ui.sel.clone() else {
            return out.child(div().text_xs().text_color(rgb(MUTED)).child("Click a cell to compare the source and the locale and act on its issues."));
        };
        let issues: Vec<&Issue> = run.issues.iter().filter(|i| i.screen == screen && i.locale == locale).collect();
        let res = issues.first().map(|i| i.resolution.clone()).or_else(|| run.resolutions.first().cloned()).unwrap_or_else(|| "1920x1080".into());
        let shot = |l: &str| -> Option<std::path::PathBuf> {
            let sh = l10n_qa::shot_for(&run, &screen, l, Some(&res)).or_else(|| l10n_qa::shot_for(&run, &screen, l, None))?;
            root.as_ref().map(|r| r.join(&sh.png)).filter(|p| p.is_file())
        };
        let (w, h) = res_dims(&res);
        let disp_h = SHOT_W * h / w.max(1.0);
        let pane = |title: String, p: Option<std::path::PathBuf>, boxes: Vec<([f32; 4], u32)>| -> Div {
            let mut frame = div().relative().w(px(SHOT_W)).h(px(disp_h)).bg(rgb(BG)).rounded_sm();
            frame = match p {
                Some(p) => frame.child(img(p).w(px(SHOT_W)).h(px(disp_h))),
                None => frame.child(div().p_2().text_xs().text_color(rgb(MUTED)).child("no capture")),
            };
            for (b, color) in boxes {
                frame = frame.child(div().absolute().left(px(b[0])).top(px(b[1])).w(px(b[2])).h(px(b[3])).border_2().border_color(rgb(color)));
            }
            div().flex().flex_col().gap_1().child(div().text_xs().text_color(rgb(MUTED)).child(title)).child(frame)
        };
        let boxes: Vec<([f32; 4], u32)> = issues.iter().filter(|i| i.resolution == res).filter_map(|i| overlay_box(i.rect, &i.resolution).map(|b| (b, kind_color(i.kind)))).collect();
        out = out.child(
            div()
                .flex()
                .flex_wrap()
                .gap_2()
                .child(pane(format!("{} · source ({})", Path::new(&screen).file_name().map(|f| f.to_string_lossy().into_owned()).unwrap_or_default(), run.source_locale), shot(&run.source_locale), vec![]))
                .child(pane(format!("{locale} · {res} · {} issue(s)", issues.len()), shot(&locale), boxes)),
        );
        if issues.is_empty() {
            return out.child(div().text_xs().text_color(rgb(OK)).child("No issues on this screen in this locale."));
        }
        let picked: Vec<&Issue> = issues.iter().copied().filter(|i| ui.picked.contains(&i.id)).collect();
        let actions = common_actions(&picked);
        let all_ids: Vec<String> = issues.iter().map(|i| i.id.clone()).collect();
        out = out.child(
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap_1()
                .child(button("l10nqa-all", if picked.len() == issues.len() { "Select none" } else { "Select all" }, MUTED).on_click(cx.listener(move |this, _, _, cx| {
                    if this.l10n_qa_ui.picked.len() == all_ids.len() {
                        this.l10n_qa_ui.picked.clear();
                    } else {
                        this.l10n_qa_ui.picked = all_ids.iter().cloned().collect();
                    }
                    cx.notify();
                })))
                .children([QaAction::Shorten, QaAction::Widen, QaAction::FontFallback].into_iter().enumerate().map(|(ix, a)| {
                    let on = actions.contains(&a);
                    button(("l10nqa-act", ix as u64), a.label(), if on { ACCENT } else { MUTED }).on_click(cx.listener(move |this, _, _, cx| {
                        if on {
                            this.l10n_qa_act_picked(a, cx);
                        }
                        cx.notify();
                    }))
                }))
                .child(div().text_xs().text_color(rgb(MUTED)).child(SharedString::from(match actions.as_slice() {
                    [] => "pick issues to act on them".to_string(),
                    _ => "Shorten → the translator agent proposes shorter text in the review queue above · Widen / Font → a quick task you review and apply".into(),
                }))),
        );
        for i in issues.iter().take(120) {
            let id = i.id.clone();
            let on = ui.picked.contains(&i.id);
            out = out.child(
                div()
                    .id(SharedString::from(format!("l10nqa-i-{}", i.id)))
                    .flex()
                    .gap_2()
                    .items_start()
                    .px_1()
                    .rounded_sm()
                    .cursor_pointer()
                    .hover(|d| d.bg(rgb(PANEL2)))
                    .child(div().text_xs().text_color(rgb(if on { ACCENT } else { MUTED })).child(if on { "☑" } else { "☐" }))
                    .child(chip(i.kind.label(), kind_color(i.kind)))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .flex_1()
                            .child(div().text_xs().text_color(rgb(TEXT)).truncate().child(format!("{} · “{}”", i.element, i.text.chars().take(90).collect::<String>())))
                            .child(div().text_xs().text_color(rgb(if i.severity == Severity::Error { ERR } else { MUTED })).child(i.detail.clone()))
                            .when_some(i.source_text.clone(), |d, src| d.child(div().text_xs().text_color(rgb(MUTED)).truncate().child(format!("source: {src}")))),
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if !this.l10n_qa_ui.picked.remove(&id) {
                            this.l10n_qa_ui.picked.insert(id.clone());
                        }
                        cx.notify();
                    })),
            );
        }
        out
    }
}

fn l10n_qa_pseudo() -> &'static str {
    studio_core::engine::l10n_qa::PSEUDO
}

#[cfg(test)]
mod tests {
    use super::*;

    fn issue(kind: IssueKind) -> Issue {
        Issue {
            id: format!("{kind:?}"),
            kind,
            severity: Severity::Error,
            screen: "s".into(),
            locale: "de".into(),
            resolution: "1920x1080".into(),
            element: "e".into(),
            text: "t".into(),
            source_text: None,
            detail: String::new(),
            over_px: [0.0; 2],
            missing: vec![],
            rect: [960.0, 540.0, 192.0, 54.0],
        }
    }

    #[test]
    fn overlay_scales_to_the_display_width() {
        let b = overlay_box([960.0, 540.0, 192.0, 54.0], "1920x1080").unwrap();
        assert_eq!(b, [210.0, 118.125, 42.0, 11.8125]);
        assert_eq!(overlay_box([0.0, 0.0, 1.0, 1.0], "3840x2160").unwrap()[2], 2.0, "tiny boxes stay visible");
        assert!(overlay_box([0.0, 0.0, 0.0, 0.0], "1920x1080").is_none(), "offline issues have no box");
    }

    #[test]
    fn actions_offered_for_the_picked_issues() {
        let (o, g) = (issue(IssueKind::Overflow), issue(IssueKind::MissingGlyphs));
        assert_eq!(common_actions(&[&o]), vec![QaAction::Shorten, QaAction::Widen]);
        assert_eq!(common_actions(&[&g]), vec![QaAction::FontFallback]);
        assert_eq!(common_actions(&[&o, &g]), vec![QaAction::Shorten, QaAction::Widen, QaAction::FontFallback]);
        assert!(common_actions(&[]).is_empty());
    }
}
