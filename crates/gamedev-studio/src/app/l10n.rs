//! Localization tab: target locales + pseudo-locale, "Translate missing strings" (agent +
//! glossary + overflow check), a per-locale review queue with Accept / Reject, and a CSV round
//! trip for human translators.

mod extract;

use super::{editor::PreviewScope, StudioApp};
use crate::widgets::{button, chip, primary, section, theme::*, TextInput};
use gpui::{div, prelude::*, rgb, Context, Entity, SharedString};
use std::{collections::BTreeMap, sync::Arc};
use studio_core::events::Level;
use studio_core::l10n::{self, L10nRunReport, L10nSettings, Pending, Proposal, PSEUDO_LOCALE};

const REVIEW_PAGE_SIZE: usize = 6;

struct LocaleReview {
    rows: Vec<Proposal>,
    page: usize,
    ticket: Arc<()>,
    unity: Option<Result<l10n::ReviewedTable, String>>,
}

#[derive(Default)]
pub struct L10nUi {
    locales: Option<Entity<TextInput>>,
    source: Option<Entity<TextInput>>,
    settings: L10nSettings,
    pending: Pending,
    loaded_ms: i64,
    dock_choice: Option<(String, usize)>,
    project_generation: Option<u64>,
    reviews: BTreeMap<String, LocaleReview>,
    review_busy: bool,
    review_status: Option<String>,
    report: Option<L10nRunReport>,
    extract: extract::ExtractUi,
    dock_qa_generation: Option<u64>,
}

impl L10nUi {
    fn update_pending(&mut self, pending: Pending) {
        if self.pending != pending {
            self.pending = pending;
            self.dock_choice = None;
        }
    }
}

fn input(cx: &mut Context<StudioApp>, placeholder: &str, value: String) -> Entity<TextInput> {
    cx.new(|cx| {
        let mut t = TextInput::new(cx, placeholder, false);
        t.text = value;
        t
    })
}

