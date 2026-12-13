//! Localization tab: target locales + pseudo-locale, "Translate missing strings" (agent +
//! glossary + overflow check), a per-locale review queue with Accept / Reject, and a CSV round
//! trip for human translators.

use super::StudioApp;
use crate::widgets::{button, chip, primary, section, theme::*, TextInput};
use gpui::{div, prelude::*, rgb, Context, Entity, SharedString};
use std::collections::BTreeSet;
use studio_core::events::Level;
use studio_core::l10n::{self, L10nRunReport, L10nSettings, Pending, PSEUDO_LOCALE};

#[derive(Default)]
pub struct L10nUi {
    locales: Option<Entity<TextInput>>,
    source: Option<Entity<TextInput>>,
    settings: L10nSettings,
    pending: Pending,
    loaded_ms: i64,
    expanded: BTreeSet<String>,
    report: Option<L10nRunReport>,
}

fn input(cx: &mut Context<StudioApp>, placeholder: &str, value: String) -> Entity<TextInput> {
    cx.new(|cx| {
        let mut t = TextInput::new(cx, placeholder, false);
        t.text = value;
        t
    })
}

impl StudioApp {
    fn refresh_l10n(&mut self, force: bool, cx: &mut Context<Self>) {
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
        self.l10n_ui.pending = s.l10n_pending();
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
        let expanded = ui.expanded.clone();
        let report = ui.report.clone();

        let mut review = vec![];
        for (ix, (locale, (n, flagged))) in by_locale.iter().enumerate() {
            let (la, lr, lx) = (locale.clone(), locale.clone(), locale.clone());
            let open = expanded.contains(locale);
            let mut card = div().flex().flex_col().gap_1().p_2().rounded_md().bg(rgb(PANEL2)).child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(div().text_sm().text_color(rgb(TEXT)).child(locale.clone()))
                    .child(chip(format!("{n} translation(s)"), ACCENT))
                    .when(*flagged > 0, |d| d.child(chip(format!("{flagged} flagged"), WARN)))
                    .child(div().flex_1())
                    .child(button(("l10n-show", ix as u64), if open { "Hide" } else { "Show" }, MUTED).on_click(cx.listener(move |this, _, _, cx| {
                        if !this.l10n_ui.expanded.remove(&lx) {
                            this.l10n_ui.expanded.insert(lx.clone());
                        }
                        cx.notify();
                    })))
                    .child(button(("l10n-acc", ix as u64), format!("Accept {locale}"), OK).on_click(cx.listener(move |this, _, _, cx| {
                        if let Some(s) = this.backend.studio() {
                            let l = la.clone();
                            this.run_bg("l10n", async move { s.l10n_accept(&l).await }, cx, |app, _n: usize| app.l10n_ui.loaded_ms = 0);
                        }
                        cx.notify();
                    })))
                    .child(button(("l10n-rej", ix as u64), "Reject", ERR).on_click(cx.listener(move |this, _, _, cx| {
                        if let Some(s) = this.backend.studio() {
                            if let Err(e) = s.l10n_reject(&lr) {
                                this.backend.log(Level::Error, "l10n", format!("{e:#}"));
                            }
                        }
                        this.l10n_ui.loaded_ms = 0;
                        cx.notify();
                    }))),
            );
            if open {
                let rows = ui.pending.for_locale(locale);
                let total = rows.len();
                // flagged first so problems are seen before Accept
                let mut rows: Vec<_> = rows.into_iter().collect();
                rows.sort_by_key(|p| p.flags.is_empty());
                for p in rows.into_iter().take(200) {
                    card = card.child(
                        div()
                            .flex()
                            .flex_col()
                            .pl_2()
                            .child(div().text_xs().text_color(rgb(MUTED)).font_family(MONO).truncate().child(format!("{} · {}{}", p.collection, p.key, if p.origin == "csv" { " (CSV)" } else { "" })))
                            .child(div().text_xs().text_color(rgb(MUTED)).truncate().child(p.source.clone()))
                            .child(div().text_xs().text_color(rgb(TEXT)).truncate().child(format!("→ {}", p.text)))
                            .children(p.flags.iter().map(|f| div().text_xs().text_color(rgb(WARN)).child(format!("⚠ {f}")))),
                    );
                }
                if total > 200 {
                    card = card.child(div().text_xs().text_color(rgb(MUTED)).child(format!("… {} more in {}", total - 200, l10n::PENDING_FILE)));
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
                "Unity Localization string tables → the 2D/UI agent translates every missing string following Docs/GLOSSARY.md → placeholder, length and UXML overflow checks (longest translation per key at 1080p/4K/21:9/16:10) → you Accept or Reject per locale. Needs com.unity.localization with Localization Settings; works with the Editor closed (batch mode).",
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
                    .child(primary("l10n-run", if running { "Translating…" } else { "Translate missing strings" }, if running { MUTED } else { OK }).on_click(cx.listener(|this, _, _, cx| {
                        if let (Some(s), false) = (this.backend.studio(), l10n::running()) {
                            let check = crate::backend::l10n::uxml_overflow_check();
                            this.run_bg("l10n", s.l10n_translate_missing(Some(check)), cx, |app, r: L10nRunReport| {
                                app.l10n_ui.report = Some(r);
                                app.l10n_ui.loaded_ms = 0;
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
                    .child(button("l10n-csv-in", "Import CSV", MUTED).on_click(cx.listener(|this, _, _, cx| {
                        if let Some(s) = this.backend.studio() {
                            let check = crate::backend::l10n::uxml_overflow_check();
                            this.run_bg("l10n", async move { s.l10n_import_csv(Some(check)).await }, cx, |app, _n: usize| app.l10n_ui.loaded_ms = 0);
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
                .when(no_pending, |d| d.child(div().text_xs().text_color(rgb(MUTED)).child("Nothing waiting for review.")))
                .children(review))
    }
}