impl StudioApp {
    pub(in crate::app) fn localization_dock_preview(
        &self,
        scope: &PreviewScope,
        cx: &Context<Self>,
    ) -> gpui::Div {
        let message = |text: String| div().text_xs().text_color(rgb(MUTED)).child(text);
        let mut panel = div().flex().flex_col().gap_2();
        let ui = &self.l10n_ui;
        let generation = self.backend.project_generation();
        let qa = ui.dock_qa_generation == Some(generation);
        let controls = [("Translations", false), ("Visual QA", true)].into_iter().map(|(title, show_qa)| {
            let scope = scope.clone();
            button(("dock-l10n-view", usize::from(show_qa)), title, if qa == show_qa { ACCENT } else { MUTED })
                .on_click(cx.listener(move |app, _, w, cx| {
                    if scope.current(app, w, cx) && app.backend.project_generation() == generation {
                        app.l10n_ui.dock_qa_generation = show_qa.then_some(generation);
                        cx.notify();
                    }
                }))
        });
        panel = panel.child(div().flex().flex_wrap().gap_1().children(controls));
        if qa {
            return panel.child(self.l10n_qa_dock_preview(scope, cx));
        }
        if ui.project_generation != Some(generation) || self.backend.studio().is_none() {
            return panel.child(message(
                "Open Localization controls to load this project’s proposals.".into(),
            ));
        }
        let locales = ui.pending.locales();
        let Some(locale) = ui
            .dock_choice
            .as_ref()
            .map(|(locale, _)| locale)
            .filter(|locale| locales.contains_key(*locale))
            .or_else(|| locales.keys().next())
        else {
            return panel.child(message(
                "No proposals in the last loaded review queue.".into(),
            ));
        };
        let mut locale_bar = div().flex().flex_wrap().gap_1();
        for (index, (candidate, (count, flagged))) in locales.iter().enumerate() {
            let scope = scope.clone();
            let candidate = candidate.clone();
            let selected = locale == &candidate;
            locale_bar = locale_bar.child(
                button(
                    ("l10n-dock-locale", index),
                    format!("{candidate} · {count}"),
                    if selected { ACCENT } else { MUTED },
                )
                .on_click(cx.listener(move |app, _, w, cx| {
                    if scope.current(app, w, cx)
                        && app.l10n_ui.project_generation == Some(generation)
                        && !app.l10n_ui.pending.for_locale(&candidate).is_empty()
                    {
                        app.l10n_ui.dock_choice = Some((candidate.clone(), 0));
                        cx.notify();
                    }
                })),
            );
            if selected && *flagged > 0 {
                locale_bar = locale_bar.child(chip(format!("{flagged} flagged"), WARN));
            }
        }
        let pending = ui.pending.for_locale(locale);
        let unity = ui.reviews.get(locale)
            .filter(|review| pending.iter().copied().eq(&review.rows))
            .and_then(|review| review.unity.as_ref()?.as_ref().ok());
        let mut rows = pending.into_iter().enumerate().collect::<Vec<_>>();
        rows.sort_by_key(|(_, proposal)| proposal.flags.is_empty());
        let count = rows.len();
        let requested = ui
            .dock_choice
            .as_ref()
            .filter(|(picked, _)| locale == picked)
            .map_or(0, |(_, pos)| *pos);
        let pos = requested.min(count.saturating_sub(1));
        let Some(&(index, p)) = rows.get(pos) else {
            return panel;
        };
        let mut nav = div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap_1()
            .child(message(format!(
                "{} of {count} · Last loaded proposals",
                pos + 1
            )));
        for (label, target) in [
            ("Previous", pos.checked_sub(1)),
            ("Next", (pos + 1 < count).then_some(pos + 1)),
        ] {
            let Some(target) = target else {
                nav = nav.child(message(label.into()));
                continue;
            };
            let choice = ui.dock_choice.clone();
            let active_row = p.clone();
            let target_row = rows[target].1.clone();
            let locale = locale.clone();
            let scope = scope.clone();
            nav = nav.child(button(("l10n-dock-nav", target), label, ACCENT).on_click(
                cx.listener(move |app, _, w, cx| {
                    if !scope.current(app, w, cx)
                        || app.l10n_ui.project_generation != Some(generation)
                    {
                        return;
                    }
                    let ui = &mut app.l10n_ui;
                    if ui.dock_choice != choice {
                        return;
                    }
                    let mut current = ui.pending.for_locale(&locale);
                    current.sort_by_key(|proposal| proposal.flags.is_empty());
                    if current.get(pos).copied() == Some(&active_row)
                        && current.get(target).copied() == Some(&target_row)
                    {
                        ui.dock_choice = Some((locale.clone(), target));
                        cx.notify();
                    }
                }),
            ));
        }
        let sample = |label: &str, text: &str| {
            div()
                .flex()
                .flex_col()
                .gap_1()
                .rounded_md()
                .p_2()
                .bg(rgb(PANEL2))
                .child(message(label.to_owned()))
                .child(div().text_sm().text_color(rgb(TEXT)).child(text.to_owned()))
        };
        panel = panel
            .child(locale_bar)
            .child(nav)
            .child(message(format!(
                "{} / {} · {}",
                p.collection, p.key, p.origin
            )))
            .child(sample(
                &format!("Source · {}", ui.settings.source),
                &p.source,
            ))
            .when_some(unity, |p, table| p.child(sample("In Unity", table.current(index).unwrap_or("No translation"))))
            .child(sample(&format!("Proposed · {locale}"), &p.text))
            .children(
                p.flags
                    .iter()
                    .map(|flag| div().text_xs().text_color(rgb(WARN)).child(flag.clone())),
            );
        panel
    }

    fn refresh_l10n(&mut self, force: bool, cx: &mut Context<Self>) {
        let generation = self.backend.project_generation();
        if self.l10n_ui.project_generation != Some(generation) {
            self.l10n_ui = L10nUi { project_generation: Some(generation), ..Default::default() };
        }
        let now = studio_core::db::now_ms();
        if !force && now - self.l10n_ui.loaded_ms < 3000 {
            return;
        }
        self.l10n_ui.loaded_ms = now;
        let Some(s) = self.backend.studio() else { return };
        let st = L10nSettings::load(&s.paths.root);
        if self.l10n_ui.locales.is_none() || force {
            self.l10n_ui.locales = Some(input(cx, "Target locales, e.g. fr, de, ja, pt-BR, zh-Hans", st.locales.join(", ")));
            self.l10n_ui.source = Some(input(cx, "Source locale (en)", st.source.clone()));
        }
        self.l10n_ui.settings = st;
        self.l10n_ui.update_pending(s.l10n_pending());
    }

    fn decide_locale_review(&mut self, locale: &str, accept: bool, generation: u64, cx: &mut Context<Self>) {
        if self.backend.project_generation() != generation || self.l10n_ui.review_busy {
            return;
        }
        let (Some(studio), Some(review)) = (self.backend.studio(), self.l10n_ui.reviews.get(locale)) else { return };
        let tables = review.unity.as_ref().and_then(|read| read.as_ref().ok())
            .filter(|table| table.can_apply()).cloned();
        if accept && tables.is_none() {
            return;
        }
        let locale = locale.to_owned();
        let rows = review.rows.clone();
        self.l10n_ui.review_busy = true;
        self.l10n_ui.review_status = Some(if accept { "Waiting for Unity to confirm the import…" } else { "Rejecting the reviewed proposals…" }.into());
        self.run_bg("l10n", async move {
            let result = if let Some(tables) = tables.filter(|_| accept) {
                studio.l10n_accept(&locale, &rows, tables).await
            } else {
                studio.l10n_reject(&locale, &rows)
            };
            Ok((locale, result))
        }, cx, move |app, (locale, result)| {
            if app.backend.project_generation() != generation {
                return;
            }
            app.l10n_ui.review_busy = false;
            app.l10n_ui.loaded_ms = 0;
            app.l10n_ui.reviews.remove(&locale);
            app.l10n_ui.review_status = Some(match result {
                Ok(count) if accept => format!("{locale}: Unity confirmed {count} reviewed translations."),
                Ok(count) => format!("{locale}: rejected {count} reviewed proposals."),
                Err(error) => format!("{error:#}"),
            });
        });
    }

    fn toggle_locale_review(&mut self, locale: &str, generation: u64, cx: &mut Context<Self>) {
        if self.backend.project_generation() != generation || self.l10n_ui.review_busy {
            return;
        }
        if self.l10n_ui.reviews.remove(locale).is_some() {
            cx.notify();
            return;
        }
        let Some(studio) = self.backend.studio() else { return };
        self.l10n_ui.update_pending(studio.l10n_pending());
        let rows = self.l10n_ui.pending.for_locale(locale).into_iter().cloned().collect::<Vec<_>>();
        if rows.is_empty() {
            cx.notify();
            return;
        }
        let locale = locale.to_owned();
        let ticket = Arc::new(());
        self.l10n_ui.reviews.insert(locale.clone(), LocaleReview {
            rows: rows.clone(),
            page: 0,
            ticket: ticket.clone(),
            unity: None,
        });
        self.l10n_ui.review_status = None;
        let request = locale.clone();
        self.run_bg("l10n", async move {
            Ok(studio.l10n_review(request, &rows).await.map_err(|error| format!("{error:#}")))
        }, cx, move |app, result| {
            if app.backend.project_generation() == generation {
                if let Some(review) = app.l10n_ui.reviews.get_mut(&locale).filter(|r| Arc::ptr_eq(&r.ticket, &ticket)) {
                    review.unity = Some(result);
                }
            }
        });
        cx.notify();
    }

    fn save_l10n_settings(&mut self, f: impl FnOnce(&mut L10nSettings), cx: &mut Context<Self>) {
        let Some(s) = self.backend.studio() else { return };
        let mut st = L10nSettings::load(&s.paths.root);
        f(&mut st);
        match st.save(&s.paths.root) {
            Ok(()) => {
                self.backend.log(Level::Info, "l10n", format!("locales: {} → {}{}", st.source, if st.locales.is_empty() { "(none)".into() } else { st.locales.join(", ") }, if st.pseudo { format!(" + {PSEUDO_LOCALE}") } else { String::new() }));
                self.l10n_ui.settings = st;
            }
            Err(e) => self.backend.log(Level::Error, "l10n", format!("{e:#}")),
        }
        self.refresh_l10n(true, cx);
    }

    fn save_l10n_locales(&mut self, cx: &mut Context<Self>) {
        let text = self.l10n_ui.locales.as_ref().map(|e| e.read(cx).text.clone()).unwrap_or_default();
        let source = self.l10n_ui.source.as_ref().map(|e| e.read(cx).text.trim().to_owned()).filter(|s| !s.is_empty()).unwrap_or_else(|| "en".into());
        let probe = L10nSettings { source: source.clone(), ..Default::default() };
        match probe.parse_locales(&text) {
            Ok(locales) => self.save_l10n_settings(move |s| {
                s.source = source;
                s.locales = locales;
            }, cx),
            Err(e) => self.backend.log(Level::Error, "l10n", format!("{e:#}")),
        }
    }

    pub(super) fn l10n_tab(&mut self, cx: &mut Context<Self>) -> impl IntoElement {
        let sections = self.nav.sections.clone();
        self.refresh_l10n(false, cx);
        let ui = &self.l10n_ui;
        let st = ui.settings.clone();
        let running = l10n::running();
        let by_locale = ui.pending.locales();
        let generation = self.backend.project_generation();
        let report = ui.report.clone();

        let mut review = vec![];
        for (ix, (locale, (n, flagged))) in by_locale.iter().enumerate() {
            let (la, lr, lx) = (locale.clone(), locale.clone(), locale.clone());
            let active_review = ui.reviews.get(locale);
            let open = active_review.is_some();
            let mut card = div().flex().flex_col().gap_1().p_2().rounded_md().bg(rgb(PANEL2)).child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(div().text_sm().text_color(rgb(TEXT)).child(locale.clone()))
                    .child(chip(format!("{n} translation(s)"), ACCENT))
                    .when(*flagged > 0, |d| d.child(chip(format!("{flagged} flagged"), WARN)))
                    .child(div().flex_1())
                    .child(button(("l10n-show", ix as u64), if open { "Close review" } else { "Review translations" }, ACCENT)
                        .on_click(cx.listener(move |this, _, _, cx| this.toggle_locale_review(&lx, generation, cx)))),
            );
            if let Some(snapshot) = active_review {
                let mut rows = snapshot.rows.iter().enumerate().collect::<Vec<_>>();
                let unity = snapshot.unity.as_ref().and_then(|read| read.as_ref().ok());
                let stale = !ui.pending.for_locale(locale).into_iter().eq(&snapshot.rows);
                let total = rows.len();
                let pages = total.div_ceil(REVIEW_PAGE_SIZE);
                rows.sort_by_key(|(_, p)| p.flags.is_empty());
                let mut navigation = div().flex().flex_wrap().items_center().gap_2().child(
                    div().text_xs().text_color(rgb(MUTED)).child(format!(
                        "Page {} of {pages} · {total} proposed translations",
                        snapshot.page + 1,
                    )),
                );
                for (label, next) in [
                    ("Previous", snapshot.page.checked_sub(1)),
                    ("Next", (snapshot.page + 1 < pages).then_some(snapshot.page + 1)),
                ] {
                    if let Some(next) = next {
                        let locale = locale.clone();
                        navigation = navigation.child(
                            button((label, ix as u64), label, ACCENT).on_click(cx.listener(
                                move |this, _, _, cx| {
                                    if this.backend.project_generation() == generation {
                                        if let Some(review) = this.l10n_ui.reviews.get_mut(&locale) {
                                            review.page = next;
                                            cx.notify();
                                        }
                                    }
                                },
                            )),
                        );
                    }
                }
                card = card.child(navigation);
                for (index, p) in rows.into_iter().skip(snapshot.page * REVIEW_PAGE_SIZE).take(REVIEW_PAGE_SIZE) {
                    card = card.child(
                        div()
                            .flex()
                            .flex_col()
                            .pl_2()
                            .child(div().text_xs().text_color(rgb(MUTED)).font_family(MONO).child(format!("{} · {}{}", p.collection, p.key, if p.origin == "csv" { " (CSV)" } else { "" })))
                            .child(div().text_xs().text_color(rgb(MUTED)).child(format!("Source  {}", p.source)))
                            .when_some(unity, |d, read| d.child(div().text_xs().text_color(rgb(MUTED))
                                .child(format!("In Unity  {}", read.current(index).unwrap_or("No translation")))))
                            .child(div().text_xs().text_color(rgb(TEXT)).child(format!("Proposed  {}", p.text)))
                            .children(p.flags.iter().map(|f| div().text_xs().text_color(rgb(WARN)).child(format!("⚠ {f}")))),
                    );
                }
                let unity_status = match &snapshot.unity {
                    None => Some("Reading current Unity translations…"),
                    Some(Err(error)) => Some(error.as_str()),
                    Some(Ok(table)) if !table.can_apply() => Some("Update AgentBridge to apply reviewed translations."),
                    Some(Ok(_)) => None,
                };
                if let Some(status) = unity_status {
                    card = card.child(div().text_xs().text_color(rgb(MUTED)).child(status.to_owned()));
                }
                if stale {
                    card = card.child(div().text_xs().text_color(rgb(WARN)).child("Proposals changed. Close and reopen this review for the latest version."));
                } else if !ui.review_busy {
                    card = card.child(
                        div().flex().flex_wrap().gap_2()
                            .when(unity.is_some_and(l10n::ReviewedTable::can_apply), |d| d.child(button(("l10n-acc", ix as u64), format!("Apply {total} to Unity"), OK)
                                .on_click(cx.listener(move |this, _, _, cx| this.decide_locale_review(&la, true, generation, cx)))))
                            .child(button(("l10n-rej", ix as u64), format!("Reject {total} proposals"), ERR)
                                .on_click(cx.listener(move |this, _, _, cx| this.decide_locale_review(&lr, false, generation, cx)))),
                    );
                }
            }
            review.push(card);
        }

        let report_line = report.map(|r| {
            format!(
                "last run: {} strings · {} missing · {} proposed · {} flagged{}{}",
                r.strings,
                r.missing,
                r.proposed,
                r.flagged,
                if r.pseudo > 0 { format!(" · {} pseudo-localized", r.pseudo) } else { String::new() },
                if r.glossary_created { " · created the glossary — add your terms" } else { "" }
            )
        });

        let locales_input = ui.locales.clone();
        let source_input = ui.source.clone();
        let no_pending = by_locale.is_empty();
        div()
            .flex()
            .flex_col()
            .gap_3()
            .child(div().text_xs().text_color(rgb(MUTED)).child(
                "Compare the proposed translations with the current Unity string tables, then apply or reject each locale. Applying needs the attached Unity Editor, Localization Settings and an updated AgentBridge.",
            ))
            .child(sections.panel("Languages")
                .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .when_some(source_input, |d, s| d.child(div().w(gpui::px(70.)).child(s)))
                    .when_some(locales_input, |d, l| d.child(div().flex_1().child(l)))
                    .child(button("l10n-save", "Save", ACCENT).on_click(cx.listener(|this, _, _, cx| {
                        this.save_l10n_locales(cx);
                        cx.notify();
                    }))),
            )
                .child(
                button("l10n-pseudo", format!("{}Also keep the {PSEUDO_LOCALE} pseudo-locale (accented, 30 % longer) up to date on every run", if st.pseudo { "● " } else { "○ " }), if st.pseudo { ACCENT } else { MUTED })
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.save_l10n_settings(|s| s.pseudo = !s.pseudo, cx);
                        cx.notify();
                    })),
            )
                .child(div().text_xs().text_color(rgb(MUTED)).child(format!("Glossary: {} (created on the first run) · {} per agent turn · flag > {} % longer", st.glossary, st.batch_size, st.max_growth_pct))))
            .child(sections.panel("Translation")
                .child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap_1()
                    .child(primary("l10n-run", if running { "Translating…" } else { "Translate missing strings" }, if running { MUTED } else { OK }).on_click(cx.listener(move |this, _, _, cx| {
                        if let (Some(s), false) = (this.backend.studio(), l10n::running()) {
                            let check = crate::backend::l10n::uxml_overflow_check();
                            this.run_bg("l10n", s.l10n_translate_missing(Some(check)), cx, move |app, r: L10nRunReport| {
                                if app.backend.project_generation() == generation {
                                    app.l10n_ui.report = Some(r);
                                    app.l10n_ui.loaded_ms = 0;
                                }
                            });
                        }
                        cx.notify();
                    })))
                    .child(button("l10n-pseudo-now", format!("Pseudo-localize now ({PSEUDO_LOCALE})"), ACCENT).on_click(cx.listener(|this, _, _, cx| {
                        if let Some(s) = this.backend.studio() {
                            this.run_bg("l10n", async move { s.l10n_pseudo().await }, cx, |_, _n: usize| {});
                        }
                        cx.notify();
                    })))
                    .child(button("l10n-csv-out", "Export CSV for translators", MUTED).on_click(cx.listener(|this, _, _, cx| {
                        if let Some(s) = this.backend.studio() {
                            this.run_bg("l10n", async move { s.l10n_export_csv().await }, cx, |_, _f: Vec<String>| {});
                        }
                        cx.notify();
                    })))
                    .child(button("l10n-csv-in", "Import CSV", MUTED).on_click(cx.listener(move |this, _, _, cx| {
                        if let Some(s) = this.backend.studio() {
                            let check = crate::backend::l10n::uxml_overflow_check();
                            this.run_bg("l10n", async move { s.l10n_import_csv(Some(check)).await }, cx, move |app, _n: usize| {
                                if app.backend.project_generation() == generation {
                                    app.l10n_ui.loaded_ms = 0;
                                }
                            });
                        }
                        cx.notify();
                    })))
                    .child(button("l10n-refresh", "Refresh", MUTED).on_click(cx.listener(|this, _, _, cx| {
                        this.refresh_l10n(true, cx);
                        cx.notify();
                    }))),
            )
                .when_some(report_line, |d, t| d.child(div().text_xs().text_color(rgb(MUTED)).child(t))))
            .child(sections.panel("Review")
                .child(section(SharedString::from(format!("REVIEW ({} pending)", ui.pending.proposals.len()))))
                .when_some(ui.review_status.clone(), |d, status| d.child(div().text_xs().text_color(rgb(TEXT)).child(status)))
                .when(no_pending, |d| d.child(div().text_xs().text_color(rgb(MUTED)).child("Nothing waiting for review.")))
                .children(review))
            .child(self.extraction_section(generation, cx))
    }
}
